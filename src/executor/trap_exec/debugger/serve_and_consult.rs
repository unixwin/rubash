use super::super::*;

impl Executor {
    /// Serve the stop the session is parked at: run the driver's
    /// stop loop, then apply its outcome.
    pub(super) fn debugger_serve_stop(&mut self) -> Result<(), ExecuteError> {
        // PLAN row 6 / WP-6: capture the stop's inspection snapshot
        // from the live engine state and install it on the session
        // before the stop loop runs, so the frontend renders exactly
        // the state the debuggee is stopped in — the same views the
        // §5.3 API exposes, never a second rendering.
        let inspection = self.capture_inspection();
        if let Some(driver) = self.debug_driver.as_mut() {
            driver.session_mut().set_inspection(inspection);
        }
        // Design section 5.4 (stop-and-diff): before the stop
        // loop runs, re-check the session's watch entries against
        // the state the debuggee is stopped in, so a change is
        // already queued as DE-05 when the frontend renders this
        // stop. The check lives here — the stop funnel — not on
        // any write path.
        self.debugger_watch_prepass();
        // The serve loop: an evaluation outcome (WP-7) runs the
        // request through the consult's own evaluation machinery,
        // installs the outcome on the session, and serves the
        // same stop again — the debuggee stays parked. Every
        // other outcome is applied once, below, and ends the
        // serve.
        loop {
            let outcome = match self.debug_driver.as_mut() {
                Some(driver) => driver.serve_stop(),
                None => return Ok(()),
            };
            match outcome {
                crate::debugger::StopLoopOutcome::Evaluate(request) => {
                    let frame_count = self.debug_driver.as_ref().and_then(|driver| {
                        driver
                            .session()
                            .inspection()
                            .map(|snapshot| snapshot.frames.len())
                    });
                    let evaluation = match self.debugger_evaluate(&request, frame_count) {
                        Ok(evaluation) => evaluation,
                        Err(unwind) => {
                            // A control unwind the user typed at
                            // the stop (`exit` / `return` / `break`
                            // / `continue` in an explicit
                            // evaluation; design 7.4) propagates as
                            // the debuggee's own flow — which makes
                            // it a resume: the debuggee is running
                            // again the moment the unwind leaves
                            // this serve. Mirror the ForceReturn
                            // route's discipline (resume first,
                            // then raise): a session left Stopped
                            // here would wedge — the consult serves
                            // only a running session, so no later
                            // breakpoint, step, or frame-return
                            // note could ever land again. The
                            // arming is Continue: the typed unwind
                            // installed no rule.
                            if let Some(driver) = self.debug_driver.as_mut() {
                                let _ = driver
                                    .session_mut()
                                    .resume(crate::debugger::StepArming::Continue);
                            }
                            return Err(unwind);
                        }
                    };
                    if let Some(driver) = self.debug_driver.as_mut() {
                        driver.session_mut().set_last_evaluation(evaluation);
                    }
                    // An explicit evaluation may have written
                    // state (design 7.6): refresh the stop's
                    // snapshot so the frontend renders the state
                    // the debuggee is now stopped in.
                    let inspection = self.capture_inspection();
                    if let Some(driver) = self.debug_driver.as_mut() {
                        driver.session_mut().set_inspection(inspection);
                    }
                }
                crate::debugger::StopLoopOutcome::Resume(arming) => {
                    let Some(driver) = self.debug_driver.as_mut() else {
                        return Ok(());
                    };
                    return match driver.session_mut().resume(arming) {
                        Ok(()) => Ok(()),
                        Err(_) => {
                            // The stop loop ended the session while
                            // parked (exit/die) and still asked to
                            // resume: no debuggee is left to continue,
                            // so the run unwinds with the session's
                            // final status — the same shape as the
                            // debuggee exiting at this point.
                            let status = driver
                                .session()
                                .termination()
                                .map(|termination| termination.status())
                                .unwrap_or(self.exit_code);
                            Err(ExecuteError::ExitCode(status))
                        }
                    };
                }
                crate::debugger::StopLoopOutcome::ForceReturn(status) => {
                    // Design 6.1 (`return [status]`): force the frame
                    // the debuggee is stopped in to return now. The
                    // unwind is the engine's own return path — the
                    // same ExecuteError::Return the `return` builtin
                    // raises — so the frame's return site reports the
                    // return (DE-04) carrying the forced status, and
                    // the finish-style arming installed here stops the
                    // session in the caller at the return point.
                    let function_depth = self.shell_state.function_depth;
                    let in_function = function_depth > 0;
                    let in_source = self.source_nest_depth > 0;
                    let forced_status = status.unwrap_or(self.exit_code);
                    let Some(driver) = self.debug_driver.as_mut() else {
                        return Ok(());
                    };
                    if !in_function && !in_source {
                        // Rejected at the main frame: there is no frame
                        // to return from, so the debuggee simply
                        // resumes (the frontend owns telling the user
                        // why). A session the stop loop ended while
                        // parked unwinds with its final status, exactly
                        // like the Resume outcome's failure shape.
                        return match driver
                            .session_mut()
                            .resume(crate::debugger::StepArming::Continue)
                        {
                            Ok(()) => Ok(()),
                            Err(_) => Err(ExecuteError::ExitCode(
                                driver
                                    .session()
                                    .termination()
                                    .map(|termination| termination.status())
                                    .unwrap_or(self.exit_code),
                            )),
                        };
                    }
                    let arming = if in_function {
                        crate::debugger::StepArming::Finish {
                            frame_depth: function_depth,
                        }
                    } else {
                        // A sourced file's return has no function
                        // return site to service a Finish arming: the
                        // return point in the caller is its next seam,
                        // which a step-over armed at this depth names.
                        crate::debugger::StepArming::StepOver {
                            max_depth: function_depth,
                        }
                    };
                    return match driver.session_mut().resume(arming) {
                        Ok(()) => Err(ExecuteError::Return(forced_status)),
                        Err(_) => Err(ExecuteError::ExitCode(
                            driver
                                .session()
                                .termination()
                                .map(|termination| termination.status())
                                .unwrap_or(self.exit_code),
                        )),
                    };
                }
                crate::debugger::StopLoopOutcome::Detach => {
                    if let Some(driver) = self.debug_driver.take() {
                        driver.session().deactivate();
                    }
                    return Ok(());
                }
            }
        }
    }

    /// Park the session at a decided stop and serve it. The
    /// consult only decides stops from the running state; a
    /// rejection here means the state moved under the decision
    /// (the session was terminated concurrently) and the stop
    /// simply does not land.
    pub(super) fn debugger_stop_and_serve(
        &mut self,
        info: crate::debugger::StopInfo,
    ) -> Result<(), ExecuteError> {
        if let Some(driver) = self.debug_driver.as_mut() {
            if driver.session_mut().stop(info).is_err() {
                return Ok(());
            }
        } else {
            return Ok(());
        }
        self.debugger_serve_stop()
    }

    /// The funnel consult (design 4.2 step 5; WP-1 gap G-06;
    /// 150-c REPORT section 5, notes 1/3/8). Asked at every funnel
    /// arrival while a session is attached — including the
    /// no-action early return — after the trap action ran and was
    /// not vetoed. Decides breakpoint, function-breakpoint, and
    /// stepping stops; a decided stop is served before this
    /// returns, so the debuggee parks inside the funnel and
    /// resumes from the same seam. `command_text` is the funnel's
    /// own frozen text — never reconstructed here (note 8).
    pub(in crate::executor::trap_exec) fn debugger_consult(
        &mut self,
        seam: crate::debugger::SeamKind,
        command_text: &str,
        seam_facts: Option<(Option<crate::debugger::SourceLocation>, usize)>,
    ) -> Result<(), ExecuteError> {
        // WP-8 (design 5.2): a function-entry seam proves the
        // entered function is defined. The note is resolution
        // bookkeeping, not a stop decision — later breakpoint
        // adjudication reads the record it leaves — so it is
        // taken on every entry arrival while the session runs,
        // ahead of the inert fast exit below, exactly as it was
        // taken inside the consult body before.
        if seam == crate::debugger::SeamKind::FunctionEntry {
            if let Some(name) = self.shell_state.function_name_stack.first().cloned() {
                if let Some(driver) = self.debug_driver.as_mut() {
                    let session = driver.session_mut();
                    if session.is_running() {
                        session.note_function_defined(&name);
                    }
                }
            }
        }
        // S4 inert fast exit (design 4.4): when nothing on this
        // executor can stop the debuggee at this seam — no
        // driver installed here at all (child executors share
        // the process gate but never carry a session), or a
        // session that is attached but inert (running under a
        // Continue arming with no enabled seam entry) — the
        // consult does not run. Nothing the consult body does
        // is observable in that shape: there is no condition to
        // evaluate, no stop to serve, and the $BASH_COMMAND
        // refresh below exists only for a stop's own reads.
        // The inert path therefore costs the gate load the
        // funnel already paid plus this one predicate — the
        // zero-cost shape the design budgets for the off path.
        if !self.debugger_consult_can_stop() {
            return Ok(());
        }
        // $BASH_COMMAND at a stop is the about-to-run command
        // (design 7.3; the section 4.2 ordering sets it before
        // the consult): for the duration of the consult — the
        // condition evaluations and any stop it decides, whose
        // inspection snapshot reads the dynamic face through the
        // row-6 views — the engine's BASH_COMMAND cell holds
        // this seam's frozen text. The previous value is restored
        // on every exit, including a forced return's unwind, so
        // the trap-action freeze semantics (rubash#546) and the
        // post-command fallback reads are exactly as they were
        // outside the consult window. (150-views REPORT section
        // 5, note 1: the dynamic read used to lag one command,
        // reporting the last command that had *begun*.)
        let saved_trap_command = self.shell_state.debug_trap_command.borrow().clone();
        *self.shell_state.debug_trap_command.borrow_mut() = Some(command_text.to_string());
        let result = self.debugger_consult_at_seam(seam, command_text, seam_facts);
        *self.shell_state.debug_trap_command.borrow_mut() = saved_trap_command;
        result
    }
}
