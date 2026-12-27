//! IFS marker stripping, raw-span skippers, and alternate-word emission.

use super::super::*;

/// Strip \x1c IFS-protection markers from a string. Used for non-field-split
/// return paths where the markers served their purpose (or were never
/// needed) and must not leak into command arguments or assignment values.
/// The ANSI-C_IFS_GUARD pairs (decoded `$'...'` blanks, rubash#379) drop
/// their guard the same way, keeping the blank itself.
pub(in crate::executor::command_prepare) fn strip_ifs_protection_markers(
    value: &str,
) -> std::borrow::Cow<'_, str> {
    // Borrowing form (same contract as markers::cow_replace): a word
    // carrying neither IFS_GLUE nor an ANSI_C_IFS_GUARD pair is returned
    // borrowed, sparing the hot tail (every expanded operand) two
    // allocations + two scans. A marked word keeps the exact old
    // pipeline (glue removal, then guard strip).
    let has_quoted_null = crate::executor::markers::contains_bare_sentinel(
        value,
        crate::executor::markers::QUOTED_NULL_MARKER,
    );
    if !value.contains(crate::executor::markers::IFS_GLUE)
        && !value.contains(crate::executor::markers::ANSI_C_IFS_GUARD)
        && !crate::executor::markers::contains_split_on_spaces_sentinel(value)
        && !has_quoted_null
    {
        return std::borrow::Cow::Borrowed(value);
    }
    let stripped = crate::executor::markers::strip_ansi_c_ifs_guard(
        &crate::executor::markers::strip_split_on_spaces_sentinel(
            &value.replace(crate::executor::markers::IFS_GLUE, ""),
        ),
    );
    if has_quoted_null {
        std::borrow::Cow::Owned(crate::executor::markers::restore_bare_sentinels(
            &stripped,
            &[(crate::executor::markers::QUOTED_NULL_MARKER, "")],
        ))
    } else {
        std::borrow::Cow::Owned(stripped)
    }
}

pub(in crate::executor::command_prepare) fn field_split_escaped_ifs(
    value: &str,
    ifs: Option<&str>,
) -> Vec<String> {
    const PROTECTED_IFS: char = crate::executor::markers::ESCAPED_IFS_GUARD;
    let ifs = ifs.unwrap_or(" \t\n");
    let mut protected = String::with_capacity(value.len());
    let chars = value.chars().collect::<Vec<_>>();
    let mut index = 0;
    while index < chars.len() {
        if chars[index] == '\\' && chars.get(index + 1).is_some_and(|next| ifs.contains(*next)) {
            protected.push(PROTECTED_IFS);
            protected.push(chars[index + 1]);
            index += 2;
        } else {
            protected.push(chars[index]);
            index += 1;
        }
    }

    field_split_values_with_ifs(&protected, Some(ifs))
        .into_iter()
        .map(|field| field.replace(PROTECTED_IFS, "").chars().collect::<String>())
        .collect()
}

pub(in crate::executor::command_prepare) fn expanded_ends_with_ifs_separator(
    expanded: &str,
    executor: &Executor,
) -> bool {
    let chars: Vec<char> = expanded.chars().collect();
    let Some(last) = chars.last().copied() else {
        return false;
    };
    // A \x1c-protected literal IFS char (or an ANSI-C_IFS_GUARD-decoded
    // blank) at the end is data, not a separator.
    if chars.len() >= 2
        && (chars[chars.len() - 2] == crate::executor::markers::IFS_GLUE
            || chars[chars.len() - 2] == crate::executor::markers::ANSI_C_IFS_GUARD)
    {
        return false;
    }
    executor
        .shell_state
        .env_vars
        .get("IFS")
        .map(String::as_str)
        .unwrap_or(" \t\n")
        .contains(last)
}

pub(in crate::executor::command_prepare) fn skip_raw_command_substitution(
    chars: &[char],
    mut index: usize,
) -> usize {
    let mut depth = 1usize;
    while index < chars.len() {
        match chars[index] {
            '\'' => {
                index = skip_raw_quote(chars, index + 1, '\'');
                continue;
            }
            '"' => {
                index = skip_raw_quote(chars, index + 1, '"');
                continue;
            }
            '`' => {
                index = skip_raw_backtick(chars, index + 1);
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'\'') => {
                index = skip_raw_ansi_c_span(chars, index + 2);
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'(') => {
                depth += 1;
                index += 2;
                continue;
            }
            ')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return index + 1;
                }
            }
            '\\' => index += 1,
            _ => {}
        }
        index += 1;
    }
    index
}

pub(in crate::executor::command_prepare) fn skip_raw_braced_parameter(
    chars: &[char],
    mut index: usize,
) -> usize {
    let mut depth = 1usize;
    while index < chars.len() {
        match chars[index] {
            // The skip_* helpers return one past the closing quote;
            // that position is the next UNEXAMINED character (often
            // the closing `}` itself), so these arms must not fall
            // through to the trailing `index += 1` — doing so jumped
            // over the brace, desynced the span, and let the returned
            // endpoint overshoot the word end (rubash#4452).
            '\'' => {
                index = skip_raw_quote(chars, index + 1, '\'');
                continue;
            }
            '"' => {
                index = skip_raw_quote(chars, index + 1, '"');
                continue;
            }
            '`' => {
                index = skip_raw_backtick(chars, index + 1);
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'{') => {
                depth += 1;
                index += 2;
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'(') => {
                index = skip_raw_command_substitution(chars, index + 2);
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'\'') => {
                index = skip_raw_ansi_c_span(chars, index + 2);
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'"') => {
                index = skip_raw_quote(chars, index + 2, '"');
                continue;
            }
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return index + 1;
                }
            }
            '\\' => index += 1,
            _ => {}
        }
        index += 1;
    }
    index
}

fn skip_raw_quote(chars: &[char], mut index: usize, quote: char) -> usize {
    while index < chars.len() {
        if chars[index] == '\\' && quote != '\'' {
            index += 2;
            continue;
        }
        if chars[index] == quote {
            return index + 1;
        }
        index += 1;
    }
    index
}

pub(in crate::executor::command_prepare) fn skip_raw_backtick(
    chars: &[char],
    mut index: usize,
) -> usize {
    while index < chars.len() {
        if chars[index] == '\\' {
            index += 2;
            continue;
        }
        if chars[index] == '`' {
            return index + 1;
        }
        index += 1;
    }
    index
}

/// Skip a raw `$'...'` span (index just past the opening `$'`): GNU
/// parse.y:5546-5558 hands the span to parse_matched_pair with P_ALLOWESC,
/// so a backslash escapes the next character (`\'` does not close) and the
/// closing `'` ends the span. Quotes inside the span are decoded DATA, not
/// outer word quoting.
pub(in crate::executor::command_prepare) fn skip_raw_ansi_c_span(
    chars: &[char],
    mut index: usize,
) -> usize {
    while index < chars.len() {
        if chars[index] == '\\' {
            index = (index + 2).min(chars.len());
            continue;
        }
        if chars[index] == '\'' {
            return index + 1;
        }
        index += 1;
    }
    index
}

/// One emission in the `${param OP word}` alternate merge stream.
pub(in crate::executor::command_prepare) enum AlternateEmit {
    /// Literal source text or an expanded field: glues to the open field
    /// or opens a new one.
    Text(String),
    /// A collapsed boundary (an ambient-IFS whitespace run, or an internal
    /// field edge inside a piece): closes the open field without
    /// producing an empty one.
    WordBoundary,
    /// A non-whitespace IFS delimiter: closes the current slot and
    /// materializes it — GNU keeps the empty field a delimiter pair
    /// bounds (`x::y` -> x, "", y) and even a leading one (`:x` -> "", x;
    /// measured GNU 5.3.20).
    DelimBoundary,
}

pub(in crate::executor::command_prepare) enum AlternatePiece {
    /// Source text outside every quote: expands, then splits on every
    /// ambient IFS char — expand_string_for_rhs runs the alternate under
    /// W_NOSPLIT2, so add_ifs_character leaves literal IFS bytes raw
    /// (subst.c:4462-4501, :11950-11980).
    Unquoted(String),
    /// A `'...'`, `"..."`, `$'...'` or `$"..."` span including its
    /// delimiters: its expanded fields stay whole.
    Quoted(String),
}

/// Split an alternate raw word at its top-level quote toggles. `$()`,
/// `${}` and backtick bodies are opaque (a quote char inside an expansion
/// does not toggle the word's quote state). `squotes_literal` is the
/// `"${...}"`-outer case where `'` is an ordinary character (it never
/// opens a quote inside double quotes), so only `"`-spans become Quoted
/// pieces.
pub(in crate::executor::command_prepare) fn segment_alternate_raw(
    raw: &str,
    squotes_literal: bool,
) -> Vec<AlternatePiece> {
    let chars: Vec<char> = raw.chars().collect();
    let mut pieces = Vec::new();
    let mut current = String::new();
    let mut index = 0usize;
    macro_rules! flush {
        () => {
            if !current.is_empty() {
                pieces.push(AlternatePiece::Unquoted(std::mem::take(&mut current)));
            }
        };
    }
    while index < chars.len() {
        let ch = chars[index];
        let dollar_quoted =
            ch == '$' && index + 1 < chars.len() && matches!(chars[index + 1], '\'' | '"');
        if ch == '"' || (ch == '\'' && !squotes_literal) || dollar_quoted {
            flush!();
            let start = index;
            let quote = if dollar_quoted {
                index += 1;
                chars[index]
            } else {
                ch
            };
            index += 1;
            while index < chars.len() {
                if chars[index] == '\\' && (quote != '\'' || dollar_quoted) {
                    index += 2;
                    continue;
                }
                // Inside a double-quoted span, `$(...)`, `${...}` and
                // backtick bodies are opaque exactly as in the Unquoted
                // scan below: a quote byte inside one does not close this
                // span. Without the skip, the inner `\"` of
                // `"$(printf '%s' "$@")"` closes the span early and the
                // `$@` falls into an Unquoted piece, where it is
                // list-expanded in the open (GNU: one field `AB`).
                if quote == '"'
                    && (chars[index] == '`'
                        || (chars[index] == '$'
                            && matches!(chars.get(index + 1), Some('(') | Some('{'))))
                {
                    index = balanced_alternate_span_end(&chars, index);
                    continue;
                }
                if chars[index] == quote {
                    index += 1;
                    break;
                }
                index += 1;
            }
            pieces.push(AlternatePiece::Quoted(
                chars[start..index.min(chars.len())].iter().collect(),
            ));
        } else if ch == '\\' {
            current.push(ch);
            if index + 1 < chars.len() {
                current.push(chars[index + 1]);
            }
            index += 2;
        } else if ch == '`' || (ch == '$' && matches!(chars.get(index + 1), Some('(') | Some('{')))
        {
            let end = balanced_alternate_span_end(&chars, index);
            for ch in &chars[index..end.min(chars.len())] {
                current.push(*ch);
            }
            index = end;
        } else {
            current.push(ch);
            index += 1;
        }
    }
    flush!();
    pieces
}

/// End offset of a `$(...)`, `${...}` or backtick span starting at index.
pub(in crate::executor::command_prepare) fn balanced_alternate_span_end(
    chars: &[char],
    index: usize,
) -> usize {
    match chars[index] {
        '`' => skip_raw_backtick(chars, index + 1),
        '$' if chars.get(index + 1) == Some(&'(') => {
            skip_raw_command_substitution(chars, index + 2)
        }
        '$' if chars.get(index + 1) == Some(&'{') => skip_raw_braced_parameter(chars, index + 2),
        _ => index + 1,
    }
}

/// End offset of an unquoted list-expansion token starting at index
/// (`$@`, `$*`, `${@...}`, `${*...}`, `${name[@]}`, `${name[*]}`), or
/// None when the char does not start one.
pub(in crate::executor::command_prepare) fn unquoted_list_token_end(
    chars: &[char],
    index: usize,
) -> Option<usize> {
    if chars[index] != '$' {
        return None;
    }
    match chars.get(index + 1) {
        Some('@') | Some('*') => Some(index + 2),
        Some('{') => {
            let end = skip_raw_braced_parameter(chars, index + 2);
            if end <= index + 2 {
                return None;
            }
            let inner: String = chars[index + 2..end - 1].iter().collect();
            if inner.starts_with('@') || inner.starts_with('*') {
                return Some(end);
            }
            for marker in ["[@]", "[*]"] {
                if let Some(pos) = inner.find(marker) {
                    if crate::executor::support_names::is_shell_name(&inner[..pos]) {
                        return Some(end);
                    }
                }
            }
            None
        }
        _ => None,
    }
}

/// Whether unquoted source text carries a list expansion (`$@`, `$*`,
/// `${name[@]}` ...) at its top level.
pub(in crate::executor::command_prepare) fn unquoted_alternate_text_has_list(
    text: &str,
    squotes_literal: bool,
) -> bool {
    let chars: Vec<char> = text.chars().collect();
    let mut index = 0usize;
    while index < chars.len() {
        match chars[index] {
            '\\' => index += 2,
            '\'' => {
                if squotes_literal {
                    index += 1;
                } else {
                    index = skip_raw_quote(&chars, index + 1, '\'');
                }
            }
            '"' => index = skip_raw_quote(&chars, index + 1, '"'),
            '`' => index = skip_raw_backtick(&chars, index + 1),
            '$' if matches!(chars.get(index + 1), Some('\'') | Some('"')) => {
                index += 2;
            }
            '$' if chars.get(index + 1) == Some(&'(') => {
                index = skip_raw_command_substitution(&chars, index + 2);
            }
            '$' => {
                if unquoted_list_token_end(&chars, index).is_some() {
                    return true;
                } else if chars.get(index + 1) == Some(&'{') {
                    index = skip_raw_braced_parameter(&chars, index + 2);
                } else {
                    index += 1;
                }
            }
            _ => index += 1,
        }
    }
    false
}

/// Whether the body of a `"`-wrapped alternate fragment (the text
/// between the outer quotes) carries a `$@`/`$*`-class list reference at
/// its own top level. The body is double-quoted context: `'` is an
/// ordinary character and a nested `"` span's content scans with this
/// same rule, but `$(...)` and backtick bodies are opaque — a list token
/// inside a command substitution belongs to that sub-expansion and
/// expands correctly through the posix scalar shortcut. A `${...}` span
/// is checked for the list forms at its opener (`${@...}`,
/// `${name[@]}`) and its inner text is then scanned with the same rule,
/// so an alternate nested inside it still counts (`"${w-$@}"` is a list
/// alternate). Mirrors the span machinery of
/// `unquoted_alternate_text_has_list`.
pub(in crate::executor::command_prepare) fn quoted_alternate_body_has_list(body: &str) -> bool {
    let chars: Vec<char> = body.chars().collect();
    let mut index = 0usize;
    while index < chars.len() {
        match chars[index] {
            '\\' => index += 2,
            '`' => index = skip_raw_backtick(&chars, index + 1),
            '$' if chars.get(index + 1) == Some(&'(') => {
                index = skip_raw_command_substitution(&chars, index + 2);
            }
            '$' => {
                if unquoted_list_token_end(&chars, index).is_some() {
                    return true;
                } else if chars.get(index + 1) == Some(&'{') {
                    let end = skip_raw_braced_parameter(&chars, index + 2);
                    if end > index + 2 {
                        let inner: String = chars[index + 2..end - 1].iter().collect();
                        if quoted_alternate_body_has_list(&inner) {
                            return true;
                        }
                    }
                    index = end;
                } else {
                    index += 1;
                }
            }
            _ => index += 1,
        }
    }
    false
}

/// Whether a fragment raw produces a list expansion GNU would flag
/// *qdollaratp — an unquoted list token, or one inside a double-quoted
/// piece (parameter_brace_expand_rhs, subst.c:8023-8027). Single-quoted
/// pieces stay literal — except under `squotes_literal` (the rhs sits
/// inside the enclosing `"${...}"`, where a `'` is an ordinary character
/// and `$` inside still expands: `"${u- x:'$@' }"` -> `x 'p:q' 'r s'` on
/// GNU 5.3.20), where their inner text scans like unquoted text.
pub(in crate::executor::command_prepare) fn alternate_raw_has_list_expansion(
    raw: &str,
    squotes_literal: bool,
) -> bool {
    segment_alternate_raw(raw, squotes_literal)
        .iter()
        .any(|piece| match piece {
            AlternatePiece::Unquoted(text) => {
                unquoted_alternate_text_has_list(text, squotes_literal)
            }
            AlternatePiece::Quoted(text) => {
                text.starts_with('"')
                    && text.len() >= 2
                    && unquoted_alternate_text_has_list(&text[1..text.len() - 1], true)
            }
        })
}

/// Whether a token `unquoted_list_token_end` accepted is of the `$@`
/// class (`$@`, `${@...}`, `${name[@]}`) — the only forms that set GNU's
/// has_dollar_at and fire the deferred non-whitespace-IFS split under a
/// quoted outer word (subst.c:12098-12160). `$*`/`${name[*]}` join into
/// one field and do not split the literal affixes (measured GNU 5.3.20:
/// `"${u- x:'$*' }"` -> one field `x:'p:q:r s'`).
fn alternate_list_token_is_at(chars: &[char], index: usize, end: usize) -> bool {
    match chars.get(index + 1) {
        Some('@') => true,
        Some('*') => false,
        Some('{') => {
            let inner: String = chars[index + 2..end - 1].iter().collect();
            if inner.starts_with('@') {
                return true;
            }
            if inner.starts_with('*') {
                return false;
            }
            match inner.find("[@]") {
                Some(pos) => crate::executor::support_names::is_shell_name(&inner[..pos]),
                None => false,
            }
        }
        _ => false,
    }
}

/// Whether unquoted source text carries a `$@`-class list expansion at
/// its top level.
pub(in crate::executor::command_prepare) fn unquoted_alternate_text_has_dollar_at(
    text: &str,
    squotes_literal: bool,
) -> bool {
    let chars: Vec<char> = text.chars().collect();
    let mut index = 0usize;
    while index < chars.len() {
        match chars[index] {
            '\\' => index += 2,
            '\'' => {
                if squotes_literal {
                    index += 1;
                } else {
                    index = skip_raw_quote(&chars, index + 1, '\'');
                }
            }
            '"' => index = skip_raw_quote(&chars, index + 1, '"'),
            '`' => index = skip_raw_backtick(&chars, index + 1),
            '$' if matches!(chars.get(index + 1), Some('\'') | Some('"')) => {
                index += 2;
            }
            '$' if chars.get(index + 1) == Some(&'(') => {
                index = skip_raw_command_substitution(&chars, index + 2);
            }
            '$' => {
                if let Some(end) = unquoted_list_token_end(&chars, index) {
                    if alternate_list_token_is_at(&chars, index, end) {
                        return true;
                    }
                    index = end;
                } else if chars.get(index + 1) == Some(&'{') {
                    index = skip_raw_braced_parameter(&chars, index + 2);
                } else {
                    index += 1;
                }
            }
            _ => index += 1,
        }
    }
    false
}

/// Whether a fragment raw contains a `$@`-class expansion — unquoted,
/// inside `"..."`, or inside `'...'` when `squotes_literal` (see
/// `alternate_raw_has_list_expansion`).
pub(in crate::executor) fn alternate_raw_has_dollar_at(raw: &str, squotes_literal: bool) -> bool {
    segment_alternate_raw(raw, squotes_literal)
        .iter()
        .any(|piece| match piece {
            AlternatePiece::Unquoted(text) => {
                unquoted_alternate_text_has_dollar_at(text, squotes_literal)
            }
            AlternatePiece::Quoted(text) => {
                text.starts_with('"')
                    && text.len() >= 2
                    && unquoted_alternate_text_has_dollar_at(&text[1..text.len() - 1], true)
            }
        })
}

/// Parse a `${name OP rhs}` inner body for the `-`/`+` alternate family
/// whose rhs carries a `$@`-class list source (GNU
/// parameter_brace_expand_rhs, subst.c:7960-8070 -> expand_string_for_rhs
/// subst.c:4462-4501): only that shape splices rhs fields into the
/// enclosing word. Returns (name, rhs, use_when_set, require_non_empty).
pub(in crate::executor) fn embedded_braced_list_default_parts(
    inner: &str,
) -> Option<(&str, &str, bool, bool)> {
    if inner.contains("$(") || inner.contains('`') {
        return None;
    }
    [":-", "-"]
        .into_iter()
        .filter_map(|op| {
            crate::executor::expand_braced_ops::split_once_outside_subscript_str(inner, op)
                .map(|(name, rhs)| (name, rhs, false, op.starts_with(':')))
        })
        .min_by_key(|(name, _, _, _)| name.len())
}

pub(in crate::executor) fn embedded_braced_alternate_parts(
    inner: &str,
) -> Option<(&str, &str, bool, bool)> {
    for op in [":-", "-", ":+", "+"] {
        if let Some((name, rhs)) =
            crate::executor::expand_braced_ops::split_once_outside_subscript_str(inner, op)
        {
            if is_shell_name(name) && !rhs.is_empty() && alternate_raw_has_dollar_at(rhs, true) {
                return Some((name, rhs, op.contains('+'), op.starts_with(':')));
            }
        }
    }
    None
}

/// Merge the emission stream into result fields (slot model: a
/// non-whitespace IFS delimiter closes and pushes the pending slot even
/// when empty, an IFS-whitespace boundary closes it only when it holds
/// text, a trailing empty slot is dropped — measured GNU 5.3.20).
pub(in crate::executor::command_prepare) fn merge_alternate_emits(
    emits: Vec<AlternateEmit>,
) -> Vec<String> {
    let mut result: Vec<String> = Vec::new();
    let mut current: Option<String> = None;
    for emit in emits {
        match emit {
            AlternateEmit::Text(text) => {
                current.get_or_insert_with(String::new).push_str(&text);
            }
            AlternateEmit::WordBoundary => {
                if let Some(slot) = current.take() {
                    result.push(slot);
                }
            }
            AlternateEmit::DelimBoundary => {
                result.push(current.take().unwrap_or_default());
            }
        }
    }
    if let Some(slot) = current {
        result.push(slot);
    }
    result
}

/// Scan expansion-produced text of an unquoted alternate piece for
/// ambient-IFS chars: whitespace IFS chars collapse to a boundary,
/// non-whitespace ones delimit — the rhs expands under W_NOSPLIT2 so
/// add_ifs_character leaves expansion-produced bytes raw in the istring
/// for the caller's split (subst.c:4462-4501, :11950-11980,
/// :12098-12160). In-band carriers keep themselves plus their payload
/// byte opaque so an escaped or protected character cannot delimit.
fn emit_alternate_scanned_text(text: &str, ifs_chars: &str, emits: &mut Vec<AlternateEmit>) {
    let Some(raw_byte_sentinel) =
        char::from_u32(crate::executor::substitution_metadata::RAW_BYTE_MARKER_ESCAPE)
    else {
        emits.push(AlternateEmit::Text(text.to_string()));
        return;
    };
    let mut chunk = String::new();
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ('\u{1}'..='\u{1f}').contains(&ch) || ch == raw_byte_sentinel {
            // Carrier byte: keep the marker and its payload opaque.
            chunk.push(ch);
            if let Some(payload) = chars.next() {
                chunk.push(payload);
            }
        } else if (raw_byte_sentinel..='\u{F8FF}').contains(&ch) {
            // Registry-zone marker without a payload byte.
            chunk.push(ch);
        } else if ifs_chars.contains(ch) {
            if !chunk.is_empty() {
                emits.push(AlternateEmit::Text(std::mem::take(&mut chunk)));
            }
            emits.push(if ch.is_whitespace() {
                AlternateEmit::WordBoundary
            } else {
                AlternateEmit::DelimBoundary
            });
        } else {
            chunk.push(ch);
        }
    }
    if !chunk.is_empty() {
        emits.push(AlternateEmit::Text(chunk));
    }
}

/// Emit the expansion fields an unquoted alternate piece produced.
/// Under a set IFS the fields rejoin on the IFS first char like GNU's
/// string_list_dollar_at PF_ASSIGNRHS join (subst.c:3020-3072) — the
/// raw join bytes then split again with the same rules — and every
/// unprotected IFS char in the joined text delimits. Under an empty IFS
/// nothing splits, but the `$@`/`${a[@]}` element boundaries GNU marked
/// with CTLNUL remain hard delimiters (subst.c:12153-12160).
pub(in crate::executor::command_prepare) fn emit_unquoted_alternate_fields(
    fields: Vec<String>,
    ifs_chars: &str,
    emits: &mut Vec<AlternateEmit>,
) {
    if ifs_chars.is_empty() {
        for (index, field) in fields.into_iter().enumerate() {
            if index > 0 {
                emits.push(AlternateEmit::DelimBoundary);
            }
            emits.push(AlternateEmit::Text(field));
        }
        return;
    }
    let Some(ifs_first) = ifs_chars.chars().next() else {
        return;
    };
    let ifs_first = ifs_first.to_string();
    emit_alternate_scanned_text(&fields.join(&ifs_first), ifs_chars, emits);
}
