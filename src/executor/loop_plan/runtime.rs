use super::*;

impl Executor {
    /// State admission (7.3): does the CURRENT shell state let the plan
    /// stand in for the walker for these command shapes? Re-run whenever the
    /// armed epoch moved. Every input read here has a bump site (see the
    /// duty table, section E); the checks that could not be proven covered
    /// are re-evaluated live at every list entry instead
    /// ([`Self::plan_list_entry_ok`]).
    fn plan_state_admits(&self, cmds: &[PlanKind]) -> bool {
        super::exec_profile::ensure_init();
        if super::exec_profile::P_ENABLED.load(Ordering::Relaxed)
            || super::profiler::session_active()
        {
            return false;
        }
        let env = &self.shell_state.env_vars;
        if PLAN_OFF_OPTIONS
            .iter()
            .any(|name| env.shell_option_enabled(name))
            || self.posix_mode_enabled()
            || crate::builtins::shopt::option_enabled(env, "extdebug")
            || !self.shell_state.aliases.is_empty()
            || self.debugger_session_here()
        {
            return false;
        }
        if env.has_loop_blocking_trap() {
            return false;
        }
        let mut used = [false; 3];
        for cmd in cmds {
            match cmd {
                PlanKind::Assign => {}
                PlanKind::BareColon => used[BuiltinKind::Colon as usize] = true,
                PlanKind::Builtin { kind, .. } => used[*kind as usize] = true,
            }
        }
        for (kind, name) in BuiltinKind::ALL {
            if used[kind as usize]
                && (self.shell_state.functions.contains_key(name)
                    || self.function_name_for_command_word(name).is_some()
                    || crate::builtins::enable::is_disabled(env, name)
                    || crate::builtins::dynamic::is_loaded(name))
            {
                return false;
            }
        }
        true
    }

    /// Per-list live gates: shell conditions that change the walker's
    /// per-list or per-command behavior and are cheap to read, so they are
    /// re-read here rather than epoch-tracked. `false` hands this whole list
    /// to the walker (not sticky).
    fn plan_list_entry_ok(&self, has_assign: bool) -> bool {
        // The walker raises evalerror_exec_depth before its depth-gated
        // blocks run. At depth >= 2 outside an eval DISCARD boundary the
        // reader-only blocks (command_number, reader_command_line, the
        // pending-signal notice flush, ...) are dead.
        let depth = self.evalerror_exec_depth.get() + 1;
        depth >= 2
            && self.eval_list_depth.get() != Some(depth)
            && !self.debug_trap_running
            && !self.error_trap_running
            && !self.return_trap_running
            && !self.signal_trap_running
            && !self.exit_trap_running
            && !self.nofork_spawn_body_candidate_pending.get()
            && !self.nofork_spawn_body_walk_pending.get()
            && self.exec_replace_stamp_hold.get() == 0
            && self.nofork_spawn_stamp_hold.get() == 0
            && !matches!(self.respawn_payload_face.get(), 1..=3)
            && !self.pipeline_stage_pre_traced.get()
            && (!has_assign
                || (self.assignment_input_process_substitution_files.is_empty()
                    && self.assignment_output_process_substitutions.is_empty()))
    }

    /// Value of a `"$name"` operand, or `None` when the plan cannot read it
    /// exactly like the walker's expansion would (non-plain scalar, marker
    /// bytes). Unset reads as empty (`set -u` is excluded by admission).
    fn plan_quoted_value(&self, name: &str) -> Option<&str> {
        // Direct operands pass plan_name_ok, but a nameref can escape
        // that domain and point to bookkeeping written by the prologue.
        // Let the walker expand it after stamping, before bind_lastarg
        // (GNU execute_cmd.c:4617,4943). No plan effects have run yet.
        if self.shell_state.env_vars.attr_of(name).nameref {
            return None;
        }
        match self.plain_scalar_value_ref(name)? {
            Some(value) => {
                if crate::executor::markers::contains_word_marker_bytes(value) {
                    None
                } else {
                    Some(value)
                }
            }
            None => Some(""),
        }
    }

    /// Run one loop body iteration through the plan slot, falling back to
    /// the walker whenever the plan cannot stand in for it. With no plan this
    /// is exactly `execute_ast_inner(body)`.
    pub(in crate::executor) fn execute_loop_body_planned(
        &mut self,
        body: &[CommandNode],
        slot: &mut LoopBodyPlan,
    ) -> Result<(), ExecuteError> {
        match slot {
            LoopBodyPlan::Off => return self.execute_ast_inner(body),
            LoopBodyPlan::Idle(seen) => {
                if *seen < PLAN_WARMUP_ITERS {
                    *seen += 1;
                    return self.execute_ast_inner(body);
                }
                // Read the epoch BEFORE the admission reads any state: a
                // bump racing the admission can only make the plan re-admit.
                let epoch = armed_epoch();
                match compile_static(body) {
                    Some(cmds) if self.plan_state_admits(&cmds) => {
                        *slot = LoopBodyPlan::Active(LoopPlan { epoch, cmds });
                    }
                    _ => {
                        *slot = LoopBodyPlan::Off;
                        return self.execute_ast_inner(body);
                    }
                }
            }
            LoopBodyPlan::Active(_) => {}
        }
        let LoopBodyPlan::Active(plan) = slot else {
            return self.execute_ast_inner(body);
        };
        let has_assign = plan.cmds.iter().any(|cmd| matches!(cmd, PlanKind::Assign));
        if plan.cmds.len() != body.len() || !self.plan_list_entry_ok(has_assign) {
            return self.execute_ast_inner(body);
        }
        // List-level bookkeeping of execute_ast_inner / execute_ast_inner_walk
        // that is not dead for a planned list.
        let saved_timed_dispatch_depth = self.timed_dispatch_depth.replace(0);
        self.evalerror_exec_depth
            .set(self.evalerror_exec_depth.get() + 1);
        let outcome = self.run_planned_list(body, plan);
        self.evalerror_exec_depth
            .set(self.evalerror_exec_depth.get().saturating_sub(1));
        self.timed_dispatch_depth.set(saved_timed_dispatch_depth);
        match outcome? {
            ListOutcome::Done => Ok(()),
            ListOutcome::Fallback { at, sticky_off } => {
                if sticky_off {
                    *slot = LoopBodyPlan::Off;
                }
                self.execute_ast_inner(&body[at..])
            }
        }
    }

    /// The planned list: per command, the walker's per-command duties that
    /// can act for an admitted shape, in the walker's order.
    fn run_planned_list(
        &mut self,
        body: &[CommandNode],
        plan: &mut LoopPlan,
    ) -> Result<ListOutcome, ExecuteError> {
        for (index, command) in body.iter().enumerate() {
            // execute_ast_inner_body loop head (ast_exec.rs): one-shot flags
            // the walker consumes or acts on. Any of them set => the walker
            // owns this command.
            if self.fg_sigint_unwind
                || self.host_cancel_requested()
                || self.loop_control_pending()
                || self.stopped_loop_breaking > 0
                || self.last_command_substitution_parse_error.get()
                || self.evalerror_pending.get()
            {
                return Ok(ListOutcome::Fallback {
                    at: index,
                    sticky_off: false,
                });
            }
            self.command_expansion_failed.set(false);
            self.err_trap_fired_at_dispatch.set(false);
            self.word_expansion_comsub_exit.set(None);
            self.refresh_background_jobs()?;
            self.run_pending_signal_traps()?;
            // A trap action or the job refresh above may have changed plan
            // state: re-admit before anything below relies on it.
            let now = armed_epoch();
            if plan.epoch != now {
                if !self.plan_state_admits(&plan.cmds) {
                    return Ok(ListOutcome::Fallback {
                        at: index,
                        sticky_off: true,
                    });
                }
                plan.epoch = now;
            }
            // Belt and braces for the one admission input with many writers
            // (the alias table): re-read it live, it is a length test.
            if !self.shell_state.aliases.is_empty() {
                return Ok(ListOutcome::Fallback {
                    at: index,
                    sticky_off: true,
                });
            }
            let kind = &plan.cmds[index];
            // Resolve every `"$name"` operand before any state is touched, so
            // a refusal hands an untouched command to the walker.
            let mut last_buf = LastArgBuf::new();
            if let PlanKind::Builtin {
                quoted_args, last, ..
            } = kind
            {
                for name in quoted_args.iter() {
                    if self.plan_quoted_value(name).is_none() {
                        return Ok(ListOutcome::Fallback {
                            at: index,
                            sticky_off: true,
                        });
                    }
                }
                if let LastWord::QuotedVar(name) = last {
                    match self.plan_quoted_value(name) {
                        Some(value) => last_buf.set(value),
                        None => {
                            return Ok(ListOutcome::Fallback {
                                at: index,
                                sticky_off: true,
                            })
                        }
                    }
                }
            }
            // Resolve against the live registry at dispatch, just as the
            // walker does. A different session may have loaded a replacement
            // since admission. Fall back before stamping or binding anything.
            if !matches!(kind, PlanKind::Assign)
                && crate::builtins::dynamic::is_loaded(&command.words[0])
            {
                return Ok(ListOutcome::Fallback {
                    at: index,
                    sticky_off: true,
                });
            }
            self.set_current_line(command);
            // The walker sets pre_stamped_line right before execute_command,
            // which consumes it on entry: net false.
            self.pre_stamped_line.set(false);
            self.pipestatus_write_absorbed.set(false);

            // execute_command / execute_command_with_procsub_scope prologue.
            self.advance_preopened_generation();
            let command_generation = self.preopened_generation.get();
            if self.suppress_errexit == 0 {
                self.errexit_suppressed_terminal.set(false);
            }
            self.clear_command_expansion_memos();
            self.set_current_command(command);

            match kind {
                PlanKind::BareColon => {
                    // execute_bare_colon_command (command_prepare/mod.rs).
                    self.note_simple_command_dispatch(":");
                    self.note_builtin_dispatch(Self::builtin_dispatch_class(":"));
                    let _profiler_command = super::profiler::enter_prepared_command(":");
                    self.special_builtin_failed.set(false);
                    self.exit_code = crate::builtins::colon::colon();
                    self.update_underscore_parameter(command);
                    *self.shell_state.this_command_name.borrow_mut() = None;
                }
                PlanKind::Builtin { kind, last, .. } => {
                    let word = command.words[0].as_str();
                    self.note_simple_command_dispatch(word);
                    self.note_builtin_dispatch(Self::builtin_dispatch_class(word));
                    let _profiler_command = super::profiler::enter_prepared_command(word);
                    self.special_builtin_failed.set(false);
                    *self.shell_state.expansion_command_name.borrow_mut() =
                        self.shell_state.this_command_name.borrow().clone();
                    self.exit_code = match kind {
                        BuiltinKind::Colon => crate::builtins::colon::colon(),
                        BuiltinKind::True => crate::builtins::colon::true_builtin(),
                        BuiltinKind::False => crate::builtins::colon::false_builtin(),
                    };
                    if self.take_builtin_write_failed() && self.exit_code == 0 {
                        self.exit_code = 1;
                    }
                    super::shell_options::flush_process_stdout();
                    match last {
                        LastWord::Literal(text) => self.bind_underscore(text),
                        LastWord::QuotedVar(_) => self.bind_underscore(last_buf.as_str()),
                    }
                    *self.shell_state.this_command_name.borrow_mut() = None;
                }
                PlanKind::Assign => {
                    // execute_command's `words.is_empty()` arm, then the
                    // empty-words fast lane (command_prepare/mod.rs).
                    *self.shell_state.this_command_name.borrow_mut() = None;
                    *self.shell_state.expansion_command_name.borrow_mut() = None;
                    if !self.try_execute_fast_plain_scalar_assignments(command) {
                        // The lane refused (readonly, special name, non-plain
                        // source, ...). The walker re-runs the command from
                        // the top; every duty above is idempotent.
                        return Ok(ListOutcome::Fallback {
                            at: index,
                            sticky_off: true,
                        });
                    }
                    self.exit_code = 0;
                    self.bind_underscore("");
                }
            }

            // execute_command epilogue.
            if !self.shell_state.history_comment_char_armed
                && self.shell_state.env_vars.has_histtimeformat()
            {
                self.shell_state.history_comment_char_armed = true;
            }
            self.retire_preopened_from_generation(command_generation);
            self.sync_dynamic_assoc_cells();
            #[cfg(debug_assertions)]
            self.verify_typed_cells();

            // Walker post-dispatch: PIPESTATUS for a simple command.
            if !self.pipestatus_write_absorbed.replace(false) {
                self.set_pipestatus([self.exit_code]);
            }
        }
        // Walker list tail: a comsub parse error recorded by the last
        // command's trap poll is the walker's to report (an empty walk runs
        // exactly that tail); otherwise the final signal-trap poll.
        if self.last_command_substitution_parse_error.get() {
            return Ok(ListOutcome::Fallback {
                at: body.len(),
                sticky_off: false,
            });
        }
        self.run_pending_signal_traps()?;
        #[cfg(test)]
        tests::COMPLETED.with(|n| n.set(n.get() + 1));
        Ok(ListOutcome::Done)
    }
}
