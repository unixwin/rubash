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

#[path = "helpers/compound_end.rs"]
mod compound_end;
use compound_end::source_has_matching_time_compound_end;
pub(super) use compound_end::{
    alias_compound_source_words, alias_function_source_starts_compound_body,
    alias_reparse_command_source, alias_source_compound_end_word, alias_time_command_from_words,
    command_is_coproc_body_candidate, command_is_function_body_candidate,
    source_has_matching_compound_end, source_has_matching_function_compound_body_end,
};
