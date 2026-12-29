use super::super::*;
use super::synthetic_keyword_metadata;

pub(in super::super) fn alias_source_compound_end_word(source: &str) -> Option<&'static str> {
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

pub(in super::super) fn alias_reparse_command_source(command: &CommandNode) -> String {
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

pub(in super::super) fn source_has_matching_compound_end(source: &str) -> bool {
    let tokens = crate::lexer::tokenize(source);
    let Some(first_index) = tokens
        .iter()
        .position(|token| token.kind != crate::lexer::TokenKind::Semicolon)
    else {
        return false;
    };
    source_tokens_have_matching_compound_end(&tokens, first_index)
}

pub(super) fn source_has_matching_time_compound_end(source: &str) -> bool {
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

pub(in super::super) fn alias_function_source_starts_compound_body(source: &str) -> bool {
    let tokens = crate::lexer::tokenize(source);
    let Some(body_index) = alias_function_body_token_index(&tokens) else {
        return false;
    };
    tokens
        .get(body_index)
        .and_then(|token| compound_end_word_for(token.value.as_str()))
        .is_some()
}

pub(in super::super) fn source_has_matching_function_compound_body_end(source: &str) -> bool {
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

pub(in super::super) fn alias_time_command_from_words(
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

pub(in super::super) fn alias_compound_source_words(words: &[String]) -> String {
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

pub(in super::super) fn command_is_coproc_body_candidate(command: &CommandNode) -> bool {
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

pub(in super::super) fn command_is_function_body_candidate(command: &CommandNode) -> bool {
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
