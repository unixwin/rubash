use super::layout_command_list;

/// Number of newlines embedded in a simple command's printed text:
/// print_cmd.c prints words, assignments and redirects on one canonical
/// line, so a quoted multi-line word advances the layout by its newlines.
/// Here-document bodies are accounted separately (they print as a block
/// after the connector, print_cmd.c:1035-1043).
fn simple_command_embedded_newlines(command: &crate::parser::CommandNode) -> usize {
    let mut count = 0usize;
    for word in &command.words {
        count += word.matches('\n').count();
    }
    for (index, (_, value)) in command.assignments.iter().enumerate() {
        let raw = command
            .assignment_raws
            .get(index)
            .filter(|raw| !raw.is_empty())
            .unwrap_or(value);
        count += raw.matches('\n').count();
    }
    count
}

fn assign(line_field: &mut Option<usize>, seed: usize, canonical: usize) {
    *line_field = Some(seed - 1 + canonical);
}

/// Layout one command node at canonical line `*line`, leaving `*line` at
/// the construct's closing line (where `done`/`fi`/`esac`/`}`/`)` or the
/// command's last word lands). `funcdef` is print_cmd.c's
/// inside_function_def state, active for the whole subtree of a function
/// definition's body (print_cmd.c:1362/1380).
pub(super) fn layout_command(
    command: &mut crate::parser::CommandNode,
    seed: usize,
    tokens: &[crate::lexer::Token],
    boundaries: &mut std::collections::HashSet<usize>,
    line: &mut usize,
    funcdef: bool,
) {
    let start = *line;
    let raw_start_line = command.line;
    let raw_span = command
        .line
        .zip(command.end_line)
        .map(|(s, e)| e.saturating_sub(s));
    assign(&mut command.line, seed, start);

    if let Some(for_command) = command.for_command.as_deref_mut() {
        // Head words may carry quoted newlines; `do` sits on head_end+1 and
        // the body starts on the line after `do` (print_cmd.c:618-631).
        // A brace-group for-body (`for v in x { body; }`) prints its braces
        // on that same body line, so the fixed offset covers both forms.
        let head_newlines = for_command
            .words
            .iter()
            .map(|word| word.matches('\n').count())
            .sum::<usize>();
        *line = start + head_newlines + 2;
        layout_command_list(
            &mut for_command.body,
            seed,
            tokens,
            boundaries,
            line,
            funcdef,
        );
        *line += 1; // `done` at body_end + 1
        assign(&mut command.end_line, seed, *line);
        return;
    }
    if let Some(select_command) = command.select_command.as_deref_mut() {
        let head_newlines = select_command
            .words
            .iter()
            .map(|word| word.matches('\n').count())
            .sum::<usize>();
        *line = start + head_newlines + 2;
        layout_command_list(
            &mut select_command.body,
            seed,
            tokens,
            boundaries,
            line,
            funcdef,
        );
        *line += 1; // `done`
        assign(&mut command.end_line, seed, *line);
        return;
    }
    if let Some(loop_command) = command.loop_command.as_mut() {
        // `while test; do` — `do` shares the condition's last line
        // (print_cmd.c:826 ` do\n`).
        layout_command_list(
            &mut loop_command.condition,
            seed,
            tokens,
            boundaries,
            line,
            funcdef,
        );
        *line += 1; // body at condition end + 1
        layout_command_list(
            &mut loop_command.body,
            seed,
            tokens,
            boundaries,
            line,
            funcdef,
        );
        *line += 1; // `done`
        assign(&mut command.end_line, seed, *line);
        return;
    }
    if let Some(if_command) = command.if_command.as_mut() {
        // `if test; then` — `then` shares the condition's last line
        // (print_cmd.c:850 ` then\n`).
        layout_command_list(
            &mut if_command.condition,
            seed,
            tokens,
            boundaries,
            line,
            funcdef,
        );
        *line += 1; // then-body at condition end + 1
        layout_command_list(
            &mut if_command.then_body,
            seed,
            tokens,
            boundaries,
            line,
            funcdef,
        );
        for elif in &mut if_command.elif_branches {
            // An `elif` prints as a nested `else` + `if cond; then`
            // (print_cmd.c:856-864 with the false case being an if node).
            *line += 2;
            layout_command_list(&mut elif.condition, seed, tokens, boundaries, line, funcdef);
            *line += 1;
            layout_command_list(&mut elif.body, seed, tokens, boundaries, line, funcdef);
        }
        if let Some(else_body) = &mut if_command.else_body {
            *line += 2; // `else` then body at else line + 1
            layout_command_list(else_body, seed, tokens, boundaries, line, funcdef);
        }
        // One `fi` per nesting level: innermost at body_end+1, one more
        // line per elif level above it (e1/e2/e6 probes).
        *line += 1 + if_command.elif_branches.len();
        assign(&mut command.end_line, seed, *line);
        return;
    }
    if let Some(case_command) = command.case_command.as_deref_mut() {
        let case_head_newlines = case_command.word.matches('\n').count();
        // First clause patterns share the `case w in ` line
        // (print_cmd.c:771 suppresses the newline when printing a comsub).
        let mut patterns_line = start + case_head_newlines;
        let mut terminator_line = patterns_line;
        for clause in &mut case_command.clauses {
            *line = patterns_line + 1; // `)\n` ends the patterns line
            layout_command_list(&mut clause.body, seed, tokens, boundaries, line, funcdef);
            *line += 1; // `;;` (or `;&`/`;;&`) at action end + 1
            terminator_line = *line;
            patterns_line = terminator_line + 1;
        }
        // `esac` at last terminator + 1 (or case line + 1 with no clauses).
        *line = if case_command.clauses.is_empty() {
            start + case_head_newlines + 1
        } else {
            terminator_line + 1
        };
        assign(&mut command.end_line, seed, *line);
        return;
    }
    if let Some(function_command) = command.function_command.as_deref_mut() {
        // `name ()` at L, `{` at L+1, body from L+2, `}` at body_end+1
        // (print_cmd.c:1347-1386). execute_cmd.c:5351 stamps the function
        // environment with the `{` line (tc->line == function_bstart).
        // Everything in the body prints with inside_function_def set
        // (print_cmd.c:1362), so its list separators always end with a
        // newline (print_cmd.c:309).
        let brace_line = start + 1;
        assign(&mut function_command.body_open_line, seed, brace_line);
        *line = brace_line + 1;
        layout_command_list(
            &mut function_command.body,
            seed,
            tokens,
            boundaries,
            line,
            true,
        );
        *line += 1; // closing `}`
        assign(&mut function_command.body_end_line, seed, *line);
        assign(&mut command.end_line, seed, *line);
        return;
    }
    if let Some(group) = command.brace_group.as_deref_mut() {
        // Outside a function definition `{ ` and the first body command
        // share the line (print_cmd.c:698-699 skip_this_indent), `; }`
        // stays on the body's last line. Inside one the braces take their
        // own lines (print_cmd.c:702-712: `cprintf ("\n")` before the body
        // and before the `}`).
        if funcdef {
            *line += 1; // `{` on its own line
            layout_command_list(&mut group.body, seed, tokens, boundaries, line, funcdef);
            *line += 1; // closing `}` on its own line
        } else {
            layout_command_list(&mut group.body, seed, tokens, boundaries, line, funcdef);
        }
        assign(&mut command.end_line, seed, *line);
        return;
    }
    if let Some(subshell) = command.subshell_command.as_deref_mut() {
        // `( ... )` keeps the body on the braces' line even inside a
        // function definition (print_cmd.c:348-355 has no funcdef branch);
        // only the body's own list separators funcdef-advance.
        layout_command_list(&mut subshell.body, seed, tokens, boundaries, line, funcdef);
        assign(&mut command.end_line, seed, *line);
        return;
    }
    if let Some(coproc) = command.coproc_command.as_deref_mut() {
        *line = start
            + coproc
                .words
                .iter()
                .map(|word| word.matches('\n').count())
                .sum::<usize>();
        if let Some(body) = &mut coproc.body {
            layout_command_list(body, seed, tokens, boundaries, line, funcdef);
        }
        assign(&mut command.end_line, seed, *line);
        return;
    }
    if let Some(pipeline) = command.pipeline_command.as_mut() {
        // Stages join with ` | ` on one line (print_cmd.c:257-273).
        for stage in &mut pipeline.stages {
            let stage_span = stage
                .line
                .zip(stage.end_line)
                .map(|(s, e)| e.saturating_sub(s));
            assign(&mut stage.line, seed, *line);
            *line += stage_span.unwrap_or_else(|| simple_command_embedded_newlines(stage));
        }
        assign(&mut command.end_line, seed, *line);
        return;
    }
    if let Some(and_or) = command.and_or_list.as_mut() {
        // ` && `/` || ` join members on one line (print_cmd.c:276-286).
        for member in &mut and_or.commands {
            layout_command(member, seed, tokens, boundaries, line, funcdef);
        }
        assign(&mut command.end_line, seed, *line);
        return;
    }
    if let Some(background) = command.background_command.as_mut() {
        layout_command(
            &mut background.command,
            seed,
            tokens,
            boundaries,
            line,
            funcdef,
        );
        assign(&mut command.end_line, seed, *line);
        return;
    }
    if let Some(inverted) = command.inverted_command.as_mut() {
        layout_command(
            &mut inverted.command,
            seed,
            tokens,
            boundaries,
            line,
            funcdef,
        );
        assign(&mut command.end_line, seed, *line);
        return;
    }
    if let Some(timed) = command.time_command.as_mut() {
        layout_command(&mut timed.command, seed, tokens, boundaries, line, funcdef);
        assign(&mut command.end_line, seed, *line);
        return;
    }
    // Plain simple command: words, assignments and redirects print on one
    // canonical line, advanced only by newlines embedded in the text. A
    // here-document defers its body past the connector (print_cmd.c:120
    // PRINT_DEFERRED_HEREDOCS): the canonical text is `cmd <<X`, then
    // print_heredoc_bodies' leading `\n` (print_cmd.c:1035-1043), then each
    // body's lines and its terminator on its own line — leaving `*line` ON
    // the last terminator line; the follower's bump (layout_command_list)
    // accounts the terminator's trailing newline.
    let embedded = raw_span.unwrap_or_else(|| {
        let text_newlines = simple_command_embedded_newlines(command);
        match raw_start_line {
            Some(rs) => {
                let token_span = tokens
                    .iter()
                    .filter(|t| t.position == rs)
                    .map(|t| t.end_position.saturating_sub(t.position))
                    .max()
                    .unwrap_or(0);
                text_newlines.min(token_span)
            }
            None => text_newlines,
        }
    });
    *line += embedded;
    let heredocs = command
        .heredoc_redirects
        .iter()
        .filter(|redirect| redirect.body.is_some())
        .count();
    if heredocs > 0 {
        *line += 1; // print_heredoc_bodies' leading `\n`
        let mut body_lines = 0usize;
        for redirect in &command.heredoc_redirects {
            if let Some(body) = &redirect.body {
                body_lines += body.matches('\n').count();
            }
        }
        // Every heredoc contributes its body lines plus its terminator
        // line; the leading `\n` already moved past the first body's start.
        *line += body_lines + heredocs - 1;
    }
    assign(&mut command.end_line, seed, *line);
}
