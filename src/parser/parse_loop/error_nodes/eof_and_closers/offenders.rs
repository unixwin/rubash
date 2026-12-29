//! Compound-head offender scans (`loop_head_offender`, `if_frame_offender`).

use super::*;

/// The syntax-error token of a failed `while`/`until` head (rubash#2087):
/// the first token that cannot continue the condition compound_list —
/// either a closer owned by another frame (first_mismatched_closer,
/// seeded with the loop frame) or the first `done` at compound depth
/// zero, which arrived where the grammar requires `do` (the walk mirrors
/// find_loop_do's boundary-stack scan, so `done`s closing nested
/// constructs in the condition are skipped). None ⇒ every `done` in the
/// stream is nested and the input truly ended inside the condition.
pub(in crate::parser::parse_loop) fn loop_head_offender(
    tokens: &[Token],
    opener_index: usize,
    opener: &'static str,
) -> Option<usize> {
    // GNU parse.y:867-877: the condition is a compound_list, and a list
    // cannot BEGIN with a reserved word that starts no command — in
    // `while do done' the loop's own DO cannot double as the
    // condition's first token, and yyerror names `do' itself, where
    // the scans below would name the later `done' (rubash#2742).
    // Leading separators and `!'/`time' prefixes leave the head
    // position open; the first real token decides. (A first token
    // that starts a command — a word, a nested opener, a redirect —
    // ends the check: later `done's are the scans' business.)
    let mut head = opener_index + 1;
    loop {
        match tokens.get(head) {
            None => break,
            Some(token) if token.kind == TokenKind::Semicolon => head += 1,
            Some(token)
                if token.kind == TokenKind::Keyword
                    && matches!(token.value.as_str(), "!" | "time") =>
            {
                head += 1;
            }
            Some(token) => {
                if token.kind == TokenKind::Keyword
                    && command_boundary_keyword_allowed(tokens, head)
                    && matches!(
                        token.value.trim_end(),
                        "do" | "done" | "then" | "elif" | "else" | "fi" | "esac" | "}"
                    )
                {
                    return Some(head);
                }
                break;
            }
        }
    }
    let mismatched = first_mismatched_closer(&tokens[opener_index + 1..], opener)
        .map(|rel| opener_index + 1 + rel);
    let mut stack = Vec::new();
    let mut depth_zero_done = None;
    let mut index = opener_index + 1;
    while index < tokens.len() {
        if stack.is_empty()
            && command_boundary_keyword_allowed(tokens, index)
            && is_keyword(tokens, index, "done")
        {
            depth_zero_done = Some(index);
            break;
        }
        update_compound_boundary_stack(tokens, index, &mut stack);
        index += 1;
    }
    match (mismatched, depth_zero_done) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, done) => done,
    }
}

/// GNU parse.y if-compound grammar over a *failed* `if` parse: tracks the
/// `if` frame's position and returns the region index of the first token
/// the grammar rejects at its position (`if then; fi` → `then`, `if x; fi`
/// → `fi`, `if x; then y; done` → `done`), skipping nested compound
/// interiors. Phase keywords (`then`/`elif`/`else`/`fi`) are legal only
/// after a `;` separator and only when the current phase already saw a
/// command — that is exactly the condition GNU's list/term rules require.
/// None ⇒ input truly ended inside the `if` (an EOF error).
pub(in crate::parser::parse_loop) fn if_frame_offender(region: &[Token]) -> Option<usize> {
    let mut stack: Vec<&'static str> = vec!["if"];
    let mut in_condition = true;
    let mut expect_command = true;
    let mut phase_has_command = false;
    for (index, token) in region.iter().enumerate() {
        if stack.len() == 1 && token.kind == TokenKind::Semicolon {
            if expect_command {
                // GNU parse.y linebreak: newline_list folds any run of
                // newlines between list terms — `if x\n\ny\nthen` is
                // legal, and a comment-only line contributes nothing but
                // its newline. Only a literal `;` with no command before
                // it offends (`if ;`, `if x; ;`).
                if token.line_break {
                    continue;
                }
                return Some(index); // `if ;`, `if x; ;`, `if x; then ;`
            }
            expect_command = true;
            continue;
        }
        if token.kind == TokenKind::Keyword {
            let value = token.value.trim_end();
            // A folded arithmetic command is a COMMAND, never a phase
            // keyword: the parse_dparen fold keeps the whole `((…))' in
            // a single Keyword token (the same shape
            // push_unexpected_token_error_named special-cases for
            // rubash#3204), and GNU's grammar accepts it wherever a
            // command is accepted (parse.y:1203 arith_command). The
            // phase-keyword legality check below would otherwise blame
            // it as the offender — `if ((1))' at EOF named `((1))'
            // instead of the `if' EOF report (rubash#3184). At our own
            // frame level it plays the word token's role: the phase's
            // command.
            if token.value.starts_with("((") && token.value.ends_with("))") {
                if stack.len() == 1 {
                    expect_command = false;
                    phase_has_command = true;
                }
                continue;
            }
            // A compound command opener at our own frame level starts a
            // command (`if (x); fi` ⇒ the missing `then` blames `fi`).
            if stack.len() == 1 {
                match value {
                    "(" | "if" | "for" | "while" | "until" | "select" | "case" => {
                        expect_command = false;
                        phase_has_command = true;
                    }
                    _ => {}
                }
            }
            if value.starts_with('{') {
                if stack.len() == 1 {
                    expect_command = false;
                    phase_has_command = true;
                }
                if !value.ends_with('}') {
                    stack.push("{");
                }
                continue;
            }
            match value {
                "(" => {
                    stack.push("(");
                    continue;
                }
                "if" => {
                    stack.push("if");
                    continue;
                }
                "for" | "while" | "until" | "select" => {
                    stack.push(match value {
                        "for" => "for",
                        "while" => "while",
                        "until" => "until",
                        _ => "select",
                    });
                    continue;
                }
                "case" => {
                    stack.push("case");
                    continue;
                }
                _ => {}
            }
            // Closers pop matching nested frames; our own `fi` is itself
            // the offender because this parse already failed (GNU rejects
            // the `fi` that arrives while the structure is still broken).
            match value {
                ")" => {
                    if matches!(stack.last(), Some(&"(")) {
                        stack.pop();
                    } else if !matches!(stack.last(), Some(&"case")) {
                        return Some(index);
                    }
                    continue;
                }
                "fi" => {
                    if stack.len() > 1 && matches!(stack.last(), Some(&"if")) {
                        stack.pop();
                    } else {
                        return Some(index);
                    }
                    continue;
                }
                "done" => {
                    if matches!(stack.last(), Some(&"for" | &"while" | &"until" | &"select")) {
                        stack.pop();
                    } else {
                        return Some(index);
                    }
                    continue;
                }
                "esac" => {
                    if matches!(stack.last(), Some(&"case")) {
                        stack.pop();
                    } else {
                        return Some(index);
                    }
                    continue;
                }
                "}" => {
                    if matches!(stack.last(), Some(&"{")) {
                        stack.pop();
                    } else {
                        return Some(index);
                    }
                    continue;
                }
                ";;" | ";&" | ";;&" => {
                    if !matches!(stack.last(), Some(&"case")) {
                        return Some(index);
                    }
                    continue;
                }
                _ => {}
            }
            if stack.len() != 1 {
                continue;
            }
            // Command-position modifiers GNU accepts before a command word.
            if matches!(value, "time" | "!") {
                expect_command = false;
                phase_has_command = true;
                continue;
            }
            if expect_command {
                // A phase keyword is legal after `;` only when the phase
                // already contains a command; every other keyword here is
                // the offender.
                let legal = match value {
                    "then" => in_condition && phase_has_command,
                    "elif" | "else" => !in_condition && phase_has_command,
                    _ => false,
                };
                if !legal {
                    return Some(index);
                }
            } else {
                // Argument position: a reserved word carries force only
                // where a command is expected (GNU parse.y
                // CHECK_FOR_RESERVED_WORD, parse.y:3168) — after a
                // command word it is an ordinary argument, so the
                // condition of `if true then echo hi; fi' is the single
                // command `true then echo hi' and the failure surfaces
                // at the `fi' that arrived where THEN was expected
                // (rubash#2741). The phase state does not change.
                continue;
            }
            match value {
                "then" => in_condition = false,
                "elif" => in_condition = true,
                _ => {}
            }
            expect_command = true;
            phase_has_command = false;
            continue;
        }
        if stack.len() == 1 {
            expect_command = false;
            phase_has_command = true;
        }
    }
    None
}
