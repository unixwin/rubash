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
    let bytes = inner.as_bytes();
    let scan_from = usize::from(matches!(bytes.first(), Some(b'@' | b'*')));
    let mut depth = 0usize;
    let mut at = None;
    for (index, &byte) in bytes.iter().enumerate().skip(scan_from) {
        match byte {
            b'[' => depth += 1,
            b']' => depth = depth.saturating_sub(1),
            b'@' if depth == 0 => {
                at = Some(index);
                break;
            }
            b'/' | b'#' | b'%' | b'-' | b'+' | b'=' | b'?' | b'^' | b',' | b':' if depth == 0 => {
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
        || (!head.is_empty() && head.as_bytes().iter().all(u8::is_ascii_digit))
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
        ParameterTransform::Upper => crate::locale::simple_uppercase(value),
        ParameterTransform::UpperFirst => uppercase_first_char(value),
        ParameterTransform::Lower => crate::locale::simple_lowercase(value),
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
    if !value.as_bytes().contains(&b'\'') {
        let mut out = String::with_capacity(value.len() + 2);
        out.push('\'');
        out.push_str(value);
        out.push('\'');
        return out;
    }
    let mut out = String::with_capacity(value.len() + 6);
    out.push('\'');
    let mut rest = value;
    while let Some(pos) = rest.as_bytes().iter().position(|&b| b == b'\'') {
        out.push_str(&rest[..pos]);
        out.push_str("'\\''");
        rest = &rest[pos + 1..];
    }
    out.push_str(rest);
    out.push('\'');
    out
}

/// GNU subst.c shouldexp_replacement (subst.c:9150-9181): the replacement
/// needs the strcreplace pass when it contains an unquoted `&`, a `\&`,
/// or a `\\` (an escaped backslash).
pub(super) fn shouldexp_replacement(replacement: &str) -> bool {
    let bytes = replacement.as_bytes();
    if !bytes.iter().any(|&b| b == b'&' || b == b'\\') {
        return false;
    }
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
#[inline]
fn push_octal_escape(output: &mut String, byte: u8) {
    let buf = [
        b'\\',
        b'0' + (byte >> 6),
        b'0' + ((byte >> 3) & 7),
        b'0' + (byte & 7),
    ];
    if let Ok(s) = std::str::from_utf8(&buf) {
        output.push_str(s);
    }
}

pub(in crate::executor) fn shell_reusable_quote(value: &str) -> String {
    if value.is_empty() {
        return "''".to_string();
    }
    // Fast path for pure ASCII: cannot contain U+E000/U+E400 raw-byte markers
    // or multibyte characters, and ASCII printability (0x20..=0x7e) is
    // locale-independent. Avoids decode_to_visible_text, locale::is_utf8(),
    // and escape_marker_zone_chars intermediate allocations.
    if value.is_ascii() {
        if value
            .as_bytes()
            .iter()
            .any(|&b| !(0x20..=0x7e).contains(&b))
        {
            return ansic_quote_value_with_utf8(value, true);
        }
        return shell_single_quote_assignment_value(value);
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
    let utf8 = crate::locale::is_utf8();
    let quoted = if ansic_should_quote_value(&visible, utf8) {
        ansic_quote_value_with_utf8(&visible, utf8)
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
    let mut output = String::with_capacity(bytes.len() + 8);
    output.push_str("$'");
    let utf8 = crate::locale::is_utf8();
    let mut rest: &[u8] = bytes;
    while !rest.is_empty() {
        match std::str::from_utf8(rest) {
            Ok(text) => {
                push_ansic_escaped_str(&mut output, text, utf8);
                break;
            }
            Err(error) => {
                let valid = error.valid_up_to();
                if let Ok(text) = std::str::from_utf8(&rest[..valid]) {
                    push_ansic_escaped_str(&mut output, text, utf8);
                }
                push_octal_escape(&mut output, rest[valid]);
                rest = &rest[valid + 1..];
            }
        }
    }
    output.push('\'');
    output
}

fn push_ansic_escaped_str(output: &mut String, mut rest: &str, utf8: bool) {
    while !rest.is_empty() {
        let stop = rest
            .as_bytes()
            .iter()
            .position(|&b| !(0x20..=0x7e).contains(&b) || b == b'\\' || b == b'\'');
        let Some(pos) = stop else {
            output.push_str(rest);
            return;
        };
        if pos > 0 {
            output.push_str(&rest[..pos]);
        }
        let mut chars = rest[pos..].chars();
        if let Some(ch) = chars.next() {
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
                    for &byte in c.encode_utf8(&mut buffer).as_bytes() {
                        push_octal_escape(output, byte);
                    }
                }
            }
        }
        rest = chars.as_str();
    }
}

/// GNU ansic_shouldquote (lib/sh/strtrans.c:341): $'...' quoting is used when
/// the string contains any character that is not printable in the locale
/// (ISPRINT for ASCII bytes, iswprint for the rest).
fn ansic_should_quote_value(value: &str, utf8: bool) -> bool {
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
fn ansic_quote_value_with_utf8(value: &str, utf8: bool) -> String {
    let mut output = String::with_capacity(value.len() + 6);
    output.push_str("$'");
    push_ansic_escaped_str(&mut output, value, utf8);
    output.push('\'');
    output
}

/// Expands `&` in a patsub replacement string to the matched text, like Bash
/// (subst.c replace_pattern): `&` copies the match, `\&` is a literal `&`.
#[inline]
pub(super) fn push_expanded_replacement(
    output: &mut String,
    matched: &str,
    replacement: &str,
    expand_amp: bool,
) {
    if !expand_amp {
        output.push_str(replacement);
        return;
    }
    let mut rest = replacement;
    while let Some(pos) = rest
        .as_bytes()
        .iter()
        .position(|&b| b == b'&' || b == b'\\')
    {
        if pos > 0 {
            output.push_str(&rest[..pos]);
        }
        if rest.as_bytes()[pos] == b'&' {
            output.push_str(matched);
            rest = &rest[pos + 1..];
        } else {
            match rest.as_bytes().get(pos + 1).copied() {
                Some(b'&') => {
                    output.push('&');
                    rest = &rest[pos + 2..];
                }
                Some(b'\\') => {
                    output.push('\\');
                    rest = &rest[pos + 2..];
                }
                _ => {
                    output.push('\\');
                    rest = &rest[pos + 1..];
                }
            }
        }
    }
    output.push_str(rest);
}

pub(super) fn expand_replacement_amp(matched: &str, replacement: &str) -> String {
    let mut output = String::with_capacity(replacement.len());
    push_expanded_replacement(&mut output, matched, replacement, true);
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
    if pattern.is_empty() {
        return value.to_string();
    }
    if !nocase {
        // Zero-alloc byte search for case-sensitive literal replacement.
        if !global {
            let Some(index) = value.find(pattern) else {
                return value.to_string();
            };
            let mut output = String::with_capacity(value.len() + replacement.len());
            output.push_str(&value[..index]);
            push_expanded_replacement(&mut output, pattern, replacement, expand_amp);
            output.push_str(&value[index + pattern.len()..]);
            return output;
        }
        let mut matches = value.match_indices(pattern);
        let Some((first_idx, first_matched)) = matches.next() else {
            return value.to_string();
        };
        let mut output = String::with_capacity(value.len());
        output.push_str(&value[..first_idx]);
        push_expanded_replacement(&mut output, first_matched, replacement, expand_amp);
        let mut last = first_idx + first_matched.len();
        for (index, matched) in matches {
            output.push_str(&value[last..index]);
            push_expanded_replacement(&mut output, matched, replacement, expand_amp);
            last = index + matched.len();
        }
        output.push_str(&value[last..]);
        return output;
    }
    if value.is_ascii() && pattern.is_ascii() {
        let vb = value.as_bytes();
        let pb = pattern.as_bytes();
        let plen = pb.len();
        let mut output = String::with_capacity(value.len());
        let mut last = 0;
        let mut pos = 0;
        while pos + plen <= vb.len() {
            if vb[pos..pos + plen].eq_ignore_ascii_case(pb) {
                output.push_str(&value[last..pos]);
                let matched = &value[pos..pos + plen];
                push_expanded_replacement(&mut output, matched, replacement, expand_amp);
                pos += plen;
                last = pos;
                if !global {
                    break;
                }
            } else {
                pos += 1;
            }
        }
        if last == 0 {
            return value.to_string();
        }
        output.push_str(&value[last..]);
        return output;
    }
    let mut output = String::with_capacity(value.len());
    let mut last = 0;
    let mut replaced = false;
    for (index, matched) in LiteralMatches::new(value, pattern, nocase) {
        if replaced && !global {
            break;
        }
        output.push_str(&value[last..index]);
        push_expanded_replacement(&mut output, matched, replacement, expand_amp);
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
mod tests;

#[cfg(test)]
mod fastpath_tests {
    use super::*;

    #[test]
    fn ascii_case_quote_and_literal_replace_fastpaths_match_gnu() {
        assert_eq!(
            apply_parameter_transform("hello_world_123", ParameterTransform::Upper),
            "HELLO_WORLD_123"
        );
        assert_eq!(
            apply_parameter_transform("HELLO_WORLD_123", ParameterTransform::Lower),
            "hello_world_123"
        );
        assert_eq!(
            apply_parameter_transform("hello", ParameterTransform::UpperFirst),
            "Hello"
        );
        assert_eq!(shell_reusable_quote(""), "''");
        assert_eq!(shell_reusable_quote("hello world"), "'hello world'");
        assert_eq!(shell_reusable_quote("a'b'c"), "'a'\\''b'\\''c'");
        assert_eq!(shell_reusable_quote("a\nb\x01"), "$'a\\nb\\001'");
        assert_eq!(
            replace_with_amp("foo bar foo", "foo", "[&]", false, false, true),
            "[foo] bar foo"
        );
        assert_eq!(
            replace_with_amp("foo bar foo", "foo", "[&]", true, false, true),
            "[foo] bar [foo]"
        );
        assert_eq!(
            replace_with_amp("Foo bar fOO", "foo", "[&]", true, true, true),
            "[Foo] bar [fOO]"
        );
    }
}
