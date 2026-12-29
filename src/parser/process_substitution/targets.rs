use super::super::{
    command_boundary_keyword_allowed, follows_case_in_keyword, is_case_end_keyword, parse,
    redirect_fd_var_prefix, ProcessSubstitution,
};
use crate::executor::markers::DATA_DOLLAR;
use crate::lexer::{Token, TokenKind};
use std::collections::VecDeque;

pub(in super::super) fn output_process_substitution_redirect_target(
    tokens: &[Token],
    redirect_index: usize,
) -> Option<(ProcessSubstitution, usize)> {
    if tokens.get(redirect_index)?.kind != TokenKind::RedirectOut
        || !tokens
            .get(redirect_index)?
            .value
            .strip_suffix('>')
            .is_some_and(|prefix| prefix.chars().all(|ch| ch.is_ascii_digit()))
        || !tokens
            .get(redirect_index + 1)
            .is_some_and(|token| token.kind == TokenKind::RedirectOut && token.value == ">")
        || !tokens
            .get(redirect_index + 2)
            .is_some_and(|token| token.kind == TokenKind::Keyword && token.value == "(")
    {
        return None;
    }

    collect_output_process_substitution_target(tokens, redirect_index + 3)
}

pub(in super::super) fn combined_process_substitution_redirect_target(
    tokens: &[Token],
    redirect_index: usize,
) -> Option<(ProcessSubstitution, usize)> {
    let redirect = tokens.get(redirect_index)?;
    if !matches!(redirect.kind, TokenKind::RedirectOut | TokenKind::Append)
        || !matches!(redirect.value.as_str(), "&>" | "&>>")
        || !tokens
            .get(redirect_index + 1)
            .is_some_and(|token| token.kind == TokenKind::RedirectOut && token.value == ">")
        || !tokens
            .get(redirect_index + 2)
            .is_some_and(|token| token.kind == TokenKind::Keyword && token.value == "(")
    {
        return None;
    }

    collect_output_process_substitution_target(tokens, redirect_index + 3)
}

pub(in super::super) fn append_process_substitution_redirect_target(
    tokens: &[Token],
    redirect_index: usize,
) -> Option<(ProcessSubstitution, usize)> {
    if tokens.get(redirect_index)?.kind != TokenKind::Append
        || !tokens
            .get(redirect_index)?
            .value
            .strip_suffix(">>")
            .is_some_and(|prefix| prefix.chars().all(|ch| ch.is_ascii_digit()))
        || !tokens
            .get(redirect_index + 1)
            .is_some_and(|token| token.kind == TokenKind::RedirectOut && token.value == ">")
        || !tokens
            .get(redirect_index + 2)
            .is_some_and(|token| token.kind == TokenKind::Keyword && token.value == "(")
    {
        return None;
    }

    collect_output_process_substitution_target(tokens, redirect_index + 3)
}

pub(in super::super) fn stderr_process_substitution_redirect_target(
    tokens: &[Token],
    redirect_index: usize,
) -> Option<(ProcessSubstitution, usize)> {
    if !matches!(
        tokens.get(redirect_index)?.kind,
        TokenKind::RedirectErr | TokenKind::RedirectErrAppend
    ) || !tokens
        .get(redirect_index + 1)
        .is_some_and(|token| token.kind == TokenKind::RedirectOut && token.value == ">")
        || !tokens
            .get(redirect_index + 2)
            .is_some_and(|token| token.kind == TokenKind::Keyword && token.value == "(")
    {
        return None;
    }

    collect_output_process_substitution_target(tokens, redirect_index + 3)
}

/// `2>& <(...)` / `2>>& <(...)` — the stderr dup operator taking an INPUT
/// process-substitution WORD. GNU read_token (parse.y:3794-3796) reads the
/// `<(`+`(` as a procsub WORD operand, and r_duplicating_output_word
/// (redir.c:839-843) rejects the non-digit expansion as AMBIGUOUS_REDIRECT
/// reporting the literal word (`cat 2>& <(echo x)` ->
/// `<(echo x): ambiguous redirect`, rc=1; rubash#340). The parse keeps the
/// operator and the substitution as ONE redirect so the dup validator owns
/// that contract instead of the `<(` leaking into the command words.
pub(in super::super) fn input_process_substitution_after_err_redirect(
    tokens: &[Token],
    redirect_index: usize,
) -> Option<(ProcessSubstitution, usize)> {
    if !matches!(
        tokens.get(redirect_index)?.kind,
        TokenKind::RedirectErr | TokenKind::RedirectErrAppend
    ) || !tokens
        .get(redirect_index + 1)
        .is_some_and(|token| token.kind == TokenKind::RedirectIn && token.value == "<")
        || !tokens
            .get(redirect_index + 2)
            .is_some_and(|token| token.kind == TokenKind::Keyword && token.value == "(")
    {
        return None;
    }

    collect_process_substitution_target(tokens, redirect_index + 3)
}

pub(in super::super) fn output_process_substitution_word_target(
    tokens: &[Token],
    redirect_index: usize,
) -> Option<(ProcessSubstitution, usize)> {
    let redirect = tokens.get(redirect_index)?;
    let open = tokens.get(redirect_index + 1)?;
    if redirect.kind != TokenKind::RedirectOut
        || redirect.value != ">"
        || open.kind != TokenKind::Keyword
        || open.value != "("
    {
        return None;
    }

    collect_output_process_substitution_target(tokens, redirect_index + 2)
}

pub(in super::super) fn collect_process_substitution_target(
    tokens: &[Token],
    source_start: usize,
) -> Option<(ProcessSubstitution, usize)> {
    collect_process_substitution_target_with_prefix(tokens, source_start, false)
}

fn collect_output_process_substitution_target(
    tokens: &[Token],
    source_start: usize,
) -> Option<(ProcessSubstitution, usize)> {
    collect_process_substitution_target_with_prefix(tokens, source_start, true)
}

fn collect_process_substitution_target_with_prefix(
    tokens: &[Token],
    source_start: usize,
    output: bool,
) -> Option<(ProcessSubstitution, usize)> {
    let mut index = source_start;
    let mut depth = 1usize;
    let mut case_depth = 0usize;
    while index < tokens.len() {
        let boundary = index == source_start || command_boundary_keyword_allowed(tokens, index);
        if boundary && tokens[index].kind == TokenKind::Keyword && tokens[index].value == "case" {
            case_depth += 1;
        } else if (boundary || follows_case_in_keyword(tokens, index))
            && is_case_end_keyword(tokens, index)
        {
            // `esac` right after the case's `in` closes the empty case
            // (parse.y:3428-3441 special_case_tokens) so `<(case x in
            // esac)` ends at its own `)` (rubash#336).
            case_depth = case_depth.saturating_sub(1);
        } else if case_depth == 0
            && tokens[index].kind == TokenKind::Keyword
            && tokens[index].value == "("
        {
            depth += 1;
        } else if case_depth == 0
            && tokens[index].kind == TokenKind::Keyword
            && tokens[index].value == ")"
        {
            depth -= 1;
            if depth == 0 {
                break;
            }
        }
        index += 1;
    }
    if index >= tokens.len() {
        return None;
    }

    let source = process_substitution_source(&tokens[source_start..index]);
    let operator = if output { ">" } else { "<" };
    let prefix = format!("{operator}(");
    let commands = parse(&crate::lexer::tokenize(&source)).commands;
    Some((
        ProcessSubstitution {
            target: format!("{prefix}{source})"),
            open_delimiter_metadata: delimiter_metadata(&prefix),
            open_delimiter: prefix,
            operator: operator.to_string(),
            operator_metadata: delimiter_metadata(operator),
            source,
            close_delimiter_metadata: delimiter_metadata(")"),
            close_delimiter: ")".to_string(),
            commands,
            output,
            word_index: None,
            redirect_fd: None,
        },
        index,
    ))
}

pub(super) fn process_substitution_source(tokens: &[Token]) -> String {
    let mut source = String::new();
    let mut pending_heredoc_delimiters: VecDeque<String> = VecDeque::new();
    let mut skip_next_semicolon = false;

    // Whether a line-break separator at `from` is one the canonical
    // reprint joins with the `;' spelling rather than a verbatim
    // newline: only the end of the body (a trailing separator separates
    // nothing — `echo bye ;`, rubash#1859). A break before a
    // closer/continuation keyword (esac / fi / done / then / else /
    // elif / do / `}' / `)') prints the verbatim newline instead: the
    // `;' spelling there is not re-parseable — the source string is
    // re-parsed when the substitution is parsed and again by the
    // respawned `rubash -c` child that runs the body, and the case
    // parser rejects a literal `;' after `in` (parse.y:1225-1236), so
    // the recomposed `case esac in ; esac` was misread as a literal
    // `;' and broke the #373/#381/#390 adjudication pin
    // `test_process_substitution_keeps_case_pattern_starting_with_esac`,
    // whose body is a real newline (oracle-verified: GNU accepts the
    // newline form, errors on the literal `;' form — rubash#4084).
    // GNU's own printer keeps the body's newlines (parse.y:4632
    // print_comsub), so the verbatim spelling is the faithful one.
    // `in` is deliberately absent from the list: `case x ; in` is a
    // GNU syntax error (oracle-verified), so a break before `in`
    // keeps the verbatim newline.
    let next_keeps_semicolon_spelling = |from: usize| -> bool {
        // Only the body's end keeps the `;' spelling: there is no
        // following token at all, so nothing after it is re-parsed.
        tokens[from + 1..]
            .iter()
            .all(|t| t.kind == TokenKind::Semicolon)
    };

    for (index, token) in tokens.iter().enumerate() {
        if skip_next_semicolon && token.kind == TokenKind::Semicolon {
            skip_next_semicolon = false;
            continue;
        }
        skip_next_semicolon = false;

        // rubash#564: a physical newline JOINED into the logical line by the
        // reader reaches the flat pass as a Semicolon with line_break=true.
        // GNU parse_comsub keeps the body verbatim (parse.y:4632 print_comsub
        // reprints the substitution with the body's own newlines), and the
        // source re-parses when the substitution executes — where a `;' is
        // only valid BETWEEN complete commands, never in the positions GNU
        // holds a bare newline: at the body's START (`cat <(\necho hi\n)`
        // produced a leading `;' → "unexpected token `;'") or doubled after
        // another `;'/`;;' (`;;\nesac' → ";; ;"). Fold ONLY those stray
        // positions to the verbatim `\n`; mid-body breaks fold to `\n`
        // by the #1024 rule below, breaks before a closer fold to `\n`
        // as well (rubash#4084: the `;' spelling there is not
        // re-parseable), and only the trailing separator keeps the `;'
        // spelling (`echo bye ;` — GNU-verified wt33/wt39 bytes).
        if token.kind == TokenKind::Semicolon
            && token.line_break
            && (source.is_empty() || source.ends_with(';') || source.ends_with('\n'))
        {
            if !source.is_empty()
                && !source.ends_with('\n')
                && !next_keeps_semicolon_spelling(index)
            {
                source.push('\n');
            }
            continue;
        }

        if token.kind == TokenKind::HereDocBody {
            if !source.ends_with('\n') {
                source.push('\n');
            }
            let body = token
                .value
                .strip_prefix(crate::lexer::QUOTED_HEREDOC_MARKER)
                .unwrap_or(&token.value);
            source.push_str(body.strip_prefix(DATA_DOLLAR).unwrap_or(body));
            if !source.ends_with('\n') {
                source.push('\n');
            }
            if let Some(delimiter) = pending_heredoc_delimiters.pop_front() {
                source.push_str(&delimiter);
                source.push('\n');
            }
            skip_next_semicolon = true;
            continue;
        }

        // rubash#1024: a bare physical newline mid-body is a canonical line
        // break (parse.y:4632 print_comsub reprints the body with its own
        // newlines), so it re-parses as `\n` rather than `;`: body
        // diagnostics then number from the enclosing command's line instead
        // of collapsing to line 1. An explicit `;` before the newline
        // (`a;\nb`) keeps the `;` spelling above — the canonical model
        // numbers that shape like GNU without a second separator.
        // rubash#1859: "mid-body" means between two commands.
        // rubash#4084: a break before a closer/continuation keyword is
        // no longer kept as `;' — the spelling is not re-parseable
        // (see next_keeps_semicolon_spelling), so it folds to the
        // verbatim `\n` like a mid-body break; only a break at the
        // body's end keeps the `;' spelling.
        if token.kind == TokenKind::Semicolon
            && token.line_break
            && !source.is_empty()
            && !source.ends_with(';')
            && !source.ends_with('\n')
            && !next_keeps_semicolon_spelling(index)
        {
            source.push('\n');
            continue;
        }

        // rubash#2522: the re-join must not invent whitespace across the
        // one boundary whose spacing is grammar-semantic: a `{name}` word
        // directly followed by a redirection operator is ONE redirector
        // (REDIR_WORD) — GNU read_token_word returns REDIR_WORD only when
        // the '<'/'>' immediately follows the '}' (parse.y:5826-5837), and
        // GNU's own printer re-prints every REDIR_VARASSIGN spelling glued
        // (print_cmd.c:1237-1297: `{%s}>&%d` at :1244, `{%s}>&%s` at :1260,
        // `{%s}>&-` at :1297). Operator→target spacing is re-parse-neutral
        // (`>& -` is still r_close_this), but `{w} >& 9` re-lexes as the
        // WORD `{w}` plus a plain fd-1 `>&9` dup. The procsub producer
        // executes this re-print as its body (rubash respawns `rubash -c`,
        // where GNU's fork gets the VERBATIM string, subst.c:6362
        // process_substitute → parse_and_execute), so the inserted space
        // made the producer's external child drop the varfd descriptor and
        // wire its fd 1 to the dup source. redirect_fd_var_prefix is the
        // parser's own column-adjacency test for exactly this boundary —
        // reuse it rather than restating the rule.
        let glued_var_redirector = redirect_fd_var_prefix(tokens, index).is_some();
        if !source.is_empty() && !source.ends_with('\n') && !glued_var_redirector {
            source.push(' ');
        }
        source.push_str(&token.raw);

        if token.kind == TokenKind::HereDoc {
            if let Some(delimiter) = tokens.get(index + 1) {
                pending_heredoc_delimiters.push_back(delimiter.value.clone());
            }
        }
    }

    source
}

pub(super) fn delimiter_metadata(delimiter: &str) -> Box<crate::parser::WordMetadata> {
    Box::new(crate::parser::WordMetadata::new(
        0,
        delimiter.to_string(),
        delimiter.to_string(),
    ))
}
