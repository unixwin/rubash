use super::*;

/// Non-ASCII decimal-digit (general category Nd) codepoint ranges.
/// glibc's C.UTF-8 `alpha` class admits Nd characters beyond ASCII
/// (measured against the oracle: Arabic-Indic, Devanagari, Thai and
/// fullwidth digits are all `alpha`), while its `digit`/`xdigit`
/// classes stay ASCII-only, and Rust's `char` predicates cannot
/// express the set (`is_numeric`/`is_alphanumeric` also admit No/Nl
/// characters like '²', which glibc keeps out of `alnum`). Generated
/// from the Unicode data tables; this is the single source both the
/// pattern matcher (predicate form, [`utf8_posix_class_matches`]) and
/// the `=~` class translator (regex-text form,
/// [`non_ascii_nd_class_items`]) draw from (rubash#1621).
pub(super) const NON_ASCII_ND_RANGES: &[(u32, u32)] = &[
    (0x0660, 0x0669),
    (0x06F0, 0x06F9),
    (0x07C0, 0x07C9),
    (0x0966, 0x096F),
    (0x09E6, 0x09EF),
    (0x0A66, 0x0A6F),
    (0x0AE6, 0x0AEF),
    (0x0B66, 0x0B6F),
    (0x0BE6, 0x0BEF),
    (0x0C66, 0x0C6F),
    (0x0CE6, 0x0CEF),
    (0x0D66, 0x0D6F),
    (0x0DE6, 0x0DEF),
    (0x0E50, 0x0E59),
    (0x0ED0, 0x0ED9),
    (0x0F20, 0x0F29),
    (0x1040, 0x1049),
    (0x1090, 0x1099),
    (0x17E0, 0x17E9),
    (0x1810, 0x1819),
    (0x1946, 0x194F),
    (0x19D0, 0x19D9),
    (0x1A80, 0x1A89),
    (0x1A90, 0x1A99),
    (0x1B50, 0x1B59),
    (0x1BB0, 0x1BB9),
    (0x1C40, 0x1C49),
    (0x1C50, 0x1C59),
    (0xA620, 0xA629),
    (0xA8D0, 0xA8D9),
    (0xA900, 0xA909),
    (0xA9D0, 0xA9D9),
    (0xA9F0, 0xA9F9),
    (0xAA50, 0xAA59),
    (0xABF0, 0xABF9),
    (0xFF10, 0xFF19),
    (0x104A0, 0x104A9),
    (0x10D30, 0x10D39),
    (0x11066, 0x1106F),
    (0x110F0, 0x110F9),
    (0x11136, 0x1113F),
    (0x111D0, 0x111D9),
    (0x112F0, 0x112F9),
    (0x11450, 0x11459),
    (0x114D0, 0x114D9),
    (0x11650, 0x11659),
    (0x116C0, 0x116C9),
    (0x11730, 0x11739),
    (0x118E0, 0x118E9),
    (0x11950, 0x11959),
    (0x11C50, 0x11C59),
    (0x11D50, 0x11D59),
    (0x11DA0, 0x11DA9),
    (0x11F50, 0x11F59),
    (0x16A60, 0x16A69),
    (0x16AC0, 0x16AC9),
    (0x16B50, 0x16B59),
    (0x1D7CE, 0x1D7FF),
    (0x1E140, 0x1E149),
    (0x1E2F0, 0x1E2F9),
    (0x1E4F0, 0x1E4F9),
    (0x1E950, 0x1E959),
    (0x1FBF0, 0x1FBF9),
];

/// Whether `ch` is a decimal digit (category Nd) outside ASCII.
pub(crate) fn is_non_ascii_nd(ch: char) -> bool {
    let cp = ch as u32;
    NON_ASCII_ND_RANGES
        .binary_search_by(|&(lo, hi)| {
            if cp < lo {
                std::cmp::Ordering::Greater
            } else if cp > hi {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

/// [`NON_ASCII_ND_RANGES`] rendered as regex character-class items,
/// for the `=~` bracket-class translator in executor::conditional.
pub(crate) fn non_ascii_nd_class_items() -> &'static str {
    static ITEMS: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ITEMS.get_or_init(|| {
        let mut out = String::new();
        for &(lo, hi) in NON_ASCII_ND_RANGES {
            if lo == hi {
                out.push_str(&format!("\\u{{{lo:x}}}"));
            } else {
                out.push_str(&format!("\\u{{{lo:x}}}-\\u{{{hi:x}}}"));
            }
        }
        out
    })
}

/// glibc C.UTF-8 `space` membership: the Unicode White_Space set MINUS
/// U+00A0 and U+202F, which glibc keeps in `print`/`graph`/`punct`
/// only (measured against the oracle, rubash#1621).
pub(crate) fn is_glibc_space(ch: char) -> bool {
    matches!(
        ch,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{205f}' | '\u{3000}'
    )
}

/// glibc C.UTF-8 `blank` membership: tab, space, and the space-class
/// members in category Zs (U+2028/U+2029 are `space` but not `blank`).
pub(crate) fn is_glibc_blank(ch: char) -> bool {
    matches!(
        ch,
        '\t' | ' ' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{205f}' | '\u{3000}'
    )
}

/// glibc C.UTF-8 `cntrl` membership: category Cc plus U+2028/U+2029,
/// which glibc counts as control (and therefore not `print`); other
/// format characters (Cf, e.g. U+00AD, U+200B) are `print` there.
pub(crate) fn is_glibc_cntrl(ch: char) -> bool {
    ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}')
}

/// POSIX character-class membership under a UTF-8 locale, following
/// glibc's C.UTF-8 tables — GNU resolves classes through
/// wctype/iswctype (lib/glob/smatch.c for the pattern matcher, the
/// regcomp tables for `=~`). Measured divergences from the naive
/// Unicode reading, all pinned by oracle probes (rubash#1621):
/// `digit`/`xdigit` are ASCII-only; `alpha` adds non-ASCII Nd;
/// `alnum` is `alpha` plus every Nd; `word` is `alnum` plus '_';
/// `print` is the complement of the cntrl table above, so unassigned
/// codepoints count as print — the one place the tables cannot be
/// reproduced exactly from Rust predicates.
pub(crate) fn utf8_posix_class_matches(class: &str, ch: char) -> bool {
    fn is_alpha(ch: char) -> bool {
        ch.is_alphabetic() || is_non_ascii_nd(ch)
    }
    fn is_alnum(ch: char) -> bool {
        is_alpha(ch) || ch.is_ascii_digit()
    }
    match class {
        "alpha" => is_alpha(ch),
        "alnum" => is_alnum(ch),
        "upper" => ch.is_uppercase(),
        "lower" => ch.is_lowercase(),
        "digit" => ch.is_ascii_digit(),
        "xdigit" => ch.is_ascii_hexdigit(),
        "ascii" => ch.is_ascii(),
        "cntrl" => is_glibc_cntrl(ch),
        "print" => !is_glibc_cntrl(ch),
        "graph" => !is_glibc_cntrl(ch) && !is_glibc_blank(ch),
        "punct" => !is_glibc_cntrl(ch) && !is_glibc_blank(ch) && !is_alnum(ch),
        "space" => is_glibc_space(ch),
        "blank" => is_glibc_blank(ch),
        "word" => is_alnum(ch) || ch == '_',
        _ => false,
    }
}

// Cached outcome of the locale activation probe, keyed by the locale name so
// that `LC_ALL=...` reassignment inside a script invalidates it.
thread_local! {
    static UTF8_ACTIVE_CACHE: RefCell<Option<(String, bool)>> = const { RefCell::new(None) };
}

#[cfg(unix)]
pub(super) fn utf8_locale_active(name: &str) -> bool {
    UTF8_ACTIVE_CACHE
        .try_with(|cache| {
            if let Ok(slot) = cache.try_borrow() {
                if let Some((seen, value)) = slot.as_ref() {
                    if seen == name {
                        return Some(*value);
                    }
                }
            }
            let value = probe_utf8_locale(name);
            if let Ok(mut slot) = cache.try_borrow_mut() {
                *slot = Some((name.to_string(), value));
            }
            Some(value)
        })
        .ok()
        .flatten()
        .unwrap_or_else(|| probe_utf8_locale(name))
}

#[cfg(unix)]
pub(super) fn probe_utf8_locale(name: &str) -> bool {
    let Ok(locale) = std::ffi::CString::new(name.to_string()) else {
        return false;
    };
    unsafe {
        // setlocale() returns NULL when the locale is not compiled in - the
        // same failure GNU bash reports as "warning: setlocale: LC_ALL:
        // cannot change locale (en_US.UTF-8)" and then degrades to
        // single-byte semantics for the rest of the process. The saved
        // pointer stays valid only until the next setlocale() call, so the
        // restore below is the immediate next call, as the man page requires.
        let saved = libc::setlocale(libc::LC_CTYPE, locale.as_ptr());
        if saved.is_null() {
            return false;
        }
        libc::setlocale(libc::LC_CTYPE, saved);
        true
    }
}

#[cfg(not(unix))]
pub(super) fn utf8_locale_active(_name: &str) -> bool {
    // The Windows CRT has no compiled locale archive to reject, so a UTF-8
    // locale name is active as requested.
    true
}

/// Count characters in a string (respects UTF-8 multi-byte sequences).
pub fn char_count(s: &str) -> usize {
    s.chars().count()
}

/// GNU lib/sh/casemod.c maps each character through the locale's
/// towupper/towlower — the SIMPLE (1:1) Unicode case mapping, never the
/// full mapping: `ß` has no simple uppercase and stays `ß`, the `ﬁ`
/// ligature stays, and U+0130 `İ` lowercases to plain `i` (its simple
/// mapping; the full mapping is `i` + combining dot above). Rust's
/// char::to_uppercase/to_lowercase produce FULL mappings, so keep the
/// result only when it is exactly one character (rubash#1063). In a
/// single-byte locale only ASCII letters map at all (glibc towupper in
/// the C locale), matching is_utf8()'s byte model.
#[inline]
pub(super) fn simple_case_upper_utf8(ch: char) -> char {
    if ch.is_ascii() {
        return ch.to_ascii_uppercase();
    }
    let mut mapped = ch.to_uppercase();
    match (mapped.next(), mapped.next()) {
        (Some(upper), None) => upper,
        _ => ch,
    }
}

#[inline]
pub(super) fn simple_case_lower_utf8(ch: char) -> char {
    if ch.is_ascii() {
        return ch.to_ascii_lowercase();
    }
    // U+0130: glibc towlower gives plain `i` (the simple mapping); the
    // Rust full mapping is `i` + U+0307 (rubash#1063).
    if ch == '\u{130}' {
        return 'i';
    }
    let mut mapped = ch.to_lowercase();
    match (mapped.next(), mapped.next()) {
        (Some(lower), None) => lower,
        _ => ch,
    }
}

pub fn simple_case_upper(ch: char) -> char {
    if ch.is_ascii() {
        return ch.to_ascii_uppercase();
    }
    if !is_utf8() {
        return ch;
    }
    simple_case_upper_utf8(ch)
}

/// Lowercase counterpart of [`simple_case_upper`].
pub fn simple_case_lower(ch: char) -> char {
    if ch.is_ascii() {
        return ch.to_ascii_lowercase();
    }
    if !is_utf8() {
        return ch;
    }
    simple_case_lower_utf8(ch)
}

/// Whole-string form of [`simple_case_upper`]: GNU sh_modcase
/// (lib/sh/casemod.c) maps each character through the locale's
/// towupper, so a bind-time case conversion (variables.c:2970-2986
/// make_variable_value) is a per-character simple mapping, never
/// Rust's `str::to_uppercase` full mapping (rubash#3790).
pub fn simple_uppercase(value: &str) -> String {
    if value.is_ascii() || !is_utf8() {
        return value.to_ascii_uppercase();
    }
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        out.push(simple_case_upper_utf8(ch));
    }
    out
}

/// Whole-string form of [`simple_case_lower`] (rubash#3790).
pub fn simple_lowercase(value: &str) -> String {
    if value.is_ascii() || !is_utf8() {
        return value.to_ascii_lowercase();
    }
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        out.push(simple_case_lower_utf8(ch));
    }
    out
}

/// Byte length of the character at the start of `bytes` under the C
/// library's UTF-8 `mbrlen` — the walk behind GNU `mbstrlen`
/// (lib/sh/shmbchar.c:56-79, itself behind MB_STRLEN at subst.c:8308
/// for `${#var}`) and `ADVANCE_CHAR` (include/shmbutil.h:114-147, behind
/// mb_substring at subst.c:9022 for `${var:off:len}`).
///
/// glibc's UTF-8 decoder accepts the pre-2003 range — sequences of up
/// to six bytes encoding up to U+7FFFFFFF — which is wider than Rust's
/// `str` UTF-8 (Unicode scalar values, four bytes max): the F5..=F7
/// four-byte leads, F4 with a second byte >= 0x90, and the five-byte
/// F8..=FB / six-byte FC..=FD forms all decode as ONE character
/// (rubash#4035; probed byte-for-byte against WSL GNU Bash 5.3.20 +
/// glibc mbrlen under LC_ALL=C.utf8). It still rejects overlong forms
/// (C0/C1 leads, E0 with second < 0xA0, F0 with second < 0x90, F8 with
/// second < 0x88, FC with second < 0x84), the surrogate band (ED with
/// second >= 0xA0), and lone continuation bytes; every rejected byte
/// is one character, matching MB_INVALIDCH -> clen = 1, and a sequence
/// truncated by the end of `bytes` fails the same way the terminating
/// NUL fails it for mbrlen.
pub(super) fn utf8_mblen(bytes: &[u8]) -> usize {
    debug_assert!(!bytes.is_empty());
    let b0 = bytes[0];
    if b0 < 0x80 {
        return 1;
    }
    // (sequence length, inclusive valid range for the second byte).
    // The second-byte floor encodes the non-overlong boundary: the
    // shortest form that reaches past what all shorter forms can
    // encode (3-byte >= U+0800, 4-byte >= U+10000, 5-byte >= U+200000,
    // 6-byte >= U+4000000); ED's ceiling excludes U+D800..=U+DFFF.
    let (len, second_lo, second_hi) = match b0 {
        0xC2..=0xDF => (2, 0x80, 0xBF),
        0xE0 => (3, 0xA0, 0xBF),
        0xE1..=0xEC | 0xEE..=0xEF => (3, 0x80, 0xBF),
        0xED => (3, 0x80, 0x9F),
        0xF0 => (4, 0x90, 0xBF),
        0xF1..=0xF7 => (4, 0x80, 0xBF),
        0xF8 => (5, 0x88, 0xBF),
        0xF9..=0xFB => (5, 0x80, 0xBF),
        0xFC => (6, 0x84, 0xBF),
        0xFD => (6, 0x80, 0xBF),
        // 0x80..=0xC1: lone continuation or overlong two-byte lead.
        // 0xFE..=0xFF: never a UTF-8 lead byte.
        _ => return 1,
    };
    if bytes.len() < len || !(second_lo..=second_hi).contains(&bytes[1]) {
        return 1;
    }
    if bytes[2..len].iter().all(|b| (0x80..=0xBF).contains(b)) {
        len
    } else {
        1
    }
}

/// Character count of `bytes` under the [`utf8_mblen`] walk — the
/// `${#var}` face (MB_STRLEN -> mbstrlen, subst.c:8308).
pub fn multibyte_char_count(bytes: &[u8]) -> usize {
    let mut count = 0usize;
    let mut index = 0usize;
    while index < bytes.len() {
        index += utf8_mblen(&bytes[index..]);
        count += 1;
    }
    count
}

/// Byte offsets of the GNU multibyte character boundaries in `bytes`.
///
/// This is the ADVANCE_CHAR walk of `include/shmbutil.h:114-147`: a valid
/// multibyte sequence is one character, and every byte of an invalid
/// sequence is one character (`mbrlen` returns (size_t)-1 / (size_t)-2, so
/// the macro advances the index by one byte). `${#v}` (MB_STRLEN,
/// subst.c:8308 -> mbstrlen, lib/sh/shmbchar.c:56) and `${v:off:len}`
/// (mb_substring, subst.c:9022 -> ADVANCE_CHAR) share this walk.
///
/// The result always begins with 0 and ends with `bytes.len()`, so a
/// character count is `offsets.len() - 1` and the `n`-th character spans
/// `offsets[n]..offsets[n + 1]`.
pub fn multibyte_char_offsets(bytes: &[u8]) -> Vec<usize> {
    let mut offsets = Vec::with_capacity(bytes.len() + 1);
    offsets.push(0);
    let mut index = 0usize;
    while index < bytes.len() {
        index += utf8_mblen(&bytes[index..]);
        offsets.push(index);
    }
    offsets
}

/// Count bytes in a string.
pub fn byte_count(s: &str) -> usize {
    s.len()
}

/// Get the effective length of a string (characters in a multibyte locale,
/// bytes otherwise). This is what `${#var}` reports.
pub fn effective_length(s: &str) -> usize {
    if is_utf8() {
        char_count(s)
    } else {
        byte_count(s)
    }
}

/// Return the locale-aware decimal point character for `printf %f` output.
///
/// GNU `snprintf.c:439-445` calls `localeconv()` and replaces the `.` in
/// rendered floating-point output with `localeconv()->decimal_point[0]`.
/// In `de_DE.UTF-8` this is `,`, so `printf '%.4f' 1` outputs `1,0000`.
/// In `C`/`en_US.UTF-8` it stays `.`.
///
/// Priority follows GNU setlocale category resolution for LC_NUMERIC:
/// `LC_ALL` > `LC_NUMERIC` > `LANG` (intl2.sub: `export LANG=de_DE.UTF-8`
/// must yield `1,0000` even when the host exports `LC_CTYPE=C.UTF-8` —
/// LC_CTYPE belongs to the character-type category, not numeric). An unset
/// or `C`/`POSIX` locale returns `.`.
///
/// The name is read through [`active_numeric_locale_name`], so under a
/// [`ShellLocaleGuard`] the executing shell's variable table decides —
/// a store-side assignment (e.g. `printf -v LC_ALL ...`) that never
/// reached the process environment still flips the point, exactly as
/// GNU's sv_locale watcher makes it (rubash#2979).
pub fn decimal_point() -> char {
    let locale = active_numeric_locale_name();
    let lower = locale.to_lowercase();
    if lower.starts_with("de_de")
        || lower.starts_with("fr_fr")
        || lower.starts_with("es_es")
        || lower.starts_with("it_it")
        || lower.starts_with("pt_pt")
        || lower.starts_with("nl_nl")
        || lower.starts_with("ru_ru")
        || lower.starts_with("pl_pl")
    {
        ','
    } else {
        '.'
    }
}

/// Check if a character is printable (locale-aware).
pub fn is_printable(c: char) -> bool {
    if is_utf8() {
        // UTF-8 locale: printable includes Unicode printable characters
        (c as u32) >= 0x20 && (c as u32) <= 0x7E || (c as u32) >= 0xA0
    } else {
        // ASCII locale: only ASCII printable
        (c as u32) >= 0x20 && (c as u32) <= 0x7E
    }
}

/// Check if a byte sequence is a valid UTF-8 character start.
pub fn is_utf8_start(byte: u8) -> bool {
    byte >= 0x80
}

/// Decode a UTF-8 character from bytes, returning the character and the
/// number of bytes consumed.
pub fn decode_utf8_char(bytes: &[u8]) -> Option<(char, usize)> {
    if bytes.is_empty() {
        return None;
    }

    let first = bytes[0];
    let (num_bytes, code_start) = if first < 0x80 {
        (1, first as u32)
    } else if first & 0xE0 == 0xC0 {
        (2, (first & 0x1F) as u32)
    } else if first & 0xF0 == 0xE0 {
        (3, (first & 0x0F) as u32)
    } else if first & 0xF8 == 0xF0 {
        (4, (first & 0x07) as u32)
    } else {
        return None;
    };

    if bytes.len() < num_bytes {
        return None;
    }

    let mut code_point = code_start;
    for b in &bytes[1..num_bytes] {
        if b & 0xC0 != 0x80 {
            return None;
        }
        code_point = (code_point << 6) | ((*b & 0x3F) as u32);
    }

    char::from_u32(code_point).map(|c| (c, num_bytes))
}
