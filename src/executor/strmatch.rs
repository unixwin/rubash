//! Port of GNU bash `lib/glob/strmatch.c` + `lib/glob/smatch.c` for the
//! loadable-builtin C ABI, covering both `internal_strmatch` (single-byte
//! compile of sm_loop.c) and `internal_wstrmatch` (the wide-char compile
//! smatch.c:585-603 `xstrmatch` selects under a multibyte locale).
//!
//! GNU bash exports `strmatch` (lib/glob/strmatch.c:32-39) so that loadable
//! builtins linked with `-undefined dynamic_lookup` can call back into the
//! shell image; `glob-bracket.tests` builds such a plugin (`strmatch.so`)
//! and crashes when the host does not export the symbol. This module exports
//! `strmatch` with the same signature and semantics.
//!
//! The engine operates on `char` elements: bytes are lifted through the
//! Latin-1 bijection (`char::from(u8)`), which preserves the byte domain's
//! equality and ordering, so `strmatch_bytes` is the single-byte compile
//! (`FOLD` ASCII-only, `ISDIRSEP` = `/`, C-locale collation) while
//! `strmatch_chars` is the wide compile (Unicode `fold`/character classes
//! via the internal FNM_WIDE selector, standing in for GNU's `towlower`/
//! `isw*` wide calls).

use std::ffi::CStr;
use std::os::raw::{c_char, c_int};

// Flag values from lib/glob/strmatch.h:35-50.
pub const FNM_PATHNAME: u32 = 1 << 0;
pub const FNM_NOESCAPE: u32 = 1 << 1;
pub const FNM_PERIOD: u32 = 1 << 2;
pub const FNM_LEADING_DIR: u32 = 1 << 3;
pub const FNM_CASEFOLD: u32 = 1 << 4;
pub const FNM_EXTMATCH: u32 = 1 << 5;
pub const FNM_DOTDOT: u32 = 1 << 7;
const FNM_NOMATCH: c_int = 1;

/// Internal selector, not part of the public flag set (strmatch.h:35-50
/// ends at bit 7): when set, `fold` and `is_cclass` use the wide compile's
/// `towlower`/`isw*` semantics instead of the single-byte ASCII domain.
const FNM_WIDE: u32 = 1 << 8;

/// lib/glob/strmatch.c:32-39 `strmatch()`: exported so loadable builtins can
/// resolve the symbol against the host image (GNU exports it from bash for
/// the same purpose). Arguments follow the C order: pattern, string, flags.
/// Returns 0 on match, FNM_NOMATCH (1) otherwise.
///
/// GNU's exported symbol is a thin wrapper over `xstrmatch` (strmatch.c:33-39),
/// NOT over `internal_strmatch`: a loadable builtin therefore observes the
/// same locale dispatch the shell's own matching does. Routing it to the
/// single-byte compile made `strmatch("u/?.txt", "u/Ä.txt", FNM_PATHNAME)`
/// answer 1 where GNU answers 0 (glob-bracket.tests canonicalizes through
/// this call under a UTF-8 locale).
#[no_mangle]
pub unsafe extern "C" fn strmatch(
    pattern: *const c_char,
    string: *const c_char,
    flags: c_int,
) -> c_int {
    if pattern.is_null() || string.is_null() {
        return FNM_NOMATCH;
    }
    let pattern = CStr::from_ptr(pattern).to_bytes();
    let string = CStr::from_ptr(string).to_bytes();
    if xstrmatch(pattern, string, flags as u32) {
        0
    } else {
        FNM_NOMATCH
    }
}

/// smatch.c:585-603 `xstrmatch()`: the locale dispatch every caller goes
/// through. `MB_CUR_MAX == 1` stays single-byte; otherwise a pattern and
/// name that are both single-byte and whose bracket classes are all
/// POSIX-defined still punt to the single-byte compile, and anything else
/// is converted with `mbsrtowcs` and handed to `internal_wstrmatch`.
/// rubash derives `MB_CUR_MAX > 1` from the shell's locale model
/// (`is_multi_byte_active()`, the same predicate the expansion engines use);
/// an unconvertible byte string falls back to the single-byte compile like
/// xdupmbstowcs' `(size_t)-1`.
/// Zero-allocation fast path for pure-ASCII plain glob patterns (literals,
/// `*`, `?`, optional `FNM_CASEFOLD` / `FNM_PERIOD`) when no bracket class,
/// escape, extglob, leading-dir, dotdot, or pathname-slash interaction applies.
/// Pure-ASCII literal/`*`/`?` matching is identical in single-byte and UTF-8
/// multibyte locales, so this also skips `is_multi_byte_active()` and both
/// `Vec<char>` allocations on hot directory-glob loops.
#[inline]
fn try_fast_ascii_glob(pattern: &[u8], string: &[u8], flags: u32) -> Option<bool> {
    if flags & (FNM_LEADING_DIR | FNM_DOTDOT) != 0 {
        return None;
    }
    if !pattern.is_ascii() || !string.is_ascii() {
        return None;
    }
    let check_slash = flags & FNM_PATHNAME != 0;
    let check_ext = flags & FNM_EXTMATCH != 0;
    let check_esc = flags & FNM_NOESCAPE == 0;
    for &b in pattern {
        if b == b'['
            || (check_esc && b == b'\\')
            || (check_ext && b == b'(')
            || (check_slash && b == b'/')
        {
            return None;
        }
    }
    if check_slash && string.contains(&b'/') {
        return None;
    }
    if flags & FNM_PERIOD != 0 && string.first() == Some(&b'.') && pattern.first() != Some(&b'.') {
        return Some(false);
    }
    let casefold = flags & FNM_CASEFOLD != 0;
    let mut pi = 0usize;
    let mut si = 0usize;
    let mut star_pi: Option<usize> = None;
    let mut star_si = 0usize;
    while si < string.len() {
        if pi < pattern.len() && pattern[pi] == b'*' {
            while pi < pattern.len() && pattern[pi] == b'*' {
                pi += 1;
            }
            if pi == pattern.len() {
                return Some(true);
            }
            star_pi = Some(pi);
            star_si = si;
        } else if pi < pattern.len()
            && (pattern[pi] == b'?'
                || pattern[pi] == string[si]
                || (casefold && pattern[pi].eq_ignore_ascii_case(&string[si])))
        {
            pi += 1;
            si += 1;
        } else if let Some(sp) = star_pi {
            star_si += 1;
            si = star_si;
            pi = sp;
        } else {
            return Some(false);
        }
    }
    while pi < pattern.len() && pattern[pi] == b'*' {
        pi += 1;
    }
    Some(pi == pattern.len())
}

pub(crate) fn xstrmatch(pattern: &[u8], string: &[u8], flags: u32) -> bool {
    if let Some(matched) = try_fast_ascii_glob(pattern, string, flags) {
        return matched;
    }
    if !crate::locale::is_multi_byte_active() {
        return strmatch_bytes(pattern, string, flags);
    }
    // mbsmbchar (lib/sh/utf8.c:49-58) looks for a continuation byte; a
    // string without one holds no multibyte character.
    let single_byte = |s: &[u8]| !s.iter().any(|&b| b & 0xc0 == 0x80);
    if single_byte(string) && single_byte(pattern) && posix_cclass_only(pattern) {
        return strmatch_bytes(pattern, string, flags);
    }
    let (Ok(pat), Ok(name)) = (std::str::from_utf8(pattern), std::str::from_utf8(string)) else {
        return strmatch_bytes(pattern, string, flags);
    };
    const STACK_CAP: usize = 128;
    if pattern.len() <= STACK_CAP && string.len() <= STACK_CAP {
        let mut pat_buf = ['\0'; STACK_CAP];
        let mut pat_len = 0usize;
        for ch in pat.chars() {
            pat_buf[pat_len] = ch;
            pat_len += 1;
        }
        let mut name_buf = ['\0'; STACK_CAP];
        let mut name_len = 0usize;
        for ch in name.chars() {
            name_buf[name_len] = ch;
            name_len += 1;
        }
        return strmatch_chars(&pat_buf[..pat_len], &name_buf[..name_len], flags);
    }
    let pat: Vec<char> = pat.chars().collect();
    let name: Vec<char> = name.chars().collect();
    strmatch_chars(&pat, &name, flags)
}

/// smatch.c:505-545 `posix_cclass_only()`: 1 when the pattern contains no
/// `[:class:]` expression, or only POSIX-defined ones (the names
/// `cclass_name[]` accepts). An unterminated `[:...]` ends the scan with 1;
/// an unknown class name makes it 0 (the wide compile may know locale
/// classes the single-byte compile does not).
fn posix_cclass_only(pattern: &[u8]) -> bool {
    const CCLASS_NAMES: [&[u8]; 14] = [
        b"ascii", b"alnum", b"alpha", b"blank", b"cntrl", b"digit", b"graph", b"lower", b"print",
        b"punct", b"space", b"upper", b"word", b"xdigit",
    ];
    let mut i = 0usize;
    while let Some(off) = pattern[i..].iter().position(|&b| b == b'[') {
        let p = i + off;
        if pattern.get(p + 1) != Some(&b':') {
            i = p + 1;
            continue;
        }
        let mut j = p + 2;
        let end = loop {
            if j >= pattern.len() {
                // No closing `:]`: C breaks out of the scan and returns 1.
                return true;
            }
            if pattern[j] == b':' && pattern.get(j + 1) == Some(&b']') {
                break j;
            }
            j += 1;
        };
        let name = &pattern[p + 2..end];
        // `char cc[16]`: a longer name cannot be a valid POSIX class.
        if name.len() >= 16 || !CCLASS_NAMES.contains(&name) {
            return false;
        }
        i = end + 2;
    }
    true
}

/// `internal_strmatch` entry point (smatch.c FCT, single-byte compile):
/// GMATCH over bytes lifted to chars through the Latin-1 bijection.
pub(crate) fn strmatch_bytes(pattern: &[u8], string: &[u8], flags: u32) -> bool {
    if let Some(matched) = try_fast_ascii_glob(pattern, string, flags) {
        return matched;
    }
    const STACK_CAP: usize = 128;
    if pattern.len() <= STACK_CAP && string.len() <= STACK_CAP {
        let mut pat = ['\0'; STACK_CAP];
        for (dst, &b) in pat.iter_mut().zip(pattern) {
            *dst = char::from(b);
        }
        let mut s = ['\0'; STACK_CAP];
        for (dst, &b) in s.iter_mut().zip(string) {
            *dst = char::from(b);
        }
        return gmatch(&pat[..pattern.len()], &s[..string.len()], flags & !FNM_WIDE);
    }
    let pat: Vec<char> = pattern.iter().map(|&b| b as char).collect();
    let s: Vec<char> = string.iter().map(|&b| b as char).collect();
    gmatch(&pat, &s, flags & !FNM_WIDE)
}

/// `internal_wstrmatch` entry point (smatch.c wide compile): GMATCH over
/// decoded characters. Callers perform the smatch.c:585-603 `xstrmatch`
/// locale check before selecting this path.
pub(crate) fn strmatch_chars(pattern: &[char], string: &[char], flags: u32) -> bool {
    gmatch(pattern, string, flags | FNM_WIDE)
}

#[inline]
fn fold(c: char, flags: u32) -> char {
    // smatch.c:301-304 FOLD: single-byte compile is ASCII TOLOWER only (the
    // UTF8_SINGLEBYTE guard means non-ASCII bytes are never folded); the
    // wide compile folds through `towlower`, which handles non-ASCII.
    if flags & FNM_CASEFOLD == 0 {
        return c;
    }
    if flags & FNM_WIDE != 0 {
        c.to_lowercase().next().unwrap_or(c)
    } else if c.is_ascii_uppercase() {
        ((c as u8) + 32) as char
    } else {
        c
    }
}

/// smatch.c:313 PDOT_OR_DOTDOT: `s` begins with `.`/`..` followed by a path
/// separator or end. `s` here is the slice starting at the checked position.
#[inline]
fn pdot_or_dotdot(s: &[char]) -> bool {
    s.first() == Some(&'.')
        && (s.get(1).is_none()
            || s.get(1) == Some(&'/')
            || (s.get(1) == Some(&'.') && (s.get(2).is_none() || s.get(2) == Some(&'/'))))
}

/// smatch.c:314 SDOT_OR_DOTDOT: `s` is exactly `.` or `..`.
#[inline]
fn sdot_or_dotdot(s: &[char]) -> bool {
    s.first() == Some(&'.')
        && (s.get(1).is_none() || (s.get(1) == Some(&'.') && s.get(2).is_none()))
}

/// POSIX collating symbols table, generated from lib/glob/collsyms.h.
static POSIX_COLLSYMS: &[(&[u8], u8)] = &[
    (b"NUL", b'\x00'),
    (b"SOH", b'\x01'),
    (b"STX", b'\x02'),
    (b"ETX", b'\x03'),
    (b"EOT", b'\x04'),
    (b"ENQ", b'\x05'),
    (b"ACK", b'\x06'),
    (b"alert", b'\x07'),
    (b"BS", b'\x08'),
    (b"backspace", b'\x08'),
    (b"HT", b'\x09'),
    (b"tab", b'\x09'),
    (b"LF", b'\x0A'),
    (b"newline", b'\x0A'),
    (b"VT", b'\x0B'),
    (b"vertical-tab", b'\x0B'),
    (b"FF", b'\x0C'),
    (b"form-feed", b'\x0C'),
    (b"CR", b'\x0D'),
    (b"carriage-return", b'\x0D'),
    (b"SO", b'\x0E'),
    (b"SI", b'\x0F'),
    (b"DLE", b'\x10'),
    (b"DC1", b'\x11'),
    (b"DC2", b'\x12'),
    (b"DC3", b'\x13'),
    (b"DC4", b'\x14'),
    (b"NAK", b'\x15'),
    (b"SYN", b'\x16'),
    (b"ETB", b'\x17'),
    (b"CAN", b'\x18'),
    (b"EM", b'\x19'),
    (b"SUB", b'\x1A'),
    (b"ESC", b'\x1B'),
    (b"IS4", b'\x1C'),
    (b"FS", b'\x1C'),
    (b"IS3", b'\x1D'),
    (b"GS", b'\x1D'),
    (b"IS2", b'\x1E'),
    (b"RS", b'\x1E'),
    (b"IS1", b'\x1F'),
    (b"US", b'\x1F'),
    (b"space", b' '),
    (b"exclamation-mark", b'!'),
    (b"quotation-mark", b'"'),
    (b"number-sign", b'#'),
    (b"dollar-sign", b'$'),
    (b"percent-sign", b'%'),
    (b"ampersand", b'&'),
    (b"apostrophe", b'\''),
    (b"left-parenthesis", b'('),
    (b"right-parenthesis", b')'),
    (b"asterisk", b'*'),
    (b"plus-sign", b'+'),
    (b"comma", b','),
    (b"hyphen", b'-'),
    (b"hyphen-minus", b'-'),
    (b"minus", b'-'),
    (b"dash", b'-'),
    (b"period", b'.'),
    (b"full-stop", b'.'),
    (b"slash", b'/'),
    (b"solidus", b'/'),
    (b"zero", b'0'),
    (b"one", b'1'),
    (b"two", b'2'),
    (b"three", b'3'),
    (b"four", b'4'),
    (b"five", b'5'),
    (b"six", b'6'),
    (b"seven", b'7'),
    (b"eight", b'8'),
    (b"nine", b'9'),
    (b"colon", b':'),
    (b"semicolon", b';'),
    (b"less-than-sign", b'<'),
    (b"equals-sign", b'='),
    (b"greater-than-sign", b'>'),
    (b"question-mark", b'?'),
    (b"commercial-at", b'@'),
    (b"left-square-bracket", b'['),
    (b"backslash", b'\\'),
    (b"reverse-solidus", b'\\'),
    (b"right-square-bracket", b']'),
    (b"circumflex", b'^'),
    (b"circumflex-accent", b'^'),
    (b"underscore", b'_'),
    (b"grave-accent", b'`'),
    (b"left-brace", b'{'),
    (b"left-curly-bracket", b'{'),
    (b"vertical-line", b'|'),
    (b"right-brace", b'}'),
    (b"right-curly-bracket", b'}'),
    (b"tilde", b'~'),
    (b"DEL", b'\x7F'),
];

/// smatch.c:167-182 collsym(): resolve a `[.sym.]` collating symbol name to a
/// byte; a single-character name is its own symbol. None = INVALID.
fn collsym(name: &[char]) -> Option<char> {
    for &(n, code) in POSIX_COLLSYMS {
        if n.len() == name.len() && n.iter().zip(name.iter()).all(|(&a, &b)| a as char == b) {
            return Some(code as char);
        }
    }
    if name.len() == 1 {
        Some(name[0])
    } else {
        None
    }
}

/// smatch.c:283-297 is_cclass(): test C against a `[:class:]` name.
/// Returns -1 for an invalid class name (sm_loop.c:474-486 then skips the
/// class and keeps scanning), 1/0 for a real test. The single-byte compile
/// tests ASCII only; the wide compile (FNM_WIDE) uses the `isw*` domains.
fn is_cclass(c: char, name: &[char], flags: u32) -> i32 {
    // sm_loop.c:474-486: an unknown class name yields -1 and the caller
    // skips the class and keeps scanning, which is not the same as a
    // class that simply fails to match.
    const KNOWN: &[&str] = &[
        "ascii", "alnum", "alpha", "blank", "cntrl", "digit", "graph", "lower", "print", "punct",
        "space", "upper", "word", "xdigit",
    ];
    let name: String = name.iter().collect();
    if !KNOWN.contains(&name.as_str()) {
        return -1;
    }
    let matched = if flags & FNM_WIDE != 0 {
        // Wide compile: isw* predicates, aligned to the glibc class
        // semantics rubash already models for the pattern matcher.
        crate::locale::utf8_posix_class_matches(&name, c)
    } else {
        match name.as_str() {
            "ascii" => (c as u32) <= 0x7F,
            "alnum" => c.is_ascii_alphanumeric(),
            "alpha" => c.is_ascii_alphabetic(),
            "blank" => c == ' ' || c == '\t',
            "cntrl" => c.is_ascii_control(),
            "digit" => c.is_ascii_digit(),
            "graph" => (0x21..=0x7Eu32).contains(&(c as u32)),
            "lower" => c.is_ascii_lowercase(),
            "print" => (0x20..=0x7Eu32).contains(&(c as u32)),
            "punct" => c.is_ascii_punctuation(),
            "space" => c.is_ascii_whitespace(),
            "upper" => c.is_ascii_uppercase(),
            "word" => c.is_ascii_alphanumeric() || c == '_',
            "xdigit" => c.is_ascii_hexdigit(),
            _ => unreachable!(),
        }
    };
    matched as i32
}

/// glob.c:431-447 udequote_pathname(): remove backslash quoting in place
/// (the C version is unconditional — no FNM_NOESCAPE check).
fn dequote_pathname(s: &[char]) -> Vec<char> {
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        if s[i] == '\\' {
            i += 1;
        }
        if i >= s.len() {
            break;
        }
        out.push(s[i]);
        i += 1;
    }
    out
}

/// sm_loop.c:382-394 PARSE_SUBBRACKET: `pat` starts AT the type char
/// (`:`/`=`/`.`). Returns the index of the matching `type]` terminator's
/// type char, or None. A `.` type does not stop at a bare `]` (collating
/// symbols may contain it); `/` ends the scan under FNM_PATHNAME.
fn parse_subbracket(pat: &[char], flags: u32) -> Option<usize> {
    let ty = *pat.first()?;
    let mut i = 1;
    while i < pat.len() {
        let c = pat[i];
        if c == '\0' || (c == '/' && flags & FNM_PATHNAME != 0) || (ty != '.' && c == ']') {
            return None;
        }
        if c == ty && pat.get(i + 1) == Some(&']') {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// sm_loop.c:675-757 PATSCAN: scan `pat` for DELIM (or the matching `)` when
/// DELIM is 0) respecting `(...)` and `[...]` nesting and backslash escapes.
/// Returns the index just past the delimiter, or None on empty/ill-formed.
fn patscan(pat: &[char], delim: char, flags: u32) -> Option<usize> {
    if pat.is_empty() {
        return None;
    }
    let (mut pnest, mut bnest, mut skip) = (0i32, 0i32, false);
    let mut bfirst: Option<usize> = None;
    let mut s = 0usize;
    while s < pat.len() {
        let c = pat[s];
        if c == '\0' {
            return None;
        }
        if skip {
            skip = false;
            s += 1;
            continue;
        }
        match c {
            '\\' => {
                if flags & FNM_NOESCAPE == 0 {
                    skip = true;
                }
            }
            '[' => {
                if bnest == 0 {
                    let mut bf = s + 1;
                    if matches!(pat.get(bf), Some('!') | Some('^')) {
                        bf += 1;
                    }
                    bfirst = Some(bf);
                    bnest += 1;
                } else if matches!(pat.get(s + 1), Some(':') | Some('.') | Some('=')) {
                    // POSIX special bracket expression: skip past `type]`.
                    if let Some(t) = parse_subbracket(&pat[s + 1..], flags) {
                        s = s + 1 + t + 1; // t + 2 - 1 cancels the s += 1 below
                    }
                }
            }
            ']' => {
                if bnest != 0 && Some(s) != bfirst {
                    bnest -= 1;
                    bfirst = None;
                }
            }
            '(' => {
                if bnest == 0 {
                    pnest += 1;
                }
            }
            ')' => {
                if bnest == 0 {
                    if pnest <= 0 {
                        return Some(s + 1);
                    }
                    pnest -= 1;
                }
            }
            '|' if bnest == 0 && pnest == 0 && delim == '|' => {
                return Some(s + 1);
            }
            _ => {}
        }
        s += 1;
    }
    None
}

#[path = "strmatch_engine.rs"]
mod engine;
use engine::gmatch;

#[cfg(test)]
mod tests {
    use super::posix_cclass_only;

    /// smatch.c:505-545: no class expression, or only POSIX names, punts to
    /// the single-byte compile; an unknown `[:name:]` keeps the wide compile.
    #[test]
    fn posix_cclass_only_matches_the_c_scan() {
        assert!(posix_cclass_only(b"u/?.txt"));
        assert!(posix_cclass_only(b"u/[[:alpha:]].txt"));
        assert!(posix_cclass_only(b"[a-z]"));
        assert!(posix_cclass_only(b"u/[[:unterminated.txt"));
        // A bracket that is not a `[:class:]` is skipped by the scan.
        assert!(posix_cclass_only(b"[[.a.]]"));
        assert!(!posix_cclass_only(b"u/[[:bogus:]].txt"));
        assert!(!posix_cclass_only(b"[[:alpha:]][[:bogus:]]"));
    }
}
