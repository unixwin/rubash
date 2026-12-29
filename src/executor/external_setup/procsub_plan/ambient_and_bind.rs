use super::*;

impl Executor {
    /// rubash#4518: materialize an ambient `FdReadEndpoint::Text(_)`
    /// (here-string / heredoc on fd >= 3) into a temp carrier file wrapped in
    /// a `FileFd` so process substitutions (`<(...)`, `>(...)`), background
    /// jobs (`&`), and `coproc` children inherit a real readable descriptor
    /// matching GNU's fork of `here_document_to_fd`.
    /// rubash#4696: promote every ambient `FdReadEndpoint::Text(_)` on fd >= 3
    /// (excluding walk-save slots) in place to an OS-backed
    /// `FdReadEndpoint::File(Rc<FileFd>)` positioned at its current read offset,
    /// mirroring GNU's `here_document_to_fd` (redir.c:423). Replacing every slot
    /// sharing the same `Rc<RefCell<TextInput>>` ensures that parent, dup'd fds
    /// (`exec 5<&4`), and spawned children (`&`, `<(...)`, `>(...)`, `coproc`)
    /// share one OS open-file description and advance the same read position.
    pub(in crate::executor) fn promote_ambient_text_fds(&mut self) {
        use std::io::{Seek as _, SeekFrom, Write as _};
        let text_fds: Vec<u32> = self
            .fd_table
            .entries
            .iter()
            .filter_map(|(&fd, entry)| {
                if fd >= 3
                    && !entry.closed
                    && !self.fd_is_walk_save_slot(fd)
                    && matches!(entry.read.as_ref(), Some(FdReadEndpoint::Text(_)))
                {
                    Some(fd)
                } else {
                    None
                }
            })
            .collect();
        for fd in text_fds {
            let Some(FdReadEndpoint::Text(text_rc)) = self
                .fd_table
                .entries
                .get(&fd)
                .filter(|entry| !entry.closed)
                .and_then(|entry| entry.read.clone())
            else {
                continue;
            };
            if let Some(existing) = text_rc.borrow().promoted.clone() {
                let installed = existing.duplicate().unwrap_or(existing);
                for entry in self.fd_table.entries.values_mut() {
                    if matches!(&entry.read, Some(FdReadEndpoint::Text(other)) if Rc::ptr_eq(&text_rc, other))
                    {
                        entry.read = Some(FdReadEndpoint::File(installed.clone()));
                    }
                }
                continue;
            }
            let Some((bytes, offset)) = self.fd_table.input_snapshot_bytes(fd) else {
                continue;
            };
            let Ok(path) = self.process_substitution_temp_path() else {
                continue;
            };
            let mut options = std::fs::OpenOptions::new();
            options.read(true).write(true).create(true).truncate(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt as _;
                options.mode(0o600);
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt as _;
                // FILE_FLAG_DELETE_ON_CLOSE so the carrier disappears when the
                // last shared handle (parent + children) closes.
                options.custom_flags(0x0400_0000);
            }
            let Ok(mut scratch) = options.open(&path) else {
                continue;
            };
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                let _ = scratch.set_permissions(std::fs::Permissions::from_mode(0o600));
            }
            if scratch.write_all(&bytes).is_err() {
                #[cfg(unix)]
                let _ = std::fs::remove_file(&path);
                continue;
            }
            let Ok(mut file) = std::fs::File::open(&path) else {
                #[cfg(unix)]
                let _ = std::fs::remove_file(&path);
                continue;
            };
            #[cfg(unix)]
            let _ = std::fs::remove_file(&path);
            let clamped = offset.min(bytes.len()) as u64;
            if clamped > 0 && file.seek(SeekFrom::Start(clamped)).is_err() {
                continue;
            }
            let handle = crate::fd::into_handle(file);
            let file_fd = Rc::new(crate::executor::fd_table::FileFd {
                handle,
                closed: std::cell::Cell::new(false),
                adopted: false,
                path,
                is_socket: false,
                datagram_buf: Default::default(),
            });
            // Keep a duplicated handle on TextInput::promoted so a child's
            // `exec 4<&-` retires only the child's own FileFd while parent and
            // sibling tables keep reading from the same open file description.
            let promoted_anchor = file_fd.duplicate().unwrap_or_else(|_| file_fd.clone());
            text_rc.borrow_mut().promoted = Some(promoted_anchor);
            for entry in self.fd_table.entries.values_mut() {
                if matches!(&entry.read, Some(FdReadEndpoint::Text(other)) if Rc::ptr_eq(&text_rc, other))
                {
                    entry.read = Some(FdReadEndpoint::File(file_fd.clone()));
                }
            }
        }
    }

    pub(in crate::executor) fn materialize_ambient_text_fd(
        &self,
        fd: u32,
    ) -> Option<Rc<crate::executor::fd_table::FileFd>> {
        if !matches!(
            self.fd_table.read_endpoint(fd),
            Some(FdReadEndpoint::Text(_))
        ) {
            return None;
        }
        // rubash#4598: carry the endpoint's RAW remaining bytes.
        // The old body went through input_snapshot, whose
        // bytes_to_shell_text round-trip handed the child the
        // marker encoding of any non-UTF-8 byte instead of the
        // byte itself; GNU's here_document_to_fd carrier holds
        // the raw body.
        let (bytes, offset) = self.fd_table.input_snapshot_bytes(fd)?;
        let body = bytes.get(offset.min(bytes.len())..).unwrap_or(&[]);
        let carrier = self.write_process_substitution_temp_bytes(body).ok()?;
        self.shell_state
            .procsub_adhoc_carriers
            .borrow_mut()
            .push(carrier.clone());
        let file = std::fs::File::open(&carrier).ok()?;
        let handle = crate::fd::into_handle(file);
        let file_fd = Rc::new(crate::executor::fd_table::FileFd {
            handle,
            closed: std::cell::Cell::new(false),
            adopted: false,
            path: carrier,
            is_socket: false,
            datagram_buf: Default::default(),
        });
        // rubash#4729: hand-out must NOT consume the parent's
        // cursor. GNU's forked consumer shares the description's
        // offset, which moves only when the consumer actually
        // reads; the rubash#4720 item-4 drain at this spot emptied
        // the parent's stream even when the child never read
        // (rubash#4729). Record the hand-out instead: the
        // carrier's shared kernel position is that offset, and
        // FdTable::sync_text_handout folds the child's real
        // consumption back at the parent's next consultation — a
        // child that reads to EOF still consumes the stream for
        // the next delivery (rubash#4598 item 4), a child that
        // reads nothing consumes nothing.
        self.fd_table
            .record_text_handout(fd, file_fd.clone(), offset);
        Some(file_fd)
    }

    pub(in crate::executor) fn ambient_procsub_spawn_fd(&self, fd: u32) -> ProcsubSpawnFd {
        let read = match self.fd_table.read_endpoint(fd) {
            Some(FdReadEndpoint::File(file)) => Some(file),
            Some(FdReadEndpoint::Text(_)) if fd >= 3 && !self.fd_is_walk_save_slot(fd) => {
                self.materialize_ambient_text_fd(fd)
            }
            // rubash#2212: a standard-stream endpoint (an `N<&0` dup)
            // has no FileFd of its own; the process standard handle
            // backs it for delivery (see FdReadEndpoint::standard_backing).
            Some(endpoint) => endpoint.standard_backing().and_then(|(handle, label)| {
                // The synthesized FileFd owns its handle (FileFd's
                // Drop closes it) — wrap a DUPLICATE, never the raw
                // standard handle itself: dropping the verdict must
                // not close the shell's own stdin. Keep FD_CLOEXEC
                // set (duplicate_handle_cloexec, rubash#4252) so the
                // staging copy never leaks across exec; child wiring
                // re-duplicates it explicitly as inheritable/stdio.
                crate::fd::duplicate_handle_cloexec(handle).ok().map(|dup| {
                    Rc::new(crate::executor::fd_table::FileFd {
                        handle: dup,
                        closed: std::cell::Cell::new(false),
                        adopted: false,
                        path: PathBuf::from(label),
                        is_socket: crate::fd::is_socket_handle(dup),
                        datagram_buf: Default::default(),
                    })
                })
            }),
            _ => None,
        };
        let write = match self.fd_table.write_endpoint(fd) {
            Some(FdWriteEndpoint::File(file)) => Some(file),
            Some(FdWriteEndpoint::ProcessSubstitution { path, .. }) => {
                return ProcsubSpawnFd::CarrierWrite(path);
            }
            // rubash#2484: a Stdout marker naming the LIVE capture
            // scope is the capture's own stream, not the process
            // stdout — hand the consumer the capture scope's shared
            // pipe write end (the CaptureWrite variant) so its bytes
            // merge into the stage output. Checked ahead of the
            // ambient backing below, which stays the answer for
            // records naming the process stdout or a parked scope.
            Some(FdWriteEndpoint::Stdout) => {
                // rubash#3149: when the live capture frame streams to
                // a pipeline pipe, the consumer's descriptor is a
                // duplicate of the stream's write end itself (the
                // stage pipe) — GNU subst.c:6362 / execute_cmd.c:6373.
                // Only then fall back to the BG_CAPTURE ordering pipe
                // (rubash#2484).
                if let Some(file) = self.capture_bound_stream_write_end(fd) {
                    return ProcsubSpawnFd::StreamWrite(file);
                }
                if let Some(file) = self.capture_bound_stdout_write_end(fd) {
                    return ProcsubSpawnFd::CaptureWrite(file);
                }
                FdWriteEndpoint::Stdout
                    .standard_backing()
                    .and_then(|(handle, label)| {
                        crate::fd::duplicate_handle_cloexec(handle).ok().map(|dup| {
                            Rc::new(crate::executor::fd_table::FileFd {
                                handle: dup,
                                closed: std::cell::Cell::new(false),
                                adopted: false,
                                path: PathBuf::from(label),
                                is_socket: crate::fd::is_socket_handle(dup),
                                datagram_buf: Default::default(),
                            })
                        })
                    })
            }
            // rubash#2212: same standard backing on the write side —
            // bats_tee's `exec 3<&1` binds fd 3 to the Stdout endpoint,
            // and the `>(cat >&3)` consumer fork (subst.c:6362)
            // inherits the descriptor under GNU.
            Some(endpoint) => endpoint.standard_backing().and_then(|(handle, label)| {
                // Duplicate before wrapping (see the read arm):
                // FileFd's Drop closes its handle, and the raw
                // standard handle is the shell's own stdout/stderr.
                // Keep FD_CLOEXEC set (rubash#4252) so staging
                // duplicates never leak onto fd >= 10 in children.
                crate::fd::duplicate_handle_cloexec(handle).ok().map(|dup| {
                    Rc::new(crate::executor::fd_table::FileFd {
                        handle: dup,
                        closed: std::cell::Cell::new(false),
                        adopted: false,
                        path: PathBuf::from(label),
                        is_socket: crate::fd::is_socket_handle(dup),
                        datagram_buf: Default::default(),
                    })
                })
            }),
            _ => None,
        };
        if read.is_none() && write.is_none() {
            ProcsubSpawnFd::Inherit
        } else {
            ProcsubSpawnFd::File { read, write }
        }
    }

    /// Resolve one stdio slot (fd 1 or 2) of a `>(...)` consumer
    /// spawn from its plan (rubash#2195). File dispositions dup the
    /// plan's handle inheritable (the coproc_stderr_plan
    /// precedent); carriers open at spawn (append for a write
    /// binding, read for an input carrier); Closed maps to the
    /// null device — the same approximation the coproc stderr
    /// plan uses for a closed fd 2. Any resolution failure falls
    /// back to inherit rather than failing the spawn.
    pub(in crate::executor) fn procsub_plan_stdio(
        &self,
        disposition: Option<&ProcsubSpawnFd>,
    ) -> Stdio {
        match disposition {
            None | Some(ProcsubSpawnFd::Inherit) => Stdio::inherit(),
            Some(ProcsubSpawnFd::File { read, write }) => {
                let file = write.as_ref().or(read.as_ref());
                match file.and_then(|file| crate::fd::duplicate_handle_for_stdio(file.handle).ok())
                {
                    Some(handle) => Stdio::from(crate::fd::handle_to_file(handle)),
                    None => Stdio::inherit(),
                }
            }
            Some(ProcsubSpawnFd::TruncatedFile(file)) => {
                match crate::fd::duplicate_handle_for_stdio(file.handle).ok() {
                    Some(handle) => {
                        let mut file = crate::fd::handle_to_file(handle);
                        // See the variant: continue where the
                        // command's writes ended.
                        use std::io::Seek as _;
                        let _ = file.seek(std::io::SeekFrom::End(0));
                        Stdio::from(file)
                    }
                    None => Stdio::inherit(),
                }
            }
            Some(ProcsubSpawnFd::CarrierWrite(path)) => {
                match crate::executor::execution_misc::open_redirect_append_existing(path) {
                    Ok(file) => Stdio::from(file),
                    Err(_) => Stdio::inherit(),
                }
            }
            Some(ProcsubSpawnFd::CarrierRead(path)) => match std::fs::File::open(path) {
                Ok(file) => Stdio::from(file),
                Err(_) => Stdio::inherit(),
            },
            // rubash#2484: the consumer's own fd 1/2 bound to the
            // live capture scope rides the scope's pipe write end
            // directly as its stdio.
            Some(ProcsubSpawnFd::CaptureWrite(file)) => {
                match crate::fd::duplicate_handle_for_stdio(file.handle).ok() {
                    Some(handle) => Stdio::from(crate::fd::handle_to_file(handle)),
                    None => Stdio::inherit(),
                }
            }
            // rubash#3149: same delivery as CaptureWrite — the
            // disposition already names the stage pipe's write end.
            Some(ProcsubSpawnFd::StreamWrite(file)) => {
                match crate::fd::duplicate_handle_for_stdio(file.handle).ok() {
                    Some(handle) => Stdio::from(crate::fd::handle_to_file(handle)),
                    None => Stdio::inherit(),
                }
            }
            Some(ProcsubSpawnFd::Closed) => Stdio::null(),
        }
    }

    /// rubash#3491: bind one spawn-plan disposition into the fd
    /// table for the duration of an in-process (persistent) consumer
    /// run, so the body sees the fd state GNU's process_substitute
    /// fork would have inherited (subst.c:6362: the consumer is
    /// forked mid-do_redirections, redir.c:237, with the prefix
    /// entries already applied). The spawned-child form needs no
    /// twin: it carries the same plan through the `__RUBASH_FD_*`
    /// env channel instead. Returns the pre-bind snapshot for
    /// `restore_procsub_spawn_plan_fd`. A disposition that cannot be
    /// materialized (an unopenable carrier, a failed dup of the NEW
    /// endpoint) leaves the fd untouched — the ambient behavior, not
    /// a spawn failure. (A failed dup of the SAVED entry is different:
    /// see the #3732 note below — it fails the bind.)
    ///
    /// rubash#3732 (same hazard as #3706): the pre-bind snapshot
    /// is a kernel dup (`FdTable::saved_entry`), never a bare Rc
    /// clone — every bind arm below retires the displaced descriptor
    /// (`FdTable::close` retires both arms; `set_fd_input_file` /
    /// `open_output` retire the arm they replace, rubash#3213), so
    /// a cloned save would restore a dead entry and the next spawn's
    /// pin pass would dup2 whatever recycled that kernel number.
    /// GNU's undo save IS that kernel dup (`fcntl (fd, F_DUPFD,
    /// SHELL_FD_BASE)`, redir.c:965/1082/1144; compound groups run
    /// `do_redirections (..., RX_ACTIVE|RX_UNDOABLE)`,
    /// execute_cmd.c:854). A dup failure fails the bind (GNU
    /// REDIRECTION_ERROR) before anything is mutated, so the caller
    /// can unwind the bindings already made.
    fn bind_procsub_spawn_plan_fd(
        &mut self,
        fd: u32,
        disposition: &ProcsubSpawnFd,
    ) -> Result<PlanFdSave, ExecuteError> {
        let saved = PlanFdSave {
            fd,
            entry: self.fd_table.saved_entry(fd)?,
            alias_generation: self.fd_table.stdout_alias_generation.get(&fd).cloned(),
            fd_stdin: self.shell_state.env_vars.get(&fd_stdin_key(fd)).cloned(),
            fd_stdin_offset: self
                .shell_state
                .env_vars
                .get(&fd_stdin_offset_key(fd))
                .cloned(),
            fd_dynamic: self
                .shell_state
                .env_vars
                .get(&fd_dynamic_input_key(fd))
                .cloned(),
            fd_output: self.shell_state.env_vars.get(&fd_output_key(fd)).cloned(),
            fd_procsub: self
                .shell_state
                .env_vars
                .get(&fd_output_process_substitution_key(fd))
                .cloned(),
            fd_closed: self.shell_state.env_vars.get(&fd_closed_key(fd)).cloned(),
        };
        match disposition {
            ProcsubSpawnFd::Inherit => {}
            ProcsubSpawnFd::Closed => {
                // GNU's close closes the whole descriptor (both
                // directions share it), not one side.
                self.fd_table.close(fd);
                self.shell_state
                    .env_vars
                    .insert(fd_closed_key(fd), "1".to_string());
            }
            ProcsubSpawnFd::File { read, write } => {
                // rubash#3655: when both arms are present they are
                // ONE description — a single open_readwrite install,
                // not an input bind followed by an output bind (the
                // second would retire the first). Either arm alone
                // keeps its single-direction install.
                match (read, write) {
                    (Some(read), Some(write)) => {
                        self.fd_table.open_readwrite(
                            fd,
                            // rubash#3655 fix: the enclosing match binds
                            // by reference (match ergonomics), so both
                            // arms need `.clone()` — the write side had
                            // it, the read side did not (E0308, CI run
                            // 43824819839).
                            FdReadEndpoint::File(read.clone()),
                            FdWriteEndpoint::File(write.clone()),
                            false,
                        );
                        self.shell_state.env_vars.remove(&fd_closed_key(fd));
                        self.shell_state.env_vars.remove(&fd_stdin_key(fd));
                        self.shell_state.env_vars.remove(&fd_stdin_offset_key(fd));
                        self.shell_state.env_vars.remove(&fd_dynamic_input_key(fd));
                        self.shell_state
                            .env_vars
                            .insert(fd_output_key(fd), write.path.to_string_lossy().into_owned());
                        self.shell_state
                            .env_vars
                            .remove(&fd_output_process_substitution_key(fd));
                    }
                    (Some(file), None) => {
                        self.set_fd_input_file(fd, file.clone(), false);
                    }
                    (None, Some(file)) => {
                        self.fd_table
                            .open_output(fd, FdWriteEndpoint::File(file.clone()), false);
                        self.shell_state.env_vars.remove(&fd_closed_key(fd));
                        self.shell_state
                            .env_vars
                            .insert(fd_output_key(fd), file.path.to_string_lossy().into_owned());
                        self.shell_state
                            .env_vars
                            .remove(&fd_output_process_substitution_key(fd));
                    }
                    (None, None) => {}
                }
            }
            ProcsubSpawnFd::TruncatedFile(file) => {
                if let Ok(dup) = crate::fd::duplicate_handle_inheritable(file.handle) {
                    // See the variant's offset note: continue where
                    // the command's writes ended.
                    let mut seeked = crate::fd::handle_to_file(dup);
                    use std::io::Seek as _;
                    let _ = seeked.seek(std::io::SeekFrom::End(0));
                    let handle = crate::fd::into_handle(seeked);
                    let bound = std::rc::Rc::new(crate::executor::fd_table::FileFd {
                        handle,
                        closed: std::cell::Cell::new(false),
                        adopted: false,
                        path: file.path.clone(),
                        is_socket: file.is_socket,
                        datagram_buf: Default::default(),
                    });
                    self.fd_table
                        .open_output(fd, FdWriteEndpoint::File(bound), false);
                    self.shell_state.env_vars.remove(&fd_closed_key(fd));
                    self.shell_state
                        .env_vars
                        .insert(fd_output_key(fd), file.path.to_string_lossy().into_owned());
                    self.shell_state
                        .env_vars
                        .remove(&fd_output_process_substitution_key(fd));
                }
            }
            ProcsubSpawnFd::CarrierWrite(path) => {
                if let Ok(file) =
                    crate::executor::execution_misc::open_redirect_append_existing(path)
                {
                    let bound = crate::executor::fd_table::FileFd::from_file(file, path.clone());
                    self.fd_table
                        .open_output(fd, FdWriteEndpoint::File(bound), false);
                    self.shell_state.env_vars.remove(&fd_closed_key(fd));
                    self.shell_state
                        .env_vars
                        .insert(fd_output_key(fd), path.to_string_lossy().into_owned());
                    self.shell_state
                        .env_vars
                        .remove(&fd_output_process_substitution_key(fd));
                }
            }
            ProcsubSpawnFd::CarrierRead(path) => {
                if let Ok(file) = std::fs::File::open(path) {
                    let bound = crate::executor::fd_table::FileFd::from_file(file, path.clone());
                    self.set_fd_input_file(fd, bound, false);
                }
            }
            // rubash#2484/#3149: the capture scope's shared pipe
            // write end (or the stage pipe's) crosses as a plain
            // File endpoint — the bytes land in the pipe, and the
            // dup closes at restore, so no writer registration is
            // owed (there is no child pid to register).
            ProcsubSpawnFd::CaptureWrite(file) | ProcsubSpawnFd::StreamWrite(file) => {
                if let Ok(dup) = crate::fd::duplicate_handle_inheritable(file.handle) {
                    let bound = std::rc::Rc::new(crate::executor::fd_table::FileFd {
                        handle: dup,
                        closed: std::cell::Cell::new(false),
                        adopted: false,
                        path: file.path.clone(),
                        is_socket: file.is_socket,
                        datagram_buf: Default::default(),
                    });
                    self.fd_table
                        .open_output(fd, FdWriteEndpoint::File(bound), false);
                    self.shell_state.env_vars.remove(&fd_closed_key(fd));
                    self.shell_state
                        .env_vars
                        .insert(fd_output_key(fd), file.path.to_string_lossy().into_owned());
                    self.shell_state
                        .env_vars
                        .remove(&fd_output_process_substitution_key(fd));
                }
            }
        }
        Ok(saved)
    }

    fn restore_procsub_spawn_plan_fd(&mut self, saved: PlanFdSave) {
        match saved.entry {
            Some(entry) => {
                self.fd_table.entries.insert(saved.fd, entry);
            }
            None => {
                self.fd_table.entries.remove(&saved.fd);
            }
        }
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
            &fd_stdin_key(saved.fd),
            saved.fd_stdin,
        );
        restore_optional_env_var(
            &mut self.shell_state.env_vars,
            &fd_stdin_offset_key(saved.fd),
            saved.fd_stdin_offset,
        );
        restore_optional_env_var(
            &mut self.shell_state.env_vars,
            &fd_dynamic_input_key(saved.fd),
            saved.fd_dynamic,
        );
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

    /// rubash#3491: run `run` with every fd of `plan` bound as
    /// `bind_procsub_spawn_plan_fd` binds it; every binding is
    /// restored afterwards, even when `run` errors. Plan fds absent
    /// from the map inherit the ambient table — the in-process
    /// consumer already sees it, unlike a spawned child, which
    /// needs the ambient fds transported (see the #2212 loop in
    /// `spawn_output_process_substitution_child`). A dup failure
    /// while saving one fd's pre-bind snapshot (rubash#3732) fails
    /// the whole run before `run` starts — the bindings already made
    /// are restored in reverse first, the same unwind a redirect
    /// apply failure performs (GNU `undo_partial_redirects`).
    pub(in crate::executor) fn with_procsub_spawn_plan<T>(
        &mut self,
        plan: &ProcsubSpawnPlan,
        run: impl FnOnce(&mut Self) -> T,
    ) -> Result<T, ExecuteError> {
        let mut saved = Vec::new();
        for (fd, disposition) in &plan.fds {
            match self.bind_procsub_spawn_plan_fd(*fd, disposition) {
                Ok(save) => saved.push(save),
                Err(error) => {
                    for save in saved.into_iter().rev() {
                        self.restore_procsub_spawn_plan_fd(save);
                    }
                    return Err(error);
                }
            }
        }
        let result = run(self);
        for save in saved.into_iter().rev() {
            self.restore_procsub_spawn_plan_fd(save);
        }
        Ok(result)
    }
}
