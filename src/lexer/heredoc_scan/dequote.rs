/// GNU `string_quote_removal` applied to a here-document delimiter word
/// (rubash#738).
///
/// Quote characters are REMOVED — they are syntax, never delimiter text —
/// while the characters they protect stay literal:
///
///   * outside quotes an unquoted `\X` contributes `X` (`<<\EOF` names
///     `EOF`, `<<E\'OF` names `E'OF`, `<<a\\b` names `a\b`);
///   * a single-quoted run contributes its bytes verbatim;
///   * inside double quotes a backslash quotes only `$`, `` ` ``, `"`, `\`
///     and newline; before anything else it stays part of the delimiter
///     (GNU double-quote rules).
///
/// The previous blanket `replace(['\'', '"', '\\'], "")` dropped the
/// protected characters too: `<<E\'OF` was read as `EOF`, the terminator
/// `E'OF` never matched, and the heredoc ran to end-of-file — silently
/// consuming the rest of the script with rc 0.
///
/// ANSI-C members decode too: `<<E$'\t'F` names `E<TAB>F` (GNU
/// read_token_word decodes `$'...'` before make_cmd.c stores
/// `here_doc_eof`, parse.y:5546 + subst.c ansiexpand). This function is
/// the delimiter's quote-removal owner — every delimiter-text consumer
/// (parser storage, heredoc scanning, alias streams, comsub headers,
/// `{var}<<` runtime re-derivation) runs it on the RAW word text, never
/// on the word's carrier-transport value: the #2919 path-escape
/// (`echo \Users` keeps the backslash) collapses `\X` and `\\X` to the
/// same carrier run in the value, so only the raw word can answer
/// GNU's escape-or-literal question for the delimiter position.
pub(crate) fn dequote_heredoc_delimiter(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    let mut single = false;
    let mut double = false;
    while let Some(c) = chars.next() {
        if single {
            if c == '\'' {
                single = false;
            } else {
                out.push(c);
            }
            continue;
        }
        if double {
            match c {
                '"' => double = false,
                '\\' => match chars.peek().copied() {
                    Some(next) if matches!(next, '$' | '`' | '"' | '\\') => {
                        out.push(next);
                        let _ = chars.next();
                    }
                    Some('\n') => {
                        chars.next();
                    }
                    // A backslash before anything else is literal inside
                    // double quotes (GNU: only $ ` " \ and newline quote).
                    _ => out.push('\\'),
                },
                _ => out.push(c),
            }
            continue;
        }
        match c {
            '\'' => single = true,
            '"' => double = true,
            '$' if chars.peek() == Some(&'(') || chars.peek() == Some(&'{') => {
                // `$(...)` / `${...}`: substitution bodies travel
                // verbatim. GNU read_token_word copies a command
                // substitution's text for later parsing without
                // quote removal (parse.y:5610-5631), and
                // string_quote_removal never walks inside the span —
                // `<<$(touch C:\Users\x)` names the body verbatim
                // (rubash#2686). Copy through the balanced closer,
                // quote- and escape-aware; an unterminated span
                // copies to end of word.
                let Some(open) = chars.next() else {
                    break;
                };
                out.push('$');
                out.push(open);
                let (nest_open, nest_close) = if open == '(' { ('(', ')') } else { ('{', '}') };
                let mut depth = 1usize;
                let mut span_single = false;
                let mut span_double = false;
                let mut span_escape = false;
                while let Some(span_ch) = chars.next() {
                    out.push(span_ch);
                    if span_escape {
                        span_escape = false;
                        continue;
                    }
                    match span_ch {
                        '\\' => span_escape = true,
                        '\'' if !span_double => span_single = !span_single,
                        '"' if !span_single => span_double = !span_double,
                        c if c == nest_open && !span_single && !span_double => depth += 1,
                        c if c == nest_close && !span_single && !span_double => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        '`' if !span_single && !span_double && open == '(' => {
                            // A backquote inside the span is body
                            // text of the substitution; skip to its
                            // closing backquote so a `)` inside it
                            // is not mistaken for the closer.
                            while let Some(bq) = chars.next() {
                                out.push(bq);
                                if bq == '\\' {
                                    if let Some(next) = chars.next() {
                                        out.push(next);
                                    }
                                } else if bq == '`' {
                                    break;
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            '`' => {
                // A backquote span is body text (subst.c:7143
                // command_substitute copies it verbatim): copy
                // through the closing backquote, honoring `\`'.
                out.push('`');
                while let Some(bq) = chars.next() {
                    out.push(bq);
                    if bq == '\\' {
                        if let Some(next) = chars.next() {
                            out.push(next);
                        }
                    } else if bq == '`' {
                        break;
                    }
                }
            }
            // `$$` is two literal characters; the second one does not
            // start a `$'...'` or `$"..."` (parse.y read_token_word).
            '$' if chars.peek() == Some(&'$') => {
                chars.next();
                out.push_str("$$");
            }
            // `$"..."` is translated, then treated as a double-quoted
            // string (parse.y:5546-5598 locale_expand, sh_mkdoublequoted),
            // so the `$` is not delimiter text.
            '$' if chars.peek() == Some(&'"') => {}
            '$' if chars.peek() == Some(&'\'') => {
                // `$'...'` ANSI-C span: gather with P_ALLOWESC (a `\`
                // escapes the next byte, so `\'` never closes — the same
                // walk decode_ansi_c_span uses, parse.y:5546-5558) and
                // push the plain decoded text.
                chars.next();
                let mut quoted = String::new();
                let mut escaped = false;
                for quoted_ch in chars.by_ref() {
                    if escaped {
                        quoted.push('\\');
                        quoted.push(quoted_ch);
                        escaped = false;
                        continue;
                    }
                    if quoted_ch == '\\' {
                        escaped = true;
                        continue;
                    }
                    if quoted_ch == '\'' {
                        break;
                    }
                    quoted.push(quoted_ch);
                }
                if escaped {
                    quoted.push('\\');
                }
                out.push_str(&super::super::decode_ansi_c_quoted(&quoted));
            }
            '\\' => {
                if let Some(escaped) = chars.next() {
                    out.push(escaped);
                }
            }
            _ => out.push(c),
        }
    }
    out
}
