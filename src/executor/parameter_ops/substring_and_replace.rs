use super::*;

pub(in crate::executor) fn is_parameter_error_name(name: &str) -> bool {
    is_shell_name(name)
        || name
            .strip_prefix('!')
            .is_some_and(|name| {
                // `!` + a legal indirect SOURCE: an identifier, a
                // positional index (`${!9:-d}` -> `${$9:-d}`), or a
                // VALID_INDIR_PARAM special (`${!#:-d}`, `${!?-d}`,
                // `${!@:-d}` — subst.c:122, :9920 want_indir). `$`/`-`
                // stay excluded: `${!$-d}` is a bad substitution in
                // GNU, not an indirection through `$$`.
                !name.is_empty()
                    && (is_shell_name(name)
                        || name.parse::<usize>().is_ok()
                        || matches!(name, "#" | "?" | "@" | "*"))
            })
        || matches!(name, "#" | "@" | "*" | "?" | "$" | "-" | "0")
        || name.parse::<usize>().is_ok()
        // Array references, including `arr[@]`/`arr[*]` (subst.c:9954-9957).
        // GNU arrayfunc.c:1297-1313 `tokenize_array_reference` requires
        // the base before `[` to pass `valid_identifier` — a base like
        // `foo/` is not an array name. `parse_array_subscript` alone does
        // not check the base, so it accepted `foo/[/]` (pattern-
        // substitution text: `${foo/[/]-}`) as an array reference and the
        // operator arms re-read it as an array element, evaluating the `/`
        // subscript arithmetically (rubash#3022). Require a legal
        // identifier base, allowing the `!`-indirect form GNU accepts
        // (`${!arr[0]-def}`), while `${#arr[0]-def}`, `${1[0]-def}` and
        // `${@[0]-def}` are all bad substitution in GNU.
        || parse_array_subscript(name).is_some_and(|(base, _)| {
            is_shell_name(base) || base.strip_prefix('!').is_some_and(is_shell_name)
        })
}

pub(in crate::executor) fn has_indirect_parameter_word_operator(name: &str) -> bool {
    let Some(indirect) = name.strip_prefix('!') else {
        return false;
    };
    // The operator must apply to the indirect NAME itself, at the top
    // level: an operator character nested inside a `${...}` (or a quote)
    // belongs to the nested word, not to this expansion — `${!x#*a=${-y}}`
    // is an indirect REMOVAL whose pattern merely contains `=` inside
    // the nested `${-y}` (rubash#3501). Likewise, once a pattern operator
    // (`#`/`%`/`/`/`^`/`,`/`~`) opens the pattern half, everything after
    // it is pattern text, never an operator word. Same top-level walk as
    // split_top_level_pattern_operator / split_once_outside_subscript_impl
    // (nested `${...}` + quotes); brackets are NOT tracked, matching the
    // previous scan's treatment of `${!a[i-1]}`.
    let bytes = indirect.as_bytes();
    // A leading `#`/`?`/`@`/`*` is the indirect SOURCE itself
    // (VALID_INDIR_PARAM, subst.c:122: `#` and `?` reach this caller
    // only outside posix mode — indirect_parameter_body), never a
    // pattern-open or operator character: `${!#:-d}` is indirection
    // through `$#` under `:-`, not `$!` minus a `:-d` prefix.
    let mut index = usize::from(matches!(bytes.first(), Some(b'#' | b'?' | b'@' | b'*')));
    let mut nested = 0usize;
    let mut quote: Option<u8> = None;
    while index < bytes.len() {
        let byte = bytes[index];
        if let Some(active) = quote {
            if byte == active {
                quote = None;
            }
            index += 1;
            continue;
        }
        if byte == b'\\' {
            index += 2;
            continue;
        }
        if matches!(byte, b'\'' | b'"') {
            quote = Some(byte);
            index += 1;
            continue;
        }
        if byte == b'$' && bytes.get(index + 1) == Some(&b'{') {
            nested += 1;
            index += 2;
            continue;
        }
        if byte == b'}' && nested > 0 {
            nested -= 1;
            index += 1;
            continue;
        }
        if nested == 0 {
            // A `:`-led pair (`:-`, `:=`, `:?`, `:+`) or a bare
            // `-`/`=`/`?`/`+` at the top level, after a non-empty name.
            if index > 0
                && (matches!(
                    (byte, bytes.get(index + 1).copied()),
                    (b':', Some(b'-' | b'=' | b'?' | b'+'))
                ) || matches!(byte, b'-' | b'=' | b'?' | b'+'))
            {
                return true;
            }
            // A pattern operator opens the pattern half: nothing after
            // it can be an operator word on the indirect name.
            if matches!(byte, b'#' | b'%' | b'/' | b'^' | b',' | b'~') {
                return false;
            }
        }
        index += 1;
    }
    false
}

/// True when `value` is stored as its own characters: no control byte that
/// can be a data carrier and no byte that can lead a private-use marker
/// (U+E000..U+F8FF all start 0xEE or 0xEF). Such a value needs no marker
/// decoding, so its bytes are the shell's bytes. The fold has no early exit so
/// that it vectorizes: it must stay far cheaper than a character walk.
pub(in crate::executor) fn is_unmarked_text(value: &str) -> bool {
    value.as_bytes().chunks(128).all(|chunk| {
        chunk.iter().fold(true, |plain, &byte| {
            plain
                & (((byte >= 0x20) & (byte != 0x7f) & (byte != 0xee) & (byte != 0xef))
                    | (byte == b'\n')
                    | (byte == b'\t'))
        })
    })
}

/// The character range GNU's substring expansion selects from unmarked valid
/// UTF-8, walking only as far as the range reaches: from the front for a
/// non-negative offset or length, from the back for a negative one.
fn unmarked_substring(value: &str, offset: isize, length: Option<isize>) -> &str {
    // The byte position `count` characters after the front, if it has that many.
    fn forward(text: &str, count: usize, ascii: bool) -> Option<usize> {
        if ascii {
            return (count <= text.len()).then_some(count);
        }
        text.char_indices()
            .map(|(position, _)| position)
            .chain([text.len()])
            .nth(count)
    }
    // The byte position `count` characters before the end, likewise.
    fn backward(text: &str, count: usize, ascii: bool) -> Option<usize> {
        if count == 0 {
            Some(text.len())
        } else if ascii {
            text.len().checked_sub(count)
        } else {
            text.char_indices().rev().nth(count - 1).map(|(at, _)| at)
        }
    }
    // `is_ascii` reads the whole value, but a word at a time.
    let ascii = value.is_ascii();
    let start = if offset < 0 {
        backward(value, offset.unsigned_abs(), ascii)
    } else {
        forward(value, offset.unsigned_abs(), ascii)
    };
    let Some(start) = start else {
        return "";
    };
    let tail = &value[start..];
    match length {
        None => tail,
        Some(length) if length < 0 => {
            backward(tail, length.unsigned_abs(), ascii).map_or("", |end| &tail[..end])
        }
        Some(length) => &tail[..forward(tail, length.unsigned_abs(), ascii).unwrap_or(tail.len())],
    }
}

pub(in crate::executor) fn parameter_substring(
    value: &str,
    offset: isize,
    length: Option<isize>,
) -> String {
    // expw hotspot H5: printable ASCII (0x20..=0x7E) is one character
    // per byte in both branches below, carries no marker pair, and
    // bytes_to_shell_text maps it to itself (only the C0 carrier block
    // and non-ASCII are re-tagged). Slice directly: no locale
    // resolution, no byte-view copies.
    if value.bytes().all(|byte| (0x20..=0x7e).contains(&byte)) {
        let count = value.len();
        let Some(start) = parameter_substring_start(count, offset) else {
            return String::new();
        };
        let take = match length {
            Some(length) if length < 0 => count
                .saturating_sub(start)
                .saturating_sub(length.unsigned_abs()),
            Some(length) => usize::try_from(length).unwrap_or(usize::MAX),
            None => usize::MAX,
        };
        let end = start.saturating_add(take).min(count);
        return value[start..end.max(start)].to_string();
    }
    let multibyte = crate::locale::is_multi_byte();
    // Byte mode can cut a multibyte character, which needs the re-tagging
    // path below, so only ASCII is its own byte view there.
    if (multibyte || value.is_ascii()) && is_unmarked_text(value) {
        return unmarked_substring(value, offset, length).to_string();
    }
    if !multibyte {
        return parameter_substring_bytes(value, offset, length);
    }
    // GNU subst.c:9087-9092 parameter_brace_substring calls mb_substring()
    // in a multibyte locale (subst.c:9022): the offset/length are character
    // counts, and each step is one ADVANCE_CHAR (include/shmbutil.h:114),
    // which advances one byte for an invalid sequence. Raw bytes >= 0x80
    // travel as U+E000 marker pairs (substitution_metadata), so the walk must
    // run over the decoded byte view. Taking `value.chars()` would instead
    // cut a marker pair in half, leaking a carrier char: `${x:0:1}` on
    // x=$'\xff' printed ee 80 80 (U+E000) instead of ff (rubash#772).
    let raw = locale_byte_span(value);
    let boundaries = crate::locale::multibyte_char_offsets(&raw);
    let char_count = boundaries.len().saturating_sub(1);
    let Some(start) = parameter_substring_start(char_count, offset) else {
        return String::new();
    };
    let take = match length {
        Some(length) if length < 0 => {
            let remaining = char_count.saturating_sub(start);
            remaining.saturating_sub(length.unsigned_abs())
        }
        Some(length) => usize::try_from(length).unwrap_or(usize::MAX),
        None => usize::MAX,
    };
    let end = start.saturating_add(take).min(char_count);
    crate::executor::substitution_metadata::bytes_to_shell_text(
        &raw[boundaries[start]..boundaries[end]],
    )
}

/// Byte-indexed form of GNU subst.c substring expansion: with MB_CUR_MAX of 1
/// the offset and length are raw byte counts, so `${V:0:2}` takes two bytes
/// and can cut a multibyte sequence in half (intl4.sub under LC_CTYPE=C).
fn parameter_substring_bytes(value: &str, offset: isize, length: Option<isize>) -> String {
    let byte_count = locale_byte_span(value).len();
    let Some(start) = parameter_substring_start(byte_count, offset) else {
        return String::new();
    };
    let take = match length {
        Some(length) if length < 0 => {
            let remaining = byte_count.saturating_sub(start);
            remaining.saturating_sub(length.unsigned_abs())
        }
        Some(length) => usize::try_from(length).unwrap_or(usize::MAX),
        None => usize::MAX,
    };
    let raw = locale_byte_span(value);
    let end = byte_count.min(start.saturating_add(take));
    crate::executor::substitution_metadata::bytes_to_shell_text(&raw[start..end])
}

/// The byte view of a word: raw-byte marker pairs (substitution_metadata)
/// decode back to the bytes they carry, everything else keeps its UTF-8 bytes.
fn locale_byte_span(value: &str) -> Vec<u8> {
    let has_raw_marker =
        char::from_u32(crate::executor::substitution_metadata::RAW_BYTE_MARKER_ESCAPE)
            .is_some_and(|sentinel| value.contains(sentinel));
    // rubash#1635: decode under the same two-trigger condition as
    // parameter_char_length — a U+E400 literal-escape pair is one data
    // character, so substring offsets/lengths must walk the decoded
    // view for it too, not only for raw-byte pairs.
    let literal_escape = crate::executor::markers::LITERAL_CHAR_ESCAPE;
    if has_raw_marker || value.contains(literal_escape) {
        crate::executor::substitution_metadata::decode_raw_byte_markers(value.as_bytes())
    } else {
        value.as_bytes().to_vec()
    }
}

pub(in crate::executor) fn parameter_substring_start(
    char_count: usize,
    offset: isize,
) -> Option<usize> {
    if offset < 0 {
        char_count.checked_sub(offset.unsigned_abs())
    } else {
        usize::try_from(offset)
            .ok()
            .filter(|start| *start <= char_count)
    }
}

pub(in crate::executor) fn parameter_substring_has_negative_result(
    char_count: usize,
    offset: isize,
    length: isize,
) -> bool {
    if length >= 0 {
        return false;
    }
    let Some(start) = parameter_substring_start(char_count, offset) else {
        return false;
    };
    (char_count as i128) - (start as i128) + (length as i128) < 0
}

pub(in crate::executor) fn positional_parameter_substring(
    params: &[String],
    offset: isize,
    length: Option<isize>,
) -> Vec<String> {
    let start = if offset < 0 {
        params
            .len()
            .checked_sub(offset.unsigned_abs())
            .unwrap_or(params.len())
    } else {
        (offset as usize).saturating_sub(1)
    };
    let take = match length {
        Some(length) if length < 0 => params
            .len()
            .saturating_sub(start)
            .saturating_sub(length.unsigned_abs()),
        Some(length) => usize::try_from(length).unwrap_or(usize::MAX),
        None => usize::MAX,
    };

    params.iter().skip(start).take(take).cloned().collect()
}

/// GNU subst.c:3745 pos_params builds the virtual list [$0, $1..$n]
/// for EVERY `${@:...}`/`${*:...}` slice, not just offset 0:
/// parameter_brace_substring (subst.c:9050) slices that list with
/// 0-based positions, and verify_substring_values (subst.c:8395)
/// resolves a negative offset against nargs+1 — so `${@: -3:2}` with
/// two parameters yields $0 and $1, and a start resolved outside the
/// list is a silent empty result (rubash#1601). The plain helper's
/// convention (offset 1 = first element, negative counts from the
/// end) matches the virtual list exactly once $0 is prepended and a
/// non-negative offset is shifted by one.
pub(in crate::executor) fn positional_parameter_substring_with_zero(
    params: &[String],
    zero: &str,
    offset: isize,
    length: Option<isize>,
) -> Vec<String> {
    let mut with_zero = Vec::with_capacity(params.len() + 1);
    with_zero.push(zero.to_string());
    with_zero.extend(params.iter().cloned());
    let adjusted = if offset >= 0 {
        offset.saturating_add(1)
    } else {
        offset
    };
    positional_parameter_substring(&with_zero, adjusted, length)
}

/// GNU subst.c:9805-9880 (extract_variable_name -> op dispatch):
/// string_extract(SX_VARNAME) stops the parameter name at the first
/// operator character, and `/` is the substitution separator ONLY when it
/// is that terminating char. A `/` after another operator or inside a
/// quoted span is word text — `${v#"$x/"}` is prefix removal, not
/// `${v/pat/repl}`. The old split_once("/") claimed the quoted `/`, the
/// pattern `x` then carried a lone `"`, and the whole expansion died with
/// a phantom unclosed-quote diagnostic (rubash#282 residual).
pub(in crate::executor) fn parse_parameter_replacement(
    name: &str,
) -> Option<(&str, &str, &str, bool)> {
    let bytes = name.as_bytes();
    let mut head = super::expand_word::brace_name_head(bytes).len();
    if head == 0 {
        // The name begins with an operator char, so the extract stopped at
        // once. GNU then accepts the single-char special parameters:
        // `@` on its own (subst.c:9815-9821, it is also a transform op)
        // and `-`, `?`, `#` with any further name text up to the next
        // terminator (subst.c:9837-9862 VALID_SPECIAL_LENGTH_PARAM).
        head = match bytes.first() {
            Some(b'@') => 1,
            Some(b'-' | b'?' | b'#') => 1 + parameter_name_tail_len(&bytes[1..]),
            _ => 0,
        };
    }
    if bytes.get(head) != Some(&b'/') {
        return None;
    }
    let var_name = &name[..head];
    // subst.c:9387-9390 MATCH_GLOBREP: a second `/` selects global
    // replacement and is consumed before the pattern.
    let global = bytes.get(head + 1) == Some(&b'/');
    let rest = &name[head + if global { 2 } else { 1 }..];
    // subst.c:9408-9409: when the pattern itself starts with `/`, that
    // char is skipped before the separator scan (`${v///r/-}`,
    // `${v////-}`).
    if let Some(pattern_rest) = rest.strip_prefix('/') {
        return match split_parameter_separator(pattern_rest) {
            Some((inner, replacement)) => {
                Some((var_name, &rest[..inner.len() + 1], replacement, global))
            }
            None => Some((var_name, rest, "", global)),
        };
    }
    let (pattern, replacement) = split_parameter_separator(rest).unwrap_or((rest, ""));
    Some((var_name, pattern, replacement, global))
}

/// subst.c:9844-9860 string_extract(string, &t_index, "#%:-=?+/@}", 0):
/// after a single-char special parameter, the name continues up to the
/// next operator terminator with no escape or subscript handling.
fn parameter_name_tail_len(bytes: &[u8]) -> usize {
    bytes
        .iter()
        .take_while(|b| {
            !matches!(
                b,
                b'#' | b'%' | b':' | b'-' | b'=' | b'?' | b'+' | b'/' | b'@' | b'}'
            )
        })
        .count()
}

/// Port of GNU subst.c:2199 skip_to_delim (flags=0, as called from
/// parameter_brace_patsub at subst.c:9408): the pattern/replacement `/`
/// is only a delimiter at top level — backslash pairs, backquotes,
/// single/double quotes, `$(...)`, `${...}` and process substitutions are
/// skipped as units, so a `/` inside any of them stays word text.
pub(in crate::executor) fn split_parameter_separator(value: &str) -> Option<(&str, &str)> {
    let chars: Vec<(usize, char)> = value.char_indices().collect();
    let mut index = 0;
    while index < chars.len() {
        let (byte, ch) = chars[index];
        match ch {
            '/' => return Some((&value[..byte], &value[byte + '/'.len_utf8()..])),
            '\\' | crate::executor::markers::DATA_BACKSLASH => index += 2,
            '`' => index = skip_backquote_span(&chars, index),
            '\'' | crate::executor::markers::DATA_SQUOTE => {
                index = skip_literal_span(&chars, index, ch)
            }
            '"' | crate::executor::markers::DATA_DQUOTE => {
                index = skip_double_quoted_span(&chars, index, ch)
            }
            '$' if matches!(chars.get(index + 1).map(|c| c.1), Some('(' | '{')) => {
                let close = if chars[index + 1].1 == '(' { ')' } else { '}' };
                index = skip_matched_span(&chars, index + 1, close);
            }
            // `$'...'` / `$"..."`: GNU's reader (parse.y:5305+
            // read_token_word) has already turned the ANSI-C/locale-quoted
            // span into CTLESC-carried word text before subst.c:2199
            // skip_to_delim / subst.c:9408 ever scan for the `/`
            // separator, so a `/` inside the span is never a separator and
            // the span's quotes never open skip_single_quoted. Rubash
            // hands the RAW span through, so skip it as a unit here —
            // ANSI-C quoting processes backslash escapes (`$'\''` is one
            // quoted `'`), which is the escape-aware double-quote-style
            // scan, not the plain literal one (nquote2.sub
            // `t "${v/$'\''/x}"`: without this the span's second `'`
            // opened a phantom literal span that swallowed the separator
            // and the replacement never ran).
            '$' if matches!(chars.get(index + 1).map(|c| c.1), Some('\'')) => {
                index = skip_double_quoted_span(&chars, index + 1, '\'');
            }
            '$' if matches!(chars.get(index + 1).map(|c| c.1), Some('"')) => {
                index = skip_double_quoted_span(&chars, index + 1, '"');
            }
            '<' | '>' if chars.get(index + 1).map(|c| c.1) == Some('(') => {
                index = skip_matched_span(&chars, index + 1, ')')
            }
            _ => index += 1,
        }
    }
    None
}

/// Index just past a `` `...` `` span opened at `index` (chars index),
/// or chars.len() when unclosed.
fn skip_backquote_span(chars: &[(usize, char)], index: usize) -> usize {
    let mut i = index + 1;
    while i < chars.len() {
        match chars[i].1 {
            '`' => return i + 1,
            '\\' | crate::executor::markers::DATA_BACKSLASH => i += 2,
            _ => i += 1,
        }
    }
    i
}

/// Index just past a `q...q` span (single quote or its data marker)
/// opened at `index`.
fn skip_literal_span(chars: &[(usize, char)], index: usize, quote: char) -> usize {
    let mut i = index + 1;
    while i < chars.len() {
        if chars[i].1 == quote {
            return i + 1;
        }
        i += 1;
    }
    i
}

/// Index just past a double-quoted span opened at `index`; `\\X` pairs
/// inside are skipped (subst.c skip_double_quoted).
fn skip_double_quoted_span(chars: &[(usize, char)], index: usize, quote: char) -> usize {
    let mut i = index + 1;
    while i < chars.len() {
        match chars[i].1 {
            c if c == quote => return i + 1,
            '\\' | crate::executor::markers::DATA_BACKSLASH => i += 2,
            _ => i += 1,
        }
    }
    i
}

/// Index just past the `close` matching `chars[index]` (an open char),
/// nesting counted and quotes/escapes/backquotes/`$(`${}` skipped as
/// units — subst.c:2086 skip_matched_pair flags=0.
fn skip_matched_span(chars: &[(usize, char)], index: usize, close: char) -> usize {
    let open = chars[index].1;
    let mut i = index + 1;
    let mut depth = 1usize;
    while i < chars.len() {
        let ch = chars[i].1;
        if ch == close {
            depth -= 1;
            i += 1;
            if depth == 0 {
                return i;
            }
        } else if ch == open {
            depth += 1;
            i += 1;
        } else {
            match ch {
                '\\' | crate::executor::markers::DATA_BACKSLASH => i += 2,
                '`' => i = skip_backquote_span(chars, i),
                '\'' | crate::executor::markers::DATA_SQUOTE => i = skip_literal_span(chars, i, ch),
                '"' | crate::executor::markers::DATA_DQUOTE => {
                    i = skip_double_quoted_span(chars, i, ch)
                }
                '$' if matches!(chars.get(i + 1).map(|c| c.1), Some('(' | '{')) => {
                    let inner = if chars[i + 1].1 == '(' { ')' } else { '}' };
                    i = skip_matched_span(chars, i + 1, inner);
                }
                // `$'...'` / `$"..."` — same parse.y:5305+ pre-decoding
                // argument as split_parameter_separator: the span's quotes
                // must not open skip_literal_span here (the closing `}`
                // of the enclosing `${...}` inside such a span would be
                // mis-located otherwise).
                '$' if matches!(chars.get(i + 1).map(|c| c.1), Some('\'')) => {
                    i = skip_double_quoted_span(chars, i + 1, '\'');
                }
                '$' if matches!(chars.get(i + 1).map(|c| c.1), Some('"')) => {
                    i = skip_double_quoted_span(chars, i + 1, '"');
                }
                _ => i += 1,
            }
        }
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_word_arithmetic_body_admits_single_substitution() {
        // parse.y:3877 parse_matched_pair: closer is the first `))` that
        // zeroes the depth seeded by `$(` + the second `(`.
        assert_eq!(
            whole_word_arithmetic_substitution_body("$((1+1))"),
            Some("1+1")
        );
        assert_eq!(
            whole_word_arithmetic_substitution_body("$(( (1+2) ))"),
            Some(" (1+2) ")
        );
        assert_eq!(whole_word_arithmetic_substitution_body("1+1))"), None);
        assert_eq!(whole_word_arithmetic_substitution_body("$((1+1"), None);
    }

    #[test]
    fn whole_word_arithmetic_body_rejects_early_closing_rubash376() {
        // rubash#376: the first `$((` closes at its own `))`; the trailing
        // material (separator + later `$((`/literal) is ordinary word text,
        // never part of the expression.
        assert_eq!(
            whole_word_arithmetic_substitution_body("$((1+1)):$((2+2))"),
            None
        );
        assert_eq!(
            whole_word_arithmetic_substitution_body("$((1+1)) $((2+2))"),
            None
        );
        assert_eq!(whole_word_arithmetic_substitution_body("$((1+1))x"), None);
        assert_eq!(
            whole_word_arithmetic_substitution_body("$((v)):$PATH"),
            None
        );
        // Balanced `))` INSIDE the body keeps the span open (depth counting).
        assert_eq!(
            whole_word_arithmetic_substitution_body("$(( (1+2) )):$((3+4))"),
            None
        );
    }

    #[test]
    fn whole_word_arithmetic_body_quotes_and_escapes_are_opaque() {
        // parse.y:3999-4000 LEX_PASSNEXT, parse.y:4041-4046 push_delimiter:
        // quotes and backslash escapes keep their `)`s out of the count.
        assert_eq!(
            whole_word_arithmetic_substitution_body(r#"$((1")"+1))"#),
            Some(r#"1")"+1"#)
        );
        assert_eq!(
            whole_word_arithmetic_substitution_body(r"$((1\)+1))"),
            Some(r"1\)+1")
        );
        // A quoted `))` does not close; the real closer at the end does.
        assert_eq!(
            whole_word_arithmetic_substitution_body(r#"$(( '))' + 1 ))"#),
            Some(r#" '))' + 1 "#)
        );
    }

    #[test]
    fn matching_parameter_brace_skips_escaped_closing_brace() {
        let input = "foo:-string \\\\\\}}";

        assert_eq!(matching_parameter_brace(input), Some(input.len() - 1));
        assert!(braced_parameter_spans_whole_word("${foo:-string \\\\\\}}"));
    }

    #[test]
    fn matching_parameter_brace_closes_after_even_backslashes() {
        let input = "foo:-string \\\\}}";

        assert_eq!(matching_parameter_brace(input), Some(input.len() - 2));
    }

    #[test]
    fn matching_parameter_brace_closes_at_first_brace_in_bracket_pattern() {
        // GNU parse.y P_FIRSTCLOSE: the first unquoted '}' closes, even
        // inside a bracket pattern.  The remaining `]}` is literal text.
        assert_eq!(matching_parameter_brace("o%[}]}"), Some(3));
    }

    #[test]
    fn matching_parameter_brace_accepts_nested_array_subscript() {
        assert_eq!(matching_parameter_brace("A[${i}]}"), Some(7));
    }

    #[test]
    fn matching_parameter_brace_skips_quoted_brace_in_patsub_replacement() {
        let single_quoted = "y//a/'${B}'}";
        assert_eq!(
            matching_parameter_brace_in_context(single_quoted, true, false),
            Some(single_quoted.len() - 1)
        );
        assert_eq!(
            matching_parameter_brace_in_context(single_quoted, false, false),
            Some(single_quoted.len() - 1)
        );
        let sq_brace = "y//a/'}'}";
        assert_eq!(
            matching_parameter_brace_in_context(sq_brace, true, false),
            Some(sq_brace.len() - 1)
        );
        let dq_brace = r#"y//a/"}"}"#;
        assert_eq!(
            matching_parameter_brace_in_context(dq_brace, true, false),
            Some(dq_brace.len() - 1)
        );
    }

    #[test]
    fn matching_parameter_brace_plain_body_fast_arm_matches_scanner() {
        // The inert-prefix fast arm returns the first `}`; every one of
        // these has no byte that GNU's extract_dollar_brace_string
        // (subst.c:1825) reacts to before the closer, so the first `}` is
        // the terminator under all quote/POSIX settings.
        assert_eq!(matching_parameter_brace("s}"), Some(1));
        assert_eq!(matching_parameter_brace("s:5:10}"), Some(6));
        assert_eq!(matching_parameter_brace("s//a/X}"), Some(6));
        assert_eq!(matching_parameter_brace("s#abc}"), Some(5));
        assert_eq!(matching_parameter_brace("s%%x*z}"), Some(6));
        assert_eq!(matching_parameter_brace("#s}"), Some(2));
        assert_eq!(matching_parameter_brace("s^^}"), Some(3));
        assert_eq!(matching_parameter_brace("u:-dflt}"), Some(7));
        assert_eq!(matching_parameter_brace("s: -5}"), Some(5));
        // A `}` that a special byte could hide/nest stays on the slow arm.
        assert_eq!(matching_parameter_brace("s:-'a'}"), Some(6));
        assert_eq!(matching_parameter_brace("s:-${x}}"), Some(7));
        // An escaped `}` is not a terminator (slow arm keeps the escape).
        assert_eq!(matching_parameter_brace(r"s:-a\}"), None);
    }

    #[test]
    fn encoded_backslash_does_not_split_escaped_slash_pattern() {
        assert_eq!(
            parse_parameter_replacement(&format!(
                "{}{}{}",
                "v/b",
                crate::executor::markers::DATA_BACKSLASH_STR,
                "//x"
            )),
            Some((
                "v",
                format!("{}{}/", "b", crate::executor::markers::DATA_BACKSLASH_STR).as_str(),
                "x",
                false
            ))
        );
    }

    #[test]
    fn global_replacement_accepts_slash_at_pattern_start() {
        assert_eq!(
            parse_parameter_replacement("v////-"),
            Some(("v", "/", "-", true))
        );
        assert_eq!(
            parse_parameter_replacement("v///r/-"),
            Some(("v", "/r", "-", true))
        );
    }

    #[test]
    fn slash_after_another_operator_is_not_substitution() {
        // subst.c:9805-9880: `/` is the substitution separator only when it
        // terminates the name extract; `${v#"$x/"}` is prefix removal.
        assert_eq!(parse_parameter_replacement("y#\"$Z/\""), None);
        assert_eq!(parse_parameter_replacement("v%a/b"), None);
        assert_eq!(parse_parameter_replacement("v:1:2"), None);
        assert_eq!(parse_parameter_replacement("v=x/y"), None);
    }

    #[test]
    fn separator_skips_quoted_and_nested_slashes() {
        // subst.c:2199 skip_to_delim + subst.c:9408: quotes, backquotes,
        // $(...)/${...} and process substitutions are skipped as units.
        assert_eq!(
            parse_parameter_replacement("v/a'/'c/X"),
            Some(("v", "a'/'c", "X", false))
        );
        assert_eq!(
            parse_parameter_replacement("v/a\"/\"b/Z"),
            Some(("v", "a\"/\"b", "Z", false))
        );
        assert_eq!(
            parse_parameter_replacement("w/$(x/y)/r"),
            Some(("w", "$(x/y)", "r", false))
        );
        assert_eq!(
            parse_parameter_replacement("w/`x/y`/r"),
            Some(("w", "`x/y`", "r", false))
        );
        assert_eq!(
            parse_parameter_replacement("w/${n/y}/r"),
            Some(("w", "${n/y}", "r", false))
        );
    }

    #[test]
    fn single_char_special_parameter_names() {
        // subst.c:9815-9821 / 9837-9862: `@` alone, and `-`/`?`/`#` plus
        // name text up to the next terminator, are valid patsub names.
        assert_eq!(
            parse_parameter_replacement("@/a/b"),
            Some(("@", "a", "b", false))
        );
        assert_eq!(
            parse_parameter_replacement("#/x/y"),
            Some(("#", "x", "y", false))
        );
        assert_eq!(
            parse_parameter_replacement("?/x/y"),
            Some(("?", "x", "y", false))
        );
        assert_eq!(
            parse_parameter_replacement("-/x/y"),
            Some(("-", "x", "y", false))
        );
        assert_eq!(
            parse_parameter_replacement("1/a/b"),
            Some(("1", "a", "b", false))
        );
    }

    #[test]
    fn substring_byte_mode_indexes_in_bytes() {
        assert_eq!(parameter_substring_bytes("abcdef", 1, Some(3)), "bcd");
        assert_eq!(parameter_substring_bytes("abcdef", -2, None), "ef");
        assert_eq!(parameter_substring_bytes("abcdef", 0, Some(-2)), "abcd");
        assert_eq!(parameter_substring_bytes("abcdef", 6, None), "");
        assert_eq!(parameter_substring_bytes("abcdef", 9, None), "");
    }

    #[test]
    fn substring_byte_mode_cuts_mid_sequence() {
        // A 3-byte character sequence: cutting two bytes must land mid-way
        // through the first character rather than back off to a boundary.
        let value = "ಇಳಿಕೆ";
        let byte_total = value.len();
        let cut = parameter_substring_bytes(value, 0, Some(2));
        assert_eq!(
            crate::executor::substitution_metadata::shell_text_to_raw_bytes(&cut),
            value.as_bytes()[..2].to_vec(),
        );
        let whole = parameter_substring_bytes(value, 0, Some(byte_total as isize));
        assert_eq!(
            crate::executor::substitution_metadata::shell_text_to_raw_bytes(&whole),
            value.as_bytes().to_vec(),
        );
        let past_end = parameter_substring_bytes(value, 1, Some(byte_total as isize));
        assert_eq!(
            crate::executor::substitution_metadata::shell_text_to_raw_bytes(&past_end),
            value.as_bytes()[1..].to_vec(),
        );
    }
}
