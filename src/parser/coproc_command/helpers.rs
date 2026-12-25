use super::*;

pub(super) fn finish_coproc_command(
    command: CommandNode,
    tokens: &[Token],
    index: usize,
) -> (CommandNode, usize) {
    let (command, mut next_i) = finish_compound_command(command, tokens, index);
    while tokens
        .get(next_i)
        .is_some_and(|token| token.kind == TokenKind::Semicolon)
    {
        next_i += 1;
    }
    (command, next_i)
}

pub(super) fn coproc_command(
    name: Option<(String, String)>,
    words: Vec<String>,
    word_metadata: Vec<WordMetadata>,
    body_kind: CoprocBodyKind,
    body_delimiters: Option<(String, String)>,
    body: Option<Vec<CommandNode>>,
) -> Box<CoprocCommand> {
    let (body_open_delimiter, body_close_delimiter) = body_delimiters
        .map(|(open, close)| (Some(open), Some(close)))
        .unwrap_or((None, None));
    let body_open_delimiter_metadata = body_open_delimiter
        .as_deref()
        .map(synthetic_delimiter_metadata);
    let body_close_delimiter_metadata = body_close_delimiter
        .as_deref()
        .map(synthetic_delimiter_metadata);
    let (name, name_metadata) = name
        .map(|(value, raw)| {
            let metadata = build_word_metadata(0, &value, &raw);
            (Some(value), Some(Box::new(metadata)))
        })
        .unwrap_or((None, None));
    Box::new(CoprocCommand {
        keyword: "coproc".to_string(),
        keyword_metadata: synthetic_delimiter_metadata("coproc"),
        name,
        name_metadata,
        words,
        word_metadata,
        body_kind,
        body_open_delimiter,
        body_open_delimiter_metadata,
        body_close_delimiter,
        body_close_delimiter_metadata,
        body,
    })
}

fn synthetic_delimiter_metadata(delimiter: &str) -> Box<WordMetadata> {
    Box::new(build_word_metadata(0, delimiter, delimiter))
}

/// GNU assignment-word shape at the head of a simple command: a name
/// (`[A-Za-z_][A-Za-z0-9_]*`, optionally with a `[...]` subscript)
/// followed by `=` or `+=`. This is the shape GNU's lexer returns as
/// ASSIGNMENT_WORD (parse.y read_token), after which reserved words
/// stop being recognized (parse.y:5899 reserved_word_acceptable) —
/// the rubash#1983 exemption for a `!` following the coproc's first
/// word. (Judgment shape first measured in the #1712 line's
/// 537e177c; subscript/`+=` arms oracle-verified for #1983.)
pub(super) fn coproc_word_is_assignment(word: &str) -> bool {
    let bytes = word.as_bytes();
    let mut i = 0;
    if i >= bytes.len() || !(bytes[i] == b'_' || bytes[i].is_ascii_alphabetic()) {
        return false;
    }
    while i < bytes.len() && (bytes[i] == b'_' || bytes[i].is_ascii_alphanumeric()) {
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'[' {
        match word[i..].find(']') {
            Some(close) => i += close + 1,
            None => return false,
        }
    }
    if i < bytes.len() && bytes[i] == b'+' {
        i += 1;
    }
    i < bytes.len() && bytes[i] == b'='
}

pub(super) fn is_coproc_shell_command_start(tokens: &[Token], index: usize) -> bool {
    tokens.get(index).is_some_and(|token| {
        matches!(
            token.value.as_str(),
            "for" | "case" | "select" | "coproc" | "if" | "while" | "until" | "[["
        ) || token.value.starts_with("((")
        // No function-definition arm: GNU rejects `coproc f() { ...; }`
        // (and the named/spaced spellings) as a syntax error — a function
        // definition is never a coproc body (audit A1 F06).
    })
}

pub(super) fn parse_coproc_command_sequence_body(
    tokens: &[Token],
    start: usize,
) -> Option<(Vec<CommandNode>, usize)> {
    let end = match tokens.get(start)?.value.as_str() {
        "[[" => matching_coproc_conditional_end(tokens, start)?,
        "if" => matching_coproc_if_end(tokens, start)?,
        "while" | "until" => matching_coproc_loop_end(tokens, start)?,
        _ => return None,
    };
    Some((parse(&tokens[start..=end]).commands, end + 1))
}

fn matching_coproc_conditional_end(tokens: &[Token], start: usize) -> Option<usize> {
    (start..tokens.len()).find(|&index| tokens[index].raw == "]]")
}

fn matching_coproc_if_end(tokens: &[Token], start: usize) -> Option<usize> {
    let mut depth = 0usize;
    for index in start..tokens.len() {
        let boundary = index == start || command_boundary_keyword_allowed(tokens, index);
        if boundary && is_keyword(tokens, index, "if") {
            depth += 1;
        } else if boundary && is_keyword(tokens, index, "fi") {
            depth = depth.checked_sub(1)?;
            if depth == 0 {
                return Some(index);
            }
        }
    }
    None
}

fn matching_coproc_loop_end(tokens: &[Token], start: usize) -> Option<usize> {
    let mut depth = 0usize;
    for index in start..tokens.len() {
        let boundary = index == start || command_boundary_keyword_allowed(tokens, index);
        if boundary
            && (is_keyword(tokens, index, "for")
                || is_keyword(tokens, index, "while")
                || is_keyword(tokens, index, "until")
                || is_keyword(tokens, index, "select"))
        {
            depth += 1;
        } else if boundary && is_keyword(tokens, index, "done") {
            depth = depth.checked_sub(1)?;
            if depth == 0 {
                return Some(index);
            }
        }
    }
    None
}

pub(super) fn parse_coproc_compound_body(
    tokens: &[Token],
    start: usize,
) -> Option<(CommandNode, usize)> {
    if let Some(parsed) = parse_arithmetic_command(tokens, start) {
        return Some(parsed);
    }
    // No parse_function_command arm: see is_coproc_shell_command_start —
    // GNU never accepts a function definition as a coproc body (A1 F06).

    // rubash#1653: there is deliberately NO "time" arm here. GNU
    // parse.y:1125-1175 gives coproc only `COPROC shell_command`,
    // `COPROC WORD shell_command` and `COPROC simple_command`
    // (plus redirection variants); `time` is a timespec prefix on
    // `pipeline_command` (parse.y:1416), not a shell_command starter,
    // so after `coproc` it is never the time keyword: it is the
    // coproc NAME when a compound command follows (handled by the
    // caller's next-token check), and otherwise the first word of
    // the simple-command body below (`coproc time echo hi` runs a
    // child that reports `time: command not found`, and
    // `coproc time echo hi | cat` leaves the `| cat` outside the
    // coproc, so the coproc lives in the pipeline subshell and the
    // parent never sees COPROC_PID).
    match tokens.get(start)?.value.as_str() {
        "for" => parse_for_command(tokens, start, None, 0),
        "if" => parse_if_command_standalone(tokens, start, None, 0),
        "while" | "until" => parse_loop_command(tokens, start, None, 0)
            .map(|(command, next, _unclaimed)| (command, next)),
        "case" => parse_case_command(tokens, start, None, 0),
        "select" => parse_select_command(tokens, start, None, 0),
        "coproc" => parse_coproc_command(tokens, start),
        "[[" => parse_conditional_command(tokens, start, None, 0),
        _ => None,
    }
}

pub(super) fn is_brace_group_token(token: &Token) -> bool {
    token.kind == TokenKind::BraceExpand
        || (token.kind == TokenKind::Keyword
            && token.value.starts_with('{')
            && token.value.ends_with('}')
            && token.value.len() > 1)
}

pub(super) fn parse_inline_brace_body(token: &Token) -> Vec<CommandNode> {
    let inner = token
        .value
        .trim_start_matches('{')
        .trim_end_matches('}')
        .trim();
    // rubash#1544: folded-body re-lex under the fold pass's posix
    // mode, locked (see Token::posix_gate).
    // rubash#2918: the re-lex starts at the brace token's own line —
    // the line-agnostic form numbers the body from 1, so a parse
    // error inside a folded body on a later script line reported
    // line 1 (the parse_loop region scan re-bases the same way,
    // `token.position + brace_line - 1`).
    let body_tokens = crate::lexer::tokenize_locked_body_with_initial_posix_and_line(
        inner,
        token.posix_gate,
        token.position,
    );
    parse(&body_tokens).commands
}

pub(super) fn parse_split_brace_body(
    tokens: &[Token],
    start: usize,
) -> Option<(Vec<CommandNode>, usize)> {
    if !is_keyword(tokens, start, "{") {
        return None;
    }

    let i = matching_brace_group_end(tokens, start)?;

    Some((parse(&tokens[start + 1..i]).commands, i))
}
