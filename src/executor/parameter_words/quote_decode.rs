use super::{backtick_unit_end, substitution_unit_end};
use crate::executor::markers::DATA_DOLLAR;

pub(in crate::executor) fn decode_double_quotes_in_quoted_parameter_word(
    word: &str,
    posix: bool,
    heredoc: bool,
    preserve_names: bool,
) -> String {
    let mut output = String::new();
    let chars = word.chars().collect::<Vec<_>>();
    // GNU devel subst.c:859 string_extract_double_quoted (SX_SKIPDQ)
    // keeps inner delimiters until expand_word_internal scans the name.
    // Use the lexer's existing boundary for an unbraced $name, so the
    // walkers stop at either quote without treating it as literal data.
    let quote_boundary = |out: &mut String| {
        if preserve_names
            && out.ends_with(crate::executor::is_shell_name_char)
            && out
                .trim_end_matches(crate::executor::is_shell_name_char)
                .ends_with('$')
        {
            out.push(crate::lexer::PARAM_NAME_END_MARKER);
        }
    };
    let mut index = 0usize;
    while index < chars.len() {
        // GNU parse.y:4451 parse_comsub / parse.y:3877 parse_matched_pair:
        // a `$(...)` or `` `...` `` unit inside the ${...} word is a
        // self-contained parse unit — its interior quoting belongs to the
        // substitution's own grammar and is re-read fresh when the body
        // executes (subst.c:7143 command_substitute -> parse_and_execute).
        // The flat quote marking below (a `'` becomes DATA_SQUOTE in
        // non-POSIX mode, a `$'...'` is ansiexpanded) must not cross the
        // unit boundary, or the body's own quote characters reach the
        // inner parse as literal data (`"${u:-$(printf 'x y')}"` expanded
        // to `'x`). Copy the whole unit verbatim (rubash#1455).
        if chars[index] == '$' && chars.get(index + 1) == Some(&'(') {
            let end = crate::lexer::skip_parenthesized_unit_corrected(&chars, index + 1)
                .unwrap_or(chars.len());
            output.extend(&chars[index..end]);
            index = end;
            continue;
        }
        if chars[index] == '`' {
            let mut cursor = index + 1;
            output.push('`');
            while cursor < chars.len() {
                let ch = chars[cursor];
                output.push(ch);
                cursor += 1;
                if ch == '\\' && cursor < chars.len() {
                    output.push(chars[cursor]);
                    cursor += 1;
                } else if ch == '`' {
                    break;
                }
            }
            index = cursor;
            continue;
        }
        // GNU parse.y:5614-5626 read_token_word consumes $$ as one
        // parameter. Its second dollar cannot introduce an ANSI-C or
        // locale quote in the alternate of a quoted expansion (#2902).
        if chars[index] == '$' && chars.get(index + 1) == Some(&'$') {
            output.push_str("$$");
            index += 2;
            continue;
        }
        if chars[index] == '$' && chars.get(index + 1) == Some(&'\'') && posix && !heredoc {
            output.push(DATA_DOLLAR);
            output.push(crate::executor::markers::DATA_SQUOTE);
            index += 2;
            continue;
        }
        // GNU parse.y:4053-4070 (parse_matched_pair): inside a `${...}`
        // grouping construct a `$'...'` body is ansiexpanded at extraction
        // time and wrapped in sh_single_quote so the decoded bytes ride out
        // quote removal as data. Emit each decoded char in its data-carrier
        // form so the expansion walker never re-reads it as syntax; without
        // this the `'` is marked DATA_SQUOTE below and `$'\t'` inside
        // "${v-word}" leaks literal text (nquote.tests).
        if chars[index] == '$' && chars.get(index + 1) == Some(&'\'') && !heredoc && !posix {
            let mut body = String::new();
            let mut cursor = index + 2;
            let mut closed = false;
            while cursor < chars.len() {
                let ch = chars[cursor];
                if ch == '\\' && cursor + 1 < chars.len() {
                    body.push(ch);
                    body.push(chars[cursor + 1]);
                    cursor += 2;
                    continue;
                }
                if ch == '\'' {
                    closed = true;
                    cursor += 1;
                    break;
                }
                body.push(ch);
                cursor += 1;
            }
            if !closed {
                output.push('$');
                index += 1;
                continue;
            }
            index = cursor;
            for ch in crate::lexer::decode_ansi_c_quoted(&body).chars() {
                match ch {
                    '\'' => output.push(crate::executor::markers::DATA_SQUOTE),
                    '"' => output.push(crate::executor::markers::DATA_DQUOTE),
                    '\\' => output.push(crate::executor::markers::DATA_BACKSLASH),
                    '$' => output.push(DATA_DOLLAR),
                    '`' => output.push(crate::executor::markers::DATA_BACKTICK),
                    ' ' | '\t' | '\n' => {
                        output.push(crate::executor::markers::IFS_GLUE);
                        output.push(ch);
                    }
                    _ => output.push(ch),
                }
            }
            continue;
        }
        // A backslash escape outside a double-quote span survives quote
        // removal intact: the expansion pass turns it into protected data
        // (`\"` yields a literal quote, posixexp2 case 8). Dropping the
        // escaped quote here made the expansion output an unmarked bare
        // quote that later stages swallowed.
        if chars[index] == '\\'
            && index + 1 < chars.len()
            && (matches!(chars[index + 1], '$' | '`' | '"' | '\\' | '}' | '\n')
                // GNU parse.y dolbrace is POSIX-only: outside POSIX mode a
                // `'` inside "${var op word}" is literal data, so \' is an
                // escape pair producing a literal quote.
                || (!posix && chars[index + 1] == '\''))
        {
            // `\\` becomes the escaped-backslash marker (\x14) so the
            // expansion walker treats it as data, not as an escape for
            // the following character (GNU slashify_in_quotes: `\\` → `\`
            // but does NOT escape `$`; rhs-exp: `\\$selvecs` → `\&m68kcoff_vec`).
            if chars[index + 1] == '\\' {
                output.push(crate::executor::markers::DATA_BACKSLASH);
            } else if chars[index + 1] == '}' {
                // subst.c:11637 expand_word_internal, Q_DOLBRACE.
                output.push('}');
            } else if chars[index + 1] == '\'' {
                // GNU retains the backslash: `\'` inside a double-quoted
                // "${var op word}" survives quote removal as literal
                // backslash+quote (rhs-exp.tests `\'$selvecs\'`).
                output.push(crate::executor::markers::DATA_BACKSLASH);
                output.push(crate::executor::markers::DATA_SQUOTE);
            } else {
                output.push(chars[index]);
                output.push(chars[index + 1]);
            }
            index += 2;
            continue;
        }
        if chars[index] == '\'' && !posix && !heredoc {
            // Non-POSIX "${var op word}": ' is literal text, never an sq
            // opener. Emit it escaped so the expansion pass yields a data
            // quote and any following $( still expands (braces.tests).
            output.push(crate::executor::markers::DATA_SQUOTE);
            index += 1;
            continue;
        }
        if chars[index] == '\'' && posix && !heredoc {
            output.push(crate::executor::markers::DATA_SQUOTE);
            index += 1;
            continue;
        }
        // GNU parse.y:4451 parse_comsub / parse.y:3877
        // parse_matched_pair: a nested substitution inside the alternate
        // is a unit whose interior quotes belong to its own parse.
        // Consume $(...), ${...} and `...` verbatim — decoding an
        // interior `"` as an outer-context span corrupted the body
        // (`"${u:-$(printf "it's")}"` lost the quotes around `it's`,
        // and the surviving `'` then swallowed the substitution's
        // closer downstream). rubash#1468.
        if chars[index] == '$' && matches!(chars.get(index + 1), Some('(') | Some('{')) {
            if let Some(end) = substitution_unit_end(&chars, index, posix) {
                output.extend(chars[index..end].iter());
                index = end;
                continue;
            }
        }
        if chars[index] == '`' {
            let end = backtick_unit_end(&chars, index);
            output.extend(chars[index..end].iter());
            index = end;
            continue;
        }
        // rubash#3086: `$"..."` locale string — GNU's extraction-time
        // reader turns it into a genuine double-quoted span before the
        // word is ever scanned (parse.y:5546-5610 read_token_word:
        // locale_expand, then the sh_mkdoublequoted re-wrap at
        // parse.y:5582-5595; the ${...} extraction scan rides the same
        // reader, parse.y:4095-4126). Consume the `$` sigil and let the
        // double-quote sentence decode below process the span exactly
        // like a bare `"..."`. Without this the span's opening quote was
        // consumed as a plain sentence opener and the orphaned `$`
        // reached the expansion walker, which read the span's first
        // word as a parameter name (`${q-$"a b"}` expanded `$a` and
        // lost it). Heredoc words keep the raw text: GNU's
        // here-document scan does not locale-decode inside ${...}
        // words either (the `$'` arm above is gated the same way).
        if chars[index] == '$' && chars.get(index + 1) == Some(&'"') && !heredoc {
            index += 1;
        }
        if chars[index] != '"' {
            output.push(chars[index]);
            index += 1;
            continue;
        }

        quote_boundary(&mut output);
        index += 1;
        while index < chars.len() {
            // Nested substitution units stay verbatim inside a
            // double-quote span too (rubash#1468): their interior
            // quotes are their own, never span boundaries.
            if chars[index] == '$' && matches!(chars.get(index + 1), Some('(') | Some('{')) {
                if let Some(end) = substitution_unit_end(&chars, index, posix) {
                    output.extend(chars[index..end].iter());
                    index = end;
                    continue;
                }
            }
            if chars[index] == '`' {
                let end = backtick_unit_end(&chars, index);
                output.extend(chars[index..end].iter());
                index = end;
                continue;
            }
            match chars[index] {
                '"' => {
                    quote_boundary(&mut output);
                    index += 1;
                    break;
                }
                '\\' if matches!(chars.get(index + 1), Some('\\' | '"' | '$' | '`' | '\n')) => {
                    let escaped = chars[index + 1];
                    index += 2;
                    match escaped {
                        '\n' => {}
                        // `\\` becomes the escaped-backslash marker (\x14)
                        // so the expansion walker treats it as data, not as
                        // an escape for the following character (GNU
                        // slashify_in_quotes: `\\` → `\` but does NOT escape
                        // `$`; rhs-exp: `"\\$selvecs"` → `\&m68kcoff_vec`).
                        '\\' => {
                            output.push(crate::executor::markers::DATA_BACKSLASH);
                        }
                        // Protect `$` and `` ` `` from re-expansion: inside
                        // double quotes `\$` and `\`` are literal data that
                        // must not trigger parameter/command substitution.
                        '$' => output.push(DATA_DOLLAR),
                        '`' => output.push(crate::executor::markers::DATA_BACKTICK),
                        _ => output.push(escaped),
                    }
                }
                // GNU expand_word_internal with Q_DOUBLE_QUOTES: backslash
                // before a char NOT in CBSDQUOTE ($ ` " \ newline) is removed
                // — only the char survives (rhs-exp.tests: `\p` → `p`,
                // `\'` → `'`).
                '\\' => {
                    if let Some(&next) = chars.get(index + 1) {
                        index += 2;
                        output.push(next);
                    } else {
                        output.push('\\');
                        index += 1;
                    }
                }
                ch => {
                    output.push(ch);
                    index += 1;
                }
            }
        }
    }
    output
}
