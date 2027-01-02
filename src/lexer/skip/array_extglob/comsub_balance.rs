use super::*;

/// Return `true` if every top-level `$(...)` command substitution in `input`
/// is balanced, using the corrected case-depth tracker.  This is a secondary
/// check used to override false positives from `has_unclosed_command_substitution`
/// (continuation.rs) without editing that captain-exclusive file.
pub(crate) fn command_substitutions_balanced(input: &str) -> bool {
    let chars: Vec<char> = input.chars().collect();
    let mut index = 0usize;
    let mut single = false;
    let mut double = false;
    let mut ansi_single = false;
    let mut escaped = false;
    let mut comment_start = true;
    let mut in_comment = false;

    while index < chars.len() {
        let ch = chars[index];
        if in_comment {
            if ch == '\n' {
                in_comment = false;
                comment_start = true;
            }
            index += 1;
            continue;
        }
        if escaped {
            escaped = false;
            comment_start = false;
            index += 1;
            continue;
        }
        if ch == '\n' && !single && !double && !ansi_single {
            comment_start = true;
            index += 1;
            continue;
        }
        if ch == '#' && !single && !double && !ansi_single && comment_start {
            in_comment = true;
            index += 1;
            continue;
        }
        if ch.is_whitespace() && !single && !double && !ansi_single {
            comment_start = true;
            index += 1;
            continue;
        }
        if ansi_single {
            if ch == '\\' {
                escaped = true;
            } else if ch == '\'' {
                ansi_single = false;
            }
            comment_start = false;
            index += 1;
            continue;
        }
        if ch == '\\' && !single {
            escaped = true;
            comment_start = false;
            index += 1;
            continue;
        }
        if ch == '$' && !single && !double && chars.get(index + 1) == Some(&'$') {
            comment_start = false;
            index += 2;
            continue;
        }
        if ch == '$' && !single && !double && chars.get(index + 1) == Some(&'\'') {
            ansi_single = true;
            comment_start = false;
            index += 2;
            continue;
        }
        if ch == '\'' && !double && !ansi_single {
            single = !single;
            comment_start = false;
            index += 1;
            continue;
        }
        if ch == '"' && !single && !ansi_single {
            double = !double;
            comment_start = false;
            index += 1;
            continue;
        }
        if single {
            index += 1;
            continue;
        }
        // Skip ${...} parameter expansion so a `$(` inside it is not mistaken
        // for a top-level command substitution.
        if ch == '$' && chars.get(index + 1) == Some(&'{') && !double {
            // rubash#281 (perf4 shape; same fix the captain landed in
            // continuation.rs): the String copy re-collected the ENTIRE
            // remaining input per `${` — O(tail^2) per call. The zero-copy
            // chars API (scan_braced_parameter_body_chars, rubash#185)
            // requires the `${` opener at slice[0], so the slice INCLUDES
            // it; `scan.end` is the CHAR count of the body past the `}`.
            let body = &chars[index..];
            let context = crate::lexer::dolbrace::BraceContext {
                outer_double_quote: double,
                posix: false,
                replacement_context: false,
                initial_state: crate::lexer::dolbrace::DolbraceState::Param,
            };
            if let Some(scan) =
                crate::lexer::dolbrace::scan_braced_parameter_body_chars(body, context)
            {
                index += 2 + scan.end;
                comment_start = false;
                continue;
            }
            // Unterminated ${...}: fall through; the input is unclosed.
            return false;
        }
        // Skip backtick command substitution.
        if ch == '`' && !double {
            if let Some(end) = skip_backtick_corrected(&chars, index) {
                index = end;
                comment_start = false;
                continue;
            }
            return false;
        }
        if ch == '$' && !single && chars.get(index + 1) == Some(&'(') {
            // GNU parse.y:4463-4470 (parse_comsub) + parse.y:4970
            // (parse_arith_cmd): a `$((` whose second `(`'s group closes
            // right before a `)` is ONE arithmetic unit (P_ARITH matched
            // pair) — the unit skip must classify it BEFORE the generic
            // command-substitution unit scan. That scan enters the body as
            // command text, where its heredoc arm (skip_heredoc_in_chars_
            // with_closure) reads a shift `<<` as a here-document start
            // and swallows the closing `))`, so a nested arithmetic
            // expansion read as unbalanced here (rubash#2930). The gate's
            // text must start at the `((` opener (its documented
            // contract); a subshell-or-list verdict falls through to the
            // generic scan unchanged.
            if chars.get(index + 2) == Some(&'(')
                && super::dollar_double_paren_is_arithmetic(
                    &chars[index + 1..].iter().collect::<String>(),
                )
            {
                if let Some(end) = skip_arith_substitution_corrected(&chars, index + 3) {
                    index = end;
                    comment_start = false;
                    continue;
                }
            }
            if let Some(end) = skip_parenthesized_unit_corrected(&chars, index + 1) {
                index = end;
                comment_start = false;
                continue;
            }
            // Check for $((...)) arithmetic.
            if chars.get(index + 2) == Some(&'(') {
                if let Some(end) = skip_arith_substitution_corrected(&chars, index + 3) {
                    index = end;
                    comment_start = false;
                    continue;
                }
            }
            // Genuinely unbalanced command substitution.
            return false;
        }
        // perf19: top-level heredoc — the body is raw text (GNU
        // make_cmd.c:512 make_here_document reads it line by line with no
        // paren state; parse.y:3120 gather_here_documents, parse.y:3557
        // read_token stream past the terminator), so the body's parens
        // never feed this balance scan. Same arm as the parked balanced
        // scan.
        if !single
            && !double
            && !ansi_single
            && ch == '<'
            && chars.get(index + 1) == Some(&'<')
            && chars.get(index + 2) != Some(&'<')
        {
            if let Some((next, _terminator_found)) =
                crate::lexer::heredoc_scan::skip_heredoc_top_level(&chars, index)
            {
                index = next;
                comment_start = true;
                continue;
            }
        }
        // `<<<` here-string (parse.y:3690-3706): one operator, consumed
        // atomically so its second `<` is never a `<<` opener.
        if !single
            && !double
            && !ansi_single
            && ch == '<'
            && chars.get(index + 1) == Some(&'<')
            && chars.get(index + 2) == Some(&'<')
        {
            index += 3;
            continue;
        }
        if !single && !double && !ansi_single {
            comment_start = false;
        }
        index += 1;
    }
    true
}
