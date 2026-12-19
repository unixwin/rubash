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
                    let bound = self.readwrite_list_bound(redirect);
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
                    if (redirect_target_is_ambiguous(
                        &redirect.target_metadata.raw,
                        &target,
                        crate::builtins::shopt::option_enabled(
                            &self.shell_state.env_vars,
                            "extglob",
                        ),
                    ) || self.redirect_target_resolved_multi_field(redirect))
                        && !self.redirect_target_resolved_single_glob_match(redirect)
                        && !self.redirect_target_resolved_single_field(redirect)
                    {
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

    /// rubash#1373 gate for the ordered output walk: a dev-stdio target
    /// (`/dev/fd/N`, `/dev/stdout`, `/proc/self/fd/N`) reopens only when
    /// its source fd is bound to a regular disk file in the fd table.
    /// Pipeline staging (deferred writes) and virtual bindings (pipes,
    /// captures) keep the dup semantics GNU gets from opening a pipe's
    /// /proc/self/fd entry.
    pub(super) fn dev_stdio_target_reopens_disk(
        &self,
        cmd: &CommandNode,
        index: usize,
        target: &str,
        state: &OutputFdState,
    ) -> bool {
        let Some(source_fd) = crate::executor::execution_misc::dev_stdio_redirect_fd(target) else {
            return false;
        };
        // rubash#2359: a pipeline-stage preflight judges a stdio
        // spelling (source fd 0/1/2) against the stage's bindings —
        // the element's fd 1 is its pipe — never against the ambient
        // process stdio the fd table describes; the dup shortcut
        // below is the stage's service for those spellings. A
        // NUMBERED source fd names an ambient binding the stage
        // inherits unchanged, so the preflight judges it by the
        // same ambient rule as every other face (the resolver).
        // The defer_stdout_writes blanket below exists to keep the
        // ROUTING walks off the reopen judgment; it must not reach
        // the preflight's numbered-fd judgment — with it in front,
        // `echo x > /dev/fd/3 | cat` (fd 3 a regular file, set -C)
        // wrote through the shared handle where GNU's stage child
        // refuses the fresh open (redir.c:676 noclobber_open over
        // redir_open's plain open, redir.c:725).
        if state.preflight_stage_stdio {
            if source_fd <= 2 {
                return false;
            }
            return self.fd_alias_reopen_path(source_fd).is_some();
        }
        if state.defer_stdout_writes {
            return false;
        }
        // rubash#2329: an in-list binding of the source fd at this
        // position decides before the ambient table (redir.c:237
        // do_redirections): a plain file bound earlier in THIS list
        // reopens fresh; a materialized or closed in-list binding
        // keeps the dup/failure faces below from speaking for the
        // ambient binding instead.
        use crate::executor::external_setup::InListBinding;
        match self.in_list_binding(cmd, index, source_fd) {
            InListBinding::File(_) => return true,
            InListBinding::AmbientOf(ambient_fd) => {
                return self.fd_alias_reopen_path(ambient_fd).is_some();
            }
            InListBinding::Other | InListBinding::Closed => return false,
            InListBinding::NotBound => {}
        }
        // rubash#2256 (wave 2): the alias-layer resolver is the
        // authority — it also sees a source bound READ-ONLY to a
        // regular file, which has no write endpoint at all: the
        // write-endpoint-only test this replaces declined the reopen
        // for exactly that binding, the walk fell into its dup
        // shortcut, and the builtin's flush wrote through the read
        // handle (EBADF) where GNU's open() truncates the file fresh.
        if self.fd_alias_reopen_path(source_fd).is_some() {
            return true;
        }
        match self.fd_table.output_endpoint(source_fd) {
            Some(FdWriteEndpoint::Stdout) => {
                crate::fd::disk_file_path(crate::fd::process_std_handle(1)).is_some()
            }
            Some(FdWriteEndpoint::Stderr) => {
                crate::fd::disk_file_path(crate::fd::process_std_handle(2)).is_some()
            }
            _ => false,
        }
    }

    pub(super) fn open_command_output_target(
        &mut self,
        cmd: &CommandNode,
        index: usize,
        state: &mut OutputFdState,
        fd: u32,
        target: &str,
        redirect: &Redirect,
    ) -> Result<(), ExecuteError> {
        // rubash#2121: a fresh open supersedes any clone aliasing this
        // fd held — the fd is no longer a dup of its former source.
        state.shared_with.remove(&fd);
        // rubash#2562: the output graph now owns this fd's newest
        // model — drop any positional input-side record for it.
        state.list_binds.remove(&fd);
        if is_closed_redirect_target(target) {
            state.fds.insert(fd, OutputTarget::Closed);
        } else if is_null_device(target) {
            // rubash#3232: the setup walk already opened (and
            // validated) this null-device entry once and recorded a
            // ProbedInert verdict; the open here would be a discarded
            // stand-in, so GNU's one open per entry stands.
            let probed_inert = self
                .redirect_probe_verdict(self.redirect_list_position(cmd, redirect), target)
                == Some(RedirectProbeVerdict::ProbedInert);
            let open_result = if probed_inert {
                Ok(())
            } else if redirect.append {
                self.open_append_target_for(Some(redirect), target)
                    .map(drop)
                    .map_err(|e| crate::posix_errors::path_error(target, e))
            } else {
                self.create_redirect_output_for(Some(redirect), target, redirect.clobber)
                    .map(drop)
            };
            if let Err(error) = open_result {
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
                return Ok(());
            }
            state.fds.insert(fd, OutputTarget::Null);
        } else if crate::special_paths::is_full_device(target) {
            // rubash#1898: /dev/full accepts the open (no validation
            // open to perform — the mapped name is a capability
            // sentinel on Windows); every write fails ENOSPC through
            // OutputTarget::FullDevice.
            state.fds.insert(fd, OutputTarget::FullDevice);
        } else if crate::special_paths::is_zero_device(target)
            || crate::special_paths::is_random_device(target)
        {
            // rubash#1898: /dev/zero discards writes exactly like the
            // null device. The entropy devices discard writes the
            // same way (niubash#758).
            state.fds.insert(fd, OutputTarget::Null);
        } else if let Some(source_fd) =
            crate::executor::execution_misc::dev_stdio_redirect_fd(target)
        {
            // rubash#355: a `/dev/fd/N` (or /dev/std*) output target is the
            // OS fd-alias device in GNU — open() dups fd N's open file
            // description. Windows has no /dev/fd filesystem; resolve
            // through the virtual fd table exactly like the input side
            // (execution_misc::dev_stdio_redirect_fd ->
            // open_fd_read_endpoint). A ProcessSubstitution write endpoint
            // names its temp carrier (writes land there for the
            // substitution's finish path); a File endpoint shares the real
            // handle. An fd with no write side is GNU's ENOENT
            // ("No such file or directory", see
            // write_bad_fd_redirect_diagnostic).
            // rubash#1373: when the source fd's write endpoint is a regular
            // disk file, GNU's open("/dev/fd/N") is a FRESH open of the
            // underlying file — a new open-file description with its own
            // offset (truncated at open unless the redirect appends) —
            // not a dup of the source descriptor. Model it as a newly
            // opened FileFd, whose writes go through its own OS handle,
            // instead of the source's shared handle. Pipe/capture/procsub
            // endpoints keep the shared-description match below (the
            // cases that already agreed with GNU).
            // rubash#2256 (wave 2): the fresh-open path comes from the
            // alias-layer resolver, which also sees a source bound
            // READ-ONLY (or read-write) to the file — the write-endpoint
            // match this replaces had no File arm for a read-bound
            // source, so `> /dev/fd/6` with `6<file` fell into the
            // shared clone / ENOENT arms below instead of opening the
            // file fresh. The noclobber refusal rides the same resolved
            // path (GNU's open carries O_EXCL under `set -C`), reported
            // through this walk's open-failure protocol like the plain
            // arm's create_redirect_output refusal.
            // rubash#2276: a socket endpoint's spelling-open fails
            // ENXIO before any of the serves below (the shared clone
            // is the pipe rule, not the socket rule), reported
            // through the same open-failure protocol.
            // rubash#2329: the binding the spelling opens is the
            // one installed AT THIS LIST POSITION (redir.c:237) —
            // an in-list file binding supplies the path and skips
            // the ambient ENXIO judgment (which judges a different
            // binding); the ambient arms serve only unbound or
            // ambient-chained sources.
            use crate::executor::external_setup::InListBinding;
            let in_list_verdict = self.in_list_binding(cmd, index, source_fd);
            let spelling_open_error = match &in_list_verdict {
                InListBinding::File(_) | InListBinding::Other | InListBinding::Closed => None,
                InListBinding::AmbientOf(ambient_fd) => {
                    self.fd_alias_spelling_open_error(*ambient_fd)
                }
                InListBinding::NotBound => self.fd_alias_spelling_open_error(source_fd),
            };
            if let Some(error) = spelling_open_error {
                let error = crate::posix_errors::path_error(target, error);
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
                return Ok(());
            }
            let in_list_path = match in_list_verdict {
                InListBinding::File(path) => Some(path),
                InListBinding::AmbientOf(ambient_fd) => self.fd_alias_reopen_path(ambient_fd),
                InListBinding::NotBound => self.fd_alias_reopen_path(source_fd),
                InListBinding::Other | InListBinding::Closed => None,
            };
            if let Some(path) = in_list_path {
                // Routing resolution (OutputFdState::resolve_only_
                // numbered): the element's setup already performed
                // this fresh open for its descriptor; a second one
                // here would truncate the file the element wrote.
                // Record the path target so a later dup of this fd
                // in the same list resolves onto it and its captured
                // stream flushes by append, like a plain Path.
                if state.resolve_only_numbered && fd > 2 {
                    state.fds.insert(
                        fd,
                        OutputTarget::Path(shell_display_path(&path.to_string_lossy())),
                    );
                    state.saw_output_redirect = true;
                    return Ok(());
                }
                if !redirect.append
                    && !redirect.clobber
                    && crate::builtins::set::shell_option_enabled(
                        &self.shell_state.env_vars,
                        "noclobber",
                    )
                    && !Self::noclobber_target_is_device_like(&path)
                {
                    let error = std::io::Error::new(
                        std::io::ErrorKind::AlreadyExists,
                        format!("{target}: cannot overwrite existing file"),
                    );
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
                    return Ok(());
                }
                if let Ok(file_fd) =
                    crate::executor::fd_table::FileFd::open_write(path, redirect.append, false)
                {
                    state.fds.insert(fd, OutputTarget::SharedFile(file_fd));
                    state.saw_output_redirect = true;
                    return Ok(());
                }
            }
            let reopened = match self.fd_table.output_endpoint(source_fd) {
                Some(FdWriteEndpoint::Stdout) => {
                    crate::fd::disk_file_path(crate::fd::process_std_handle(1))
                }
                Some(FdWriteEndpoint::Stderr) => {
                    crate::fd::disk_file_path(crate::fd::process_std_handle(2))
                }
                _ => None,
            }
            .and_then(|path| {
                crate::executor::fd_table::FileFd::open_write(path, redirect.append, false).ok()
            });
            if let Some(file_fd) = reopened {
                state.fds.insert(fd, OutputTarget::SharedFile(file_fd));
                state.saw_output_redirect = true;
                return Ok(());
            }
            // rubash#2385: the source has no write endpoint of its
            // own — if its stream is a pipe, GNU's spelling open
            // attaches to the pipe's other end (the complementary
            // resolver). No noclobber gate rides this arm: the
            // refusal gates regular files only, and a pipe link
            // under `set -C` opens fine (probe y01). The append and
            // truncate forms are the same write — a pipe has no
            // offset for either to act on (probe x02).
            if let Some(endpoint) = self.fd_alias_complementary_write_endpoint(source_fd) {
                match endpoint {
                    FdWriteEndpoint::File(file_fd) => {
                        state.fds.insert(fd, OutputTarget::SharedFile(file_fd));
                    }
                    FdWriteEndpoint::PipeChannel(input) => {
                        state.fds.insert(fd, OutputTarget::PipeChannel(input));
                    }
                    _ => {}
                }
                state.saw_output_redirect = true;
                return Ok(());
            }
            match self.fd_table.output_endpoint(source_fd) {
                Some(FdWriteEndpoint::ProcessSubstitution { path, .. }) => {
                    state.fds.insert(
                        fd,
                        OutputTarget::Path(shell_display_path(&path.to_string_lossy())),
                    );
                }
                Some(FdWriteEndpoint::File(file_fd)) => {
                    // rubash#4000: the spelling open's shared serve
                    // gets the same independent-endpoint rule as the
                    // dup arms on persist_move_closes walks — a later
                    // move's source close must not retire it.
                    let endpoint = if state.persist_move_closes {
                        dup_walk_file_endpoint(&file_fd)
                    } else {
                        file_fd.clone()
                    };
                    state.fds.insert(fd, OutputTarget::SharedFile(endpoint));
                }
                // rubash#2691: the source descriptor HAS a write
                // endpoint, just not one the arms above re-open — a
                // pipe, the process stdio channels, a coproc feed, the
                // symbolic devices. GNU's spelling open is the plain
                // open() of the magic link (redir.c:725 redir_open);
                // for a non-regular-file description the fresh open
                // lands on the same endpoint a dup would share (a
                // pipe's write end, the terminal, the capture), so
                // the open SUCCEEDS and binds the endpoint's walk-level
                // twin — the same mapping command_output_fd_state
                // seeds for dup sources. Only a descriptor with NO
                // write side at all reaches the ENOENT arm below
                // (`>&/dev/fd/1` with fd 1 a capture pipe failed
                // ENOENT here while GNU wrote through the pipe).
                Some(FdWriteEndpoint::Stdout) => {
                    let bound = if fd == 1 {
                        OutputTarget::Stdout
                    } else if let Some(record) =
                        self.fd_table.stdout_alias_generation.get(&source_fd)
                    {
                        OutputTarget::ProcessStdoutAt(*record)
                    } else {
                        OutputTarget::ProcessStdout
                    };
                    state.fds.insert(fd, bound);
                }
                Some(FdWriteEndpoint::Stderr) => {
                    let bound = if fd == 2 {
                        OutputTarget::Stderr
                    } else {
                        OutputTarget::ProcessStderr
                    };
                    state.fds.insert(fd, bound);
                }
                Some(FdWriteEndpoint::CoprocStdin { pid, .. }) => {
                    state.fds.insert(fd, OutputTarget::CoprocStdin(pid));
                }
                Some(FdWriteEndpoint::FullDevice) => {
                    state.fds.insert(fd, OutputTarget::FullDevice);
                }
                Some(FdWriteEndpoint::ProcContentWrite) => {
                    state.fds.insert(fd, OutputTarget::ProcContentWrite);
                }
                Some(FdWriteEndpoint::PipeChannel(input)) => {
                    state.fds.insert(fd, OutputTarget::PipeChannel(input));
                }
                _ => {
                    // rubash#1871: the diagnostic names the EXPANDED
                    // target — this arm is an open() failure on the
                    // /dev/fd/N filename (GNU redirection_error prints
                    // the expanded word with the open errno, ENOENT;
                    // niubash#118), not a dup2 failure on the raw
                    // spelling. Passing target_metadata.raw printed
                    // the unexpanded `"$p"` and picked the EBADF
                    // reason for a /dev/fd target.
                    self.write_bad_fd_redirect_diagnostic(state, target)?;
                    self.exit_code = 1;
                    state.redirect_failed = true;
                    return Ok(());
                }
            }
        } else {
            // rubash#3828: an earlier walk of this command (the
            // external setup side-effects probe, a compound's
            // prepare phase) may already own this entry's ONE open —
            // GNU do_redirections opens each redirect entry exactly
            // once (redir.c do_redirection_internal / redir_open).
            // Adopt its FileFd as both the walk state and the
            // spawn-delivery record instead of opening the path a
            // second time: a target created without owner-write
            // (umask masking 0200) fails that second open EACCES
            // although the single open succeeds. Pending entries are
            // recorded only for plain filesystem targets, so the
            // FIFO / net / special carve-outs below are unaffected.
            if let Some(pending_fd) = self.take_pending_preopened(index, target) {
                state
                    .preopened
                    .insert(index, std::rc::Rc::clone(&pending_fd));
                state.fds.insert(fd, OutputTarget::SharedFile(pending_fd));
                state.saw_output_redirect = true;
                return Ok(());
            }
            let target = self.redirect_output_path_target(target);
            // rubash#1868: this walk's open is a create/truncate
            // VALIDATION whose File is dropped on the floor — buffered
            // builtin output lands later through a SECOND open (the
            // open_redirect_append flush in write_stage_stream_to_target
            // / route_builtin_buffered_output). On a FIFO the dropped
            // validation open consumes the rendezvous pairing and
            // closes without writing: a reader whose first read starts
            // in the zero-writer gap before the flush open takes a
            // spurious EOF (its shell exits 0 with an empty line), and
            // the flush open then blocks forever with no reader left —
            // the intermittent #1820-pin hang under load. GNU redir.c
            // do_redirections performs ONE open per redirection.
            // Mirror the #1820 probe carve-out (probe_output_redirect):
            // a FIFO target is validated by access only, so the flush
            // open is the single pairing open. rubash#1903: the same
            // carve-out covers WinuxCmd markers on Windows, with the
            // marker probe standing in for access(2).
            #[cfg(any(unix, windows))]
            let fifo_validation: Option<Result<(), std::io::Error>> = {
                let path =
                    self.session_path(self.redirect_target_filesystem_path_for(redirect, &target));
                if crate::executor::shell_options::redirect_path_is_fifo(&path) {
                    Some(
                        match crate::executor::shell_options::redirect_fifo_access_error(
                            &path, true,
                        ) {
                            Some(error) => Err(crate::posix_errors::path_error(&target, error)),
                            None => Ok(()),
                        },
                    )
                } else {
                    // rubash#3286: the joined-path check above misses
                    // from a deleted cwd — the anchor faccessat is the
                    // same access-only validation there (a validation
                    // open would consume the flush open's rendezvous
                    // pairing, rubash#1820).
                    crate::executor::shell_options::output_fifo_validation_via_anchor(
                        self,
                        Some(redirect),
                        &target,
                    )
                }
            };
            #[cfg(not(any(unix, windows)))]
            let fifo_validation: Option<Result<(), std::io::Error>> = None;
            // rubash#3828: GNU opens each output redirect target
            // exactly once per redirect entry (redir.c
            // do_redirections / do_redirection_internal /
            // redir_open). This walk's create/append open IS the
            // entry's open — keep the File as a SharedFile instead
            // of dropping it and re-opening by path at flush time:
            // a target created with a mode lacking owner-write
            // (umask masking 0200) fails the second open with
            // EACCES although the kernel-level single open
            // succeeds. FIFO / net / resolve-only entries keep no
            // File here (access-only / resolution-only validation
            // as before); their single open still happens at the
            // flush pairing site.
            let open_result: Result<Option<crate::fd::RedirectFile>, std::io::Error> =
                match fifo_validation {
                    Some(result) => result.map(|_| None),
                    // Routing resolution (OutputFdState::resolve_only_
                    // numbered): the element's setup already opened this
                    // target for its descriptor — a validation re-open
                    // here (truncate / append / net-connect alike) can
                    // only destroy what the element wrote through it.
                    // Fall through to the target record below, unchanged.
                    None if state.resolve_only_numbered && fd > 2 => Ok(None),
                    None if crate::special_paths::is_net_redirect_target(&target) => {
                        // rubash#1967: net twin of the #1868 FIFO
                        // validation above — this walk's create would
                        // CONNECT and drop the File (only the Path is
                        // kept in the state), and the flush's open
                        // connects again: two connections where GNU's
                        // do_redirections opens once. Validate by
                        // resolution; the flush open is the single
                        // connect, and a refusal surfaces there with
                        // the same diagnostic.
                        self.validate_net_redirect_target(&target)
                            .map(|_| None)
                            .map_err(|e| crate::posix_errors::path_error(&target, e))
                    }
                    None if redirect.append => {
                        // GNU redir.c redirection_error (redir.c:149-176) carries the
                        // failed open's target word (`$FIX/b: No such file or
                        // directory`, issue #518); a bare OS error renders
                        // message-only and drops the word. The open itself
                        // classifies through the registry (rubash#1964):
                        // this validation is an append open, so it must
                        // succeed and fail for exactly the shapes the
                        // real append does.
                        self.open_append_target_for(Some(redirect), &target)
                            .map(Some)
                            .map_err(|e| crate::posix_errors::path_error(&target, e))
                    }
                    None => self
                        .create_redirect_output_for(Some(redirect), &target, redirect.clobber)
                        .map(Some),
                };
            let open_file = match open_result {
                Ok(file) => file,
                Err(error) => {
                    // GNU redir.c:149-176 redirection_error, reached from
                    // do_redirections (redir.c:246): a failed open reports
                    // through the fd 2 binding in force and fails only THIS
                    // command — the walk's redirect_failed protocol the
                    // sibling arms (ambiguous, failglob, bad-fd) already
                    // follow. Propagating the io error as an executor error
                    // instead unwound the WHOLE pipeline around the element:
                    // later stages never ran, earlier stages' captured
                    // output was dropped, the pipeline status collapsed to
                    // the error's 1 and PIPESTATUS was never written
                    // (rubash#1844). The io error's Display already carries
                    // `{target}: {reason}` (path_error / the noclobber
                    // wording inside create_redirect_output).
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
                    return Ok(());
                }
            };
            if crate::special_paths::synthetic_proc_write_allowed(&target) == Some(true) {
                // rubash#2042: a 0644-class synthetic /proc content
                // target's writes fail EINVAL through the symbolic
                // target (GNU procfs: the 0644 open succeeds, the
                // write fails) — never a Path flush open into the
                // absorbed sink, which would silently succeed.
                state.fds.insert(fd, OutputTarget::ProcContentWrite);
            } else if let Some(file) = open_file {
                // rubash#3828: the flush writes through the walk's
                // own open — never re-opens by path (see the
                // open_result match above). A plain filesystem
                // target's description is also recorded by list
                // position for a consumer that must bind it again
                // (the external spawn, whose preflight IS this walk);
                // every other class keeps its own open (the spawn
                // re-opens it as today).
                let file_fd = crate::executor::fd_table::FileFd::from_redirect_file(
                    file,
                    target.clone().into(),
                );
                if matches!(
                    crate::special_paths::classify_special_path(&target),
                    crate::special_paths::SpecialPathClass::Filesystem
                ) {
                    state.preopened.insert(index, std::rc::Rc::clone(&file_fd));
                    // rubash#3875: park the open in the pending
                    // channel too — this walk is not always the last
                    // one to visit the entry (setup probes and
                    // materialization walks run it before the spawn
                    // gate, discarding their state), and a later
                    // walk must adopt this ONE open instead of
                    // opening the path again (probe-then-bind,
                    // rubash#3828). Adoption is target-verified and
                    // the reject gate drops entries that do not
                    // match the incoming command's list, so a parked
                    // handle can never bind a later command's
                    // different target.
                    self.store_pending_preopened(index, &target, std::rc::Rc::clone(&file_fd));
                }
                state.fds.insert(fd, OutputTarget::SharedFile(file_fd));
            } else {
                state.fds.insert(fd, OutputTarget::Path(target));
            }
        }
        state.saw_output_redirect = true;
        Ok(())
    }

    /// rubash#2635: record a redirector-limit failure (an explicit
    /// redirector at/above the RLIMIT_NOFILE soft limit — GNU's dup2
    /// onto it fails EBADF after redir_open created the target,
    /// redir.c r_output_direction / redir.c:1215) through this walk's
    /// own failure protocol, exactly like a failed open: a via-error
    /// state records first_open_error so the walk exits through the
    /// ExecuteError::IoError channel and the top-level handler
    /// renders the diagnostic ONCE (an eager write here let the
    /// compound bind report the same failure a second time on the
    /// function route, the rubash#1844 shape); a muted speculative
    /// state records silently; any other state writes the diagnostic
    /// through the fd-2 binding established so far. `name_fd` is the
    /// redirector for file arms and the SOURCE fd for dup arms
    /// (redirection_error names the dup's source word either way).
    fn limit_gate_fail(
        &mut self,
        state: &mut OutputFdState,
        name_fd: u32,
    ) -> Result<(), ExecuteError> {
        if state.open_failure_via_error {
            let mut slot = state.first_open_error.borrow_mut();
            if slot.is_none() {
                let error = std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!("{name_fd}: Bad file descriptor"),
                );
                *slot = Some((error.kind(), error.to_string()));
            }
        } else if !state.diagnostics_muted {
            self.write_bad_fd_redirect_diagnostic(state, &name_fd.to_string())?;
        }
        self.exit_code = 1;
        state.redirect_failed = true;
        Ok(())
    }

    fn write_bad_fd_redirect_diagnostic(
        &mut self,
        state: &OutputFdState,
        source_target: &str,
    ) -> Result<(), ExecuteError> {
        let mut stderr = Vec::new();
        let display_target = source_target.strip_prefix('&').unwrap_or(source_target);
        // GNU reports a failed dup2 of `>&N` as EBADF ("Bad file
        // descriptor"), but an unopened `/dev/fd/N` (or /dev/std*) path
        // fails at open() with ENOENT ("No such file or directory") —
        // redir.c redirection_error uses the syscall errno (niubash#118).
        let reason =
            if crate::executor::execution_misc::dev_stdio_redirect_fd(display_target).is_some() {
                "No such file or directory"
            } else {
                "Bad file descriptor"
            };
        writeln!(
            &mut stderr,
            "{}{display_target}: {reason}",
            self.error_prefix()
        )?;
        state.write_to_fd(self, 2, &stderr)
    }

    fn write_ambiguous_redirect_diagnostic(
        &mut self,
        state: &OutputFdState,
        target: &str,
    ) -> Result<(), ExecuteError> {
        let target = target.strip_prefix('&').unwrap_or(target);
        let mut stderr = Vec::new();
        writeln!(
            &mut stderr,
            "{}{target}: ambiguous redirect",
            self.error_prefix()
        )?;
        state.write_to_fd(self, 2, &stderr)
    }
}
