use super::{extglob, pattern};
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

struct ConditionalRegexCacheEntry {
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

const CONDITIONAL_REGEX_CACHE_CAP: usize = 64;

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
    let mut chars = pattern.chars().peekable();
    while let Some(ch) = chars.next() {
        if matches!(ch, '@' | '*' | '+' | '?' | '!') && chars.peek() == Some(&'(') {
            return true;
        }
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

/// POSIX ERE has no `(?...)` construct: glibc regcomp rejects every
/// unescaped `(?` outside a bracket expression with REG_BADRPT
/// ("Invalid preceding regular expression") — `(?:...)`, `(?i)`,
/// `(?=...)` alike (rubash#1058). The regex crate accepts several of
/// these extensions, so scan for the shape before compiling.
pub(super) fn posix_ere_has_extended_group(pattern: &str) -> bool {
    let chars: Vec<char> = pattern.chars().collect();
    let mut index = 0usize;
    let mut in_class = false;
    while index < chars.len() {
        match chars[index] {
            '\\' => index += 1,
            '[' if !in_class => in_class = true,
            ']' if in_class => in_class = false,
            '(' if !in_class => {
                if chars.get(index + 1) == Some(&'?') {
                    return true;
                }
            }
            _ => {}
        }
        index += 1;
    }
    false
}

/// Parse a POSIX ERE interval token at chars[start] == '{': `{n}`,
/// `{n,}`, `{n,m}`, and the glibc empty-minimum forms `{,m}` / `{,}`
/// (an omitted minimum is 0). Returns (end index, minimum, maximum)
/// with maximum None for an open upper bound, or None when the brace
/// does not form an interval and is literal text.
fn ere_interval_at(chars: &[char], start: usize) -> Option<(usize, u64, Option<u64>)> {
    let mut i = start + 1;
    let min_start = i;
    while i < chars.len() && chars[i].is_ascii_digit() {
        i += 1;
    }
    let min_text: String = chars[min_start..i].iter().collect();
    let (max_text, end) = if i < chars.len() && chars[i] == ',' {
        i += 1;
        let max_start = i;
        while i < chars.len() && chars[i].is_ascii_digit() {
            i += 1;
        }
        if i >= chars.len() || chars[i] != '}' {
            return None;
        }
        (Some(chars[max_start..i].iter().collect::<String>()), i + 1)
    } else if i < chars.len() && chars[i] == '}' && !min_text.is_empty() {
        (None, i + 1)
    } else {
        return None;
    };
    let minimum: u64 = if min_text.is_empty() {
        0
    } else {
        min_text.parse().unwrap_or(u64::MAX)
    };
    let maximum: Option<u64> = match &max_text {
        None => Some(minimum),
        Some(text) if text.is_empty() => None,
        Some(text) => Some(text.parse().unwrap_or(u64::MAX)),
    };
    Some((end, minimum, maximum))
}

/// Index just past the bracket expression at chars[start] == '[', or
/// None when it never closes (the `[` is then literal text).
fn bracket_expression_end(chars: &[char], start: usize) -> Option<usize> {
    translate_bracket_expression(chars, start, false).map(|(next, _)| next)
}

/// glibc regcomp (REG_BADRPT): a repetition operator with no
/// quantifiable operand — at the start of the pattern or a
/// subexpression, right after `|` or `(`, or right after an anchor
/// (an anchor is not an operand: `a^*`, `$*a`, and `a$*` all fail
/// with REG_BADRPT in glibc regcomp; integration re-verified against
/// regcomp directly and GNU bash 5.3.20, correcting an earlier probe
/// note that claimed `$*a` compiles). Stacked operators are fine
/// (`a**`, `a*{2}` nest); only the first operator of a run can
/// dangle.
pub(super) fn posix_ere_has_dangling_quantifier(pattern: &str) -> bool {
    let chars: Vec<char> = pattern.chars().collect();
    let mut have_atom = false;
    let mut i = 0usize;
    while i < chars.len() {
        match chars[i] {
            '\\' => {
                have_atom = true;
                i += 2;
            }
            '[' => {
                have_atom = true;
                i = bracket_expression_end(&chars, i).unwrap_or(i + 1);
            }
            '(' => {
                have_atom = false;
                i += 1;
            }
            ')' => {
                have_atom = true;
                i += 1;
            }
            '|' => {
                have_atom = false;
                i += 1;
            }
            '^' | '$' => {
                have_atom = false;
                i += 1;
            }
            '*' | '+' | '?' => {
                if !have_atom {
                    return true;
                }
                i += 1;
            }
            '{' => {
                if let Some((next, _, _)) = ere_interval_at(&chars, i) {
                    if !have_atom {
                        return true;
                    }
                    i = next;
                } else {
                    have_atom = true;
                    i += 1;
                }
            }
            _ => {
                have_atom = true;
                i += 1;
            }
        }
    }
    false
}

/// glibc regcomp (REG_BADBR): an interval whose minimum exceeds its
/// maximum, `a{2,1}` — "Invalid content of \{\}". Bracket spans are
/// skipped (a `{` inside one is a member character).
fn posix_ere_has_bad_interval(pattern: &str) -> bool {
    let chars: Vec<char> = pattern.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 2,
            '[' => i = bracket_expression_end(&chars, i).unwrap_or(i + 1),
            '{' => {
                if let Some((next, minimum, Some(maximum))) = ere_interval_at(&chars, i) {
                    if minimum > maximum {
                        return true;
                    }
                    i = next;
                } else {
                    i += 1;
                }
            }
            _ => i += 1,
        }
    }
    false
}

/// Whether the pattern contains an interval with an omitted minimum
/// (`{,5}` / `{,}`) outside brackets and escapes. POSIX ERE requires
/// the leading number; glibc regcomp accepts the omission as {0,5},
/// but the strict regcomp reading — the GNU oracle rubash#1658 was
/// filed against — rejects it with "invalid repetition count(s)", so
/// the compile gate does too.
pub(super) fn posix_ere_has_empty_min_interval(pattern: &str) -> bool {
    let chars: Vec<char> = pattern.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 2,
            '[' => i = bracket_expression_end(&chars, i).unwrap_or(i + 1),
            '{' => {
                if chars.get(i + 1) == Some(&',') && ere_interval_at(&chars, i).is_some() {
                    return true;
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    false
}

/// Rewrite the two POSIX ERE quantifier spellings the regex crate
/// reads differently, leaving everything else byte-identical:
///
/// - A `?` directly after another quantifier is a NESTED quantifier
///   in ERE (glibc: `a+?` is `(a+)?`, leftmost-longest, so it matches
///   greedily) but the regex crate's LAZY marker. Wrap the whole
///   repetition in a non-capturing group so the `?` quantifies it:
///   `a+?` -> `(?:a+)?`, `a{2,}?` -> `(?:a{2,})?`, `(aa)+?` ->
///   `(?:(aa)+)?`. Other stacked operators (`**`, `*{2}`, `?+`) nest
///   identically in both engines and pass through.
///
/// Empty-minimum intervals (`{,m}` / `{,}`) never reach this rewrite:
/// the compile gate rejects them first (rubash#1658).
pub(super) fn translate_posix_ere_quantifiers(pattern: &str) -> String {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out: Vec<char> = Vec::with_capacity(chars.len() + 8);
    // (start, end) span in `out` of the most recent atom, and whether
    // a quantifier already applies to it (the repetition tail a
    // following `?` would nest over).
    let mut last_atom: Option<(usize, usize)> = None;
    let mut quantified = false;
    let mut group_starts: Vec<usize> = Vec::new();
    let mut i = 0usize;
    while i < chars.len() {
        match chars[i] {
            '\\' => {
                let start = out.len();
                out.push('\\');
                if i + 1 < chars.len() {
                    out.push(chars[i + 1]);
                    i += 2;
                } else {
                    i += 1;
                }
                last_atom = Some((start, out.len()));
                quantified = false;
            }
            '[' => {
                let start = out.len();
                match bracket_expression_end(&chars, i) {
                    Some(next) => {
                        out.extend_from_slice(&chars[i..next]);
                        i = next;
                    }
                    None => {
                        out.push('[');
                        i += 1;
                    }
                }
                last_atom = Some((start, out.len()));
                quantified = false;
            }
            '(' => {
                group_starts.push(out.len());
                out.push('(');
                last_atom = None;
                quantified = false;
                i += 1;
            }
            ')' => {
                out.push(')');
                let start = group_starts.pop().unwrap_or_else(|| out.len() - 1);
                last_atom = Some((start, out.len()));
                quantified = false;
                i += 1;
            }
            '|' => {
                out.push('|');
                last_atom = None;
                quantified = false;
                i += 1;
            }
            '*' | '+' => {
                out.push(chars[i]);
                if last_atom.is_some() {
                    quantified = true;
                }
                i += 1;
            }
            '?' => {
                if quantified {
                    let (atom_start, _) = last_atom.unwrap();
                    let mut wrapped: Vec<char> = Vec::with_capacity(out.len() + 4);
                    wrapped.extend_from_slice(&out[..atom_start]);
                    wrapped.extend(['(', '?', ':']);
                    wrapped.extend_from_slice(&out[atom_start..]);
                    wrapped.push(')');
                    let group_end = wrapped.len();
                    wrapped.push('?');
                    out = wrapped;
                    last_atom = Some((atom_start, group_end));
                    // `quantified` stays true: the `?` just pushed is
                    // the wrapped group's own quantifier, so a further
                    // `?` nests over the whole group again (`a+??`).
                } else {
                    out.push('?');
                    if last_atom.is_some() {
                        quantified = true;
                    }
                }
                i += 1;
            }
            '{' => match ere_interval_at(&chars, i) {
                Some((next, _, _)) => {
                    out.extend_from_slice(&chars[i..next]);
                    if last_atom.is_some() {
                        quantified = true;
                    }
                    i = next;
                }
                None => {
                    let start = out.len();
                    out.push('{');
                    last_atom = Some((start, out.len()));
                    quantified = false;
                    i += 1;
                }
            },
            _ => {
                let start = out.len();
                out.push(chars[i]);
                last_atom = Some((start, out.len()));
                quantified = false;
                i += 1;
            }
        }
    }
    out.into_iter().collect()
}

/// glibc regcomp repetition/interval errors, scanned left to right
/// with bracket expressions and backslash escapes skipped (their own
/// errors belong to the bracket scan in [`regexp_error_reason`]).
/// Verified against the system regcomp (rubash#1491 family):
/// - a repetition operator (`*`/`+`/`?`/valid `{m,n}`) with no
///   preceding atom (pattern start, after `(` or `|`) fails with
///   REG_BADRPT, "Invalid preceding regular expression" — `*a`, `(*a)`,
///   `a|*b`, `{2}a`; stacked operators after an atom (`a**`) are fine;
/// - `{...}` after an atom: unclosed is REG_EBRACE "Unmatched \{"
///   (`a{2`), closed with invalid content is REG_BADBR "Invalid
///   content of \{\}" (`a{}`, `a{abc}`, `a{2,1}`); `{5,}` is a valid
///   interval, while `{,5}` (omitted minimum) is rejected with
///   "invalid repetition count(s)" (rubash#1658).
fn regexp_repetition_error(pattern: &str) -> Option<&'static str> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut prev_atom = false;
    let mut i = 0usize;
    while i < chars.len() {
        match chars[i] {
            '\\' => {
                prev_atom = true;
                i += 2;
                continue;
            }
            '[' => {
                // Skip the bracket expression; an unterminated one is
                // the bracket scan's error to report, not this scan's.
                let mut j = i + 1;
                if chars.get(j) == Some(&'^') {
                    j += 1;
                }
                if chars.get(j) == Some(&']') {
                    j += 1;
                }
                let mut closed = false;
                while j < chars.len() {
                    if chars[j] == ']' {
                        closed = true;
                        break;
                    }
                    j += 1;
                }
                if !closed {
                    return None;
                }
                prev_atom = true;
                i = j + 1;
                continue;
            }
            '(' | '|' => prev_atom = false,
            ')' => prev_atom = true,
            '*' | '+' | '?' => {
                if !prev_atom {
                    return Some("Invalid preceding regular expression");
                }
            }
            '{' => {
                let mut j = i + 1;
                let mut content = String::new();
                let mut closed = false;
                while j < chars.len() {
                    if chars[j] == '}' {
                        closed = true;
                        break;
                    }
                    content.push(chars[j]);
                    j += 1;
                }
                if !closed {
                    if prev_atom {
                        return Some("Unmatched \\{");
                    }
                    return None;
                }
                // An omitted minimum (`{,5}` / `{,}`) after an atom is
                // an invalid repetition count (rubash#1658); without a
                // preceding atom the interval is a dangling operator
                // and the interval_like path below reports it as such.
                if prev_atom && content.starts_with(',') && ere_interval_at(&chars, i).is_some() {
                    return Some("invalid repetition count(s)");
                }
                // Interval syntax: digits with an optional comma and
                // optional upper bound (`{2}`, `{2,}`, `{,5}`, `{2,3}`).
                let interval_like = {
                    let mut parts = content.splitn(2, ',');
                    let lo = parts.next().unwrap_or("");
                    let hi = parts.next();
                    let digits = |s: &str| s.chars().all(|c| c.is_ascii_digit());
                    !content.is_empty()
                        && digits(lo)
                        && hi.map(digits).unwrap_or(true)
                        && (!lo.is_empty() || hi.is_some_and(|h| !h.is_empty()))
                };
                if interval_like {
                    if !prev_atom {
                        return Some("Invalid preceding regular expression");
                    }
                    let mut parts = content.splitn(2, ',');
                    let lo: Option<u64> = parts.next().and_then(|s| s.parse().ok());
                    let hi: Option<u64> = parts.next().and_then(|s| s.parse().ok());
                    if let (Some(lo), Some(hi)) = (lo, hi) {
                        if lo > hi {
                            return Some("Invalid content of \\{\\}");
                        }
                    }
                } else if prev_atom {
                    return Some("Invalid content of \\{\\}");
                } else {
                    return None;
                }
                i = j + 1;
                continue;
            }
            _ => prev_atom = true,
        }
        i += 1;
    }
    None
}

/// Best-effort glibc regerror wording for patterns the regex crate
/// rejected, so `[[ x =~ bad ]]` diagnostics match GNU's
/// `invalid regular expression `<pat>': <reason>` shape.
pub(super) fn regexp_error_reason(pattern: &str) -> &'static str {
    if posix_ere_has_extended_group(pattern) {
        return "Invalid preceding regular expression";
    }
    if let Some(reason) = regexp_repetition_error(pattern) {
        return reason;
    }
    let chars: Vec<char> = pattern.chars().collect();
    // Trailing backslash (odd-length run of backslashes at the end).
    let trailing_bs = chars.iter().rev().take_while(|&&c| c == '\\').count();
    if trailing_bs % 2 == 1 {
        return "Trailing backslash";
    }
    // glibc REG_BADRPT, checked before REG_BADBR: `{2,1}` at the start
    // of a pattern reports the dangling operator, not the bad range.
    if posix_ere_has_dangling_quantifier(pattern) {
        return "Invalid preceding regular expression";
    }
    // Bracket expression scan.
    let mut depth_paren = 0i32;
    let mut i = 0usize;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 1,
            '[' => {
                let mut j = i + 1;
                if chars.get(j) == Some(&'^') {
                    j += 1;
                }
                if chars.get(j) == Some(&']') {
                    j += 1;
                }
                let mut closed = false;
                while j < chars.len() {
                    if chars[j] == '\\' {
                        j += 1;
                    } else if chars[j] == ']' {
                        closed = true;
                        break;
                    } else if chars[j] == '[' && chars.get(j + 1) == Some(&':') {
                        let name_end = chars[j + 2..]
                            .iter()
                            .position(|&c| c == ':')
                            .filter(|&pos| chars.get(j + 2 + pos + 1) == Some(&']'))
                            .map(|pos| j + 2 + pos);
                        if let Some(end) = name_end {
                            let name: String = chars[j + 2..end].iter().collect();
                            const CLASSES: [&str; 12] = [
                                "alnum", "alpha", "blank", "cntrl", "digit", "graph", "lower",
                                "print", "punct", "space", "upper", "xdigit",
                            ];
                            if !CLASSES.contains(&name.as_str()) {
                                return "Invalid character class name";
                            }
                            j = end + 1;
                        }
                    } else if chars[j] == '-'
                        && j > i + 1
                        && j + 1 < chars.len()
                        && chars[j - 1] != '['
                        && chars[j + 1] != ']'
                        && chars[j - 1] > chars[j + 1]
                    {
                        return "Invalid range end";
                    }
                    j += 1;
                }
                if !closed {
                    // glibc regcomp distinguishes a bracket that is the
                    // very END of the pattern (nothing after `[`, or
                    // nothing after `[^`): that shape fails with
                    // REG_BADPAT, whose regerror text is "Invalid regular
                    // expression" — verified against the system regcomp
                    // (`[` and `a[` -> err 2) versus `[a` / `[]` ->
                    // REG_EBRACK "Unmatched [, ..." (err 7). GNU prints
                    // the regerror text verbatim (lib/sh/shmatch.c:58
                    // sh_regmatch -> execute_cmd.c invalid-regex report),
                    // so `[[ x =~ [ ]]` reads "Invalid regular
                    // expression", not the EBRACK wording (rubash#1491).
                    let mut content_start = i + 1;
                    if chars.get(content_start) == Some(&'^') {
                        content_start += 1;
                    }
                    if content_start >= chars.len() {
                        return "Invalid regular expression";
                    }
                    return "Unmatched [, [^, [:, [., or [=";
                }
                i = j;
            }
            '(' => depth_paren += 1,
            ')' => {
                depth_paren -= 1;
                if depth_paren < 0 {
                    return "Unmatched ) or \\)";
                }
            }
            _ => {}
        }
        i += 1;
    }
    if depth_paren > 0 {
        return "Unmatched ( or \\(";
    }
    if posix_ere_has_bad_interval(pattern) {
        return "Invalid content of \\{\\}";
    }
    "Invalid regular expression"
}

pub(super) fn append_literal_glob_text(output: &mut String, text: &str) {
    for ch in text.chars() {
        // GNU pathexp.c:212 quote_string_for_globbing backslash-escapes
        // every quoted character in pathexp.c:164 glob_char_p's set;
        // under EXTENDED_GLOB that set includes the group-grammar
        // characters `(`, `|`, `)` alongside the plain glob operators.
        // A quoted paren or pipe that reached the pattern bare would be
        // read by the extglob scanner as group structure (opening,
        // closing, or splitting the group), so `@("a(b")` never matched
        // (rubash#3231). The matchers' `\` arms (and the group scanners'
        // escape skips, lib/glob/sm_loop.c:676 PATSCAN) treat `\(`,
        // `\)`, `\|` as the literal characters, in both the extglob and
        // the plain pattern matcher.
        // rubash#4126: `]` and `-` belong to the same set (glob_char_p
        // covers both): a quoted `]` left bare closed a bracket
        // expression before its real members were read, and a quoted
        // `-` between two members became a range. The shared bracket
        // parser's escape arm reads `\]` / `\-` as literal members,
        // so escaping them here is the same spelling as the rest.
        if matches!(
            ch,
            '*' | '?'
                | '['
                | '\\'
                | '('
                | ')'
                | '|'
                | ']'
                | '-'
                | '!'
                | '^'
                | '+'
                | '@'
                | '.'
                | ':'
                | '='
                | '#'
                | '%'
        ) {
            output.push('\\');
        }
        output.push(ch);
    }
}

/// Translates POSIX bracket-expression collation syntax that the regex
/// crate does not understand into equivalent bracket members before
/// compiling a [[ ... =~ ... ]] right-hand side. POSIX recognizes three
/// bracket prefixes: [=c=] equivalence classes, [.s.] collating symbols,
/// and [:class:] character classes. The regex crate supports [:class:]
/// natively, so only the first two are rewritten; in the C locale an
/// equivalence class is the single character itself. Escapes and
/// bracket-span rules follow POSIX ERE bracket expressions (a ] as the
/// first member is literal, a backslash escapes the next character, an
/// unterminated bracket is literal text).
/// GNU regcomp's bracket-expression parser only accepts the POSIX class
/// names in `[:name:]`; anything else is REG_ECTYPE. The regex crate has
/// no such validation (an unknown name degrades to a nested class), so
/// scan the post-translation pattern the same way regcomp does.
pub(super) fn posix_bracket_class_names_valid(pattern: &str) -> bool {
    // The twelve wctype property names (glibc and bionic alike);
    // `word`/`ascii` are regex-crate Perl classes, not regcomp
    // classes, and GNU rejects them with REG_ECTYPE (rubash#1717).
    // The glob matcher has its own 14-name table on purpose
    // (lib/glob/smatch.c cclass_name[]) — that side is not this gate.
    const CLASSES: [&str; 12] = [
        "alnum", "alpha", "blank", "cntrl", "digit", "graph", "lower", "print", "punct", "space",
        "upper", "xdigit",
    ];
    let chars: Vec<char> = pattern.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 1,
            '[' => {
                let mut j = i + 1;
                if chars.get(j) == Some(&'^') {
                    j += 1;
                }
                if chars.get(j) == Some(&']') {
                    j += 1;
                }
                while j < chars.len() {
                    if chars[j] == '\\' {
                        j += 1;
                    } else if chars[j] == ']' {
                        break;
                    } else if chars[j] == '[' && chars.get(j + 1) == Some(&':') {
                        let name_end = chars[j + 2..]
                            .iter()
                            .position(|&c| c == ':')
                            .filter(|&pos| chars.get(j + 2 + pos + 1) == Some(&']'))
                            .map(|pos| j + 2 + pos);
                        if let Some(end) = name_end {
                            let name: String = chars[j + 2..end].iter().collect();
                            if !CLASSES.contains(&name.as_str()) {
                                return false;
                            }
                            j = end + 1;
                        }
                    }
                    j += 1;
                }
                i = j;
            }
            _ => {}
        }
        i += 1;
    }
    true
}

pub(super) fn translate_posix_bracket_classes(pattern: &str, unicode_classes: bool) -> String {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = String::with_capacity(pattern.len());
    let mut index = 0usize;
    while index < chars.len() {
        if chars[index] == '\u{5c}' && index + 1 < chars.len() {
            out.push(chars[index]);
            out.push(chars[index + 1]);
            index += 2;
            continue;
        }
        if chars[index] == '[' {
            if let Some((next, translated)) =
                translate_bracket_expression(&chars, index, unicode_classes)
            {
                out.push_str(&translated);
                index = next;
                continue;
            }
        }
        out.push(chars[index]);
        index += 1;
    }
    out
}

/// Parses one bracket expression starting at start (a [), returning the
/// index just past its closing ] and the regex-crate text with [=c=] and
/// [.s.] spans rewritten. Returns None when the bracket is unterminated,
/// in which case the caller emits the [ literally.
fn translate_bracket_expression(
    chars: &[char],
    start: usize,
    unicode_classes: bool,
) -> Option<(usize, String)> {
    let mut out = String::from("[");
    let mut index = start + 1;
    if index < chars.len() && chars[index] == '^' {
        out.push('^');
        index += 1;
    }
    let mut first = true;
    while index < chars.len() {
        let c = chars[index];
        if c == ']' && !first {
            out.push(']');
            return Some((index + 1, out));
        }
        if c == ']' && first {
            // POSIX: a `]` as the first member is literal data.
            out.push('\u{5c}');
            out.push(']');
            first = false;
            index += 1;
            continue;
        }
        first = false;
        if c == '\u{5c}' {
            // A bare backslash inside a POSIX bracket expression is a
            // literal member (pathexp.c bracket scan has no backslash
            // case) — the regex crate needs it escaped.
            out.push('\u{5c}');
            out.push('\u{5c}');
            index += 1;
            continue;
        }
        if c == '[' {
            if let Some((next, text)) = translate_bracket_prefix(chars, index, unicode_classes) {
                out.push_str(&text);
                index = next;
                continue;
            }
            // A plain literal `[` member (POSIX: `[` has no special meaning
            // inside a bracket expression) must be escaped for the regex
            // crate — `[\][a-z]` is an "unclosed character class" parse
            // error there because the class only closes at the final `]`
            // while the crate re-scans the inner `[`. GNU's own ERE
            // pipeline produces exactly this shape for a class with a
            // quoted leading `]` member (pathexp.c:257 quote_string_for_
            // globbing drops the backslash of a quoted `]` since `]` is
            // not an ere_char, so `[[ =~ [\]\[a-z]+ ]]` reaches regcomp as
            // `[][a-z]+`); glibc regcomp accepts the POSIX form, the regex
            // crate does not (bash-completion tar.bash line 142,
            // rubash#153).
            out.push('\\');
            out.push('[');
            index += 1;
            continue;
        }
        out.push(c);
        index += 1;
    }
    None
}

/// Handles the three [-led bracket prefixes at index. Returns None for a
/// plain literal [ member. [=c=] becomes the equivalent character, [.s.]
/// the collating symbol, and [:class:] passes through verbatim (the regex
/// crate understands POSIX classes) — except in a UTF-8 locale, where
/// [:class:] expands to the locale's Unicode tables instead
/// (rubash#1621, [`posix_class_unicode_expansion`]).
fn translate_bracket_prefix(
    chars: &[char],
    index: usize,
    unicode_classes: bool,
) -> Option<(usize, String)> {
    let close = |open: char, from: usize| -> Option<usize> {
        let mut scan = from;
        while scan + 1 < chars.len() {
            if chars[scan] == open && chars[scan + 1] == ']' {
                return Some(scan + 2);
            }
            scan += 1;
        }
        None
    };
    match chars.get(index + 1) {
        Some('=') => {
            let end = close('=', index + 2)?;
            let body: String = chars[index + 2..end - 2].iter().collect();
            let mut text = String::new();
            for c in body.chars() {
                for e in escape_bracket_char(c) {
                    text.push(e);
                }
            }
            Some((end, text))
        }
        Some('.') => {
            let end = close('.', index + 2)?;
            let body: String = chars[index + 2..end - 2].iter().collect();
            let mut text = String::new();
            for c in body.chars() {
                for e in escape_bracket_char(c) {
                    text.push(e);
                }
            }
            Some((end, text))
        }
        Some(':') => {
            let end = close(':', index + 2)?;
            if unicode_classes {
                let name: String = chars[index + 2..end - 2].iter().collect();
                if let Some(expanded) = posix_class_unicode_expansion(&name) {
                    return Some((end, expanded));
                }
            }
            // The body spans from the leading [ (already part of the text) so
            // it is passed through verbatim without prepending another one.
            let body: String = chars[index..end].iter().collect();
            Some((end, body))
        }
        _ => None,
    }
}

/// The regex-crate text for one POSIX class under a UTF-8 locale,
/// mirroring [`crate::locale::utf8_posix_class_matches`] — the pattern
/// matcher's predicate form of the same glibc tables (rubash#1621).
/// `print`/`graph`/`punct` come out as single negated classes by De
/// Morgan: graph = print minus blank, punct = graph minus alnum.
/// `digit` and `xdigit` return None: the crate's own [:name:]
/// classes already are glibc's ASCII-only tables there. `word` and
/// `ascii` have no expansion either — they are not regcomp classes
/// at all, so the verbatim span reaches the class-name gate in
/// [`posix_bracket_class_names_valid`] and fails with REG_ECTYPE
/// (rubash#1717).
fn posix_class_unicode_expansion(class: &str) -> Option<String> {
    const BLANK_ITEMS: &str = "\\t \\u{1680}\\u{2000}-\\u{200A}\\u{205F}\\u{3000}";
    const CNTRL_ITEMS: &str = "\\p{Cc}\\u{2028}\\u{2029}";
    Some(match class {
        "upper" => "\\p{Uppercase}".to_string(),
        "lower" => "\\p{Lowercase}".to_string(),
        "alpha" => format!(
            "\\p{{Alphabetic}}{}",
            crate::locale::non_ascii_nd_class_items()
        ),
        "alnum" => "\\p{Alphabetic}\\p{Nd}".to_string(),
        "cntrl" => CNTRL_ITEMS.to_string(),
        "print" => format!("[^{}]", CNTRL_ITEMS),
        "graph" => format!("[^{}{}]", CNTRL_ITEMS, BLANK_ITEMS),
        "punct" => format!(
            "[^{}{}\\p{{Alphabetic}}\\p{{Nd}}]",
            CNTRL_ITEMS, BLANK_ITEMS
        ),
        "space" => {
            "\\t\\n\\x0B\\f\\r \\u{1680}\\u{2000}-\\u{200A}\\u{2028}\\u{2029}\\u{205F}\\u{3000}"
                .to_string()
        }
        "blank" => BLANK_ITEMS.to_string(),
        _ => return None,
    })
}

fn escape_bracket_char(c: char) -> Vec<char> {
    if matches!(c, ']' | '\u{5c}' | '[' | '-' | '^') {
        vec!['\u{5c}', c]
    } else {
        vec![c]
    }
}
