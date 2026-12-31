use super::*;

impl Executor {
    /// Execute an AST
    pub fn execute_command(&mut self, cmd: &CommandNode) -> Result<(), ExecuteError> {
        // rubash#3875: a fresh command dispatch opens a new pending
        // preopened generation — handles this command's walks park
        // stay adoptable across its gates, and its reject gate
        // retires the previous command's leftovers (see
        // Executor::preopened_generation).
        self.advance_preopened_generation();
        // rubash#4131: this dispatch's generation, captured for the
        // end-of-command retirement below (nested commands advance it
        // further; their parked leftovers carry later stamps and are
        // this command's to retire as well).
        let command_generation = self.preopened_generation.get();
        // rubash#2652: a command dispatched outside suppression owns
        // the terminal status from here — clear any stale
        // suppressed-terminal record from an earlier command in the
        // unit, so it cannot exempt this command's own failure (the
        // `false || false` shape: the first `false` records the
        // exemption, the last `false` must clear it before its own
        // gate fires). A command dispatched under suppression keeps
        // the record: its `with_errexit_suppressed` wrapper
        // re-records it from the outcome. A pass-through compound
        // clears here too, then re-records inside its body if its
        // terminal failure was suppressed.
        if self.suppress_errexit == 0 {
            self.errexit_suppressed_terminal.set(false);
        }
        // rubash#545 (cell 2): the command owns every input-procsub fd its
        // words materialize — expansion registers them into the scoped vec
        // and the close below runs at the command's very end, giving the
        // `/dev/fd/N` word form GNU's per-command lifetime (GNU closes a
        // command's process-substitution fds when the command finishes;
        // `a=(<(echo p9)); cat "${a[0]}"` then reports `No such file`).
        let procsub_fd_base = self.command_scoped_procsub_input_fds.len();
        // rubash#1646: watermark for this command's varredir_close
        // records — drained at the command's end below, when GNU's
        // undo_redirections would close them.
        let varredir_close_base = self.deferred_varredir_closes.len();
        let result = self.execute_command_with_procsub_scope(cmd, procsub_fd_base);
        // variables.c:6168-6177 sv_histtimefmt: a bind that leaves
        // HISTTIMEFORMAT existing arms readline's history_comment_char
        // ('#'), and no later unbind disarms it. GNU runs sv_histtimefmt
        // at bind time; this funnel is the engine's per-command
        // boundary, so a HISTTIMEFORMAT that exists as a command
        // completes latches the sticky arming here (rubash#3535).
        // Prefix (temporary) binds restore the variable before this
        // boundary, so apply_temporary_assignments latches them itself.
        if !self.shell_state.history_comment_char_armed
            && self.shell_state.env_vars.has_histtimeformat()
        {
            self.shell_state.history_comment_char_armed = true;
        }
        self.close_command_scoped_procsub_input_fds_from(procsub_fd_base);
        self.drain_deferred_varredir_closes(varredir_close_base);
        // rubash#4131: retire this command's unadopted preopened
        // redirect handles at the same boundary (see
        // Executor::retire_preopened_from_generation) — an in-process
        // builtin's parked handle otherwise stays open into the next
        // command's execution.
        self.retire_preopened_from_generation(command_generation);
        // rubash#3107: the dynamic associative variables' owner tables
        // (aliases, hashed_filenames) mutate without a mirror write, so
        // a materialized typed cell goes stale at this boundary;
        // reconcile it from the owner before the verifier below (and
        // before any later read trusts the cell). See
        // Executor::sync_dynamic_assoc_cells.
        self.sync_dynamic_assoc_cells();
        // Debug-only systemic regression net for the typed-cell ↔ mirror
        // invariant: after every command boundary every fresh (undirty)
        // structured array cell must still equal its mirror projection.
        // Cells carry a per-name freshness proof (rubash#1510) so an
        // untouched array is not re-proven element by element at every
        // boundary. Release builds compile this out.
        #[cfg(debug_assertions)]
        self.verify_typed_cells();
        result
    }

    /// Drop per-command redirect-target and assignment expansion memos so a
    /// re-executed AST node (loop body, function body, consecutive `&` jobs)
    /// expands fresh (GNU redir.c `do_redirections` / `redirection_expand`,
    /// rubash#4586), and commit any deferred arithmetic writes queued by
    /// `&self` redirect target expansion during the previous command.
    pub(in crate::executor) fn clear_command_expansion_memos(&mut self) {
        let m = self.redirect_target_memo.get_mut();
        if !m.is_empty() {
            m.clear();
        }
        let m = self.redirect_target_single_glob_match.get_mut();
        if !m.is_empty() {
            m.clear();
        }
        let m = self.redirect_target_arith_error.get_mut();
        if !m.is_empty() {
            m.clear();
        }
        let m = self.redirect_target_transport_spellings.get_mut();
        if !m.is_empty() {
            m.clear();
        }
        let m = self.redirect_target_node_spellings.get_mut();
        if !m.is_empty() {
            m.clear();
        }
        let m = self.assignment_expansion_memo.get_mut();
        if !m.is_empty() {
            m.clear();
        }
        self.apply_pending_subscript_writes();
    }

    fn execute_command_with_procsub_scope(
        &mut self,
        cmd: &CommandNode,
        procsub_fd_base: usize,
    ) -> Result<(), ExecuteError> {
        let _ = procsub_fd_base;
        use super::exec_profile::{ensure_init, PhaseTimer, P_COUNT, P_TOTAL};
        ensure_init();
        let _t_total = PhaseTimer::new(&P_TOTAL);
        if super::exec_profile::P_ENABLED.load(std::sync::atomic::Ordering::Relaxed) {
            P_COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        // GNU redir.c do_redirections expands each redirect word once per
        // command execution; drop the previous command's target memo so a
        // re-executed node (loop body, function body) expands fresh. The
        // memo clears use RefCell::get_mut (no runtime borrow bookkeeping)
        // on the per-command hot path.
        self.clear_command_expansion_memos();
        // Set the source line for every command, including commands inside a
        // DEBUG trap function. The trap action expands its call-site `$LINENO`
        // before entering that function, while the function body must see its
        // own source line (dbg-support2.tests).
        {
            let _t = PhaseTimer::new(&super::exec_profile::P_LINECMD);
            // #682 stamped-by-caller contract: the ast_exec loop stamps this
            // node's line pair immediately before the funnel call, and the
            // funnel's own stamp recomputes the identical value from the same
            // node and the unchanged ambient (GNU stamps line_number ONCE per
            // command — execute_cmd.c SET_LINE_NUMBER; rubash's reader-loop
            // stamp is that stamp, the funnel copy is redundant). Skip only
            // that copy: the flag is consumed on entry (nested execute_command
            // callers always stamp), and it is not honored when the trap-scope
            // branch below would stamp debug_trap_function_line instead — an
            // in-action command's funnel stamp differs from the loop's plain
            // stamp. A DEBUG fire / debugger seam between the loop stamp and
            // the funnel suppresses the flag at the setter (ast_exec), so the
            // post-trap restamp (GNU's :936 behavior after the action) runs.
            let pre_stamped = self.pre_stamped_line.replace(false);
            let trap_line_scope = self.debug_trap_running && self.shell_state.function_depth > 0;
            if !pre_stamped || trap_line_scope {
                if trap_line_scope {
                    if let Some(line) = self.debug_trap_function_line {
                        self.set_current_line_value(line);
                    } else {
                        self.set_current_line(cmd);
                    }
                } else {
                    self.set_current_line(cmd);
                }
            }
            self.set_current_command(cmd);
        }
        if let Some((expanded, route)) = self.static_simple_command(cmd) {
            match cmd.cached_command_text.plan().and_then(|plan| plan.files) {
                None => return self.execute_short_dispatch(expanded, route),
                Some(files) => {
                    if let Some(result) = self.execute_short_files(cmd, expanded, route, files) {
                        return result;
                    }
                }
            }
        }
        // GNU execute_cmd.c:826-828 (execute_command_internal): a shell
        // control structure carrying redirections records in the global
        // stdin_redir whether fd 0 is among them; the flag is sticky for the
        // structure's whole dynamic extent and eval.c:181 resets it per
        // reader command. Async `cmd &` consults it (execute_cmd.c:2837).
        // rubash#3605: a PIPELINE ELEMENT's own redirects never reach this
        // check in GNU — the element's execute_in_subshell consumed them in
        // do_redirections before re-dispatching (:1759-1764), so
        // command->redirects is NULL at :826 and the element child's
        // `|=pipe` verdict (execute_cmd.c:4570) survives: a pipe-fed
        // `for … done | cat` body keeps flag=1 even with the element's own
        // `< file` redirects. element_pipe_stdin stands in for that
        // consumption; consume it here (only a shell-control-structure
        // node — a `( )` element's marker must reach its own :1733 assign
        // in execute_subshell_command_with_redirects).
        let element_pipe_stdin = if command_is_shell_control_structure(cmd) {
            self.shell_state.element_pipe_stdin.replace(false)
        } else {
            false
        };
        if command_is_shell_control_structure(cmd)
            && !cmd.redirects.is_empty()
            && !element_pipe_stdin
        {
            self.shell_state
                .stdin_redir
                .set(cmd.redirects.iter().any(redirect_updates_stdin_redir));
        }
        let _t_heredoc = PhaseTimer::new(&super::exec_profile::P_HEREDOC);
        self.report_command_heredoc_errors(cmd)?;
        if let Some((name, message, status)) = self.parameter_heredoc_expansion_error(cmd) {
            let line = format!("{}{}: {}\n", self.diagnostic_prefix(), name, message);
            self.write_default_stderr(line.as_bytes())?;
            self.finish_heredoc_expansion_error(cmd, status)?;
            return Ok(());
        }
        drop(_t_heredoc);
        if self.command_parse_diagnostics(cmd)? {
            return Ok(());
        }

        // unixwin/niubash#481: the host REPL's bare-drive normalizer runs
        // only on its fast path; the grouped reader (`D:; pwd`), the
        // engine's own piped `-i` stdin driver (niubash#483), and nested
        // contexts the host AST pass does not descend into all reach this
        // dispatch with `D:` still a bare command word. Rewrite it to the
        // same `cd D:/` node the host pass emits — one semantic owner at
        // the funnel every route shares.
        if let Some(drive_root) = windows_drive::bare_windows_drive_command_root(cmd) {
            return self.execute_bare_windows_drive_command(cmd, drive_root);
        }

        // GNU execute_cmd.c:3231/3931 (execute_arith_command) and :4164
        // (execute_cond_command): arithmetic and conditional commands install
        // their operator spelling as this_command_name, and — unlike simple
        // commands — never clear it, so the label survives into the next
        // command's expansion window. These nodes dispatch through
        // execute_initial_command_node below and never reach the
        // simple-command install/clear logic.
        if cmd.arithmetic_command.is_some() {
            *self.shell_state.this_command_name.borrow_mut() = Some("((".to_string());
        } else if cmd.conditional_command.is_some() {
            *self.shell_state.this_command_name.borrow_mut() = Some("[[".to_string());
        }
        let _t_dispatch = PhaseTimer::new(&super::exec_profile::P_DISPATCH);
        if let Some(result) = self.execute_initial_command_node(cmd) {
            // Compound commands run through execute_initial_command_node and
            // bypass the errexit check in execute_materialized_command. A
            // failing subshell must still honor `set -e`: `(exit 17)` exits
            // the script (set-e1.sub). &&/||/! contexts already suppressed
            // errexit at the ast_exec call site.
            if cmd.subshell_command.is_some()
                && result.is_ok()
                && self.errexit_enabled()
                && self.errexit_is_active()
                && self.exit_code != 0
            {
                // rubash#720: GNU's user-subshell wait path adjudicates the
                // ERR trap BEFORE the errexit jump — execute_cmd.c:769-778
                // runs run_error_trap and :777-795 then jumps ERREXIT (that
                // site runs no ERR fire of its own), so `set -E; set -e;
                // trap 'echo E' ERR; (false)` prints E and exits 1. Under
                // the rubash#720 fork-collapse this frame performs no
                // wait-side adjudication at all (execute_cmd.c:662-663
                // skips wait_for) — the failure is observed one frame up.
                // rubash#1611: the timed-dispatch depth gate is the
                // same single-adjudication rule as in
                // execute_materialized_command's tail.
                // rubash#2482 face b: a pipeline element's root `( )`
                // gets no wait-side adjudication either — the depth
                // marker the stage installed names this frame (a
                // nested `( )` inside the body sits deeper, its
                // subshell_depth restored above the marker, and keeps
                // its fire).
                let element_root = self.subshell_element_root_depth.get()
                    == Some(self.shell_state.subshell_depth.get());
                if !self.subshell_fork_collapse.get()
                    && self.timed_dispatch_depth.get() == 0
                    && !element_root
                {
                    self.maybe_run_error_trap(cmd)?;
                }
                // rubash#1611: conversion of a completed subshell's
                // status, not a jump out of it — mark for
                // execute_time_ast_command's report adjudication.
                self.errexit_status_converted.set(true);
                // DE-06 (design 9.3; PLAN row 12): the errexit
                // decision — park a selected `set -e` filter here,
                // before the exit path. The gate matches the ERR
                // fire above exactly: under fork collapse the
                // death is adjudicated at the region close (whose
                // promotion parks, after the wait-side ERR fire),
                // and a timed death is decided by the time branch.
                if !self.subshell_fork_collapse.get()
                    && self.timed_dispatch_depth.get() == 0
                    && !element_root
                {
                    self.debugger_note_exception_site(
                        crate::debugger::ExceptionKind::Errexit,
                        self.exit_code,
                        None,
                    )?;
                }
                return Err(self.errexit_exit(self.exit_code));
            }
            // rubash#2659: GNU execute_cmd.c:854-883 — a compound
            // command's OWN do_redirections failure is an ordinary
            // command failure: run_error_trap under was_error_trap,
            // then the ERREXIT jump (the simple-command twin sits at
            // execute_cmd.c:993-1010). The compound wrappers propagate
            // that failure as an IoError with the
            // compound_redirect_failed mark set (prepare pass /
            // with_command_input_redirects); unconverted, it bubbles
            // to the ast_exec loop, whose IoError arm only reports it
            // and whose Ok-path adjudication treats these compounds'
            // status as body-produced — no ERR trap, no errexit.
            // Convert it here, at the funnel that dispatched the
            // compound: report the diagnostic once, record status 1,
            // fire the ERR trap, and take the errexit exit when
            // errexit is active. The fire call's own gates keep
            // inverted, and-or and suppressed contexts exempt, and
            // its fired-at-dispatch record keeps a caller's own look
            // (the loop's, for the pass-through forms) from firing a
            // second time. Unmarked IoErrors are body-stage failures
            // and keep the passthrough below.
            // rubash#1611 + PR #3269 review R1: inside a timed
            // dispatch this conversion must NOT intercept at all.
            // err_trap_fired_at_dispatch means "the ERR trap already
            // fired at dispatch" (the #2117 suppression gate in
            // maybe_run_error_trap) — setting it without firing, and
            // converting the failure into an Ok completion, blocks
            // the ast_exec time branch's own adjudication look, so
            // the timed compound's redirect failure lost its ERR
            // trap entirely (the timed branch of this conversion did
            // exactly that when first written). Let the marked
            // IoError propagate in its unconverted shape instead:
            // the time branch reports it once (report_io_error_routed
            // records status 1) and adjudicates ERR / errexit
            // against the final status, exactly as the pre-#2659
            // base did.
            // rubash#3325: the passthrough is the timed command's own
            // redirect failure (nested lists mask the depth) — record it
            // so the time branch keeps the adjudication for it.
            if self.timed_dispatch_depth.get() > 0
                && self.compound_redirect_failed.get()
                && matches!(result, Err(ExecuteError::IoError(_)))
            {
                self.timed_root_redirect_failure.set(true);
            }
            if self.timed_dispatch_depth.get() == 0 && self.compound_redirect_failed.get() {
                if let Err(ExecuteError::IoError(error)) = &result {
                    self.report_io_error_routed(cmd, error)?;
                    self.exit_code = 1;
                    self.maybe_run_error_trap(cmd)?;
                    // The comment two paragraphs up promises the
                    // fired-at-dispatch record for exactly this fire —
                    // without it the list loop's own adjudication look
                    // fires the same command's trap a second time
                    // (`[[ x = x ]] </bad` double-fired; rubash#3553).
                    self.err_trap_fired_at_dispatch.set(true);
                    if self.errexit_enabled() && self.errexit_is_active() {
                        return Err(self.errexit_exit(1));
                    }
                    return Ok(());
                }
            }
            return result;
        }

        // rubash#1805: parse.y's timespec production is recursive
        // (pipeline_command: timespec pipeline_command), so a
        // TimeCommand wrapper can sit under another timed frame and
        // reach this funnel directly through the outer frame's inner
        // dispatch, without passing the execute_ast list loop that
        // normally dispatches timed commands. Execute it here — the
        // funnel every route shares — instead of letting the
        // empty-words arm below mistake the wrapper (which carries no
        // words of its own) for a null command and silently drop the
        // whole timed command.
        if let Some(time_command) = &cmd.time_command {
            return self.execute_time_ast_command(time_command);
        }

        if let Some(result) = self.execute_bare_hot_test_command(cmd) {
            return result;
        }

        // Everything past the compound/time dispatch above is a simple
        // command. GNU execute_cmd.c:4952 clears this_command_name when ANY
        // simple command completes (the unwind protect at :4796 is discarded,
        // not run — there is no restore), so the guard is unconditional here
        // and its Drop covers every exit path below.
        let _this_command_name_guard = ThisCommandNameGuard {
            slot: self.shell_state.this_command_name.clone(),
        };
        if cmd.words.is_empty() {
            // execute_cmd.c:4629-4631: expansion left no words — the label is
            // NULLed before the null command's own assignments expand.
            *self.shell_state.this_command_name.borrow_mut() = None;
            *self.shell_state.expansion_command_name.borrow_mut() = None;
            let result = self.execute_empty_words_command(cmd, None);
            // GNU execute_cmd.c:4625-4640: with WORDS==0 the null command
            // path binds `$_` to the null string (4638 bind_lastarg((char
            // *)NULL)) after the command (including its assignment
            // expansions) runs — in the current shell, so `x=$(: sub)`
            // leaves `$_`="" in the parent.
            if result.is_ok() {
                self.bind_underscore("");
            }
            return result;
        }

        if let Some((name, message, status)) = self.parameter_heredoc_expansion_error(cmd) {
            let mut stderr = Vec::new();
            writeln!(
                &mut stderr,
                "{}{}: {}",
                self.diagnostic_prefix(),
                name,
                message
            )?;
            self.write_default_stderr(&stderr)?;
            self.finish_heredoc_expansion_error(cmd, status)?;
            return Ok(());
        }

        // GNU separates `name[sub]=value` prefixes from the command words
        // before expanding anything (subst.c:13219 separate_out_assignments)
        // and assign_in_env (variables.c:3536) then rejects them unexpanded.
        let mut rejected_prefix = Vec::new();
        let prefix_stripped;
        let command_only = if cmd.arithmetic_command.is_none()
            && command_word_is_array_element_assignment(cmd, 0)
        {
            (prefix_stripped, rejected_prefix) =
                self.strip_invalid_env_assignment_prefixes_collecting(cmd);
            &*prefix_stripped
        } else {
            cmd
        };

        self.validate_command_parameter_expansions(command_only)?;

        if self.execute_parser_level_alias(cmd)? {
            return Ok(());
        }
        let with_prefix = cmd;
        let cmd = command_only;

        // GNU subst.c:12494-12535 (expand_word_list) with `set -k`
        // (flags.c `place_keywords_in_env`): once the leading assignment run
        // is split off, every remaining `name=value` word is moved onto the
        // assignment list, so it reaches the temporary environment instead of
        // the command's argument list. When the harvest leaves no command word
        // behind the command is assignment-only and the assignments persist in
        // the shell (varenv.tests lines 42-49 and 70-88: `set -k` then
        // `a=5 b=6 $CHMOD c=7 $MODE d=8 $FN e=9`).
        let keep_temporary_cmd = self.command_with_keep_temporary_assignments(cmd);
        let cmd = match keep_temporary_cmd {
            Some(ref materialized) => materialized,
            None => cmd,
        };

        // GNU execute_cmd.c execute_arith_command: the `(( ... ))`
        // expression is expanded once (expand_arith_string, parameter and
        // command substitutions only — no word splitting/globbing) and the
        // expanded text is handed to evalexp. Rubash's evaluator performs
        // that expansion itself on the raw captured expression
        // (eval_arithmetic_command_value), so running the generic word
        // expansion on cmd.words here would expand `$RANDOM`/`$(...)`
        // TWICE — the first draws discarded, the second evaluated
        // (arith3.sub `(( dice[$RANDOM...]++ ))` lost its dice[6]/dice[7]
        // hits to doubled draws).
        // Borrowed for `(( ))`: nothing below rewrites it without aliases or
        // here-document bodies, and the node clone was a large share of it.
        let mut expanded = if cmd.arithmetic_command.is_some() {
            Cow::Borrowed(cmd)
        } else {
            // rubash#3605: GNU raises comsub_ignore_return around
            // expand_words when the command carries CMD_IGNORE_RETURN
            // (execute_cmd.c:4616; the flag arrives via :655-656 or the
            // :917 ignore_return||invert arm), so command substitutions
            // spawned by this expansion stamp CMD_IGNORE_RETURN on
            // every body command (builtins/evalstring.c:496). Only the
            // command-word expansion raises it — redirect expansion is
            // outside the bracket (verified: `! cat < <(set -e; false;
            // echo x)` stays empty under 5.3.20).
            if self.suppress_errexit > 0 {
                self.comsub_ignore_return += 1;
            }
            let expansion_result = self.expand_command_words(cmd);
            if self.comsub_ignore_return > 0 {
                self.comsub_ignore_return -= 1;
            }
            match expansion_result {
                Ok(expanded) => Cow::Owned(expanded),
                // GNU expr.c expr_streval: an unbound variable under `set -u`
                // raises FORCE_EOF from ANY expansion position — the word
                // expansion's DISCARD classification (ExpansionFailure) must
                // not downgrade it — EXCEPT in the interactive reader, where
                // expr.c:1208-1216 takes `jump_to_top_level (DISCARD)` (the
                // command is abandoned with status 1 and the session keeps
                // reading). `$((missing+1))` as a command argument abandons
                // the command list and exits the noninteractive shell (127
                // under `-c` via shell.c:1471, 1 in script mode; probe
                // 2026-09-27).
                Err(ExecuteError::ExpansionFailure(_))
                    if self.shell_state.arithmetic_nounset_error.replace(false) =>
                {
                    self.shell_state.arithmetic_expansion_error.set(false);
                    if self.expansion_error_is_interactive_discard() {
                        self.note_unit_expansion_error_discard();
                        self.exit_code = 1;
                        return Err(ExecuteError::ExpansionFailure(1));
                    }
                    let code = self.expansion_fatal_status();
                    self.exit_code = code;
                    return Err(ExecuteError::ExitCode(code));
                }
                Err(error) => return Err(error),
            }
        };
        if rejected_prefix.is_empty() {
            Self::note_simple_command_plan(cmd, &expanded);
            if let Cow::Owned(ref mut node) = expanded {
                if let Some(result) = self.execute_expanded_short(cmd, node) {
                    return result;
                }
            }
        }
        // Same FORCE_EOF mapping when word expansion completed without an
        // error result but latched the nounset flag. The `(( ))` command
        // form keeps its own check in command_dispatch_late.
        if self.shell_state.arithmetic_nounset_error.replace(false) {
            self.shell_state.arithmetic_expansion_error.set(false);
            if self.expansion_error_is_interactive_discard() {
                self.note_unit_expansion_error_discard();
                self.exit_code = 1;
                return Err(ExecuteError::ExpansionFailure(1));
            }
            let code = self.expansion_fatal_status();
            self.exit_code = code;
            return Err(ExecuteError::ExitCode(code));
        }
        if let Some(code) = self.current_shell_substitution_exit.take() {
            // A `${ ...; exit N; }` body aborts the enclosing (sub)shell with
            // N (GNU subst.c nofork exit propagation; comsub26.sub line 32).
            self.exit_code = code;
            return Err(ExecuteError::ExitCode(code));
        }
        // rubash#3756: the verdict is the LATCH, not the per-substitution
        // status slot — a later substitution in the same word list
        // overwrites `last_command_substitution_status' with its own
        // child exit (the documented left-to-right `$?' overlay), which
        // used to mask a fatal `$(' body error and let the command run
        // (`echo $(case x in a|) $(echo ok)' printed `ok'). GNU's body
        // grammar failure is read-time and fatal for the enclosing
        // command (parse.y:4451 parse_comsub -> DISCARD), so the latch
        // alone decides; `status == Some(2)' is implied — every latch
        // site sets it (report_comsub_body_error_if_any,
        // function_substitute, the heredoc-overflow arm).
        if self.last_command_substitution_parse_error.get() {
            // A BACKTICK body's parse error killed only the substituted
            // child (GNU subst.c string_locale -> parse_and_execute: the
            // child reports `command substitution: line N: ...' at its own
            // parse and exits 2). The substitution is empty, status 2
            // becomes the command's status (an assignment keeps it in $?,
            // GNU `x=\`case x in\`` -> $?=2), and the script continues —
            // no `syntax error in command substitution' escalation, which
            // is the read-time `$(`-body failure shape (issue #515).
            if self
                .last_command_substitution_parse_error_backtick
                .replace(false)
            {
                self.last_command_substitution_parse_error.set(false);
            } else {
                self.mark_parse_error();
                // rubash#2751: when the body site already printed the
                // diagnostic in GNU's read-time shape, that report is
                // the whole story — GNU has no second escalation line,
                // at any nesting depth. The latch paths that never
                // reached a reporting site keep the escalation.
                if self.last_command_substitution_error_reported.replace(false) {
                    self.comsub_error_reported_out.set(true);
                } else {
                    eprintln!(
                        "{}syntax error in command substitution",
                        self.parser_error_prefix()
                    );
                }
                // rubash#2787: the command's exit status stays the
                // substitution's 2 only for contained routes; the
                // abort out of a top-level `-c` string carries the
                // run_one_command FORCE_EOF remap to 127
                // (shell.c:1471-1472) via comsub_parse_error_abort_status.
                let abort_status = self.comsub_parse_error_abort_status();
                self.exit_code = abort_status;
                self.last_command_substitution_status.set(None);
                return Err(ExecuteError::ExitCode(abort_status));
            }
        }
        let original_words_had_command_substitution = cmd
            .word_metadata
            .iter()
            .any(|metadata| metadata.raw.contains("$(") || metadata.raw.contains('`'));
        // perf17: GNU consults the alias table itself (parse.y:3249
        // alias_expand_token -> find_alias, a hash lookup) — with an empty
        // table no word expands, so "did alias expansion change the words"
        // is answered by that one emptiness test. The deep Vec<String>
        // clone of every command's expanded words (and the raw-word Vec
        // that feeds the expansion) existed only to answer the question
        // after the fact; with an empty table
        // apply_alias_expansion_after_word_expansion is an identity move
        // (its own aliases.is_empty() fast path), so the comparison is
        // constant-false and the clone is dead weight.
        let aliases_empty = self.aliases_inactive();
        let original_raws: Vec<Option<&str>> = if aliases_empty {
            Vec::new()
        } else {
            cmd.word_metadata
                .iter()
                .map(|metadata| Some(metadata.raw.as_str()))
                .collect()
        };
        let pre_alias_words = (!aliases_empty).then(|| expanded.words.clone());
        // rubash#4755: the command word's RAW text, captured before
        // expansion materializes its DATA_BACKSLASH carriers — the
        // rule-(b) fallback below re-derives carrier presence from it
        // (quoted forms carry no carrier and never trigger).
        let command_word_raw = cmd
            .word_metadata
            .first()
            .map(|metadata| metadata.raw.clone());
        let alias_expanded = match expanded {
            Cow::Borrowed(node) if aliases_empty => {
                self.alias_introduced_words.set(0);
                Cow::Borrowed(node)
            }
            node => Cow::Owned(
                self.apply_alias_expansion_after_word_expansion(node.into_owned(), &original_raws),
            ),
        };
        let alias_expansion_changed_words = match pre_alias_words {
            Some(pre) => alias_expanded.words != pre,
            None => false,
        };
        // rubash#3019: the null-command path is only legitimate when the
        // words vanished WITHOUT an expansion-error verdict — a `bad
        // substitution`/`missing }` latch means expand_words failed
        // (subst.c:10273-10288 -> expand_wdesc_error -> DISCARD), so the
        // command must fall through to abort_on_expansion_errors and take
        // status 1 instead of the null command's 0.
        if alias_expanded.words.is_empty()
            && !self.shell_state.arithmetic_expansion_error.get()
            && !self.shell_state.parameter_bad_substitution.get()
            && !self.no_closing_brace_failure.get()
        {
            // No command word is left, so the prefix is not a temporary
            // environment: GNU binds it in the shell (subst.c:13219, the
            // `new_list == 0` argument of do_assignment_statements).
            if !rejected_prefix.is_empty() {
                let prefix_len = with_prefix.words.len() - cmd.words.len();
                let mut statement = with_prefix.clone();
                statement.words.truncate(prefix_len);
                statement
                    .word_metadata
                    .retain(|metadata| metadata.word_index < prefix_len);
                statement
                    .array_element_assignments
                    .retain(|element| element.word_index.is_none_or(|index| index < prefix_len));
                return self.execute_command_with_procsub_scope(&statement, procsub_fd_base);
            }
            // GNU execute_simple_command (execute_cmd.c): a simple command
            // whose words all expand to nothing is still executed as a null
            // command - its redirections run and create/truncate their
            // targets with status 0 (redir.tests: `$EXIT > $TMPDIR/file`
            // must create the file, and `exit 3 | $EXIT > file` reports
            // status 0 for the null side, not command-not-found).
            if !cmd.assignments.is_empty()
                || command_has_redirect(cmd)
                || !cmd.redirects.is_empty()
                || cmd.heredoc.is_some()
                || cmd.here_string.is_some()
            {
                // rubash#1661: the vanished words' substitution status
                // is this null command's status seed (consumed here,
                // where the bare arm below reads the same channel). The
                // channel is only attributable when this command's own
                // words carried a substitution — otherwise it may hold
                // a previous command's leftover, and the seed stays
                // None (the pre-#1661 behavior for those shapes).
                let vanished_status = if original_words_had_command_substitution {
                    self.last_command_substitution_status.take()
                } else {
                    None
                };
                // rubash#2761: GNU's words==0 check
                // (execute_cmd.c:4626-4640) runs on the EXPANDED word
                // list, which is empty here — but `cmd` still carries
                // the raw words, and the null-command path decides
                // on them (the heredoc fork classifier reads the
                // effective word). Hand it the node as GNU sees it:
                // wordless, so `$EMPTY 3<<EOF` classifies under
                // execute_null_command's force-fork rule (no fd-0
                // redirect -> the body expands in the shell and
                // `:=` persists) instead of as an external
                // command's forked expansion.
                let mut vanished_cmd = cmd.clone();
                vanished_cmd.words.clear();
                return self.execute_empty_words_command(&vanished_cmd, vanished_status);
            }
            if let Some(status) = self.last_command_substitution_status.get() {
                self.exit_code = status;
                self.last_command_substitution_status.set(None);
            } else {
                // GNU execute_cmd.c:4625-4640 execute_simple_command: with
                // WORDS == 0 the command dispatches to execute_null_command
                // (execute_cmd.c:4203), which performs no command lookup and
                // returns 0 — the status does NOT keep the previous
                // command's value (`false; "${arr[@]}"` is status 0,
                // rubash#134). Only a command substitution inside the
                // vanished words can still impose its own status.
                self.exit_code = 0;
            }
            // GNU execute_cmd.c:4638 bind_lastarg((char *)NULL): a null
            // command binds `$_` to the null string.
            self.bind_underscore("");
            if self.errexit_enabled() && self.errexit_is_active() && self.exit_code != 0 {
                // rubash#1661: GNU adjudicates the ERR trap for a failed
                // simple command before the ERREXIT jump (execute_cmd.c
                // run_error_trap ahead of the errexit exit) — a null
                // command carrying a failed substitution's status is a
                // failed simple command, so `set -e; trap 'echo T' ERR;
                // $(false)` prints T and exits 1. The assignment/
                // redirect forms convert at execute_empty_words_command's
                // tail (rubash#1171); this bare arm converts here.
                // maybe_run_error_trap's own gates keep the exempt
                // shapes (inverted, and-or, suppressed) silent.
                // rubash#1611: inside a timed dispatch the fire is
                // deferred to the ast_exec time branch, which performs
                // the single trap adjudication for the completed timed
                // command — an unguarded fire here double-fired
                // `time $(false)` (ERRFIRED x2, GNU x1). The conversion
                // mark below is what lets execute_time_ast_command
                // treat this ExitCode as a completion, exactly like
                // the dispatch-level conversion sites.
                if self.timed_dispatch_depth.get() == 0 {
                    self.maybe_run_error_trap(cmd)?;
                }
                // rubash#1611: conversion of a completed command's
                // status — mark for execute_time_ast_command.
                self.errexit_status_converted.set(true);
                // DE-06 (design 9.3; PLAN row 12): the errexit
                // decision — park a selected `set -e` filter here,
                // before the exit path (timed deaths park at the
                // time branch's promotion instead).
                if self.timed_dispatch_depth.get() == 0 {
                    self.debugger_note_exception_site(
                        crate::debugger::ExceptionKind::Errexit,
                        self.exit_code,
                        None,
                    )?;
                }
                return Err(self.errexit_exit(self.exit_code));
            }
            return Ok(());
        }
        let mut cmd = alias_expanded;
        // GNU execute_simple_command expands the word list before overwriting
        // this_command_name (execute_cmd.c:4617 vs :4800), so expansion-time
        // declaration diagnostics still see the enclosing invocation's label
        // (`f` for the first command of `f`). Capture that expansion-time
        // label, then install the command word for the command's dynamic
        // extent; the guard created above performs the unconditional
        // return_result clear at execute_cmd.c:4952 on every exit path.
        // Compound commands never reach this point and therefore preserve
        // the caller's label while their first simple command is expanded.
        *self.shell_state.expansion_command_name.borrow_mut() =
            self.shell_state.this_command_name.borrow().clone();
        if let Some(word) = cmd.words.first() {
            *self.shell_state.this_command_name.borrow_mut() = Some(word.clone());
        }
        self.abort_on_expansion_errors()?;
        // GNU redir.c do_redirections: here-document bodies and the
        // here-string word are expanded after the command words and before
        // the command runs; an expansion error there aborts the command
        // with the same expand_word_error classification. Expand once here
        // and mark the results so the stdin paths return them verbatim
        // instead of re-running embedded substitutions.
        let has_stdin_bodies =
            cmd.heredoc.is_some() || !cmd.heredoc_redirects.is_empty() || cmd.here_string.is_some();
        let heredoc_forked_exit = if has_stdin_bodies {
            self.preexpand_command_stdin(cmd.to_mut())
        } else {
            None
        };
        // rubash#2763: take the main-shell latch NOW, before
        // abort_on_expansion_errors can return early — otherwise a
        // funsub `exit` latched by a main-shell body would leak into
        // the next command on the arithmetic-error path.
        let heredoc_main_shell_exit = self.current_shell_substitution_exit.take();
        self.abort_on_expansion_errors()?;
        if let Some(code) = heredoc_main_shell_exit {
            // A `${ ...; exit N; }` inside a heredoc body that expands
            // in the MAIN shell (builtin/function target,
            // execute_cmd.c:5606 execute_builtin_or_function) aborts
            // the enclosing shell with N (GNU probes A/C: `read x` /
            // `:` print nothing further, rc 42). The latch's consume
            // point is the command carrying the body, right after its
            // stdin pre-expansion (the GNU do_redirections point,
            // redir.c:348) — not the next command.
            self.exit_code = code;
            return Err(ExecuteError::ExitCode(code));
        }
        if let Some(code) = heredoc_forked_exit {
            // A `${ ...; exit N; }` inside a heredoc body that expands
            // in the FORKED child (disk command, execute_cmd.c:5522
            // execute_disk_command) kills the child during
            // do_redirections before the command execs (GNU probe G:
            // `cat` never prints the body's `hello`), so the command
            // never runs and N is its status; the script continues
            // (GNU probe B: B2 prints status=42, B3 runs).
            self.exit_code = code;
            return Ok(());
        }

        // Redirect-word expansion errors (`nounset`, `:?`, bad
        // substitution) and `:=` bindings are handled in ordered
        // do_redirections order inside `reject_invalid_redirects`
        // (redir.c:298 redirection_expand -> expand_words_no_vars),
        // preserving fd-2 diagnostic routing, compound line prefixes,
        // and external-command child containment.
        //
        // rubash#3969: a brace product carrying an unclosed raw
        // backquote fails redirection_expand the same way a command
        // word fails (redir.c:298 redirection_expand ->
        // expand_words_no_vars -> expand_word_internal's '`' case,
        // subst.c:11587 `bad substitution: no closing "`" in …` ->
        // expand_word_error DISCARD). The verdict must land before
        // the file is opened; the diagnostic is the same tail the
        // word path reports, and the Err abandons the command list.
        for redirect in cmd.redirects.iter().chain(
            [
                cmd.redirect_in.as_deref(),
                cmd.redirect_out.as_deref(),
                cmd.append.as_deref(),
                cmd.redirect_err.as_deref(),
                cmd.redirect_err_append.as_deref(),
            ]
            .into_iter()
            .flatten(),
        ) {
            if redirect.kind == crate::parser::RedirectKind::HereDoc {
                continue;
            }
            let target = redirect.target.as_str();
            if (target.starts_with(">(") || target.starts_with("<(")) && target.ends_with(')') {
                continue;
            }
            for product in super::command_prepare::expand_braces_with_optional_raw_tagged(
                target,
                Some(&redirect.target_metadata.raw),
            ) {
                if let Some(tail) = &product.unclosed_backquote_tail {
                    self.report_brace_product_backquote_failure(tail);
                    // The latch consumers above this pre-pass already
                    // ran; consume the verdict here and surface it as the
                    // command-level expand_word_error GNU's DISCARD
                    // produces (subst.c:13093-13110) — the reader-level
                    // abort keeps `{ echo x > {a..A}y; }; echo after`
                    // from running `after` where the bare Err would be
                    // absorbed at the group boundary.
                    self.shell_state.parameter_bad_substitution.set(false);
                    self.shell_state.bad_substitution_discard_only.set(false);
                    self.shell_state.bad_substitution_reported.set(false);
                    self.raise_evalerror_abort();
                    self.exit_code = 1;
                    self.command_expansion_failed.set(true);
                    return Err(ExecuteError::ExpansionFailure(1));
                }
            }
        }
        if alias_expansion_changed_words
            && !original_words_had_command_substitution
            && self.execute_alias_expanded_syntax(&cmd)?
        {
            return Ok(());
        }
        // Unquoted command substitutions can disappear during word
        // expansion. A command that started as `name=$(...)` may therefore
        // become assignment-only and must still apply the assignment and its
        // redirections.
        if cmd.words.is_empty() {
            // rubash#1661: same attributable-seed rule as the
            // expansion-time vanished-words arm above — this site is
            // reached by commands that started as `name=$(...)` and
            // became assignment-only, whose substitution status word
            // expansion left in the channel.
            let vanished_status = if original_words_had_command_substitution {
                self.last_command_substitution_status.take()
            } else {
                None
            };
            return self.execute_empty_words_command(&cmd, vanished_status);
        }

        // GNU redir.c do_redirections → redir_varassign (redir.c:1133-1166):
        // a `{var}` redirection allocates a fresh descriptor and assigns
        // its number to var for every simple command — builtins, functions
        // and external commands alike — before the command runs. Apply
        // them once here, ahead of dispatch; a failed redirect aborts the
        // command (do_redirections returns on the first error). `exec`
        // owns its fd_var redirects itself (execute_stdio_only_exec_redirect
        // applies them in list order with persistent semantics), so it is
        // excluded here.
        let fd_var_walk_undoable = self.fd_var_walk_undoable(&cmd);
        if cmd.words.first().map(String::as_str) != Some("exec")
            && !self.command_is_assignment_only_statement(&cmd)
            && self.apply_dynamic_fd_var_redirects(&cmd, true, fd_var_walk_undoable)?
        {
            // rubash#2125: the applier rendered the diagnostic and set
            // status 1, but the failure never becomes an IoError at the
            // #2082 conversion arm below — apply_dynamic_fd_var_redirects
            // swallows it into its bool. GNU reaches the same failure
            // through redir_varassign inside do_redirections, whose
            // EX_REDIRFAIL return (execute_cmd.c:5613) takes the
            // execute_cmd.c:4865-4875 jump for a special builtin in a
            // posixly_correct non-interactive shell: convert here, at
            // the applier's call site, under the #2082 gate. The jump
            // is an Err, so tested contexts do not contain it and the
            // ERR trap never runs — exactly the plain-redirect channel.
            if self.posix_special_redirect_failure_exits(&cmd) {
                return Err(ExecuteError::ExitCode(1));
            }
            return Ok(());
        }

        // The rejected `var[0]=X` prefixes were taken off before expansion;
        // sh_invalidid (builtins/common.c:208) reports them here and the
        // remaining command still runs.
        for line in &rejected_prefix {
            let _ = std::io::stderr().write_all(line.as_bytes());
        }
        let mut cmd = Cow::Borrowed(&*cmd);

        // rubash#4755 rule (b): a command word carrying an unquoted
        // DATA_BACKSLASH carrier (`b\uiltin`, `ec\ho`, `l\s`) whose
        // LITERAL form resolves nowhere (no function, no builtin, no
        // path/PATH hit — the #2919 literal lookup, which always wins
        // when it hits) is re-dispatched under its GNU dequoted form,
        // exactly once, through the normal dispatch order below. The
        // rewrite happens here, ahead of every dispatch class, so the
        // dequoted name takes the same function -> builtin -> PATH
        // order GNU uses; when neither form resolves the dequoted word
        // stays, so the 127 diagnostic names the GNU spelling. Alias
        // expansion already ran on the raw word above (a word with a
        // carrier is not an alias name, matching GNU), and an
        // alias-rewritten command is a different word entirely, so the
        // fallback only applies when alias expansion changed nothing.
        // rubash#5175: the rewrite is a COMMAND-word rewrite. When the
        // leading word is an array-element assignment the statement is
        // assignment-only (prefix forms in front of a real command word
        // were stripped above) and the expanded first word is the
        // assignment text itself — its value bytes are data and must
        // reach the assignment untouched.
        if !alias_expansion_changed_words && !command_word_is_array_element_assignment(&cmd, 0) {
            if let Some(word) = cmd.words.first().cloned() {
                if let Some(dequoted) = super::command_prepare::midword_backslash_fallback_word(
                    self,
                    &word,
                    command_word_raw.as_deref(),
                ) {
                    if let Some(first) = cmd.to_mut().words.first_mut() {
                        *first = dequoted;
                    }
                }
            }
        }

        let dispatch_result = if let Some(result) = self.execute_hot_test_builtin_command(&cmd) {
            result
        } else if let Some(result) = self.execute_function_command_invocation(&cmd) {
            result
        } else if self
            .execute_assignment_or_comment_command(&cmd, original_words_had_command_substitution)?
        {
            Ok(())
        } else if !command_needs_process_substitution_materialization(&cmd) {
            self.execute_materialized_command(&cmd, ProcessSubstitutionFiles::default())
        } else {
            match self.command_with_process_substitution_files(&cmd) {
                Ok((materialized_cmd, process_substitution_files)) => {
                    self.execute_materialized_command(&materialized_cmd, process_substitution_files)
                }
                Err(error) => Err(error),
            }
        };
        self.finish_simple_dispatch(&cmd, dispatch_result)
    }

    /// Report a dispatched simple command's own redirection failure.
    pub(in crate::executor) fn finish_simple_dispatch(
        &mut self,
        cmd: &CommandNode,
        dispatch_result: Result<(), ExecuteError>,
    ) -> Result<(), ExecuteError> {
        match dispatch_result {
            // GNU redir.c:135 redirection_error (from redir.c:260
            // do_redirections) reports a failed redirect open through the fd
            // 2 binding the command's earlier redirections already applied —
            // not the shell's default stderr — so `cat 2>/dev/null < /missing`
            // stays silent in default, posix and comsub contexts alike
            // (issue #250). Closed-output errors keep propagating for the
            // pipeline machinery to observe (is_closed_output_io_error).
            Err(ExecuteError::IoError(error))
                if !super::ast_exec::is_closed_output_io_error(&error) =>
            {
                let mut stderr = Vec::new();
                // GNU redir.c:135 redirection_error is internal_error
                // (error.c:149-176) via error_prolog: the prefix honors
                // gnu_errfmt (rubash#1038). The LINE in the prolog is the
                // one do_redirections sees (execute_cmd.c:854): the
                // ambient line for a compound in the ambient class, the
                // completion line for cm_arith / cm_cond — see
                // Executor::compound_redirect_error_prefix (rubash#3183).
                // When the special prefix's identification fails the
                // funnel-stamped composition below runs unchanged.
                let special_prefix = self.compound_redirect_error_prefix(cmd);
                let mut special_handled = false;
                if special_prefix != self.error_prefix() {
                    writeln!(
                        &mut stderr,
                        "{}{}",
                        special_prefix,
                        crate::posix_errors::message(&error)
                    )?;
                    if self
                        .failing_open_redirect_index_with_prefix(cmd, &stderr, &special_prefix)
                        .is_some()
                    {
                        let _ = self.write_redirect_diagnostic_routed_with_prefix(
                            cmd,
                            &stderr,
                            &special_prefix,
                        );
                        special_handled = true;
                    } else {
                        stderr.clear();
                    }
                }
                if !special_handled {
                    writeln!(
                        &mut stderr,
                        "{}{}",
                        self.error_prefix(),
                        crate::posix_errors::message(&error)
                    )?;
                    self.write_redirect_diagnostic_routed(cmd, &stderr)?;
                }
                self.exit_code = 1;
                // rubash#2082: GNU execute_cmd.c:4865-4875 — the failure
                // above is execute_builtin_or_function's do_redirections
                // returning EX_REDIRFAIL (execute_cmd.c:5613), and for a
                // special builtin in a posixly_correct non-interactive
                // shell the conversion is an immediate
                // jump_to_top_level (ERREXIT) at status
                // EXECUTION_FAILURE. The jump fires inside
                // execute_simple_command, so tested contexts (||, if
                // conditions, `!`) do not contain it and the caller's
                // ERR-trap check (execute_cmd.c:994) is never reached:
                // exit WITHOUT the ERR trap the errexit conversion
                // below would fire. The diagnostic printed above is the
                // redirection_error report GNU emits before the jump
                // (redir.c:135).
                if self.posix_special_redirect_failure_exits(cmd) {
                    return Err(ExecuteError::ExitCode(1));
                }
                if self.errexit_enabled() && self.errexit_is_active() {
                    // rubash#1171 (same class): a redirect-failed simple
                    // command is a failed command — GNU fires the ERR
                    // trap before the ERREXIT jump; the Ok path below
                    // lets the ast_exec loop fire instead.
                    // rubash#1611: inside a timed dispatch the ERR trap
                    // is adjudicated once by the ast_exec time branch
                    // (rubash#1277) — firing here too would double it.
                    if self.timed_dispatch_depth.get() == 0 {
                        self.maybe_run_error_trap(cmd)?;
                    }
                    // rubash#1611: the command completed (with a
                    // redirection failure status) — mark the conversion
                    // for execute_time_ast_command.
                    self.errexit_status_converted.set(true);
                    // DE-06 (design 9.3; PLAN row 12): the errexit
                    // decision — park a selected `set -e` filter
                    // here, before the exit path (timed deaths park
                    // at the time branch's promotion instead).
                    if self.timed_dispatch_depth.get() == 0 {
                        self.debugger_note_exception_site(
                            crate::debugger::ExceptionKind::Errexit,
                            1,
                            None,
                        )?;
                    }
                    return Err(self.errexit_exit(1));
                }
                Ok(())
            }
            other => other,
        }
    }
}
