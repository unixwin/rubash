use super::*;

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

pub(in crate::executor::command_text::render) fn case_command_source_text(
    case_command: &CaseCommand,
) -> String {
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

pub(in crate::executor::command_text::render) fn coproc_command_source_text(
    coproc_command: &crate::parser::CoprocCommand,
) -> String {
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

pub(in crate::executor::command_text::render) fn function_command_source_text(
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
