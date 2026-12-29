use super::super::*;
use crate::lexer::{Token, TokenKind};

pub(in crate::parser) fn arithmetic_token_value(token: &Token) -> String {
    // Arithmetic parsing removes shell quotes from token values. Preserve
    // single quotes in the command expression so the evaluator can reject
    // `(( '1' ))` like Bash instead of silently treating it as 1.
    if token.raw.contains(['\'', '"']) {
        token.raw.clone()
    } else {
        token.value.clone()
    }
}

/// Verbatim source text between the arithmetic command delimiters: each
/// inner token contributes its leading whitespace plus its raw text, and
/// the whitespace before the closing delimiter completes the slice. This
/// mirrors parse.y::parse_arith_cmd, which captures the bytes between
/// `((` and `))` untouched, so trailing blanks before `))` survive into
/// arithmetic diagnostics exactly like GNU bash.
pub(in crate::parser) fn arithmetic_raw_slice(
    tokens: &[Token],
    open_end: usize,
    close_index: Option<usize>,
) -> String {
    let end = close_index.unwrap_or(tokens.len()).min(tokens.len());
    let mut raw = String::new();
    for token in &tokens[open_end.min(end)..end] {
        raw.push_str(&token.leading_ws);
        if token.kind == TokenKind::Semicolon && token.line_break {
            // GNU parse.y:3459 read_token / parse_dparen (parse.y:3517+)
            // consume the arithmetic body through parse_matched_pair across
            // physical lines, and expr.c's lexer treats '\n' as whitespace —
            // a newline inside `(( ... ))` is never a command separator.
            // The line-oriented tokenizer folds the physical line break into
            // a `;` token; restore the newline in the verbatim capture so a
            // cross-line `if (( a > maj\n|| ... ))` still evaluates and the
            // diagnostic shows the newline, not `;` (rubash#174). A literal
            // `;` (no line_break) is data and stays.
            raw.push('\n');
        } else {
            raw.push_str(&token.raw);
        }
    }
    if let Some(closer) = tokens.get(end) {
        raw.push_str(&closer.leading_ws);
    }
    raw
}

pub(in crate::parser) fn set_arithmetic_command_words(
    command: &mut CommandNode,
    expression: String,
    raw_expression: Option<String>,
) {
    let delimiters_balanced = arithmetic_delimiters_balanced(&expression);
    command.words.push("((".to_string());
    command.words.push(expression.clone());
    command.words.push("))".to_string());
    let mut arithmetic = arithmetic_command(expression);
    arithmetic.raw_expression = raw_expression.filter(|raw| !raw.is_empty());
    command.arithmetic_command = Some(Box::new(arithmetic));
    if !delimiters_balanced {
        command.insert_assignment(
            "__RUBASH_PARSE_ERROR__".to_string(),
            "unexpected EOF while looking for matching `)'".to_string(),
        );
    }
}

/// Arithmetic commands are parsed before arithmetic evaluation. Reject an
/// unmatched `(`/`)` grouping here so malformed input gets Bash's parse
/// status (2), instead of being treated as a valid command that merely
/// evaluates to an arithmetic error (status 1). Brackets are NOT part of
/// this check: GNU's P_ARITH matched-pair scan counts parens only
/// (parse.y:4970 via parse_matched_pair — a `[` inside `((...))` is plain
/// data; no P_ARRAYSUB scan runs), so `((a[b))` parses and the EVALUATOR
/// reports the operand/subscript error with status 1 (probes k1/k2,
/// rubash#390 q1: `((x=[y))` → `((: x=[y: arithmetic syntax error:
/// operand expected (error token is "[y")` rc 1).
pub(in crate::parser) fn arithmetic_delimiters_balanced(expression: &str) -> bool {
    let mut stack = Vec::new();
    let mut escaped = false;
    let mut quote = None;

    for ch in expression.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' && quote != Some('"') {
            escaped = true;
            continue;
        }
        if let Some(active) = quote {
            if ch == active {
                quote = None;
            }
            continue;
        }
        if ch == '\'' || ch == '"' {
            quote = Some(ch);
            continue;
        }

        match ch {
            '(' => stack.push(ch),
            ')' if stack.pop() != Some('(') => return false,
            _ => {}
        }
    }

    quote.is_none() && stack.is_empty()
}

pub(in crate::parser) fn arithmetic_command(expression: String) -> ArithmeticCommand {
    let operators = arithmetic_operators(&expression);
    let variables = arithmetic_variables(&expression);
    ArithmeticCommand {
        open_delimiter: "((".to_string(),
        open_delimiter_metadata: delimiter_metadata("(("),
        expression,
        raw_expression: None,
        close_delimiter: "))".to_string(),
        close_delimiter_metadata: delimiter_metadata("))"),
        variables,
        has_assignment: operators
            .iter()
            .any(|operator| is_arithmetic_assignment_operator(&operator.text)),
        has_comparison: operators
            .iter()
            .any(|operator| is_arithmetic_comparison_operator(&operator.text)),
        has_logical: operators
            .iter()
            .any(|operator| matches!(operator.text.as_str(), "&&" | "||" | "!")),
        has_update: operators
            .iter()
            .any(|operator| matches!(operator.text.as_str(), "++" | "--")),
        operators,
    }
}

pub(in crate::parser) fn delimiter_metadata(delimiter: &str) -> Box<WordMetadata> {
    Box::new(WordMetadata::new(
        0,
        delimiter.to_string(),
        delimiter.to_string(),
    ))
}

/// The arithmetic operator inventory of one expression text: the
/// longest-match operator scan the `(( ))` command metadata is
/// built with. The debugger's implicit-evaluation whitelist
/// (debugger design 7.5, WP-7) classifies `$((...))` bodies with
/// this same scan, so the checker and the command metadata can
/// never disagree about what an assignment or update operator is.
pub(crate) fn arithmetic_operators(expression: &str) -> Vec<ArithmeticOperator> {
    const OPERATORS: &[&str] = &[
        "<<=", ">>=", "**=", "++", "--", "+=", "-=", "*=", "/=", "%=", "&=", "|=", "^=", "&&",
        "||", "==", "!=", "<=", ">=", "<<", ">>", "**", "=", "<", ">", "&", "|", "^", "%", "/",
        "*", "+", "-", "!", "~", "?", ":", ",",
    ];

    let mut operators = Vec::new();
    let mut index = 0;
    while index < expression.len() {
        let rest = &expression[index..];
        if let Some(operator) = OPERATORS
            .iter()
            .find(|operator| rest.starts_with(**operator))
        {
            operators.push(ArithmeticOperator {
                text: (*operator).to_string(),
                index,
            });
            index += operator.len();
        } else {
            index += rest.chars().next().map(char::len_utf8).unwrap_or(1);
        }
    }
    operators
}

pub(in crate::parser) fn arithmetic_variables(expression: &str) -> Vec<String> {
    let chars = expression.char_indices().collect::<Vec<_>>();
    let mut variables = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let (start, ch) = chars[i];
        if !is_arithmetic_identifier_start(ch) {
            i += 1;
            continue;
        }

        let mut end = start + ch.len_utf8();
        i += 1;
        while let Some((index, next)) = chars.get(i).copied() {
            if !is_arithmetic_identifier_continue(next) {
                break;
            }
            end = index + next.len_utf8();
            i += 1;
        }

        let name = expression[start..end].to_string();
        if !variables.contains(&name) {
            variables.push(name);
        }
    }
    variables
}

fn is_arithmetic_identifier_start(ch: char) -> bool {
    ch == '_' || ch.is_ascii_alphabetic()
}

fn is_arithmetic_identifier_continue(ch: char) -> bool {
    ch == '_' || ch.is_ascii_alphanumeric()
}

pub(crate) fn is_arithmetic_assignment_operator(operator: &str) -> bool {
    matches!(
        operator,
        "=" | "+=" | "-=" | "*=" | "/=" | "%=" | "&=" | "|=" | "^=" | "<<=" | ">>=" | "**="
    )
}

pub(in crate::parser) fn is_arithmetic_comparison_operator(operator: &str) -> bool {
    matches!(operator, "==" | "!=" | "<" | ">" | "<=" | ">=")
}

pub(in crate::parser) fn finish_arithmetic_command(
    mut command: CommandNode,
    tokens: &[Token],
    mut index: usize,
) -> (CommandNode, usize) {
    collect_trailing_redirections(tokens, &mut index, &mut command);
    // Same parse-end stamp as finish_compound_command: a `(( ))'
    // command's diagnostics (and the ambient line it pins) anchor on
    // the line its parse completed — the folded token's closing line
    // when the body spans lines (rubash#3183).
    command.end_line = index
        .checked_sub(1)
        .and_then(|i| tokens.get(i))
        .map(|token| token.position.max(token.end_position))
        .or(command.line);
    match tokens.get(index).map(|token| &token.kind) {
        Some(TokenKind::Pipe) => {
            command.pipe = Some(1);
            (command, index + 1)
        }
        Some(TokenKind::PipeErr) => {
            command.pipe = Some(2);
            (command, index + 1)
        }
        Some(TokenKind::And) => {
            command.and_or = Some(true);
            (command, index + 1)
        }
        Some(TokenKind::Or) => {
            command.and_or = Some(false);
            (command, index + 1)
        }
        Some(TokenKind::Background) => {
            command.background = true;
            (command, index + 1)
        }
        Some(TokenKind::Semicolon) => (command, index + 1),
        _ => (command, index),
    }
}

pub(in crate::parser) fn finish_compound_command(
    mut command: CommandNode,
    tokens: &[Token],
    mut index: usize,
) -> (CommandNode, usize) {
    collect_trailing_redirections(tokens, &mut index, &mut command);
    // rubash#131: a syntax error inside a compound body fails the whole
    // compound in GNU's grammar; surface the inner marker on the compound
    // itself so the reader reports it at this command (see
    // support.rs propagate_subtree_parse_error).
    super::support::propagate_subtree_parse_error(&mut command);
    // GNU sets each top-level command's ambient line_number from where its
    // parse ended — the last token consumed by the command itself (closing
    // keyword or trailing redirect target), before the list terminator.
    // A token the reader finished on a later physical line than it
    // started (a folded `{ ... }' group, a body closed after a
    // continuation) ends the parse on that later line. Rebased token
    // streams (function bodies) maintain `position' under the shift
    // and leave `end_position' stale, so the stamp is the LATER of the
    // two fields (rubash#3183).
    command.end_line = index
        .checked_sub(1)
        .and_then(|i| tokens.get(i))
        .map(|token| token.position.max(token.end_position))
        .or(command.line);
    match tokens.get(index).map(|token| &token.kind) {
        Some(TokenKind::Pipe) => {
            command.pipe = Some(1);
            (command, index + 1)
        }
        Some(TokenKind::PipeErr) => {
            command.pipe = Some(2);
            (command, index + 1)
        }
        Some(TokenKind::And) => {
            command.and_or = Some(true);
            (command, index + 1)
        }
        Some(TokenKind::Or) => {
            command.and_or = Some(false);
            (command, index + 1)
        }
        Some(TokenKind::Background) => {
            command.background = true;
            (command, index + 1)
        }
        Some(TokenKind::Semicolon) => (command, index + 1),
        _ => (command, index),
    }
}

pub(in crate::parser) fn arithmetic_combined_operator(
    token: &Token,
    next: Option<&Token>,
) -> Option<String> {
    let op = token.value.as_str();
    if !matches!(op, ">" | "<" | "!" | "&" | "|" | "<<" | ">>") {
        return None;
    }

    let next = next?;
    if next.value == "=" {
        return Some(format!("{op}="));
    }

    next.value
        .strip_prefix('=')
        .map(|rhs| format!("{op}={rhs}"))
}
