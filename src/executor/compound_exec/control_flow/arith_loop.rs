use super::*;

impl Executor {
    pub(in crate::executor) fn execute_arithmetic_for_command(
        &mut self,
        arithmetic: &ArithmeticForCommand,
        body: &[CommandNode],
    ) -> Result<(), ExecuteError> {
        let mut arithmetic_failed = false;
        // GNU 5.3 execute_arith_for_command increments loop_level before
        // evaluating init and always decrements after, even on init failure.
        // Git Bash 5.2 (and the temporary baseline in this task) omits the
        // decrement on failed init, leaving loop_level==1 so the following
        // `break` is considered in-loop, suppresses its diagnostic and aborts
        // the remainder of the script (arith-for.tests: `for ((j=;;))` with
        // `j=` empty RHS). Match the Git Bash baseline for now.
        self.shell_state.loop_depth += 1;
        // GNU execute_cmd.c:3231 (execute_arith_for_command) installs `((`
        // as this_command_name before the init expression. Unlike a simple
        // command, the arithmetic-for command never reaches execute_simple_
        // command's :4952 clear, so the label survives the loop until a
        // later simple command completes (or a for/select head clears it).
        *self.shell_state.this_command_name.borrow_mut() = Some("((".to_string());
        *self.shell_state.expansion_command_name.borrow_mut() = Some("((".to_string());
        // GNU execute_arith_for_command:3236 sets line_number = arith_lineno
        // = arith_for_command->line, and eval_arith_for_expr:3187 runs the
        // DEBUG trap before each expression evaluation (init once; test and
        // step once per iteration) with that line restored, so $LINENO inside
        // the fire is the for command's line (dbg-support.tests: the double
        // "debug lineno: 108 main" per iteration).
        // wt34/perf2: the capture is the parsed line number (GNU's C int),
        // not the env entry's String — the restore is then one equality-
        // gated write through the single CURRENT_LINE author instead of a
        // key+value allocation pair per expression evaluation, and the
        // body's ambient line below reuses the parsed value instead of
        // re-parsing the string once per iteration.
        let for_line = self
            .shell_state
            .env_vars
            .get("__RUBASH_CURRENT_LINE")
            .and_then(|line| line.parse::<usize>().ok());
        let restore_for_line = |executor: &mut Executor| {
            if let Some(line) = for_line {
                executor.set_current_line_value(line);
            }
        };
        // execute_cmd.c:3191-3199 (eval_arith_for_expr): a non-zero DEBUG
        // status under debugging_mode makes the expression evaluate as 0
        // with *okp = 1 — the evaluation is skipped, not failed.
        let init_skipped = if self.debug_trap_in_scope() {
            restore_for_line(self);
            // An Err here unwinds past the loop: balance the ENTRY
            // increment before returning (single-exit invariant,
            // execute_cmd.c:3296; see the body match below, #1911).
            match self.run_debug_trap(
                crate::debugger::SeamKind::ArithForInit,
                &arith_for_command_text(&arithmetic.init),
            ) {
                Ok(outcome) => outcome.is_some(),
                Err(error) => {
                    self.shell_state.loop_depth -= 1;
                    return Err(error);
                }
            }
        } else {
            false
        };
        if !init_skipped && arithmetic.init.trim().is_empty() {
            // GNU eval_arith_for_expr is called for an empty init word too,
            // so execute_cmd.c:3204 still installs the arithmetic label even
            // though this port has no expression text to evaluate here.
            *self.shell_state.this_command_name.borrow_mut() = Some("((".to_string());
            *self.shell_state.expansion_command_name.borrow_mut() = Some("((".to_string());
        }
        if !init_skipped && !arithmetic.init.trim().is_empty() && {
            // GNU execute_cmd.c:3201 (eval_arith_for_expr): if `set -x`
            // is on, print `(( expr ))` before evaluating each for-loop
            // expression (init, test, update).  Use the raw expression to
            // preserve original whitespace (e.g. `i++ ` trailing space).
            // execute_cmd.c:3236 keeps line_number at the arith-for's own
            // line across iterations (execute_command_internal restores it
            // after each body command), so the same restore that precedes
            // the DEBUG fire must precede this trace — PS4's $LINENO renders
            // the for line, not the line the last body command left behind
            // (rubash#275: iteration-2 `(( i++ ))` printed the body line).
            restore_for_line(self);
            self.xtrace_print_arith_cmd(&arithmetic.init_metadata.expression);
            // GNU execute_cmd.c:3204 (eval_arith_for_expr) reinstalls `((`
            // after the DEBUG/xtrace prologue and immediately before evalexp;
            // the trap action may itself have run simple commands that
            // cleared the entry label installed at :3231.
            *self.shell_state.this_command_name.borrow_mut() = Some("((".to_string());
            *self.shell_state.expansion_command_name.borrow_mut() = Some("((".to_string());
            self.eval_arithmetic_command_value(&arithmetic.init)
                .is_none()
        } {
            self.report_arithmetic_error_raw_display(&arithmetic.init_metadata.expression);
            self.exit_code = 1;
            arithmetic_failed = true;
        }

        let mut ran_body = false;
        let mut body_plan = crate::executor::loop_plan::LoopBodyPlan::new();
        // Canonical-counter fast loop (see run_arith_counter_fast_loop): the
        // slow init above already ran with full semantics (DEBUG fire,
        // xtrace, failure handling), so a failed init never reaches here.
        if !arithmetic_failed {
            if let Some(counter) = self.try_enter_arith_counter_fast_loop(arithmetic, body) {
                let result = self.run_arith_counter_fast_loop(&counter, body, for_line);
                // Mirror the function tail below: the entry `loop_depth += 1`
                // is balanced here; the fast loop always ends with status 0.
                self.shell_state.loop_depth -= 1;
                return result;
            }
        }
        // Header strings are borrowed from the parsed node, so the body
        // cannot mutate them: trim once per loop entry. GNU eval_arith_for_
        // expr (execute_cmd.c:3163) consults the trap table per evaluation;
        // the probe is its cheap gate (no DEBUG action means run_debug_trap
        // returns None), re-probed after the body, which can change it.
        let test_empty = arithmetic.test.trim().is_empty();
        let update_empty = arithmetic.update.trim().is_empty();
        while !arithmetic_failed {
            // execute_cmd.c:3191-3199: the skipped test evaluates as 0 —
            // the loop exits like any failing test (probe k2/m-series).
            let mut debug_may_fire = crate::builtins::trap::has_active_trap_action(
                &self.shell_state.env_vars,
                "DEBUG",
                "__RUBASH_TRAP_DEBUG",
            );
            let mut test_skipped = false;
            if (debug_may_fire && self.debug_trap_in_scope()) || self.debugger_session_here() {
                restore_for_line(self);
                // Balance the ENTRY increment on an unwinding Err
                // (single-exit invariant, execute_cmd.c:3296; #1911).
                match self.run_debug_trap(
                    crate::debugger::SeamKind::ArithForTest,
                    &arith_for_command_text(&arithmetic.test),
                ) {
                    Ok(outcome) => test_skipped = outcome.is_some(),
                    Err(error) => {
                        self.shell_state.loop_depth -= 1;
                        return Err(error);
                    }
                }
            }
            // rubash#2838: GNU execute_cmd.c:3252-3256
            // execute_arith_for_command — a stop in the test set
            // `breaking`; consume one level and abandon the loop,
            // before the test-outcome break (a false test must not
            // let the count leak to an enclosing loop).
            // rubash#2969: a pending DEBUG-trap flag banked by the init
            // or step expression's firing is consumed at this same
            // checkpoint (GNU execute_cmd.c:3252-3262 reads the flags
            // once per iteration): a break ends the loop; a continue
            // drained to zero falls through to the test and body.
            match self.consume_pending_loop_control() {
                LoopControlFlow::BreakLoop => break,
                LoopControlFlow::NextIteration | LoopControlFlow::None => {}
            }
            if self.consume_stopped_loop_breaking() {
                break;
            }
            if test_skipped {
                break;
            }
            if test_empty {
                // GNU calls eval_arith_for_expr for the empty test word too;
                // execute_cmd.c:3204 therefore reinstalls the label even
                // though there is no expression text for this port to eval.
                *self.shell_state.this_command_name.borrow_mut() = Some("((".to_string());
                *self.shell_state.expansion_command_name.borrow_mut() = Some("((".to_string());
            }
            if !test_empty {
                let _t = crate::executor::exec_profile::PhaseTimer::new(
                    &crate::executor::exec_profile::P_FOR_TEST,
                );
                // GNU execute_cmd.c:3201: xtrace before test expression.
                // Use raw expression to preserve original whitespace. The
                // line restore before it mirrors the DEBUG fire above
                // (execute_cmd.c:3236, rubash#275).
                restore_for_line(self);
                self.xtrace_print_arith_cmd(&arithmetic.test_metadata.expression);
                // GNU execute_cmd.c:3204 (eval_arith_for_expr): each test
                // evaluation reinstalls `((` after the body may have run a
                // simple command whose :4952 completion clear removed it.
                *self.shell_state.this_command_name.borrow_mut() = Some("((".to_string());
                *self.shell_state.expansion_command_name.borrow_mut() = Some("((".to_string());
                match self.eval_arithmetic_command_value(&arithmetic.test) {
                    Some(0) => break,
                    Some(_) => {}
                    None => {
                        self.report_arithmetic_error_raw_display(
                            &arithmetic.test_metadata.expression,
                        );
                        self.exit_code = 1;
                        arithmetic_failed = true;
                        break;
                    }
                }
            }

            // GNU execute_cmd.c:3267 REAP() runs once per arith-for
            // iteration, after the test succeeds and before the body.
            self.reap_dead_jobs_after_loop_body();
            ran_body = true;
            // rubash#1390: NO second loop_depth increment for the body —
            // the entry increment above already spans the whole arith-for
            // (GNU execute_arith_for_command bumps loop_level once,
            // before init). Counting the body again made the body see
            // depth 2 for a single loop, so `break 2`/`continue 2` were
            // not clamped to the real depth and escaped as a spurious
            // Break(1)/Continue(1) that aborted the script.
            let _t = crate::executor::exec_profile::PhaseTimer::new(
                &crate::executor::exec_profile::P_FOR_BODY,
            );
            // execute_cmd.c:3236: line_number = arith_for_command->line is
            // the ambient for the body's non-line-setting commands. GNU
            // execute_arith_for_command (execute_cmd.c:3219) re-walks the
            // stored body by POINTER per iteration; execute_ast_inner walks
            // the borrowed slice the same way (while/until and for-in bodies
            // already skip the reader-level wrapper through it).
            let result = self.with_ambient_line(for_line, |executor| {
                executor.execute_loop_body_planned(body, &mut body_plan)
            });
            drop(_t);
            match result {
                Ok(()) => {}
                Err(ExecuteError::Break(level)) if level <= 1 => {
                    self.exit_code = self.take_break_failure_status().unwrap_or(0);
                    break;
                }
                // Propagating past this loop: balance the ENTRY
                // increment before returning (the function tail's
                // decrement is skipped by the early return), or the
                // leaked depth makes later `break`s look in-loop.
                Err(ExecuteError::Break(level)) => {
                    self.shell_state.loop_depth -= 1;
                    return Err(ExecuteError::Break(level - 1));
                }
                Err(ExecuteError::Continue(level)) if level <= 1 => {
                    self.exit_code = 0;
                }
                Err(ExecuteError::Continue(level)) => {
                    self.shell_state.loop_depth -= 1;
                    return Err(ExecuteError::Continue(level - 1));
                }
                // Any other unwind crossing this loop (an expansion
                // failure from the body, an exit/return jump, ...):
                // balance the ENTRY increment before returning, like
                // the Break/Continue arms above. GNU
                // execute_arith_for_command (execute_cmd.c:3219) has a
                // single exit whose loop_level-- (execute_cmd.c:3296)
                // runs unconditionally — the body result there is a
                // status, never an escape past the frame. Leaving the
                // depth raised here defeats the enclosing list walk's
                // DISCARD absorption, whose guard reads
                // loop_depth == 0: an evalerror raised in the body
                // (expr.c evalerror -> jump_to_top_level (DISCARD))
                // then escapes as a script-fatal error instead of
                // discarding just this for command (rubash#1911).
                Err(error) => {
                    // rubash#2969: frame abandoned; drop banked flags.
                    self.clear_pending_loop_control();
                    self.shell_state.loop_depth -= 1;
                    return Err(error);
                }
            }
            // rubash#2969: GNU execute_cmd.c:3277-3290 — consume one
            // pending DEBUG-trap flag level after the body, before the
            // step: a break ends the loop; a continue drained to zero
            // falls through to the step expression.
            match self.consume_pending_loop_control() {
                LoopControlFlow::BreakLoop => break,
                LoopControlFlow::NextIteration | LoopControlFlow::None => {}
            }
            // rubash#2838: GNU execute_cmd.c:3277-3280
            // execute_arith_for_command — a SIGTSTP stop in the body set
            // `breaking`; consume one level and abandon the loop, before
            // the step expression (GNU checks breaking before stepping).
            if self.consume_stopped_loop_breaking() {
                break;
            }

            // execute_cmd.c:3191-3199: the skipped update evaluates as 0 —
            // the index variable keeps its value, so the next test sees the
            // unchanged index (probe k2: the body re-ran with the same `i`).
            // Re-probe: the body above may have installed/removed the trap.
            debug_may_fire = crate::builtins::trap::has_active_trap_action(
                &self.shell_state.env_vars,
                "DEBUG",
                "__RUBASH_TRAP_DEBUG",
            );
            let update_skipped =
                if (debug_may_fire && self.debug_trap_in_scope()) || self.debugger_session_here() {
                    restore_for_line(self);
                    // Balance the ENTRY increment on an unwinding Err
                    // (single-exit invariant, execute_cmd.c:3296; #1911).
                    match self.run_debug_trap(
                        crate::debugger::SeamKind::ArithForUpdate,
                        &arith_for_command_text(&arithmetic.update),
                    ) {
                        Ok(outcome) => outcome.is_some(),
                        Err(error) => {
                            self.shell_state.loop_depth -= 1;
                            return Err(error);
                        }
                    }
                } else {
                    false
                };
            if !update_skipped && update_empty {
                // GNU calls eval_arith_for_expr for the empty step word too;
                // execute_cmd.c:3204 reinstalls the label there even though
                // there is no expression text for this port to eval.
                *self.shell_state.this_command_name.borrow_mut() = Some("((".to_string());
                *self.shell_state.expansion_command_name.borrow_mut() = Some("((".to_string());
            }
            if !update_skipped && !update_empty {
                let _t = crate::executor::exec_profile::PhaseTimer::new(
                    &crate::executor::exec_profile::P_FOR_UPDATE,
                );
                // GNU execute_cmd.c:3201: xtrace before update expression.
                // Use raw expression to preserve original whitespace. The
                // line restore before it mirrors the DEBUG fire above
                // (execute_cmd.c:3236, rubash#275).
                restore_for_line(self);
                self.xtrace_print_arith_cmd(&arithmetic.update_metadata.expression);
                // GNU execute_cmd.c:3204 (eval_arith_for_expr): the step
                // evaluation reinstalls `((` too, so the next test and body
                // expansion see the arithmetic-for label even when the body
                // ended with a simple command.
                *self.shell_state.this_command_name.borrow_mut() = Some("((".to_string());
                *self.shell_state.expansion_command_name.borrow_mut() = Some("((".to_string());
                if self
                    .eval_arithmetic_command_value(&arithmetic.update)
                    .is_none()
                {
                    self.report_arithmetic_error_raw_display(
                        &arithmetic.update_metadata.expression,
                    );
                    self.exit_code = 1;
                    arithmetic_failed = true;
                    break;
                }
            }
        }

        if arithmetic_failed {
            self.exit_code = 1;
        } else if !ran_body {
            self.exit_code = 0;
        }
        // GNU 5.3 execute_arith_for_command always decrements loop_level
        // after the loop, even when init failed. Git Bash 5.2 omitted the
        // decrement on failed init, leaving loop_level==1 so a following
        // `break` was treated as in-loop and aborted the rest of the script
        // (arith-for.tests: `for ((j=;;))` with `j=` empty RHS). Match GNU.
        self.shell_state.loop_depth -= 1;
        // rubash#3287: a fatal arithmetic expansion error raised while
        // evaluating a `for (( ))` header (a nested `$(( 1/0 ))` in
        // init/test/update) must be consumed HERE, by the same compound
        // consumer the case/loop-word paths already use — a plain
        // evaluation failure (e.g. `for (( i=1/0; ...))`) sets no flag
        // so the call is a no-op and the status stays 1, while a nested
        // fatal yields the DISCARD (rest of line abandoned, script
        // continues on the next line) and clears both flags. Without
        // this the stale fatal flag poisoned the NEXT command.
        self.abandon_on_arithmetic_expansion_error()?;
        Ok(())
    }

    /// Whether a builtin spelling the fast-forwarded shape uses is still
    /// the builtin. Function and alias shadows are user code (the skipped
    /// iterations would have run it), and a disabled builtin dispatches
    /// externally; all three are doubt. Alias expansion timing differs
    /// between GNU's reader and this port, so the alias check is applied
    /// unconditionally — conservative, never semantic.
    fn counter_builtin_dispatch_clear(&self, name: &str) -> bool {
        !self.shell_state.functions.contains_key(name)
            && !self.shell_state.aliases.contains_key(name)
            && !crate::builtins::enable::is_disabled(&self.shell_state.env_vars, name)
    }

    /// Syntax-plus-state admission for the while-counter fast forwarder.
    /// The syntax half admits only canonical `<`/`-lt` (exclusive) or
    /// `<=`/`-le` (inclusive) tests over one plain variable and a decimal
    /// or immutable plain-variable bound, plus a body with exactly one net
    /// +1 write and otherwise only
    /// bare `:`. The state half proves every skipped per-iteration probe
    /// unobservable: no trace/debug/trap/jobs/errexit, no shadowed builtin,
    /// no outstanding arithmetic write or locale event, and a canonical
    /// decimal binding with no attribute that can retarget, transform or
    /// reject the write. GNU execute_while_or_until (execute_cmd.c:3801)
    /// reuses the parsed condition/body nodes; skipping only deterministic
    /// iterations preserves that evaluation order's one externally visible
    /// product, then the ordinary loop resumes for the final iteration.
    pub(super) fn while_counter_fast_shape(
        &self,
        loop_command: &LoopCommand,
        body: &[CommandNode],
    ) -> Option<WhileCounterFastShape> {
        let [condition_command] = loop_command.condition.as_slice() else {
            return None;
        };
        let (var, inclusive, bound_operand, test_kind) =
            counter_condition_shape(condition_command, loop_command.until)?;
        let uses_colon = counter_body_shape(body, &var)?;

        let bound = match &bound_operand {
            CounterBoundOperand::Literal(bound) => *bound,
            CounterBoundOperand::Variable(bound_var) => {
                // A variable bound is constant-folded once, not per iteration.
                // This is sound only because the body whitelist writes nothing
                // except the distinct counter, and the runtime gates exclude
                // traps/jobs/functions that could mutate it as a side effect.
                if bound_var == &var
                    || bound_var == "_"
                    || crate::executor::arithmetic::arith_counter_var_doubtful(
                        &self.shell_state.env_vars,
                        bound_var,
                    )
                {
                    return None;
                }
                let bound_attrs = self.shell_state.env_vars.attr_of(bound_var);
                if bound_attrs.readonly
                    || bound_attrs.integer
                    || bound_attrs.uppercase
                    || bound_attrs.lowercase
                    || bound_attrs.nameref
                    || bound_attrs.array
                    || bound_attrs.assoc
                    || bound_attrs.trace
                    || bound_attrs.declared_unset
                {
                    return None;
                }
                let bound_text = self.shell_state.env_vars.get(bound_var)?;
                if let Some(variable) = self.shell_state.variables.get(bound_var) {
                    if variable.readonly
                        || variable.integer
                        || variable.nameref.is_some()
                        || variable.uppercase
                        || variable.lowercase
                        || variable.exported != bound_attrs.exported
                    {
                        return None;
                    }
                    if !matches!(&variable.value, crate::shell::ShellValue::Scalar(value) if value == bound_text)
                    {
                        return None;
                    }
                }
                crate::executor::arithmetic::arith_counter_canonical_decimal(bound_text)?
            }
        };

        if crate::executor::arithmetic::arith_counter_var_doubtful(&self.shell_state.env_vars, &var)
            || matches!(
                var.as_str(),
                "_" | "BASH_XTRACEFD"
                    | "BASH_COMPAT"
                    | "GLOBIGNORE"
                    | "OPTIND"
                    | "PATH"
                    | "POSIXLY_CORRECT"
                    | "LANG"
            )
            || var.starts_with("LC_")
        {
            return None;
        }
        let attrs = self.shell_state.env_vars.attr_of(&var);
        if attrs.readonly
            || attrs.integer
            || attrs.uppercase
            || attrs.lowercase
            || attrs.nameref
            || attrs.array
            || attrs.assoc
            || attrs.trace
            || attrs.declared_unset
        {
            return None;
        }
        let initial_text = self.shell_state.env_vars.get(&var)?;
        let initial = crate::executor::arithmetic::arith_counter_canonical_decimal(initial_text)?;
        if let Some(variable) = self.shell_state.variables.get(&var) {
            if variable.readonly
                || variable.integer
                || variable.nameref.is_some()
                || variable.uppercase
                || variable.lowercase
                || variable.exported != attrs.exported
            {
                return None;
            }
            if !matches!(&variable.value, crate::shell::ShellValue::Scalar(value) if value == initial_text)
            {
                return None;
            }
        }
        if !crate::executor::arithmetic::arith_write_log_is_empty()
            || !crate::executor::arithmetic::arith_locale_bind_log_is_empty()
        {
            return None;
        }
        if self.arith_counter_trap_installed() || self.debugger_session_here() {
            return None;
        }
        if self.shell_state.env_vars.shell_option_enabled("xtrace")
            || self.shell_state.env_vars.shell_option_enabled("verbose")
            || crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "extdebug")
            || crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "functrace")
            || self.errexit_enabled()
        {
            return None;
        }
        match test_kind {
            WhileCounterTestKind::TestBracket { unquoted_var }
            | WhileCounterTestKind::TestBuiltin { unquoted_var } => {
                let builtin_name = match test_kind {
                    WhileCounterTestKind::TestBracket { .. } => "[",
                    WhileCounterTestKind::TestBuiltin { .. } => "test",
                    _ => unreachable!(),
                };
                if !self.counter_builtin_dispatch_clear(builtin_name) {
                    return None;
                }
                if unquoted_var {
                    let ifs_bytes = self
                        .shell_state
                        .env_vars
                        .get("IFS")
                        .map(String::as_bytes)
                        .unwrap_or(b" \t\n");
                    if ifs_bytes.iter().any(|b| b.is_ascii_digit() || *b == b'-') {
                        return None;
                    }
                }
            }
            WhileCounterTestKind::Arithmetic | WhileCounterTestKind::Conditional => {}
        }
        if uses_colon && !self.counter_builtin_dispatch_clear(":") {
            return None;
        }
        if !self.shell_state.job_table.jobs.is_empty() || !self.background_children.is_empty() {
            return None;
        }

        // The value of the LAST successful test: bound-1 for `<`/`-lt`,
        // bound itself for `<=`/`-le`. When the initial value already
        // exceeds it the loop is zero-trip; no work is fast-forwarded and
        // the ordinary loop keeps the exact single failing-test cost.
        let final_prebody = if inclusive {
            bound
        } else {
            bound.checked_sub(1)?
        };
        if final_prebody < initial {
            return None;
        }
        Some(WhileCounterFastShape {
            var,
            initial,
            final_prebody,
            test_kind,
            uses_colon,
        })
    }

    /// Fast-forward the admitted counter to its final successful test and
    /// return true when the ordinary loop must still run (it always must:
    /// that loop executes the final body and failing test, preserving the
    /// exact end-state). Only one write is needed because admission proves
    /// no intermediate reader exists. The write pipeline is the same one
    /// the arithmetic PostInc cache uses (mirror insert, write record,
    /// process-env mirror, PATH hash invalidation and typed-cell sync), so
    /// the final slow iteration starts from byte-identical variable state.
    fn fast_forward_while_counter(&mut self, shape: &WhileCounterFastShape) {
        if shape.initial == shape.final_prebody {
            return;
        }
        let new_value = shape.final_prebody.to_string();
        let old_value = Some(shape.initial.to_string());
        self.shell_state
            .env_vars
            .insert(shape.var.clone(), new_value.clone());
        crate::executor::arithmetic::record_arith_write(&shape.var, old_value);
        crate::executor::arithmetic::record_arith_locale_bind(
            &shape.var,
            &new_value,
            self.shell_state
                .env_vars
                .get("LC_ALL")
                .map(String::as_str)
                .unwrap_or(""),
            self.shell_state.env_vars.attr_of("LC_ALL").array,
            self.shell_state.env_vars.attr_of("LC_ALL").assoc,
        );
        crate::executor::sync_shell_assignment_session_env(
            &self.shell_state.env_vars,
            &shape.var,
            &new_value,
        );
        if shape.var == "PATH" {
            crate::builtins::hash::flush_command_hash_table(&mut self.shell_state.env_vars);
        }
        crate::executor::arithmetic::sync_arith_writes(self);
    }

    /// Try the while-counter fast forward. False means doubt (or a
    /// zero-trip loop) and the slow loop runs unchanged from its original
    /// state; true means the counter now holds the last successful-test
    /// value, so the same slow loop naturally performs exactly one final
    /// iteration before its failing test.
    pub(super) fn try_fast_forward_while_counter(
        &mut self,
        loop_command: &LoopCommand,
        body: &[CommandNode],
    ) -> bool {
        let Some(shape) = self.while_counter_fast_shape(loop_command, body) else {
            return false;
        };
        self.fast_forward_while_counter(&shape);
        true
    }

    /// Admission probe for the canonical-counter fast loop: `Some` admits,
    /// `None` is doubt and the caller runs the slow loop unchanged.
    /// Whitelist only (rubash#117): the counter shapes
    /// (`arith_counter_loop_shapes`), a single bare-`:` body, the canonical
    /// init binding left by the slow init, clean variable marks, an empty
    /// arithmetic write log, no installed trap actions, no tracing, an
    /// enabled builtin-`:` target and no background jobs. Every condition
    /// the skipped per-iteration work could observe is verified here; the
    /// `:` body cannot change any of them (it runs no code at all on the
    /// fast path), and no trap handler can run either, so entry validation
    /// holds for the whole loop by induction.
    fn try_enter_arith_counter_fast_loop(
        &self,
        arithmetic: &ArithmeticForCommand,
        body: &[CommandNode],
    ) -> Option<crate::executor::arithmetic::ArithCounterLoopSpec> {
        for_body_is_bare_colon(body)?;
        let counter = crate::executor::arithmetic::arith_counter_loop_general_shape(
            &arithmetic.init,
            &arithmetic.test,
            &arithmetic.update,
        )?;
        // `_` is rebound to ":" by the body's bare `:` on every slow
        // iteration, so the slow loop's counter reads ":" and fails. The
        // fast driver never performs that rebinding, so it must not admit `_`.
        if counter.var == "_" {
            return None;
        }
        // The slow init ran first: the binding must be exactly its canonical
        // decimal rendering, proving the variable reads plainly.
        let rendered = counter.init.to_string();
        if self
            .shell_state
            .env_vars
            .get(&counter.var)
            .map(String::as_str)
            != Some(rendered.as_str())
        {
            return None;
        }
        if crate::executor::arithmetic::arith_counter_var_doubtful(
            &self.shell_state.env_vars,
            &counter.var,
        ) {
            return None;
        }
        if !crate::executor::arithmetic::arith_write_log_is_empty() {
            return None;
        }
        if !crate::executor::arithmetic::arith_locale_bind_log_is_empty() {
            return None;
        }
        if self.arith_counter_trap_installed() || self.debugger_session_here() {
            return None;
        }
        if self.shell_state.env_vars.shell_option_enabled("xtrace")
            || self.shell_state.env_vars.shell_option_enabled("verbose")
        {
            return None;
        }
        // `enable -n :` is mishandled by the slow path today (rubash still
        // runs the builtin where GNU reports 127); a function named `:`
        // overrides the builtin in both shells. Either doubt runs slow so
        // the fast loop can never diverge from the slow one.
        if crate::builtins::enable::is_disabled(&self.shell_state.env_vars, ":")
            || self.shell_state.functions.contains_key(":")
        {
            return None;
        }
        if !self.shell_state.job_table.jobs.is_empty() || !self.background_children.is_empty() {
            return None;
        }
        Some(counter)
    }

    /// Whether any trap action is installed. The fast loop executes no
    /// commands, so a trapped signal delivered mid-loop would sit in the
    /// mailbox until the loop ends while the slow path dispatches it at the
    /// next `:` boundary. Any non-empty `__RUBASH_TRAP_*` action —
    /// DEBUG/ERR/EXIT/RETURN/signal alike, including reset-suppressed ones
    /// (doubt runs slow) — disqualifies. Empty actions (`trap '' SIG` =
    /// SIG_IGN) install no shell code and stay admissible: dispositions
    /// cannot change without a `trap` call, which nothing on the fast path
    /// can issue. Metadata keys (`TRAP_RESET`, `TRAP_ORIG_IGNORES`) are not
    /// actions and are skipped.
    fn arith_counter_trap_installed(&self) -> bool {
        self.shell_state.env_vars.any_trap_action()
    }

    /// Fast driver for canonical `for ((v=C0; v<C1; v++)); do :; done`
    /// loops admitted by `try_enter_arith_counter_fast_loop`. GNU
    /// execute_arith_for_command (execute_cmd.c:3219) re-evaluates the test
    /// and update through expr.c descent and dispatches the `:` body through
    /// execute_command_internal on every iteration; the fast loop performs
    /// the identical counter directly (i64 wrapping, mirroring bash_arith),
    /// the identical update write pipeline (env insert, write-log record,
    /// process-env mirror, typed-cell sync — the same calls in the same
    /// order as the slow `PostInc` path) and the identical net end-state
    /// (line/command stamps, `_`, status 0). Per-iteration work the slow
    /// path repeats — the DEBUG/line/xtrace probes, the arithmetic ticket
    /// (pre-expansion scans, nounset machinery, dynamic-context snapshot,
    /// parse and diagnostics) and the full `:` dispatch — is provably
    /// unobservable here: no DEBUG action or trace can fire (gated at
    /// entry, nothing mid-loop can arm one), the counter variable stays
    /// canonical (only fast writes touch it), and no jobs, traps or
    /// failures can appear. A fatal signal soldiers through the periodic
    /// mailbox drain exactly as the slow body's per-command boundary does
    /// (delivery timing is inherently racy either way).
    fn run_arith_counter_fast_loop(
        &mut self,
        counter: &crate::executor::arithmetic::ArithCounterLoopSpec,
        body: &[CommandNode],
        for_line: Option<usize>,
    ) -> Result<(), ExecuteError> {
        // Pure-function admission over the same slice: entry verified a bare
        // `:` body, so this re-derivation yields the same node (precedent:
        // the `changed implies present` expect).
        let Some(colon) = for_body_is_bare_colon(body) else {
            return Ok(());
        };
        let var = counter.var.clone();
        let mut current = counter.init;
        let mut prev = counter.init;
        let mut iters: u64 = 0;
        // GNU pins the for line as the ambient line_number while the body
        // runs (execute_cmd.c:3236); the envelope keeps that net effect
        // while nothing inside observes it.
        let result: Result<(), ExecuteError> = self.with_ambient_line(for_line, |executor| {
            let loop_res: Result<(), ExecuteError> = loop {
                if !counter.continues(current) {
                    break Ok(());
                }
                // Signal-death parity with the slow body's per-command
                // boundary (see above); with no actions installed only the
                // fatal-delivery Err paths can trigger, which propagate
                // exactly as a slow body error does. The 1024-iteration tick
                // amortizes the mailbox poll to ~zero per iteration.
                if iters & 1023 == 0 {
                    // rubash#2810: the fast loop bypasses the statement
                    // boundary poll — the same tick carries the token
                    // check (one relaxed load per 1024 iterations).
                    if executor.host_cancel_requested() {
                        break Err(ExecuteError::HostCancelled);
                    }
                    if let Err(err) = executor.run_pending_signal_traps() {
                        break Err(err);
                    }
                }
                // Wrapping step mirrors bash_arith (`value as i64`); entry
                // verified monotonic overflow-free progression, bare `:` body,
                // no traps/xtrace/jobs, and plain non-locale scalar var so
                // intermediate env writes are unobservable and we flush once
                // at loop exit.
                prev = current;
                current = current.wrapping_add(counter.step);
                iters += 1;
            };
            if iters > 0 {
                let new_value = current.to_string();
                let old_value = Some(prev.to_string());
                executor
                    .shell_state
                    .env_vars
                    .insert(var.clone(), new_value.clone());
                crate::executor::arithmetic::record_arith_write(&var, old_value);
                crate::executor::arithmetic::record_arith_locale_bind(
                    &var,
                    &new_value,
                    executor
                        .shell_state
                        .env_vars
                        .get("LC_ALL")
                        .map(String::as_str)
                        .unwrap_or(""),
                    executor.shell_state.env_vars.attr_of("LC_ALL").array,
                    executor.shell_state.env_vars.attr_of("LC_ALL").assoc,
                );
                crate::executor::sync_shell_assignment_session_env(
                    &executor.shell_state.env_vars,
                    &var,
                    &new_value,
                );
                crate::executor::arithmetic::sync_arith_writes(executor);
                if var == "PATH" {
                    crate::builtins::hash::flush_command_hash_table(
                        &mut executor.shell_state.env_vars,
                    );
                }
            }
            loop_res
        });
        result?;
        if iters > 0 {
            // The skipped `:` iterations each stamped these byte-identical
            // values; one call each leaves the identical net state (all
            // three helpers are equality-gated no-ops on repeat).
            self.set_current_line(colon);
            self.set_current_command(colon);
            self.bind_underscore(":");
        }
        // Net CURRENT_LINE of the slow loop: the update-restore stamps the
        // for line after the last body (and the failing test-restore stamps
        // it on a zero-trip loop).
        if let Some(line) = for_line {
            self.set_current_line_value(line);
        }
        // Every fast evaluation succeeds, as the slow ones provably do for
        // admitted shapes; no diagnostic slot is ever written.
        self.shell_state.arithmetic_last_error_category.set(None);
        // Verified against GNU 5.3: the loop always ends 0 here — a ran body
        // of `:` leaves 0, and a zero-trip loop returns 0 (`false;
        // for ((i=5;i<3;i++)); do :; done; echo $?` prints 0).
        self.exit_code = 0;
        Ok(())
    }
}

/// GNU execute_cmd.c:3163 eval_arith_for_expr prints the expression with
/// print_arith_command before the DEBUG trap; make_cmd.c
/// make_arith_for_command has replaced an empty expression with `1`.
fn arith_for_command_text(expression: &str) -> String {
    if expression.trim().is_empty() {
        "((1))".to_string()
    } else {
        format!("(({expression}))")
    }
}
