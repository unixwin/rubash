use super::*;

// ---------------------------------------------------------------------
// WP-3 consult wiring (1.5.0 debugger design sections 4/5/6; WP-1
// gap register G-02/G-03/G-05/G-06/G-08/G-13; 150-c REPORT section 5).
//
// The executor half of the debugger: the DEBUG-trap funnel above
// consults the attached session through these methods. Everything
// here is inert while no driver is installed on this executor —
// the funnel's gate load is the only cost — and child executors
// never carry a driver, so no stop can fire inside a synthesized
// frame (DE-12's model belongs to a later work package).
// ---------------------------------------------------------------------

/// The verdict of one breakpoint-condition evaluation (design
/// 5.3): the condition's exit status decides true/false, and a
/// failed evaluation — an execution error, or a fatal arm the
/// condition raised against its own list — counts as false and
/// is reported once per breakpoint. The failure's captured
/// diagnostic (possibly empty) rides along for that report.
enum DebugConditionVerdict {
    True,
    False,
    Failed(String),
}

impl Executor {
    /// Is a debug session attached to THIS executor? The process
    /// gate is consulted first (the zero-cost rule of design 4.4);
    /// the per-executor driver is what makes the attachment ours.
    pub(crate) fn debugger_session_here(&self) -> bool {
        crate::debugger::SESSION_ACTIVE.is_armed() && self.debug_driver.is_some()
    }

    /// Could the consult on THIS executor stop the debuggee at
    /// the next seam? The session's own predicate
    /// ([`crate::debugger::DebugSession::can_stop_at_seam`]),
    /// plus the no-driver case: an executor that carries no
    /// session has nothing to consult, whatever the process
    /// gate says. The funnel consult asks this before its
    /// stop-decision machinery (S4; design 4.4).
    fn debugger_consult_can_stop(&self) -> bool {
        match self.debug_driver.as_ref() {
            Some(driver) => driver.session().can_stop_at_seam(),
            None => false,
        }
    }

    /// WP-8 (design 5.1): register one parsed reader unit's syntax
    /// view with the attached session, under the file identity the
    /// engine itself reports for the unit. Called by the two
    /// file-backed group drivers — the grouped script reader (via
    /// the `debug_syntax_unit_file` hand-off into
    /// `run_source_impl`) and the `source` builtin's group runner —
    /// after parsing and before execution, so a unit's own lines
    /// are resolvable from its first seam on. With no session
    /// attached this is one gate check and out.
    pub(crate) fn debugger_register_syntax(&mut self, file: &str, ast: &crate::parser::Ast) {
        if !self.debugger_session_here() {
            return;
        }
        let view = crate::api::syntax::SyntaxView::from_ast(file, ast);
        if let Some(driver) = self.debug_driver.as_mut() {
            driver.session_mut().register_syntax_view(view);
        }
    }

    /// WP-8 (design 5.1): note that a file's reader reached its
    /// end, so the session may soundly convict lines no parsed
    /// unit covered. Called by the same two group drivers that
    /// register views, on their normal-completion path only.
    pub(crate) fn debugger_note_syntax_complete(&mut self, file: &str) {
        if !self.debugger_session_here() {
            return;
        }
        if let Some(driver) = self.debug_driver.as_mut() {
            driver.session_mut().note_syntax_file_complete(file);
        }
    }

    /// Install a debug session on this executor. Gate pairing is
    /// the driver layer's job (150-c REPORT section 5, note 7):
    /// installation activates the session; termination
    /// ([`Executor::debugger_note_exit`]) or detach deactivates it.
    pub(crate) fn install_debug_session(&mut self, driver: crate::debugger::SessionDriver) {
        // Store first, activate second (PLAN row 11): storing
        // drops any driver being replaced, and a dropped driver
        // disarms the gate (SessionDriver's Drop) — that disarm
        // must land before this session's activation, or the
        // replacement would leave the new session's gate lowered.
        self.debug_driver = Some(driver);
        if let Some(driver) = &self.debug_driver {
            driver.session().activate();
        }
    }

    /// The attached session's driver, if any (frontend and test
    /// access; the consult itself works through the field).
    pub(crate) fn debug_driver(&self) -> Option<&crate::debugger::SessionDriver> {
        self.debug_driver.as_ref()
    }

    /// The attached session's driver, mutably.
    pub(crate) fn debug_driver_mut(&mut self) -> Option<&mut crate::debugger::SessionDriver> {
        self.debug_driver.as_mut()
    }

    /// Bind this executor's standard streams for a DAP host
    /// (design section 13): the protocol owns the process's
    /// stdio, so the debuggee's fd 0 reads the given (empty)
    /// file — a deterministic EOF — and its fd 1 and fd 2 write
    /// the given capture files, which the adapter drains into
    /// DAP `output` events. External children inherit the
    /// materialized file endpoints, so their output lands in
    /// the same captures. Returns false when a file could not
    /// be opened; the caller then refuses the launch rather
    /// than letting the debuggee write onto the protocol
    /// channel.
    pub(crate) fn debugger_bind_stdio(
        &mut self,
        stdin_path: &std::path::Path,
        stdout_path: &std::path::Path,
        stderr_path: &std::path::Path,
    ) -> bool {
        let stdin = match FileFd::open_read(stdin_path.to_path_buf()) {
            Ok(file) => file,
            Err(_) => return false,
        };
        self.fd_table
            .open_input(0, FdReadEndpoint::File(stdin), false);
        for (fd, path) in [(1u32, stdout_path), (2u32, stderr_path)] {
            let handle = match std::fs::File::create(path) {
                Ok(file) => file,
                Err(_) => return false,
            };
            let file = FileFd::from_file(handle, path.to_path_buf());
            self.fd_table
                .open_output(fd, FdWriteEndpoint::File(file), false);
        }
        true
    }

    /// The location facts a stop reports, read from the same state
    /// the trap path reads: the ambient line stamp and the
    /// BASH_SOURCE stack top (the innermost file), plus the frame
    /// depth.
    pub(in crate::executor) fn debugger_location(
        &self,
    ) -> (Option<crate::debugger::SourceLocation>, usize) {
        let line = self
            .shell_state
            .env_vars
            .get("__RUBASH_CURRENT_LINE")
            .and_then(|value| value.parse::<u32>().ok());
        let file = self.shell_state.bash_source_stack.first().cloned();
        let location = match (file, line) {
            (Some(file), Some(line)) => Some(crate::debugger::SourceLocation::new(file, line)),
            _ => None,
        };
        (location, self.shell_state.function_depth)
    }

    /// Serve the entry stop if it is still pending (DE-01; WP-1
    /// gap G-08; 150-c REPORT section 5, note 4). The entry stop is
    /// an already-established stop — the session was constructed
    /// stopped — so the first funnel arrival serves it instead of
    /// arming anything new.
    pub(in crate::executor) fn debugger_serve_entry_stop(&mut self) -> Result<(), ExecuteError> {
        let pending = match self.debug_driver.as_mut() {
            Some(driver) => driver.take_entry_stop_pending(),
            None => false,
        };
        if pending {
            self.debugger_serve_stop()?;
        }
        Ok(())
    }

    /// The stop-and-diff watch re-check (design section 5.4;
    /// PLAN row 10): at every stop, each enabled watch entry is
    /// re-evaluated and diffed against its previous stop's
    /// snapshot via [`crate::debugger::Breakpoint::diff_watch`];
    /// a difference queues a `WatchChanged` event (DE-05) on the
    /// session before the stop loop serves.
    ///
    /// A `watch NAME` entry renders through the variable views
    /// and carries the VarTable mirror epoch, so an unchanged
    /// tracked name is proven unchanged by the epoch alone. A
    /// `watche EXPR` entry re-evaluates under the implicit power
    /// checker (design section 7.5): a rejected or failed
    /// re-check is skipped — the entry keeps its previous
    /// snapshot and nothing executes — exactly the design's
    /// "skipped and marked" rule. Watch entries never keep the
    /// consult awake on their own (the table's seam predicate
    /// excludes them), so a watch alone never slows a free run:
    /// the design's documented limit, pinned by the row-10
    /// wiring tests.
    fn debugger_watch_prepass(&mut self) {
        // Gather the enabled watch entries first: evaluation
        // below runs engine machinery and must not hold the
        // driver borrow while it does.
        let watches: Vec<(
            crate::debugger::BreakpointId,
            crate::debugger::BreakpointKind,
            String,
        )> = match self.debug_driver.as_ref() {
            Some(driver) => driver
                .session()
                .breakpoints()
                .watch_entries()
                .filter(|entry| entry.enabled)
                .filter_map(|entry| match &entry.target {
                    crate::debugger::BreakpointTarget::Expression { text } => {
                        Some((entry.id, entry.kind, text.clone()))
                    }
                    _ => None,
                })
                .collect(),
            None => return,
        };
        if watches.is_empty() {
            return;
        }
        let mut changes: Vec<crate::debugger::WatchChange> = Vec::new();
        for (id, kind, text) in watches {
            let (rendered, epoch) = match kind {
                crate::debugger::BreakpointKind::Watch => {
                    // Render from the stop's own inspection
                    // snapshot (installed by debugger_serve_stop
                    // just before this pass): the whole value,
                    // arrays included — a plain `$NAME` reading
                    // would show only element 0 and hide element
                    // writes. The VarTable epoch rides along as
                    // the unchanged-proof (design section 5.4).
                    let rendered = self
                        .debug_driver
                        .as_ref()
                        .and_then(|driver| driver.session().inspection())
                        .and_then(|snapshot| snapshot.variable(&text))
                        .map(crate::debugger::render_watch_value)
                        .unwrap_or_default();
                    (rendered, self.shell_state.env_vars.mirror_epoch_of(&text))
                }
                crate::debugger::BreakpointKind::WatchExpression => {
                    let request = crate::debugger::EvaluationRequest {
                        mode: crate::debugger::PowerMode::Implicit,
                        text: text.clone(),
                        frame: None,
                    };
                    match self.debugger_evaluate(&request, None) {
                        Ok(outcome) => match outcome.result {
                            crate::debugger::EvaluationResult::Value(value) => (Some(value), None),
                            // Rejected or failed: skipped, snapshot
                            // kept (design section 7.5).
                            _ => continue,
                        },
                        Err(_) => continue,
                    }
                }
                _ => continue,
            };
            if let Some(driver) = self.debug_driver.as_mut() {
                if let Some(entry) = driver.session_mut().breakpoints_mut().get_mut(id) {
                    if let Some((old, new)) = entry.diff_watch(rendered, epoch) {
                        changes.push(crate::debugger::WatchChange {
                            id,
                            expression: text,
                            old_value: old,
                            new_value: new,
                        });
                    }
                }
            }
        }
        if let Some(driver) = self.debug_driver.as_mut() {
            for change in changes {
                driver
                    .session_mut()
                    .emit(crate::debugger::DebugEvent::WatchChanged(change));
            }
        }
    }

    /// Serve the stop the session is parked at: run the driver's
    /// stop loop, then apply its outcome.
    fn debugger_serve_stop(&mut self) -> Result<(), ExecuteError> {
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
    fn debugger_stop_and_serve(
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
    pub(in crate::executor) fn debugger_consult(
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

    /// The consult body proper; [`Executor::debugger_consult`]
    /// wraps it with the stop-time `$BASH_COMMAND` refresh.
    fn debugger_consult_at_seam(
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
                        let _ = super::shell_options::write_stderr_bytes(&captured);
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
    fn debugger_evaluate(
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
    pub(in crate::executor) fn debugger_service_async_stop(&mut self) -> Result<(), ExecuteError> {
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
