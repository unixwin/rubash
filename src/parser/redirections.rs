use super::*;
use crate::executor::markers::{PREEXPANDED_STDIN_BODY, STORAGE_WORD_PREFIX_STR};
use crate::lexer::{Token, TokenKind};

// The stored here-document delimiter is GNU make_cmd.c:540
// `here_doc_eof = string_quote_removal(word)` — the fully dequoted
// delimiter text, used for body-line matching and for the
// `delimited by end-of-file (wanted `%s')` warning (make_cmd.c:626).
// Every delimiter-text site runs lexer::dequote_heredoc_delimiter on the
// RAW word: quote characters are syntax, never delimiter text, and
// decoding the carrier-transport VALUE cannot answer the escape-or-literal
// question the #2919 path-escape raises (it collapses `\X` and `\\X` to
// the same carrier run). The #1151 carrier-leak family this used to solve
// value-side (PARAM_NAME_END_MARKER, rubash#1029/#1060) never exists in
// the raw word — those carriers are added when the VALUE is built.

pub(super) fn collect_trailing_redirections(
    tokens: &[Token],
    index: &mut usize,
    command: &mut CommandNode,
) {
    loop {
        let Some(token) = tokens.get(*index) else {
            break;
        };
        if matches!(
            token.kind,
            TokenKind::Word | TokenKind::BraceExpand | TokenKind::Keyword
        ) && redirect_fd_var_prefix(tokens, *index + 1).is_some()
            && tokens.get(*index + 1).is_some_and(|next| {
                matches!(
                    next.kind,
                    TokenKind::RedirectIn | TokenKind::RedirectOut | TokenKind::Append
                )
            })
        {
            *index += 1;
            continue;
        }

        if token.kind == TokenKind::HereDocBody {
            // rubash#2305: never fill a body from here. Bodies pair
            // with `<<` operators in global token-stream order (GNU
            // parse.y gather_here_documents), and when this runs the
            // earliest still-pending operator may belong to an EARLIER
            // sibling subtree that is already complete — filling this
            // command's subtree would steal that sibling's body (the
            // two-groups-on-a-line crossing). A command's trailing
            // redirects all precede the newline that releases the
            // bodies, so nothing of this command follows a body token:
            // stop collecting and let the token loop's
            // assign_heredoc_body pair every body globally.
            break;
        }

        if token.kind == TokenKind::RedirectIn {
            if let Some((mut process_substitution, next_i)) =
                process_substitution_redirect_target(tokens, *index)
            {
                let fd = redirect_operator_fd(&token.value)
                    .or_else(|| take_adjacent_redirect_fd_prefix(command, tokens, *index));
                let fd_var = redirect_fd_var_prefix(tokens, *index);
                process_substitution.redirect_fd = fd;
                let target = process_substitution.target.clone();
                command.process_substitutions.push(process_substitution);
                let redirect =
                    redirect_node_with_fd_var(&token.value, fd, fd_var, &target, false, false);
                command.redirects.push(redirect.clone());
                // A `{var}` redirect allocates a fresh descriptor >= 10
                // (GNU redir.c redir_varassign) — it never binds fd 0, so it
                // must not mirror into redirect_in.
                if redirect.fd_var.is_none() && redirect.fd.unwrap_or(0) == 0 {
                    command.redirect_in = Some(Box::new(redirect));
                }
                *index = next_i + 1;
                continue;
            }
        }

        if token.kind == TokenKind::RedirectOut {
            if let Some((process_substitution, next_i)) =
                combined_process_substitution_redirect_target(tokens, *index)
            {
                let target = process_substitution.target.clone();
                command.process_substitutions.push(process_substitution);
                assign_output_redirect(command, &token.value, &target, None, None);
                *index = next_i + 1;
                continue;
            }

            if let Some((mut process_substitution, next_i)) =
                output_process_substitution_redirect_target(tokens, *index)
            {
                let fd = redirect_operator_fd(&token.value)
                    .or_else(|| take_adjacent_redirect_fd_prefix(command, tokens, *index));
                let fd_var = redirect_fd_var_prefix(tokens, *index);
                process_substitution.redirect_fd = fd;
                let target = process_substitution.target.clone();
                command.process_substitutions.push(process_substitution);
                let redirect =
                    redirect_node_with_fd_var(&token.value, fd, fd_var, &target, false, false);
                command.redirects.push(redirect.clone());
                // rubash#1359: a `{var}` redirect allocates a fresh
                // descriptor (GNU redir.c redir_varassign) — it never
                // binds fd 1, so it must not mirror into redirect_out
                // (the main collector in redirect_assign.rs has the
                // same rule). Mirroring it rerouted the command's
                // stdout into the procsub target/file.
                if redirect.fd_var.is_none() && redirect.fd.unwrap_or(1) == 1 {
                    command.redirect_out = Some(Box::new(redirect));
                }
                *index = next_i + 1;
                continue;
            }
        }

        if token.kind == TokenKind::Append {
            if let Some((process_substitution, next_i)) =
                combined_process_substitution_redirect_target(tokens, *index)
            {
                let target = process_substitution.target.clone();
                command.process_substitutions.push(process_substitution);
                assign_append_redirect(command, &token.value, &target, None, None);
                *index = next_i + 1;
                continue;
            }

            // rubash#3505: the trailing-redirect collector never tried
            // the numbered-append procsub intake, so `{ ...; } 3>>
            // >(...)` fell through to the generic target lookup, which
            // cannot take `>` as a target, and the `Append` token was
            // left unconsumed (`syntax error near unexpected token
            // '3>>'`). The simple-command path (`assign_append_target`)
            // already has this arm; mirror it here exactly as the
            // `RedirectOut` arm above mirrors its own
            // `output_process_substitution_redirect_target` intake.
            if let Some((mut process_substitution, next_i)) =
                append_process_substitution_redirect_target(tokens, *index)
            {
                let fd = redirect_operator_fd(&token.value)
                    .or_else(|| take_adjacent_redirect_fd_prefix(command, tokens, *index));
                let fd_var = redirect_fd_var_prefix(tokens, *index);
                process_substitution.redirect_fd = fd;
                let target = process_substitution.target.clone();
                command.process_substitutions.push(process_substitution);
                let redirect =
                    redirect_node_with_fd_var(&token.value, fd, fd_var, &target, true, false);
                command.redirects.push(redirect.clone());
                if redirect.fd_var.is_none() && redirect.fd.unwrap_or(1) == 1 {
                    command.append = Some(Box::new(redirect));
                }
                *index = next_i + 1;
                continue;
            }
        }

        if matches!(
            token.kind,
            TokenKind::RedirectErr | TokenKind::RedirectErrAppend
        ) {
            if let Some((mut process_substitution, next_i)) =
                stderr_process_substitution_redirect_target(tokens, *index)
                    .or_else(|| input_process_substitution_after_err_redirect(tokens, *index))
            {
                process_substitution.redirect_fd = Some(2);
                let target = process_substitution.target.clone();
                command.process_substitutions.push(process_substitution);
                if token.kind == TokenKind::RedirectErrAppend {
                    let redirect = redirect_node(&token.value, Some(2), &target, true, false);
                    command.redirects.push(redirect.clone());
                    command.redirect_err_append = Some(Box::new(redirect));
                } else {
                    let redirect =
                        redirect_node(&token.value, Some(2), &target, false, token.value == "2>|");
                    command.redirects.push(redirect.clone());
                    command.redirect_err = Some(Box::new(redirect));
                }
                *index = next_i + 1;
                continue;
            }
        }

        if token.kind == TokenKind::HereString {
            if let Some((process_substitution, next_i)) =
                any_process_substitution_word_target(tokens, *index + 1)
            {
                assign_here_string_process_substitution(
                    command,
                    &token.value,
                    process_substitution,
                    redirect_fd_var_prefix(tokens, *index),
                );
                *index = next_i + 1;
                continue;
            }
        }

        let Some(target) = redirect_target_token(tokens, *index) else {
            break;
        };

        match token.kind {
            TokenKind::RedirectIn => {
                let fd = redirect_operator_fd(&token.value)
                    .or_else(|| take_adjacent_redirect_fd_prefix(command, tokens, *index));
                let (dup_value, dup_raw) = dup_close_target(command, &token.value, target);
                let mut redirect = redirect_node_with_fd_var_raw(
                    &token.value,
                    fd,
                    redirect_fd_var_prefix(tokens, *index),
                    &input_redirect_target(&token.value, &dup_value),
                    &input_redirect_target(&token.value, &dup_raw),
                    false,
                    false,
                );
                redirect.target_start_position = Some((target.position, target.column));
                command.redirects.push(redirect.clone());
                if redirect.fd_var.is_none() && redirect.fd.unwrap_or(0) == 0 {
                    command.redirect_in = Some(Box::new(redirect));
                }
            }
            TokenKind::RedirectOut => {
                if token.value.ends_with("<>") {
                    // GNU parse.y `LESS_GREATER WORD` accepts a
                    // process-substitution WORD as the `<>` operand — the
                    // pbb read_sleep idiom `read -rt 0.1 <> <(:)` binds fd 0
                    // read-write onto the empty pipe (rubash#325). Mirror the
                    // RedirectIn + procsub arm above with the `<>` operator's
                    // ReadWrite kind.
                    if let Some((mut process_substitution, next_i)) =
                        read_write_process_substitution_redirect_target(tokens, *index)
                    {
                        let fd = redirect_operator_fd(&token.value)
                            .or_else(|| take_adjacent_redirect_fd_prefix(command, tokens, *index));
                        let fd_var = redirect_fd_var_prefix(tokens, *index);
                        process_substitution.redirect_fd = fd;
                        let target = process_substitution.target.clone();
                        command.process_substitutions.push(process_substitution);
                        let redirect = redirect_node_with_fd_var(
                            &token.value,
                            fd,
                            fd_var,
                            &target,
                            false,
                            false,
                        );
                        command.redirects.push(redirect.clone());
                        if redirect.fd_var.is_none() && redirect.fd.unwrap_or(0) == 0 {
                            command.redirect_in = Some(Box::new(redirect));
                        }
                        *index = next_i + 1;
                        continue;
                    }
                    let fd = redirect_operator_fd(&token.value)
                        .or_else(|| take_adjacent_redirect_fd_prefix(command, tokens, *index));
                    let redirect = redirect_node_with_fd_var_raw(
                        &token.value,
                        fd,
                        redirect_fd_var_prefix(tokens, *index),
                        &target.value,
                        &target.raw,
                        true,
                        false,
                    );
                    command.redirects.push(redirect.clone());
                    if redirect.fd_var.is_none() && redirect.fd.unwrap_or(0) == 0 {
                        command.redirect_in = Some(Box::new(redirect));
                    }
                } else {
                    let (dup_value, dup_raw) = dup_close_target(command, &token.value, target);
                    assign_output_redirect_raw(
                        command,
                        &token.value,
                        &dup_value,
                        &dup_raw,
                        None,
                        redirect_fd_var_prefix(tokens, *index),
                    );
                }
            }
            TokenKind::Append => {
                assign_append_redirect_raw(
                    command,
                    &token.value,
                    &target.value,
                    &target.raw,
                    None,
                    redirect_fd_var_prefix(tokens, *index),
                );
            }
            TokenKind::RedirectErr => {
                assign_redirect_err_target(tokens, *index, command);
            }
            TokenKind::RedirectErrAppend => {
                assign_redirect_err_append_target(tokens, *index, command);
            }
            TokenKind::HereString => {
                assign_here_string_redirect_raw(
                    command,
                    &token.value,
                    &target.value,
                    &target.raw,
                    redirect_fd_var_prefix(tokens, *index),
                );
                // rubash#4197: the fd-less here-string's expansion reads
                // the `here_string` mirror rather than this list entry at
                // execution time, but the list entry is the redirect word's
                // metadata carrier. Stamp it before any mirror/clone can be
                // consulted so the executor frames the word at its own
                // physical start, not at the compound command's end.
                if let Some(redirect) = command.redirects.last_mut() {
                    redirect.target_start_position = Some((target.position, target.column));
                }
                if let Some(redirect) = command.heredoc_redirects.last_mut() {
                    redirect.target_start_position = Some((target.position, target.column));
                }
            }
            TokenKind::HereDoc => {
                let fd = redirect_operator_fd(&token.value)
                    .or_else(|| take_adjacent_redirect_fd_prefix(command, tokens, *index));
                command.redirects.push(redirect_node_with_fd_var_raw(
                    &token.value,
                    fd,
                    redirect_fd_var_prefix(tokens, *index),
                    &target.value,
                    &target.raw,
                    false,
                    false,
                ));
                command.heredoc_redirects.push(heredoc_redirect(
                    &token.value,
                    target,
                    fd,
                    redirect_fd_var_prefix(tokens, *index),
                ));
                if fd.is_none() {
                    // GNU make_cmd.c make_here_document stores
                    // `here_doc_eof = string_quote_removal(word)` — the
                    // DEQUOTED delimiter; it is used both for body-line
                    // matching and for the `delimited by end-of-file
                    // (wanted `%s')` warning. Quote removal runs on the
                    // RAW word (the value's carrier transport collapses
                    // `\X` and `\\X` to the same run, rubash#2919), so
                    // decode the delimiter from the raw text here.
                    command.heredoc_delimiter =
                        Some(crate::lexer::dequote_heredoc_delimiter(&target.raw));
                }
                *index += 2;
                continue;
            }
            _ => break,
        }

        *index += 2;
    }
}

pub(super) fn assign_here_string_redirect(
    command: &mut CommandNode,
    operator: &str,
    target: &str,
    fd_var: Option<String>,
) {
    assign_here_string_redirect_raw(command, operator, target, target, fd_var);
}

pub(super) fn assign_here_string_redirect_raw(
    command: &mut CommandNode,
    operator: &str,
    target: &str,
    raw_target: &str,
    fd_var: Option<String>,
) {
    let fd = redirect_operator_fd(operator);
    command.redirects.push(redirect_node_with_fd_var_raw(
        operator,
        fd,
        fd_var.clone(),
        target,
        raw_target,
        false,
        false,
    ));
    // GNU parse.y: `{var}<<<word` is a REDIR_WORD herestring — the word
    // binds a freshly allocated descriptor (redir.c redir_varassign), not
    // fd 0, so it must not take the `here_string` stdin mirror.
    if fd.is_some() || fd_var.is_some() {
        command.heredoc_redirects.push(HereDocRedirect {
            fd,
            fd_var: fd_var.clone(),
            operator: operator.to_string(),
            operator_metadata: Box::new(build_word_metadata(0, operator, operator)),
            delimiter: "<<<".to_string(),
            delimiter_metadata: Box::new(build_word_metadata(0, "<<<", "<<<")),
            strip_tabs: false,
            quoted_delimiter: false,
            here_string: true,
            body: Some(format!("{STORAGE_WORD_PREFIX_STR}{target}")),
            body_carrier: None,
            target_start_position: None,
            gather_line: None,
        });
    } else {
        // GNU redir.c:373 (r_reading_string) expands the redirectee word —
        // with '...' spans as literal data (subst.c:11882-11886) — so the
        // stdin mirror must carry the RAW word with span boundaries intact.
        // The lexer's quote-stripped value loses them and the comsub walker
        // then executes a backtick inside a span (rubash#153 n20).
        command.here_string = Some(encode_stdin_body_enq(raw_target));
    }
}

pub(super) fn assign_here_string_process_substitution(
    command: &mut CommandNode,
    operator: &str,
    mut process_substitution: ProcessSubstitution,
    fd_var: Option<String>,
) {
    let fd = redirect_operator_fd(operator);
    process_substitution.redirect_fd = fd;
    let target = process_substitution.target.clone();
    command.process_substitutions.push(process_substitution);
    assign_here_string_redirect(command, operator, &target, fd_var);
}

/// GNU parse.y:3802-3807: after `<&`/`>&` (optionally fd-prefixed) a `-`
/// is its own close token — `exec <&-1` is `exec <&-` (close fd 0) plus
/// operand `1` (`exec: 1: not found`), never a dup of fd "-1". When the
/// target word starts with `-` and has more characters, returns the `-`
/// close target and pushes the remainder onto the command's word list.
pub(super) fn dup_close_target(
    command: &mut CommandNode,
    operator: &str,
    target: &Token,
) -> (String, String) {
    if !(operator.ends_with("<&") || operator.ends_with(">&")) {
        return (target.value.clone(), target.raw.clone());
    }
    let Some(rest) = target
        .value
        .strip_prefix('-')
        .filter(|rest| !rest.is_empty())
    else {
        return (target.value.clone(), target.raw.clone());
    };
    let raw_rest = target
        .raw
        .strip_prefix('-')
        .filter(|raw| !raw.is_empty())
        .unwrap_or(rest);
    let word = Token::new_with_raw(TokenKind::Word, rest, raw_rest, target.position + 1);
    push_command_word(command, &word);
    ("-".to_string(), "-".to_string())
}

pub(super) fn redirect_target_token(tokens: &[Token], index: usize) -> Option<&Token> {
    tokens
        .get(index + 1)
        .filter(|target| is_redirect_target_token(target))
}

pub(super) fn is_redirect_target_token(token: &Token) -> bool {
    if token.kind == TokenKind::Word
        && token.raw == token.value
        && matches!(token.value.as_str(), ";;" | ";&" | ";;&")
    {
        // GNU case-clause terminators (parse.y:1791+ `clause: ... DSEMMI`
        // family) can never be redirect targets: `echo > ;;` is
        // `syntax error near unexpected token `;;'' (rubash#220). A
        // QUOTED `';;'` word keeps its quotes in raw and stays a target.
        return false;
    }
    if token.kind == TokenKind::Keyword && !keyword_is_operator(token) {
        // GNU parse.y:532/664: every redirection operand is a WORD terminal,
        // and CHECK_FOR_RESERVED_WORD (parse.y:3170) only marks a word
        // reserved where reserved_word_acceptable (parse.y:5899) holds — a
        // redirect operator is not in that list, so `cat <<< in` /
        // `echo > fi` take the reserved-SHAPED word as the operand text.
        // rubash's lexer stamps reserved-shaped words Keyword independent
        // of position, so the admission here covers that class. `(`, `)`
        // and `((...))` are operators (parse.y scanner tokens, never
        // WORDs) and stay rejected: `cat <<< (` remains a syntax error.
        return true;
    }
    // rubash#305: a HereDocBody token is NEVER a redirection operand. In
    // GNU the body text is consumed by gather_here_documents (parse.y:3651
    // — called from read_token's '\n' branch BEFORE the NEWLINE token is
    // returned), so it never reaches the grammar at all; the operand WORD
    // must come from the delimiter line itself (parse.y:5305
    // read_token_word ends the word at the `>` metacharacter, parse.y
    // 5688 shellbreak). `echo x <<EOF>#c` therefore has GREATER followed
    // by NEWLINE — `syntax error near unexpected token `newline'' — and
    // the body lines are data, not the `>`'s filename. Admitting the body
    // here made rubash open the first body line AS the file.
    matches!(
        token.kind,
        TokenKind::Word
            | TokenKind::Variable
            | TokenKind::Assignment
            | TokenKind::CommandSubst
            | TokenKind::BraceExpand
    )
}

/// A Keyword token that is an OPERATOR, not a reserved-shaped word: the
/// parentheses family. GNU's grammar has no redirection rule whose operand
/// is `(`/`)` (parse.y:532-575 all use WORD), so these never admit.
fn keyword_is_operator(token: &Token) -> bool {
    token.value.starts_with('(') || token.value == ")"
}

pub(super) fn take_adjacent_redirect_fd_prefix(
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

pub(super) fn redirect_fd_var_prefix(tokens: &[Token], redirect_index: usize) -> Option<String> {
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

pub(super) fn redirect_operator_fd(operator: &str) -> Option<u32> {
    let digits = operator
        .chars()
        .take_while(|ch| ch.is_ascii_digit())
        .collect::<String>();
    if digits.is_empty() {
        return None;
    }
    digits.parse().ok()
}

pub(super) fn redirect_node(
    operator: &str,
    fd: Option<u32>,
    target: &str,
    append: bool,
    clobber: bool,
) -> Redirect {
    redirect_node_with_raw(operator, fd, target, target, append, clobber)
}

pub(super) fn redirect_node_with_raw(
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
    Redirect {
        fd,
        fd_var: None,
        operator: operator.to_string(),
        operator_metadata: Box::new(build_word_metadata(0, operator, operator)),
        kind: redirect_kind(operator, target),
        target: target.to_string(),
        target_metadata: Box::new(build_word_metadata(0, target, raw_target)),
        target_start_position: None,
        append,
        clobber,
    }
}

pub(super) fn redirect_node_with_fd_var(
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

pub(super) fn redirect_node_with_fd_var_raw(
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

pub(super) fn redirect_kind(operator: &str, target: &str) -> RedirectKind {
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

pub(super) fn redirect_target(operator: &str, target: &str) -> String {
    if operator.ends_with(">&") {
        format!("&{target}")
    } else {
        target.to_string()
    }
}

pub(super) fn input_redirect_target(operator: &str, target: &str) -> String {
    if operator.ends_with("<&") {
        format!("&{target}")
    } else {
        target.to_string()
    }
}

pub(super) fn take_redirect_fd_prefix(cmd: &mut CommandNode) -> Option<u32> {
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

pub(super) fn assign_heredoc_body(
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
pub(super) fn count_pending_heredoc_slots(commands: &[CommandNode]) -> usize {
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

pub(super) fn fill_pending_heredoc_body_in_commands(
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
fn encode_stdin_body_enq(text: &str) -> String {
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

pub(super) fn fill_pending_heredoc_body(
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

pub(super) fn heredoc_redirect(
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
