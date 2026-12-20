use super::*;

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
    format!("(( {} ))", arithmetic_command.expression)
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
    format!("[[ {}", rendered.join(" "))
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

/// GNU print_cmd.c:731-739 `print_case_command_head`: the `case` command's
/// printed form — `the_printed_command` / `the_printed_command_except_trap`,
/// which is what `$BASH_COMMAND` exposes — is the HEAD ONLY:
/// `case WORD in ` with WORD still carrying its source quote characters
/// (print_cmd.c:735-738 prints `case_command->word->word`; execute_cmd.c:3655
/// resets `command_string_index` and prints the head before expanding the
/// word, so a `${BASH_COMMAND}` inside the case word sees exactly this text —
/// probe: `case "${BASH_COMMAND}" in 'case "${BASH_COMMAND}" in '*)` matches
/// under GNU bash 5.3). The clause list belongs to the JOB's `command` field
/// (jobs.c make_job -> print_command), which rubash obtains separately via
/// [`case_command_source_text`] at background registration — not to the
/// per-execution printed command.
pub(in crate::executor) fn case_command_head_source_text(case_command: &CaseCommand) -> String {
    let raw_word = if case_command.word_metadata.raw.is_empty() {
        case_command.word.as_str()
    } else {
        case_command.word_metadata.raw.as_str()
    };
    format!("case {raw_word} in ")
}

pub(super) fn case_command_source_text(case_command: &CaseCommand) -> String {
    // GNU print_cmd.c:750 (print_case_command) prints the subject word
    // and every clause pattern from their raw token text — quotes
    // intact — with patterns joined by command_print_word_list's
    // " | " (print_cmd.c:782). Rendering the cooked forms instead
    // dropped the quoting: an empty-string pattern `''` rendered as
    // nothing (an unparseable ` )` clause head) and a quoted subject
    // lost its quotes, corrupting every respawned background child
    // whose prelude carried such a case (rubash#1704:
    // nvm_download_artifact). Same raw contract ComsubPrinter's case
    // arm already keeps.
    let word = if case_command.word_metadata.value == case_command.word
        && !case_command.word_metadata.raw.is_empty()
    {
        case_command.word_metadata.raw.clone()
    } else {
        case_command.word.clone()
    };
    let mut text = format!("case {} in", word);
    for clause in &case_command.clauses {
        text.push(' ');
        let patterns = clause
            .patterns
            .iter()
            .enumerate()
            .map(|(index, pattern)| {
                clause
                    .pattern_nodes
                    .get(index)
                    .map(|node| node.raw_text.trim().to_string())
                    .filter(|text| !text.is_empty())
                    .unwrap_or_else(|| pattern.clone())
            })
            .collect::<Vec<_>>()
            .join(" | ");
        // An `esac` pattern only parses behind an opening paren
        // (print_cmd.c:782-787).
        if clause.patterns.first().is_some_and(|p| p == "esac") {
            text.push('(');
        }
        text.push_str(&patterns);
        text.push_str(") ");
        text.push_str(&bash_command_sequence_text(&clause.body));
        // GNU print_cmd.c:787-793 (print_case_clauses): the deferred
        // heredoc bodies flush after the clause action
        // (PRINT_DEFERRED_HEREDOCS, print_cmd.c:787) and the clause
        // terminator is then printed via newline(";;") /
        // newline(";&") / newline(";;&") — it starts on its OWN line.
        // When the clause body ends with a heredoc body, the delimiter
        // line admits nothing after it, so the terminator takes a
        // newline instead of the usual space: gluing it onto the
        // delimiter line (`HD ;;`) leaves the delimiter unterminated
        // and the whole case unparseable in the respawned child
        // (rubash#2429).
        if render_ended_with_heredoc() {
            text.push('\n');
        } else {
            text.push(' ');
        }
        text.push_str(match clause.terminator {
            CaseTerminator::Break => ";;",
            CaseTerminator::FallThrough => ";&",
            CaseTerminator::TestNext => ";;&",
        });
    }
    text.push_str(" esac");
    // The case text ends with `esac`, never with a heredoc body:
    // leave the flag describing THIS text for the separator/closer
    // logic of the enclosing render (the same contract
    // bash_command_sequence_text keeps for its own text).
    RENDER_ENDED_WITH_HEREDOC.with(|flag| flag.set(false));
    text
}

pub(super) fn coproc_command_source_text(coproc_command: &crate::parser::CoprocCommand) -> String {
    let mut text = String::from("coproc");
    // GNU print_cmd.c `cm_coproc` (5.3.20) prints the name ONLY when
    // the body is not a simple command: `coproc sleep 5` for a
    // simple body (named or not — there is no `COPROC WORD
    // simple_command` production, so a simple body never carries a
    // real name), but `coproc COPROC { sleep 5; }` / `coproc C1
    // { sleep 5; }` for compound bodies. The old comment here
    // claimed GNU always prints the name; that matches bash 5.2's
    // print code, not 5.3.20's (rubash#1645).
    if coproc_command.body_kind != crate::parser::CoprocBodyKind::SimpleCommand {
        text.push(' ');
        text.push_str(coproc_command.name.as_deref().unwrap_or("COPROC"));
    }
    text.push(' ');
    if let Some(body) = &coproc_command.body {
        text.push_str("{ ");
        text.push_str(&bash_command_sequence_text(body));
        // print_cmd.c:357-363 (cm_coproc) delegates the body to
        // make_command_string_internal — a group body closes through
        // print_group_command's `semicolon()' (print_cmd.c:1520-1530
        // suppression after `... &' / a trailing newline), so the
        // closer never glues `; }' onto a trailing background command
        // (`coproc C { cmd &; }' is unparseable — rubash#2493 family).
        push_command_separator(&mut text);
        text.push('}');
    } else {
        text.push_str(&command_words_source_text(
            &coproc_command.words,
            &coproc_command.word_metadata,
        ));
    }
    text
}

pub(super) fn function_command_source_text(
    function_command: &crate::parser::FunctionCommand,
) -> String {
    let mut text = if function_command.keyword {
        format!("function {}", function_command.name)
    } else {
        function_command.name.clone()
    };
    if function_command.has_parentheses {
        text.push_str("()");
    }

    let body = bash_command_sequence_text(&function_command.body);
    match function_command.body_kind {
        FunctionBodyKind::BraceGroup => {
            // rubash#2388: after a trailing heredoc body the closer
            // takes a newline, never `; }' (delimiter line rule).
            // print_cmd.c:1323+ print_function_def closes with
            // `newline("}")' — and the semicolon() suppression
            // (print_cmd.c:1520-1530) applies before it in every
            // printer, so a body ending `... &' takes the newline
            // form too: `f() { cmd &; }' is unparseable and corrupted
            // respawned children whose prelude carried such a nested
            // definition (rubash#2493 family).
            let mut body_text = format!(
                "{} {} {}",
                text,
                function_command
                    .body_open_delimiter
                    .as_deref()
                    .unwrap_or("{"),
                body
            );
            push_command_separator(&mut body_text);
            body_text.push_str(
                function_command
                    .body_close_delimiter
                    .as_deref()
                    .unwrap_or("}"),
            );
            body_text
        }
        FunctionBodyKind::Subshell => {
            let separator = if render_ended_with_heredoc() {
                "\n"
            } else {
                " "
            };
            format!(
                "{} {} {}{}{}",
                text,
                function_command
                    .body_open_delimiter
                    .as_deref()
                    .unwrap_or("("),
                body,
                separator,
                function_command
                    .body_close_delimiter
                    .as_deref()
                    .unwrap_or(")")
            )
        }
        FunctionBodyKind::CommandSequence | FunctionBodyKind::CompoundCommand => {
            format!("{text} {body}")
        }
    }
}

/// A compound node's own redirections print after its body — the switch
/// tail in make_command_string_internal (print_cmd.c:374-378 calls
/// print_redirection_list :1070). Same own-redirects walk as
/// bash_command_text: every entry through the shared print_redirection
/// owner (print_cmd.c:1150) via own_redirect_parts — the mirror-field
/// pass this replaced reordered the list (`{ ...; } 2>&1 >f` serialized
/// `> f 2>&1`, rebinding fd 2 differently on re-parse), split `&>`,
/// lost `<>`, and dropped numbered/`{var}` entries it could not mirror
/// (rubash#3539).
pub(in crate::executor) fn append_source_redirects(text: &mut String, cmd: &CommandNode) {
    let (redirect_parts, heredoc_bodies) = own_redirect_parts(cmd);
    for part in redirect_parts {
        text.push(' ');
        text.push_str(&part);
    }
    // rubash#2388: a compound node's own heredocs (`( ... ) <<EOF',
    // `while ...; done <<EOF') — headers rode the parts above; bodies
    // attach after the whole compound text (deferred under a hold).
    attach_heredoc_bodies(text, heredoc_bodies);
}
