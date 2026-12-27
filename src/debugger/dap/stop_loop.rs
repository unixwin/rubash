//! `StopLoop` implementation for `DapStopLoop`.

use super::*;

// ---------------------------------------------------------------------
// The stop loop
// ---------------------------------------------------------------------

/// What the adapter owes the client when an evaluation outcome
/// comes back: the serve that returns `Evaluate` is re-entered
/// with the outcome installed on the session, and the reply is
/// built there.
enum PendingReply {
    Evaluate {
        seq: i64,
    },
    SetVariable {
        seq: i64,
        /// The variable to re-render from the refreshed
        /// snapshot: the container name, and the element's
        /// display name when the write targeted an element.
        parent: String,
        element: Option<String>,
        /// The value as sent, the fallback rendering when the
        /// refreshed snapshot cannot show the write.
        sent_value: String,
    },
}

/// One entry in the per-stop variables registry.
enum VarRefKey {
    /// A scope of one frame: its locals, or the globals.
    Scope { frame: usize, locals: bool },
    /// The elements of one array variable, by name.
    ArrayOf(String),
}

/// The DAP stop loop: serves each parked stop as protocol
/// traffic. All state here is presentation state — registries
/// that map DAP's integer handles onto the current snapshot —
/// never debugging state.
pub(super) struct DapStopLoop<W: Write> {
    shared: Rc<RefCell<Shared<W>>>,
    pending_reply: Option<PendingReply>,
    frame_ids: HashMap<i64, usize>,
    next_frame_serial: i64,
    var_refs: HashMap<i64, VarRefKey>,
    next_var_ref: i64,
    /// Watch expressions registered through `evaluate` with
    /// context `watch`, by their stored table text.
    watch_registered: HashSet<String>,
}

impl<W: Write + 'static> DapStopLoop<W> {
    pub(super) fn new(shared: Rc<RefCell<Shared<W>>>) -> DapStopLoop<W> {
        DapStopLoop {
            shared,
            pending_reply: None,
            frame_ids: HashMap::new(),
            next_frame_serial: 1,
            var_refs: HashMap::new(),
            next_var_ref: 1,
            watch_registered: HashSet::new(),
        }
    }

    fn alloc_ref(&mut self, key: VarRefKey) -> i64 {
        let reference = self.next_var_ref;
        self.next_var_ref += 1;
        self.var_refs.insert(reference, key);
        reference
    }

    /// Mark the debuggee as running free: from here the reader
    /// thread owns any `pause` that arrives, via the bridge.
    /// Resume-class request handlers call this BEFORE sending
    /// their response, so a client that answers the response
    /// with an immediate `pause` can never race the flag.
    fn mark_running(&mut self) {
        self.shared
            .borrow()
            .bridge
            .running
            .store(true, Ordering::Release);
    }

    /// Mark running and produce the resume outcome.
    fn resume(&mut self, arming: StepArming) -> StopLoopOutcome {
        self.mark_running();
        StopLoopOutcome::Resume(arming)
    }

    /// Answer the request an `Evaluate` outcome belongs to,
    /// from the outcome the executor installed on the session.
    fn answer_evaluation(&mut self, session: &DebugSession, pending: PendingReply) {
        // Output the evaluation itself produced (an explicit
        // `echo`, say) precedes its response.
        self.shared.borrow_mut().drain_output();
        let result = session.last_evaluation().map(|outcome| &outcome.result);
        match pending {
            PendingReply::Evaluate { seq } => match result {
                Some(EvaluationResult::Value(value)) => {
                    let value = crate::debugger::inspect::display_value(value);
                    self.shared.borrow_mut().transport.response(
                        seq,
                        "evaluate",
                        true,
                        Some(Json::obj(vec![
                            ("result", Json::from(value)),
                            ("variablesReference", Json::Int(0)),
                        ])),
                    );
                }
                Some(EvaluationResult::Status(_)) => {
                    self.shared.borrow_mut().transport.response(
                        seq,
                        "evaluate",
                        true,
                        Some(Json::obj(vec![
                            ("result", Json::from("")),
                            ("variablesReference", Json::Int(0)),
                        ])),
                    );
                }
                Some(EvaluationResult::Rejected(diag)) | Some(EvaluationResult::Failed(diag)) => {
                    let message = diag.message.clone();
                    self.shared
                        .borrow_mut()
                        .transport
                        .error_response(seq, "evaluate", &message);
                }
                None => {
                    self.shared.borrow_mut().transport.error_response(
                        seq,
                        "evaluate",
                        "the evaluation produced no outcome",
                    );
                }
            },
            PendingReply::SetVariable {
                seq,
                parent,
                element,
                sent_value,
            } => match result {
                Some(EvaluationResult::Rejected(diag)) | Some(EvaluationResult::Failed(diag)) => {
                    let message = diag.message.clone();
                    self.shared
                        .borrow_mut()
                        .transport
                        .error_response(seq, "setVariable", &message);
                }
                Some(_) => {
                    let value =
                        refreshed_value(session, &parent, element.as_deref()).unwrap_or(sent_value);
                    self.shared.borrow_mut().transport.response(
                        seq,
                        "setVariable",
                        true,
                        Some(Json::obj(vec![("value", Json::from(value))])),
                    );
                }
                None => {
                    self.shared.borrow_mut().transport.error_response(
                        seq,
                        "setVariable",
                        "the write-back produced no outcome",
                    );
                }
            },
        }
    }

    /// Register a watch for an `evaluate` in the `watch`
    /// context, in the session's own table (the stop-and-diff
    /// machinery then tracks it across stops; standard DAP has
    /// no setWatch request, so the watch list arrives exactly
    /// this way). Idempotent per stored text.
    fn register_watch(&mut self, session: &mut DebugSession, expression: &str) {
        let trimmed = expression.trim();
        let (kind, stored) = watch_registration_form(trimmed);
        if self.watch_registered.contains(&stored) {
            return;
        }
        let exists = session
            .breakpoints()
            .watch_entries()
            .any(|entry| matches!(&entry.target, BreakpointTarget::Expression { text } if text == &stored));
        if !exists {
            match kind {
                BreakpointKind::Watch => {
                    session.breakpoints_mut().insert_watch(stored.clone());
                }
                _ => {
                    session
                        .breakpoints_mut()
                        .insert_watch_expression(stored.clone());
                }
            }
        }
        self.watch_registered.insert(stored);
    }
}

/// The table form of a watch expression: a bare name (with or
/// without the leading `$`) is a name watch; anything else is
/// a watch expression, normalized to its `$`-form when it is a
/// plain subscript so the strict re-check can evaluate it.
fn watch_registration_form(expression: &str) -> (BreakpointKind, String) {
    let bare = expression.strip_prefix('$').unwrap_or(expression);
    if is_identifier(bare) {
        return (BreakpointKind::Watch, bare.to_string());
    }
    if let Some(open) = bare.find('[') {
        if is_identifier(&bare[..open]) && bare.ends_with(']') {
            return (BreakpointKind::WatchExpression, format!("${bare}"));
        }
    }
    (BreakpointKind::WatchExpression, expression.to_string())
}

/// Whether `text` is a plain shell identifier.
fn is_identifier(text: &str) -> bool {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() || first == '_' => {}
        _ => return false,
    }
    chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

/// The refreshed rendering of a variable (or one element)
/// after a write-back, read from the session's new inspection
/// snapshot — the same rendering the variables face shows.
fn refreshed_value(session: &DebugSession, parent: &str, element: Option<&str>) -> Option<String> {
    let snapshot = session.inspection()?;
    let variable = snapshot.variable(parent)?;
    match (element, &variable.value) {
        (None, VariableValue::Scalar(value)) => {
            Some(crate::debugger::inspect::display_value(value))
        }
        (None, VariableValue::Unset) => Some(String::new()),
        (None, _) => Some(array_display_value(variable)),
        (Some(child), VariableValue::Indexed(elements)) => {
            let index: i64 = child.strip_prefix('[')?.strip_suffix(']')?.parse().ok()?;
            elements
                .iter()
                .find(|(at, _)| *at == index)
                .map(|(_, value)| crate::debugger::inspect::display_value(value))
        }
        (Some(child), VariableValue::Associative(elements)) => elements
            .iter()
            .find(|(key, _)| key == child)
            .map(|(_, value)| crate::debugger::inspect::display_value(value)),
        _ => None,
    }
}

/// The `value` text of an array variable: its `declare -p`
/// rendering past the `=`, when the snapshot carries one, else
/// a parenthesized element list.
fn array_display_value(variable: &VariableSnapshot) -> String {
    if let Some(declaration) = &variable.declaration {
        if let Some((_, rhs)) = declaration.split_once('=') {
            return rhs.to_string();
        }
    }
    let quote = |value: &str| {
        let mut out = String::from("\"");
        for ch in value.chars() {
            match ch {
                '"' | '\\' | '$' | '`' => {
                    out.push('\\');
                    out.push(ch);
                }
                ch => out.push(ch),
            }
        }
        out.push('"');
        out
    };
    match &variable.value {
        VariableValue::Indexed(elements) => {
            let parts: Vec<String> = elements
                .iter()
                .map(|(index, value)| {
                    format!(
                        "[{index}]={}",
                        quote(&crate::debugger::inspect::display_value(value))
                    )
                })
                .collect();
            format!("({})", parts.join(" "))
        }
        VariableValue::Associative(elements) => {
            let parts: Vec<String> = elements
                .iter()
                .map(|(key, value)| {
                    format!(
                        "[{key}]={}",
                        quote(&crate::debugger::inspect::display_value(value))
                    )
                })
                .collect();
            format!("({})", parts.join(" "))
        }
        _ => String::new(),
    }
}

impl<W: Write + 'static> StopLoop for DapStopLoop<W> {
    /// A mid-run announcement (design 5.3's condition failure
    /// report) rides the adapter's console channel, the same
    /// one the section 5.4 watch banner uses.
    fn announce(&mut self, _session: &DebugSession, text: &str) {
        self.shared.borrow_mut().console(format!("{text}\n"));
    }

    fn serve(&mut self, session: &mut DebugSession) -> StopLoopOutcome {
        // Re-entry after an evaluation: the same stop, still
        // parked; the registries stay valid and only the owed
        // reply is new.
        if let Some(pending) = self.pending_reply.take() {
            self.answer_evaluation(session, pending);
            return self.request_loop(session);
        }

        let stop = session
            .last_stop()
            .cloned()
            .unwrap_or_else(super::super::event::StopInfo::entry);
        self.frame_ids.clear();
        self.var_refs.clear();
        self.next_var_ref = 1;
        self.next_frame_serial = 1;

        // The entry stop with stopOnEntry off resumes silently:
        // its queued events are drained (nothing else can be in
        // the queue yet) and no stopped event is sent. Breakpoints
        // still apply from the first line — they live in the
        // table, not in this presentation.
        if stop.reason == StopReason::Entry && !self.shared.borrow().stop_on_entry {
            let _ = session.drain_events();
            return self.resume(StepArming::Continue);
        }

        // Presentation order: debuggee output first, then the
        // stop's own announcements (watch banners), then the
        // stopped event.
        self.shared.borrow_mut().drain_output();
        let mut watch_changes = Vec::new();
        for event in session.drain_events() {
            match event {
                DebugEvent::WatchChanged(change) => watch_changes.push(change),
                DebugEvent::Stopped(_) | DebugEvent::SessionStarted => {}
                other => {
                    let mut shared = self.shared.borrow_mut();
                    translate_event(&mut shared, other, Some(session));
                }
            }
        }
        {
            let mut shared = self.shared.borrow_mut();
            for change in &watch_changes {
                shared.console(watch_banner(change));
            }
        }

        // A pause serviced at this stop answers the request the
        // reader thread applied to the flag.
        if stop.reason == StopReason::Pause {
            let pending = self
                .shared
                .borrow()
                .bridge
                .pause_reply_seq
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take();
            if let Some(seq) = pending {
                self.shared
                    .borrow_mut()
                    .transport
                    .response(seq, "pause", true, None);
            }
        }

        let (reason, hit_ids): (&str, Vec<u32>) = match &stop.reason {
            StopReason::Entry => ("entry", Vec::new()),
            StopReason::Breakpoint(id) => ("breakpoint", vec![id.number()]),
            StopReason::FunctionBreakpoint(id) => ("function breakpoint", vec![id.number()]),
            StopReason::Step => {
                if watch_changes.is_empty() {
                    ("step", Vec::new())
                } else {
                    // The stop-and-diff rule of section 5.4: a
                    // step stop whose watch fired IS the watch
                    // stop, presented with DAP's watch reason.
                    ("data breakpoint", Vec::new())
                }
            }
            StopReason::Watchpoint(id) => ("data breakpoint", vec![id.number()]),
            StopReason::Pause => ("pause", Vec::new()),
            StopReason::Exception(_) => ("exception", Vec::new()),
        };
        let mut body = vec![
            ("reason", Json::from(reason)),
            ("threadId", Json::Int(THREAD_ID)),
            ("allThreadsStopped", Json::Bool(true)),
        ];
        if !hit_ids.is_empty() {
            body.push((
                "hitBreakpointIds",
                Json::Array(hit_ids.iter().map(|id| Json::Int(i64::from(*id))).collect()),
            ));
        }
        if let Some(text) = &stop.command_text {
            body.push(("text", Json::from(text.clone())));
        }
        self.shared
            .borrow_mut()
            .transport
            .event("stopped", Some(Json::obj(body)));

        self.request_loop(session)
    }
}

impl<W: Write + 'static> DapStopLoop<W> {
    /// The parked-stop request loop: answer requests against
    /// the session until one of them resumes, terminates, or
    /// detaches the debuggee — or the client vanishes, which
    /// terminates it (nobody is listening anymore).
    fn request_loop(&mut self, session: &mut DebugSession) -> StopLoopOutcome {
        let frame_depth = session
            .last_stop()
            .map(|stop| stop.frame_depth)
            .unwrap_or(0);
        loop {
            let Some((seq, command, arguments)) = self.shared.borrow_mut().next_request() else {
                let _ = session.die(TERMINATE_SIGNAL);
                return self.resume(StepArming::Continue);
            };
            match command.as_str() {
                "threads" => {
                    let name = self.shared.borrow().thread_name.clone();
                    self.respond(
                        seq,
                        "threads",
                        Some(Json::obj(vec![(
                            "threads",
                            Json::Array(vec![Json::obj(vec![
                                ("id", Json::Int(THREAD_ID)),
                                ("name", Json::from(name)),
                            ])]),
                        )])),
                    );
                }
                "stackTrace" => {
                    let frames = self.render_frames(session);
                    let total = frames.len();
                    self.respond(
                        seq,
                        "stackTrace",
                        Some(Json::obj(vec![
                            ("stackFrames", Json::Array(frames)),
                            ("totalFrames", Json::Int(total as i64)),
                        ])),
                    );
                }
                "scopes" => match self.render_scopes(&arguments) {
                    Ok(scopes) => {
                        self.respond(
                            seq,
                            "scopes",
                            Some(Json::obj(vec![("scopes", Json::Array(scopes))])),
                        );
                    }
                    Err(message) => self.fail(seq, "scopes", &message),
                },
                "variables" => match self.render_variables(session, &arguments) {
                    Ok(variables) => {
                        self.respond(
                            seq,
                            "variables",
                            Some(Json::obj(vec![("variables", Json::Array(variables))])),
                        );
                    }
                    Err(message) => self.fail(seq, "variables", &message),
                },
                "evaluate" => {
                    let Some(expression) = arguments.get("expression").and_then(Json::as_str)
                    else {
                        self.fail(seq, "evaluate", "evaluate requires an `expression`");
                        continue;
                    };
                    let expression = expression.to_string();
                    let context = arguments
                        .get("context")
                        .and_then(Json::as_str)
                        .unwrap_or("repl");
                    let mut eval_text = expression.clone();
                    let mode = match context {
                        // Implicit faces: the strict checker
                        // (design sections 5.3/7.5). An editor
                        // hovers the identifier under the cursor,
                        // not its `$`-form, so a bare name renders
                        // from the stop's snapshot exactly like
                        // `print` and watch do (arrays whole,
                        // unset named) instead of evaluating to
                        // its own literal text.
                        "hover" | "clipboard" => {
                            let bare = expression.trim();
                            if is_identifier(bare) {
                                if let Some(snapshot) = session.inspection() {
                                    if let Some(variable) = snapshot.variable(bare) {
                                        let rendered =
                                            super::super::inspect::render_watch_value(variable)
                                                .unwrap_or_else(|| "unset".to_string());
                                        self.respond(
                                            seq,
                                            "evaluate",
                                            Some(Json::obj(vec![
                                                ("result", Json::from(rendered)),
                                                ("variablesReference", Json::Int(0)),
                                            ])),
                                        );
                                        continue;
                                    }
                                }
                                eval_text = format!("${bare}");
                            } else {
                                let (kind, stored) = watch_registration_form(bare);
                                if kind == BreakpointKind::WatchExpression {
                                    eval_text = stored;
                                }
                            }
                            PowerMode::Implicit
                        }
                        "watch" => {
                            self.register_watch(session, &expression);
                            // The watch face evaluates the
                            // registered form: a bare name the
                            // user typed means the variable, so
                            // the evaluation text is its `$`-form
                            // (the same text the stop-and-diff
                            // re-check will use at later stops).
                            let (kind, stored) = watch_registration_form(expression.trim());
                            eval_text = match kind {
                                BreakpointKind::Watch => format!("${stored}"),
                                _ => stored,
                            };
                            PowerMode::Implicit
                        }
                        // The debug console is an explicit user
                        // artifact: full power (section 5.3).
                        _ => PowerMode::Explicit,
                    };
                    let frame = match arguments.get("frameId").and_then(Json::as_i64) {
                        Some(frame_id) => match self.frame_ids.get(&frame_id) {
                            Some(index) => Some(*index),
                            None => {
                                self.fail(seq, "evaluate", "unknown frameId");
                                continue;
                            }
                        },
                        None => None,
                    };
                    self.pending_reply = Some(PendingReply::Evaluate { seq });
                    return StopLoopOutcome::Evaluate(EvaluationRequest {
                        mode,
                        text: eval_text,
                        frame,
                    });
                }
                "setVariable" => match self.prepare_set_variable(seq, &arguments) {
                    Ok((text, pending)) => {
                        self.pending_reply = Some(pending);
                        return StopLoopOutcome::Evaluate(EvaluationRequest {
                            mode: PowerMode::Explicit,
                            text,
                            frame: None,
                        });
                    }
                    Err(message) => self.fail(seq, "setVariable", &message),
                },
                "setBreakpoints" => {
                    let given = arguments
                        .get("source")
                        .and_then(|source| source.get("path"))
                        .and_then(Json::as_str)
                        .unwrap_or("")
                        .to_string();
                    let identity = file_identity(&given);
                    let specs = arguments
                        .get("breakpoints")
                        .and_then(Json::as_array)
                        .map(|items| items.to_vec())
                        .unwrap_or_default();
                    let rendered = apply_source_breakpoints(session, &identity, &specs);
                    self.respond(
                        seq,
                        "setBreakpoints",
                        Some(Json::obj(vec![("breakpoints", Json::Array(rendered))])),
                    );
                }
                "setFunctionBreakpoints" => {
                    let specs = arguments
                        .get("breakpoints")
                        .and_then(Json::as_array)
                        .map(|items| items.to_vec())
                        .unwrap_or_default();
                    let rendered = apply_function_breakpoints(session, &specs);
                    self.respond(
                        seq,
                        "setFunctionBreakpoints",
                        Some(Json::obj(vec![("breakpoints", Json::Array(rendered))])),
                    );
                }
                "setExceptionBreakpoints" => match apply_exception_filters(session, &arguments) {
                    Ok(()) => {
                        self.respond(
                            seq,
                            "setExceptionBreakpoints",
                            Some(Json::obj(vec![("breakpoints", Json::Array(vec![]))])),
                        );
                    }
                    Err(unknown) => {
                        self.fail(
                            seq,
                            "setExceptionBreakpoints",
                            &format!("unknown exception filter(s): {}", unknown.join(", ")),
                        );
                    }
                },
                "exceptionInfo" => {
                    // WP-15's request shape, with the row-12
                    // producers behind it: at an exception stop
                    // the session's recorded site answers — the
                    // same site DE-06 reported and the stop parked
                    // at. At any other stop the honest answer
                    // stands: the stop carries no exception.
                    let site = match session.last_stop().map(|stop| &stop.reason) {
                        Some(StopReason::Exception(_)) => session.last_exception_site().cloned(),
                        _ => None,
                    };
                    match site {
                        Some(site) => {
                            let id = super::super::session::exception_filter_id(site.kind);
                            let kind_name = match site.kind {
                                ExceptionKind::ErrTrap => "ERR trap",
                                ExceptionKind::Errexit => "errexit",
                                ExceptionKind::ParseError => "parse error",
                            };
                            let description = match site.kind {
                                ExceptionKind::ErrTrap => "an ERR trap action is about to run",
                                ExceptionKind::Errexit => {
                                    "an errexit decision is about to end the shell"
                                }
                                ExceptionKind::ParseError => "a parse error is terminating the run",
                            };
                            let location = site
                                .location
                                .map(|loc| format!(" at {}:{}", loc.file, loc.line))
                                .unwrap_or_default();
                            self.respond(
                                seq,
                                "exceptionInfo",
                                Some(Json::obj(vec![
                                    ("exceptionId", Json::from(id)),
                                    ("description", Json::from(description)),
                                    ("breakMode", Json::from("always")),
                                    (
                                        "details",
                                        Json::obj(vec![
                                            (
                                                "message",
                                                Json::from(format!(
                                                    "{kind_name} (status {}){location}",
                                                    site.status
                                                )),
                                            ),
                                            ("typeName", Json::from(id)),
                                        ]),
                                    ),
                                ])),
                            );
                        }
                        None => {
                            self.fail(
                                seq,
                                "exceptionInfo",
                                "exceptionInfo: the current stop carries no exception site",
                            );
                        }
                    }
                }
                "continue" => {
                    self.mark_running();
                    self.respond(
                        seq,
                        "continue",
                        Some(Json::obj(vec![("allThreadsContinued", Json::Bool(true))])),
                    );
                    return StopLoopOutcome::Resume(StepArming::Continue);
                }
                "next" => {
                    self.mark_running();
                    self.respond(seq, "next", None);
                    return StopLoopOutcome::Resume(StepArming::StepOver {
                        max_depth: frame_depth,
                    });
                }
                "stepIn" => {
                    self.mark_running();
                    self.respond(seq, "stepIn", None);
                    return StopLoopOutcome::Resume(StepArming::StepInto);
                }
                "stepOut" => {
                    self.mark_running();
                    self.respond(seq, "stepOut", None);
                    return StopLoopOutcome::Resume(StepArming::Finish { frame_depth });
                }
                "pause" => {
                    // Already parked: the pause is serviced by
                    // this very stop.
                    self.respond(seq, "pause", None);
                }
                "terminate" => {
                    self.respond(seq, "terminate", None);
                    let _ = session.die(TERMINATE_SIGNAL);
                    return self.resume(StepArming::Continue);
                }
                "disconnect" => {
                    self.respond(seq, "disconnect", None);
                    let terminate = arguments
                        .get("terminateDebuggee")
                        .and_then(Json::as_bool)
                        .unwrap_or(true);
                    if terminate {
                        let _ = session.die(TERMINATE_SIGNAL);
                        return self.resume(StepArming::Continue);
                    }
                    self.shared
                        .borrow()
                        .bridge
                        .running
                        .store(true, Ordering::Release);
                    return StopLoopOutcome::Detach;
                }
                "initialize" | "launch" | "attach" | "configurationDone" => {
                    self.fail(
                        seq,
                        &command,
                        &format!("'{command}' is not valid while the debuggee is stopped"),
                    );
                }
                _ => {
                    self.fail(seq, &command, &format!("unsupported request: {command}"));
                }
            }
        }
    }

    /// Build a `setVariable` write-back: an assignment in the
    /// design section 7.6 shape, evaluated explicitly so it
    /// travels the engine's real assignment path — attributes,
    /// namerefs, and the freshness mirrors stay coherent by
    /// construction, and a readonly refusal is the path's own
    /// answer, returned to the client as the error.
    fn prepare_set_variable(
        &mut self,
        seq: i64,
        arguments: &Json,
    ) -> Result<(String, PendingReply), String> {
        let reference = arguments
            .get("variablesReference")
            .and_then(Json::as_i64)
            .ok_or("setVariable requires a variablesReference")?;
        let name = arguments
            .get("name")
            .and_then(Json::as_str)
            .ok_or("setVariable requires a name")?
            .to_string();
        let value = arguments
            .get("value")
            .and_then(Json::as_str)
            .ok_or("setVariable requires a string value")?
            .to_string();
        match self.var_refs.get(&reference) {
            Some(VarRefKey::Scope { .. }) => {
                if !is_identifier(&name) {
                    return Err(format!("'{name}' is not a variable name"));
                }
                Ok((
                    format!("{}={}", name, shell_single_quote(&value)),
                    PendingReply::SetVariable {
                        seq,
                        parent: name,
                        element: None,
                        sent_value: value,
                    },
                ))
            }
            Some(VarRefKey::ArrayOf(parent)) => {
                let parent = parent.clone();
                // The element's display name is its subscript:
                // `[3]` for an indexed element, the bare key
                // for an associative one.
                let subscript = if name.starts_with('[') && name.ends_with(']') {
                    name.clone()
                } else {
                    format!("[{name}]")
                };
                Ok((
                    format!("{}{}={}", parent, subscript, shell_single_quote(&value)),
                    PendingReply::SetVariable {
                        seq,
                        parent,
                        element: Some(name),
                        sent_value: value,
                    },
                ))
            }
            _ => Err("unknown variablesReference".to_string()),
        }
    }

    /// Render the snapshot's frames as DAP stack frames,
    /// allocating the frame ids `evaluate` and `scopes` key on.
    fn render_frames(&mut self, session: &DebugSession) -> Vec<Json> {
        let Some(snapshot) = session.inspection() else {
            return Vec::new();
        };
        let mut frames = Vec::new();
        for (index, frame) in snapshot.frames.iter().enumerate() {
            let id = self.next_frame_serial + index as i64;
            self.frame_ids.insert(id, index);
            let line: i64 = frame.line.parse().unwrap_or(1);
            let mut source = vec![("name", Json::from(source_name(&frame.source)))];
            if std::path::Path::new(&frame.source).is_file() {
                source.push(("path", Json::from(frame.source.clone())));
            }
            frames.push(Json::obj(vec![
                ("id", Json::Int(id)),
                ("name", Json::from(frame.function.clone())),
                (
                    "source",
                    Json::Object(
                        source
                            .into_iter()
                            .map(|(k, v)| (k.to_string(), v))
                            .collect(),
                    ),
                ),
                ("line", Json::Int(if line < 1 { 1 } else { line })),
                ("column", Json::Int(1)),
            ]));
        }
        self.next_frame_serial += snapshot.frames.len() as i64;
        frames
    }

    /// The two scopes of one frame: its locals and the globals.
    fn render_scopes(&mut self, arguments: &Json) -> Result<Vec<Json>, String> {
        let frame_id = arguments
            .get("frameId")
            .and_then(Json::as_i64)
            .ok_or("scopes requires a frameId")?;
        let frame = *self.frame_ids.get(&frame_id).ok_or("unknown frameId")?;
        let locals = self.alloc_ref(VarRefKey::Scope {
            frame,
            locals: true,
        });
        let globals = self.alloc_ref(VarRefKey::Scope {
            frame,
            locals: false,
        });
        Ok(vec![
            Json::obj(vec![
                ("name", Json::from("Locals")),
                ("variablesReference", Json::Int(locals)),
                ("expensive", Json::Bool(false)),
            ]),
            Json::obj(vec![
                ("name", Json::from("Globals")),
                ("variablesReference", Json::Int(globals)),
                ("expensive", Json::Bool(false)),
            ]),
        ])
    }

    /// Render one registry entry's children from the current
    /// snapshot.
    fn render_variables(
        &mut self,
        session: &DebugSession,
        arguments: &Json,
    ) -> Result<Vec<Json>, String> {
        let reference = arguments
            .get("variablesReference")
            .and_then(Json::as_i64)
            .ok_or("variables requires a variablesReference")?;
        let key = self
            .var_refs
            .get(&reference)
            .ok_or("unknown variablesReference")?;
        let snapshot = session
            .inspection()
            .ok_or("no inspection snapshot at this stop")?;
        let mut rendered = Vec::new();
        match key {
            VarRefKey::Scope { frame, locals } => {
                let wanted = if *locals { Some(*frame) } else { None };
                let names: Vec<String> = snapshot
                    .variables
                    .iter()
                    .filter(|variable| variable.scope_depth == wanted)
                    .map(|variable| variable.name.clone())
                    .collect();
                for name in names {
                    if let Some(variable) = snapshot.variable(&name) {
                        rendered.push(self.render_variable(variable));
                    }
                }
            }
            VarRefKey::ArrayOf(parent) => {
                let parent = parent.clone();
                let Some(variable) = snapshot.variable(&parent) else {
                    return Ok(Vec::new());
                };
                match &variable.value {
                    VariableValue::Indexed(elements) => {
                        for (index, value) in elements {
                            rendered.push(Json::obj(vec![
                                ("name", Json::from(format!("[{index}]"))),
                                (
                                    "value",
                                    Json::from(super::super::inspect::display_value(value)),
                                ),
                                ("evaluateName", Json::from(format!("${parent}[{index}]"))),
                                ("variablesReference", Json::Int(0)),
                            ]));
                        }
                    }
                    VariableValue::Associative(elements) => {
                        for (key, value) in elements {
                            rendered.push(Json::obj(vec![
                                ("name", Json::from(key.clone())),
                                (
                                    "value",
                                    Json::from(super::super::inspect::display_value(value)),
                                ),
                                ("evaluateName", Json::from(format!("${parent}[{key}]"))),
                                ("variablesReference", Json::Int(0)),
                            ]));
                        }
                    }
                    _ => {}
                }
            }
        }
        Ok(rendered)
    }

    /// One snapshot variable as a DAP `Variable`: arrays get a
    /// registry reference for their elements; everything else
    /// renders inline.
    fn render_variable(&mut self, variable: &VariableSnapshot) -> Json {
        let (value, reference) = match &variable.value {
            VariableValue::Unset => (String::new(), 0),
            VariableValue::Scalar(text) => (super::super::inspect::display_value(text), 0),
            VariableValue::Indexed(_) | VariableValue::Associative(_) => (
                array_display_value(variable),
                self.alloc_ref(VarRefKey::ArrayOf(variable.name.clone())),
            ),
        };
        Json::obj(vec![
            ("name", Json::from(variable.name.clone())),
            ("value", Json::from(value)),
            ("evaluateName", Json::from(format!("${}", variable.name))),
            ("variablesReference", Json::Int(reference)),
        ])
    }

    fn respond(&mut self, seq: i64, command: &str, body: Option<Json>) {
        self.shared
            .borrow_mut()
            .transport
            .response(seq, command, true, body);
    }

    fn fail(&mut self, seq: i64, command: &str, message: &str) {
        self.shared
            .borrow_mut()
            .transport
            .error_response(seq, command, message);
    }
}
