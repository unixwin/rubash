//! `$"..."` locale translation: the gettext facility behind rubash#3261.
//!
//! GNU bash translates a locale string while its READER builds the word:
//! parse.y:5582 read_token_word (word level) and parse.y:4100
//! parse_matched_pair (inside `${...}`) hand the text between the quotes
//! to locale.c:532 locale_expand -> locale.c:427 localetrans. localetrans
//! returns the msgid unchanged when the LC_MESSAGES chain (locale.c:345
//! get_locale_var: LC_ALL > LC_MESSAGES > LANG) names no locale, `C` or
//! `POSIX`, or when TEXTDOMAIN is unset or empty (locale.c:457), and asks
//! `dgettext(TEXTDOMAIN, msgid)` otherwise. The caller re-quotes the
//! result into the token — `"msgstr"` (lib/sh/shquote.c sh_mkdoublequoted
//! with flags 0: nothing inside is escaped) or, under `shopt -s
//! noexpand_translation` with a translation that differs from the msgid,
//! `'msgstr'` (sh_single_quote) — so a translation is expanded exactly like
//! a double-quoted string the user typed.
//!
//! This module owns the C-library half of that contract in pure Rust, so
//! the facility behaves the same on Windows and Unix with no libintl
//! dependency:
//!
//! * [`Catalog`]: a GNU `.mo` reader (either byte order, major revisions 0
//!   and 1). dgettext matches the msgid with strcmp, so a plural entry
//!   (`msgid\0msgid_plural`) answers to its singular msgid with msgstr[0],
//!   and a context entry (`ctxt\x04msgid`) never matches a plain msgid.
//! * [`TranslationContext::translate`]: glibc's DCIGETTEXT search. The
//!   priority list is LANGUAGE — read from the environment the process was
//!   started with, because glibc reads it with its own getenv: an in-script
//!   assignment or export never reaches it (GNU 5.3 probes 06/07) — unless
//!   the locale is `C`/`C.<codeset>` (glibc ignores LANGUAGE there, probes
//!   08/20), otherwise the locale itself. A `C`/`POSIX` entry ends the
//!   search (probe 21). Every entry is exploded like glibc
//!   _nl_explode_name + _nl_make_l10nflist (`de_DE.UTF-8` -> de_DE.UTF-8,
//!   de_DE.utf8, de_DE, de.UTF-8, de.utf8, de) and each existing
//!   `<dir>/<variant>/LC_MESSAGES/<domain>.mo` is searched for the msgid in
//!   that order (the successor walk, probes 22/23).
//! * Catalog location: TEXTDOMAINDIR when set (bash binds the domain to
//!   it, locale.c:185 set_locale_var), otherwise the C library default —
//!   glibc's `/usr/share/locale` on Unix. Windows has no system catalog
//!   tree; there the default follows the relocatable-libintl convention
//!   `<prefix>/share/locale` with `<prefix>` the parent of the directory
//!   holding the running executable (plus the shell root's
//!   `/usr/share/locale` when the host configured one — the executor adds
//!   that entry).
//! * Catalogs are cached for the process lifetime, negative results
//!   included: glibc's _nl_find_domain decides a domain once and never
//!   reloads it.
//!
//! WHEN a string is translated is the executor's business
//! (`executor::locale_translation`): GNU translates at READ time, so the
//! state that counts is the one in effect when the reader pulled the list.
//! [`rewrite_locale_strings`] performs the token rewrite itself.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

// ---------------------------------------------------------------------------
// GNU .mo catalogs
// ---------------------------------------------------------------------------

/// Magic number of a GNU message catalog in the byte order it was read in.
const MO_MAGIC: u32 = 0x9504_12de;
/// The same magic read from a catalog written in the other byte order.
const MO_MAGIC_SWAPPED: u32 = 0xde12_0495;
/// Largest file rubash reads as a catalog. Real catalogs are kilobytes to a
/// few megabytes; the cap only keeps a stray huge file named `*.mo` from
/// being slurped into memory.
const MAX_CATALOG_BYTES: u64 = 64 * 1024 * 1024;

/// One loaded GNU message catalog: msgid bytes -> msgstr bytes.
#[derive(Debug, Default)]
pub(crate) struct Catalog {
    messages: HashMap<Vec<u8>, Vec<u8>>,
    /// The header (msgid "") declares an ISO-8859-1 charset: msgstr bytes
    /// that are not UTF-8 are Latin-1 characters.
    latin1: bool,
}

impl Catalog {
    /// Parse a `.mo` image. `None` for anything glibc's loader would reject
    /// (bad magic, unknown major revision, a table or string outside the
    /// file, a string without its terminating NUL).
    pub(crate) fn parse(data: &[u8]) -> Option<Catalog> {
        let magic = u32::from_le_bytes(data.get(0..4)?.try_into().ok()?);
        let swapped = match magic {
            MO_MAGIC => false,
            MO_MAGIC_SWAPPED => true,
            _ => return None,
        };
        // loadmsgcat.c: only major revisions 0 and 1 are understood.
        if mo_word(data, 4, swapped)? >> 16 > 1 {
            return None;
        }
        let count = mo_word(data, 8, swapped)?;
        let originals = mo_word(data, 12, swapped)?;
        let translations = mo_word(data, 16, swapped)?;
        let mut messages = HashMap::with_capacity(count.min(data.len() / 16));
        let mut latin1 = false;
        for index in 0..count {
            let msgid = until_nul(mo_string(data, originals, index, swapped)?);
            let msgstr = until_nul(mo_string(data, translations, index, swapped)?);
            if msgid.is_empty() {
                // The header entry: bash never asks for msgid "" (locale.c:434
                // never translates a null string), only its charset matters.
                latin1 = header_declares_latin1(msgstr);
                continue;
            }
            messages
                .entry(msgid.to_vec())
                .or_insert_with(|| msgstr.to_vec());
        }
        Some(Catalog { messages, latin1 })
    }

    /// The translation of `msgid`, if this catalog has one.
    pub(crate) fn lookup(&self, msgid: &str) -> Option<String> {
        let msgstr = self.messages.get(msgid.as_bytes())?;
        Some(match std::str::from_utf8(msgstr) {
            Ok(text) => text.to_string(),
            Err(_) if self.latin1 => msgstr.iter().map(|&byte| char::from(byte)).collect(),
            Err(_) => String::from_utf8_lossy(msgstr).into_owned(),
        })
    }
}

/// One 32-bit header/table word of a catalog image.
fn mo_word(data: &[u8], offset: usize, swapped: bool) -> Option<usize> {
    let bytes: [u8; 4] = data.get(offset..offset.checked_add(4)?)?.try_into().ok()?;
    let value = if swapped {
        u32::from_be_bytes(bytes)
    } else {
        u32::from_le_bytes(bytes)
    };
    usize::try_from(value).ok()
}

/// String `index` of the (length, offset) table at `table`, without its
/// terminating NUL.
fn mo_string(data: &[u8], table: usize, index: usize, swapped: bool) -> Option<&[u8]> {
    let entry = table.checked_add(index.checked_mul(8)?)?;
    let length = mo_word(data, entry, swapped)?;
    let offset = mo_word(data, entry.checked_add(4)?, swapped)?;
    let end = offset.checked_add(length)?;
    if *data.get(end)? != 0 {
        return None;
    }
    data.get(offset..end)
}

fn until_nul(bytes: &[u8]) -> &[u8] {
    match bytes.iter().position(|&byte| byte == 0) {
        Some(end) => &bytes[..end],
        None => bytes,
    }
}

/// Whether a catalog header's `Content-Type: ...; charset=X` names
/// ISO-8859-1.
fn header_declares_latin1(header: &[u8]) -> bool {
    let text = String::from_utf8_lossy(header);
    let Some(at) = text.find("charset=") else {
        return false;
    };
    let charset: String = text[at + "charset=".len()..]
        .chars()
        .take_while(|ch| !ch.is_whitespace() && *ch != ';')
        .collect();
    matches!(normalize_codeset(&charset).as_str(), "iso88591" | "latin1")
}

/// glibc _nl_normalize_codeset: keep the alphanumerics, lowercase the
/// letters, and prefix `iso` when only digits remain (`UTF-8` -> `utf8`,
/// `8859-1` -> `iso88591`).
pub(crate) fn normalize_codeset(codeset: &str) -> String {
    let only_digits = codeset
        .bytes()
        .filter(u8::is_ascii_alphanumeric)
        .all(|byte| byte.is_ascii_digit());
    let mut normalized = String::with_capacity(codeset.len() + 3);
    if only_digits {
        normalized.push_str("iso");
    }
    for byte in codeset.bytes() {
        if byte.is_ascii_alphabetic() {
            normalized.push(char::from(byte.to_ascii_lowercase()));
        } else if byte.is_ascii_digit() {
            normalized.push(char::from(byte));
        }
    }
    normalized
}

const XPG_NORM_CODESET: u8 = 1;
const XPG_CODESET: u8 = 2;
const XPG_TERRITORY: u8 = 4;
const XPG_MODIFIER: u8 = 8;

/// The catalog directory names glibc tries for one locale name, most
/// specific first: _nl_explode_name splits
/// `language[_territory][.codeset][@modifier]` and _nl_make_l10nflist
/// walks every component subset from the full mask down, never combining
/// the codeset with its normalized spelling.
pub(crate) fn locale_variants(name: &str) -> Vec<String> {
    let language_end = name.find(['_', '.', '@']).unwrap_or(name.len());
    if language_end == 0 {
        // explodename.c: no language part — use the entry as it is.
        return vec![name.to_string()];
    }
    let language = &name[..language_end];
    let mut rest = &name[language_end..];
    let mut mask = 0u8;
    let mut territory = "";
    if let Some(after) = rest.strip_prefix('_') {
        let end = after.find(['.', '@']).unwrap_or(after.len());
        territory = &after[..end];
        rest = &after[end..];
        mask |= XPG_TERRITORY;
    }
    let mut codeset = "";
    let mut normalized = String::new();
    if let Some(after) = rest.strip_prefix('.') {
        let end = after.find('@').unwrap_or(after.len());
        codeset = &after[..end];
        rest = &after[end..];
        mask |= XPG_CODESET;
        if !codeset.is_empty() {
            normalized = normalize_codeset(codeset);
            if normalized != codeset {
                mask |= XPG_NORM_CODESET;
            }
        }
    }
    let mut modifier = "";
    if let Some(after) = rest.strip_prefix('@') {
        modifier = after;
        if !modifier.is_empty() {
            mask |= XPG_MODIFIER;
        }
    }
    if territory.is_empty() {
        mask &= !XPG_TERRITORY;
    }
    if codeset.is_empty() {
        mask &= !XPG_CODESET;
    }
    let mut variants = Vec::new();
    for combination in (0..=mask).rev() {
        if combination & !mask != 0
            || (combination & XPG_CODESET != 0 && combination & XPG_NORM_CODESET != 0)
        {
            continue;
        }
        let mut variant = language.to_string();
        if combination & XPG_TERRITORY != 0 {
            variant.push('_');
            variant.push_str(territory);
        }
        if combination & XPG_CODESET != 0 {
            variant.push('.');
            variant.push_str(codeset);
        }
        if combination & XPG_NORM_CODESET != 0 {
            variant.push('.');
            variant.push_str(&normalized);
        }
        if combination & XPG_MODIFIER != 0 {
            variant.push('@');
            variant.push_str(modifier);
        }
        variants.push(variant);
    }
    variants
}

/// Every catalog path decided so far: the loaded catalog, or `None` for a
/// path that holds no valid catalog.
type CatalogFiles = HashMap<PathBuf, Option<Arc<Catalog>>>;

/// Load (once per path for the process lifetime) the catalog at `path`.
fn load_catalog(path: &Path) -> Option<Arc<Catalog>> {
    static FILES: OnceLock<Mutex<CatalogFiles>> = OnceLock::new();
    let files = FILES.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(decided) = files.lock().ok().and_then(|map| map.get(path).cloned()) {
        return decided;
    }
    let loaded = read_catalog(path).map(Arc::new);
    if let Ok(mut map) = files.lock() {
        map.insert(path.to_path_buf(), loaded.clone());
    }
    loaded
}

fn read_catalog(path: &Path) -> Option<Catalog> {
    let metadata = std::fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_CATALOG_BYTES {
        return None;
    }
    Catalog::parse(&std::fs::read(path).ok()?)
}

/// (catalog directory, priority-list entry, domain).
type DomainKey = (PathBuf, String, String);
type DomainCatalogs = Arc<Vec<Arc<Catalog>>>;
type DomainTable = HashMap<DomainKey, DomainCatalogs>;

/// Every existing catalog of `domain` for one priority-list entry under
/// `dir`, in glibc's variant order (the domain plus its successors).
fn domain_catalogs(dir: &Path, locale: &str, domain: &str) -> DomainCatalogs {
    static DOMAINS: OnceLock<Mutex<DomainTable>> = OnceLock::new();
    let domains = DOMAINS.get_or_init(|| Mutex::new(HashMap::new()));
    let key = (dir.to_path_buf(), locale.to_string(), domain.to_string());
    if let Some(found) = domains.lock().ok().and_then(|map| map.get(&key).cloned()) {
        return found;
    }
    let file_name = format!("{domain}.mo");
    let catalogs: DomainCatalogs = Arc::new(
        locale_variants(locale)
            .iter()
            .filter_map(|variant| {
                load_catalog(&dir.join(variant).join("LC_MESSAGES").join(&file_name))
            })
            .collect(),
    );
    if let Ok(mut map) = domains.lock() {
        map.insert(key, Arc::clone(&catalogs));
    }
    catalogs
}

// ---------------------------------------------------------------------------
// The translation state
// ---------------------------------------------------------------------------

/// Whether a locale name selects the untranslated messages of the C
/// locale: bash's own test (locale.c:446-447: empty, `C`, `POSIX`) plus
/// glibc's C.<codeset> family, which never loads a catalog either (GNU
/// 5.3 probe 08: `LC_ALL=C.UTF-8` with a `C.utf8` catalog in place stays
/// untranslated).
pub(crate) fn is_c_family_locale(name: &str) -> bool {
    name.is_empty()
        || name == "C"
        || name == "POSIX"
        || name.starts_with("C.")
        || name.starts_with("POSIX.")
}

/// Whether gettext can translate under LC_MESSAGES locale `name` at all.
///
/// A non-C name must also be one the C library can activate: bash applies
/// the chain with setlocale (locale.c set_locale_var), and a locale the
/// system does not have leaves LC_MESSAGES on the C locale, where glibc
/// returns every msgid untranslated (probe 11: `LANG=fr_FR.UTF-8` without
/// that locale installed prints the msgid even with an `fr` catalog). The
/// Windows CRT has no compiled-locale archive to reject a name, so every
/// name is activatable there (the `crate::locale` model).
pub(crate) fn messages_locale_translates(name: &str) -> bool {
    !is_c_family_locale(name) && messages_locale_available(name)
}

#[cfg(unix)]
fn messages_locale_available(name: &str) -> bool {
    static PROBED: OnceLock<Mutex<HashMap<String, bool>>> = OnceLock::new();
    let probed = PROBED.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(known) = probed.lock().ok().and_then(|map| map.get(name).copied()) {
        return known;
    }
    let available = probe_messages_locale(name);
    if let Ok(mut map) = probed.lock() {
        map.insert(name.to_string(), available);
    }
    available
}

/// One setlocale(LC_MESSAGES) attempt, restoring the category at once.
#[cfg(unix)]
fn probe_messages_locale(name: &str) -> bool {
    let Ok(requested) = std::ffi::CString::new(name) else {
        return false;
    };
    // SAFETY: setlocale is called with valid NUL-terminated strings; the
    // returned name is copied before the next setlocale call can
    // invalidate it, exactly as setlocale(3) requires.
    unsafe {
        let current = libc::setlocale(libc::LC_MESSAGES, std::ptr::null());
        let saved = if current.is_null() {
            None
        } else {
            Some(std::ffi::CStr::from_ptr(current).to_owned())
        };
        if libc::setlocale(libc::LC_MESSAGES, requested.as_ptr()).is_null() {
            return false;
        }
        if let Some(saved) = saved {
            libc::setlocale(libc::LC_MESSAGES, saved.as_ptr());
        }
        true
    }
}

#[cfg(not(unix))]
fn messages_locale_available(_name: &str) -> bool {
    true
}

/// LANGUAGE as the process environment held it when first consulted.
/// glibc's dcigettext reads LANGUAGE with the C library's own getenv, so
/// bash's variable table never reaches it: assignments, exports and
/// unsets inside the shell are all invisible (GNU 5.3 probes 06/07), while
/// a child process sees whatever the parent exported. The executor
/// consults it before its first command runs (see
/// [`capture_startup_language`]), which is before any `unset LANGUAGE`
/// could remove the inherited copy from the process block.
fn startup_language() -> Option<String> {
    static LANGUAGE: OnceLock<Option<String>> = OnceLock::new();
    LANGUAGE
        .get_or_init(|| std::env::var("LANGUAGE").ok())
        .clone()
}

/// Pin the startup LANGUAGE value (idempotent; cheap after the first call).
pub(crate) fn capture_startup_language() {
    let _ = startup_language();
}

/// The C library's default catalog directory on Unix (glibc LOCALEDIR).
#[cfg(not(windows))]
const UNIX_DEFAULT_LOCALE_DIR: &str = "/usr/share/locale";

/// Catalog directories searched for a domain no TEXTDOMAINDIR binds.
/// `shell_root_dir` is the shell root's `/usr/share/locale` when the host
/// configured a simulated POSIX tree (Windows only).
pub(crate) fn default_catalog_dirs(shell_root_dir: Option<PathBuf>) -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        let mut dirs: Vec<PathBuf> = shell_root_dir.into_iter().collect();
        let relocated = std::env::current_exe()
            .ok()
            .and_then(|exe| Some(exe.parent()?.parent()?.join("share").join("locale")));
        dirs.extend(relocated);
        dirs
    }
    #[cfg(not(windows))]
    {
        let _ = shell_root_dir;
        vec![PathBuf::from(UNIX_DEFAULT_LOCALE_DIR)]
    }
}

/// The translation state GNU's reader applies to one list: the inputs of
/// localetrans/dgettext plus the two shopt options that shape the token
/// rewrite. Only states that can translate exist — the executor keeps
/// `None` for the C locale, an empty domain, and so on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TranslationContext {
    /// The LC_MESSAGES category value (LC_ALL > LC_MESSAGES > LANG).
    locale: String,
    /// TEXTDOMAIN.
    domain: String,
    /// The bound catalog directory, or the C library defaults.
    dirs: Vec<PathBuf>,
    /// glibc's LANGUAGE priority list (startup environment).
    language: Option<String>,
    /// `shopt -s noexpand_translation` (locale.c singlequote_translations).
    single_quote: bool,
    /// `shopt -s extquote`: whether `$"..."` inside a double-quoted
    /// `${...}` is translated (parse.y:4096).
    extquote: bool,
}

impl TranslationContext {
    /// The context for one read-time state, or `None` when localetrans
    /// would return every msgid unchanged.
    pub(crate) fn new(
        locale: &str,
        domain: &str,
        dirs: Vec<PathBuf>,
        single_quote: bool,
        extquote: bool,
    ) -> Option<TranslationContext> {
        if domain.is_empty() || dirs.is_empty() || !messages_locale_translates(locale) {
            return None;
        }
        Some(TranslationContext {
            locale: locale.to_string(),
            domain: domain.to_string(),
            dirs,
            language: startup_language(),
            single_quote,
            extquote,
        })
    }

    /// The translation of `msgid` (glibc DCIGETTEXT for LC_MESSAGES), or
    /// `None` when no catalog in the search order has one.
    pub(crate) fn translate(&self, msgid: &str) -> Option<String> {
        // locale.c:434: null strings are never translated.
        if msgid.is_empty() {
            return None;
        }
        let list = match self.language.as_deref() {
            Some(language) if !language.is_empty() => language,
            _ => self.locale.as_str(),
        };
        for entry in list.split(':').filter(|entry| !entry.is_empty()) {
            // dcigettext.c: a C/POSIX entry means "no translation" — the
            // search ends there.
            if entry == "C" || entry == "POSIX" {
                return None;
            }
            for dir in &self.dirs {
                for catalog in domain_catalogs(dir, entry, &self.domain).iter() {
                    if let Some(translation) = catalog.lookup(msgid) {
                        return Some(translation);
                    }
                }
            }
        }
        None
    }
}

// ---------------------------------------------------------------------------
// The read-time context of the list being executed
// ---------------------------------------------------------------------------

thread_local! {
    /// The translation state of the list the reader on this thread pulled
    /// last. Outer `None`: no reader installed one (callers use the live
    /// state); `Some(None)`: the read-time state translates nothing.
    static READER_CONTEXT: RefCell<Option<Option<Arc<TranslationContext>>>> =
        const { RefCell::new(None) };
}

/// RAII pin of [`READER_CONTEXT`]. Dropping restores the value found on
/// entry (an enclosing list's pin, or none), so nested pins compose: a
/// function body runs under its definition's read-time state and the
/// calling list's state comes back when the call returns.
pub(crate) struct ReaderContextGuard {
    previous: Option<Option<Arc<TranslationContext>>>,
}

impl ReaderContextGuard {
    pub(crate) fn install(context: Option<Arc<TranslationContext>>) -> ReaderContextGuard {
        let mut previous = None;
        let _ = READER_CONTEXT.try_with(|cell| {
            if let Ok(mut slot) = cell.try_borrow_mut() {
                previous = slot.replace(context);
            }
        });
        ReaderContextGuard { previous }
    }
}

impl Drop for ReaderContextGuard {
    fn drop(&mut self) {
        let previous = self.previous.take();
        let _ = READER_CONTEXT.try_with(|cell| {
            if let Ok(mut slot) = cell.try_borrow_mut() {
                *slot = previous;
            }
        });
    }
}

/// The context pinned by the innermost [`ReaderContextGuard`] on this
/// thread (`None` when no guard is installed).
pub(crate) fn installed_reader_context() -> Option<Option<Arc<TranslationContext>>> {
    READER_CONTEXT
        .try_with(|cell| cell.try_borrow().ok().and_then(|slot| slot.clone()))
        .ok()
        .flatten()
}

// ---------------------------------------------------------------------------
// The token rewrite
// ---------------------------------------------------------------------------

/// Rewrite every translatable `$"msgid"` in one raw word the way GNU's
/// reader rewrites the token, or `None` when nothing translates (the word
/// then keeps the value the lexer cooked — `$"msgid"` already cooks like
/// `"msgid"`).
///
/// Recognition follows the reader: at word level (parse.y:5548), and
/// inside a `${...}` body — unconditionally in an unquoted word, and in a
/// double-quoted one only under `shopt -s extquote` (parse.y:4096). Text
/// in `'...'`, `$'...'` and double quotes is never a locale string (a `$`
/// before a closing `"` is just a dollar), and command substitutions
/// (`$(...)`, backquotes) are skipped whole: their bodies are words of
/// their own, translated when they are read for execution. Arithmetic
/// `$((...))`/`$[...]` units are skipped too.
///
/// A replaced string becomes `"msgstr"` (sh_mkdoublequoted, flags 0 — a
/// `"` inside the translation therefore toggles quoting exactly as in
/// GNU), or under noexpand_translation the single-quoted form
/// (parse.y:5586-5591 at word level; parse.y:4105-4115 inside `${...}`,
/// where a double-quoted context backslash-quotes instead, except in the
/// replacement of `${p/pat/rep}`).
pub(crate) fn rewrite_locale_strings(raw: &str, context: &TranslationContext) -> Option<String> {
    let mut scan = LocaleScan {
        raw,
        bytes: raw.as_bytes(),
        context,
        edits: Vec::new(),
    };
    scan.word(0, raw.len());
    if scan.edits.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(raw.len() + 16);
    let mut copied = 0usize;
    for (start, end, replacement) in scan.edits {
        out.push_str(&raw[copied..start]);
        out.push_str(&replacement);
        copied = end;
    }
    out.push_str(&raw[copied..]);
    Some(out)
}

/// parse.y:4007-4027 dolbrace_state: where inside `${...}` the reader is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dolbrace {
    Param,
    Op,
    Word,
    /// `${p#w}`, `${p%w}`, `${p^w}`, `${p,w}` patterns (DOLBRACE_QUOTE).
    Quote,
    /// `${p/pat/rep}` (DOLBRACE_QUOTE2).
    Quote2,
}

impl Dolbrace {
    /// The state after the reader appended `byte` as body character number
    /// `retind` (1-based, GNU's `retind > 1` test).
    fn advance(self, byte: u8, retind: usize) -> Dolbrace {
        const OPERATORS: &[u8] = b"#%^,~:-=?+/";
        match self {
            Dolbrace::Param if retind > 1 && matches!(byte, b'%' | b'#' | b'^' | b',') => {
                Dolbrace::Quote
            }
            Dolbrace::Param if retind > 1 && byte == b'/' => Dolbrace::Quote2,
            Dolbrace::Param if OPERATORS.contains(&byte) => Dolbrace::Op,
            Dolbrace::Op if !OPERATORS.contains(&byte) => Dolbrace::Word,
            other => other,
        }
    }
}

/// Where a locale string sits, for the noexpand_translation quoting form.
#[derive(Debug, Clone, Copy)]
enum Site {
    Word,
    Brace { in_dquote: bool, state: Dolbrace },
}

struct LocaleScan<'a> {
    raw: &'a str,
    bytes: &'a [u8],
    context: &'a TranslationContext,
    edits: Vec<(usize, usize, String)>,
}

impl LocaleScan<'_> {
    fn at(&self, index: usize, end: usize) -> Option<u8> {
        if index < end {
            self.bytes.get(index).copied()
        } else {
            None
        }
    }

    /// read_token_word level.
    fn word(&mut self, start: usize, end: usize) {
        let mut i = start;
        while i < end {
            i = match self.bytes[i] {
                b'\\' => (i + 2).min(end),
                b'\'' => skip_single_quoted(self.bytes, i + 1, end),
                b'"' => self.double_quoted(i + 1, end),
                b'`' => skip_backquoted(self.bytes, i + 1, end),
                b'$' => match self.at(i + 1, end) {
                    Some(b'"') => self.locale_string(i, end, Site::Word),
                    Some(b'\'') => skip_ansi_c_quoted(self.bytes, i + 2, end),
                    Some(b'{') => self.dollar_brace(i + 2, end, false),
                    Some(b'(') => skip_matched(self.bytes, i + 1, end, b'(', b')'),
                    Some(b'[') => skip_matched(self.bytes, i + 1, end, b'[', b']'),
                    _ => i + 1,
                },
                _ => i + 1,
            };
        }
    }

    /// A double-quoted span (parse_matched_pair with open == close: no
    /// locale strings at this level, `${...}` bodies keep theirs).
    fn double_quoted(&mut self, start: usize, end: usize) -> usize {
        let mut i = start;
        while i < end {
            i = match self.bytes[i] {
                b'"' => return i + 1,
                b'\\' => (i + 2).min(end),
                b'`' => skip_backquoted(self.bytes, i + 1, end),
                b'$' => match self.at(i + 1, end) {
                    Some(b'{') => self.dollar_brace(i + 2, end, true),
                    Some(b'(') => skip_matched(self.bytes, i + 1, end, b'(', b')'),
                    Some(b'[') => skip_matched(self.bytes, i + 1, end, b'[', b']'),
                    _ => i + 1,
                },
                _ => i + 1,
            };
        }
        end
    }

    /// A `${...}` body starting at `start` (parse_matched_pair with
    /// P_FIRSTCLOSE|P_DOLBRACE): returns the index after its `}`.
    fn dollar_brace(&mut self, start: usize, end: usize, in_dquote: bool) -> usize {
        let mut state = Dolbrace::Param;
        let mut i = start;
        while i < end {
            let byte = self.bytes[i];
            if byte == b'}' {
                return i + 1;
            }
            if byte == b'\\' {
                i = (i + 2).min(end);
                continue;
            }
            state = state.advance(byte, i - start + 1);
            i = match byte {
                b'\'' => skip_single_quoted(self.bytes, i + 1, end),
                b'"' => self.double_quoted(i + 1, end),
                b'`' => skip_backquoted(self.bytes, i + 1, end),
                b'$' => match self.at(i + 1, end) {
                    Some(b'"') if !in_dquote || self.context.extquote => {
                        // The `"` passes the state machine too before the
                        // grouping branch translates (parse.y:4007, 4096).
                        let state = state.advance(b'"', i + 1 - start + 1);
                        self.locale_string(i, end, Site::Brace { in_dquote, state })
                    }
                    Some(b'"') => self.double_quoted(i + 2, end),
                    Some(b'\'') => skip_ansi_c_quoted(self.bytes, i + 2, end),
                    Some(b'{') => self.dollar_brace(i + 2, end, in_dquote),
                    Some(b'(') => skip_matched(self.bytes, i + 1, end, b'(', b')'),
                    Some(b'[') => skip_matched(self.bytes, i + 1, end, b'[', b']'),
                    _ => i + 1,
                },
                _ => i + 1,
            };
        }
        end
    }

    /// The locale string whose `$` sits at `dollar`; returns the index
    /// after its closing quote.
    fn locale_string(&mut self, dollar: usize, end: usize, site: Site) -> usize {
        let body_start = dollar + 2;
        let close = locale_body_end(self.bytes, body_start, end);
        if close >= end {
            // Unterminated: GNU never finishes reading such a token.
            return end;
        }
        let msgid = &self.raw[body_start..close];
        if let Some(translation) = self.context.translate(msgid) {
            if translation != msgid {
                let replacement = self.requote(&translation, site);
                self.edits.push((dollar, close + 1, replacement));
            }
        }
        close + 1
    }

    fn requote(&self, translation: &str, site: Site) -> String {
        if !self.context.single_quote {
            return format!("\"{translation}\"");
        }
        match site {
            Site::Word
            | Site::Brace {
                in_dquote: false, ..
            }
            | Site::Brace {
                in_dquote: true,
                state: Dolbrace::Quote2,
            } => sh_single_quote(translation),
            Site::Brace {
                in_dquote: true, ..
            } => backslash_quote_for_double_quotes(translation),
        }
    }
}

/// Index of the closing `"` of a locale string body (the double-quote
/// rules of parse_matched_pair: `\` escapes, nested `` `...` ``, `${...}`,
/// `$(...)` and `$[...]` units are skipped whole), or `end`.
fn locale_body_end(bytes: &[u8], start: usize, end: usize) -> usize {
    let mut i = start;
    while i < end {
        i = match bytes[i] {
            b'"' => return i,
            b'\\' => (i + 2).min(end),
            b'`' => skip_backquoted(bytes, i + 1, end),
            b'$' if i + 1 < end => match bytes[i + 1] {
                b'{' => skip_dollar_brace(bytes, i + 2, end),
                b'(' => skip_matched(bytes, i + 1, end, b'(', b')'),
                b'[' => skip_matched(bytes, i + 1, end, b'[', b']'),
                _ => i + 1,
            },
            _ => i + 1,
        };
    }
    end
}

fn skip_single_quoted(bytes: &[u8], start: usize, end: usize) -> usize {
    let start = start.min(end);
    bytes[start..end]
        .iter()
        .position(|&byte| byte == b'\'')
        .map_or(end, |at| start + at + 1)
}

fn skip_ansi_c_quoted(bytes: &[u8], mut i: usize, end: usize) -> usize {
    while i < end {
        match bytes[i] {
            b'\'' => return i + 1,
            b'\\' => i += 2,
            _ => i += 1,
        }
    }
    end
}

fn skip_backquoted(bytes: &[u8], mut i: usize, end: usize) -> usize {
    while i < end {
        match bytes[i] {
            b'`' => return i + 1,
            b'\\' => i += 2,
            _ => i += 1,
        }
    }
    end
}

fn skip_double_span(bytes: &[u8], mut i: usize, end: usize) -> usize {
    while i < end {
        match bytes[i] {
            b'"' => return i + 1,
            b'\\' => i += 2,
            b'`' => i = skip_backquoted(bytes, i + 1, end),
            b'$' if i + 1 < end && bytes[i + 1] == b'{' => i = skip_dollar_brace(bytes, i + 2, end),
            b'$' if i + 1 < end && bytes[i + 1] == b'(' => {
                i = skip_matched(bytes, i + 1, end, b'(', b')')
            }
            _ => i += 1,
        }
    }
    end
}

/// A `${...}` body: the first unquoted `}` closes it (P_FIRSTCLOSE).
fn skip_dollar_brace(bytes: &[u8], mut i: usize, end: usize) -> usize {
    while i < end {
        match bytes[i] {
            b'}' => return i + 1,
            b'\\' => i += 2,
            b'\'' => i = skip_single_quoted(bytes, i + 1, end),
            b'"' => i = skip_double_span(bytes, i + 1, end),
            b'`' => i = skip_backquoted(bytes, i + 1, end),
            b'$' if i + 1 < end && bytes[i + 1] == b'{' => i = skip_dollar_brace(bytes, i + 2, end),
            b'$' if i + 1 < end && bytes[i + 1] == b'(' => {
                i = skip_matched(bytes, i + 1, end, b'(', b')')
            }
            _ => i += 1,
        }
    }
    end
}

/// A balanced `open`...`close` unit whose opener sits at `open_at`;
/// returns the index after the matching closer (or `end`).
fn skip_matched(bytes: &[u8], open_at: usize, end: usize, open: u8, close: u8) -> usize {
    let mut depth = 0usize;
    let mut i = open_at;
    while i < end {
        let byte = bytes[i];
        if byte == open {
            depth += 1;
            i += 1;
            continue;
        }
        if byte == close {
            depth = depth.saturating_sub(1);
            i += 1;
            if depth == 0 {
                return i;
            }
            continue;
        }
        i = match byte {
            b'\\' => i + 2,
            b'\'' => skip_single_quoted(bytes, i + 1, end),
            b'"' => skip_double_span(bytes, i + 1, end),
            b'`' => skip_backquoted(bytes, i + 1, end),
            _ => i + 1,
        };
    }
    end
}

/// lib/sh/shquote.c sh_single_quote.
fn sh_single_quote(text: &str) -> String {
    if text == "'" {
        return "\\'".to_string();
    }
    let mut quoted = String::with_capacity(text.len() + 2);
    quoted.push('\'');
    for ch in text.chars() {
        quoted.push(ch);
        if ch == '\'' {
            quoted.push_str("\\''");
        }
    }
    quoted.push('\'');
    quoted
}

/// lib/sh/shquote.c sh_backslash_quote_for_double_quotes: a backslash
/// before every character special inside double quotes (sh_syntaxtab
/// CBSDQUOTE minus newline, whose backslash would vanish).
fn backslash_quote_for_double_quotes(text: &str) -> String {
    let mut quoted = String::with_capacity(text.len() * 2);
    for ch in text.chars() {
        if matches!(ch, '"' | '$' | '`' | '\\') {
            quoted.push('\\');
        }
        quoted.push(ch);
    }
    quoted
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A GNU .mo image (no hash table) — the layout msgfmt writes.
    fn build_mo(entries: &[(&[u8], &[u8])], big_endian: bool) -> Vec<u8> {
        let mut entries: Vec<(&[u8], &[u8])> = entries.to_vec();
        entries.sort_by(|a, b| a.0.cmp(b.0));
        let put = |out: &mut Vec<u8>, value: u32| {
            if big_endian {
                out.extend_from_slice(&value.to_be_bytes());
            } else {
                out.extend_from_slice(&value.to_le_bytes());
            }
        };
        let count = entries.len() as u32;
        let originals = 28u32;
        let translations = originals + count * 8;
        let data_start = translations + count * 8;
        let mut strings = Vec::new();
        let mut original_table = Vec::new();
        for (msgid, _) in &entries {
            original_table.push((msgid.len() as u32, data_start + strings.len() as u32));
            strings.extend_from_slice(msgid);
            strings.push(0);
        }
        let mut translation_table = Vec::new();
        for (_, msgstr) in &entries {
            translation_table.push((msgstr.len() as u32, data_start + strings.len() as u32));
            strings.extend_from_slice(msgstr);
            strings.push(0);
        }
        let mut out = Vec::new();
        for value in [0x9504_12de, 0, count, originals, translations, 0, 0] {
            put(&mut out, value);
        }
        for (length, offset) in original_table.into_iter().chain(translation_table) {
            put(&mut out, length);
            put(&mut out, offset);
        }
        out.extend_from_slice(&strings);
        out
    }

    const HEADER: (&[u8], &[u8]) = (b"", b"Content-Type: text/plain; charset=UTF-8\n");

    fn scratch_dir(tag: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "rubash-gettext-{tag}-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn install_catalog(dir: &Path, variant: &str, domain: &str, entries: &[(&[u8], &[u8])]) {
        let messages = dir.join(variant).join("LC_MESSAGES");
        std::fs::create_dir_all(&messages).unwrap();
        std::fs::write(
            messages.join(format!("{domain}.mo")),
            build_mo(entries, false),
        )
        .unwrap();
    }

    /// A context that skips the installed-locale probe (unit tests must
    /// not depend on the host's locale archive) and pins LANGUAGE.
    fn context(
        locale: &str,
        dir: &Path,
        language: Option<&str>,
        single_quote: bool,
        extquote: bool,
    ) -> TranslationContext {
        TranslationContext {
            locale: locale.to_string(),
            domain: "rbtest".to_string(),
            dirs: vec![dir.to_path_buf()],
            language: language.map(str::to_string),
            single_quote,
            extquote,
        }
    }

    #[test]
    fn parses_both_byte_orders_plural_and_context_entries() {
        let entries: &[(&[u8], &[u8])] = &[
            HEADER,
            (b"hello", b"hallo"),
            (b"file\0files", b"Datei\0Dateien"),
            (b"ctx\x04hello", b"WRONG"),
        ];
        for big_endian in [false, true] {
            let catalog = Catalog::parse(&build_mo(entries, big_endian)).expect("valid catalog");
            assert_eq!(catalog.lookup("hello").as_deref(), Some("hallo"));
            // dgettext's strcmp: a plural entry answers to its singular
            // msgid with msgstr[0]; the plural msgid itself is no key.
            assert_eq!(catalog.lookup("file").as_deref(), Some("Datei"));
            assert_eq!(catalog.lookup("files"), None);
            // A context entry never matches the plain msgid.
            assert_eq!(catalog.lookup("ctx\u{4}hello").as_deref(), Some("WRONG"));
            assert_eq!(catalog.lookup("missing"), None);
            assert_eq!(catalog.lookup(""), None);
        }
    }

    #[test]
    fn rejects_malformed_catalogs() {
        let good = build_mo(&[HEADER, (b"a", b"b")], false);
        assert!(Catalog::parse(&good).is_some());
        assert!(
            Catalog::parse(&good[..good.len() - 1]).is_none(),
            "truncated"
        );
        let mut bad_magic = good.clone();
        bad_magic[0] ^= 0xff;
        assert!(Catalog::parse(&bad_magic).is_none());
        let mut bad_revision = good.clone();
        bad_revision[4..8].copy_from_slice(&0x0002_0000u32.to_le_bytes());
        assert!(Catalog::parse(&bad_revision).is_none());
        let mut minor_revision = good;
        minor_revision[4..8].copy_from_slice(&0x0001_0001u32.to_le_bytes());
        assert!(Catalog::parse(&minor_revision).is_some());
        assert!(Catalog::parse(b"").is_none());
    }

    #[test]
    fn latin1_catalogs_decode_to_characters() {
        let catalog = Catalog::parse(&build_mo(
            &[
                (b"", b"Content-Type: text/plain; charset=ISO-8859-1\n"),
                (b"size", b"gr\xf6\xdfe"),
            ],
            false,
        ))
        .unwrap();
        assert_eq!(catalog.lookup("size").as_deref(), Some("gr\u{f6}\u{df}e"));
    }

    #[test]
    fn variants_follow_glibc_order() {
        assert_eq!(
            locale_variants("de_DE.UTF-8"),
            [
                "de_DE.UTF-8",
                "de_DE.utf8",
                "de_DE",
                "de.UTF-8",
                "de.utf8",
                "de"
            ]
        );
        assert_eq!(
            locale_variants("de_DE.utf8"),
            ["de_DE.utf8", "de_DE", "de.utf8", "de"]
        );
        assert_eq!(
            locale_variants("sr_RS@latin"),
            ["sr_RS@latin", "sr@latin", "sr_RS", "sr"]
        );
        assert_eq!(locale_variants("de"), ["de"]);
        assert_eq!(locale_variants("_odd"), ["_odd"]);
        assert_eq!(normalize_codeset("ISO-8859-1"), "iso88591");
        assert_eq!(normalize_codeset("8859-1"), "iso88591");
        assert_eq!(normalize_codeset("UTF-8"), "utf8");
    }

    #[test]
    fn c_family_locales_never_translate() {
        for name in ["", "C", "POSIX", "C.UTF-8", "C.utf8", "POSIX.UTF-8"] {
            assert!(is_c_family_locale(name), "{name}");
            assert!(!messages_locale_translates(name), "{name}");
        }
        assert!(!is_c_family_locale("de_DE.UTF-8"));
        assert!(!is_c_family_locale("Ca_ES"));
    }

    #[test]
    fn search_walks_variants_successors_and_language() {
        let dir = scratch_dir("search");
        install_catalog(
            &dir,
            "de_DE",
            "rbtest",
            &[HEADER, (b"hello", b"hello-de_DE")],
        );
        install_catalog(
            &dir,
            "de",
            "rbtest",
            &[
                HEADER,
                (b"hello", b"hallo"),
                (b"utf", "gr\u{f6}\u{df}e".as_bytes()),
            ],
        );
        install_catalog(&dir, "en", "rbtest", &[HEADER, (b"only-en", b"nur-en")]);

        let german = context("de_DE.UTF-8", &dir, None, false, true);
        // The most specific existing catalog wins...
        assert_eq!(german.translate("hello").as_deref(), Some("hello-de_DE"));
        // ...and a msgid it lacks is looked up in the successors.
        assert_eq!(german.translate("utf").as_deref(), Some("gr\u{f6}\u{df}e"));
        assert_eq!(german.translate("only-en"), None);
        assert_eq!(german.translate(""), None);

        // LANGUAGE replaces the locale as the priority list.
        let listed = context("en_US.UTF-8", &dir, Some("fr:de_AT:de"), false, true);
        assert_eq!(listed.translate("hello").as_deref(), Some("hallo"));
        assert_eq!(listed.translate("only-en"), None);
        // A C entry ends the search.
        let stopped = context("en_US.UTF-8", &dir, Some("C:de"), false, true);
        assert_eq!(stopped.translate("hello"), None);
        // An empty LANGUAGE falls back to the locale.
        let empty = context("en_US.UTF-8", &dir, Some(""), false, true);
        assert_eq!(empty.translate("only-en").as_deref(), Some("nur-en"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn rewrite_fixture(single_quote: bool, extquote: bool) -> (PathBuf, TranslationContext) {
        let dir = scratch_dir(if single_quote {
            "rewrite-sq"
        } else {
            "rewrite"
        });
        install_catalog(
            &dir,
            "de",
            "rbtest",
            &[
                HEADER,
                (b"hello", b"hallo"),
                (b"greet $name", b"gruss $name"),
                (b"sq", b"it's"),
                (b"same", b"same"),
                (b"esc \\\"x\\\"", b"ESC \\\"x\\\""),
            ],
        );
        let context = context("de_DE.UTF-8", &dir, None, single_quote, extquote);
        (dir, context)
    }

    #[test]
    fn rewrite_follows_reader_recognition() {
        let (dir, ctx) = rewrite_fixture(false, true);
        let rewrite = |raw: &str| rewrite_locale_strings(raw, &ctx);
        assert_eq!(rewrite("$\"hello\"").as_deref(), Some("\"hallo\""));
        assert_eq!(
            rewrite("pre$\"hello\"post").as_deref(),
            Some("pre\"hallo\"post")
        );
        assert_eq!(
            rewrite("x=$\"greet $name\"").as_deref(),
            Some("x=\"gruss $name\"")
        );
        // The msgid is the raw text between the quotes, escapes included.
        assert_eq!(
            rewrite("$\"esc \\\"x\\\"\"").as_deref(),
            Some("\"ESC \\\"x\\\"\"")
        );
        // Not locale strings: quoted, escaped, ANSI-C, untranslated, same.
        assert_eq!(rewrite("'$\"hello\"'"), None);
        assert_eq!(rewrite("\"$\"hello\"\""), None);
        assert_eq!(rewrite("\\$\"hello\""), None);
        assert_eq!(rewrite("$'$\"hello\"'"), None);
        assert_eq!(rewrite("$\"missing\""), None);
        assert_eq!(rewrite("$\"same\""), None);
        assert_eq!(rewrite("$\"hello"), None, "unterminated");
        // Command substitutions are translated when they are read for
        // execution, not as part of the enclosing word.
        assert_eq!(rewrite("$(echo $\"hello\")"), None);
        assert_eq!(rewrite("`echo $\"hello\"`"), None);
        // `${...}` bodies: unquoted always, double-quoted under extquote.
        assert_eq!(
            rewrite("${u:-$\"hello\"}").as_deref(),
            Some("${u:-\"hallo\"}")
        );
        assert_eq!(
            rewrite("\"${u:-$\"hello\"}\"").as_deref(),
            Some("\"${u:-\"hallo\"}\"")
        );
        // Two strings in one word.
        assert_eq!(
            rewrite("$\"hello\"-$\"sq\"").as_deref(),
            Some("\"hallo\"-\"it's\"")
        );
        let _ = std::fs::remove_dir_all(&dir);

        let (dir, no_extquote) = rewrite_fixture(false, false);
        assert_eq!(
            rewrite_locale_strings("\"${u:-$\"hello\"}\"", &no_extquote),
            None
        );
        assert_eq!(
            rewrite_locale_strings("${u:-$\"hello\"}", &no_extquote).as_deref(),
            Some("${u:-\"hallo\"}")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn noexpand_translation_quoting_forms() {
        // GNU 5.3 probe 12: every form below prints `gruss $name`.
        let (dir, ctx) = rewrite_fixture(true, true);
        let rewrite = |raw: &str| rewrite_locale_strings(raw, &ctx);
        assert_eq!(
            rewrite("$\"greet $name\"").as_deref(),
            Some("'gruss $name'")
        );
        assert_eq!(rewrite("$\"sq\"").as_deref(), Some("'it'\\''s'"));
        assert_eq!(
            rewrite("${u:-$\"greet $name\"}").as_deref(),
            Some("${u:-'gruss $name'}")
        );
        assert_eq!(
            rewrite("\"${u:-$\"greet $name\"}\"").as_deref(),
            Some("\"${u:-gruss \\$name}\"")
        );
        assert_eq!(
            rewrite("\"${name/World/$\"greet $name\"}\"").as_deref(),
            Some("\"${name/World/'gruss $name'}\"")
        );
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(sh_single_quote("'"), "\\'");
        assert_eq!(
            backslash_quote_for_double_quotes("a\"$`\\b"),
            "a\\\"\\$\\`\\\\b"
        );
    }

    #[test]
    fn reader_context_guards_nest() {
        assert_eq!(installed_reader_context(), None);
        let dir = scratch_dir("guard");
        let active = Arc::new(context("de_DE.UTF-8", &dir, None, false, true));
        {
            let _outer = ReaderContextGuard::install(Some(Arc::clone(&active)));
            assert_eq!(installed_reader_context(), Some(Some(Arc::clone(&active))));
            {
                let _inner = ReaderContextGuard::install(None);
                assert_eq!(installed_reader_context(), Some(None));
            }
            assert_eq!(installed_reader_context(), Some(Some(Arc::clone(&active))));
        }
        assert_eq!(installed_reader_context(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
