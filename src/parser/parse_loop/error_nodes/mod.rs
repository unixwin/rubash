use super::super::*;
use super::{source_line_by_number, ParseState};
use crate::executor::markers::{DATA_DOLLAR, PARSE_ERROR_FIELD_SEP};
use crate::lexer::{Token, TokenKind};

pub(super) fn separator_lacks_preceding_command(
    tokens: &[Token],
    index: usize,
    floor: usize,
) -> bool {
    if index <= floor {
        return true;
    }
    match index.checked_sub(1) {
        None => true,
        Some(prev) => matches!(
            tokens[prev].kind,
            TokenKind::Semicolon
                | TokenKind::Background
                | TokenKind::Pipe
                | TokenKind::PipeErr
                | TokenKind::And
                | TokenKind::Or
                | TokenKind::RedirectIn
                | TokenKind::RedirectOut
                | TokenKind::RedirectErr
                | TokenKind::RedirectErrAppend
                | TokenKind::Append
                | TokenKind::HereDoc
                | TokenKind::HereString
        ),
    }
}

/// GNU parse.y reports `syntax error near unexpected token `X'' on the
/// offending token and echoes only that input line (yyerror + the current
/// input line), aborting the rest of the input.
pub(in crate::parser) fn push_unexpected_token_error(
    state: &mut ParseState,
    tokens: &[Token],
    i: usize,
) {
    push_unexpected_token_error_named(state, tokens, i, None);
}

/// Core of `push_unexpected_token_error`, reading the diagnostic context
/// from `ParseState` (`diagnostic_text`/`source_line_offset` are copied
/// from `ParseLoopOptions` at state init and never mutated), with an
/// explicit display name for the offending token — GNU names the virtual
/// `newline' token where its grammar expected `)' right after a shifted
/// function-head `(' (parse.y:1054 `WORD '(' ')'; `echo (' at end of input
/// reports `newline', not `(').
pub(in crate::parser) fn push_unexpected_token_error_named(
    state: &mut ParseState,
    tokens: &[Token],
    i: usize,
    name_override: Option<&str>,
) {
    // GNU reports the yacc token: the lexer keeps a whole `{ ...; }' brace
    // group in one token, but the grammar token is just `{'.
    let token_text = name_override.unwrap_or_else(|| {
        if tokens[i].value.starts_with('{') {
            "{"
        } else if tokens[i].kind == TokenKind::Keyword
            && tokens[i].value.starts_with("((")
            && tokens[i].value.ends_with("))")
        {
            // GNU's ARITH_CMD token string IS the arithmetic body:
            // parse_arith_cmd (parse.y:4963) stores the matched-pair
            // content as the token's word, so the error names the body —
            // `((1)) (( 2 + 3 ))' names ` 2 + 3 ', `((1)) ((x=1))' names
            // `x=1' — never the scanner's whole folded `((…))' text
            // (rubash#3204). The parse_dparen fold branch is the only
            // producer of a Keyword token with this value shape.
            &tokens[i].value[2..tokens[i].value.len() - 2]
        } else {
            tokens[i].value.as_str()
        }
    });
    state.current_cmd.insert_assignment(
        "__RUBASH_PARSE_ERROR__".to_string(),
        format!("unexpected token `{token_text}'"),
    );
    // GNU's parser aborts the input line at the error, so commands already
    // parsed from the same line never run (`{ a; } { b; }' does not run
    // `a').  Drop the trailing commands parsed from the offending line.
    // rubash#1481: "the same line" is the same PARSE UNIT — a compound
    // command spanning several physical lines is one command of the unit
    // whose terminator the offending token failed to be, so a command
    // whose span ENDS on the error line (a multi-line `if' whose `fi'
    // shares the line with the trailing word) is discarded too, even
    // though its start line is earlier. GNU parse.y shifts the whole
    // compound before yyerror, so its body never executes.
    let error_line = tokens[i].position;
    while state.ast.commands.last().is_some_and(|command| {
        command.line == Some(error_line)
            || command.line.is_some_and(|start| {
                start < error_line && command.end_line.is_some_and(|end| end >= error_line)
            })
            // rubash#385: the failed command may SPAN lines — the pipeline
            // whose first stage opened on an earlier line (`case x in\n
            // esac|y) ...`: yyerror discards the whole in-progress command,
            // so a stage still awaiting its continuation (pipe/and_or
            // linkage flag set) belongs to the discarded command whatever
            // its line. The flag is only ever set on a NON-final stage
            // (the stage after `|'/`&&' has not arrived), so completed
            // pipelines and and-or lists are never popped by this arm.
            || command.pipe.is_some()
            || command.and_or.is_some()
    }) {
        state.ast.commands.pop();
    }
    // GNU echoes only the offending input line, from its first
    // token, not the rest of the file (parse.y:6813-6824
    // print_offending_line prints the current `shell_input_line').
    // With the original text available (script driver, eval reparse)
    // echo that line verbatim; token reconstruction cannot recover the
    // original spacing. Token positions are absolute script LINES and
    // `source_line_offset` is the line shift the caller applied
    // (script_driver.rs `token.position += line_offset`), so the line
    // within the text is `position - offset`, 1-based — never a byte
    // offset (rubash#204: the old byte-offset read reported line N's
    // number with line 1's text).
    let verbatim = state.diagnostic_text.as_ref().and_then(|text| {
        let line_in_text = tokens[i].position.checked_sub(state.source_line_offset)?;
        source_line_by_number(text, line_in_text)
    });
    let source = verbatim.unwrap_or_else(|| {
        let line_number = tokens[i].position;
        let mut line_start = i;
        while line_start > state.section_token_start
            && tokens[line_start - 1].position == line_number
        {
            line_start -= 1;
        }
        let mut joined = tokens[line_start].raw.clone();
        for token in tokens[line_start + 1..].iter() {
            if token.position != line_number {
                break;
            }
            joined.push(' ');
            joined.push_str(&token.raw);
        }
        joined
    });
    state
        .current_cmd
        .insert_assignment("__RUBASH_PARSE_SOURCE__".to_string(), source);
    state.current_cmd.line = Some(error_line);
    state
        .ast
        .commands
        .push(std::mem::take(&mut state.current_cmd));
}

pub(super) fn push_parse_error_until(
    state: &mut ParseState,
    tokens: &[Token],
    start: usize,
    terminator: &str,
    message: &str,
) -> usize {
    state
        .current_cmd
        .insert_assignment("__RUBASH_PARSE_ERROR__".to_string(), message.to_string());
    let mut next_i = start + 1;
    while tokens.get(next_i).is_some() {
        let is_terminator = is_keyword(tokens, next_i, terminator);
        next_i += 1;
        if is_terminator {
            break;
        }
    }
    state
        .ast
        .commands
        .push(std::mem::take(&mut state.current_cmd));
    next_i
}

mod unclosed_paren;
pub(super) use unclosed_paren::push_unclosed_paren_error;

mod unclosed_scan;
use unclosed_scan::{
    eof_line_extra, innermost_unclosed_compound, region_ends_with_continuation,
    token_last_consumed_line,
};
pub(in crate::parser) use unclosed_scan::{unclosed_brace_eof_node, unclosed_paren_eof_node};

/// GNU error_token_from_text (parse.y:6772-6808): the token
/// report_syntax_error names when the grammar has no token text for
/// the failure — computed from the input line and the reader index
/// (the first character not yet consumed). The walk first steps back
/// over whitespace, fixes token_end one past the last character the
/// reader consumed, then walks back over non-break characters
/// (` \n\t;|&` are the breaks), landing ON the break character that
/// stops it — which therefore stays in the report when it is not
/// whitespace (`;' reports as `;', `;i<3)' keeps its leading `;').
/// One further character past the consumed run — the character AT
/// the reader index — joins the report through token_end when the
/// backward walk reaches it (the `(#' of `[[ a == (#i)bar]]').
pub(super) fn error_token_from_text(line: &str, index: usize) -> String {
    let t = line.as_bytes();
    let at = |i: usize| -> u8 { t.get(i).copied().unwrap_or(0) };
    let mut i = index.min(t.len());
    if i > 0 && at(i) == 0 {
        i -= 1;
    }
    while i > 0 && matches!(at(i), b' ' | b'\t' | b'\n') {
        i -= 1;
    }
    let token_end = if i > 0 { i + 1 } else { 0 };
    while i > 0 && !matches!(at(i), b' ' | b'\n' | b'\t' | b';' | b'|' | b'&') {
        i -= 1;
    }
    while i != token_end && matches!(at(i), b' ' | b'\t' | b'\n') {
        i += 1;
    }
    if token_end > 0 {
        String::from_utf8_lossy(&t[i..token_end]).into_owned()
    } else if i == 0 && token_end == 0 {
        // The one-character-token arm (parse.y:6800-6805).
        String::from_utf8_lossy(&t[..1.min(t.len())]).into_owned()
    } else {
        String::new()
    }
}

/// The near token GNU names for an arithmetic-`for' header whose
/// matched pair closed at a single `)' (rubash#2781): the reader
/// stopped just after that paren, so error_token_from_text runs over
/// the paren's line with the index one past it. The line text is the
/// parse's original input line when the caller carried it
/// (diagnostic_text), else the token reconstruction of that line —
/// the offset walk (leading_ws + raw per token of the line) must
/// agree with the chosen text at the paren byte; on disagreement the
/// reconstruction wins, since it is the text the offset was measured
/// against.
pub(super) fn arith_for_single_paren_near(
    state: &ParseState,
    tokens: &[Token],
    close: usize,
) -> String {
    let line_number = tokens[close].position;
    let mut rebuilt = String::new();
    let mut reader_index = 0usize;
    for (j, token) in tokens.iter().enumerate() {
        if token.position != line_number {
            continue;
        }
        rebuilt.push_str(&token.leading_ws);
        if j == close {
            reader_index = rebuilt.len() + token.raw.len();
        }
        rebuilt.push_str(&token.raw);
        if j == close {
            break;
        }
    }
    let line_text = state
        .diagnostic_text
        .as_ref()
        .and_then(|text| {
            line_number
                .checked_sub(state.source_line_offset)
                .and_then(|in_text| source_line_by_number(text, in_text))
        })
        .filter(|verbatim| {
            // The verbatim line must contain the close paren at the
            // measured index for the pair (text, index) to be sound.
            verbatim.as_bytes().get(reader_index.wrapping_sub(1)) == Some(&b')')
        })
        .unwrap_or(rebuilt);
    error_token_from_text(&line_text, reader_index)
}

/// How the input continues after a closed arithmetic-`for` header —
/// the discrimination GNU's reduction order imposes on the arith-for
/// fallback's report (rubash#2749): the header text is validated only
/// when the for_command reduces at DONE, so a token that cannot
/// continue the construct is the yyerror token, and end of input
/// before DONE is the compound-EOF report.
pub(super) enum ArithForContinuation {
    /// Index of the token that cannot continue the construct.
    Offender(usize),
    /// The stream ended before the construct completed.
    EndOfInput,
    /// `do ... done` completes the construct.
    Complete,
}

pub(super) fn arith_for_continuation(tokens: &[Token], mut index: usize) -> ArithForContinuation {
    // Between the header and DO the grammar admits a newline_list
    // (separators only); the first real token must be DO itself (which
    // may also directly abut the header: `for ((...)) do ...').
    while tokens
        .get(index)
        .is_some_and(|token| token.kind == TokenKind::Semicolon)
    {
        index += 1;
    }
    let Some(_) = tokens.get(index) else {
        return ArithForContinuation::EndOfInput;
    };
    if !(command_boundary_keyword_allowed(tokens, index) && is_keyword(tokens, index, "do")) {
        return ArithForContinuation::Offender(index);
    }
    // DO found: the construct completes only at its matching DONE —
    // nested compounds ride the boundary stack, exactly as the loop
    // body scanner walks them.
    let mut stack = Vec::new();
    let mut scan = index + 1;
    while scan < tokens.len() {
        if stack.is_empty()
            && command_boundary_keyword_allowed(tokens, scan)
            && is_keyword(tokens, scan, "done")
        {
            return ArithForContinuation::Complete;
        }
        super::super::update_compound_boundary_stack(tokens, scan, &mut stack);
        scan += 1;
    }
    ArithForContinuation::EndOfInput
}

mod eof_and_closers;
pub(super) use eof_and_closers::{
    compound_eof_error_node, dangling_redirect_in_region, if_frame_offender, loop_head_offender,
};
pub(in crate::parser) use eof_and_closers::{
    first_mismatched_closer, mismatched_closer_node, offending_line_text,
    preempting_token_error_node, unclosed_keyword_eof_node,
};
