use super::*;

impl Executor {
    /// rubash#3828: adopt the gate's own open for this list position
    /// when the preflight recorded one (see
    /// `OutputFdState::preopened`) — the walk already opened this
    /// plain-file target, so a second open by path would fail EACCES
    /// when the created mode lacks owner-write, although GNU opens
    /// each redirect target exactly once per entry (redir.c
    /// do_redirections). The adopted description is duplicated (the
    /// gate keeps its own handle); a position with no recorded open
    /// falls through to `open_external_combined_target` unchanged
    /// (fd-alias / synthetic / device targets, and callers whose
    /// preflight never ran).
    pub(super) fn adopt_preopened_combined_target(
        &self,
        position: usize,
        preopened: Option<
            &mut std::collections::HashMap<usize, std::rc::Rc<crate::executor::fd_table::FileFd>>,
        >,
        target: &str,
        redirect: &Redirect,
    ) -> Result<Option<crate::fd::RedirectFile>, ExecuteError> {
        // rubash#4719: borrow rather than remove so a later in-list numbered
        // dup (`>out.txt 3>&1` / `&>out.txt 3>&1`) shares this exact description.
        if let Some(file_fd) = preopened.and_then(|opened| opened.get(&position)) {
            return Ok(Some(file_fd.duplicate_redirect_file()?));
        }
        self.open_external_combined_target(target, redirect)
    }

    /// Opens one output target for the external stdio plan: `/dev/null` maps
    /// to the null slot, append forms open O_APPEND, plain/clobber forms go
    /// through the shell's noclobber-aware `create_redirect_output`. Returns
    /// `Ok(None)` for shapes the planner declines (fd-target words).
    pub(super) fn open_external_combined_target(
        &self,
        target: &str,
        redirect: &Redirect,
    ) -> Result<Option<crate::fd::RedirectFile>, ExecuteError> {
        if is_null_device(target) {
            // A null target needs a plain writable handle. File::create's
            // truncate-bearing open shape does not apply to a device (and
            // stricter hosts reject it for device objects); the write-only
            // open is what the fd layer's device arms use (niubash#519).
            let null = if cfg!(windows) {
                OpenOptions::new().write(true).open("NUL")
            } else {
                File::create("/dev/null")
            }
            .map_err(|e| crate::posix_errors::path_error(target, e))?;
            return Ok(Some(null.into()));
        }
        if redirect_target_fd(target).is_some() || dev_stdio_redirect_fd(target).is_some() {
            return Ok(None);
        }
        // rubash#2533: a /dev/full target gets the REAL device handle
        // wherever the platform has one. GNU hands the child the
        // opened device itself (redir.c do_redirections, dup2 onto
        // the child's fd), so the write fails ENOSPC inside the
        // child, which diagnoses itself (`/bin/echo: write error:
        // No space left on device`) and exits nonzero — the failure
        // stays the child's, in status and in wording. The stand-in
        // sink create_redirect_output returns for this class
        // (rubash#1898) absorbs the writes instead: right for the
        // faces that only need the open to succeed where /dev/full
        // is a simulated spelling with no kernel device behind it,
        // wrong for a spawn. On unix the device is a kernel object —
        // open it directly; where that open fails, the sink contract
        // below stands.
        if let Some(file) = open_spawn_full_device(target, redirect.append) {
            return Ok(Some(file.into()));
        }
        let file = if redirect.append {
            // The append open error must carry the target word like every
            // other redirect diagnostic (redir.c:149-176 redirection_error,
            // issue #518): a bare OS error renders message-only and drops
            // `$FIX/b` from `$FIX/b: No such file or directory`. The open
            // classifies through the registry (rubash#1964) — a net
            // target connects instead of raw-opening its mapped name.
            self.open_append_target_for(Some(redirect), target)
                .map_err(|e| crate::posix_errors::path_error(target, e))?
        } else {
            self.create_redirect_output_for(Some(redirect), target, redirect.clobber)?
        };
        Ok(Some(file))
    }

    pub(super) fn apply_external_combined_output_redirect(
        &self,
        cmd: &CommandNode,
        process: &mut Command,
        mut preopened: Option<
            &mut std::collections::HashMap<usize, std::rc::Rc<crate::executor::fd_table::FileFd>>,
        >,
    ) -> Result<bool, ExecuteError> {
        if let (Some(stdout_redirect), Some(stderr_redirect)) =
            (&cmd.redirect_out, &cmd.redirect_err_append)
        {
            let stdout_target = self.expand_redirect_target(stdout_redirect);
            let stderr_target = self.expand_redirect_target(stderr_redirect);
            // rubash#4531: descriptor targets (`>&3 2>&1`) are not filenames;
            // decline here so the separate stdout/stderr redirectors dup fd 3.
            if stdout_target == stderr_target
                && redirect_target_fd(&stdout_target).is_none()
                && dev_stdio_redirect_fd(&stdout_target).is_none()
            {
                // rubash#3875: adopt the gate's one open for the
                // combined entry when the plan declined (the
                // plan-side adoption, reused for the legacy branch);
                // the by-path create below stays for entries the
                // gate never recorded.
                let position = self.output_entry_position(cmd, 1, &stdout_target);
                let file = match self.adopt_preopened_combined_target(
                    position,
                    preopened.as_deref_mut(),
                    &stdout_target,
                    stdout_redirect,
                )? {
                    Some(file) => file,
                    None => self.create_redirect_output_for(
                        Some(stdout_redirect),
                        &stdout_target,
                        stdout_redirect.clobber,
                    )?,
                };
                process.stderr(file.try_clone()?.into_stdio());
                process.stdout(file.into_stdio());
                return Ok(true);
            }
        }

        if let (Some(stdout_redirect), Some(stderr_redirect)) =
            (&cmd.append, &cmd.redirect_err_append)
        {
            let stdout_target = self.expand_redirect_target(stdout_redirect);
            let stderr_target = self.expand_redirect_target(stderr_redirect);
            // rubash#4531: descriptor targets are not filenames (see above).
            if stdout_target == stderr_target
                && redirect_target_fd(&stdout_target).is_none()
                && dev_stdio_redirect_fd(&stdout_target).is_none()
            {
                // rubash#3875: same adoption as the truncating pair
                // above; the classified append open (rubash#1964)
                // stays for entries the gate never recorded.
                let position = self.output_entry_position(cmd, 1, &stdout_target);
                let file = match self.adopt_preopened_combined_target(
                    position,
                    preopened,
                    &stdout_target,
                    stdout_redirect,
                )? {
                    Some(file) => file,
                    None => self
                        .open_append_target_for(Some(stdout_redirect), &stdout_target)
                        .map_err(|e| crate::posix_errors::path_error(&stdout_target, e))?,
                };
                process.stderr(file.try_clone()?.into_stdio());
                process.stdout(file.into_stdio());
                return Ok(true);
            }
        }

        Ok(false)
    }

    /// rubash#2329: the list position of the output entry a mirror
    /// field projects — the last output-side entry for `fd` whose
    /// expanded target is `target` — or one past the end when the
    /// field has no list twin (synthesized commands). The alias
    /// resolvers judge an in-list binding at the spelling's own
    /// position (redir.c:237 do_redirections).
    pub(in crate::executor) fn output_entry_position(
        &self,
        cmd: &CommandNode,
        fd: u32,
        target: &str,
    ) -> usize {
        cmd.redirects
            .iter()
            .rposition(|entry| {
                entry.fd_var.is_none()
                    && matches!(
                        entry.kind,
                        crate::parser::RedirectKind::Output
                            | crate::parser::RedirectKind::Append
                            | crate::parser::RedirectKind::ClobberOutput
                            | crate::parser::RedirectKind::CombinedOutput
                            | crate::parser::RedirectKind::CombinedAppend
                    )
                    && entry.fd.unwrap_or(1) == fd
                    && self.expand_redirect_target(entry) == target
            })
            .unwrap_or(cmd.redirects.len())
    }

    pub(super) fn apply_external_stdout_redirect(
        &mut self,
        cmd: &CommandNode,
        process: &mut Command,
        mut preopened: Option<
            &mut std::collections::HashMap<usize, std::rc::Rc<crate::executor::fd_table::FileFd>>,
        >,
    ) -> Result<(), ExecuteError> {
        let mut redirected = false;
        if let Some(ref redirect) = cmd.redirect_out {
            let target = self.expand_redirect_target(redirect);
            if let Some(fd) = redirect_target_fd(&target) {
                if self.apply_external_coproc_output(process, fd, true)? {
                    redirected = true;
                }
            }
            if redirected {
                return Ok(());
            }
            self.apply_external_stdout_target(
                cmd,
                process,
                &target,
                redirect.clobber,
                Some(redirect),
                preopened.as_deref_mut(),
            )?;
            redirected = true;
        }

        if let Some(ref redirect) = cmd.append {
            // Injected group redirect already bound on fd 1: fall through to
            // the fd-table dup below so the child inherits the group's shared
            // open file description (see injected_redirect_fd_is_bound).
            if !self.injected_redirect_fd_is_bound(redirect, 1) {
                let target = self.expand_redirect_target(redirect);
                if let Some(fd) = redirect_target_fd(&target) {
                    if self.apply_external_coproc_output(process, fd, true)? {
                        redirected = true;
                    }
                }
                if redirected {
                    return Ok(());
                }
                if is_closed_redirect_target(&target) {
                    process.stdout(Stdio::null());
                } else if redirect_target_fd(&target) == Some(2)
                    || self.output_fd_redirects_to_stderr(&target)
                    || self.dup_source_bound_by_own_list(cmd, 1, &target)
                {
                    process.stdout(Stdio::piped());
                    self.external_stdio_piped_fallback = true;
                } else if self.output_fd_redirects_to_stdout(&target) {
                    // rubash#4529: pipe when a capture is active so the parent
                    // routes stdout by the target fd's stdout_alias_generation.
                    if self.stdout_capture.is_some()
                        || crate::executor::shell_options::stdout_capture_active()
                    {
                        process.stdout(Stdio::piped());
                        self.external_stdio_piped_fallback = true;
                    }
                } else if let Some(opened) = self.open_alias_spelling_fresh_output_positional(
                    cmd,
                    self.output_entry_position(cmd, 1, &target),
                    &target,
                    true,
                    true,
                ) {
                    // rubash#2285: append form of the alias arm in
                    // apply_external_stdout_target — a fresh
                    // O_APPEND open of the resolved regular file.
                    process.stdout(opened?.into_stdio());
                } else if self.apply_external_complementary_target(process, &target, false)? {
                    // rubash#2385: complementary-end target (see
                    // apply_external_stdout_target's arm).
                } else if self.has_output_fd_target(&target) {
                    process.stdout(self.open_output_fd_append(&target)?.into_stdio());
                } else if let Some(source) = self.writeless_dup_source(&target) {
                    // rubash#3941: append form of the write-less dup
                    // arm in apply_external_stdout_target.
                    return Err(Self::bad_fd_dup_error(source));
                } else if redirect_target_fd(&target).is_none() {
                    // rubash#3875: adopt the gate's one open for this
                    // entry when the plan declined and the gate
                    // recorded one; the classified append open below
                    // (rubash#1964) stays for unrecorded entries.
                    let position = self.output_entry_position(cmd, 1, &target);
                    let file = match self.take_preopened_stdio_file(&mut preopened, position) {
                        Some(file) => file,
                        None => self
                            .open_append_target_for(Some(redirect), &target)
                            .map_err(|e| crate::posix_errors::path_error(&target, e))?,
                    };
                    process.stdout(file.into_stdio());
                }
                redirected = true;
            }
        }

        if !redirected {
            if self.fd_table.has_entry(1) && !self.fd_table.is_open_for_write(1) {
                process.stdout(Stdio::null());
            } else if matches!(
                self.fd_table.write_endpoint(1),
                Some(FdWriteEndpoint::Stderr)
            ) {
                process.stdout(Stdio::piped());
                self.external_stdio_piped_fallback = true;
            } else if let Some(FdWriteEndpoint::File(file_fd)) = self.fd_table.write_endpoint(1) {
                let file = file_fd.duplicate_redirect_file()?;
                process.stdout(file.into_stdio());
            } else if self.stdout_capture.is_some()
                || crate::executor::shell_options::stdout_capture_active()
            {
                // The thread-local capture covers builtin pipeline stages
                // (execute_builtin_pipeline_stage): a builtin that spawns an
                // external command transitively (`command find`, `eval
                // "find ..."`, `env find`) must pipe that child's stdout into
                // the stage capture instead of inheriting the process
                // stdout, where it would leak past the downstream pipe
                // element (unixwin/niubash#93).
                process.stdout(Stdio::piped());
                self.external_stdio_piped_fallback = true;
            }
        }

        Ok(())
    }

    /// rubash#2385: realize a complementary-end target for an
    /// external child — the target is a PATH spelling naming a pipe
    /// READ end, so no branch of the callers' chains fires (the
    /// source has no write endpoint to dup, no file to reopen) and
    /// without this arm the child silently inherits the real
    /// stdout/stderr (the #2285 disease, complementary class).
    /// A kernel-pipe complementary end is a real file description:
    /// the child holds a dup of it and writes the pipe itself. An
    /// in-memory channel cannot cross the spawn boundary, so the
    /// child writes a capture pipe and the post-external routing
    /// walk appends the drained bytes to the queue (the
    /// piped-fallback transport). Returns true when it set the
    /// process's stdio.
    fn apply_external_complementary_target(
        &mut self,
        process: &mut Command,
        target: &str,
        stderr: bool,
    ) -> Result<bool, ExecuteError> {
        let Some(source) = dev_stdio_redirect_fd(target) else {
            return Ok(false);
        };
        if self.fd_table.output_endpoint(source).is_some() {
            return Ok(false);
        }
        let Some(endpoint) = self.fd_alias_complementary_write_endpoint(source) else {
            return Ok(false);
        };
        match endpoint {
            FdWriteEndpoint::File(file_fd) => {
                let file = file_fd.duplicate_redirect_file()?;
                if stderr {
                    process.stderr(file.into_stdio());
                } else {
                    process.stdout(file.into_stdio());
                }
            }
            FdWriteEndpoint::PipeChannel(_) => {
                if stderr {
                    process.stderr(Stdio::piped());
                } else {
                    process.stdout(Stdio::piped());
                }
                self.external_stdio_piped_fallback = true;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// rubash#3941: an output dup target (`>&N` / `N>&M`, plain or
    /// append form) whose source slot is OPEN but has no write
    /// endpoint — a read-only description, e.g. an inherited
    /// input-only slot or a procsub body's plan-restored fd. The
    /// stdio planner declines the shape (its dup resolution finds
    /// no write slot) and the legacy chains below have no arm for
    /// it either: they fell through with the child's stdio
    /// untouched, so the child silently inherited the ambient
    /// stream and a procsub body's bytes leaked onto the shell's
    /// stdout instead of failing EBADF. The routing walk models
    /// the same source as write-less and fails the redirect
    /// (redirection.rs `ListBound::ReadOnly`); mirror that verdict
    /// here: the redirect fails and the command does not run. A
    /// source the table does not hold open at all returns None and
    /// keeps the existing missing-fd handling; a closed source is
    /// claimed by the closed-target arms.
    fn writeless_dup_source(&self, target: &str) -> Option<u32> {
        let source = redirect_target_fd(target)?;
        if self.fd_table.is_closed(source) || self.fd_table.output_endpoint(source).is_some() {
            return None;
        }
        self.fd_table.entries.get(&source).map(|_| source)
    }

    /// The bad-fd redirect failure for a write-less dup source, in
    /// the shape the input side established for its mirror case
    /// (external_setup.rs, rubash#3792): the executor renders it
    /// with the command's diagnostic envelope and the command
    /// never spawns.
    fn bad_fd_dup_error(source: u32) -> ExecuteError {
        io::Error::other(format!("{source}: Bad file descriptor")).into()
    }

    /// rubash#3372: `redirect` is the node being applied — the create
    /// arm below resolves its byte spelling through the node's own
    /// record, never the folded-string record a sibling redirect may
    /// own (e.g. `true >"$b" 2>"$a"` created the raw-byte file for
    /// the genuine leg).
    fn apply_external_stdout_target(
        &mut self,
        cmd: &CommandNode,
        process: &mut Command,
        target: &str,
        clobber: bool,
        redirect: Option<&crate::parser::Redirect>,
        mut preopened: Option<
            &mut std::collections::HashMap<usize, std::rc::Rc<crate::executor::fd_table::FileFd>>,
        >,
    ) -> Result<(), ExecuteError> {
        if is_closed_redirect_target(target) {
            process.stdout(Stdio::null());
        } else if redirect_target_fd(target) == Some(2)
            || self.output_fd_redirects_to_stderr(target)
            || self.dup_source_bound_by_own_list(cmd, 1, target)
        {
            process.stdout(Stdio::piped());
            self.external_stdio_piped_fallback = true;
        } else if self.output_fd_redirects_to_stdout(target) {
            // rubash#4529: pipe when a capture is active so the parent routes
            // stdout by the target fd's stdout_alias_generation instead of
            // letting the child inherit process stdout.
            if self.stdout_capture.is_some()
                || crate::executor::shell_options::stdout_capture_active()
            {
                process.stdout(Stdio::piped());
                self.external_stdio_piped_fallback = true;
            }
        } else if let Some(opened) = self.open_alias_spelling_fresh_output_positional(
            cmd,
            self.output_entry_position(cmd, 1, target),
            target,
            false,
            clobber,
        ) {
            // rubash#2285: fd-alias PATH spelling resolving to a
            // regular file — fresh open (see the stdio plan's alias
            // arm); a read-bound source has no write endpoint, so
            // without this arm no branch fired and the child
            // inherited the real stdout.
            process.stdout(opened?.into_stdio());
        } else if self.apply_external_complementary_target(process, target, false)? {
            // rubash#2385: the spelling names a pipe read end — the
            // child writes the pipe's other end (see the helper).
        } else if self.has_output_fd_target(target) {
            process.stdout(self.open_output_fd_append(target)?.into_stdio());
        } else if let Some(source) = self.writeless_dup_source(target) {
            // rubash#3941: write-less dup source — fail the redirect
            // instead of leaving the child on the ambient stdout.
            return Err(Self::bad_fd_dup_error(source));
        } else if redirect_target_fd(target).is_none() {
            // rubash#3875: adopt the gate's one open for this entry
            // when the plan declined and the gate recorded one; the
            // by-path create stays for unrecorded entries.
            let position = self.output_entry_position(cmd, 1, target);
            let file = match self.take_preopened_stdio_file(&mut preopened, position) {
                Some(file) => file,
                None => self.create_redirect_output_for(redirect, target, clobber)?,
            };
            process.stdout(file.into_stdio());
        }
        Ok(())
    }

    pub(super) fn apply_external_stderr_redirect(
        &mut self,
        cmd: &CommandNode,
        process: &mut Command,
        mut preopened: Option<
            &mut std::collections::HashMap<usize, std::rc::Rc<crate::executor::fd_table::FileFd>>,
        >,
    ) -> Result<(), ExecuteError> {
        let mut redirected = false;
        if let Some(ref redirect) = cmd.redirect_err {
            let target = self.expand_redirect_target(redirect);
            if let Some(fd) = redirect_target_fd(&target) {
                if self.apply_external_coproc_output(process, fd, false)? {
                    redirected = true;
                }
            }
            if redirected {
                return Ok(());
            }
            if is_closed_redirect_target(&target) {
                process.stderr(Stdio::null());
            } else if redirect_target_fd(&target) == Some(1)
                || self.output_fd_redirects_to_stdout(&target)
                || self.dup_source_bound_by_own_list(cmd, 2, &target)
            {
                process.stderr(Stdio::piped());
                self.external_stdio_piped_fallback = true;
            } else if self.output_fd_redirects_to_stderr(&target) {
            } else if let Some(opened) = self.open_alias_spelling_fresh_output_positional(
                cmd,
                self.output_entry_position(cmd, 2, &target),
                &target,
                false,
                redirect.clobber,
            ) {
                // rubash#2285: fd-2 form of the alias arm in
                // apply_external_stdout_target.
                process.stderr(opened?.into_stdio());
            } else if self.apply_external_complementary_target(process, &target, true)? {
                // rubash#2385: complementary-end target, fd-2 form.
            } else if self.has_output_fd_target(&target) {
                process.stderr(self.open_output_fd_append(&target)?.into_stdio());
            } else if let Some(source) = self.writeless_dup_source(&target) {
                // rubash#3941: fd-2 form of the write-less dup arm in
                // apply_external_stdout_target.
                return Err(Self::bad_fd_dup_error(source));
            } else if redirect_target_fd(&target).is_none() {
                // rubash#3875: adopt the gate's one open for this
                // entry when the plan declined and the gate recorded
                // one; the by-path create stays for unrecorded
                // entries.
                let position = self.output_entry_position(cmd, 2, &target);
                let file = match self.take_preopened_stdio_file(&mut preopened, position) {
                    Some(file) => file,
                    None => {
                        self.create_redirect_output_for(Some(redirect), &target, redirect.clobber)?
                    }
                };
                process.stderr(file.into_stdio());
            }
            redirected = true;
        }

        if let Some(ref redirect) = cmd.redirect_err_append {
            // Injected group redirect already bound on fd 2: fall through to
            // the fd-table dup below so the child inherits the group's shared
            // open file description.
            if !self.injected_redirect_fd_is_bound(redirect, 2) {
                let target = self.expand_redirect_target(redirect);
                if let Some(fd) = redirect_target_fd(&target) {
                    if self.apply_external_coproc_output(process, fd, false)? {
                        redirected = true;
                    }
                }
                if redirected {
                    return Ok(());
                }
                if is_closed_redirect_target(&target) {
                    process.stderr(Stdio::null());
                } else if redirect_target_fd(&target) == Some(1)
                    || self.output_fd_redirects_to_stdout(&target)
                    || self.dup_source_bound_by_own_list(cmd, 2, &target)
                {
                    process.stderr(Stdio::piped());
                    self.external_stdio_piped_fallback = true;
                } else if self.output_fd_redirects_to_stderr(&target) {
                } else if let Some(opened) = self.open_alias_spelling_fresh_output_positional(
                    cmd,
                    self.output_entry_position(cmd, 2, &target),
                    &target,
                    true,
                    true,
                ) {
                    // rubash#2285: append form of the fd-2 alias arm
                    // above.
                    process.stderr(opened?.into_stdio());
                } else if self.apply_external_complementary_target(process, &target, true)? {
                    // rubash#2385: complementary-end target, fd-2
                    // append form.
                } else if self.has_output_fd_target(&target) {
                    process.stderr(self.open_output_fd_append(&target)?.into_stdio());
                } else if let Some(source) = self.writeless_dup_source(&target) {
                    // rubash#3941: append form of the fd-2 write-less
                    // dup arm in apply_external_stdout_target.
                    return Err(Self::bad_fd_dup_error(source));
                } else if redirect_target_fd(&target).is_none() {
                    // rubash#3875: adopt the gate's one open for
                    // this entry when the plan declined and the gate
                    // recorded one; the classified append open
                    // (rubash#1964), the fd-2 twin of the stdout arm
                    // above, stays for unrecorded entries.
                    let position = self.output_entry_position(cmd, 2, &target);
                    let file = match self.take_preopened_stdio_file(&mut preopened, position) {
                        Some(file) => file,
                        None => self
                            .open_append_target_for(Some(redirect), &target)
                            .map_err(|e| crate::posix_errors::path_error(&target, e))?,
                    };
                    process.stderr(file.into_stdio());
                }
                redirected = true;
            }
        }

        if !redirected {
            if self.fd_table.has_entry(2) && !self.fd_table.is_open_for_write(2) {
                process.stderr(Stdio::null());
            } else if matches!(
                self.fd_table.write_endpoint(2),
                Some(FdWriteEndpoint::Stdout)
            ) {
                process.stderr(Stdio::piped());
                self.external_stdio_piped_fallback = true;
            } else if let Some(FdWriteEndpoint::File(file_fd)) = self.fd_table.write_endpoint(2) {
                let file = file_fd.duplicate_redirect_file()?;
                process.stderr(file.into_stdio());
            }
        }

        Ok(())
    }

    pub(super) fn apply_external_coproc_output(
        &mut self,
        process: &mut Command,
        fd: u32,
        stdout: bool,
    ) -> Result<bool, ExecuteError> {
        let Some(FdWriteEndpoint::CoprocStdin { fd: pipe, .. }) = self.fd_table.write_endpoint(fd)
        else {
            return Ok(false);
        };
        let dup = crate::fd::duplicate_handle_inheritable(pipe.handle)
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "coprocess input is closed"))?;
        let writer = crate::fd::handle_to_redirect_file(dup);
        if stdout {
            process.stdout(writer.into_stdio());
        } else {
            process.stderr(writer.into_stdio());
        }
        Ok(true)
    }
}
