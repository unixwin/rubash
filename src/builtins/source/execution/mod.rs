use crate::executor::{ExecuteError, Executor};
use crate::parser::{Ast, CommandNode};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

const SOURCE_GROUPS_CACHE_MAX_BYTES: usize = 65_536;
const SOURCE_GROUPS_CACHE_MAX_ENTRIES: usize = 64;

#[derive(Clone, PartialEq, Eq, Hash)]
struct SourceGroupsKey {
    source: String,
    posix_mode: bool,
    extglob_gate: bool,
    aliases_enabled: bool,
    alias_generation: u64,
}

struct CachedSourceGroup {
    start_line: usize,
    next_line_index: usize,
    ast: Ast,
}

thread_local! {
    static SOURCE_GROUPS_CACHE: RefCell<HashMap<SourceGroupsKey, Arc<Vec<CachedSourceGroup>>>> =
        RefCell::new(HashMap::new());
}

mod with_args;

use with_args::execute_source_with_args;

pub fn execute_text(executor: &mut Executor, source: &str) -> Result<(), ExecuteError> {
    execute_text_with_args(executor, source, &[])
}

pub fn execute_text_with_args(
    executor: &mut Executor,
    source: &str,
    args: &[String],
) -> Result<(), ExecuteError> {
    execute_source_with_args(executor, source, args, None, None)
}

pub(super) fn execute_text_maybe_redirected(
    executor: &mut Executor,
    source: &str,
    args: &[String],
    redirect_cmd: Option<&CommandNode>,
    source_name: Option<&str>,
) -> Result<(), ExecuteError> {
    let has_redirects = redirect_cmd.is_some_and(|cmd| {
        !cmd.redirects.is_empty()
            || cmd.redirect_in.is_some()
            || cmd.redirect_out.is_some()
            || cmd.append.is_some()
            || cmd.redirect_err.is_some()
            || cmd.redirect_err_append.is_some()
            || cmd.heredoc.is_some()
            || cmd.heredoc_body.is_some()
            || cmd.here_string.is_some()
            || cmd.here_string_carrier.is_some()
            || !cmd.heredoc_redirects.is_empty()
    });
    let result = if has_redirects {
        let redirect_cmd = redirect_cmd.expect("checked above");
        // GNU execute_cmd.c applies the command's redirections once for the
        // whole sourced text (redir.c do_redirection_internal). The outer
        // scope opens/anchors the targets; each executed group then carries
        // the inherited per-leaf redirects like the script driver.
        executor.with_command_input_redirects(redirect_cmd, |executor| {
            executor.with_loop_fd_heredocs(redirect_cmd, |executor| {
                execute_source_with_args(executor, source, args, source_name, Some(redirect_cmd))
            })
        })
    } else {
        execute_source_with_args(executor, source, args, source_name, None)
    };
    // rubash#846: sourced text runs as a fresh frame (GNU evalfile
    // parse_and_execute) — an inner compound's own redirect failure
    // arrives here as plain status, never flipped. Discard the mark; the
    // caller judges by status only.
    executor.compound_redirect_failed.set(false);
    result
}

/// GNU builtins/evalfile.c source_file -> evalstring.c parse_and_execute:
/// sourced text is read and executed one complete command group at a time,
/// so `alias`/`shopt -s expand_aliases` take effect for later groups — a
/// whole-file pre-parse would leave group-internal aliases (like modernish's
/// `forever do ... done` inside function bodies) unexpanded. Each group's
/// text is alias-expanded with the live table before parsing, and the
/// STREAMED marker suspends executor-level re-expansion, matching
/// run_history_group's contract.
///
/// rubash#753: a DISCARD-class word-expansion failure (failglob / redirect
/// no-match) inside the sourced text ends only the sourced file — GNU's
/// parse_and_execute installs the same local top_level catch as `eval`
/// (evalstring.c:365,422-442), so the CALLER's remaining commands run
/// (`source f; echo K` prints K when f's failing line was the last one).
/// The group's own walk already skipped the failing line's tail inside the
/// group (the group list runs one level below the reader, and the armed
/// abandon makes it the discard boundary); `absorb_failglob_discard` after
/// each group keeps the armed abandon from leaking into the caller's
/// reader loop. The exit code is left alone: the failglob site set 1, and
/// a later group that ran fine leaves its own status — GNU's per-line
/// parse_and_execute loop semantics.
pub(super) fn run_source_groups(
    executor: &mut Executor,
    source: &str,
    redirect_cmd: Option<&CommandNode>,
) -> Result<(), ExecuteError> {
    let entry_parse_posix = executor.get_env("__RUBASH_POSIX_MODE") == Some("1");
    let entry_extglob = crate::lexer::parse_extended_glob();
    let (_, _, entry_aliases_enabled, entry_alias_generation) = executor.runtime_parse_state();
    let mut index = 0usize;
    let mut ran_any = false;

    // Fast path: reuse pre-grouped, pre-parsed ASTs for repeated `source` calls
    // with identical file contents and parser state, skipping line splitting,
    // streaming group gathering, and re-lexing. If parser state changes between
    // groups (e.g., an inline `alias`, `shopt`, or `set -o posix`), resume the
    // slow group reader cleanly at the exact next line index.
    // Alias generations are local to an executor, but this cache is shared
    // by every executor on the thread. When aliases can expand, let the
    // reader consult this shell's table (GNU parse.y:3249 alias_expand_token).
    let use_cache = source.len() <= SOURCE_GROUPS_CACHE_MAX_BYTES && executor.aliases_inactive();
    let cached_groups = if use_cache {
        SOURCE_GROUPS_CACHE.with(|cache| {
            let cache = cache.borrow();
            cache
                .iter()
                .find(|(k, _)| {
                    k.posix_mode == entry_parse_posix
                        && k.extglob_gate == entry_extglob
                        && k.aliases_enabled == entry_aliases_enabled
                        && k.alias_generation == entry_alias_generation
                        && k.source == source
                })
                .map(|(_, v)| Arc::clone(v))
        })
    } else {
        None
    };

    if let Some(groups) = cached_groups {
        let mut fell_back = false;
        for (g_idx, group) in groups.iter().enumerate() {
            if g_idx > 0 {
                let cur_posix = executor.get_env("__RUBASH_POSIX_MODE") == Some("1");
                let cur_extglob = crate::lexer::parse_extended_glob();
                let (_, _, cur_aliases_enabled, cur_alias_gen) = executor.runtime_parse_state();
                if cur_posix != entry_parse_posix
                    || cur_extglob != entry_extglob
                    || cur_aliases_enabled != entry_aliases_enabled
                    || cur_alias_gen != entry_alias_generation
                {
                    fell_back = true;
                    break;
                }
            }
            let ast_owned;
            let ast_ref: &Ast = if let Some(cmd) = redirect_cmd {
                let mut cloned = group.ast.clone();
                executor.apply_inherited_command_output_redirects(cmd, &mut cloned)?;
                ast_owned = cloned;
                &ast_owned
            } else {
                &group.ast
            };
            let old_streamed = executor
                .shell_state
                .env_vars
                .get("__RUBASH_ALIAS_STREAMED")
                .cloned();
            executor
                .shell_state
                .env_vars
                .insert("__RUBASH_ALIAS_STREAMED".to_string(), "1".to_string());
            let saved_list_boundary = executor.enter_discard_boundary_list();
            if let Some(file) = executor.shell_state.bash_source_stack.first().cloned() {
                executor.debugger_register_syntax(&file, ast_ref);
            }
            let group_result =
                executor.with_xtrace_indirection(|executor| executor.execute_ast(ast_ref));
            executor.leave_discard_boundary_list(saved_list_boundary);
            executor.absorb_failglob_discard();
            match old_streamed {
                Some(value) => executor
                    .shell_state
                    .env_vars
                    .insert("__RUBASH_ALIAS_STREAMED".to_string(), value),
                None => executor
                    .shell_state
                    .env_vars
                    .remove("__RUBASH_ALIAS_STREAMED"),
            };
            ran_any = true;
            index = group.next_line_index;
            let parse_error = executor.take_parse_error();
            match group_result {
                Ok(()) if !parse_error => {}
                Ok(()) => {
                    executor.debugger_note_exception_site(
                        crate::debugger::ExceptionKind::ParseError,
                        2,
                        executor.shell_state.bash_source_stack.first().map(|file| {
                            crate::debugger::SourceLocation::new(
                                file.clone(),
                                group.start_line as u32,
                            )
                        }),
                    )?;
                    executor.set_exit_code(2);
                    executor.take_exit_jump_pending();
                    if executor.evalstring_syntax_error_exits() {
                        return Err(ExecuteError::ExitCode(2));
                    }
                    return Ok(());
                }
                Err(ExecuteError::ExitCode(code)) if parse_error => {
                    executor.debugger_note_exception_site(
                        crate::debugger::ExceptionKind::ParseError,
                        code,
                        executor.shell_state.bash_source_stack.first().map(|file| {
                            crate::debugger::SourceLocation::new(
                                file.clone(),
                                group.start_line as u32,
                            )
                        }),
                    )?;
                    executor.set_exit_code(code);
                    executor.take_exit_jump_pending();
                    if executor.evalstring_syntax_error_exits() {
                        executor.set_exit_code(2);
                        return Err(ExecuteError::ExitCode(2));
                    }
                    return Ok(());
                }
                Err(error) => return Err(error),
            }
        }
        if !fell_back {
            if let Some(file) = executor.shell_state.bash_source_stack.first().cloned() {
                executor.debugger_note_syntax_complete(&file);
            }
            if !ran_any {
                executor.set_exit_code(0);
            }
            return Ok(());
        }
    }

    let raw_lines: Vec<&str> = source.split_inclusive('\n').collect();
    let mut cacheable = index == 0 && use_cache;
    let mut recorded_groups: Vec<CachedSourceGroup> = Vec::new();
    while let Some((pending, start_line, _group_lines, feeder_tokens, gather_info)) =
        crate::script_driver::read_next_source_group(executor, &raw_lines, &mut index)
    {
        let line_offset = start_line.saturating_sub(1);
        let pre_alias_text = pending.clone();
        // GNU pushes alias text and consumes it through shell_getc — the
        // yy_readline_get line_number bump (parse.y:2504) only fires on
        // real input fetches, so expansion newlines must not advance
        // line stamps (rubash#3605 run-nquote).
        let (exec_text, expansion_newlines) =
            crate::script_driver::expand_group_aliases_marked(executor, &pending);
        if exec_text.trim().is_empty() {
            continue;
        }
        let parse_posix = executor.get_env("__RUBASH_POSIX_MODE") == Some("1");
        // A group that ran to EOF while still incomplete (unclosed quote,
        // unterminated compound) needs run_source_with_line_offset's
        // unclosed-input diagnostics and prefix execution.
        //
        // rubash#1940: the completeness verdict is only re-derived here
        // when the gatherer did not already certify THIS text complete.
        // read_next_source_group returns feeder tokens only when its loop
        // broke at a complete group (see its doc:
        // `broke_complete && !extglob_toggled`), and in the non-alias arm
        // expand_group_aliases is the identity, so `exec_text` below is
        // byte-identical to the certified `pending`. Re-running
        // index_complete_group then re-scans the whole group text twice
        // more (has_unclosed_input_syntax_posix +
        // stdin_source_needs_more_posix, the latter with a full re-lex)
        // for a verdict the reader already reached incrementally — on
        // nvm.sh's single 165 KB brace group that re-check cost ~3.7 s of
        // the ~5.2 s source run (debug, instrumented). GNU's
        // parse_and_execute (builtins/evalstring.c:348) trusts the
        // reader's own complete-command boundary the same way; there is
        // no second whole-text scan.
        //
        // rubash#1961 extends the same trust two steps further, along
        // the gather's own GroupGatherInfo: (a) an alias-live group that
        // broke complete on the gather's incremental machines over the
        // streaming expansion is certified for the caller's batch
        // expansion when the two texts are byte-identical
        // (`certified_expanded`) — the expansion the machines judged IS
        // this text, so the re-check would re-derive a known verdict;
        // (b) a group the gather loop exhausted at end of input without
        // a complete break is known-incomplete from the collector's own
        // state (`known_incomplete`), so the re-check — which on the
        // truncated-nvm tail cost ~3 s — is skipped for the routing
        // decision it could only confirm. Groups with neither (extglob
        // toggle, parked-fallback breaks) keep the exact re-check and
        // routing they had.
        // The feeder tokenized the stream-expanded text without the
        // expansion-newline marks — its stamps are inflated when an
        // expansion introduced newlines, so reuse is refused there (a
        // false negative only costs the fresh re-lex, never semantics).
        let gatherer_certified = feeder_tokens.is_some()
            && expansion_newlines.is_empty()
            && (exec_text == pre_alias_text
                || gather_info.certified_expanded.as_deref() == Some(exec_text.as_str()));
        let group_complete = gatherer_certified
            || (!gather_info.known_incomplete && index_complete_group(&exec_text, parse_posix));
        if !group_complete {
            cacheable = false;
            // The incomplete group's text is still the output of
            // expand_group_aliases above — aliases already ran at stream
            // level (parse.y:3249 alias_expand_token fires while reading,
            // complete or not), so the same __RUBASH_ALIAS_STREAMED
            // contract as the complete branch applies: executor-level word
            // expansion must not fire a second time over pre-expanded text
            // (`alias let='let --'` inside a sourced module's $( ... )
            // became `let -- --' and killed modernish _IN/sig, rubash#282).
            let old_streamed = executor
                .shell_state
                .env_vars
                .get("__RUBASH_ALIAS_STREAMED")
                .cloned();
            executor
                .shell_state
                .env_vars
                .insert("__RUBASH_ALIAS_STREAMED".to_string(), "1".to_string());
            let saved_list_boundary = executor.enter_discard_boundary_list();
            // WP-8 (debugger design 5.1): name this incomplete unit
            // for syntax registration — run_source_impl takes the
            // identity at its entry. The stack top is this file:
            // the source builtin pushed it before reading groups.
            executor.debug_syntax_unit_file =
                executor.shell_state.bash_source_stack.first().cloned();
            // GNU builtins/evalfile.c runs the sourced text through
            // parse_and_execute (builtins/evalstring.c:348), which bumps
            // indirection_level: under `set -x` the file's commands trace
            // one PS4 level deeper than the `.` line (rubash#1341).
            // rubash#3205: this fresh re-lex of a gathered group
            // starts from the group-ENTRY gate, not the group-end
            // global the gather left behind (see
            // GroupGatherInfo::entry_extended_glob); restore the
            // caller's value afterwards.
            let saved_extended_glob = crate::lexer::parse_extended_glob();
            crate::lexer::set_parse_extended_glob(gather_info.entry_extended_glob);
            let status = executor.with_xtrace_indirection(|executor| {
                crate::script_driver::run_source_with_line_offset_marked(
                    executor,
                    &exec_text,
                    false,
                    line_offset,
                    redirect_cmd,
                    if exec_text == pre_alias_text {
                        None
                    } else {
                        Some(pre_alias_text.as_str())
                    },
                    &expansion_newlines,
                )
            });
            crate::lexer::set_parse_extended_glob(saved_extended_glob);
            executor.leave_discard_boundary_list(saved_list_boundary);
            executor.absorb_failglob_discard();
            match old_streamed {
                Some(value) => executor
                    .shell_state
                    .env_vars
                    .insert("__RUBASH_ALIAS_STREAMED".to_string(), value),
                None => executor
                    .shell_state
                    .env_vars
                    .remove("__RUBASH_ALIAS_STREAMED"),
            };
            ran_any = true;
            let parse_error = executor.take_parse_error();
            if parse_error {
                // DE-06 (design 9.3; PLAN row 12): the parse
                // error aborts this sourced file — a selected
                // `parse-error` filter reports the site and
                // parks the session before the abort completes.
                executor.debugger_note_exception_site(
                    crate::debugger::ExceptionKind::ParseError,
                    2,
                    executor.shell_state.bash_source_stack.first().map(|file| {
                        crate::debugger::SourceLocation::new(file.clone(), start_line as u32)
                    }),
                )?;
                executor.set_exit_code(status);
                // evalstring.c:585-601: a syntax error aborts the remaining
                // sourced text as an ORDINARY failure — no jump_to_top_level.
                // The recursive run_source_impl that diagnosed this abort
                // recorded its ExitCode(2) as a reader exit jump (script_driver
                // run_source_impl's execute_ast arm); consuming the parse-error
                // flag here must consume that jump with it, or the caller
                // (interactive accept_line's `exit_jump && !parse_error` gate,
                // run_stdin_script's break) reads a reader-discard as a real
                // `exit` and kills the session after the sourced file ends
                // (rubash#451 class B: the shell died instead of prompting
                // again). A real `exit` in an earlier group already returned
                // Err out of run_source_groups, so a jump pending at this
                // point can only be the parse abort's.
                executor.take_exit_jump_pending();
                // rubash#2126: the "ordinary failure" reading above is
                // only half of evalstring.c:585-601 — the same passage's
                // parse branch (588-596) DOES jump_to_top_level
                // (ERREXIT) with EX_BADUSAGE when the shell is
                // non-interactive, posixly_correct, not under `command`,
                // and the most recent dispatch is this source/eval
                // itself (this_shell_builtin). Convert under exactly
                // that gate; every other shape keeps the abort-as-
                // ordinary-failure behavior.
                if executor.evalstring_syntax_error_exits() {
                    executor.set_exit_code(2);
                    return Err(ExecuteError::ExitCode(2));
                }
                return Ok(());
            }
            continue;
        }
        // perf10: reuse the gather feeder's committed tokens when the gather
        // certified them equivalent to a fresh whole-group re-lex
        // (read_next_source_group's doc: complete break, no effective
        // extglob toggle, and the feeder's text is this exec_text — by
        // identity in the non-alias arm, by the #1961 byte-compare
        // certification in the alias-live arm; `gatherer_certified`
        // above is exactly that conjunction, so the reuse is gated on
        // it and any certification mismatch falls back to the fresh
        // re-lex). GNU anchor: parse.y:3557 read_token streams input once
        // and never re-tokenizes consumed text; the previous unconditional
        // `tokenize_with_initial_posix(&exec_text, ...)` re-read every byte
        // the feeder had just scanned (perf7: ~1 s of `. ./nvm.sh`, huq
        // 16009 calls vs 5764 parse-only). The pop applies the exact rule
        // `tokenize_comsub_body_with_origin` applies to the fresh stream
        // (the feeder's committed output ends with the per-logical-line
        // separator); position/column/leading_ws/heredoc_end_line semantics
        // are identical because both streams are produced by the same
        // feeder code from the same pushes.
        // rubash#2828: bounded content-keyed parse cache. Re-sourcing a
        // file re-runs this loop over identical group texts; the key
        // carries the exec_text bytes plus the line offset, posix mode,
        // the group-ENTRY extglob gate (what the tokens below are lexed
        // under — the ambient gate at this point is the group-END state
        // the gather left behind and can coincide for groups whose entry
        // gates differ), expand_aliases, and the alias-table generation,
        // so a changed file or alias table can never serve a stale AST.
        let (_posix_mode, _ambient_gate, aliases_enabled, alias_generation) =
            executor.runtime_parse_state();
        let cache_key = crate::executor::RuntimeParseCacheKey::source(
            &exec_text,
            if exec_text == pre_alias_text {
                None
            } else {
                Some(pre_alias_text.as_str())
            },
            line_offset,
            parse_posix,
            gather_info.entry_extended_glob,
            aliases_enabled,
            alias_generation,
        );
        let mut ast = match executor.runtime_parse_lookup(&cache_key) {
            Some(ast) => ast,
            None => {
                let mut tokens = match feeder_tokens {
                    Some(mut tokens) if gatherer_certified => {
                        if tokens
                            .last()
                            .is_some_and(|token| token.kind == crate::lexer::TokenKind::Semicolon)
                        {
                            tokens.pop();
                        }
                        tokens
                    }
                    _ => {
                        // rubash#3205: the fresh re-lex starts from the
                        // group-ENTRY gate (see
                        // GroupGatherInfo::entry_extended_glob), not the
                        // group-end global the gather left behind; restore
                        // the caller's value afterwards.
                        let saved_extended_glob = crate::lexer::parse_extended_glob();
                        crate::lexer::set_parse_extended_glob(gather_info.entry_extended_glob);
                        let tokens =
                            crate::lexer::tokenize_with_initial_posix(&exec_text, parse_posix);
                        crate::lexer::set_parse_extended_glob(saved_extended_glob);
                        tokens
                    }
                };
                if let Some(line) = crate::lexer::heredoc_overflow_line() {
                    executor.mark_parse_error();
                    eprintln!(
                        "{}maximum here-document count exceeded",
                        executor.parser_error_prefix_for_line(line)
                    );
                    executor.set_exit_code(2);
                    return Ok(());
                }
                if line_offset != 0 {
                    for token in &mut tokens {
                        token.position += line_offset;
                        token.column += line_offset;
                        // rubash#3605: end_position shifts with position (same line
                        // space) — see script_driver.rs.
                        token.end_position += line_offset;
                        // rubash#1186: keep logical_line in the same (absolute)
                        // line space as position; see script_driver.rs.
                        token.logical_line += line_offset;
                        // rubash#3605: heredoc_end_line shares that space — see
                        // script_driver.rs.
                        token.heredoc_end_line =
                            token.heredoc_end_line.map(|line| line + line_offset);
                    }
                }
                // GNU builtins/evalfile.c:296: a sourced file runs through
                // parse_and_execute — the SAME parser as the top-level driver, not a
                // lenient reparse. A stray `)` / `;;` at command position is a syntax
                // error that aborts the remaining sourced text (rubash#203: `echo )`
                // was silently accepted, the argument swallowed, rc=0, and the rest
                // of the file still ran). parse.y yyerror reports `syntax error near
                // unexpected token `)''; the group's pre-alias text is supplied so
                // the diagnostic can echo the offending physical line
                // (parse.y:6866 print_offending_line).
                let ast = crate::parser::parse_with_options(
                    &tokens,
                    crate::parser::ParseLoopOptions {
                        stray_close_is_error: true,
                        source_text: Some(exec_text.as_str().into()),
                        diagnostic_text: if exec_text == pre_alias_text {
                            None
                        } else {
                            Some(pre_alias_text.as_str().into())
                        },
                        source_line_offset: line_offset,
                    },
                );
                executor.runtime_parse_store(cache_key, &ast);
                ast
            }
        };
        // rubash#1138: a gathered group is one GNU reader unit — a
        // syntax error anywhere in it voids the whole group
        // (evalstring.c parse_and_execute parses before executing).
        crate::script_driver::apply_parse_error_unit_voiding(&mut ast);
        if cacheable {
            if exec_text != pre_alias_text
                || parse_posix != entry_parse_posix
                || gather_info.entry_extended_glob != entry_extglob
                || aliases_enabled != entry_aliases_enabled
                || alias_generation != entry_alias_generation
                || ast
                    .commands
                    .iter()
                    .any(crate::script_driver::command_tree_has_parse_error)
            {
                cacheable = false;
                recorded_groups.clear();
            } else {
                recorded_groups.push(CachedSourceGroup {
                    start_line,
                    next_line_index: index,
                    ast: ast.clone(),
                });
            }
        }
        if let Some(cmd) = redirect_cmd {
            executor.apply_inherited_command_output_redirects(cmd, &mut ast)?;
        }
        // The group's words are final: executor-level alias expansion would
        // expand them a second time (run_history_group precedent). Save the
        // marker so a nested `.` inside an already-streamed context restores
        // the caller's value instead of clearing it.
        let old_streamed = executor
            .shell_state
            .env_vars
            .get("__RUBASH_ALIAS_STREAMED")
            .cloned();
        executor
            .shell_state
            .env_vars
            .insert("__RUBASH_ALIAS_STREAMED".to_string(), "1".to_string());
        let saved_list_boundary = executor.enter_discard_boundary_list();
        // WP-8 (debugger design 5.1): register this unit's syntax
        // view with the attached session before it executes, under
        // the identity on the source stack's top — the file the
        // source builtin pushed before reading groups, in the
        // engine's own spelling.
        if let Some(file) = executor.shell_state.bash_source_stack.first().cloned() {
            executor.debugger_register_syntax(&file, &ast);
        }
        // Same parse_and_execute indirection bump as the incomplete-group
        // arm above (builtins/evalstring.c:348; rubash#1341).
        let group_result = executor.with_xtrace_indirection(|executor| executor.execute_ast(&ast));
        executor.leave_discard_boundary_list(saved_list_boundary);
        executor.absorb_failglob_discard();
        match old_streamed {
            Some(value) => executor
                .shell_state
                .env_vars
                .insert("__RUBASH_ALIAS_STREAMED".to_string(), value),
            None => executor
                .shell_state
                .env_vars
                .remove("__RUBASH_ALIAS_STREAMED"),
        };
        ran_any = true;
        let parse_error = executor.take_parse_error();
        match group_result {
            Ok(()) if !parse_error => {}
            Ok(()) => {
                // DE-06 (design 9.3; PLAN row 12): the parse
                // error aborts this sourced file — a selected
                // `parse-error` filter reports the site and
                // parks the session before the abort completes.
                executor.debugger_note_exception_site(
                    crate::debugger::ExceptionKind::ParseError,
                    2,
                    executor.shell_state.bash_source_stack.first().map(|file| {
                        crate::debugger::SourceLocation::new(file.clone(), start_line as u32)
                    }),
                )?;
                // GNU evalstring.c:585-606: a syntax error aborts the
                // remaining file; `.` itself returns 2.
                executor.set_exit_code(2);
                executor.take_exit_jump_pending();
                // rubash#2126: evalstring.c:588-596's parse branch —
                // under the POSIX gate with this source as the most
                // recent dispatch, the abort is a jump_to_top_level
                // (ERREXIT) at EX_BADUSAGE, not a return.
                if executor.evalstring_syntax_error_exits() {
                    return Err(ExecuteError::ExitCode(2));
                }
                return Ok(());
            }
            Err(ExecuteError::ExitCode(code)) if parse_error => {
                // DE-06 (design 9.3; PLAN row 12): same site,
                // on the flagged-jump arm.
                executor.debugger_note_exception_site(
                    crate::debugger::ExceptionKind::ParseError,
                    code,
                    executor.shell_state.bash_source_stack.first().map(|file| {
                        crate::debugger::SourceLocation::new(file.clone(), start_line as u32)
                    }),
                )?;
                executor.set_exit_code(code);
                // Same discard-not-exit classification as the incomplete
                // branch above: the flagged jump is the parse abort's, not a
                // real `exit` (that returns Err with parse_error clear).
                executor.take_exit_jump_pending();
                // rubash#2126: same evalstring.c:588-596 conversion on
                // the flagged-jump arm (the status normalizes to
                // EX_BADUSAGE — the parse abort's code is already 2 on
                // every shape that reaches here with the flag set).
                if executor.evalstring_syntax_error_exits() {
                    executor.set_exit_code(2);
                    return Err(ExecuteError::ExitCode(2));
                }
                return Ok(());
            }
            Err(error) => return Err(error),
        }
    }
    // WP-8 (debugger design 5.1): the reader reached the end of
    // the file — lines no group attributed a command to are now
    // soundly dead rather than pending. (The early returns above —
    // parse aborts — skip this on purpose: that text was not read
    // to its end.) The stack top is still this file here; the
    // caller pops it after this returns.
    if cacheable && !recorded_groups.is_empty() {
        let end_posix = executor.get_env("__RUBASH_POSIX_MODE") == Some("1");
        let end_extglob = crate::lexer::parse_extended_glob();
        let (_, _, end_aliases_enabled, end_alias_gen) = executor.runtime_parse_state();
        if end_posix == entry_parse_posix
            && end_extglob == entry_extglob
            && end_aliases_enabled == entry_aliases_enabled
            && end_alias_gen == entry_alias_generation
        {
            SOURCE_GROUPS_CACHE.with(|cache| {
                let mut cache = cache.borrow_mut();
                if cache.len() >= SOURCE_GROUPS_CACHE_MAX_ENTRIES {
                    cache.clear();
                }
                cache.insert(
                    SourceGroupsKey {
                        source: source.to_string(),
                        posix_mode: entry_parse_posix,
                        extglob_gate: entry_extglob,
                        aliases_enabled: entry_aliases_enabled,
                        alias_generation: entry_alias_generation,
                    },
                    Arc::new(recorded_groups),
                );
            });
        }
    }
    if let Some(file) = executor.shell_state.bash_source_stack.first().cloned() {
        executor.debugger_note_syntax_complete(&file);
    }
    // GNU builtins/source.def: the return status of `.` is the exit status
    // of the last command executed in the file, or **zero** when no commands
    // run (builtins.tests sources a zero-length file and expects $? == 0).
    if !ran_any {
        executor.set_exit_code(0);
    }
    Ok(())
}

/// Whether the accumulated group text ended syntactically complete. At EOF
/// an incomplete tail means the file itself ends inside an unclosed
/// construct, which is the run_source_with_line_offset unclosed-input path.
fn index_complete_group(text: &str, posix: bool) -> bool {
    !crate::lexer::has_unclosed_input_syntax_posix(text, posix)
        && !crate::script_driver::stdin_source_needs_more_posix(text, posix)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_cache_respects_independent_alias_tables() {
        // parse.y:3249 alias_expand_token consults the current shell's aliases.
        // Two executors can have the same generation but different aliases.
        for (alias, status) in [("other", 0), ("true", 1)] {
            let mut executor = Executor::new();
            execute_text(&mut executor, "shopt -s expand_aliases\n").unwrap();
            execute_text(&mut executor, &format!("alias {alias}=false\n")).unwrap();
            execute_text(&mut executor, "true\n").unwrap();
            assert_eq!(executor.last_exit_code(), status, "alias {alias}");
        }
    }
}
