use super::super::*;
use crate::executor::markers::PREEXPANDED_STDIN_BODY;
use crate::lexer::Token;

pub(in super::super) fn assign_heredoc_body(
    current_cmd: &mut CommandNode,
    ast: &mut Ast,
    caller_frames: &mut [Vec<CommandNode>],
    frames: &mut [Vec<CommandNode>],
    body: String,
    gather_line: usize,
    end_line: Option<usize>,
) {
    for command in ast.commands.iter_mut() {
        if fill_pending_heredoc_body_recursive(command, &body, gather_line, end_line) {
            return;
        }
    }
    // rubash#2682: heredoc bodies pair with the earliest still-pending
    // `<<` in stream order (GNU gathers them in read order at the
    // newline, parse.y:3648-3654). Two pools can hold owners that are
    // invisible in the active state: caller state parked by
    // run_inline_section (commands read before the running section's
    // compound — earliest) and command lists held by enclosing
    // compound frames (an if/elif condition while its body section is
    // parsed inline). Both precede the in-progress command.
    for frame in caller_frames.iter_mut() {
        if fill_pending_heredoc_body_in_commands(frame, &body, gather_line, end_line) {
            return;
        }
    }
    for frame in frames.iter_mut() {
        if fill_pending_heredoc_body_in_commands(frame, &body, gather_line, end_line) {
            return;
        }
    }
    if fill_pending_heredoc_body_recursive(current_cmd, &body, gather_line, end_line) {
        return;
    }
    current_cmd.heredoc = Some(encode_stdin_body_enq(&body));
}

/// Number of heredoc redirect entries in `commands` still waiting for a
/// body (`body.is_none()`), counted over the same subtree traversal
/// `fill_pending_heredoc_body_recursive` claims through.
pub(in super::super) fn count_pending_heredoc_slots(commands: &[CommandNode]) -> usize {
    commands
        .iter()
        .map(count_pending_heredoc_slots_recursive)
        .sum()
}

fn count_pending_heredoc_slots_recursive(cmd: &CommandNode) -> usize {
    let mut count = cmd
        .heredoc_redirects
        .iter()
        .filter(|redirect| redirect.body.is_none())
        .count();
    if let Some(pipeline) = &cmd.pipeline_command {
        count += count_pending_heredoc_slots(&pipeline.stages);
    }
    if let Some(list) = &cmd.and_or_list {
        count += count_pending_heredoc_slots(&list.commands);
    }
    if let Some(time) = &cmd.time_command {
        count += count_pending_heredoc_slots_recursive(&time.command);
    }
    if let Some(background) = &cmd.background_command {
        count += count_pending_heredoc_slots_recursive(&background.command);
    }
    if let Some(inverted) = &cmd.inverted_command {
        count += count_pending_heredoc_slots_recursive(&inverted.command);
    }
    if let Some(for_command) = &cmd.for_command {
        count += count_pending_heredoc_slots(&for_command.body);
    }
    if let Some(if_command) = &cmd.if_command {
        count += count_pending_heredoc_slots(&if_command.condition);
        count += count_pending_heredoc_slots(&if_command.then_body);
        for branch in &if_command.elif_branches {
            count += count_pending_heredoc_slots(&branch.condition);
            count += count_pending_heredoc_slots(&branch.body);
        }
        if let Some(else_body) = &if_command.else_body {
            count += count_pending_heredoc_slots(else_body);
        }
    }
    if let Some(loop_command) = &cmd.loop_command {
        count += count_pending_heredoc_slots(&loop_command.condition);
        count += count_pending_heredoc_slots(&loop_command.body);
    }
    if let Some(subshell) = &cmd.subshell_command {
        count += count_pending_heredoc_slots(&subshell.body);
    }
    if let Some(case_command) = &cmd.case_command {
        for clause in &case_command.clauses {
            count += count_pending_heredoc_slots(&clause.body);
        }
    }
    if let Some(select_command) = &cmd.select_command {
        count += count_pending_heredoc_slots(&select_command.body);
    }
    if let Some(function) = &cmd.function_command {
        count += count_pending_heredoc_slots(&function.body);
    }
    if let Some(brace_group) = &cmd.brace_group {
        count += count_pending_heredoc_slots(&brace_group.body);
    }
    if let Some(coproc) = &cmd.coproc_command {
        if let Some(body) = &coproc.body {
            count += count_pending_heredoc_slots(body);
        }
    }
    count
}

fn fill_pending_heredoc_body_recursive(
    cmd: &mut CommandNode,
    body: &str,
    gather_line: usize,
    end_line: Option<usize>,
) -> bool {
    // rubash#2305: pending slots are filled in TOKEN-STREAM OPERATOR
    // ORDER, not node-before-children order. GNU gathers bodies in the
    // order the `<<` operators were read (parse.y gather_here_documents)
    // and each body belongs to its own REDIRECT node from creation
    // (make_cmd.c make_here_document; redir.c:423 here_document_to_fd
    // materializes the node's own redirectee). A compound's own
    // redirects are written after its closing delimiter, so every
    // member's `<<` precedes the compound's own `<<` in the stream:
    // nested commands must claim pending bodies BEFORE this node's own
    // heredoc_redirects, or the outer entry steals the first body and
    // the members' bodies shift by one (the nested-group crossing).
    if let Some(pipeline) = &mut cmd.pipeline_command {
        if fill_pending_heredoc_body_in_commands(&mut pipeline.stages, body, gather_line, end_line)
        {
            return true;
        }
    }
    if let Some(list) = &mut cmd.and_or_list {
        if fill_pending_heredoc_body_in_commands(&mut list.commands, body, gather_line, end_line) {
            return true;
        }
    }
    if let Some(time) = &mut cmd.time_command {
        if fill_pending_heredoc_body_recursive(&mut time.command, body, gather_line, end_line) {
            return true;
        }
    }
    if let Some(background) = &mut cmd.background_command {
        if fill_pending_heredoc_body_recursive(&mut background.command, body, gather_line, end_line)
        {
            return true;
        }
    }
    if let Some(inverted) = &mut cmd.inverted_command {
        if fill_pending_heredoc_body_recursive(&mut inverted.command, body, gather_line, end_line) {
            return true;
        }
    }
    if let Some(for_command) = &mut cmd.for_command {
        if fill_pending_heredoc_body_in_commands(&mut for_command.body, body, gather_line, end_line)
        {
            return true;
        }
    }
    if let Some(if_command) = &mut cmd.if_command {
        if fill_pending_heredoc_body_in_commands(
            &mut if_command.condition,
            body,
            gather_line,
            end_line,
        ) || fill_pending_heredoc_body_in_commands(
            &mut if_command.then_body,
            body,
            gather_line,
            end_line,
        ) || if_command.elif_branches.iter_mut().any(|branch| {
            fill_pending_heredoc_body_in_commands(
                &mut branch.condition,
                body,
                gather_line,
                end_line,
            ) || fill_pending_heredoc_body_in_commands(
                &mut branch.body,
                body,
                gather_line,
                end_line,
            )
        }) || if_command.else_body.as_mut().is_some_and(|commands| {
            fill_pending_heredoc_body_in_commands(commands, body, gather_line, end_line)
        }) {
            return true;
        }
    }
    if let Some(loop_command) = &mut cmd.loop_command {
        if fill_pending_heredoc_body_in_commands(
            &mut loop_command.condition,
            body,
            gather_line,
            end_line,
        ) || fill_pending_heredoc_body_in_commands(
            &mut loop_command.body,
            body,
            gather_line,
            end_line,
        ) {
            return true;
        }
    }
    if let Some(subshell) = &mut cmd.subshell_command {
        if fill_pending_heredoc_body_in_commands(&mut subshell.body, body, gather_line, end_line) {
            return true;
        }
    }
    if let Some(case_command) = &mut cmd.case_command {
        if case_command.clauses.iter_mut().any(|clause| {
            fill_pending_heredoc_body_in_commands(&mut clause.body, body, gather_line, end_line)
        }) {
            return true;
        }
    }
    if let Some(select_command) = &mut cmd.select_command {
        if fill_pending_heredoc_body_in_commands(
            &mut select_command.body,
            body,
            gather_line,
            end_line,
        ) {
            return true;
        }
    }
    if let Some(function) = &mut cmd.function_command {
        if fill_pending_heredoc_body_in_commands(&mut function.body, body, gather_line, end_line) {
            return true;
        }
    }
    if let Some(brace_group) = &mut cmd.brace_group {
        if fill_pending_heredoc_body_in_commands(&mut brace_group.body, body, gather_line, end_line)
        {
            return true;
        }
    }
    if let Some(coproc) = &mut cmd.coproc_command {
        if coproc.body.as_mut().is_some_and(|commands| {
            fill_pending_heredoc_body_in_commands(commands, body, gather_line, end_line)
        }) {
            return true;
        }
    }

    // This node's own entries claim a body only after every nested
    // command has had its turn (see the operator-order note above).
    fill_pending_heredoc_body(cmd, body, gather_line, end_line)
}

pub(in super::super) fn fill_pending_heredoc_body_in_commands(
    commands: &mut [CommandNode],
    body: &str,
    gather_line: usize,
    end_line: Option<usize>,
) -> bool {
    commands
        .iter_mut()
        .any(|command| fill_pending_heredoc_body_recursive(command, body, gather_line, end_line))
}

/// A literal ENQ (0x05) byte in collected stdin-body text is
/// indistinguishable from the executor's PREEXPANDED_STDIN_BODY sentinel
/// (execution_misc.rs): a heredoc body starting with a raw 0x05 would look
/// already-expanded and skip expansion entirely. Encode literal ENQ chars
/// as raw-byte marker pairs; the marker decodes back to 0x05 at the byte
/// boundary (substitution_metadata::shell_text_to_raw_bytes). Same for a
/// here-string word, which expand_here_string_mut probes with the same
/// sentinel check.
pub(super) fn encode_stdin_body_enq(text: &str) -> String {
    if !text.contains(PREEXPANDED_STDIN_BODY) {
        return text.to_string();
    }
    let mut output = String::with_capacity(text.len());
    for ch in text.chars() {
        if ch == PREEXPANDED_STDIN_BODY {
            if let (Some(escape), Some(marker)) = (
                char::from_u32(crate::executor::substitution_metadata::RAW_BYTE_MARKER_ESCAPE),
                char::from_u32(
                    crate::executor::substitution_metadata::RAW_BYTE_MARKER_FIRST + 0x05,
                ),
            ) {
                output.push(escape);
                output.push(marker);
            } else {
                output.push(ch);
            }
        } else {
            output.push(ch);
        }
    }
    output
}

pub(in super::super) fn fill_pending_heredoc_body(
    cmd: &mut CommandNode,
    body: &str,
    gather_line: usize,
    end_line: Option<usize>,
) -> bool {
    let Some(redirect) = cmd
        .heredoc_redirects
        .iter_mut()
        .find(|redirect| redirect.body.is_none())
    else {
        return false;
    };

    let body = encode_stdin_body_enq(body);
    redirect.body = Some(body.clone());
    redirect.gather_line = Some(gather_line);
    if redirect.fd.is_none() {
        // GNU redir.c REDIR_VARASSIGN (redir_varassign): a `{var}<<`
        // body binds the freshly allocated descriptor, never fd 0, so
        // it must not take the fd-0 stdin mirror (`cmd.heredoc`) — or
        // every stdin consumer would feed it to the command as if it
        // were a plain `<<` body (rubash#3894). The delimiter/gather/
        // end-line fields below still record it: the EOF warning is
        // about the gather, not fd 0, and GNU warns for `{var}<<` too.
        // (Precedent: `{var}<<<` already skips the `here_string`
        // mirror in assign_here_string_redirect_raw.)
        if redirect.fd_var.is_none() {
            cmd.heredoc = Some(body);
        }
        // GNU stores the dequoted delimiter (`here_doc_eof = redir_word`),
        // so no carrier bytes may reach the warning text either. The raw
        // word (kept on the delimiter metadata) is the string_quote_removal
        // input — the transport value cannot distinguish a #2919 path
        // escape from an escaped backslash.
        cmd.heredoc_delimiter = Some(crate::lexer::dequote_heredoc_delimiter(
            &redirect.delimiter_metadata.raw,
        ));
        cmd.heredoc_gather_line = Some(gather_line);
        // Physical end of the gather (closing-delimiter line, or the last
        // body line at EOF): the warning prefix line. Stored newlines can
        // undercount it when `\<newline>` joins folded several physical
        // lines into one logical body line (rubash#1028).
        cmd.heredoc_end_line = end_line;
    }
    true
}

pub(in super::super) fn heredoc_redirect(
    operator: &str,
    delimiter: &Token,
    fd: Option<u32>,
    fd_var: Option<String>,
) -> HereDocRedirect {
    HereDocRedirect {
        fd,
        fd_var,
        operator: operator.to_string(),
        operator_metadata: Box::new(build_word_metadata(0, operator, operator)),
        delimiter: delimiter.value.clone(),
        delimiter_metadata: Box::new(build_word_metadata(0, &delimiter.value, &delimiter.raw)),
        strip_tabs: operator.ends_with("<<-"),
        quoted_delimiter: delimiter
            .raw
            .chars()
            .any(|ch| matches!(ch, '\'' | '"' | '\\')),
        here_string: false,
        body: None,
        body_carrier: None,
        target_start_position: None,
        gather_line: None,
    }
}
