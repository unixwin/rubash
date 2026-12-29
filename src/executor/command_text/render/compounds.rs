mod case_coproc_fn;

use super::*;
pub(in crate::executor) use case_coproc_fn::{
    append_source_redirects, case_command_head_source_text,
};
pub(super) use case_coproc_fn::{
    case_command_source_text, coproc_command_source_text, function_command_source_text,
};

pub(super) fn for_command_source_text(for_command: &ForCommand) -> String {
    let body = command_body_source_text(
        for_command.body_kind,
        for_command.body_open_delimiter.as_deref(),
        for_command.body_close_delimiter.as_deref(),
        &for_command.body,
    );
    if let Some(arithmetic) = &for_command.arithmetic {
        return format!(
            "for (( {}; {}; {} )); {}",
            arithmetic.init, arithmetic.test, arithmetic.update, body
        );
    }

    if for_command.default_positional {
        // GNU print_cmd.c:602 print_for_command_head reprints the implicit
        // `for i; do` form's map_list as the literal `"$@"` word.
        format!("for {} in \"$@\"; {}", for_command.variable, body)
    } else {
        // print_cmd.c:602 print_for_command_head prints the map_list
        // through command_print_word_list (print_cmd.c:586) — stored
        // word text, quotes intact. Joining the cooked words split a
        // quoted `"a b"` entry into two iterations on re-parse
        // (rubash#2987, same cooked-join family as the conditional
        // arm); render each word through command_word_source_text.
        let rendered = for_command
            .words
            .iter()
            .enumerate()
            .map(|(index, word)| command_word_source_text(index, word, &for_command.word_metadata))
            .collect::<Vec<_>>();
        format!(
            "for {} in {}; {}",
            for_command.variable,
            rendered.join(" "),
            body
        )
    }
}

pub(super) fn pipeline_command_source_text(pipeline_command: &PipelineCommand) -> String {
    // rubash#2388: stage heredoc bodies defer past the whole pipeline
    // line (print_cmd.c flushes them after the connection).
    let _hold = HeredocRenderHold::new();
    pipeline_command
        .stages
        .iter()
        .map(bash_command_source_text)
        .collect::<Vec<_>>()
        .join(" | ")
}

/// The per-stage printed commands GNU records on a job's `j->pipe`
/// PROCESS list (jobs.c:643 REVERSE_LIST — first stage first), which is
/// what builtins/common.c:632 get_job_by_name matches `%name`/`%?name`
/// against. A `a | b` job contributes `["a", "b"]`; `!`/`time` are
/// pipeline flags, not stage text, so they unwrap before the stage
/// split. Anything else contributes its whole printed command.
pub(in crate::executor) fn bash_job_stage_commands(cmd: &CommandNode) -> Vec<String> {
    let mut inner = cmd;
    loop {
        if let Some(inverted_command) = &inner.inverted_command {
            inner = &inverted_command.command;
        } else if let Some(time_command) = &inner.time_command {
            inner = &time_command.command;
        } else {
            break;
        }
    }
    if let Some(pipeline_command) = &inner.pipeline_command {
        return pipeline_command
            .stages
            .iter()
            .map(bash_command_source_text)
            .collect();
    }
    vec![bash_command_source_text(cmd)]
}

pub(super) fn and_or_list_source_text(and_or_list: &AndOrListCommand) -> String {
    // rubash#2388: element heredoc bodies defer past the connectors,
    // to the end of the list line (print_cmd.c print_deferred_heredocs).
    let _hold = HeredocRenderHold::new();
    let mut text = String::new();
    for (index, command) in and_or_list.commands.iter().enumerate() {
        if index > 0 {
            let connector = and_or_list
                .connectors
                .get(index - 1)
                .copied()
                .unwrap_or(true);
            text.push_str(if connector { " && " } else { " || " });
        }
        text.push_str(&bash_command_source_text(command));
    }
    text
}

pub(super) fn time_command_source_text(time_command: &TimeCommand) -> String {
    let mut parts = vec!["time".to_string()];
    if time_command.posix_format {
        parts.push("-p".to_string());
    }
    if time_command.inverted {
        parts.push("!".to_string());
    }
    parts.push(bash_command_source_text(&time_command.command));
    parts.join(" ")
}

pub(super) fn background_command_source_text(background_command: &BackgroundCommand) -> String {
    // rubash#2388: the ` &' terminator belongs on the header line; the
    // inner command's heredoc bodies flush after it.
    let _hold = HeredocRenderHold::new();
    format!(
        "{} &",
        bash_command_source_text(&background_command.command)
    )
}

pub(super) fn inverted_command_source_text(inverted_command: &InvertedCommand) -> String {
    format!("! {}", bash_command_source_text(&inverted_command.command))
}

pub(super) fn arithmetic_command_source_text(arithmetic_command: &ArithmeticCommand) -> String {
    // GNU print_cmd.c:871 print_arith_command: `((` + the word as written
    // + `))`.
    let expression = match arithmetic_command.raw_expression.as_ref() {
        Some(raw) if !raw.trim().is_empty() => raw.as_str(),
        _ => arithmetic_command.expression.trim(),
    };
    format!("(({expression}))")
}

pub(super) fn if_command_source_text(if_command: &IfCommand) -> String {
    // print_cmd.c print_if_command: each body ends with
    // `semicolon(); newline("elif"/"else"/"fi")' — the print_cmd.c:1519-1529
    // semicolon() suppression applies after a body ending in `... &'
    // (rubash#294 family).
    let mut text = format!(
        "if {}; then {}",
        bash_command_sequence_text(&if_command.condition),
        bash_command_sequence_text(&if_command.then_body)
    );
    for branch in &if_command.elif_branches {
        push_command_separator(&mut text);
        text.push_str(&format!(
            "elif {}; then {}",
            bash_command_sequence_text(&branch.condition),
            bash_command_sequence_text(&branch.body)
        ));
    }
    if let Some(body) = &if_command.else_body {
        push_command_separator(&mut text);
        text.push_str("else ");
        text.push_str(&bash_command_sequence_text(body));
    }
    push_command_separator(&mut text);
    text.push_str("fi");
    text
}

pub(super) fn loop_command_source_text(loop_command: &LoopCommand) -> String {
    // print_cmd.c:800-832 print_until_or_while: the body is printed, then
    // `semicolon(); newline("done")' — semicolon() (print_cmd.c:1519-1529)
    // suppresses the `;' after a body whose last command printed as
    // `... &' (only newline_list may follow `&': parse.y:1275/1290), so a
    // body ending in `&' joins its `done' with a newline, never `&; done'
    // (rubash#294 family: an alias-spliced `while ...; do break &; done'
    // inside a respawned background function corrupted every respawn).
    let mut text = format!(
        "{} {}; {} ",
        if loop_command.until { "until" } else { "while" },
        bash_command_sequence_text(&loop_command.condition),
        loop_command.body_open_delimiter
    );
    text.push_str(&bash_command_sequence_text(&loop_command.body));
    push_command_separator(&mut text);
    text.push_str(&loop_command.body_close_delimiter);
    text
}

pub(super) fn conditional_command_source_text(conditional_command: &ConditionalCommand) -> String {
    // GNU print_cmd.c:881 print_cond_node prints each conditional word
    // from its stored text (`cond->op->word`), quotes intact — the
    // parser's word text still carries the quoting, exactly like
    // command_print_word_list (print_cmd.c:586) for the for/select
    // heads. Joining the COOKED args instead dropped that quoting:
    // `[[ "$1" != '|' ]]` re-serialized as `[[ $1 != | ]]` and
    // `[[ "$1" == "" ]]` as `[[ $1 == ]]`, both unparseable, and a
    // quoted glob RHS (`== "a*"`) silently became a pattern. A
    // respawned background child re-parses the whole prelude, so one
    // such conditional in ANY function killed the child before its
    // first command (rubash#2987: the bats per-test timeout watchdog
    // subshell never ran). Render each arg through the same raw
    // contract as simple-command words — the case arm of this
    // renderer already keeps it (rubash#1704).
    let rendered = conditional_command
        .args
        .iter()
        .enumerate()
        .map(|(index, arg)| command_word_source_text(index, arg, &conditional_command.arg_metadata))
        .collect::<Vec<_>>();
    format!(
        "[[ {}",
        crate::parser::ast_print::with_implicit_cond_n(&rendered).join(" ")
    )
}

pub(super) fn subshell_command_source_text(subshell_command: &SubshellCommand) -> String {
    let body = bash_command_sequence_text(&subshell_command.body);
    if render_ended_with_heredoc() {
        // rubash#2388: the closing paren goes on its own line after a
        // trailing heredoc body — a delimiter line admits nothing else.
        format!("( {body}\n)")
    } else {
        format!("( {body} )")
    }
}

/// rubash#720 form 2: the print_cmd text of a FLAT `f() ( list )` region —
/// the same shape subshell_command_source_text renders for a `( list )`
/// node, because GNU's make_command_string of the subshell is what
/// the_printed_command_except_trap carries at the :769 ERR wait
/// (execute_cmd.c:703-710) and the flat region has no node of its own.
pub(in crate::executor) fn flat_subshell_region_source_text(body: &[CommandNode]) -> String {
    format!("( {} )", bash_command_sequence_text(body))
}

pub(super) fn select_command_source_text(select_command: &SelectCommand) -> String {
    let body = command_body_source_text(
        select_command.body_kind,
        select_command.body_open_delimiter.as_deref(),
        select_command.body_close_delimiter.as_deref(),
        &select_command.body,
    );
    if select_command.default_positional {
        // GNU print_cmd.c:656 print_select_command_head reprints the
        // implicit `select x; do` form's map_list as the literal `"$@"`.
        format!("select {} in \"$@\"; {}", select_command.variable, body)
    } else {
        // Same raw word-list contract as the for head above
        // (print_cmd.c:656 via command_print_word_list :586);
        // cooked-join split quoted entries on re-parse (rubash#2987).
        let rendered = select_command
            .words
            .iter()
            .enumerate()
            .map(|(index, word)| {
                command_word_source_text(index, word, &select_command.word_metadata)
            })
            .collect::<Vec<_>>();
        format!(
            "select {} in {}; {}",
            select_command.variable,
            rendered.join(" "),
            body
        )
    }
}

/// print_cmd.c:1519-1529 semicolon(): GNU suppresses the `;' separator
/// when the printed command ends with `" &"` or a newline — after `&` the
/// list grammar admits only newline_list (parse.y:1275/1290; a `;' at list
/// start is the parse.y:1326 error arm). Serializers joining a trailing
/// `... &' command with the next text (or a compound closer — print_cmd.c
/// 626-631 emits `semicolon(); newline("done")') must join with a newline
/// instead (rubash#294 `&;' corruption family).
pub(in crate::executor) fn push_command_separator(source: &mut String) {
    // rubash#2388: a body ending with a heredoc delimiter line takes
    // the newline form too — the delimiter must stand alone on its
    // line before `fi' / `done' / `}' may follow.
    if source.ends_with('&') || render_ended_with_heredoc() {
        source.push('\n');
    } else if !source.ends_with('\n') {
        source.push_str("; ");
    }
}

fn command_body_source_text(
    body_kind: CommandBodyKind,
    open_delimiter: Option<&str>,
    close_delimiter: Option<&str>,
    body: &[CommandNode],
) -> String {
    let mut body = bash_command_sequence_text(body);
    // print_cmd.c:626-631/646-651: GNU prints the body then
    // `semicolon(); newline("done")' — the semicolon() suppression rule
    // (print_cmd.c:1519-1529) applies, so a body ending in `... &' joins
    // its closer with a newline, never `&; done' (rubash#294 family).
    match body_kind {
        CommandBodyKind::DoDone => {
            body = format!("{} ", open_delimiter.unwrap_or("do")) + &body;
            push_command_separator(&mut body);
            body.push_str(close_delimiter.unwrap_or("done"));
            body
        }
        CommandBodyKind::BraceGroup => {
            body = format!("{} ", open_delimiter.unwrap_or("{")) + &body;
            push_command_separator(&mut body);
            body.push_str(close_delimiter.unwrap_or("}"));
            body
        }
    }
}
