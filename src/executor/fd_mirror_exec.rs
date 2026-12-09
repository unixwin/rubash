use super::*;

impl Executor {
    pub(in crate::executor) fn set_fd_input_text(&mut self, fd: u32, input: String, dynamic: bool) {
        // input is shell text: decode marker pairs back to the raw bytes
        // the fd byte channel carries (set_fd_input_bytes re-encodes for
        // the text env mirror, so into_bytes() here would double-encode).
        self.set_fd_input_bytes(
            fd,
            crate::executor::substitution_metadata::shell_text_to_raw_bytes(&input),
            dynamic,
        );
    }

    pub(in crate::executor) fn set_fd_input_bytes(
        &mut self,
        fd: u32,
        input: Vec<u8>,
        dynamic: bool,
    ) {
        self.fd_table
            .open_input(fd, FdReadEndpoint::bytes(input.clone()), dynamic);
        self.shell_state.env_vars.insert(
            fd_stdin_key(fd),
            crate::executor::substitution_metadata::bytes_to_shell_text(&input),
        );
        self.shell_state
            .env_vars
            .insert(fd_stdin_offset_key(fd), "0".to_string());
        if dynamic {
            self.shell_state
                .env_vars
                .insert(fd_dynamic_input_key(fd), "1".to_string());
        } else {
            self.shell_state.env_vars.remove(&fd_dynamic_input_key(fd));
        }
        self.shell_state.env_vars.remove(&fd_closed_key(fd));
        // rubash#3655: the input bind retires the fd's write arm
        // (dup2 wholesale) — drop its output ledger with it.
        self.clear_output_fd_mirrors(fd);
    }

    /// rubash#3655: an input bind retires the fd's write arm, so the
    /// output ledger must go with it (or a later dup would copy a
    /// target the descriptor no longer has).
    fn clear_output_fd_mirrors(&mut self, fd: u32) {
        self.shell_state.env_vars.remove(&fd_output_key(fd));
        self.shell_state
            .env_vars
            .remove(&fd_output_process_substitution_key(fd));
    }

    /// rubash#3655: an output bind retires the fd's read arm, so the
    /// input ledger must go with it.
    fn clear_input_fd_mirrors(&mut self, fd: u32) {
        self.shell_state.env_vars.remove(&fd_stdin_key(fd));
        self.shell_state.env_vars.remove(&fd_stdin_offset_key(fd));
        self.shell_state.env_vars.remove(&fd_dynamic_input_key(fd));
    }

    /// `exec N<file` — install a real kernel handle in the slot instead of
    /// snapshotting file contents. The endpoint's Rc is shared by every
    /// `N<&M` duplicate and by subshell table clones, so the file offset is
    /// shared exactly like GNU's open file description (redir.c dup2 /
    /// execute_cmd.c execute_in_subshell fd inheritance).
    pub(in crate::executor) fn set_fd_input_file(
        &mut self,
        fd: u32,
        file: Rc<FileFd>,
        dynamic: bool,
    ) {
        self.fd_table
            .open_input(fd, FdReadEndpoint::File(file), dynamic);
        self.shell_state.env_vars.remove(&fd_closed_key(fd));
        self.shell_state.env_vars.remove(&fd_stdin_key(fd));
        self.shell_state.env_vars.remove(&fd_stdin_offset_key(fd));
        if dynamic {
            self.shell_state
                .env_vars
                .insert(fd_dynamic_input_key(fd), "1".to_string());
        } else {
            self.shell_state.env_vars.remove(&fd_dynamic_input_key(fd));
        }
        // rubash#3655: the input bind retires the fd's write arm.
        self.clear_output_fd_mirrors(fd);
    }

    /// `exec N<directory` reached through a synthetic link
    /// (rubash#1937): GNU's O_RDONLY open of a directory succeeds —
    /// only the READ fails (EISDIR). Windows cannot open a directory
    /// handle at all, so the bind installs the Directory endpoint and
    /// the read side fabricates the failure (see
    /// FdReadEndpoint::Directory). Bookkeeping mirrors
    /// set_fd_input_file.
    pub(in crate::executor) fn set_fd_input_directory(&mut self, fd: u32, dynamic: bool) {
        self.fd_table
            .open_input(fd, FdReadEndpoint::Directory, dynamic);
        self.shell_state.env_vars.remove(&fd_closed_key(fd));
        self.shell_state.env_vars.remove(&fd_stdin_key(fd));
        self.shell_state.env_vars.remove(&fd_stdin_offset_key(fd));
        if dynamic {
            self.shell_state
                .env_vars
                .insert(fd_dynamic_input_key(fd), "1".to_string());
        } else {
            self.shell_state.env_vars.remove(&fd_dynamic_input_key(fd));
        }
        // rubash#3655: the input bind retires the fd's write arm.
        self.clear_output_fd_mirrors(fd);
    }

    /// `[N]<>file` — one O_RDWR handle feeding both directions of the slot
    /// (GNU redir.c r_input_output opens a single descriptor).
    /// Mirror bookkeeping for a `<>` install whose input side is a
    /// real file endpoint (rubash#3655): the set_fd_input_file lines
    /// (drop the stdin text/offset + dynamic flag) plus the output
    /// ledger. The table pair lands through open_readwrite, so this
    /// is mirrors only.
    fn apply_readwrite_file_mirrors(&mut self, fd: u32, target: &str, dynamic: bool) {
        self.shell_state.env_vars.remove(&fd_closed_key(fd));
        self.shell_state.env_vars.remove(&fd_stdin_key(fd));
        self.shell_state.env_vars.remove(&fd_stdin_offset_key(fd));
        if dynamic {
            self.shell_state
                .env_vars
                .insert(fd_dynamic_input_key(fd), "1".to_string());
        } else {
            self.shell_state.env_vars.remove(&fd_dynamic_input_key(fd));
        }
        self.shell_state
            .env_vars
            .remove(&fd_output_process_substitution_key(fd));
        self.shell_state
            .env_vars
            .insert(fd_output_key(fd), target.to_string());
    }

    pub(in crate::executor) fn set_fd_readwrite_file(
        &mut self,
        fd: u32,
        target: &str,
        dynamic: bool,
    ) -> std::io::Result<()> {
        // rubash#1026: `N<>/dev/tcp/host/port` binds the connected
        // socket (one descriptor, both directions — redir.c netopen).
        if crate::special_paths::is_net_redirect_target(target) {
            // Raw error: every caller of this function applies
            // posix_errors::path_error itself.
            let file = self.open_net_redirect_raw(target)?;
            let file_fd = FileFd::from_redirect_file(file, target.into());
            // rubash#3655: one O_RDWR description — a single
            // open_readwrite install, not an input bind followed by
            // an output bind (the second would retire the first).
            self.fd_table.open_readwrite(
                fd,
                FdReadEndpoint::File(file_fd.clone()),
                FdWriteEndpoint::File(file_fd),
                dynamic,
            );
            self.apply_readwrite_file_mirrors(fd, target, dynamic);
            return Ok(());
        }
        // rubash#1898: the zero/full devices bind directly — reads
        // come from the pump-fed zero source; /dev/zero writes go to
        // the null sink; /dev/full writes bind the FullDevice
        // endpoint, whose faces fail ENOSPC through sh_chkwrite
        // exactly like the direct redirect faces. The entropy
        // devices (niubash#758) bind the same way: reads from the
        // pump-fed CSPRNG source, writes to the null sink.
        if crate::special_paths::is_zero_device(target)
            || crate::special_paths::is_full_device(target)
            || crate::special_paths::is_random_device(target)
        {
            let full = crate::special_paths::is_full_device(target);
            #[cfg(unix)]
            if !full {
                // rubash#3939: GNU redir.c:725 redir_open / r_input_output
                // opens /dev/zero and /dev/random with O_RDWR as ONE open
                // file description shared by both directions.
                let (read_file, write_file) =
                    FileFd::open_readwrite_pair(std::path::PathBuf::from(target))?;
                self.fd_table.open_readwrite(
                    fd,
                    FdReadEndpoint::File(read_file),
                    FdWriteEndpoint::File(write_file),
                    dynamic,
                );
                self.apply_readwrite_file_mirrors(fd, target, dynamic);
                return Ok(());
            }
            let read_file = if crate::special_paths::is_random_device(target) {
                Self::random_device_file(&target)?
            } else {
                Self::zero_device_file(&target)?
            };
            let read_fd = FileFd::from_file(read_file, target.into());
            // rubash#3655: one description, one install (see above).
            let write = if full {
                FdWriteEndpoint::FullDevice
            } else {
                let write_file = self.create_redirect_output("/dev/null", true)?;
                FdWriteEndpoint::File(FileFd::from_redirect_file(write_file, target.into()))
            };
            self.fd_table
                .open_readwrite(fd, FdReadEndpoint::File(read_fd), write, dynamic);
            self.apply_readwrite_file_mirrors(fd, target, dynamic);
            return Ok(());
        }
        // rubash#1935: synthetic /proc content — the entry's write
        // class decides the open, the same answer the probe ladder
        // gives: the 0444 class fails the open EACCES (redir.c
        // r_input_output on the real entry); the 0644 class binds —
        // reads serve the generated snapshot through the byte
        // channel, writes fail EINVAL through the symbolic
        // ProcContentWrite endpoint (rubash#2042: GNU's procfs 0644
        // open succeeds and its writes fail EINVAL; the absorbed
        // sink made them silently succeed).
        if let Some(allowed) = crate::special_paths::synthetic_proc_write_allowed(target) {
            if !allowed {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "Permission denied",
                ));
            }
            let bytes = crate::special_paths::synthetic_proc_content(target).unwrap_or_default();
            // rubash#3655: one description, one install — the byte
            // channel is the read arm, ProcContentWrite the write arm
            // (the set_fd_input_bytes mirror lines are kept verbatim:
            // the read arm survives, so its ledger does too).
            self.fd_table.open_readwrite(
                fd,
                FdReadEndpoint::bytes(bytes.clone()),
                FdWriteEndpoint::ProcContentWrite,
                dynamic,
            );
            self.shell_state.env_vars.insert(
                fd_stdin_key(fd),
                crate::executor::substitution_metadata::bytes_to_shell_text(&bytes),
            );
            self.shell_state
                .env_vars
                .insert(fd_stdin_offset_key(fd), "0".to_string());
            if dynamic {
                self.shell_state
                    .env_vars
                    .insert(fd_dynamic_input_key(fd), "1".to_string());
            } else {
                self.shell_state.env_vars.remove(&fd_dynamic_input_key(fd));
            }
            self.shell_state.env_vars.remove(&fd_closed_key(fd));
            self.shell_state
                .env_vars
                .remove(&fd_output_process_substitution_key(fd));
            self.shell_state
                .env_vars
                .insert(fd_output_key(fd), target.to_string());
            return Ok(());
        }
        // rubash#1963: `<> /dev/fd/N` opens the alias through the
        // kernel on GNU — a closed alias fails the open ENOENT.
        // rubash#2256: an open one whose endpoint is a regular file
        // re-opens the target fresh (below); every other endpoint
        // binds a dup of the descriptor in both directions.
        if let Some(alias_fd) = crate::special_paths::fd_alias_target(target) {
            if !super::redirection::dup_source_fd_open(
                &self.fd_table,
                alias_fd,
                &std::collections::HashMap::new(),
            ) {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "No such file or directory",
                ));
            }
            // rubash#2276: a socket endpoint's spelling-open fails
            // ENXIO (see fd_alias_spelling_open_error) — the dup pair
            // below is the pipe rule, not the socket rule.
            if let Some(error) = self.fd_alias_spelling_open_error(alias_fd) {
                return Err(error);
            }
            if let Some(path) = self.fd_alias_reopen_path(alias_fd) {
                // One O_RDWR description of the target serves both
                // directions (the open_readwrite_pair contract); the
                // source fd's offset does not move.
                let (read_file, write_file) = FileFd::open_readwrite_pair(path)?;
                // rubash#3655: one description, one install.
                self.fd_table.open_readwrite(
                    fd,
                    FdReadEndpoint::File(read_file),
                    FdWriteEndpoint::File(write_file),
                    dynamic,
                );
                self.apply_readwrite_file_mirrors(fd, target, dynamic);
                return Ok(());
            }
            let _ = self.fd_table.dup_input(fd, alias_fd);
            let _ = self.fd_table.dup_output(fd, alias_fd);
            // rubash#2385: `<>` of a pipe read end is ONE O_RDWR
            // description of the pipe in GNU — the dup pair binds the
            // read direction, but the write direction is the pipe's
            // OTHER end, which no dup can copy out of a read-only
            // descriptor. When the pair left the slot without a write
            // endpoint, the complementary resolver's endpoint is the
            // write direction.
            if self.fd_table.output_endpoint(fd).is_none() {
                if let Some(endpoint) = self.fd_alias_complementary_write_endpoint(alias_fd) {
                    // rubash#3655: the complementary write endpoint
                    // joins the dup'd read arm on ONE description —
                    // install the pair, or the output bind would
                    // retire the read arm (dup2 wholesale).
                    match self.fd_table.read_endpoint(fd) {
                        Some(read) => {
                            self.fd_table.open_readwrite(fd, read, endpoint, dynamic);
                        }
                        None => self.fd_table.open_output(fd, endpoint, dynamic),
                    }
                }
            }
            self.shell_state.env_vars.remove(&fd_closed_key(fd));
            self.shell_state
                .env_vars
                .remove(&fd_output_process_substitution_key(fd));
            self.shell_state
                .env_vars
                .insert(fd_output_key(fd), target.to_string());
            return Ok(());
        }
        // SyntheticLink (rubash#1900): the open goes to the resolved
        // native target, as the input arms bind it — the pair split
        // serves `<>`; a directory target fails the pair open, like
        // GNU's O_RDWR open of a directory fails.
        if let Some(link) = {
            let (cwd_forms, root_forms) = self.proc_link_forms();
            crate::special_paths::synthetic_link_target(target, Some(&cwd_forms), Some(&root_forms))
        } {
            let (read_file, write_file) =
                FileFd::open_readwrite_pair(std::path::PathBuf::from(&link.native))?;
            // rubash#3655: one description, one install.
            self.fd_table.open_readwrite(
                fd,
                FdReadEndpoint::File(read_file),
                FdWriteEndpoint::File(write_file),
                dynamic,
            );
            self.apply_readwrite_file_mirrors(fd, target, dynamic);
            return Ok(());
        }
        // G-02 session-cwd anchor (rubash#1887): GNU redir.c:725
        // redir_open opens in the shell process, whose only cwd is the
        // shell's cwd; in this port's split model every session open
        // anchors at ShellState.cwd via session_path (see its doc), or
        // a relative operand resolves against the process cwd and the
        // bind misses files the shell itself just created after `cd`.
        let path = self.session_path(shell_path_to_windows(target, &self.shell_state.env_vars));
        // open_readwrite_pair splits `<>CON` into its CONIN$/CONOUT$
        // halves (niubash#519: CON rejects a read+write handle).
        let (read_file, write_file) = FileFd::open_readwrite_pair(path)?;
        // rubash#3655: one description, one install.
        self.fd_table.open_readwrite(
            fd,
            FdReadEndpoint::File(read_file),
            FdWriteEndpoint::File(write_file),
            dynamic,
        );
        self.apply_readwrite_file_mirrors(fd, target, dynamic);
        Ok(())
    }

    /// `exec N>file` / `N>>file` — hold the real write handle on the slot.
    /// `append` selects FILE_APPEND_DATA (GNU O_APPEND); truncation /
    /// noclobber checks must have run already (create_redirect_output).
    pub(in crate::executor) fn set_fd_output_file(
        &mut self,
        fd: u32,
        target: String,
        dynamic: bool,
        append: bool,
    ) -> std::io::Result<()> {
        // rubash#1026: `N>/dev/tcp/host/port` binds the connected
        // socket, not a filesystem path (redir.c netopen).
        if crate::special_paths::is_net_redirect_target(&target) {
            let file = self.open_net_redirect(&target)?;
            let file_fd = FileFd::from_redirect_file(file, target.clone().into());
            self.fd_table
                .open_output(fd, FdWriteEndpoint::File(file_fd), dynamic);
            self.shell_state.env_vars.remove(&fd_closed_key(fd));
            self.shell_state
                .env_vars
                .remove(&fd_output_process_substitution_key(fd));
            self.shell_state.env_vars.insert(fd_output_key(fd), target);
            // rubash#3655: the output bind retires the fd's read arm.
            self.clear_input_fd_mirrors(fd);
            return Ok(());
        }
        // rubash#1898: device write binds — /dev/zero discards
        // through the null sink; /dev/full binds the FullDevice
        // endpoint (its writes fail ENOSPC through sh_chkwrite).
        // The entropy devices discard writes through the same null
        // sink (niubash#758).
        if crate::special_paths::is_zero_device(&target)
            || crate::special_paths::is_full_device(&target)
            || crate::special_paths::is_random_device(&target)
        {
            if crate::special_paths::is_full_device(&target) {
                self.fd_table
                    .open_output(fd, FdWriteEndpoint::FullDevice, dynamic);
            } else {
                let file = self.create_redirect_output("/dev/null", true)?;
                let file_fd = FileFd::from_redirect_file(file, target.clone().into());
                self.fd_table
                    .open_output(fd, FdWriteEndpoint::File(file_fd), dynamic);
            }
            self.shell_state.env_vars.remove(&fd_closed_key(fd));
            self.shell_state
                .env_vars
                .remove(&fd_output_process_substitution_key(fd));
            self.shell_state.env_vars.insert(fd_output_key(fd), target);
            // rubash#3655: the output bind retires the fd's read arm.
            self.clear_input_fd_mirrors(fd);
            return Ok(());
        }
        // rubash#1935 + rubash#2042: synthetic /proc content — the
        // 0444 class fails the open EACCES; the 0644 class binds the
        // symbolic ProcContentWrite endpoint (GNU's procfs open
        // succeeds and its writes fail EINVAL; the fall-through below
        // would create a phantom enclave file at the literal path and
        // its writes would silently succeed).
        if let Some(allowed) = crate::special_paths::synthetic_proc_write_allowed(&target) {
            if !allowed {
                return Err(crate::posix_errors::path_error(
                    &target,
                    io::Error::new(io::ErrorKind::PermissionDenied, "Permission denied"),
                ));
            }
            self.fd_table
                .open_output(fd, FdWriteEndpoint::ProcContentWrite, dynamic);
            self.shell_state.env_vars.remove(&fd_closed_key(fd));
            self.shell_state
                .env_vars
                .remove(&fd_output_process_substitution_key(fd));
            self.shell_state.env_vars.insert(fd_output_key(fd), target);
            // rubash#3655: the output bind retires the fd's read arm.
            self.clear_input_fd_mirrors(fd);
            return Ok(());
        }
        // G-02 session-cwd anchor (rubash#1887): see set_fd_readwrite_file.
        let path = self.session_path(self.redirect_target_filesystem_path(&target));
        // rubash#3286: the bind's one real open (GNU redir.c:725
        // redir_open) goes through the anchor for a relative operand
        // in a deleted cwd — the joined path above is dead there, so
        // the plain open dies ENOENT before any reader can pair.
        // The flags mirror FileFd::open_write below (O_TRUNC for `>`,
        // O_APPEND for `>>`); for an existing FIFO this IS the
        // rendezvous open. The `>` probe already validated through
        // probe_output_redirect_file — for a FIFO it classifies by
        // anchor faccessat and keeps no File, so this is the one real
        // open (rubash#1820); the `>>` face has no probe in this
        // walk, so this is its only open. Routing through
        // create_redirect_output instead would re-run the noclobber
        // O_EXCL create the probe already consumed.
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut anchor_file: Option<std::rc::Rc<FileFd>> = None;
        #[cfg(unix)]
        {
            let fs_operand = self.redirect_target_filesystem_path(&target);
            if fs_operand.is_relative() {
                let flags = libc::O_WRONLY
                    | libc::O_CREAT
                    | if append {
                        libc::O_APPEND
                    } else {
                        libc::O_TRUNC
                    };
                if let Some(result) = self.open_via_cwd_anchor(&fs_operand, flags, 0o666) {
                    anchor_file = Some(
                        result
                            .map(|file| FileFd::from_file(file, path.clone()))
                            .map_err(|e| crate::posix_errors::path_error(&target, e))?,
                    );
                }
            }
        }
        let file = match anchor_file {
            Some(file) => file,
            None => FileFd::open_write(path, append, false)
                .map_err(|e| crate::posix_errors::path_error(&target, e))?,
        };
        self.fd_table
            .open_output(fd, FdWriteEndpoint::File(file), dynamic);
        self.shell_state.env_vars.remove(&fd_closed_key(fd));
        self.shell_state
            .env_vars
            .remove(&fd_output_process_substitution_key(fd));
        self.shell_state.env_vars.insert(fd_output_key(fd), target);
        // rubash#3655: the output bind retires the fd's read arm.
        self.clear_input_fd_mirrors(fd);
        Ok(())
    }

    /// rubash#3828: [`Self::set_fd_output_file`] for a File the caller
    /// already opened — the probe's open IS the entry's one open (GNU
    /// redir.c do_redirection_internal / redir_open: one open per
    /// redirect entry), so the bind adopts it instead of opening the
    /// target by path a second time. A target created with a mode
    /// lacking owner-write (umask masking 0200) fails the second open
    /// with EACCES although the kernel-level single open succeeds.
    /// Callers pass a File only for plain filesystem targets
    /// (`probe_output_redirect_file` returns None for the FIFO / net /
    /// special carve-outs, which keep the plain bind path). The open
    /// mode the File carries (truncate vs append) is the caller's; no
    /// `append` parameter rides this bind.
    pub(in crate::executor) fn set_fd_output_file_from_file(
        &mut self,
        fd: u32,
        target: String,
        dynamic: bool,
        file: crate::fd::RedirectFile,
    ) -> std::io::Result<()> {
        let file_fd = FileFd::from_redirect_file(file, target.clone().into());
        self.fd_table
            .open_output(fd, FdWriteEndpoint::File(file_fd), dynamic);
        self.shell_state.env_vars.remove(&fd_closed_key(fd));
        self.shell_state
            .env_vars
            .remove(&fd_output_process_substitution_key(fd));
        self.shell_state.env_vars.insert(fd_output_key(fd), target);
        // rubash#3655: the output bind retires the fd's read arm.
        self.clear_input_fd_mirrors(fd);
        Ok(())
    }

    /// GNU `r_err_and_out`/`r_append_err_and_out` (redir.c:832-838,
    /// do_redirection_internal): `>&word`/`&>word` open the file once and
    /// dup2 it onto fd 2 — both descriptors refer to the same open file
    /// description and share one file offset. Opening the path twice
    /// gives two offsets, so the second write overwrites the first at
    /// offset 0 (redir4.sub: `exec >&file; echo to stdout; echo to
    /// stderr >&2` must produce both lines, not just stderr's).
    pub(in crate::executor) fn share_fd_output_file(
        &mut self,
        source_fd: u32,
        fd: u32,
        target: &str,
        dynamic: bool,
    ) {
        if let Some(endpoint) = self.fd_table.write_endpoint(source_fd) {
            self.fd_table.open_output(fd, endpoint, dynamic);
        }
        self.shell_state.env_vars.remove(&fd_closed_key(fd));
        self.shell_state
            .env_vars
            .remove(&fd_output_process_substitution_key(fd));
        self.shell_state
            .env_vars
            .insert(fd_output_key(fd), target.to_string());
        // rubash#3655: the dup2 retires the target's read arm.
        self.clear_input_fd_mirrors(fd);
    }
}
