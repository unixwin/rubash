//! Output redirection target opening and diagnostic helpers.

use super::super::*;

impl Executor {
    /// rubash#1373 gate for the ordered output walk: a dev-stdio target
    /// (`/dev/fd/N`, `/dev/stdout`, `/proc/self/fd/N`) reopens only when
    /// its source fd is bound to a regular disk file in the fd table.
    /// Pipeline staging (deferred writes) and virtual bindings (pipes,
    /// captures) keep the dup semantics GNU gets from opening a pipe's
    /// /proc/self/fd entry.
    pub(in crate::executor::redirection) fn dev_stdio_target_reopens_disk(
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

    pub(in crate::executor::redirection) fn open_command_output_target(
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
    pub(super) fn limit_gate_fail(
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

    pub(super) fn write_bad_fd_redirect_diagnostic(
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

    pub(super) fn write_ambiguous_redirect_diagnostic(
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
