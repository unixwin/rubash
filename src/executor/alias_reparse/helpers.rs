use super::*;

pub(super) fn synthetic_keyword_metadata(keyword: &str) -> Box<crate::parser::WordMetadata> {
    Box::new(synthetic_word_metadata(0, keyword))
}

pub(super) fn synthetic_word_metadata(
    word_index: usize,
    value: &str,
) -> crate::parser::WordMetadata {
    crate::parser::WordMetadata::new(word_index, value.to_string(), value.to_string())
}

pub(super) fn alias_coproc_needs_following_body(words: &[String]) -> bool {
    matches!(words.len(), 1 | 2)
}

pub(super) fn alias_group_source(
    commands: &[CommandNode],
    index: usize,
    command: &CommandNode,
    words: &[String],
    close_word: &str,
) -> (String, usize) {
    let mut source = alias_compound_source_words(words);
    let mut next_index = index + 1;
    if words.iter().any(|word| word == close_word) {
        append_source_redirects(&mut source, command);
        return (source, next_index);
    }

    let mut closed = false;
    for command_index in index + 1..commands.len() {
        let Some(next_command) = commands.get(command_index) else {
            break;
        };
        let command_source = alias_reparse_command_source(next_command);
        if !command_source.is_empty() {
            push_command_separator(&mut source);
            source.push_str(&command_source);
        }
        next_index = command_index + 1;
        if command_contains_word(next_command, close_word) {
            closed = true;
            break;
        }
    }
    if !closed {
        push_command_separator(&mut source);
        source.push_str(close_word);
        append_source_redirects(&mut source, command);
    }

    (source, next_index)
}

pub(super) fn alias_time_source(
    commands: &[CommandNode],
    index: usize,
    command: &CommandNode,
    words: &[String],
) -> (String, usize) {
    let mut source = alias_compound_source_words(words);
    append_source_redirects(&mut source, command);
    let mut next_index = index + 1;
    if alias_time_compound_end_word(words).is_none() {
        return (source, next_index);
    }

    if source_has_matching_time_compound_end(&source) {
        return (source, next_index);
    }

    for command_index in index + 1..commands.len() {
        let Some(next_command) = commands.get(command_index) else {
            break;
        };
        let command_source = alias_reparse_command_source(next_command);
        if !command_source.is_empty() {
            push_command_separator(&mut source);
            source.push_str(&command_source);
        }
        next_index = command_index + 1;
        if source_has_matching_time_compound_end(&source) {
            break;
        }
    }

    while let Some(next_command) = commands.get(next_index) {
        if !next_command.words.is_empty() || next_command.redirects.is_empty() {
            break;
        }
        let command_source = alias_reparse_command_source(next_command);
        if !command_source.is_empty() {
            source.push(' ');
            source.push_str(&command_source);
        }
        next_index += 1;
    }
    (source, next_index)
}

fn alias_time_compound_end_word(words: &[String]) -> Option<&'static str> {
    let index = alias_time_compound_word_index(words)?;

    match words.get(index).map(String::as_str)? {
        "if" => Some("fi"),
        "case" => Some("esac"),
        "for" | "while" | "until" | "select" => Some("done"),
        _ => None,
    }
}

fn alias_time_compound_word_index(words: &[String]) -> Option<usize> {
    // rubash#1548: the prefix window follows parse.y
    // special_case_tokens (see crate::parser::scan_time_prefix_words);
    // these words are already decoded, so the reading is value-based.
    let index = crate::parser::scan_time_prefix_words(words, None).next;

    words.get(index)?;
    Some(index)
}

pub(super) fn alias_time_case_command<'a>(
    commands: &'a [CommandNode],
    index: usize,
    command: &'a CommandNode,
    words: &[String],
) -> Option<(CaseCommand, &'a CommandNode, usize)> {
    let case_word_index = alias_time_compound_word_index(words)?;
    if words.get(case_word_index).map(String::as_str) != Some("case") {
        return None;
    }

    let mut case_words = words[case_word_index..].to_vec();
    let mut redirect_command = command;
    let mut next_index = index + 1;
    if !case_words.iter().any(|word| word == "esac") {
        for command_index in index + 1..commands.len() {
            let Some(next_command) = commands.get(command_index) else {
                break;
            };
            case_words.extend(next_command.words.iter().cloned());
            redirect_command = next_command;
            next_index = command_index + 1;
            if command_contains_word(next_command, "esac") {
                break;
            }
        }
    }

    case_command_from_words(&case_words)
        .map(|case_command| (case_command, redirect_command, next_index))
}

pub(super) fn alias_time_arithmetic_command(
    command: &CommandNode,
    words: &[String],
    keyword_was_plain_word: bool,
) -> Option<TimeCommand> {
    let expression_index = alias_time_compound_word_index(words)?;
    if matches!(
        words.get(expression_index).map(String::as_str),
        Some(
            "if" | "case"
                | "for"
                | "while"
                | "until"
                | "select"
                | "function"
                | "coproc"
                | "[["
                | "{"
                | "("
        )
    ) {
        return None;
    }
    if words
        .get(expression_index)
        .is_some_and(|word| word.starts_with('{') || word.starts_with('('))
    {
        return None;
    }

    let expression = words[expression_index..].join(" ");
    if !alias_time_arithmetic_expression_likely(&expression) {
        return None;
    }

    let metadata = ArithmeticExpressionMetadata::new(expression.clone());
    let mut arithmetic = CommandNode::new();
    arithmetic.words = vec!["((".to_string(), expression.clone(), "))".to_string()];
    arithmetic.arithmetic_command = Some(Box::new(ArithmeticCommand {
        open_delimiter: "((".to_string(),
        open_delimiter_metadata: synthetic_keyword_metadata("(("),
        expression,
        raw_expression: None,
        close_delimiter: "))".to_string(),
        close_delimiter_metadata: synthetic_keyword_metadata("))"),
        operators: metadata.operators,
        variables: metadata.variables,
        has_assignment: metadata.has_assignment,
        has_comparison: metadata.has_comparison,
        has_logical: metadata.has_logical,
        has_update: metadata.has_update,
    }));
    copy_command_redirects(command, &mut arithmetic);
    Some(alias_time_command_from_words(
        words,
        arithmetic,
        keyword_was_plain_word,
    ))
}

fn alias_time_arithmetic_expression_likely(expression: &str) -> bool {
    let trimmed = expression.trim();
    if trimmed.parse::<i128>().is_ok() {
        return true;
    }

    trimmed.chars().any(|ch| {
        matches!(
            ch,
            '+' | '-' | '*' | '/' | '%' | '<' | '>' | '=' | '!' | '&' | '|'
        )
    })
}

pub(super) fn alias_timed_case_command(
    case_command: CaseCommand,
    redirect_command: &CommandNode,
) -> CommandNode {
    let mut command = CommandNode::new();
    command.line = redirect_command.line;
    command.case_command = Some(Box::new(case_command));
    copy_command_redirects(redirect_command, &mut command);
    command
}

fn copy_command_redirects(from: &CommandNode, to: &mut CommandNode) {
    to.redirects = from.redirects.clone();
    to.redirect_in = from.redirect_in.clone();
    to.redirect_out = from.redirect_out.clone();
    to.append = from.append.clone();
    to.redirect_err = from.redirect_err.clone();
    to.redirect_err_append = from.redirect_err_append.clone();
    to.heredoc = from.heredoc.clone();
    to.heredoc_body = from.heredoc_body.clone();
    to.heredoc_delimiter = from.heredoc_delimiter.clone();
    to.heredoc_redirects = from.heredoc_redirects.clone();
    to.here_string = from.here_string.clone();
    to.here_string_carrier = from.here_string_carrier.clone();
}

pub(super) fn alias_source_compound_end_word(source: &str) -> Option<&'static str> {
    let first = crate::lexer::tokenize(source)
        .into_iter()
        .find(|token| token.kind != crate::lexer::TokenKind::Semicolon)?
        .value;

    match first.as_str() {
        "if" => Some("fi"),
        "case" => Some("esac"),
        "for" | "while" | "until" | "select" => Some("done"),
        _ => None,
    }
}

pub(super) fn alias_reparse_command_source(command: &CommandNode) -> String {
    if command.words.is_empty() {
        if let Some(message) = command.get_assignment("__RUBASH_PARSE_ERROR__") {
            return alias_reparse_reserved_word(message);
        }
    }
    bash_command_source_text(command)
}

fn alias_reparse_reserved_word(message: &str) -> String {
    let Some((_, word)) = message.split_once("unexpected token `") else {
        return String::new();
    };
    let word = word.trim_end_matches(['`', '\'']);
    if matches!(
        word,
        "then" | "elif" | "else" | "fi" | "do" | "done" | "in" | "esac"
    ) {
        word.to_string()
    } else {
        String::new()
    }
}

pub(super) fn source_has_matching_compound_end(source: &str) -> bool {
    let tokens = crate::lexer::tokenize(source);
    let Some(first_index) = tokens
        .iter()
        .position(|token| token.kind != crate::lexer::TokenKind::Semicolon)
    else {
        return false;
    };
    source_tokens_have_matching_compound_end(&tokens, first_index)
}

fn source_has_matching_time_compound_end(source: &str) -> bool {
    let tokens = crate::lexer::tokenize(source);
    let Some(index) = tokens
        .iter()
        .position(|token| token.kind != crate::lexer::TokenKind::Semicolon)
    else {
        return false;
    };
    if tokens[index].value != "time" {
        return false;
    }
    // rubash#1548: operand window per parse.y special_case_tokens.
    let index = crate::parser::scan_time_prefix_tokens(&tokens, index).next;
    source_tokens_have_matching_compound_end(&tokens, index)
}

pub(super) fn alias_function_source_starts_compound_body(source: &str) -> bool {
    let tokens = crate::lexer::tokenize(source);
    let Some(body_index) = alias_function_body_token_index(&tokens) else {
        return false;
    };
    tokens
        .get(body_index)
        .and_then(|token| compound_end_word_for(token.value.as_str()))
        .is_some()
}

pub(super) fn source_has_matching_function_compound_body_end(source: &str) -> bool {
    let tokens = crate::lexer::tokenize(source);
    let Some(body_index) = alias_function_body_token_index(&tokens) else {
        return false;
    };
    source_tokens_have_matching_compound_end(&tokens, body_index)
}

fn alias_function_body_token_index(tokens: &[crate::lexer::Token]) -> Option<usize> {
    let mut index = tokens
        .iter()
        .position(|token| token.kind != crate::lexer::TokenKind::Semicolon)?;
    if tokens.get(index)?.value != "function" {
        return None;
    }
    index += 2;
    if tokens.get(index).is_some_and(|token| token.value == "(")
        && tokens
            .get(index + 1)
            .is_some_and(|token| token.value == ")")
    {
        index += 2;
    }
    while tokens
        .get(index)
        .is_some_and(|token| token.kind == crate::lexer::TokenKind::Semicolon)
    {
        index += 1;
    }
    tokens.get(index)?;
    Some(index)
}

fn source_tokens_have_matching_compound_end(
    tokens: &[crate::lexer::Token],
    first_index: usize,
) -> bool {
    let Some(first) = tokens.get(first_index) else {
        return false;
    };
    let Some(first_end) = compound_end_word_for(first.value.as_str()) else {
        return false;
    };
    let mut stack = vec![first_end];

    for token in tokens.iter().skip(first_index + 1) {
        if let Some(end_word) = compound_end_word_for(token.value.as_str()) {
            stack.push(end_word);
            continue;
        }

        if stack
            .last()
            .is_some_and(|end_word| token.value == *end_word)
        {
            stack.pop();
            if stack.is_empty() {
                return true;
            }
        }
    }

    false
}

fn compound_end_word_for(word: &str) -> Option<&'static str> {
    match word {
        "if" => Some("fi"),
        "case" => Some("esac"),
        "for" | "while" | "until" | "select" => Some("done"),
        _ => None,
    }
}

pub(super) fn alias_time_command_from_words(
    words: &[String],
    command: CommandNode,
    keyword_was_plain_word: bool,
) -> TimeCommand {
    // rubash#1548: operand window per parse.y special_case_tokens
    // (value-based here — these words are already decoded, so a
    // quoted '-p' in the alias text is indistinguishable; the window
    // ORDER still applies: at most one -p, then at most one --, and
    // nothing after a `!`).
    let scan = crate::parser::scan_time_prefix_words(words, None);
    let prefix_words = words[1..scan.next].to_vec();
    let prefix_word_metadata = prefix_words
        .iter()
        .enumerate()
        .map(|(index, word)| WordMetadata::new(index, word.clone(), word.clone()))
        .collect::<Vec<_>>();
    TimeCommand {
        keyword: "time".to_string(),
        keyword_metadata: synthetic_keyword_metadata("time"),
        posix_format: scan.posix_format,
        inverted: scan.inverted,
        prefix_words,
        prefix_word_metadata,
        command: Box::new(command),
        keyword_was_plain_word,
    }
}

pub(super) fn alias_compound_source_words(words: &[String]) -> String {
    words
        .iter()
        .enumerate()
        .map(|(index, word)| {
            if index == 0 || alias_compound_word_is_source_safe(word) {
                word.clone()
            } else {
                shell_single_quote_assignment_value(word)
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn alias_compound_word_is_source_safe(word: &str) -> bool {
    if word.starts_with('{') && word.ends_with('}') {
        return true;
    }

    !word.is_empty() && !word.contains(char::is_whitespace) && !word.contains('\'')
}

pub(super) fn command_is_coproc_body_candidate(command: &CommandNode) -> bool {
    command.brace_group.is_some()
        || command.subshell_command.is_some()
        || command.for_command.is_some()
        || command.if_command.is_some()
        || command.loop_command.is_some()
        || command.case_command.is_some()
        || command.select_command.is_some()
        || command.coproc_command.is_some()
        || command.time_command.is_some()
        || command.function_command.is_some()
        || command.arithmetic_command.is_some()
        || command.conditional_command.is_some()
}

pub(super) fn command_is_function_body_candidate(command: &CommandNode) -> bool {
    command.brace_group.is_some()
        || command.subshell_command.is_some()
        || command.for_command.is_some()
        || command.if_command.is_some()
        || command.loop_command.is_some()
        || command.case_command.is_some()
        || command.select_command.is_some()
        || command.coproc_command.is_some()
        || command.time_command.is_some()
        || command.arithmetic_command.is_some()
        || command.conditional_command.is_some()
}
