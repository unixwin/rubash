use crate::executor::markers::PARSE_ERROR_FIELD_SEP;
use crate::lexer::{Token, TokenKind};
use std::rc::Rc;

use super::*;

mod error_nodes;
mod folding;
#[cfg(test)]
mod tests;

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

fn try_parse_compound_start(tokens: &[Token], i: usize, state: &mut ParseState) -> Option<usize> {
    let token = &tokens[i];

    if token.kind == TokenKind::Keyword
        && token.value == "time"
        && command_allows_compound_start(&state.current_cmd)
    {
        if let Some((time_cmd, next_i)) = parse_time_prefixed_compound_command(tokens, i) {
            push_compound_command(state, time_cmd);
            return Some(next_i);
        }
    }

    if token.kind == TokenKind::Keyword
        && token.value == "if"
        && command_allows_compound_start(&state.current_cmd)
    {
        if let Some((if_cmd, next_i)) = parse_if_command(tokens, i, state) {
            push_compound_command(state, if_cmd);
            return Some(next_i);
        }

        // GNU parse.y if-compound grammar: the offender is the first
        // keyword the grammar rejects at its position (`if then; fi` →
        // `then`, `if x; fi` → `fi`, `if x; then y; done` → `done`); absent
        // that, input ended inside the command ("from `if' command on
        // line N").
        let mut command = match if_frame_offender(&tokens[i + 1..]) {
            Some(rel) => mismatched_closer_node(
                tokens,
                i + 1 + rel,
                state.diagnostic_text.as_deref(),
                state.source_line_offset,
            ),
            None => unclosed_keyword_eof_node(
                tokens,
                i,
                "if",
                state.diagnostic_text.as_deref(),
                state.source_line_offset,
            ),
        };
        // GNU parse.y: line_number at EOF is PHYSICAL — every newline
        // read advances it, including comment-only and blank trailing
        // lines that produce no tokens (rubash#135: `if {[catch {` plus
        // comment lines reports the last physical line + 1, not the last
        // token line + 1). GNU reads a final newline even when the input
        // lacks one (an EOL-less `if {` still reports line 2), so the
        // EOF line is newline-count + 1 unconditionally.
        if let Some(text) = state.diagnostic_text.as_deref() {
            let physical_eof = state.source_line_offset
                + text.chars().filter(|c| *c == '\n').count()
                + usize::from(!text.ends_with('\n'))
                + 1;
            for (name, value) in command.assignments.iter_mut() {
                if name == "__RUBASH_PARSE_ERROR_EOF_COMPOUND__" {
                    let mut fields = value.split(PARSE_ERROR_FIELD_SEP);
                    let compound = fields.next().unwrap_or("if").to_string();
                    let open_line = fields.next().unwrap_or("1").to_string();
                    *value = format!(
                        "{compound}{PARSE_ERROR_FIELD_SEP}{open_line}{PARSE_ERROR_FIELD_SEP}{physical_eof}"
                    );
                }
            }
        }
        // Keep the original token stream available to the executor.  Bash
        // expands aliases while parsing, so an alias such as `f=fi` can
        // close this compound command even though the first parse did not
        // see `fi`. The parse-error node still makes genuinely malformed
        // input fail after the alias reparse misses.
        command.insert_assignment(
            "__RUBASH_PARSE_SOURCE_SPAN__".to_string(),
            tokens[i..]
                .iter()
                .map(|token| token.raw.as_str())
                .collect::<Vec<_>>()
                .join(" "),
        );
        state.current_cmd = command;
        state
            .ast
            .commands
            .push(std::mem::take(&mut state.current_cmd));
        return Some(tokens.len());
    }

    if token.kind == TokenKind::Keyword
        && matches!(token.value.as_str(), "while" | "until")
        && command_allows_compound_start(&state.current_cmd)
    {
        if let Some((loop_cmd, next_i, unclaimed)) = parse_loop_command(
            tokens,
            i,
            state.diagnostic_text.as_ref(),
            state.source_line_offset,
        ) {
            // rubash#2682: heredoc bodies the loop handed back pair with
            // commands read before the loop on the same logical line —
            // claim them against the live state before the loop node is
            // installed (GNU gathered them at the header line's newline,
            // parse.y:3648-3654).
            for body in unclaimed {
                assign_heredoc_body(
                    &mut state.current_cmd,
                    &mut state.ast,
                    &mut state.heredoc_caller_frames,
                    &mut state.heredoc_frames,
                    body.body,
                    body.gather_line,
                    body.end_line,
                );
            }
            push_compound_command(state, loop_cmd);
            return Some(next_i);
        }

        let opener: &'static str = if token.value == "while" {
            "while"
        } else {
            "until"
        };
        // No `done` anywhere in the remaining stream: input either ended
        // inside the loop ("from `while' command on line N") or a foreign
        // closer aborted it ("near unexpected token `X'").
        if !tokens[i + 1..]
            .iter()
            .any(|t| t.kind == TokenKind::Keyword && t.value == "done")
        {
            let command = match first_mismatched_closer(&tokens[i + 1..], opener) {
                None => unclosed_keyword_eof_node(
                    tokens,
                    i,
                    opener,
                    state.diagnostic_text.as_deref(),
                    state.source_line_offset,
                ),
                Some(rel) => mismatched_closer_node(
                    tokens,
                    i + 1 + rel,
                    state.diagnostic_text.as_deref(),
                    state.source_line_offset,
                ),
            };
            state.current_cmd = command;
            state
                .ast
                .commands
                .push(std::mem::take(&mut state.current_cmd));
            return Some(tokens.len());
        }

        // GNU parse.y:867-877 (`WHILE compound_list DO compound_list
        // DONE` / UNTIL twin): the condition list runs until `do` at a
        // command position, so the syntax-error token is the first token
        // that cannot continue it — a closer owned by another frame, or
        // the `done` that arrived where `do` was expected (rubash#2087:
        // `while true\ndone` blames `done`, never the missing `do`;
        // `while true; fi; done` blames `fi`). A stream whose only
        // `done`s sit inside nested constructs never left the condition
        // — that is the EOF shape, not a near-token error.
        let offender = loop_head_offender(tokens, i, opener);
        let command = match offender {
            Some(bad_index) => mismatched_closer_node(
                tokens,
                bad_index,
                state.diagnostic_text.as_deref(),
                state.source_line_offset,
            ),
            None => unclosed_keyword_eof_node(
                tokens,
                i,
                opener,
                state.diagnostic_text.as_deref(),
                state.source_line_offset,
            ),
        };
        state.current_cmd = command;
        state
            .ast
            .commands
            .push(std::mem::take(&mut state.current_cmd));
        if offender.is_none() {
            return Some(tokens.len());
        }
        let mut next_i = i + 1;
        while tokens.get(next_i).is_some() {
            let is_done = is_keyword(tokens, next_i, "done");
            next_i += 1;
            if is_done {
                break;
            }
        }
        return Some(next_i);
    }

    if token.kind == TokenKind::Keyword
        && token.value == "for"
        && command_allows_compound_start(&state.current_cmd)
    {
        if let Some((for_cmd, next_i)) = parse_for_command(
            tokens,
            i,
            state.diagnostic_text.as_ref(),
            state.source_line_offset,
        ) {
            push_compound_command(state, for_cmd);
            return Some(next_i);
        }
        let arithmetic_for_marker = tokens.get(i + 1).is_some_and(|next| next.value == "((")
            || (tokens.get(i + 1).is_some_and(|next| next.value == "(")
                && tokens.get(i + 2).is_some_and(|next| next.value == "("));
        if arithmetic_for_marker {
            let open = i + if tokens.get(i + 1).is_some_and(|t| t.value == "((") {
                2
            } else {
                3
            };
            let mut semicolons = 0u32;
            let mut depth = 0i32;
            let mut close = open;
            let mut close_span = 0usize;
            let mut header_closed = false;
            let mut single_paren_close = false;
            for j in open..tokens.len() {
                let t = &tokens[j];
                let op = |v: &str| super::is_unquoted_operator(t, v);
                let next_op = |v: &str| {
                    tokens
                        .get(j + 1)
                        .is_some_and(|n| super::is_unquoted_operator(n, v))
                };
                if op("((") || (op("(") && next_op("(")) {
                    depth += 1;
                } else if op("))") || (op(")") && next_op(")")) {
                    if depth == 0 {
                        close = j;
                        close_span = if op("))") { 1 } else { 2 };
                        header_closed = true;
                        break;
                    }
                    depth -= 1;
                } else if op("(") {
                    // A lone `(' inside the header is one nesting
                    // level of the same matched pair (parse_matched_pair
                    // counts single parens, parse.y:3877).
                    depth += 1;
                } else if op(")") {
                    if depth == 0 {
                        // The matched pair closed at a SINGLE `)':
                        // parse_arith_cmd (parse.y:4957) then reads one
                        // more character, finds it is not the second
                        // `)', and parse_dparen's FOR arm fails the read
                        // (parse.y:4900s) — a read-time syntax error,
                        // reported by report_syntax_error's
                        // error_token_from_text fallback (parse.y:6772),
                        // whatever the header's sections or the
                        // following text look like (rubash#2781: the
                        // shape used to route to the EOF form when the
                        // sections were incomplete — `for ((i=0;)' —
                        // and to header validation when they were
                        // complete; GNU gives the short from-text form
                        // for both). The EOF form below is only for a
                        // header no `)' ever reaches.
                        close = j;
                        close_span = 1;
                        single_paren_close = true;
                        break;
                    }
                    depth -= 1;
                } else if depth == 0 && t.kind == TokenKind::Semicolon {
                    // Section count for the closed-header validation
                    // below (its `;' unexpected vs arithmetic-required
                    // choice); the single-paren arm above does not
                    // consult it — GNU's from-text report is the same
                    // whatever the sections look like.
                    semicolons += 1;
                }
            }
            if single_paren_close {
                // report_syntax_error's from-text fallback (parse.y:6874-
                // 6885): the stored message is the backticked token
                // itself, which the shared renderer prints after
                // `syntax error near ' — NOT the `unexpected token'
                // wording, which belongs to the grammar-token branch
                // (parse.y:6856). The same-line pop mirrors
                // push_unexpected_token_error_named: yyerror aborts the
                // whole input line.
                let near = arith_for_single_paren_near(state, tokens, close);
                let error_line = tokens[close].position;
                while state
                    .ast
                    .commands
                    .last()
                    .is_some_and(|command| command.line == Some(error_line))
                {
                    state.ast.commands.pop();
                }
                state.current_cmd.line = Some(error_line);
                state
                    .current_cmd
                    .insert_assignment("__RUBASH_PARSE_ERROR__".to_string(), format!("`{near}'"));
                state.current_cmd.insert_assignment(
                    "__RUBASH_PARSE_SOURCE__".to_string(),
                    offending_line_text(
                        tokens,
                        close,
                        state.diagnostic_text.as_deref(),
                        state.source_line_offset,
                    ),
                );
                state
                    .ast
                    .commands
                    .push(std::mem::take(&mut state.current_cmd));
                return Some(tokens.len());
            }
            if !header_closed {
                // GNU parse_matched_pair (parse.y:3877) scans the header
                // for its closing `)' and hits end of input: the report
                // is "unexpected EOF while looking for matching `)'" at
                // the line the scan started (parse.y:3908-3915,
                // start_lineno) — never the header-validation error the
                // old fallback manufactured here (rubash#2749 face a:
                // `for ((i=0;i<3;i++' named the header's own text).
                let opener_start = if open >= 2 && tokens[open - 2].value == "(" {
                    open - 2
                } else {
                    open - 1
                };
                state.current_cmd.line = tokens.get(opener_start).map(|token| token.position);
                state.current_cmd.logical_line =
                    tokens.get(opener_start).map(|token| token.logical_line);
                state.current_cmd.insert_assignment(
                    "__RUBASH_PARSE_ERROR__".to_string(),
                    "unexpected EOF while looking for matching `)'".to_string(),
                );
                state
                    .ast
                    .commands
                    .push(std::mem::take(&mut state.current_cmd));
                return Some(tokens.len());
            }
            // The header closed. GNU validates the header text only when
            // the for_command REDUCES (at DONE), so what follows the
            // header decides the report (rubash#2749 faces b/c): a token
            // that cannot continue the construct is the yyerror token
            // even when the header itself is malformed (`for
            // ((i=0;i<3)) extra' names `extra'); end of input before
            // DONE is the compound-EOF report; only a construct that
            // completes through DONE earns the header-validation error
            // below.
            let after_header = close + close_span;
            match arith_for_continuation(tokens, after_header) {
                ArithForContinuation::Offender(index) => {
                    push_unexpected_token_error(state, tokens, index);
                    return Some(index + 1);
                }
                ArithForContinuation::EndOfInput => {
                    let command = unclosed_keyword_eof_node(
                        tokens,
                        i,
                        "for",
                        state.diagnostic_text.as_deref(),
                        state.source_line_offset,
                    );
                    state.current_cmd = command;
                    state
                        .ast
                        .commands
                        .push(std::mem::take(&mut state.current_cmd));
                    return Some(tokens.len());
                }
                ArithForContinuation::Complete => {}
            }
            // GNU parse.y report_syntax_error echoes the offending text
            // VERBATIM (`((i=0; i<3))', arith_for_command error path) — no
            // space normalization, no trim (issue #522). Rebuild from the
            // token stream: each token's leading_ws is the whitespace that
            // preceded it in the source, so leading_ws+raw walks reproduce
            // the original characters between `((` and `))` byte-for-byte.
            let opener_start = if open >= 2 && tokens[open - 2].value == "(" {
                open - 2
            } else {
                open - 1
            };
            let mut source = String::new();
            if let Some(opener) = tokens.get(opener_start) {
                source.push_str(&opener.raw);
            }
            // The closer may be one `))` token or two `)` tokens
            // (make_cmd.c accepts both spellings); the verbatim echo ends at
            // the second paren either way.
            let source_end = if tokens.get(close).is_some_and(|t| t.value == ")") {
                close + 1
            } else {
                close
            };
            for token in tokens.iter().take(source_end + 1).skip(opener_start + 1) {
                source.push_str(&token.leading_ws);
                source.push_str(&token.raw);
            }
            let error_msg = if semicolons < 2 {
                "syntax error: arithmetic expression required".to_string()
            } else {
                "syntax error: `;' unexpected".to_string()
            };
            // GNU error.c:300-316 parser_error cites the offending line; the
            // error node's line drives the `line N:` prefix at the report
            // site (report_command_parse_error).
            state.current_cmd.line = Some(tokens[i].position);
            state.current_cmd.logical_line = Some(tokens[i].logical_line);
            state
                .current_cmd
                .insert_assignment("__RUBASH_PARSE_ERROR__".to_string(), error_msg);
            state
                .current_cmd
                .insert_assignment("__RUBASH_PARSE_SOURCE__".to_string(), source);
            state
                .ast
                .commands
                .push(std::mem::take(&mut state.current_cmd));
            return Some(i + 1);
        }

        // GNU parse.y: the `for' grammar has no single-paren production
        // after the reserved word (the arith-for opener needs `((' and is
        // handled above), so `for()' and `for (' shift-fail at the `(':
        // `syntax error near unexpected token `('` + source echo at that
        // token (issue #516) — never an unterminated-`for' EOF report.
        if tokens
            .get(i + 1)
            .is_some_and(|next| next.kind == TokenKind::Keyword && next.value == "(")
        {
            push_unexpected_token_error(state, tokens, i + 1);
            return Some(i + 2);
        }

        // No `done` in the remaining stream: input either ended inside
        // the `for` body ("from `for' command on line N") or a foreign
        // closer aborted it ("near unexpected token `X'").
        if !tokens[i + 1..]
            .iter()
            .any(|t| t.kind == TokenKind::Keyword && t.value == "done")
        {
            let command = match first_mismatched_closer(&tokens[i + 1..], "for") {
                None => unclosed_keyword_eof_node(
                    tokens,
                    i,
                    "for",
                    state.diagnostic_text.as_deref(),
                    state.source_line_offset,
                ),
                Some(rel) => mismatched_closer_node(
                    tokens,
                    i + 1 + rel,
                    state.diagnostic_text.as_deref(),
                    state.source_line_offset,
                ),
            };
            state.current_cmd = command;
            state
                .ast
                .commands
                .push(std::mem::take(&mut state.current_cmd));
            return Some(tokens.len());
        }
    }

    if ((token.kind == TokenKind::Word)
        // rubash#462: GNU's lexer folds an unquoted expansion into the
        // function-name WORD, and a word that IS only an expansion still
        // lexes as its own token kind (`$x' -> Variable, `$( ... )' ->
        // CommandSubst). function_def: WORD '(' ')' admits those, with the
        // expanded name rejected at definition time (valid_function_word).
        || (token.kind == TokenKind::Variable)
        || (token.kind == TokenKind::CommandSubst)
        || (token.kind == TokenKind::Keyword && token.value == "function")
        || (token.kind == TokenKind::RedirectIn && matches!(token.value.as_str(), "<" | ">"))
        || (token.kind == TokenKind::Keyword && token.value == "!"))
        && command_allows_compound_start(&state.current_cmd)
    {
        if let Some((function_cmd, next_i)) = parse_function_command_with_diagnostic(
            tokens,
            i,
            state.diagnostic_text.as_ref(),
            state.source_line_offset,
        ) {
            push_compound_command(state, function_cmd);
            return Some(next_i);
        }
    }

    if token.kind == TokenKind::Keyword
        && token.value == "case"
        && command_allows_compound_start(&state.current_cmd)
    {
        if let Some((case_cmd, next_i)) = parse_case_command(
            tokens,
            i,
            state.diagnostic_text.as_ref(),
            state.source_line_offset,
        ) {
            push_compound_command(state, case_cmd);
            return Some(next_i);
        }
        // GNU parse.y case grammar: when `esac` never arrives the failure
        // splits by WHERE the token stream stopped. Input ending inside a
        // clause list (`case x in a) q;;`, or the empty list `case x in`)
        // reports "unexpected end of file from `case' command on line N".
        // A word that starts a pattern but is followed by something that
        // is not `)` reports that token (`case x in a b` -> `b`), or
        // `newline` when the line ends inside the pattern (`case x in a`).
        let rest = &tokens[i + 1..];
        let esac_absent = !rest
            .iter()
            .any(|t| t.kind == TokenKind::Keyword && t.value == "esac");
        if esac_absent {
            let tail_start = rest
                .iter()
                .position(|t| t.value == "in")
                .map(|p| p + 1)
                .unwrap_or(0);
            // A line break after `in` is legal case syntax (GNU's
            // linebreak production) — the lexer emits it as a Semicolon,
            // which is not a clause-position error.
            let semicolons = rest[tail_start..]
                .iter()
                .take_while(|t| t.kind == TokenKind::Semicolon)
                .count();
            let tail_start = tail_start + semicolons;
            let tail = &rest[tail_start..];
            let clause_prefix = tail
                .iter()
                .any(|t| matches!(t.value.as_str(), ")" | ";;" | ";&" | ";;&"));
            let command = match tail.first() {
                // `case x in` + EOF: the empty clause list is legal - only
                // `esac` is missing.
                None => Some(unclosed_keyword_eof_node(
                    tokens,
                    i,
                    "case",
                    state.diagnostic_text.as_deref(),
                    state.source_line_offset,
                )),
                Some(first) if first.kind == TokenKind::Word && !clause_prefix => {
                    match tail.get(1) {
                        // `case x in a` EOF - GNU blames the virtual
                        // `newline` token where `)` was expected.
                        None => {
                            let mut command = CommandNode::new();
                            command.line = Some(first.position);
                            command.insert_assignment(
                                "__RUBASH_PARSE_ERROR_NEAR__".to_string(),
                                format!("newline{PARSE_ERROR_FIELD_SEP}{}", first.position),
                            );
                            command.insert_assignment(
                                "__RUBASH_PARSE_SOURCE__".to_string(),
                                offending_line_text(
                                    tokens,
                                    i + 1 + tail_start,
                                    state.diagnostic_text.as_deref(),
                                    state.source_line_offset,
                                ),
                            );
                            Some(command)
                        }
                        // `a |` continues the pattern - still inside the
                        // clause list at EOF.
                        Some(next) if next.value == "|" => Some(unclosed_keyword_eof_node(
                            tokens,
                            i,
                            "case",
                            state.diagnostic_text.as_deref(),
                            state.source_line_offset,
                        )),
                        Some(_) => Some(mismatched_closer_node(
                            tokens,
                            i + 1 + tail_start + 1,
                            state.diagnostic_text.as_deref(),
                            state.source_line_offset,
                        )),
                    }
                }
                Some(_) if clause_prefix => Some(match first_mismatched_closer(rest, "case") {
                    None => unclosed_keyword_eof_node(
                        tokens,
                        i,
                        "case",
                        state.diagnostic_text.as_deref(),
                        state.source_line_offset,
                    ),
                    Some(rel) => mismatched_closer_node(
                        tokens,
                        i + 1 + rel,
                        state.diagnostic_text.as_deref(),
                        state.source_line_offset,
                    ),
                }),
                _ => None,
            };
            if let Some(command) = command {
                state.current_cmd = command;
                state
                    .ast
                    .commands
                    .push(std::mem::take(&mut state.current_cmd));
                return Some(tokens.len());
            }
        }
        return Some(push_parse_error_until(
            state,
            tokens,
            i,
            "esac",
            case_parse_error_message(tokens, i),
        ));
    }

    if token.kind == TokenKind::Keyword
        && token.value == "select"
        && command_allows_compound_start(&state.current_cmd)
    {
        if let Some((select_cmd, next_i)) = parse_select_command(
            tokens,
            i,
            state.diagnostic_text.as_ref(),
            state.source_line_offset,
        ) {
            push_compound_command(state, select_cmd);
            return Some(next_i);
        }

        // Same unclosed-at-EOF rule as `for`: no `done` remaining means
        // input ended inside the `select` body or a foreign closer ended it.
        if !tokens[i + 1..]
            .iter()
            .any(|t| t.kind == TokenKind::Keyword && t.value == "done")
        {
            let command = match first_mismatched_closer(&tokens[i + 1..], "select") {
                None => unclosed_keyword_eof_node(
                    tokens,
                    i,
                    "select",
                    state.diagnostic_text.as_deref(),
                    state.source_line_offset,
                ),
                Some(rel) => mismatched_closer_node(
                    tokens,
                    i + 1 + rel,
                    state.diagnostic_text.as_deref(),
                    state.source_line_offset,
                ),
            };
            state.current_cmd = command;
            state
                .ast
                .commands
                .push(std::mem::take(&mut state.current_cmd));
            return Some(tokens.len());
        }
    }

    if token.kind == TokenKind::Keyword
        && token.value == "coproc"
        && command_allows_compound_start(&state.current_cmd)
    {
        if let Some((coproc_cmd, next_i)) = parse_coproc_command(tokens, i) {
            push_compound_command(state, coproc_cmd);
            return Some(next_i);
        }
    }

    if command_allows_compound_start(&state.current_cmd)
        && ((token.kind == TokenKind::Keyword && token.value == "(")
            || (token.value.starts_with("((") && token.raw == token.value))
    {
        if let Some((arith_cmd, next_i)) = parse_arithmetic_command(tokens, i) {
            push_compound_command(state, arith_cmd);
            return Some(next_i);
        }
    }

    // rubash#3557: `[[` opens a conditional only unquoted — a `'[['` word
    // is a command name (parse.y:3667 read_token emits `[[` as COND only
    // for unquoted text).
    if command_allows_compound_start(&state.current_cmd) && super::is_unquoted_operator(token, "[[")
    {
        if let Some((conditional_cmd, next_i)) = parse_conditional_command(
            tokens,
            i,
            state.diagnostic_text.as_ref(),
            state.source_line_offset,
        ) {
            push_compound_command(state, conditional_cmd);
            return Some(next_i);
        }
        // Unclosed `[[`: GNU's cond parser (parse.y cond_term/cond_error)
        // consumes the remaining tokens and reports the first offending
        // token or the `unexpected EOF while looking for `]]'' diagnostic.
        let (command, next_i) = conditional_eof_error_command(
            tokens,
            i,
            state.diagnostic_text.as_ref(),
            state.source_line_offset,
        );
        state.current_cmd = command;
        state
            .ast
            .commands
            .push(std::mem::take(&mut state.current_cmd));
        return Some(next_i);
    }

    if command_allows_compound_start(&state.current_cmd)
        && token.kind == TokenKind::Keyword
        && token.value == "("
    {
        if let Some((subshell_cmd, next_i)) = parse_subshell_command(
            tokens,
            i,
            state.diagnostic_text.as_ref(),
            state.source_line_offset,
        ) {
            push_compound_command(state, subshell_cmd);
            return Some(next_i);
        }
        return Some(push_unclosed_paren_error(state, tokens, i));
    }

    if command_accepts_embedded_arithmetic_command(&state.current_cmd)
        && ((token.kind == TokenKind::Keyword && token.value == "(")
            || (token.value.starts_with("((") && token.raw == token.value))
    {
        if let Some((arith_cmd, next_i)) = parse_arithmetic_command(tokens, i) {
            note_command_line(&mut state.current_cmd, token);
            state.current_cmd.words.extend(arith_cmd.words);
            state.current_cmd.and_or = arith_cmd.and_or;
            state
                .ast
                .commands
                .push(std::mem::take(&mut state.current_cmd));
            return Some(next_i);
        }
    }

    if command_allows_compound_start(&state.current_cmd) {
        if let Some((brace_cmd, next_i)) = parse_brace_group_command(
            tokens,
            i,
            state.diagnostic_text.as_ref(),
            state.source_line_offset,
        ) {
            push_compound_command(state, brace_cmd);
            return Some(next_i);
        }
        // rubash#3557 (parse.y:3667 read_token): quoted `{` is a WORD —
        // `{ : command not found`, never a group opener; only unquoted
        // `{` (Word raw==value or a collapsed `{...;` Keyword) may demand
        // the `}` closer here.
        if is_unquoted_operator(token, "{")
            || (token.value.starts_with('{')
                && token.value.contains(';')
                && !token.value.contains('}')
                && (token.kind == TokenKind::Keyword || token.raw == token.value))
        {
            return Some(push_parse_error_until(
                state,
                tokens,
                i,
                "}",
                "unexpected end of file",
            ));
        }
    }

    None
}

fn command_allows_compound_start(command: &CommandNode) -> bool {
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
pub(super) fn parse_body_with_diagnostics(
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
pub(super) fn command_is_pending_inversion(command: &CommandNode) -> bool {
    if !command.inverted {
        return false;
    }
    let mut without_inversion = command.clone();
    without_inversion.inverted = false;
    command_is_empty(&without_inversion)
}

fn push_compound_command(state: &mut ParseState, mut command: CommandNode) {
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
fn time_head_follows_pipe(tokens: &[Token], start: usize) -> bool {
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

pub(super) fn parse_time_prefixed_compound_command(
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
pub(super) fn source_line_by_number(text: &str, line: usize) -> Option<String> {
    let line = line.checked_sub(1)?;
    text.lines().nth(line).map(str::to_string)
}
