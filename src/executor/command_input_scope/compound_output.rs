use super::*;

impl Executor {
    pub(in crate::executor) fn open_compound_output_redirects(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<Vec<SavedOutputFd>, ExecuteError> {
        // rubash#2615: GNU's do_redirections for this scope's list (a
        // function call's list, execute_cmd.c:5606; a compound's
        // alike) registers an undo save for every fixed entry that
        // rebinds an open descriptor, and the save stays in the
        // descriptor space for the body's whole duration — a `{var}`
        // allocation inside the body counts it, exactly like one in
        // the list itself (see Executor::fd_walk_undo_save_slots).
        // rubash#3991: the saves are also real descriptors FOR THE
        // WALK ITSELF — a later entry of this same list can dup from
        // a save slot — so the binding loop materializes each
        // entry's saves into the table at that entry's position
        // (see compound_list_saves_by_index and the `_in` loop);
        // they then simply stay for the body's duration, and the
        // slots' pre-scope state, captured into `saved` first,
        // returns each slot to exactly what it held. A
        // subshell-headed list earns no saves at all: its walk is
        // the forked child's RX_ACTIVE pass (execute_cmd.c:1761).
        // rubash#3991: the claim is shared with the sibling
        // numbered-input binder through compound_binder_saves_for:
        // only the first binder on this list claims (against the
        // pre-list table), captures the slots' pre-scope state,
        // and materializes; the sibling finds the saves already in
        // the table and claims nothing.
        let saves_by_index = self.compound_binder_saves_for(cmd, false);
        let mut saved: Vec<SavedOutputFd> = Vec::new();
        for (_, slot, _) in &saves_by_index {
            if let Err(error) = self.save_compound_output_fd(&mut saved, *slot) {
                self.restore_compound_output_redirects(saved);
                return Err(error);
            }
        }
        if let Err(error) = self.open_compound_output_redirects_in(
            cmd,
            0,
            cmd.redirects.len(),
            &mut saved,
            MoveSourceSave::GnuUndoable,
            &saves_by_index,
        ) {
            self.restore_compound_output_redirects(saved);
            return Err(error);
        }
        Ok(saved)
    }

    fn save_compound_output_fd(
        &mut self,
        saved: &mut Vec<SavedOutputFd>,
        fd: u32,
    ) -> Result<(), ExecuteError> {
        if saved.iter().any(|entry| entry.fd == fd) {
            return Ok(());
        }
        saved.push(SavedOutputFd {
            fd,
            entry: self.fd_table.saved_entry(fd)?,
            alias_generation: self.fd_table.stdout_alias_generation.get(&fd).cloned(),
            fd_output: self.shell_state.env_vars.get(&fd_output_key(fd)).cloned(),
            fd_procsub: self
                .shell_state
                .env_vars
                .get(&fd_output_process_substitution_key(fd))
                .cloned(),
            fd_closed: self.shell_state.env_vars.get(&fd_closed_key(fd)).cloned(),
        });
        Ok(())
    }

    /// Range-scoped twin of open_compound_output_redirects (the
    /// full-range call above): binds only the numbered output
    /// entries in `cmd.redirects[start..end]`. rubash#2322: the
    /// same-exe script face's segmented walk binds outputs segment
    /// by segment so an output-side `{var}` entry observes the
    /// command's own earlier output binds at its list position.
    pub(in crate::executor) fn open_compound_output_redirects_in(
        &mut self,
        cmd: &CommandNode,
        start: usize,
        end: usize,
        saved: &mut Vec<SavedOutputFd>,
        move_source_save: MoveSourceSave,
        saves_by_index: &[(usize, u32, u32)],
    ) -> Result<(), ExecuteError> {
        for (offset, redirect) in cmd.redirects[start..end].iter().enumerate() {
            // rubash#3991: materialize this entry's undo saves
            // before the entry itself binds (see
            // open_compound_output_redirects): a later entry of
            // this list can then dup from a save slot, exactly
            // GNU's walk. Segmented callers pass no saves — their
            // face is an RX_ACTIVE child walk, which earns none.
            for (index, slot, source) in saves_by_index {
                if *index == start + offset {
                    self.materialize_compound_save_at_position(*slot, *source)?;
                }
            }
            // `{var}`-targeted redirections allocate a persistent dynamic fd
            // (redir.c: the variable keeps the descriptor after the command)
            // and are handled by execute_dynamic_fd_var_redirect above.
            if redirect.fd_var.is_some() {
                continue;
            }
            let fd = match redirect.kind {
                crate::parser::RedirectKind::Output
                | crate::parser::RedirectKind::Append
                | crate::parser::RedirectKind::ClobberOutput
                | crate::parser::RedirectKind::DuplicateOutput
                | crate::parser::RedirectKind::CloseOutput => redirect.fd.unwrap_or(1),
                crate::parser::RedirectKind::CombinedOutput
                | crate::parser::RedirectKind::CombinedAppend => 1,
                crate::parser::RedirectKind::ReadWrite if redirect.writes_output() => {
                    redirect.fd.unwrap_or(0)
                }
                _ => continue,
            };
            let target = self.expand_redirect_target(redirect);
            // subst.c:12663-12668 failglob: the diagnostic already printed
            // at the expansion; abort the compound before any fd binding.
            if self.redirect_failglob_aborted() {
                return Err(ExecuteError::ExpansionFailure(1));
            }
            // rubash#4303: an arithmetic error inside this redirect
            // word was already reported at expansion time (see
            // redirect_target_arithmetic_error); GNU redir.c stops
            // there — the failed word never reaches the open below,
            // and the failure is the current command's only.
            if let Some(error) = self.redirect_target_arithmetic_error_as_execute_error(redirect) {
                return Err(error);
            }
            // rubash#2635: an explicit redirector at/above the
            // RLIMIT_NOFILE soft limit fails at this list position —
            // GNU's redir_open runs first (mirrored below so the
            // target file is created), then the dup2 onto the
            // redirector fails EBADF (redir.c r_output_direction /
            // redir.c:1215). Close forms are exempt; a dup's
            // diagnostic names the source fd.
            if !matches!(redirect.kind, crate::parser::RedirectKind::CloseOutput)
                && self.redirect_fd_over_limit(fd)
            {
                let gate_name = match redirect.kind {
                    crate::parser::RedirectKind::DuplicateOutput => {
                        redirect_target_fd_and_move(&target)
                            .and_then(|(source_fd, _)| (source_fd != fd).then_some(source_fd))
                    }
                    crate::parser::RedirectKind::Output
                    | crate::parser::RedirectKind::Append
                    | crate::parser::RedirectKind::ClobberOutput
                    | crate::parser::RedirectKind::CombinedOutput
                    | crate::parser::RedirectKind::CombinedAppend => Some(fd),
                    _ => None,
                };
                if let Some(name_fd) = gate_name {
                    match redirect.kind {
                        crate::parser::RedirectKind::Append
                        | crate::parser::RedirectKind::CombinedAppend => {
                            self.open_append_target_for(Some(redirect), &target)
                                .map_err(|e| crate::posix_errors::path_error(&target, e))?;
                        }
                        crate::parser::RedirectKind::Output
                        | crate::parser::RedirectKind::ClobberOutput
                        | crate::parser::RedirectKind::CombinedOutput => {
                            crate::executor::shell_options::probe_output_redirect(
                                self,
                                Some(redirect),
                                &target,
                                redirect.clobber,
                            )?;
                        }
                        _ => {}
                    }
                    return Err(ExecuteError::IoError(std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        format!("{name_fd}: Bad file descriptor"),
                    )));
                }
            }

            // See injected_redirect_fd_is_bound (redirection.rs): a redirect
            // injected from an enclosing compound is already realized by the
            // group's live fd-table binding — re-opening would re-truncate
            // the file and fork a second offset for the nested compound.
            if self.injected_redirect_fd_is_bound(redirect, fd) {
                continue;
            }

            match redirect.kind {
                // redir.c r_input_output: one O_RDWR description.
                crate::parser::RedirectKind::ReadWrite => {
                    if is_closed_redirect_target(&target) {
                        continue;
                    }
                    self.save_compound_output_fd(saved, fd)?;
                    #[cfg(not(unix))]
                    if is_null_device(&target) {
                        self.set_fd_input_bytes(fd, Vec::new(), true);
                    }
                    self.set_fd_readwrite_file(fd, &target, true)
                        .map_err(|e| crate::posix_errors::path_error(&target, e))?;
                    // An earlier `>&-` in this list no longer holds.
                    self.shell_state.env_vars.remove(&fd_closed_key(fd));
                }
                crate::parser::RedirectKind::CloseOutput => {
                    self.save_compound_output_fd(saved, fd)?;
                    self.fd_table.close_output(fd);
                    self.shell_state
                        .env_vars
                        .insert(fd_closed_key(fd), "1".to_string());
                }
                crate::parser::RedirectKind::DuplicateOutput => {
                    self.save_compound_output_fd(saved, fd)?;
                    if is_closed_redirect_target(&target) {
                        self.fd_table.close_output(fd);
                        self.shell_state
                            .env_vars
                            .insert(fd_closed_key(fd), "1".to_string());
                        continue;
                    }
                    if let Some((source_fd, move_source)) = redirect_target_fd_and_move(&target) {
                        // rubash#2612 (repair): GNU's move arm adds the
                        // source's undo record — add_undo_redirect
                        // (redir_fd, r_close_this, -1), redir.c:1175 —
                        // only when the redirector is open at this
                        // position (the fcntl test at redir.c:1173).
                        // The unconditional snapshot this arm used to
                        // take resurrected the caller's source
                        // descriptor after the scope whenever the
                        // redirector had been inactive (`f 8>&9-` left
                        // fd 9 open in the caller; GNU leaves it
                        // closed). A source an earlier entry of this
                        // list already snapshotted keeps that record —
                        // first snapshot wins, as before. A
                        // fork-emulation scope (RestoreAlways) keeps
                        // the unconditional snapshot: its binds stand
                        // in for a forked child's, so the restore must
                        // cover every mutation.
                        if move_source
                            && (move_source_save == MoveSourceSave::RestoreAlways
                                || self.redirector_open_at_position(fd))
                        {
                            self.save_compound_output_fd(saved, source_fd)?;
                        }
                        // GNU dup2 copies the whole descriptor — the group's
                        // fd takes the source's open file description, shared
                        // offset included (fd_table dup_entry).
                        if self.fd_table.dup_output(fd, source_fd).is_err()
                            && source_fd <= 2
                            && !self.fd_table.entries.contains_key(&source_fd)
                        {
                            // The source is an IMPLICIT std fd (no fd-table
                            // entry — the shell's own stdout/stderr). GNU
                            // redir.c dup2 still succeeds: the duplicate
                            // snapshots the process stdio AT ENTRY, so a
                            // later `exec > f` inside the body rebinds fd 1
                            // only and writes to fd 2 keep going to the
                            // original stdout (rubash#170 nest4:
                            // `( exec > f; echo x >&2 ) 2>&1` must print x,
                            // not write f). The FdWriteEndpoint::Stdout /
                            // ::Stderr markers carry exactly that meaning —
                            // they resolve to the process stdio (or the
                            // active capture), never to a later fd-1
                            // rebinding.
                            let endpoint = if source_fd == 1 {
                                FdWriteEndpoint::Stdout
                            } else {
                                FdWriteEndpoint::Stderr
                            };
                            self.fd_table.open_output(fd, endpoint, false);
                            self.shell_state.env_vars.remove(&fd_closed_key(fd));
                        }
                        self.record_output_fd_ledger(fd);
                        // Self-move: no-op, never closes (rubash#1236).
                        if move_source && source_fd != fd {
                            self.fd_table.close(source_fd);
                            self.shell_state
                                .env_vars
                                .insert(fd_closed_key(source_fd), "1".to_string());
                        }
                        continue;
                    }
                    // GNU redir.c:832-838: `>&word`/`1>&word` with a
                    // non-numeric word is r_err_and_out — one open, fd 2
                    // shares fd 1's description. Other redirectors report
                    // AMBIGUOUS_REDIRECT; the propagation/diagnostic paths
                    // already report it, so leave the fd table alone.
                    if fd == 1 {
                        let path = target.strip_prefix('&').unwrap_or(&target);
                        if redirect.append {
                            self.set_fd_output_file(1, path.to_string(), false, true)
                        } else {
                            // rubash#3828: the probe's open IS the
                            // entry's one open (GNU redir.c
                            // do_redirection_internal / redir_open) —
                            // adopt its File as the bind instead of
                            // opening the target by path again (a
                            // target created with a mode lacking
                            // owner-write fails the second open EACCES).
                            // A FIFO / net / special target probes to
                            // None and keeps the plain bind below, whose
                            // open is its single pairing open
                            // (rubash#1868).
                            match crate::executor::shell_options::probe_output_redirect_file(
                                self,
                                Some(redirect),
                                path,
                                redirect.clobber,
                            )? {
                                Some(file) => self.set_fd_output_file_from_file(
                                    1,
                                    path.to_string(),
                                    false,
                                    file,
                                ),
                                None => self.set_fd_output_file(1, path.to_string(), false, false),
                            }
                        }
                        .map_err(|error| crate::posix_errors::path_error(path, error))?;
                        self.save_compound_output_fd(saved, 2)?;
                        self.share_fd_output_file(1, 2, path, false);
                    }
                }
                crate::parser::RedirectKind::CombinedOutput
                | crate::parser::RedirectKind::CombinedAppend => {
                    if is_closed_redirect_target(&target) {
                        continue;
                    }
                    // `&> >(...)` / `&>> >(...)`: materialize_compound_output_
                    // process_substitutions (rubash#394) has already rewritten
                    // this list entry's `>(` text to the substitution's temp
                    // carrier, so the walk below binds fd 1 and fd 2 to the
                    // carrier exactly like GNU's r_err_and_out dup2 onto the
                    // pipe (redir.c:832-838) — the compound's own live
                    // writes (select prompt, loop diagnostics) follow it,
                    // and the body's leaf writes arrive through the per-leaf
                    // splice on the same carrier.
                    self.save_compound_output_fd(saved, 1)?;
                    self.save_compound_output_fd(saved, 2)?;
                    let append = redirect.kind == crate::parser::RedirectKind::CombinedAppend;
                    // rubash#1025: same prepare/bind pair as the Output
                    // arm below — consume the prepare phase's record.
                    // rubash#3828: the probe's open IS the entry's one
                    // open — adopt its File as the bind (see the Output
                    // arm below); a FIFO / net / special target probes
                    // to None and keeps the plain bind, whose open is
                    // its single pairing open (rubash#1868).
                    // rubash#3828: same retained-open adoption as the
                    // Output arm below — the prepare phase's File is
                    // this entry's one open.
                    let pending_fd = self.take_pending_preopened(start + offset, &target);
                    let probed = if pending_fd.is_none()
                        && !append
                        && !is_null_device(&target)
                        && !self.take_noclobber_prepared_target(&target)
                    {
                        crate::executor::shell_options::probe_output_redirect_file(
                            self,
                            Some(redirect),
                            &target,
                            redirect.clobber,
                        )?
                    } else {
                        None
                    };
                    let opened = match pending_fd {
                        Some(file_fd) => Some(file_fd.duplicate_redirect_file()?),
                        None => probed,
                    };
                    match opened {
                        Some(file) => {
                            self.set_fd_output_file_from_file(1, target.clone(), false, file)
                        }
                        None => self.set_fd_output_file(1, target.clone(), false, append),
                    }
                    .map_err(|error| crate::posix_errors::path_error(&target, error))?;
                    self.share_fd_output_file(1, 2, &target, false);
                }
                // Output | Append | ClobberOutput
                _ => {
                    self.save_compound_output_fd(saved, fd)?;
                    if is_closed_redirect_target(&target) {
                        self.fd_table.close_output(fd);
                        self.shell_state
                            .env_vars
                            .insert(fd_closed_key(fd), "1".to_string());
                        continue;
                    }
                    // GNU redir.c:767-955 do_redirection_internal opens
                    // /dev/std*, /dev/fd/N and /proc/self/fd/N through the
                    // OS fd-alias layer: the kernel resolves the open() to a
                    // dup of fd N's CURRENT open file description
                    // (execution_misc::dev_stdio_redirect_fd documents the
                    // same for the input side, niubash#118). Opening the
                    // name as a literal Windows path instead bound the
                    // group's fd to the CONOUT$ console device, whose bytes
                    // bypass the real — possibly redirected or captured —
                    // stderr stream: a body's output vanished under pipes,
                    // and an external child re-opening the name failed with
                    // Permission denied (rubash#216). Dup the target fd's
                    // live binding here, with the implicit-std fallback the
                    // DuplicateOutput arm uses for a source with no
                    // fd-table entry (rubash#170 nest4).
                    if let Some(source_fd) = super::execution_misc::dev_stdio_redirect_fd(&target) {
                        // rubash#2276: a socket endpoint's
                        // spelling-open fails ENXIO (see
                        // fd_alias_spelling_open_error) — the dup
                        // below is the pipe rule, not the socket rule.
                        if let Some(error) = self.fd_alias_spelling_open_error(source_fd) {
                            return Err(ExecuteError::from(crate::posix_errors::path_error(
                                &target, error,
                            )));
                        }
                        // rubash#2256: the alias spelling is an open —
                        // a regular-file endpoint (either direction: a
                        // read-bound fd's file truncates/appends exactly
                        // like a write-bound one's) binds a FRESH open
                        // of its target, under the same noclobber
                        // verdict a plain target gets (GNU refuses
                        // `set -C; echo x > /dev/fd/6` naming the
                        // spelling). The fresh open's failure is the
                        // redirect's failure, as GNU's open is. Every
                        // other endpoint kind keeps the dup below.
                        if let Some(path) = self.fd_alias_reopen_path(source_fd) {
                            let append = matches!(
                                redirect.kind,
                                crate::parser::RedirectKind::Append
                                    | crate::parser::RedirectKind::CombinedAppend
                            );
                            if !append
                                && !redirect.clobber
                                && crate::builtins::set::shell_option_enabled(
                                    &self.shell_state.env_vars,
                                    "noclobber",
                                )
                                && !Self::noclobber_target_is_device_like(&path)
                            {
                                // The io payload is the bare reason:
                                // path_error adds the `{target}: ` head.
                                // Pre-formatting the head into the
                                // payload as well printed the spelling
                                // twice (rubash#2359) — the sibling
                                // faces (the routing walk's gate, the
                                // fresh-open serves) carry the
                                // pre-formatted shape only where the
                                // renderer writes the error verbatim.
                                return Err(ExecuteError::from(crate::posix_errors::path_error(
                                    &target,
                                    std::io::Error::new(
                                        std::io::ErrorKind::AlreadyExists,
                                        "cannot overwrite existing file",
                                    ),
                                )));
                            }
                            let fresh = FileFd::open_write(path, append, false)
                                .map_err(|error| crate::posix_errors::path_error(&target, error))?;
                            self.fd_table
                                .open_output(fd, FdWriteEndpoint::File(fresh), true);
                            self.shell_state.env_vars.remove(&fd_closed_key(fd));
                            self.record_output_fd_ledger(fd);
                            continue;
                        }
                        // rubash#2385: the source is a pipe read end
                        // with no write endpoint to dup — GNU's open
                        // attaches to the pipe's other end, so bind
                        // the complementary write endpoint the
                        // resolver mints instead of the dup's empty
                        // write side.
                        if self.fd_table.output_endpoint(source_fd).is_none() {
                            if let Some(endpoint) =
                                self.fd_alias_complementary_write_endpoint(source_fd)
                            {
                                self.fd_table.open_output(fd, endpoint, false);
                                self.shell_state.env_vars.remove(&fd_closed_key(fd));
                                self.record_output_fd_ledger(fd);
                                continue;
                            }
                        }
                        if self.fd_table.dup_output(fd, source_fd).is_ok() {
                            self.record_output_fd_ledger(fd);
                            continue;
                        }
                        if source_fd <= 2 && !self.fd_table.entries.contains_key(&source_fd) {
                            let endpoint = if source_fd == 1 {
                                FdWriteEndpoint::Stdout
                            } else {
                                FdWriteEndpoint::Stderr
                            };
                            self.fd_table.open_output(fd, endpoint, false);
                            self.shell_state.env_vars.remove(&fd_closed_key(fd));
                            self.record_output_fd_ledger(fd);
                            continue;
                        }
                        // Source closed or unbound: fall through to the
                        // literal open, whose failure reports like GNU's
                        // open() on the alias would.
                    }
                    // rubash#1025: a noclobber target this compound's
                    // prepare phase already created (O_EXCL) must not be
                    // O_EXCL-opened again here — the record is consumed
                    // exactly once, so pre-existing files still fail in
                    // the prepare phase and bind-only scopes keep the
                    // plain check. rubash#3828: the probe's open IS the
                    // entry's one open — adopt its File as the bind
                    // below; a FIFO / net / special target probes to
                    // None and keeps the plain bind, whose open is its
                    // single pairing open (rubash#1868).
                    // rubash#3828: the prepare phase's retained open
                    // IS this entry's one open (GNU do_redirections
                    // opens each entry once — redir.c
                    // do_redirection_internal / redir_open) — adopt
                    // its handle as the bind instead of probing the
                    // path again, which fails EACCES on a file the
                    // prepare just created without owner-write
                    // (umask masking 0200).
                    let pending_fd = self.take_pending_preopened(start + offset, &target);
                    let probed = if pending_fd.is_none()
                        && !redirect.append
                        && !is_null_device(&target)
                        && !self.take_noclobber_prepared_target(&target)
                    {
                        crate::executor::shell_options::probe_output_redirect_file(
                            self,
                            Some(redirect),
                            &target,
                            redirect.clobber,
                        )?
                    } else {
                        None
                    };
                    let opened = match pending_fd {
                        Some(file_fd) => Some(file_fd.duplicate_redirect_file()?),
                        None => probed,
                    };
                    // GNU redir.c do_redirection_internal: every `>file`
                    // redirection performs its OWN open() — `>f 2>f` binds
                    // two independent open file descriptions with
                    // independent offsets, so the fd-2 write overwrites the
                    // fd-1 write at offset 0 instead of concatenating
                    // (rubash#1068). A shared offset exists only where a dup
                    // created it (`2>&1`, `&>`, `>&word` — the dup arms
                    // above and share_fd_output_file). The earlier
                    // fd==2-forces-append model (rubash#826) made every
                    // compound fd-2 binding write at EOF, which is exactly
                    // the concatenation #1068 files; diagnostics routed
                    // through a plain `2>f` binding take the same
                    // independent-offset semantics as GNU's second open.
                    let append = redirect.append;
                    match opened {
                        Some(file) => {
                            self.set_fd_output_file_from_file(fd, target.clone(), fd >= 10, file)
                        }
                        None => self.set_fd_output_file(fd, target.clone(), fd >= 10, append),
                    }
                    .map_err(|error| crate::posix_errors::path_error(&target, error))?;
                }
            }
        }
        Ok(())
    }

    /// Scoped fd-table binding for a builtin that reparses its body in
    /// place (eval / fc / source / trap bodies): GNU applies the command's
    /// redirections to real descriptors for the command's whole duration
    /// (redir.c do_redirection_internal + execute_cmd.c undo on exit), so
    /// `eval 'echo x 1>&3' 3>&1` resolves fd 3 to the binding in force when
    /// eval ran.
    pub(crate) fn with_compound_output_redirects<T>(
        &mut self,
        cmd: &CommandNode,
        execute: impl FnOnce(&mut Executor) -> Result<T, ExecuteError>,
    ) -> Result<T, ExecuteError> {
        let saved = self.open_compound_output_redirects(cmd)?;
        let result = execute(self);
        self.restore_compound_output_redirects(saved);
        result
    }

    pub(in crate::executor) fn restore_compound_output_redirects(
        &mut self,
        saved: Vec<SavedOutputFd>,
    ) {
        // rubash#3991 / rubash#5593: release this binder's half of
        // the top save-claim frame, preserving enclosing frames.
        self.release_compound_binder_saves(false);
        for saved in saved {
            match saved.entry {
                Some(entry) => {
                    // rubash#3938 face C: land the saved entry back
                    // onto its kernel number (GNU's undo replays a
                    // r_move record: dup2 the save back, close it —
                    // redir.c:1399 add_undo_fd_redirect).
                    let entry = self.fd_table.land_restored_entry(saved.fd, entry);
                    self.fd_table.entries.insert(saved.fd, entry);
                }
                None => {
                    self.fd_table.entries.remove(&saved.fd);
                }
            }
            // Restore the dup2 snapshot record with the entry (rubash#223):
            // an inner scope may have cleared it (e.g. `2>/dev/null`
            // between the `2>&1` binding and the write).
            match saved.alias_generation {
                Some(record) => {
                    self.fd_table
                        .stdout_alias_generation
                        .insert(saved.fd, record);
                }
                None => {
                    self.fd_table.stdout_alias_generation.remove(&saved.fd);
                }
            }
            restore_optional_env_var(
                &mut self.shell_state.env_vars,
                &fd_output_key(saved.fd),
                saved.fd_output,
            );
            restore_optional_env_var(
                &mut self.shell_state.env_vars,
                &fd_output_process_substitution_key(saved.fd),
                saved.fd_procsub,
            );
            restore_optional_env_var(
                &mut self.shell_state.env_vars,
                &fd_closed_key(saved.fd),
                saved.fd_closed,
            );
        }
    }
}
