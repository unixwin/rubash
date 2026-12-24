mod append_and_write;
mod stdio_and_endpoint;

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
            #[cfg(test)]
            NULL_DEVICE_OPENS.with(|c| c.set(c.get() + 1));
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
        let file_fd = crate::executor::fd_table::FileFd::from_filesystem_file(file, path);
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

        // A word that cannot be a pattern is rejected without reading
        // the fd list; don't build it.
        let open_fds = if crate::executor::glob::pathname_word_may_glob(target) {
            self.open_fds()
        } else {
            Vec::new()
        };
        match pathname_expand_word(
            target,
            &self.shell_state.env_vars,
            &self.shell_state.cwd,
            &open_fds,
        ) {
            PathnameExpansion::Matches(matches) if matches.len() == 1 => matches[0].clone(),
            _ => target.to_string(),
        }
    }
}
