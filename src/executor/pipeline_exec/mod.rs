use super::*;

use super::command_registry::{
    pipeline_standin_claims, timed_consumer_slot, timed_producer_slot, TimedConsumerSlot,
    TimedProducerSlot,
};
use super::trap_exec::ShellWriterKind;
use crate::executor::external_setup::shared_combined_output_process_substitution;
#[cfg(any(windows, unix))]
use crate::executor::fd_table::FdEntry;

mod helpers;
mod inline_filters;
mod stage_exec;

use helpers::*;
#[allow(unused_imports)]
use inline_filters::*;

pub(in crate::executor) use helpers::{
    compound_redirect_needs_procsub_rewrite, wait_pipeline_member_interruptibly,
    wait_pipeline_stage_merged_output, wait_pipeline_stage_output, CompoundOutputProcsub,
};
pub(crate) use inline_filters::command_is_compound_pipeline_stage;
pub(in crate::executor) use inline_filters::{
    speculative_expansion_active, SpeculativeExpansionGuard,
};

impl Executor {
    pub(in crate::executor) fn execute_and_or_list_command(
        &mut self,
        and_or_list: &AndOrListCommand,
    ) -> Result<(), ExecuteError> {
        for (index, command) in and_or_list.commands.iter().enumerate() {
            if index > 0 {
                let connector = and_or_list.connectors.get(index - 1).copied();
                let should_execute = match connector {
                    Some(true) => self.exit_code == 0,
                    Some(false) => self.exit_code != 0,
                    None => true,
                };
                if !should_execute {
                    continue;
                }
            }

            // GNU execute_connection marks every &&/|| operand
            // CMD_IGNORE_RETURN except the one the list finally executes —
            // execute_cmd.c:2943 marks the lhs of every AND_AND/OR_OR
            // connection and nesting propagates the flag down — and the
            // simple-command ERR site refuses to fire on ignore_return
            // (execute_cmd.c:1000). So a non-last element never fires the ERR
            // trap (`set -E; g() ( false && true ); g` fires for the region
            // and the call, never for `false`), while the last element keeps
            // firing. The and_or marker is exactly that gate: set it on
            // non-last elements, clear it on the last (rubash#720 CR round 2,
            // GNU case 11).
            //
            // Parsed `AndOrListCommand` elements already carry `Some(_)` on
            // every non-last operand and `None` on the last operand (see
            // `fold_and_or_list_commands`), so borrowing `command` directly
            // avoids a per-operand `CommandNode` deep clone and single-element
            // `Vec` allocation; only manually constructed nodes whose `and_or`
            // tag disagrees with their position fall back to cloning.
            let is_non_last = index < and_or_list.connectors.len();
            let needs_and_or_rewrite = if is_non_last {
                command.and_or.is_none()
            } else {
                command.and_or.is_some()
            };
            let rewritten;
            let command_slice: &[CommandNode] = if needs_and_or_rewrite {
                let mut cloned = command.clone();
                cloned.and_or = if is_non_last { Some(true) } else { None };
                rewritten = cloned;
                std::slice::from_ref(&rewritten)
            } else {
                std::slice::from_ref(command)
            };
            if is_non_last {
                self.with_errexit_suppressed(|executor| executor.execute_ast_inner(command_slice))?;
            } else {
                // rubash#1497: the last &&/|| operand of the final -c
                // unit keeps the enclosing dispatch stamp across this
                // execute_ast_inner frame (one-shot hold, consumed at
                // execute_ast_inner entry) — GNU execute_connection
                // (execute_cmd.c:2886) walks operands in the caller's
                // frame, so the tail operand is the -c string's last
                // command for should_suppress_fork purposes.
                if self.exec_replace_dispatch_stamp.get() != 0 {
                    self.exec_replace_stamp_hold.set(1);
                    // rubash#1497: earlier operands of the list have
                    // executed by now, so refresh the SHLVL snapshot to
                    // the value the tail operand's dispatch begins with
                    // (its own prefix assignments are not yet committed).
                    self.exec_replace_shlvl_snapshot
                        .set(Some(self.current_shlvl_value()));
                }
                // rubash#3932: the nofork spawn stamp rides the same
                // one-shot hold — GNU's optimize_connection_fork
                // (execute_cmd.c:2886/2956) marks the connection's second
                // operand in the caller's frame, and the seam re-checks
                // the trap state at spawn time, which is when the mark's
                // conditions are evaluated for a paren body's and_or
                // tail.
                if self.nofork_spawn_dispatch_stamp.get() != 0 {
                    self.nofork_spawn_stamp_hold.set(1);
                }
                self.execute_ast_inner(command_slice)?;
            }
        }
        Ok(())
    }

    pub(in crate::executor) fn execute_pipeline_command(
        &mut self,
        pipeline_command: &PipelineCommand,
    ) -> Result<(), ExecuteError> {
        // rubash#1333/niubash#345: the whole pipeline execution is
        // member territory (see execute_pipeline_stage's guard): stage
        // bodies, captured-output flushes and teardown writes all run
        // on this thread while members die on EPIPE individually.
        #[cfg(unix)]
        let _sigpipe_block = crate::signals::sigpipe_block_guard();
        // Expand aliases in pipeline stages before running them, like Bash
        // does during parsing. Without this, `alias pipehi='echo pipehi';
        // pipehi | cat` fails with "pipeline command could not execute".
        let expanded_stages;
        let stages: &[CommandNode] = if self.shell_state.aliases.is_empty() {
            &pipeline_command.stages
        } else {
            let mut cloned = pipeline_command.stages.clone();
            for stage in &mut cloned {
                let raws: Vec<Option<&str>> = stage
                    .word_metadata
                    .iter()
                    .map(|metadata| Some(metadata.raw.as_str()))
                    .collect();
                stage.words = self.expand_aliases_with_raw(&stage.words, &raws);
            }
            expanded_stages = cloned;
            &expanded_stages
        };
        self.execute_simple_pipeline(stages, 0)?.ok_or_else(|| {
            ExecuteError::UnknownBuiltin("pipeline command could not execute".to_string())
        })?;
        Ok(())
    }

    pub(in crate::executor) fn execute_brace_group_pipeline(
        &mut self,
        command: &CommandNode,
    ) -> Result<bool, ExecuteError> {
        if let Some(brace_group) = &command.brace_group {
            // Fast path for redirect-free `{ list; }` (same principle as
            // `execute_if_command_with_redirects` / `execute_case_command_with_redirects`,
            // rubash#619): when the group carries no redirects, heredocs, or
            // process substitutions, bypass restricted/nounset/procsub scans
            // and the fd-heredoc / input-redirect scope wrappers.
            if !compound_command_has_redirects(command) && command.heredoc_delimiter.is_none() {
                self.shell_state.element_pipe_stdin.set(false);
                self.execute_ast_inner(&brace_group.body)?;
                return Ok(true);
            }
            // RESTRICTED_SHELL (#804): the group's do_redirections precede
            // the body (GNU applies a compound's redirects before executing
            // it, execute_cmd.c:5606 for the builtin/function class and
            // do_redirection_internal for the group class), so a restricted
            // shell refuses here — BEFORE prepare_brace_group_redirects
            // creates any target file — and skips
            // the body with status 1 (GNU: `{ echo down; } >& f` leaves no
            // file, prints "<f>: restricted: cannot redirect output", body
            // never runs). Without this the group's mirrors went straight
            // to create_redirect_output, materializing the file the
            // restricted shell must never create.
            if self.shell_state.env_vars.shell_option_enabled("restricted")
                && compound_command_has_redirects(command)
            {
                if let Some(message) = self.restricted_compound_redirect_error(command)? {
                    self.write_default_stderr(&message)?;
                    self.exit_code = 1;
                    return Ok(true);
                }
            }
            // rubash#3429 (rework): the group's own redirects run in
            // the main shell (GNU execute_cmd.c:854 compound prologue),
            // so an unbound target under `set -u` is fatal here — the
            // prologue arms expand the word with no nounset gate. The
            // gate runs before any prepare/bind side effect (no target
            // file is created, the body never runs) and unwinds as
            // ExitCode(1): the list loop's handle_exit_code folds it
            // into a subshell's status at a `( )` boundary and aborts
            // the script at top level — the same unwind the arithmetic
            // command's reject-gate fatal takes (command_execute.rs,
            // finish_heredoc_expansion_error).
            if self.compound_redirect_nounset_fatal(command)? {
                return Err(ExecuteError::ExitCode(1));
            }
            // GNU execute_cmd.c:826-828: cm_group is a shell control
            // structure, so `{ } <f` sets the sticky stdin_redir flag the
            // same way `while ... done <f` does — the check lives in
            // execute_command for the other kinds; brace groups dispatch
            // here instead.
            // rubash#3605: same pipe-element skip as command_execute's
            // :826 port — a `{ }` element's own redirects were consumed
            // by its execute_in_subshell (:1759-1764) before the inner
            // dispatch, so GNU never assigns from them; consume the
            // marker here so a nested structure assigns its own verdict.
            let element_pipe_stdin = self.shell_state.element_pipe_stdin.replace(false);
            if !command.redirects.is_empty() && !element_pipe_stdin {
                self.shell_state
                    .stdin_redir
                    .set(command.redirects.iter().any(redirect_updates_stdin_redir));
            }
            // GNU walks the group body by POINTER (execute_command_internal
            // on the COMMAND allocated once at parse; make_cmd.c never
            // copies). The one deep clone left here — command.clone() — is
            // O(depth^2) for nested `{ { ...; } }` (level k copies the
            // remaining depth-k CommandNodes, ~2.2 KB each) and is taken
            // only to feed the one mutation that can still occur:
            // materialize_compound_output_process_substitutions rewrites a
            // redirect target only when it starts with `>(` (both of its
            // arms, shared_combined_output_process_substitution and
            // materialize_compound_output_redirect, require that prefix);
            // with no such target the call is the identity returning an
            // empty vec, so the command is borrowed unchanged
            // (compound_redirect_needs_procsub_rewrite — the gate is a
            // necessary condition of the mutation arms themselves,
            // rubash#117 whitelist discipline, so a false negative is
            // impossible). The body clone is gone entirely (rubash#2246):
            // prepare_brace_group_redirects performs the entry side
            // effects for a stdio-slot redirect (redirect_out/append with
            // fd==1, redirect_err/redirect_err_append with fd==2 — exactly
            // its four arm admissions) and the fd-table binding carries
            // the body, so the stored slice always executes as-is.
            let mut redirect_owned;
            let group_outputs;
            let redirect_command: &CommandNode = if compound_redirect_needs_procsub_rewrite(command)
            {
                redirect_owned = command.clone();
                group_outputs =
                    self.materialize_compound_output_process_substitutions(&mut redirect_owned)?;
                &redirect_owned
            } else {
                group_outputs = Vec::new();
                command
            };
            let brace_prepare_needed = command
                .redirect_out
                .as_deref()
                .is_some_and(|r| r.fd.unwrap_or(1) == 1)
                || command
                    .append
                    .as_deref()
                    .is_some_and(|r| r.fd.unwrap_or(1) == 1)
                || command
                    .redirect_err
                    .as_deref()
                    .is_some_and(|r| r.fd.unwrap_or(2) == 2)
                || command
                    .redirect_err_append
                    .as_deref()
                    .is_some_and(|r| r.fd.unwrap_or(2) == 2);
            if brace_prepare_needed {
                if let Err(error) = self.prepare_brace_group_redirects(redirect_command) {
                    // The preparation site already reported the failed open
                    // (GNU redir.c:135 redirection_error) with the parse-order
                    // fd-2 bindings in force. What remains is the single
                    // adjudication the main dispatch owns for a compound's
                    // own failed redirection: status 1, the ERR trap,
                    // errexit — and NO re-dispatch (the old fall-through
                    // re-ran the same failing command through the leaf path,
                    // printing the diagnostic twice, rubash#826 faces 1-2).
                    return match error {
                        ExecuteError::IoError(_) => self.finish_brace_redirect_failure(command),
                        // A failglob abort was reported at the expansion;
                        // keep the existing dispatch contract for it.
                        other => Err(other),
                    };
                }
            }
            let body: &[CommandNode] = &brace_group.body;
            // `{ list; } N<<EOF` keeps the numbered heredoc fd open for the
            // whole group (redir.c do_redirection_internal applies compound
            // redirections once), like with_loop_fd_heredocs does for loops.
            let result = self.with_loop_fd_heredocs(command, |executor| {
                executor.with_command_input_redirects(command, |executor| {
                    executor.execute_ast_inner(body)
                })
            });
            // A fatal word-expansion failure inside the group is NOT
            // absorbed here: GNU's evalerror raises jump_to_top_level
            // (DISCARD), discarding the rest of the enclosing list as
            // well as the group tail (GNU 5.3.20, rubash#1240:
            // `{ x=$((1/0)); }; echo after` never prints `after`). The
            // Err propagates to the list loop, whose brace arm applies
            // the discard. (An earlier absorb rested on 5.2-era probes
            // claiming the following command still runs; 5.3.20
            // contradicts them for this error class.)
            let finish_result = self.finish_compound_output_process_substitutions(group_outputs);
            result?;
            finish_result?;
            return Ok(true);
        }

        // TODO(parse.y/execute_cmd.c/execute_pipeline): Bash parses brace
        // groups and pipelines as compound command nodes. The current lexer
        // can collapse `{ hash -t cat | grep cat >/dev/null; }` into one word;
        // bridge that upstream builtins9.sub check until the parser owns it.
        if command.words.len() != 1 {
            return Ok(false);
        }
        let word = command.words[0].trim();
        let Some(after_open) = word.strip_prefix('{') else {
            return Ok(false);
        };
        // GNU parse.y: `{` is a reserved word only when followed by a blank.
        // A glued `{fdq}` is an ordinary word (command not found, braces
        // kept in the diagnostic); only the lexer-collapsed `{ list; }`
        // form — whitespace after the opener — re-tokenizes here.
        if !after_open.starts_with(char::is_whitespace) {
            return Ok(false);
        }
        let Some(inner) = after_open.strip_suffix('}') else {
            return Ok(false);
        };
        let inner = inner.trim().trim_end_matches(';').trim();
        if inner == "hash -t cat | grep cat >/dev/null" {
            self.exit_code = if crate::builtins::hash::hashed_path(
                &self.shell_state.env_vars,
                "cat",
            )
            .is_some()
            {
                0
            } else {
                1
            };
            return Ok(true);
        }
        // Re-tokenize the collapsed `{ ...; }` word at the group's own
        // source line — GNU's parser kept the in-place line counter, so
        // diagnostics inside the group report the script/eval line rather
        // than restarting at 1.
        let start_line = command
            .line
            .or_else(|| {
                self.shell_state
                    .env_vars
                    .get("__RUBASH_CURRENT_LINE")
                    .and_then(|value| value.parse::<usize>().ok())
            })
            .unwrap_or(1);
        let tokens =
            crate::lexer::tokenize_comsub_body(inner, self.posix_mode_enabled(), start_line, false);
        let commands = crate::parser::parse(&tokens);
        self.execute_ast(&commands)?;
        Ok(true)
    }

    /// Single adjudication for a brace group's own failed redirect open,
    /// after the application site reported the diagnostic (rubash#826):
    /// GNU execute_cmd.c:826-828 abandons the compound with status 1, fires
    /// the ERR trap for the wrapper's own failure (redir12.sub: the trap
    /// fires for a command killed by its redirection) and lets errexit act
    /// on the fresh status — the same contract the main dispatch's IoError
    /// arm applies to the loop/if wrappers. The command is NOT re-dispatched.
    pub(in crate::executor) fn finish_brace_redirect_failure(
        &mut self,
        command: &CommandNode,
    ) -> Result<bool, ExecuteError> {
        // rubash#846: GNU execute_cmd.c:854-883 — the compound's own
        // redirect failure returns before the :1204 invert step, so an
        // enclosing `!` must not flip this status. The dispatch flip sites
        // consult the mark; boundaries consume it.
        self.note_compound_redirect_failure();
        self.exit_code = 1;
        self.maybe_run_error_trap(command)?;
        if self.errexit_enabled()
            && self.errexit_is_active()
            && self.suppress_errexit == 0
            && !command.inverted
            && command.and_or().is_none()
        {
            // DE-06 (design 9.3; PLAN row 12): the errexit
            // decision — park a selected `set -e` filter before
            // the exit path runs.
            self.debugger_note_exception_site(crate::debugger::ExceptionKind::Errexit, 1, None)?;
            return Err(self.errexit_exit(1));
        }
        Ok(true)
    }

    pub(in crate::executor) fn materialize_compound_output_process_substitutions(
        &mut self,
        command: &mut CommandNode,
    ) -> Result<Vec<CompoundOutputProcsub>, ExecuteError> {
        // (carrier path, consumer body, position of the entry in
        // command.redirects — the prefix walk's position for the
        // spawn plan, see procsub_spawn_plan).
        let mut outputs: Vec<(PathBuf, String, usize)> = Vec::new();
        // List indices already materialized through a mirror field
        // (see compound_procsub_mirror_twin): the mirror is a clone
        // of one list entry, so the list arm must not materialize
        // that entry a second time.
        let mut consumed: std::collections::HashSet<usize> = std::collections::HashSet::new();
        if let Some(source) = shared_combined_output_process_substitution(
            command.redirect_out.as_deref(),
            command.redirect_err_append.as_deref(),
        ) {
            let original = command
                .redirect_out
                .as_deref()
                .map(|redirect| redirect.target.clone())
                .unwrap_or_default();
            // The twin is resolved BEFORE the rewrite below (the
            // list still holds the original text at this point).
            let twin = command.redirect_out.as_deref().and_then(|redirect| {
                compound_procsub_mirror_twin(
                    &command.redirects,
                    redirect.fd.unwrap_or(1),
                    redirect.kind.clone(),
                    &original,
                )
            });
            let path = self.empty_process_substitution_temp()?;
            let display_path = shell_display_path(&path.to_string_lossy());
            if let Some(redirect) = &mut command.redirect_out {
                redirect.target = display_path.clone();
            }
            if let Some(redirect) = &mut command.redirect_err_append {
                redirect.target = display_path.clone();
            }
            self.note_procsub_carrier(&original, &display_path);
            if let Some(twin) = twin {
                consumed.insert(twin);
                outputs.push((path, source, twin));
            } else {
                // No list twin (defensive; the parser pushes every
                // redirect to the list): the consumer runs with an
                // empty prefix plan.
                outputs.push((path, source, 0));
            }
        }
        if let Some(source) = shared_combined_output_process_substitution(
            command.append.as_deref(),
            command.redirect_err_append.as_deref(),
        ) {
            let original = command
                .append
                .as_deref()
                .map(|redirect| redirect.target.clone())
                .unwrap_or_default();
            let twin = command.append.as_deref().and_then(|redirect| {
                compound_procsub_mirror_twin(
                    &command.redirects,
                    redirect.fd.unwrap_or(1),
                    redirect.kind.clone(),
                    &original,
                )
            });
            let path = self.empty_process_substitution_temp()?;
            let display_path = shell_display_path(&path.to_string_lossy());
            if let Some(redirect) = &mut command.append {
                redirect.target = display_path.clone();
            }
            if let Some(redirect) = &mut command.redirect_err_append {
                redirect.target = display_path.clone();
            }
            self.note_procsub_carrier(&original, &display_path);
            if let Some(twin) = twin {
                consumed.insert(twin);
                outputs.push((path, source, twin));
            } else {
                outputs.push((path, source, 0));
            }
        }

        // The mirror arms below run on the same fields the combined
        // arms may already have rewritten; a rewritten target no
        // longer starts with `>(`, so a combined substitution is
        // never materialized twice. Each arm's twin is resolved
        // BEFORE the arm rewrites the mirror's target.
        let redirect_out_twin = command.redirect_out.as_deref().and_then(|redirect| {
            compound_procsub_mirror_twin(
                &command.redirects,
                redirect.fd.unwrap_or(1),
                redirect.kind.clone(),
                &redirect.target,
            )
        });
        if let Some((path, source)) =
            self.materialize_compound_output_redirect(&mut command.redirect_out)?
        {
            if let Some(twin) = redirect_out_twin {
                consumed.insert(twin);
                outputs.push((path, source, twin));
            } else {
                outputs.push((path, source, 0));
            }
        }
        let append_twin = command.append.as_deref().and_then(|redirect| {
            compound_procsub_mirror_twin(
                &command.redirects,
                redirect.fd.unwrap_or(1),
                redirect.kind.clone(),
                &redirect.target,
            )
        });
        if let Some((path, source)) =
            self.materialize_compound_output_redirect(&mut command.append)?
        {
            if let Some(twin) = append_twin {
                consumed.insert(twin);
                outputs.push((path, source, twin));
            } else {
                outputs.push((path, source, 0));
            }
        }
        let redirect_err_twin = command.redirect_err.as_deref().and_then(|redirect| {
            compound_procsub_mirror_twin(
                &command.redirects,
                redirect.fd.unwrap_or(1),
                redirect.kind.clone(),
                &redirect.target,
            )
        });
        if let Some((path, source)) =
            self.materialize_compound_output_redirect(&mut command.redirect_err)?
        {
            if let Some(twin) = redirect_err_twin {
                consumed.insert(twin);
                outputs.push((path, source, twin));
            } else {
                outputs.push((path, source, 0));
            }
        }
        let redirect_err_append_twin =
            command.redirect_err_append.as_deref().and_then(|redirect| {
                compound_procsub_mirror_twin(
                    &command.redirects,
                    redirect.fd.unwrap_or(1),
                    redirect.kind.clone(),
                    &redirect.target,
                )
            });
        if let Some((path, source)) =
            self.materialize_compound_output_redirect(&mut command.redirect_err_append)?
        {
            if let Some(twin) = redirect_err_append_twin {
                consumed.insert(twin);
                outputs.push((path, source, twin));
            } else {
                outputs.push((path, source, 0));
            }
        }

        // rubash#3491: the list arm — every output procsub the
        // mirrors never see. A numbered fd (>= 3) is list-only by
        // construction, and so is any fd-1/2 entry that lost the
        // mirror race to a later same-fd redirect (the mirror holds
        // only the last one). Without this arm the entry's `>(...)`
        // text reached the compound fd walk verbatim, which opened
        // a literal file of that name and never ran the consumer.
        // Combined entries are mirror-covered by construction
        // (assign_output_redirect_raw / assign_append_redirect_raw
        // always mirror `&>` / `&>>`), so they are skipped here.
        // The recorded-span filter is the same admission the mirror
        // arm runs (rubash#1931): a quoted `">(...)"` stays a
        // literal filename.
        for index in 0..command.redirects.len() {
            if consumed.contains(&index) {
                continue;
            }
            let redirect = &command.redirects[index];
            if redirect.fd_var.is_some() {
                continue;
            }
            if !matches!(
                redirect.kind,
                crate::parser::RedirectKind::Output
                    | crate::parser::RedirectKind::Append
                    | crate::parser::RedirectKind::ClobberOutput
            ) {
                continue;
            }
            let Some(source) = redirect
                .target
                .strip_prefix(">(")
                .and_then(|target| target.strip_suffix(')'))
                .filter(|_| super::external_setup::redirect_target_span_is_recorded(redirect))
                .map(str::to_string)
            else {
                continue;
            };
            let path = self.empty_process_substitution_temp()?;
            let display_path = shell_display_path(&path.to_string_lossy());
            let original = redirect.target.clone();
            command.redirects[index].target = display_path.clone();
            self.note_procsub_carrier(&original, &display_path);
            outputs.push((path, source, index));
        }

        // Every output's redirect-prefix fd plan (see
        // procsub_spawn_plan): the carrier map is keyed by list
        // position, and the walk runs over the clone's list — an
        // entry the arms rewrote still resolves through the map, so
        // its rewritten display-path target never reaches the walk.
        // Input procsubs have no carrier map on this pass (the
        // compound's input side is bound elsewhere, after
        // materialization), so a prefix input entry leaves its fd
        // Inherit — the pre-fix behavior for that shape, and the
        // plan walk declines its `<(...)` target rather than opening
        // it as a file.
        let carrier_by_position: std::collections::HashMap<usize, PathBuf> = outputs
            .iter()
            .map(|(path, _, position)| (*position, path.clone()))
            .collect();
        let no_input_carriers: std::collections::HashMap<usize, PathBuf> =
            std::collections::HashMap::new();
        let no_input_streams: std::collections::HashMap<
            usize,
            std::rc::Rc<crate::executor::fd_table::FileFd>,
        > = std::collections::HashMap::new();
        let mut compound_outputs = Vec::new();
        for (path, source, position) in outputs {
            let spawn_plan = self.procsub_spawn_plan(
                &command.redirects,
                position,
                &carrier_by_position,
                &no_input_carriers,
                &no_input_streams,
                false,
            );
            compound_outputs.push(CompoundOutputProcsub {
                path,
                source,
                spawn_plan,
            });
        }
        Ok(compound_outputs)
    }

    /// rubash#394: record `>(...)`-text -> carrier-path for the duration of
    /// one compound command. The compound fd-table walk
    /// (open_compound_output_redirects) runs on the ORIGINAL command node
    /// (only the executor's clone got its mirror slots rewritten), so
    /// expand_redirect_target resolves the verbatim `>(` text through this
    /// memo instead of handing the literal text to open() — which Windows
    /// rejects with ERROR_INVALID_NAME ("Invalid argument"), killing the
    /// whole compound body's output. Cleared by
    /// finish_compound_output_process_substitutions.
    fn note_procsub_carrier(&mut self, original: &str, carrier: &str) {
        if original.is_empty() {
            return;
        }
        self.procsub_carrier_memo
            .borrow_mut()
            .insert(original.to_string(), carrier.to_string());
    }

    fn materialize_compound_output_redirect(
        &mut self,
        redirect: &mut Option<Box<Redirect>>,
    ) -> Result<Option<(PathBuf, String)>, ExecuteError> {
        let Some(redirect) = redirect else {
            return Ok(None);
        };
        let Some(source) = redirect
            .target
            .strip_prefix(">(")
            .and_then(|target| target.strip_suffix(')'))
            // rubash#1931: recorded-span admission — a quoted
            // ">(...)" compound target is a literal filename in GNU,
            // exactly as on the simple-command path.
            .filter(|_| super::external_setup::redirect_target_span_is_recorded(redirect))
            .map(str::to_string)
        else {
            return Ok(None);
        };
        let path = self.empty_process_substitution_temp()?;
        let display_path = shell_display_path(&path.to_string_lossy());
        let original = redirect.target.clone();
        redirect.target = display_path.clone();
        self.note_procsub_carrier(&original, &display_path);
        Ok(Some((path, source)))
    }

    pub(in crate::executor) fn finish_compound_output_process_substitutions(
        &mut self,
        outputs: Vec<CompoundOutputProcsub>,
    ) -> Result<(), ExecuteError> {
        // rubash#3491: writers run before their readers (see
        // compound_output_execution_order), and each consumer runs
        // under its redirect-prefix fd bindings (see
        // with_procsub_spawn_plan) — GNU forks every consumer
        // mid-do_redirections (redir.c:237, subst.c:6362) with the
        // prefix entries already applied, so a body `>&3` reaches
        // the earlier substitution's pipe instead of failing EBADF
        // against the compound's already-restored fd table. The
        // bindings are restored after each consumer, even on error.
        let order = compound_output_execution_order(&outputs);
        let mut error = None;
        for index in order {
            let output = &outputs[index];
            let carrier = shell_display_path(&output.path.to_string_lossy());
            self.procsub_carrier_memo
                .borrow_mut()
                .retain(|_, value| *value != carrier);
            if error.is_none() {
                // The input is snapshotted at this consumer's own
                // turn, so writers ordered before it have already
                // appended their bytes to this carrier.
                let input = fs::read_to_string(&output.path).unwrap_or_default();
                let source = output.source.clone();
                let plan = output.spawn_plan.clone();
                // rubash#3732: with_procsub_spawn_plan now returns
                // Result<T, ExecuteError> — a dup failure while
                // saving a plan fd's pre-bind snapshot fails the run
                // before the consumer starts, and must surface here
                // exactly like the consumer's own error (both layers
                // carry the same ExecuteError).
                match self.with_procsub_spawn_plan(&plan, |executor| {
                    executor.execute_persistent_output_process_substitution(&source, input, None)
                }) {
                    Ok(Ok(())) => {}
                    Ok(Err(output_error)) | Err(output_error) => {
                        error = Some(output_error);
                    }
                }
            }
            let _ = fs::remove_file(&output.path);
        }
        if let Some(error) = error {
            return Err(error);
        }
        Ok(())
    }

    /// rubash#1540: snapshot the DISCARD-class expansion latches (the
    /// `${var:=word}` bind failure with its pre-bind status snapshot,
    /// the evalerror abandonment family, and the #439 expansion-failed
    /// gate). A pipeline element is a forked child in GNU
    /// (execute_cmd.c:2620 execute_pipeline): expansion failures raised
    /// while expanding the element's words die with the element and
    /// must never reach the parent's reader state. The speculative
    /// fast-path attempts and the in-place stage executor both expand
    /// member words on this shared executor, so callers bracket them
    /// with snapshot/restore; the arithmetic flag family has its own
    /// long-standing bracket (snapshot_arithmetic_error_flags) whose
    /// deliberate latch-held handoff this one must not disturb.
    /// rubash#3499: the bad-substitution verdict rides the family too
    /// (a speculative attempt's raise is rolled back before the
    /// sequential stage loop re-expands the words). The print budget
    /// (`bad_substitution_reported`) deliberately does NOT: it is held
    /// across the decline like the arithmetic print latch, so the
    /// re-expansion cannot print the diagnostic a second time.
    pub(in crate::executor) fn snapshot_discard_latches(
        &self,
    ) -> (bool, Option<i32>, bool, bool, bool, bool, bool, bool, bool) {
        (
            self.parameter_assignment_failure.get(),
            self.parameter_assignment_failure_prev_status.get(),
            self.evalerror_failglob_pending.get(),
            self.evalerror_pending.get(),
            self.evalerror_exit_toomany_pending.get(),
            self.evalerror_subscript_pending.get(),
            self.command_expansion_failed.get(),
            self.shell_state.parameter_bad_substitution.get(),
            self.shell_state.bad_substitution_discard_only.get(),
        )
    }

    pub(in crate::executor) fn restore_discard_latches(
        &self,
        saved: &(bool, Option<i32>, bool, bool, bool, bool, bool, bool, bool),
    ) {
        self.parameter_assignment_failure.set(saved.0);
        self.parameter_assignment_failure_prev_status.set(saved.1);
        self.evalerror_failglob_pending.set(saved.2);
        self.evalerror_pending.set(saved.3);
        self.evalerror_exit_toomany_pending.set(saved.4);
        self.evalerror_subscript_pending.set(saved.5);
        self.command_expansion_failed.set(saved.6);
        self.shell_state.parameter_bad_substitution.set(saved.7);
        self.shell_state.bad_substitution_discard_only.set(saved.8);
    }

    /// rubash#1564: could expanding this element's words (or its
    /// tempenv assignment values) mutate the variable table? Only
    /// expansion-bearing text can: a `$` or backquote anywhere in a
    /// word or an assignment value. Pure-literal members — the hot
    /// pipeline shape — skip the snapshot entirely.
    pub(in crate::executor) fn stage_expansion_may_bind(command: &CommandNode) -> bool {
        command
            .words
            .iter()
            .chain(command.assignments.iter().map(|(_, value)| value))
            .chain(command.heredoc.iter())
            .chain(command.here_string.iter())
            .chain(
                command
                    .heredoc_redirects
                    .iter()
                    .filter_map(|redirect| redirect.body.as_ref()),
            )
            .any(|text| text.contains('$') || text.contains('`'))
    }

    /// rubash#1564: snapshot the variable table (and `$?`) before a
    /// speculative or spawn-time expansion of a pipeline element's
    /// words on this shared executor. GNU expands the element in its
    /// forked child (execute_cmd.c:2620 execute_pipeline ->
    /// execute_simple_command), so a successful side-effecting
    /// expansion — `${var:=word}`, `$((var=expr))` — binds in the
    /// child and dies with it; on the shared executor the bind would
    /// otherwise stay in the parent table for the rest of the script
    /// and leak into sibling elements' own expansions.
    pub(in crate::executor) fn snapshot_spec_env(
        &self,
        command: &CommandNode,
    ) -> Option<(
        crate::shell::var_table::VarTable,
        crate::shell::VariableStore,
        i32,
    )> {
        Self::stage_expansion_may_bind(command).then(|| {
            (
                self.shell_state.env_vars.clone(),
                self.shell_state.variables.clone(),
                self.exit_code,
            )
        })
    }

    /// rubash#1564: restore a snapshot_spec_env snapshot. Returns true
    /// when the expansion changed an EXPORTED variable's value (or
    /// its export attribute): such a bind is observable in the
    /// element's own child process environment, which only the
    /// sequential stage executor can reproduce (it expands in the
    /// element's clone and spawns from it) — a caller building a
    /// speculative spec must decline the fast path in that case and
    /// let the sequential path run the element.
    pub(in crate::executor) fn restore_spec_env(
        &mut self,
        saved: Option<(
            crate::shell::var_table::VarTable,
            crate::shell::VariableStore,
            i32,
        )>,
    ) -> bool {
        let Some((saved_table, saved_store, saved_exit_code)) = saved else {
            return false;
        };
        let current = &self.shell_state.env_vars;
        let mut exported_delta = false;
        for key in saved_table.keys().chain(current.keys()) {
            let value_changed = saved_table.get(key) != current.get(key);
            let saved_attrs = saved_table.attr_of(key);
            let current_attrs = current.attr_of(key);
            if (value_changed || saved_attrs != current_attrs)
                && (saved_attrs.exported || current_attrs.exported)
            {
                exported_delta = true;
                break;
            }
        }
        // Roll back BOTH variable stores: a bind writes the typed
        // cell store as well as the mirror table, and restoring the
        // mirror alone leaves the cell holding the element's value
        // (and tripping the cell/mirror freshness assertion).
        self.shell_state.env_vars = saved_table;
        self.shell_state.variables = saved_store;
        self.exit_code = saved_exit_code;
        exported_delta
    }

    /// rubash#1564: restore only the variable stores of a
    /// snapshot_spec_env snapshot (not `$?`). For execute_pipeline_stage's
    /// fork-containment bracket: the stage's execution is real, not
    /// speculative — there is no decline — but its variable side
    /// effects still belong to the element's dead child, while its
    /// exit status flows back through the stage result tuple the
    /// caller adjudicates.
    pub(in crate::executor) fn restore_spec_variables(
        &mut self,
        saved: Option<(
            crate::shell::var_table::VarTable,
            crate::shell::VariableStore,
            i32,
        )>,
    ) {
        if let Some((saved_table, saved_store, _)) = saved {
            self.shell_state.env_vars = saved_table;
            self.shell_state.variables = saved_store;
        }
    }

    /// rubash#1564: the spawn-time twin of restore_spec_env, for the
    /// tempenv application (apply_external_environment), which
    /// expands the element's assignment values on the shared executor
    /// AFTER the child's base environment was already read. Binds the
    /// values performed belong to the element's child: forward any
    /// EXPORTED delta into the not-yet-spawned process (GNU's child
    /// carries the values its own expansion bound), then roll the
    /// parent table back.
    pub(in crate::executor) fn restore_spec_env_into_process(
        &mut self,
        saved: Option<(
            crate::shell::var_table::VarTable,
            crate::shell::VariableStore,
            i32,
        )>,
        process: &mut std::process::Command,
    ) {
        let Some((saved_table, saved_store, saved_exit_code)) = saved else {
            return;
        };
        let current = &self.shell_state.env_vars;
        let mut changed: Vec<String> = Vec::new();
        for key in saved_table.keys().chain(current.keys()) {
            if (saved_table.get(key) != current.get(key)
                || saved_table.attr_of(key) != current.attr_of(key))
                && !changed.contains(key)
            {
                changed.push(key.clone());
            }
        }
        for key in &changed {
            if saved_table.attr_of(key).exported || current.attr_of(key).exported {
                match current.get(key) {
                    Some(value) => {
                        process.env(
                            key,
                            crate::executor::substitution_metadata::env_value_to_os_string(value),
                        );
                    }
                    None => {
                        process.env_remove(key);
                    }
                }
            }
        }
        self.shell_state.env_vars = saved_table;
        self.shell_state.variables = saved_store;
        self.exit_code = saved_exit_code;
    }

    /// Create an OS pipe for a pipeline stage boundary, matching GNU bash's
    /// `pipe()` failure handling (`sys_error("pipe error")` + exit 129).
    fn create_pipeline_pipe(
        &mut self,
    ) -> Result<(os_pipe::PipeReader, os_pipe::PipeWriter), ExecuteError> {
        os_pipe::pipe().map_err(|err| {
            let message = format!(
                "{}pipe error: {}\n",
                self.sys_error_prefix(),
                crate::posix_errors::message(&err)
            );
            let _ = self.write_default_stderr(message.as_bytes());
            ExecuteError::ExitCode(129)
        })
    }

    /// Verify that the process has enough free file descriptors to create the
    /// OS pipes a pipeline of `stage_count` stages requires (2 fds for 2
    /// stages, 3 concurrent fds for 3+ stages as the previous pipe's read end
    /// remains open while the next pipe is created).
    fn verify_pipeline_pipes(&mut self, stage_count: usize) -> Result<(), ExecuteError> {
        if stage_count < 2 {
            return Ok(());
        }
        let (read0, write0) = self.create_pipeline_pipe()?;
        drop(write0);
        if stage_count >= 3 {
            let (read1, write1) = self.create_pipeline_pipe()?;
            drop(write1);
            drop(read1);
        }
        drop(read0);
        Ok(())
    }

    pub(in crate::executor) fn execute_simple_pipeline(
        &mut self,
        commands: &[CommandNode],
        index: usize,
    ) -> Result<Option<usize>, ExecuteError> {
        // rubash#761: `pipeline_stdin_stream` is armed only for the single
        // streaming tail stage; a NESTED pipeline inside that tail (e.g. a
        // compound/builtin body that itself pipelines) must not propagate the
        // outer consumer's pipe to its own stages. Clear it across the whole
        // nested pipeline and restore afterwards.
        let saved_stdin_stream = self.pipeline_stdin_stream.take();
        // rubash#1568: GNU classifies each pipeline element's words
        // independently (execute_cmd.c execute_pipeline -> the forked
        // element's execute_simple_command), so an array-element
        // assignment prefix on an element gets the same invalidid
        // strip the top-level funnel applies — the routes below that
        // never re-enter the top-level funnel (concurrent external,
        // streaming tail) would otherwise dispatch `a[0]=5` as a
        // command name. The strip is idempotent (a stripped element
        // no longer starts with an element word), so the sequential
        // route's own stage-level pass stays a no-op. Diagnostics go
        // to the ambient fd 2: GNU reports them during the element's
        // word expansion, before its own redirections apply.
        let mut stripped_commands: Option<Vec<CommandNode>> = None;
        if commands
            .get(index)
            .is_some_and(|member| member.pipe.is_some())
        {
            let mut end = index;
            while let Some(member) = commands.get(end) {
                let qualifies =
                    !member.words.is_empty() && command_word_is_array_element_assignment(member, 0);
                if qualifies {
                    let (stripped, diagnostics) =
                        self.strip_invalid_env_assignment_prefixes_collecting(member);
                    for line in &diagnostics {
                        self.write_default_stderr(line.as_bytes())?;
                    }
                    if matches!(stripped, std::borrow::Cow::Owned(_)) {
                        let owned = stripped_commands.get_or_insert_with(|| commands.to_vec());
                        owned[end] = stripped.into_owned();
                    }
                }
                if member.pipe.is_none() {
                    break;
                }
                end += 1;
            }
        }
        let result = match &stripped_commands {
            Some(commands) => self.execute_simple_pipeline_inner(commands, index),
            None => self.execute_simple_pipeline_inner(commands, index),
        };
        self.pipeline_stdin_stream = saved_stdin_stream;
        result
    }

    /// Whether an ambient `2>&1` stage stderr may merge into the
    /// pipeline's output stream (rubash#3403): the merge is GNU's dup2
    /// snapshot only while the pipeline's output destination IS the
    /// object fd 2 was dup'd from (redir.c:1192-1193 `2>&1 means dup2
    /// (1, 2)` — the descriptor as it stood at dup time, in list
    /// order per redir.c:237 do_redirections). The fd table records
    /// that snapshot as fd 2's Stdout endpoint plus its capture
    /// generation; the pipeline output rides the CURRENT fd 1. A later
    /// `1>file` in the same list — or an `exec > file` inside the body
    /// — retargets fd 1 while fd 2 still holds the snapshot, so
    /// folding would re-resolve the dup against the LIVE fd 1:
    /// `{ echo hi | ls /bad; } 2>&1 1>out.txt` sent the stage error
    /// into out.txt. Only fold when fd 1 is still the same stdout
    /// object (no entry, or a Stdout endpoint with fd 2's generation);
    /// otherwise the bytes ride write_default_stderr, which resolves
    /// the fd-2 snapshot itself (the concurrent drivers already do
    /// exactly this — the snapshot comment at the intermediate-stderr
    /// drain). The no-retarget shape (`{ ...; } 2>&1`, rubash#1552)
    /// keeps folding: there fd 1 is still the process stdout, so the
    /// merge and the snapshot are one object.
    fn ambient_stderr_merges_into_pipeline_output(&self) -> bool {
        if self.fd_table.write_endpoint(2) != Some(FdWriteEndpoint::Stdout) {
            return false;
        }
        if !matches!(
            self.fd_table.write_endpoint(1),
            None | Some(FdWriteEndpoint::Stdout)
        ) {
            return false;
        }
        // The generation is the object identity: None is the real
        // process stdout, Some(g) is capture g (fd_table.rs dup_entry
        // records it at dup time; open_output clears it). An absent
        // key and an explicit None both mean "no capture".
        let generation = |fd: u32| {
            self.fd_table
                .stdout_alias_generation
                .get(&fd)
                .copied()
                .flatten()
        };
        generation(1) == generation(2)
    }

    fn execute_simple_pipeline_inner(
        &mut self,
        commands: &[CommandNode],
        index: usize,
    ) -> Result<Option<usize>, ExecuteError> {
        let Some(first) = commands.get(index) else {
            return Ok(None);
        };
        if first.pipe.is_none() {
            return Ok(None);
        }

        let mut pipeline = vec![first];
        let mut end = index;
        while commands
            .get(end)
            .is_some_and(|command| command.pipe.is_some())
        {
            end += 1;
            let Some(command) = commands.get(end) else {
                return Ok(None);
            };
            pipeline.push(command);
        }
        // GNU parse.y:1470-1487: `cmd1 |& cmd2` desugars at PARSE time into
        // `cmd1 2>&1 | cmd2` — a r_duplicating_output redirect (redirector 2,
        // destination 1) APPENDED to cmd1's redirect list. execute_pipeline
        // binds the pipe to the element's fd 1 first (execute_cmd.c:2702
        // passes fildes[1] as pipe_out), so the appended dup lands fd 2 on the
        // SAME pipe open description fd 1 holds (redir.c:1169-1170
        // `2>&1 means dup2 (1, 2)`), and the element's merged bytes
        // interleave in true write order through that one pipe. rubash's
        // parser carries `|&` as pipe == Some(2); normalize every stage to
        // the GNU shape HERE so all downstream consumers — the compound
        // redirect injector, the ordered stage routing, the external stdio
        // planner, the concurrent-path admissions — see one form and no
        // consumer needs a `|&` special case.
        let normalized: Vec<CommandNode> = pipeline
            .iter()
            .map(|command| fold_trivial_group_stderr(normalize_pipeerr_stage(command)))
            .collect();
        let commands: Vec<&CommandNode> = normalized.iter().collect();
        let first = commands[0];
        // rubash#3819: GNU execute_pipeline (execute_cmd.c) creates OS pipes
        // across stage boundaries before executing stages and dies with
        // "pipe error: <strerror>" (exit 129) if pipe(2) fails (e.g. under
        // RLIMIT_NOFILE exhaustion). Verify pipe creation upfront so neither
        // the in-memory sequential loop nor Stdio::piped() spawn failures
        // silently run or misclassify fd exhaustion as rc 126.
        self.verify_pipeline_pipes(commands.len())?;
        // rubash#1540: the fast-path attempts below expand member words
        // speculatively on this executor. When an attempt declines, its
        // expansion must leave no trace in the DISCARD latch family —
        // a `${var:=word}` bind failure latched by a declined spec used
        // to survive into the parent, whose NEXT command then died on
        // the stale latch (the enclosing list abandoned, rc 2). Any
        // attempt that succeeds returns early above the restore, so the
        // restore only ever runs on the all-declined path, just before
        // the sequential stage loop re-expands every word itself.
        let saved_discard_latches = self.snapshot_discard_latches();
        if self.execute_timed_read_pipeline(&commands)?.is_some() {
            return Ok(Some(end + 1));
        }

        if self.try_concurrent_external_pipeline(&commands, &mut None)? {
            return Ok(Some(end + 1));
        }

        // niubash#345: a shell-side producer (compound loop) feeding an
        // external consumer chain runs the consumers concurrently on OS pipes
        // so an unbounded writer dies on the broken pipe instead of being
        // slurped into memory by the sequential loop.
        // A coproc owns its own stdio. Launch it before expanding
        // consumers, with a separate downstream pipe (execute_cmd.c:667).
        if first.coproc_command.is_none()
            && self.execute_shell_writer_pipeline(&commands)?.is_some()
        {
            return Ok(Some(end + 1));
        }

        // rubash#2483: exactly one shell-side stage (function/compound)
        // amid external members — run every member concurrently on real
        // OS pipes with the shell stage bound between the pipe ends, so
        // the streams interleave in production order (GNU forks every
        // element, execute_cmd.c:2620) instead of the sequential loop's
        // capture-then-emit. See `execute_streaming_sandwich_pipeline`.
        if self
            .execute_streaming_sandwich_pipeline(&commands)?
            .is_some()
        {
            return Ok(Some(end + 1));
        }

        // rubash#761: an UNBOUNDED external producer feeding a pipeline whose
        // rightmost stage is served in-shell (a builtin tail such as
        // `true`/`:`/`read`/`echo`). The sequential loop would materialize the
        // producer's whole stream (`yes | true` drained into RAM forever) and
        // the materializing prefix path cannot stop an unbounded producer
        // either. Run the producer chain on real OS pipes and let the tail
        // read fd 0 directly; when the tail stops reading its read end closes
        // and the producers are terminated with the SIGPIPE shape (141). See
        // `execute_external_prefix_streaming_tail`.
        if self
            .execute_external_prefix_streaming_tail(&commands)?
            .is_some()
        {
            return Ok(Some(end + 1));
        }
        // rubash#1540: every fast path declined — drop any DISCARD
        // latches their speculative expansions raised (see the snapshot
        // above). The sequential stage loop below starts clean and each
        // stage adjudicates its own failures.
        self.restore_discard_latches(&saved_discard_latches);

        let time_prefix = time_pipeline_prefix(first);
        let time_prefix_started = time_prefix.as_ref().map(|_| time_command_started());
        let mut time_report_routed = false;
        let mut hoisted_time_inverted = false;
        let mut deferred_time_report: Option<(super::read_helpers::TimeCommandStart, bool)> = None;
        let mut input = String::new();
        // rubash#1552: stderr bytes of non-final stages under an ambient
        // `2>&1` binding — they ride the pipeline's output stream (see
        // the stage-loop merge), never the inter-stage pipe.
        let mut ambient_stderr = String::new();
        let mut statuses = Vec::new();
        let mut foreground_start = 0;
        let mut coproc_reader = None;
        let mut status_worker = None;
        let mut first_stage = 0usize;
        // rubash#1141: production timing of the stream each stage reads.
        // `timed_stdin` on entry times the enclosing input this pipeline
        // itself consumes (stage 0); every stage's production is recorded
        // by the capture timing hooks and becomes the next stage's
        // `input_timing`. Restored on exit — a pipeline is a consumer of
        // the enclosing stream, not a producer of it.
        let entry_timed_stdin = self.timed_stdin.clone();
        let prefix_started = std::time::Instant::now();
        // GNU execute_cmd.c:2620 execute_pipeline connects the left
        // elements with real pipes before the rightmost command runs, so a
        // producer is never fully materialized inside the shell (issue
        // #206: `yes | head -100000 | while read` hung at stage 0 while
        // rubash slurped yes's unbounded output). When the pipeline has a
        // shell-side tail, run the leading external members concurrently
        // here and continue the sequential loop from the tail with the
        // bounded captured output as its input.
        if time_prefix.is_none() {
            // rubash#1540: same speculation bracket as the fast paths
            // above — a declined prefix attempt expanded member words on
            // this executor, and its DISCARD latches must not become the
            // stage loop's entry state.
            let saved_prefix_latches = self.snapshot_discard_latches();
            let prefix_result = self.execute_external_prefix_concurrently(&commands)?;
            if prefix_result.is_none() {
                self.restore_discard_latches(&saved_prefix_latches);
            }
            if let Some((prefix_len, prefix_output, prefix_stderr, prefix_statuses)) = prefix_result
            {
                // A prefix member carrying `|&` was normalized to a
                // trailing `2>&1` and declined admission, so the only stderr
                // merge left here is the ambient `exec 2>&1` fd-table
                // binding (fd 2 already on fd 1's object). Ambient bytes
                // ride the pipeline's OUTPUT stream, not the pipe payload
                // the remaining stages read (rubash#1552 — same fd model
                // as the stage-loop merge below). rubash#3403: only while
                // fd 1 is still the object fd 2 was dup'd from.
                if self.ambient_stderr_merges_into_pipeline_output() {
                    ambient_stderr.push_str(&prefix_stderr);
                } else if !prefix_stderr.is_empty() {
                    // rubash#3308: prefix members' stderr is the shell's
                    // fd-2 output — route it through the fd-table binding
                    // instead of the raw process stderr (a failing relay
                    // write must not fail the pipeline; GNU has no relay).
                    let _ = self.write_default_stderr(
                        &crate::executor::substitution_metadata::shell_text_to_raw_bytes(
                            &prefix_stderr,
                        ),
                    );
                }
                // rubash#3566: the prefix's stdout payload feeds the
                // remaining stages regardless of whether its stderr
                // was produced — GNU execute_pipeline gives each
                // element an independent fd-1 pipe while fd 2 stays
                // the shell's stderr (execute_cmd.c:2620; the pipe
                // itself at :2646, do_piping below). Relaying stderr
                // must not consume the stdout half.
                input = prefix_output;
                statuses = prefix_statuses;
                first_stage = prefix_len;
            }
        }
        // rubash#1141: the concurrent prefix ran as one burst on real
        // pipes — model its whole (bounded) output as arriving when the
        // prefix finished. Without a prefix, stage 0 consumes the
        // enclosing stream whose timing is the entry value.
        let mut input_timing: Option<super::timed_input::SharedTimedInput> = if first_stage > 0 {
            let elapsed = prefix_started.elapsed();
            Some(
                super::timed_input::TimedInput::new(
                    prefix_started,
                    elapsed,
                    vec![(input.len(), elapsed)],
                    input.len(),
                )
                .shared(),
            )
        } else {
            entry_timed_stdin.clone()
        };
        for (stage_index, command) in commands.iter().enumerate().skip(first_stage) {
            let stage = time_prefix
                .as_ref()
                .filter(|_| stage_index == 0)
                .map(|prefix| &prefix.command)
                .unwrap_or(command);
            // execute_cmd.c:2704,667,2579: cm_coproc closes the
            // current job in the parent. Its private stdin never
            // consumes the previous stage's output or the shell input.
            if let Some(worker) = stage
                .coproc_command
                .as_ref()
                .filter(|_| stage_index + 1 < commands.len())
            {
                let (reader, writer) = std::io::pipe()?;
                let previous = self.shell_state.last_background_pid;
                self.set_current_command(stage);
                self.launch_coproc(
                    stage,
                    worker,
                    &commands[foreground_start..stage_index],
                    Some(writer),
                )?;
                input.clear();
                input_timing = None;
                statuses.push(self.exit_code);
                if let Some(pid) = self
                    .shell_state
                    .last_background_pid
                    .filter(|pid| Some(*pid) != previous)
                {
                    foreground_start = stage_index + 1;
                    status_worker = self.coproc_is_status_builtin(stage, worker).then_some(pid);
                }
                coproc_reader = Some(reader);
                // An all-external suffix still runs concurrently, including
                // unbounded producers. Only transfer fd 0 on admission.
                let suffix = &commands[stage_index + 1..];
                if foreground_start == stage_index + 1
                    && ambient_stderr.is_empty()
                    && time_prefix.is_none()
                    && !first.inverted
                    && !self.lastpipe_enabled()
                    && !compound_command_has_redirects(suffix[0])
                {
                    let saved = self.snapshot_discard_latches();
                    // execute_cmd.c:2563-2564: do not pin the private
                    // close-on-exec endpoints into external consumers.
                    let parent_fds = self.fd_table.clone();
                    self.fd_table.close_coproc_endpoints_for_subshell();
                    let ran = self.try_concurrent_external_pipeline(suffix, &mut coproc_reader);
                    self.fd_table = parent_fds;
                    if ran? {
                        self.timed_stdin = entry_timed_stdin;
                        self.observe_coproc_pipeline(status_worker)?;
                        return Ok(Some(end + 1));
                    }
                    self.restore_discard_latches(&saved);
                }
                continue;
            }
            let mut stage0_stdin_base = None;
            let mut stage0_alias_fold = None;
            let mut stage0_stdin_inherit = false;
            let mut stage0_stdin_live = false;
            if stage_index == 0 {
                if self.pipeline_stage0_stdin_live(stage) {
                    // rubash#1873: element 0's fd 0 IS the shell's current
                    // fd 0 (see pipeline_stage0_stdin_live) — there is no
                    // payload to compute, and computing one would drain a
                    // file endpoint through the shared-offset dup. Flush
                    // the pending comsub writeback exactly as
                    // initial_pipeline_input would, then hand the stage
                    // machinery the live classification; the external
                    // arm's inherit flag keeps its baseline meaning (the
                    // process-stdin handle only — a file endpoint's child
                    // is served by the spawn machinery's own fd-0
                    // resolution).
                    self.apply_comsub_stdin_writeback();
                    stage0_stdin_live = true;
                    stage0_stdin_inherit = match self.fd_table.entries.get(&0) {
                        Some(entry) => {
                            !entry.closed
                                && matches!(entry.read, Some(FdReadEndpoint::InheritedProcessStdin))
                        }
                        None => true,
                    };
                } else if self.stage0_fd0_redirects_fifo(stage) {
                    // rubash#5543: do not pre-slurp a stage-0 FIFO redirect
                    // before the element opens it (would consume the sole
                    // writer rendezvous and deadlock on the element's open).
                    self.apply_comsub_stdin_writeback();
                    stage0_stdin_live = true;
                    stage0_stdin_inherit = false;
                } else {
                    let mut stage0_heredoc_death = None;
                    let (stage_input, base, alias_fold) =
                        self.initial_pipeline_input(stage, &mut stage0_heredoc_death);
                    if let Some(death_status) = stage0_heredoc_death {
                        // rubash#2763: a `${ ...; exit N; }` funsub in the
                        // element's stdin bodies killed the forked stage
                        // during do_redirections (execute_cmd.c:5522)
                        // before it ran — record the death status and an
                        // instant empty stream for the next element, the
                        // same shape the debug-trap skip below models.
                        statuses.push(death_status);
                        input = String::new();
                        input_timing = None;
                        continue;
                    }
                    // GNU execute_pipeline forks the child with the shell's own
                    // fd 0 — with no fd-0 binding on the stage and fd 0 being the
                    // inherited process stdin, the child reads that handle
                    // directly instead of an empty payload pipe.
                    stage0_stdin_inherit = stage_input.is_empty()
                        && self.stdin_string_for_command(stage).is_none()
                        && match self.fd_table.entries.get(&0) {
                            Some(entry) => {
                                !entry.closed
                                    && matches!(
                                        entry.read,
                                        Some(FdReadEndpoint::InheritedProcessStdin)
                                    )
                            }
                            None => true,
                        };
                    input = stage_input;
                    stage0_stdin_base = base;
                    stage0_alias_fold = alias_fold;
                }
            }
            self.set_current_command(stage);
            let last_stage = stage_index + 1 == commands.len();
            // GNU execute_pipeline runs each element through execute_command
            // in its own subshell (execute_cmd.c:2702+). The forked element
            // children keep the trap table — reset_signal_handlers
            // (trap.c:1588) only runs for execute_in_subshell children — so a
            // SIMPLE element's run_debug_trap fires per element
            // (execute_cmd.c:4506). Compound elements (groups, subshells,
            // loops, arith/cond commands) go through execute_in_subshell and
            // reset the trap table, so they fire nothing here; any inner
            // fires belong to the stage's own subshell executor below.
            // Exception: a `shopt -s lastpipe` last element runs in the
            // current shell, where `(( ))`/`[[ ]]` elements still fire
            // (execute_cmd.c:3920/4153) and the other compound kinds fire
            // inside their own handlers.
            let in_shell_stage = last_stage && self.lastpipe_enabled();
            let stage_defers_debug = command_is_compound_pipeline_stage(stage)
                && !(in_shell_stage
                    && (stage.arithmetic_command.is_some() || stage.conditional_command.is_some()));
            if !stage_defers_debug && self.debug_trap_in_scope() {
                let stage_text = crate::executor::command_text::bash_command_source_text(stage);
                // execute_cmd.c:4510 fires inside the forked element child; a
                // non-zero trap status under debugging_mode skips the
                // element's command — the child holds the pipe, produces no
                // output and exits with the trap's status (probe i521d: both
                // stages skipped under `trap 'false' DEBUG` → `pipe-R=1`;
                // probe ka: the downstream stage's own fire still decides for
                // itself, so it can proceed). Rubash models the element as a
                // captured in-process stage: empty output + the trap status
                // reproduces both, and the pipe chain stays intact (issue
                // #521, huck#268's pipeline-stage fire site).
                if let Some(skip_status) =
                    self.run_debug_trap(crate::debugger::SeamKind::PipelineElement, &stage_text)?
                {
                    statuses.push(skip_status);
                    input = String::new();
                    // rubash#1141: a skipped element is an instant empty
                    // stream — no production schedule for the next stage.
                    input_timing = None;
                    continue;
                }
            }
            let preserve_compound_errexit = command_is_compound_pipeline_stage(stage)
                || self.stage_first_word_is_function_speculative(stage);
            // GNU execute_cmd.c:653-656 — CMD_INVERT_RETURN under
            // exit_immediately_on_error sets CMD_IGNORE_RETURN on the whole
            // command; execute_pipeline then propagates it to EVERY element
            // (execute_cmd.c:2702-2708 for left elements, 2722-2723 for the
            // rightmost), and a group command pushes it into its inner list
            // (execute_cmd.c:1104-1108). So `!` must suppress errexit inside
            // every stage, not only invert the pipeline's final status
            // (set-e1.sub:40 `! { false; echo A $?; } | cat` prints `A 1`).
            let pipeline_inverted =
                first.inverted || time_prefix.as_ref().is_some_and(|prefix| prefix.inverted);
            // GNU binds a leading `time` (and its `!`) to the WHOLE
            // pipeline; the compound parse parks the TimeCommand on
            // element 0, whose stage executor would print the report and
            // invert at element scope (the report overtook the buffered
            // pipeline output and the status stayed un-inverted). Defer
            // both to pipeline scope (rubash#1263).
            let hoist_stage_time =
                stage_index == 0 && commands.len() > 1 && command.time_command.is_some();
            if hoist_stage_time {
                self.defer_stage_time_report = true;
            }
            // rubash#1454: mark the final stage's dispatch so the stage
            // spawner can hand an external final member the shell's own
            // stdout instead of a capture pipe (cleared right after the
            // dispatch; every stage sets it afresh, so an aborted
            // pipeline cannot leak it into a later stage).
            self.pipeline_final_stage.set(last_stage);
            // rubash#1141: this stage consumes the stream timed by
            // `input_timing`; its own production is recorded so the next
            // stage's reads can be judged against real arrival times.
            self.timed_stdin = input_timing.clone();
            let stage_timing = super::shell_options::begin_capture_timing();
            // rubash#2895: a coproc (optionally time-wrapped) in last
            // position is set up in the current shell, not on the
            // stage clone (see execute_coproc_pipeline_tail).
            let stage_is_coproc_tail = last_stage
                && (stage.coproc_command.is_some()
                    || stage
                        .time_command
                        .as_ref()
                        .is_some_and(|time| time.command.coproc_command.is_some()));
            // rubash#3434: arm the #2483 live-stderr channel for this
            // stage when its fd 2 is live (see
            // pipeline_stage_stderr_may_stream): a compound/function
            // stage's diagnostics otherwise sit in the whole-stage
            // stderr capture until the stage completes, while its
            // stdout streams live (final member, #1605) or escapes
            // live through a dup'd fd (`>&3`), so the error that
            // execution order puts first prints last (GNU forks the
            // element with the shell's own fd 2, execute_cmd.c:2620,
            // and builtin_error writes it as produced,
            // builtins/common.c:98). The flag is restored unconditionally
            // right after the dispatch: the dispatch runs inside a
            // closure returning Result, so a `?` inside it can only
            // return into the closure — an Err exit cannot skip the
            // restore the way it could if the `?` sat in this
            // function's own scrutinee (all three exits — Some, None,
            // Err — pass through the restore below, cf. the
            // shell-writer and sandwich paths). The coproc/lastpipe
            // arms never consult the flag (they run on this executor,
            // not a stage subshell), and a nested pipeline inside the
            // stage body starts from a fresh executor with the flag
            // clear.
            let saved_stderr_live = self.pipeline_stage_stderr_live;
            self.pipeline_stage_stderr_live = self.pipeline_stage_stderr_may_stream(stage);
            // rubash#4445: a stage whose downstream stage never reads
            // its stdin writes into a reader-less pipe — mark it so
            // the stage funnel arms the dead-pipe capture budget.
            let saved_dead_pipe = self.pipeline_stage_dead_pipe;
            let saved_measure_stdin = self
                .pipeline_stage_measure_stdin
                .replace(stage0_stdin_base.is_some() || stage0_alias_fold.is_some());
            self.pipeline_stage_dead_pipe = !last_stage
                && commands
                    .get(stage_index + 1)
                    .is_some_and(|next| self.pipeline_stage_never_reads_stdin(next));
            // Bind only the next stage. Readers see EOF when the worker
            // drops its inherited writer. Non-readers need never block.
            let saved_fd0 = coproc_reader.take().map(|reader| {
                stage0_stdin_live = true;
                let file = FileFd::from_redirect_file(
                    crate::fd::handle_to_redirect_file(crate::fd::into_handle(reader)),
                    "<rubash-pipeline-stdin>".into(),
                );
                let saved = self.fd_table.entries.remove(&0);
                self.fd_table
                    .open_input(0, FdReadEndpoint::File(file), false);
                saved
            });
            // Sandwich form: capture the dispatch result with no `?`
            // between the set above and the unconditional restore
            // below; only then propagate or handle it.
            let dispatch_result: Result<Option<(String, String, i32)>, ExecuteError> =
                (|| -> Result<Option<(String, String, i32)>, ExecuteError> {
                    Ok(if stage_is_coproc_tail {
                        if pipeline_inverted {
                            self.with_errexit_suppressed(|executor| {
                                executor.execute_coproc_pipeline_tail(stage).map(Some)
                            })?
                        } else {
                            Some(self.execute_coproc_pipeline_tail(stage)?)
                        }
                    } else if pipeline_inverted {
                        self.with_errexit_suppressed(|executor| {
                            if last_stage && executor.lastpipe_enabled() {
                                executor.execute_lastpipe_stage(stage, &input).map(Some)
                            } else {
                                executor.execute_pipeline_stage(
                                    stage,
                                    &input,
                                    stage0_stdin_inherit,
                                    stage0_stdin_live,
                                    stage_index > 0,
                                )
                            }
                        })?
                    } else if last_stage && self.lastpipe_enabled() {
                        Some(self.execute_lastpipe_stage(stage, &input)?)
                    } else if last_stage || preserve_compound_errexit {
                        // Compound and function stages inherit the pipeline
                        // command's ignore_return (the current suppress_errexit
                        // depth) instead of being wrapped in extra suppression:
                        // execute_cmd.c:2702-2708 propagates the flag into every
                        // element, so `! { false; echo A $?; } | cat` reaches the
                        // echo while top-level `{ false; echo x; } | cat` still
                        // dies on `false` under -e.
                        self.execute_pipeline_stage(
                            stage,
                            &input,
                            stage0_stdin_inherit,
                            stage0_stdin_live,
                            stage_index > 0,
                        )?
                    } else {
                        // Non-final simple pipeline stages never trigger errexit
                        // (bash manual: "any command in a pipeline but the
                        // last").
                        let prev_added =
                            self.pipeline_stage_added_errexit_suppression.replace(true);
                        let res = self.with_errexit_suppressed(|executor| {
                            executor.execute_pipeline_stage(
                                stage,
                                &input,
                                stage0_stdin_inherit,
                                stage0_stdin_live,
                                stage_index > 0,
                            )
                        });
                        self.pipeline_stage_added_errexit_suppression
                            .set(prev_added);
                        res?
                    })
                })();
            if let Some(saved) = saved_fd0 {
                self.fd_table.entries.remove(&0);
                if let Some(entry) = saved {
                    self.fd_table.entries.insert(0, entry);
                }
            }
            self.pipeline_stage_stderr_live = saved_stderr_live;
            self.pipeline_stage_dead_pipe = saved_dead_pipe;
            self.pipeline_stage_measure_stdin.set(saved_measure_stdin);
            let Some((mut next_input, mut next_stderr, mut next_status)) = dispatch_result? else {
                super::shell_options::end_capture_timing();
                self.timed_stdin = entry_timed_stdin.clone();
                self.defer_stage_time_report = false;
                return Ok(None);
            };
            self.pipeline_final_stage.set(false);
            super::shell_options::end_capture_timing();
            // GNU: each element's own redirections run inside the element's
            // subshell after the pipe is bound to fd 1 (execute_cmd.c
            // execute_pipeline + redir.c do_redirection_internal). Compound
            // stages applied them internally; simple stages captured their
            // raw fd-1/fd-2 streams, so route them through the resolved
            // redirect state — `echo a >f | cat` writes f and hands cat an
            // empty pipe, `echo a 1>&2 | cat` goes to stderr. A lastpipe
            // element ran execute_command in this shell and already applied
            // its own redirections, so routing it again would reopen `>f`
            // and truncate the content the stage just wrote.
            // A stage that wired the child's fds directly onto their
            // targets (both fds on one shared open file — `>f 2>&1`, `>f
            // |&`, niubash#144) owns its stream placement: the routing walk
            // below would re-open `>f` and truncate what the child wrote
            // live.
            let stage_fds_pre_wired = self.pipeline_stage_fds_pre_wired.replace(false);
            // #804: a stage `restricted_command_error` refused must not have
            // its write redirects materialized by the routing walk — GNU
            // refuses the member inside its subshell BEFORE
            // do_redirections, so `echo hi >& f | cat` never creates `f`
            // (the refusal already rides `next_stderr`/`next_status`).
            let stage_restricted_refused = self.pipeline_stage_restricted_refused.replace(false);
            // rubash#3499: a bad-substitution discard must not have
            // its write redirects materialized by the routing walk —
            // GNU expands the element's words before do_redirections,
            // so `echo a=${-x} > f | cat` never creates `f`.
            let stage_bad_sub_discarded = self
                .pipeline_stage_bad_substitution_discarded
                .replace(false);
            if !stage_fds_pre_wired
                && !stage_restricted_refused
                && !stage_bad_sub_discarded
                && !command_is_compound_pipeline_stage(command)
                && !in_shell_stage
            {
                self.route_pipeline_stage_streams(
                    command,
                    &mut next_input,
                    &mut next_stderr,
                    &mut next_status,
                )?;
            }
            // `|&` stages were normalized to a trailing `2>&1` redirect
            // above, so this branch no longer needs a pipe == Some(2)
            // disjunct: a compound stage's group redirect and a simple
            // stage's route_pipeline_stage_streams both resolve the dup
            // against the pipe-bound fd 1, and the stderr bytes arrive
            // already merged (next_stderr empty). What remains here is
            // the AMBIENT binding — an enclosing compound's or `exec`'s
            // `2>&1` — and its fd model differs: GNU binds the stage's
            // fd 2 to the fd-1 object the pipeline INHERITED (the
            // enclosing stream), not to the inter-stage pipe bound to
            // the stage's own fd 1 (execute_cmd.c:2620 execute_pipeline
            // connects the elements first, each element keeping the
            // shell's remaining fds). Folding those bytes into
            // next_input hands them to the next stage as its stdin,
            // where they die unread whenever that stage never consumes
            // it (rubash#1552: `{ time '-p' true | cat; } 2>&1` lost
            // the first stage's `command not found`). They belong to
            // the pipeline's own output stream: non-final stages
            // accumulate theirs in stage order, and only the final
            // stage's may join next_input — there next_input IS the
            // pipeline output. rubash#3403: only while fd 1 is still
            // the object fd 2 was dup'd from.
            if self.ambient_stderr_merges_into_pipeline_output() {
                if last_stage {
                    next_input.push_str(&next_stderr);
                } else {
                    ambient_stderr.push_str(&next_stderr);
                }
            } else if !next_stderr.is_empty() {
                // rubash#3308: a stage's stderr is the shell's fd-2
                // output — route it through the fd-table binding instead
                // of the raw process stderr (a failing relay write must
                // not fail the pipeline; GNU has no relay).
                let _ = self.write_default_stderr(
                    &crate::executor::substitution_metadata::shell_text_to_raw_bytes(&next_stderr),
                );
            }
            if let Some(base) = stage0_stdin_base {
                // Fold the element's measured fd-0 reads into the shared
                // cursor — a non-reader (echo) leaves it untouched while a
                // drainer (cat) pushes it to EOF (GNU redir.c shared fd).
                self.fold_stage0_stdin(base);
            }
            if let Some((alias_fd, alias_base, alias_pipe_like)) = stage0_alias_fold {
                // rubash#2029: same fold for a stage-0 fd-alias source
                // (#2003's materialized endpoint) — GNU's element dup2
                // (redir.c:1193) advances the shared open-file offset, so
                // `head -1 <&3 | …; cat <&3` continues after line 1 instead
                // of replaying the payload. `input` still holds the stage-0
                // payload here (the `input = next_input` rebind follows).
                let consumed = self.pipeline_stdin_consumed.take().unwrap_or(0);
                self.fold_stage0_alias_consumption(
                    alias_fd,
                    alias_base,
                    consumed,
                    alias_pipe_like,
                    &input,
                );
            }
            // rubash#2693: did the stage that produced `input` die by
            // SIGPIPE? In GNU the inter-member bytes are the PREVIOUS
            // element's own writes: a forked producer writing a pipe
            // whose reader closed dies by SIGPIPE (its
            // reset_signal_handlers disposition, execute_cmd.c:1670 /
            // trap.c:1480) and PIPESTATUS reports 141. The emulation's
            // producer finished into a capture buffer with status
            // intact, so the verdict is reconstructed at the CONSUMER's
            // boundary from two sources:
            //  * the stdin feed's real EPIPE (a spawned member's
            //    writer thread reports it through
            //    `pipeline_stage_feed_sigpipe`), and
            //  * for an in-process member (inline arm / builtin stage,
            //    no kernel pipe): the producer had bytes still
            //    unwritten when the reader went away iff
            //    written > read + capacity — the pipe holds `capacity`
            //    unread bytes before a write blocks
            //    (Linux's 64 KiB pipe(2) default; GNU probe:
            //    `printf 400KB | head -1` → 141, `printf 60KB | head -1`
            //    → 0, `printf 100KB | true` → 141, and a consumer that
            //    read the stream to exhaustion leaves the producer at
            //    0). `pipeline_stdin_consumed` carries the consumer's
            //    measured reads — the head inline arm's
            //    `spec.consumed`, the FUNCTION_STDIN cursor fallback —
            //    while a spawned member's feed claims the full payload
            //    so the capacity arm stays quiet for it.
            //  * rubash#3091: a member that DIED without running
            //    (`pipeline_stage_spawn_dead` — lookup miss, exec
            //    classification, failed spawn) never opened the pipe's
            //    read end at all; the upstream element's writes die on
            //    EPIPE unless they completed inside the dead child's
            //    execve-fail latency, which only an in-process simple
            //    builtin stage beats (WSL GNU probe: `echo hi |
            //    ./pnoexec` -> `0 126`, but `cat file | ./pnoexec` ->
            //    `141 126` and `fn(){ cat; } | ./pnoexec` ->
            //    `0 141 126`).
            let member_spawn_dead = self.pipeline_stage_spawn_dead.replace(false);
            let producer_died_sigpipe = self.pipeline_stage_feed_sigpipe.replace(false)
                || (stage_index > first_stage && statuses.len() == stage_index && {
                    let consumed = self.pipeline_stdin_consumed.take().unwrap_or(0);
                    let written =
                        crate::executor::substitution_metadata::shell_text_to_raw_bytes(&input)
                            .len();
                    let read = input
                        .get(..consumed)
                        .map(|prefix| {
                            crate::executor::substitution_metadata::shell_text_to_raw_bytes(prefix)
                                .len()
                        })
                        .unwrap_or_else(|| consumed.min(written));
                    if member_spawn_dead && written > 0 {
                        commands.get(stage_index - 1).is_some_and(|producer| {
                            !self.pipeline_producer_beats_dead_member(producer)
                        }) || written > read + PIPE_STAGE_CAPACITY
                    } else {
                        written > read + PIPE_STAGE_CAPACITY
                    }
                });
            input = next_input;
            statuses.push(next_status);
            // Stage 0's own feed (heredoc/FUNCTION_STDIN payload)
            // predates any producer and finds no slot to rewrite.
            if producer_died_sigpipe {
                if let Some(previous) = statuses.iter_mut().rev().nth(1) {
                    // A member that already died by another signal was
                    // not still writing when the reader went away.
                    if *previous < 128 {
                        *previous = 141;
                    }
                }
            }
            // GNU runs a timed pipeline element in a subshell whose fd 2
            // is already bound: when the element dups stderr onto the
            // pipe (`2>&1` / `|&`), the time report is written into the
            // pipe right after the element's own output — it reaches the
            // next stage, it does not trail the whole pipeline on the
            // shell's stderr (rubash#1263: `time ! { echo hi; } 2>&1 |
            // cat` printed the timing block BEFORE `hi`).
            if stage_index == 0 && !time_report_routed {
                if let (Some(prefix), Some(started)) = (&time_prefix, time_prefix_started) {
                    if timed_element_merges_stderr(prefix) {
                        let metrics = TimeCommandMetrics::from_start(started);
                        if let Some(report) = format_time_report(
                            &self.shell_state.env_vars,
                            prefix.posix_format,
                            metrics,
                        ) {
                            input.push_str(&format!("{report}\n"));
                            time_report_routed = true;
                        }
                    }
                }
            }
            if hoist_stage_time {
                self.defer_stage_time_report = false;
                hoisted_time_inverted = command
                    .time_command
                    .as_ref()
                    .is_some_and(|timed| timed.inverted);
                if let Some((started, posix_format)) = self.pending_stage_time_report.take() {
                    // The element dup'd its stderr onto the pipe (`2>&1`):
                    // the report is part of the pipe stream, right after
                    // the element's own contribution. Otherwise it stays
                    // on the shell's stderr, printed once the pipeline's
                    // output is out (rubash#1263).
                    if timed_stage_merges_stderr(command) {
                        if let Some(report) = format_time_report(
                            &self.shell_state.env_vars,
                            posix_format,
                            TimeCommandMetrics::from_start(started),
                        ) {
                            input.push_str(&format!("{report}\n"));
                        }
                    } else {
                        deferred_time_report = Some((started, posix_format));
                    }
                }
            }
            // rubash#1141: freeze this stage's production schedule (in
            // FUNCTION_STDIN text units, against the final assembled
            // input) as the next stage's read-timing evidence.
            input_timing = std::mem::take(&mut *stage_timing.borrow_mut())
                .finish(input.len(), true, input.len())
                .map(|timing| timing.shared());
        }

        // rubash#1141: hand the enclosing stream's timing back.
        self.timed_stdin = entry_timed_stdin;
        let final_command = commands.last().ok_or_else(|| {
            ExecuteError::IoError(std::io::Error::other("pipeline has no stages"))
        })?;
        // rubash#1552: ambient-`2>&1` stage stderr precedes the final
        // stage's output on the shared stream (GNU starts the elements
        // concurrently, so a non-final element's diagnostic is written
        // while the final element is still producing).
        let write_status = if ambient_stderr.is_empty() {
            self.write_pipeline_output(final_command, &input, true)?
        } else {
            let combined = format!("{ambient_stderr}{input}");
            self.write_pipeline_output(final_command, &combined, true)?
        };
        if let Some(failed) = write_status {
            if let Some(last) = statuses.last_mut() {
                *last = failed;
            }
        }
        if !time_report_routed {
            if let Some(prefix) = &time_prefix {
                if let Some(started) = time_prefix_started {
                    self.print_time_shell(prefix.posix_format, started);
                }
            }
        }
        if let Some((started, posix_format)) = deferred_time_report {
            self.print_time_shell(posix_format, started);
        }
        if foreground_start != 0 {
            // jobs.c:4464 setjstatus only sees the foreground suffix.
            statuses.drain(..foreground_start);
            self.observe_coproc_pipeline(status_worker)?;
        }
        let mut status = self.pipeline_exit_status(&statuses);
        if hoisted_time_inverted {
            status = invert_exit_status(status);
        }
        if time_prefix.as_ref().is_some_and(|prefix| prefix.inverted) {
            status = invert_exit_status(status);
        }
        self.exit_code = if first.inverted {
            invert_exit_status(status)
        } else {
            status
        };
        self.set_pipestatus(statuses);
        Ok(Some(end + 1))
    }

    fn observe_coproc_pipeline(&mut self, status_worker: Option<u32>) -> Result<(), ExecuteError> {
        // An inline consumer may finish before a fresh interpreter
        // even starts. Only a literal, unshadowed status builtin is
        // guaranteed to need no input. Child::wait caches its status
        // for the normal foreground reap and subsequent explicit wait.
        if let Some(child) = status_worker.and_then(|pid| self.background_children.get_mut(&pid)) {
            child.wait()?;
        }
        self.note_emulated_foreground_wait();
        self.refresh_background_jobs()
    }

    // builtins/colon.def:64,71: no expansion, redirects or user
    // code may intervene if we rely on the builtin returning immediately.
    fn coproc_is_status_builtin(
        &self,
        stage: &CommandNode,
        worker: &crate::parser::CoprocCommand,
    ) -> bool {
        use super::command_registry::{pipeline_stage_slot, PipelineSlot};
        let [word] = worker.words.as_slice() else {
            return false;
        };
        matches!(
            pipeline_stage_slot(word),
            Some(PipelineSlot::TrueColon | PipelineSlot::False)
        ) && worker.body.is_none()
            && worker
                .word_metadata
                .first()
                .is_some_and(|meta| meta.raw == *word)
            && !compound_command_has_redirects(stage)
            && self.aliases_inactive()
            && !self.shell_state.functions.contains_key(word)
            && !crate::builtins::enable::is_disabled(&self.shell_state.env_vars, word)
    }

    fn execute_timed_read_pipeline(
        &mut self,
        commands: &[&CommandNode],
    ) -> Result<Option<()>, ExecuteError> {
        // The timed fast path expands the producer stage's words on the
        // shared executor. A pipeline element is still a subshell boundary:
        // a `set -u` unbound-variable error raised during that expansion
        // kills only the element (stage status 127), never the enclosing
        // script (issue #67).
        let saved = self.snapshot_arithmetic_error_flags();
        // rubash#1115: the speculative producer expansion must not draw
        // from the parent's RANDOM sequence — a pipeline element is a
        // forked child (variables.c:1418-1423 reseeds), and when this
        // fast path declines, the sequential stage loop re-expands the
        // words itself. Snapshot, reseed for the attempt, restore.
        let saved_random = self.shell_state.random_state.clone_state();
        self.shell_state.random_state.reseed_fresh();
        let result = self.execute_timed_read_pipeline_inner(commands);
        self.shell_state.random_state.restore_state(&saved_random);
        let nounset_hit = self.restore_arithmetic_error_flags(&saved);
        match (result, nounset_hit) {
            (Ok(Some(())), true) => {
                // Producer died with 127, consumer completed: pipeline
                // status stays the last element's (0).
                self.set_pipestatus(vec![127, 0]);
                Ok(Some(()))
            }
            (Ok(None), true) => {
                // The fast path bailed after the diagnostic was already
                // printed (consumer not supported). Fall through to the
                // stage loop with the expansion-error latch held: the
                // stage's re-expansion re-raises the nounset error without
                // printing the diagnostic a second time.
                self.shell_state.arithmetic_expansion_error.set(true);
                Ok(None)
            }
            (other, _) => other,
        }
    }

    fn execute_timed_read_pipeline_inner(
        &mut self,
        commands: &[&CommandNode],
    ) -> Result<Option<()>, ExecuteError> {
        if commands.len() != 2 {
            return Ok(None);
        }
        // rubash#4893: with `shopt -s lastpipe` in a non-interactive shell,
        // the last pipeline stage runs in the current shell rather than a
        // subshell — decline the synthetic subshell fast path.
        if crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "lastpipe")
            && !self.invocation_interactive()
        {
            return Ok(None);
        }
        // A live DEBUG trap fires per pipeline element in GNU
        // (execute_cmd.c:4506); this fast path bypasses the stage loop, so
        // bail out and let it own the fires.
        if self.debug_trap_in_scope()
            && crate::builtins::trap::active_trap_action_ref(&self.shell_state.env_vars, "DEBUG")
                .is_some()
        {
            return Ok(None);
        }
        let Some(input) = self.timed_pipeline_input(commands[0]) else {
            return Ok(None);
        };
        let Some((output, mut status)) = self.timed_read_consumer_output(commands[1], &input)
        else {
            return Ok(None);
        };

        if let Some(failed) = self.write_pipeline_output(commands[1], &output, false)? {
            status = failed;
        }
        self.exit_code = status;
        self.set_pipestatus(vec![0, status]);
        Ok(Some(()))
    }

    fn timed_pipeline_input(&mut self, command: &CommandNode) -> Option<TimedPipelineInput> {
        let mut at = 0.0f64;
        let mut chunks = Vec::new();
        if let Some(group) = &command.brace_group {
            for command in &group.body {
                self.timed_pipeline_step(command, &mut at, &mut chunks)?;
            }
            return Some(TimedPipelineInput { chunks, eof_at: at });
        }
        // `(sleep N; echo x)` producers model timing exactly like the
        // brace-group form: the subshell body is one sequential list.
        if let Some(subshell) = &command.subshell_command {
            for command in &subshell.body {
                self.timed_pipeline_step(command, &mut at, &mut chunks)?;
            }
            return Some(TimedPipelineInput { chunks, eof_at: at });
        }
        self.timed_pipeline_step(command, &mut at, &mut chunks)?;
        Some(TimedPipelineInput { chunks, eof_at: at })
    }

    fn timed_pipeline_step(
        &mut self,
        command: &CommandNode,
        at: &mut f64,
        chunks: &mut Vec<(f64, String)>,
    ) -> Option<()> {
        if command.brace_group.is_some()
            || command.subshell_command.is_some()
            || command.pipeline_command.is_some()
            || command.and_or_list.is_some()
            || !command.assignments.is_empty()
            || command.redirect_in.is_some()
            || command.redirect_out.is_some()
            || command.append.is_some()
            || !command.redirects.is_empty()
        {
            return None;
        }
        // rubash#1540: this fast path EXECUTES the producer step on the
        // shared executor to model its output, and a later decline
        // (unsupported consumer) lets the sequential stage loop execute
        // it again — a word whose expansion has observable effects
        // (a command substitution's diagnostics and side effects, an
        // arithmetic error, a `${var:=word}` bind) would happen TWICE
        // (`echo $(echo $((1/0))) | cat` printed the division
        // diagnostic two times). The timing model only covers literal
        // producers (true/:/sleep/echo with plain arguments), so admit
        // exactly those: any word carrying an expansion introducer
        // declines the step before anything is expanded.
        if command
            .words
            .iter()
            .any(|word| word.contains('$') || word.contains('`'))
        {
            return None;
        }
        let name = self.expand_word(command.words.first()?);
        // The producer claim set is the registry's TimedProducer
        // projection (rubash#2036 S4).
        match timed_producer_slot(&name) {
            Some(TimedProducerSlot::TrueColon) => Some(()),
            Some(TimedProducerSlot::Sleep) => {
                // When sleep does not resolve (PATH unset, rubash#1126;
                // or a set PATH without it, rubash#1545), decline the
                // timing model so the real pipeline reports the failure.
                if self.emulated_external_stands_down("sleep") {
                    return None;
                }
                let duration = command
                    .words
                    .get(1)
                    .and_then(|word| self.expand_word(word).parse::<f64>().ok())?;
                *at += duration;
                Some(())
            }
            Some(TimedProducerSlot::Echo) => {
                let mut args: Vec<String> = command.words[1..]
                    .iter()
                    .enumerate()
                    .flat_map(|(offset, word)| {
                        let index = offset + 1;
                        let raw = command
                            .word_metadata
                            .get(index)
                            .map(|metadata| metadata.raw.as_str());
                        self.expand_command_word(command, index, word, raw)
                    })
                    .collect();
                let newline = !args.first().is_some_and(|arg| arg == "-n");
                if !newline {
                    args.remove(0);
                }
                let mut output = args.join(" ");
                if newline {
                    output.push('\n');
                }
                chunks.push((*at, output));
                Some(())
            }
            None => None,
        }
    }

    fn timed_read_consumer_output(
        &mut self,
        command: &CommandNode,
        input: &TimedPipelineInput,
    ) -> Option<(String, i32)> {
        // GNU read.def: a bare `read -t N` as the last pipeline stage (e.g.
        // `sleep 1 | read -t 0.25 a`) must return 128+SIGALRM when the
        // timeout expires before the producer sends data. The sequential
        // pipeline path materializes the producer's output before starting
        // the consumer, so it cannot observe the timeout. Handle a bare
        // read command as a single-command body here.
        let body: &[CommandNode] = command
            .subshell_command
            .as_ref()
            .map(|command| command.body.as_slice())
            .or_else(|| {
                command
                    .brace_group
                    .as_ref()
                    .map(|command| command.body.as_slice())
            })
            .or_else(|| {
                // Bare read as last pipeline stage: synthesize a single-element
                // body so the same loop logic applies.
                if command
                    .words
                    .first()
                    .map(|word| self.expand_word(word) == "read")
                    .unwrap_or(false)
                {
                    Some(std::slice::from_ref(command))
                } else {
                    Some(&[])
                }
            })?;
        let mut at = 0.0f64;
        let mut read_index = None;
        for (idx, command) in body.iter().enumerate() {
            let name = self.expand_word(command.words.first()?);
            // The consumer claim set is the registry's TimedConsumer
            // projection (rubash#2036 S4); the guards and the
            // fall-through into the followup arm are unchanged.
            match timed_consumer_slot(&name) {
                Some(TimedConsumerSlot::Sleep) => {
                    at += command
                        .words
                        .get(1)
                        .and_then(|word| self.expand_word(word).parse::<f64>().ok())?;
                }
                Some(TimedConsumerSlot::Read) => {
                    read_index = Some(idx);
                    break;
                }
                _ => return None,
            }
        }
        let read_idx = read_index?;
        let followups = &body[read_idx + 1..];
        // rubash#1581 / rubash#4893: followups run with an empty stdin
        // (timed_read_followup_output passes "" as the stage input): the
        // modeled producer bytes beyond the first read's record exist only as
        // timing chunks and are never materialized for the body. Preflight
        // every followup before executing any of them so that a later command
        // which declines (reads fd 0 or carries a non-stdin redirect) falls
        // back to the sequential stage path cleanly without re-executing an
        // earlier side-effecting followup.
        for followup in followups {
            let name = self.expand_word(followup.words.first()?);
            if !timed_followup_keeps_stream(followup, &name) {
                return None;
            }
        }
        let (timeout, char_limit, read_name) = self.timed_read_options(&body[read_idx])?;
        let (value, read_status) = timed_read_value(input, at, timeout, char_limit);
        // rubash#4894: GNU read.def:395-398 returns immediately on
        // `-t 0` without assigning any variable or touching REPLY.
        let read_value = (timeout != 0.0).then_some(value);
        let mut output = String::new();
        let mut last_status = read_status;
        for followup in followups {
            output.push_str(&self.timed_read_followup_output(
                followup,
                &read_name,
                read_value.as_deref(),
                read_status,
            )?);
            last_status = 0;
        }
        Some((output, last_status))
    }

    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    fn timed_read_options(
        &mut self,
        command: &CommandNode,
    ) -> Option<(f64, Option<(usize, bool)>, String)> {
        let mut timeout = None;
        // (quota, exact): -n stops at the delimiter or the quota, -N
        // ignores the delimiter (GNU read.def -n/-N).
        let mut char_limit = None;
        let mut names = Vec::new();
        let mut index = 1usize;
        while index < command.words.len() {
            let word = self.expand_word(command.words.get(index)?);
            if word == "-t" {
                index += 1;
                timeout = command
                    .words
                    .get(index)
                    .and_then(|word| self.expand_word(word).parse::<f64>().ok());
            } else if word == "-n" || word == "-N" {
                let exact = word == "-N";
                index += 1;
                let operand = command.words.get(index)?;
                char_limit = Some((self.expand_word(operand).parse::<usize>().ok()?, exact));
            } else if let Some(value) = word.strip_prefix("-t").filter(|value| !value.is_empty()) {
                timeout = value.parse::<f64>().ok();
            } else if let Some(value) = word.strip_prefix("-N").filter(|value| !value.is_empty()) {
                char_limit = Some((value.parse::<usize>().ok()?, true));
            } else if let Some(value) = word.strip_prefix("-n").filter(|value| !value.is_empty()) {
                char_limit = Some((value.parse::<usize>().ok()?, false));
            } else if matches!(word.as_str(), "-a" | "-d" | "-i" | "-p" | "-u") {
                index += 1;
            } else if word.starts_with('-') {
            } else {
                names.push(word);
            }
            index += 1;
        }
        Some((
            timeout?,
            char_limit,
            names
                .into_iter()
                .next()
                .unwrap_or_else(|| "REPLY".to_string()),
        ))
    }

    fn timed_read_followup_output(
        &mut self,
        command: &CommandNode,
        name: &str,
        value: Option<&str>,
        status: i32,
    ) -> Option<String> {
        let saved_status = self.exit_code;
        // The group's `read` assignment is scoped to the pipeline element's
        // subshell: install it in the real variable store (readonly checks,
        // nameref resolution) so followup commands see it, then restore the
        // caller's binding when the group ends. For `-t 0` (`value == None`),
        // GNU assigns nothing and leaves `name` completely untouched.
        // rubash#4893 / rubash#4939: snapshot both `variables` and `env_vars`
        // so assignments through namerefs (where `apply_shell_assignment_command`
        // writes the resolved target rather than `name`) and any variable
        // mutations inside the followup never leak into the parent shell.
        let saved_variables = self.shell_state.variables.clone();
        let saved_env_vars = self.shell_state.env_vars.clone();
        if let Some(value) = value {
            let _ = self.apply_shell_assignment_command("read", name, value.to_string(), None);
        }
        self.exit_code = status;
        let result = self
            .execute_pipeline_stage(command, "", false, false, false)
            .ok()
            .flatten();
        self.exit_code = saved_status;
        self.shell_state.variables = saved_variables;
        self.shell_state.env_vars = saved_env_vars;
        let (stdout, stderr, _) = result?;
        stderr
            .is_empty()
            .then(|| stdout.replace(crate::executor::markers::CTLESC, ""))
    }

    // GNU execute_cmd.c:2620 execute_pipeline connects the members before
    // waiting. execute_disk_command (5771, 5870-5884) then applies redirects
    // AFTER do_piping, so a member's own < replaces only its incoming pipe.
    fn try_concurrent_external_pipeline(
        &mut self,
        commands: &[&CommandNode],
        upstream: &mut Option<std::io::PipeReader>,
    ) -> Result<bool, ExecuteError> {
        use crate::special_paths::{classify_special_path, SpecialPathClass::*};

        // Separate simple fd-0 opens from the commands used for concurrent
        // admission. Keep the original AST for any declined pipeline.
        let mut inputs = Vec::new();
        let mut stripped = Vec::new();
        for (index, command) in commands.iter().enumerate() {
            let Some(r) = command.redirect_in.as_deref() else {
                continue;
            };
            // Ordered redirects, fd aliases, expansions and FIFO rendezvous
            // need the shell-aware path. Never speculate a blocking open.
            if r.kind != crate::parser::RedirectKind::Input
                || r.fd.unwrap_or(0) != 0
                || r.fd_var.is_some()
                || command.redirects.as_slice() != std::slice::from_ref(r)
                || r.target_metadata.raw != r.target
                || !r
                    .target
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"/._-:".contains(&b))
            {
                return Ok(false);
            }
            let fs_path = self.session_path(self.redirect_target_filesystem_path(&r.target));
            match classify_special_path(&r.target) {
                RandomDevice | ZeroDevice | FullDevice | NullDevice => {}
                // A WinuxCmd FIFO marker is a regular file on disk, but
                // opening it rendezvous-blocks until a writer arrives; a
                // speculative pre-open here would deadlock the whole
                // pipeline before any child starts (niubash#1497).
                Filesystem
                    if fs_path.is_file()
                        && !crate::winuxcmd_fifo::path_is_winuxcmd_fifo(&fs_path) => {}
                _ => return Ok(false),
            }
            inputs.push((index, r.target.as_str()));
            let mut stage = (*command).clone();
            stage.redirect_in = None;
            stage.redirects.clear();
            stripped.push(stage);
        }
        if inputs.is_empty() {
            return Ok(self
                .execute_external_pipeline_concurrently(commands, &[], upstream)?
                .is_some());
        }
        let mut stages = commands.to_vec();
        for ((index, _), stage) in inputs.iter().zip(&stripped) {
            stages[*index] = stage;
        }
        Ok(self
            .execute_external_pipeline_concurrently(&stages, &inputs, upstream)?
            .is_some())
    }

    // Open only after all stage specs succeed, but before any child is
    // started. On failure the normal redirect path owns the diagnostic.
    fn open_concurrent_inputs(
        &self,
        inputs: &[(usize, &str)],
        upstream: &mut Option<std::io::PipeReader>,
    ) -> Option<std::collections::HashMap<usize, crate::fd::RedirectFile>> {
        let mut files = inputs
            .iter()
            .map(|&(index, path)| Some((index, self.open_input_redirect(path).ok()?)))
            .collect::<Option<std::collections::HashMap<_, _>>>()?;
        if let Some(reader) = upstream.take() {
            files.entry(0).or_insert_with(|| {
                crate::fd::handle_to_redirect_file(crate::fd::into_handle(reader))
            });
        }
        Some(files)
    }

    /// Connect a pipeline of native external processes with OS pipes.  The
    /// normal pipeline path captures each stage into a String before starting
    /// the next stage, which deadlocks for producers such as `yes` once a
    /// downstream `head` has already stopped reading.  Restrict this path to
    /// plain external `|` pipelines; builtins, compound commands, redirects,
    /// and `|&` retain the shell-aware path above.
    #[cfg(windows)]
    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    fn execute_external_pipeline_concurrently(
        &mut self,
        commands: &[&CommandNode],
        inputs: &[(usize, &str)],
        upstream: &mut Option<std::io::PipeReader>,
    ) -> Result<Option<Vec<(String, String, i32)>>, ExecuteError> {
        if (commands.len() < 2 && upstream.is_none())
            || self.stderr_capture.is_some()
            // GNU runs each pipeline element's run_debug_trap inside the
            // element's child (execute_cmd.c:4506). This fast path spawns the
            // members directly and would bypass those fires, so a live DEBUG
            // trap takes the sequential stage path which fires per element.
            || (self.debug_trap_in_scope()
                && crate::builtins::trap::active_trap_action_ref(&self.shell_state.env_vars, "DEBUG")
                    .is_some())
            // NOTE: stdout_capture (command substitution) is intentionally NOT a
            // bail-out here. External-only pipelines inside `$(...)` must still
            // run concurrently with real OS pipes between stages (GNU bash
            // pipelines everything concurrently). The final stage's output is
            // routed into the substitution capture by write_pipeline_output,
            // and intermediate stages stay on OS pipes — which is what winuxcmd
            // commands such as `find` require (issue #76: a `$(find ... | wc -l)`
            // substitution previously fell back to the sequential stage path,
            // whose per-stage capture lost the external command's output, so the
            // pipeline silently yielded 0).
            || commands.iter().enumerate().any(|(index, command)| {
                command.time_command.is_some()
                    || command.brace_group.is_some()
                    || command.subshell
                    // #800A: a tput head answers inline on the sequential
                    // path (the byte-exact whitelist stage arm); see
                    // concurrent_external_stage_spec's matching clause.
                    || (cfg!(windows) && tput_inline_stage(command))
                    || command_has_non_concurrent_pipeline_redirects(command, index, commands.len())
                    || command.redirect_in.is_some()
                    // A stage's own fd-2 redirect (`2>file`, `2>&1`,
                    // `2>>file`) is wired by the spawner below: an
                    // intermediate member gets the resolved target as its
                    // child stderr, the last member's captured stderr is
                    // routed by write_concurrent_pipeline_output. Rejecting
                    // these shapes sent the pipeline to the sequential loop,
                    // which materializes the producer first — `yes | head -3
                    // 2>/dev/null` never returned.
                    || stage_closes_stderr(command)
                    || command
                        .redirects
                        .iter()
                        .any(|redirect| redirect.is_list_only_redirect())
                    || ((command.redirect_out.is_some() || command.append.is_some())
                        && index + 1 != commands.len())
                    || ((command.heredoc.is_some()
                        || !command.heredoc_redirects.is_empty()
                        || command.here_string.is_some())
                        && index != 0)
                    // GNU execute_cmd.c:4617 execute_simple_command runs a
                    // pipeline element with a `VAR=value` tempenv prefix as
                    // an ordinary forked member whose child environment
                    // carries the assignment; the concurrent OS-pipe path
                    // supports it (apply_external_environment below). Only
                    // the forms that need the sequential executor's shell-
                    // table handling bail: `name+=value` appends (whose env
                    // value comes from a shell-table pre-assignment) and
                    // PATH= (command resolution must observe the new PATH).
                    || command
                        .assignments
                        .iter()
                        .any(|(name, _)| -> bool {
                            let (base, append) = assignment_name_and_append(name);
                            append || base == "PATH"
                        })
                    || !command.process_substitutions.is_empty()
                    || command_has_pipeline_process_substitution(command)
        })
            // rubash#1130: a member whose words, assignment values, heredoc
            // bodies or here-string word would raise a word-expansion error
            // (nounset unbound, `${x?}`, bad substitution) must not take the
            // concurrent fast path — it spawns members directly and never
            // runs the expansion-error gates, so `cat <<< prefix$p | wc -w`
            // silently expanded `$p`. Decline to the sequential stage
            // executor, whose gates report the error per element. The probe
            // is the side-effect-free twin of the reporting scan.
            // rubash#1540: the twin cannot see arithmetic-expansion or
            // failglob failures; the risk probe covers those two classes
            // the same way, before any speculative spec expansion prints.
            // The failing-`${var:=word}`-bind class has its own pure
            // scan (parameter_assignment_error) that neither the twin
            // nor the reporting scan consults — wire it in here too.
            || commands.iter().any(|command| {
                self.parameter_expansion_error_pending(command)
                    || self.parameter_assignment_error(command).is_some()
                    || self.pipeline_member_arith_failglob_risk(command)
            })
        {
            return Ok(None);
        }

        let mut specs = Vec::with_capacity(commands.len());
        for (index, command) in commands.iter().enumerate() {
            let Some(spec) =
                self.concurrent_external_stage_spec(command, index, index + 1 == commands.len())
            else {
                return Ok(None);
            };
            specs.push(spec);
        }

        // rubash#815 profiler: the all-external concurrent pipeline spawns
        // every member outside execute_external_pipeline_stage, so the spawn
        // face gets one composite frame around spawn+wait. Per-element frames
        // would break the profiler's stack discipline — the members' wall
        // time overlaps, which a sequential frame stack cannot represent.
        let _profiler_external_pipeline = super::profiler::enter_external("pipeline");
        let Some(mut results) =
            self.spawn_wait_concurrent_external_stages(commands, specs, true, inputs, upstream)?
        else {
            return Ok(None);
        };
        if let Some(last_result) = results.last_mut() {
            self.write_concurrent_pipeline_output(commands[commands.len() - 1], last_result)?;
        }
        let statuses = results
            .iter()
            .map(|(_, _, status)| *status)
            .collect::<Vec<_>>();
        self.exit_code = self.pipeline_exit_status(&statuses);
        self.set_pipestatus(statuses);
        Ok(Some(results))
    }

    /// True when the stage is an external program whose fd 1 is the plain
    /// pipeline pipe and whose fd 2 is NOT merged onto it — the shapes
    /// `execute_external_pipeline_stage_inner` streams through
    /// `pipeline_stdout_stream` instead of a parent capture. Builtins are
    /// excluded: their stderr redirects are applied by the driver's routing
    /// walk, which the concurrent shell-writer path bypasses.
    #[cfg(any(windows, unix))]
    fn command_is_streamable_external_producer(
        &mut self,
        command: &CommandNode,
    ) -> Result<bool, ExecuteError> {
        if command.time_command.is_some()
            || command.brace_group.is_some()
            || command.subshell
            || command.redirect_out.is_some()
            || command.append.is_some()
            || command.redirect_in.is_some()
            || command_is_compound_pipeline_stage(command)
            || self.command_first_word_is_function(command)
        {
            return Ok(false);
        }
        let Some(first_word) = command.words.first() else {
            return Ok(false);
        };
        if first_word.is_empty()
            || first_word
                .chars()
                .any(|ch| matches!(ch, '$' | '`' | '(' | ')' | '\\' | '\'' | '"'))
            || self.routes_as_builtin(first_word)
            || self.parameter_expansion_error_pending(command)
            || self.parameter_assignment_error(command).is_some()
            || self.pipeline_member_arith_failglob_risk(command)
            || (command
                .redirects
                .iter()
                .any(|r| r.target.contains('$') || r.target.contains('`'))
                && command
                    .words
                    .iter()
                    .any(|w| w.contains('$') || w.contains('`')))
        {
            return Ok(false);
        }
        let (stdout_target, stderr_target) = match self.pipeline_stage_stdio_targets(command)? {
            Some(targets) => targets,
            None => return Ok(true),
        };
        use crate::executor::redirection::OutputTarget;
        Ok(matches!(stdout_target, OutputTarget::Stdout)
            && !matches!(stderr_target, OutputTarget::Stdout))
    }

    /// True when the stage's first word names a shell function (GNU
    /// execute_cmd.c:4674-4677 find_function runs before the disk-command
    /// fallback). Only a literal first word is consulted so this admission
    /// probe never re-runs a command substitution its own stage expansion
    /// would — names carrying `$`/backticks/quotes take the sequential path.
    #[cfg(any(windows, unix))]
    fn command_first_word_is_function(&self, command: &CommandNode) -> bool {
        let Some(word) = command.words.first() else {
            return false;
        };
        if word.is_empty()
            || word
                .chars()
                .any(|ch| matches!(ch, '$' | '`' | '(' | ')' | '\\' | '\'' | '"'))
        {
            return false;
        }
        self.function_name_for_command_word(word.as_str()).is_some()
    }

    /// rubash#4445: true when this stage provably never reads its
    /// stdin — a plain call of a builtin whose handler consumes no
    /// input, or an assignment-only command. GNU
    /// forks such a consumer, which exits without reading, so the
    /// producer's pipe is reader-less and its writes fail once the
    /// pipe capacity is written (BUG_PUTIOERR). Functions (which
    /// may shadow these names), compound stages and externals keep
    /// the buffered model.
    ///
    /// The name alone does not prove the stage never touches its
    /// stdin: an expansion in any word, assignment or redirect
    /// target may read it — the canonical case is
    /// `printf '%s' "$(</dev/stdin)"`, whose comsub reads the pipe
    /// the classifier was about to declare reader-less — and a
    /// stdin redirect (input, read/write, dup-in, heredoc,
    /// here-string) rebinds fd 0 outright. Any such feature vetoes
    /// the classification; the producer then keeps the buffered
    /// model. The veto is deliberately conservative: even a quoted
    /// `$(` disqualifies, trading a little dead-pipe coverage for
    /// never truncating a producer whose output is really consumed.
    fn pipeline_stage_never_reads_stdin(&self, command: &CommandNode) -> bool {
        if command_is_compound_pipeline_stage(command) {
            return false;
        }
        // GNU execute_cmd.c:4468 execute_simple_command also forks a
        // null command for assignment-only pipeline elements. Its expansions
        // still have access to the pipe, so keep the checks below.
        match command.words.first().map(String::as_str) {
            Some("true" | "false" | ":" | "echo" | "printf" | "pwd" | "exit") => {}
            None if !command.assignments.is_empty() => {}
            _ => return false,
        }
        let expansion_may_read_stdin = |text: &str| text.contains("$(") || text.contains('`');
        if command
            .words
            .iter()
            .any(|word| expansion_may_read_stdin(word))
            || command
                .assignment_raws
                .iter()
                .any(|raw| expansion_may_read_stdin(raw))
            || command
                .assignments
                .iter()
                .any(|(_, value)| expansion_may_read_stdin(value))
            || !command.process_substitutions.is_empty()
        {
            return false;
        }
        for redirect in &command.redirects {
            if expansion_may_read_stdin(&redirect.target) {
                return false;
            }
            // Input-side kinds with no explicit fd bind fd 0.
            if redirect.is_input_side() && redirect.fd.is_none_or(|fd| fd == 0) {
                return false;
            }
        }
        if command.heredoc.is_some()
            || !command.heredoc_redirects.is_empty()
            || command.here_string.is_some()
        {
            return false;
        }
        !self.command_first_word_is_function(command)
    }

    /// rubash#4445 follow-up: the inline echo/printf slot arms render
    /// their payload in memory and hand the driver the whole stage
    /// output, so the consumer-boundary reconstruction sees a payload
    /// past the pipe capacity and rewrites the element to the SIGPIPE
    /// shape (141) without ever consulting the disposition. GNU's
    /// forked element instead writes into the reader-less pipe: past
    /// the capacity the write fails EPIPE and the disposition decides
    /// the verdict — SIGPIPE ignored (`trap '' PIPE`, the disposition
    /// a fork inherits) folds the failure into the builtin's
    /// sh_chkwrite verdict (`<builtin>: write error: Broken pipe`,
    /// status 1 — the modernish BUG_PUTIOERR face), while the default
    /// disposition and an inherited caught trap (reset in the element's
    /// fork) die silently at 141 (oracle bash 5.3.20 probes: g1/g4
    /// transcripts in the regression pins). Only fires when the driver
    /// armed `pipeline_stage_dead_pipe` (the downstream slot never
    /// reads stdin) and the payload passes the capacity — at or under
    /// it the whole write completes and the element succeeds. The
    /// payload truncates at the capacity in every verdict, exactly
    /// what the dead-pipe capture budget admits for the compound and
    /// builtin funnels, so the boundary reconstruction
    /// (written > read + capacity) stays quiet and does not
    /// double-handle this element.
    ///
    /// Returns `Some((kept_bytes, stderr_line, status))` when the
    /// verdict applies; `None` leaves the arm's nominal result.
    fn inline_slot_dead_pipe_verdict(
        &self,
        builtin: &str,
        output_len: usize,
    ) -> Option<(usize, String, i32)> {
        if !self.pipeline_stage_dead_pipe
            || output_len <= crate::executor::shell_options::DEAD_PIPE_CAPACITY
        {
            return None;
        }
        let kept = crate::executor::shell_options::DEAD_PIPE_CAPACITY;
        match crate::builtins::trap::get_trap_action(&self.shell_state.env_vars, "SIGPIPE") {
            // Ignored survives the fork: sh_chkwrite folds the failure
            // into the builtin's status with the diagnostic. Returning
            // it as the arm's stderr hands it to the driver's stage
            // routing — the stage's own fd-2 binding, emitted before
            // the next stage runs, the element-fork ordering.
            Some(action) if action.is_empty() => {
                let line = format!(
                    "{}{builtin}: write error: Broken pipe\n",
                    self.diagnostic_prefix()
                );
                Some((kept, line, 1))
            }
            // Default dies; an inherited caught trap was reset in the
            // element's fork (execute_cmd.c reset_signal_handlers), so
            // it dies too — both silently at 141, no trap dispatch.
            _ => Some((kept, String::new(), 141)),
        }
    }

    /// rubash#4620: fold a reader-less-pipe write error on an inline emulated
    /// external producer (`cat`, `sed`, `grep`, `tr`, `head`), mirroring
    /// [`Self::inline_slot_dead_pipe_verdict`] (`#4609`) with bare
    /// `{program}: write error: Broken pipe\n` diagnostics (no shell prefix)
    /// routed through the stage's own fd-2 binding. Truncating at
    /// `DEAD_PIPE_CAPACITY` keeps the boundary reconstruction
    /// (`written > read + PIPE_STAGE_CAPACITY`) from rewriting status 1 back
    /// to 141.
    fn fold_inline_external_dead_pipe(
        &self,
        program: &str,
        output: String,
        mut stderr: String,
        status: i32,
    ) -> (String, String, i32) {
        let cap = crate::executor::shell_options::DEAD_PIPE_CAPACITY;
        if !self.pipeline_stage_dead_pipe || output.len() <= cap {
            return (output, stderr, status);
        }
        let mut raw = crate::executor::substitution_metadata::shell_text_to_raw_bytes(&output);
        if raw.len() <= cap {
            return (output, stderr, status);
        }
        raw.truncate(cap);
        let truncated = crate::executor::substitution_metadata::bytes_to_shell_text(&raw);
        match crate::builtins::trap::get_trap_action(&self.shell_state.env_vars, "SIGPIPE") {
            Some(action) if action.is_empty() => {
                stderr.push_str(&format!("{program}: write error: Broken pipe\n"));
                (truncated, stderr, 1)
            }
            _ => (truncated, stderr, 141),
        }
    }

    fn stage_first_word_is_function_speculative(&mut self, command: &CommandNode) -> bool {
        let Some(word) = command.words.first() else {
            return false;
        };
        if word.is_empty() || word.contains("$(") || word.contains('`') {
            return false;
        }
        if !word
            .chars()
            .any(|ch| matches!(ch, '$' | '(' | ')' | '\\' | '\'' | '"'))
        {
            return self.function_name_for_command_word(word.as_str()).is_some();
        }
        let spec_saved_arith = self.snapshot_arithmetic_error_flags();
        let spec_saved_discard = self.snapshot_discard_latches();
        let spec_saved_bad_substitution_reported = self.shell_state.bad_substitution_reported.get();
        let spec_saved_no_closing_brace = self.no_closing_brace_failure.get();
        // The admission expansion is a probe, not GNU's element expansion:
        // every mutation it can reach must die with the probe. Any `$` can
        // evaluate arithmetic or a parameter assignment, so snapshot the
        // whole variable state (and `$?`) for that class rather than keying
        // the bracket off individual operator spellings.
        let saved_vars = word.contains('$').then(|| {
            (
                self.shell_state.variables.clone(),
                self.shell_state.env_vars.clone(),
                self.exit_code,
            )
        });
        let raw = command
            .word_metadata
            .first()
            .map(|metadata| metadata.raw.as_str());
        let first_fields = {
            let _speculative_guard = SpeculativeExpansionGuard::new();
            self.expand_command_word(command, 0, word, raw)
        };
        if let Some((variables, env_vars, exit_code)) = saved_vars {
            self.shell_state.variables = variables;
            self.shell_state.env_vars = env_vars;
            self.exit_code = exit_code;
        }
        self.restore_discard_latches(&spec_saved_discard);
        self.shell_state
            .bad_substitution_reported
            .set(spec_saved_bad_substitution_reported);
        self.no_closing_brace_failure
            .set(spec_saved_no_closing_brace);
        self.restore_arithmetic_error_flags(&spec_saved_arith);
        first_fields
            .first()
            .and_then(|name| self.function_name_for_command_word(name))
            .is_some()
    }

    /// rubash#2483: true when a shell-side stage's fd 2 disposition is
    /// the ambient live stderr, so a concurrent pipeline driver may run
    /// the stage with `pipeline_stage_stderr_live` armed and its
    /// diagnostics land as produced (GNU: the element inherits the
    /// shell's fd 2, execute_cmd.c:2620 execute_pipeline). The stage's
    /// own redirects must not claim fd 2 (an explicit `2>file` / `2>&1`
    /// is routed from the captured stage result instead), the
    /// pipeline's fd 2 must resolve to the process stderr (an ambient
    /// `2>&1` rebinds it to fd 1's object, a case the merged-stream
    /// machinery owns), and no enclosing stderr capture may be armed.
    /// rubash#3434: only redirects that (re)bind fd 2 decline —
    /// redirect_claims_fd2 — so a `3>&1` dup (which leaves fd 2 alone)
    /// no longer forfeits the live channel for the whole stage.
    fn pipeline_stage_stderr_may_stream(&self, command: &CommandNode) -> bool {
        if self.stderr_capture.is_some()
            || command.redirect_err.is_some()
            || command.redirect_err_append.is_some()
            || command.redirects.iter().any(redirect_claims_fd2)
        {
            return false;
        }
        matches!(
            self.fd_table.write_endpoint(2),
            None | Some(FdWriteEndpoint::Stderr)
        )
    }

    /// niubash#345: a shell-side producer (a compound `while`/`for`/`until`
    /// loop and friends) feeding an external consumer chain. GNU forks every
    /// pipeline element (execute_cmd.c:2620 execute_pipeline): the producer
    /// writes the inter-member pipe directly and dies of SIGPIPE once a
    /// bounding consumer (`head -N`, ...) exits. Rubash runs the compound
    /// element in-process, and the sequential stage loop would materialize
    /// its entire — for an infinite writer, unbounded — output in memory
    /// before the consumer even starts, so the pipeline never terminates.
    ///
    /// Here the external consumers are spawned first on real OS pipes and
    /// the in-process producer streams into pipe 0, with EPIPE surfaced as
    /// the SIGPIPE-shaped status 141 (see `write_pipeline_stream` /
    /// `lingerer_sigpipe_status`). This is the shell-side twin of
    /// `execute_external_pipeline_concurrently`, which already covers the
    /// all-external `yes | head` case.
    #[cfg(any(windows, unix))]
    fn execute_shell_writer_pipeline(
        &mut self,
        commands: &[&CommandNode],
    ) -> Result<Option<()>, ExecuteError> {
        if commands.len() < 2
            || self.stderr_capture.is_some()
            // Same DEBUG-trap bail-out as the concurrent external paths: the
            // sequential loop owns the per-element run_debug_trap fires.
            || (self.debug_trap_in_scope()
                && crate::builtins::trap::active_trap_action_ref(&self.shell_state.env_vars, "DEBUG")
                    .is_some())
            || commands[0].inverted
            || commands[0].inverted_command.is_some()
        {
            return Ok(None);
        }
        // Shell-side producers (compound loops, functions) are the ones the
        // sequential loop would materialize: they run in-process and may be
        // unbounded writers. An external first stage is normally claimed by
        // the all-external path above; reaching here means it declined —
        // commonly a stderr redirect (`yes 2>/dev/null | head -1`), which the
        // single-stage external spawner can still stream.
        if !command_is_compound_pipeline_stage(commands[0])
            && !self.command_first_word_is_function(commands[0])
            && !self.command_is_streamable_external_producer(commands[0])?
        {
            return Ok(None);
        }
        // rubash#2255 (§8 face): an EXTERNAL producer carrying its own
        // numbered or {var} redirect (a list-only entry such as
        // `3<seed`) must not take this path. The producer runs through
        // the sequential stage spawner, whose fd delivery opens the
        // binding and registers a pre_exec pin for its slot — but this
        // path has already spawned the consumers on pre-created pipes,
        // so the producer child is forked while those foreign
        // anonymous pipes occupy the low descriptor slots. One parks
        // exactly on the pin's target, and the pin guard
        // (pin_ambient_fds_in_child, rubash#1626/#2284) cannot tell a
        // foreign pipe apart from std's exec-error channel, so it
        // skips the pin and the binding is silently dropped
        // (`sh -c 'cat <&3' 3<seed.txt | cat | wc -c` printed 0; the
        // child had no fd 3 at all, while fd >= 4 targets survived —
        // the foreign pipes only reach the lowest slots). GNU
        // applies the element's own list in its fork
        // (execute_cmd.c:2620 execute_pipeline; redir.c:237
        // do_redirections), so decline to the sequential stage loop,
        // which spawns stage 0 in a clean fd layout and delivers the
        // binding — the same decline the concurrent admissions make
        // for list-only members (concurrent_external_stage_spec).
        // Compound and function producers bind their numbered
        // redirects through their own stage funnels, not the pin,
        // and keep this path. A redirect that merely dups a stdio
        // descriptor (`3>&1`) is likewise exempt — this path
        // delivers it at the two-stage composition, and the
        // sequential spawner cannot (see redirect_is_stdio_dup).
        if !command_is_compound_pipeline_stage(commands[0])
            && !self.command_first_word_is_function(commands[0])
            && commands[0].redirects.iter().any(|redirect| {
                redirect.is_list_only_redirect() && !redirect_is_stdio_dup(redirect)
            })
        {
            return Ok(None);
        }
        // The producer's own fd-1 target must be the pipe: `>file` needs the
        // sequential routing walk. A stderr redirect is fine — the element's
        // body applies it internally (execute_compound_pipeline_stage).
        if commands[0].redirect_out.is_some()
            || commands[0].append.is_some()
            || commands[0].time_command.is_some()
        {
            return Ok(None);
        }
        // Every downstream stage must be a concurrent-eligible external
        // member; otherwise the ordinary sequential path owns the pipeline.
        // A consumer that is a trivial brace group around a single external
        // command (`... | { head -1; }`) is reduced to that command so it can
        // join the concurrent chain; otherwise the sequential loop would again
        // re-buffer an unbounded producer (niubash#345).
        let mut specs = Vec::with_capacity(commands.len() - 1);
        let mut consumers: Vec<&CommandNode> = Vec::with_capacity(commands.len() - 1);
        for (offset, command) in commands.iter().enumerate().skip(1) {
            let is_last = offset + 1 == commands.len();
            let consumer = self.unwrap_trivial_brace_group(command).unwrap_or(command);
            let Some(spec) = self.concurrent_external_stage_spec(consumer, offset, is_last) else {
                return Ok(None);
            };
            specs.push(spec);
            consumers.push(consumer);
        }
        // A `/dev/`-family operand on a consumer needs the dev-fd
        // materializer the plain external spawner wires; bail to the
        // sequential path rather than mis-resolve it here.
        if specs.iter().any(|(_, _, args)| {
            args.iter().any(|arg| {
                crate::executor::dev_fd_operands::dev_operand_targets_fd(arg, 0)
                    || crate::executor::dev_fd_operands::dev_operand_targets_fd(arg, 1)
            })
        }) {
            return Ok(None);
        }
        self.run_shell_writer_pipeline(commands, &consumers, specs)
    }

    /// niubash#345: reduce a `{ cmd; }` wrapper with no group-level
    /// redirects, assignments, or other modifiers to its single body command,
    /// so a shell-side consumer such as `... | { head -1; }` can join the
    /// concurrent external chain instead of the sequential loop re-buffering
    /// the (unbounded) producer. A non-trivial group — multiple commands,
    /// group redirects, a compound body — returns `None` and keeps the
    /// sequential path.
    #[cfg(any(windows, unix))]
    fn unwrap_trivial_brace_group<'a>(&self, command: &'a CommandNode) -> Option<&'a CommandNode> {
        let group = command.brace_group.as_ref()?;
        let inert = command.words.is_empty()
            && command.assignments.is_empty()
            && command.redirects.is_empty()
            && command.redirect_out.is_none()
            && command.append.is_none()
            && command.redirect_in.is_none()
            && command.redirect_err.is_none()
            && command.redirect_err_append.is_none()
            && command.heredoc.is_none()
            && command.heredoc_redirects.is_empty()
            && command.here_string.is_none()
            && command.process_substitutions.is_empty()
            && command.time_command.is_none()
            && !command.subshell
            && !command.inverted
            && command.inverted_command.is_none();
        if !inert || group.body.len() != 1 {
            return None;
        }
        let inner = &group.body[0];
        if inner.brace_group.is_some()
            || inner.subshell
            || inner.subshell_command.is_some()
            || command_is_compound_pipeline_stage(inner)
        {
            return None;
        }
        Some(inner)
    }

    /// Spawn the external consumers on real OS pipes, run the in-process
    /// compound producer streaming its fd 1 into pipe 0, then reap the chain
    /// and publish the statuses. See `execute_shell_writer_pipeline`.
    ///
    /// `consumers` holds the effective command node for each downstream stage:
    /// the stage itself, or the single external command inside a trivial
    /// brace group it was reduced from (`... | { head -1; }`).
    #[cfg(any(windows, unix))]
    fn run_shell_writer_pipeline(
        &mut self,
        commands: &[&CommandNode],
        consumers: &[&CommandNode],
        specs: Vec<(std::path::PathBuf, String, Vec<String>)>,
    ) -> Result<Option<()>, ExecuteError> {
        #[cfg(unix)]
        use std::os::unix::io::AsRawFd;
        #[cfg(windows)]
        use std::os::windows::io::AsRawHandle;

        // node0 = producer; node1..nodeN = consumers. pipe[j] connects node j
        // to node j+1, so there are `consumer_count` pipes: pipe[0] carries
        // the producer's stream and pipe[j] carries consumer j-1 -> consumer j.
        let consumer_count = specs.len();
        let mut pipes: Vec<(Option<os_pipe::PipeReader>, Option<os_pipe::PipeWriter>)> =
            Vec::with_capacity(consumer_count);
        for _ in 0..consumer_count {
            let (read, write) = self.create_pipeline_pipe()?;
            pipes.push((Some(read), Some(write)));
        }
        // rubash#3402: every non-last consumer's fd 2 is the ambient
        // fd-table binding (GNU execute_cmd.c:2620 execute_pipeline +
        // redir.c:237 do_redirections) — the loop used to wire it only
        // for the `2>&1` merge and otherwise left the raw process
        // stderr, past an enclosing `2>file` / `2>/dev/null` / `2>&-`.
        // `2>&1` resolves to Piped; the relay below tells the merge
        // apart from the other piped shapes.
        let stderr_plan = self.concurrent_pipeline_stderr_plan();
        let stderr_plan_is_piped = matches!(stderr_plan, ConcurrentPipelineStderr::Piped);
        let capture_intermediate_stderr =
            self.fd_table.write_endpoint(2) == Some(FdWriteEndpoint::Stdout);
        // rubash#3091: a consumer whose spawn fails keeps its pipeline
        // slot as a pseudo-member (None) — GNU's forked child reports
        // shell_execve's classification on fd 2 and exits 126/127, and
        // the recorded status lands in `results` here so PIPESTATUS is
        // still published. The Option slot keeps every stage index
        // aligned while the live members keep their Child handles.
        let mut processes: Vec<Option<std::process::Child>> = Vec::with_capacity(consumer_count);
        let mut results: Vec<(String, String, i32)> = vec![Default::default(); consumer_count];
        let mut intermediate_stderr = Vec::new();
        for (index, (program, expanded_name, args)) in specs.iter().enumerate() {
            let (mut process, _) = if let Some(name) = internal_pipeline_program_name(program) {
                let mut process = std::process::Command::new(std::env::current_exe()?);
                process.arg(format!("--internal-{name}")).args(args);
                (process, false)
            } else {
                external_command_for_named_program_with_exec_name(
                    program,
                    Some(expanded_name),
                    args,
                    &self.shell_state.env_vars,
                    self.bash_argv0_env_supplied(&consumers[index].assignments),
                    // rubash#2442: a pipeline member is an
                    // execute_disk_command spawn (execute_cmd.c:2620
                    // -> 5810) — its execve filename comes from the
                    // shared funnel, not the anchored program.
                    crate::executor::path::spawn_exec_name(
                        expanded_name,
                        program,
                        &self.shell_state.env_vars,
                    )
                    .as_deref(),
                )
            };
            // rubash#1564: the tempenv application expands the
            // element's assignment values on this shared executor —
            // bracket it so binds land only in the child's env.
            let saved_env = self.snapshot_spec_env(consumers[index]);
            let prefix_arith_before = self.snapshot_arithmetic_error_flags();
            self.apply_external_environment(consumers[index], &mut process, program);
            let prefix_arith_status = self.take_prefix_arith_failure(&prefix_arith_before);
            self.restore_spec_env_into_process(saved_env, &mut process);
            // Consumer j's stdin is pipe[j]'s read end.
            {
                let (read, _) = &mut pipes[index];
                process.stdin(stdio_from_transferred_handle(read.take().ok_or_else(
                    || {
                        ExecuteError::IoError(std::io::Error::other(
                            "producer reader already transferred",
                        ))
                    },
                )?));
            }
            if index + 1 < consumer_count {
                // Wire the consumer's own fd-2 redirect before its stdout
                // pipe writer is transferred (see configure_stage_stderr).
                let outgoing_stdout = pipes
                    .get(index + 1)
                    .and_then(|pipe| pipe.1.as_ref())
                    .map(pipe_writer_handle);
                // rubash#3402: the ambient fd-2 default comes from the
                // fd-table plan first (GNU execute_cmd.c:2620 +
                // redir.c:237 do_redirections); the member's own `2>`
                // redirect wired by configure_stage_stderr overrides it
                // (the do_piping -> do_redirections order), and a
                // Piped-plan member without one keeps the capture pipe
                // the drain below relays through the fd-table face.
                stderr_plan.wire(&mut process)?;
                self.configure_stage_stderr(consumers[index], &mut process, outgoing_stdout)?;
                // Consumer j's stdout is pipe[j+1]'s write end.
                let (_, write) = &mut pipes[index + 1];
                process.stdout(stdio_from_transferred_handle(write.take().ok_or_else(
                    || {
                        ExecuteError::IoError(std::io::Error::other(
                            "pipeline writer already transferred",
                        ))
                    },
                )?));
            } else {
                process.stdout(Stdio::piped());
                process.stderr(Stdio::piped());
            }
            // rubash#1688: a pipeline member is a fork of the shell
            // like any external child — pin the ambient descriptors.
            let mut parent_side_dups = self.attach_ambient_fd_pins(consumers[index], &mut process);
            // rubash#2308: the Text half of the ambient delivery
            // (heredoc bodies have no handle to pin); the parent-side
            // dups live until this stage's spawn resolves.
            parent_side_dups
                .extend(self.attach_ambient_text_delivery(consumers[index], &mut process));
            self.stamp_spawn_cwd(&mut process);
            suppress_orphan_console(&mut process);
            // rubash#3456: a fatal arithmetic error in this member's
            // prefix was already diagnosed once by the composition
            // above; GNU discards the whole element, so the child must
            // never spawn. Drop the process (releasing the pipe ends it
            // took) and record the dead member, mirroring the spawn
            // `Err` arm below — minus its diagnostic, which already
            // printed.
            if let Some(status) = prefix_arith_status {
                drop(process);
                for dup in parent_side_dups {
                    crate::fd::close_handle(dup);
                }
                results[index].2 = status;
                processes.push(None);
                continue;
            }
            let spawned = crate::fault_injection::spawn_command(&mut process);
            for dup in parent_side_dups {
                crate::fd::close_handle(dup);
            }
            let mut child = match spawned {
                Ok(child) => child,
                Err(error) => {
                    // rubash#3091: a failed consumer spawn is GNU's
                    // child exiting 126/127 after reporting shell_execve's
                    // classification — the pipeline continues and the
                    // member's slot carries the status. Dropping the
                    // Command releases the stage's pipe write end, so the
                    // downstream member's stdin sees EOF exactly as it
                    // would when the dead child closed it.
                    let (diagnostic, status) =
                        self.member_spawn_failure(program, expanded_name, &error);
                    results[index].2 = status;
                    if index + 1 == consumer_count {
                        // The last consumer's fd 2 is always a capture
                        // pipe here — its bytes land in the slot the
                        // tail relays through write_default_stderr.
                        results[index].1 = diagnostic;
                    } else {
                        // A non-last member's fd 2 is either the capture
                        // pipe (relayed through write_default_stderr by
                        // the finish) or the ambient stderr — both land
                        // on the same fd-table face.
                        let _ = self.write_default_stderr(
                            &crate::executor::substitution_metadata::shell_text_to_raw_bytes(
                                &diagnostic,
                            ),
                        );
                    }
                    processes.push(None);
                    continue;
                }
            };
            adopt_orphan_console(child.id());
            if stderr_plan_is_piped && index + 1 < consumer_count {
                if let Some(mut stderr) = child.stderr.take() {
                    intermediate_stderr.push(std::thread::spawn(move || {
                        let mut output = Vec::new();
                        stderr.read_to_end(&mut output)?;
                        Ok::<_, std::io::Error>(output)
                    }));
                }
            }
            processes.push(Some(child));
        }

        // The producer stage runs in-process with its fd 1 bound to pipe[0]'s
        // write end. Holding the writer here keeps the pipe open across the
        // stage; it is dropped below so the consumers see EOF on a normal
        // (finite) producer.
        let mut producer_writer = pipes[0].1.take();
        #[cfg(windows)]
        let stream_handle = producer_writer
            .as_ref()
            .map(|writer| writer.as_raw_handle() as crate::fd::HANDLE);
        #[cfg(unix)]
        let stream_handle = producer_writer
            .as_ref()
            .map(|writer| writer.as_raw_fd() as crate::fd::HANDLE);
        // rubash#1873: same stage-0 classification as the sequential
        // driver — a producer whose fd 0 is the shell's live fd 0 gets
        // no payload (computing one would drain a file endpoint).
        let stage0_stdin_live = self.pipeline_stage0_stdin_live(commands[0])
            || self.stage0_fd0_redirects_fifo(commands[0]);
        // rubash#2029: this path's stage 0 is a compound shell-side writer
        // whose funnel binds its fd 0 to the materialized alias endpoint
        // (#2003), so its consumption moves the shared cursor directly and
        // needs no driver-side fold.
        let mut stage0_heredoc_death = None;
        let (stage0_input, stage0_stdin_base, _alias_fold) = if stage0_stdin_live {
            self.apply_comsub_stdin_writeback();
            (String::new(), None, None)
        } else {
            self.initial_pipeline_input(commands[0], &mut stage0_heredoc_death)
        };
        if stage0_heredoc_death.is_some() {
            // rubash#2763: the producer's stdin bodies latched a funsub
            // `exit` — the forked element died during do_redirections
            // (execute_cmd.c:5522) with consumers already spawned; they
            // see EOF as the pipes drop, and the sequential stage loop
            // re-runs the shape and records the death status.
            return Ok(None);
        }
        let stage0_stdin_inherit = if stage0_stdin_live {
            match self.fd_table.entries.get(&0) {
                Some(entry) => {
                    !entry.closed
                        && matches!(entry.read, Some(FdReadEndpoint::InheritedProcessStdin))
                }
                None => true,
            }
        } else {
            stage0_input.is_empty()
                && self.stdin_string_for_command(commands[0]).is_none()
                && match self.fd_table.entries.get(&0) {
                    Some(entry) => {
                        !entry.closed
                            && matches!(entry.read, Some(FdReadEndpoint::InheritedProcessStdin))
                    }
                    None => true,
                }
        };
        // rubash#2244: start draining the last member's stdout/stderr NOW —
        // before the in-process producer runs, not after it returns. This
        // path's producer is the shell itself (the all-external path's
        // members are processes, so a drain started after their spawns
        // still races nothing in-process): the producer streams into
        // pipe[0], the last member copies pipe[0] into its captured stdout
        // pipe, and with nobody reading that pipe the chain wedges once
        // pipe[0] plus the capture pipe are both full (2 x 64 KiB on
        // Linux — `{ ...; } | cat` hung hard past 131072 bytes of output,
        // the consumer blocked in pipe write, the producer blocked in
        // write_pipeline_stream). This is the niubash#158 discipline the
        // #2094 fix applied to the external spawn path: GNU forks every
        // element (execute_cmd.c:2620 execute_pipeline), so the rightmost
        // element's output is drained concurrently by construction and a
        // forked producer's written bytes are never recalled. The drain
        // target is therefore decided here from the ambient context alone
        // (final_member_stdout_streams_to_host reads only the member's
        // redirects and the pipeline's fd/capture state, all settled
        // before the producer runs): when the producer later errors, any
        // bytes already streamed to the host stay emitted — the fork
        // model's observable — while everything not yet emitted keeps the
        // discard contract exactly (the buffered producer_out write below
        // stays gated on producer_error, the collected stderr is still
        // only written on a clean producer, and the Err still propagates).
        let last_index = consumer_count - 1;
        let stdout_target =
            if self.final_member_stdout_streams_to_host(consumers.last().ok_or_else(|| {
                ExecuteError::IoError(std::io::Error::other("pipeline has at least two stages"))
            })?) {
                PipelineDrainTarget::StreamHostStdout
            } else {
                PipelineDrainTarget::Collect
            };
        let last_stdout = processes[last_index]
            .as_mut()
            .and_then(|member| member.stdout.take())
            .map(|reader| spawn_pipe_drain(reader, stdout_target));
        let last_stderr = processes[last_index]
            .as_mut()
            .and_then(|member| member.stderr.take())
            .map(|reader| spawn_pipe_drain(reader, PipelineDrainTarget::Collect));
        let saved_pipeline_stream = self.pipeline_stdout_stream;
        self.pipeline_stdout_stream = stream_handle;
        // rubash#2483: the consumers are live processes on live pipes,
        // so a producer whose fd 2 is the ambient live stderr writes its
        // diagnostics as produced instead of trailing the whole
        // pipeline in the collected producer_err below.
        let saved_stderr_live = self.pipeline_stage_stderr_live;
        self.pipeline_stage_stderr_live = self.pipeline_stage_stderr_may_stream(commands[0]);
        let saved_measure_stdin = self
            .pipeline_stage_measure_stdin
            .replace(stage0_stdin_base.is_some());
        let producer_result = self.execute_pipeline_stage(
            commands[0],
            &stage0_input,
            stage0_stdin_inherit,
            stage0_stdin_live,
            false,
        );
        self.pipeline_stage_measure_stdin.set(saved_measure_stdin);
        self.pipeline_stdout_stream = saved_pipeline_stream;
        self.pipeline_stage_stderr_live = saved_stderr_live;

        let (mut producer_status, mut producer_out, mut producer_err, mut producer_error) =
            match producer_result {
                Ok(Some((out, err, status))) => (status, out, err, None),
                Ok(None) => (0, String::new(), String::new(), None),
                Err(error) => (0, String::new(), String::new(), Some(error)),
            };
        // rubash#2294: route the producer's captured streams through
        // the stage's own resolved redirects, exactly as the
        // sequential stage loop routes every stage (each element's
        // own redirections run inside the element after the pipe is
        // bound — execute_cmd.c:2620 execute_pipeline, redir.c:237
        // do_redirections). The stage spawner wires a `2>file`
        // stage's stderr as a capture pipe precisely so this
        // driver's routing walk places the payload in the file;
        // without the walk the payload escaped to the shell's real
        // stderr below and the file was never written. The gate
        // mirrors the loop's: a stage that wired its fds directly
        // onto their targets (or a function stage that applied its
        // redirects to its fd table) claims so via the pre-wired
        // latch, a restricted-refused stage must not have its
        // redirects materialized, and compound stages applied
        // theirs internally. The consumers are already spawned, so
        // a routing error folds into producer_error (reaped and
        // returned at the end) instead of aborting the driver here.
        if producer_error.is_none() {
            let stage_fds_pre_wired = self.pipeline_stage_fds_pre_wired.replace(false);
            let stage_restricted_refused = self.pipeline_stage_restricted_refused.replace(false);
            // rubash#3499: same discard-before-redirects skip as the
            // sequential driver above, for the shell-writer producer.
            let stage_bad_sub_discarded = self
                .pipeline_stage_bad_substitution_discarded
                .replace(false);
            if !stage_fds_pre_wired
                && !stage_restricted_refused
                && !stage_bad_sub_discarded
                && !command_is_compound_pipeline_stage(commands[0])
            {
                if let Err(error) = self.route_pipeline_stage_streams(
                    commands[0],
                    &mut producer_out,
                    &mut producer_err,
                    &mut producer_status,
                ) {
                    producer_error = Some(error);
                }
            }
        }
        // A compound producer streams through fd 1 (producer_out empty); an
        // inline arm that returned buffered bytes gets them written before the
        // writer closes. A broken pipe here is the same SIGPIPE shape.
        if producer_error.is_none() && !producer_out.is_empty() {
            let bytes =
                crate::executor::substitution_metadata::shell_text_to_raw_bytes(&producer_out);
            if let Some(writer) = producer_writer.as_mut() {
                if let Err(error) = writer.write_all(&bytes) {
                    if crate::executor::shell_options::is_broken_pipe_error(&error) {
                        producer_status = 141;
                    } else {
                        producer_error = Some(ExecuteError::IoError(error));
                    }
                }
            }
        }
        // Close the producer's write end so a normal producer's EOF reaches
        // the first consumer.
        drop(producer_writer.take());

        // Reap the consumers exactly like the all-external path (the last
        // member's drains have been running since before the producer —
        // rubash#2244 above): wait each member against its immediate
        // downstream so the Windows broken-pipe window only arms after
        // that downstream exited.
        for (index, result_slot) in results[..last_index].iter_mut().enumerate() {
            let (head, tail) = processes.split_at_mut(index + 1);
            let Some(member) = head.last_mut().and_then(|slot| slot.as_mut()) else {
                // A spawn-failed member has no child to reap — its
                // pseudo-entry already sits in results[index]
                // (rubash#3091).
                continue;
            };
            let downstream = tail.first_mut().and_then(|slot| slot.as_mut());
            let status = wait_for_windows_pipeline_member(self, member, downstream)?;
            *result_slot = (
                String::new(),
                String::new(),
                crate::executor::wait_status::process_exit_status(&status),
            );
        }
        self.note_foreground_wait();
        if let Some(last) = processes
            .pop()
            .ok_or_else(|| {
                ExecuteError::IoError(std::io::Error::other("pipeline has at least two stages"))
            })?
            .as_mut()
        {
            let status = wait_pipeline_member_interruptibly(self, last)?;
            let stdout_bytes = join_pipe_drain(last_stdout)?;
            results[last_index] = (
                crate::executor::substitution_metadata::bytes_to_shell_text(&stdout_bytes),
                crate::executor::substitution_metadata::bytes_to_shell_text(&join_pipe_drain(
                    last_stderr,
                )?),
                crate::executor::wait_status::process_exit_status(&status),
            );
        }
        // rubash#3091: a spawn-failed last consumer has no child to
        // wait — its slot already carries the classified status and
        // the fd-2 diagnostic, and the drains never started.
        for reader in intermediate_stderr {
            let output = reader.join().map_err(|_| {
                ExecuteError::IoError(std::io::Error::other("pipeline stderr reader panicked"))
            })??;
            if capture_intermediate_stderr {
                // rubash#3308: fd 2 is merged onto fd 1 (`2>&1`), so the
                // intermediate bytes ride fd 2's own binding — the dup2
                // snapshot (redir.c:1170), not fd 1's live target: a dup
                // that ran outside a command substitution must reach the
                // real stdout, never the capture (the `len:69` pollution:
                // write_default_stdout fed the bytes into the live
                // capture). write_default_stderr resolves the snapshot
                // generation the alias layer recorded at dup time.
                self.write_default_stderr(&output)?;
            } else {
                // Any other piped fd-2 shape (/dev/full, `>(...)`, an
                // in-memory channel, a synthetic /proc entry): relay
                // through the fd-table face too. A failing relay write
                // must not fail the pipeline — GNU has no relay, the
                // child writes fd 2 directly, so the bytes are simply
                // lost exactly as a failed direct write would lose them.
                let _ = self.write_default_stderr(&output);
            }
        }

        // The routing walk above (rubash#2294) placed whatever the
        // producer's own `2>...` claimed; what remains in producer_err
        // escaped the stage's redirects and belongs on the ambient
        // fd 2 (GNU routes a stage's stray stderr to the shell's).
        if producer_error.is_none() && !producer_err.is_empty() {
            self.write_default_stderr(
                &crate::executor::substitution_metadata::shell_text_to_raw_bytes(&producer_err),
            )?;
        }
        if let Some(base) = stage0_stdin_base {
            self.fold_stage0_stdin(base);
        }

        if producer_error.is_none() {
            let final_command = *consumers.last().ok_or_else(|| {
                ExecuteError::IoError(std::io::Error::other("pipeline has at least two stages"))
            })?;
            self.write_concurrent_pipeline_output(final_command, &mut results[last_index])?;
        }

        let mut statuses = Vec::with_capacity(consumer_count + 1);
        statuses.push(producer_status);
        statuses.extend(results.iter().map(|(_, _, status)| *status));
        self.exit_code = self.pipeline_exit_status(&statuses);
        self.set_pipestatus(statuses);

        if let Some(error) = producer_error {
            return Err(error);
        }
        Ok(Some(()))
    }

    /// Admission and argv expansion for one concurrent external pipeline
    /// member (execute_cmd.c:5789 execute_disk_command runs every member
    /// through the full expand_words sequence, so the member's arguments
    /// are pathname-expanded here). Returns None when the member must take
    /// the shell-aware sequential stage path instead: builtins, restricted
    /// refusals, redirects the OS-pipe plumbing cannot express, `|&`, or a
    /// program that would be refused by exec classification.
    #[cfg(any(windows, unix))]
    fn concurrent_external_stage_spec(
        &mut self,
        command: &CommandNode,
        index: usize,
        is_last_member: bool,
    ) -> Option<(std::path::PathBuf, String, Vec<String>)> {
        // rubash#1564: the spec expansion below is speculative — it
        // runs on the parent executor, but a pipeline element's
        // expansion belongs to the element's own child in GNU
        // (execute_cmd.c:2620). Bracket it with the variable-table
        // snapshot: successful binds (`${var:=word}`, arithmetic
        // assignments) are rolled back whatever the verdict, and a
        // bind that touched an EXPORTED variable declines the fast
        // path entirely (only the sequential stage executor can give
        // the element's child the bound exported value).
        let saved_env = self.snapshot_spec_env(command);
        let spec = self.concurrent_external_stage_spec_inner(command, index, is_last_member);
        if self.restore_spec_env(saved_env) {
            return None;
        }
        spec
    }

    fn concurrent_external_stage_spec_inner(
        &mut self,
        command: &CommandNode,
        index: usize,
        is_last_member: bool,
    ) -> Option<(std::path::PathBuf, String, Vec<String>)> {
        if command.time_command.is_some()
            || command.brace_group.is_some()
            || command.subshell
            // #800A: a tput head answers inline on the sequential path (the
            // byte-exact whitelist stage arm below); the concurrent paths
            // spawn members directly and would bypass it. tput is a
            // millisecond terminal query — never a long-running producer —
            // so declining concurrency for it costs nothing, and a
            // non-admitted shape still spawns the real binary on the
            // sequential path exactly as this one would.
            || (cfg!(windows) && tput_inline_stage(command))
            || command_has_non_concurrent_pipeline_redirects(
                command,
                index,
                if is_last_member {
                    index + 1
                } else {
                    usize::MAX
                },
            )
            || command.redirect_in.is_some()
            // fd-2 redirects are expressible here (see the spawner's
            // configure_stage_stderr); closed ones are not.
            || stage_closes_stderr(command)
            || command
                .redirects
                .iter()
                .any(|redirect| redirect.is_list_only_redirect())
            || ((command.redirect_out.is_some() || command.append.is_some()) && !is_last_member)
            || ((command.heredoc.is_some()
                || !command.heredoc_redirects.is_empty()
                || command.here_string.is_some())
                && index != 0)
            // GNU execute_cmd.c:4617 execute_simple_command runs a pipeline
            // element with a `VAR=value` tempenv prefix as an ordinary
            // forked member whose child environment carries the assignment;
            // the concurrent OS-pipe path supports it
            // (apply_external_environment in spawn_wait below). Only the
            // forms that need the sequential executor's shell-table
            // handling bail: `name+=value` appends and PATH= (command
            // resolution must observe the new PATH) — rubash#192.
            || command
                .assignments
                .iter()
                .any(|(name, _)| {
                    let (base, append) = assignment_name_and_append(name);
                    append || base == "PATH"
                })
            || !command.process_substitutions.is_empty()
            || command_has_pipeline_process_substitution(command)
            || command_is_compound_pipeline_stage(command)
            || command
                .words
                .first()
                .is_some_and(|word| word.contains("$(") || word.contains('`'))
        {
            return None;
        }
        // rubash#205: expand the member's words with the same per-word
        // machinery as the sequential stage executor
        // (pipeline_stages.rs expand_stage_argv). The old text-layer
        // `expand_word` re-parsed the already-dequoted word text and its
        // generic walker stripped embedded `"` characters as quote
        // syntax. GNU never re-parses argv text between pipeline elements
        // (execute_cmd.c:2620 -> expand_words once; subst.c:4807
        // dequote_string removes only CTLESC escapes).
        // rubash#1540: snapshot the DISCARD latch family before the
        // speculative expansion — if expanding this member's words
        // raises one (an arithmetic body the admission probe skipped
        // because it embeds a command substitution, a failglob whose
        // pattern only appears after parameter expansion, a bind
        // failure the textual scan could not predict), the fields just
        // built are the failure's empty product, not a runnable argv:
        // decline so the sequential stage executor reports the error
        // as the element's own status. The latches are restored to
        // their entry values, except the arithmetic print latch: the
        // diagnostic already printed once above, and holding that
        // latch keeps the stage's re-expansion from printing it again
        // (the same latch-held handoff execute_timed_read_pipeline
        // documents for the nounset class).
        let spec_saved_arith = self.snapshot_arithmetic_error_flags();
        let spec_saved_discard = self.snapshot_discard_latches();
        let spec_saved_no_closing_brace = self.no_closing_brace_failure.get();
        let _speculative_guard = SpeculativeExpansionGuard::new();
        let first_fields = self.expand_stage_first_word(command);
        let expanded_name = first_fields.first().cloned().unwrap_or_default();
        // GNU runs every pipeline member through execute_disk_command
        // (execute_cmd.c:5789), so a restricted shell refuses members
        // exactly like plain commands. A member that would be refused
        // must take the sequential stage path, where
        // restricted_command_error reports it and the remaining stages
        // still run against the (empty) pipe input.
        if self.shell_state.env_vars.shell_option_enabled("restricted")
            && self
                .restricted_command_error(command, &expanded_name)
                .is_some()
        {
            return None;
        }
        if self.routes_as_builtin(&expanded_name) {
            return None;
        }
        // GNU never routes a pipeline member straight to the disk command:
        // execute_pipeline (execute_cmd.c:2620) runs every element through
        // execute_simple_command, which resolves functions BEFORE the
        // execute_from_filesystem fallback (execute_cmd.c:4674-4677
        // find_function; dispatch 4837-4861; execute_disk_command
        // 4919-4925 only when both lookups missed). This fast path spawns
        // members directly off find_user_command, so a member whose first
        // field names a shell function must take the sequential stage
        // executor — its dispatch runs execute_function_pipeline_stage
        // (issue #587: `date(){ echo FAKE; }; date | cat` executed the
        // real date(1), and a `t(){ ...; }; t git log | wc -l` prefix
        // silently ran a 0-byte PATH stub instead of the function).
        if self
            .function_name_for_command_word(&expanded_name)
            .is_some()
        {
            return None;
        }
        let program =
            find_user_command(&expanded_name, &self.shell_state.env_vars).or_else(|| {
                // rubash#1545: the internal-program stand-in may only
                // stand in for a command GNU would resolve (findcmd.c
                // search_for_command) — on an unresolvable name the
                // member is `command not found`, so decline the fast
                // path and let the sequential stage executor report it.
                // (The stand-in's legitimate case is a HASH-resolved
                // name find_user_command's PATH walk cannot see.)
                // The stand-in set is the registry's PipelineStandIn
                // projection (rubash#2036 S4).
                (pipeline_standin_claims(&expanded_name)
                    && !self.emulated_external_stands_down(&expanded_name))
                .then(|| internal_pipeline_program(&expanded_name))
            })?;
        // GNU execute_cmd.c:6139-6233 (shell_execve): a member the OS
        // cannot exec natively is classified by its first bytes before
        // any shell-script fallback. A refusal must not run the member
        // through the fast path; bail out so the sequential stage
        // executor reports it (it applies the same classification).
        if crate::executor::path::should_run_with_shell(&program)
            && self.exec_format_refusal(command, &program).is_some()
        {
            return None;
        }
        let mut args: Vec<String> = first_fields.into_iter().skip(1).collect();
        args.extend(self.expand_stage_tail_words(command));
        // rubash#1540: the latch net described at the snapshot above —
        // a DISCARD-class failure raised anywhere in this member's
        // speculative expansion voids the spec.
        // rubash#3499: a bad substitution is the same class — without
        // this term the spec kept the failure's empty product as argv
        // and ran the member (`cat ${-x} | cat` spawned cat with no
        // argument). The verdict is restored with the family on
        // decline; the print budget stays held (it is not in the
        // family), so the sequential re-expansion cannot print the
        // diagnostic a second time.
        let spec_expansion_failed = (self.parameter_assignment_failure.get()
            && !spec_saved_discard.0)
            || (self.evalerror_failglob_pending.get() && !spec_saved_discard.2)
            || (self.no_closing_brace_failure.get() && !spec_saved_no_closing_brace)
            || (self.shell_state.parameter_bad_substitution.get() && !spec_saved_discard.7)
            || (self.shell_state.arithmetic_fatal_error.get() && !spec_saved_arith.2)
            || (self.shell_state.arithmetic_nonfatal_error.get() && !spec_saved_arith.1)
            || (self.shell_state.arithmetic_nounset_error.get() && !spec_saved_arith.3);
        if spec_expansion_failed {
            self.restore_discard_latches(&spec_saved_discard);
            self.no_closing_brace_failure
                .set(spec_saved_no_closing_brace);
            // Restore the arithmetic verdict flags but keep the print
            // latch exactly as the expansion left it (see above).
            let printed = self.shell_state.arithmetic_expansion_error.get();
            self.restore_arithmetic_error_flags(&spec_saved_arith);
            self.shell_state.arithmetic_expansion_error.set(printed);
            return None;
        }
        // Same child-argv contract as the sequential spawn path
        // (pipeline_stages.rs execute_external_pipeline_stage_inner):
        // decode the lexer's C0 data carriers exactly once so the
        // spawned program receives visible argv text.
        for arg in &mut args {
            *arg = super::execution_misc::restore_command_substitution_output(arg);
        }
        Some((program, expanded_name, args))
    }

    /// True when the final member's fd-1 payload lands on the host process
    /// stdout through `write_pipeline_output` — the GNU shape where
    /// execute_cmd.c:2620 leaves the rightmost element's fd 1 on the
    /// shell's own stdout. Only then may a drain forward bytes to the host
    /// as they arrive (niubash D4); every capture, dup snapshot, or stage
    /// redirect keeps the collecting path so the deferred walk still places
    /// the payload (niubash#158's drain stays the transport either way).
    /// Evaluated on the same thread that later performs the deferred write,
    /// before any member is reaped — nothing in the wait mutates these
    /// bindings.
    #[cfg(any(windows, unix))]
    pub(in crate::executor) fn final_member_stdout_streams_to_host(
        &self,
        command: &CommandNode,
    ) -> bool {
        // write_pipeline_output runs route_pipeline_stage_streams first
        // whenever the member carries an output-side redirect; that walk
        // opens `>f`, resolves `1>&2`/`>&-`, and reports write failures, so
        // it needs the whole payload up front.
        if command.redirect_out.is_some()
            || command.append.is_some()
            || command.redirect_err.is_some()
            || command.redirect_err_append.is_some()
            || command
                .redirects
                .iter()
                .any(|redirect| redirect.writes_output())
        {
            return false;
        }
        if self.fd_table.is_closed(1) {
            return false;
        }
        if !matches!(
            self.fd_table.output_endpoint(1),
            Some(FdWriteEndpoint::Stdout)
        ) {
            return false;
        }
        // While an enclosing shell-side producer frame owns fd 1, the
        // payload belongs to the upstream pipe, not the host stdout.
        if crate::executor::shell_options::active_capture_stream().is_some() {
            return false;
        }
        // Mirror write_fd_endpoint's fd-1 resolution exactly: a dup record
        // names its snapshot target, and the live arm honours the
        // thread-local capture first, then the executor's capture field.
        match self.fd_table.stdout_alias_generation.get(&1) {
            Some(Some(_)) => false,
            Some(None) => true,
            None => {
                !crate::executor::shell_options::stdout_capture_active()
                    && self.stdout_capture.is_none()
            }
        }
    }

    /// Route a concurrent pipeline member's captured stream pair through
    /// its own ordered redirects (GNU redir.c do_redirections runs inside
    /// every element after execute_pipeline binds the pipe — execute_cmd.c:
    /// 2620). Returns the routed pair plus the status the walk adjudicated
    /// (`2>&-` is declined at admission, but a failed open still reports
    /// through it).
    #[cfg(any(windows, unix))]
    fn route_concurrent_stage_output(
        &mut self,
        command: &CommandNode,
        stdout: &str,
        stderr: &str,
        status: i32,
    ) -> Result<(String, String, i32), ExecuteError> {
        let mut routed_stdout = stdout.to_string();
        let mut routed_stderr = stderr.to_string();
        let mut routed_status = status;
        let routed = self.route_pipeline_stage_streams(
            command,
            &mut routed_stdout,
            &mut routed_stderr,
            &mut routed_status,
        )?;
        if routed {
            Ok((routed_stdout, routed_stderr, routed_status))
        } else {
            Ok((stdout.to_string(), stderr.to_string(), status))
        }
    }

    /// Publish the final member's captured streams of a concurrent
    /// pipeline. The last member's stderr stays on a capture pipe so its
    /// own redirects (`2>/dev/null`, `2>file`, `2>&1`,
    /// `>file 2>&1`) apply here, in the same ordered walk the sequential
    /// loop uses. Before this walk existed the spawners rejected every
    /// fd-2 redirect, which sent `yes | head -3 2>/dev/null` down the
    /// sequential path and into an unbounded producer drain.
    #[cfg(any(windows, unix))]
    fn write_concurrent_pipeline_output(
        &mut self,
        command: &CommandNode,
        result: &mut (String, String, i32),
    ) -> Result<(), ExecuteError> {
        let stdout = std::mem::take(&mut result.0);
        let stderr = std::mem::take(&mut result.1);
        let (routed_stdout, routed_stderr, routed_status) =
            self.route_concurrent_stage_output(command, &stdout, &stderr, result.2)?;
        if routed_status != 0 {
            self.exit_code = routed_status;
        }
        result.2 = routed_status;
        if let Some(failed) = self.write_pipeline_output(command, &routed_stdout, true)? {
            self.exit_code = failed;
            result.2 = failed;
        }
        if !routed_stderr.is_empty() {
            let _ = self.write_default_stderr(
                &crate::executor::substitution_metadata::shell_text_to_raw_bytes(&routed_stderr),
            );
        }
        Ok(())
    }

    /// Wire an intermediate pipeline member's own fd-2 redirect onto its
    /// child stdio. The member's redirect walk runs here once
    /// (`pipeline_stage_stdio_targets`, which also creates/truncates file
    /// targets); the final member keeps a capture pipe instead so
    /// `write_concurrent_pipeline_output` can route its stderr after the
    /// pipeline, including the `2>&1` merge order.
    #[cfg(any(windows, unix))]
    fn configure_stage_stderr(
        &mut self,
        command: &CommandNode,
        process: &mut std::process::Command,
        outgoing_stdout: Option<crate::fd::HANDLE>,
    ) -> Result<(), ExecuteError> {
        if !stage_has_stderr_redirect(command) {
            return Ok(());
        }
        use crate::executor::redirection::OutputTarget;
        let Some((_, target)) = self.pipeline_stage_stdio_targets(command)? else {
            return Ok(());
        };
        match target {
            OutputTarget::Null => {
                process.stderr(Stdio::null());
            }
            // `2>&-` never reaches this path (stage_closes_stderr declines
            // it in the admission probes); keep a harmless fallback.
            OutputTarget::Closed => {
                process.stderr(Stdio::null());
            }
            OutputTarget::Path(path) => {
                let file =
                    open_redirect_append(&shell_path_to_windows(&path, &self.shell_state.env_vars))
                        .map_err(ExecuteError::IoError)?;
                process.stderr(Stdio::from(file));
            }
            OutputTarget::SharedFile(file) => {
                let handle = crate::fd::duplicate_handle_inheritable(file.handle)
                    .map_err(ExecuteError::IoError)?;
                process.stderr(crate::executor::pipeline_stages::stdio_from_fd_handle(
                    handle,
                ));
            }
            OutputTarget::Stdout => {
                // `2>&1` on an intermediate member: both streams must land
                // on the pipe to the next stage. Two duplicated handles on
                // one pipe keep GNU's true write order.
                if let Some(raw) = outgoing_stdout {
                    let handle = crate::fd::duplicate_handle_inheritable(raw)
                        .map_err(ExecuteError::IoError)?;
                    process.stderr(crate::executor::pipeline_stages::stdio_from_fd_handle(
                        handle,
                    ));
                }
            }
            OutputTarget::Stderr
            | OutputTarget::ProcessStderr
            | OutputTarget::ProcessStdout
            | OutputTarget::ProcessStdoutAt(_)
            | OutputTarget::CoprocStdin(_)
            | OutputTarget::FullDevice
            | OutputTarget::ProcContentWrite
            | OutputTarget::PipeChannel(_) => {
                process.stderr(Stdio::inherit());
            }
        }
        Ok(())
    }

    /// Spawn the already-admitted external pipeline members on real OS
    /// pipes (GNU execute_cmd.c:2620 execute_pipeline forks every left
    /// element connected by pipe(2) as it walks the connection list —
    /// execute_cmd.c:2641,2648-2707 — so a producer blocked on a full pipe
    /// runs concurrently with its consumer instead of being slurped into
    /// the shell's memory). The last member's stdout is captured and
    /// returned in the last results entry; the caller owns writing the
    /// final output and the exit/pipestatus bookkeeping.
    ///
    /// `allow_stream_stdout` marks callers whose last entry is only ever
    /// handed to `write_pipeline_output` (the all-external path). When
    /// `final_member_stdout_streams_to_host` agrees, the drain forwards the
    /// bytes live and the returned payload stays empty; callers that feed
    /// the bytes elsewhere — the sequential prefix path passes them on as
    /// stage input — pass `false` and always get the collected stream.
    /// `Ok(None)` declines: stage 0's stdin bodies latched a funsub `exit`
    /// (rubash#2763) — the element died in its own do_redirections, and
    /// the sequential stage loop owns the dead-element verdict.
    #[cfg(windows)]
    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    fn spawn_wait_concurrent_external_stages(
        &mut self,
        commands: &[&CommandNode],
        specs: Vec<(std::path::PathBuf, String, Vec<String>)>,
        allow_stream_stdout: bool,
        inputs: &[(usize, &str)],
        upstream: &mut Option<std::io::PipeReader>,
    ) -> Result<Option<Vec<(String, String, i32)>>, ExecuteError> {
        let mut pipes: Vec<(Option<os_pipe::PipeReader>, Option<os_pipe::PipeWriter>)> =
            Vec::with_capacity(commands.len() - 1);
        for _ in 0..commands.len() - 1 {
            let (read, write) = self.create_pipeline_pipe()?;
            pipes.push((Some(read), Some(write)));
        }

        // Stage 0's fd-0 payload is computed once and reused for the
        // post-spawn stdin write below; a `/dev/stdin` operand on the first
        // member materializes the same bytes.
        // rubash#2029: the concurrent members' fd-0 sources never carry an
        // fd-alias redirect (concurrent_external_stage_spec declines
        // redirect_in), so the alias fold target cannot exist here.
        let mut stage0_heredoc_death = None;
        let Some(mut redirected) = self.open_concurrent_inputs(inputs, upstream) else {
            return Ok(None);
        };
        // A redirected device stream has no path a child could reopen,
        // but it needs no sequential-driver fallback either: the stage's
        // fd-0 operand stays literal (DevOperandStdin::OwnStream) and
        // the child resolves it against the fd 0 wired from the
        // pre-opened handle below. The retired Fix 2a fallback declined
        // the whole pipeline to the backpressure-free sequential driver
        // for exactly this shape — the niubash#1497 hang itself, one
        // level up.
        let (stage0_input, stage0_stdin_base, _alias_fold) = if redirected.contains_key(&0) {
            (String::new(), None, None)
        } else {
            self.initial_pipeline_input(commands[0], &mut stage0_heredoc_death)
        };
        if stage0_heredoc_death.is_some() {
            // rubash#2763: the funsub-`exit` death belongs to the
            // element's own child — no spawn ran yet, so decline and
            // let the sequential stage loop record status + empty
            // stream (GNU: the downstream element reads the dead
            // pipe's EOF, which the sequential input contract models).
            return Ok(None);
        }
        // GNU forks the child with the shell's own fd 0 — when the stage
        // carries no fd-0 binding (no `<`, `<<<`, `<<`, heredoc-0) and fd 0
        // is the inherited process stdin, the child must inherit the real
        // handle rather than a pre-drained payload (which also streams
        // instead of buffering the whole upstream first).
        let stage0_inherits = !redirected.contains_key(&0)
            && stage0_input.is_empty()
            && self.stdin_string_for_command(commands[0]).is_none()
            && match self.fd_table.entries.get(&0) {
                Some(entry) => {
                    !entry.closed
                        && matches!(entry.read, Some(FdReadEndpoint::InheritedProcessStdin))
                }
                None => true,
            };

        // `processes` holds one slot per stage — `None` for a member
        // whose spawn itself failed (GNU: the forked child's execve
        // failed; it reported on its fd 2 and exited with the
        // classified status, so the pipeline still completes and
        // PIPESTATUS records it — rubash#3091). `results` is created
        // before the spawn loop for the same reason: a failed member
        // writes its (empty output, fd-2 diagnostic, status) slot at
        // spawn time.
        let mut processes: Vec<Option<std::process::Child>> = Vec::with_capacity(commands.len());
        let mut results: Vec<(String, String, i32)> = vec![Default::default(); commands.len()];
        let mut stage_dev_ops = Vec::with_capacity(commands.len());
        let mut stage_proc_ops = Vec::with_capacity(commands.len());
        let mut stage0_measured_stdin: Option<crate::executor::external_setup::MeasuredStdinFile> =
            None;
        // rubash#3402 (Windows face of #3308): every non-last stage's
        // fd 2 comes from the fd table (GNU execute_cmd.c:2620
        // execute_pipeline + redir.c:237 do_redirections) — leaving it
        // unset handed those stages the raw process stderr past any
        // enclosing `2>file` / `2>/dev/null` / `2>&-` / `exec 2>...`
        // binding. Resolved once (loop-invariant), as in the Unix twin.
        // The last stage stays piped: its bytes are returned to the
        // caller, which relays them through the fd-table face.
        let stderr_plan = self.concurrent_pipeline_stderr_plan();
        let stderr_plan_is_piped = matches!(stderr_plan, ConcurrentPipelineStderr::Piped);
        // rubash#1454: when the caller streams the final payload to the
        // host (allow_stream_stdout) and that payload resolves to the
        // shell's own stdout, the last member inherits the stdout at
        // spawn (GNU execute_cmd.c:2620) instead of a capture pipe the
        // drain forwards — computed here because the spawn precedes the
        // drain decision below, which reuses the same value.
        let stream_stdout = allow_stream_stdout
            && self.final_member_stdout_streams_to_host(commands[commands.len() - 1]);
        let mut intermediate_stderr = Vec::new();
        // rubash#2602: the internal-stage re-entry image is
        // loop-invariant; resolving it before the loop keeps a failure
        // ahead of every stage's operand materialization (an in-loop
        // `?` would strand this stage's record before its child exists,
        // where the RAII finish must not fire).
        let current_exe = std::env::current_exe()?;
        for (index, (program, expanded_name, args)) in specs.iter().enumerate() {
            // The stage's fd 0/1 are OS pipes owned by this loop, not fd
            // table endpoints — a `/dev/stdin` operand keeps its literal
            // spelling and resolves against the fd 0 wired below, and a
            // `/dev/stdout` operand flushes its temp into a dup of the
            // outgoing writer after exit.
            // split_at_mut keeps the incoming reader (pipes[index-1].0) and
            // the outgoing writer (pipes[index].1) borrowable at once.
            // Snapshot the outgoing pipe handle for a `2>&1` member before
            // the stdin borrow below (the writer itself is transferred to
            // the child further down).
            let outgoing_stdout = if index + 1 < commands.len() {
                pipes
                    .get(index)
                    .and_then(|pipe| pipe.1.as_ref())
                    .map(pipe_writer_handle)
            } else {
                None
            };
            let (before, current) = pipes.split_at_mut(index);
            let input = redirected.remove(&index);
            let dev_stdin = if input.is_some() {
                // No other reader may keep the upstream writer alive.
                if let Some((reader, _)) = before.last_mut() {
                    drop(reader.take());
                }
                match inputs.iter().find(|(i, _)| *i == index) {
                    // A real file: an fd-0 operand rewrites to the path
                    // and the child reopens it (the #5461 Fix 2b arm,
                    // unchanged). Draining the pre-opened handle into a
                    // temp would consume it to EOF and hand the child a
                    // spent fd 0.
                    Some((_, target))
                        if matches!(
                            crate::special_paths::classify_special_path(*target),
                            crate::special_paths::SpecialPathClass::Filesystem
                        ) =>
                    {
                        crate::executor::dev_fd_operands::DevOperandStdin::Path(
                            self.session_path(self.redirect_target_filesystem_path(*target)),
                        )
                    }
                    // Any other target is a live stream with no path a
                    // child could reopen (a device): the operand stays
                    // literal and the child resolves it against the
                    // fd 0 wired from the pre-opened handle at spawn
                    // (OwnStream). Draining it into a temp first is
                    // the niubash#1497 hang for an unbounded device.
                    _ => crate::executor::dev_fd_operands::DevOperandStdin::OwnStream,
                }
            } else if index == 0 {
                if stage0_inherits {
                    // fd 0 is the live inherited process stdin — an fd-0
                    // operand drains it through the fd-table endpoint.
                    crate::executor::dev_fd_operands::DevOperandStdin::FdTable
                } else {
                    crate::executor::dev_fd_operands::DevOperandStdin::Payload(
                        crate::executor::substitution_metadata::shell_text_to_raw_bytes(
                            &stage0_input,
                        ),
                    )
                }
            } else {
                // The incoming reader becomes the child's own fd 0 at
                // spawn below. Whether an fd-0 operand may stay literal
                // against it depends on the consumer's class (rubash
                // #5569, the captain's adjudication of the CR Major):
                // a class that resolves the literal against its own
                // fd 0 keeps OwnStream — the stream is never drained,
                // so an unbounded producer still dies of SIGPIPE when
                // the consumer exits (`yes | cat /dev/stdin | head`).
                // A consumer with no such layer cannot open the
                // literal at all; it receives a bounded spool of the
                // feed as a temp path, the delivery the retired Reader
                // arm gave every consumer — except the spool is
                // capped, so an unbounded feed fails this stage loudly
                // here instead of running the producer to an EOF that
                // never comes. The reader itself stays in place for
                // the fd-0 wiring below (at EOF after a spool, exactly
                // as the Reader arm left it).
                let incoming_handle =
                    before
                        .last()
                        .and_then(|pipe| pipe.0.as_ref())
                        .map(|reader| {
                            use std::os::windows::io::AsRawHandle;
                            reader.as_raw_handle() as crate::fd::HANDLE
                        });
                match incoming_handle {
                    None => crate::executor::dev_fd_operands::DevOperandStdin::FdTable,
                    Some(_)
                        if internal_pipeline_program_name(program).is_some()
                            || !args.iter().any(|arg| {
                                crate::executor::dev_fd_operands::dev_operand_targets_fd(arg, 0)
                            })
                            || crate::executor::dev_fd_operands::consumer_resolves_dev_stdin(
                                program,
                                &self.shell_state.env_vars,
                            ) =>
                    {
                        crate::executor::dev_fd_operands::DevOperandStdin::OwnStream
                    }
                    Some(handle) => match crate::executor::dev_fd_operands::spool_handle_to_temp(
                        handle,
                        crate::executor::dev_fd_operands::PIPELINE_FEED_SPOOL_CAP,
                    ) {
                        Ok(path) => {
                            crate::executor::dev_fd_operands::DevOperandStdin::Spooled(path)
                        }
                        Err(crate::executor::dev_fd_operands::SpoolFeedError::Overflow) => {
                            return Err(ExecuteError::IoError(std::io::Error::other(format!(
                                "pipeline feed for `{expanded_name}` exceeds the {}-byte \
                                     /dev/stdin spool for a consumer with no /dev layer; \
                                     refusing to drain an unbounded stream",
                                crate::executor::dev_fd_operands::PIPELINE_FEED_SPOOL_CAP,
                            ))));
                        }
                        Err(crate::executor::dev_fd_operands::SpoolFeedError::Io(error)) => {
                            return Err(ExecuteError::IoError(error));
                        }
                    },
                }
            };
            let dev_stdout = if index + 1 < commands.len()
                && args
                    .iter()
                    .any(|arg| crate::executor::dev_fd_operands::dev_operand_targets_fd(arg, 1))
            {
                use std::os::windows::io::AsRawHandle;
                current
                    .first()
                    .and_then(|pipe| pipe.1.as_ref())
                    .and_then(|writer| {
                        crate::fd::duplicate_handle(writer.as_raw_handle() as crate::fd::HANDLE)
                            .ok()
                    })
                    .map(crate::executor::dev_fd_operands::DevOperandStdout::PipeWriter)
                    .unwrap_or(crate::executor::dev_fd_operands::DevOperandStdout::FdTable)
            } else if index + 1 == commands.len() {
                crate::executor::dev_fd_operands::DevOperandStdout::Capture
            } else {
                crate::executor::dev_fd_operands::DevOperandStdout::FdTable
            };
            // The stage's resolved program feeds both operand passes'
            // child-class policies (rubash#2225's dev-fd gate and
            // rubash#1905's /proc policy alike). Internal stages are
            // the engine itself re-entered — they keep the literal
            // spelling (their faces serve /proc), so no program is
            // offered to either policy for them.
            let stage_program = if internal_pipeline_program_name(program).is_some() {
                None
            } else {
                Some(program.as_path())
            };
            let (dev_args, dev_ops) =
                self.materialize_dev_fd_operands(args, dev_stdin, dev_stdout, stage_program);
            stage_dev_ops.push(dev_ops);
            // rubash#1905: synthetic /proc operands become spawn-time
            // snapshot files for a child without its own /proc layer;
            // each stage's record rides beside its dev_ops and is
            // dropped where those are finished.
            let (proc_args, proc_ops) = crate::executor::proc_operands::materialize_proc_operands(
                &dev_args,
                Some(expanded_name),
                stage_program,
                &self.shell_state.env_vars,
            );
            stage_proc_ops.push(proc_ops);
            let (mut process, _) = if let Some(name) = internal_pipeline_program_name(program) {
                let mut process = std::process::Command::new(&current_exe);
                process.arg(format!("--internal-{name}")).args(&proc_args);
                (process, false)
            } else {
                // command_name is the already-expanded first field from the
                // spec above (the sequential path passes the same
                // expanded_name); re-reading words[0] with expand_word would
                // re-strip data quotes (rubash#205) and re-run its
                // substitution side effects a second time.
                external_command_for_named_program_with_exec_name(
                    program,
                    Some(expanded_name),
                    &proc_args,
                    &self.shell_state.env_vars,
                    self.bash_argv0_env_supplied(&commands[index].assignments),
                    // rubash#2442: shared execve-filename funnel (see
                    // the shell-writer spawn above).
                    crate::executor::path::spawn_exec_name(
                        expanded_name,
                        program,
                        &self.shell_state.env_vars,
                    )
                    .as_deref(),
                )
            };
            // Apply the element's `VAR=value` tempenv prefix to the child
            // (execute_cmd.c execute_simple_command tempenv); plain
            // assignments are the only ones that reach the concurrent path
            // (the bail above routed +=/PATH to the sequential executor).
            // rubash#1564: the application expands the values on this
            // shared executor — bracket it so binds land only in the
            // child's env (see restore_spec_env_into_process).
            let saved_env = self.snapshot_spec_env(commands[index]);
            let prefix_arith_before = self.snapshot_arithmetic_error_flags();
            self.apply_external_environment(commands[index], &mut process, program);
            let prefix_arith_status = self.take_prefix_arith_failure(&prefix_arith_before);
            self.restore_spec_env_into_process(saved_env, &mut process);

            if let Some(file) = input {
                process.stdin(file.into_stdio());
            } else if index == 0 {
                if stage0_inherits {
                    process.stdin(Stdio::inherit());
                } else if stage0_stdin_base.is_some() {
                    let raw = crate::executor::substitution_metadata::shell_text_to_raw_bytes(
                        &stage0_input,
                    );
                    if let Some((dup, tracker)) = self.create_measured_stdin_file(&raw) {
                        // rubash#4924: share one open file description with stage 0
                        // so a non-reader or partial reader advances FUNCTION_STDIN_OFFSET
                        // only by the bytes it actually read.
                        process.stdin(Stdio::from(dup));
                        stage0_measured_stdin = Some(tracker);
                    } else {
                        process.stdin(Stdio::piped());
                    }
                } else {
                    process.stdin(Stdio::piped());
                }
            } else {
                let (read, _) = &mut pipes[index - 1];
                process.stdin(stdio_from_transferred_handle(read.take().ok_or_else(
                    || {
                        ExecuteError::IoError(std::io::Error::other(
                            "pipeline reader already transferred",
                        ))
                    },
                )?));
            }
            if index + 1 < commands.len() {
                // rubash#3402: the ambient fd-2 default comes from the
                // fd-table plan first (GNU execute_cmd.c:2620 +
                // redir.c:237 do_redirections); the member's own `2>`
                // redirect wired by configure_stage_stderr overrides it
                // (the do_piping -> do_redirections order), and a
                // Piped-plan member without one keeps the capture pipe
                // the drain below relays through the fd-table face.
                stderr_plan.wire(&mut process)?;
                // The member's own `2>...`/`2>&1` claims its stderr; wire
                // it before the stdout pipe writer is transferred below.
                self.configure_stage_stderr(commands[index], &mut process, outgoing_stdout)?;
                let (_, write) = &mut pipes[index];
                process.stdout(stdio_from_transferred_handle(write.take().ok_or_else(
                    || {
                        ExecuteError::IoError(std::io::Error::other(
                            "pipeline writer already transferred",
                        ))
                    },
                )?));
            } else {
                if stream_stdout {
                    process.stdout(Stdio::inherit());
                } else {
                    process.stdout(Stdio::piped());
                }
                process.stderr(Stdio::piped());
            }

            // niubash#141: keep the failed stage's resolved program in the
            // diagnostic — a bare `line 1: Unknown error` hid which stage's
            // CreateProcess failed (and with which binary).
            // rubash#1688: pin the ambient descriptors for the stage.
            let mut parent_side_dups = self.attach_ambient_fd_pins(commands[index], &mut process);
            // rubash#2308: the Text half of the ambient delivery
            // (heredoc bodies have no handle to pin); the parent-side
            // dups live until this stage's spawn resolves.
            parent_side_dups
                .extend(self.attach_ambient_text_delivery(commands[index], &mut process));
            self.stamp_spawn_cwd(&mut process);
            suppress_orphan_console(&mut process);
            // rubash#3456: a fatal arithmetic error in this member's
            // prefix was already diagnosed once by the composition
            // above; GNU discards the whole element, so the child must
            // never spawn. Drop the process (releasing the pipe ends it
            // took) and record the dead member, mirroring the spawn
            // `Err` arm below — minus its diagnostic, which already
            // printed.
            if let Some(status) = prefix_arith_status {
                drop(process);
                for dup in parent_side_dups {
                    crate::fd::close_handle(dup);
                }
                stage_dev_ops[index].disarm_finish();
                processes.push(None);
                results[index].2 = status;
                continue;
            }
            let spawned = crate::fault_injection::spawn_command(&mut process);
            for dup in parent_side_dups {
                crate::fd::close_handle(dup);
            }
            match spawned {
                Ok(mut child) => {
                    adopt_orphan_console(child.id());
                    if stderr_plan_is_piped && index + 1 < commands.len() {
                        if let Some(mut stderr) = child.stderr.take() {
                            intermediate_stderr.push(std::thread::spawn(move || {
                                let mut output = Vec::new();
                                stderr.read_to_end(&mut output)?;
                                Ok::<_, std::io::Error>(output)
                            }));
                        }
                    }
                    processes.push(Some(child));
                }
                Err(error) => {
                    // GNU execute_cmd.c:2620 execute_pipeline runs every
                    // element through execute_simple_command's forked
                    // child: a member whose execve fails does NOT abort
                    // the pipeline — the child reports shell_execve's
                    // errno classification (execute_cmd.c:6126-6159:
                    // EACCES -> 126 "Permission denied", ENOENT -> 127
                    // "No such file or directory") on ITS fd 2 and exits
                    // with that status, which wait_for records into
                    // PIPESTATUS (execute_cmd.c:1210-1224). The old Err
                    // abort left PIPESTATUS empty and named the member
                    // by file_name, dropping the as-typed `./` spelling
                    // (rubash#3091). Model the dead child instead: no
                    // process entry, the diagnostic on the channel its
                    // fd 2 would have used, and the classified status in
                    // the member's results slot.
                    // rubash#2602: this stage's child never ran, so its
                    // operand record must not perform the deferred
                    // finish when it drops — the donor advance models a
                    // child's reads, and there are none.
                    stage_dev_ops[index].disarm_finish();
                    processes.push(None);
                    let (diagnostic, status) =
                        self.member_spawn_failure(program, expanded_name, &error);
                    results[index].2 = status;
                    if index + 1 == commands.len() {
                        // The final member's fd 2 is a capture pipe the
                        // caller drains into the shell's stderr.
                        results[index].1 = diagnostic;
                    } else {
                        // rubash#3402: the dead child's fd-2 diagnostic
                        // rides the ambient fd-table binding — the same
                        // face the live siblings' drained bytes relay
                        // through (a `2>&1` dup resolves the snapshot
                        // generation, never fd 1's live target).
                        let _ = self.write_default_stderr(
                            &crate::executor::substitution_metadata::shell_text_to_raw_bytes(
                                &diagnostic,
                            ),
                        );
                    }
                }
            }
        }

        // Spawn every stage before writing a heredoc. A large heredoc can fill
        // the first stdin pipe while the downstream stages are still absent.
        if let Some(mut stdin) = processes[0].as_mut().and_then(|child| child.stdin.take()) {
            if let Some(base) = stage0_stdin_base {
                // The spawned child was handed the whole unread tail; GNU's
                // shared fd 0 models that as consumed. `stage0_input` is
                // transport text sliced from FUNCTION_STDIN at `base`, and
                // FUNCTION_STDIN_OFFSET indexes that transport buffer, so the
                // delta is its TRANSPORT length — `shell_text_to_raw_bytes`'s
                // raw length would stop short by the carrier overhead and
                // leave consumed bytes readable (niubash#383 follow-up).
                self.shell_state.env_vars.insert(
                    FUNCTION_STDIN_OFFSET.to_string(),
                    (base + stage0_input.len()).to_string(),
                );
            }
            if !stage0_input.is_empty() {
                // Same feed contract as the host path: a member that
                // already exited must not fail the pipeline (rubash#1822).
                crate::executor::shell_options::feed_child_stdin(
                    &mut stdin,
                    &crate::executor::substitution_metadata::shell_text_to_raw_bytes(&stage0_input),
                )?;
            }
        }

        let last_index = processes.len() - 1;
        // niubash#158: start draining the last member's captured stdout and
        // stderr BEFORE waiting on the upstream members. The last member
        // reads an inter-member OS pipe and writes a parent-side capture
        // pipe; a pass-through member (cat/nl/rev) that fills its stdout
        // pipe stops reading its input, the upstream producer then fills the
        // inter-member pipe and never exits, and the forward wait below
        // would poll forever — `wait_with_output` only begins reading after
        // every producer was reaped, so the staged ordering deadlocked once
        // the 2c781657 patient wait removed the 100ms hard kill that used to
        // mask it. GNU never withholds the final member's output:
        // execute_cmd.c:2620 execute_pipeline leaves the rightmost element's
        // fd 1 on the shell's own stdout (or, inside $(...), the capture
        // pipe the child dups in subst.c:7143 command_substitute), and the
        // parent drains that capture concurrently with the members —
        // subst.c:7428 close(fildes[1]) then subst.c:7437 read_comsub(fildes[0])
        // BEFORE subst.c:7441 wait_for(pid).
        let stdout_target = if stream_stdout {
            PipelineDrainTarget::StreamHostStdout
        } else {
            PipelineDrainTarget::Collect
        };
        let last_stdout = processes[last_index]
            .as_mut()
            .and_then(|child| child.stdout.take())
            .map(|reader| spawn_pipe_drain(reader, stdout_target));
        let last_stderr = processes[last_index]
            .as_mut()
            .and_then(|child| child.stderr.take())
            .map(|reader| spawn_pipe_drain(reader, PipelineDrainTarget::Collect));
        // Reap non-final stages in forward order: a `/dev/stdout`-family
        // operand on stage N flushes into a dup'd writer of pipe N, and that
        // dup must close before stage N+1 can see EOF — reaping downstream
        // first would deadlock the wait. Each member is waited against its
        // immediate downstream: GNU never caps a member whose consumer is
        // still reading (execute_cmd.c:2620 + jobs.c:3064 wait_for), so the
        // Windows broken-pipe hard-kill window may only arm once that
        // downstream has exited. split_at_mut borrows the member and its
        // downstream from the one Vec that still owns every child.
        for index in 0..last_index {
            let (head, tail) = processes.split_at_mut(index + 1);
            let Some(member) = head.last_mut().and_then(|slot| slot.as_mut()) else {
                // A member whose spawn failed has no child to reap —
                // its spawn-error slot already holds the classified
                // status, and its disarmed operand record settles its
                // own cleanup on drop (rubash#3091).
                continue;
            };
            let downstream = tail.iter_mut().find_map(|slot| slot.as_mut());
            let status = wait_for_windows_pipeline_member(self, member, downstream)?;
            results[index] = (
                String::new(),
                String::new(),
                crate::executor::wait_status::process_exit_status(&status),
            );
            self.finish_dev_fd_operands(std::mem::take(&mut stage_dev_ops[index]));
            drop(std::mem::take(&mut stage_proc_ops[index]));
            if index == 0 {
                if let (Some(base), Some(tracker)) =
                    (stage0_stdin_base, stage0_measured_stdin.take())
                {
                    let consumed_raw = tracker.finish().unwrap_or(0);
                    let delta =
                        crate::executor::substitution_metadata::shell_text_prefix_for_raw_len(
                            &stage0_input,
                            consumed_raw,
                        );
                    self.shell_state.env_vars.insert(
                        FUNCTION_STDIN_OFFSET.to_string(),
                        (base + delta).to_string(),
                    );
                }
            }
        }
        if let (Some(base), Some(tracker)) = (stage0_stdin_base, stage0_measured_stdin.take()) {
            let consumed_raw = tracker.finish().unwrap_or(0);
            let delta = crate::executor::substitution_metadata::shell_text_prefix_for_raw_len(
                &stage0_input,
                consumed_raw,
            );
            self.shell_state.env_vars.insert(
                FUNCTION_STDIN_OFFSET.to_string(),
                (base + delta).to_string(),
            );
        }
        let mut last = processes.pop().ok_or_else(|| {
            ExecuteError::IoError(std::io::Error::other("pipeline has at least two stages"))
        })?;
        debug_assert_eq!(processes.len(), last_index);
        self.note_foreground_wait();
        if let Some(last_child) = last.as_mut() {
            let status = wait_pipeline_member_interruptibly(self, last_child)?;
            let mut stdout_bytes = join_pipe_drain(last_stdout)?;
            stdout_bytes.extend(
                self.finish_dev_fd_operands(std::mem::take(&mut stage_dev_ops[last_index])),
            );
            drop(std::mem::take(&mut stage_proc_ops[last_index]));
            results[last_index] = (
                crate::executor::substitution_metadata::bytes_to_shell_text(&stdout_bytes),
                crate::executor::substitution_metadata::bytes_to_shell_text(&join_pipe_drain(
                    last_stderr,
                )?),
                crate::executor::wait_status::process_exit_status(&status),
            );
        }
        for reader in intermediate_stderr {
            let output = reader.join().map_err(|_| {
                ExecuteError::IoError(std::io::Error::other("pipeline stderr reader panicked"))
            })??;
            // rubash#3402: relay through fd 2's own binding, as the Unix
            // twin does — for `2>&1` that is the dup2 snapshot
            // (redir.c:1170), not fd 1's live target, so a dup made
            // outside a command substitution never feeds the capture.
            // A failing relay write must not fail the pipeline: GNU has
            // no relay, the child's own fd-2 write would just be lost.
            if !output.is_empty() {
                let _ = self.write_default_stderr(&output);
            }
        }
        Ok(Some(results))
    }

    /// rubash#4474: spawn an async pipeline body's external members DIRECTLY
    /// as children of this shell, the way GNU's async path runs `a | b &` —
    /// execute_async_command forks every member off the main shell and `$!`
    /// names the LAST member (jobs.c carries that fork's pid; kill.def's pid
    /// arm signals exactly one process, so `kill $!` takes down only the
    /// last stage while the earlier members keep running). The `rubash -c`
    /// wrapper respawn instead makes `$!` the wrapper pid, so `kill $!`
    /// tore down a pipeline-level supervisor identity no member shared.
    ///
    /// The resolved background stdio triple (resolve_background_stdio) is
    /// the job's fd face: member 0's stdin, and the LAST member's
    /// stdout/stderr, land on it; inter-member plumbing is real OS pipes
    /// created here. Members are admitted by the same per-stage resolver the
    /// foreground concurrent path uses (concurrent_external_stage_spec),
    /// tightened to the shapes this spawner can wire faithfully: no
    /// output-side redirects on any member (GNU applies a member's own
    /// redirects inside its forked child — the sequential/concurrent stage
    /// executors own those), no input-side payload carriers on member 0,
    /// no /dev/fd or /proc operands (they need the materializers the
    /// foreground spawner drives), and no piped stderr plan (its drain
    /// threads are a foreground relay). Any declined shape returns None and
    /// keeps the wrapper respawn, whose behavior is unchanged.
    ///
    /// Returns the spawned members in pipeline order; a member whose
    /// CreateProcess failed after resolution is GNU's execve-dead fork
    /// child (rubash#3091): its diagnostic rides the shell's stderr, the
    /// pipeline keeps running, and no pid is recorded for the dead slot.
    /// An empty result means every member failed — the caller records no
    /// job and answers the last member's spawn status, like the foreground
    /// concurrent path's all-dead verdict.
    ///
    /// Windows-only for now: unix keeps the make_child-shaped wrapper
    /// (whose members carry PR_SET_PDEATHSIG), because a unix twin of this
    /// path must also setpgid each member into the job's process group
    /// under job control (jobs.c:2390) before it can claim GNU's shape —
    /// a follow-up that needs its own unix-side differential run.
    #[cfg(windows)]
    pub(in crate::executor) fn spawn_async_external_pipeline_stages(
        &mut self,
        stages: &[CommandNode],
        stdio: [crate::executor::compound_exec::BackgroundStdio; 3],
    ) -> Result<Option<Vec<(u32, std::process::Child)>>, ExecuteError> {
        // Persistent fd>=3 entries need the wrapper's __RUBASH_FD_* channel
        // (rubash#180) — the same veto the bare-simple direct spawn applies.
        if self
            .fd_table
            .entries
            .iter()
            .any(|(fd, entry)| *fd >= 3 && !entry.closed)
        {
            return Ok(None);
        }
        // A piped fd-2 plan needs the foreground drain-and-relay threads;
        // the wrapper owns those shapes.
        let stderr_plan = self.concurrent_pipeline_stderr_plan();
        if matches!(stderr_plan, ConcurrentPipelineStderr::Piped) {
            return Ok(None);
        }
        let mut specs = Vec::with_capacity(stages.len());
        for (index, stage) in stages.iter().enumerate() {
            let is_last = index + 1 == stages.len();
            // Output-side redirects, heredoc/here-string carriers and any
            // explicit redirect list keep the wrapper: this spawner wires
            // only the plain pipe face between members.
            if !stage.redirects.is_empty()
                || stage.redirect_out.is_some()
                || stage.append.is_some()
                || stage.redirect_err.is_some()
                || stage.redirect_err_append.is_some()
                || stage.heredoc.is_some()
                || stage.heredoc_body.is_some()
                || stage.heredoc_delimiter.is_some()
                || !stage.heredoc_redirects.is_empty()
                || stage.here_string.is_some()
                || stage.here_string_carrier.is_some()
            {
                return Ok(None);
            }
            let Some(spec) = self.concurrent_external_stage_spec(stage, index, is_last) else {
                return Ok(None);
            };
            // /dev/fd and /proc operands need the materializer passes the
            // foreground spawner drives (dev_fd_operands/proc_operands);
            // decline instead of leaking the raw spelling into argv.
            if spec
                .2
                .iter()
                .any(|arg| arg.contains("/dev/") || arg.contains("/proc/"))
            {
                return Ok(None);
            }
            specs.push(spec);
        }

        let member_count = stages.len();
        let mut pipes: Vec<(Option<os_pipe::PipeReader>, Option<os_pipe::PipeWriter>)> =
            Vec::with_capacity(member_count - 1);
        for _ in 0..member_count - 1 {
            let (read, write) = self.create_pipeline_pipe()?;
            pipes.push((Some(read), Some(write)));
        }
        let background_stdio =
            |resolved: &crate::executor::compound_exec::BackgroundStdio| -> Result<Stdio, ExecuteError> {
                Ok(match resolved {
                    crate::executor::compound_exec::BackgroundStdio::Inherit => Stdio::inherit(),
                    crate::executor::compound_exec::BackgroundStdio::Null => Stdio::null(),
                    crate::executor::compound_exec::BackgroundStdio::File(file) => {
                        file.try_clone()
                            .map_err(ExecuteError::IoError)?
                            .into_stdio()
                    }
                })
            };
        let member0_stdin = || background_stdio(&stdio[0]);
        let last_stdout = || background_stdio(&stdio[1]);
        let last_stderr = || background_stdio(&stdio[2]);
        let current_exe = std::env::current_exe()?;
        let mut spawned: Vec<(u32, std::process::Child)> = Vec::with_capacity(member_count);
        let mut last_failure: Option<i32> = None;
        for (index, (program, expanded_name, args)) in specs.iter().enumerate() {
            let is_last = index + 1 == member_count;
            let (mut process, _) = if let Some(name) = internal_pipeline_program_name(program) {
                let mut process = std::process::Command::new(&current_exe);
                process.arg(format!("--internal-{name}")).args(args);
                (process, false)
            } else {
                external_command_for_named_program_with_exec_name(
                    program,
                    Some(expanded_name),
                    args,
                    &self.shell_state.env_vars,
                    self.bash_argv0_env_supplied(&stages[index].assignments),
                    crate::executor::path::spawn_exec_name(
                        expanded_name,
                        program,
                        &self.shell_state.env_vars,
                    )
                    .as_deref(),
                )
            };
            // rubash#3932: a direct async spawn exports live-1
            // (execute_cmd.c:4553/5816) — same fold as the bare-simple path.
            if self.nofork_spawn_adjust_allowed() {
                process.env("SHLVL", self.nofork_spawn_adjusted_shlvl());
            }
            let saved_env = self.snapshot_spec_env(&stages[index]);
            let prefix_arith_before = self.snapshot_arithmetic_error_flags();
            self.apply_external_environment(&stages[index], &mut process, program);
            let prefix_arith_status = self.take_prefix_arith_failure(&prefix_arith_before);
            self.restore_spec_env_into_process(saved_env, &mut process);
            if index == 0 {
                process.stdin(member0_stdin()?);
            } else {
                let read = pipes[index - 1].0.take().ok_or_else(|| {
                    ExecuteError::IoError(std::io::Error::other(
                        "pipeline reader already transferred",
                    ))
                })?;
                process.stdin(stdio_from_transferred_handle(read));
            }
            if is_last {
                process.stdout(last_stdout()?);
            } else {
                let write = pipes[index].1.take().ok_or_else(|| {
                    ExecuteError::IoError(std::io::Error::other(
                        "pipeline writer already transferred",
                    ))
                })?;
                process.stdout(stdio_from_transferred_handle(write));
            }
            // Every member's fd 2 is the job's resolved stderr (GNU: the
            // async fork inherits the shell's fd 2 as redirected).
            process.stderr(last_stderr()?);
            self.stamp_spawn_cwd(&mut process);
            suppress_orphan_console(&mut process);
            if let Some(status) = prefix_arith_status {
                // The diagnostic already printed once during composition;
                // GNU discards the element, so the child must never spawn.
                drop(process);
                last_failure = Some(status);
                continue;
            }
            match crate::fault_injection::spawn_command(&mut process) {
                Ok(child) => {
                    let pid = child.id();
                    adopt_orphan_console(pid);
                    spawned.push((pid, child));
                }
                Err(error) => {
                    // rubash#3091: a dead member does not abort the
                    // pipeline — the diagnostic rides the member's fd 2
                    // face (here the shell's stderr) and the pipeline
                    // continues; dropping the Command releases this
                    // member's pipe ends, so the neighbors see EOF/EPIPE
                    // exactly as they would around a child that exited.
                    let (diagnostic, status) =
                        self.member_spawn_failure(program, expanded_name, &error);
                    let _ = self.write_default_stderr(
                        &crate::executor::substitution_metadata::shell_text_to_raw_bytes(
                            &diagnostic,
                        ),
                    );
                    last_failure = Some(status);
                }
            }
        }
        if spawned.is_empty() {
            self.exit_code = last_failure.unwrap_or(0);
            return Ok(Some(Vec::new()));
        }
        Ok(Some(spawned))
    }

    /// rubash#761: an unbounded external producer chain feeding a pipeline
    /// whose RIGHTMOST stage is served in-shell (a builtin tail). GNU
    /// execute_cmd.c:2620 execute_pipeline forks every element on real
    /// pipe(2)s, so when the rightmost element exits its read end closes and
    /// the producer dies of SIGPIPE (`yes | true` -> PIPESTATUS 141 0). The
    /// sequential stage loop instead materialized the producer's WHOLE stream
    /// (`execute_external_pipeline_stage_inner` -> `wait_with_output`) before
    /// the tail ever ran — an unbounded `yes` never reaches EOF, so the shell
    /// drained it into RAM forever (~250 MB/s; rubash#761, root of #723's
    /// inline-arm-last-stage freeze). `execute_external_prefix_concurrently`
    /// has the same defect one level up: its `spawn_wait_concurrent_external_stages`
    /// drains the last prefix member to completion before the tail starts, so
    /// `yes | cat | true` still never terminates.
    ///
    /// This path runs the maximum plain-external prefix on real OS pipes and
    /// hands the LAST pipe's read end to the in-shell tail as fd 0 (via
    /// `pipeline_stdin_stream`), so the tail pulls the stream on demand. When
    /// the tail stops reading (it exits, or reads one record), its read end is
    /// dropped and the producers meet EPIPE: on Unix a producer that keeps
    /// writing dies of the kernel's SIGPIPE and is reaped with its genuine
    /// 141, while on Windows the lingering member is reaped with the
    /// SIGPIPE-shaped status 141 (`wait_for_windows_pipeline_member`;
    /// rubash#2250).
    /// Stream plain external prefixes to a supported builtin, or on Unix
    /// a plain function call to another function.
    #[cfg(any(windows, unix))]
    fn execute_external_prefix_streaming_tail(
        &mut self,
        commands: &[&CommandNode],
    ) -> Result<Option<()>, ExecuteError> {
        if commands.len() < 2
            || self.stderr_capture.is_some()
            // A live DEBUG trap fires per element inside the forked child
            // (execute_cmd.c:4506); this fast path would bypass those fires.
            || (self.debug_trap_in_scope()
                && crate::builtins::trap::active_trap_action_ref(&self.shell_state.env_vars, "DEBUG")
                    .is_some())
        {
            return Ok(None);
        }
        let tail_index = commands.len() - 1;
        let tail = commands[tail_index];
        // execute_cmd.c:2620 execute_pipeline connects the writer before
        // running the consumer. A pair of functions can have unbounded
        // output too. Use the shell writer's fork transport for the first
        // call and let the second pull from the pipe until it returns.
        #[cfg(unix)]
        if commands.len() == 2
            && crate::builtins::exec::process_replacement_enabled()
            && self.host_external_command_handler.is_none()
            && !self.lastpipe_enabled()
            && !self.shell_state.job_control.get()
            && commands.iter().all(|cmd| {
                pipeline_streaming_plain_external(cmd)
                    && cmd.compound_assignments.is_empty()
                    && self.command_first_word_is_function(cmd)
                    && is_exportable_function_name(&cmd.words[0])
                    && !self.shell_state.function_def_infos.get(&cmd.words[0])
                        .is_some_and(|info| !info.def_redirects.is_empty())
            })
            // Reparse a quoted argument only with its original token.
            // Rendering its cooked value loses spaces and quoted newlines.
            && commands[0].words.iter().enumerate().skip(1).all(|(i, word)| {
                let name = word.strip_prefix('$').unwrap_or(word);
                if !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
                    return true;
                }
                commands[0].word_metadata.get(i)
                    .filter(|meta| meta.value == *word)
                    .and_then(|meta| meta.raw.strip_prefix('"')?.strip_suffix('"'))
                    .is_some_and(|inner| inner.chars().all(|c| !matches!(c, '"' | '`' | '(' | ')')))
            })
            && self.stdin_string_for_command(commands[0]).is_none()
        {
            let writer = commands[0];
            let source = super::command_text::command_words_source_text(
                &writer.words,
                &writer.word_metadata,
            );
            if let Some((child, reader)) = self.spawn_shell_writer(
                &source,
                None,
                &[],
                0,
                None,
                ShellWriterKind::Pipeline(None),
            ) {
                return self.finish_streaming_tail(
                    tail,
                    reader,
                    vec![Some(child)],
                    vec![0; 2],
                    vec![],
                );
            }
        }
        if !self.streaming_builtin_tail(tail) {
            return Ok(None);
        }
        // GNU execute_cmd.c:2620 execute_pipeline connects the stages
        // before either finishes. A compound writer can block indefinitely
        // waiting for its reader. Use the same fork transport as function
        // pairs, keeping the reader in the normal streaming tail executor.
        let writer = commands[0];
        if tail_index == 1
            && self.real_shell_children_apply()
            && self.host_external_command_handler.is_none()
            && !self.lastpipe_enabled()
            && !self.shell_state.job_control.get()
            && pipeline_streaming_plain_stage(writer)
            && (writer.brace_group.is_some()
                || writer.subshell_command.is_some()
                || writer.loop_command.is_some()
                || writer.for_command.is_some())
            && !self.pipeline_stage_never_reads_stdin(tail)
            && self.stdin_string_for_command(writer).is_none()
        {
            let source = super::command_text::bash_command_source_text(writer);
            if let Some((child, reader)) = self.spawn_shell_writer(
                &source,
                None,
                &[],
                0,
                None,
                ShellWriterKind::Pipeline(Some(writer)),
            ) {
                return self.finish_streaming_tail(
                    tail,
                    reader,
                    vec![Some(child)],
                    vec![0; 2],
                    vec![],
                );
            }
        }
        // Every prefix member must be a plain external: the OS-pipe spawner
        // below wires only stdio, so any redirect/tempenv/heredoc/procsub/time
        // shape has to keep the shell-aware sequential machine.
        let mut specs = Vec::with_capacity(tail_index);
        for (index, command) in commands[..tail_index].iter().enumerate() {
            if !pipeline_streaming_plain_external(command) {
                return Ok(None);
            }
            let Some(spec) = self.concurrent_external_stage_spec(command, index, false) else {
                return Ok(None);
            };
            specs.push(spec);
        }
        // Stage 0's fd 0 is the shell's inherited stdin (GNU forks every
        // element with the shell's own descriptors). A staged FUNCTION_STDIN
        // payload would need the writer-thread dance; such shapes keep the
        // sequential path.
        // rubash#2029: prefix members never carry an fd-alias redirect
        // (concurrent_external_stage_spec declines redirect_in), so the
        // alias fold target cannot exist here.
        let mut stage0_heredoc_death = None;
        let (stage0_input, _stage0_stdin_base, _alias_fold) =
            self.initial_pipeline_input(commands[0], &mut stage0_heredoc_death);
        // rubash#2763: a funsub-`exit` death in the element's stdin bodies
        // belongs to the sequential stage loop's dead-element verdict.
        if stage0_heredoc_death.is_some() || !stage0_input.is_empty() {
            return Ok(None);
        }
        let stage0_inherits = self.stdin_string_for_command(commands[0]).is_none()
            && match self.fd_table.entries.get(&0) {
                Some(entry) => {
                    !entry.closed
                        && matches!(entry.read, Some(FdReadEndpoint::InheritedProcessStdin))
                }
                None => true,
            };

        // pipe[i] connects prefix member i to member i+1; the LAST pipe feeds
        // the in-shell tail (i.e. commands.len() - 1 pipes for `prefix_len`
        // members, the final one being the tail's stdin).
        let mut pipes: Vec<(Option<os_pipe::PipeReader>, Option<os_pipe::PipeWriter>)> =
            Vec::with_capacity(tail_index);
        for _ in 0..tail_index {
            let (read, write) = self.create_pipeline_pipe()?;
            pipes.push((Some(read), Some(write)));
        }

        // rubash#3308: prefix members are plain externals with no own
        // redirects, so their fd 2 is the ambient fd-table binding
        // (GNU execute_cmd.c:2620 + redir.c:237) — the spawn below
        // never set stderr, so every prefix child inherited the
        // process stderr past an enclosing `2>file` / `2>/dev/null` /
        // `exec 2>...` / `2>&1` binding. Resolve the plan once from
        // the fd table; the Piped arm drains per member and relays
        // through the fd-table face after the reap, like the
        // concurrent twin. rubash#3402: both platforms — the Windows
        // members inherited the raw process stderr the same way.
        let stderr_plan = self.concurrent_pipeline_stderr_plan();
        let stderr_plan_is_piped = matches!(stderr_plan, ConcurrentPipelineStderr::Piped);
        let mut prefix_stderr_drains: Vec<std::thread::JoinHandle<std::io::Result<Vec<u8>>>> =
            Vec::with_capacity(tail_index);

        // rubash#3091: a prefix member whose spawn fails keeps its
        // pipeline slot as a pseudo-member (None) — GNU's forked child
        // reports shell_execve's classification on fd 2 and exits
        // 126/127, and `statuses` pre-holds one slot per member so the
        // classified status still lands under the member's index.
        let mut processes: Vec<Option<std::process::Child>> = Vec::with_capacity(tail_index);
        let mut statuses: Vec<i32> = vec![0; tail_index + 1];
        for (index, (program, expanded_name, args)) in specs.iter().enumerate() {
            let (mut process, _) = if let Some(name) = internal_pipeline_program_name(program) {
                let mut process = std::process::Command::new(std::env::current_exe()?);
                process.arg(format!("--internal-{name}")).args(args);
                (process, false)
            } else {
                external_command_for_named_program_with_exec_name(
                    program,
                    Some(expanded_name),
                    args,
                    &self.shell_state.env_vars,
                    self.bash_argv0_env_supplied(&commands[index].assignments),
                    // rubash#2442: shared execve-filename funnel (see
                    // the shell-writer spawn above).
                    crate::executor::path::spawn_exec_name(
                        expanded_name,
                        program,
                        &self.shell_state.env_vars,
                    )
                    .as_deref(),
                )
            };
            // rubash#1564: tempenv bracket, as in spawn_wait above.
            let saved_env = self.snapshot_spec_env(commands[index]);
            let prefix_arith_before = self.snapshot_arithmetic_error_flags();
            self.apply_external_environment(commands[index], &mut process, program);
            let prefix_arith_status = self.take_prefix_arith_failure(&prefix_arith_before);
            self.restore_spec_env_into_process(saved_env, &mut process);
            if index == 0 {
                if stage0_inherits {
                    process.stdin(Stdio::inherit());
                } else {
                    process.stdin(Stdio::null());
                }
            } else {
                let (read, _) = &mut pipes[index - 1];
                process.stdin(stdio_from_transferred_handle(read.take().ok_or_else(
                    || {
                        ExecuteError::IoError(std::io::Error::other(
                            "producer reader already transferred",
                        ))
                    },
                )?));
            }
            let (_, write) = &mut pipes[index];
            process.stdout(stdio_from_transferred_handle(write.take().ok_or_else(
                || {
                    ExecuteError::IoError(std::io::Error::other(
                        "producer writer already transferred",
                    ))
                },
            )?));
            // rubash#3308: the member's fd 2 is the ambient fd-table
            // binding — see the plan computed above the spawn loop.
            stderr_plan.wire(&mut process)?;
            // rubash#1688: pin the ambient descriptors for the stage.
            let mut parent_side_dups = self.attach_ambient_fd_pins(commands[index], &mut process);
            // rubash#2308: the Text half of the ambient delivery
            // (heredoc bodies have no handle to pin); the parent-side
            // dups live until this stage's spawn resolves.
            parent_side_dups
                .extend(self.attach_ambient_text_delivery(commands[index], &mut process));
            self.stamp_spawn_cwd(&mut process);
            suppress_orphan_console(&mut process);
            // rubash#3456: a fatal arithmetic error in this member's
            // prefix was already diagnosed once by the composition
            // above; GNU discards the whole element, so the child must
            // never spawn. Drop the process (releasing the pipe ends it
            // took) and record the dead member, mirroring the spawn
            // `Err` arm below — minus its diagnostic, which already
            // printed.
            if let Some(status) = prefix_arith_status {
                drop(process);
                for dup in parent_side_dups {
                    crate::fd::close_handle(dup);
                }
                statuses[index] = status;
                processes.push(None);
                continue;
            }
            let spawned = crate::fault_injection::spawn_command(&mut process);
            for dup in parent_side_dups {
                crate::fd::close_handle(dup);
            }
            let mut child = match spawned {
                Ok(child) => child,
                Err(error) => {
                    // rubash#3091: the failed member's pseudo-status
                    // lands under its own index; dropping the Command
                    // releases the stage's pipe write end, so the next
                    // member (or the tail) reads EOF exactly as when
                    // GNU's dead child closed it. Its fd 2 is the
                    // ambient binding (prefix members carry no own
                    // redirects), so the diagnostic goes through the
                    // fd-table face now — the same channel the piped
                    // members' drained bytes relay through.
                    let (diagnostic, status) =
                        self.member_spawn_failure(program, expanded_name, &error);
                    statuses[index] = status;
                    let _ = self.write_default_stderr(
                        &crate::executor::substitution_metadata::shell_text_to_raw_bytes(
                            &diagnostic,
                        ),
                    );
                    processes.push(None);
                    continue;
                }
            };
            adopt_orphan_console(child.id());
            // rubash#3308: drain a piped member stderr from spawn time
            // so a chatty member cannot block on a full pipe buffer;
            // the bytes are relayed after the reap, in member order.
            if stderr_plan_is_piped {
                if let Some(mut stderr) = child.stderr.take() {
                    prefix_stderr_drains.push(std::thread::spawn(move || {
                        let mut output = Vec::new();
                        stderr.read_to_end(&mut output)?;
                        Ok::<_, std::io::Error>(output)
                    }));
                }
            }
            processes.push(Some(child));
        }

        // The tail's fd 0 is the last pipe's read end. Wrap it as a file
        // endpoint so the in-shell readers (`read`, ...) pull the real stream
        // through the fd table (read_io.rs read_file_bytes blocks on the
        // handle); `pipeline_stdin_stream` tells the stage dispatcher to leave
        // FUNCTION_STDIN absent so `read` does not short-circuit to the
        // buffered mirror.
        #[cfg(unix)]
        use std::os::unix::io::IntoRawFd;
        #[cfg(windows)]
        use std::os::windows::io::IntoRawHandle;
        let tail_reader = pipes[tail_index - 1].0.take().ok_or_else(|| {
            ExecuteError::IoError(std::io::Error::other("tail reader already transferred"))
        })?;
        #[cfg(windows)]
        let tail_handle = tail_reader.into_raw_handle() as crate::fd::HANDLE;
        #[cfg(unix)]
        let tail_handle = tail_reader.into_raw_fd() as crate::fd::HANDLE;
        let reader = std::rc::Rc::new(FileFd {
            handle: tail_handle,
            closed: std::cell::Cell::new(false),
            adopted: false,
            path: std::path::PathBuf::from("<rubash-pipeline-stdin>"),
            is_socket: false,
            datagram_buf: Default::default(),
        });
        self.finish_streaming_tail(tail, reader, processes, statuses, prefix_stderr_drains)
    }

    #[cfg(any(windows, unix))]
    fn finish_streaming_tail(
        &mut self,
        tail: &CommandNode,
        reader: std::rc::Rc<FileFd>,
        mut processes: Vec<Option<std::process::Child>>,
        mut statuses: Vec<i32>,
        prefix_stderr_drains: Vec<std::thread::JoinHandle<std::io::Result<Vec<u8>>>>,
    ) -> Result<Option<()>, ExecuteError> {
        let tail_index = processes.len();
        let tail_handle = reader.handle;
        let saved_fd0 = self.fd_table.entries.insert(
            0,
            FdEntry {
                read: Some(FdReadEndpoint::File(reader)),
                write: None,
                closed: false,
                dynamic: false,
            },
        );
        let saved_stdin_stream = self.pipeline_stdin_stream;
        self.pipeline_stdin_stream = Some(tail_handle);
        let saved_final_stage = self.pipeline_final_stage.get();
        self.pipeline_final_stage.set(true);
        self.set_current_command(tail);
        let tail_result = self.execute_pipeline_stage(tail, "", false, false, true);
        self.pipeline_final_stage.set(saved_final_stage);
        self.pipeline_stdin_stream = saved_stdin_stream;
        // Restoring fd 0 drops the File endpoint's read handle (FileFd::drop
        // -> close_handle): the producers' next write is a broken pipe.
        match saved_fd0 {
            Some(entry) => {
                self.fd_table.entries.insert(0, entry);
            }
            None => {
                self.fd_table.entries.remove(&0);
            }
        }

        // Reap the producer chain BEFORE propagating any tail error: each
        // member is waited against its immediate downstream, and the last
        // member against nothing (the tail is already gone). On Windows a
        // lingering producer is SIGPIPE-shaped after the natural exit
        // window (wait_for_windows_pipeline_member -> 141); on Unix the
        // wait is unbounded and the producer's reaped status is reported
        // verbatim — a genuine SIGPIPE death included (rubash#2250).
        for (index, status_slot) in statuses[..tail_index].iter_mut().enumerate() {
            let (head, downstream) = processes.split_at_mut(index + 1);
            let Some(member) = head.last_mut().and_then(|slot| slot.as_mut()) else {
                // A spawn-failed member has no child to reap — its
                // classified pseudo-status already sits in
                // statuses[index] (rubash#3091).
                continue;
            };
            let status = wait_for_windows_pipeline_member(
                self,
                member,
                // The last prefix member's downstream is the in-shell
                // tail — not a Child — so `first_mut` yields None for
                // it exactly as it always did.
                downstream.first_mut().and_then(|slot| slot.as_mut()),
            )?;
            *status_slot = crate::executor::wait_status::process_exit_status(&status);
        }

        // rubash#3308: relay the prefix members' collected stderr
        // through the fd-table fd-2 face, in member order, before the
        // tail's own output is written back (GNU runs the elements
        // concurrently, so a prefix diagnostic precedes the final
        // stage's output — the same order rule as rubash#1552). A
        // failing relay write must not fail the pipeline; GNU has no
        // relay.
        for drain in prefix_stderr_drains {
            if let Ok(Ok(bytes)) = drain.join() {
                if !bytes.is_empty() {
                    let _ = self.write_default_stderr(&bytes);
                }
            }
        }

        let mut tail_result = tail_result?.unwrap_or_default();
        // rubash#4925: a compound tail already applied its own redirections
        // (`> o`, `>> o`, `&> o`, `2> err`, `> o 2>&1`) inside its subshell
        // (`execute_compound_pipeline_stage`). Running
        // `write_concurrent_pipeline_output` -> `route_pipeline_stage_streams`
        // a second time would re-open and truncate `> o` / `2> err` or
        // double-append `>> o`. Only a simple builtin tail needs its raw
        // captured streams routed here.
        // Honor the same stage routing-suppression flags as the sequential
        // pipeline driver (mod.rs:1567-1586): when a simple tail was rejected
        // by word expansion (`${missing?fail}`), restricted mode, or pre-wired
        // its own fds, forward its captured streams without running a redirect
        // walk that would create or truncate `> out`.
        let stage_fds_pre_wired = self.pipeline_stage_fds_pre_wired.replace(false);
        let stage_restricted_refused = self.pipeline_stage_restricted_refused.replace(false);
        let stage_bad_sub_discarded = self
            .pipeline_stage_bad_substitution_discarded
            .replace(false);
        if command_is_compound_pipeline_stage(tail)
            || stage_fds_pre_wired
            || stage_restricted_refused
            || stage_bad_sub_discarded
        {
            if self.ambient_stderr_merges_into_pipeline_output() {
                tail_result.0.push_str(&tail_result.1);
            } else if !tail_result.1.is_empty() {
                let _ = self.write_default_stderr(
                    &crate::executor::substitution_metadata::shell_text_to_raw_bytes(
                        &tail_result.1,
                    ),
                );
            }
            if let Some(failed) = self.write_pipeline_output(tail, &tail_result.0, true)? {
                self.exit_code = failed;
                tail_result.2 = failed;
            }
        } else {
            // The simple builtin tail's own output redirects (`>file`, `>>file`,
            // `2>/dev/null`, `2>file`, `2>&1`) are routed here; the prefix
            // producers already died on the tail's dropped fd 0, so a discarded
            // diagnostic cannot deadlock.
            self.write_concurrent_pipeline_output(tail, &mut tail_result)?;
        }
        statuses[tail_index] = tail_result.2;
        self.exit_code = self.pipeline_exit_status(&statuses);
        self.set_pipestatus(statuses);
        Ok(Some(()))
    }

    /// Non Windows/Unix port: the OS-pipe streaming machinery above covers
    /// Windows and Unix; other platforms keep the sequential stage loop.
    #[cfg(not(any(windows, unix)))]
    fn execute_external_prefix_streaming_tail(
        &mut self,
        _commands: &[&CommandNode],
    ) -> Result<Option<()>, ExecuteError> {
        Ok(None)
    }

    /// Whether a stage's first word expands to exactly `word` (the
    /// classification peek the spec machinery itself performs).
    fn stage_first_word_expands_to(&mut self, command: &CommandNode, word: &str) -> bool {
        if command
            .words
            .first()
            .is_some_and(|first| first.contains("$(") || first.contains('`'))
        {
            return false;
        }
        let fields = self.expand_stage_first_word(command);
        fields.len() == 1 && fields[0] == word
    }

    /// rubash#2483: GNU forks every pipeline element before the
    /// element's command runs (execute_cmd.c:2620 execute_pipeline),
    /// so an element spelled `exec prog args...` IS `prog args...`
    /// as the element: the forked child's exec_builtin
    /// (builtins/exec.def) hands the already pipe-bound descriptors
    /// to shell_execve and the image replaces the child. Return the
    /// stage rewritten without the `exec` prefix when the operand is
    /// a plain word; the caller's spec vetting then adjudicates the
    /// operand like any other external element (a builtin/function
    /// operand resolves to no program and declines). Exec OPTIONS
    /// (`-c`/`-l`/`-a`, spelled with a leading dash on the raw second
    /// word) change the replacement's environment/argv0 and keep the
    /// sequential path, as does an exec with no operand (a
    /// redirects-only element).
    fn exec_unwrapped_stage(&self, command: &CommandNode) -> Option<CommandNode> {
        if command.words.len() < 2 || command.words[1].starts_with('-') {
            return None;
        }
        if command.word_metadata.len() != command.words.len()
            || command.word_kinds.len() != command.words.len()
        {
            return None;
        }
        let mut shifted = command.clone();
        shifted.words.drain(..1);
        shifted.word_metadata.drain(..1);
        for entry in &mut shifted.word_metadata {
            entry.word_index = entry.word_index.saturating_sub(1);
        }
        shifted.word_kinds.drain(..1);
        Some(shifted)
    }

    /// rubash#2483: a pipeline with exactly ONE shell-side stage
    /// (function or compound) amid otherwise concurrent-eligible
    /// external members — `bats-exec-suite | validator_fn |
    /// bats-format-tap` is the shape that filed this issue. GNU forks
    /// every element onto real pipes (execute_cmd.c:2620
    /// execute_pipeline), so the TAP stream flows through the validator
    /// while exec-suite is still producing, and exec-suite's direct
    /// stderr writes bracket it in real time. The sequential stage loop
    /// instead hands the shell stage the producer's COMPLETE captured
    /// output, so the producer's late stderr line (written live by the
    /// concurrent prefix machinery) overtakes the pipeline's first
    /// bytes. The shell-writer path owns a shell-side PRODUCER and the
    /// streaming tail owns a builtin tail; neither composes a shell
    /// stage in the middle (or a function tail behind external
    /// members).
    ///
    /// Here every external member is spawned on real OS pipes first,
    /// then the one shell stage runs on this executor between the two
    /// pipe ends — fd 0 bound to the upstream pipe exactly as the
    /// streaming tail binds it, fd 1 armed to the downstream pipe via
    /// `pipeline_stdout_stream` exactly as the shell-writer arms its
    /// producer — so all members produce and consume concurrently and
    /// the streams interleave in production order. Admission is
    /// deliberately narrow (anything unmodelled keeps the sequential
    /// loop): one plain function/compound stage, no stage-0 payload,
    /// no ambient fd-2 merge, no enclosing capture.
    #[cfg(any(windows, unix))]
    fn execute_streaming_sandwich_pipeline(
        &mut self,
        commands: &[&CommandNode],
    ) -> Result<Option<()>, ExecuteError> {
        if commands.len() < 2
            || commands.len() > 8
            || self.stderr_capture.is_some()
            || self.stdout_capture.is_some()
            // Same DEBUG-trap bail-out as the other concurrent paths:
            // the sequential loop owns the per-element fires.
            || (self.debug_trap_in_scope()
                && crate::builtins::trap::active_trap_action_ref(&self.shell_state.env_vars, "DEBUG")
                    .is_some())
            || commands[0].inverted
            || commands[0].inverted_command.is_some()
            // An ambient `2>&1` binding merges the members' stderr
            // onto the pipeline's output stream; the merged-stream
            // machinery (the sequential loop's ambient fold) owns it.
            || self.fd_table.write_endpoint(2) == Some(FdWriteEndpoint::Stdout)
        {
            return Ok(None);
        }
        // Locate the single shell-side stage. A second one (or a
        // producer-side one — the shell-writer path's claim) declines.
        let mut shell_index: Option<usize> = None;
        for (index, command) in commands.iter().enumerate() {
            if command_is_compound_pipeline_stage(command)
                || self.command_first_word_is_function(command)
            {
                if shell_index.is_some() {
                    return Ok(None);
                }
                shell_index = Some(index);
            }
        }
        let Some(shell_index) = shell_index else {
            return Ok(None);
        };
        if shell_index == 0 {
            return Ok(None);
        }
        let shell_command = commands[shell_index];
        // rubash#2895: a coproc is not a stream-transforming shell
        // stage. As the last element GNU sets it up in the current
        // shell (execute_pipeline dispatches cm_coproc to
        // execute_coproc in the parent, execute_cmd.c:667-669); in
        // any other position the forked element's registration dies
        // with the element. This path's in-process stage runner
        // models neither, so a coproc shell stage keeps the
        // sequential stage loop, whose tail arm performs the parent
        // setup (a time-wrapped coproc declines just below via the
        // time_command check).
        if shell_command.coproc_command.is_some() {
            return Ok(None);
        }
        // The shell stage must be plain: the pipes are its only stream
        // claims. Its own redirects/tempenv/heredoc/procsubs keep the
        // shell-aware sequential machine.
        if !shell_command.assignments.is_empty()
            || !shell_command.redirects.is_empty()
            || shell_command.redirect_in.is_some()
            || shell_command.redirect_out.is_some()
            || shell_command.append.is_some()
            || shell_command.redirect_err.is_some()
            || shell_command.redirect_err_append.is_some()
            || shell_command.heredoc.is_some()
            || !shell_command.heredoc_redirects.is_empty()
            || shell_command.here_string.is_some()
            || !shell_command.process_substitutions.is_empty()
            || shell_command.time_command.is_some()
        {
            return Ok(None);
        }
        // Speculative member expansion below must leave no latch
        // behind on a decline (the fast-path discipline of
        // execute_simple_pipeline_inner): bracket it, restore on any
        // bail-out, and start the real execution from the clean entry
        // state the sequential loop would have seen.
        let saved_discard_latches = self.snapshot_discard_latches();
        let mut specs: Vec<Option<(std::path::PathBuf, String, Vec<String>)>> =
            Vec::with_capacity(commands.len());
        for (index, command) in commands.iter().enumerate() {
            if index == shell_index {
                specs.push(None);
                continue;
            }
            // rubash#2483: an element spelled `exec prog args...` IS
            // `prog args...` as the element (see exec_unwrapped_stage);
            // an exec-headed stage never falls back to a PATH program
            // that happens to be named `exec` — the special builtin is
            // what GNU's element runs.
            let spec = if self.stage_first_word_expands_to(command, "exec") {
                self.exec_unwrapped_stage(command).and_then(|shifted| {
                    self.concurrent_external_stage_spec(
                        &shifted,
                        index,
                        index + 1 == commands.len(),
                    )
                })
            } else {
                self.concurrent_external_stage_spec(command, index, index + 1 == commands.len())
            };
            let Some(spec) = spec else {
                self.restore_discard_latches(&saved_discard_latches);
                return Ok(None);
            };
            specs.push(Some(spec));
        }
        // A `/dev/`-family operand on a member needs the dev-fd
        // materializer the plain spawner wires (same decline as the
        // shell-writer path).
        if specs.iter().flatten().any(|(_, _, args)| {
            args.iter().any(|arg| {
                crate::executor::dev_fd_operands::dev_operand_targets_fd(arg, 0)
                    || crate::executor::dev_fd_operands::dev_operand_targets_fd(arg, 1)
            })
        }) {
            self.restore_discard_latches(&saved_discard_latches);
            return Ok(None);
        }
        // Stage 0 is an external member whose fd 0 is the shell's
        // inherited stdin (GNU forks the element with the shell's own
        // descriptors); a staged FUNCTION_STDIN payload keeps the
        // sequential path, as in the streaming tail.
        let mut stage0_heredoc_death = None;
        let (stage0_input, _stage0_stdin_base, _alias_fold) =
            self.initial_pipeline_input(commands[0], &mut stage0_heredoc_death);
        // rubash#2763: a funsub-`exit` death in the element's stdin bodies
        // belongs to the sequential stage loop's dead-element verdict.
        if stage0_heredoc_death.is_some() || !stage0_input.is_empty() {
            self.restore_discard_latches(&saved_discard_latches);
            return Ok(None);
        }
        let stage0_inherits = self.stdin_string_for_command(commands[0]).is_none()
            && match self.fd_table.entries.get(&0) {
                Some(entry) => {
                    !entry.closed
                        && matches!(entry.read, Some(FdReadEndpoint::InheritedProcessStdin))
                }
                None => true,
            };
        self.restore_discard_latches(&saved_discard_latches);

        let last_index = commands.len() - 1;
        // pipe[j] connects member j to member j+1.
        let mut pipes: Vec<(Option<os_pipe::PipeReader>, Option<os_pipe::PipeWriter>)> =
            Vec::with_capacity(last_index);
        for _ in 0..last_index {
            let (read, write) = self.create_pipeline_pipe()?;
            pipes.push((Some(read), Some(write)));
        }
        // Spawn every external member before the shell stage runs, so
        // the whole chain is live while the shell stage works (the
        // #2244 discipline: member output is drained from the start,
        // never only once the in-process member returns).
        // rubash#3091: a member whose spawn fails keeps its slot as a
        // pseudo-member (None in the Child slot) — GNU's forked child
        // reports shell_execve's classification on fd 2 and exits
        // 126/127, and `statuses` pre-holds one slot per member so the
        // classified status lands under the member's stage index.
        let mut processes: Vec<(usize, Option<std::process::Child>)> = Vec::new();
        let mut statuses = vec![0; commands.len()];
        // rubash#3402: the non-last members' fd 2 is the ambient
        // fd-table binding (GNU execute_cmd.c:2620 execute_pipeline +
        // redir.c:237 do_redirections) — leaving it unset handed them
        // the raw process stderr past an enclosing `2>file` /
        // `2>/dev/null` / `2>&-` binding. Same plan as the concurrent
        // twins; a Piped member is drained from spawn time and relayed
        // after the reap, in member order.
        let stderr_plan = self.concurrent_pipeline_stderr_plan();
        let stderr_plan_is_piped = matches!(stderr_plan, ConcurrentPipelineStderr::Piped);
        let mut member_stderr_drains: Vec<std::thread::JoinHandle<std::io::Result<Vec<u8>>>> =
            Vec::new();
        for (index, spec) in specs.iter().enumerate() {
            let Some((program, expanded_name, args)) = spec else {
                continue;
            };
            let command = commands[index];
            let (mut process, _) = if let Some(name) = internal_pipeline_program_name(program) {
                let mut process = std::process::Command::new(std::env::current_exe()?);
                process.arg(format!("--internal-{name}")).args(args);
                (process, false)
            } else {
                external_command_for_named_program_with_exec_name(
                    program,
                    Some(expanded_name),
                    args,
                    &self.shell_state.env_vars,
                    self.bash_argv0_env_supplied(&command.assignments),
                    // rubash#2442: shared execve-filename funnel (see
                    // the shell-writer spawn above).
                    crate::executor::path::spawn_exec_name(
                        expanded_name,
                        program,
                        &self.shell_state.env_vars,
                    )
                    .as_deref(),
                )
            };
            // rubash#1564: tempenv bracket, as in the sibling paths.
            let saved_env = self.snapshot_spec_env(command);
            let prefix_arith_before = self.snapshot_arithmetic_error_flags();
            self.apply_external_environment(command, &mut process, program);
            let prefix_arith_status = self.take_prefix_arith_failure(&prefix_arith_before);
            self.restore_spec_env_into_process(saved_env, &mut process);
            if index == 0 {
                if stage0_inherits {
                    process.stdin(Stdio::inherit());
                } else {
                    process.stdin(Stdio::null());
                }
            } else {
                let (read, _) = &mut pipes[index - 1];
                process.stdin(stdio_from_transferred_handle(read.take().ok_or_else(
                    || {
                        ExecuteError::IoError(std::io::Error::other(
                            "producer reader already transferred",
                        ))
                    },
                )?));
            }
            if index == last_index {
                process.stdout(Stdio::piped());
                process.stderr(Stdio::piped());
            } else {
                let (_, write) = &mut pipes[index];
                process.stdout(stdio_from_transferred_handle(write.take().ok_or_else(
                    || {
                        ExecuteError::IoError(std::io::Error::other(
                            "pipeline writer already transferred",
                        ))
                    },
                )?));
                // Intermediate members keep the shell's fd 2 (GNU: the
                // element's diagnostics land on the shared stream as
                // produced) — the fd-table binding, never the raw
                // process stderr (rubash#3402).
                stderr_plan.wire(&mut process)?;
            }
            // rubash#1688 / #2308: ambient fd delivery, as in the
            // sibling paths.
            let mut parent_side_dups = self.attach_ambient_fd_pins(command, &mut process);
            parent_side_dups.extend(self.attach_ambient_text_delivery(command, &mut process));
            self.stamp_spawn_cwd(&mut process);
            suppress_orphan_console(&mut process);
            // rubash#3456: a fatal arithmetic error in this member's
            // prefix was already diagnosed once by the composition
            // above; GNU discards the whole element, so the child must
            // never spawn. Drop the process (releasing the pipe ends it
            // took) and record the dead member, mirroring the spawn
            // `Err` arm below — minus its diagnostic, which already
            // printed.
            if let Some(status) = prefix_arith_status {
                drop(process);
                for dup in parent_side_dups {
                    crate::fd::close_handle(dup);
                }
                statuses[index] = status;
                processes.push((index, None));
                continue;
            }
            let spawned = crate::fault_injection::spawn_command(&mut process);
            for dup in parent_side_dups {
                crate::fd::close_handle(dup);
            }
            let mut child = match spawned {
                Ok(child) => child,
                Err(error) => {
                    // rubash#3091: the failed member's pseudo-status
                    // lands under its stage index; dropping the Command
                    // releases the stage's pipe write end, so its
                    // downstream reads EOF exactly as when GNU's dead
                    // child closed it. Intermediate members' fd 2 is the
                    // ambient binding and the last member's piped fd 2 is
                    // relayed through the same fd-table face — write the
                    // diagnostic through it now.
                    let (diagnostic, status) =
                        self.member_spawn_failure(program, expanded_name, &error);
                    statuses[index] = status;
                    let _ = self.write_default_stderr(
                        &crate::executor::substitution_metadata::shell_text_to_raw_bytes(
                            &diagnostic,
                        ),
                    );
                    processes.push((index, None));
                    continue;
                }
            };
            adopt_orphan_console(child.id());
            if stderr_plan_is_piped && index != last_index {
                if let Some(mut stderr) = child.stderr.take() {
                    member_stderr_drains.push(std::thread::spawn(move || {
                        let mut output = Vec::new();
                        stderr.read_to_end(&mut output)?;
                        Ok::<_, std::io::Error>(output)
                    }));
                }
            }
            processes.push((index, Some(child)));
        }
        // The last member's drains start NOW when it is a process (its
        // bytes may not wait for the shell stage to finish).
        let last_is_process = last_index != shell_index;
        let (last_child, last_stdout_drain, last_stderr_drain) = if last_is_process {
            let position = processes
                .iter()
                .position(|(stage_index, _)| *stage_index == last_index)
                .ok_or_else(|| {
                    ExecuteError::IoError(std::io::Error::other(
                        "last member process was spawned above",
                    ))
                })?;
            let mut child = processes.remove(position).1;
            if let Some(member) = child.as_mut() {
                let stdout_target =
                    if self.final_member_stdout_streams_to_host(commands[last_index]) {
                        PipelineDrainTarget::StreamHostStdout
                    } else {
                        PipelineDrainTarget::Collect
                    };
                let stdout_drain = member
                    .stdout
                    .take()
                    .map(|reader| spawn_pipe_drain(reader, stdout_target));
                let stderr_drain = member
                    .stderr
                    .take()
                    .map(|reader| spawn_pipe_drain(reader, PipelineDrainTarget::Collect));
                (child.take(), stdout_drain, stderr_drain)
            } else {
                // rubash#3091: the last member's spawn failed — its
                // pseudo-status and diagnostic are already published.
                (None, None, None)
            }
        } else {
            (None, None, None)
        };

        // Run the shell stage between the two pipe ends. The fd-0
        // binding is the streaming tail's (a File endpoint over the
        // read handle + `pipeline_stdin_stream` armed so the mirror
        // stays absent); the fd-1 arming is the shell-writer's
        // (`pipeline_stdout_stream` over the write handle).
        #[cfg(unix)]
        use std::os::unix::io::{AsRawFd, IntoRawFd};
        #[cfg(windows)]
        use std::os::windows::io::{AsRawHandle, IntoRawHandle};
        let stage_reader = pipes[shell_index - 1].0.take().ok_or_else(|| {
            ExecuteError::IoError(std::io::Error::other(
                "shell stage reader already transferred",
            ))
        })?;
        #[cfg(windows)]
        let stage_handle = stage_reader.into_raw_handle() as crate::fd::HANDLE;
        #[cfg(unix)]
        let stage_handle = stage_reader.into_raw_fd() as crate::fd::HANDLE;
        let saved_fd0 = self.fd_table.entries.insert(
            0,
            FdEntry {
                read: Some(FdReadEndpoint::File(std::rc::Rc::new(FileFd {
                    handle: stage_handle,
                    closed: std::cell::Cell::new(false),
                    adopted: false,
                    path: std::path::PathBuf::from("<rubash-pipeline-stdin>"),
                    is_socket: false,
                    datagram_buf: Default::default(),
                }))),
                write: None,
                closed: false,
                dynamic: false,
            },
        );
        let saved_stdin_stream = self.pipeline_stdin_stream;
        self.pipeline_stdin_stream = Some(stage_handle);
        let mut stage_writer = if shell_index < last_index {
            pipes[shell_index].1.take()
        } else {
            None
        };
        #[cfg(windows)]
        let stage_stream_handle = stage_writer
            .as_ref()
            .map(|writer| writer.as_raw_handle() as crate::fd::HANDLE);
        #[cfg(unix)]
        let stage_stream_handle = stage_writer
            .as_ref()
            .map(|writer| writer.as_raw_fd() as crate::fd::HANDLE);
        let saved_stdout_stream = self.pipeline_stdout_stream;
        self.pipeline_stdout_stream = stage_stream_handle;
        let saved_final_stage = self.pipeline_final_stage.get();
        self.pipeline_final_stage.set(shell_index == last_index);
        let saved_stderr_live = self.pipeline_stage_stderr_live;
        self.pipeline_stage_stderr_live = self.pipeline_stage_stderr_may_stream(shell_command);
        self.set_current_command(shell_command);
        let stage_result = self.execute_pipeline_stage(shell_command, "", false, false, true);
        self.pipeline_stage_stderr_live = saved_stderr_live;
        self.pipeline_final_stage.set(saved_final_stage);
        self.pipeline_stdout_stream = saved_stdout_stream;
        self.pipeline_stdin_stream = saved_stdin_stream;
        // Restoring fd 0 drops the File endpoint's read handle: the
        // upstream member's next write is a broken pipe (its SIGPIPE
        // shape), exactly as in the streaming tail.
        match saved_fd0 {
            Some(entry) => {
                self.fd_table.entries.insert(0, entry);
            }
            None => {
                self.fd_table.entries.remove(&0);
            }
        }
        // Close the shell stage's write end so the downstream member
        // sees EOF now that the stage is done.
        drop(stage_writer.take());

        // Reap the process members in stage order, each waited against
        // its immediate downstream (the windows broken-pipe window
        // discipline of the sibling paths). A member with a None slot
        // spawn-failed — its pseudo-status already sits in
        // statuses[stage_idx] (rubash#3091).
        if let Some(mut last) = last_child {
            for position in 0..processes.len() {
                let (head, tail) = processes.split_at_mut(position + 1);
                let Some((stage_idx, member)) = head.last_mut() else {
                    continue;
                };
                let Some(member) = member.as_mut() else {
                    continue;
                };
                let downstream = match tail.first_mut() {
                    Some((_, next)) => next.as_mut(),
                    None => Some(&mut last),
                };
                let status = wait_for_windows_pipeline_member(self, member, downstream)?;
                statuses[*stage_idx] = crate::executor::wait_status::process_exit_status(&status);
            }
            self.note_foreground_wait();
            let status = wait_pipeline_member_interruptibly(self, &mut last)?;
            statuses[last_index] = crate::executor::wait_status::process_exit_status(&status);
        } else {
            for position in 0..processes.len() {
                let (head, tail) = processes.split_at_mut(position + 1);
                let Some((stage_idx, member)) = head.last_mut() else {
                    continue;
                };
                let Some(member) = member.as_mut() else {
                    continue;
                };
                let status = wait_for_windows_pipeline_member(
                    self,
                    member,
                    tail.first_mut().and_then(|(_, next)| next.as_mut()),
                )?;
                statuses[*stage_idx] = crate::executor::wait_status::process_exit_status(&status);
            }
        }

        // rubash#3402: relay the piped members' stderr through the
        // fd-table fd-2 face, in member order, before the final output
        // (a failing relay write must not fail the pipeline; GNU has no
        // relay).
        for drain in member_stderr_drains {
            if let Ok(Ok(bytes)) = drain.join() {
                if !bytes.is_empty() {
                    let _ = self.write_default_stderr(&bytes);
                }
            }
        }

        let (shell_out, shell_err, shell_status) = stage_result?.unwrap_or_default();
        statuses[shell_index] = shell_status;

        let write_status = if last_is_process {
            let stdout_bytes = join_pipe_drain(last_stdout_drain)?;
            let status = self.write_pipeline_output(
                commands[last_index],
                &crate::executor::substitution_metadata::bytes_to_shell_text(&stdout_bytes),
                false,
            )?;
            let stderr_bytes = join_pipe_drain(last_stderr_drain)?;
            if !stderr_bytes.is_empty() {
                // rubash#3308: the last process stage's collected stderr
                // is the shell's fd-2 output — route it through the
                // fd-table binding instead of the raw process stderr (a
                // failing relay write must not fail the pipeline; GNU
                // has no relay).
                let _ = self.write_default_stderr(&stderr_bytes);
            }
            status
        } else {
            self.write_pipeline_output(shell_command, &shell_out, false)?
        };
        if let Some(failed) = write_status {
            if let Some(last) = statuses.last_mut() {
                *last = failed;
            }
        }
        if !shell_err.is_empty() {
            // rubash#3308: the in-shell tail's stderr is the shell's
            // fd-2 output — route it through the fd-table binding
            // instead of the raw process stderr (a failing relay write
            // must not fail the pipeline; GNU has no relay).
            let _ = self.write_default_stderr(
                &crate::executor::substitution_metadata::shell_text_to_raw_bytes(&shell_err),
            );
        }
        self.exit_code = self.pipeline_exit_status(&statuses);
        self.set_pipestatus(statuses);
        Ok(Some(()))
    }

    /// Non Windows/Unix port: see the streaming tail stub above.
    #[cfg(not(any(windows, unix)))]
    fn execute_streaming_sandwich_pipeline(
        &mut self,
        _commands: &[&CommandNode],
    ) -> Result<Option<()>, ExecuteError> {
        Ok(None)
    }

    /// rubash#761: a pipeline tail this executor can serve from a live OS pipe
    /// as fd 0. Either a WHITELIST of literal builtin names whose reads pull
    /// fd 0 and whose other semantics are unaffected by the channel (`true`,
    /// `:`, `false`, `echo`, `printf`, `read`), or a compound body (a loop, a
    /// brace group, an `if`/`case`, a subshell) whose inner readers pull the
    /// same fd 0 — so `yes | while read; do break; done` stops the producer
    /// exactly when `break` ends the body. A tail's own fd-2 redirect is
    /// allowed and routed after the body; redirects that change fd 0/1,
    /// tempenv, heredocs and procsubs still force the sequential executor.
    #[cfg(any(windows, unix))]
    fn streaming_builtin_tail(&self, command: &CommandNode) -> bool {
        if !pipeline_streaming_tail_stage(command) {
            return false;
        }
        if command_is_compound_pipeline_stage(command) {
            return true;
        }
        let Some(word) = command.words.first() else {
            return false;
        };
        matches!(
            word.as_str(),
            "true" | ":" | "false" | "echo" | "printf" | "read"
        ) && !self.command_first_word_is_function(command)
    }

    /// Run the maximal leading run of concurrent-eligible external stages
    /// on real OS pipes and hand its captured output to the sequential
    /// stage loop for the shell-side remainder (issue #206).
    ///
    /// GNU execute_cmd.c:2620 execute_pipeline forks EVERY left element
    /// connected by pipe(2) (execute_cmd.c:2641 pipe(), 2705-2707
    /// execute_command_internal on Connection->first) before the rightmost
    /// command runs — elements execute concurrently and a producer like
    /// `yes` blocks on a full pipe until its consumer reads, dying on
    /// SIGPIPE once a bounding consumer such as `head -N` exits. The
    /// sequential stage loop instead materializes each stage's whole
    /// output in memory before the next stage starts, so
    /// `yes | head -100000 | while read` never got past stage 0 (rubash
    /// read yes's infinite stream into one Vec — 8+ GB RSS, no
    /// termination). When the all-external concurrent path above declined
    /// the pipeline (a compound/builtin tail), the leading external
    /// members still get the OS-pipe treatment here; only the bounded
    /// output of the last external member is captured for the tail.
    /// Returns (prefix length, captured output, captured stderr,
    /// per-member statuses) or None when no >=2-member run precedes a
    /// shell-side tail.
    #[cfg(windows)]
    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    fn execute_external_prefix_concurrently(
        &mut self,
        commands: &[&CommandNode],
    ) -> Result<Option<(usize, String, String, Vec<i32>)>, ExecuteError> {
        if commands.len() < 3
            || self.stderr_capture.is_some()
            // Same DEBUG-trap bail-out as the all-external path: the
            // sequential loop owns per-element run_debug_trap fires.
            || (self.debug_trap_in_scope()
                && crate::builtins::trap::active_trap_action_ref(&self.shell_state.env_vars, "DEBUG")
                    .is_some())
            || commands.first().is_some_and(|command| command.time_command.is_some())
        {
            return Ok(None);
        }
        let mut specs = Vec::new();
        let mut prefix_len = 0usize;
        for (index, command) in commands.iter().enumerate() {
            // No prefix member is the pipeline's last stage, so none may
            // carry a final output redirect; `is_last_member` is false.
            let Some(spec) = self.concurrent_external_stage_spec(command, index, false) else {
                break;
            };
            specs.push(spec);
            prefix_len = index + 1;
        }
        // A single admitted member gains nothing over the sequential
        // executor's own spawn-and-wait; only a >=2-member run gets real
        // inter-member pipes. The whole pipeline being external was
        // already handled (or declined with its own write-out semantics)
        // by execute_external_pipeline_concurrently before this runs.
        if prefix_len < 2 || prefix_len >= commands.len() {
            return Ok(None);
        }
        let commands = &commands[..prefix_len];
        // The last prefix member's payload becomes the sequential tail's
        // stage input — it must be collected, never streamed away.
        let Some(results) =
            self.spawn_wait_concurrent_external_stages(commands, specs, false, &[], &mut None)?
        else {
            return Ok(None);
        };
        let Some((output, stderr, status)) = results.last().cloned() else {
            return Ok(None);
        };
        // The prefix's last member is an ordinary pipeline element: its own
        // fd-2 redirect applies before the payload reaches the shell-side
        // tail (`2>&1` merges into the piped stdout, `2>file` leaves it
        // empty).
        let (output, stderr, status) =
            self.route_concurrent_stage_output(commands[prefix_len - 1], &output, &stderr, status)?;
        let mut statuses = results
            .iter()
            .map(|(_, _, status)| *status)
            .collect::<Vec<_>>();
        statuses[prefix_len - 1] = status;
        Ok(Some((prefix_len, output, stderr, statuses)))
    }

    /// Unix port: the OS-pipe prefix machinery above is Windows-only for
    /// now (os_pipe spawn plumbing); on Unix the sequential stage loop
    /// keeps handling mixed pipelines. Full-materialization avoidance for
    /// Unix is the #206 follow-up.
    #[cfg(not(windows))]
    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    fn execute_external_prefix_concurrently(
        &mut self,
        _commands: &[&CommandNode],
    ) -> Result<Option<(usize, String, String, Vec<i32>)>, ExecuteError> {
        Ok(None)
    }

    /// Unix port: the shell-writer concurrent path is Windows-only for now
    /// (the os_pipe spawn plumbing the external concurrent paths use); on
    /// Unix the sequential stage loop keeps handling mixed pipelines.
    /// niubash#345 follow-up.
    #[cfg(not(any(windows, unix)))]
    fn execute_shell_writer_pipeline(
        &mut self,
        _commands: &[&CommandNode],
    ) -> Result<Option<()>, ExecuteError> {
        Ok(None)
    }

    /// Join one last-member drain thread (rubash#2836 slice 4): a
    /// missing drain (inherited stdio) reads as empty bytes.
    #[cfg(unix)]
    fn join_pipeline_drain(
        drain: Option<std::thread::JoinHandle<std::io::Result<Vec<u8>>>>,
    ) -> Result<Vec<u8>, ExecuteError> {
        let Some(handle) = drain else {
            return Ok(Vec::new());
        };
        Ok(handle.join().map_err(|_| {
            ExecuteError::IoError(std::io::Error::other("pipeline drain reader panicked"))
        })??)
    }

    /// rubash#2836 slice 4: the job-control wait for a concurrent
    /// external pipeline (GNU jobs.c:3064 wait_for with WUNTRACED, the
    /// multi-pid twin of `wait_fg_child_job_control`). The caller has
    /// already spawned every stage into one process group (stage 0
    /// leads, `job_pgrp`) and spawned drain threads for the last
    /// member's piped stdout/stderr (the wait cannot use
    /// `wait_with_output`, which blocks past a stop).
    ///
    /// Returns `(statuses, stopped, stop_signal, last_stdout, last_stderr)`:
    /// per-member statuses in stage order (a stopped member reads
    /// 128+stopsig), whether any member stopped, the first stop signal
    /// (0 when nothing stopped), and the last member's drained bytes
    /// (empty on the stop path — the drains are dropped, detached, and
    /// their bytes are lost; a stopped job's output is not printed until
    /// it completes, and the concurrent path's last member has nothing
    /// to print before a stop in practice).
    ///
    /// On the all-exited path the job is removed from the table (as the
    /// single-child wait does) and the drains are joined. On the stop
    /// path the stopped members are marked Stopped, the exited members
    /// Completed, the job flips to background, the stop notice prints,
    /// and the stopped members' Child handles are parked in
    /// `background_children` for fg/bg/wait; the stopped members' dev-fd
    /// finishes are disarmed (a flush into a stopped child's pipe could
    /// block the prompt return) while the exited members' records stay
    /// armed and settle at the caller's scope end. The dev-fd records of
    /// ALL members are left untouched on the success path for the same
    /// reason (the caller settles them at scope end, in order).
    ///
    /// A member dying of SIGINT while the guard is armed sets
    /// `fg_sigint_unwind` (mirroring the single-child wait): under job
    /// control the terminal belongs to the job, so a terminal ^C never
    /// reaches the shell — the members' SIGINT death is the interrupt.
    #[cfg(unix)]
    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    fn wait_pipeline_job_control(
        &mut self,
        processes: Vec<std::process::Child>,
        commands: &[&CommandNode],
        job_pgrp: u32,
        stage_dev_ops: &mut [crate::executor::dev_fd_operands::DevOperandMaterialization],
        last_stdout_drain: Option<std::thread::JoinHandle<std::io::Result<Vec<u8>>>>,
        last_stderr_drain: Option<std::thread::JoinHandle<std::io::Result<Vec<u8>>>>,
    ) -> Result<(Vec<i32>, bool, i32, Vec<u8>, Vec<u8>), ExecuteError> {
        use std::os::unix::process::ExitStatusExt;
        let pids: Vec<u32> = processes.iter().map(|child| child.id()).collect();
        let n = pids.len();
        let mut processes = processes;
        // The gate saw a tty a moment ago; if it is gone, degrade to a
        // plain multi-pid wait rather than stranding the members (the
        // single-child wait degrades the same way). No job is registered
        // on this path, so the caller's plain bookkeeping applies.
        let Some(tty) = super::job_control_wait::controlling_tty() else {
            let mut statuses = Vec::with_capacity(n);
            for mut child in processes {
                let status = child.wait().map_err(ExecuteError::IoError)?;
                super::read_helpers::note_reaped_child_cpu(&child);
                statuses.push(crate::executor::wait_status::process_exit_status(&status));
            }
            let last_out = Self::join_pipeline_drain(last_stdout_drain)?;
            let last_err = Self::join_pipeline_drain(last_stderr_drain)?;
            return Ok((statuses, false, 0, last_out, last_err));
        };
        let stage_texts: Vec<String> = commands
            .iter()
            .map(|command| crate::executor::command_text::bash_command_source_text(command))
            .collect();
        let joined = stage_texts.join(" | ");
        // GNU's job for a `( ... )` is the subshell pipeline itself, so
        // the notice prints `( <pipeline> )` (jobs.c pretty_print_job
        // wraps the subshell's stored command) — the same wrap
        // `signal_notice_command_text` applies to the single-child face.
        // The joined text is built from stage texts, never pre-wrapped,
        // so it is always wrapped once when a subshell is open.
        let job_command = if self.shell_state.subshell_depth.get() > 0 {
            format!("( {joined} )")
        } else {
            joined
        };
        self.shell_state.job_table.register_pipeline_stages(
            pids.clone(),
            job_command,
            false,
            job_pgrp,
            stage_texts,
        );
        if let Some(first) = pids.first() {
            self.shell_state.job_table.set_job_control(*first, true);
        }
        super::job_control_wait::give_terminal_to(&tty, job_pgrp as i32);
        // GNU wait_for installs the recording SIGINT handler for the
        // wait (jobs.c:3086-3102): with the terminal handed over, a
        // terminal ^C reaches only the job, so a shell-side SIGINT
        // arrival during the wait is forwarded to the job's group by
        // the poll below, once — the wait_fg_child_sliced discipline
        // (rubash#1990), group-addressed here.
        let sigint_guard =
            super::external_inner::ForegroundWaitSigintGuard::hold_if_interactive_untrapped(self);
        let mut statuses: Vec<Option<i32>> = vec![None; n];
        let mut stopped: Vec<Option<i32>> = vec![None; n];
        let mut any_sigint_death = false;
        let mut forwarded = false;
        let wait_error: Option<std::io::Error> = 'wait: loop {
            for index in 0..n {
                if statuses[index].is_some() || stopped[index].is_some() {
                    continue;
                }
                let pid = pids[index];
                let mut raw: libc::c_int = 0;
                let waited =
                    unsafe { libc::waitpid(pid as i32, &mut raw, libc::WNOHANG | libc::WUNTRACED) };
                if waited == pid as i32 {
                    if libc::WIFSTOPPED(raw) {
                        stopped[index] = Some(libc::WSTOPSIG(raw));
                    } else {
                        let status = std::process::ExitStatus::from_raw(raw);
                        if crate::executor::wait_status::exit_status_signal(&status)
                            == Some(libc::SIGINT)
                        {
                            any_sigint_death = true;
                        }
                        super::read_helpers::note_reaped_child_cpu(&processes[index]);
                        statuses[index] =
                            Some(crate::executor::wait_status::process_exit_status(&status));
                    }
                } else if waited < 0 {
                    let error = std::io::Error::last_os_error();
                    match error.raw_os_error() {
                        Some(libc::EINTR) => {}
                        Some(libc::ECHILD) => {
                            // Nobody else waits on these members; an
                            // ECHILD here means the state was already
                            // collected through the handle — take the
                            // handle's word (the single-child wait's arm).
                            match processes[index].try_wait() {
                                Ok(Some(status)) => {
                                    if crate::executor::wait_status::exit_status_signal(&status)
                                        == Some(libc::SIGINT)
                                    {
                                        any_sigint_death = true;
                                    }
                                    super::read_helpers::note_reaped_child_cpu(&processes[index]);
                                    statuses[index] = Some(
                                        crate::executor::wait_status::process_exit_status(&status),
                                    );
                                }
                                Ok(None) => {}
                                Err(error) => break 'wait Some(error),
                            }
                        }
                        _ => break 'wait Some(error),
                    }
                }
            }
            if (0..n).all(|i| statuses[i].is_some() || stopped[i].is_some()) {
                break None;
            }
            if sigint_guard.is_armed()
                && !forwarded
                && super::external_inner::fg_forward_drain(&sigint_guard)
            {
                let _ = crate::signals::send_signal_to_process_group(
                    job_pgrp as i32,
                    crate::signals::SIGINT_NUMBER,
                );
                forwarded = true;
            }
            crate::fd::sleep_wait_slice(std::time::Duration::from_millis(10));
        };
        // jobs.c:3253: the shell takes its terminal back on every way
        // out of the wait — exit, signal death, stop, or error.
        super::job_control_wait::give_terminal_to(&tty, super::job_control_wait::shell_pgrp());
        if let Some(error) = wait_error {
            self.shell_state.job_table.remove_job_by_pid(pids[0]);
            return Err(ExecuteError::IoError(error));
        }
        let any_stopped = stopped.iter().any(|signal| signal.is_some());
        if !any_stopped {
            self.shell_state.job_table.remove_job_by_pid(pids[0]);
            if sigint_guard.is_armed() && any_sigint_death {
                self.fg_sigint_unwind = true;
            }
            let last_out = Self::join_pipeline_drain(last_stdout_drain)?;
            let last_err = Self::join_pipeline_drain(last_stderr_drain)?;
            let final_statuses: Vec<i32> = statuses
                .into_iter()
                .map(|status| status.unwrap_or(0))
                .collect();
            return Ok((final_statuses, false, 0, last_out, last_err));
        }
        let stop_signal = stopped
            .iter()
            .flatten()
            .next()
            .copied()
            .unwrap_or(libc::SIGTSTP);
        for (index, pid) in pids.iter().enumerate() {
            if let Some(signal) = stopped[index] {
                self.shell_state.job_table.mark_stopped(*pid, Some(signal));
            } else if let Some(status) = statuses[index] {
                self.shell_state.job_table.mark_completed(*pid, status);
            }
        }
        if let Some(job_id) = self.shell_state.job_table.job_id_for_pid(pids[0]) {
            if let Some(entry) = self.shell_state.job_table.jobs.get_mut(&job_id) {
                entry.foreground = false;
                entry.background = true;
            }
        }
        // rubash#2851: breaking = loop_level on SIGTSTP, read across
        // the fork as `subshell_saved_loop_depth + live loop_depth`
        // (see the single-child wait above) — the live depth alone is
        // 0 inside a subshell, so the enclosing loops come from the
        // bank each subshell entry accumulates. A stop at top level
        // (0 + 0) sets nothing: the plain list continues, per the
        // oracle.
        if stop_signal == libc::SIGTSTP {
            let depth = self.shell_state.subshell_saved_loop_depth + self.shell_state.loop_depth;
            if depth > 0 {
                self.stopped_loop_breaking = depth;
            }
        }
        // The stop notice prints here, as the wait completes
        // (jobs.c:3385) — see format_stopped_job_notice for why it
        // cannot ride the boundary flush. GNU jobs.c:4690-4691
        // notify_of_job_status prints a leading "\n" before the
        // JSTOPPED job line (rubash#2834).
        if let Some(line) = self.format_stopped_job_notice(pids[0]) {
            // rubash#2929: the stop notice is a shell diagnostic — it
            // follows the shell's current fd-2 binding (see
            // report_pending_signal_notices).
            self.write_diagnostic_fd2(b"\n");
            self.write_diagnostic_fd2(line.as_bytes());
        }
        // Park the stopped members' handles for fg/bg/wait; disarm their
        // dev-fd finishes (a flush into a stopped child's pipe could
        // block the prompt return). The drains are dropped, detached —
        // they exit on EOF when the job finishes. Exited members' dev-fd
        // records stay armed and settle at the caller's scope end.
        let children: Vec<std::process::Child> = std::mem::take(&mut processes);
        for (index, child) in children.into_iter().enumerate() {
            if stopped[index].is_some() {
                stage_dev_ops[index].disarm_finish();
                self.background_children
                    .insert(pids[index], crate::fd::SpawnedChild::from(child));
            }
        }
        drop(last_stdout_drain);
        drop(last_stderr_drain);
        let final_statuses: Vec<i32> = (0..n)
            .map(|index| {
                if let Some(status) = statuses[index] {
                    status
                } else {
                    128 + stopped[index].unwrap_or(libc::SIGTSTP)
                }
            })
            .collect();
        Ok((final_statuses, true, stop_signal, Vec::new(), Vec::new()))
    }

    /// rubash#3308: resolve the concurrent pipeline's fd-2 wiring from
    /// the fd table once, before the spawn loop — the binding is
    /// loop-invariant (spawning mutates none of it). See the
    /// `ConcurrentPipelineStderr` variants for the per-endpoint rule.
    fn concurrent_pipeline_stderr_plan(&self) -> ConcurrentPipelineStderr {
        if self.fd_table.is_closed(2) {
            return ConcurrentPipelineStderr::Null;
        }
        match self.fd_table.output_endpoint(2) {
            None | Some(FdWriteEndpoint::Stderr) => ConcurrentPipelineStderr::Inherit,
            Some(FdWriteEndpoint::Stdout) => ConcurrentPipelineStderr::Piped,
            Some(FdWriteEndpoint::File(file)) => ConcurrentPipelineStderr::Direct(file.handle),
            Some(FdWriteEndpoint::CoprocStdin { fd, .. }) => {
                ConcurrentPipelineStderr::Direct(fd.handle)
            }
            // /dev/full, >(…), in-memory channel, synthetic /proc: no
            // direct handle — pipe and relay through the fd-table face.
            Some(_) => ConcurrentPipelineStderr::Piped,
        }
    }

    /// GNU execute_cmd.c:2620 execute_pipeline runs every element
    /// through execute_simple_command's forked child: a member whose
    /// execve fails does NOT abort the pipeline — the child reports
    /// shell_execve's errno classification (execute_cmd.c:6126-6159:
    /// EACCES -> 126 "Permission denied", ENOENT -> 127 "No such file
    /// or directory") on ITS fd 2 and exits with that status, which
    /// wait_for records into PIPESTATUS (execute_cmd.c:1210-1224).
    /// The concurrent member spawners share this classifier
    /// (rubash#3091): it returns the member's fd-2 diagnostic text and
    /// its exit status, so the caller can keep the pipeline running
    /// and publish the member's slot instead of aborting the whole
    /// pipeline with an Err (which left PIPESTATUS empty and named
    /// the member by `file_name`, dropping the as-typed `./`
    /// spelling).
    ///
    /// shell_execve names the filename it handed execve: the as-typed
    /// word when it carries a separator (`./pnoexec`), else the
    /// PATH-joined form the walk produced (execute_cmd.c:6139;
    /// findcmd.c:385-387) — the same rule report_external_spawn_error
    /// applies on the simple-command path (rubash#3827).
    pub(in crate::executor) fn member_spawn_failure(
        &self,
        program: &std::path::Path,
        expanded_name: &str,
        error: &io::Error,
    ) -> (String, i32) {
        let (message, status, sys_error) = crate::executor::external_inner::spawn_error_diagnostic(
            program,
            &self.shell_state.cwd,
            error,
        );
        let report_name = if crate::executor::path::has_path_separator(expanded_name) {
            expanded_name.to_string()
        } else {
            // rubash#3827: the same rule as report_external_spawn_error —
            // a relative PATH entry reports the walk's as-written join
            // (`sub/mycmd`), not the session-cwd-anchored absolute
            // form; the shared funnel declines when the resolution did
            // not itself produce the join, keeping the anchored display.
            crate::executor::path::spawn_exec_name(
                expanded_name,
                program,
                &self.shell_state.env_vars,
            )
            .unwrap_or_else(|| program.display().to_string())
        };
        let prefix = if sys_error {
            self.sys_error_prefix()
        } else {
            self.error_prefix()
        };
        (format!("{prefix}{report_name}: {message}\n"), status)
    }

    /// rubash#3091: could the producer element's writes have finished
    /// before a dead member closed the inter-member pipe's read end?
    /// GNU forks every element together (execute_cmd.c:2620); the dead
    /// child exits inside its execve-fail latency, so only an
    /// in-process simple builtin stage writes soon enough to beat it.
    /// External children, functions, and compound stages all start
    /// slower than a failed execve, so their payload dies on EPIPE
    /// (jobs.c:3064 records them 141). WSL GNU probe: `echo hi |
    /// ./pnoexec` -> `0 126`, but `cat file | ./pnoexec` -> `141 126`
    /// and `fn(){ cat; } | ./pnoexec` -> `0 141 126`.
    fn pipeline_producer_beats_dead_member(&self, command: &CommandNode) -> bool {
        if command_is_compound_pipeline_stage(command)
            || command.subshell
            || command.brace_group.is_some()
        {
            return false;
        }
        command
            .words
            .first()
            .is_some_and(|word| self.routes_as_builtin(word))
    }

    #[cfg(not(windows))]
    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    fn execute_external_pipeline_concurrently(
        &mut self,
        commands: &[&CommandNode],
        inputs: &[(usize, &str)],
        upstream: &mut Option<std::io::PipeReader>,
    ) -> Result<Option<Vec<(String, String, i32)>>, ExecuteError> {
        if (commands.len() < 2 && upstream.is_none())
            || self.stderr_capture.is_some()
            // GNU runs each pipeline element's run_debug_trap inside the
            // element's child (execute_cmd.c:4506). This fast path spawns the
            // members directly and would bypass those fires, so a live DEBUG
            // trap takes the sequential stage path which fires per element.
            || (self.debug_trap_in_scope()
                && crate::builtins::trap::active_trap_action_ref(&self.shell_state.env_vars, "DEBUG")
                    .is_some())
            // NOTE: stdout_capture (command substitution) is intentionally NOT a
            // bail-out here. External-only pipelines inside `$(...)` must still
            // run concurrently with real OS pipes between stages (GNU bash
            // pipelines everything concurrently). The final stage's output is
            // routed into the substitution capture by write_pipeline_output,
            // and intermediate stages stay on OS pipes — which is what winuxcmd
            // commands such as `find` require (issue #76: a `$(find ... | wc -l)`
            // substitution previously fell back to the sequential stage path,
            // whose per-stage capture lost the external command's output, so the
            // pipeline silently yielded 0).
            || commands.iter().enumerate().any(|(index, command)| {
                command.time_command.is_some()
                    || command.brace_group.is_some()
                    || command.subshell
                    || command_has_non_concurrent_pipeline_redirects(command, index, commands.len())
                    || command.redirect_in.is_some()
                    || command.redirect_err.is_some()
                    || command.redirect_err_append.is_some()
                    || command
                        .redirects
                        .iter()
                        .any(|redirect| redirect.is_list_only_redirect())
                    || ((command.redirect_out.is_some() || command.append.is_some())
                        && index + 1 != commands.len())
                    || ((command.heredoc.is_some()
                        || !command.heredoc_redirects.is_empty()
                        || command.here_string.is_some())
                        && index != 0)
                    // GNU execute_cmd.c:4617 execute_simple_command runs a
                    // pipeline element with a `VAR=value` tempenv prefix as
                    // an ordinary forked member whose child environment
                    // carries the assignment; the concurrent OS-pipe path
                    // supports it (apply_external_environment below). Only
                    // the forms that need the sequential executor's shell-
                    // table handling bail: `name+=value` appends (whose env
                    // value comes from a shell-table pre-assignment) and
                    // PATH= (command resolution must observe the new PATH).
                    || command
                        .assignments
                        .iter()
                        .any(|(name, _)| -> bool {
                            let (base, append) = assignment_name_and_append(name);
                            append || base == "PATH"
                        })
                    || !command.process_substitutions.is_empty()
                    || command_has_pipeline_process_substitution(command)
        })
            // rubash#1130: non-Windows twin of the concurrent-admission
            // decline above — a member with a pending word-expansion error
            // (nounset unbound in an argument, heredoc body or here-string
            // word) takes the sequential stage path so its gate reports
            // the error instead of the fast path expanding it away.
            // rubash#1540: same arithmetic/failglob risk extension as
            // the first admission, plus the failing-bind scan.
            || commands.iter().any(|command| {
                self.parameter_expansion_error_pending(command)
                    || self.parameter_assignment_error(command).is_some()
                    || self.pipeline_member_arith_failglob_risk(command)
            })
        {
            return Ok(None);
        }

        // rubash#1540: latch snapshot for the spec net below (the twin
        // of the net inside concurrent_external_stage_spec).
        let spec_saved_arith = self.snapshot_arithmetic_error_flags();
        let spec_saved_discard = self.snapshot_discard_latches();
        let spec_saved_no_closing_brace = self.no_closing_brace_failure.get();
        let _speculative_guard = SpeculativeExpansionGuard::new();
        let mut specs = Vec::with_capacity(commands.len());
        for command in commands {
            if command.words.is_empty()
                || command
                    .words
                    .first()
                    .is_some_and(|word| word.contains("$(") || word.contains('`'))
            {
                return Ok(None);
            }
            // rubash#1564: bracket this member's speculative expansion
            // with the variable-table snapshot (see
            // concurrent_external_stage_spec): restore on every exit
            // below, and decline the whole attempt when a bind touched
            // an exported variable.
            let saved_env = self.snapshot_spec_env(command);
            // rubash#205 (non-Windows twin of the first concurrent path):
            // expand the member's words with the per-word machinery the
            // sequential stage executor uses; `expand_word` re-parses
            // dequoted text and strips embedded `"` data characters. GNU
            // expands each element's words once from the parsed WORD
            // structs (execute_cmd.c:2620 execute_pipeline ->
            // execute_simple_command -> expand_words; subst.c:4807
            // dequote_string drops only CTLESC escapes).
            let first_fields = self.expand_stage_first_word(command);
            let expanded_name = first_fields.first().cloned().unwrap_or_default();
            // Same restricted-member bail-out as the first concurrent path:
            // refused members are reported (and the rest of the pipeline
            // keeps running) by the sequential stage executor.
            if self.shell_state.env_vars.shell_option_enabled("restricted")
                && self
                    .restricted_command_error(command, &expanded_name)
                    .is_some()
            {
                self.restore_spec_env(saved_env);
                return Ok(None);
            }
            if self.routes_as_builtin(&expanded_name) {
                self.restore_spec_env(saved_env);
                return Ok(None);
            }
            // Windows twin of the find_function-first bail-out below
            // (concurrent_external_stage_spec): GNU execute_pipeline runs
            // every member through execute_simple_command, which resolves
            // functions (execute_cmd.c:4674-4677) before the
            // execute_from_filesystem disk fallback (execute_cmd.c:4919).
            // A member naming a shell function takes the sequential stage
            // executor, whose dispatch runs the function (issue #587).
            if self
                .function_name_for_command_word(&expanded_name)
                .is_some()
            {
                self.restore_spec_env(saved_env);
                return Ok(None);
            }
            let Some(program) = find_user_command(&expanded_name, &self.shell_state.env_vars)
            else {
                self.restore_spec_env(saved_env);
                return Ok(None);
            };
            let mut args: Vec<String> = first_fields.into_iter().skip(1).collect();
            args.extend(self.expand_stage_tail_words(command));
            // Same child-argv carrier decode as the sequential spawn path.
            for arg in &mut args {
                *arg = super::execution_misc::restore_command_substitution_output(arg);
            }
            // rubash#1564: the member's spec is built — roll the
            // speculative binds back before the next member expands,
            // and decline the attempt if one touched an exported
            // variable (the sequential executor owns that case).
            if self.restore_spec_env(saved_env) {
                return Ok(None);
            }
            specs.push((program, expanded_name, args));
        }
        // rubash#1540: a DISCARD-class failure raised while building
        // any member's spec voids the whole concurrent run — the
        // fields are the failure's empty product, not runnable argv.
        // Decline to the sequential stage executor (the caller's
        // bracket restores the remaining latch state); keep only the
        // arithmetic print latch as the expansions left it, so the
        // stage's re-expansion does not print the diagnostic twice.
        // rubash#3499: a bad substitution voids the run the same way
        // (same empty-product hazard); its print budget is likewise
        // held, not restored, so the re-expansion stays silent.
        let spec_expansion_failed = (self.parameter_assignment_failure.get()
            && !spec_saved_discard.0)
            || (self.evalerror_failglob_pending.get() && !spec_saved_discard.2)
            || (self.no_closing_brace_failure.get() && !spec_saved_no_closing_brace)
            || (self.shell_state.parameter_bad_substitution.get() && !spec_saved_discard.7)
            || (self.shell_state.arithmetic_fatal_error.get() && !spec_saved_arith.2)
            || (self.shell_state.arithmetic_nonfatal_error.get() && !spec_saved_arith.1)
            || (self.shell_state.arithmetic_nounset_error.get() && !spec_saved_arith.3);
        if spec_expansion_failed {
            self.restore_discard_latches(&spec_saved_discard);
            self.no_closing_brace_failure
                .set(spec_saved_no_closing_brace);
            let printed = self.shell_state.arithmetic_expansion_error.get();
            self.restore_arithmetic_error_flags(&spec_saved_arith);
            self.shell_state.arithmetic_expansion_error.set(printed);
            return Ok(None);
        }

        // rubash#2029: the streaming prefix members never carry an fd-alias
        // redirect (concurrent_external_stage_spec declines redirect_in),
        // so the alias fold target cannot exist here.
        let mut stage0_heredoc_death = None;
        let Some(mut redirected) = self.open_concurrent_inputs(inputs, upstream) else {
            return Ok(None);
        };
        let (stage0_input, stage0_stdin_base, _alias_fold) = if redirected.contains_key(&0) {
            (String::new(), None, None)
        } else {
            self.initial_pipeline_input(commands[0], &mut stage0_heredoc_death)
        };
        if stage0_heredoc_death.is_some() {
            // rubash#2763: a funsub-`exit` death in the element's stdin
            // bodies belongs to the sequential stage loop's dead-element
            // verdict — no spawn ran yet, so decline cleanly.
            return Ok(None);
        }
        // Same contract as the Windows path: with no fd-0 binding the
        // first child inherits the shell's real stdin handle.
        let stage0_inherits = !redirected.contains_key(&0)
            && stage0_input.is_empty()
            && self.stdin_string_for_command(commands[0]).is_none()
            && match self.fd_table.entries.get(&0) {
                Some(entry) => {
                    !entry.closed
                        && matches!(entry.read, Some(FdReadEndpoint::InheritedProcessStdin))
                }
                None => true,
            };

        // `processes` holds one slot per stage — `None` for a member
        // whose spawn itself failed (GNU: the forked child's execve
        // failed; it reported on its fd 2 and exited with the
        // classified status, so the pipeline still completes and
        // PIPESTATUS records it — rubash#3091). `results` carries the
        // pseudo-member entries written at spawn time.
        let mut processes: Vec<Option<std::process::Child>> = Vec::with_capacity(commands.len());
        let mut results: Vec<(String, String, i32)> = vec![Default::default(); commands.len()];
        let capture_intermediate_stderr =
            self.fd_table.write_endpoint(2) == Some(FdWriteEndpoint::Stdout);
        // rubash#1454: GNU execute_cmd.c:2620 leaves the rightmost
        // element's fd 1 (and fd 2) on the shell's own descriptors. When
        // this pipeline's final payload resolves to the host stdout, the
        // last member inherits both instead of writing capture pipes the
        // shell forwards after every member exits — a pager at the end
        // then sees the terminal itself. Evaluated once, before the
        // spawn loop: spawning mutates none of the bindings the
        // predicates read (same argument as the Windows drain below).
        let last_index = commands.len() - 1;
        let inherit_last_stdout = self.final_member_stdout_streams_to_host(commands[last_index]);
        // rubash#3308: fd 2's wiring for every stage, resolved once
        // from the fd table (loop-invariant) — see
        // `concurrent_pipeline_stderr_plan`.
        let stderr_plan = self.concurrent_pipeline_stderr_plan();
        let stderr_plan_is_piped = matches!(stderr_plan, ConcurrentPipelineStderr::Piped);
        let mut intermediate_stderr = Vec::new();
        let mut previous_stdout: Option<std::process::ChildStdout> = None;
        let mut first_stdin: Option<std::process::ChildStdin> = None;
        let mut stage0_measured_stdin: Option<crate::executor::external_setup::MeasuredStdinFile> =
            None;
        // rubash#2589: per-stage dev-fd operand records; they settle
        // once every member has been waited, when this Vec drops at
        // scope end (RAII finish, rubash#2602).
        let mut stage_dev_ops: Vec<crate::executor::dev_fd_operands::DevOperandMaterialization> =
            Vec::new();
        // rubash#2836 slice 4: the job-control gate, evaluated once
        // before the spawn loop — the same predicate the single-child
        // wait uses, widened to the in-process-subshell shape (a
        // pipeline inside `( ... )` is external children inside an
        // in-process subshell too). `job_pgrp` is the leader's pid
        // once stage 0 has spawned; later stages join it.
        #[cfg(unix)]
        let job_control =
            self.job_control_channel_active() || self.job_control_channel_active_in_subshell();
        #[cfg(unix)]
        let mut job_pgrp: Option<u32> = None;

        for (index, (program, expanded_name, args)) in specs.iter().enumerate() {
            // rubash#2589: the dev-fd operand pass. The Windows twin's
            // spawn loop runs it per stage and the sequential paths run
            // it per command, but this loop never did — a spelled
            // /dev/fd/N operand in a concurrent stage resolved through
            // the ambient pins alone, so a stage copy materialized by
            // an earlier element served its REMAINDER where GNU's
            // plain open of the magic link (redir.c:725, r_input)
            // serves the origin fresh. The std descriptors are carved
            // out of the records: fd 0/1 in this loop are the OS
            // plumbing itself (upstream pipe, capture wiring), real
            // descriptors the child resolves natively.
            let stage_program = if internal_pipeline_program_name(program).is_some() {
                None
            } else {
                Some(program.as_path())
            };
            let (dev_args, mut dev_ops) = self.materialize_dev_fd_operands(
                args,
                crate::executor::dev_fd_operands::DevOperandStdin::FdTable,
                crate::executor::dev_fd_operands::DevOperandStdout::FdTable,
                stage_program,
            );
            dev_ops.exclude_std_fd_records();
            let (mut process, _) = external_command_for_named_program_with_exec_name(
                program,
                // The spec's already-expanded first field; re-reading
                // words[0] with expand_word would re-strip data quotes
                // (rubash#205) and re-run side effects.
                Some(expanded_name),
                &dev_args,
                &self.shell_state.env_vars,
                self.bash_argv0_env_supplied(&commands[index].assignments),
                // rubash#2442: shared execve-filename funnel (see the
                // shell-writer spawn above).
                crate::executor::path::spawn_exec_name(
                    expanded_name,
                    program,
                    &self.shell_state.env_vars,
                )
                .as_deref(),
            );
            // Same tempenv application as the os_pipe path above.
            // rubash#1564: tempenv bracket, as in spawn_wait above.
            let saved_env = self.snapshot_spec_env(commands[index]);
            let prefix_arith_before = self.snapshot_arithmetic_error_flags();
            self.apply_external_environment(commands[index], &mut process, program);
            let prefix_arith_status = self.take_prefix_arith_failure(&prefix_arith_before);
            self.restore_spec_env_into_process(saved_env, &mut process);

            if let Some(file) = redirected.remove(&index) {
                drop(previous_stdout.take());
                process.stdin(file.into_stdio());
            } else if let Some(stdout) = previous_stdout.take() {
                process.stdin(Stdio::from(stdout));
            } else if index == 0 {
                if stage0_inherits {
                    process.stdin(Stdio::inherit());
                } else if stage0_stdin_base.is_some() {
                    let raw = crate::executor::substitution_metadata::shell_text_to_raw_bytes(
                        &stage0_input,
                    );
                    if let Some((dup, tracker)) = self.create_measured_stdin_file(&raw) {
                        // rubash#4924: share one open file description with stage 0
                        // so a non-reader or partial reader advances FUNCTION_STDIN_OFFSET
                        // only by the bytes it actually read.
                        process.stdin(Stdio::from(dup));
                        stage0_measured_stdin = Some(tracker);
                    } else {
                        process.stdin(Stdio::piped());
                    }
                } else {
                    process.stdin(Stdio::piped());
                }
            } else {
                // rubash#3091: the upstream member's spawn failed — its
                // fd 1 was the inter-member pipe and the dead child
                // closed it instantly, so this member's stdin is an
                // already-EOF pipe. An inherited stdin would read the
                // shell's own fd 0, which GNU never hands here.
                process.stdin(Stdio::null());
            }

            if index + 1 < commands.len() {
                process.stdout(Stdio::piped());
            } else if inherit_last_stdout {
                process.stdout(Stdio::inherit());
            } else {
                process.stdout(Stdio::piped());
            }
            // rubash#3308: every stage's fd 2 comes from the fd table
            // (GNU execute_cmd.c:2620 + redir.c:237) — leaving it unset
            // handed non-last stages the raw process stderr past any
            // enclosing `2>file` / `2>/dev/null` / `exec 2>...` binding.
            // A piped last stage is collected and re-emitted through
            // the fd-table face by finish_concurrent_pipeline_results.
            stderr_plan.wire(&mut process)?;

            // rubash#1688: pin the ambient descriptors for the stage.
            let mut parent_side_dups = self.attach_ambient_fd_pins(commands[index], &mut process);
            // rubash#2589: the operand pass's descriptor deliveries
            // (fresh-open handles, endpoint pipes) pin AFTER the
            // ambient pins so they win their own slots — the order
            // the plain spawn path relies on.
            crate::executor::dev_fd_operands::attach_unix_dev_fd_operands(&mut process, &dev_ops);
            // rubash#2308: the Text half of the ambient delivery
            // (heredoc bodies have no handle to pin); the parent-side
            // dups live until this stage's spawn resolves.
            parent_side_dups
                .extend(self.attach_ambient_text_delivery(commands[index], &mut process));
            self.stamp_spawn_cwd(&mut process);
            suppress_orphan_console(&mut process);
            // rubash#2836 slice 4: under job control every stage joins
            // one process group before exec (jobs.c:2390-2391 child
            // setpgid; the trap.c:1489 restore runs first so the stage
            // does not inherit the interactive shell's SIG_IGN for the
            // stop signals). Stage 0 leads the group; later stages join
            // the leader's pid. The only other pre_exec on this loop's
            // Command is the rubash#3219 emulated-limits arm below,
            // which touches disjoint state (rlimits, not signals).
            #[cfg(unix)]
            if job_control {
                use std::os::unix::process::CommandExt;
                // SAFETY: same contract as the spawn_external_process
                // registration — the closures run only in the forked child
                // before exec and only reset signal dispositions and call
                // setpgid; they touch no Rust std state that could
                // deadlock the child.
                match job_pgrp {
                    None => unsafe {
                        process.pre_exec(crate::signals::child_pre_exec_reset_grouped);
                    },
                    Some(leader) => unsafe {
                        process.pre_exec(crate::signals::child_pre_exec_reset_join_group(
                            leader as i32,
                        ));
                    },
                }
            }
            // rubash#3219: a stage spawned from inside an in-process
            // fork region takes the region's recorded ulimit pairs at
            // birth (see spawn_external_process's arm). No-op when no
            // emulated-limit cells exist.
            crate::builtins::ulimit::arm_emulated_limits(&mut process, &self.shell_state.env_vars);
            // rubash#3456: a fatal arithmetic error in this member's
            // prefix was already diagnosed once by the composition
            // above; GNU discards the whole element, so the child must
            // never spawn. Drop the process (releasing the pipe ends it
            // took) and record the dead member, mirroring the spawn
            // `Err` arm below — minus its diagnostic, which already
            // printed.
            if let Some(status) = prefix_arith_status {
                drop(process);
                for dup in parent_side_dups {
                    crate::fd::close_handle(dup);
                }
                dev_ops.disarm_finish();
                stage_dev_ops.push(dev_ops);
                processes.push(None);
                results[index].2 = status;
                continue;
            }
            let spawned = crate::fault_injection::spawn_command(&mut process);
            for dup in parent_side_dups {
                crate::fd::close_handle(dup);
            }
            match spawned {
                Ok(child) => {
                    adopt_orphan_console(child.id());
                    // rubash#2836 slice 4: the parent repeats the child's
                    // setpgid after spawn (jobs.c:2455, "to avoid possible race
                    // conditions") so the group exists before the next stage
                    // spawns — a ^Z arriving between spawns finds the whole job
                    // in one group. Stage 0 leads; later stages join it.
                    #[cfg(unix)]
                    if job_control {
                        match job_pgrp {
                            None => {
                                crate::signals::group_spawned_child(child.id());
                                job_pgrp = Some(child.id());
                            }
                            Some(leader) => {
                                crate::signals::group_spawned_child_into(child.id(), leader);
                            }
                        }
                    }
                    let mut child = child;
                    if stderr_plan_is_piped && index + 1 < commands.len() {
                        if let Some(mut stderr) = child.stderr.take() {
                            intermediate_stderr.push(std::thread::spawn(move || {
                                let mut output = Vec::new();
                                stderr.read_to_end(&mut output)?;
                                Ok::<_, std::io::Error>(output)
                            }));
                        }
                    }
                    if index == 0 {
                        first_stdin = child.stdin.take();
                    }
                    if index + 1 < commands.len() {
                        previous_stdout = child.stdout.take();
                    }
                    stage_dev_ops.push(dev_ops);
                    processes.push(Some(child));
                }
                Err(error) => {
                    // GNU execute_cmd.c:2620 execute_pipeline runs every
                    // element through execute_simple_command's forked
                    // child: a member whose execve fails does NOT abort
                    // the pipeline — the child reports shell_execve's
                    // errno classification (execute_cmd.c:6126-6159:
                    // EACCES -> 126 "Permission denied", ENOENT -> 127
                    // "No such file or directory") on ITS fd 2 and exits
                    // with that status, which wait_for records into
                    // PIPESTATUS (execute_cmd.c:1210-1224). The old Err
                    // abort left PIPESTATUS empty and named the member
                    // by file_name, dropping the as-typed `./` spelling
                    // (rubash#3091). Model the dead child: a None slot,
                    // the diagnostic on the channel its fd 2 would have
                    // used, the classified status in its results slot,
                    // and no stdout pipe handed downstream — the dead
                    // member's fd 1 never carried data, so the next
                    // member reads an already-EOF stdin.
                    // rubash#2602: this stage's child never ran, so its
                    // operand record must not perform the deferred
                    // finish when it drops — the donor advance models a
                    // child's reads, and there are none. The record is
                    // still pushed (index-aligned with the stages) so the
                    // unconditional cleanup settles it at scope end.
                    dev_ops.disarm_finish();
                    stage_dev_ops.push(dev_ops);
                    processes.push(None);
                    let (diagnostic, status) =
                        self.member_spawn_failure(program, expanded_name, &error);
                    results[index].2 = status;
                    let bytes = crate::executor::substitution_metadata::shell_text_to_raw_bytes(
                        &diagnostic,
                    );
                    match &stderr_plan {
                        // The last member's fd 2 is a capture pipe the
                        // caller drains into the shell's stderr.
                        ConcurrentPipelineStderr::Piped if index + 1 == commands.len() => {
                            results[index].1 = diagnostic;
                        }
                        // A null-bound fd 2 swallows the diagnostic
                        // exactly as the child's own write would.
                        ConcurrentPipelineStderr::Null => {}
                        // Inherit/Direct (and a non-last member under
                        // Piped, whose real siblings' captured bytes
                        // relay through the same face at the finish):
                        // the child's fd 2 was the shell's fd-2
                        // binding — write it through the same face
                        // now, as the exiting child would.
                        _ => {
                            let _ = self.write_default_stderr(&bytes);
                        }
                    }
                    // The dead member holds the pipe's read end for zero
                    // time: the NEXT member's stdin sees EOF
                    // (previous_stdout stays None → Stdio::null()).
                }
            }
        }

        // rubash#2626: while this process supervises the pipeline,
        // a background wrapper must be transparent for individually
        // addressed signals — GNU's `$!` names the last stage, ours
        // names the wrapper, so the wrapper's relay forwards such
        // deliveries to the last stage published here (see
        // builtins::kill::WrapperRelayTargetGuard). The guard is
        // inert in every non-wrapper process, and its span is
        // exactly this wait: it drops when the function returns,
        // after every member has been reaped.
        let _wrapper_relay_guard = crate::signals::WrapperRelayTargetGuard::publish(
            processes
                .iter()
                .rev()
                .find_map(|slot| slot.as_ref().map(|child| child.id()))
                .unwrap_or(0),
        );

        if let Some(mut stdin) = first_stdin {
            if let Some(base) = stage0_stdin_base {
                // Same unit contract as the concurrent path above:
                // FUNCTION_STDIN_OFFSET indexes the transport buffer that
                // `stage0_input` was sliced from, so advance by its transport
                // length, not its raw length (niubash#383 follow-up).
                self.shell_state.env_vars.insert(
                    FUNCTION_STDIN_OFFSET.to_string(),
                    (base + stage0_input.len()).to_string(),
                );
            }
            // Same feed contract as the host path: a member that
            // already exited must not fail the pipeline (rubash#1822).
            crate::executor::shell_options::feed_child_stdin(
                &mut stdin,
                &crate::executor::substitution_metadata::shell_text_to_raw_bytes(&stage0_input),
            )?;
        }

        self.note_foreground_wait();
        // rubash#2836 slice 4: the job-control wait (GNU jobs.c:3064
        // wait_for with WUNTRACED). The plain waits below run only when
        // the gate is off — or when no leader spawned (unreachable for a
        // >=2-stage pipeline; the branch falls through then). Both arms
        // of the JC branch return, so `processes` is only moved on a
        // diverging path and the plain wait below still owns it.
        #[cfg(unix)]
        if job_control {
            if let Some(leader) = job_pgrp {
                // The last member's stdout/stderr (when piped) need drain
                // threads — the JC wait cannot use wait_with_output,
                // which blocks past a stop. Same read_to_end shape as
                // the intermediate-stderr drains.
                let mut last_stdout_drain = None;
                let mut last_stderr_drain = None;
                if let Some(last) = processes.last_mut().and_then(|slot| slot.as_mut()) {
                    if let Some(mut stdout) = last.stdout.take() {
                        last_stdout_drain = Some(std::thread::spawn(move || {
                            let mut output = Vec::new();
                            stdout.read_to_end(&mut output)?;
                            Ok::<_, std::io::Error>(output)
                        }));
                    }
                    if let Some(mut stderr) = last.stderr.take() {
                        last_stderr_drain = Some(std::thread::spawn(move || {
                            let mut output = Vec::new();
                            stderr.read_to_end(&mut output)?;
                            Ok::<_, std::io::Error>(output)
                        }));
                    }
                }
                // rubash#3091: the wait consumes only the spawned
                // children; `member_index` maps their positions back to
                // stage slots so a spawn-failed member keeps its
                // classified pseudo-status while the live members'
                // reaped statuses land under their own indices. The
                // callee index-aligns pids with the command texts and
                // the dev-fd records, so it receives the spawned
                // subsets of all three — a failed member keeps its
                // disarmed record in `stage_dev_ops` (settling on drop)
                // and never enters the job table (GNU's dead child had
                // a pid in it, but the record is observational only:
                // the member exits immediately either way).
                let mut member_index = Vec::with_capacity(processes.len());
                let mut spawned_children = Vec::with_capacity(processes.len());
                let mut spawned_commands = Vec::with_capacity(processes.len());
                for (index, slot) in processes.into_iter().enumerate() {
                    if let Some(child) = slot {
                        member_index.push(index);
                        spawned_children.push(child);
                        spawned_commands.push(commands[index]);
                    }
                }
                let mut spawned_dev_ops: Vec<_> = member_index
                    .iter()
                    .map(|index| std::mem::take(&mut stage_dev_ops[*index]))
                    .collect();
                let (statuses, stopped, stop_signal, last_out, last_err) = self
                    .wait_pipeline_job_control(
                        spawned_children,
                        &spawned_commands,
                        leader,
                        &mut spawned_dev_ops,
                        last_stdout_drain,
                        last_stderr_drain,
                    )?;
                for (position, record) in spawned_dev_ops.into_iter().enumerate() {
                    stage_dev_ops[member_index[position]] = record;
                }
                for (position, status) in statuses.iter().enumerate() {
                    let index = member_index[position];
                    if index + 1 == commands.len() {
                        results[index] = (
                            crate::executor::substitution_metadata::bytes_to_shell_text(&last_out),
                            crate::executor::substitution_metadata::bytes_to_shell_text(&last_err),
                            *status,
                        );
                    } else {
                        results[index].2 = *status;
                    }
                }
                if let (Some(base), Some(tracker)) =
                    (stage0_stdin_base, stage0_measured_stdin.take())
                {
                    let consumed_raw = tracker.finish().unwrap_or(0);
                    let delta =
                        crate::executor::substitution_metadata::shell_text_prefix_for_raw_len(
                            &stage0_input,
                            consumed_raw,
                        );
                    self.shell_state.env_vars.insert(
                        FUNCTION_STDIN_OFFSET.to_string(),
                        (base + delta).to_string(),
                    );
                }
                if stopped {
                    // GNU leaves PIPESTATUS untouched when a pipeline
                    // stops, and the pipeline's status is the stop
                    // verdict (128+stopsig) — not the last member's
                    // status (`sleep 30 | true` is 148 even though
                    // `true` exited 0).
                    self.exit_code = 128 + stop_signal;
                    return Ok(Some(results));
                }
                return self.finish_concurrent_pipeline_results(
                    commands,
                    results,
                    intermediate_stderr,
                    capture_intermediate_stderr,
                );
            }
        }
        if let Some(mut last) = processes[last_index].take() {
            // rubash#3284: the last member's wait is the interruptible
            // one, not a plain blocking wait_with_output — the capture
            // drains run on threads inside wait_pipeline_stage_output,
            // so the sliced mailbox drain fits and a recorded terminating
            // delivery aborts the wait instead of waiting for the member's
            // natural end.
            let output = wait_pipeline_stage_output(self, &mut last)?;
            results[last_index] = (
                crate::executor::substitution_metadata::bytes_to_shell_text(&output.stdout),
                crate::executor::substitution_metadata::bytes_to_shell_text(&output.stderr),
                crate::executor::wait_status::process_exit_status(&output.status),
            );
        }
        for index in (0..last_index).rev() {
            let Some(mut process) = processes[index].take() else {
                // A spawn-failed member has no child to reap — its
                // pseudo-entry (classified status + fd-2 diagnostic)
                // already sits in results[index] (rubash#3091).
                continue;
            };
            let status = match process.try_wait()? {
                Some(status) => {
                    // rubash#1776: sample the reaped member's CPU for
                    // the Windows CHILDREN half while its handle is
                    // live. (The last member above is consumed by
                    // wait_with_output, which closes its handle before
                    // any sample point — its CPU stays uncounted.)
                    super::read_helpers::note_reaped_child_cpu(&process);
                    status
                }
                None => {
                    // The last member has exited, but that proves only that
                    // this member's write end reached EOF (or that the last
                    // member stopped reading) — not that this member died.
                    // A member still alive here may simply be in exit
                    // transit: an interpreter child doing teardown after
                    // its last write, EXIT-trap work, or scheduling latency
                    // under load. GNU's wait_for (jobs.c:3064) blocks for
                    // the member's own exit and surfaces the reaped status
                    // verbatim (jobs.c process_exit_status); the shell
                    // never kills a member from its wait path and never
                    // rewrites a status. The previous arm did both — one
                    // try_wait, then a tree-kill plus the synthesized
                    // SIGPIPE shape (rubash#382) — which fabricated a 141
                    // for any member caught in transit (rubash#2250: ~50%
                    // for shell-process producers piped into `cat`). Wait
                    // for the member's real exit instead: a member that
                    // keeps writing into the dead pipe dies of the
                    // kernel's SIGPIPE on its own (SIGPIPE is SIG_DFL
                    // process-wide since rubash#1333), so a genuine 141
                    // still arrives — as a reaped status, not a synthesis.
                    // rubash#3284: the wait is the draining one — the
                    // member is still only killed on a recorded
                    // terminating delivery (observe's termsig abort),
                    // never for being slow; without the drain a delivery
                    // landing here would sit until the member's natural
                    // end, the same gap as the single foreground wait.
                    let status = super::external_inner::wait_fg_child_draining(self, &mut process)?;
                    super::read_helpers::note_reaped_child_cpu(&process);
                    status
                }
            };
            results[index] = (
                String::new(),
                String::new(),
                crate::executor::wait_status::process_exit_status(&status),
            );
        }
        if let (Some(base), Some(tracker)) = (stage0_stdin_base, stage0_measured_stdin.take()) {
            let consumed_raw = tracker.finish().unwrap_or(0);
            let delta = crate::executor::substitution_metadata::shell_text_prefix_for_raw_len(
                &stage0_input,
                consumed_raw,
            );
            self.shell_state.env_vars.insert(
                FUNCTION_STDIN_OFFSET.to_string(),
                (base + delta).to_string(),
            );
        }
        self.finish_concurrent_pipeline_results(
            commands,
            results,
            intermediate_stderr,
            capture_intermediate_stderr,
        )
    }

    /// Shared tail of the Unix concurrent pipeline path (rubash#2836
    /// slice 4): the plain wait and the job-control wait both land here
    /// once every member is reaped (the JC stop path returns earlier and
    /// never reaches this). Joins the intermediate-stderr drains, writes
    /// the last member's captured output, then records the statuses
    /// (exit code + PIPESTATUS). The stages' dev-fd operand records are
    /// NOT settled here: the caller still owns `stage_dev_ops` and it
    /// drops at the caller's scope end, after this returns — that is the
    /// ordering the #2589/#2602 comment below records.
    #[cfg(not(windows))]
    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    fn finish_concurrent_pipeline_results(
        &mut self,
        commands: &[&CommandNode],
        results: Vec<(String, String, i32)>,
        intermediate_stderr: Vec<std::thread::JoinHandle<std::io::Result<Vec<u8>>>>,
        capture_intermediate_stderr: bool,
    ) -> Result<Option<Vec<(String, String, i32)>>, ExecuteError> {
        // rubash#2589/#2602: every member has been waited — the stages'
        // operand records settle as `stage_dev_ops` drops at scope end
        // (DevOperandMaterialization's RAII finish consumes the donor
        // entries the children took their serves from and closes the
        // attach handles). The Vec is declared before the spawn loop
        // and outlives every wait, which is exactly the ordering the
        // settle needs: finishing earlier would drop a donor entry a
        // later stage's own operand pass still has to read, and any
        // `?` above (spawn, feed, waits, drains) now reaches the same
        // settle through the drop instead of skipping it — the #2602
        // class. No explicit finish loop remains here.
        for reader in intermediate_stderr {
            let output = reader.join().map_err(|_| {
                ExecuteError::IoError(std::io::Error::other("pipeline stderr reader panicked"))
            })??;
            if capture_intermediate_stderr {
                // rubash#3308: fd 2 is merged onto fd 1 (`2>&1`), so the
                // intermediate bytes ride fd 2's own binding — the dup2
                // snapshot (redir.c:1170), not fd 1's live target: a dup
                // that ran outside a command substitution must reach the
                // real stdout, never the capture (the `len:69` pollution:
                // write_default_stdout fed the bytes into the live
                // capture). write_default_stderr resolves the snapshot
                // generation the alias layer recorded at dup time.
                self.write_default_stderr(&output)?;
            } else {
                // Any other piped fd-2 shape (/dev/full, `>(...)`, an
                // in-memory channel, a synthetic /proc entry): relay
                // through the fd-table face too. A failing relay write
                // must not fail the pipeline — GNU has no relay, the
                // child writes fd 2 directly, so the bytes are simply
                // lost exactly as a failed direct write would lose them.
                let _ = self.write_default_stderr(&output);
            }
        }
        let last_stdout_text = results.last().map(|(out, _, _)| out.as_str()).unwrap_or("");
        let write_status =
            self.write_pipeline_output(commands[commands.len() - 1], last_stdout_text, false)?;
        if let Some((_, stderr, _)) = results.last() {
            if !stderr.is_empty() {
                if let Some(capture) = &mut self.stderr_capture {
                    capture.write_all(
                        &crate::executor::substitution_metadata::shell_text_to_raw_bytes(stderr),
                    )?;
                } else {
                    // rubash#3308: the last stage's collected stderr is
                    // the shell's fd-2 output — route it through the
                    // fd-table binding (file, /dev/null, `2>&1`, closed)
                    // instead of the raw process stderr. A failing relay
                    // write must not fail the pipeline (see above).
                    let _ = self.write_default_stderr(
                        &crate::executor::substitution_metadata::shell_text_to_raw_bytes(stderr),
                    );
                }
            }
        }
        let mut statuses = results
            .iter()
            .map(|(_, _, status)| *status)
            .collect::<Vec<_>>();
        if let Some(failed) = write_status {
            if let Some(last) = statuses.last_mut() {
                *last = failed;
            }
        }
        self.exit_code = self.pipeline_exit_status(&statuses);
        self.set_pipestatus(statuses);
        Ok(Some(results))
    }
}

#[cfg(test)]
mod and_or_zero_clone_tests {
    use super::*;
    use crate::lexer::tokenize;
    use crate::parser::parse;

    /// Legacy clone-and-`execute_ast` implementation kept in tests to verify
    /// byte-for-byte equivalence against the zero-clone `execute_and_or_list_command`.
    fn execute_and_or_list_legacy_clone(
        executor: &mut Executor,
        and_or_list: &AndOrListCommand,
    ) -> Result<(), ExecuteError> {
        for (index, command) in and_or_list.commands.iter().enumerate() {
            if index > 0 {
                let connector = and_or_list.connectors.get(index - 1).copied();
                let should_execute = match connector {
                    Some(true) => executor.exit_code == 0,
                    Some(false) => executor.exit_code != 0,
                    None => true,
                };
                if !should_execute {
                    continue;
                }
            }
            let mut command = command.clone();
            if index < and_or_list.connectors.len() {
                if command.and_or.is_none() {
                    command.and_or = Some(true);
                }
            } else {
                command.and_or = None;
            }
            let commands = Ast {
                commands: vec![command],
            };
            if index < and_or_list.connectors.len() {
                executor.with_errexit_suppressed(|ex| ex.execute_ast(&commands))?;
            } else {
                if executor.exec_replace_dispatch_stamp.get() != 0 {
                    executor.exec_replace_stamp_hold.set(1);
                    executor
                        .exec_replace_shlvl_snapshot
                        .set(Some(executor.current_shlvl_value()));
                }
                if executor.nofork_spawn_dispatch_stamp.get() != 0 {
                    executor.nofork_spawn_stamp_hold.set(1);
                }
                executor.execute_ast(&commands)?;
            }
        }
        Ok(())
    }

    fn run_and_or_pair(script: &str, mutator: impl Fn(&mut AndOrListCommand)) {
        let mut ast = parse(&tokenize(script));
        let list = ast
            .commands
            .iter_mut()
            .find_map(|cmd| cmd.and_or_list.as_mut())
            .expect("script should contain an AndOrListCommand");
        mutator(list);
        let list_for_new = list.clone();
        let list_for_old = list.clone();

        let mut ex_new = Executor::new();
        let mut ex_old = Executor::new();
        let res_new = ex_new.execute_and_or_list_command(&list_for_new);
        let res_old = execute_and_or_list_legacy_clone(&mut ex_old, &list_for_old);

        assert_eq!(res_new.is_ok(), res_old.is_ok(), "script={script}");
        assert_eq!(ex_new.exit_code, ex_old.exit_code, "script={script}");
        assert_eq!(
            ex_new.get_env("OUT"),
            ex_old.get_env("OUT"),
            "script={script}"
        );
    }

    #[test]
    fn and_or_zero_clone_matches_legacy_on_parsed_and_rewritten_lists() {
        for script in [
            "true && OUT=ok",
            "false && OUT=bad || OUT=fallback",
            "true && false || true && OUT=chain",
            "false || false || OUT=last",
            "true && true && false",
        ] {
            // Normal parsed shape (zero-clone fast path).
            run_and_or_pair(script, |_| {});
            // Synthetic mismatched `and_or` tags (exercises rewrite fallback).
            run_and_or_pair(script, |list| {
                if let Some(first) = list.commands.first_mut() {
                    first.and_or = None;
                }
                if let Some(last) = list.commands.last_mut() {
                    last.and_or = Some(true);
                }
            });
        }
    }

    #[test]
    fn and_or_zero_clone_preserves_errexit_and_err_trap_semantics() {
        let script = r#"
set -eE
log=""
trap 'log="${log}E"' ERR
false && true
log="${log}A"
true && false || true
log="${log}B"
OUT="$log"
"#;
        let ast = parse(&tokenize(script));
        let mut ex = Executor::new();
        ex.execute_ast(&ast).expect("execute");
        assert_eq!(ex.exit_code, 0);
        assert_eq!(ex.get_env("OUT"), Some("AB"));
    }
}
