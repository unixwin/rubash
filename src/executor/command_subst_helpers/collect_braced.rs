#[cfg(test)]
pub(in crate::executor) fn collect_braced_parameter_name(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) -> String {
    collect_braced_parameter_body(chars).0
}

/// Collects the `${`-body and reports whether the closing `}` was found.
/// GNU subst.c parameter_brace_expand verdicts an unterminated `${body`
/// (`PS1='a${bad'`) as `bad substitution` naming the whole word; the
/// prompt pass needs the termination bit to raise that verdict (the
/// ordinary word paths keep their historical silent behavior).
pub(in crate::executor) fn collect_braced_parameter_body(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) -> (String, bool) {
    let mut name = String::new();
    let terminated = collect_braced_parameter_body_into(chars, &mut name);
    (name, terminated)
}

/// Appending form of [`collect_braced_parameter_body`]: the caller supplies
/// the buffer so hot walkers can collect straight into a pooled synthetic
/// `${...}` word instead of staging a per-fragment `String` (GNU
/// subst.c:9777 parameter_brace_expand scans the same body inline — the
/// intermediate is a port artifact, not GNU state).
pub(in crate::executor) fn collect_braced_parameter_body_into(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    body: &mut String,
) -> bool {
    let mut nested = 0usize;
    let mut single = false;
    let mut double = false;
    let mut ansi_c = false;
    while let Some(ch) = chars.next() {
        // Inside single quotes everything is literal, including backslashes;
        // only the next single quote ends the quoted region.
        if single {
            if ch == '\'' {
                single = false;
            }
            body.push(ch);
            continue;
        }
        // Inside a $'...' ANSI-C span a backslash escapes the following
        // character, so '\'' is data rather than the closing quote (GNU parse.y
        // extract_dollar_brace_string). Without this the escaped quote ends the span
        // early and the trailing '}' is swallowed, leaving a heredoc body
        // such as 7: ${x%'$'a\t\\'b'}' unexpanded.
        if ansi_c {
            body.push(ch);
            if ch == '\\' {
                if let Some(escaped) = chars.next() {
                    body.push(escaped);
                }
            } else if ch == '\'' {
                ansi_c = false;
            }
            continue;
        }
        if double {
            if ch == '"' {
                double = false;
                body.push(ch);
                continue;
            }
            if ch == '\\' {
                body.push(ch);
                if let Some(escaped) = chars.next() {
                    body.push(escaped);
                }
                continue;
            }
            body.push(ch);
            continue;
        }
        // GNU Bash scans `\` plus the following character as one unit
        // (extract_dollar_brace_string advances by two). `\\` is a literal
        // backslash, `\}` a literal closing brace; neither closes the name.
        if ch == '\\' {
            if let Some(escaped) = chars.next() {
                body.push('\\');
                body.push(escaped);
            } else {
                body.push('\\');
            }
            continue;
        }
        if ch == '$' && chars.peek().copied() == Some('\'') {
            // $'...' is an ANSI-C quoted span, a quoting mode distinct
            // from a plain single quote: backslashes inside it escape data.
            chars.next();
            ansi_c = true;
            body.push('$');
            body.push('\'');
            continue;
        }
        if ch == '$' && chars.peek().copied() == Some('(') {
            // A `$(...)` inside `${...}` is a command list of its own
            // (subst.c:1825 extract_dollar_brace_string hands the
            // substitution span to parse_comsub, parse.y:4451): its `#`
            // comments and heredoc bodies are opaque, so a quote character
            // inside them must not leak into this brace scan. Skip the
            // whole unit with the corrected paren scanner (which carries
            // the comment/heredoc arms) instead of quote-tracking through
            // it — without this, the `'` in `# don't` opened a phantom
            // single-quote that swallowed the closing `}` and the `}`
            // leaked into the default word (rubash#3823 d1). Unbalanced
            // input falls through to the literal push below (the old
            // behavior); the `(` is then ordinary text.
            let rest: Vec<char> = (*chars).clone().collect();
            if let Some(end) = crate::lexer::skip_parenthesized_unit_corrected(&rest, 0) {
                body.push('$');
                for c in rest[..end].iter() {
                    body.push(*c);
                }
                for _ in 0..end {
                    chars.next();
                }
                continue;
            }
            body.push(ch);
            continue;
        }
        if ch == '\'' {
            single = true;
            body.push(ch);
            continue;
        }
        if ch == '"' {
            double = true;
            body.push(ch);
            continue;
        }
        if ch == '[' {
            body.push(ch);
            continue;
        }
        if ch == ']' {
            body.push(ch);
            continue;
        }
        if ch == '$' && chars.peek().copied() == Some('{') {
            chars.next();
            nested += 1;
            body.push('$');
            body.push('{');
            continue;
        }
        if ch == '}' {
            if nested == 0 {
                return true;
            }
            nested -= 1;
            body.push(ch);
            continue;
        }
        body.push(ch);
    }
    false
}
