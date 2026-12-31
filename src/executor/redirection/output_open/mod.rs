mod target;

use super::*;

impl Executor {
    pub(super) fn write_state_output_or_diagnostic(
        &mut self,
        cmd: &CommandNode,
        state: &OutputFdState,
        fd: u32,
        output: &[u8],
    ) -> Result<(), ExecuteError> {
        match state.write_to_fd(self, fd, output) {
            Ok(()) => Ok(()),
            Err(error)
                if !state.foreign_drain
                    && (self.respawned_child_broken_pipe_dies()
                        || self.fork_child_broken_pipe_dies())
                    && is_broken_pipe_output_error(&error) =>
            {
                Err(ExecuteError::BrokenPipe)
            }
            Err(error) if state.foreign_drain && is_broken_pipe_output_error(&error) => {
                // The foreign child already wrote (or failed) inside its
                // own process; this drain is only replaying captured bytes.
                // Keep the pre-#4255 loss silent rather than manufacturing
                // a write verdict in the parent.
                Ok(())
            }
            Err(ExecuteError::BrokenPipe) if !state.foreign_drain => {
                // rubash#4445: the write met a broken pipe but this
                // is not the element's SIGPIPE death (the disposition
                // is ignored or trapped, per the arm above): GNU
                // folds the failure into the builtin's status like
                // any other write error (sh_chkwrite) — diagnostic
                // plus exit 1, and a trapped disposition dispatches
                // its action. A broken diagnostic channel stays
                // silent, and unchecked writers keep their exemption.
                if fd == 2 || builtin_output_write_is_unchecked(cmd) {
                    return Ok(());
                }
                let command = cmd.words.first().map(String::as_str).unwrap_or("command");
                let text = format!(
                    "{}{command}: write error: Broken pipe\n",
                    self.diagnostic_prefix()
                );
                let _ = state.write_to_fd(self, 2, text.as_bytes());
                self.exit_code = 1;
                self.last_builtin_write_failed.set(true);
                self.run_broken_pipe_trap()?;
                Ok(())
            }
            Err(error) if is_closed_output_error(&error) => {
                if fd == 2 {
                    // A failed fd-2 write (closed descriptor / broken stderr
                    // pipe) is lost like GNU's builtin_error: no diagnostic,
                    // no status change (rubash#699 R1.3).
                    return Ok(());
                }
                if state.foreign_drain {
                    // rubash#2378: a foreign child's drained stream —
                    // its write to the closed fd already failed inside
                    // the child; discard with no diagnostic and no
                    // status change.
                    return Ok(());
                }
                if builtin_output_write_is_unchecked(cmd) {
                    return Ok(());
                }
                self.write_bad_output_fd_diagnostic(cmd, state)?;
                self.exit_code = 1;
                self.last_builtin_write_failed.set(true);
                Ok(())
            }
            Err(error) => {
                // rubash#1496: a NON-closed write failure on the stdout
                // stream (ENOSPC from a /dev/full redirect target is the
                // canonical case) is GNU's sh_chkwrite arm
                // (builtins/common.c:320-334): the command reports
                // `<name>: write error: <strerror>` through builtin_error
                // and fails with status 1 — the io error must not escape
                // to the command boundary, which renders it bare as
                // `<script>: line N: <strerror>` under the shell's name.
                if fd == 1 {
                    if let ExecuteError::IoError(io_error) = &error {
                        if !builtin_output_write_is_unchecked(cmd) {
                            let command =
                                cmd.words.first().map(String::as_str).unwrap_or("command");
                            let text = format!(
                                "{}{command}: write error: {}\n",
                                self.diagnostic_prefix(),
                                crate::posix_errors::message(io_error)
                            );
                            // The diagnostic rides fd 2 as THIS command's
                            // redirects bound it; a failed delivery (fd 2
                            // is the same full device) is lost like GNU's.
                            let _ = state.write_to_fd(self, 2, text.as_bytes());
                            self.exit_code = 1;
                            self.last_builtin_write_failed.set(true);
                        }
                        return Ok(());
                    }
                }
                Err(error)
            }
        }
    }

    pub(super) fn command_output_fd_state(&self) -> OutputFdState {
        let mut state = OutputFdState {
            fds: HashMap::new(),
            list_binds: HashMap::new(),
            saw_output_redirect: false,
            redirect_failed: false,
            defer_stdout_writes: false,
            deferred_stdout: std::cell::RefCell::new(Vec::new()),
            persist_move_closes: false,
            undoable_walk: true,
            diagnostics_muted: false,
            open_failure_via_error: false,
            resolve_only_numbered: false,
            foreign_drain: false,
            preflight_stage_stdio: false,
            first_open_error: std::cell::RefCell::new(None),
            shared_with: HashMap::new(),
            path_handle_cache: std::cell::RefCell::new(HashMap::new()),
            preopened: HashMap::new(),
        };
        state.fds.insert(1, OutputTarget::Stdout);
        state.fds.insert(2, OutputTarget::Stderr);

        // FdTable is the semantic source of truth for every output endpoint.
        for (fd, entry) in &self.fd_table.entries {
            let target = if entry.closed {
                OutputTarget::Closed
            } else if let Some(endpoint) = entry.write.as_ref() {
                match endpoint {
                    FdWriteEndpoint::Stdout => {
                        // fd 1's live alias stays live (an `exec > f` inside
                        // the body must retarget plain stdout writes); every
                        // OTHER fd's Stdout endpoint is a dup2 snapshot of
                        // the original stdout object (rubash#170) — carrying
                        // the binding recorded at dup time when one exists
                        // (rubash#223).
                        if *fd == 1 {
                            OutputTarget::Stdout
                        } else if let Some(record) = self.fd_table.stdout_alias_generation.get(fd) {
                            OutputTarget::ProcessStdoutAt(*record)
                        } else {
                            OutputTarget::ProcessStdout
                        }
                    }
                    FdWriteEndpoint::Stderr => {
                        // fd 2's live alias stays live (an `exec 2> f` inside
                        // the body must retarget plain stderr writes); every
                        // OTHER fd's Stderr endpoint is a dup2 snapshot of
                        // the original stderr object (rubash#279), mirroring
                        // the Stdout/ProcessStdout split above.
                        if *fd == 2 {
                            OutputTarget::Stderr
                        } else {
                            OutputTarget::ProcessStderr
                        }
                    }
                    FdWriteEndpoint::File(file_fd) => {
                        let path = shell_display_path(&file_fd.path.to_string_lossy());
                        if is_null_device(&path) {
                            OutputTarget::Null
                        } else {
                            OutputTarget::SharedFile(file_fd.clone())
                        }
                    }
                    FdWriteEndpoint::CoprocStdin { pid, .. } => OutputTarget::CoprocStdin(*pid),
                    // rubash#1898: a /dev/full binding seeds the
                    // FullDevice target, so `echo x >&7` on an
                    // exec-bound fd fails exactly like the direct
                    // redirect face.
                    FdWriteEndpoint::FullDevice => OutputTarget::FullDevice,
                    // rubash#2042: a 0644-class synthetic /proc
                    // binding seeds the ProcContentWrite target, so
                    // `echo x >&3` on an exec-bound fd fails EINVAL
                    // exactly like the direct redirect face.
                    FdWriteEndpoint::ProcContentWrite => OutputTarget::ProcContentWrite,
                    FdWriteEndpoint::ProcessSubstitution { path, .. } => {
                        OutputTarget::Path(path.to_string_lossy().into_owned())
                    }
                    // rubash#2385: an installed complementary channel
                    // end seeds its walk-level twin, so a dup onto it
                    // (`echo x >&4` after `exec 4> /dev/fd/3`) appends
                    // through the walk like any other write.
                    FdWriteEndpoint::PipeChannel(input) => OutputTarget::PipeChannel(input.clone()),
                }
            } else {
                OutputTarget::Closed
            };
            state.fds.insert(*fd, target);
        }

        state
    }

    pub(super) fn apply_ordered_output_redirects(
        &mut self,
        cmd: &CommandNode,
        state: &mut OutputFdState,
    ) -> Result<bool, ExecuteError> {
        // rubash#3991: the descriptor space this walk evolves, in
        // the shared walk currency (see FdWalkSpace in
        // trap_exec.rs). This walk resolves dup sources against its
        // own OutputFdState model, but the undo-save slots a fixed
        // entry earns are a fact of the walk itself
        // (fd_walk_undo_save_slots), so a shadow space tracks the
        // walk: each fixed entry's saves are registered — and
        // snapshotted into the routing state in this walk's
        // currency — before the entry is performed, and the shadow
        // records the entry as the walk passes it.
        let mut route_walk = crate::executor::trap_exec::FdWalkSpace::new();
        let mut route_occupied: std::collections::HashSet<u32> = std::collections::HashSet::new();
        // rubash#4027: the fds an earlier entry's undo save will
        // restore after this walk — the `source` of every
        // add_undo_redirect the registration below records. GNU
        // replays the whole undo chain at command end
        // (cleanup_redirects, execute_cmd.c:507 → do_redirections on
        // redirection_undo_list), so a move's unpersistable close —
        // no save of its own when the target was closed
        // (redir.c:1169-1177) — still leaves fd N open when an
        // EARLIER entry saved it: `echo a 9>other.txt 8>&9-` with fd
        // 9 ambient ends with fd 9 restored to its pre-list binding,
        // not closed. Populated only on undoable_walks; an RX_ACTIVE
        // walk earns no saves at all.
        let mut walk_restored_fds: std::collections::HashSet<u32> =
            std::collections::HashSet::new();
        for (index, redirect) in cmd.redirects.iter().enumerate() {
            if let Some(fd) = redirect.fd {
                route_occupied.insert(fd);
            }
            if redirect.fd_var.is_none() {
                // rubash#3991: on an undoable walk, register this
                // entry's undo saves before it is performed
                // (fd_walk_register_saves): the save is a real
                // descriptor in GNU's walk, so a later entry of this
                // list can dup from the save slot. The snapshot
                // freezes the save's at-position model — a dup2
                // snapshot of the source's binding, so the live std
                // aliases freeze to the process objects exactly as
                // the dup arms below freeze them (rubash#170/#279).
                // An active walk (pipeline stage, external child)
                // has no saves at all.
                if state.undoable_walk {
                    for (slot, source) in
                        self.fd_walk_register_saves(&mut route_walk, redirect, &route_occupied)
                    {
                        route_occupied.insert(slot);
                        walk_restored_fds.insert(source);
                        if let Some(target) = self.walk_dup_source_target(state, source) {
                            let target = match (source, target) {
                                (1, OutputTarget::Stdout) => OutputTarget::ProcessStdout,
                                (2, OutputTarget::Stderr) => OutputTarget::ProcessStderr,
                                (_, target) => target,
                            };
                            state.fds.insert(slot, target);
                        }
                        let bound = self.list_dup_model(state, source);
                        state.list_binds.insert(slot, bound);
                    }
                }
                self.fd_walk_record_fixed_entry(&mut route_walk, redirect);
            }
            // rubash#1359: a `{var}` redirection is a redir_varassign
            // (GNU redir.c:1133-1166) — it allocates a fresh descriptor
            // >= 10 and is applied exactly once by
            // apply_dynamic_fd_var_redirects; it NEVER binds the
            // command's own fd 0/1/2. Walking it here defaulted its fd
            // to 1 and rerouted the command's stdout into the var-fd
            // target (a literal file named `>(cat)` for a procsub
            // target; a delayed flush for a plain file target). The
            // async-stdio walk in compound_exec.rs skips fd_var entries
            // for the same reason.
            if redirect.fd_var.is_some() {
                // rubash#2552: a `{var}` CLOSE
                // is the one fd_var effect the seeded state cannot
                // reflect — the applier only RECORDS it
                // (fd_var_pending_closes) for the spawn delivery
                // instead of closing the descriptor in this shell's
                // table, and that delivery consumes the records
                // before the post-wait routing caller runs this
                // walk. Fold the close into the walk state at its
                // list position, resolving the variable exactly as
                // the applier did (dynamic_fd_variable_value — the
                // same resolution varfd_close_hits_stdio falls back
                // to for the routing caller): a `{v}>&-` with v=1
                // closes fd 1 for this command (GNU redir.c:1219-1248
                // r_close_this under REDIR_VARASSIGN), so the drained
                // fd-2 bytes must route past a Closed fd 1 instead of
                // the walk reporting "no output redirect" and the
                // caller discarding the whole drained pair. A
                // `{var}` dup's move form (`{v}>&N-`) likewise closes
                // its source at this position (the other recorded
                // output close, redir.c:1137-1166). Binds and plain
                // dups stay skipped: the applier installed those in
                // the fd table, so the seeded state already carries
                // them at the variable's descriptor.
                match redirect.kind {
                    crate::parser::RedirectKind::CloseOutput => {
                        if let Some(fd) = redirect
                            .fd_var
                            .as_deref()
                            .and_then(|name| self.dynamic_fd_variable_value(name))
                        {
                            state.fds.insert(fd, OutputTarget::Closed);
                            state.list_binds.insert(fd, ListBound::Closed);
                            state.shared_with.remove(&fd);
                            state.saw_output_redirect = true;
                            route_walk
                                .insert(fd, crate::executor::trap_exec::FdWalkBinding::Closed);
                        }
                    }
                    crate::parser::RedirectKind::DuplicateOutput => {
                        let target = self.expand_redirect_target(redirect);
                        if let Some((source_fd, true)) = redirect_target_fd_and_move(&target) {
                            state.fds.insert(source_fd, OutputTarget::Closed);
                            state.list_binds.insert(source_fd, ListBound::Closed);
                            state.shared_with.remove(&source_fd);
                            state.saw_output_redirect = true;
                            route_walk.insert(
                                source_fd,
                                crate::executor::trap_exec::FdWalkBinding::Closed,
                            );
                        }
                    }
                    _ => {}
                }
                continue;
            }
            // rubash#2562: record this list's input-side bindings at
            // their positions (see ListBound) — the output graph
            // seeded from the ambient table cannot see them, and the
            // dup arms below resolve their source against this
            // record. A numbered binding also shadows any ambient
            // model in `fds`: the newest binding of the fd is the
            // input-side one, so a later dup must not clone the
            // ambient description the list replaced.
            match redirect.kind {
                crate::parser::RedirectKind::Input
                | crate::parser::RedirectKind::HereDoc
                | crate::parser::RedirectKind::HereString => {
                    let fd = redirect_fd_or_default(redirect, 0);
                    // rubash#3195: GNU materializes the heredoc body
                    // first (here_document_to_fd, redir.c:1072) and
                    // the dup2 onto a redirector at/above the
                    // RLIMIT_NOFILE soft limit then fails EBADF
                    // (redir.c:1120) — the same limit gate the
                    // DuplicateInput arm below runs, through this
                    // walk's failure protocol, naming the redirector
                    // itself. (The diagnostic-routing passes over
                    // this walk cannot re-fire it: the fd-number
                    // matcher in failing_open_redirect_index locates
                    // a heredoc limit failure's entry, so the routing
                    // walk resolves only the entries before it.)
                    if matches!(
                        redirect.kind,
                        crate::parser::RedirectKind::HereDoc
                            | crate::parser::RedirectKind::HereString
                    ) && self.redirect_fd_over_limit(fd)
                    {
                        self.limit_gate_fail(state, fd)?;
                        return Ok(true);
                    }
                    state.list_binds.insert(fd, ListBound::ReadOnly);
                    if fd >= 3 {
                        state.fds.remove(&fd);
                        state.shared_with.remove(&fd);
                    }
                }
                crate::parser::RedirectKind::ReadWrite => {
                    let fd = redirect_fd_or_default(redirect, 0);
                    let bound = match self.readwrite_list_bound(Some(index), redirect) {
                        Ok(bound) => bound,
                        Err((target, error)) => {
                            let error = crate::posix_errors::path_error(&target, error);
                            if state.open_failure_via_error {
                                let mut slot = state.first_open_error.borrow_mut();
                                if slot.is_none() {
                                    *slot = Some((error.kind(), error.to_string()));
                                }
                            } else {
                                let mut stderr = Vec::new();
                                writeln!(&mut stderr, "{}{error}", self.error_prefix())?;
                                state.write_to_fd(self, 2, &stderr)?;
                            }
                            self.exit_code = 1;
                            state.redirect_failed = true;
                            return Ok(true);
                        }
                    };
                    // `1<>f` / `2<>f` put the command's output on the
                    // O_RDWR description, at offset 0 without O_TRUNC
                    // (make_cmd.c:682 r_input_output; command.h
                    // OUTPUT_REDIRECT lists it).
                    if matches!(fd, 1 | 2) {
                        if let ListBound::Target(target) = &bound {
                            state.fds.insert(fd, target.clone());
                            state.shared_with.remove(&fd);
                            state.saw_output_redirect = true;
                        }
                    }
                    state.list_binds.insert(fd, bound);
                    if fd >= 3 {
                        state.fds.remove(&fd);
                        state.shared_with.remove(&fd);
                    }
                }
                crate::parser::RedirectKind::DuplicateInput => {
                    let target = self.expand_redirect_target(redirect);
                    let fd = redirect_fd_or_default(redirect, 0);
                    if is_closed_redirect_target(&target) {
                        state.list_binds.insert(fd, ListBound::Closed);
                        if fd >= 3 {
                            state.fds.remove(&fd);
                            state.shared_with.remove(&fd);
                        }
                    } else if let Some((source_fd, move_source)) =
                        redirect_target_fd_and_move(&target)
                    {
                        if source_fd != fd {
                            // rubash#2635: the input-side twin of the
                            // DuplicateOutput limit gate — dup2 onto a
                            // redirector at/above the soft limit fails
                            // EBADF naming the source (redir.c:1215).
                            if self.redirect_fd_over_limit(fd) {
                                self.limit_gate_fail(state, source_fd)?;
                                return Ok(true);
                            }
                            let bound = self.list_dup_model(state, source_fd);
                            state.list_binds.insert(fd, bound);
                            if fd >= 3 {
                                state.fds.remove(&fd);
                                state.shared_with.remove(&fd);
                            }
                            if move_source {
                                state.list_binds.insert(source_fd, ListBound::Closed);
                                if source_fd >= 3 {
                                    state.fds.remove(&source_fd);
                                    state.shared_with.remove(&source_fd);
                                }
                            }
                        }
                    }
                }
                crate::parser::RedirectKind::CloseInput => {
                    let fd = redirect_fd_or_default(redirect, 0);
                    state.list_binds.insert(fd, ListBound::Closed);
                    if fd >= 3 {
                        state.fds.remove(&fd);
                        state.shared_with.remove(&fd);
                    }
                }
                _ => {}
            }
            match redirect.kind {
                crate::parser::RedirectKind::Output
                | crate::parser::RedirectKind::Append
                | crate::parser::RedirectKind::ClobberOutput => {
                    // RESTRICTED_SHELL (#804 round 3): this routing walk can
                    // run BEFORE the ordered gate on pipeline stdio-wiring
                    // probes; it must never speak for (or open) an entry the
                    // restricted shell refuses — skip it silently and let
                    // the ordered gate / materialization pre-check refuse
                    // exactly once, with the entry's own ambiguity resolved
                    // first (redir.c:911-919).
                    if crate::builtins::set::shell_option_enabled(
                        &self.shell_state.env_vars,
                        "restricted",
                    ) && is_restricted_write_redirect(&redirect.kind)
                    {
                        continue;
                    }
                    let fd = redirect_fd_or_default(redirect, 1);
                    let target = self.expand_redirect_target(redirect);
                    // redir.c:298-333 redirection_expand: a zero-field
                    // unquoted expansion (unset `>$v`) or a multi-field one
                    // is AMBIGUOUS_REDIRECT reporting the RAW word; an
                    // anchored quoted null (`> ""`) is one empty field and
                    // fails the open itself. This arm owns the check for the
                    // apply-time paths (pipeline stage stream routing runs
                    // the ordered walk after the preflight; issue #514 —
                    // without it the empty target fell through to
                    // open("") ENOENT and the stage failure also unwound
                    // the whole pipeline instead of dying alone).
                    if target.is_empty() && !raw_word_has_quoted_span(&redirect.target_metadata.raw)
                    {
                        self.write_ambiguous_redirect_diagnostic(
                            state,
                            &redirect.target_metadata.raw,
                        )?;
                        self.exit_code = 1;
                        state.redirect_failed = true;
                        return Ok(true);
                    }
                    if self.redirect_operand_ambiguous(
                        redirect,
                        &redirect.target_metadata.raw,
                        &target,
                    ) {
                        self.write_ambiguous_redirect_diagnostic(
                            state,
                            &redirect.target_metadata.raw,
                        )?;
                        self.exit_code = 1;
                        state.redirect_failed = true;
                        return Ok(true);
                    }
                    // subst.c:12663-12668 failglob: the diagnostic already
                    // printed at the expansion; this routing pass must not
                    // open the failed target either — follow the established
                    // redirect_failed protocol (no write, status 1).
                    if self.redirect_failglob_aborted() {
                        self.exit_code = 1;
                        state.redirect_failed = true;
                        return Ok(true);
                    }
                    // See injected_redirect_fd_is_bound: an injected group
                    // redirect is already realized by the enclosing compound's
                    // fd-table entry (or superseded by a body `exec` close /
                    // rebinding such as `exec 1>&-`), and pipeline routing
                    // walks re-seed fd 1 as OutputTarget::Stdout with
                    // defer_stdout_writes. In all cases, skip re-opening the
                    // outer target so the live fd-table binding (or stage
                    // pipe) stays authoritative (niubash#532, rubash#4307).
                    if self.injected_redirect_fd_is_bound(redirect, fd) {
                        state.saw_output_redirect = true;
                        continue;
                    }
                    // The dup shortcut below is for the `>&N` SPELLING
                    // and for virtual source bindings (pipes, captures,
                    // pipeline staging). A /dev/fd/N (or /dev/std*,
                    // /proc/self/fd/N) target naming a DISK FILE source
                    // is a FILENAME open in GNU (r_output_direction),
                    // never a dup — it must reach
                    // open_command_output_target, which owns the reopen
                    // semantics (rubash#1373).
                    // rubash#1871: a path-spelled target whose fd has
                    // NO binding at all (the walk state is seeded from
                    // the whole fd table, so absence means the fd is
                    // dead — e.g. a procsub fd closed with its owning
                    // command) is likewise a filename open: GNU fails
                    // it ENOENT at open(). The dup shortcut would
                    // report it with the raw word and the dup2 EBADF
                    // reason instead.
                    let dead_path_spelled_fd =
                        crate::executor::execution_misc::dev_stdio_redirect_fd(&target).is_some()
                            && redirect_target_fd(&target)
                                .is_some_and(|source_fd| state.fd_target(source_fd).is_none());
                    // rubash#2385: a path-spelled target naming a pipe
                    // READ end is likewise an open, never a dup — the
                    // seeded state maps the read-only source to
                    // OutputTarget::Closed (it has no write endpoint),
                    // so the dup shortcut would clone Closed and the
                    // flush would fail EBADF where GNU's open attaches
                    // to the pipe's other end. Decline the shortcut
                    // when the complementary resolver can mint the
                    // write end; open_command_output_target owns the
                    // shape from there.
                    let complementary_path_spelled_fd =
                        crate::executor::execution_misc::dev_stdio_redirect_fd(&target).is_some()
                            && redirect_target_fd(&target).is_some_and(|source_fd| {
                                self.fd_table.output_endpoint(source_fd).is_none()
                                    && self.fd_alias_complementary_write_available(source_fd)
                            });
                    if let Some(source_fd) = redirect_target_fd(&target).filter(|_| {
                        !self.dev_stdio_target_reopens_disk(cmd, index, &target, state)
                            && !dead_path_spelled_fd
                            && !complementary_path_spelled_fd
                    }) {
                        // rubash#2562: resolve the source AT THIS
                        // POSITION — this list's own bindings count,
                        // not just the ambient-seeded output graph.
                        let Some(source_target) = self.walk_dup_source_target(state, source_fd)
                        else {
                            self.write_bad_fd_redirect_diagnostic(
                                state,
                                &redirect.target_metadata.raw,
                            )?;
                            self.exit_code = 1;
                            state.redirect_failed = true;
                            return Ok(true);
                        };
                        // A dup of the LIVE stderr alias must freeze the
                        // original stderr object (rubash#279): `3>&2
                        // 2>/dev/null` keeps fd 3 on the original stderr.
                        // fd 2 itself keeps the live marker so a plain
                        // `2>&2` stays a no-op alias.
                        let source_target = if fd != 2 && source_target == OutputTarget::Stderr {
                            OutputTarget::ProcessStderr
                        } else {
                            source_target
                        };
                        // rubash#2562: same chain rule as the
                        // DuplicateOutput arm — a Closed model from
                        // an open read description records ReadOnly
                        // for the target; any other model leaves
                        // the fd to the output graph.
                        let source_is_read_description = source_target == OutputTarget::Closed;
                        // rubash#4000: on a persist_move_closes walk a
                        // later move's source close retires the fd
                        // table's FileFd — the dup must bind an
                        // independent duplicate, not an Rc alias of
                        // it (dup_walk_bound_target). Other walks keep
                        // the shared clone: no in-walk close can
                        // retire the source there, and SharedFile
                        // Rc::ptr_eq identity feeds the pipeline
                        // stage merge (pipeline_stages.rs).
                        let bound = if state.persist_move_closes {
                            dup_walk_bound_target(source_target)
                        } else {
                            source_target
                        };
                        state.fds.insert(fd, bound);
                        if source_is_read_description {
                            state.list_binds.insert(fd, ListBound::ReadOnly);
                        } else {
                            state.list_binds.remove(&fd);
                        }
                        // rubash#2121: record the clone so the flush
                        // shares one open across the alias pair.
                        state.shared_with.insert(fd, source_fd);
                        state.saw_output_redirect = true;
                        continue;
                    }
                    self.open_command_output_target(cmd, index, state, fd, &target, redirect)?;
                    // GNU do_redirections stops at the first failing
                    // redirect (redir.c:246): later targets must not
                    // open once one failed (rubash#1844).
                    if state.redirect_failed {
                        return Ok(true);
                    }
                    // rubash#2635: the open above is GNU's redir_open
                    // (the target file now exists); the step that
                    // fails for a redirector at/above the RLIMIT_NOFILE
                    // soft limit is the dup2 onto it (redir.c
                    // r_output_direction: "dup2 failed? must be fd
                    // limit issue"), and redirection_error
                    // (redir.c:149-176) renders the redirector with
                    // that EBADF through the fd-2 binding established
                    // so far.
                    if self.redirect_fd_over_limit(fd) {
                        self.limit_gate_fail(state, fd)?;
                        return Ok(true);
                    }
                }
                crate::parser::RedirectKind::CombinedOutput
                | crate::parser::RedirectKind::CombinedAppend => {
                    let target = self.expand_redirect_target(redirect);
                    // subst.c:12663-12668 failglob — see the file arm above.
                    if self.redirect_failglob_aborted() {
                        self.exit_code = 1;
                        state.redirect_failed = true;
                        return Ok(true);
                    }
                    self.open_command_output_target(cmd, index, state, 1, &target, redirect)?;
                    if state.redirect_failed {
                        return Ok(true);
                    }
                    let stdout_target = state.fd_target(1).cloned().unwrap_or(OutputTarget::Stdout);
                    state.fds.insert(2, stdout_target);
                    state.list_binds.remove(&2);
                    // rubash#2121: fd 2 clones fd 1's binding (&> / &>>
                    // is ONE open file description in GNU).
                    state.shared_with.insert(2, 1);
                }
                crate::parser::RedirectKind::DuplicateOutput => {
                    let target_fd = redirect_fd_or_default(redirect, 1);
                    let target = self.expand_redirect_target(redirect);
                    if is_closed_redirect_target(&target) {
                        state.fds.insert(target_fd, OutputTarget::Closed);
                        state.list_binds.insert(target_fd, ListBound::Closed);
                        state.shared_with.remove(&target_fd);
                        state.saw_output_redirect = true;
                        continue;
                    }
                    // `>&N` and the move form `>&N-` (make_cmd.c:704-718 →
                    // redir.c r_move_output) both resolve fd N's write
                    // target into the redirector.
                    if let Some((source_fd, move_source)) = redirect_target_fd_and_move(&target) {
                        // GNU redir.c do_redirection_internal: the whole
                        // r_duplicating/r_move apply is guarded by
                        // `redir_fd != redirector`, so a self-dup or
                        // self-move is a total no-op — it succeeds even
                        // when the fd is closed (`echo hi 99>&99`), and a
                        // self-move leaves the fd open (rubash#1236).
                        if source_fd == target_fd {
                            state.saw_output_redirect = true;
                            continue;
                        }
                        // rubash#2635: dup2 (redir_fd, redirector)
                        // (redir.c:1215) fails EBADF when the
                        // redirector is at/above the RLIMIT_NOFILE soft
                        // limit; the diagnostic names the SOURCE word
                        // either way (the same text a closed source
                        // produces), so the limit verdict is
                        // indistinguishable from — and replaces — the
                        // source resolution below.
                        if self.redirect_fd_over_limit(target_fd) {
                            self.limit_gate_fail(state, source_fd)?;
                            return Ok(true);
                        }
                        // rubash#2562: resolve the source AT THIS
                        // POSITION — this list's own bindings count,
                        // not just the ambient-seeded output graph.
                        let Some(source_target) = self.walk_dup_source_target(state, source_fd)
                        else {
                            self.write_bad_fd_redirect_diagnostic(
                                state,
                                &redirect.target_metadata.raw,
                            )?;
                            self.exit_code = 1;
                            state.redirect_failed = true;
                            return Ok(true);
                        };
                        // Same live-alias freeze as the file arm above
                        // (rubash#279): `>&2 2>/dev/null` in one command
                        // list keeps the first dup on the original stderr.
                        let source_target =
                            if target_fd != 2 && source_target == OutputTarget::Stderr {
                                OutputTarget::ProcessStderr
                            } else {
                                source_target
                            };
                        // GNU add_undo_redirect (redir.c) for r_move: the
                        // source fd is saved for undo ONLY when the target
                        // was open at apply time (fcntl(redirector) != -1);
                        // a closed target means the move's close survives
                        // the command. Judge openness from the state as it
                        // stands BEFORE this redirect binds the target.
                        let target_was_open = state
                            .fd_target(target_fd)
                            .is_some_and(|target| *target != OutputTarget::Closed);
                        // rubash#2562: a dup whose source is an open
                        // READ description resolves to the write-less
                        // Closed model — the target fd now holds that
                        // same read description, so record it as
                        // ReadOnly: a further dup in the chain
                        // (`11>&10` after `10>&9` on a `<` binding)
                        // must not read the Closed model in `fds` as
                        // a closed descriptor. Any other model means
                        // the output graph owns the fd outright.
                        let source_is_read_description = source_target == OutputTarget::Closed;
                        // rubash#4000: same independent-endpoint rule
                        // as the file arm above — a later move's
                        // persist close of the source must not retire
                        // this dup's handle.
                        let bound = if state.persist_move_closes {
                            dup_walk_bound_target(source_target)
                        } else {
                            source_target
                        };
                        state.fds.insert(target_fd, bound);
                        if source_is_read_description {
                            state.list_binds.insert(target_fd, ListBound::ReadOnly);
                        } else {
                            state.list_binds.remove(&target_fd);
                        }
                        // rubash#2121: record the clone (see the file
                        // arm above).
                        state.shared_with.insert(target_fd, source_fd);
                        state.saw_output_redirect = true;
                        if move_source {
                            state.fds.insert(source_fd, OutputTarget::Closed);
                            state.list_binds.insert(source_fd, ListBound::Closed);
                            state.shared_with.remove(&source_fd);
                            // rubash#4027: the rubash#1235 persist
                            // close applies only when NO undo record
                            // will restore the source — i.e. the
                            // target was closed at apply time (so the
                            // move itself registers no save,
                            // redir.c:1169-1177) AND no earlier entry
                            // of this list saved the source
                            // (add_undo_redirect, redir.c:1296; e.g.
                            // `9>other.txt` before `8>&9-`). With a
                            // save pending, GNU's undo replay puts
                            // the pre-list binding back; persisting
                            // the close here left later `>&N` writes
                            // failing EBADF.
                            if state.persist_move_closes
                                && !target_was_open
                                && !walk_restored_fds.contains(&source_fd)
                            {
                                self.close_persistent_output_fd(source_fd)?;
                                self.shell_state
                                    .env_vars
                                    .insert(fd_closed_key(source_fd), "1".to_string());
                            }
                        }
                        continue;
                    }

                    if target_fd == 1 {
                        let path = target.strip_prefix('&').unwrap_or(&target);
                        // Empty `>&word`/`1>&word` expansion is an ambiguous
                        // redirect (redirection_expand returned NULL); the
                        // precheck normally catches it, keep the invariant
                        // here for paths that bypass it.
                        if path.is_empty() {
                            self.write_ambiguous_redirect_diagnostic(
                                state,
                                &redirect.target_metadata.raw,
                            )?;
                            self.exit_code = 1;
                            state.redirect_failed = true;
                            return Ok(true);
                        }
                        self.open_command_output_target(
                            cmd, index, state, target_fd, path, redirect,
                        )?;
                        if state.redirect_failed {
                            return Ok(true);
                        }
                        // GNU redir.c:832-838: `>&word` and `1>&word` alike
                        // (redirector == 1, no varassign) become
                        // r_err_and_out — stderr follows stdout to word.
                        if redirect.fd_var.is_none() {
                            let stdout_target =
                                state.fd_target(1).cloned().unwrap_or(OutputTarget::Stdout);
                            state.fds.insert(2, stdout_target);
                            state.list_binds.remove(&2);
                            // rubash#2121: r_err_and_out — fd 2 clones
                            // fd 1's binding (redir.c:832-838).
                            state.shared_with.insert(2, 1);
                        }
                    } else {
                        // report_ambiguous_redirect (redir.c:846-870): dup
                        // redirections report the expanded fd word when
                        // non-empty and the raw word when expansion is
                        // empty (see the precheck note above).
                        if target.strip_prefix('&').unwrap_or(&target).is_empty() {
                            self.write_ambiguous_redirect_diagnostic(
                                state,
                                &redirect.target_metadata.raw,
                            )?;
                        } else {
                            self.write_ambiguous_redirect_diagnostic(state, &target)?;
                        }
                        self.exit_code = 1;
                        state.redirect_failed = true;
                        return Ok(true);
                    }
                }
                crate::parser::RedirectKind::CloseOutput => {
                    let closed_fd = redirect_fd_or_default(redirect, 1);
                    state.fds.insert(closed_fd, OutputTarget::Closed);
                    state.list_binds.insert(closed_fd, ListBound::Closed);
                    state.shared_with.remove(&closed_fd);
                    state.saw_output_redirect = true;
                }
                _ => {}
            }
        }

        Ok(state.saw_output_redirect)
    }
}
