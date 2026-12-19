use super::*;

impl Executor {
    /// rubash#1312: measured GNU rule (glibc bash 5.3.20 oracle, script
    /// file under a PTY): with `set -C`, `>` refuses only an existing
    /// REGULAR file — `echo hi >/dev/tty` and `>/dev/null` both succeed.
    /// A raw O_CREAT|O_EXCL open returns EEXIST for Linux device files,
    /// so the refusal must be gated on the target's file type, not on
    /// mere existence. Unix-only gate: the Windows device-name layer
    /// keeps the blanket create_new behavior (see the #519 family).
    #[cfg(unix)]
    pub(in crate::executor) fn noclobber_target_is_device_like(path: &std::path::Path) -> bool {
        std::fs::metadata(path)
            .map(|m| !m.is_file())
            .unwrap_or(false)
    }

    #[cfg(not(unix))]
    pub(in crate::executor) fn noclobber_target_is_device_like(_path: &std::path::Path) -> bool {
        false
    }

    /// G-02: absolutize a host path against the session cwd.
    /// `shell_path_to_windows` deliberately keeps relative spellings
    /// relative; every open performed by the session itself must anchor
    /// them at `ShellState.cwd`, never at the process cwd.
    ///
    /// The empty path is the one exception: it names nothing, and
    /// joining it onto the cwd would resolve it to the cwd directory
    /// itself — the niubash#1243 misresolution (`rm -rf ""` emptied
    /// the cwd through the emulated coreutils funnel). It passes
    /// through unchanged, so every open/stat of it fails ENOENT,
    /// exactly the kernel's answer for "".
    pub(in crate::executor) fn session_path(&self, path: std::path::PathBuf) -> std::path::PathBuf {
        if path.is_absolute() || path.as_os_str().is_empty() {
            path
        } else {
            self.shell_state.cwd.join(path)
        }
    }

    /// The filesystem path for an expanded redirect target. When the
    /// target's expansion carried raw-byte transport, its byte
    /// spelling was recorded at expansion time
    /// (`redirect_target_transport_spellings`): GNU redir.c:298 opens
    /// the name bytes verbatim, so a folded U+009C must reach the disk
    /// as 0x9C, not re-encoded as UTF-8 C2 9C — while a genuine char
    /// in the same name keeps its UTF-8 bytes, which only the
    /// pre-fold spelling knows (rubash#3218). Any target without a
    /// recorded spelling takes the existing shell-name funnel
    /// unchanged, so a genuine non-ASCII name keeps its UTF-8 bytes.
    /// (rubash#3104 p23, rubash#3218)
    pub(in crate::executor) fn redirect_target_filesystem_path(
        &self,
        target: &str,
    ) -> std::path::PathBuf {
        self.redirect_target_filesystem_path_with_intent(
            target,
            crate::executor::path::ShellPathIntent::Read,
        )
    }

    /// Write-intent form of [`Self::redirect_target_filesystem_path`]
    /// for output/creation target resolution: the /etc machine-layer
    /// fallback never applies, so the target lands on the user layer
    /// (niubash#1144).
    pub(in crate::executor) fn redirect_target_filesystem_path_for_write(
        &self,
        target: &str,
    ) -> std::path::PathBuf {
        self.redirect_target_filesystem_path_with_intent(
            target,
            crate::executor::path::ShellPathIntent::Write,
        )
    }

    fn redirect_target_filesystem_path_with_intent(
        &self,
        target: &str,
        intent: crate::executor::path::ShellPathIntent,
    ) -> std::path::PathBuf {
        let normalized = crate::executor::path::shell_path_to_windows_with_intent(
            target,
            &self.shell_state.env_vars,
            intent,
        );
        let spelling = self
            .redirect_target_transport_spellings
            .borrow()
            .get(target)
            .cloned();
        match spelling {
            Some(spelling) => Self::transport_spelling_path(&spelling, &normalized),
            None => normalized,
        }
    }

    /// Node-aware form of [`Self::redirect_target_filesystem_path`]:
    /// the redirect walks hold the node, and two redirects in one
    /// command can fold to the same string with different transport
    /// verdicts — both expansions are recorded before either open
    /// runs — so the node's own recorded spelling is authoritative:
    /// present, it decides; absent, the target takes the plain funnel
    /// and NEVER the string-keyed record, which may belong to a
    /// different redirect that folded to the same string
    /// (rubash#3218 face 2). (rubash#3218)
    pub(in crate::executor) fn redirect_target_filesystem_path_for(
        &self,
        redirect: &crate::parser::Redirect,
        target: &str,
    ) -> std::path::PathBuf {
        let key = Self::redirect_target_memo_key(redirect);
        let spelling = self
            .redirect_target_node_spellings
            .borrow()
            .get(&key)
            .cloned();
        // Only a plain input redirect resolves with read intent;
        // every other kind (output, append, clobber, combined, and
        // <> — which creates) names a write target and must land on
        // the user layer, never in the machine layer (niubash#1144).
        let intent = if redirect.kind == crate::parser::RedirectKind::Input {
            crate::executor::path::ShellPathIntent::Read
        } else {
            crate::executor::path::ShellPathIntent::Write
        };
        let normalized = crate::executor::path::shell_path_to_windows_with_intent(
            target,
            &self.shell_state.env_vars,
            intent,
        );
        match spelling {
            Some(spelling) => Self::transport_spelling_path(&spelling, &normalized),
            None => normalized,
        }
    }

    /// The path for a recorded transport spelling: on unix the
    /// spelling IS the name's byte sequence (GNU redir.c:298 opens
    /// the bytes verbatim); elsewhere the folded-name conversion
    /// stands in, as it did before spellings were recorded.
    fn transport_spelling_path(
        spelling: &[u8],
        #[cfg_attr(unix, allow(unused_variables))] normalized: &std::path::Path,
    ) -> std::path::PathBuf {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            std::path::PathBuf::from(std::ffi::OsStr::from_bytes(spelling))
        }
        #[cfg(not(unix))]
        {
            let _ = spelling;
            crate::executor::path::path_buf_from_folded_name(&normalized.to_string_lossy())
        }
    }

    pub(in crate::executor) fn create_redirect_output(
        &self,
        target: &str,
        clobber: bool,
    ) -> io::Result<crate::fd::RedirectFile> {
        self.create_redirect_output_for(None, target, clobber)
    }

    /// [`Self::create_redirect_output`] with the redirect node, so a
    /// recorded transport spelling is resolved per-node
    /// (rubash#3218).
    pub(in crate::executor) fn create_redirect_output_for(
        &self,
        redirect: Option<&crate::parser::Redirect>,
        target: &str,
        clobber: bool,
    ) -> io::Result<crate::fd::RedirectFile> {
        // rubash#1026: /dev/tcp|udp targets connect a socket (see
        // open_net_redirect); noclobber has no meaning for them.
        if crate::special_paths::is_net_redirect_target(target) {
            return self.open_net_redirect(target);
        }
        if is_null_device(target) {
            return OpenOptions::new()
                .write(true)
                .open(shell_path_to_windows(
                    "/dev/null",
                    &self.shell_state.env_vars,
                ))
                .map(crate::fd::RedirectFile::from)
                .map_err(|e| crate::posix_errors::path_error(target, e));
        }
        // rubash#1898: /dev/zero discards writes exactly like the
        // null device; opens route to the same sink. The entropy
        // devices discard writes the same way (niubash#758: into the
        // pool on Linux — observably a sink).
        if crate::special_paths::is_zero_device(target)
            || crate::special_paths::is_random_device(target)
        {
            return OpenOptions::new()
                .write(true)
                .open(shell_path_to_windows(
                    "/dev/null",
                    &self.shell_state.env_vars,
                ))
                .map(crate::fd::RedirectFile::from);
        }
        // rubash#4470: `> /dev/tty` with no controlling terminal fails
        // ENXIO (`No such device or address`, GNU open("/dev/tty")) —
        // the CON mapping must not bind, or the write silently succeeds
        // into whatever console the process happens to reach (observed
        // as bytes landing on the captured stdout, rc=0). On Unix the
        // gate is always open and the kernel answers the native open.
        if crate::special_paths::is_controlling_terminal_device(target)
            && crate::fd::controlling_terminal_missing()
        {
            return Err(crate::posix_errors::path_error(target, enxio_error()));
        }
        // rubash#1898: /dev/full ACCEPTS the open — GNU fails only
        // the write (ENOSPC). The direct builtin faces route their
        // flush through OutputTarget::FullDevice, which owns the
        // write-error shape; the File returned here serves the
        // probe/bind/external contracts that need the open itself
        // to succeed. rubash#3985: where the platform has the
        // device, that File IS the device (full_device_open) and
        // its writes fail ENOSPC like GNU's; the absorbed-writes
        // sink remains only where no device backs the spelling.
        if crate::special_paths::is_full_device(target) {
            return Self::full_device_open(false, false).map(crate::fd::RedirectFile::from);
        }
        // rubash#1935: synthetic /proc content has no filesystem file
        // behind the mapped path — without this step `> /proc/...`
        // either failed ENOENT or created a phantom enclave file at
        // the literal path. Ask the entry's write class instead: the
        // 0444 class refuses the open EACCES; the 0644 class accepts
        // it and the writes are absorbed (see
        // synthetic_proc_write_sink).
        if let Some(allowed) = crate::special_paths::synthetic_proc_write_allowed(target) {
            if !allowed {
                return Err(crate::posix_errors::path_error(
                    target,
                    io::Error::new(io::ErrorKind::PermissionDenied, "Permission denied"),
                ));
            }
            return Self::synthetic_proc_write_sink(false).map(crate::fd::RedirectFile::from);
        }
        // rubash#1963: an fd-alias spelling is an open of fd N's
        // open file description (redir.c redir_open over the /dev/fd
        // layer), never a filesystem create at the mapped literal
        // path — the literal create made a phantom enclave file for
        // a spelling GNU fails ENOENT when the fd is closed. Closed
        // alias: ENOENT, pre-shaped like the synthetic arm above
        // (this function's callers render the io message verbatim).
        // Open alias: resolve through the endpoint like the append
        // face (open_append_target's FdAlias arm); endpoint shapes
        // that cannot take a handle dup fall back to the null sink —
        // the routing walk owns exact delivery for fds 1/2 through
        // its dup shortcut, and this function's contract is the
        // open itself.
        if let Some(fd) = crate::special_paths::fd_alias_target(target) {
            if !super::redirection::dup_source_fd_open(
                &self.fd_table,
                fd,
                &std::collections::HashMap::new(),
            ) {
                return Err(crate::posix_errors::path_error(
                    target,
                    io::Error::new(io::ErrorKind::NotFound, "No such file or directory"),
                ));
            }
            return match self.open_output_fd_append(target) {
                Ok(file) => Ok(file),
                Err(error) if error.kind() == io::ErrorKind::Unsupported => OpenOptions::new()
                    .write(true)
                    .open(shell_path_to_windows(
                        "/dev/null",
                        &self.shell_state.env_vars,
                    ))
                    .map(crate::fd::RedirectFile::from),
                Err(error) => Err(error),
            };
        }
        let target = self.redirect_output_path_target(target);
        let fs_path = match redirect {
            Some(redirect) => self.redirect_target_filesystem_path_for(redirect, &target),
            None => self.redirect_target_filesystem_path_for_write(&target),
        };
        let path = self.session_path(fs_path.clone());
        if !clobber
            && self.shell_state.env_vars.shell_option_enabled("noclobber")
            && !Self::noclobber_target_is_device_like(&path)
        {
            // rubash#3268: the noclobber create is a shell-process
            // redirect open — same anchor rule as the input face for
            // a relative operand (O_EXCL carries the clobber verdict
            // out of the inode walk itself).
            #[cfg(unix)]
            {
                let fs_operand = fs_path.clone();
                if fs_operand.is_relative() {
                    if let Some(result) = self.open_via_cwd_anchor(
                        &fs_operand,
                        libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL,
                        0o666,
                    ) {
                        return result.map(crate::fd::RedirectFile::from).map_err(|e| {
                            if e.kind() == io::ErrorKind::AlreadyExists {
                                io::Error::new(
                                    io::ErrorKind::AlreadyExists,
                                    format!("{target}: cannot overwrite existing file"),
                                )
                            } else {
                                e
                            }
                        });
                    }
                }
            }
            // GNU wording (bash builtins/common.c): "<target>: cannot
            // overwrite existing file"; the redirect machinery prints the
            // payload after its script/line prefix.
            return OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
                .map(crate::fd::RedirectFile::from)
                .map_err(|e| {
                    if e.kind() == io::ErrorKind::AlreadyExists {
                        io::Error::new(
                            io::ErrorKind::AlreadyExists,
                            format!("{target}: cannot overwrite existing file"),
                        )
                    } else {
                        e
                    }
                });
        }
        #[cfg(windows)]
        if crate::winuxcmd_fifo::path_is_winuxcmd_fifo(&path) {
            // rubash#1903: a WinuxCmd fifo marker is not a file to
            // create/truncate — the open is the write side of the
            // named-pipe rendezvous. The noclobber refusal above has
            // already had its say (GNU refuses to clobber any existing
            // target, fifos included); reaching here means the open is
            // wanted, and it blocks until a reader arrives, like GNU's
            // O_WRONLY fifo open (redir.c redir_open).
            return crate::winuxcmd_fifo::open_winuxcmd_fifo_write(&path, &|| {
                crate::winuxcmd_fifo::fifo_wait_interrupted(&self.shell_state.env_vars)
            })
            .map(crate::fd::RedirectFile::from)
            .map_err(|e| crate::posix_errors::path_error(&target, e));
        }
        if crate::executor::execution_misc::is_dos_device_path(&path) {
            // niubash#519 family: GNU redir_open's single open() succeeds
            // on a character device because O_TRUNC is a no-op there; the
            // Windows adaptation must not let File::create's
            // truncate-bearing open shape fail the redirect on hosts
            // that reject it for device objects. A DOS device target
            // takes the same plain write open as the append arm
            // (open_redirect_append).
            return OpenOptions::new()
                .write(true)
                .open(path)
                .map(crate::fd::RedirectFile::from)
                .map_err(|e| crate::posix_errors::path_error(&target, e));
        }
        // rubash#3268/#3286: the plain create is a shell-process
        // redirect open — same anchor rule as the input face for a
        // relative operand. This is the BIND open (GNU's single open,
        // redir.c do_redirection_internal): an existing FIFO takes
        // the anchor O_WRONLY openat here, blocking for the reader
        // exactly like GNU's open — O_TRUNC is a no-op on a fifo.
        // The FIFO carve-out lives only in the PROBE faces
        // (probe_output_redirect, the prepared phase, the #1868
        // validation walk), which classify through the anchor's
        // fstatat and validate by faccessat instead of opening
        // (rubash#1820: a probe open would consume the bind's
        // rendezvous).
        #[cfg(unix)]
        {
            let fs_operand = fs_path.clone();
            if fs_operand.is_relative() {
                if let Some(result) = self.open_via_cwd_anchor(
                    &fs_operand,
                    libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC,
                    0o666,
                ) {
                    return result
                        .map(crate::fd::RedirectFile::from)
                        .map_err(|e| crate::posix_errors::path_error(&target, e));
                }
            }
        }
        File::create(path)
            .map(crate::fd::RedirectFile::from)
            .map_err(|e| crate::posix_errors::path_error(&target, e))
    }

    /// [`Self::create_redirect_output_prepared`] with the redirect
    /// node, so the create resolves a recorded transport spelling
    /// per-node (rubash#3218).
    pub(in crate::executor) fn create_redirect_output_prepared_for(
        &self,
        redirect: Option<&crate::parser::Redirect>,
        target: &str,
        clobber: bool,
    ) -> io::Result<crate::fd::RedirectFile> {
        match self.create_redirect_output_prepared_open_for(redirect, target, clobber)? {
            Some(file) => Ok(file),
            // The carve-out stand-ins are all inert — every caller of
            // this wrapper drops the File — so one platform null file
            // serves them all.
            None => Self::inert_prepared_stand_in(),
        }
    }

    /// rubash#3828: the retained twin of
    /// [`Self::create_redirect_output_prepared_for`] — same carve-outs
    /// and the same single create, but answers `Some(File)` with the
    /// REAL opened file so a prepare-phase caller can carry it into
    /// the bind walk (`pending_preopened_redirects`) instead of the
    /// bind re-opening the path. `None` marks the net/FIFO carve-outs,
    /// whose bind performs GNU's single open itself.
    pub(in crate::executor) fn create_redirect_output_prepared_open_for(
        &self,
        redirect: Option<&crate::parser::Redirect>,
        target: &str,
        clobber: bool,
    ) -> io::Result<Option<crate::fd::RedirectFile>> {
        // rubash#1967: on a net target the prepare phase's connect is
        // the same phantom as the FIFO's prepare open below — dropped
        // unused while the bind phase connects again. Validate by
        // resolution; the bind performs GNU's single open.
        if crate::special_paths::is_net_redirect_target(target) {
            self.validate_net_redirect_target(target)
                .map_err(|e| crate::posix_errors::path_error(target, e))?;
            return Ok(None);
        }
        // rubash#1820: on a FIFO the prepare phase's create is a
        // semantic no-op (O_TRUNC/O_CREAT do nothing to a fifo) whose
        // blocking open consumes the rendezvous pairing the bind phase
        // (open_compound_output_redirects) then waits for in vain.
        // Skip the physical open — the bind performs GNU's single
        // open — after the same write-access validation the create's
        // failure would have surfaced. rubash#1903: a WinuxCmd marker
        // is a FIFO for this rule on Windows, with the marker probe
        // standing in for access(2).
        #[cfg(any(unix, windows))]
        {
            let output_target = self.redirect_output_path_target(target);
            // rubash#3372: the FIFO stat resolves the node's own
            // recorded transport spelling, like the create open below
            // (create_redirect_output_for) — a same-string sibling
            // must not steer this entry onto the wrong file.
            let path = self.session_path(match redirect {
                Some(redirect) => {
                    self.redirect_target_filesystem_path_for(redirect, &output_target)
                }
                None => crate::executor::path::shell_path_to_windows_for_write(
                    &output_target,
                    &self.shell_state.env_vars,
                ),
            });
            if redirect_path_is_fifo(&path) {
                if let Some(error) = redirect_fifo_access_error(&path, true) {
                    return Err(crate::posix_errors::path_error(target, error));
                }
                return Ok(None);
            }
        }
        // rubash#3286: the joined-path FIFO check above misses
        // from a deleted cwd (the joined spelling is dead by
        // construction) — the anchor faccessat stands in for the
        // joined-path access check; the bind performs GNU's single
        // open.
        if let Some(verdict) = crate::executor::shell_options::output_fifo_validation_via_anchor(
            self, redirect, target,
        ) {
            verdict.map_err(|e| crate::posix_errors::path_error(target, e))?;
            return Ok(None);
        }
        let file = self.create_redirect_output_for(redirect, target, clobber)?;
        if !clobber && self.shell_state.env_vars.shell_option_enabled("noclobber") {
            self.noclobber_prepared_targets
                .borrow_mut()
                .insert(target.to_string());
        }
        Ok(Some(file))
    }

    /// The inert File the prepared-phase carve-outs (net / FIFO)
    /// substitute for a real open — every caller drops it, so one
    /// platform null device serves all of them.
    fn inert_prepared_stand_in() -> io::Result<crate::fd::RedirectFile> {
        #[cfg(windows)]
        {
            File::open("NUL").map(crate::fd::RedirectFile::from)
        }
        #[cfg(not(windows))]
        {
            File::open("/dev/null").map(crate::fd::RedirectFile::from)
        }
    }

    /// Consume a prepare-phase noclobber record (rubash#1025): true when
    /// `target` was already created by the current compound's prepare
    /// phase, so the bind phase must not run the O_EXCL open again.
    pub(in crate::executor) fn take_noclobber_prepared_target(&self, target: &str) -> bool {
        self.noclobber_prepared_targets.borrow_mut().remove(target)
    }

    /// rubash#3828: record the File an earlier redirect walk already
    /// opened for `cmd.redirects[position]` so the bind walk adopts it
    /// instead of opening the path a second time (GNU do_redirections
    /// opens each entry once — redir.c do_redirection_internal /
    /// redir_open). `target` is the walk's expanded target word; a
    /// consumer adopts only on an exact match.
    pub(in crate::executor) fn store_pending_preopened(
        &self,
        position: usize,
        target: &str,
        file_fd: std::rc::Rc<crate::executor::fd_table::FileFd>,
    ) {
        self.pending_preopened_redirects.borrow_mut().insert(
            position,
            (target.to_string(), file_fd, self.preopened_generation.get()),
        );
    }

    /// rubash#3828: carry a compound prepare phase's opened File into
    /// `pending_preopened_redirects` for the bind walk
    /// (`open_compound_output_redirects_in`), keyed by the mirror
    /// redirect's `cmd.redirects` position. Plain filesystem targets
    /// only — the carve-out classes keep their own bind opens.
    pub(in crate::executor) fn retain_prepared_output_file(
        &self,
        cmd: &crate::parser::CommandNode,
        redirect: &crate::parser::Redirect,
        target: &str,
        file: crate::fd::RedirectFile,
    ) {
        if !matches!(
            crate::special_paths::classify_special_path(target),
            crate::special_paths::SpecialPathClass::Filesystem
        ) {
            return;
        }
        let path = self.session_path(crate::executor::path::shell_path_to_windows_for_write(
            &self.redirect_output_path_target(target),
            &self.shell_state.env_vars,
        ));
        let file_fd = crate::executor::fd_table::FileFd::from_redirect_file(file, path);
        let position = self.redirect_list_position(cmd, redirect);
        self.store_pending_preopened(position, target, file_fd);
    }

    /// Consume a pending preopened handle for `position` when its
    /// recorded target matches `target` exactly. A mismatch drops the
    /// stale entry and reports None, so a leftover from an earlier
    /// command can never bind the wrong file.
    pub(in crate::executor) fn take_pending_preopened(
        &self,
        position: usize,
        target: &str,
    ) -> Option<std::rc::Rc<crate::executor::fd_table::FileFd>> {
        let result = match self
            .pending_preopened_redirects
            .borrow_mut()
            .remove(&position)
        {
            Some((recorded, file_fd, _)) if recorded == target => Some(file_fd),
            _ => None,
        };
        result
    }

    /// rubash#3875: advance the pending channel's scoping generation
    /// (see Executor::preopened_generation). Called once per command
    /// dispatch and once per pipeline element routing: handles the
    /// SAME command's earlier walks parked stay adoptable across its
    /// reject gate, and the gate retires everything older.
    pub(in crate::executor) fn advance_preopened_generation(&self) {
        self.preopened_generation
            .set(self.preopened_generation.get().wrapping_add(1));
    }

    /// rubash#4131: retire every pending preopened handle stamped with
    /// `generation` or a later one. execute_command calls this at its
    /// end-of-command boundary for the generation its own dispatch
    /// opened: a handle this command's walks parked that no bind walk
    /// adopted has no further consumer — GNU closes a command's
    /// redirections when the command returns (execute_cmd.c:5606/5693
    /// undo_partial_redirects around the dispatch) — and leaving it
    /// parked keeps the target open into the NEXT command's execution,
    /// so a following pipeline's children spawn while the shell still
    /// holds the file write-open (the reject gate only retires it at
    /// that next command's admission, which is already too late).
    /// Handles stamped by earlier generations are not this command's
    /// to retire: pipeline-stage transfers re-stamp their entries into
    /// the stage subshell under its own older generation, and the
    /// reject gate remains those entries' retirement path.
    pub(in crate::executor) fn retire_preopened_from_generation(&self, generation: u64) {
        self.pending_preopened_redirects
            .borrow_mut()
            .retain(|_, (_, _, parked_generation)| *parked_generation < generation);
    }

    pub(in crate::executor) fn redirect_output_path_target(&self, target: &str) -> String {
        if self.posix_mode_enabled() {
            return target.to_string();
        }

        match pathname_expand_word(
            target,
            &self.shell_state.env_vars,
            &self.shell_state.cwd,
            &self.open_fds(),
        ) {
            PathnameExpansion::Matches(matches) if matches.len() == 1 => matches[0].clone(),
            _ => target.to_string(),
        }
    }

    pub(in crate::executor) fn open_output_fd_append(
        &self,
        target: &str,
    ) -> io::Result<crate::fd::RedirectFile> {
        let fd = redirect_target_fd(target)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "bad file descriptor"))?;
        if self.fd_table.is_closed(fd) {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "bad file descriptor",
            ));
        }
        let endpoint = self
            .fd_table
            .output_endpoint(fd)
            .ok_or_else(|| io::Error::new(io::ErrorKind::Unsupported, "fd is not writable"))?;
        // Handle-backed endpoints duplicate the real kernel object, keeping
        // the shared file offset (POSIX open file description) instead of
        // reopening the path at offset 0.
        if let FdWriteEndpoint::File(file_fd) = endpoint {
            return file_fd.duplicate_redirect_file();
        }
        let path = match endpoint {
            FdWriteEndpoint::ProcessSubstitution { path, .. } => path,
            FdWriteEndpoint::Stdout | FdWriteEndpoint::Stderr => {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "stdio file descriptor",
                ));
            }
            FdWriteEndpoint::CoprocStdin { .. } => {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "coprocess file descriptor",
                ));
            }
            FdWriteEndpoint::FullDevice => {
                // rubash#1898: an append-dup of a /dev/full binding —
                // GNU's open succeeds and its writes fail ENOSPC.
                // rubash#3985: where the platform has the device, a
                // fresh append open of it reproduces that exactly
                // (the device keeps no offset or state); the
                // absorbed sink remains only where no device backs
                // the spelling (the bound write faces themselves
                // carry the exact ENOSPC shape there).
                return Self::full_device_open(true, false).map(crate::fd::RedirectFile::from);
            }
            FdWriteEndpoint::ProcContentWrite => {
                // rubash#2042: an append-dup of a 0644-class synthetic
                // /proc binding — same deep edge, same absorbed sink;
                // the bound write faces carry the exact EINVAL shape.
                return Self::synthetic_proc_write_sink(true).map(crate::fd::RedirectFile::from);
            }
            FdWriteEndpoint::PipeChannel(_) => {
                // rubash#2385: an append-dup of a complementary
                // channel end — no handle reproduces the in-memory
                // queue, so the append lands on the absorbed sink (a
                // deep edge; the bound write faces themselves append
                // to the queue exactly).
                return Self::synthetic_proc_write_sink(true).map(crate::fd::RedirectFile::from);
            }
            FdWriteEndpoint::File(_) => unreachable!("handled above"),
        };
        if is_null_device(&path.to_string_lossy()) {
            return OpenOptions::new()
                .append(true)
                .open(shell_path_to_windows(
                    "/dev/null",
                    &self.shell_state.env_vars,
                ))
                .map(crate::fd::RedirectFile::from);
        }
        OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .map(crate::fd::RedirectFile::from)
    }

    /// The one append opener every face asks (rubash#1964). GNU
    /// redir.c r_appending_to performs ONE open of the word
    /// (redir.c:702 redir_open, O_WRONLY|O_CREAT|O_APPEND) — for a
    /// /dev/tcp word that open IS the connection, for /dev/fd/N it
    /// resolves through the descriptor, for a synthetic /proc entry
    /// it is the entry's write-class open. The append faces used to
    /// raw-open the mapped literal path instead, so a net target was
    /// unreachable through them (the mapped name is not a file) and
    /// an append probe could fail shapes the real open serves — up
    /// to preempting an external command whose own redirect handling
    /// would have connected. Classify first; only plain filesystem
    /// spellings reach the mapped append open. Errors are raw:
    /// callers apply posix_errors::path_error.
    pub(in crate::executor) fn open_append_target(
        &self,
        target: &str,
    ) -> io::Result<crate::fd::RedirectFile> {
        self.open_append_target_for(None, target)
    }

    /// [`Self::open_append_target`] with the redirect node: the
    /// filesystem spelling resolves through the node's own recorded
    /// transport spelling, never a string-keyed record another redirect
    /// folded to the same string may own — the create funnel's rule
    /// (`create_redirect_output_for`, rubash#3218) on the append face
    /// (rubash#3372).
    pub(in crate::executor) fn open_append_target_for(
        &self,
        redirect: Option<&crate::parser::Redirect>,
        target: &str,
    ) -> io::Result<crate::fd::RedirectFile> {
        use crate::special_paths::SpecialPathClass;
        let fs_path = |target: &str| match redirect {
            Some(redirect) => self.redirect_target_filesystem_path_for(redirect, target),
            None => self.redirect_target_filesystem_path_for_write(target),
        };
        match crate::special_paths::classify_special_path(target) {
            SpecialPathClass::NetRedirect => self.open_net_redirect_raw(target),
            SpecialPathClass::NullDevice => OpenOptions::new()
                .append(true)
                .open(shell_path_to_windows(
                    "/dev/null",
                    &self.shell_state.env_vars,
                ))
                .map(crate::fd::RedirectFile::from),
            // rubash#1898: /dev/zero appends discard like the null
            // device; /dev/full appends open the device itself
            // where the platform has it (rubash#3985 — the open
            // succeeds, GNU fails only the write; the direct
            // builtin faces own that shape via OutputTarget).
            SpecialPathClass::ZeroDevice => OpenOptions::new()
                .append(true)
                .open(shell_path_to_windows(
                    "/dev/null",
                    &self.shell_state.env_vars,
                ))
                .map(crate::fd::RedirectFile::from),
            // niubash#758: entropy-device appends discard like the
            // null device — the write side of every random face.
            SpecialPathClass::RandomDevice => OpenOptions::new()
                .append(true)
                .open(shell_path_to_windows(
                    "/dev/null",
                    &self.shell_state.env_vars,
                ))
                .map(crate::fd::RedirectFile::from),
            SpecialPathClass::FullDevice => {
                Self::full_device_open(true, false).map(crate::fd::RedirectFile::from)
            }
            SpecialPathClass::FdAlias(fd) => {
                if !super::redirection::dup_source_fd_open(
                    &self.fd_table,
                    fd,
                    &std::collections::HashMap::new(),
                ) {
                    return Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        "No such file or directory",
                    ));
                }
                // The descriptor is open: the append open resolves
                // through its endpoint. Endpoint shapes that cannot
                // take an append dup (the process stdio family) fall
                // back to the mapped device open, which is the shape
                // those spellings have always taken.
                match self.open_output_fd_append(target) {
                    Ok(file) => Ok(file),
                    Err(error) if error.kind() == io::ErrorKind::Unsupported => {
                        crate::executor::execution_misc::open_redirect_append(
                            &self.session_path(fs_path(target)),
                        )
                        .map(crate::fd::RedirectFile::from)
                    }
                    Err(error) => Err(error),
                }
            }
            SpecialPathClass::SyntheticProc => {
                match crate::special_paths::synthetic_proc_write_allowed(target) {
                    Some(false) => Err(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        "Permission denied",
                    )),
                    Some(true) => {
                        Self::synthetic_proc_write_sink(true).map(crate::fd::RedirectFile::from)
                    }
                    None => crate::executor::execution_misc::open_redirect_append(
                        &self.session_path(fs_path(target)),
                    )
                    .map(crate::fd::RedirectFile::from),
                }
            }
            SpecialPathClass::SyntheticLink => {
                let res = {
                    let (cwd_forms, root_forms) = self.proc_link_forms();
                    crate::special_paths::synthetic_link_target(
                        target,
                        Some(&cwd_forms),
                        Some(&root_forms),
                    )
                };
                match res {
                    Some(link) => crate::executor::execution_misc::open_redirect_append(
                        &std::path::PathBuf::from(&link.native),
                    )
                    .map(crate::fd::RedirectFile::from),
                    None => Err(io::Error::new(
                        io::ErrorKind::NotFound,
                        "No such file or directory",
                    )),
                }
            }
            // rubash#4470: `>> /dev/tty` — no controlling terminal fails
            // ENXIO like the create face's gate above (GNU
            // open("/dev/tty") with no ctty); with one, the CON device
            // takes the plain write open the niubash#519 adaptation gives
            // every stream device (O_APPEND is a no-op there), which is
            // exactly what the filesystem tail below does for the mapped
            // spelling.
            SpecialPathClass::ControllingTerminal => {
                if crate::fd::controlling_terminal_missing() {
                    // Raw, like every arm of this face — the callers
                    // apply posix_errors::path_error once.
                    Err(enxio_error())
                } else {
                    crate::executor::execution_misc::open_redirect_append(
                        &self.session_path(fs_path(target)),
                    )
                    .map(crate::fd::RedirectFile::from)
                }
            }
            SpecialPathClass::Filesystem => {
                // rubash#3268/#3286: the append open is a shell-process
                // redirect open — same anchor rule as the input and
                // create faces for a relative operand. This is the BIND
                // open (see the create face above): an existing FIFO
                // takes the anchor O_WRONLY|O_APPEND openat here and
                // blocks for the reader like GNU's open; the probe
                // faces classify FIFOs by faccessat instead.
                #[cfg(unix)]
                {
                    let fs_operand = fs_path(target);
                    if fs_operand.is_relative() {
                        if let Some(result) = self.open_via_cwd_anchor(
                            &fs_operand,
                            libc::O_WRONLY | libc::O_CREAT | libc::O_APPEND,
                            0o666,
                        ) {
                            return result.map(crate::fd::RedirectFile::from);
                        }
                    }
                }
                crate::executor::execution_misc::open_redirect_append(
                    &self.session_path(fs_path(target)),
                )
                .map(crate::fd::RedirectFile::from)
            }
        }
    }

    pub(in crate::executor) fn write_output_fd_redirect(
        &mut self,
        target: &str,
        output: &[u8],
    ) -> Result<bool, ExecuteError> {
        let Some(fd) = redirect_target_fd(target) else {
            return Ok(false);
        };
        if self.fd_table.is_closed(fd) {
            return Ok(false);
        }
        let Some(endpoint) = self.fd_table.output_endpoint(fd) else {
            return Ok(false);
        };
        match endpoint {
            // Same dup2 open-file-description semantics as write_fd_endpoint:
            // a write to an fd bound to Stdout/Stderr follows the recorded
            // snapshot binding (capture generation / real stdout,
            // rubash#223), or the live capture when the fd is the alias.
            // The `None` record is the REAL process stdout snapshotted at
            // dup time (redir.c:1170) — it must bypass the active capture,
            // not re-resolve through it (rubash#368).
            FdWriteEndpoint::Stdout => match self.fd_table.stdout_alias_generation.get(&fd) {
                Some(Some(generation)) => {
                    let _ = write_stdout_capture_at_generation(output, *generation);
                }
                Some(None) => {
                    write_real_stdout_uncaptured(output)?;
                }
                None => {
                    if stdout_capture_active() {
                        stdout_capture_write_mapped(output)?;
                    } else if let Some(capture) = &mut self.stdout_capture {
                        capture.write_all(output)?;
                        capture_timing_note_field(output, capture.len());
                    } else {
                        write_stdout_bytes(output)?;
                    }
                }
            },
            FdWriteEndpoint::Stderr => {
                crate::fault_injection::maybe_inject_write_fault(Some(fd))?;
                if let Some(capture) = &mut self.stderr_capture {
                    capture.write_all(output)?;
                } else {
                    write_stderr_bytes(output)?;
                }
            }
            FdWriteEndpoint::CoprocStdin { fd, .. } => {
                crate::fd::write_all(fd.handle, output)?;
            }
            FdWriteEndpoint::File(file_fd) => {
                crate::fd::write_all(file_fd.handle, output)?;
            }
            FdWriteEndpoint::PipeChannel(channel) => {
                // rubash#2385: append at the shared queue's tail; the
                // read cursor is the readers' business, never the
                // writer's (GNU's pipe write has no offset either).
                channel.append(output);
            }
            FdWriteEndpoint::FullDevice => {
                // rubash#1898: every write to a /dev/full binding
                // fails ENOSPC; the payload carries the strerror so
                // the sh_chkwrite rendering is exact on every
                // platform (Windows' error table has no ENOSPC).
                return Err(io::Error::other("No space left on device").into());
            }
            FdWriteEndpoint::ProcContentWrite => {
                // rubash#2042: every write to a 0644-class synthetic
                // /proc binding fails EINVAL (procfs content without
                // a write handler), same payload contract.
                return Err(io::Error::other("Invalid argument").into());
            }
            FdWriteEndpoint::ProcessSubstitution { path, .. } => {
                let mut file = OpenOptions::new().create(true).append(true).open(path)?;
                file.write_all(output)?;
            }
        }
        Ok(true)
    }

    pub(in crate::executor) fn output_fd_redirects_to_stdout(&self, target: &str) -> bool {
        redirect_target_fd(target).is_some_and(|fd| {
            matches!(
                self.fd_table.output_endpoint(fd),
                Some(FdWriteEndpoint::Stdout)
            )
        })
    }

    /// GNU redir.c opens `/dev/std*`, `/dev/fd/N` and `/proc/self/fd/N`
    /// through the OS fd-alias layer: the kernel resolves the open() to a
    /// dup of fd N's CURRENT open file description
    /// (execution_misc::dev_stdio_redirect_fd; the input side is
    /// niubash#118) — except for a regular-file target, where the
    /// open is a fresh open of the file itself (rubash#2256; the
    /// resolver arm in the function owns that case). For a built-in
    /// writer this means: an explicit fd-table
    /// binding writes through `write_output_fd_redirect`, and an IMPLICIT
    /// std fd (no entry — the shell's own stdout/stderr) writes to that
    /// channel's default stream. Re-opening the alias as a literal Windows
    /// path instead bound the write to the CONOUT$ console device, which
    /// either bypassed the real — possibly redirected or captured — stream
    /// (output vanished under pipes) or failed outright with Permission
    /// denied (rubash#216: `u > /dev/stderr` with a heredoc `cat` body).
    /// Returns None when the target is not an fd alias (caller opens the
    /// path) or the alias refers to a closed/unbound non-std fd (caller's
    /// literal open reports the failure the way GNU's open() would).
    pub(in crate::executor) fn write_dev_stdio_redirect_output(
        &mut self,
        target: &str,
        output: &[u8],
        append: bool,
        clobber: bool,
    ) -> Option<Result<(), ExecuteError>> {
        let fd = redirect_target_fd(target)?;
        if self.fd_table.is_closed(fd) {
            return None;
        }
        // rubash#2256 (wave 2): when the alias layer resolves the
        // target to a regular file, the redirect is an open() of
        // that file — fresh, with the caller's truncate/append
        // mode — not a write through the aliased descriptor's
        // shared description (which landed the bytes at the
        // source's current offset and never truncated: the W5
        // herestring shape `cat <<<"hello" > /dev/fd/6` with
        // `6<>file` overwrote the seed in place instead of
        // replacing it).
        if let Some(path) = self.fd_alias_reopen_path(fd) {
            return Some(
                self.write_fresh_alias_file_output(&path, target, output, append, clobber),
            );
        }
        if self.fd_table.output_endpoint(fd).is_some() {
            return Some(self.write_output_fd_redirect(target, output).map(|_| ()));
        }
        // rubash#2385: a write-mode spelling open of a pipe READ end
        // attaches to the pipe's other end — the complementary
        // resolver mints the write endpoint the descriptor itself
        // lacks, and the bytes land in the read end's stream.
        if let Some(endpoint) = self.fd_alias_complementary_write_endpoint(fd) {
            return Some(match endpoint {
                FdWriteEndpoint::PipeChannel(channel) => {
                    channel.append(output);
                    Ok(())
                }
                FdWriteEndpoint::File(file_fd) => {
                    crate::fd::write_all(file_fd.handle, output).map_err(ExecuteError::from)
                }
                _ => Ok(()),
            });
        }
        match fd {
            1 => Some(self.write_default_stdout(output)),
            2 => Some(self.write_default_stderr(output)),
            _ => None,
        }
    }

    /// The fresh-open write behind `write_dev_stdio_redirect_output`'s
    /// resolver arm: the alias names a regular file, so the write is
    /// an ordinary open of that file — truncate (with the noclobber
    /// O_EXCL refusal under `set -C`, unless the redirect clobbers)
    /// or append per the caller's redirect arm — and the aliased
    /// descriptor's own offset never moves. Errors carry the alias
    /// spelling, exactly as create_redirect_output shapes them.
    fn write_fresh_alias_file_output(
        &mut self,
        path: &std::path::Path,
        target: &str,
        output: &[u8],
        append: bool,
        clobber: bool,
    ) -> Result<(), ExecuteError> {
        use std::io::Write as _;
        let mut options = OpenOptions::new();
        options.write(true);
        if append {
            options.append(true);
        } else if !clobber
            && self.shell_state.env_vars.shell_option_enabled("noclobber")
            && !Self::noclobber_target_is_device_like(path)
        {
            options.create_new(true);
        } else {
            options.create(true).truncate(true);
        }
        let mut file = options.open(path).map_err(|e| {
            if e.kind() == io::ErrorKind::AlreadyExists {
                io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    format!("{target}: cannot overwrite existing file"),
                )
            } else {
                crate::posix_errors::path_error(target, e)
            }
        })?;
        file.write_all(output)
            .map_err(|e| crate::posix_errors::path_error(target, e))?;
        Ok(())
    }

    /// rubash#2285: the File-returning twin of
    /// [`Self::write_fresh_alias_file_output`]: an output redirect's
    /// alias target resolved to a regular file, so the open is an
    /// ordinary open of that file — truncate (with the noclobber
    /// O_EXCL refusal under `set -C`, unless the redirect clobbers)
    /// or append per the caller's redirect arm — and the aliased
    /// descriptor's own offset never moves. The external faces (the
    /// stdio plan, the legacy stdio arms, the numbered spawn
    /// delivery) need a live handle for the child rather than
    /// buffered bytes. The option ladder mirrors the buffered twin
    /// exactly (the append arm carries no create: the resolved path
    /// names an already-open file). Errors carry the alias spelling,
    /// exactly as create_redirect_output shapes them.
    pub(in crate::executor) fn open_fresh_alias_file(
        &self,
        path: &std::path::Path,
        target: &str,
        append: bool,
        clobber: bool,
    ) -> io::Result<crate::fd::RedirectFile> {
        let mut options = OpenOptions::new();
        options.write(true);
        if append {
            options.append(true);
        } else if !clobber
            && self.shell_state.env_vars.shell_option_enabled("noclobber")
            && !Self::noclobber_target_is_device_like(path)
        {
            options.create_new(true);
        } else {
            options.create(true).truncate(true);
        }
        options
            .open(path)
            .map(crate::fd::RedirectFile::from)
            .map_err(|e| {
                if e.kind() == io::ErrorKind::AlreadyExists {
                    io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        format!("{target}: cannot overwrite existing file"),
                    )
                } else {
                    crate::posix_errors::path_error(target, e)
                }
            })
    }

    /// rubash#2329: the positional form of
    /// `open_alias_spelling_fresh_output` — the file the spelling
    /// opens is the one bound AT THE SPELLING'S LIST POSITION
    /// (redir.c:237 do_redirections), so when the command's own
    /// earlier entries bound the aliased fd the in-list binding
    /// decides; the ambient resolver serves only unbound or
    /// ambient-chained aliases.
    pub(in crate::executor) fn open_alias_spelling_fresh_output_positional(
        &self,
        cmd: &CommandNode,
        position: usize,
        target: &str,
        append: bool,
        clobber: bool,
    ) -> Option<io::Result<crate::fd::RedirectFile>> {
        if redirect_target_is_dup_spelling(target) {
            return None;
        }
        let fd = redirect_target_fd(target)?;
        use crate::executor::external_setup::InListBinding;
        let path = match self.in_list_binding(cmd, position, fd) {
            InListBinding::File(path) => path,
            InListBinding::AmbientOf(source_fd) => self.fd_alias_reopen_path(source_fd)?,
            InListBinding::NotBound => self.fd_alias_reopen_path(fd)?,
            InListBinding::Other | InListBinding::Closed => return None,
        };
        Some(self.open_fresh_alias_file(&path, target, append, clobber))
    }

    pub(in crate::executor) fn output_fd_redirects_to_stderr(&self, target: &str) -> bool {
        redirect_target_fd(target).is_some_and(|fd| {
            matches!(
                self.fd_table.output_endpoint(fd),
                Some(FdWriteEndpoint::Stderr)
            )
        })
    }

    pub(in crate::executor) fn input_fd_redirects_to_process_stdin(&self, target: &str) -> bool {
        redirect_target_fd(target).is_some_and(|fd| {
            matches!(
                self.fd_table
                    .entries
                    .get(&fd)
                    .and_then(|entry| entry.read.as_ref()),
                Some(FdReadEndpoint::InheritedProcessStdin)
            )
        })
    }

    /// Whether a broken pipe met by THIS process is the respawned
    /// fork-child's SIGPIPE death. GNU restores caught signal handlers in
    /// the child but preserves ignored dispositions
    /// (trap.c:1433-1452 reset_or_restore_signal_handlers; process_substitute
    /// calls restore_original_signals at subst.c:6426): a live `trap '' PIPE`
    /// therefore makes the write fail EPIPE instead of killing the child,
    /// while the default disposition dies silently with status 141.
    pub(in crate::executor) fn respawned_child_broken_pipe_dies(&self) -> bool {
        if !crate::executor::init::RESPAWNED_CHILD.load(std::sync::atomic::Ordering::Relaxed) {
            return false;
        }
        // Die only on the default disposition: `get_trap_action`
        // returns None for an untrapped signal and for one reset on
        // the fork boundary (inherited caught traps arrive reset in
        // the transported table). An ignored disposition (Some(""))
        // and a locally installed handler (Some(non-empty)) both keep
        // the failure a per-command write error.
        crate::builtins::trap::get_trap_action(&self.shell_state.env_vars, "SIGPIPE").is_none()
    }

    /// rubash#4445: whether a broken pipe met at an in-process fork
    /// boundary is the forked element's SIGPIPE death rather than a
    /// per-command write failure. The boundary is a fork-copy
    /// executor (`!owns_process_image`: pipeline-stage and comsub
    /// clones) or an emulated-child region on the shared executor
    /// (`emulated_child_depth`). The disposition rule matches the
    /// respawned child above and keys on `get_trap_action`: GNU
    /// resets caught handlers in the forked element, and the reset
    /// bookkeeping (reset_for_subshell_child on clone entry,
    /// mark_inherited_signal_traps_reset at the in-place stage
    /// boundary) makes an inherited caught trap read as None — the
    /// default disposition, which dies. Only dispositions the
    /// element itself holds keep the failure a per-command write
    /// error: an ignored disposition (Some(""), preserved across
    /// the fork) and a locally installed handler (Some(non-empty),
    /// which set_trap un-resets), where GNU surfaces the diagnostic
    /// plus status 1 and dispatches the trap.
    pub(in crate::executor) fn fork_child_broken_pipe_dies(&self) -> bool {
        (!self.owns_process_image || self.emulated_child_depth.get() > 0)
            && crate::builtins::trap::get_trap_action(&self.shell_state.env_vars, "SIGPIPE")
                .is_none()
    }

    pub(in crate::executor) fn write_default_stdout(
        &mut self,
        output: &[u8],
    ) -> Result<(), ExecuteError> {
        // fd 1's bound endpoint decides the destination (dup2 snapshot
        // semantics): the Stdout arm inside write_fd_endpoint resolves to
        // the active capture or raw stdio, and a `1>&2` binding correctly
        // follows fd 2 instead.
        self.write_fd_endpoint(1, output)?;
        Ok(())
    }

    pub(in crate::executor) fn write_default_stderr(
        &mut self,
        output: &[u8],
    ) -> Result<(), ExecuteError> {
        // Same: fd 2 may be bound to Stdout by `2>&1`, so the capture
        // buffers are consulted inside the endpoint arms, not first.
        self.write_fd_endpoint(2, output)?;
        Ok(())
    }

    /// GNU error.c report_error writes diagnostics to fd 2 *as currently
    /// bound by the shell's redirections* — an enclosing subshell/group
    /// redirect or `2>&1` dup2 has already moved fd 2 before the expansion
    /// runs, so `( eval 'bad ${}' ) 2>/dev/null` silences the message.
    /// Expansion diagnostics raised from `&self` deep-expansion methods
    /// cannot use write_fd_endpoint (its capture arms need &mut), so this
    /// mirrors its fd-2 dispatch with interior-immutable writes only: the
    /// fd table's endpoint decides between drop (closed), the bound file,
    /// fd 1's destination (`2>&1`), and the process stderr. Raw `eprintln!`
    /// at those call sites bypassed every enclosing redirect (rubash#167).
    pub(in crate::executor) fn write_diagnostic_fd2(&self, output: &[u8]) {
        // A concurrent-pipeline admission expansion is speculative: GNU's
        // one real element expansion happens later, so diagnostics raised
        // while classifying the stage must not print early or twice.
        if super::pipeline_exec::speculative_expansion_active() {
            return;
        }
        if self.fd_table.is_closed(2) {
            return;
        }
        let Some(endpoint) = self.fd_table.output_endpoint(2) else {
            return;
        };
        let result = match endpoint {
            // fd 2 bound to fd 1's object by `2>&1` carries the same dup2
            // snapshot contract as write_fd_endpoint (redir.c:1170): the
            // recorded capture generation when the dup ran inside a
            // capture, the REAL process stdout when it ran outside one
            // (rubash#368 — `exec 2>&1; v=$(${x?boom})` reports boom on
            // the real stdout, outside the substitution), and only a
            // record-less marker the live capture-first resolution.
            FdWriteEndpoint::Stdout => match self.fd_table.stdout_alias_generation.get(&2) {
                Some(Some(generation)) => write_stdout_capture_at_generation(output, *generation),
                Some(None) => write_real_stdout_uncaptured(output),
                None => write_global_stdout(output),
            },
            FdWriteEndpoint::Stderr => write_stderr_bytes(output),
            // A stderr fd bound to a coprocess input or process-substitution
            // path is not a diagnostics destination; report on the terminal
            // stream like GNU's stderr fallback.
            FdWriteEndpoint::CoprocStdin { .. } | FdWriteEndpoint::ProcessSubstitution { .. } => {
                write_stderr_bytes(output)
            }
            // rubash#1898: fd 2 bound to /dev/full — the diagnostic
            // write fails ENOSPC and is lost, exactly GNU's outcome
            // for a failing builtin_error write.
            FdWriteEndpoint::FullDevice => Ok(()),
            // rubash#2042: fd 2 bound to a 0644-class synthetic /proc
            // entry — the diagnostic write fails EINVAL and is lost,
            // the same GNU outcome for the failing stderr write.
            FdWriteEndpoint::ProcContentWrite => Ok(()),
            // rubash#2385: fd 2 dup'd onto a complementary channel
            // end — the diagnostic appends to the queue like any
            // other write through the endpoint.
            FdWriteEndpoint::PipeChannel(channel) => {
                channel.append(output);
                Ok(())
            }
            FdWriteEndpoint::File(file_fd) => crate::fd::write_all(file_fd.handle, output),
        };
        let _ = result;
    }

    pub(in crate::executor) fn has_output_fd_target(&self, target: &str) -> bool {
        redirect_target_fd(target).is_some_and(|fd| {
            !self.fd_table.is_closed(fd) && self.fd_table.output_endpoint(fd).is_some()
        })
    }

    pub(in crate::executor) fn write_fd_endpoint(
        &mut self,
        fd: u32,
        output: &[u8],
    ) -> Result<(), ExecuteError> {
        if self.fd_table.is_closed(fd) {
            return Ok(());
        }
        let Some(endpoint) = self.fd_table.output_endpoint(fd) else {
            return Ok(());
        };
        match endpoint {
            // GNU dup2 (`2>&1`) copies the open file description: a write to
            // an fd bound to Stdout must land wherever fd 1 currently goes —
            // the active stdout capture/pipe — not the raw process stdout.
            // An fd whose marker was dup'd from fd 1 earlier holds a
            // snapshot: that capture generation's buffer, or the real
            // process stdout when it was bound outside any capture — never
            // a nested capture that later owns fd 1 (rubash#223). The
            // `None` record therefore writes the REAL process stdout
            // directly: routing it through write_stdout_bytes would
            // re-resolve against the active command-substitution capture
            // and swallow bytes that GNU sends outside the substitution
            // (rubash#368: `exec 3>&1; v=$(echo x >&3)` prints x outside).
            FdWriteEndpoint::Stdout => {
                crate::fault_injection::maybe_inject_write_fault(Some(fd))?;
                // niubash#345: while a shell-side pipeline producer's capture
                // frame is active, its fd-1 writes stream into the next
                // stage's OS pipe instead of any in-memory capture. This must
                // win over the thread-local capture the compound-stage
                // boundary installs, or an unbounded `while`/`for` writer
                // would buffer forever. A broken pipe (the downstream consumer
                // exited) surfaces as a SIGPIPE-shaped termination of the
                // producing stage. Nested frames carry `None`, so an inner
                // pipeline's stage bodies keep capturing.
                if fd == 1 {
                    if let Some(stream) = active_capture_stream() {
                        return write_pipeline_stream(stream, output);
                    }
                }
                match self.fd_table.stdout_alias_generation.get(&fd) {
                    Some(Some(generation)) => {
                        let _ = crate::executor::shell_options::write_stdout_capture_at_generation(
                            output,
                            *generation,
                        );
                    }
                    Some(None) => {
                        write_real_stdout_uncaptured(output)?;
                    }
                    None => {
                        if stdout_capture_active() {
                            stdout_capture_write_mapped(output)?;
                        } else if let Some(capture) = &mut self.stdout_capture {
                            // rubash#4445: the field capture obeys the
                            // frame's dead-pipe budget like the
                            // thread-local one.
                            let take = stdout_capture_budget_take(output.len());
                            capture.extend_from_slice(&output[..take]);
                            capture_timing_note_field(&output[..take], capture.len());
                            if take < output.len() {
                                return Err(dead_pipe_error().into());
                            }
                        } else {
                            write_stdout_bytes(output)?;
                        }
                    }
                }
            }
            FdWriteEndpoint::Stderr => {
                crate::fault_injection::maybe_inject_write_fault(Some(fd))?;
                if let Some(capture) = &mut self.stderr_capture {
                    capture.write_all(output)?;
                } else {
                    write_stderr_bytes(output)?;
                }
            }
            FdWriteEndpoint::CoprocStdin { fd, .. } => {
                crate::fd::write_all(fd.handle, output).map_err(|_| {
                    io::Error::new(io::ErrorKind::BrokenPipe, "coprocess input is closed")
                })?;
            }
            FdWriteEndpoint::File(file_fd) => {
                crate::fd::write_all(file_fd.handle, output)?;
            }
            FdWriteEndpoint::FullDevice => {
                // rubash#1898: every write to a /dev/full binding
                // fails ENOSPC; the payload carries the strerror so
                // the sh_chkwrite rendering is exact on every
                // platform (Windows' error table has no ENOSPC).
                return Err(io::Error::other("No space left on device").into());
            }
            FdWriteEndpoint::ProcContentWrite => {
                // rubash#2042: every write to a 0644-class synthetic
                // /proc binding fails EINVAL (procfs content without
                // a write handler), same payload contract.
                return Err(io::Error::other("Invalid argument").into());
            }
            FdWriteEndpoint::ProcessSubstitution { path, .. } => {
                let mut file = OpenOptions::new().create(true).append(true).open(path)?;
                file.write_all(output)?;
            }
            FdWriteEndpoint::PipeChannel(channel) => {
                // rubash#2385: append at the shared queue's tail; the
                // read cursor is the readers' business, never the
                // writer's (GNU's pipe write has no offset either).
                channel.append(output);
            }
        }
        Ok(())
    }
}
