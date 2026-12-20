//! Parameter transformation (`${var@op}`), shell quoting, ampersand expansion, and unit tests.

use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::executor) enum ParameterTransform {
    Quote,
    Escape,
    Assignment,
    Attributes,
    KeyValueQuoted,
    KeyValueSplit,
    Prompt,
    Upper,
    UpperFirst,
    Lower,
}

/// GNU subst.c:8944-8951 parameter_brace_transform +
/// valid_parameter_transform (subst.c:8898): when the text after the
/// parameter name is `@xform`, xform must be exactly one valid transform
/// character. Returns the base variable name when `inner` is such a
/// `name@junk` form with an invalid suffix; the caller then applies the
/// unset-NULL (subst.c:8927) vs fatal-error split. `#[...]` length forms
/// are excluded because GNU parses `#` first, so a later `@` is operand
/// text, not a transform operator.
pub(in crate::executor) fn invalid_at_transform_base(inner: &str) -> Option<&str> {
    // GNU subst.c:9978-10007 parameter_brace_expand: `${!PREFIX@}` /
    // `${!PREFIX*}` is the variable-name LIST form, decided before the
    // parameter_brace_transform validation — a bang-led head whose only
    // tail is the `@`/`*` list marker is never a transform introducer
    // (rubash#338: `${!v@}` was misread as `${!v` + empty `@` transform
    // and rejected as bad substitution through the set-variable gate).
    if let Some(head) = inner.strip_suffix(['@', '*']) {
        if let Some(name) = head.strip_prefix('!') {
            if !name.is_empty() && is_shell_name(name) {
                return None;
            }
        }
    }
    // GNU parameter_brace_transform reads the transform introducer as
    // the FIRST `@` outside any [...] subscript — for the special
    // parameters `@`/`*` themselves, the second character — and requires
    // everything after it to be exactly one valid transform character.
    // Splitting at the LAST `@` (rsplit_once) misread a chained form
    // like `v@Q@L` as variable `v@Q` with transform L and expanded it
    // silently empty; GNU reports a bad substitution (rubash#1271).
    // Another operator character at bracket depth 0 (`/`, `#`, `%`,
    // the `:-` family, `^`/`,`) ends the parameter name first, so the
    // `@` behind it is operand text, not an introducer.
    let scan_from = if inner.starts_with(['@', '*']) { 1 } else { 0 };
    let mut depth = 0usize;
    let mut at = None;
    for (index, ch) in inner.char_indices() {
        if index < scan_from {
            continue;
        }
        match ch {
            '[' => depth += 1,
            ']' => depth = depth.saturating_sub(1),
            '@' if depth == 0 => {
                at = Some(index);
                break;
            }
            '/' | '#' | '%' | '-' | '+' | '=' | '?' | '^' | ',' | ':' if depth == 0 => {
                return None;
            }
            _ => {}
        }
    }
    let (head, tail) = inner.split_at(at?);
    let tail = &tail[1..];
    let bracketed = head.ends_with(']') && head.contains('[');
    let valid_head = is_shell_name(head)
        || matches!(head, "@" | "*" | "!" | "?" | "-" | "$")
        || (!head.is_empty() && head.chars().all(|c: char| c.is_ascii_digit()))
        || head
            .strip_prefix('!')
            .is_some_and(|h: &str| is_shell_name(h) || (h.ends_with(']') && h.contains('[')));
    let valid_tail = tail.len() == 1
        && matches!(
            tail,
            "a" | "A" | "K" | "k" | "E" | "P" | "Q" | "U" | "u" | "L"
        );
    if !(valid_head || bracketed) || valid_tail {
        return None;
    }
    let base = head.split('[').next().unwrap_or(head);
    Some(base.strip_prefix('!').unwrap_or(base))
}

pub(in crate::executor) fn parse_parameter_transform(
    name: &str,
) -> Option<(&str, ParameterTransform)> {
    let (var_name, operation) = name.rsplit_once('@')?;
    let transform = match operation {
        "Q" => ParameterTransform::Quote,
        "E" => ParameterTransform::Escape,
        "A" => ParameterTransform::Assignment,
        "a" => ParameterTransform::Attributes,
        "K" => ParameterTransform::KeyValueQuoted,
        "k" => ParameterTransform::KeyValueSplit,
        "P" => ParameterTransform::Prompt,
        "U" => ParameterTransform::Upper,
        "u" => ParameterTransform::UpperFirst,
        "L" => ParameterTransform::Lower,
        _ => return None,
    };
    Some((var_name, transform))
}

pub(in crate::executor) fn apply_parameter_transform(
    value: &str,
    transform: ParameterTransform,
) -> String {
    match transform {
        // GNU string_transform (subst.c:8740) routes Q/K/k through
        // sh_quote_reusable and 'A' through string_var_assignment, whose
        // value part is also sh_quote_reusable (subst.c:8660).
        ParameterTransform::Quote => shell_reusable_quote(value),
        ParameterTransform::Escape => decode_ansi_c_escapes(value),
        ParameterTransform::Assignment => shell_reusable_quote(value),
        ParameterTransform::Attributes => String::new(),
        ParameterTransform::KeyValueQuoted => shell_reusable_quote(value),
        ParameterTransform::KeyValueSplit => shell_reusable_quote(value),
        ParameterTransform::Prompt => value.to_string(),
        // ${var@U}/${var@L} run the same casemod.c simple 1:1 mapping
        // as ${var^^}/${var,,} (rubash#1063).
        ParameterTransform::Upper => value
            .chars()
            .map(crate::locale::simple_case_upper)
            .collect(),
        ParameterTransform::UpperFirst => uppercase_first_char(value),
        ParameterTransform::Lower => value
            .chars()
            .map(crate::locale::simple_case_lower)
            .collect(),
    }
}

fn uppercase_first_char(value: &str) -> String {
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    let mut out = String::with_capacity(value.len());
    out.push(crate::locale::simple_case_upper(first));
    out.push_str(chars.as_str());
    out
}

pub(in crate::executor) fn format_key_value_transform_part(
    key: &str,
    value: &str,
    quoted: bool,
) -> String {
    if quoted {
        let quoted_key = quote_key_value_transform_key(key);
        let quoted_value = quote_array_value(value);
        format!("{quoted_key} {quoted_value}")
    } else {
        format!("{key} {value}")
    }
}

/// GNU assoc_to_kvpair (assoc.c:346) key quoting: $'...' for characters
/// that need ANSI-C quoting, double quotes when the key contains shell
/// metacharacters (sh_contains_shell_metas, lib/sh/stringlib.c) or is a
/// lone @ / * (ALL_ELEMENT_SUB), bare otherwise. Values are always
/// double-quoted by the caller.
fn quote_key_value_transform_key(key: &str) -> String {
    if key.is_empty() {
        return key.to_string();
    }
    if key
        .chars()
        .any(|ch| (ch as u32) < 0x20 || (ch as u32) == 0x7f)
    {
        let body = key
            .replace('\\', "\\\\")
            .replace('\'', "\\'")
            .replace('\n', "\\n")
            .replace('\r', "\\r");
        return format!("$'{body}'");
    }
    if key == "@" || key == "*" || key_value_word_contains_shell_metas(key) {
        return quote_array_value(key);
    }
    key.to_string()
}

/// sh_contains_shell_metas (lib/sh/stringlib.c): IFS whitespace, quoting
/// characters, shell metacharacters, reserved words, globbing characters,
/// expansion characters, ^, and tilde/hash in leading positions.
fn key_value_word_contains_shell_metas(word: &str) -> bool {
    for (index, ch) in word.char_indices() {
        match ch {
            ' ' | '\t' | '\n' | '\'' | '"' | '\\' | '|' | '&' | ';' | '(' | ')' | '<' | '>'
            | '!' | '{' | '}' | '*' | '[' | '?' | ']' | '^' | '$' | '`' => return true,
            '~' => {
                if index == 0 || word[..index].ends_with('=') || word[..index].ends_with(':') {
                    return true;
                }
            }
            '#' if index == 0 => {
                return true;
            }
            _ => {}
        }
    }
    false
}

pub(in crate::executor) fn shell_single_quote_assignment_value(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// GNU subst.c shouldexp_replacement (subst.c:9150-9181): the replacement
/// needs the strcreplace pass when it contains an unquoted `&`, a `\&`,
/// or a `\\` (an escaped backslash).
pub(super) fn shouldexp_replacement(replacement: &str) -> bool {
    let mut chars = replacement.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => match chars.peek() {
                Some('&') | Some('\\') => return true,
                Some(_) => {
                    chars.next();
                }
                None => {}
            },
            '&' => return true,
            _ => {}
        }
    }
    false
}

/// Expands `&` in a patsub replacement string to the matched text, like GNU
/// strcreplace (stringlib.c:180) called from pat_subst (subst.c:9252) with
/// flags 2: each `&` copies the match, `\&` is a literal `&`, and with
/// flag 2 `\\` is a literal backslash. Any other backslash stays literal
/// together with the character it precedes.
/// GNU sh_quote_reusable (lib/sh/shquote.c:353): render a value so it can be
/// reused as shell input — `''` for the empty string, `$'...'` (ansic_quote)
/// when any non-printing character is present, else `'...'` single quotes.
/// Used by the string transforms @Q/@K/@k and by string_var_assignment.
/// TODO(declare -p): subst.c's declare -p value rendering should share this
/// helper; it is intentionally left untouched in this pass.
pub(in crate::executor) fn shell_reusable_quote(value: &str) -> String {
    if value.is_empty() {
        return "''".to_string();
    }
    // Raw-byte marker pairs carry bytes that never form printable
    // characters; decode them to the byte view first so the ansic form
    // quotes per GNU strtrans.c ansic_quote (one octal escape per
    // non-printable byte, printable multibyte runs verbatim).
    // Only a genuine E000+payload pair marks stored raw bytes (rubash#1060):
    // a literal user U+E000 decodes through to a printable PUA char and
    // takes the normal char paths below.
    if crate::executor::substitution_metadata::has_raw_byte_marker_pair(value) {
        let bytes =
            crate::executor::substitution_metadata::decode_raw_byte_markers(value.as_bytes());
        return ansic_quote_bytes(&bytes);
    }
    let visible = crate::locale::decode_to_visible_text(value);
    let quoted = if ansic_should_quote_value(&visible) {
        ansic_quote_value(&visible)
    } else {
        shell_single_quote_assignment_value(&visible)
    };
    // rubash#3921 (@Q round-trip): the quoted form above is VISIBLE
    // text — a lone U+E000 + payload pair in it folds to a NUL byte
    // at the next decode boundary (`q="${w2@Q}"` stored quote+NUL+
    // quote, GNU stores the 4-char `'...'` form). The expansion result
    // is transport text everywhere else, so re-spell the marker-zone
    // chars as E400 pairs; the assignment boundary stores it verbatim
    // and the stdout sink decodes it exactly once. The quoters above
    // run on the visible text deliberately: under a non-UTF-8 locale
    // they octal-escape the PUA bytes themselves, and escaping first
    // would octal-escape the E400 introducer instead.
    crate::executor::substitution_metadata::escape_marker_zone_chars(&quoted)
}

/// GNU strtrans.c ansic_quote over the raw byte string: named C escapes,
/// printable multibyte runs verbatim, one 3-digit octal escape per
/// non-printable or invalid byte (utf8_mbstrlen walks one byte at a time).
fn ansic_quote_bytes(bytes: &[u8]) -> String {
    let mut output = String::from("$'");
    let mut rest: &[u8] = bytes;
    while !rest.is_empty() {
        match std::str::from_utf8(rest) {
            Ok(text) => {
                push_ansic_escaped_chars(&mut output, text.chars());
                break;
            }
            Err(error) => {
                let valid = error.valid_up_to();
                if let Ok(text) = std::str::from_utf8(&rest[..valid]) {
                    push_ansic_escaped_chars(&mut output, text.chars());
                }
                output.push_str(&format!("\\{:03o}", rest[valid]));
                rest = &rest[valid + 1..];
            }
        }
    }
    output.push('\'');
    output
}

fn push_ansic_escaped_chars(output: &mut String, chars: impl Iterator<Item = char>) {
    // R8: one locale read per walk, not per character.
    let utf8 = crate::locale::is_utf8();
    for ch in chars {
        match ch {
            crate::executor::markers::QUOTED_WORD_PREFIX => output.push_str("\\E"),
            '\x07' => output.push_str("\\a"),
            '\x08' => output.push_str("\\b"),
            '\x0b' => output.push_str("\\v"),
            '\x0c' => output.push_str("\\f"),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            '\\' => output.push_str("\\\\"),
            '\'' => output.push_str("\\'"),
            c if is_ansic_printable(c, utf8) => output.push(c),
            c => {
                let mut buffer = [0u8; 4];
                for byte in c.encode_utf8(&mut buffer).as_bytes() {
                    output.push_str(&format!("\\{byte:03o}"));
                }
            }
        }
    }
}

/// GNU ansic_shouldquote (lib/sh/strtrans.c:341): $'...' quoting is used when
/// the string contains any character that is not printable in the locale
/// (ISPRINT for ASCII bytes, iswprint for the rest).
fn ansic_should_quote_value(value: &str) -> bool {
    // R8: one locale read per walk, not per character.
    let utf8 = crate::locale::is_utf8();
    value.chars().any(|ch| !is_ansic_printable(ch, utf8))
}

fn is_ansic_printable(ch: char, utf8: bool) -> bool {
    if ch.is_ascii() {
        (0x20..=0x7e).contains(&(ch as u8))
    } else {
        // Non-ASCII bytes go through mbrtowc + iswprint in GNU; valid UTF-8
        // non-ASCII code points that are not control characters print —
        // but only in a UTF-8 locale: ansic_quote's multibyte pass-through
        // (strtrans.c:266-282) is the UTF-8-locale branch, and under
        // LC_ALL=C every byte >= 0x80 is escaped octal instead
        // (rubash#1464). The iswprint verdict is glibc's print class —
        // locale.rs is_glibc_cntrl adds the line/paragraph separators
        // U+2028/U+2029 that Rust's is_control() misses (rubash#3946).
        utf8 && !crate::locale::is_glibc_cntrl(ch)
    }
}

/// GNU ansic_quote (lib/sh/strtrans.c:230): `$'...'` with named escapes for
/// \a \b \e(\E) \f \n \r \t \v, `\\` and `\'` doubled, printable characters
/// copied verbatim, and every other byte rendered as a 3-digit octal escape.
fn ansic_quote_value(value: &str) -> String {
    let mut output = String::from("$'");
    // R8: one locale read per walk, not per character.
    let utf8 = crate::locale::is_utf8();
    for ch in value.chars() {
        match ch {
            crate::executor::markers::QUOTED_WORD_PREFIX => output.push_str("\\E"),
            '\x07' => output.push_str("\\a"),
            '\x08' => output.push_str("\\b"),
            '\x0b' => output.push_str("\\v"),
            '\x0c' => output.push_str("\\f"),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            '\\' => output.push_str("\\\\"),
            '\'' => output.push_str("\\'"),
            c if is_ansic_printable(c, utf8) => output.push(c),
            c => {
                // GNU walks unsigned bytes; each non-printable byte becomes
                // \NNN, so encode the UTF-8 byte sequence byte-for-byte.
                let mut buffer = [0u8; 4];
                for byte in c.encode_utf8(&mut buffer).as_bytes() {
                    output.push_str(&format!("\\{byte:03o}"));
                }
            }
        }
    }
    output.push('\'');
    output
}

/// Expands `&` in a patsub replacement string to the matched text, like Bash
/// (subst.c replace_pattern): `&` copies the match, `\&` is a literal `&`.
pub(super) fn expand_replacement_amp(matched: &str, replacement: &str) -> String {
    let mut output = String::new();
    let mut chars = replacement.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '&' => output.push_str(matched),
            '\\' => match chars.peek() {
                Some('&') => {
                    chars.next();
                    output.push('&');
                }
                Some('\\') => {
                    chars.next();
                    output.push('\\');
                }
                _ => output.push('\\'),
            },
            _ => output.push(ch),
        }
    }
    output
}

pub(super) fn replace_with_amp(
    value: &str,
    pattern: &str,
    replacement: &str,
    global: bool,
    nocase: bool,
    expand_amp: bool,
) -> String {
    let mut output = String::new();
    let mut last = 0;
    let mut replaced = false;
    for (index, matched) in LiteralMatches::new(value, pattern, nocase) {
        if replaced && !global {
            break;
        }
        output.push_str(&value[last..index]);
        if expand_amp {
            output.push_str(&expand_replacement_amp(matched, replacement));
        } else {
            output.push_str(replacement);
        }
        last = index + matched.len();
        replaced = true;
    }
    output.push_str(&value[last..]);
    output
}

/// Literal occurrences of `needle` in `value` as (byte offset, matched
/// text), case-folded when nocase is set (GNU match_upattern uses
/// FNMATCH_IGNCASE for the no-wildcard fast path too, subst.c:5382). The
/// matched text is sliced from the original value so `&` replacement
/// expands to the actual case-preserved match.
struct LiteralMatches<'a> {
    value: &'a str,
    chars: Vec<(usize, char)>,
    needle_chars: Vec<char>,
    nocase: bool,
    pos: usize,
}

impl<'a> LiteralMatches<'a> {
    fn new(value: &'a str, needle: &'a str, nocase: bool) -> Self {
        Self {
            value,
            chars: value.char_indices().collect(),
            needle_chars: needle.chars().collect(),
            nocase,
            pos: 0,
        }
    }
}

impl<'a> Iterator for LiteralMatches<'a> {
    type Item = (usize, &'a str);

    fn next(&mut self) -> Option<Self::Item> {
        let n = self.needle_chars.len();
        if n == 0 {
            return None;
        }
        while self.pos + n <= self.chars.len() {
            let hit = (0..n).all(|k| {
                let (_, vc) = self.chars[self.pos + k];
                let nc = self.needle_chars[k];
                if self.nocase {
                    vc.to_lowercase().eq(nc.to_lowercase())
                } else {
                    vc == nc
                }
            });
            if hit {
                let (byte_index, _) = self.chars[self.pos];
                let matched_len: usize = self.chars[self.pos..self.pos + n]
                    .iter()
                    .map(|(_, ch)| ch.len_utf8())
                    .sum();
                let matched = &self.value[byte_index..byte_index + matched_len];
                self.pos += n;
                return Some((byte_index, matched));
            }
            self.pos += 1;
        }
        None
    }
}

/// Plain-string pattern replacement honoring `&` expansion.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_replacement_matches_empty_value() {
        assert_eq!(
            replace_parameter_pattern("", "*", "w", false, false, true, false),
            "w"
        );
    }

    #[test]
    fn ampersand_expansion_follows_shopt() {
        // shopt patsub_replacement on: & copies the match (subst.c:9252).
        assert_eq!(
            replace_parameter_pattern("abcd", "b", "x&y", false, false, true, false),
            "axbycd"
        );
        // shopt off: & stays literal (no MATCH_EXPREP, subst.c:9430-9431).
        assert_eq!(
            replace_parameter_pattern("abcd", "b", "x&y", false, false, false, false),
            "ax&ycd"
        );
    }

    #[test]
    fn escaped_ampersand_and_backslash_are_literal() {
        // strcreplace flags=2 (stringlib.c:223-226): \& -> &, \\ -> \.
        assert_eq!(
            replace_parameter_pattern("abcd", "b", "\\&", false, false, true, false),
            "a&cd"
        );
        assert_eq!(
            replace_parameter_pattern("abcd", "b", "\\\\", false, false, true, false),
            "a\\cd"
        );
    }

    #[test]
    fn global_substitution_treats_hash_anchor_as_literal() {
        // subst.c:9452-9453: MATCH_GLOBREP forces MATCH_ANY, so a leading
        // `#` in a `//` substitution is a literal pattern character.
        assert_eq!(
            replace_parameter_pattern("abc", "#abc", "foo", true, false, true, false),
            "abc"
        );
        assert_eq!(
            replace_parameter_pattern("abc", "#a", "foo", false, false, true, false),
            "foobc"
        );
    }

    #[test]
    fn anchored_empty_pattern_inserts_replacement() {
        // pat_subst:9197-9229: null pattern + MATCH_BEG prefixes REP with
        // `&` expanding to the empty match.
        assert_eq!(
            replace_parameter_pattern("one", "#", "&two", false, false, true, false),
            "twoone"
        );
        assert_eq!(
            replace_parameter_pattern("one", "%", "&two", false, false, true, false),
            "onetwo"
        );
    }

    #[test]
    fn shortest_suffix_glob_preserves_quoted_value_apostrophe() {
        assert_eq!(
            remove_matching_suffix("x'a'y", "*a*", MatchLength::Shortest, false),
            "x'"
        );
    }

    #[test]
    fn issue_608_literal_removal_single_candidate() {
        // GNU bash 5.3.20 verdicts (subst.c match_upattern): a
        // plain-literal pattern can only match the single fragment of
        // exactly its own length, for both match lengths — the fast
        // path must reproduce the boundary walk exactly.
        let v = "abcdefghijklmnopqrstuvwxyz";
        assert_eq!(
            remove_matching_prefix(v, "Q", MatchLength::Shortest, false),
            v
        );
        assert_eq!(
            remove_matching_prefix(v, "Q", MatchLength::Longest, false),
            v
        );
        assert_eq!(
            remove_matching_suffix(v, "Q", MatchLength::Shortest, false),
            v
        );
        assert_eq!(
            remove_matching_suffix(v, "Q", MatchLength::Longest, false),
            v
        );
        assert_eq!(
            remove_matching_prefix(v, "a", MatchLength::Shortest, false),
            "bcdefghijklmnopqrstuvwxyz"
        );
        assert_eq!(
            remove_matching_prefix(v, "abc", MatchLength::Longest, false),
            "defghijklmnopqrstuvwxyz"
        );
        assert_eq!(
            remove_matching_suffix(v, "xyz", MatchLength::Longest, false),
            "abcdefghijklmnopqrstuvw"
        );
        assert_eq!(
            remove_matching_suffix(v, "z", MatchLength::Shortest, false),
            "abcdefghijklmnopqrstuvwxy"
        );
        // Empty pattern matches only the empty fragment: no-op.
        assert_eq!(
            remove_matching_prefix(v, "", MatchLength::Shortest, false),
            v
        );
        assert_eq!(
            remove_matching_suffix(v, "", MatchLength::Longest, false),
            v
        );
        // A pattern longer than the value can never match.
        assert_eq!(
            remove_matching_prefix("ab", "abc", MatchLength::Shortest, false),
            "ab"
        );
        assert_eq!(
            remove_matching_suffix("ab", "abc", MatchLength::Shortest, false),
            "ab"
        );
        // A literal containing a space is still the literal class.
        assert_eq!(
            remove_matching_prefix("a b c", "a ", MatchLength::Shortest, false),
            "b c"
        );
        // Multibyte value: the single candidate is a byte length, so a
        // match must land on a char boundary.
        assert_eq!(
            remove_matching_prefix("héllo", "h", MatchLength::Shortest, false),
            "éllo"
        );
        assert_eq!(
            remove_matching_suffix("héllo", "o", MatchLength::Shortest, false),
            "héll"
        );
        // Case stays sensitive even though pat_subst honors nocasematch
        // elsewhere: GNU removal matching does not fold (verified
        // against the 5.3.20 oracle with nocasematch set).
        assert_eq!(
            remove_matching_prefix("ABC", "a", MatchLength::Shortest, false),
            "ABC"
        );
        assert_eq!(
            remove_matching_suffix("ABC", "c", MatchLength::Shortest, false),
            "ABC"
        );
        // Glob patterns keep the general walk (GNU verdicts).
        assert_eq!(
            remove_matching_prefix("aXbXc", "*X", MatchLength::Shortest, false),
            "bXc"
        );
        assert_eq!(
            remove_matching_prefix("aXbXc", "*X", MatchLength::Longest, false),
            "c"
        );
        assert_eq!(
            remove_matching_suffix("aXbXc", "X*", MatchLength::Shortest, false),
            "aXb"
        );
        assert_eq!(
            remove_matching_suffix("aXbXc", "X*", MatchLength::Longest, false),
            "a"
        );
    }

    #[test]
    fn issue_608_normalize_backslashes_marker_free_is_identity() {
        // Patterns without either internal backslash marker are already
        // normalized; the rewrite passes must not fire.
        assert_eq!(normalize_parameter_pattern_backslashes("abc"), "abc");
        assert_eq!(normalize_parameter_pattern_backslashes("a/b?c"), "a/b?c");
        // Marker-carrying patterns still normalize to a real backslash.
        let data_marked = format!("a{}b", crate::executor::markers::DATA_BACKSLASH);
        assert_eq!(
            normalize_parameter_pattern_backslashes(&data_marked),
            "a\\b"
        );
        let literal_marked = format!("a{}b", crate::executor::markers::PATTERN_LITERAL_BACKSLASH);
        assert_eq!(
            normalize_parameter_pattern_backslashes(&literal_marked),
            "a\\b"
        );
    }

    #[test]
    fn issue_3963_literal_backslash_markers_convert_one_for_one() {
        // rubash#3963: each literal-backslash marker is ONE literal
        // backslash (the decoder already consumed the source `\\`
        // pair), so two markers normalize to two real backslashes and
        // the literal search matches a backslash PAIR in the value,
        // exactly like GNU pat_subst. Byte-compared against GNU
        // bash 5.3.20 (script-file mode): `x='a\\b\c'`,
        // `${x//\\\\/@}` is `a@b\c`, not `a@@b@c`.
        let pair = crate::executor::markers::PATTERN_LITERAL_BACKSLASH_STR.repeat(2);
        assert_eq!(normalize_parameter_pattern_backslashes(&pair), "\\\\");
        assert_eq!(
            replace_parameter_pattern("a\\\\b\\c", &pair, "@", true, false, false, false),
            "a@b\\c"
        );
        assert_eq!(
            replace_parameter_pattern("a\\\\b\\c", &pair, "@", false, false, false, false),
            "a@b\\c"
        );
        // A value with three backslashes: the pair matches once and the
        // scan resumes past it, leaving the third backslash.
        assert_eq!(
            replace_parameter_pattern("a\\\\\\b", &pair, "@", true, false, false, false),
            "a@\\b"
        );
    }

    #[test]
    fn global_replace_matches_empty_extglob_spans() {
        // rubash#1091: GNU subst.c pat_subst global loop + match_upattern
        // MATCH_ANY (p1 ranges down to p itself) replaces the empty match
        // at every gap, copying one character past it (pat_subst:9286-9304)
        // — `*(a)`/`?(x)` are not skips. Byte-compared against GNU 5.3.20
        // (script-file mode).
        assert_eq!(
            replace_parameter_pattern("abac", "*(a)", "Q", true, false, false, true),
            "QQbQQc"
        );
        assert_eq!(
            replace_parameter_pattern("x", "*(y)", "Q", true, false, false, true),
            "Qx"
        );
        assert_eq!(
            replace_parameter_pattern("aaab", "*(a)", "Q", true, false, false, true),
            "QQb"
        );
        assert_eq!(
            replace_parameter_pattern("abc", "?(x)", "Q", true, false, false, true),
            "QaQbQc"
        );
        assert_eq!(
            replace_parameter_pattern("ab", "*(b)", "Q", true, false, false, true),
            "QaQ"
        );
        assert_eq!(
            replace_parameter_pattern("abac", "*(z)", "Q", true, false, false, true),
            "QaQbQaQc"
        );
        // Single (non-global) replacement keeps longest-at-leftmost: an
        // empty seed never beats a longer match at the same start, and a
        // zero-length single match inserts without consuming.
        assert_eq!(
            replace_parameter_pattern("abac", "*(a)", "Q", false, false, false, true),
            "Qbac"
        );
        assert_eq!(
            replace_parameter_pattern("abc", "?(x)", "Q", false, false, false, true),
            "Qabc"
        );
        // `+(...)` never matches empty: no seed, behavior unchanged.
        assert_eq!(
            replace_parameter_pattern("aaab", "+(a)", "Q", true, false, false, true),
            "Qb"
        );
        assert_eq!(
            replace_parameter_pattern("abac", "*", "Q", true, false, false, true),
            "Q"
        );
        assert_eq!(
            replace_parameter_pattern("abac", "?", "Q", true, false, false, true),
            "QQQQ"
        );
    }
}
