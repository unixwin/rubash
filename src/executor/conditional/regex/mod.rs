use crate::executor::arithmetic::plain_variable_subscript_index;
use crate::executor::is_shell_name;
use crate::parser::QuoteKind;

pub(super) fn conditional_numeric_matches(left_val: i128, op: &str, right_val: i128) -> bool {
    match op {
        "-eq" => left_val == right_val,
        "-ne" => left_val != right_val,
        "-lt" => left_val < right_val,
        "-le" => left_val <= right_val,
        "-gt" => left_val > right_val,
        "-ge" => left_val >= right_val,
        _ => false,
    }
}

/// A `[[ ]]` arithmetic operand that is a plain, unambiguous decimal literal.
/// GNU test.c:357 arithcomp -> evalexp (expr.c) reads such a token as its own
/// value: no expansion, no assignment, no octal/sign/base reinterpretation.
/// Only that exact class is whitelisted — a multi-digit leading zero takes
/// GNU strlong's octal arm (`[[ 010 -eq 8 ]]` is true), a sign goes through
/// the unary operators, an overflow takes strlong's wrapping/error arm, and
/// any `$`/`[`/quote carrier spelling is not a literal at all. Every rejected
/// shape returns None and keeps the full expand+eval path.
fn cond_arith_decimal_literal(raw: &str) -> Option<i128> {
    let bytes = raw.as_bytes();
    if bytes.is_empty() || !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    if bytes.len() > 1 && bytes[0] == b'0' {
        return None;
    }
    raw.parse::<i64>().ok().map(|value| value as i128)
}

pub(super) fn cond_fast_arith_operand(
    raw: &str,
    env_vars: &crate::shell::var_table::VarTable,
) -> Option<i128> {
    if let Some(value) = cond_arith_decimal_literal(raw) {
        return Some(value);
    }
    let name = raw.strip_prefix('$').unwrap_or(raw);
    // `"$name"` carries the lexer's terminal PARAM_NAME_END_MARKER (the
    // quote boundary that ended the unbraced name). The marker is transport
    // metadata expansion drops, not name text; a single trailing one keeps
    // the same plain scalar read. Anything embedded still fails is_shell_name.
    let name = name
        .strip_suffix(crate::executor::markers::PARAM_NAME_END_MARKER)
        .unwrap_or(name);
    if name != raw || is_shell_name(raw) {
        // Conditional arithmetic compares intmax_t (test.c:357 arithcomp ->
        // expr.c evalexp); the shared subscript helper deliberately parses
        // i128 for array indices. Keep out-of-intmax text on the slow
        // evaluator, whose decimal literal wraps exactly like GNU.
        plain_variable_subscript_index(name, env_vars).filter(|value| *value <= i64::MAX as i128)
    } else {
        None
    }
}

pub(super) type ConditionalRegexCompileResult =
    Result<std::rc::Rc<CompiledConditionalRegex>, ConditionalRegexCompileError>;

/// Lightweight failure marker for `[[ =~ ]]` compilation. Callers only
/// branch on success/failure: the user-facing regerror text is derived
/// syntactically from the pattern in regexp_error_reason, so no regex
/// crate error object (and no fabricated regex-crate failure) is
/// needed here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct ConditionalRegexCompileError;

impl std::fmt::Display for ConditionalRegexCompileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("invalid conditional regular expression")
    }
}

impl std::error::Error for ConditionalRegexCompileError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ConditionalRegexCacheKey {
    raw_pattern: String,
    byte_mode: bool,
    case_insensitive: bool,
}

impl ConditionalRegexCacheKey {
    pub(super) fn new(pattern: &str, byte_mode: bool, case_insensitive: bool) -> Self {
        Self {
            raw_pattern: pattern.to_string(),
            byte_mode,
            case_insensitive,
        }
    }
}

pub(super) struct ConditionalRegexCacheEntry {
    key: ConditionalRegexCacheKey,
    result: ConditionalRegexCompileResult,
}

thread_local! {
    /// Bounded move-to-front cache of `[[ =~ ]]` compile results. The
    /// vec stays small enough that linear scans are cheaper than a map
    /// while insertion order provides simple LRU behavior: lookups move
    /// their entry to the front and insertion truncates the tail.
    pub(super) static CONDITIONAL_REGEX_CACHE: std::cell::RefCell<Vec<ConditionalRegexCacheEntry>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

pub(super) const CONDITIONAL_REGEX_CACHE_CAP: usize = 64;

pub(super) fn conditional_regex_cache_lookup(
    pattern: &str,
    byte_mode: bool,
    case_insensitive: bool,
) -> Option<ConditionalRegexCompileResult> {
    CONDITIONAL_REGEX_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        let position = cache.iter().position(|entry| {
            entry.key.byte_mode == byte_mode
                && entry.key.case_insensitive == case_insensitive
                && entry.key.raw_pattern == pattern
        })?;
        let entry = cache.remove(position);
        let result = entry.result.clone();
        cache.insert(0, entry);
        Some(result)
    })
}

pub(super) fn conditional_regex_cache_store(
    key: ConditionalRegexCacheKey,
    result: ConditionalRegexCompileResult,
) {
    CONDITIONAL_REGEX_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if let Some(position) = cache.iter().position(|entry| entry.key == key) {
            cache.remove(position);
        }
        cache.insert(0, ConditionalRegexCacheEntry { key, result });
        cache.truncate(CONDITIONAL_REGEX_CACHE_CAP);
    });
}

pub(super) fn contains_extglob_pattern(pattern: &str) -> bool {
    let bytes = pattern.as_bytes();
    let mut i = 0;
    while i + 1 < bytes.len() {
        if bytes[i + 1] == b'(' && matches!(bytes[i], b'@' | b'*' | b'+' | b'?' | b'!') {
            return true;
        }
        i += 1;
    }
    false
}

/// Whether the raw spelling of a `[[ == ]]` / `[[ != ]]` RHS carries an
/// extglob group operator in an unquoted span. GNU forces
/// `extended_glob = 1` for the conditional pattern test
/// (execute_cmd.c:4116-4118) and expands the RHS with mode 1
/// (execute_cmd.c:4068), so quoting inside a group only makes the quoted
/// characters literal — the group itself stays live, with or without
/// `shopt extglob`. The cooked pattern cannot carry this decision (a
/// fully quoted `"@(a)"` cooks to text shaped like a group), so the raw
/// spelling is scanned: nested expansion bodies, backslash escapes and
/// quoted spans are skipped as units, and only an operator character met
/// in the remaining unquoted text counts.
pub(super) fn raw_rhs_has_unquoted_extglob_group(raw: &str) -> bool {
    if !contains_extglob_pattern(raw) {
        return false;
    }
    if !raw
        .as_bytes()
        .iter()
        .any(|&b| matches!(b, b'\\' | b'$' | b'\'' | b'"' | b'`'))
    {
        return true;
    }
    let chars: Vec<char> = raw.chars().collect();
    let mut index = 0;
    while index < chars.len() {
        if let Some(next) = crate::parser::pathname_pattern::skip_nested_expansion(&chars, index) {
            index = next;
            continue;
        }
        if chars[index] == '\\' {
            index += 2;
            continue;
        }
        if let Some((_, _, end)) = raw_quote_at(&chars, index) {
            index = end + 1;
            continue;
        }
        if matches!(chars[index], '@' | '*' | '+' | '?' | '!') && chars.get(index + 1) == Some(&'(')
        {
            return true;
        }
        index += 1;
    }
    false
}

pub(super) fn raw_quote_at(chars: &[char], start: usize) -> Option<(QuoteKind, usize, usize)> {
    let (kind, opener_len, terminator) = match chars.get(start)? {
        '$' if chars.get(start + 1) == Some(&'\'') => (QuoteKind::AnsiC, 2, '\''),
        '$' if chars.get(start + 1) == Some(&'"') => (QuoteKind::Locale, 2, '"'),
        '\'' => (QuoteKind::Single, 1, '\''),
        '"' => (QuoteKind::Double, 1, '"'),
        _ => return None,
    };

    let mut index = start + opener_len;
    while index < chars.len() {
        // GNU parse.y skip_double_quoted (via parse_matched_pair,
        // parse.y:5416-5432): inside `"..."` a substitution unit owns its
        // own quoting — `$(` takes parse_comsub/parse_matched_pair, `${`
        // takes parse_matched_pair, and a backquote opens backquote mode
        // — so an inner `"` never ends the span. The case side's
        // quoted_case_pattern_end already skips these units (rubash#259);
        // without the skip here, `"$(echo "x")"` truncated at the inner
        // quote and the comsub looked unclosed (rubash#2981).
        if terminator == '"' {
            if let Some(next) = crate::parser::pathname_pattern::skip_nested_expansion(chars, index)
            {
                index = next;
                continue;
            }
        }
        if chars[index] == '\\' && terminator != '\'' {
            index += 2;
            continue;
        }
        if chars[index] == terminator {
            return Some((kind, opener_len, index));
        }
        index += 1;
    }

    None
}

/// pathexp.c:135 ere_char — POSIX ERE characters that must be
/// backslash-quoted to match themselves.
pub(super) fn ere_char(c: char) -> bool {
    matches!(
        c,
        '.' | '[' | '\\' | '(' | ')' | '*' | '+' | '?' | '{' | '|' | '^' | '$'
    )
}

/// pathexp.c:212 quote_string_for_globbing under QGLOB_REGEXP|QGLOB_CTLESC.
/// `marked` pairs each expanded character with a quoted flag standing in
/// for a CTLESC prefix:
/// - quoted ere_char -> `\c`; any other quoted char -> `c` bare
///   (pathexp.c:243-259).
/// - unquoted `[` opens a bracket expression whose members are scanned
///   with the bracket rules: a quoted member emits bare, `[:.:]`,
///   `[=.=]`, `[...]` spans are recognized, and an unterminated bracket
///   rescans the `[` as an ordinary character (pathexp.c:275-360).
/// - an unquoted backslash (e.g. from variable expansion) passes through
///   untouched (pathexp.c:390-393).
pub(super) fn quote_marked_chars_for_regexp(marked: &[(char, bool)]) -> String {
    fn unquoted(marked: &[(char, bool)], j: usize, c: char) -> bool {
        marked.get(j).is_some_and(|&(mc, q)| !q && mc == c)
    }
    let mut out = String::new();
    let mut i = 0usize;
    'outer: while i < marked.len() {
        let (c, quoted) = marked[i];
        if quoted {
            if ere_char(c) {
                out.push('\\');
            }
            out.push(c);
            i += 1;
            continue;
        }
        if c == '[' {
            out.push('[');
            let save_out = out.len();
            let mut j = i + 1;
            let save_i = j;
            let mut cclass = false;
            let mut equiv = false;
            let mut collsym = false;
            let mut c = marked.get(j).copied();
            j += 1;
            if c == Some(('^', false)) {
                out.push('^');
                c = marked.get(j).copied();
                j += 1;
            }
            if c == Some((']', false)) {
                out.push(']');
                c = marked.get(j).copied();
                j += 1;
            }
            let mut terminated = false;
            let mut abort = false;
            loop {
                let Some((cc, q)) = c else {
                    // c == 0 as the first member: GNU goto endpat — the
                    // pattern simply ends (leaving the stray `[`).
                    abort = true;
                    break;
                };
                if q {
                    // CTLESC <member>: emit the member bare.
                    out.push(cc);
                } else if cc == '[' && unquoted(marked, j, ':') {
                    out.push('[');
                    out.push(':');
                    j += 1;
                    cclass = true;
                } else if cclass && cc == ':' && unquoted(marked, j, ']') {
                    out.push(':');
                    out.push(']');
                    j += 1;
                    cclass = false;
                } else if cc == '[' && unquoted(marked, j, '=') {
                    out.push('[');
                    out.push('=');
                    j += 1;
                    if unquoted(marked, j, ']') {
                        out.push(']');
                        j += 1;
                    }
                    equiv = true;
                } else if equiv && cc == '=' && unquoted(marked, j, ']') {
                    out.push('=');
                    out.push(']');
                    j += 1;
                    equiv = false;
                } else if cc == '[' && unquoted(marked, j, '.') {
                    out.push('[');
                    out.push('.');
                    j += 1;
                    if unquoted(marked, j, ']') {
                        out.push(']');
                        j += 1;
                    }
                    collsym = true;
                } else if collsym && cc == '.' && unquoted(marked, j, ']') {
                    out.push('.');
                    out.push(']');
                    j += 1;
                    collsym = false;
                } else {
                    out.push(cc);
                }
                c = marked.get(j).copied();
                j += 1;
                match c {
                    Some((']', false)) => {
                        terminated = true;
                        break;
                    }
                    None => break,
                    _ => {}
                }
            }
            if abort {
                break 'outer;
            }
            if !terminated {
                // Rescan without the bracket interpretation: the `[`
                // stays emitted and its members are reprocessed through
                // the ordinary quoting rules.
                out.truncate(save_out);
                i = save_i;
                continue 'outer;
            }
            out.push(']');
            i = j;
            continue 'outer;
        }
        // Ordinary character (including an unquoted `\`, which is data
        // in ERE quoting mode).
        out.push(c);
        i += 1;
    }
    out
}

/// A compiled `=~` pattern in the granularity the active locale model
/// dictates (rubash#1061): the char engine for a UTF-8 locale, the byte
/// engine otherwise. Captures are reported as storage strings in both
/// modes, through the same storage encoding plain assignment applies
/// (`bytes_to_assignment_shell_text`, rubash#4125): carrier bytes in the
/// captured text are marker-tagged before they can be mistaken for live
/// markers at read-out boundaries, and in byte mode a capture that is
/// not valid UTF-8 (e.g. `.` splitting a multibyte character, exactly
/// what glibc regexec yields) carries its stray bytes as U+E000
/// raw-byte marker pairs, which the normal output boundaries decode
/// back to the original bytes.
pub(super) enum CompiledConditionalRegex {
    Text(regex::Regex),
    Bytes(regex::bytes::Regex),
}

impl CompiledConditionalRegex {
    pub(super) fn captures(&self, left: &str, left_bytes: &[u8]) -> Option<Vec<Option<String>>> {
        match self {
            CompiledConditionalRegex::Text(regex) => regex.captures(left).map(|captures| {
                captures
                    .iter()
                    .map(|capture| {
                        capture.map(|matched| {
                            crate::executor::substitution_metadata::bytes_to_assignment_shell_text(
                                matched.as_str().as_bytes(),
                            )
                        })
                    })
                    .collect()
            }),
            CompiledConditionalRegex::Bytes(regex) => {
                // rubash#4133: match on the subject's raw bytes, not on
                // `left.as_bytes()` — `left` is the byte-char spelling
                // (decode_regex_operand folds each raw-byte marker pair
                // to the char U+0000..=U+00FF), whose UTF-8 encoding
                // re-encodes every byte >= 0x80 as two bytes. GNU's
                // regexec sees the expanded subject as raw bytes
                // (execute_cmd.c:4096 sh_regmatch), so the caller
                // computes the byte spelling while the pairs are still
                // present (regex_subject_bytes).
                regex.captures(left_bytes).map(|captures| {
                    captures
                        .iter()
                        .map(|capture| {
                            capture.map(|matched| {
                                crate::executor::substitution_metadata::bytes_to_assignment_shell_text(
                                    matched.as_bytes(),
                                )
                            })
                        })
                        .collect()
                })
            }
        }
    }
}

/// Whether `=~` matches byte-wise. GNU regexec is byte-oriented in a
/// single-byte locale and character-oriented in a UTF-8 locale. The
/// locale decision itself lives in [`crate::locale::is_utf8`]: since
/// rubash#1622 an unset locale resolves to the C locale there (GNU's
/// setlocale(LC_ALL, "") startup default), so this is the plain
/// negation — the empty-name clause this function used to carry was a
/// one-surface compensation for the old unset-means-UTF-8 default
/// (rubash#1061) and is gone with it.
pub(super) fn conditional_regex_byte_mode() -> bool {
    !crate::locale::is_utf8()
}

/// Regex-boundary decode (rubash#3545): GNU sh_regmatch receives the
/// expanded operands as raw bytes (execute_cmd.c:4096, via
/// execute_cmd.c:4068 cond_expand_word mode 2 and subst.c:4114
/// QGLOB_REGEXP). Rubash transport pair-encodes carrier bytes (0x0c,
/// 0x11, 0x13, 0x14..=0x1f) as U+E000 raw-byte pairs, and
/// decode_command_substitution_payload only restores the U+E319 comsub
/// sentinel — so a pattern the quoted path had already decoded to raw
/// bytes (regex_rhs_marked_chars via shell_text_to_raw_bytes) never
/// matched a pair-encoded subject, while the unquoted path only
/// matched by accident of both sides staying encoded. Decode both
/// spellings — sentinel first (it can only yield U+0000..=U+00FF, so
/// it can never mint a pair introducer), then the raw-byte pairs —
/// so pattern and subject meet as the same raw bytes, the same
/// normalization the #729 glob side already applies. Non-UTF-8 bytes
/// ride as byte-chars (U+0000..=U+00FF), which keep pattern and
/// subject in the same spelling in both regex modes.
pub(super) fn decode_regex_operand(value: &str) -> String {
    let decoded = crate::executor::execution_misc::decode_command_substitution_payload(value);
    // rubash#4452: CTLESC glob-protection pairs are protocol, never
    // regex data — a marked subject never matches and a marked pattern
    // compiles the sentinel as a literal control character. Strip the
    // pairs here, before the raw-byte fold below (a folded byte-char
    // U+0011 would be genuine data and must survive).
    let decoded = crate::executor::markers::dequote_ctlesc_pairs(&decoded);
    if crate::executor::markers::contains_decodable_transport(&decoded) {
        crate::executor::substitution_metadata::decode_raw_byte_markers_to_byte_chars(&decoded)
    } else {
        decoded
    }
}

/// The subject's raw-byte spelling for byte-mode matching (rubash#4133):
/// the same payload decode `decode_regex_operand` performs, then the
/// pair-preserving byte rendering of transport_name_spelling_bytes —
/// a raw-byte marker pair emits its single byte, an escaped literal
/// char emits its own UTF-8, and every other char emits its UTF-8, so a
/// genuine `é` keeps its two bytes beside a raw 0x9C's one (the
/// rubash#3218 provenance the byte-char fold cannot represent).
pub(super) fn regex_subject_bytes(value: &str) -> Vec<u8> {
    let decoded = crate::executor::execution_misc::decode_command_substitution_payload(value);
    // rubash#4452: same CTLESC strip as decode_regex_operand, so the
    // byte spelling and the char spelling of the subject agree.
    let decoded = crate::executor::markers::dequote_ctlesc_pairs(&decoded);
    crate::executor::substitution_metadata::transport_name_spelling_bytes(&decoded)
}

/// Byte-mode pattern companion to [`regex_subject_bytes`] (rubash#4133):
/// render each raw-byte marker pair carrying a byte >= 0x80 as that
/// byte's `\xHH` escape text, before `decode_regex_operand` folds the
/// pairs to byte-chars. A folded byte-char is indistinguishable from a
/// genuine char of the same code point, and
/// `expand_non_ascii_to_byte_escapes` UTF-8-encodes both — correct for
/// a genuine char (glibc reads its UTF-8 bytes), wrong for a carried
/// raw byte (glibc reads the single byte). Pairs below 0x80 pass
/// through untouched: their fold is the plain ASCII/control char,
/// already the byte itself. Every other spelling (including the
/// literal-char escape and an escaped literal U+E000) passes through
/// untouched, mirroring transport_name_spelling_bytes' pair walk.
pub(super) fn render_regex_pattern_raw_byte_escapes(value: &str) -> String {
    use crate::executor::markers::{
        LITERAL_CHAR_ESCAPE, RAW_BYTE_MARKER_ESCAPE, RAW_BYTE_MARKER_FIRST, RAW_BYTE_MARKER_LAST,
    };
    if !crate::executor::markers::contains_decodable_transport(value) {
        return value.to_string();
    }
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == LITERAL_CHAR_ESCAPE {
            out.push(ch);
            if let Some(next) = chars.next() {
                out.push(next);
            }
            continue;
        }
        if ch as u32 != RAW_BYTE_MARKER_ESCAPE {
            out.push(ch);
            continue;
        }
        match chars.peek().copied() {
            Some(next) if next as u32 == RAW_BYTE_MARKER_ESCAPE => {
                chars.next();
                out.push(ch);
                out.push(next);
            }
            Some(next)
                if (RAW_BYTE_MARKER_FIRST..=RAW_BYTE_MARKER_LAST).contains(&(next as u32)) =>
            {
                let byte = (next as u32 - RAW_BYTE_MARKER_FIRST) as u8;
                if byte >= 0x80 {
                    chars.next();
                    out.push_str(&format!("\\x{byte:02X}"));
                } else {
                    out.push(ch);
                }
            }
            _ => out.push(ch),
        }
    }
    out
}

mod posix_ere;
pub(super) use posix_ere::*;
