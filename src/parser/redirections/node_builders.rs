//! Redirect node construction and fd-prefix helpers for parser redirections.

use super::*;

pub(in crate::parser) fn take_adjacent_redirect_fd_prefix(
    cmd: &mut CommandNode,
    tokens: &[Token],
    redirect_index: usize,
) -> Option<u32> {
    let previous = redirect_index
        .checked_sub(1)
        .and_then(|index| tokens.get(index))?;
    let redirect = tokens.get(redirect_index)?;
    if previous.column + previous.value.len() != redirect.column {
        return None;
    }
    take_redirect_fd_prefix(cmd)
}

pub(in crate::parser) fn redirect_fd_var_prefix(
    tokens: &[Token],
    redirect_index: usize,
) -> Option<String> {
    let redirect = tokens.get(redirect_index)?;
    let previous = redirect_index
        .checked_sub(1)
        .and_then(|index| tokens.get(index))?;
    // GNU read_token_word (parse.y:5821-5843): `{varname}` becomes a
    // REDIR_WORD only when the `}' is immediately followed by `<' or `>'
    // (the bare redirection operator — a digit-prefixed `{fd}2>f` is the
    // word `{fd}2` plus `>f`, and a spaced `{fd} <f` keeps `{fd}` an
    // ordinary word).  `character` there is the byte right after the word;
    // the token columns reproduce exactly that adjacency test.
    if !matches!(redirect.value.chars().next(), Some('<' | '>'))
        || redirect.column != previous.column + previous.raw.len()
    {
        return None;
    }
    // GNU checks the raw token text (`valid_identifier(token+1)`), so a
    // quoted name like `{"fd"}<f` stays an ordinary word.
    let name = previous.raw.strip_prefix('{')?.strip_suffix('}')?;
    if is_shell_identifier(name) {
        return Some(name.to_string());
    }
    // bash's REDIR_VARASSIGN also accepts array elements: {fd[0]}>&1.
    // Same grammar as the executor's dynamic_fd_var_name word path.
    let (array_name, index) = name.split_once('[')?;
    let index = index.strip_suffix(']')?;
    if is_shell_identifier(array_name)
        && !index.is_empty()
        && index.chars().all(|ch| ch.is_ascii_digit())
    {
        Some(name.to_string())
    } else {
        None
    }
}

fn is_shell_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    matches!(first, '_' | 'a'..='z' | 'A'..='Z')
        && chars.all(|ch| matches!(ch, '_' | 'a'..='z' | 'A'..='Z' | '0'..='9'))
}

pub(in crate::parser) fn redirect_operator_fd(operator: &str) -> Option<u32> {
    let digits = operator
        .chars()
        .take_while(|ch| ch.is_ascii_digit())
        .collect::<String>();
    if digits.is_empty() {
        return None;
    }
    digits.parse().ok()
}

pub(in crate::parser) fn redirect_node(
    operator: &str,
    fd: Option<u32>,
    target: &str,
    append: bool,
    clobber: bool,
) -> Redirect {
    redirect_node_with_raw(operator, fd, target, target, append, clobber)
}

pub(in crate::parser) fn redirect_node_with_raw(
    operator: &str,
    fd: Option<u32>,
    target: &str,
    raw_target: &str,
    append: bool,
    clobber: bool,
) -> Redirect {
    // GNU make_redirection (make_cmd.c) stores the redirector fd on the
    // REDIRECT itself; a digit prefix fused into the operator token
    // (`3>&1`, `10>f`) is the same fd. Normalize it into `fd` so every
    // consumer sees the effective source descriptor instead of peeking at
    // operator text. `>&word`/`&>file` carry no digits and stay None.
    let fd = fd.or_else(|| redirect_operator_fd(operator));
    // `>|` is its own instruction in GNU (r_output_force), which
    // CLOBBERING_REDIRECT (redir.c) leaves out, whatever redirector the
    // operator token carries (`3>|`, `{v}>|`): derive the flag from the
    // kind, not from each caller's operator spelling.
    // GNU parse.y:772-793 builds r_close_this for `n<&-` as for `n>&-`: the
    // spelling does not say which way the descriptor was open. Consumers of
    // the close kinds tell stdin from stdout/stderr, so fds 0-2 take their
    // kind from the number.
    let kind = match (redirect_kind(operator, target), fd) {
        (RedirectKind::CloseInput, Some(1 | 2)) => RedirectKind::CloseOutput,
        (RedirectKind::CloseOutput, Some(0)) => RedirectKind::CloseInput,
        (kind, _) => kind,
    };
    let clobber = clobber || kind == RedirectKind::ClobberOutput;
    Redirect {
        fd,
        fd_var: None,
        operator: operator.to_string(),
        operator_metadata: Box::new(build_word_metadata(0, operator, operator)),
        kind,
        target: target.to_string(),
        target_metadata: Box::new(build_word_metadata(0, target, raw_target)),
        target_start_position: None,
        append,
        clobber,
        memo_source: None,
    }
}

pub(in crate::parser) fn redirect_node_with_fd_var(
    operator: &str,
    fd: Option<u32>,
    fd_var: Option<String>,
    target: &str,
    append: bool,
    clobber: bool,
) -> Redirect {
    let mut redirect = redirect_node(operator, fd, target, append, clobber);
    redirect.fd_var = fd_var;
    redirect
}

pub(in crate::parser) fn redirect_node_with_fd_var_raw(
    operator: &str,
    fd: Option<u32>,
    fd_var: Option<String>,
    target: &str,
    raw_target: &str,
    append: bool,
    clobber: bool,
) -> Redirect {
    let mut redirect = redirect_node_with_raw(operator, fd, target, raw_target, append, clobber);
    redirect.fd_var = fd_var;
    redirect
}

pub(in crate::parser) fn redirect_kind(operator: &str, target: &str) -> RedirectKind {
    if operator.ends_with("<&") {
        return if target == "&-" {
            RedirectKind::CloseInput
        } else {
            RedirectKind::DuplicateInput
        };
    }
    if operator.ends_with(">&") {
        return if target == "&-" {
            RedirectKind::CloseOutput
        } else {
            RedirectKind::DuplicateOutput
        };
    }
    if operator.ends_with("<>") {
        return RedirectKind::ReadWrite;
    }
    if operator == "&>" {
        return RedirectKind::CombinedOutput;
    }
    if operator == "&>>" {
        return RedirectKind::CombinedAppend;
    }
    if operator.ends_with("<<<") {
        return RedirectKind::HereString;
    }
    if operator.ends_with("<<-") || operator.ends_with("<<") {
        return RedirectKind::HereDoc;
    }
    if operator.ends_with(">>") {
        return RedirectKind::Append;
    }
    if operator.ends_with(">|") {
        return RedirectKind::ClobberOutput;
    }
    if operator.ends_with('>') {
        return RedirectKind::Output;
    }
    if operator.ends_with('<') {
        return RedirectKind::Input;
    }
    RedirectKind::Unknown
}

pub(in crate::parser) fn redirect_target(operator: &str, target: &str) -> String {
    if operator.ends_with(">&") {
        format!("&{target}")
    } else {
        target.to_string()
    }
}

pub(in crate::parser) fn input_redirect_target(operator: &str, target: &str) -> String {
    if operator.ends_with("<&") {
        format!("&{target}")
    } else {
        target.to_string()
    }
}

pub(in crate::parser) fn take_redirect_fd_prefix(cmd: &mut CommandNode) -> Option<u32> {
    let fd = cmd
        .words
        .last()
        .filter(|word| !word.is_empty() && word.chars().all(|ch| ch.is_ascii_digit()))?
        // GNU parse.y:5725-5738 read_token_word() (got_token): the fused
        // digit+operator form is a NUMBER redirection prefix only when
        // valid_number() succeeds AND the value fits in `int`
        // (`(int)lvalue == lvalue`). The lexer's number_redirect gate
        // (rubash#197) already returns out-of-int digits as a WORD; this
        // adjacency re-fusion of a preceding digit word must apply the same
        // rule, or `2147483648</dev/null` becomes a silent fd redirect
        // instead of the command `2147483648` failing with
        // "command not found".
        .parse::<i64>()
        .ok()
        .and_then(|value| i32::try_from(value).ok())?;
    cmd.words.pop();
    cmd.word_kinds.pop();
    Some(fd as u32)
}
