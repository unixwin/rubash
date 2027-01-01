mod char_ops;
mod collate;
mod dump_strings;
#[allow(unused_imports)]
use char_ops::*;
pub use char_ops::{
    byte_count, char_count, decimal_point, decode_utf8_char, effective_length, is_printable,
    is_utf8_start, multibyte_char_count, multibyte_char_offsets, simple_case_lower,
    simple_case_upper, simple_lowercase, simple_uppercase,
};
#[allow(unused_imports)]
pub(crate) use char_ops::{
    is_glibc_blank, is_glibc_cntrl, is_glibc_space, is_non_ascii_nd, non_ascii_nd_class_items,
    utf8_posix_class_matches,
};
pub use collate::{
    collation_is_c, sort_collated, sort_collated_reverse, strcoll, strcoll_posixcmp,
};
#[cfg(test)]
use collate::{host_collate_name, platform_collate};
pub use dump_strings::{collect_locale_strings, render_locale_string_dump};

/// Locale subsystem for GNU bash compatibility.
///
/// GNU bash calls setlocale() and derives its character semantics from
/// MB_CUR_MAX: in a UTF-8 locale one character is one multibyte sequence,
/// while a locale that setlocale() cannot activate falls back to the C
/// locale, where every byte is one character (variables.c:1466-1490,
/// lib/sh/utf8.c:167-184).
///
/// Unlike GNU bash, which calls setlocale() at startup only, rubash checks
/// the environment dynamically on each call since LC_ALL is often set within
/// scripts after startup.
use std::cell::RefCell;
use std::hash::BuildHasher;

// Override for the locale the ANSI-C `\u`/`\U` decoder sees (rubash#353).
//
// GNU decodes `$'...'` when the READER pulls the enclosing command list
// (parse.y:5560 ansiexpand inside read_token_word), so the locale that
// gates the decoder (lib/sh/strtrans.c:161-181 -> unicode.c:239 u32cconv,
// non-UTF-8 fallback u32tocesc `\u%04X`/`\U%08X`) is the one in effect at
// that READ time — for a sequential script, the locale after all earlier
// top-level lists executed. Rubash lexes the whole file upfront, so the
// executor re-derives u-bearing words under their line's read-time locale
// (recorded per source line at each top-level command start). During that
// re-derivation this thread-local override carries the recorded locale
// into the otherwise env-derived `locale_name()` the decoder consults;
// outside a re-derivation there is no override and the decoder sees the
// live environment exactly as before.
thread_local! {
    static ANSI_LEX_LOCALE_OVERRIDE: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// RAII guard for [`ANSI_LEX_LOCALE_OVERRIDE`]: on drop it restores the
/// value the override held on entry (an outer pin, or none) instead of
/// clearing the slot, so nested pins compose — an inner re-derivation
/// must not erase the outer line's read-time locale.
struct AnsiLexLocaleGuard {
    previous: Option<String>,
}

impl AnsiLexLocaleGuard {
    fn new(locale: &str) -> Self {
        let previous = ANSI_LEX_LOCALE_OVERRIDE
            .try_with(|cell| {
                cell.try_borrow_mut()
                    .ok()
                    .and_then(|mut slot| slot.replace(locale.to_string()))
            })
            .ok()
            .flatten();
        AnsiLexLocaleGuard { previous }
    }
}

impl Drop for AnsiLexLocaleGuard {
    fn drop(&mut self) {
        let previous = self.previous.take();
        let _ = ANSI_LEX_LOCALE_OVERRIDE.try_with(|cell| {
            if let Ok(mut slot) = cell.try_borrow_mut() {
                *slot = previous;
            }
        });
    }
}

/// Run `f` with the ANSI-C decoder locale pinned to `locale` (the
/// read-time locale recorded for the word's source line).
pub fn with_ansi_lex_locale<T>(locale: &str, f: impl FnOnce() -> T) -> T {
    let _guard = AnsiLexLocaleGuard::new(locale);
    f()
}

/// The locale name the ANSI-C decoder must use: the re-derivation override
/// when one is active, the live environment otherwise.
pub fn ansi_lex_locale_name() -> String {
    ANSI_LEX_LOCALE_OVERRIDE
        .try_with(|cell| cell.try_borrow().ok().and_then(|slot| slot.clone()))
        .ok()
        .flatten()
        .unwrap_or_else(locale_name)
}

/// The active encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Ascii,
    Utf8,
}

/// The locale variable family whose values decide the shell's locale
/// categories, in one fixed slot order for the thread-local tables below.
const LOCALE_VAR_NAMES: [&str; 7] = [
    "LC_ALL",
    "LC_CTYPE",
    "LC_COLLATE",
    "LC_MESSAGES",
    "LC_NUMERIC",
    "LC_TIME",
    "LANG",
];

pub(crate) type LocaleVarTable = [Option<String>; 7];

fn locale_var_index(name: &str) -> Option<usize> {
    LOCALE_VAR_NAMES
        .iter()
        .position(|candidate| *candidate == name)
}

fn locale_table_from_vars<S: BuildHasher>(
    env_vars: &std::collections::HashMap<String, String, S>,
) -> LocaleVarTable {
    std::array::from_fn(|index| env_vars.get(LOCALE_VAR_NAMES[index]).cloned())
}

// The locale name of the shell whose builtin is currently executing,
// resolved from its VARIABLE table rather than the process environment.
// GNU's sv_lc* watchers (variables.c:4283-4350) make a plain (unexported)
// `LC_ALL=C` assignment change the shell's own locale semantics at once;
// rubash only syncs the calling thread's locale table on `export`, so
// executor-side builtin dispatch installs this override from env_vars for the
// duration of the builtin (rubash#1488: `LC_ALL=C; echo -e '\u00e9'` must see
// the C locale inside echo even though LC_ALL was never exported).
thread_local! {
    static SHELL_LOCALE_OVERRIDE: RefCell<Option<String>> = const { RefCell::new(None) };
    /// The LC_NUMERIC category's name from the same variable table.
    /// GNU resolves each category on its own chain (locale.c:345
    /// get_locale_var: LC_ALL > LC_<category> > LANG), so the numeric
    /// face (printf's decimal point) cannot ride the LC_CTYPE-flavoured
    /// resolution above: LC_ALL > LC_NUMERIC > LANG gets its own slot
    /// (rubash#2979).
    static SHELL_NUMERIC_LOCALE_OVERRIDE: RefCell<Option<String>> = const { RefCell::new(None) };
    /// The complete locale-variable overlay behind the two resolved names
    /// above. Category readers consult this table directly so an unset slot
    /// in the executing shell does not resurrect a stale process-env value.
    static SHELL_LOCALE_TABLE_OVERRIDE: RefCell<Option<LocaleVarTable>> =
        const { RefCell::new(None) };
}

thread_local! {
    /// The calling thread's synchronized locale-variable table. `None` means
    /// this thread has no session synchronization yet and readers use the
    /// inherited process environment; inside `Some`, a `None` slot is a real
    /// unset in that session and must not fall back to the process copy.
    static THREAD_LOCALE_VARS: RefCell<Option<LocaleVarTable>> = const { RefCell::new(None) };
}

/// RAII guard installing [`SHELL_LOCALE_OVERRIDE`] from a variable table.
///
/// On drop the guard restores the override it found on entry (an outer
/// guard's value, or none) instead of clearing the slot, so nested
/// builtin dispatch keeps the outer builtin's variable-table locale
/// when the inner builtin returns.
pub struct ShellLocaleGuard {
    previous: Option<String>,
    previous_numeric: Option<String>,
    previous_table: Option<LocaleVarTable>,
}

impl ShellLocaleGuard {
    pub fn new<S: BuildHasher>(env_vars: &std::collections::HashMap<String, String, S>) -> Self {
        let previous = SHELL_LOCALE_OVERRIDE
            .try_with(|cell| {
                cell.try_borrow_mut()
                    .ok()
                    .and_then(|mut slot| slot.replace(locale_name_from_vars(env_vars)))
            })
            .ok()
            .flatten();
        let previous_numeric = SHELL_NUMERIC_LOCALE_OVERRIDE
            .try_with(|cell| {
                cell.try_borrow_mut()
                    .ok()
                    .and_then(|mut slot| slot.replace(locale_numeric_name_from_vars(env_vars)))
            })
            .ok()
            .flatten();
        let previous_table = SHELL_LOCALE_TABLE_OVERRIDE
            .try_with(|cell| {
                cell.try_borrow_mut()
                    .ok()
                    .and_then(|mut slot| slot.replace(locale_table_from_vars(env_vars)))
            })
            .ok()
            .flatten();
        ShellLocaleGuard {
            previous,
            previous_numeric,
            previous_table,
        }
    }
}

impl Drop for ShellLocaleGuard {
    fn drop(&mut self) {
        let previous = self.previous.take();
        let _ = SHELL_LOCALE_OVERRIDE.try_with(|cell| {
            if let Ok(mut slot) = cell.try_borrow_mut() {
                *slot = previous;
            }
        });
        let previous_numeric = self.previous_numeric.take();
        let _ = SHELL_NUMERIC_LOCALE_OVERRIDE.try_with(|cell| {
            if let Ok(mut slot) = cell.try_borrow_mut() {
                *slot = previous_numeric;
            }
        });
        let previous_table = self.previous_table.take();
        let _ = SHELL_LOCALE_TABLE_OVERRIDE.try_with(|cell| {
            if let Ok(mut slot) = cell.try_borrow_mut() {
                *slot = previous_table;
            }
        });
    }
}

/// The LC_NUMERIC category name from a variable table: LC_ALL >
/// LC_NUMERIC > LANG, empty values skipped (GNU locale.c:345
/// get_locale_var's chain for the numeric category).
fn locale_numeric_name_from_vars<S: BuildHasher>(
    env_vars: &std::collections::HashMap<String, String, S>,
) -> String {
    for name in ["LC_ALL", "LC_NUMERIC", "LANG"] {
        if let Some(value) = env_vars.get(name) {
            if !value.is_empty() {
                return value.clone();
            }
        }
    }
    String::new()
}

/// Read one locale variable through this thread's effective locale layers:
/// first a builtin dispatch guard's complete variable-table overlay, then the
/// table installed by [`sync_process_locale`] on this thread, and only when no
/// synchronized table exists the running session's environment view (its
/// recorded locale assignments over the inherited process block —
/// rubash#4205: no longer a process-env mirror another session could
/// overwrite). Inside either table a missing slot means the variable is unset
/// in that shell; it never falls through to a stale lower-layer value.
fn read_effective_locale_var(name: &str) -> String {
    let Some(index) = locale_var_index(name) else {
        return crate::executor::session_env::active_session_env_var(name).unwrap_or_default();
    };
    if let Some(slot) = SHELL_LOCALE_TABLE_OVERRIDE
        .try_with(|cell| {
            cell.try_borrow()
                .ok()
                .and_then(|slot| slot.as_ref().map(|table| table[index].clone()))
        })
        .ok()
        .flatten()
    {
        return slot.unwrap_or_default();
    }
    if let Some(slot) = THREAD_LOCALE_VARS
        .try_with(|cell| {
            cell.try_borrow()
                .ok()
                .and_then(|slot| slot.as_ref().map(|table| table[index].clone()))
        })
        .ok()
        .flatten()
    {
        return slot.unwrap_or_default();
    }
    crate::executor::session_env::active_session_env_var(name).unwrap_or_default()
}

/// The LC_NUMERIC category name a running builtin should observe: the
/// executing shell's variable-table resolution when a guard is
/// installed, the thread's effective locale variables (same chain) otherwise.
pub(crate) fn active_numeric_locale_name() -> String {
    match SHELL_NUMERIC_LOCALE_OVERRIDE
        .try_with(|cell| cell.try_borrow().ok().and_then(|slot| slot.clone()))
        .ok()
        .flatten()
    {
        Some(name) => name,
        None => {
            let locale_all = read_effective_locale_var("LC_ALL");
            let numeric = read_effective_locale_var("LC_NUMERIC");
            if !locale_all.is_empty() {
                locale_all
            } else if !numeric.is_empty() {
                numeric
            } else {
                read_effective_locale_var("LANG")
            }
        }
    }
}

/// The multibyte decision against the ACTIVE locale name — the
/// guard-aware counterpart of [`is_multi_byte`]: a builtin executing
/// under a [`ShellLocaleGuard`] observes the shell's variable-table
/// locale, exactly as the printf character-constant face does
/// (rubash#2965/#2979). Outside a guard this is [`is_multi_byte`].
pub(crate) fn is_multi_byte_active() -> bool {
    locale_name_selects_utf8(&active_locale_name())
}

/// Locale name from a variable table: LC_ALL > LC_CTYPE > LC_MESSAGES >
/// LANG, empty values skipped (same precedence as [`locale_name`]).
pub fn locale_name_from_vars<S: BuildHasher>(
    env_vars: &std::collections::HashMap<String, String, S>,
) -> String {
    for name in ["LC_ALL", "LC_CTYPE", "LC_MESSAGES", "LANG"] {
        if let Some(value) = env_vars.get(name) {
            if !value.is_empty() {
                return value.clone();
            }
        }
    }
    String::new()
}

/// The locale name a running builtin should observe: the executing
/// shell's variable-table locale when a guard is installed, this thread's
/// effective locale variables otherwise.
pub fn active_locale_name() -> String {
    SHELL_LOCALE_OVERRIDE
        .try_with(|cell| cell.try_borrow().ok().and_then(|slot| slot.clone()))
        .ok()
        .flatten()
        .unwrap_or_else(locale_name)
}

/// Get the active locale name from this thread's effective locale variables.
/// Priority: LC_ALL > LC_CTYPE > LC_MESSAGES > LANG
pub fn locale_name() -> String {
    let locale_all = read_effective_locale_var("LC_ALL");
    let locale_ctype = read_effective_locale_var("LC_CTYPE");
    let locale_messages = read_effective_locale_var("LC_MESSAGES");
    let lang = read_effective_locale_var("LANG");

    if !locale_all.is_empty() {
        locale_all
    } else if !locale_ctype.is_empty() {
        locale_ctype
    } else if !locale_messages.is_empty() {
        locale_messages
    } else {
        lang
    }
}

/// Whether multibyte (UTF-8) character semantics are in effect, i.e. whether
/// the locale named by the environment is actually active. The decision
/// itself lives in [`locale_name_selects_utf8`]; this is its form for the
/// live process environment.
pub fn is_utf8() -> bool {
    locale_name_selects_utf8(&locale_name())
}

/// The single locale decision shared by every character-semantics gate:
/// the `${#var}` length face ([`is_utf8`]/[`is_multi_byte`]) and the
/// `\u`/`\U` decoder faces (the ANSI-C lexer in `lexer/ansi.rs`, `echo -e`
/// in `builtins/echo.rs`, printf's format walker) all ask this one
/// question of the locale name in effect on their own read path.
///
/// GNU bash resolves the locale at startup with setlocale(LC_ALL, "")
/// (locale.c set_default_locale, called from shell.c), so with NO locale
/// variable set — or every one of them empty — the C locale is in effect
/// and character semantics are byte semantics: an empty name NEVER
/// selects UTF-8 (rubash#1622 fixed that default on the length face;
/// rubash#1837 removed the opposite default the decoder gates still
/// kept, under which `$'\uE301'` decoded to a 3-byte character while
/// `${#x}` counted those bytes one by one in the same environment).
/// `C`/`POSIX` and any named single-byte locale (ru_RU.CP1251,
/// en_US.ISO-8859-1, ...) likewise select byte semantics. A UTF-8-named
/// locale selects UTF-8 only when the C library can activate it;
/// otherwise GNU bash - and rubash - fall back to the C locale, which is
/// what makes `${#var}` count bytes on a machine that does not have
/// `en_US.UTF-8` compiled in (intl1.sub: 31/30 for a 15-character
/// Cyrillic word, not 16/15).
pub fn locale_name_selects_utf8(name: &str) -> bool {
    if name.is_empty() {
        return false;
    }
    let lower = name.to_lowercase();
    if lower == "c" || lower == "posix" {
        return false;
    }
    if !is_utf8_locale_name(name) {
        // locale.c set_locale_var is STATEFUL: a setlocale() failure
        // leaves the previously effective locale in force — an
        // un-activatable non-UTF-8 name (zh_TW.big5 on a box without
        // the big5 archive) does NOT switch semantics to bytes; the
        // still-effective locale decides ($'\u3b1' still decodes to
        // α under a surviving UTF-8 locale — glob2.sub). Only a name
        // the C library actually activates imposes its own charset.
        if !locale_activatable(name) {
            return effective_locale_selects_utf8();
        }
        return false;
    }
    // Same stateful fallback for an un-activatable UTF-8 name:
    // setlocale() failing keeps the previous locale, which may itself
    // be UTF-8 — only then does UTF-8 stay selected.
    utf8_locale_active(name) || effective_locale_selects_utf8()
}

/// Whether the C library can activate `name` at all. Same probe as
/// `utf8_locale_active`'s setlocale attempt, generalized past the
/// UTF-8-name callers: setlocale returns NULL for a name with no
/// compiled archive, and the previous locale survives — the fact this
/// predicate exists to expose.
#[cfg(unix)]
fn locale_activatable(name: &str) -> bool {
    probe_utf8_locale(name)
}

#[cfg(not(unix))]
fn locale_activatable(_name: &str) -> bool {
    // The Windows CRT has no compiled locale archive to reject a name
    // (see utf8_locale_active).
    true
}

/// The charset of the locale the C library currently has in force —
/// what a failed setlocale attempt leaves behind (nl_langinfo CODESET).
/// Android's libc crate exposes neither nl_langinfo nor CODESET, so it
/// keeps the requested-name model like the non-Unix fallback.
#[cfg(all(unix, not(target_os = "android")))]
fn effective_locale_selects_utf8() -> bool {
    unsafe {
        let codeset = libc::nl_langinfo(libc::CODESET);
        if codeset.is_null() {
            return false;
        }
        std::ffi::CStr::from_ptr(codeset).to_string_lossy() == "UTF-8"
    }
}

#[cfg(any(not(unix), target_os = "android"))]
fn effective_locale_selects_utf8() -> bool {
    // Windows keeps the requested-name model (utf8_locale_active);
    // Android has no nl_langinfo binding in the libc crate.
    false
}

/// GNU/MBCS view of the same decision: multibyte mode is on when
/// MB_CUR_MAX > 1.
pub fn is_multi_byte() -> bool {
    is_utf8()
}

/// Whether the locale name names a UTF-8 charset, regardless of availability.
pub fn is_utf8_locale_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    lower.contains("utf-8") || lower.contains("utf8")
}

/// Report whether the currently requested locale is active.
///
/// GNU bash warns once per failed setlocale() (variables.c:1476-1488) and
/// then keeps using single-byte semantics; rubash mirrors the semantics and
/// leaves diagnostic emission to the caller.
pub fn locale_request_active() -> bool {
    let name = locale_name();
    if name.is_empty() {
        return true;
    }
    !is_utf8_locale_name(&name) || utf8_locale_active(&name)
}

/// The locale variable family GNU binds to sv_locale (variables.c:5800
/// special_vars table -> variables.c:6272 sv_locale).
pub fn is_locale_family_name(name: &str) -> bool {
    matches!(
        name,
        "LANG" | "LC_ALL" | "LC_COLLATE" | "LC_CTYPE" | "LC_MESSAGES" | "LC_NUMERIC" | "LC_TIME"
    )
}

/// The scalar projection of a stored binding, exactly what GNU
/// get_string_value (variables.c:2495) hands sv_locale: it reads
/// through get_variable_value (variables.c:2473), where an indexed
/// array projects to element 0, an assoc to its "0" key, and anything
/// else to the stored value itself. The store map holds arrays in
/// compound storage form (`\x1d([0]="C")`), so every value the
/// sv_locale mirror reads must pass through here — feeding the raw
/// storage string to setlocale and into the warning text was
/// rubash#3065. The projection primitives are the scalar read path's
/// own (Executor::scalar_parameter_value uses the same pair).
#[cfg(unix)]
fn stored_scalar_value(env_vars: &crate::shell::var_table::VarTable, name: &str) -> Option<String> {
    let value = env_vars.get(name)?;
    let attrs = env_vars.attr_of(name);
    if attrs.assoc {
        crate::executor::assoc_value_at(value, "0")
    } else if attrs.array {
        crate::executor::array_value_at(value, 0)
    } else {
        Some(value.clone())
    }
}

/// POSIX category precedence (locale.c:343 get_locale_var): LC_ALL wins,
/// then the category's own variable, then LANG, then "" (the
/// environment-default locale). Each candidate is read through the
/// scalar projection (GNU get_locale_var reads stored bindings the
/// same get_string_value way sv_locale does).
#[cfg(unix)]
fn get_locale_var(var: &str, env_vars: &crate::shell::var_table::VarTable) -> String {
    let nonempty =
        |name: &str| stored_scalar_value(env_vars, name).filter(|value| !value.is_empty());
    nonempty("LC_ALL")
        .or_else(|| nonempty(var))
        .or_else(|| nonempty("LANG"))
        .unwrap_or_default()
}

#[cfg(unix)]
fn category_constant(var: &str) -> Option<libc::c_int> {
    Some(match var {
        "LC_ALL" => libc::LC_ALL,
        "LC_COLLATE" => libc::LC_COLLATE,
        "LC_CTYPE" => libc::LC_CTYPE,
        "LC_MESSAGES" => libc::LC_MESSAGES,
        "LC_NUMERIC" => libc::LC_NUMERIC,
        "LC_TIME" => libc::LC_TIME,
        _ => return None,
    })
}

/// Address of the calling thread's errno cell — the storage behind
/// C's `errno` lvalue, which GNU clears before the setlocale call and
/// reads after it (locale.c:191, in set_locale_var). The accessor's
/// spelling is libc-specific: glibc and musl call it
/// `__errno_location`, Darwin and FreeBSD call it `__error`, and
/// Android's bionic calls it `__errno`. The fallthrough keeps the
/// glibc spelling, which the remaining Unix libcs in the libc crate
/// (DragonFly, emscripten, Fuchsia, ...) also use.
#[cfg(all(
    unix,
    not(any(
        target_os = "android",
        target_os = "macos",
        target_os = "ios",
        target_os = "tvos",
        target_os = "watchos",
        target_os = "visionos",
        target_os = "freebsd"
    ))
))]
fn errno_location() -> *mut libc::c_int {
    unsafe { libc::__errno_location() }
}

#[cfg(all(
    unix,
    any(
        target_os = "macos",
        target_os = "ios",
        target_os = "tvos",
        target_os = "watchos",
        target_os = "visionos",
        target_os = "freebsd"
    )
))]
fn errno_location() -> *mut libc::c_int {
    unsafe { libc::__error() }
}

#[cfg(all(unix, target_os = "android"))]
fn errno_location() -> *mut libc::c_int {
    unsafe { libc::__errno() }
}

/// One real setlocale attempt, mirroring GNU locale.c set_locale_var:
/// errno is cleared first (locale.c:191), and on failure the caller
/// reports `strerror(errno)` only when the call left errno set — glibc
/// sets ENOENT on the first failed lookup of a (category, name) pair
/// and leaves errno clear on repeat lookups it has already cached, so
/// the `: No such file or directory` suffix appears exactly on the
/// first failing bind of each name, as in GNU.
#[cfg(unix)]
fn attempt_setlocale(category: libc::c_int, name: &str) -> Result<(), Option<String>> {
    // rubash#4205: an empty name makes the C library read environ — fed
    // from the session view whenever that view differs from environ for
    // the locale family (see attempt_setlocale_from_session_view).
    if name.is_empty()
        && crate::executor::session_env::active_session_env_shadows(&LOCALE_VAR_NAMES)
    {
        return attempt_setlocale_from_session_view(category);
    }
    let Ok(c_name) = std::ffi::CString::new(name) else {
        return Err(None);
    };
    unsafe {
        *errno_location() = 0;
        let result = libc::setlocale(category, c_name.as_ptr());
        if !result.is_null() {
            return Ok(());
        }
        let errno = *errno_location();
        if errno == 0 {
            Err(None)
        } else {
            let message = std::ffi::CStr::from_ptr(libc::strerror(errno));
            Err(Some(message.to_string_lossy().into_owned()))
        }
    }
}
/// rubash#4205: setlocale's empty name ("") is resolved by the C library
/// from environ — LC_ALL, then the category's own LC_* variable, then
/// LANG, else "C" (empty values count as unset). GNU bash answers those
/// getenv() calls from its own variables (lib/sh/getenv.c:40-67), so a
/// script's locale assignments steer the resolution without the shell
/// ever editing environ. Rubash's locale-family assignments used to be
/// mirrored into environ for exactly this; they now live only in the
/// session's environment view, so the resolution reads the view, in the
/// C library's order. The composite (LC_ALL) applies LC_ALL-or-LANG to
/// every category first, then each category variable the view sets.
/// Only reached when the view differs from environ for the family
/// (`active_session_env_shadows`); otherwise "" goes to the library
/// untouched, as before.
#[cfg(unix)]
fn attempt_setlocale_from_session_view(category: libc::c_int) -> Result<(), Option<String>> {
    let view = |name: &str| {
        crate::executor::session_env::active_session_env_var(name).filter(|value| !value.is_empty())
    };
    let lc_all = view("LC_ALL");
    let base = lc_all
        .clone()
        .or_else(|| view("LANG"))
        .unwrap_or_else(|| "C".to_string());
    if category != libc::LC_ALL {
        let Some(category_name) = LOCALE_VAR_NAMES
            .iter()
            .copied()
            .find(|name| *name != "LC_ALL" && category_constant(name) == Some(category))
        else {
            return Err(None);
        };
        let resolved = lc_all.or_else(|| view(category_name)).unwrap_or(base);
        return attempt_setlocale(category, &resolved);
    }
    attempt_setlocale(libc::LC_ALL, &base)?;
    if lc_all.is_none() {
        for category_name in [
            "LC_CTYPE",
            "LC_COLLATE",
            "LC_MESSAGES",
            "LC_NUMERIC",
            "LC_TIME",
        ] {
            if let (Some(value), Some(constant)) =
                (view(category_name), category_constant(category_name))
            {
                attempt_setlocale(constant, &value)?;
            }
        }
    }
    Ok(())
}

/// locale.c reset_locale_vars: composite re-apply when LC_ALL is
/// empty — setlocale(LC_ALL, lang) then each category from its
/// precedence value. Never warns (the function has no diagnostic).
#[cfg(unix)]
fn reset_locale_vars_mirror(env_vars: &crate::shell::var_table::VarTable) {
    let lang = stored_scalar_value(env_vars, "LANG").unwrap_or_default();
    // locale.c reset_locale_vars returns at once when the composite
    // apply fails; the per-category applies never run.
    if attempt_setlocale(libc::LC_ALL, &lang).is_err() {
        return;
    }
    for category in [
        "LC_CTYPE",
        "LC_COLLATE",
        "LC_MESSAGES",
        "LC_NUMERIC",
        "LC_TIME",
    ] {
        if let Some(constant) = category_constant(category) {
            let _ = attempt_setlocale(constant, &get_locale_var(category, env_vars));
        }
    }
}

/// Mirror one locale-family bind the way GNU sv_locale does
/// (variables.c:6272 -> locale.c:185 set_locale_var / locale.c:313
/// set_lang), performing the same real setlocale call GNU performs
/// and returning the warning text (without the caller's diagnostic
/// prefix) when GNU would print one:
///
/// * `LC_ALL` non-empty: one setlocale(LC_ALL, value) attempt; failure
///   warns `setlocale: LC_ALL: cannot change locale (<value>)`.
/// * `LC_ALL` empty/unset: the silent reset path (no warning even
///   when a category value is bad).
/// * A category (LC_COLLATE/LC_CTYPE/LC_MESSAGES/LC_NUMERIC/LC_TIME):
///   attempted only while LC_ALL is empty, with the precedence value
///   from get_locale_var — so `LANG=bad` followed by `LC_CTYPE=` warns
///   about LC_CTYPE with LANG's value, exactly as locale.c:301 does.
/// * `LANG`: never warns (set_lang is silent); still runs the reset
///   so the process locale follows, like GNU.
///
/// `env_vars` must already hold the just-committed values (sv_locale
/// reads the stored binding via get_string_value — the scalar
/// projection of stored_scalar_value, never the raw compound storage
/// string of an array binding; rubash#3065).
pub fn locale_assignment_warning(
    var: &str,
    #[cfg_attr(not(unix), allow(unused_variables))] env_vars: &crate::shell::var_table::VarTable,
) -> Option<String> {
    if !is_locale_family_name(var) {
        return None;
    }
    // The Windows CRT has no compiled locale archive to reject a name,
    // so GNU's failing-setlocale warning has no counterpart there.
    #[cfg(not(unix))]
    {
        None
    }
    #[cfg(unix)]
    {
        let lc_all = stored_scalar_value(env_vars, "LC_ALL").unwrap_or_default();
        if var == "LC_ALL" {
            if lc_all.is_empty() {
                reset_locale_vars_mirror(env_vars);
                return None;
            }
            return match attempt_setlocale(libc::LC_ALL, &lc_all) {
                Ok(()) => None,
                Err(suffix) => Some(format!(
                    "setlocale: LC_ALL: cannot change locale ({lc_all}){}",
                    suffix.map(|text| format!(": {text}")).unwrap_or_default()
                )),
            };
        }
        if var == "LANG" {
            if lc_all.is_empty() {
                reset_locale_vars_mirror(env_vars);
            }
            return None;
        }
        // A category variable.
        if !lc_all.is_empty() {
            return None;
        }
        let applied = get_locale_var(var, env_vars);
        let constant = category_constant(var)?;
        match attempt_setlocale(constant, &applied) {
            Ok(()) => None,
            Err(suffix) => Some(format!(
                "setlocale: {var}: cannot change locale ({applied}){}",
                suffix.map(|text| format!(": {text}")).unwrap_or_default()
            )),
        }
    }
}

/// Sync the locale-category variables into the CALLING THREAD's locale table
/// so the dynamic `locale_name()` readers (is_utf8, decimal_point, ...)
/// observe assignments made inside the script. GNU variables.c installs
/// sv_lang / sv_lc* watchers that call setlocale(3) on every
/// LC_ALL/LC_CTYPE/LANG assignment (variables.c:4283-4350). Rubash keeps the
/// variable values themselves thread-local: one process may host concurrent
/// sessions on different threads, and process-env mutation is both a
/// cross-session race and unsafe on Unix. Unset names stay as empty slots so
/// the next-priority category inside the same table applies; they never fall
/// through to a stale process-environment value.
pub fn sync_process_locale<S: BuildHasher>(
    env_vars: &std::collections::HashMap<String, String, S>,
) {
    // rubash#1531: the full watcher family (GNU variables.c special_vars
    // binds every LC_* category plus LANG to sv_locale), not only the
    // collate/ctype subset the #1512 fix needed.
    let table = locale_table_from_vars(env_vars);
    let _ = THREAD_LOCALE_VARS.try_with(|cell| {
        if let Ok(mut slot) = cell.try_borrow_mut() {
            *slot = Some(table);
        }
    });
}

/// Keep an already synchronized thread table current when the executor's
/// assignment funnel commits one locale-family write or unset. The funnel
/// also records the write in the session's environment view (rubash#4205);
/// this hook only prevents a later plain assignment (for example `export
/// LC_ALL=C` followed by `LC_ALL=en_US.UTF-8`) from being hidden by the
/// snapshot taken at export time. Without a synchronized table there is
/// nothing to update: readers use the session-view fallback.
pub(crate) fn update_synced_thread_locale_var(name: &str, value: Option<&str>) {
    let Some(index) = locale_var_index(name) else {
        return;
    };
    let _ = THREAD_LOCALE_VARS.try_with(|cell| {
        if let Ok(mut slot) = cell.try_borrow_mut() {
            if let Some(table) = slot.as_mut() {
                table[index] = value.map(str::to_string);
            }
        }
    });
}

/// Snapshot the calling thread's synchronized locale table for an executor
/// construction. `None` means this thread currently reads the inherited
/// process environment.
pub(crate) fn snapshot_synced_thread_locale() -> Option<LocaleVarTable> {
    THREAD_LOCALE_VARS
        .try_with(|cell| cell.try_borrow().ok().and_then(|slot| slot.clone()))
        .ok()
        .flatten()
}

/// Restore a snapshot taken by [`snapshot_synced_thread_locale`]. Executor
/// drops use this instead of an unconditional clear: a fork-copy executor
/// (GNU execute_cmd.c:1576 execute_in_subshell / subst.c:7143
/// command_substitute) shares the host thread with its parent in rubash, so
/// clearing would erase the parent's table, while keeping the child's table
/// would leak the child's assignments into the parent.
///
/// Uses `try_with` / `try_borrow_mut` so an [`Executor`] (or `Session`) stored
/// inside a `thread_local!` can drop during TLS teardown after
/// [`THREAD_LOCALE_VARS`] has already been destroyed without panicking inside
/// `Drop` and aborting the process (rubash#4228).
pub(crate) fn restore_synced_thread_locale(snapshot: Option<LocaleVarTable>) {
    let _ = THREAD_LOCALE_VARS.try_with(|cell| {
        if let Ok(mut slot) = cell.try_borrow_mut() {
            *slot = snapshot;
        }
    });
}

/// Initialize locale state at shell startup, mirroring GNU shell.c's
/// startup sequence: set_default_locale (locale.c:85) applies
/// setlocale(LC_ALL, "") — the environment composite, silently — then
/// set_default_lang (locale.c set_default_lang) runs
/// set_locale_var("LC_ALL", <env value>), which is the one startup
/// bind that can warn (`<shell_name>: warning: setlocale: LC_ALL:
/// cannot change locale (<value>)`, no line number, and never the
/// strerror suffix: the priming composite attempt already consumed
/// the first-failure errno for the name), and set_lang applies LANG
/// silently. Invalid LANG or LC_* values in the startup environment
/// warn about nothing (rubash#1692).
pub fn init_locale() {
    #[cfg(unix)]
    {
        let _ = attempt_setlocale(libc::LC_ALL, "");
        // Process-environment values are never compound storage, so a
        // plain from_values table (no array marks) reads them raw —
        // the same values the previous HashMap form produced.
        let env = crate::shell::var_table::VarTable::from_values(
            crate::executor::env_helpers::process_env_pairs()
                .into_iter()
                .collect(),
        );
        if let Some(warning) = locale_assignment_warning("LC_ALL", &env) {
            let shell_name = std::env::args()
                .next()
                .unwrap_or_else(|| "rubash".to_string());
            eprintln!("{shell_name}: warning: {warning}");
        }
        let _ = locale_assignment_warning("LANG", &env);
    }
}

mod visible_text;
pub use visible_text::decode_to_visible_text;

#[cfg(test)]
mod tests;
