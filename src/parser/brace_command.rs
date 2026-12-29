use super::parse_loop::unclosed_brace_eof_node;
use super::*;
use crate::lexer::{Token, TokenKind};

pub(super) fn parse_brace_group_command(
    tokens: &[Token],
    start: usize,
    source: Option<&std::rc::Rc<str>>,
    source_line_offset: usize,
) -> Option<(CommandNode, usize)> {
    let token = tokens.get(start)?;
    if token.kind == TokenKind::Keyword
        && token.value.starts_with('{')
        && token.value.ends_with('}')
        && token.value.len() >= 2
    {
        let inner_source = token.value.trim_start_matches('{').trim_end_matches('}');
        // GNU parse.y:1196 group_command: `'{' compound_list '}'` —
        // compound_list must end in a completed command (parse.y:1262-1279:
        // `list1 '\n' | '&' | ';'`, or a closed compound). The cheap tail
        // checks replicate brace_group_source_has_completed_command's
        // prefix; anything else asks the already-tokenized body's last
        // token (rubash#176: the old gate re-tokenized the whole body per
        // nesting level — and recursed into every folded child — making a
        // depth-D single-line chain O(D²·N); a folded child group is itself
        // a completed compound command, and its own recursive parse below
        // enforces its body's completion at its own level, exactly where
        // GNU's grammar checks it).
        // rubash#131: the body re-parse uses the gate of the pass that
        // folded this group (Token::extglob_gate), not the current global
        // (a later line's `shopt' may have flipped it after this line was
        // read; GNU gates at read time, parse.y:5466).
        let saved_extglob = crate::lexer::parse_extended_glob();
        crate::lexer::set_parse_extended_glob(token.extglob_gate);
        // rubash#1544: the body re-lex uses the mode of the pass that
        // folded this group (Token::posix_gate), locked for the whole
        // body — a `set -o posix` inside the group must not flip the
        // group's own later lines (GNU reads the whole
        // complete_command first, parse.y read_command).
        let body_tokens = crate::lexer::tokenize_locked_body_with_initial_posix_and_line(
            inner_source,
            token.posix_gate,
            token.position,
        );
        crate::lexer::set_parse_extended_glob(saved_extglob);
        let inner_tail = inner_source.trim_end_matches([' ', '\t']);
        // GNU parse.y:1264-1290 list grammar: after a completed `list1' only
        // `;' / `&' / a newline may follow before `}'. A body whose last
        // significant token is a dangling connector (`{ x &&\n}') is NOT
        // terminated — in GNU the `}' token then arrives where the grammar
        // demands a pipeline, so the yacc error names `}' (verified vs WSL
        // GNU 5.3.0: `{ x &&\n}` -> line 2 `syntax error near unexpected
        // token `}'' echoing `}').
        let tail_dangles = body_tokens.last().is_some_and(|last| {
            matches!(
                last.kind,
                TokenKind::And | TokenKind::Or | TokenKind::Pipe | TokenKind::PipeErr
            )
        });
        // GNU parse.y:1196 `group_command: '{' compound_list '}'`: the
        // body must hold at least one COMMAND — comments are reader noise
        // and line breaks are separators, so a body whose tokens are all
        // line-break separators (comment-only or empty, the trailing `\n'
        // included by the fold) is NOT a list (`{ \n # c \n }` ->
        // `syntax error near unexpected token `}'' at the `}' line,
        // rubash#327).
        let body_has_command = body_tokens
            .iter()
            .any(|token| !(token.kind == TokenKind::Semicolon && token.line_break));
        let completed = if inner_tail.is_empty() || tail_dangles || !body_has_command {
            false
        } else if inner_tail.ends_with(';') || inner_tail.ends_with('\n') {
            true
        } else {
            body_tokens
                .last()
                .is_some_and(token_completes_brace_group_command)
        };
        // The folded body slice ends immediately before a real '}'.
        // An unfinished compound there sees that token, not EOF
        // (GNU parse.y:6833 report_syntax_error, group_command:1196).
        let body = if completed {
            super::parse_loop::parse_body_with_diagnostics(&body_tokens, source, source_line_offset)
        } else {
            Vec::new()
        };
        if !completed
            || body.last().is_some_and(|cmd| {
                cmd.has_assignment(super::parse_error_view::KEY_PARSE_ERROR_EOF_COMPOUND)
            })
        {
            let mut command = CommandNode::new();
            // GNU parse.y:1264-1290 compound_list — the group body's last
            // command must be terminated. GNU reports the yacc error at the
            // closing `}' token (`{ x && }' -> `syntax error near unexpected
            // token `}'' at the `}' line) and print_offending_line
            // (parse.y:6813-6826) echoes that physical input line verbatim —
            // rubash#285: no echo at all used to print. The folded token
            // spans to its final `}', so the closing line is the open brace's
            // line plus the newlines before that `}'.
            let close_line = token.position
                + token.raw[..token.raw.rfind('}').unwrap_or(0)]
                    .matches('\n')
                    .count();
            command.line = Some(close_line);
            command.insert_assignment(
                "__RUBASH_PARSE_ERROR__".to_string(),
                "unexpected token `}'".to_string(),
            );
            let source_line = source.and_then(|text| {
                close_line
                    .checked_sub(source_line_offset)
                    .and_then(|line_in_text| {
                        super::parse_loop::source_line_by_number(text, line_in_text)
                    })
            });
            if let Some(line) = source_line {
                command.insert_assignment("__RUBASH_PARSE_SOURCE__".to_string(), line);
            }
            return Some((command, start + 1));
        }
        // GNU parse.y keeps the in-place line counter: body commands inside
        // a collapsed `{ ...; }` token report real script lines. Pass the
        // inner source untrimmed so the tokenizer's newline counting keeps
        // positions anchored at the `{` token's line — trimming leading
        // newlines here would shift every body command up.
        let mut command = CommandNode::new();
        command.line = Some(token.position);
        command.brace_group = Some(Box::new(BraceGroupCommand {
            open_delimiter: "{".to_string(),
            open_delimiter_metadata: delimiter_metadata("{"),
            close_delimiter: "}".to_string(),
            close_delimiter_metadata: delimiter_metadata("}"),
            body,
        }));
        return Some(finish_compound_command(command, tokens, start + 1));
    }

    // GNU parse.y:6890-6901: an unclosed `{` at EOF reports
    // "unexpected end of file from `X' command on line N". The collapsed
    // `{ ...` keyword token exists only when the group swallowed the rest
    // of the input, so a `{`-prefixed value with no closing `}` is always
    // unterminated.
    if token.kind == TokenKind::Keyword
        && token.value.starts_with('{')
        && token.value.trim() != "{"
        && !token.value.trim_end().ends_with('}')
    {
        let command =
            unclosed_brace_eof_node(tokens, start, source.map(|s| &**s), source_line_offset);
        return Some((command, tokens.len()));
    }

    if !is_keyword(tokens, start, "{") {
        return None;
    }

    let Some(i) = matching_brace_group_end(tokens, start) else {
        let command =
            unclosed_brace_eof_node(tokens, start, source.map(|s| &**s), source_line_offset);
        return Some((command, tokens.len()));
    };

    // GNU parse.y:1196 `group_command: '{' compound_list '}'` — the body
    // must contain a command list; a comment-only or empty body is a
    // syntax error at the `}' token (`{ <newline> # c <newline> }` ->
    // `syntax error near unexpected token `}'' at the `}' line,
    // print_offending_line echoes it — rubash#327; comments are reader
    // noise and line breaks are separators, so a slice of nothing but
    // line-break separators carries no command).
    if tokens[start + 1..i]
        .iter()
        .all(|token| token.kind == TokenKind::Semicolon && token.line_break)
    {
        let mut command = CommandNode::new();
        command.line = tokens.get(i).map(|token| token.position);
        command.logical_line = tokens.get(i).map(|token| token.logical_line);
        command.insert_assignment(
            "__RUBASH_PARSE_ERROR__".to_string(),
            "unexpected token `}'".to_string(),
        );
        let close_line = tokens.get(i).map_or(1, |token| token.position);
        let source_line = source.and_then(|text| {
            close_line
                .checked_sub(source_line_offset)
                .and_then(|line_in_text| {
                    super::parse_loop::source_line_by_number(text, line_in_text)
                })
        });
        if let Some(line) = source_line {
            command.insert_assignment("__RUBASH_PARSE_SOURCE__".to_string(), line);
        }
        return Some((command, i + 1));
    }

    let mut command = CommandNode::new();
    command.line = tokens.get(start).map(|token| token.position);
    command.logical_line = tokens.get(start).map(|token| token.logical_line);
    command.brace_group = Some(Box::new(BraceGroupCommand {
        open_delimiter: "{".to_string(),
        open_delimiter_metadata: token_metadata(&tokens[start]),
        close_delimiter: "}".to_string(),
        close_delimiter_metadata: token_metadata(&tokens[i]),
        body: super::parse_loop::parse_body_with_diagnostics(
            &tokens[start + 1..i],
            source,
            source_line_offset,
        ),
    }));
    Some(finish_compound_command(command, tokens, i + 1))
}

fn token_metadata(token: &Token) -> Box<WordMetadata> {
    Box::new(build_word_metadata(0, &token.value, &token.raw))
}

fn delimiter_metadata(delimiter: &str) -> Box<WordMetadata> {
    Box::new(build_word_metadata(0, delimiter, delimiter))
}
