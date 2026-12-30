use super::*;
use crate::lexer::{Token, TokenKind};

mod args_expr;
pub(super) use args_expr::conditional_eof_error_command;
use args_expr::{
    conditional_end_and_args, conditional_expression, is_conditional_binary_operator,
    is_conditional_unary_operator, token_metadata, CondArg,
};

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

/// parse.y:5443-5460 read_token_word PST_REGEXP: the first unescaped `(' in
/// the regex word opens parse_matched_pair (`(',`)') — when its group never
/// closes, the scan dies at EOF. Returns the line that `(' sits on (the
/// scan's start_lineno, parse.y:3901), or None when every unescaped group
/// closes. A backslash escapes the next character (LEX_PASSNEXT,
/// parse.y:3965-3984), so `\(` never opens a pair.
fn unclosed_regex_paren_line(word: &str, base_line: usize) -> Option<usize> {
    let mut depth = 0isize;
    let mut open_line = base_line;
    let mut line = base_line;
    let mut escaped = false;
    for ch in word.chars() {
        if ch == '\n' {
            line += 1;
        }
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '(' => {
                if depth == 0 {
                    open_line = line;
                }
                depth += 1;
            }
            ')' => depth -= 1,
            _ => {}
        }
    }
    (depth > 0).then_some(open_line)
}

/// The same parse_matched_pair scan as `unclosed_regex_paren_line`, run
/// over a merged RHS argument's RAW text (rubash#1290 residual). The scan
/// GNU runs is over the raw input stream (parse.y:3901-3912): a backslash
/// protects the next character (LEX_PASSNEXT, parse.y:3965-3984), and a
/// quote character inside the scan is consumed as a nested matched pair
/// whose contents never count toward the paren depth (parse.y:4040-4051)
/// — which is also why a paren inside a quoted PREFIX of the raw form
/// (`a"(b"c') never opens a pair: shellquote has already consumed it
/// before the `(' special case (parse.y:5417). An unterminated quote
/// inside the scan swallows the rest of the text here; GNU would recurse
/// and report the quote's own EOF instead — a boundary this helper does
/// not model (the paren is still unclosed, only the wording differs).
fn unclosed_regex_paren_line_in_raw(raw: &str, base_line: usize) -> Option<usize> {
    let mut depth = 0isize;
    let mut open_line = base_line;
    let mut line = base_line;
    let mut escaped = false;
    let mut quote: Option<char> = None;
    // Whether the open '...' quote is the $'...' ANSI form, whose
    // backslashes escape (P_ALLOWESC, parse.y:3990-3996); a plain '...'
    // treats a backslash as a literal character.
    let mut quote_dollar_single = false;
    let mut prev = '\0';
    for ch in raw.chars() {
        if ch == '\n' {
            line += 1;
        }
        match quote {
            Some('\'') => {
                if escaped {
                    escaped = false;
                } else if ch == '\\' && quote_dollar_single {
                    escaped = true;
                } else if ch == '\'' {
                    quote = None;
                }
            }
            Some(q) => {
                if escaped {
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == q {
                    quote = None;
                }
            }
            None => {
                if escaped {
                    escaped = false;
                } else {
                    match ch {
                        '\\' => escaped = true,
                        '\'' | '"' | '`' => {
                            quote_dollar_single = ch == '\'' && prev == '$';
                            quote = Some(ch);
                        }
                        '(' => {
                            if depth == 0 {
                                open_line = line;
                            }
                            depth += 1;
                        }
                        ')' => depth -= 1,
                        _ => {}
                    }
                }
            }
        }
        prev = ch;
    }
    (depth > 0).then_some(open_line)
}

/// parse.y:5466-5489 read_token_word under PST_EXTPAT (`==` / `!=` /
/// `=`): the pattern word is read with the extglob group machinery
/// armed, so a PATTERN_CHAR (`@ * + ? !`, syntax.h:90-92) directly
/// before `(` hands the group to parse_matched_pair — when the group
/// never closes, the scan dies at EOF. Returns the line the group's
/// `(` sits on, or None when every group closes. The value form (the
/// word was one unquoted fragment): only backslash escapes state; a
/// `(` counts only as a PATTERN_CHAR tail at depth 0 — inside a group
/// every paren nests, exactly as parse_matched_pair counts.
fn unclosed_pattern_group_line(word: &str, base_line: usize) -> Option<usize> {
    let mut depth = 0isize;
    let mut open_line = base_line;
    let mut line = base_line;
    let mut escaped = false;
    let mut prev_op = false;
    for ch in word.chars() {
        if ch == '\n' {
            line += 1;
        }
        if escaped {
            escaped = false;
            prev_op = false;
            continue;
        }
        match ch {
            '\\' => {
                escaped = true;
                prev_op = false;
            }
            '(' => {
                if depth == 0 {
                    if prev_op {
                        open_line = line;
                        depth = 1;
                    }
                } else {
                    depth += 1;
                }
                prev_op = false;
            }
            ')' => {
                if depth > 0 {
                    depth -= 1;
                }
                prev_op = false;
            }
            '@' | '*' | '+' | '?' | '!' => prev_op = true,
            _ => prev_op = false,
        }
    }
    (depth > 0).then_some(open_line)
}

/// The same group scan over a merged RHS argument's RAW text
/// (rubash#3229, mirroring `unclosed_regex_paren_line_in_raw`): quote
/// characters are consumed as nested matched pairs whose contents
/// never supply a PATTERN_CHAR (parse.y:4040-4051), so a quoted or
/// escaped operator never opens a group.
fn unclosed_pattern_group_line_in_raw(raw: &str, base_line: usize) -> Option<usize> {
    let mut depth = 0isize;
    let mut open_line = base_line;
    let mut line = base_line;
    let mut escaped = false;
    let mut quote: Option<char> = None;
    let mut quote_dollar_single = false;
    let mut prev_op = false;
    let mut prev = '\0';
    for ch in raw.chars() {
        if ch == '\n' {
            line += 1;
        }
        match quote {
            Some('\'') => {
                if escaped {
                    escaped = false;
                } else if ch == '\\' && quote_dollar_single {
                    escaped = true;
                } else if ch == '\'' {
                    quote = None;
                }
                prev_op = false;
            }
            Some(q) => {
                if escaped {
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == q {
                    quote = None;
                }
                prev_op = false;
            }
            None => {
                if escaped {
                    escaped = false;
                    prev_op = false;
                } else {
                    match ch {
                        '\\' => {
                            escaped = true;
                            prev_op = false;
                        }
                        '\'' | '"' | '`' => {
                            quote_dollar_single = ch == '\'' && prev == '$';
                            quote = Some(ch);
                            prev_op = false;
                        }
                        '(' => {
                            if depth == 0 {
                                if prev_op {
                                    open_line = line;
                                    depth = 1;
                                }
                            } else {
                                depth += 1;
                            }
                            prev_op = false;
                        }
                        ')' => {
                            if depth > 0 {
                                depth -= 1;
                            }
                            prev_op = false;
                        }
                        '@' | '*' | '+' | '?' | '!' => prev_op = true,
                        _ => prev_op = false,
                    }
                }
            }
        }
        prev = ch;
    }
    (depth > 0).then_some(open_line)
}

/// The character at GNU's reader index immediately after the collected
/// argument at `index`, when that character never reached the argument
/// list. A token-initial `#' comments out the rest of the physical line
/// in rubash's lexer (scanner.rs, on parse.y:3630-3643), so a fragment
/// glued to the offending token can vanish entirely (`[[ a == (#i)bar ]]'
/// collects only `a', `==', `('). GNU's cond parser reports the `('
/// before reading that fragment, and error_token_from_text
/// (parse.y:6772-6808) derives the near token from the raw line — the
/// reader index still sits on the `#' — so consult the same raw line
/// here. Returns that one character when it is not one of
/// error_token_from_text's break characters (` \n\t;|&`); any
/// reconstruction mismatch falls back to no character (the args-only
/// behaviour).
fn source_char_after_arg(
    args: &[CondArg],
    index: usize,
    text: &str,
    source_line_offset: usize,
) -> Option<char> {
    let line = args.get(index)?.3;
    // Only this conditional's fragments on the offending argument's own
    // physical line can anchor the span: walk back over same-line
    // fragments (a fragment whose leading whitespace carries a newline
    // starts the line's span).
    let mut start = index;
    while start > 0 && args[start - 1].3 == line && !args[start].2.contains('\n') {
        start -= 1;
    }
    let mut span = String::new();
    for (_, raw, ws, _) in &args[start..=index] {
        span.push_str(ws);
        span.push_str(raw);
    }
    let span = span.rsplit('\n').next()?;
    if span.is_empty() {
        return None;
    }
    let line_text = line
        .checked_sub(source_line_offset)
        .and_then(|in_text| super::parse_loop::source_line_by_number(text, in_text))?;
    // Anchor the search at this conditional's own `[[` so an identical
    // fragment run elsewhere on the line cannot supply the character.
    let search_from = line_text.rfind("[[")?;
    let end = search_from + line_text[search_from..].find(span)? + span.len();
    let c = line_text[end..].chars().next()?;
    (!matches!(c, ' ' | '\n' | '\t' | ';' | '|' | '&')).then_some(c)
}

/// The near token for a virtual-newline offender, read off the raw
/// source line the way error_token_from_text does (parse.y:6772-6808).
///
/// Same root-cause family as #3031/t0416's `source_char_after_arg` (a
/// `#` comment swallows text before tokenization, so the collected
/// arguments cannot see it), but a different landing point: t0416
/// borrows ONE character glued to a real offending argument, while
/// here the offender IS the virtual newline and the whole near token
/// comes from the raw line tail. GNU's reader, on hitting the `#`
/// comment branch (parse.y:3630-3643), discards to EOL and returns the
/// `\n` with `shell_input_line_index` sitting AT it, so
/// error_token_from_text backs over the newline and the non-break run
/// behind it — comment text included: `[[ a == #x ]]` names `]]`,
/// `[[ a == #x` names `#x`, `[[ -n #x ]]` names `]]` (rubash#3227).
/// A plain newline with no swallowed text walks to the same token the
/// args-only walk names (`[[ a ==` names `==`), so this replaces
/// nothing — it only supplies what the args cannot see. Returns None
/// when the line is unavailable or carries no token (all whitespace),
/// leaving the args-only walk as the fallback.
fn virtual_newline_source_near(
    args: &[CondArg],
    anchor: usize,
    text: &str,
    source_line_offset: usize,
) -> Option<String> {
    let line = newline_line(args, anchor);
    let line_text = line
        .checked_sub(source_line_offset)
        .and_then(|in_text| super::parse_loop::source_line_by_number(text, in_text))?;
    // error_token_from_text first backs over trailing whitespace and
    // the newline (parse.y:6787-6793); trimming here makes
    // walk_back_over_text's end-anchored walk identical to that scan.
    let trimmed = line_text.trim_end();
    if trimmed.is_empty() {
        return None;
    }
    let near = walk_back_over_text(trimmed);
    (!near.is_empty()).then_some(near)
}

/// error_token_from_text (parse.y:6772-6808): the reported token is the
/// run of non-break characters (` \n\t;|&` are the breaks) ending at
/// token_end — glued fragments BEFORE the offending one merge into it
/// whole, but past the offending token the run extends by at most the
/// single character at the reader index (see the forward step below).
fn walk_back_near_token(args: &[CondArg], index: usize, source_extra: Option<char>) -> String {
    // Raw text (quote/escape forms intact): GNU's error_token_from_text
    // names the source form of the offending word (`syntax error near
    // `\<'', not `<').
    let orig = index;
    let mut start = index;
    // rubash#1353: an offending fragment that itself starts with a break
    // character (a single `&' or `|') BEGINS GNU's reported token — the
    // error_token_from_text scan cannot cross a break character
    // backwards, so glued predecessors stay out (`a&b' reports `&b',
    // not `a&b'; `-n x&y' reports `&y'). The `;' separator is the same
    // break-led shape (rubash#1537): `[[ a =~ (b)]]; ...' trips on the
    // `;' after the absorbed regex word and GNU reports near `;'',
    // never the glued run `(b)]];'.
    let offender_raw = &args[orig].1;
    let break_led = (offender_raw.starts_with('&')
        || offender_raw.starts_with('|')
        || offender_raw.starts_with(';'))
        && offender_raw != "&&"
        && offender_raw != "||";
    if !break_led {
        while start > 0 && args[start].2.is_empty() {
            start -= 1;
        }
    }
    // GNU's scan (parse.y:6787-6793) is anchored at the end of the token
    // the reader consumed and walks back over non-break characters
    // (" \n\t;|&" are the breaks): fragments glued BEFORE the offending
    // one merge through the walk above. The forward direction is NOT a
    // walk — token_end is fixed at shell_input_line_index + 1
    // (parse.y:6787-6789: the reader index sits on the next unread
    // character, and that one character is included when it is not
    // whitespace), so exactly ONE further character past the offending
    // token can join the report: `[[ a == (a ]]` trips on the `('
    // fragment and GNU reports `(a' (rubash#1125); `[[ a == (b) ]]`
    // reports `(b', never `(b)' — the run ends before the reader's
    // next token (rubash#1524). When the offending fragment is
    // break-led, the reader's token is the break character alone and
    // the one extra character comes from the rest of that same
    // fragment (`5&3]]' -> `&3', rubash#1353). A glued `]]' that the
    // lexer absorbed into a word fragment (`b]]', `3]]') IS part of
    // GNU's reader token and stays.
    let mut near: String = (start..orig)
        .filter_map(|i| args.get(i))
        .map(|(_, raw, _, _)| raw.as_str())
        .collect();
    let mut extra_spent = false;
    if break_led {
        let mut chars = args[orig].1.chars();
        if let Some(first) = chars.next() {
            near.push(first);
        }
        if let Some(c) = chars.next() {
            if !matches!(c, ' ' | '\t' | '\n' | ';' | '|' | '&') {
                near.push(c);
                extra_spent = true;
            }
        }
    } else {
        near.push_str(&args[orig].1);
    }
    let mut extra_taken = extra_spent;
    if !extra_taken {
        if let Some(next) = args.get(orig + 1).filter(|next| next.2.is_empty()) {
            if let Some(c) = next.1.chars().next() {
                if !matches!(c, ' ' | '\t' | '\n' | ';' | '|' | '&') {
                    near.push(c);
                    extra_taken = true;
                }
            }
        }
    }
    if !extra_taken {
        // No collected fragment carries the character at the reader
        // index — it may have been swallowed before tokenization (a
        // glued comment is the known shape). error_token_from_text
        // reads it from the raw line either way (parse.y:6787-6789);
        // `source_extra' is that character, precomputed by the caller
        // from the raw line (see source_char_after_arg).
        if let Some(c) = source_extra {
            near.push(c);
        }
    }
    near
}

/// rubash#1560: the near for an offending token that a glued break
/// character (`;' `|' `&') immediately follows. error_token_from_text
/// (parse.y:6772-6808) is anchored at the reader index when
/// report_syntax_error runs, on that character: the backward walk stops
/// ON it and reports it alone (`[[ a =~ (b)]] && echo T; ...' reports near
/// `;'', not `T''; `[[ (-n a||b) ]]' reports near `|''). A spaced one
/// starts a fresh token run (its leading whitespace is non-empty) and the
/// near stays the offending token's own.
fn glued_break_near(args: &[CondArg], offender_index: usize) -> Option<String> {
    let next = args.get(offender_index + 1)?;
    let first = next.1.chars().next()?;
    (next.2.is_empty() && matches!(first, ';' | '|' | '&')).then(|| first.to_string())
}

/// The near token for a `]]' (COND_END) offender. error_token_from_text
/// (parse.y:6772-6808) walks the SOURCE TEXT backward from the end of
/// the offending token over non-break characters (` \n\t;|&' break),
/// stopping ON the first break character — which is therefore part of
/// the report when it is not whitespace (`&]]'), and glued word
/// fragments before it join the run (`(]]'). The collected arguments'
/// (leading_ws, raw) pairs reconstruct that source text exactly over
/// the span the walk can reach. Falls back to the bare `]]' when the
/// closer is the virtual end-of-arguments token rather than a
/// collected argument (rubash#1554).
fn end_near_token(args: &[CondArg]) -> String {
    if !args.last().is_some_and(|(_, raw, _, _)| raw == "]]") {
        return "]]".to_string();
    }
    let text: String = args
        .iter()
        .flat_map(|(_, raw, ws, _)| [ws.as_str(), raw.as_str()])
        .collect();
    walk_back_over_text(&text)
}

/// error_token_from_text's backward walk over a reconstructed source
/// text (parse.y:6772-6808): from the text's end, walk back over
/// non-break characters (` \n\t;|&' break), landing ON the break
/// character that stopped the walk — which therefore stays in the
/// report when it is not whitespace.
fn walk_back_over_text(text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    let bytes = text.as_bytes();
    let token_end = bytes.len();
    let mut i = token_end - 1;
    // Backward over the non-break run (parse.y:6787-6793): `i' lands on
    // the break character that stopped the walk, or on the first byte.
    while i > 0 && !matches!(bytes[i], b' ' | b'\n' | b'\t' | b';' | b'|' | b'&') {
        i -= 1;
    }
    // Forward over whitespace only (parse.y:6795-6796): a non-whitespace
    // break character stays as the report's first character.
    while i < token_end && matches!(bytes[i], b' ' | b'\n' | b'\t' | b'\r' | 0x0b | 0x0c) {
        i += 1;
    }
    text[i..token_end].to_string()
}

/// The GNU yacc-level token for one collected argument. Shell metacharacters
/// are structural only when unquoted (raw == value); `!` negates even quoted
/// (parse.y:5115 checks the WORD's text). End-of-input presents as a virtual
/// `newline` then `EOF`: operand slots see `newline` (GNU probes for
/// `bash -c '[[ -n'` report `unexpected argument `newline'`), while
/// newline-skipping positions consume it and see `EOF`.
#[derive(Clone, PartialEq)]
enum CondTok {
    Word,
    Bang,
    LParen,
    RParen,
    AndAnd,
    OrOr,
    End,
    Char(char),
    Newline,
    Eof,
}

struct CondCursor<'a> {
    args: &'a [CondArg],
    index: usize,
    closed: bool,
    /// Line of the input stream's EOF (one past its last newline).
    /// Computed only when a diagnostic needs it: it reads the whole input.
    /// parse_matched_pair scans the raw regex word to EOF, so GNU's
    /// follow-up diagnostic lands on the stream's EOF line, not on
    /// the last collected conditional argument (rubash#1290 residual).
    stream_eof_line: &'a dyn Fn() -> usize,
    /// The arg index whose leading `\n' token was already consumed, so each
    /// physical newline surfaces exactly once (GNU read_token returns it as
    /// a token in operand slots).
    newline_consumed_for: Option<usize>,
    /// The virtual `\n' GNU's reader reports at end-of-input before EOF.
    virtual_newline_seen: bool,
    /// Whether the NEXT token sits at a term position — GNU's
    /// `reserved_word_acceptable(last_read_token)' restricted to the `[['
    /// token population (parse.y:5901-5945). read_token maps the word `!`
    /// to BANG only through CHECK_FOR_RESERVED_WORD (parse.y:3168-3181),
    /// so an unquoted `!` negates ONLY after a term opener (expression
    /// start, `(', `&&', `||', another `!', a newline); after a WORD or
    /// `<'/`>' it stays a WORD operand (`[[ $1 == -* || $1 == ! ]]`,
    /// bats-exec-test:67 — the RHS `!` is a literal pattern, not
    /// negation).
    bang_term_position: bool,
}

impl<'a> CondCursor<'a> {
    /// Current lookahead: (kind, error line, offending arg index — None for
    /// the virtual newline/EOF/closer, anchor arg index). The anchor is the
    /// argument a virtual newline precedes (or args.len() at end), used to
    /// find the last real token for error_token_from_text.
    fn peek(&self) -> (CondTok, usize, Option<usize>, usize) {
        if self.index < self.args.len() {
            let (value, raw, ws, line) = &self.args[self.index];
            if ws.contains('\n') && self.newline_consumed_for != Some(self.index) {
                return (
                    CondTok::Newline,
                    line.saturating_sub(ws.matches('\n').count()),
                    None,
                    self.index,
                );
            }
            let tok = match (value.as_str(), raw == value) {
                // `(_, false)` first: any quoted fragment is a WORD — GNU's
                // bang check (parse.y:5117) reads the parser's raw word
                // text, where a quoted `"!"` starts with `"` and is a term.
                (_, false) => CondTok::Word,
                ("!", _) if self.bang_term_position => CondTok::Bang,
                ("&&", true) => CondTok::AndAnd,
                ("||", true) => CondTok::OrOr,
                ("(", true) => CondTok::LParen,
                (")", true) => CondTok::RParen,
                ("]]", true) => CondTok::End,
                ("&", true) => CondTok::Char('&'),
                ("|", true) => CondTok::Char('|'),
                (";", true) => CondTok::Char(';'),
                ("<", true) => CondTok::Char('<'),
                (">", true) => CondTok::Char('>'),
                _ => CondTok::Word,
            };
            return (tok, *line, Some(self.index), self.index);
        }
        let last_line = self.args.last().map(|a| a.3).unwrap_or(1);
        if self.closed {
            (CondTok::End, last_line, None, self.args.len())
        } else if !self.virtual_newline_seen {
            (CondTok::Newline, last_line, None, self.args.len())
        } else {
            (CondTok::Eof, last_line + 1, None, self.args.len())
        }
    }

    /// Consume the lookahead token and return it. Newline/EOF/closer consume
    /// only their virtual state; real arguments advance the index.
    fn next(&mut self) -> (CondTok, usize, Option<usize>, usize) {
        let peeked = self.peek();
        // parse.y CHECK_FOR_RESERVED_WORD runs against last_read_token, so
        // the token just consumed decides whether a following `!' word is
        // eligible to become BANG: only the term openers (BANG itself, `(',
        // `&&', `||', and a newline — parse.y:5901-5945 lists all of them)
        // leave a term position; a WORD or `<'/`>' does not.
        self.bang_term_position = matches!(
            peeked.0,
            CondTok::Bang | CondTok::LParen | CondTok::AndAnd | CondTok::OrOr | CondTok::Newline
        );
        match peeked.0 {
            CondTok::Newline => {
                if self.index < self.args.len() {
                    self.newline_consumed_for = Some(self.index);
                } else {
                    self.virtual_newline_seen = true;
                }
            }
            _ if self.index < self.args.len() => self.index += 1,
            _ => {}
        }
        peeked
    }

    /// cond_skip_newlines (parse.y:5063): consume `\n' tokens and return the
    /// following token.
    fn skip_newlines(&mut self) -> (CondTok, usize, Option<usize>, usize) {
        loop {
            let peeked = self.next();
            if peeked.0 != CondTok::Newline {
                return peeked;
            }
        }
    }

    /// Look past newline tokens without consuming what follows them (the
    /// cond_token lookahead that cond_and/cond_or inspect).
    fn peek_skip_newlines(&mut self) -> (CondTok, usize, Option<usize>, usize) {
        loop {
            let peeked = self.peek();
            if peeked.0 != CondTok::Newline {
                return peeked;
            }
            self.next();
        }
    }
}

fn etext(tok: &CondTok) -> &'static str {
    match tok {
        CondTok::End => "]]",
        CondTok::Newline => "newline",
        CondTok::Eof => "EOF",
        CondTok::AndAnd => "&&",
        CondTok::OrOr => "||",
        _ => "",
    }
}

/// rubash#1353: the IO_NUMBER error shape. When the primary word is an
/// unquoted digit run glued to `<'/`>' characters (`1<', `12>>'), GNU's
/// cond reader has lexed it as IO_NUMBER + redirection operator, and
/// cond_error (parse.y:5010-5013) reports `unexpected token `DIGITS' in
/// conditional command' with a near of the digits plus ONE operator
/// character. Returns None for every other primary shape.
fn io_number_cond_fail(args: &[CondArg], word_index: usize, line: usize) -> Option<CondFail> {
    let (value, raw, _, _) = &args[word_index];
    if raw != value {
        return None;
    }
    let digits_len = raw.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits_len == 0 || digits_len == raw.len() {
        return None;
    }
    let rest = &raw[digits_len..];
    if !rest.chars().all(|c| c == '<' || c == '>') {
        return None;
    }
    let digits = &raw[..digits_len];
    let op = rest.chars().next()?;
    Some(CondFail {
        messages: vec![(
            line,
            format!("unexpected token `{digits}' in conditional command"),
        )],
        offending: CondOffending::Fixed(format!("{digits}{op}"), word_index),
    })
}

/// cond_term (parse.y:5074-5247). `Err` carries the printed parser_error
/// messages and the offending token — equivalent to COND_RETURN_ERROR.
fn cond_term(cursor: &mut CondCursor) -> Result<(), CondFail> {
    let (tok, line, index, anchor) = cursor.skip_newlines();
    match tok {
        // `[[ ]]` — COND_END at term start is a silent COND_ERROR; cond_error
        // prints nothing and yyerror reports `syntax error near `]]''.
        CondTok::End => Err(CondFail {
            messages: Vec::new(),
            offending: CondOffending::End(index),
        }),
        CondTok::Eof => Err(CondFail {
            messages: vec![(
                line,
                "unexpected token `EOF' in conditional command".to_string(),
            )],
            offending: CondOffending::Eof,
        }),
        CondTok::LParen => {
            let paren_line = line;
            if let Err(mut inner) = cond_or(cursor) {
                // parse.y:5100-5109: an inner COND_ERROR makes the expected
                // `)' report the bare `expected `)'' form.
                inner
                    .messages
                    .push((paren_line, "expected `)'".to_string()));
                return Err(inner);
            }
            let (tok, _, index, anchor) = cursor.skip_newlines();
            if tok == CondTok::RParen {
                Ok(())
            } else {
                let text = cond_offending_text(cursor, &tok, index);
                Err(CondFail {
                    messages: vec![(
                        paren_line,
                        format!("unexpected token `{text}', expected `)'"),
                    )],
                    offending: CondOffending::of(&tok, index, anchor),
                })
            }
        }
        CondTok::Bang => cond_term(cursor),
        CondTok::Word => {
            let Some(word_index) = index else {
                return Ok(());
            };
            let word = cursor.args[word_index].0.clone();
            // GNU parse.y:5125 tests the parser's word text, which still
            // carries quote characters (quote removal is deferred to
            // expansion, subst.c dequote_string) — a quoted `"-a"` starts
            // with `"` and never matches a unary operator. Rubash strips
            // quote markers when collecting args, so gate the unary path on
            // the raw text being unquoted (rubash#129: `[[ "-a" =~ -a ]]`
            // mis-took the quoted LHS for unary `-a` and errored).
            let unquoted = cursor.args[word_index].1 == word;
            if is_conditional_unary_operator(&word) && word.len() == 2 && unquoted {
                let (tok, line, index, anchor) = cursor.next();
                if tok != CondTok::Word {
                    let text = cond_offending_text(cursor, &tok, index);
                    return Err(CondFail {
                        messages: vec![(
                            line,
                            format!("unexpected argument `{text}' to conditional unary operator"),
                        )],
                        offending: CondOffending::of(&tok, index, anchor),
                    });
                }
                return Ok(());
            }
            // Left argument of a binary operator, or the bare `-n` shortcut.
            let (tok, line, index, anchor) = cursor.next();
            let binop = match (&tok, index) {
                (CondTok::Word, Some(op_idx)) => {
                    // GNU parse.y:5156-5174: the binary-operator slot
                    // matches the parser's word TEXT — quote removal has
                    // not run (parse.y cond_term reads cond_token words),
                    // so a quoted `'=='` / `'<'` or an escaped `\==` /
                    // `\<` matches no operator and falls to the error
                    // branch (`unexpected token `\<', conditional binary
                    // operator expected`, rubash#360). The unescaped char
                    // operators arrive as Char tokens below.
                    let (op, raw) = (&cursor.args[op_idx].0, &cursor.args[op_idx].1);
                    raw == op && is_conditional_binary_operator(op)
                }
                (CondTok::Char('<') | CondTok::Char('>'), _) => true,
                _ => false,
            };
            if binop {
                // parse.y:5163-5174: only `=~` sets PST_REGEXP (==/!= set
                // PST_EXTPAT), and the parse.y:5443 `(`-folding arm is
                // PST_REGEXP-only — gate the unclosed-paren shape on it.
                let op_is_regex = match (&tok, index) {
                    (CondTok::Word, Some(op_idx)) => cursor.args[op_idx].0 == "=~",
                    _ => false,
                };
                let op_is_pattern = match (&tok, index) {
                    (CondTok::Word, Some(op_idx)) => {
                        matches!(cursor.args[op_idx].0.as_str(), "==" | "!=" | "=")
                    }
                    _ => false,
                };
                let (tok, line, index, anchor) = cursor.next();
                // parse.y:5443-5460 read_token_word under PST_REGEXP: an
                // unquoted `(' in the regex word opens parse_matched_pair
                // (`(',`)') which scans to EOF — its own EOF report names `)'
                // at the `(' line (start_lineno, parse.y:3901-3912) and sets
                // PST_NOERROR, so the cond parser's "unexpected argument to
                // conditional binary operator" (parse.y:5223-5227, at the EOF
                // line) is the LAST diagnostic and yyerror's
                // report_syntax_error tail is suppressed (parse.y:6724-6726).
                // `[[ a =~ (b ]]` prints exactly two lines and no
                // offending-line echo (#551 C4, 2026-10-12 WSL GNU 5.3.0
                // probes n6 / `[[ x =~ (unclosed`).
                if op_is_regex && tok == CondTok::Word {
                    let Some(rhs_idx) = index else {
                        return Ok(());
                    };
                    let (value, raw, _, arg_line) = &cursor.args[rhs_idx];
                    // An unquoted first fragment makes raw == value and the
                    // cooked word is the scan text. When the merge swallowed
                    // following lines into the RHS (the unclosed scan's own
                    // doing), later fragments carry quoting, so raw != value
                    // — but parse_matched_pair scans the RAW stream, where
                    // those quote characters are just data inside the pair
                    // (parse.y:3901-3912); scan the raw form then
                    // (rubash#1290 residual: file-mode probes printed the
                    // generic `]]' EOF shape instead).
                    let paren_line = if raw == value {
                        unclosed_regex_paren_line(value, *arg_line)
                    } else {
                        unclosed_regex_paren_line_in_raw(raw, *arg_line)
                    };
                    if let Some(paren_line) = paren_line {
                        let eof_line = (cursor.stream_eof_line)();
                        return Err(CondFail {
                            messages: vec![
                                (
                                    paren_line,
                                    "unexpected EOF while looking for matching `)'".to_string(),
                                ),
                                (
                                    eof_line,
                                    "unexpected argument to conditional binary operator"
                                        .to_string(),
                                ),
                            ],
                            offending: CondOffending::BareEof,
                        });
                    }
                }
                // parse.y:5466-5489 read_token_word under PST_EXTPAT:
                // the pattern word is read with the extglob group
                // machinery armed, so a PATTERN_CHAR tail's group goes
                // to parse_matched_pair and its EOF is the same pair of
                // reports as the PST_REGEXP arm above (the pair EOF at
                // the group's line, then the dangling-operator report
                // at the EOF line, PST_NOERROR suppressing the tail) —
                // rubash#3229: `[[ ab == @(ab ]]` printed the generic
                // `]]' EOF shape instead.
                if op_is_pattern && tok == CondTok::Word {
                    let Some(rhs_idx) = index else {
                        return Ok(());
                    };
                    let (value, raw, _, arg_line) = &cursor.args[rhs_idx];
                    let group_line = if raw == value {
                        unclosed_pattern_group_line(value, *arg_line)
                    } else {
                        unclosed_pattern_group_line_in_raw(raw, *arg_line)
                    };
                    if let Some(group_line) = group_line {
                        let eof_line = (cursor.stream_eof_line)();
                        return Err(CondFail {
                            messages: vec![
                                (
                                    group_line,
                                    "unexpected EOF while looking for matching `)'".to_string(),
                                ),
                                (
                                    eof_line,
                                    "unexpected argument to conditional binary operator"
                                        .to_string(),
                                ),
                            ],
                            offending: CondOffending::BareEof,
                        });
                    }
                }
                if tok != CondTok::Word {
                    let text = cond_offending_text(cursor, &tok, index);
                    return Err(CondFail {
                        messages: vec![(
                            line,
                            format!("unexpected argument `{text}' to conditional binary operator"),
                        )],
                        offending: CondOffending::of(&tok, index, anchor),
                    });
                }
                return Ok(());
            }
            match tok {
                // `[[ x ]]` / `[[ x && .. ]]` — the `-n` shortcut keeps the
                // lookahead token for the caller (parse.y:5178-5187).
                CondTok::End | CondTok::AndAnd | CondTok::OrOr | CondTok::RParen => {
                    if let Some(i) = index {
                        cursor.index = i;
                    }
                    Ok(())
                }
                _ => {
                    // rubash#1353: a primary word of the form DIGITS+</>
                    // (`1<', `12>') is GNU's IO_NUMBER token — the cond
                    // reader lexes digit runs before a redirection
                    // operator as IO_NUMBER, which is illegal at term
                    // position, and cond_error reports the DIGITS with
                    // the `in conditional command' wording and a near of
                    // digits + the single operator character (`1<').
                    if let Some(fail) = io_number_cond_fail(cursor.args, word_index, line) {
                        return Err(fail);
                    }
                    let text = cond_offending_text(cursor, &tok, index);
                    // rubash#1353: an offending fragment LED by a single
                    // `&' or `|' names just that character in GNU's
                    // report (`unexpected token `&'' for `&3]]'), not the
                    // whole glued fragment.
                    let text = match text.chars().next() {
                        Some(c @ ('&' | '|')) if text != "&&" && text != "||" => c.to_string(),
                        _ => text,
                    };
                    Err(CondFail {
                        messages: vec![(
                            line,
                            format!(
                                "unexpected token `{text}', conditional binary operator expected"
                            ),
                        )],
                        offending: CondOffending::of(&tok, index, anchor),
                    })
                }
            }
        }
        _ => {
            let text = cond_offending_text(cursor, &tok, index);
            Err(CondFail {
                messages: vec![(
                    line,
                    format!("unexpected token `{text}' in conditional command"),
                )],
                offending: CondOffending::of(&tok, index, anchor),
            })
        }
    }
}

fn cond_and(cursor: &mut CondCursor) -> Result<(), CondFail> {
    cond_term(cursor)?;
    // parse.y:5052: cond_term leaves the next token in cond_token; only a
    // `&&` consumes it and starts another term.
    if cursor.peek_skip_newlines().0 == CondTok::AndAnd {
        cursor.next();
        return cond_and(cursor);
    }
    Ok(())
}

fn cond_or(cursor: &mut CondCursor) -> Result<(), CondFail> {
    cond_and(cursor)?;
    if cursor.peek_skip_newlines().0 == CondTok::OrOr {
        cursor.next();
        return cond_or(cursor);
    }
    Ok(())
}

/// error_token_from_token text for the diagnostic: real arguments render as
/// their text; virtual/newline/EOF and the `]]` closer use GNU's alist names.
fn cond_offending_text(cursor: &CondCursor, tok: &CondTok, index: Option<usize>) -> String {
    if let Some(i) = index {
        // GNU error_token_from_token prints the word's raw text — quote
        // characters and escapes are still attached (`\<', `'=='`), so the
        // operator-slot rejection names the exact source form.
        return cursor.args[i].1.clone();
    }
    match tok {
        CondTok::Char(c) => c.to_string(),
        other => etext(other).to_string(),
    }
}

/// The offending-line echo for `[[` conditional syntax errors.
///
/// GNU parse.y:6814-6826 `print_offending_line` echoes the ENTIRE physical
/// `shell_input_line' of the error's line number — trailing newlines
/// stripped, everything else verbatim. That line regularly contains text
/// OUTSIDE the conditional's own token slice: a function-definition body is
/// re-parsed from a re-lexed slice (`c12() { [[ ((zz)) == zz ]] ...; }'
/// echoes with the `c12() { ' prefix and closing `}'), an inline section
/// (`while false; do [[ ... ]]; done') echoes with the loop head and
/// `done'. Token-slice reconstruction cannot see that text, so when the
/// parse carries the original source (ParseLoopOptions::diagnostic_text /
/// source_text), the echo is the verbatim physical line from it; the token
/// walk below remains the fallback for synthesized inputs (eval bodies,
/// alias-spliced groups without text).
fn conditional_offending_line(
    tokens: &[Token],
    start: usize,
    end: usize,
    echo_line: Option<usize>,
    diagnostic_text: Option<&std::rc::Rc<str>>,
    source_line_offset: usize,
) -> Option<String> {
    let line = echo_line.or_else(|| tokens.get(start).map(|token| token.position))?;
    if let Some(text) = diagnostic_text {
        if let Some(source) = line
            .checked_sub(source_line_offset)
            .and_then(|in_text| super::parse_loop::source_line_by_number(text, in_text))
        {
            return Some(source);
        }
    }
    conditional_error_source(tokens, start, end, echo_line)
}

/// Echo the input line containing the offending token for `syntax error
/// near` reports (print_offending_line, parse.y:6814): GNU echoes that one
/// input line verbatim; reconstruct it from the tokens sharing its line,
/// dropping `\n' separator pseudo-tokens (their raw is `;', not source text).
fn conditional_error_source(
    tokens: &[Token],
    start: usize,
    _end: usize,
    echo_line: Option<usize>,
) -> Option<String> {
    let line = echo_line.or_else(|| tokens.get(start).map(|token| token.position))?;
    let mut source = String::new();
    let mut began = false;
    // GNU print_offending_line (parse.y:6814) echoes the WHOLE input line
    // of the offending token — including text after `]]' when the
    // conditional is followed on the same line (`[[ x \< y ]] || echo no'
    // echoes the full line), so the walk must not stop at the closer.
    for token in tokens {
        if token.position != line {
            if began {
                break;
            }
            continue;
        }
        if token.line_break {
            continue;
        }
        began = true;
        source.push_str(&token.leading_ws);
        source.push_str(&token.raw);
    }
    (!source.is_empty()).then_some(source)
}
