use super::*;

/// The post-loop fold passes over one command list (whole parse or inline
/// section body): gated exactly as when they lived inline in
/// parse_with_options.
pub(in crate::parser) fn fold_command_list(commands: Vec<CommandNode>) -> Vec<CommandNode> {
    // Fast-exit admissions: each fold below is a whole-list pass whose map
    // is the identity for commands lacking its trigger field, so a list
    // with no trigger anywhere returns unchanged — skipping the
    // per-command rebuild. (GNU anchor: the folds model grammar
    // productions the token stream already proved absent; a list with no
    // pipe connector has no pipeline production to fold — parse.y:1337ff
    // — and so on for `time'/`!'/`&&'/`&'. nvm.sh -n runs 1578
    // parse_with_options calls for nested bodies whose commands carry no
    // trigger at all; the six unconditional passes cost 468ms of its
    // 848ms parse phase.)

    let has_pipeline = commands.iter().any(|command| command.pipe.is_some());
    let c = if has_pipeline {
        fold_pipeline_commands(commands)
    } else {
        commands
    };
    // time_prefix_from_command fires only when a command's first word is
    // the literal `time'; fold_time_pipeline_commands looks through
    // pipeline_command stages' first words, fold_time_simple_commands at
    // the command's own words — the gate covers both.
    let has_time_prefix = c.iter().any(|command| {
        command.words.first().is_some_and(|word| word == "time")
            || command
                .pipeline_command
                .as_ref()
                .and_then(|pipeline| pipeline.stages.first())
                .and_then(|stage| stage.words.first())
                .is_some_and(|word| word == "time")
    });
    let c = if has_time_prefix {
        fold_time_pipeline_commands(c)
    } else {
        c
    };
    let c = if has_time_prefix {
        fold_time_simple_commands(c)
    } else {
        c
    };
    let has_inverted = c.iter().any(|command| command.inverted);
    let c = if has_inverted {
        fold_inverted_commands(c)
    } else {
        c
    };
    let has_and_or = c.iter().any(|command| command.and_or.is_some());
    let c = if has_and_or {
        fold_and_or_list_commands(c)
    } else {
        c
    };
    let has_background = c.iter().any(|command| command.background);
    if has_background {
        fold_background_commands(c)
    } else {
        c
    }
}

/// The innermost `__RUBASH_PARSE_ERROR__`-marked command inside a folded
/// compound's body (brace group, function body, case clause bodies), or the
/// command itself when it is the error node. The main loop uses this to fail
/// the whole logical line the way GNU's yyparse does.
/// Which closer set an inline section stops at. Mirrors the stop sets of
/// the slice scanners this replaces (find_if_then / parse_if_section).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::parser) enum SectionStop {
    None,
    /// An `if`/`elif` condition: stops at the `then` keyword.
    IfCondition,
    /// A `then`/`elif`/`else` body: stops at `fi`/`done`/`esac` (value
    /// match) or `elif`/`else` (keyword match); `then` marks the
    /// construct-invalid abort the scanner reported as None.
    IfBody,
}

/// Whether `tokens[index]` is the closer the open section stops at. The
/// predicate is the slice scanner's own stop test (stack empty +
/// command_boundary_keyword_allowed + stop set), evaluated on the loop's
/// iteration points — the same tokens the scanner walked.
pub(super) fn section_stop_hit(tokens: &[Token], index: usize, state: &ParseState) -> bool {
    if !state.section_stack.is_empty() {
        return false;
    }
    if !super::command_boundary_keyword_allowed(tokens, index) {
        return false;
    }
    let token = &tokens[index];
    match state.section_stop {
        SectionStop::None => false,
        // A `then' only closes the condition when the condition list is
        // complete: while a `&&'/`||'/`|' still awaits its right-hand
        // command, `then' sits at a command position and is the token
        // yyerror names (parse.y:6727) — the token loop's reserved-word
        // arm reports it there. Treating it as the closer let the
        // fold's dangling-list EOF node win the report instead
        // (rubash#2741 face: `if a && then ...').
        SectionStop::IfCondition => {
            is_keyword(tokens, index, "then") && !section_list_dangles(state)
        }
        SectionStop::IfBody => {
            matches!(token.value.as_str(), "fi" | "done" | "esac")
                || is_keyword(tokens, index, "elif")
                || is_keyword(tokens, index, "else")
                || is_keyword(tokens, index, "then")
        }
    }
}

/// Whether the section's command list is mid-connector: the last
/// completed command (or the in-progress one) carries a `&&'/`||'/`|'
/// linkage whose right-hand command has not arrived.
fn section_list_dangles(state: &ParseState) -> bool {
    state.current_cmd.and_or.is_some()
        || state.current_cmd.pipe.is_some()
        || state
            .ast
            .commands
            .last()
            .is_some_and(|command| command.and_or.is_some() || command.pipe.is_some())
}

/// How an inline section ended.
pub(in crate::parser) enum SectionOutcome {
    /// Stopped at the closer token; `index` IS the closer (not consumed).
    Ended {
        body: Vec<CommandNode>,
        index: usize,
    },
    /// Input ran out before any closer (the scanner's None-by-EOF).
    Eof,
    /// The loop broke on a parse error before the closer; the body's last
    /// command carries the error node (the scanner still knew the real
    /// boundary — callers recover it with the cold scanner when needed).
    Errored { body: Vec<CommandNode> },
    /// `then` arrived where a body was expected (parse_if_section's
    /// return-None abort).
    AbortedThen,
}

/// Parse one compound-body section inline in the caller's parse state
/// (GNU parse.y: the body of `if COND; then BODY; fi` is a compound_list
/// consumed by the SAME yyparse run — parse.y:1037-1054 — not a re-scan
/// plus a re-parse of a sliced copy). Swaps in a fresh command list (and
/// the per-body balancer state the old fresh ParseState started with:
/// pending_comsub 0, in_subshell false, stray-close leniency), runs the
/// shared command loop until the closer predicate fires, restores the
/// caller's state, and applies the same fold/extglob tail the slice
/// parse ran over its body slice.
pub(in crate::parser) fn run_inline_section(
    tokens: &[Token],
    state: &mut ParseState,
    start: usize,
    stop: SectionStop,
) -> SectionOutcome {
    let saved_commands = std::mem::take(&mut state.ast.commands);
    let saved_current = std::mem::take(&mut state.current_cmd);
    let saved_pending_comsub = state.pending_comsub;
    let saved_in_subshell = state.in_subshell;
    let saved_stray = state.stray_close_is_error;
    let saved_stop = state.section_stop;
    let saved_stack = std::mem::take(&mut state.section_stack);
    let saved_start = state.section_token_start;

    state.pending_comsub = 0;
    state.in_subshell = false;
    state.section_stop = stop;

    // rubash#2682: park the caller's completed/in-progress commands as
    // heredoc frames for the section's duration. Heredoc bodies are
    // gathered at a logical line's end, so a body token inside this
    // section can pair with a `<<` read BEFORE the section on the same
    // line (a command sharing the compound's header line) — those
    // owners live in the swapped-out caller state and would otherwise
    // be invisible to the section's HereDocBody actions. The frames are
    // popped back into place at restore below, fills included.
    state.heredoc_caller_frames.push(saved_commands);
    state.heredoc_caller_frames.push(vec![saved_current]);

    let i = run_command_loop(tokens, state, start);

    // Classify with the SECTION state still armed (the restored caller
    // state below must not influence the closer predicate).
    let at_eof = i >= tokens.len();
    let aborted_then = !at_eof
        && stop == SectionStop::IfBody
        && state.section_stack.is_empty()
        && super::command_boundary_keyword_allowed(tokens, i)
        && is_keyword(tokens, i, "then");
    let ended = !at_eof
        && !aborted_then
        && state.section_stack.is_empty()
        && super::command_boundary_keyword_allowed(tokens, i)
        && match stop {
            SectionStop::None => false,
            SectionStop::IfCondition => is_keyword(tokens, i, "then"),
            SectionStop::IfBody => {
                matches!(tokens[i].value.as_str(), "fi" | "done" | "esac")
                    || is_keyword(tokens, i, "elif")
                    || is_keyword(tokens, i, "else")
            }
        };

    let mut body = std::mem::take(&mut state.ast.commands);
    if !command_is_empty(&state.current_cmd) {
        body.push(std::mem::take(&mut state.current_cmd));
    }
    // The stopped-at closer token (when present) is exactly the slice
    // boundary the scanner produced, so this sub-slice equals the old
    // body slice for both the fold gates and the extglob marker.
    let body_tokens = &tokens[start..i.min(tokens.len())];
    body = fold_command_list(body);
    let mut body_ast = Ast { commands: body };
    mark_parse_time_extglob_errors(&mut body_ast, body_tokens);
    let body = body_ast.commands;

    // Unpark the caller's commands (with any heredoc fills the section
    // claimed into them) and restore the caller's state.
    let mut parked_current = state.heredoc_caller_frames.pop().unwrap_or_default();
    state.current_cmd = parked_current.pop().unwrap_or_default();
    state.ast.commands = state.heredoc_caller_frames.pop().unwrap_or_default();
    state.pending_comsub = saved_pending_comsub;
    state.in_subshell = saved_in_subshell;
    state.stray_close_is_error = saved_stray;
    state.section_stop = saved_stop;
    state.section_stack = saved_stack;
    state.section_token_start = saved_start;

    if at_eof {
        return SectionOutcome::Eof;
    }
    if aborted_then {
        return SectionOutcome::AbortedThen;
    }
    if ended {
        return SectionOutcome::Ended { body, index: i };
    }
    SectionOutcome::Errored { body }
}

pub(in crate::parser) fn compound_body_parse_error(cmd: &CommandNode) -> Option<&CommandNode> {
    if cmd.has_assignment("__RUBASH_PARSE_ERROR__")
        || cmd.has_assignment("__RUBASH_PARSE_ERROR_NEAR__")
    {
        return Some(cmd);
    }
    if let Some(group) = &cmd.brace_group {
        for body in &group.body {
            if let Some(error) = compound_body_parse_error(body) {
                return Some(error);
            }
        }
    }
    if let Some(function) = &cmd.function_command {
        for body in &function.body {
            if let Some(error) = compound_body_parse_error(body) {
                return Some(error);
            }
        }
    }
    if let Some(case_cmd) = &cmd.case_command {
        for clause in &case_cmd.clauses {
            for body in &clause.body {
                if let Some(error) = compound_body_parse_error(body) {
                    return Some(error);
                }
            }
        }
    }
    if let Some(if_cmd) = &cmd.if_command {
        for body in &if_cmd.condition {
            if let Some(error) = compound_body_parse_error(body) {
                return Some(error);
            }
        }
        for body in &if_cmd.then_body {
            if let Some(error) = compound_body_parse_error(body) {
                return Some(error);
            }
        }
        for branch in &if_cmd.elif_branches {
            for body in &branch.condition {
                if let Some(error) = compound_body_parse_error(body) {
                    return Some(error);
                }
            }
            for body in &branch.body {
                if let Some(error) = compound_body_parse_error(body) {
                    return Some(error);
                }
            }
        }
        if let Some(else_body) = &if_cmd.else_body {
            for body in else_body {
                if let Some(error) = compound_body_parse_error(body) {
                    return Some(error);
                }
            }
        }
    }
    None
}

/// Extglob is enabled while Bash parses a command unit, not after the unit
/// has already been read.  Therefore `shopt -s extglob; echo @(x)` is a
/// syntax error even though a later input line can use the pattern.
pub(super) fn mark_parse_time_extglob_errors(ast: &mut Ast, tokens: &[Token]) {
    let mut saw_shopt = false;
    let mut saw_enable = false;
    let mut extglob_enabled_in_unit = false;
    // rubash#3205: the shopt that arms this marker must itself have
    // been read under the OFF gate. Every token carries the gate of
    // the pass that lexed it (`Token::extglob_gate`); if the gate
    // was already on when this unit started — an earlier unit's
    // shopt executed, or the invocation state — the pattern words
    // later in the unit were read legitimately under that state,
    // and a same-line `shopt -s` merely re-asserts it: GNU decides
    // pattern validity at read time from the unit-start state
    // (parse.y:5466), so there is no error to mark.
    let mut shopt_read_with_gate_off = false;

    for token in tokens {
        if token.kind == TokenKind::Semicolon && !token.line_break {
            if saw_shopt && saw_enable && shopt_read_with_gate_off {
                extglob_enabled_in_unit = true;
            }
            saw_shopt = false;
            saw_enable = false;
            shopt_read_with_gate_off = false;
            continue;
        }
        if token.value == "shopt" {
            saw_shopt = true;
            shopt_read_with_gate_off = !token.extglob_gate;
            continue;
        }
        if saw_shopt && token.value == "-s" {
            saw_enable = true;
            continue;
        }
        if saw_enable && token.value == "extglob" {
            continue;
        }
        if extglob_enabled_in_unit && is_unquoted_extglob_word(token) {
            for command in &mut ast.commands {
                if command.words.iter().any(|word| word == &token.value) {
                    command.insert_assignment(
                        "__RUBASH_PARSE_ERROR__".to_string(),
                        "unexpected token `('".to_string(),
                    );
                    break;
                }
            }
        }
        if token.kind != TokenKind::Semicolon {
            saw_shopt = false;
            saw_enable = false;
            shopt_read_with_gate_off = false;
        }
    }
}

fn is_unquoted_extglob_word(token: &Token) -> bool {
    if token.raw != token.value {
        return false;
    }
    // Only an extglob operator at the TOP level of the word gates the
    // parse: a `+(`/`@(`/... group inside a `${...}` expansion is
    // pattern text whose extglob validity GNU decides at expansion
    // time, never at read time — `shopt -s extglob; echo ${v%%+(b)*}`
    // on one line is legal in GNU even though the same-line `echo @(x)`
    // and case-pattern forms are read-time errors (rubash#1281). Scan
    // with ${ } nesting depth (backslash escapes the next byte); `$(`
    // does not open the brace depth, so a plain word inside a command
    // substitution still counts, as GNU's own parse of the body would.
    let bytes = token.value.as_bytes();
    let mut depth = 0usize;
    let mut index = 0usize;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index += 2,
            b'$' if bytes.get(index + 1) == Some(&b'{') => {
                depth += 1;
                index += 2;
            }
            b'}' if depth > 0 => {
                depth -= 1;
                index += 1;
            }
            b'@' | b'!' | b'+' | b'?' | b'*' if depth == 0 => {
                if bytes.get(index + 1) == Some(&b'(') {
                    return true;
                }
                index += 1;
            }
            _ => index += 1,
        }
    }
    false
}
