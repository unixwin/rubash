use crate::executor::markers::PARSE_ERROR_FIELD_SEP;
use crate::lexer::{Token, TokenKind};
use std::rc::Rc;

use super::*;

mod compound;
mod error_nodes;
mod folding;
mod tail_helpers;
pub(crate) use tail_helpers::reclassify_leading_assignment_words;
use tail_helpers::{command_allows_compound_start, push_compound_command};
pub(in crate::parser) use tail_helpers::{
    command_is_pending_inversion, parse_body_with_diagnostics,
    parse_time_prefixed_compound_command, source_line_by_number,
};
#[cfg(test)]
mod tests;

use compound::try_parse_compound_start;
use error_nodes::*;
pub(in crate::parser) use error_nodes::{
    first_mismatched_closer, mismatched_closer_node, offending_line_text,
    push_unexpected_token_error, push_unexpected_token_error_named, unclosed_brace_eof_node,
    unclosed_keyword_eof_node, unclosed_paren_eof_node,
};
pub(crate) use folding::scan_time_prefix_tokens;
pub(crate) use folding::scan_time_prefix_words;
use folding::*;

#[derive(Default)]
pub struct ParseLoopOptions {
    /// Treat a ")" or ";;" at command position as a syntax error that aborts
    /// the remaining input (GNU YYABORT). Enabled for eval reparse.
    pub stray_close_is_error: bool,
    /// The ORIGINAL text being parsed, when the caller has it (eval reparse).
    /// GNU echoes the offending input line verbatim; token reconstruction
    /// cannot recover the original spacing, so the guard slices this text.
    /// Shared by reference count: compound-body re-parses thread the SAME
    /// buffer (nvm.sh -n re-parses ~1500 nested bodies; cloning the String
    /// per body copied 259.5MB and dominated the parse phase — GNU keeps
    /// ONE input string for the whole parse, parse.y shell_input_line).
    pub source_text: Option<Rc<str>>,
    /// Pre-alias-expansion text for the same parse, when the caller spliced
    /// aliases into `source_text` first (grouped driver). GNU's y.error echoes
    /// the input line as read — `math1)`, not its expansion
    /// `echo $( date ))` — so diagnostics slice this text when present.
    /// Lines align with `source_text` because group splices preserve line
    /// structure.
    pub diagnostic_text: Option<Rc<str>>,
    /// How much the caller shifted token positions by before parsing, so the
    /// guard can map a token position back to the source-text byte offset.
    pub source_line_offset: usize,
}

pub(super) struct ParseState {
    pub(super) ast: Ast,
    pub(super) current_cmd: CommandNode,
    pub(super) in_subshell: bool,
    /// ParseLoopOptions::stray_close_is_error, carried so the extracted
    /// command loop (run_command_loop) reads it without the options bag.
    pub(super) stray_close_is_error: bool,
    /// Inline section parsing (GNU single-pass model): while Some, the
    /// command loop stops at the enclosing compound's closer keyword
    /// instead of treating it as an error/unexpected token. See
    /// run_inline_section.
    pub(super) section_stop: SectionStop,
    /// The compound-boundary stack over the tokens the loop iterates on
    /// while a section is open. A successfully parsed nested compound is
    /// skipped wholesale (next_i jump), and its keyword frames are net
    /// balanced, so the stack only stays non-empty for the pathological
    /// not-consumed-compound shapes the slice scanner also shields.
    pub(super) section_stack: Vec<&'static str>,
    /// First token index of the open section (0 for whole parses): bounds
    /// the backward error-helper walks so an error inside a section reads
    /// the same tokens the old body slice contained.
    pub(super) section_token_start: usize,
    /// Unclosed `$(` depth contributed by word tokens seen so far. The
    /// lexer does not fold every multi-line substitution (comsub-posix
    /// tests), so the matching `)` legitimately arrives later as a
    /// top-level token; while this is > 0 a `)` is consumed as that
    /// closer instead of being reported as a stray.
    pub(super) pending_comsub: usize,
    /// Parsed command lists held by enclosing compound frames that are
    /// not yet reachable from `ast`/`current_cmd` — an if/elif condition
    /// list while the following body section is parsed inline. GNU
    /// gathers heredoc bodies at the newline into redirect nodes the
    /// single yyparse run already built (parse.y:3648-3654
    /// gather_here_documents; make_cmd.c make_here_document); rubash's
    /// body token is emitted after the header line's last token — past
    /// `then` — so the HereDocBody token action must be able to claim
    /// pending slots in these frames too, in push (stream) order
    /// (rubash#2682).
    pub(super) heredoc_frames: Vec<Vec<CommandNode>>,
    /// Caller command state parked by `run_inline_section` while a
    /// section runs (rubash#2682): commands read BEFORE the compound
    /// whose section is executing — e.g. a command sharing the header
    /// line, whose heredoc bodies are gathered inside the section.
    /// Searched before `heredoc_frames`: a parked caller's `<<`
    /// operators precede the section compound's own in stream order.
    pub(super) heredoc_caller_frames: Vec<Vec<CommandNode>>,
    /// Original input text (options.diagnostic_text falling back to
    /// source_text) so a `syntax error near unexpected token 'X'` node can
    /// echo the physical offending line the way parse.y y.error does —
    /// token reconstruction cannot recover the original whitespace.
    /// Rc<str> (see ParseLoopOptions::source_text): the nested compound
    /// parsers share this handle instead of cloning the text per body.
    pub(super) diagnostic_text: Option<Rc<str>>,
    /// options.source_line_offset: how far token positions were shifted,
    /// so a diagnostic computed from `diagnostic_text` line counts maps
    /// back to absolute script lines.
    pub(super) source_line_offset: usize,
}

/// Parse tokens into an AST
pub fn parse(tokens: &[Token]) -> Ast {
    parse_with_options(tokens, ParseLoopOptions::default())
}

/// Options for the parse loop. The stray-close guard reports a top-level
/// ")" that does not close a pending `$(` — a multi-line substitution the
/// lexer did not fold leaves its closer as a top-level token
/// (comsub-posix.tests), and `pending_comsub` lets the guard distinguish
/// that case from a real syntax error such as `echo x)`.
pub fn parse_with_options(tokens: &[Token], options: ParseLoopOptions) -> Ast {
    let mut state = ParseState {
        ast: Ast {
            commands: Vec::new(),
        },
        current_cmd: CommandNode::new(),
        in_subshell: false,
        stray_close_is_error: options.stray_close_is_error,
        section_stop: SectionStop::None,
        section_stack: Vec::new(),
        section_token_start: 0,
        pending_comsub: 0,
        heredoc_frames: Vec::new(),
        heredoc_caller_frames: Vec::new(),
        diagnostic_text: options
            .diagnostic_text
            .clone()
            .or_else(|| options.source_text.clone()),
        source_line_offset: options.source_line_offset,
    };

    run_command_loop(tokens, &mut state, 0);

    if !command_is_empty(&state.current_cmd) {
        state.ast.commands.push(state.current_cmd);
    }
    state.ast.commands = fold_command_list(state.ast.commands);
    mark_parse_time_extglob_errors(&mut state.ast, tokens);
    state.ast
}

/// The command-list loop shared by whole parses and inline sections (GNU
/// parse.y:1264 list grammar): walks `tokens` from `start`, pushing
/// completed commands into `state.ast.commands`. Returns the index it
/// stopped at — tokens.len() when the input ran out, or the closer token
/// that ended an open section (state.section_stop). GNU anchor: GNU's
/// parser consumes a compound body's tokens with the SAME yyparse run
/// (parse.y:1037-1054 if_command: the body is a compound_list shifted
/// from the live token stream) — this runner is that shared pass; the
/// old model re-walked every body once to find its closer and again to
/// parse it, which multiplied token work by the nesting depth.
pub(super) fn run_command_loop(tokens: &[Token], state: &mut ParseState, start: usize) -> usize {
    // rubash#1801: nested sections re-enter this loop once per nesting
    // level, so this is the parser's recursion hub — grow the host
    // thread's stack on demand instead of overflowing it
    // (src/stack_growth.rs).
    crate::stack_growth::ensure_stack(|| run_command_loop_walk(tokens, state, start))
}

fn run_command_loop_walk(tokens: &[Token], state: &mut ParseState, start: usize) -> usize {
    state.section_token_start = start;
    let mut i = start;
    while i < tokens.len() {
        let section_stack_before = state.section_stack.len();
        // Inline-section closer check (GNU grammar position): the slice
        // scanner this replaces (parse_if_section & siblings) stopped at
        // exactly the tokens matching `stack.is_empty() &&
        // boundary-allowed keyword in stop set`; the loop only iterates
        // section-level tokens (nested compounds are skipped via next_i
        // jumps and their keyword frames are net balanced — see the
        // truncate after try_parse_compound_start), so this predicate
        // fires on the same token the scanner chose.
        if state.section_stop != SectionStop::None && section_stop_hit(tokens, i, state) {
            return i;
        }
        if state.section_stop != SectionStop::None {
            update_compound_boundary_stack(tokens, i, &mut state.section_stack);
        }
        // A word token whose text ends inside an unclosed `$(` leaves its
        // `)` closer to arrive as a later top-level token.
        if matches!(
            tokens[i].kind,
            TokenKind::Word | TokenKind::CommandSubst | TokenKind::Assignment
        ) {
            // Gate the residual on the corrected balancer (skip.rs): it knows
            // the `case WORD in' chain (GNU special_case_tokens,
            // parse.y:3369-3386 + 3433-3441 — `case W in esac' is the empty
            // case whose `)` closes the substitution), while
            // unclosed_command_substitution_depth (continuation.rs) does not
            // and reports a false residual of 1 for a folded token like
            // `v=$(case x in esac)' (rubash#284). That phantom residual made
            // the guard below swallow the line's real `;;'/`)' tokens as
            // closers and run `... echo hi;; esac)` instead of GNU's
            // `syntax error near unexpected token `;;''.
            // Admission: every `return false` arm of
            // command_substitutions_balanced (skip.rs) opens with an
            // unquoted `$` (unterminated `${`, unterminated `$(`) or a
            // backtick — a token raw with neither byte provably balances,
            // so the scan is skipped (GNU anchor: parse.y:3557 read_token
            // derives comsub state from the token text itself; this gate
            // only skips scans whose answer is provably "balanced").
            let balanced = if tokens[i].raw.contains('$') || tokens[i].raw.contains('`') {
                crate::lexer::command_substitutions_balanced(&tokens[i].raw)
            } else {
                true
            };
            if !balanced {
                state.pending_comsub +=
                    crate::lexer::unclosed_command_substitution_depth(&tokens[i].raw);
            }
        }
        if state.pending_comsub > 0
            && [")", ";;", ";&", ";;;&"]
                .iter()
                .any(|op| super::is_unquoted_operator(&tokens[i], op))
        {
            // Still inside an unfolded `$(` body: `)` is its closer and
            // case terminators belong to the body's own case syntax —
            // neither is a top-level stray. A quoted `')'` is word text
            // (rubash#128), never a closer.
            if super::is_unquoted_operator(&tokens[i], ")") {
                state.pending_comsub -= 1;
            }
            i += 1;
            continue;
        }
        // GNU parse.y: a ')' or a case clause terminator at command position
        // is a syntax error that aborts the remaining input ("case x in
        // esac)" -- the empty case list closes at esac and the ')' is
        // unexpected). The parser used to drop the token silently and run
        // the rest of the line as a simple command.
        // A `)` at top level is always stray: subshell and case-pattern
        // closers are consumed inside their own constructs (in_subshell is
        // set while a `( ... )` body is open), so any `)` reaching the main
        // loop — at command start or mid-command (`echo x)`) — is GNU's
        // `syntax error near unexpected token `)''. Case terminators
        // (`;;', `;&', `;;;&') are likewise consumed by
        // parse_case_command inside a case body, so ANY one reaching the
        // main loop is stray — at command start (`f() { ;; }') or
        // mid-command (`echo ;;'), where GNU's grammar also rejects it.
        if (matches!(tokens[i].raw.as_str(), ";;" | ";&" | ";;;&"))
            || (state.stray_close_is_error
                && super::is_unquoted_operator(&tokens[i], ")")
                && !state.in_subshell)
        {
            // An already-failed command owns the report (GNU yyerror
            // fired at the FIRST offending token): a stray terminator
            // after an errored compound — `[[ a == ]];;' — must not
            // replace the compound's diagnostic with its own
            // (rubash#2750).
            if state
                .ast
                .commands
                .last()
                .is_some_and(|command| command.has_parse_error_marker())
            {
                // Fall through to normal token handling; the error
                // node suppresses the whole unit at execution.
            } else {
                push_unexpected_token_error(state, tokens, i);
                break;
            }
        }

        // GNU parse.y:1264-1290 (list grammar): every `;' (and `&')
        // separator must follow a COMPLETED list1 immediately —
        // `list1 ';' newline_list list1', with list0's terminal form
        // `list1 ';' newline_list' allowing only newlines after the final
        // separator. A `;' at list start (`; :'), after another separator
        // (`: ; ;'), or after a newline (`:' NEWLINE `;': the newline
        // already terminated the list1, and no production admits a `;'
        // there) is `syntax error near unexpected token `;''. Newline
        // separator tokens (line_break) are the linebreak production and
        // remain legal wherever they appear. `&' follows the same rules
        // (parse.y:1281-1285). A redirection operator still expecting its
        // word operand also cannot precede a separator (`echo > ;').
        if matches!(tokens[i].kind, TokenKind::Semicolon | TokenKind::Background)
            && !tokens[i].line_break
            && separator_lacks_preceding_command(tokens, i, state.section_token_start)
        {
            push_unexpected_token_error(state, tokens, i);
            break;
        }

        if let Some(next_i) = try_parse_compound_start(tokens, i, state) {
            // GNU parse.y: a complete compound command (including its
            // trailing redirections) must be followed by a command
            // connector — ';', '&', a newline, '|', '&&' or '||'. A token
            // that would start the next command without one is a syntax
            // error: `{ a; } { b; }', `x() { :; } > f { ...; }' and
            // `if ...; fi echo' all report "syntax error near unexpected
            // token `X'".
            let separated = next_i > 0
                && matches!(
                    tokens[next_i - 1].kind,
                    TokenKind::Semicolon
                        | TokenKind::Pipe
                        | TokenKind::PipeErr
                        | TokenKind::And
                        | TokenKind::Or
                        | TokenKind::Background
                );
            let already_error = state
                .ast
                .commands
                .last()
                .is_some_and(|command| command.has_parse_error_marker());
            // rubash#305: a redirection OPERATOR the compound's own
            // trailing-redirect collector stopped at is not "the next
            // command" — in GNU it starts another redirection of the
            // compound (parse.y:672+ `command: ... redirection`), so the
            // grammar error is the missing WORD operand, diagnosed by the
            // shared dangling-operand rules (`done <<EOF>#c` gathers the
            // body at the NEWLINE and reports `newline' on the
            // post-gathering line; `done << ;` reports `;', ...). Only
            // when an operand exists (collector break for another reason)
            // does the unexpected-token fallback keep its old reading.
            if !separated
                && !already_error
                && command_is_empty(&state.current_cmd)
                && tokens.get(next_i).is_some_and(|next| {
                    matches!(
                        next.kind,
                        TokenKind::RedirectIn
                            | TokenKind::RedirectOut
                            | TokenKind::Append
                            | TokenKind::RedirectErr
                            | TokenKind::RedirectErrAppend
                            | TokenKind::HereDoc
                            | TokenKind::HereString
                    )
                })
            {
                if let Some(error) = super::token_actions::missing_redirect_target_node(
                    tokens,
                    next_i,
                    state.diagnostic_text.as_deref(),
                    state.source_line_offset,
                ) {
                    let pop_line = tokens[next_i].position;
                    while state
                        .ast
                        .commands
                        .last()
                        .is_some_and(|command| command.line == Some(pop_line))
                    {
                        state.ast.commands.pop();
                    }
                    state.current_cmd = error;
                    break;
                }
            }
            // rubash#460: a reserved word DIRECTLY after a closed `[[ ]]` /
            // `(( ))` (or any compound-closer token in
            // reserved_word_acceptable's set) is grammatical without a `;'
            // terminator: compound_list's `newline_list list1' production
            // (parse.y:1262) accepts a single pipeline_command with no
            // terminator, and reserved_word_acceptable (parse.y:5899-5940,
            // ARITH_CMD and COND_END in the predecessor set) recognizes the
            // reserved word there — `if [[ $x == y ]] then' inside a
            // function body (cond.tests:230,
            // shell_function_n_shortcuts/.shortcut). After a plain WORD the
            // word is still an argument (`if true then' stays rejected), and
            // after `]]' any non-reserved word keeps the old error.
            //
            // rubash#2646: the exemption is not `then'/`do'-only. GNU's
            // CHECK_FOR_RESERVED_WORD (parse.y:3168) treats EVERY reserved
            // word alike at a command boundary — the grammar level that
            // owns the current section then decides whether that word is
            // legal there (an if-body's `fi'/`elif'/`else' closes or
            // continues the clause; a stray one errors at that level).
            // The #460 value set only covered the CONDITION position, so
            // a body-level compound (`if ((1)) then ((2)) fi',
            // arith.tests:351; `if true; then (echo s) fi') still died
            // here before the section stop could accept its closer.
            // `command_boundary_keyword_allowed' is the predecessor half
            // of reserved_word_acceptable; this guard is the word half.
            let reserved_follows_compound = tokens.get(next_i).is_some_and(|next| {
                next.kind == TokenKind::Keyword
                    && crate::lexer::is_keyword(&next.value)
                    && super::command_boundary_keyword_allowed(tokens, next_i)
            });
            if !separated
                && !already_error
                && !reserved_follows_compound
                && command_is_empty(&state.current_cmd)
                && tokens.get(next_i).is_some_and(|next| {
                    !matches!(
                        next.kind,
                        TokenKind::Semicolon
                            | TokenKind::Pipe
                            | TokenKind::PipeErr
                            | TokenKind::And
                            | TokenKind::Or
                            | TokenKind::Background
                            | TokenKind::HereDocBody
                            | TokenKind::Eof
                    )
                })
            {
                push_unexpected_token_error(state, tokens, next_i);
                break;
            }
            // A folded compound whose body carries a parse-error node fails
            // the whole logical line: GNU yyparse reads the complete command
            // list before executing any of it, so nothing earlier on the
            // compound's own script lines runs either (`echo one; { :; } }'
            // prints nothing — rubash#285 side-fix). Hoist the inner error
            // node to the top level, drop the commands parsed from the
            // compound's lines, and stop reading the input like yyerror's
            // jump to top level.
            if let Some(error) = state
                .ast
                .commands
                .last()
                .and_then(compound_body_parse_error)
                .cloned()
            {
                let compound_line = tokens.get(i).map(|token| token.position);
                match compound_line {
                    Some(line) => {
                        while state
                            .ast
                            .commands
                            .last()
                            .is_some_and(|command| command.line.is_some_and(|l| l >= line))
                        {
                            state.ast.commands.pop();
                        }
                    }
                    None => {
                        state.ast.commands.pop();
                    }
                }
                // rubash#1093: an extglob-gate `(' error is not a settled
                // parse failure — a runtime `shopt -s extglob` on an
                // earlier line can make the command valid by the time it
                // executes, and the executor reparses it then. Keep
                // reading the remaining commands so they exist in the
                // AST; if the flip never comes, the executor's diagnostic
                // still aborts with status 2 before any of them runs,
                // which is GNU's net outcome for a real syntax error.
                let gate_error = error
                    .get_assignment("__RUBASH_PARSE_ERROR_NEAR__")
                    .is_some_and(|spec| {
                        spec.split(PARSE_ERROR_FIELD_SEP)
                            .next()
                            .is_some_and(|token| token == "(")
                    });
                state.ast.commands.push(error);
                if gate_error {
                    i = next_i;
                    continue;
                }
                break;
            }
            // A successfully parsed compound's keyword frames are net
            // balanced (`if..fi`, `case..esac`, `{..}`), exactly like the
            // slice scanner's stack after walking the same region, so the
            // frames this iteration's opener pushed are discarded instead
            // of being left open (which would suppress every later stop).
            state.section_stack.truncate(section_stack_before);
            i = next_i;
            continue;
        }
        match handle_token(tokens, &mut i, state) {
            TokenAction::Advance => i += 1,
            TokenAction::Continue => continue,
            TokenAction::Break => break,
        }
    }

    i
}

/// The post-loop fold passes over one command list (whole parse or inline
/// section body): gated exactly as when they lived inline in
/// parse_with_options.
pub(super) fn fold_command_list(commands: Vec<CommandNode>) -> Vec<CommandNode> {
    // Fast-exit admissions: each fold below is a whole-list pass whose map
    // is the identity for commands lacking its trigger field, so a list
    // with no trigger anywhere returns unchanged — skipping the
    // per-command rebuild. (GNU anchor: the folds model grammar
    // productions the token stream already proved absent; a list with no
    // pipe connector has no pipeline production to fold — parse.y:1337ff
    // — and so on for `time'/`!'/`&&'/`&'. nvm.sh -n runs 1578
    // parse_with_options calls for nested bodies whose commands carry no
    // trigger at all; the six unconditional passes cost 468ms of its
    // 848ms parse phase.)

    let has_pipeline = commands.iter().any(|command| command.pipe.is_some());
    let c = if has_pipeline {
        fold_pipeline_commands(commands)
    } else {
        commands
    };
    // time_prefix_from_command fires only when a command's first word is
    // the literal `time'; fold_time_pipeline_commands looks through
    // pipeline_command stages' first words, fold_time_simple_commands at
    // the command's own words — the gate covers both.
    let has_time_prefix = c.iter().any(|command| {
        command.words.first().is_some_and(|word| word == "time")
            || command
                .pipeline_command
                .as_ref()
                .and_then(|pipeline| pipeline.stages.first())
                .and_then(|stage| stage.words.first())
                .is_some_and(|word| word == "time")
    });
    let c = if has_time_prefix {
        fold_time_pipeline_commands(c)
    } else {
        c
    };
    let c = if has_time_prefix {
        fold_time_simple_commands(c)
    } else {
        c
    };
    let has_inverted = c.iter().any(|command| command.inverted);
    let c = if has_inverted {
        fold_inverted_commands(c)
    } else {
        c
    };
    let has_and_or = c.iter().any(|command| command.and_or.is_some());
    let c = if has_and_or {
        fold_and_or_list_commands(c)
    } else {
        c
    };
    let has_background = c.iter().any(|command| command.background);
    if has_background {
        fold_background_commands(c)
    } else {
        c
    }
}

/// The innermost `__RUBASH_PARSE_ERROR__`-marked command inside a folded
/// compound's body (brace group, function body, case clause bodies), or the
/// command itself when it is the error node. The main loop uses this to fail
/// the whole logical line the way GNU's yyparse does.
/// Which closer set an inline section stops at. Mirrors the stop sets of
/// the slice scanners this replaces (find_if_then / parse_if_section).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum SectionStop {
    None,
    /// An `if`/`elif` condition: stops at the `then` keyword.
    IfCondition,
    /// A `then`/`elif`/`else` body: stops at `fi`/`done`/`esac` (value
    /// match) or `elif`/`else` (keyword match); `then` marks the
    /// construct-invalid abort the scanner reported as None.
    IfBody,
}

/// Whether `tokens[index]` is the closer the open section stops at. The
/// predicate is the slice scanner's own stop test (stack empty +
/// command_boundary_keyword_allowed + stop set), evaluated on the loop's
/// iteration points — the same tokens the scanner walked.
fn section_stop_hit(tokens: &[Token], index: usize, state: &ParseState) -> bool {
    if !state.section_stack.is_empty() {
        return false;
    }
    if !super::command_boundary_keyword_allowed(tokens, index) {
        return false;
    }
    let token = &tokens[index];
    match state.section_stop {
        SectionStop::None => false,
        // A `then' only closes the condition when the condition list is
        // complete: while a `&&'/`||'/`|' still awaits its right-hand
        // command, `then' sits at a command position and is the token
        // yyerror names (parse.y:6727) — the token loop's reserved-word
        // arm reports it there. Treating it as the closer let the
        // fold's dangling-list EOF node win the report instead
        // (rubash#2741 face: `if a && then ...').
        SectionStop::IfCondition => {
            is_keyword(tokens, index, "then") && !section_list_dangles(state)
        }
        SectionStop::IfBody => {
            matches!(token.value.as_str(), "fi" | "done" | "esac")
                || is_keyword(tokens, index, "elif")
                || is_keyword(tokens, index, "else")
                || is_keyword(tokens, index, "then")
        }
    }
}

/// Whether the section's command list is mid-connector: the last
/// completed command (or the in-progress one) carries a `&&'/`||'/`|'
/// linkage whose right-hand command has not arrived.
fn section_list_dangles(state: &ParseState) -> bool {
    state.current_cmd.and_or.is_some()
        || state.current_cmd.pipe.is_some()
        || state
            .ast
            .commands
            .last()
            .is_some_and(|command| command.and_or.is_some() || command.pipe.is_some())
}

/// How an inline section ended.
pub(super) enum SectionOutcome {
    /// Stopped at the closer token; `index` IS the closer (not consumed).
    Ended {
        body: Vec<CommandNode>,
        index: usize,
    },
    /// Input ran out before any closer (the scanner's None-by-EOF).
    Eof,
    /// The loop broke on a parse error before the closer; the body's last
    /// command carries the error node (the scanner still knew the real
    /// boundary — callers recover it with the cold scanner when needed).
    Errored { body: Vec<CommandNode> },
    /// `then` arrived where a body was expected (parse_if_section's
    /// return-None abort).
    AbortedThen,
}

/// Parse one compound-body section inline in the caller's parse state
/// (GNU parse.y: the body of `if COND; then BODY; fi` is a compound_list
/// consumed by the SAME yyparse run — parse.y:1037-1054 — not a re-scan
/// plus a re-parse of a sliced copy). Swaps in a fresh command list (and
/// the per-body balancer state the old fresh ParseState started with:
/// pending_comsub 0, in_subshell false, stray-close leniency), runs the
/// shared command loop until the closer predicate fires, restores the
/// caller's state, and applies the same fold/extglob tail the slice
/// parse ran over its body slice.
pub(super) fn run_inline_section(
    tokens: &[Token],
    state: &mut ParseState,
    start: usize,
    stop: SectionStop,
) -> SectionOutcome {
    let saved_commands = std::mem::take(&mut state.ast.commands);
    let saved_current = std::mem::take(&mut state.current_cmd);
    let saved_pending_comsub = state.pending_comsub;
    let saved_in_subshell = state.in_subshell;
    let saved_stray = state.stray_close_is_error;
    let saved_stop = state.section_stop;
    let saved_stack = std::mem::take(&mut state.section_stack);
    let saved_start = state.section_token_start;

    state.pending_comsub = 0;
    state.in_subshell = false;
    state.section_stop = stop;

    // rubash#2682: park the caller's completed/in-progress commands as
    // heredoc frames for the section's duration. Heredoc bodies are
    // gathered at a logical line's end, so a body token inside this
    // section can pair with a `<<` read BEFORE the section on the same
    // line (a command sharing the compound's header line) — those
    // owners live in the swapped-out caller state and would otherwise
    // be invisible to the section's HereDocBody actions. The frames are
    // popped back into place at restore below, fills included.
    state.heredoc_caller_frames.push(saved_commands);
    state.heredoc_caller_frames.push(vec![saved_current]);

    let i = run_command_loop(tokens, state, start);

    // Classify with the SECTION state still armed (the restored caller
    // state below must not influence the closer predicate).
    let at_eof = i >= tokens.len();
    let aborted_then = !at_eof
        && stop == SectionStop::IfBody
        && state.section_stack.is_empty()
        && super::command_boundary_keyword_allowed(tokens, i)
        && is_keyword(tokens, i, "then");
    let ended = !at_eof
        && !aborted_then
        && state.section_stack.is_empty()
        && super::command_boundary_keyword_allowed(tokens, i)
        && match stop {
            SectionStop::None => false,
            SectionStop::IfCondition => is_keyword(tokens, i, "then"),
            SectionStop::IfBody => {
                matches!(tokens[i].value.as_str(), "fi" | "done" | "esac")
                    || is_keyword(tokens, i, "elif")
                    || is_keyword(tokens, i, "else")
            }
        };

    let mut body = std::mem::take(&mut state.ast.commands);
    if !command_is_empty(&state.current_cmd) {
        body.push(std::mem::take(&mut state.current_cmd));
    }
    // The stopped-at closer token (when present) is exactly the slice
    // boundary the scanner produced, so this sub-slice equals the old
    // body slice for both the fold gates and the extglob marker.
    let body_tokens = &tokens[start..i.min(tokens.len())];
    body = fold_command_list(body);
    let mut body_ast = Ast { commands: body };
    mark_parse_time_extglob_errors(&mut body_ast, body_tokens);
    let body = body_ast.commands;

    // Unpark the caller's commands (with any heredoc fills the section
    // claimed into them) and restore the caller's state.
    let mut parked_current = state.heredoc_caller_frames.pop().unwrap_or_default();
    state.current_cmd = parked_current.pop().unwrap_or_default();
    state.ast.commands = state.heredoc_caller_frames.pop().unwrap_or_default();
    state.pending_comsub = saved_pending_comsub;
    state.in_subshell = saved_in_subshell;
    state.stray_close_is_error = saved_stray;
    state.section_stop = saved_stop;
    state.section_stack = saved_stack;
    state.section_token_start = saved_start;

    if at_eof {
        return SectionOutcome::Eof;
    }
    if aborted_then {
        return SectionOutcome::AbortedThen;
    }
    if ended {
        return SectionOutcome::Ended { body, index: i };
    }
    SectionOutcome::Errored { body }
}

pub(super) fn compound_body_parse_error(cmd: &CommandNode) -> Option<&CommandNode> {
    if cmd.has_assignment("__RUBASH_PARSE_ERROR__")
        || cmd.has_assignment("__RUBASH_PARSE_ERROR_NEAR__")
    {
        return Some(cmd);
    }
    if let Some(group) = &cmd.brace_group {
        for body in &group.body {
            if let Some(error) = compound_body_parse_error(body) {
                return Some(error);
            }
        }
    }
    if let Some(function) = &cmd.function_command {
        for body in &function.body {
            if let Some(error) = compound_body_parse_error(body) {
                return Some(error);
            }
        }
    }
    if let Some(case_cmd) = &cmd.case_command {
        for clause in &case_cmd.clauses {
            for body in &clause.body {
                if let Some(error) = compound_body_parse_error(body) {
                    return Some(error);
                }
            }
        }
    }
    if let Some(if_cmd) = &cmd.if_command {
        for body in &if_cmd.condition {
            if let Some(error) = compound_body_parse_error(body) {
                return Some(error);
            }
        }
        for body in &if_cmd.then_body {
            if let Some(error) = compound_body_parse_error(body) {
                return Some(error);
            }
        }
        for branch in &if_cmd.elif_branches {
            for body in &branch.condition {
                if let Some(error) = compound_body_parse_error(body) {
                    return Some(error);
                }
            }
            for body in &branch.body {
                if let Some(error) = compound_body_parse_error(body) {
                    return Some(error);
                }
            }
        }
        if let Some(else_body) = &if_cmd.else_body {
            for body in else_body {
                if let Some(error) = compound_body_parse_error(body) {
                    return Some(error);
                }
            }
        }
    }
    None
}

/// Extglob is enabled while Bash parses a command unit, not after the unit
/// has already been read.  Therefore `shopt -s extglob; echo @(x)` is a
/// syntax error even though a later input line can use the pattern.
fn mark_parse_time_extglob_errors(ast: &mut Ast, tokens: &[Token]) {
    let mut saw_shopt = false;
    let mut saw_enable = false;
    let mut extglob_enabled_in_unit = false;
    // rubash#3205: the shopt that arms this marker must itself have
    // been read under the OFF gate. Every token carries the gate of
    // the pass that lexed it (`Token::extglob_gate`); if the gate
    // was already on when this unit started — an earlier unit's
    // shopt executed, or the invocation state — the pattern words
    // later in the unit were read legitimately under that state,
    // and a same-line `shopt -s` merely re-asserts it: GNU decides
    // pattern validity at read time from the unit-start state
    // (parse.y:5466), so there is no error to mark.
    let mut shopt_read_with_gate_off = false;

    for token in tokens {
        if token.kind == TokenKind::Semicolon && !token.line_break {
            if saw_shopt && saw_enable && shopt_read_with_gate_off {
                extglob_enabled_in_unit = true;
            }
            saw_shopt = false;
            saw_enable = false;
            shopt_read_with_gate_off = false;
            continue;
        }
        if token.value == "shopt" {
            saw_shopt = true;
            shopt_read_with_gate_off = !token.extglob_gate;
            continue;
        }
        if saw_shopt && token.value == "-s" {
            saw_enable = true;
            continue;
        }
        if saw_enable && token.value == "extglob" {
            continue;
        }
        if extglob_enabled_in_unit && is_unquoted_extglob_word(token) {
            for command in &mut ast.commands {
                if command.words.iter().any(|word| word == &token.value) {
                    command.insert_assignment(
                        "__RUBASH_PARSE_ERROR__".to_string(),
                        "unexpected token `('".to_string(),
                    );
                    break;
                }
            }
        }
        if token.kind != TokenKind::Semicolon {
            saw_shopt = false;
            saw_enable = false;
            shopt_read_with_gate_off = false;
        }
    }
}

fn is_unquoted_extglob_word(token: &Token) -> bool {
    if token.raw != token.value {
        return false;
    }
    // Only an extglob operator at the TOP level of the word gates the
    // parse: a `+(`/`@(`/... group inside a `${...}` expansion is
    // pattern text whose extglob validity GNU decides at expansion
    // time, never at read time — `shopt -s extglob; echo ${v%%+(b)*}`
    // on one line is legal in GNU even though the same-line `echo @(x)`
    // and case-pattern forms are read-time errors (rubash#1281). Scan
    // with ${ } nesting depth (backslash escapes the next byte); `$(`
    // does not open the brace depth, so a plain word inside a command
    // substitution still counts, as GNU's own parse of the body would.
    let bytes = token.value.as_bytes();
    let mut depth = 0usize;
    let mut index = 0usize;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index += 2,
            b'$' if bytes.get(index + 1) == Some(&b'{') => {
                depth += 1;
                index += 2;
            }
            b'}' if depth > 0 => {
                depth -= 1;
                index += 1;
            }
            b'@' | b'!' | b'+' | b'?' | b'*' if depth == 0 => {
                if bytes.get(index + 1) == Some(&b'(') {
                    return true;
                }
                index += 1;
            }
            _ => index += 1,
        }
    }
    false
}
