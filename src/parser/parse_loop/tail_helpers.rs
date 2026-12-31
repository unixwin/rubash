//! Leading-assignment reclassification, compound-body reparse, and time-prefix helpers.

use crate::lexer::{Token, TokenKind};
use std::rc::Rc;

use super::super::*;
use super::folding::*;
use super::{parse_with_options, ParseLoopOptions, ParseState};

/// rubash#1661: restore the parse-time assignment classification of a
/// timed command's inner words.
///
/// GNU's grammar gives the timed pipeline its own simple command
/// (parse.y: the `time` production's pipeline is built from command ->
/// simple_command, whose leading assignment words the grammar itself
/// separates; execute_cmd.c execute_simple_command then applies them
/// as prefix assignments, or as the command's whole effect when no
/// command name follows). rubash instead lexes `time` as the simple
/// command's name word and folds the keyword away afterwards (here,
/// and again in the executor's `time` name-dispatch). While `time`
/// occupied the name slot, handle_token saw a non-empty word list, so
/// every following assignment token stayed a plain command word; the
/// stripped inner command then dispatched its first assignment word
/// (`x=1`) as a command name — 127 "command not found" — and never
/// applied the assignment at all.
///
/// Re-run exactly the classification handle_token applies to a
/// standalone simple command: leading assignment words become prefix
/// assignments, in source order, with the same name/value/raw-RHS
/// split token_actions performs (extglob LHS patterns recorded the
/// same way).
///
/// The classification gate has TWO recorded forms, because the first
/// restore attempt (kind-only) never fired: the lexer DOES flag the
/// token TokenKind::Assignment (word.rs finish_word_token, via
/// general.c:480 assignment() on the raw token), but handle_token's
/// Assignment arm — seeing a non-empty word list, with `time` in the
/// name slot — records the word with word_kinds = TokenKind::Word
/// (token_actions.rs, the pushed-word arm): in command-word position
/// the word IS a command word, so the kind record is rewritten and
/// the Assignment flag is lost before any fold runs (on every entry
/// path, file and -c alike). What survives is the word's recorded
/// RAW spelling in word_metadata, so the gate re-applies the lexer's
/// own predicate — crate::lexer::is_assignment, the same function
/// finish_word_token classified with — to that raw text. This is
/// parse-time classification on the source spelling, quotes intact:
/// a quoted 'x=1' and a quote-carrying a''=b fail the predicate exactly as
/// the lexer judged them and stay command names. It is NOT the
/// execution-time re-derivation from de-quoted, expanded values the
/// executor's assignment_dispatch forbids — by the time a value is
/// expanded the quote evidence is gone; here it is not.
///
/// One word family deliberately stays in the word list:
/// - Array-element words (`name[sub]=v`): push_command_word records
///   them through a separate channel and the executor consumes the
///   leading run itself (strip_invalid_env_assignment_prefixes /
///   execute_assignment_or_comment_command) — `time arr[0]=x` already
///   behaves per GNU untouched.
///
/// Compound values (values carrying COMPOUND_ASSIGNMENT_MARKER) DO
/// restore: the marker word embeds the whole verbatim compound text,
/// which is everything the Assignment-token path records for the
/// atomic form (an assignment whose value carries the marker — the
/// executor's assignment application interprets it as a compound
/// assignment). The split form additionally recorded a
/// compound_assignments entry through token spans; such nodes are
/// refused by the gate above before this loop runs, as before.
pub(crate) fn reclassify_leading_assignment_words(command: &mut CommandNode) {
    if !command.assignments.is_empty()
        || !command.compound_assignments.is_empty()
        || !command.array_element_assignments.is_empty()
    {
        return;
    }
    // Legacy nodes without a recorded token kind per word carry no
    // classification to restore.
    if command.word_kinds.len() != command.words.len() {
        return;
    }
    let metadata_aligned = command.word_metadata.len() == command.words.len();
    let mut consumed = 0usize;
    while consumed < command.words.len()
        && (command.word_kinds[consumed] == TokenKind::Assignment
            || (metadata_aligned
                && crate::lexer::is_assignment(&command.word_metadata[consumed].raw)))
    {
        let (name, value, raw_rhs) = {
            let word = &command.words[consumed];
            let Some((name, value)) = word.split_once('=') else {
                break;
            };
            if name.contains('[') {
                break;
            }
            let raw_rhs = if metadata_aligned {
                command.word_metadata[consumed]
                    .raw
                    .split_once('=')
                    .map_or_else(|| value.to_string(), |(_, raw)| raw.to_string())
            } else {
                value.to_string()
            };
            (name.to_string(), value.to_string(), raw_rhs)
        };
        let pattern_name = name.strip_suffix('+').unwrap_or(&name).to_string();
        // rubash#3224: this reclassification has no token at hand; the
        // word's patterns were already recorded (and gate-stamped) by
        // the word intake under their word index, so inherit the stamp
        // from that record — unstamped words stay unstamped.
        let read_gate_on = command
            .extglob_patterns
            .iter()
            .filter(|pattern| pattern.word_index == Some(consumed))
            .any(|pattern| pattern.read_gate_on);
        record_extglob_patterns_for_assignment(
            command,
            &pattern_name,
            &value,
            &raw_rhs,
            None,
            read_gate_on,
        );
        command.insert_assignment_with_raw(name, value, raw_rhs);
        consumed += 1;
    }
    if consumed > 0 {
        command.words.drain(..consumed);
        command.word_kinds.drain(..consumed);
        if metadata_aligned {
            command.word_metadata.drain(..consumed);
        }
    }
}

pub(super) fn command_allows_compound_start(command: &CommandNode) -> bool {
    command_is_empty(command) || command_is_pending_inversion(command)
}

/// GNU parse.y: an assignment word is a prefix of a SIMPLE command only
/// (simple_command: cmd_prefix_element* — assignments and redirects —
/// followed by cmd_name/cmd_word), never of a compound command. After
/// `A=1`, a following `if`/`for`/`case`/`while`/`((`/`{`/`(` is an
/// ordinary word or a syntax error, never a compound start: GNU 5.3.20
/// rejects `A=1 (echo)`, `A=1 if …`, `A=1 for …`, `A=1 case …`,
/// `A=1 ((…))` and `A=1 { …; }` alike (rc 2, rubash#1354). The extglob
/// spelling `x=plugin::@(disable|enable|load)` is not a counterexample:
/// with extglob on, `@(…)` is part of the assignment WORD at lex time
/// (one token, no subshell); with extglob off it errors like the rest.
/// (An earlier reading of audit #452 generalized that lexer fact into
/// a parser admission — that is what this fixes.)
///
/// Compound-body re-parse that keeps the enclosing parse's diagnostic
/// context. Body token slices carry absolute script-line positions, and
/// GNU yyerror echoes the whole physical input line (parse.y:6813-6824
/// print_offending_line over shell_input_line), so a syntax error raised
/// inside a compound body must slice the ORIGINAL source text, not join
/// the body fragment (`{ :; ; }' is echoed in full, not as `: ; ;').
/// Callers without source context (alias/coproc reparses) pass None/0
/// and keep the fragment-join fallback.
pub(in crate::parser) fn parse_body_with_diagnostics(
    tokens: &[Token],
    source: Option<&Rc<str>>,
    source_line_offset: usize,
) -> Vec<CommandNode> {
    parse_with_options(
        tokens,
        ParseLoopOptions {
            // Rc clone: refcount bump, not a text copy (see
            // ParseLoopOptions::diagnostic_text docs).
            diagnostic_text: source.cloned(),
            source_line_offset,
            ..ParseLoopOptions::default()
        },
    )
    .commands
}

/// True when the separator at `index` (a `;'/`&' token with
/// `line_break == false`) has no completed command immediately before it:
/// list start (`index == 0`, also the start of any compound-body token
/// slice), or the previous token is itself a separator/connector, or a
/// redirection operator still expecting its word operand. Mirrors the
/// GNU list grammar (parse.y:1264-1290), where a separator is only
/// grammatical directly after a completed `list1`.
pub(in crate::parser) fn command_is_pending_inversion(command: &CommandNode) -> bool {
    if !command.inverted {
        return false;
    }
    let mut without_inversion = command.clone();
    without_inversion.inverted = false;
    command_is_empty(&without_inversion)
}

pub(super) fn push_compound_command(state: &mut ParseState, mut command: CommandNode) {
    let prefix = std::mem::take(&mut state.current_cmd);
    if command_is_pending_inversion(&prefix) {
        command.inverted = !command.inverted;
        command.line = command.line.or(prefix.line);
    }
    // No assignment-prefix merge: the compound gates
    // (command_allows_compound_start) admit only an empty or
    // inversion-pending prefix, because GNU's grammar attaches
    // assignment prefixes to simple commands only (rubash#1354).
    state.ast.commands.push(command);
    state.current_cmd = CommandNode::new();
}

/// Whether the command position at `start` was opened by a pipe
/// connector (`|` or `|&`). GNU parse.y:3286
/// (time_command_acceptable): for a `;`/`\n` predecessor the rule
/// consults token_before_that, so newline separators between the
/// pipe and the head are stepped over — a pipeline continues
/// across them. Any other token ends the walk: it opened (or
/// already fills) this command position.
pub(super) fn time_head_follows_pipe(tokens: &[Token], start: usize) -> bool {
    let mut index = start;
    while let Some(prev) = index.checked_sub(1) {
        index = prev;
        let token = &tokens[prev];
        if token.kind == TokenKind::Semicolon && token.line_break {
            continue;
        }
        return matches!(token.kind, TokenKind::Pipe | TokenKind::PipeErr);
    }
    false
}

pub(in crate::parser) fn parse_time_prefixed_compound_command(
    tokens: &[Token],
    start: usize,
) -> Option<(CommandNode, usize)> {
    tokens.get(start)?;
    // The `time` head must be the reserved word (mirrors the gate in
    // time_prefixed_shell_command_allows_simple_pipeline): callers that
    // dispatch on the token VALUE (coproc / function body parsers) must
    // not fold a plain-word `time` — e.g. one the lexer reclassified
    // under a POSIX pass (parse.y:3286, rubash#1520).
    if !is_keyword(tokens, start, "time") {
        return None;
    }
    // GNU parse.y:3286 time_command_acceptable: `|' is not an
    // acceptable predecessor — the timespec production hangs off
    // pipeline_command (parse.y:1416), and a pipeline's later
    // elements derive from `command` alone, so after a pipe
    // connector the recorded `time` keyword is an ordinary command
    // NAME and a following compound is argument text, not a timed
    // command (rubash#1839: `echo hi | time { echo x; }` is GNU's
    // `syntax error near unexpected token `}'`, rc 2). The check is
    // on the token that opened this command position: step back
    // over newline separators (a pipeline continues across them;
    // GNU's own rule consults token_before_that for exactly the
    // ';'/'\n' predecessor case) to the connector that began this
    // unit. Callers on a fresh command position (list head, group
    // body slice, function body) see no pipe there and admit as
    // before; the recursive second-head call sees the first head's
    // own tokens (TIME/TIMEOPT in GNU's table), never a pipe.
    if time_head_follows_pipe(tokens, start) {
        return None;
    }
    // rubash#1548: operand window per parse.y special_case_tokens —
    // see scan_time_prefix_tokens. A quoted '-p' is the timed
    // command's name, never time's option.
    let scan = scan_time_prefix_tokens(tokens, start);
    let posix_format = scan.posix_format;
    let inverted = scan.inverted;
    let mut prefix_words = Vec::new();
    let mut prefix_word_metadata = Vec::new();
    let mut i = start + 1;
    while i < scan.next {
        prefix_word_metadata.push(build_word_metadata(
            prefix_words.len(),
            &tokens[i].value,
            &tokens[i].raw,
        ));
        prefix_words.push(tokens[i].value.clone());
        i += 1;
    }

    let (mut command, next_i) = if is_keyword(tokens, i, "time") {
        // parse.y: the timespec production is recursive
        // (pipeline_command: timespec pipeline_command), so a second
        // recorded `time` head after the first head's operand window
        // introduces the inner timed command — compound or simple —
        // exactly as the first did (rubash#1805: `time time if …`,
        // `time time ((…))`, … all parse in GNU).
        parse_time_prefixed_compound_command(tokens, i)?
    } else if is_keyword(tokens, i, "for") {
        parse_for_command(tokens, i, None, 0)?
    } else if is_keyword(tokens, i, "if") {
        parse_if_command_standalone(tokens, i, None, 0)?
    } else if tokens
        .get(i)
        .is_some_and(|token| matches!(token.value.as_str(), "while" | "until"))
    {
        parse_loop_command(tokens, i, None, 0).map(|(command, next, _unclaimed)| (command, next))?
    } else if is_keyword(tokens, i, "case") {
        parse_case_command(tokens, i, None, 0)?
    } else if is_keyword(tokens, i, "select") {
        parse_select_command(tokens, i, None, 0)?
    } else if is_keyword(tokens, i, "coproc") {
        parse_coproc_command(tokens, i)?
    } else if let Some(parsed) = parse_function_command(tokens, i) {
        parsed
    // rubash#3557: `[[` is syntax only unquoted — a `'[['` word is a
    // command name (`[[: command not found`).
    } else if tokens
        .get(i)
        .is_some_and(|token| is_unquoted_operator(token, "[["))
    {
        parse_conditional_command(tokens, i, None, 0)?
    } else if is_keyword(tokens, i, "{")
        || tokens.get(i).is_some_and(|token| {
            token.kind == TokenKind::Keyword
                && token.value.starts_with('{')
                && token.value.ends_with('}')
        })
    {
        parse_brace_group_command(tokens, i, None, 0)?
    } else if let Some(parsed) = parse_arithmetic_command(tokens, i) {
        parsed
    } else if is_keyword(tokens, i, "(") {
        parse_subshell_command(tokens, i, None, 0)?
    } else {
        return None;
    };

    let pipe = command.pipe.take();
    let and_or = command.and_or.take();
    let background = command.background;
    command.background = false;
    let mut timed = CommandNode::new();
    timed.line = tokens.get(start).map(|token| token.position);
    timed.logical_line = tokens.get(start).map(|token| token.logical_line);
    timed.pipe = pipe;
    timed.and_or = and_or;
    timed.background = background;
    timed.time_command = Some(TimeCommand {
        keyword: tokens[start].value.clone(),
        keyword_metadata: Box::new(build_word_metadata(
            0,
            &tokens[start].value,
            &tokens[start].raw,
        )),
        prefix_words,
        prefix_word_metadata,
        command: Box::new(command),
        posix_format,
        inverted,
        keyword_was_plain_word: false,
    });
    Some((timed, next_i))
}

/// The 1-based `line` of `text`, verbatim. Token positions are line
/// numbers (parse.y `line_number`), so diagnostic line echo is a line
/// lookup, not a byte-offset slice (rubash#204).
pub(in crate::parser) fn source_line_by_number(text: &str, line: usize) -> Option<String> {
    let line = line.checked_sub(1)?;
    text.lines().nth(line).map(str::to_string)
}
