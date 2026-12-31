use super::*;
use std::hash::BuildHasher;

pub(in crate::executor) fn prompt_username_str() -> &'static str {
    // GNU parse.y:6542-6551 (decode_prompt_string `case 'u'`): the prompt
    // renders current_user.user_name, which get_current_user_info
    // (shell.c:1877-1915) fills ONCE per process from
    // getpwuid(current_user.uid) -- the passwd database, never the USER
    // environment variable. A session running with USER="" (or USER=spoof)
    // therefore still shows the real account name in \u (rubash#421); a
    // userless lookup renders GNU's literal "I have no name!". Port: the
    // OS account API (GetUserNameW on Windows -- the token's account name,
    // the geteuid analog; getpwuid on Unix), cached once like current_user.
    static USER_NAME: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    USER_NAME.get_or_init(os_account_user_name).as_str()
}

fn os_account_user_name() -> String {
    #[cfg(windows)]
    {
        // advapi32 GetUserNameW: the account name of the running access
        // token. The name buffer starts generous (UNLEN + 1 = 257); a
        // ERROR_INSUFFICIENT_BUFFER retry is the documented contract but
        // cannot fire with UNLEN-sized input.
        const UNLEN: u32 = 256;
        let mut buffer = [0u16; UNLEN as usize + 1];
        let mut size = buffer.len() as u32;
        let ok = unsafe {
            windows_sys::Win32::System::WindowsProgramming::GetUserNameW(
                buffer.as_mut_ptr(),
                &mut size,
            )
        };
        if ok != 0 && size > 0 {
            let end = buffer[..size as usize]
                .iter()
                .position(|&ch| ch == 0)
                .unwrap_or(size as usize);
            return String::from_utf16_lossy(&buffer[..end]);
        }
        "I have no name!".to_string()
    }
    #[cfg(unix)]
    {
        // shell.c:1890 getpwuid(geteuid()); a missing passwd entry takes
        // the literal fallback at shell.c:1905.
        let uid = unsafe { libc::geteuid() };
        let entry = unsafe { libc::getpwuid(uid) };
        if entry.is_null() {
            return "I have no name!".to_string();
        }
        let name = unsafe { (*entry).pw_name };
        if name.is_null() {
            return "I have no name!".to_string();
        }
        unsafe { std::ffi::CStr::from_ptr(name) }
            .to_string_lossy()
            .into_owned()
    }
}

pub(in crate::executor) fn prompt_hostname_cow<S: BuildHasher>(
    env_vars: &HashMap<String, String, S>,
    full: bool,
) -> std::borrow::Cow<'_, str> {
    if let Some(host) = env_vars
        .get("HOSTNAME")
        .or_else(|| env_vars.get("COMPUTERNAME"))
    {
        let s = if full {
            host.as_str()
        } else {
            host.split('.').next().unwrap_or(host.as_str())
        };
        return std::borrow::Cow::Borrowed(s);
    }
    let hostname = crate::executor::session_env::active_session_env_var("HOSTNAME")
        .or_else(|| crate::executor::session_env::active_session_env_var("COMPUTERNAME"))
        .unwrap_or_default();
    if full {
        std::borrow::Cow::Owned(hostname)
    } else {
        std::borrow::Cow::Owned(hostname.split('.').next().unwrap_or(&hostname).to_string())
    }
}

#[derive(Clone, Copy)]
pub(in crate::executor) enum CaseMod {
    UpperFirst,
    UpperAll,
    LowerFirst,
    LowerAll,
    ToggleFirst,
    ToggleAll,
}

pub(in crate::executor) fn parse_parameter_case_mod(name: &str) -> Option<(&str, CaseMod, &str)> {
    let (var_name, rest) = name.split_at(case_mod_parameter_len(name));
    for (operator, operation) in [
        ("^^", CaseMod::UpperAll),
        (",,", CaseMod::LowerAll),
        ("~~", CaseMod::ToggleAll),
        ("^", CaseMod::UpperFirst),
        (",", CaseMod::LowerFirst),
        ("~", CaseMod::ToggleFirst),
    ] {
        if let Some(pattern) = rest.strip_prefix(operator) {
            return Some((var_name, operation, pattern));
        }
    }
    None
}

/// Length of the parameter that heads a `${...}` body: a name with an
/// optional subscript, or one special character, after an optional `!`.
/// GNU reads the operator from the character right after it (subst.c:9807
/// parameter_brace_expand), so a `^`, `,` or `~` further on is text.
fn case_mod_parameter_len(body: &str) -> usize {
    let is_name_byte = |b: &u8| b.is_ascii_alphanumeric() || *b == b'_';
    let bytes = body.as_bytes();
    let indirect = bytes.first() == Some(&b'!')
        && bytes
            .get(1)
            .is_some_and(|b| is_name_byte(b) || matches!(b, b'@' | b'*' | b'#'));
    let start = usize::from(indirect);
    let name_len = bytes[start..]
        .iter()
        .take_while(|b| is_name_byte(b))
        .count();
    if name_len == 0 {
        return body[start..]
            .chars()
            .next()
            .map_or(start, |ch| start + ch.len_utf8());
    }
    let end = start + name_len;
    if bytes.get(end) != Some(&b'[') {
        return end;
    }
    skipsubscript_close(bytes, end).map_or(end, |close| close + 1)
}

/// GNU lib/sh/casemod.c:99 sh_modcase matches each character of the
/// value against the pattern with `strmatch (pat, s, FNM_EXTMATCH)`:
/// case-modification patterns are ALWAYS extended-glob patterns,
/// independent of the extglob shopt (that option gates only the
/// strmatch callers in conditional/case contexts, which pass
/// FNM_EXTMATCH conditionally). The case walk therefore routes through
/// the extglob matcher unconditionally — routing it through the plain
/// matcher (as before) made every extglob group in a case-mod pattern
/// (`@(a)`, `?(a)`, `*(a)`, `+(a)`, `!(a)`, with or without
/// `shopt -s extglob`) silently match nothing.
fn case_mod_pattern_matches(pattern: &str, single_char: &str) -> bool {
    crate::executor::conditional::extglob_case_pattern_matches(pattern, single_char)
}

/// The per-character verdict is a function of the pattern and the character
/// alone, so each distinct character of a value is matched once.
struct CaseModVerdicts<'a> {
    pattern: &'a str,
    ascii: [Option<bool>; 128],
    other: HashMap<char, bool>,
}

impl<'a> CaseModVerdicts<'a> {
    fn new(pattern: &'a str) -> Self {
        Self {
            pattern,
            ascii: [None; 128],
            other: HashMap::new(),
        }
    }

    fn matches(&mut self, ch: char) -> bool {
        let pattern = self.pattern;
        let run = || {
            let mut buf = [0u8; 4];
            case_mod_pattern_matches(pattern, ch.encode_utf8(&mut buf))
        };
        match self.ascii.get_mut(ch as usize) {
            Some(slot) => *slot.get_or_insert_with(run),
            None => *self.other.entry(ch).or_insert_with(run),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AsciiCasePattern {
    /// Matches every single character (`""`, `"?"`, `"*"`).
    Any,
    /// Precompiled 128-bit ASCII membership mask (bit `b` set iff ASCII byte `b`
    /// matches). `matches_non_ascii` is true for negated ASCII brackets
    /// (`[^...]` / `[!...]`), which match any non-ASCII scalar char in UTF-8.
    Bitset { bits: u128, matches_non_ascii: bool },
}

impl AsciiCasePattern {
    #[inline]
    fn matches_ascii_byte(self, b: u8) -> bool {
        match self {
            Self::Any => true,
            Self::Bitset { bits, .. } => (bits & (1u128 << b)) != 0,
        }
    }

    #[inline]
    fn matches_char(self, ch: char) -> bool {
        match self {
            Self::Any => true,
            Self::Bitset {
                bits,
                matches_non_ascii,
            } => {
                if ch.is_ascii() {
                    (bits & (1u128 << (ch as u32))) != 0
                } else {
                    matches_non_ascii
                }
            }
        }
    }
}

/// Compile common ASCII single-character case-mod patterns (`""`, `?`, `*`,
/// single ASCII literal, or ASCII bracket expression `[aeiou]`, `[a-z]`,
/// `[^aeiou]`, `[!a-z]`) once per expansion into an O(1) 128-bit mask.
/// Returns `None` for escapes, POSIX classes (`[:...:]`), collating symbols,
/// extglob groups, non-ASCII, or control/marker bytes so callers fall back to
/// `case_mod_pattern_matches`.
fn compile_ascii_case_pattern(pattern: &str) -> Option<AsciiCasePattern> {
    if pattern.is_empty() {
        return Some(AsciiCasePattern::Any);
    }
    let bytes = pattern.as_bytes();
    if bytes
        .iter()
        .any(|&b| b >= 0x7f || (b < 0x20 && b != b'\t' && b != b'\n'))
    {
        return None;
    }
    if bytes.len() == 1 {
        let b = bytes[0];
        return match b {
            b'?' | b'*' => Some(AsciiCasePattern::Any),
            b'[' | b'\\' => None,
            _ => Some(AsciiCasePattern::Bitset {
                bits: 1u128 << b,
                matches_non_ascii: false,
            }),
        };
    }
    if bytes.len() >= 3 && bytes[0] == b'[' && bytes[bytes.len() - 1] == b']' {
        let end_idx = bytes.len() - 1;
        let mut i = 1usize;
        let negated = matches!(bytes[i], b'!' | b'^');
        if negated {
            i += 1;
        }
        if i >= end_idx {
            return None;
        }
        let mut bits = 0u128;
        let mut saw_member = false;
        while i < end_idx {
            let b = bytes[i];
            if b == b'\\' || b == b']' {
                return None;
            }
            if b == b'[' && i + 1 < end_idx && matches!(bytes[i + 1], b':' | b'.' | b'=') {
                return None;
            }
            if i + 2 < end_idx && bytes[i + 1] == b'-' {
                let range_end = bytes[i + 2];
                if matches!(range_end, b'\\' | b'[' | b']') {
                    return None;
                }
                if b <= range_end {
                    for c in b..=range_end {
                        bits |= 1u128 << c;
                    }
                }
                saw_member = true;
                i += 3;
            } else {
                bits |= 1u128 << b;
                saw_member = true;
                i += 1;
            }
        }
        if !saw_member {
            return None;
        }
        if negated {
            bits = !bits;
        }
        return Some(AsciiCasePattern::Bitset {
            bits,
            matches_non_ascii: negated,
        });
    }
    None
}

#[inline]
fn ascii_value_has_no_match_markers(value: &str) -> bool {
    value
        .bytes()
        .all(|b| b < 0x80 && (b >= 0x20 || b == b'\t' || b == b'\n'))
}

#[inline]
fn transform_ascii_byte(b: u8, operation: CaseMod) -> u8 {
    match operation {
        CaseMod::UpperAll | CaseMod::UpperFirst => b.to_ascii_uppercase(),
        CaseMod::LowerAll | CaseMod::LowerFirst => b.to_ascii_lowercase(),
        CaseMod::ToggleAll | CaseMod::ToggleFirst if b.is_ascii_lowercase() => {
            b.to_ascii_uppercase()
        }
        CaseMod::ToggleAll | CaseMod::ToggleFirst if b.is_ascii_uppercase() => {
            b.to_ascii_lowercase()
        }
        CaseMod::ToggleAll | CaseMod::ToggleFirst => b,
    }
}

pub(in crate::executor) fn apply_parameter_case_mod(
    value: &str,
    operation: CaseMod,
    pattern: &str,
) -> String {
    let compiled = compile_ascii_case_pattern(pattern);
    match compiled {
        Some(compiled) if ascii_value_has_no_match_markers(value) => {
            if matches!(
                operation,
                CaseMod::UpperAll | CaseMod::LowerAll | CaseMod::ToggleAll
            ) {
                let mut out = String::with_capacity(value.len());
                for b in value.bytes() {
                    let mapped = if compiled.matches_ascii_byte(b) {
                        transform_ascii_byte(b, operation)
                    } else {
                        b
                    };
                    out.push(char::from(mapped));
                }
                return out;
            }
            let Some(&first) = value.as_bytes().first() else {
                return String::new();
            };
            if !compiled.matches_ascii_byte(first) {
                return value.to_string();
            }
            let mut out = String::with_capacity(value.len());
            out.push(char::from(transform_ascii_byte(first, operation)));
            out.push_str(&value[1..]);
            return out;
        }
        _ => {}
    }
    if pattern.is_empty() {
        // lib/sh/casemod.c:99 sh_modcase skips the per-character strmatch
        // when pat is NULL and transforms directly. ASCII case pairs map
        // 1:1, so for ASCII input this byte pass is exactly equivalent and
        // skips UTF-8 decode plus the per-char iterator chain; multibyte
        // input keeps the char path below.
        if value.is_ascii()
            && matches!(
                operation,
                CaseMod::UpperAll | CaseMod::LowerAll | CaseMod::ToggleAll
            )
        {
            let mut out = String::with_capacity(value.len());
            for b in value.bytes() {
                out.push(char::from(transform_ascii_byte(b, operation)));
            }
            return out;
        }
        match operation {
            // GNU casemod.c uses the SIMPLE 1:1 locale mapping, not the
            // full Unicode mapping (rubash#1063: ß/ﬁ stay, İ -> i).
            CaseMod::UpperAll => {
                return value
                    .chars()
                    .map(crate::locale::simple_case_upper)
                    .collect()
            }
            CaseMod::LowerAll => {
                return value
                    .chars()
                    .map(crate::locale::simple_case_lower)
                    .collect()
            }
            // An empty pattern behaves as `?`, matching every character, so
            // toggle-all needs no matcher either (rubash#608).
            CaseMod::ToggleAll => {
                return value
                    .chars()
                    .map(|ch| {
                        if ch.is_lowercase() {
                            crate::locale::simple_case_upper(ch)
                        } else if ch.is_uppercase() {
                            crate::locale::simple_case_lower(ch)
                        } else {
                            ch
                        }
                    })
                    .collect()
            }
            _ => {}
        }
    }
    // First-only operators test just the word's first character against the
    // pattern (subst.c case_transform; casemod.tests ${@^[rstlne]}): handle
    // it directly and append the rest verbatim instead of running the
    // matcher once per character (rubash#608). An empty pattern behaves as
    // `?` and matches unconditionally, so no matcher call is needed there
    // either; otherwise a stack buffer carries the single character with no
    // heap allocation.
    if matches!(
        operation,
        CaseMod::UpperFirst | CaseMod::LowerFirst | CaseMod::ToggleFirst
    ) {
        let mut chars = value.chars();
        let Some(first) = chars.next() else {
            return String::new();
        };
        let matched = if pattern.is_empty() {
            true
        } else {
            let mut buf = [0u8; 4];
            case_mod_pattern_matches(pattern, first.encode_utf8(&mut buf))
        };
        if !matched {
            return value.to_string();
        }
        let mut out = String::with_capacity(value.len());
        match operation {
            CaseMod::UpperFirst => out.push(crate::locale::simple_case_upper(first)),
            CaseMod::LowerFirst => out.push(crate::locale::simple_case_lower(first)),
            _ => {
                if first.is_lowercase() {
                    out.push(crate::locale::simple_case_upper(first))
                } else if first.is_uppercase() {
                    out.push(crate::locale::simple_case_lower(first))
                } else {
                    out.push(first)
                }
            }
        }
        out.push_str(chars.as_str());
        return out;
    }
    // First operators returned above; only All operators reach here.
    let compiled_utf8 = compiled.filter(|_| {
        crate::locale::is_utf8()
            && !value
                .bytes()
                .any(|b| b == 0xEE || (b < 0x20 && b != b'\t' && b != b'\n'))
    });
    let pattern = if pattern.is_empty() { "?" } else { pattern };
    let mut out = String::with_capacity(value.len());
    let mut verdicts = CaseModVerdicts::new(pattern);
    for ch in value.chars() {
        let matched = if let Some(compiled) = compiled_utf8 {
            compiled.matches_char(ch)
        } else {
            verdicts.matches(ch)
        };
        if !matched {
            out.push(ch);
            continue;
        }
        match operation {
            CaseMod::UpperAll | CaseMod::UpperFirst => {
                out.push(crate::locale::simple_case_upper(ch))
            }
            CaseMod::LowerAll | CaseMod::LowerFirst => {
                out.push(crate::locale::simple_case_lower(ch))
            }
            CaseMod::ToggleAll | CaseMod::ToggleFirst if ch.is_lowercase() => {
                out.push(crate::locale::simple_case_upper(ch))
            }
            CaseMod::ToggleAll | CaseMod::ToggleFirst if ch.is_uppercase() => {
                out.push(crate::locale::simple_case_lower(ch))
            }
            CaseMod::ToggleAll | CaseMod::ToggleFirst => out.push(ch),
        }
    }
    out
}

#[cfg(test)]
mod param_case_pat_bitset_tests {
    use super::{apply_parameter_case_mod, compile_ascii_case_pattern, AsciiCasePattern, CaseMod};

    #[test]
    fn compiles_common_ascii_patterns_and_declines_complex_ones() {
        assert_eq!(compile_ascii_case_pattern(""), Some(AsciiCasePattern::Any));
        assert_eq!(compile_ascii_case_pattern("?"), Some(AsciiCasePattern::Any));
        assert_eq!(compile_ascii_case_pattern("*"), Some(AsciiCasePattern::Any));

        let vowels = compile_ascii_case_pattern("[aeiou]").expect("vowel class");
        assert!(vowels.matches_ascii_byte(b'a'));
        assert!(vowels.matches_ascii_byte(b'u'));
        assert!(!vowels.matches_ascii_byte(b'b'));
        assert!(!vowels.matches_char('é'));

        let neg = compile_ascii_case_pattern("[^aeiou]").expect("negated class");
        assert!(!neg.matches_ascii_byte(b'a'));
        assert!(neg.matches_ascii_byte(b'b'));
        assert!(neg.matches_char('é'));

        let range = compile_ascii_case_pattern("[a-c0-2]").expect("range class");
        assert!(range.matches_ascii_byte(b'b'));
        assert!(range.matches_ascii_byte(b'1'));
        assert!(!range.matches_ascii_byte(b'd'));

        assert_eq!(compile_ascii_case_pattern("[[:lower:]]"), None);
        assert_eq!(compile_ascii_case_pattern("[a][b]"), None);
        assert_eq!(compile_ascii_case_pattern("@(a|e)"), None);
        assert_eq!(compile_ascii_case_pattern("\\a"), None);
    }

    #[test]
    fn ascii_bitset_matches_all_and_first_case_operations() {
        assert_eq!(
            apply_parameter_case_mod("hello world", CaseMod::UpperAll, "[aeiou]"),
            "hEllO wOrld"
        );
        assert_eq!(
            apply_parameter_case_mod("HELLO WORLD", CaseMod::LowerAll, "[HW]"),
            "hELLO wORLD"
        );
        assert_eq!(
            apply_parameter_case_mod("abcxyz", CaseMod::UpperAll, "[a-c]"),
            "ABCxyz"
        );
        assert_eq!(
            apply_parameter_case_mod("hello", CaseMod::UpperAll, "[^aeiou]"),
            "HeLLo"
        );
        assert_eq!(
            apply_parameter_case_mod("Hello", CaseMod::ToggleAll, "[a-zA-Z]"),
            "hELLO"
        );
        assert_eq!(
            apply_parameter_case_mod("hello", CaseMod::UpperFirst, "[aeiouh]"),
            "Hello"
        );
        assert_eq!(
            apply_parameter_case_mod("hello", CaseMod::UpperFirst, "[aeiou]"),
            "hello"
        );
        assert_eq!(
            apply_parameter_case_mod("hello", CaseMod::UpperAll, "l"),
            "heLLo"
        );
    }

    #[test]
    fn utf8_values_preserve_non_ascii_semantics() {
        assert_eq!(
            apply_parameter_case_mod("héllo", CaseMod::UpperAll, "[aeiou]"),
            "héllO"
        );
        // GNU sh_modcase maps non-ASCII characters only under a UTF-8 locale
        // (`LC_ALL=C.UTF-8`: `HÉLLo`, `héllO`, `Éllo`; `LC_ALL=C` / Windows
        // default unset locale: `HéLLo`, `hÉllO`, `éllo`).
        let utf8 = crate::locale::is_utf8();
        assert_eq!(
            apply_parameter_case_mod("héllo", CaseMod::UpperAll, "[^aeiou]"),
            if utf8 { "HÉLLo" } else { "HéLLo" }
        );
        assert_eq!(
            apply_parameter_case_mod("HÉLLO", CaseMod::LowerAll, "[^AEIOU]"),
            if utf8 { "héllO" } else { "hÉllO" }
        );
        assert_eq!(
            apply_parameter_case_mod("éllo", CaseMod::UpperFirst, "[^aeiou]"),
            if utf8 { "Éllo" } else { "éllo" }
        );
    }
}
