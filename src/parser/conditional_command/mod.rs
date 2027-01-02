use super::*;
use crate::lexer::{Token, TokenKind};

mod args_expr;
mod cond_cursor;
mod diagnostics;
pub(super) use args_expr::conditional_eof_error_command;
use args_expr::{
    conditional_end_and_args, conditional_expression, is_conditional_binary_operator,
    is_conditional_unary_operator, token_metadata, CondArg,
};
use cond_cursor::*;
use diagnostics::*;

pub(super) fn parse_conditional_command(
    tokens: &[Token],
    start: usize,
    diagnostic_text: Option<&std::rc::Rc<str>>,
    source_line_offset: usize,
) -> Option<(CommandNode, usize)> {
    if tokens.get(start)?.value != "[[" {
        return None;
    }

    let (end, merged_args) = conditional_end_and_args(tokens, start)?;
    let arg_parts: Vec<(String, String)> = merged_args
        .iter()
        .map(|(value, raw, _, _)| (value.clone(), raw.clone()))
        .collect();
    let args = arg_parts
        .iter()
        .map(|(arg, _)| arg.clone())
        .collect::<Vec<_>>();
    let arg_metadata = arg_parts
        .iter()
        .enumerate()
        .map(|(index, (arg, raw))| build_word_metadata(index, arg, raw))
        .collect::<Vec<_>>();
    let expression_arg_parts = if merged_args.last().is_some_and(|(arg, _, _, _)| arg == "]]") {
        &merged_args[..merged_args.len() - 1]
    } else {
        merged_args.as_slice()
    };
    let expression_args: Vec<(String, String)> = expression_arg_parts
        .iter()
        .map(|(value, raw, _, _)| (value.clone(), raw.clone()))
        .collect();
    let expression = conditional_expression(&expression_args);

    let mut command = CommandNode::new();
    command.line = tokens.get(start).map(|token| token.position);
    command.logical_line = tokens.get(start).map(|token| token.logical_line);
    if let Some((spec, echo_line)) = conditional_syntax_error_spec(
        &merged_args,
        true,
        &|| stream_eof_line(tokens, diagnostic_text, source_line_offset),
        cond_follower_text(tokens, end),
        diagnostic_text,
        source_line_offset,
    ) {
        command.insert_assignment("__RUBASH_PARSE_ERROR_COND__".to_string(), spec);
        if let Some(source) = conditional_offending_line(
            tokens,
            start,
            end,
            echo_line,
            diagnostic_text,
            source_line_offset,
        ) {
            command.insert_assignment("__RUBASH_PARSE_SOURCE__".to_string(), source);
        }
    }
    command.words.push("[[".to_string());
    command.words.extend(args.clone());
    command.conditional_command = Some(Box::new(ConditionalCommand {
        open_delimiter: tokens[start].value.clone(),
        open_delimiter_metadata: token_metadata(&tokens[start]),
        args,
        arg_metadata,
        close_delimiter: tokens[end].value.clone(),
        close_delimiter_metadata: token_metadata(&tokens[end]),
        expression,
        // rubash#3428 / rubash#4092: GNU's cond path stamps Cond->line on
        // the `]]` token in the READER's numbering — a backslash-newline
        // continuation inside `[[ ... ]]` does not advance it (unlike the
        // arith `(( ))` family, whose #3406 completion line counts the
        // continuation's physical line). Store it on `ConditionalCommand::line`
        // (mirrors GNU `Cond->line` in execute_cmd.c:419-420) rather than
        // overwriting `command.end_line`, so `command.end_line` keeps the
        // parse-end ambient line after any trailing redirections.
        line: tokens.get(end).map(|token| token.logical_line),
    }));

    let (command, next) = finish_compound_command(command, tokens, end + 1);
    Some((command, next))
}

/// parse.y cond_term/cond_and/cond_or (5038-5246) + cond_error (5013-5029)
/// + report_syntax_error (6833-6900): run GNU's recursive-descent
///   conditional grammar over the collected arguments and encode the exact
///   diagnostic sequence GNU prints for `[[` syntax errors.
///
/// Marker spec for `__RUBASH_PARSE_ERROR_COND__` (PARSE_ERROR_FIELD_SEP):
///   `near` SEP near_token SEP near_line SEP (msg_line SOH msg)*
///   `eof`  SEP open_line  SEP eof_line  SEP (msg_line SOH msg)*
/// `near` prints each message, then `syntax error near `tok'` and echoes the
/// offending source line. `eof` prints each message, then
/// `syntax error: unexpected end of file from `[[' command on line N`.
/// The line GNU reports for an EOF discovered while scanning to the
/// end of the input: parse_matched_pair consumes raw text up to EOF,
/// so the report lands one past the last newline of the whole stream
/// (parse.y:5223-5227 at the EOF line). Falls back to the last token's
/// line + 1 when the source text is unavailable — the same fallback
/// shape conditional_eof_error_command already uses.
fn stream_eof_line(
    tokens: &[Token],
    diagnostic_text: Option<&std::rc::Rc<str>>,
    source_line_offset: usize,
) -> usize {
    if let Some(text) = diagnostic_text {
        // The text is this parse input's own source; its lines are
        // numbered from source_line_offset (token positions carry the
        // same offset), so the EOF line is offset + newlines + 1 — plus
        // one more when the final line is unterminated: GNU's reader
        // completes that line at EOF, so its EOF diagnostics (the
        // parse.y:5223-5227 report among them) land one past it either
        // way (`bash -c '[[ abc =~ ([a-z]]]'` reports line 2, as does
        // the same text as a file with or without a trailing newline).
        let unterminated_tail = !text.is_empty() && !text.ends_with('\n');
        return text.matches('\n').count()
            + 1
            + usize::from(unterminated_tail)
            + source_line_offset;
    }
    tokens.last().map(|token| token.position + 1).unwrap_or(1)
}

/// The source text of the token that follows the closing `]]' when it
/// is glued to it (no leading whitespace) and is an operator: GNU's
/// follow-on yyerror (parse.y:6727) runs error_token_from_text with the
/// reader index sitting after that lookahead token, so the backward
/// walk runs over the follower's text too — a glued `;' is the report,
/// a glued `&&' reports its break character `&', a glued `>' reports
/// the whole `]]>' run. A spaced follower starts a fresh token run and
/// the report stays the `]]' (rubash#2750). `>>' is capped to its first
/// character: GNU's reader index for the append operator sits after
/// the first `>' (`[[ a == ]]>>f' reports `]]>', like the single-`>'
/// form).
fn cond_follower_text(tokens: &[Token], end: usize) -> Option<String> {
    let follower = tokens.get(end + 1)?;
    if !follower.leading_ws.is_empty() || follower.line_break {
        return None;
    }
    let operator = matches!(
        follower.kind,
        TokenKind::Semicolon
            | TokenKind::And
            | TokenKind::Or
            | TokenKind::Pipe
            | TokenKind::PipeErr
            | TokenKind::Background
            | TokenKind::RedirectOut
            | TokenKind::RedirectIn
            | TokenKind::Append
            | TokenKind::RedirectErr
            | TokenKind::RedirectErrAppend
            | TokenKind::HereDoc
            | TokenKind::HereString
    ) || (follower.kind == TokenKind::Keyword
        && matches!(follower.value.as_str(), "(" | ")"))
        // Case-clause terminators lex as words in this position but
        // are operators to the reader: `[[ a == ]];;' reports the
        // follow-on `;' exactly like a glued separator.
        || (follower.kind == TokenKind::Word
            && matches!(follower.raw.as_str(), ";;" | ";&" | ";;;&"));
    if !operator {
        return None;
    }
    // Redirect followers contribute only their FIRST character to
    // the follow-on walk: GNU's reader position when the conditional
    // parser trips is just past the operator's first byte, so
    // `==]]>&f' walks to `==]]>' and `==]]<<<x' to `==]]<', exactly
    // like the `>>' → `>' cap (rubash#2750).
    if matches!(
        follower.kind,
        TokenKind::RedirectOut
            | TokenKind::RedirectIn
            | TokenKind::Append
            | TokenKind::RedirectErr
            | TokenKind::RedirectErrAppend
            | TokenKind::HereDoc
            | TokenKind::HereString
    ) {
        return Some(follower.raw.chars().take(1).collect());
    }
    Some(follower.raw.clone())
}

pub(super) fn conditional_syntax_error_spec(
    args: &[CondArg],
    closed: bool,
    stream_eof_line: &dyn Fn() -> usize,
    follower: Option<String>,
    diagnostic_text: Option<&std::rc::Rc<str>>,
    source_line_offset: usize,
) -> Option<(String, Option<usize>)> {
    let open_line = args.first().map(|(_, _, _, line)| *line).unwrap_or(1);
    let mut cursor = CondCursor {
        args,
        index: 0,
        closed,
        stream_eof_line,
        newline_consumed_for: None,
        virtual_newline_seen: false,
        bang_term_position: true,
    };
    let fail = match cond_or(&mut cursor) {
        Err(fail) => fail,
        Ok(()) => match cursor.peek_skip_newlines() {
            // cond_token == COND_END after a clean cond_expr: no error.
            (CondTok::End, _, _, _) => return None,
            // cond_error EOF branch (parse.y:5018): reported at cond_lineno.
            (CondTok::Eof, _, _, _) => CondFail {
                messages: vec![(
                    open_line,
                    "unexpected EOF while looking for `]]'".to_string(),
                )],
                offending: CondOffending::Eof,
            },
            // cond_error token branch (parse.y:5020-5027): reported at
            // cond_lineno, the `[[` line.
            (tok, _, index, anchor) => CondFail {
                messages: vec![(
                    open_line,
                    format!(
                        "syntax error in conditional expression: unexpected token `{}'",
                        cond_offending_text(&cursor, &tok, index)
                    ),
                )],
                offending: CondOffending::of(&tok, index, anchor),
            },
        },
    };
    // Only a real collected argument can be the token GNU's reader had
    // just consumed when report_syntax_error ran; virtual/EOF offenders
    // anchor on a token boundary of their own and get no source char.
    let source_extra = match (&fail.offending, diagnostic_text) {
        (CondOffending::Index(index), Some(text)) => {
            source_char_after_arg(args, *index, text, source_line_offset)
        }
        _ => None,
    };
    // rubash#3227: a virtual-newline offender's near token comes from
    // the raw line, not the collected args (see
    // virtual_newline_source_near); the args-only walk stays the
    // fallback when the source text is unavailable.
    let source_near = match (&fail.offending, diagnostic_text) {
        (CondOffending::VirtualNewline(anchor), Some(text)) => {
            virtual_newline_source_near(args, *anchor, text, source_line_offset)
        }
        _ => None,
    };
    Some(fail.encode(
        args,
        follower.as_deref(),
        source_extra,
        source_near.as_deref(),
    ))
}

/// The line of the `\n' token GNU's cond reader reports: a newline ending
/// line N is still line N (parser_error uses line_number before the
/// increment), so it is the following argument's line minus the newlines in
/// its leading whitespace.
fn newline_line(args: &[CondArg], anchor: usize) -> usize {
    args.get(anchor).map_or_else(
        || args.last().map(|a| a.3).unwrap_or(1),
        |(_, _, ws, line)| line.saturating_sub(ws.matches('\n').count()),
    )
}

/// The token that tripped the parser. `Index(n)` is a real collected
/// argument; `VirtualNewline(anchor)` is the `\n' GNU's reader returns in
/// operand slots — either a real newline before `args[anchor]` or the
/// end-of-input newline (anchor == args.len()); `Eof` is true end-of-input
/// (after the virtual newline is skipped); `End` is the `]]` closer itself.
enum CondOffending {
    Index(usize),
    VirtualNewline(usize),
    Eof,
    /// The `]]' closer itself: the index of the collected `]]'
    /// argument when it is a real argument, None for the virtual
    /// end-of-arguments closer.
    End(Option<usize>),
    /// A pre-shaped near token (rubash#1353's IO_NUMBER form): the text
    /// is the exact `syntax error near' payload and the index names the
    /// argument whose line the report uses.
    Fixed(String, usize),
    /// parse_matched_pair's EOF inside the `=~` regex word: the specific
    /// messages carry everything and PST_NOERROR suppresses the
    /// report_syntax_error tail — messages only, no echo, no `from [[` line.
    BareEof,
}

impl CondOffending {
    fn of(tok: &CondTok, index: Option<usize>, anchor: usize) -> Self {
        match tok {
            CondTok::Eof => CondOffending::Eof,
            CondTok::Newline => CondOffending::VirtualNewline(anchor),
            CondTok::End => CondOffending::End(index),
            _ => CondOffending::Index(index.unwrap_or(0)),
        }
    }
}

struct CondFail {
    messages: Vec<(usize, String)>,
    offending: CondOffending,
}

impl CondFail {
    /// Returns (spec, echo_line): echo_line is the offending input line GNU
    /// prints via print_offending_line (parse.y:6814) — None for the EOF
    /// shape, which echoes nothing.
    fn encode(
        self,
        args: &[CondArg],
        follower: Option<&str>,
        source_extra: Option<char>,
        source_near: Option<&str>,
    ) -> (String, Option<usize>) {
        let sep = crate::executor::markers::PARSE_ERROR_FIELD_SEP;
        let last_line = args.last().map(|(_, _, _, line)| *line).unwrap_or(1);
        let open_line = args.first().map(|(_, _, _, line)| *line).unwrap_or(1);
        if matches!(self.offending, CondOffending::Eof) {
            // EOF shape (report_syntax_error EOF_Reached + compoundcmd_top,
            // parse.y:6884-6901): specific messages, then the
            // `unexpected end of file' tail naming the `[[` line.
            let eof_line = last_line + 1;
            let mut spec = format!("eof{sep}{open_line}{sep}{eof_line}");
            for (line, msg) in &self.messages {
                spec.push(sep);
                spec.push_str(&format!("{line}\u{1}{msg}"));
            }
            return (spec, None);
        }
        if matches!(self.offending, CondOffending::BareEof) {
            // PST_NOERROR shape (parse.y:3914 + 6724-6726): parse_matched_
            // pair already reported inside the word read, so yyerror prints
            // nothing — the carried messages are the whole diagnostic.
            let eof_line = last_line + 1;
            let mut spec = format!("bare{sep}{open_line}{sep}{eof_line}");
            for (line, msg) in &self.messages {
                spec.push(sep);
                spec.push_str(&format!("{line}\u{1}{msg}"));
            }
            return (spec, None);
        }
        // Near shape: error_token_from_text (parse.y:6772) reports the
        // offending token text; when the offender is virtual (newline or
        // `]]`) it falls back to the last real token before it — `(x'
        // reports `(x' because `(' is not a break character, and `x\n]]'
        // reports `x' not `]]'.
        // rubash#2750: when the offender is the closing `]]' or the
        // final collected argument, GNU's reader had already consumed
        // the glued operator token that follows the conditional as its
        // lookahead, and error_token_from_text (parse.y:6772-6808)
        // walks back over that follower's text too — the walk over
        // (arguments + follower) reproduces the report for every
        // operator shape (`;' alone, `&' for `&&', the whole `]]>' run
        // for a glued redirect).
        let follower_walk = |index: usize| -> Option<String> {
            let follower = follower?;
            if index != args.len().saturating_sub(1) {
                return None;
            }
            let mut text: String = args
                .iter()
                .flat_map(|(_, raw, ws, _)| [ws.as_str(), raw.as_str()])
                .collect();
            text.push_str(follower);
            Some(walk_back_over_text(&text))
        };
        let (near, near_line, echo_line) = match &self.offending {
            CondOffending::Index(index) => (
                glued_break_near(args, *index)
                    .or_else(|| follower_walk(*index))
                    .or_else(|| {
                        // A bare `&&'/`||' offender reports its first
                        // character alone: the backward walk stops ON
                        // the token's own break character (parse.y:
                        // 6787-6793), where walk_back_near_token's
                        // fragment logic would keep both characters
                        // (rubash#2750: `[[ && a]]' names `&').
                        let op = match args[*index].1.as_str() {
                            "&&" => '&',
                            "||" => '|',
                            _ => return None,
                        };
                        // One further character is at the reader index
                        // when it is glued (parse.y:6787-6789): `&&b'
                        // reports `&b'; a glued `|' is itself the break.
                        let next = args
                            .get(*index + 1)
                            .filter(|next| next.2.is_empty())
                            .and_then(|next| next.1.chars().next());
                        Some(match next {
                            Some('|') => "|".to_string(),
                            Some(c) if c != '&' => format!("{op}{c}"),
                            _ => op.to_string(),
                        })
                    })
                    .unwrap_or_else(|| walk_back_near_token(args, *index, source_extra)),
                args[*index].3,
                args[*index].3,
            ),
            CondOffending::Fixed(text, index) => (text.clone(), args[*index].3, args[*index].3),
            CondOffending::End(end_index) => {
                // GNU's reader stopped AT the offending `]]', so the
                // near report uses that argument's own line — an
                // unclosed collect that swallowed later lines' tokens
                // (rubash#1554's two-line form) still reports the
                // closer's line, not the last argument's.
                let end_line = end_index
                    .and_then(|index| args.get(index))
                    .map_or(last_line, |arg| arg.3);
                let near = end_index
                    .and_then(|index| glued_break_near(args, index))
                    .or_else(|| follower_walk(end_index.unwrap_or(args.len().saturating_sub(1))))
                    .unwrap_or_else(|| end_near_token(args));
                (near, end_line, end_line)
            }
            CondOffending::VirtualNewline(anchor) => {
                let last = (*anchor).min(args.len()).saturating_sub(1);
                (
                    // rubash#3227: when the raw line carries the near
                    // token (a `#` comment swallowed it before
                    // tokenization), prefer it over the args-only walk
                    // — the walk below can only see collected fragments.
                    source_near
                        .map(str::to_string)
                        .unwrap_or_else(|| walk_back_near_token(args, last, None)),
                    newline_line(args, *anchor),
                    newline_line(args, *anchor),
                )
            }
            // Unreachable — Eof encodes the `eof' shape above.
            CondOffending::Eof => (
                walk_back_near_token(args, args.len().saturating_sub(1), None),
                last_line,
                last_line,
            ),
            // Unreachable — BareEof encodes the `bare' shape above.
            CondOffending::BareEof => (
                walk_back_near_token(args, args.len().saturating_sub(1), None),
                last_line,
                last_line,
            ),
        };
        let mut spec = format!("near{sep}{near}{sep}{near_line}");
        for (line, msg) in &self.messages {
            spec.push(sep);
            spec.push_str(&format!("{line}\u{1}{msg}"));
        }
        (spec, Some(echo_line))
    }
}
