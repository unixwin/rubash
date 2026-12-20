use super::*;

impl Executor {
    /// The consult body proper; [`Executor::debugger_consult`]
    /// wraps it with the stop-time `$BASH_COMMAND` refresh.
    pub(super) fn debugger_consult_at_seam(
        &mut self,
        seam: crate::debugger::SeamKind,
        command_text: &str,
        seam_facts: Option<(Option<crate::debugger::SourceLocation>, usize)>,
    ) -> Result<(), ExecuteError> {
        use crate::debugger::{HitOutcome, SeamKind, StopInfo, StopReason};

        // niubash#681: the seam's location/depth as captured at
        // funnel arrival, before the user's DEBUG trap action ran
        // (see run_debug_trap). The fallback is defensive only —
        // the funnel always passes a snapshot while a session is
        // armed, which is the only state in which a consult runs.
        let (location, depth) = seam_facts.unwrap_or_else(|| self.debugger_location());
        let function_name = if seam == SeamKind::FunctionEntry {
            self.shell_state.function_name_stack.first().cloned()
        } else {
            None
        };

        enum Pending {
            None,
            Stop(StopInfo),
            Condition(crate::debugger::BreakpointId, StopReason),
        }
        let mut pending = Pending::None;
        if let Some(driver) = self.debug_driver.as_mut() {
            let session = driver.session_mut();
            if session.is_running() {
                // The WP-8 function-definition note for this
                // arrival was taken by the consult wrapper, ahead
                // of its inert fast exit — it lands before this
                // hit accounting, so a just-resolved entry can
                // stop at this very entry.
                // Breakpoint accounting (design 5.1/5.2/5.5):
                // register_hit counts the hit and spends ignore
                // credit before any condition is evaluated.
                let mut candidates: Vec<(crate::debugger::BreakpointId, bool)> = Vec::new();
                if let Some(location) = &location {
                    candidates.extend(
                        session
                            .breakpoints()
                            .line_entries_at(&location.file, location.line)
                            .map(|entry| (entry.id, false)),
                    );
                }
                if let Some(name) = &function_name {
                    candidates.extend(
                        session
                            .breakpoints()
                            .function_entries_named(name)
                            .map(|entry| (entry.id, true)),
                    );
                }
                for (id, is_function) in candidates {
                    let reason = if is_function {
                        StopReason::FunctionBreakpoint(id)
                    } else {
                        StopReason::Breakpoint(id)
                    };
                    match session.breakpoints_mut().register_hit(id) {
                        HitOutcome::Stop { .. } => {
                            pending = Pending::Stop(StopInfo {
                                reason,
                                location: location.clone(),
                                seam: Some(seam),
                                frame_depth: depth,
                                command_text: Some(command_text.to_string()),
                            });
                            break;
                        }
                        HitOutcome::NeedsCondition { id } => {
                            pending = Pending::Condition(id, reason);
                            break;
                        }
                        HitOutcome::Disabled | HitOutcome::Ignored | HitOutcome::NoSuchEntry => {}
                    }
                }
                if matches!(pending, Pending::None) {
                    // Stepping predicates (design section 6; WP-4):
                    // the arming installed by the last resume is a
                    // one-shot rule, evaluated by the predicates in
                    // debugger::stepping — the arming's one owner —
                    // against the engine's own function depth. A
                    // Finish arming is primarily serviced at the
                    // frame's return site; the seam predicate
                    // carries its shallower-frame backstop.
                    // The file-aware form (PLAN row 11): `step+`
                    // scopes to the recorded file identity, so
                    // the seam's spelling is converged here, at
                    // the same point registrations converge.
                    let seam_identity = location
                        .as_ref()
                        .map(|loc| crate::debugger::file_identity(&loc.file));
                    let step_stop = crate::debugger::arming_stops_at_seam_in_file(
                        session.arming(),
                        depth,
                        seam_identity.as_deref(),
                        session.step_file_scope(),
                    );
                    if step_stop {
                        pending = Pending::Stop(StopInfo {
                            reason: StopReason::Step,
                            location: location.clone(),
                            seam: Some(seam),
                            frame_depth: depth,
                            command_text: Some(command_text.to_string()),
                        });
                    }
                }
            }
        }

        match pending {
            Pending::None => Ok(()),
            Pending::Stop(info) => self.debugger_stop_and_serve(info),
            Pending::Condition(id, reason) => {
                // The condition is evaluated without the driver
                // borrowed (evaluation runs engine code). An entry
                // that vanished while deciding cannot stop.
                let text = self
                    .debug_driver
                    .as_ref()
                    .and_then(|driver| driver.session().breakpoints().get(id))
                    .and_then(|entry| entry.condition.clone());
                let Some(text) = text else {
                    return Ok(());
                };
                match self.evaluate_debug_condition(&text, location.as_ref().map(|loc| loc.line)) {
                    DebugConditionVerdict::True => {
                        // Committing the stop is what consumes a
                        // one-shot entry (design 5.3).
                        if let Some(driver) = self.debug_driver.as_mut() {
                            driver
                                .session_mut()
                                .breakpoints_mut()
                                .commit_conditional_stop(id);
                        }
                        self.debugger_stop_and_serve(StopInfo {
                            reason,
                            location,
                            seam: Some(seam),
                            frame_depth: depth,
                            command_text: Some(command_text.to_string()),
                        })
                    }
                    DebugConditionVerdict::False => Ok(()),
                    DebugConditionVerdict::Failed(diagnostic) => {
                        // Design 5.3: a failed evaluation counts as
                        // false and is reported once per breakpoint.
                        // The report is the debugger speaking (the
                        // captured engine diagnostic rides along,
                        // indented, quoted as the debuggee-context
                        // output it is); the driver owns the
                        // once-per-breakpoint record and the
                        // announcement.
                        if let Some(driver) = self.debug_driver.as_mut() {
                            let mut report =
                                format!("breakpoint {}: condition '{text}' failed", id.number());
                            if let Some(loc) = &location {
                                report.push_str(&format!(" at {}:{}", loc.file, loc.line));
                            }
                            report.push_str(", treated as false");
                            if !diagnostic.is_empty() {
                                for line in diagnostic.lines() {
                                    report.push_str("\n  ");
                                    report.push_str(line);
                                }
                            }
                            driver.announce_condition_error(id, &report);
                        }
                        Ok(())
                    }
                }
            }
        }
    }

    /// Design 5.3: a breakpoint condition is a shell command,
    /// evaluated through the engine's own execution in the current
    /// frame; its exit status is the verdict. The evaluation runs
    /// under the funnel's re-entrancy guard (restored afterwards),
    /// so neither the DEBUG trap nor the consult fires for the
    /// evaluation's own commands — the fire that led here counts
    /// as in progress. `$?` is preserved across the evaluation,
    /// like across a trap firing.
    ///
    /// rubash#1962: the evaluation is a guest in the debuggee's
    /// executor, and three guest disciplines keep it from
    /// disturbing the host run:
    ///
    /// - *Fatal state is snapshot-cloned, never inherited.* The
    ///   evalerror family and the nounset DISCARD latch are
    ///   process-of-the-run state: a condition that trips one
    ///   (`break 1 2` arming the too-many-arguments DISCARD,
    ///   expansion fatals) must not leave it armed for the
    ///   debuggee's own abandon checks to consume — that leak
    ///   silently terminated the debuggee. The whole family is
    ///   saved on entry and restored on exit; an arm raised
    ///   *during* the evaluation reclassifies it as failed
    ///   (design 5.3's error bucket), never as a verdict.
    /// - *Diagnostics are captured, then placed by the caller.*
    ///   The evaluation's stderr goes to the executor's capture
    ///   for its duration (the pipeline-stage mechanism). A
    ///   verdict's captured bytes are replayed untouched; a
    ///   failure's ride along in the once-per-breakpoint report
    ///   instead of spraying per hit, misattributed to the
    ///   debuggee.
    /// - *Lines belong to the consult site.* The condition text
    ///   is re-parsed with the consult line as its base — the
    ///   evalstring convention (execute_eval_source_inner) — so
    ///   a diagnostic raised inside the condition reads with the
    ///   debuggee's file at the line whose consult raised it,
    ///   not at the condition text's own line 1.
    fn evaluate_debug_condition(
        &mut self,
        text: &str,
        consult_line: Option<u32>,
    ) -> DebugConditionVerdict {
        let line_offset = consult_line.map(|line| line.saturating_sub(1)).unwrap_or(0);
        let mut tokens = crate::lexer::tokenize(text);
        if line_offset > 0 {
            for token in tokens.iter_mut() {
                token.position += line_offset as usize;
                // rubash#3605: end_position shares position's line space.
                token.end_position += line_offset as usize;
                // rubash#3605: the gather end line shifts in lockstep
                // (see script_driver.rs).
                token.heredoc_end_line = token
                    .heredoc_end_line
                    .map(|line| line + line_offset as usize);
            }
        }
        let ast = crate::parser::parse_with_options(
            &tokens,
            crate::parser::ParseLoopOptions {
                source_line_offset: line_offset as usize,
                ..Default::default()
            },
        );
        let saved_exit_code = self.exit_code;
        let saved_trap_running = std::mem::replace(&mut self.debug_trap_running, true);
        // The fatal-state family (see the doc comment): snapshot
        // every latch the evaluation could arm, so the restore
        // below is exact whatever the condition ran.
        let saved_evalerror_pending = self.evalerror_pending.get();
        let saved_evalerror_subscript_pending = self.evalerror_subscript_pending.get();
        let saved_evalerror_failglob_pending = self.evalerror_failglob_pending.get();
        let saved_evalerror_arith_pending = self.evalerror_arith_pending.get();
        let saved_evalerror_exit_toomany_pending = self.evalerror_exit_toomany_pending.get();
        let saved_evalerror_line = self.evalerror_line.get();
        let saved_nounset_force_eof = self.nounset_force_eof.get();
        let saved_break_failure_status = self.break_failure_status.take();
        // The evaluation's diagnostics are captured for its
        // duration (the outer capture, if any, is restored after).
        let saved_stderr_capture = self.stderr_capture.take();
        self.stderr_capture = Some(Vec::new());
        let result = self.execute_ast(&ast);
        let status = self.exit_code;
        let captured = self.stderr_capture.take().unwrap_or_default();
        self.stderr_capture = saved_stderr_capture;
        // A fatal arm raised by the evaluation itself (one that
        // was not already armed on entry) is an evaluation error,
        // not a verdict: GNU raised it to discard or exit the
        // *condition's* list, and the debuggee must never see it.
        let fatal_armed = (self.evalerror_pending.get() && !saved_evalerror_pending)
            || (self.evalerror_subscript_pending.get() && !saved_evalerror_subscript_pending)
            || (self.evalerror_failglob_pending.get() && !saved_evalerror_failglob_pending)
            || (self.evalerror_arith_pending.get() && !saved_evalerror_arith_pending)
            || (self.evalerror_exit_toomany_pending.get() && !saved_evalerror_exit_toomany_pending)
            || (self.nounset_force_eof.get() && !saved_nounset_force_eof);
        self.evalerror_pending.set(saved_evalerror_pending);
        self.evalerror_subscript_pending
            .set(saved_evalerror_subscript_pending);
        self.evalerror_failglob_pending
            .set(saved_evalerror_failglob_pending);
        self.evalerror_arith_pending
            .set(saved_evalerror_arith_pending);
        self.evalerror_exit_toomany_pending
            .set(saved_evalerror_exit_toomany_pending);
        self.evalerror_line.set(saved_evalerror_line);
        self.nounset_force_eof.set(saved_nounset_force_eof);
        self.break_failure_status.set(saved_break_failure_status);
        self.debug_trap_running = saved_trap_running;
        self.exit_code = saved_exit_code;
        match result {
            Ok(()) if !fatal_armed => {
                // A verdict: the captured stderr was ordinary
                // debuggee-context output of the user's own
                // command — replay it where it would have gone
                // (into an outer capture when one owns the
                // stream, else the process stderr).
                if !captured.is_empty() {
                    if let Some(capture) = self.stderr_capture.as_mut() {
                        capture.extend_from_slice(&captured);
                    } else {
                        let _ = crate::executor::shell_options::write_stderr_bytes(&captured);
                    }
                }
                if status == 0 {
                    DebugConditionVerdict::True
                } else {
                    DebugConditionVerdict::False
                }
            }
            _ => {
                DebugConditionVerdict::Failed(String::from_utf8_lossy(&captured).trim().to_string())
            }
        }
    }

    /// WP-7 (design 7.4/7.5/7.6): run one evaluation the stop
    /// loop asked for through [`crate::debugger::StopLoopOutcome::Evaluate`].
    /// The classification is `crate::debugger::evaluation`'s —
    /// the single owner of the power rules; this path only
    /// executes what the classification admits:
    ///
    /// - Implicit: the whitelist decides; an admitted word is
    ///   expanded by the engine's own word expansion, a rejected
    ///   form is never executed — its diagnostic is the outcome.
    /// - Explicit, one expansion: expanded the same way, at full
    ///   power (an expansion that assigns or substitutes is the
    ///   user's own act against their own script, design 5.3).
    /// - Explicit, anything else: executed as commands in the
    ///   stopped frame through the engine's own execution, with
    ///   the DEBUG path suppressed for its duration, exactly as
    ///   conditions run. This is also the only write-back path
    ///   (7.6): `x=5`, `arr[2]=v`, `local y=1` are assignments
    ///   because the real assignment machinery runs them, with
    ///   its attributes, scope and refusal semantics — there is
    ///   no debugger-private write channel.
    ///
    /// Dynamic faces (`$?`, PIPESTATUS, `$BASH_COMMAND`) read
    /// through the engine's own dynamic reads — the same getters
    /// the row-6 views snapshot — never a shadow copy. `frame`
    /// is validated against the stop's captured frame count;
    /// execution touches the live frame context, which under the
    /// shell's dynamic scoping is what stopped-frame evaluation
    /// can mean (see [`crate::debugger::EvaluationRequest`]).
    ///
    /// A control unwind the user deliberately typed (`exit`,
    /// `return`, `break`, `continue` in an `eval`) propagates as
    /// the debuggee's own flow, like the same command typed in
    /// the script; any other execution error becomes a Failed
    /// outcome carrying the engine's diagnostic and status, and
    /// the session stays parked.
    pub(super) fn debugger_evaluate(
        &mut self,
        request: &crate::debugger::EvaluationRequest,
        frame_count: Option<usize>,
    ) -> Result<crate::debugger::EvaluationOutcome, ExecuteError> {
        use crate::debugger::{
            DiagnosticKind, EvaluationDiagnostic, EvaluationOutcome, EvaluationResult, PowerMode,
        };
        let outcome = |result: EvaluationResult| EvaluationOutcome {
            text: request.text.clone(),
            mode: request.mode,
            result,
        };
        if let Some(frame) = request.frame {
            let valid = frame_count.is_some_and(|count| frame < count);
            if !valid {
                return Ok(outcome(EvaluationResult::Failed(EvaluationDiagnostic {
                    kind: DiagnosticKind::Runtime,
                    message: format!("no frame {frame} at this stop"),
                    source_name: None,
                    line: None,
                    status: None,
                })));
            }
        }
        let tokens = crate::lexer::tokenize(&request.text);
        let ast = crate::parser::parse(&tokens);
        if let Some(diagnostic) = crate::debugger::parse_failure(&ast) {
            return Ok(outcome(EvaluationResult::Failed(diagnostic)));
        }
        match request.mode {
            PowerMode::Implicit => match crate::debugger::check_implicit(&ast, &request.text) {
                Ok(word) => {
                    let word = word.to_string();
                    let value = self.debugger_expand_evaluation_word(&word);
                    Ok(outcome(EvaluationResult::Value(value)))
                }
                Err(rejection) => Ok(outcome(EvaluationResult::Rejected(rejection.diagnostic()))),
            },
            PowerMode::Explicit => {
                if let Some(word) = crate::debugger::single_expansion_word(&ast) {
                    let word = word.to_string();
                    let value = self.debugger_expand_evaluation_word(&word);
                    return Ok(outcome(EvaluationResult::Value(value)));
                }
                match self.debugger_execute_evaluation(&ast)? {
                    (status, None) => Ok(outcome(EvaluationResult::Status(status))),
                    (status, Some(message)) => {
                        Ok(outcome(EvaluationResult::Failed(EvaluationDiagnostic {
                            kind: DiagnosticKind::Runtime,
                            message,
                            source_name: None,
                            line: None,
                            status: Some(status),
                        })))
                    }
                }
            }
        }
    }

    /// Expand one evaluation word through the entry command
    /// preparation itself uses (`expand_word_mut`): its `:=`
    /// pre-scan applies assignment expansions exactly as a real
    /// command word's would (an explicit print of `${x:=y}` is a
    /// full-power act, design 5.3), and the expansion is the
    /// engine's own. For whitelist-admitted implicit words the
    /// pre-scan is inert by construction — the checker has
    /// already refused every writing form — so both power rules
    /// share this one expansion path and neither builds a shadow.
    /// Arithmetic writes logged during the expansion are synced
    /// to the variable table, as the arithmetic eval entries do.
    fn debugger_expand_evaluation_word(&mut self, word: &str) -> String {
        let value = self.expand_word_mut(word);
        crate::executor::arithmetic::sync_arith_writes(self);
        value
    }

    /// Execute an explicit evaluation's command list under the
    /// funnel's re-entrancy guard (restored afterwards), so
    /// neither the DEBUG trap nor the consult fires for the
    /// evaluation's own commands. Unlike conditions, `$?` is NOT
    /// preserved: the executed commands are the user's own, and
    /// their status is the evaluation's result.
    ///
    /// Returns the run's `(status, error)`: `error` is the
    /// engine's diagnostic text when execution failed without a
    /// control unwind. A control unwind the user deliberately
    /// typed (`exit`, `return`, `break`, `continue`) propagates
    /// as `Err` — the debuggee's own flow, not an outcome.
    fn debugger_execute_evaluation(
        &mut self,
        ast: &crate::parser::Ast,
    ) -> Result<(i32, Option<String>), ExecuteError> {
        let saved_trap_running = std::mem::replace(&mut self.debug_trap_running, true);
        let result = self.execute_ast(ast);
        self.debug_trap_running = saved_trap_running;
        match result {
            Ok(()) => Ok((self.exit_code, None)),
            Err(
                error @ (ExecuteError::ExitCode(_)
                | ExecuteError::Return(_)
                | ExecuteError::Break(_)
                | ExecuteError::Continue(_)),
            ) => Err(error),
            Err(error) => Ok((self.exit_code, Some(error.to_string()))),
        }
    }

    /// Service an asynchronous stop request at the boundary poll
    /// (DE-07; design 4.4; 150-c REPORT section 5, note 5). Called
    /// from `run_pending_signal_traps` after signal-trap dispatch:
    /// a pending request emits its serviced event and parks the
    /// session with reason [`StopReason::Pause`].
    pub(in crate::executor::trap_exec) fn debugger_service_async_stop(
        &mut self,
    ) -> Result<(), ExecuteError> {
        if !self.debugger_session_here() {
            return Ok(());
        }
        let serve = match self.debug_driver.as_mut() {
            Some(driver) => {
                let session = driver.session_mut();
                session.take_async_stop() && session.is_running()
            }
            None => false,
        };
        if !serve {
            return Ok(());
        }
        if let Some(driver) = self.debug_driver.as_mut() {
            driver
                .session_mut()
                .emit(crate::debugger::DebugEvent::AsyncStopServiced);
        }
        let (location, depth) = self.debugger_location();
        self.debugger_stop_and_serve(crate::debugger::StopInfo {
            reason: crate::debugger::StopReason::Pause,
            location,
            seam: Some(crate::debugger::SeamKind::BoundaryPoll),
            frame_depth: depth,
            command_text: None,
        })
    }

    /// DE-06 (design 9.3; PLAN row 12): an exception site whose
    /// filter the user selected is reached — an ERR trap action
    /// is about to run, an errexit decision is about to end the
    /// shell, or a parse error is about to end the current input.
    /// The site is reported (DE-06) and the session parks at it
    /// with reason [`StopReason::Exception`], served through the
    /// one stop path, BEFORE the pending action runs; resuming
    /// lets the action proceed unchanged — the park is not a
    /// veto (an errexit exit cannot be cancelled from the stop,
    /// only inspected before it happens). A site whose filter
    /// is not selected is neither reported nor parked: the
    /// selection, written identically by both frontends at the
    /// WP-15 operation layer, is the session option the
    /// design's M2 parking item names. A site reached while the
    /// session is not running free — inside an evaluation at a
    /// parked stop — produces nothing: a stop is already being
    /// served, and no second stop may interleave. Callers pass
    /// the site location when they know it better than the
    /// ambient line stamp (the parse drivers know the failed
    /// unit's first line); `None` reads the stamp.
    pub(crate) fn debugger_note_exception_site(
        &mut self,
        kind: crate::debugger::ExceptionKind,
        status: i32,
        location: Option<crate::debugger::SourceLocation>,
    ) -> Result<(), ExecuteError> {
        if !self.debugger_session_here() {
            return Ok(());
        }
        let (fallback_location, depth) = self.debugger_location();
        let location = location.or(fallback_location);
        let park = match self.debug_driver.as_mut() {
            Some(driver) => {
                let session = driver.session_mut();
                if !session.is_running() || !session.exception_filter_covers(kind) {
                    return Ok(());
                }
                let site = crate::debugger::ExceptionSite {
                    kind,
                    status,
                    location: location.clone(),
                };
                session.note_exception_site(site.clone());
                session.emit(crate::debugger::DebugEvent::ExceptionSite(site));
                true
            }
            None => false,
        };
        if park {
            self.debugger_stop_and_serve(crate::debugger::StopInfo {
                reason: crate::debugger::StopReason::Exception(kind),
                location,
                seam: None,
                frame_depth: depth,
                command_text: None,
            })?;
        }
        Ok(())
    }

    /// DE-09 (WP-1 gap G-13; 150-c REPORT section 5, note 6): the
    /// session learns the debuggee's final status from the
    /// driver/dispatch finish side — never from the EXIT funnel,
    /// which has dead faces (exec replacement, the no-action
    /// path). Idempotent: the first finish point to speak wins;
    /// later ones find the session already terminated. Ends the
    /// gate pairing.
    pub(crate) fn debugger_note_exit(&mut self, status: i32) {
        let Some(driver) = self.debug_driver.as_mut() else {
            return;
        };
        if driver.session().is_terminated() {
            return;
        }
        let _ = driver.session_mut().exit(status);
        driver.session().deactivate();
    }

    /// DE-04 (design 5.4): report a frame return to the session,
    /// emitted at the return site for every return route, and
    /// service a `Finish` arming naming that frame: the session
    /// stops in the caller, before the caller's next seam.
    /// `frame_depth` is read here, while the returning frame is
    /// still installed; `caller_location` is the call site's
    /// location as the caller will present it.
    pub(crate) fn debugger_note_frame_returned(
        &mut self,
        function: &str,
        route: crate::debugger::ReturnRoute,
        status: i32,
        caller_location: Option<crate::debugger::SourceLocation>,
    ) -> Result<(), ExecuteError> {
        if !self.debugger_session_here() {
            return Ok(());
        }
        let frame_depth = self.shell_state.function_depth;
        let mut finish_stop = false;
        if let Some(driver) = self.debug_driver.as_mut() {
            let session = driver.session_mut();
            let frame = crate::debugger::FrameReturn {
                function: Some(function.to_string()),
                frame_depth,
                status,
                route,
            };
            // WP-4 (design 6.1): the finish predicate is the
            // stepping module's, evaluated against the frame as
            // reported here — the same payload DE-04 carries.
            finish_stop = session.is_running()
                && crate::debugger::arming_stops_at_frame_return(session.arming(), &frame);
            session.emit(crate::debugger::DebugEvent::FrameReturned(frame));
        }
        if finish_stop {
            self.debugger_stop_and_serve(crate::debugger::StopInfo {
                reason: crate::debugger::StopReason::Step,
                location: caller_location,
                seam: Some(crate::debugger::SeamKind::FunctionReturn),
                frame_depth: frame_depth.saturating_sub(1),
                command_text: None,
            })?;
        }
        Ok(())
    }
}
