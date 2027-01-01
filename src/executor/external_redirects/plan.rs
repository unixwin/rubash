use super::*;

impl Executor {
    /// GNU redir.c do_redirection_internal for an external child's fd 1/2:
    /// walk the command's redirection list left to right keeping real open
    /// descriptions, so `> f 2>&1` ends with both fds on ONE file handle
    /// (redir.c:1030-1037 r_err_and_out does `dup2 (1, 2)` after fd 1's
    /// open), `2>&1 > f` keeps fd 2 on the original stdout (the dup saw the
    /// pre-open fd 1), and `>&word` with redirector 1 becomes the shared
    /// r_err_and_out open (redir.c:832-838 converting
    /// r_duplicating_output_word with redirector==1). Returns None when a
    /// shape is outside the planner's coverage (fd_var forms, coproc /
    /// process-substitution endpoints, dup snapshots recorded against an old
    /// capture generation — rubash#223, fd-1 Stderr endpoints whose stderr
    /// staleness is untracked — so the legacy routes keep owning them.
    pub(super) fn plan_external_stdio(
        &mut self,
        cmd: &CommandNode,
        mut preopened: Option<
            &mut std::collections::HashMap<usize, std::rc::Rc<crate::executor::fd_table::FileFd>>,
        >,
    ) -> Result<Option<ExternalStdioPlan>, ExecuteError> {
        use crate::parser::RedirectKind;

        let capture_active = self.stdout_capture.is_some()
            || crate::executor::shell_options::stdout_capture_active();

        // Ambient fd 1/2 seeding from the fd table (the shell's current
        // bindings, exactly what a forked GNU child inherits).
        let mut slots: HashMap<u32, ExternalStdioSlot> = HashMap::new();
        let mut tracked_high_fds: HashMap<u32, ExternalStdioSlot> = HashMap::new();
        let file_slot = |path: &std::path::Path, file| {
            if self.output_procsub_carriers.contains(path) {
                ExternalStdioSlot::Procsub(path.to_owned(), file)
            } else {
                ExternalStdioSlot::Handle(file)
            }
        };
        let redirect_slot = |target: &str, file| {
            if self.output_procsub_carriers.is_empty() {
                return ExternalStdioSlot::Handle(file);
            }
            let path = crate::executor::path::shell_path_to_windows_for_write(
                target,
                &self.shell_state.env_vars,
            );
            file_slot(&path, file)
        };
        // fds whose ambient binding a compound already REPLACED (a group's
        // open or dup — anything but the pristine default fd 1=stdout /
        // fd 2=stderr). An injected group redirect on such a fd is already
        // realized by that binding (see injected_redirect_fd_is_bound and
        // apply_stderr_append_redirect, which injects `2>&1`-style dups
        // into leaves as marked entries); re-walking them would dup the
        // FINAL fd 1 instead of the stdout the dup saw.
        let mut compound_bound_fds: Vec<u32> = Vec::new();
        for fd in [1u32, 2u32] {
            let default_slot = if fd == 1 {
                ExternalStdioSlot::LiveStdout
            } else {
                ExternalStdioSlot::LiveStderr
            };
            let is_default_slot = |slot: &ExternalStdioSlot| {
                matches!(
                    (fd, slot),
                    (1, ExternalStdioSlot::LiveStdout) | (2, ExternalStdioSlot::LiveStderr)
                )
            };
            let Some(entry) = self.fd_table.entries.get(&fd) else {
                slots.insert(fd, default_slot);
                continue;
            };
            let write_endpoint = if entry.closed {
                None
            } else {
                entry.write.as_ref()
            };
            let Some(write_endpoint) = write_endpoint else {
                // Closed fd (legacy maps it to /dev/null for the child too).
                slots.insert(fd, ExternalStdioSlot::Null);
                compound_bound_fds.push(fd);
                continue;
            };
            let slot = match write_endpoint {
                FdWriteEndpoint::Stdout => {
                    // rubash#4529: fd 1 is only the live alias when it carries
                    // no frozen dup2 snapshot record (e.g. `{ sort in; } >&3`
                    // inside `$(...)` sets fd 1's record to fd 3's outer gen).
                    if fd == 1 && !self.fd_table.stdout_alias_generation.contains_key(&1) {
                        // The live fd-1 alias.
                        ExternalStdioSlot::LiveStdout
                    } else {
                        // dup2 snapshot of the stdout OBJECT (rubash#170/#223):
                        // the record names WHICH stdout object the fd holds.
                        // When the recorded capture generation is STILL the
                        // active thread-local capture, that object is the live
                        // capture pipe fd 1 uses — the one-open-description
                        // merge GNU's dup2 produces (redir.c:1169-1170
                        // `2>&1 means dup2 (1, 2)`), so both fds share ONE
                        // pipe and the merged bytes interleave in true write
                        // order. This is exactly the shape a compound stage
                        // leaves behind (`{ sh ...; } 2>&1 | cat`: the group
                        // dup records the stage capture's generation, and the
                        // leaf's external child still runs inside that same
                        // capture scope). Any other record — the real process
                        // stdout (no capture active at dup time), or a STALE
                        // generation (an outer capture's buffer, which a live
                        // child handle cannot express) — keeps the legacy
                        // ambient route.
                        match self.fd_table.stdout_alias_generation.get(&fd) {
                            Some(Some(generation)) => {
                                let still_active =
                                    crate::executor::shell_options::stdout_capture_active()
                                        && *generation == crate::executor::shell_options::stdout_capture_generation();
                                if still_active {
                                    ExternalStdioSlot::LiveStdout
                                } else {
                                    return Ok(None);
                                }
                            }
                            Some(None) | None => ExternalStdioSlot::RealStdoutSnapshot,
                        }
                    }
                }
                FdWriteEndpoint::Stderr => {
                    if fd == 2 {
                        ExternalStdioSlot::LiveStderr
                    } else {
                        // No stderr generation bookkeeping exists (#279 keeps
                        // the write-side split); staleness of an fd-1 Stderr
                        // endpoint is untrackable here — decline.
                        return Ok(None);
                    }
                }
                FdWriteEndpoint::File(file_fd) => {
                    file_slot(&file_fd.path, file_fd.duplicate_redirect_file()?)
                }
                // rubash#2550: a /dev/full binding resolves through
                // the real device wherever the platform has one (see
                // full_device_stdio_slot); only where it cannot be
                // opened does the plan decline like the dedicated
                // plumbing shapes below.
                FdWriteEndpoint::FullDevice => {
                    let Some(slot) = full_device_stdio_slot() else {
                        return Ok(None);
                    };
                    slot
                }
                // Coproc / process-substitution endpoints have dedicated
                // legacy spawn plumbing.
                // rubash#2042: a 0644-class synthetic /proc binding
                // declines identically (same platform ceiling — the
                // child's handle cannot fail EINVAL per write).
                FdWriteEndpoint::CoprocStdin { .. }
                | FdWriteEndpoint::ProcessSubstitution { .. }
                // rubash#2385: a complementary channel end declines
                // identically — the queue cannot be a child handle;
                // the legacy route's materialization owns the fd.
                | FdWriteEndpoint::PipeChannel(_)
                | FdWriteEndpoint::ProcContentWrite => return Ok(None),
            };
            if !is_default_slot(&slot) {
                compound_bound_fds.push(fd);
            }
            slots.insert(fd, slot);
        }

        let resolve_dup_source = |_this: &Executor,
                                  slots: &HashMap<u32, ExternalStdioSlot>,
                                  high: &HashMap<u32, ExternalStdioSlot>,
                                  source: u32|
         -> Option<ExternalStdioSlot> {
            if let Some(slot) = slots.get(&source) {
                return slot.try_clone();
            }
            // A file OPENED onto fd>=3 (`3>g`) is re-opened independently by
            // the __RUBASH_FD_* env-key channel; dup'ing it here would create
            // a second description whose offset diverges from the child's
            // own fd. GNU shares one description — the EnvChannelFile marker
            // declines instead.
            if let Some(slot) = high.get(&source) {
                return slot.try_clone();
            }
            // rubash#370: GNU dup2 (redir.c:1170) resolves the dup source
            // against the shell's LIVE descriptor table at fork time —
            // including fds >= 3 that a persistent `exec N>&M` bound (their
            // fd-table endpoints ARE those bindings). Without this lookup a
            // `cmd >&3` after `exec 3>&2` declined to the legacy route,
            // whose piped fallback drained the bytes to fd 1's ambient
            // alias (real stdout) instead of fd 3's stderr object. The
            // endpoint-to-slot mapping mirrors the ambient fd 1/2 seeding
            // above exactly (Stdout generation bookkeeping included);
            // closed sources and coproc/procsub endpoints keep their
            // dedicated plumbing, and File endpoints stay with the
            // env-key channel.
            let entry = _this.fd_table.entries.get(&source)?;
            if entry.closed {
                return None;
            }
            match entry.write.as_ref()? {
                FdWriteEndpoint::Stderr => Some(ExternalStdioSlot::LiveStderr),
                FdWriteEndpoint::Stdout => {
                    match _this.fd_table.stdout_alias_generation.get(&source) {
                        Some(Some(generation)) => {
                            let still_active = crate::executor::shell_options::stdout_capture_active(
                            )
                                && *generation
                                    == crate::executor::shell_options::stdout_capture_generation();
                            if still_active {
                                Some(ExternalStdioSlot::LiveStdout)
                            } else {
                                None
                            }
                        }
                        Some(None) | None => Some(ExternalStdioSlot::RealStdoutSnapshot),
                    }
                }
                FdWriteEndpoint::File(_) => None,
                // rubash#2550: a dup whose source is an ambient
                // /dev/full binding (e.g. `>&4` after
                // `exec 4>/dev/full`) resolves through the same real
                // device as the fd 1/2 seeding (full_device_stdio_slot);
                // unresolvable only where no device backs the spelling.
                FdWriteEndpoint::FullDevice => full_device_stdio_slot(),
                FdWriteEndpoint::CoprocStdin { .. }
                | FdWriteEndpoint::ProcessSubstitution { .. }
                // rubash#2385: a complementary channel end cannot be
                // a child handle either — the in-memory queue stays
                // in the parent (the spawn delivery's sink-file
                // materialization owns the inherited case).
                | FdWriteEndpoint::PipeChannel(_)
                | FdWriteEndpoint::ProcContentWrite => None,
            }
        };

        for (position, redirect) in cmd.redirects.iter().enumerate() {
            match redirect.kind {
                RedirectKind::CombinedOutput | RedirectKind::CombinedAppend => {}
                RedirectKind::Output
                | RedirectKind::Append
                | RedirectKind::ClobberOutput
                | RedirectKind::DuplicateOutput
                | RedirectKind::CloseOutput => {}
                // `1<>f` / `2<>f` (command.h OUTPUT_REDIRECT lists
                // r_input_output).
                RedirectKind::ReadWrite if matches!(redirect.fd, Some(1 | 2)) => {}
                _ => continue,
            }
            if redirect.fd_var.is_some()
                || redirect.target.starts_with("<(")
                || redirect.target.starts_with(">(")
            {
                return Ok(None);
            }
            let target = self.expand_redirect_target(redirect);
            let fd = redirect.fd.unwrap_or(1);

            // An injected group redirect mirrors a redirection the compound
            // already applied to its real descriptors (both the fd-1 file
            // opens of apply_stdout_append_redirect and the `2>&1`-style
            // dups of apply_stderr_append_redirect); when the ambient
            // seeding above carries a REPLACED binding for that fd — the
            // group scope's open or dup — the leaf must inherit it, not
            // re-apply the redirect (a fresh truncating open would clobber
            // the shared description's bytes, and re-dup'ing `2>&1` would
            // copy the FINAL fd 1 instead of the stdout the dup saw). See
            // injected_redirect_fd_is_bound.
            if crate::executor::support_names::is_injected_group_redirect(redirect)
                && compound_bound_fds.contains(&fd)
            {
                continue;
            }

            match redirect.kind {
                RedirectKind::CombinedOutput | RedirectKind::CombinedAppend => {
                    // `&>file` / `&>>file` (make_cmd.c r_err_and_out family):
                    // one open, fd 2 dups it (redir.c:1030-1037).
                    // rubash#4537: `/dev/stdout`, `/dev/stderr`, and `/dev/fd/N`
                    // fresh-open regular-file aliases (preserving O_APPEND /
                    // truncation) and resolve as dups for pipes and captures.
                    if let Some(source) = dev_stdio_redirect_fd(&target) {
                        let slot_is_live_capture = capture_active
                            && matches!(
                                resolve_dup_source(self, &slots, &tracked_high_fds, source),
                                Some(ExternalStdioSlot::LiveStdout)
                            );
                        let ambient_is_stdout = matches!(
                            self.fd_table.write_endpoint(source),
                            Some(FdWriteEndpoint::Stdout)
                        );
                        let ambient_has_capture_gen = matches!(
                            self.fd_table.stdout_alias_generation.get(&source),
                            Some(Some(_))
                        );
                        let alias_is_capture =
                            slot_is_live_capture || (ambient_is_stdout && ambient_has_capture_gen);
                        let fresh = if alias_is_capture {
                            None
                        } else {
                            self.open_alias_spelling_fresh_output_positional(
                                cmd,
                                position,
                                &target,
                                redirect.append,
                                redirect.clobber,
                            )
                        };
                        if let Some(opened) = fresh {
                            let file = opened?;
                            let stderr = file.try_clone().ok().map(ExternalStdioSlot::Handle);
                            let Some(stderr) = stderr else {
                                return Ok(None);
                            };
                            slots.insert(1, ExternalStdioSlot::Handle(file));
                            slots.insert(2, stderr);
                            continue;
                        }
                        let Some(slot1) =
                            resolve_dup_source(self, &slots, &tracked_high_fds, source)
                        else {
                            return Ok(None);
                        };
                        let Some(slot2) = slot1.try_clone() else {
                            return Ok(None);
                        };
                        slots.insert(1, slot1);
                        slots.insert(2, slot2);
                        continue;
                    }
                    let Some(file) = self.adopt_preopened_combined_target(
                        position,
                        preopened.as_deref_mut(),
                        &target,
                        redirect,
                    )?
                    else {
                        return Ok(None);
                    };
                    let slot = redirect_slot(&target, file);
                    let Some(stderr) = slot.try_clone() else {
                        return Ok(None);
                    };
                    slots.insert(1, slot);
                    slots.insert(2, stderr);
                }
                RedirectKind::ReadWrite => {
                    // make_cmd.c:682: O_RDWR|O_CREAT, no truncation.
                    // Adopt the gate's open when it parked one.
                    let file = match self.take_preopened_stdio_file(&mut preopened, position) {
                        Some(file) => Some(file),
                        None => self.readwrite_output_file(redirect)?,
                    };
                    let Some(file) = file else {
                        return Ok(None);
                    };
                    slots.insert(fd, ExternalStdioSlot::Handle(file));
                }
                RedirectKind::CloseOutput => {
                    // Closing fd 1/2 declines the plan: the legacy route
                    // owns it, keeping the fd closed in the child (its
                    // writes fail EBADF there; the shell reports nothing
                    // and the child's status stands — rubash#2378). A
                    // null-device Stdio here would silently swallow the
                    // writes instead.
                    if fd <= 2 {
                        return Ok(None);
                    }
                }
                RedirectKind::DuplicateOutput => {
                    if is_closed_redirect_target(&target) {
                        // Same write-failure semantics as CloseOutput.
                        if fd <= 2 {
                            return Ok(None);
                        }
                        continue;
                    }
                    if let Some((source_fd, move_source)) = redirect_target_fd_and_move(&target) {
                        // Self-dup/self-move is a no-op (redir.c
                        // `redir_fd != redirector` guard; rubash#1236):
                        // it succeeds even for a closed fd, so it must
                        // not fall into the source resolution below,
                        // which would decline the whole route.
                        if source_fd == fd {
                            continue;
                        }
                        let Some(slot) =
                            resolve_dup_source(self, &slots, &tracked_high_fds, source_fd)
                        else {
                            return Ok(None);
                        };
                        if fd <= 2 {
                            slots.insert(fd, slot);
                        } else {
                            tracked_high_fds.insert(fd, slot);
                        }
                        // Self-move: GNU's `redir_fd != redirector`
                        // guard makes it a no-op — the child keeps the
                        // fd (rubash#1236).
                        if move_source && source_fd != fd {
                            if source_fd <= 2 {
                                slots.insert(source_fd, ExternalStdioSlot::Null);
                            } else {
                                tracked_high_fds.remove(&source_fd);
                            }
                        }
                        continue;
                    }
                    let word = target.strip_prefix('&').unwrap_or(&target);
                    if fd == 1 {
                        // r_err_and_out (redir.c:832-838): `>&word` /
                        // `1>&word` with no varassign opens the word ONCE and
                        // dups fd 2 onto it (redir.c:1030-1037).
                        if word.is_empty() {
                            // Ambiguous/empty expansion was rejected by the
                            // precheck; do not open "" here.
                            return Ok(None);
                        }
                        // rubash#4537: `>&/dev/stdout` / `>&/dev/fd/N` is
                        // r_err_and_out targeting an fd alias; fresh-open
                        // regular-file aliases and dup pipes/captures.
                        if let Some(source) = dev_stdio_redirect_fd(word) {
                            let slot_is_live_capture = capture_active
                                && matches!(
                                    resolve_dup_source(self, &slots, &tracked_high_fds, source),
                                    Some(ExternalStdioSlot::LiveStdout)
                                );
                            let ambient_is_stdout = matches!(
                                self.fd_table.write_endpoint(source),
                                Some(FdWriteEndpoint::Stdout)
                            );
                            let ambient_has_capture_gen = matches!(
                                self.fd_table.stdout_alias_generation.get(&source),
                                Some(Some(_))
                            );
                            let alias_is_capture = slot_is_live_capture
                                || (ambient_is_stdout && ambient_has_capture_gen);
                            let fresh = if alias_is_capture {
                                None
                            } else {
                                self.open_alias_spelling_fresh_output_positional(
                                    cmd,
                                    position,
                                    word,
                                    redirect.append,
                                    redirect.clobber,
                                )
                            };
                            if let Some(opened) = fresh {
                                let file = opened?;
                                let stderr = file.try_clone().ok().map(ExternalStdioSlot::Handle);
                                let Some(stderr) = stderr else {
                                    return Ok(None);
                                };
                                slots.insert(1, ExternalStdioSlot::Handle(file));
                                slots.insert(2, stderr);
                                continue;
                            }
                            let Some(slot1) =
                                resolve_dup_source(self, &slots, &tracked_high_fds, source)
                            else {
                                return Ok(None);
                            };
                            let Some(slot2) = slot1.try_clone() else {
                                return Ok(None);
                            };
                            slots.insert(1, slot1);
                            slots.insert(2, slot2);
                            continue;
                        }
                        let Some(file) = self.adopt_preopened_combined_target(
                            position,
                            preopened.as_deref_mut(),
                            word,
                            redirect,
                        )?
                        else {
                            return Ok(None);
                        };
                        let stderr = file.try_clone().ok().map(ExternalStdioSlot::Handle);
                        let Some(stderr) = stderr else {
                            return Ok(None);
                        };
                        slots.insert(1, ExternalStdioSlot::Handle(file));
                        slots.insert(2, stderr);
                    } else {
                        // Other dup-word forms are AMBIGUOUS_REDIRECT in GNU;
                        // the precheck owns the diagnostic — decline.
                        return Ok(None);
                    }
                }
                RedirectKind::Output | RedirectKind::Append | RedirectKind::ClobberOutput => {
                    if is_closed_redirect_target(&target) {
                        // Same write-failure semantics as CloseOutput.
                        if fd <= 2 {
                            return Ok(None);
                        }
                        continue;
                    }
                    // rubash#2285: an fd-alias PATH spelling is an OPEN
                    // over the alias layer (redir.c:725 redir_open, in
                    // do_redirections at redir.c:237), not a dup — for
                    // a regular-file endpoint the open is FRESH
                    // (rubash#2256), including a read-only binding,
                    // which has no write endpoint for the dup
                    // resolution below to find: the plan declined on
                    // it and the legacy arms then served the child
                    // the shell's real stdout. Only fds 1/2 are
                    // realized here; a numbered target's fresh open
                    // belongs to the spawn delivery walk
                    // (apply_external_fd_delivery, rubash#2295).
                    if fd <= 2 {
                        // rubash#2329: positional — an in-list
                        // binding of the aliased fd at this entry's
                        // position is what GNU's walk opens
                        // (redir.c:237).
                        if let Some(opened) = self.open_alias_spelling_fresh_output_positional(
                            cmd,
                            position,
                            &target,
                            redirect.append,
                            redirect.clobber,
                        ) {
                            let file = opened?;
                            slots.insert(fd, ExternalStdioSlot::Handle(file));
                            continue;
                        }
                    }
                    if let Some(source_fd) = redirect_target_fd(&target) {
                        // rubash#2329: when this command's own list
                        // binds the spelled fd at this position
                        // (redir.c:237), the ambient dup resolution
                        // below must not speak for it — decline to
                        // the legacy route, whose walks resolve the
                        // binding positionally.
                        if !matches!(
                            self.in_list_binding(cmd, position, source_fd),
                            crate::executor::external_setup::InListBinding::NotBound
                        ) {
                            return Ok(None);
                        }
                        // Self-dup: no-op (rubash#1236).
                        if source_fd == fd {
                            continue;
                        }
                        let Some(slot) =
                            resolve_dup_source(self, &slots, &tracked_high_fds, source_fd)
                        else {
                            return Ok(None);
                        };
                        if fd <= 2 {
                            slots.insert(fd, slot);
                        } else {
                            tracked_high_fds.insert(fd, slot);
                        }
                        continue;
                    }
                    if let Some(source) = dev_stdio_redirect_fd(&target) {
                        // `/dev/fd/N`, `/dev/stdout`, `/dev/stderr` resolve as
                        // dups of those objects.
                        let Some(slot) =
                            resolve_dup_source(self, &slots, &tracked_high_fds, source)
                        else {
                            return Ok(None);
                        };
                        if fd <= 2 {
                            slots.insert(fd, slot);
                        } else {
                            tracked_high_fds.insert(fd, slot);
                        }
                        continue;
                    }
                    if fd >= 3 {
                        // The child's fd>=3 file binding is opened by the
                        // __RUBASH_FD_* env-key channel in
                        // spawn_external_process; the plan must not open the
                        // file too (a second noclobber open of the
                        // just-created file would fail and silently drop the
                        // child's fd). The marker declines any later dup of
                        // this fd to the legacy route.
                        tracked_high_fds.insert(fd, ExternalStdioSlot::EnvChannelFile);
                        continue;
                    }
                    let Some(file) = self.adopt_preopened_combined_target(
                        position,
                        preopened.as_deref_mut(),
                        &target,
                        redirect,
                    )?
                    else {
                        return Ok(None);
                    };
                    let slot = redirect_slot(&target, file);
                    slots.insert(fd, slot);
                }
                _ => unreachable!("filtered above"),
            }
        }

        // Realize the final fd 1/2 slots. `LiveStdout` is the one object
        // every merged fd must share: the active capture's pipe (one pipe,
        // both ends of the merge, drained into the capture at exit — GNU's
        // child holds the substitution pipe on fd 1 and dup2's fd 2 onto
        // it), or the real process stdout (fd 1 stays inherited; any OTHER
        // fd pointing there gets a DuplicateHandle so `rubash > log` still
        // merges into log, not the console).
        let live_capture_stream = crate::executor::shell_options::active_capture_stream();
        let dead_pipe_closed_stdout = live_capture_stream.is_none()
            && crate::executor::shell_options::stdout_capture_budget_armed()
            && {
                #[cfg(unix)]
                {
                    true
                }
                #[cfg(not(unix))]
                {
                    matches!(
                        crate::builtins::trap::get_trap_action(
                            &self.shell_state.env_vars,
                            "SIGPIPE"
                        ),
                        Some(action) if action.is_empty()
                    )
                }
            };
        let mut procsub_captures = Vec::new();
        let mut procsub_writers = HashMap::<PathBuf, os_pipe::PipeWriter>::new();
        let mut capture_reader = None;
        let mut capture_generation = 0usize;
        let mut capture_writer: Option<os_pipe::PipeWriter> = None;
        let mut realize = |slot: &ExternalStdioSlot,
                           is_fd1: bool|
         -> Result<Option<Stdio>, ExecuteError> {
            Ok(match slot {
                ExternalStdioSlot::Null | ExternalStdioSlot::EnvChannelFile => {
                    // EnvChannelFile only reaches tracked_high_fds (fd
                    // >= 3), never the realized fd 1/2 slots.
                    Some(Stdio::null())
                }
                ExternalStdioSlot::LiveStderr => {
                    if is_fd1 {
                        Some(dup_process_handle(2)?.into_stdio())
                    } else {
                        None
                    }
                }
                ExternalStdioSlot::RealStdoutSnapshot => Some(dup_process_handle(1)?.into_stdio()),
                ExternalStdioSlot::LiveStdout => {
                    if capture_active {
                        if let Some(stream) = live_capture_stream {
                            // rubash#5080: when the active capture frame streams to
                            // a live pipeline stage pipe, hand the child a direct
                            // duplicate of that pipe's write end (GNU execute_cmd.c
                            // execute_pipeline). Buffering through a fresh os_pipe
                            // would hold output until exit, OOM on endless producers
                            // (`f() { yes; }; f | head -1`), and surface EPIPE as
                            // `pipeline consumer closed the pipe` with status 1
                            // instead of the child's own SIGPIPE status 141.
                            let dup = crate::fd::duplicate_handle_for_stdio(stream)
                                .map_err(ExecuteError::IoError)?;
                            Some(crate::fd::handle_to_redirect_file(dup).into_stdio())
                        } else if dead_pipe_closed_stdout {
                            // rubash#5080: dead-pipe stage (`f | true`) — give the
                            // child a write end whose read end is already closed so
                            // it receives real kernel SIGPIPE (silent 141) or EPIPE
                            // (under `trap '' PIPE`) immediately instead of draining
                            // to EOF / OOMing.
                            let writer = match capture_writer.as_ref() {
                                Some(writer) => writer,
                                None => {
                                    let (reader, writer) =
                                        os_pipe::pipe().map_err(ExecuteError::IoError)?;
                                    drop(reader);
                                    capture_writer.insert(writer)
                                }
                            };
                            let Ok(clone) = writer.try_clone() else {
                                return Ok(None);
                            };
                            Some(Stdio::from(clone))
                        } else {
                            let writer = match capture_writer.as_ref() {
                                Some(writer) => writer,
                                None => {
                                    let (reader, writer) =
                                        os_pipe::pipe().map_err(ExecuteError::IoError)?;
                                    capture_reader = Some(reader);
                                    capture_generation =
                                        crate::executor::shell_options::stdout_capture_generation();
                                    capture_writer.insert(writer)
                                }
                            };
                            let Ok(clone) = writer.try_clone() else {
                                return Ok(None);
                            };
                            Some(Stdio::from(clone))
                        }
                    } else if is_fd1 {
                        None
                    } else {
                        Some(dup_process_handle(1)?.into_stdio())
                    }
                }
                // execute_cmd.c:5884 execute_disk_command installs real
                // descriptors before exec. Only the winning slots need
                // pipes. Dups share a writer to preserve merge order.
                ExternalStdioSlot::Procsub(path, file) => {
                    let writer = match procsub_writers.entry(path.clone()) {
                        std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
                        std::collections::hash_map::Entry::Vacant(entry) => {
                            let Some(carrier) = file.as_file() else {
                                return Ok(None);
                            };
                            let (reader, writer) = os_pipe::pipe()?;
                            procsub_captures.push((reader, carrier.try_clone()?));
                            entry.insert(writer)
                        }
                    };
                    Some(Stdio::from(writer.try_clone()?))
                }
                ExternalStdioSlot::Handle(file) => match file.try_clone() {
                    Ok(clone) => Some(clone.into_stdio()),
                    Err(_) => return Ok(None),
                },
            })
        };

        let stdout_slot = slots
            .get(&1)
            .map(|slot| slot.try_clone())
            .unwrap_or(Some(ExternalStdioSlot::LiveStdout))
            .unwrap_or(ExternalStdioSlot::LiveStdout);
        let stderr_slot = slots
            .get(&2)
            .map(|slot| slot.try_clone())
            .unwrap_or(Some(ExternalStdioSlot::LiveStderr))
            .unwrap_or(ExternalStdioSlot::LiveStderr);
        let stdout = realize(&stdout_slot, true)?;
        let stderr = realize(&stderr_slot, false)?;
        // rubash#2378: a Null fd 1/2 slot is a CLOSED descriptor in GNU
        // (an ambient `exec >&-` binding, a moved-from dup source) —
        // realize it as inherit + pre_exec close, not as a null device
        // whose writes would silently succeed in the child.
        #[cfg(unix)]
        let (stdout, stderr, closed_fds) = {
            let mut closed_fds = Vec::new();
            let stdout = if matches!(stdout_slot, ExternalStdioSlot::Null) {
                closed_fds.push(1u32);
                None
            } else {
                stdout
            };
            let stderr = if matches!(stderr_slot, ExternalStdioSlot::Null) {
                closed_fds.push(2u32);
                None
            } else {
                stderr
            };
            (stdout, stderr, closed_fds)
        };
        #[cfg(not(unix))]
        let closed_fds: Vec<u32> = Vec::new();
        Ok(Some(ExternalStdioPlan {
            stdout,
            stderr,
            capture_reader,
            capture_generation,
            procsub_captures,
            closed_fds,
        }))
    }
}
