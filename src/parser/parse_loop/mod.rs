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

mod sections_and_folding;
pub(in crate::parser) use sections_and_folding::{
    compound_body_parse_error, fold_command_list, run_inline_section, SectionOutcome, SectionStop,
};
use sections_and_folding::{mark_parse_time_extglob_errors, section_stop_hit};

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
