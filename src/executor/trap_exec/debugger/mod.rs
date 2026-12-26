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
    pub(super) fn debugger_consult_can_stop(&self) -> bool {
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
    pub(super) fn debugger_location(&self) -> (Option<crate::debugger::SourceLocation>, usize) {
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
    pub(super) fn debugger_serve_entry_stop(&mut self) -> Result<(), ExecuteError> {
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
    pub(super) fn debugger_watch_prepass(&mut self) {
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
}

mod consult_and_eval;
mod serve_and_consult;
