use super::*;

pub(in crate::executor) fn decode_parameter_pattern_quotes(pattern: &str) -> String {
    decode_parameter_pattern_quotes_impl(pattern, true)
}

/// Case-pattern variant (rubash#2428): the input is text an expansion
/// already PRODUCED. Quoting is a read-time property only (parse.y
/// CTLESC marking); an expansion result carries no quoting, and GNU
/// performs no quote removal on case patterns (execute_cmd.c:3733-3736),
/// so quote characters arriving from a value are ordinary data — the
/// glob characters next to them stay live (`p='"*"'; case '"xb"' in
/// $p)` matches). Decoding the expanded text with the source-quote
/// rules literal-marked those globs away. Source-level quote syntax
/// never reaches this decoder from the case paths (any raw quote routes
/// the pattern to the quote-aware segment walk, whose segments split at
/// the quotes), so the `'`, `"` and `$'`/`$"` forms are copied as data;
/// the backslash arm and the DATA_SQUOTE carrier arm keep their shared
/// meaning (a `\` in a value still quotes the next character for the
/// matcher, exactly as quote_aware_glob_rhs treats `[[ == ]]` RHS data).
pub(in crate::executor) fn decode_case_pattern_expansion(pattern: &str) -> String {
    decode_parameter_pattern_quotes_impl(pattern, false)
}

fn decode_parameter_pattern_quotes_impl(pattern: &str, source_quotes: bool) -> String {
    let mut output = String::new();
    let chars = pattern.chars().collect::<Vec<_>>();
    let mut index = 0;
    while index < chars.len() {
        if source_quotes && chars[index] == '$' && chars.get(index + 1) == Some(&'\'') {
            index += 2;
            let mut quoted = String::new();
            let mut escaped = false;
            while index < chars.len() {
                let ch = chars[index];
                index += 1;
                if escaped {
                    quoted.push('\\');
                    quoted.push(ch);
                    escaped = false;
                    continue;
                }
                if ch == '\\' {
                    escaped = true;
                    continue;
                }
                if ch == '\'' {
                    break;
                }
                quoted.push(ch);
            }
            if escaped {
                quoted.push('\\');
            }
            push_literal_pattern_str(&mut output, &decode_ansi_c_escapes(&quoted));
            continue;
        }

        if source_quotes && chars[index] == '$' && chars.get(index + 1) == Some(&'"') {
            index += 2;
            while index < chars.len() {
                let ch = chars[index];
                index += 1;
                if ch == '"' {
                    break;
                }
                if ch == '\\' {
                    if let Some(escaped @ ('\\' | '"' | '$' | '`' | '\n')) =
                        chars.get(index).copied()
                    {
                        index += 1;
                        if escaped != '\n' {
                            push_literal_pattern_char(&mut output, escaped);
                        }
                        continue;
                    }
                }
                push_quoted_pattern_char(&mut output, ch);
            }
            continue;
        }

        match chars[index] {
            crate::executor::markers::DATA_SQUOTE => {
                output.push('\'');
                index += 1;
            }
            '\'' => {
                if !source_quotes {
                    // Data from an expansion result (rubash#2428).
                    output.push('\'');
                    index += 1;
                } else if let Some(close_offset) =
                    chars[index + 1..].iter().position(|ch| *ch == '\'')
                {
                    let close = index + 1 + close_offset;
                    for ch in &chars[index + 1..close] {
                        push_literal_pattern_char(&mut output, *ch);
                    }
                    index = close + 1;
                } else {
                    output.push('\'');
                    index += 1;
                }
            }
            '"' => {
                if !source_quotes {
                    // Data from an expansion result (rubash#2428).
                    output.push('"');
                    index += 1;
                    continue;
                }
                if !chars[index + 1..].contains(&'"') {
                    output.push('"');
                    index += 1;
                    continue;
                }
                index += 1;
                while index < chars.len() {
                    let ch = chars[index];
                    index += 1;
                    if ch == '"' {
                        break;
                    }
                    if ch == '\\' {
                        if let Some(escaped @ ('\\' | '"' | '$' | '`' | '\n')) =
                            chars.get(index).copied()
                        {
                            index += 1;
                            if escaped != '\n' {
                                push_literal_pattern_char(&mut output, escaped);
                            }
                            continue;
                        }
                    }
                    push_quoted_pattern_char(&mut output, ch);
                }
                // Mark the end of the double-quoted section so the embedded
                // parameter expander terminates any `$var` name at the
                // closing quote (e.g. `"$v"a` expands `$v` then appends `a`,
                // rather than treating `$va` as a single variable name).
                output.push(crate::lexer::PARAM_NAME_END_MARKER);
            }
            '\\' => {
                if let Some(ch) = chars.get(index + 1) {
                    if *ch == '\\' {
                        output.push(crate::executor::markers::DATA_DQUOTE);
                    } else {
                        push_literal_pattern_char(&mut output, *ch);
                    }
                    index += 2;
                } else {
                    // Trailing backslash is a literal backslash in a pattern
                    // (`${P#\}` matches a single `\`), not a dropped char.
                    output.push(crate::executor::markers::DATA_DQUOTE);
                    index += 1;
                }
            }
            ch => {
                output.push(ch);
                index += 1;
            }
        }
    }
    output
}

/// Literal-context variant of push_quoted_pattern_char: single-quoted,
/// ANSI-C and backslash-escaped pattern text is inert for expansion (GNU
/// pat_expand honors the quoting), so `$`, `` ` `` and `"` are emitted in
/// escaped form -- the embedded expander turns `\$` / \` / `\"` into data
/// characters instead of opening a substitution or a quote span.
pub(in crate::executor) fn push_literal_pattern_str(output: &mut String, value: &str) {
    use crate::executor::markers::{COMSUB_PAYLOAD_SENTINEL, LITERAL_CHAR_ESCAPE};
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        // rubash#4653: preserve U+E400 literal-escape pairs and
        // `U+E319<hex><hex>;` comsub payload carriers intact so CTLESC is not
        // injected between the hex digits and `;` (which would prevent the
        // pattern matcher's `decode_payload_sentinels_to_pairs` from decoding
        // control bytes like `\001`).
        if ch == LITERAL_CHAR_ESCAPE {
            output.push(ch);
            if let Some(next) = chars.next() {
                output.push(next);
            }
            continue;
        }
        if ch == COMSUB_PAYLOAD_SENTINEL {
            let mut probe = chars.clone();
            if let (Some(high), Some(low), Some(';')) = (probe.next(), probe.next(), probe.next()) {
                if high.is_ascii_hexdigit() && low.is_ascii_hexdigit() {
                    output.push(ch);
                    output.push(high);
                    output.push(low);
                    output.push(';');
                    chars = probe;
                    continue;
                }
            }
        }
        push_literal_pattern_char(output, ch);
    }
}

fn push_literal_pattern_char(output: &mut String, ch: char) {
    match ch {
        '\'' | '"' | '$' | '`' => {
            output.push('\\');
            output.push(ch);
        }
        _ => push_quoted_pattern_char(output, ch),
    }
}

/// Mask `"..."` spans of a pattern word into `slots` before the shared
/// quote decoder runs. GNU subst.c expands substitutions inside a quoted
/// pattern span with quoting live, so the OUTPUT chars are quoted (CTLESC)
/// — `"$p"` with p='*' is a literal `*` pattern while unquoted `$p` stays a
/// wildcard. The shared embedded expander strips that context, so the span
/// content is expanded here and every output char is literal-marked; the
/// caller's slot-restore then splices the marked text back after decoding.
pub(in crate::executor) fn mask_quoted_pattern_spans(
    pattern: &str,
    exec: &Executor,
    slots: &mut Vec<String>,
) -> String {
    let chars: Vec<char> = pattern.chars().collect();
    let mut i = 0usize;
    let mut single = false;
    let mut masked = String::with_capacity(pattern.len());
    while i < chars.len() {
        let ch = chars[i];
        if single {
            masked.push(ch);
            if ch == '\'' {
                single = false;
            }
            i += 1;
            continue;
        }
        if ch == '\'' {
            single = true;
            masked.push(ch);
            i += 1;
            continue;
        }
        if ch == '\\' && i + 1 < chars.len() {
            masked.push(ch);
            masked.push(chars[i + 1]);
            i += 2;
            continue;
        }
        // A `$(...)` / `` `...` `` / `${...}` unit is expanded later by the
        // shared expander; a `"` inside it belongs to the substitution body,
        // not to the pattern quoting layer (parse.y parse_comsub nests the
        // context). Skip the unit so `$(printf "%s" \\)` keeps its inner
        // quotes out of this mask.
        if ch == '$' && chars.get(i + 1) == Some(&'(') {
            if let Some(end) = crate::lexer::skip_parenthesized_unit_corrected(&chars, i + 1) {
                masked.extend(chars[i..end].iter());
                i = end;
                continue;
            }
        }
        if ch == '$' && chars.get(i + 1) == Some(&'{') {
            let rest: String = chars[i + 2..].iter().collect();
            // rubash#4654: matching_parameter_brace returns a UTF-8 byte offset
            // into `rest`, whereas `chars` is indexed by Unicode scalar values.
            if let Some(end_chars) = crate::executor::parameter_ops::matching_parameter_brace(&rest)
                .and_then(|end| rest.get(..end))
                .map(|prefix| prefix.chars().count())
            {
                masked.extend(chars[i..i + 2 + end_chars + 1].iter());
                i += 2 + end_chars + 1;
                continue;
            }
        }
        if ch == '`' {
            masked.push(ch);
            i += 1;
            while i < chars.len() {
                let bt = chars[i];
                masked.push(bt);
                i += 1;
                if bt == '\\' && i < chars.len() {
                    masked.push(chars[i]);
                    i += 1;
                    continue;
                }
                if bt == '`' {
                    break;
                }
            }
            continue;
        }
        // `$"..."` locale strings expand exactly like `"..."` in the C
        // locale (subst.c: the dollar is part of the quote syntax); keep the
        // `$` inside the masked span instead of leaking it into the pattern.
        let dollar_locale = ch == '$' && chars.get(i + 1) == Some(&'"');
        if ch == '"' || dollar_locale {
            let mut j = i + if dollar_locale { 2 } else { 1 };
            let mut content = String::new();
            let mut closed = false;
            while j < chars.len() {
                let inner = chars[j];
                if inner == '\\' && j + 1 < chars.len() {
                    let next = chars[j + 1];
                    // Inside `"..."`, `\` quotes only `$`, `` ` ``, `"`,
                    // `\`, and newline (GNU subst.c
                    // string_extract_double_quoted); every other `\X` is
                    // literal backslash + X. The embedded expander PRESERVES
                    // backslash sequences verbatim (it does not collapse
                    // `\\`), so pushing the doubled form doubled the final
                    // marker output and the pattern failed to match
                    // (`${v#"C:\Users"}` — rubash#127): emit exactly one
                    // backslash per source backslash; the post-expansion
                    // marking turns it into the proven single-literal form.
                    // A `\\` pair is likewise ONE literal backslash.
                    match next {
                        '$' | '`' | '"' => {
                            content.push(inner);
                            content.push(next);
                        }
                        '\'' => {
                            content.push('\\');
                            content.push('\\');
                            content.push('\\');
                            content.push(next);
                        }
                        '\\' => {
                            content.push('\\');
                        }
                        _ => {
                            content.push('\\');
                            content.push(next);
                        }
                    }
                    j += 2;
                    continue;
                }
                // Inside `"..."`, a `$(...)` / `` `...` `` / `${...}` is a
                // nested substitution with its own quoting rules — a `"`
                // inside it does NOT close the outer quote (parse.y
                // parse_matched_pair + parse_comsub nest the contexts).
                // Skip each as a unit so `"$(printf "%s" \\)"` keeps the
                // inner `"%s"` quotes inside the comsub.
                if inner == '$' && chars.get(j + 1) == Some(&'(') {
                    if let Some(end) =
                        crate::lexer::skip_parenthesized_unit_corrected(&chars, j + 1)
                    {
                        content.extend(chars[j..end].iter());
                        j = end;
                        continue;
                    }
                }
                if inner == '$' && chars.get(j + 1) == Some(&'{') {
                    let rest: String = chars[j + 2..].iter().collect();
                    // rubash#4654: matching_parameter_brace returns a UTF-8 byte offset
                    // into `rest`, whereas `chars` is indexed by Unicode scalar values.
                    if let Some(end_chars) =
                        crate::executor::parameter_ops::matching_parameter_brace(&rest)
                            .and_then(|end| rest.get(..end))
                            .map(|prefix| prefix.chars().count())
                    {
                        content.extend(chars[j..j + 2 + end_chars + 1].iter());
                        j += 2 + end_chars + 1;
                        continue;
                    }
                }
                if inner == '`' {
                    content.push(inner);
                    j += 1;
                    while j < chars.len() {
                        let bt = chars[j];
                        content.push(bt);
                        j += 1;
                        if bt == '\\' && j < chars.len() {
                            content.push(chars[j]);
                            j += 1;
                            continue;
                        }
                        if bt == '`' {
                            break;
                        }
                    }
                    continue;
                }
                if inner == '"' {
                    closed = true;
                    j += 1;
                    break;
                }
                if inner == '\'' {
                    // Inside `"..."` a `'` is literal data (GNU
                    // string_extract_double_quoted keeps it verbatim); a
                    // bare `'` handed to the embedded expander would be
                    // eaten as an unclosed quote opener, so feed it the
                    // escaped form (`${t//"'"/X}` in quote1.sub).
                    content.push('\\');
                    content.push(inner);
                    j += 1;
                    continue;
                }
                content.push(inner);
                j += 1;
            }
            if !closed {
                masked.push('"');
                i += 1;
                continue;
            }
            let expanded =
                exec.expand_embedded_parameters_preserving_escaped_single_quotes(&content);
            let mut marked = String::new();
            push_literal_pattern_str(&mut marked, &expanded);
            slots.push(marked);
            masked.push(crate::executor::markers::IFS_GLUE);
            masked.push_str(&(slots.len() - 1).to_string());
            i = j;
            continue;
        }
        masked.push(ch);
        i += 1;
    }
    masked
}

fn push_quoted_pattern_char(output: &mut String, ch: char) {
    if ch == '\'' {
        // A decoded literal quote must survive the embedded-parameter
        // expander, which drops a bare quote as an unclosed span. Emit it
        // escaped; the expander turns \\' into data.
        output.push('\\');
        output.push('\'');
        return;
    }
    // rubash#4126: GNU quote_string (pathexp.c) CTLESC-quotes EVERY
    // character of a quoted pattern span, and escape_case_pattern_literal
    // already applies that full-marking model on the case path. Marking
    // only `* ? [ \` left the other pattern-significant characters bare
    // for the matcher to read as operators: a quoted `]` closed a
    // bracket expression early, a quoted `-` became a range, quoted
    // `!`/`^` became bracket negation, quoted `#`/`%` became patsub
    // anchors, and a quoted `+` opened an extglob group. Mark the whole
    // printable-ASCII range; control bytes and non-ASCII characters
    // keep the bare spelling (their data rides separate carriers).
    if ch.is_ascii_graphic() || ch == ' ' {
        output.push(crate::executor::markers::CTLESC);
    }
    output.push(ch);
}
