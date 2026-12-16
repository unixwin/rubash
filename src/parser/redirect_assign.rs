use super::*;
use crate::lexer::{Token, TokenKind};

pub(super) fn assign_redirect_out_target(
    tokens: &[Token],
    index: usize,
    command: &mut CommandNode,
) -> Option<usize> {
    // GNU parse.y `LESS_GREATER WORD` accepts a process-substitution WORD
    // as the `<>` operand — the pbb read_sleep idiom `read -rt 0.1 <>
    // <(:)` binds fd 0 read-write onto the empty pipe (rubash#325); the
    // main parse loop reaches this arm before its generic target lookup.
    if let Some((mut process_substitution, next_i)) =
        read_write_process_substitution_redirect_target(tokens, index)
    {
        let fd = redirect_operator_fd(&tokens[index].value)
            .or_else(|| take_adjacent_redirect_fd_prefix(command, tokens, index));
        let fd_var = redirect_fd_var_prefix(tokens, index);
        process_substitution.redirect_fd = fd;
        let target = process_substitution.target.clone();
        command.process_substitutions.push(process_substitution);
        let redirect =
            redirect_node_with_fd_var(&tokens[index].value, fd, fd_var, &target, false, false);
        command.redirects.push(redirect.clone());
        if redirect.fd_var.is_none() && redirect.fd.unwrap_or(0) == 0 {
            command.redirect_in = Some(Box::new(redirect));
        }
        // rubash#3053: a process-substitution target is a redirect
        // target like any other — GNU captures the stamp when the
        // redirection element reduces, after the whole `<(...)` /
        // `>(...)` span was read, so the correction token is the
        // closing `)` the collector stopped on (tokens[next_i]).
        correct_first_word_end_for_redirect_target(command, &tokens[next_i]);
        return Some(next_i);
    }

    if let Some((process_substitution, next_i)) =
        combined_process_substitution_redirect_target(tokens, index)
    {
        let target = process_substitution.target.clone();
        command.process_substitutions.push(process_substitution);
        assign_output_redirect(command, &tokens[index].value, &target, None, None);
        correct_first_word_end_for_redirect_target(command, &tokens[next_i]);
        return Some(next_i);
    }

    if let Some((mut process_substitution, next_i)) =
        output_process_substitution_redirect_target(tokens, index)
    {
        let fd = redirect_operator_fd(&tokens[index].value)
            .or_else(|| take_adjacent_redirect_fd_prefix(command, tokens, index));
        let fd_var = redirect_fd_var_prefix(tokens, index);
        process_substitution.redirect_fd = fd;
        let target = process_substitution.target.clone();
        command.process_substitutions.push(process_substitution);
        let redirect =
            redirect_node_with_fd_var(&tokens[index].value, fd, fd_var, &target, false, false);
        command.redirects.push(redirect.clone());
        // A `{var}` redirect allocates a fresh descriptor (GNU redir.c
        // redir_varassign) — never fd 1, so no redirect_out mirror.
        if redirect.fd_var.is_none() && redirect.fd.unwrap_or(1) == 1 {
            command.redirect_out = Some(Box::new(redirect));
        }
        correct_first_word_end_for_redirect_target(command, &tokens[next_i]);
        return Some(next_i);
    }

    if let Some((mut process_substitution, next_i)) =
        output_process_substitution_word_target(tokens, index)
    {
        // rubash#2802: pair the word with its metadata and assemble
        // its glued suffix, exactly like the input form's intake arm
        // (token_actions.rs) — a word pushed without metadata broke
        // the words/word_metadata index alignment and the respawn
        // serializer single-quoted the span as literal data.
        let (suffix, suffix_raw, joined_i) = collect_process_substitution_suffix(tokens, next_i);
        let word_index = command.words.len();
        process_substitution.word_index = Some(word_index);
        let value = format!("{}{}", process_substitution.target, suffix);
        let raw = format!("{}{}", process_substitution.target, suffix_raw);
        command.process_substitutions.push(process_substitution);
        command
            .word_metadata
            .push(build_word_metadata(word_index, &value, &raw));
        command.words.push(value);
        command.word_kinds.push(TokenKind::Word);
        return Some(joined_i);
    }

    let target = redirect_target_token(tokens, index)?;
    let fd = redirect_operator_fd(&tokens[index].value)
        .or_else(|| take_adjacent_redirect_fd_prefix(command, tokens, index));
    let fd_var = redirect_fd_var_prefix(tokens, index);
    if tokens[index].value.ends_with("<>") {
        let redirect = redirect_node_with_fd_var_raw(
            &tokens[index].value,
            fd,
            fd_var,
            &target.value,
            &target.raw,
            true,
            false,
        );
        command.redirects.push(redirect.clone());
        if redirect.fd_var.is_none() && redirect.fd.unwrap_or(0) == 0 {
            command.redirect_in = Some(Box::new(redirect));
        }
        correct_first_word_end_for_redirect_target(command, target);
        return Some(index + 1);
    }
    let (target_value, target_raw) = dup_close_target(command, &tokens[index].value, target);
    assign_output_redirect_raw(
        command,
        &tokens[index].value,
        &target_value,
        &target_raw,
        fd,
        fd_var,
    );
    correct_first_word_end_for_redirect_target(command, target);
    Some(index + 1)
}

pub(super) fn assign_append_target(
    tokens: &[Token],
    index: usize,
    command: &mut CommandNode,
) -> Option<usize> {
    if let Some((process_substitution, next_i)) =
        combined_process_substitution_redirect_target(tokens, index)
    {
        let target = process_substitution.target.clone();
        command.process_substitutions.push(process_substitution);
        assign_append_redirect(command, &tokens[index].value, &target, None, None);
        correct_first_word_end_for_redirect_target(command, &tokens[next_i]);
        return Some(next_i);
    }

    if let Some((mut process_substitution, next_i)) =
        append_process_substitution_redirect_target(tokens, index)
    {
        let fd = redirect_operator_fd(&tokens[index].value)
            .or_else(|| take_adjacent_redirect_fd_prefix(command, tokens, index));
        let fd_var = redirect_fd_var_prefix(tokens, index);
        process_substitution.redirect_fd = fd;
        let target = process_substitution.target.clone();
        command.process_substitutions.push(process_substitution);
        let redirect =
            redirect_node_with_fd_var(&tokens[index].value, fd, fd_var, &target, true, false);
        command.redirects.push(redirect.clone());
        if redirect.fd_var.is_none() && redirect.fd.unwrap_or(1) == 1 {
            command.append = Some(Box::new(redirect));
        }
        correct_first_word_end_for_redirect_target(command, &tokens[next_i]);
        return Some(next_i);
    }

    let target = redirect_target_token(tokens, index)?;
    let fd = redirect_operator_fd(&tokens[index].value)
        .or_else(|| take_adjacent_redirect_fd_prefix(command, tokens, index));
    assign_append_redirect_raw(
        command,
        &tokens[index].value,
        &target.value,
        &target.raw,
        fd,
        redirect_fd_var_prefix(tokens, index),
    );
    correct_first_word_end_for_redirect_target(command, target);
    Some(index + 1)
}

pub(super) fn assign_redirect_err_target(
    tokens: &[Token],
    index: usize,
    command: &mut CommandNode,
) -> Option<usize> {
    let target = redirect_target_token(tokens, index)?;
    let (dup_value, dup_raw) = dup_close_target(command, &tokens[index].value, target);
    let target_value = redirect_target(&tokens[index].value, &dup_value);
    let target_raw = redirect_target(&tokens[index].value, &dup_raw);
    command.redirects.push(redirect_node_with_raw(
        &tokens[index].value,
        Some(2),
        &target_value,
        &target_raw,
        false,
        tokens[index].value == "2>|",
    ));
    if target_value == "&1" {
        if let Some(redirect) = command
            .append
            .clone()
            .or_else(|| command.redirect_out.clone())
        {
            let mut err_mirror = redirect_node_with_raw(
                "2>>",
                Some(2),
                &redirect.target,
                &redirect.target_metadata.raw,
                true,
                false,
            );
            err_mirror.memo_source = Some((
                redirect.kind.clone(),
                redirect.operator.clone(),
                redirect.fd,
            ));
            command.redirect_err_append = Some(Box::new(err_mirror));
            return Some(index + 1);
        }
    }

    command.redirect_err = Some(Box::new(redirect_node_with_raw(
        &tokens[index].value,
        Some(2),
        &target_value,
        &target_raw,
        false,
        tokens[index].value == "2>|",
    )));
    correct_first_word_end_for_redirect_target(command, target);
    Some(index + 1)
}

pub(super) fn assign_redirect_err_append_target(
    tokens: &[Token],
    index: usize,
    command: &mut CommandNode,
) -> Option<usize> {
    let target = redirect_target_token(tokens, index)?;
    let redirect = redirect_node_with_raw(
        &tokens[index].value,
        Some(2),
        &target.value,
        &target.raw,
        true,
        false,
    );
    command.redirects.push(redirect.clone());
    command.redirect_err_append = Some(Box::new(redirect));
    correct_first_word_end_for_redirect_target(command, target);
    Some(index + 1)
}

pub(super) fn assign_output_redirect(
    command: &mut CommandNode,
    operator: &str,
    target: &str,
    fd: Option<u32>,
    fd_var: Option<String>,
) {
    assign_output_redirect_raw(command, operator, target, target, fd, fd_var);
}

pub(super) fn assign_output_redirect_raw(
    command: &mut CommandNode,
    operator: &str,
    target: &str,
    raw_target: &str,
    fd: Option<u32>,
    fd_var: Option<String>,
) {
    let redirect = redirect_node_with_fd_var_raw(
        operator,
        fd,
        fd_var,
        &redirect_target(operator, target),
        &redirect_target(operator, raw_target),
        false,
        operator == ">|",
    );
    command.redirects.push(redirect.clone());
    // The `redirect_out` field mirrors only fd-1 redirects (GNU's
    // redirector==1); numbered output redirects (`3>f`, `3>&1`) live in the
    // ordered `redirects` list so fd-1 propagation never mistakes them for
    // the command's own stdout redirect. A `{var}` redirect allocates a
    // fresh descriptor (redir.c redir_varassign) and never binds fd 1.
    let memo_source = (
        redirect.kind.clone(),
        redirect.operator.clone(),
        redirect.fd,
    );
    if redirect.fd_var.is_none() && redirect.fd.unwrap_or(1) == 1 {
        command.redirect_out = Some(Box::new(redirect));
    }
    if operator == "&>" {
        let mut err_mirror =
            redirect_node_with_raw(operator, Some(2), target, raw_target, true, false);
        err_mirror.memo_source = Some(memo_source);
        command.redirect_err_append = Some(Box::new(err_mirror));
    }
}

pub(super) fn assign_append_redirect(
    command: &mut CommandNode,
    operator: &str,
    target: &str,
    fd: Option<u32>,
    fd_var: Option<String>,
) {
    assign_append_redirect_raw(command, operator, target, target, fd, fd_var);
}

pub(super) fn assign_append_redirect_raw(
    command: &mut CommandNode,
    operator: &str,
    target: &str,
    raw_target: &str,
    fd: Option<u32>,
    fd_var: Option<String>,
) {
    let redirect =
        redirect_node_with_fd_var_raw(operator, fd, fd_var, target, raw_target, true, false);
    command.redirects.push(redirect.clone());
    let memo_source = (
        redirect.kind.clone(),
        redirect.operator.clone(),
        redirect.fd,
    );
    if redirect.fd_var.is_none() && redirect.fd.unwrap_or(1) == 1 {
        command.append = Some(Box::new(redirect));
    }
    if operator == "&>>" {
        let mut err_mirror =
            redirect_node_with_raw(operator, Some(2), target, raw_target, true, false);
        err_mirror.memo_source = Some(memo_source);
        command.redirect_err_append = Some(Box::new(err_mirror));
    }
}
