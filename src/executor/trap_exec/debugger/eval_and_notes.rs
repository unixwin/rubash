use super::super::*;

impl Executor {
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
    pub(in crate::executor::trap_exec::debugger) fn debugger_evaluate(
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
