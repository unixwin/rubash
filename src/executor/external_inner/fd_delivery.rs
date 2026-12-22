use super::fd_setup::*;
use super::*;

impl Executor {
    #[cfg(unix)]
    pub(in crate::executor) fn ambient_fd_pins_for(
        &self,
        cmd: &crate::parser::CommandNode,
    ) -> AmbientFdPins {
        self.ambient_fd_pins_with_redirects(&cmd.redirects)
    }

    /// rubash#3201: the ambient pin set for a spawn face that has no
    /// CommandNode redirect list to consult — the command-substitution
    /// shortcut spawner (command_substitution_values::
    /// run_external_command_substitution), whose body is a word list,
    /// not a parsed command. Its stdio redirects name only fds 0-2, so
    /// no ambient slot >= 3 is rebound by the body itself and the
    /// empty redirect list is the honest input. Before this face
    /// existed, the shortcut spawner registered NO pins at all: a
    /// trivial `x=$(external …)` body deterministically delivered zero
    /// ambient descriptors (measured 20/20 missing on the base tree),
    /// while a non-trivial body fell through to the full executor and
    /// delivered them — the path-selection split the issue mistook
    /// for timing instability. GNU has no such split:
    /// subst.c:7143 command_substitute forks, and the forked child
    /// inherits the shell's descriptor set at its numbers.
    #[cfg(unix)]
    pub(in crate::executor) fn ambient_fd_pins_unbound(&self) -> AmbientFdPins {
        self.ambient_fd_pins_with_redirects(&[])
    }

    /// rubash#3997 (captain graft): whether `fd` currently names a
    /// walk undo-save slot materialized into the fd table — the
    /// current exec walk's saves (exec_walk_save_slots) or the
    /// current compound list's binder saves (compound_binder_saves).
    /// A save is walk-local currency / scope restore state, not a
    /// live binding: GNU's save descriptors are close-on-exec and
    /// never reach a child, so every ambient delivery scan must
    /// skip them. A save of a /dev/full binding clones the
    /// symbolic FullDevice endpoint into the slot and a save of a
    /// file binding clones its handle; delivering the clone hands
    /// the child a descriptor at a number the shell never bound
    /// for it (captain probe sv2/sv3/sv4/sv6/sv7: the child saw
    /// `10 -> /dev/full` resp. `10 -> <the saved file>` where GNU
    /// delivers nothing at the slot). The registration-as-identity
    /// rule, twin of the rubash#3998 checks in
    /// close_persistent_output_fd / close_orphaned_process_fd.
    pub(in crate::executor) fn fd_is_walk_save_slot(&self, fd: u32) -> bool {
        if self.exec_walk_save_slots.contains(&fd) {
            return true;
        }
        match &self.compound_binder_saves {
            Some((_, _, saves)) => saves.iter().any(|(_, slot, _)| *slot == fd),
            None => false,
        }
    }

    #[cfg(unix)]
    fn ambient_fd_pins_with_redirects(
        &self,
        redirects: &[crate::parser::Redirect],
    ) -> AmbientFdPins {
        let mut delivery = AmbientFdPins::default();
        for (fd, entry) in &self.fd_table.entries {
            if *fd < 3 || entry.closed {
                continue;
            }
            if self.fd_is_walk_save_slot(*fd) {
                continue;
            }
            if let Some(redirect) = redirects.iter().find(|redirect| redirect.fd == Some(*fd)) {
                // The command rebinds this slot itself (see the doc
                // comment); only the injected-group case falls through
                // and pins the entry that already is its binding.
                if !crate::executor::support_names::is_injected_group_redirect(redirect) {
                    continue;
                }
            }
            let take = |endpoint: Option<&Rc<crate::executor::fd_table::FileFd>>,
                        pins: &mut Vec<(std::os::unix::io::RawFd, u32)>| {
                if let Some(file) = endpoint {
                    let pin = (file.handle, *fd);
                    if !pins.contains(&pin) {
                        pins.push(pin);
                    }
                }
            };
            let resolved_read = entry
                .read
                .as_ref()
                .map(crate::executor::fd_table::FdReadEndpoint::resolve_promoted);
            take(
                resolved_read.as_ref().and_then(|read| match read {
                    crate::executor::fd_table::FdReadEndpoint::File(file) => Some(file),
                    crate::executor::fd_table::FdReadEndpoint::CoprocStdout { fd, .. } => Some(fd),
                    _ => None,
                }),
                &mut delivery.pins,
            );
            take(
                entry.write.as_ref().and_then(|write| match write {
                    crate::executor::fd_table::FdWriteEndpoint::File(file) => Some(file),
                    crate::executor::fd_table::FdWriteEndpoint::CoprocStdin { fd, .. } => Some(fd),
                    _ => None,
                }),
                &mut delivery.pins,
            );
            // rubash#3997: a symbolic device write endpoint carries no
            // handle to pin — record the materialization instead: the
            // pin pass opens the device in the child (see
            // AmbientDevicePin). The entry's read arm decides the open
            // mode (`<>` is O_RDWR, GNU's one redir_open result).
            if matches!(
                entry.write.as_ref(),
                Some(crate::executor::fd_table::FdWriteEndpoint::FullDevice)
            ) {
                delivery
                    .devices
                    .push(AmbientDevicePin::full_device(entry.read.is_some(), *fd));
            }
            // rubash#2212: standard-stream endpoints (an `N>&1` /
            // `N<&0` dup) carry no FileFd — the process standard
            // descriptor backs the pin, and dup2'ing it onto the
            // slot in the child is exactly GNU's fork inheritance
            // for that descriptor.
            if let Some(read) = &entry.read {
                if let Some((handle, _label)) = read.standard_backing() {
                    delivery.push_standard_backing_pin(handle, *fd);
                }
            }
            if let Some(write) = &entry.write {
                // rubash#4535: when a numbered fd was bound to stdout inside a
                // live `$(...)` capture scope (e.g. `$( { bash -c 'echo c >&3'; } 3>&1 )`),
                // pin the capture scope's pipe write end instead of the process
                // stdout so the child's writes land in the capture buffer.
                if matches!(write, crate::executor::fd_table::FdWriteEndpoint::Stdout) {
                    if let Some(file) = self
                        .capture_bound_stream_write_end(*fd)
                        .or_else(|| self.capture_bound_stdout_write_end(*fd))
                    {
                        delivery.push_standard_backing_pin(file.handle, *fd);
                    } else if let Some((handle, _label)) = write.standard_backing() {
                        delivery.push_standard_backing_pin(handle, *fd);
                    }
                } else if let Some((handle, _label)) = write.standard_backing() {
                    delivery.push_standard_backing_pin(handle, *fd);
                }
            }
        }
        delivery
    }

    /// rubash#2292: deliver the fd table's ambient Text endpoints
    /// to a spawn. A Text endpoint is a heredoc / here-string body
    /// bound into the table by an enclosing face — a brace group's,
    /// function's, or script's redirects, applied scoped by
    /// bind_numbered_heredoc_redirects, or a persistent `exec`
    /// binding. The ambient stamp in apply_external_fd_delivery and
    /// ambient_fd_pins_for only carry endpoints backed by a real
    /// handle; a Text endpoint has none, so a spawned grandchild
    /// inherited nothing at the slot and read EBADF where GNU's
    /// forked child inherits the descriptor here_document_to_fd
    /// created (redir.c:423, applied by do_redirections,
    /// redir.c:237). The {var} channel solved the same problem for
    /// its own bindings (#2272) by materializing the snapshot into
    /// a carrier file; this pass is that materialization for
    /// ambient bindings, in the one shared delivery segment.
    ///
    /// The skip rules preserve the owner-tag rationale documented
    /// on ambient_fd_pins_for (2026-09-29): a slot the command's
    /// OWN redirect list binds is the walk's to deliver —
    /// materializing the ambient body there would clobber the
    /// command's binding with the outer one. The same holds for a
    /// slot named by the command's own heredoc_redirects (those
    /// bindings deliver from their entries directly) and for a
    /// slot a {var} redirect of this command claims (the applier
    /// bound it; the {var} delivery arms own it). Injected group
    /// redirects fall through, exactly as in ambient_fd_pins_for:
    /// the table entry already IS the command's binding.
    /// Process-substitution endpoints are not snapshots to
    /// materialize — a live producer pipe must reach the child as
    /// itself — and a slot also carrying a write endpoint keeps
    /// today's composed behavior; both stay untouched.
    fn deliver_ambient_text_endpoints(
        &mut self,
        cmd: &CommandNode,
        process: &mut Command,
        command_fd_pins: &mut FdPinVec,
        parent_side_dups: &mut Vec<crate::fd::HANDLE>,
        fd_carriers: &mut Vec<(crate::fd::HANDLE, u32)>,
    ) {
        let mut slots: Vec<u32> = Vec::new();
        for (fd, entry) in &self.fd_table.entries {
            if *fd < 3 || entry.closed || entry.write.is_some() {
                continue;
            }
            if self.fd_is_walk_save_slot(*fd) {
                continue;
            }
            if !matches!(
                entry
                    .read
                    .as_ref()
                    .map(crate::executor::fd_table::FdReadEndpoint::resolve_promoted),
                Some(crate::executor::fd_table::FdReadEndpoint::Text(_))
            ) {
                continue;
            }
            if let Some(redirect) = cmd
                .redirects
                .iter()
                .find(|redirect| redirect.fd == Some(*fd))
            {
                if !crate::executor::support_names::is_injected_group_redirect(redirect) {
                    continue;
                }
            }
            if cmd
                .heredoc_redirects
                .iter()
                .any(|redirect| redirect.fd == Some(*fd))
            {
                continue;
            }
            let var_claimed = cmd
                .redirects
                .iter()
                .filter_map(|redirect| redirect.fd_var.as_deref())
                .chain(
                    cmd.heredoc_redirects
                        .iter()
                        .filter_map(|redirect| redirect.fd_var.as_deref()),
                )
                .any(|name| self.dynamic_fd_variable_value(name) == Some(*fd));
            if var_claimed {
                continue;
            }
            slots.push(*fd);
        }
        for fd in slots {
            self.deliver_fd_var_text_binding(
                fd,
                fd,
                process,
                command_fd_pins,
                parent_side_dups,
                fd_carriers,
            );
        }
    }

    /// rubash#1688: register the ambient-fd pin on a stage process built
    /// by hand in the pipeline spawn loops (they bypass
    /// spawn_external_process, so without this a pipeline member sees
    /// EBADF on every ambient descriptor).
    #[cfg(unix)]
    pub(in crate::executor) fn attach_ambient_fd_pins(
        &self,
        cmd: &crate::parser::CommandNode,
        process: &mut std::process::Command,
    ) -> Vec<crate::fd::HANDLE> {
        let delivery = self.ambient_fd_pins_for(cmd);
        let backing_dups = delivery.backing_dups.clone();
        if !delivery.is_empty() {
            use std::os::unix::process::CommandExt;
            // SAFETY: same contract as the spawn_external_process
            // registration — the closure runs only in the forked child
            // before exec and only dup2/closes raw descriptors and
            // opens the recorded device spellings.
            unsafe {
                process.pre_exec(move || {
                    pin_ambient_fds_in_child(&delivery.pins, &delivery.devices).map(|_| ())
                });
            }
        }
        backing_dups
    }

    #[cfg(not(unix))]
    pub(in crate::executor) fn attach_ambient_fd_pins(
        &self,
        _cmd: &crate::parser::CommandNode,
        _process: &mut std::process::Command,
    ) -> Vec<crate::fd::HANDLE> {
        Vec::new()
    }

    /// rubash#2308: the Text half of the ambient delivery for a stage
    /// process built by hand in the pipeline spawn loops. Those loops
    /// register the handle-backed ambient pins through
    /// attach_ambient_fd_pins, but a Text endpoint (heredoc /
    /// here-string body) has no handle to pin — #2292 taught the
    /// sequential faces to materialize it (deliver_ambient_text_endpoints,
    /// inside apply_external_fd_delivery), and the concurrent loops
    /// never ran that pass, so a concurrent stage saw EBADF on every
    /// ambient heredoc descriptor. This runs the SAME pass — same slot
    /// selection, same skip rules, no stage-local copy — registers its
    /// pins as a second pre_exec closure (closures compose:
    /// spawn_external_process stacks the delivery, signal-reset and
    /// /dev/fd closures on one Command), and returns the parent-side
    /// duplicates for the caller to close once its spawn resolves —
    /// the apply_external_fd_delivery contract. The carrier files
    /// themselves live in procsub_adhoc_carriers and die at
    /// finish_process_substitutions, after every stage of the pipeline
    /// has been reaped; the only per-stage artifact is the dup, whose
    /// required lifetime is exactly the one spawn (fork copies the
    /// parent's table; CreateProcess inherits inheritable handles at
    /// the call). GNU materializes the body once (redir.c:423
    /// here_document_to_fd) and every forked pipeline element inherits
    /// the descriptor (redir.c:237 do_redirections; execute_cmd.c:2620
    /// execute_pipeline); the per-spawn snapshot carrier is the
    /// standing #2272/#2292 delivery model, not a new compromise.
    pub(in crate::executor) fn attach_ambient_text_delivery(
        &mut self,
        cmd: &CommandNode,
        process: &mut Command,
    ) -> Vec<crate::fd::HANDLE> {
        let mut command_fd_pins: FdPinVec = Vec::new();
        let mut parent_side_dups: Vec<crate::fd::HANDLE> = Vec::new();
        // rubash#2688: the carriers this pass's text bindings stamp,
        // as (dup, slot) pairs — the pre_exec wrapper below retires
        // each carrier whose slot the pin pass installed, so a
        // heredoc body does not also surface at the carrier's own
        // number in a foreign child.
        let mut fd_carriers: Vec<(crate::fd::HANDLE, u32)> = Vec::new();
        self.deliver_ambient_text_endpoints(
            cmd,
            process,
            &mut command_fd_pins,
            &mut parent_side_dups,
            &mut fd_carriers,
        );
        #[cfg(unix)]
        if !command_fd_pins.is_empty() {
            use std::os::unix::process::CommandExt;
            // SAFETY: same contract as the attach_ambient_fd_pins
            // registration — the closure runs only in the forked child
            // before exec and only dup2/closes raw descriptors.
            unsafe {
                process.pre_exec(move || {
                    pin_ambient_fds_and_close_carriers(&command_fd_pins, &[], &fd_carriers, &[])
                });
            }
        }
        parent_side_dups
    }

    /// rubash#2255: deliver a command's fd bindings to a hand-built
    /// child process — the segment of spawn_external_process that
    /// (1) stamps every fd-table entry >= 3 through the __RUBASH_FD_*
    /// env channel, (2) opens the command's OWN numbered (fd >= 3)
    /// redirects and stamps/pins them the same way, and (3) registers
    /// the unix pre_exec pin that dup2's the ambient + own descriptors
    /// onto their slot numbers. GNU runs ONE ordered do_redirections
    /// walk in every forked child (redir.c:237 do_redirections;
    /// execute_cmd.c:2620 execute_pipeline forks every element
    /// through the same machinery), so a hand-built pipeline stage
    /// needs exactly this segment, not a stage-local copy:
    /// spawn_external_process (simple commands) and
    /// execute_external_pipeline_stage_inner (sequential pipeline
    /// stages) share it. Returns the parent-side inheritable
    /// duplicates the caller closes once its spawn resolves (the
    /// child holds its own copies).
    ///
    /// The pin registration rides inside the helper so both callers
    /// register identically; spawn_external_process's signal-reset
    /// pre_exec (rubash#229) therefore registers after the pin
    /// instead of before it — the two closures are independent (one
    /// only dup2/closes descriptors, the other only resets signal
    /// dispositions), so their relative order is inert.
    pub(in crate::executor) fn apply_external_fd_delivery(
        &mut self,
        cmd: &CommandNode,
        process: &mut Command,
        stage_stdio: Option<&StageStdioContext>,
        preopened: Option<
            &mut std::collections::HashMap<usize, std::rc::Rc<crate::executor::fd_table::FileFd>>,
        >,
    ) -> Vec<crate::fd::HANDLE> {
        let delivery = self.collect_external_fd_delivery(cmd, process, stage_stdio, preopened);
        delivery.pins.register(process);
        delivery.parent_side_dups
    }

    /// rubash#3311: the body of apply_external_fd_delivery with the
    /// unix pin registration handed back instead of registered — the
    /// exec builtin's spawn builds its child Command inside the
    /// builtin layer (builtins/exec.rs external_exec_process), so it
    /// collects the delivery here and replays it onto that Command
    /// through ChildFdSetup. `preopened` carries descriptions a
    /// caller's own ordered walk already opened for this list, by
    /// redirect position (the exec spawn walk opens every output
    /// target at its own position — redir.c:237 do_redirections —
    /// and must not have the target opened a second time here: a
    /// second open re-truncates, and under noclobber it fails).
    pub(in crate::executor) fn collect_external_fd_delivery(
        &mut self,
        cmd: &CommandNode,
        process: &mut Command,
        stage_stdio: Option<&StageStdioContext>,
        mut preopened: Option<
            &mut std::collections::HashMap<usize, std::rc::Rc<crate::executor::fd_table::FileFd>>,
        >,
    ) -> ExternalFdDelivery {
        // rubash#180: GNU's forked disk-command child inherits every fd >= 3
        // the command opened (`"$SH" -c 'echo hi >&3' 3>f` writes f) or that
        // a persistent `exec 3>f` bound in the parent. std::process::Command
        // cannot attach numbered descriptors, so route the binding through
        // the __RUBASH_FD_* env-key channel the background-spawn path and
        // the child's startup (init.rs) already speak: duplicate each handle
        // as a fresh INHERITABLE handle (the shared slot's inherit flag is
        // never touched, so no cross-spawn race), name it in the child's
        // environment, and close the parent-side duplicate after the spawn —
        // exactly GNU's open->fork->close-unwind shape. Non-rubash children
        // simply see one extra env var (same limitation the background path
        // documents).
        let mut parent_side_dups: Vec<crate::fd::HANDLE> = Vec::new();
        // rubash#2688: (dup, slot) pairs for every inheritable
        // carrier duplicate this delivery stamps, plus carriers a
        // {var} close revoked (their stamps and pins are gone, so
        // nothing can adopt them). The pre_exec wrapper at the end
        // retires each carrier whose slot the pin pass installed.
        let mut fd_carriers: Vec<(crate::fd::HANDLE, u32)> = Vec::new();
        let mut dead_carriers: Vec<crate::fd::HANDLE> = Vec::new();
        // rubash#2272/#2281: this command's deferred {var} closes
        // (close-form targets and move-form dup sources, recorded by
        // the dynamic-fd applier in fd_var_pending_closes with their
        // redirect-list positions) are performed in the table
        // POSITIONALLY during the delivery walk below - GNU applies
        // them in the fork, in list order (redir.c:237), so a close
        // revokes what earlier entries delivered at its slot and a
        // later entry's dup source is still open at its own turn if
        // its position precedes the close. The snapshots taken as
        // each close applies are what undo_child_fd_var_redirects
        // restores afterwards; the parent's bindings survive the
        // command. The ambient stamp loop below runs first and stamps
        // every open slot - a close applied later in the walk revokes
        // its slot's stamps again (apply_pending_close_at).
        let pending_closes = std::mem::take(&mut self.fd_var_pending_closes);
        let mut pending_close_idx = 0usize;
        for (fd, entry) in &self.fd_table.entries {
            if *fd < 3 || entry.closed {
                continue;
            }
            if self.fd_is_walk_save_slot(*fd) {
                continue;
            }
            let pass = |endpoint: Option<&Rc<crate::executor::fd_table::FileFd>>,
                        write: bool,
                        process: &mut Command,
                        dups: &mut Vec<crate::fd::HANDLE>,
                        carriers: &mut Vec<(crate::fd::HANDLE, u32)>| {
                let Some(file) = endpoint else {
                    return;
                };
                let Ok(dup) = crate::fd::duplicate_handle_inheritable(file.handle) else {
                    return;
                };
                process.env(
                    format!("__RUBASH_FD_{}HANDLE_{fd}", if write { "W" } else { "" }),
                    format!("{dup:#x}"),
                );
                process.env(
                    format!("__RUBASH_FD_{}PATH_{fd}", if write { "W" } else { "" }),
                    file.path.to_string_lossy().into_owned(),
                );
                dups.push(dup);
                carriers.push((dup, *fd));
            };
            let resolved_read = entry
                .read
                .as_ref()
                .map(crate::executor::fd_table::FdReadEndpoint::resolve_promoted);
            pass(
                resolved_read.as_ref().and_then(|read| match read {
                    crate::executor::fd_table::FdReadEndpoint::File(file) => Some(file),
                    _ => None,
                }),
                false,
                process,
                &mut parent_side_dups,
                &mut fd_carriers,
            );
            pass(
                entry.write.as_ref().and_then(|write| match write {
                    crate::executor::fd_table::FdWriteEndpoint::File(file) => Some(file),
                    _ => None,
                }),
                true,
                process,
                &mut parent_side_dups,
                &mut fd_carriers,
            );
            // rubash#4535: stamp ambient standard-stream endpoints (`exec 3>&1`,
            // `exec 3>&2`, `exec 3<&0`) and capture-bound stdout aliases onto
            // the `__RUBASH_FD_*` env channel so Windows child shells (and
            // rubash children restoring their fd table from env) inherit them
            // instead of failing with `Bad file descriptor`.
            if !matches!(
                entry.read.as_ref(),
                Some(crate::executor::fd_table::FdReadEndpoint::File(_))
            ) {
                if let Some((handle, label)) =
                    entry.read.as_ref().and_then(|read| read.standard_backing())
                {
                    #[cfg(windows)]
                    let usable = handle != 0;
                    #[cfg(not(windows))]
                    let usable = true;
                    if usable {
                        if let Ok(dup) = crate::fd::duplicate_handle_inheritable(handle) {
                            process.env(format!("__RUBASH_FD_HANDLE_{fd}"), format!("{dup:#x}"));
                            process.env(format!("__RUBASH_FD_PATH_{fd}"), label);
                            parent_side_dups.push(dup);
                            fd_carriers.push((dup, *fd));
                        }
                    }
                }
            }
            if !matches!(
                entry.write.as_ref(),
                Some(
                    crate::executor::fd_table::FdWriteEndpoint::File(_)
                        | crate::executor::fd_table::FdWriteEndpoint::FullDevice
                )
            ) {
                let capture_file = if matches!(
                    entry.write.as_ref(),
                    Some(crate::executor::fd_table::FdWriteEndpoint::Stdout)
                ) {
                    self.capture_bound_stream_write_end(*fd)
                        .or_else(|| self.capture_bound_stdout_write_end(*fd))
                } else {
                    None
                };
                if let Some(file) = capture_file {
                    if let Ok(dup) = crate::fd::duplicate_handle_inheritable(file.handle) {
                        process.env(format!("__RUBASH_FD_WHANDLE_{fd}"), format!("{dup:#x}"));
                        process.env(
                            format!("__RUBASH_FD_WPATH_{fd}"),
                            file.path.to_string_lossy().into_owned(),
                        );
                        parent_side_dups.push(dup);
                        fd_carriers.push((dup, *fd));
                    }
                } else if let Some((handle, label)) = entry
                    .write
                    .as_ref()
                    .and_then(|write| write.standard_backing())
                {
                    #[cfg(windows)]
                    let usable = handle != 0;
                    #[cfg(not(windows))]
                    let usable = true;
                    if usable {
                        if let Ok(dup) = crate::fd::duplicate_handle_inheritable(handle) {
                            process.env(format!("__RUBASH_FD_WHANDLE_{fd}"), format!("{dup:#x}"));
                            process.env(format!("__RUBASH_FD_WPATH_{fd}"), label);
                            parent_side_dups.push(dup);
                            fd_carriers.push((dup, *fd));
                        }
                    }
                }
            }
            // rubash#3997: a symbolic device write endpoint has no
            // handle to stamp — materialize the device itself for the
            // env channel (the AmbientDevicePin the pin assembly
            // below records covers fd placement in the child; this
            // stamp is what a rubash child restores its fd table
            // from). GNU's forked child inherits the descriptor
            // redir_open produced (redir.c:725); an independent open
            // of the device is indistinguishable (the
            // open_spawn_full_device precedent, rubash#3985). Where
            // no device backs the spelling the slot stays
            // undelivered, as before.
            if matches!(
                entry.write.as_ref(),
                Some(crate::executor::fd_table::FdWriteEndpoint::FullDevice)
            ) {
                if let Some(file) =
                    crate::executor::external_redirects::open_spawn_full_device("/dev/full", false)
                {
                    #[cfg(unix)]
                    let raw = {
                        use std::os::unix::io::AsRawFd;
                        file.as_raw_fd()
                    };
                    #[cfg(windows)]
                    let raw = {
                        use std::os::windows::io::AsRawHandle;
                        file.as_raw_handle() as crate::fd::HANDLE
                    };
                    if let Ok(dup) = crate::fd::duplicate_handle_inheritable(raw) {
                        process.env(format!("__RUBASH_FD_WHANDLE_{fd}"), format!("{dup:#x}"));
                        process.env(format!("__RUBASH_FD_WPATH_{fd}"), "/dev/full");
                        parent_side_dups.push(dup);
                        fd_carriers.push((dup, *fd));
                    }
                }
            }
        }
        // The command's own fd>=3 file redirects are not fd-table entries on
        // the simple-command path (only compounds bind them scoped), so open
        // them here for the child alone: GNU do_redirections opens them in
        // the parent, the fork inherits, and the parent's copy closes at
        // command end (redir.c undo) — the parent's fd table stays untouched.
        // rubash#1686: on Unix each opened descriptor is also recorded as a
        // pin (merged into the pin registration below): the env channel
        // reaches only rubash children, so a foreign child otherwise gets
        // EBADF on the command's own fds even though the file was created.
        let mut command_fd_pins: FdPinVec = Vec::new();
        // rubash#2272: descriptions this walk itself delivered, by
        // slot, so a later {var} dup entry in the same list copies
        // the command's OWN earlier binding (GNU's single ordered
        // walk, redir.c:237 do_redirections) instead of the ambient
        // table entry the dynamic-fd applier resolved against.
        let mut walk_opened: std::collections::HashMap<
            u32,
            std::rc::Rc<crate::executor::fd_table::FileFd>,
        > = std::collections::HashMap::new();
        // rubash#2278: bindings the numbered dup arm below delivers
        // that are not FileFds (stdio sources), by slot, so a later
        // dup entry sourcing that slot chains onto the same binding
        // (see NumberedDupBinding).
        let mut numbered_dup_bindings: std::collections::HashMap<u32, NumberedDupBinding> =
            std::collections::HashMap::new();
        let mut fd_var_claimed: std::collections::HashSet<u32> = std::collections::HashSet::new();
        // rubash#2292: ambient Text endpoints (compound-bound
        // heredoc bodies) have no handle for the stamp above or
        // the pin computation below; materialize and deliver them
        // here, before the walk, so the pass and the walk never
        // deliver the same slot twice (the pass skips every slot
        // the walk owns — see deliver_ambient_text_endpoints).
        self.deliver_ambient_text_endpoints(
            cmd,
            process,
            &mut command_fd_pins,
            &mut parent_side_dups,
            &mut fd_carriers,
        );
        for (position, redirect) in cmd.redirects.iter().enumerate() {
            // rubash#2281: closes recorded at earlier positions take
            // effect before this entry is served - they revoke this
            // slot's earlier deliveries (see apply_pending_close_at)
            // and mark the table entry closed, so a {var} dup below
            // can no longer resolve a source through them.
            while pending_close_idx < pending_closes.len()
                && pending_closes[pending_close_idx].0 < position
            {
                let fd = pending_closes[pending_close_idx].1;
                pending_close_idx += 1;
                apply_pending_close_at(
                    self,
                    process,
                    &mut command_fd_pins,
                    &mut walk_opened,
                    &mut numbered_dup_bindings,
                    &mut fd_carriers,
                    &mut dead_carriers,
                    fd,
                );
            }
            if redirect.fd_var.is_some() {
                self.deliver_fd_var_redirect(
                    cmd,
                    position,
                    redirect,
                    process,
                    &mut command_fd_pins,
                    &mut parent_side_dups,
                    &mut fd_carriers,
                    &walk_opened,
                    &mut fd_var_claimed,
                );
                continue;
            }
            let fd = match redirect.fd {
                Some(fd) if fd >= 3 => fd,
                _ => continue,
            };
            // rubash#2270: `mut` — the heredoc arm further down
            // rewrites `target` to the materialized carrier path.
            let mut target = self.expand_redirect_target(redirect);
            // rubash#2235: a numbered input entry whose target is an
            // fd-alias PATH spelling (/dev/fd/M, /proc/self/fd/M) —
            // above all a streamed list-level input procsub after
            // materialization — binds fd to M's endpoint: GNU
            // services the alias with an open over the alias layer
            // (rubash#1963), which for a file/procsub endpoint yields
            // the endpoint itself. The generic skip below would
            // leave the slot unbound and the child would read EBADF
            // at fd. Only File endpoints are served here (the
            // streamed procsub registration is always one); other
            // endpoint kinds keep the skip.
            if matches!(
                redirect.kind,
                crate::parser::RedirectKind::Input | crate::parser::RedirectKind::ReadWrite
            ) && !redirect_target_is_dup_spelling(&target)
                && (target.starts_with("/dev/fd/") || target.starts_with("/proc/self/fd/"))
            {
                if let Some(alias_fd) = redirect_target_fd(&target) {
                    // rubash#2329: the endpoint GNU's open resolves
                    // is the one bound AT THIS POSITION (redir.c:237
                    // do_redirections) — when this command's own
                    // earlier entries bound the alias fd, the
                    // in-list binding decides (a plain file opens
                    // FRESH); the ambient table serves only unbound
                    // or ambient-chained aliases.
                    let endpoint_file = {
                        use crate::executor::external_setup::InListBinding;
                        let ambient_file =
                            |source_fd: u32| match self.fd_table.read_endpoint(source_fd) {
                                Some(crate::executor::fd_table::FdReadEndpoint::File(file)) => {
                                    Some(file.clone())
                                }
                                _ => None,
                            };
                        match self.in_list_binding(cmd, position, alias_fd) {
                            InListBinding::File(path) => {
                                crate::executor::fd_table::FileFd::open_read(path).ok()
                            }
                            InListBinding::AmbientOf(source_fd) => ambient_file(source_fd),
                            InListBinding::NotBound => ambient_file(alias_fd),
                            InListBinding::Other | InListBinding::Closed => None,
                        }
                    };
                    if let Some(file) = endpoint_file {
                        walk_opened.insert(fd, file.clone());
                        if let Ok(dup) = crate::fd::duplicate_handle_inheritable(file.handle) {
                            #[cfg(unix)]
                            command_fd_pins.push((dup, fd));
                            process.env(format!("__RUBASH_FD_HANDLE_{fd}"), format!("{dup:#x}"));
                            process.env(
                                format!("__RUBASH_FD_PATH_{fd}"),
                                file.path.to_string_lossy().into_owned(),
                            );
                            parent_side_dups.push(dup);
                            fd_carriers.push((dup, fd));
                        }
                    }
                }
                continue;
            }
            // rubash#2278: a numbered dup entry (`3<&0`, `4>&3`,
            // `3>&1`) — GNU's ordered walk services it with a dup2
            // of the source AS BOUND AT THIS POSITION
            // (redir.c:237 do_redirections; redir.c:1138
            // do_redirection_internal, the dup2 itself at :1193),
            // and the generic skip below would leave the slot
            // unbound in the child (EBADF). Plain (non-move) dup
            // spellings resolve through deliver_numbered_dup; move
            // spellings (`4<&3-`) keep the fall-through they have
            // today.
            if matches!(
                redirect.kind,
                crate::parser::RedirectKind::DuplicateInput
                    | crate::parser::RedirectKind::DuplicateOutput,
            ) && redirect_target_is_dup_spelling(&target)
            {
                if let Some(source_fd) = redirect_target_fd(&target) {
                    self.deliver_numbered_dup(
                        cmd,
                        position,
                        redirect,
                        fd,
                        source_fd,
                        process,
                        &mut command_fd_pins,
                        &mut parent_side_dups,
                        &mut fd_carriers,
                        &mut walk_opened,
                        &mut numbered_dup_bindings,
                        stage_stdio,
                        preopened.as_deref(),
                    );
                    continue;
                }
            }
            // rubash#2295: a numbered OUTPUT entry whose target is
            // an fd-alias PATH spelling (`3>/dev/fd/6`) — GNU
            // services the alias with an open over the alias layer
            // (redir.c:725 redir_open via do_redirections,
            // redir.c:237), which for a regular-file endpoint is a
            // FRESH open of that file (rubash#2256; the stdio faces
            // gained the same resolver in rubash#2285). The generic
            // skip below would leave the slot unbound — the child
            // gets EBADF while the parent-side routing probe has
            // already truncated the target. Serve the fresh open
            // through the same stamp/pin channels as the ordinary
            // file arm below; an open failure skips the same way
            // that arm's does (the redirect preflights already
            // reported it). A resolver miss (non-regular endpoint)
            // falls through to the skip, as before.
            if matches!(
                redirect.kind,
                crate::parser::RedirectKind::Output
                    | crate::parser::RedirectKind::Append
                    | crate::parser::RedirectKind::ClobberOutput
            ) && !redirect_target_is_dup_spelling(&target)
                && (target.starts_with("/dev/fd/") || target.starts_with("/proc/self/fd/"))
            {
                let alias_path = redirect_target_fd(&target).and_then(|alias_fd| {
                    // rubash#2329: an in-list file binding at this
                    // position (redir.c:237) is what the spelling
                    // opens; the ambient resolver serves only
                    // unbound / ambient-chained aliases.
                    use crate::executor::external_setup::InListBinding;
                    match self.in_list_binding(cmd, position, alias_fd) {
                        InListBinding::File(path) => Some(path),
                        InListBinding::AmbientOf(source_fd) => self.fd_alias_reopen_path(source_fd),
                        InListBinding::NotBound => self.fd_alias_reopen_path(alias_fd),
                        InListBinding::Other | InListBinding::Closed => None,
                    }
                });
                if let Some(path) = alias_path {
                    if let Ok(file) = self.open_fresh_alias_file(
                        &path,
                        &target,
                        redirect.append,
                        redirect.clobber,
                    ) {
                        let raw = file.as_raw();
                        self.stamp_child_fd_handle(
                            process,
                            &mut command_fd_pins,
                            &mut parent_side_dups,
                            &mut fd_carriers,
                            fd,
                            true,
                            raw,
                            path.to_string_lossy().into_owned(),
                        );
                        if let Ok(clone) = file.try_clone() {
                            walk_opened.insert(
                                fd,
                                crate::executor::fd_table::FileFd::from_redirect_file(clone, path),
                            );
                        }
                    }
                    continue;
                }
            }
            // rubash#2304: the null device is NOT skipped here. GNU
            // do_redirection_internal hands every file target to
            // redir_open (redir.c:949), and /dev/null is not one of
            // redir.c's special filenames, so it takes the plain open
            // with the kind's flags (redir.c:745; `<>` is
            // O_RDWR|O_CREAT, make_cmd.c:682) and the descriptor is
            // delivered like any file's. The #180 skip predates the
            // classified open ladders; all three arms below now own
            // the null class explicitly and return a real descriptor
            // of the mapped device (open_classified_input's null arm,
            // create_redirect_output's null arm,
            // probe_input_redirect_readwrite's NullDevice fall-through
            // to the raw mapped open), so dropping the binding here
            // only manufactured EBADF in the child.
            // rubash#3560: a numbered `N>&-` / `N<&-` revokes the
            // slot for THIS child — GNU services it with
            // r_close_this inside the ordered do_redirections walk
            // (redir.c:237; the close itself at redir.c:1239
            // close_buffered_fd), so the ambient stamps the pass
            // above already wrote and any earlier in-list delivery
            // for the slot must be withdrawn exactly like a {var}
            // pending close. The table step snapshots into
            // fd_var_close_restore, so undo_child_fd_var_redirects
            // replays the parent's binding at command end — the
            // close is child-scoped, never a parent `exec N>&-`.
            if is_closed_redirect_target(&target) {
                apply_pending_close_at(
                    self,
                    process,
                    &mut command_fd_pins,
                    &mut walk_opened,
                    &mut numbered_dup_bindings,
                    &mut fd_carriers,
                    &mut dead_carriers,
                    fd,
                );
                continue;
            }
            if redirect_target_fd(&target).is_some() || target.starts_with("<(") {
                continue;
            }
            let mut write = !matches!(
                redirect.kind,
                crate::parser::RedirectKind::Input
                    | crate::parser::RedirectKind::DuplicateInput
                    | crate::parser::RedirectKind::CloseInput
                    | crate::parser::RedirectKind::ReadWrite
            );
            if self.fd_table.entries.contains_key(&fd)
                && crate::executor::support_names::is_injected_group_redirect(redirect)
            {
                // The table entry already IS this redirect's binding (a
                // compound applied it to its real descriptors and injected
                // the mirror); re-opening would truncate the shared
                // description. The pin registration below delivers the
                // table entry instead (rubash#1686). A merely ambient
                // entry does NOT skip: the command's binding is the more
                // local one and must win the slot.
                continue;
            }
            // rubash#2235: the fd-0 dup resolution may already have
            // opened this entry's binding (see own_input_bindings):
            // stamp/pin THAT description — one description shared
            // with the child's stdin dup, GNU's dup2 shape — instead
            // of opening the target a second time (a second open of
            // a streamed procsub word would name the producer pipe
            // through the alias layer with a fresh offset, and a
            // plain file would restart at offset 0).
            // Merge-order note (#2235 × #2270): this lookup runs
            // BEFORE the heredoc arm below on purpose. A heredoc /
            // here-string entry still classifies as `write` at this
            // point, so it can never claim a stash. Since #2292 the
            // dup replay DOES stash a materialized carrier for a
            // heredoc source (own_input_binding_before's heredoc
            // arm) — that stash belongs to the entry the replay
            // resolved, the last binding of the fd BEFORE the dup:
            // if it is an earlier plain entry, the heredoc arm's own
            // stamp, applied after it in list order, keeps GNU's
            // last-wins for the slot; if it is THIS entry, the arm
            // materializes the same body again for the fd itself
            // (the dup and the fd get independent carriers — the
            // snapshot model's standing cost, where GNU shares one
            // description).
            // rubash#3311: an output entry the caller's own walk
            // already opened at this position (see `preopened`) is
            // stamped/pinned as THAT description, exactly like the
            // input stash.
            // rubash#3875: a ReadWrite entry falls back to the
            // pending channel — the reject gate's probe already
            // performed the entry's one O_RDWR|O_CREAT open and
            // parked the handle (rubash#3828); opening the path
            // again here fails EACCES on a target created without
            // owner-write. `pending_readwrite` marks the stash as
            // THIS entry's own read-write description (not an
            // earlier entry's), so both direction stamps below fire.
            let mut pending_readwrite = false;
            let stashed = if write {
                preopened
                    .as_deref_mut()
                    .and_then(|opened| opened.remove(&position))
            } else {
                match self.own_input_bindings.get(&fd).cloned() {
                    Some(file) => Some(file),
                    None => {
                        if redirect.kind == crate::parser::RedirectKind::ReadWrite {
                            let parked = self.take_pending_preopened(position, &target);
                            pending_readwrite = parked.is_some();
                            parked
                        } else {
                            None
                        }
                    }
                }
            };
            if matches!(
                redirect.kind,
                crate::parser::RedirectKind::HereDoc | crate::parser::RedirectKind::HereString
            ) {
                // rubash#2270: a heredoc / here-string entry carries no
                // filename target — `target` is the delimiter word.
                // GNU do_redirection_internal treats r_reading_until /
                // r_deblank_reading_until / r_reading_string like every
                // other input binding at ANY redirector fd:
                // here_document_to_fd (redir.c:423) places the body in
                // a temporary file and the resulting descriptor is
                // dup2'd onto the redirector (redir.c:1065-1072). The
                // spawn-side mirror of that contract: materialize the
                // canonical body text (external_fd_heredoc_input — the
                // same ladder the /dev/fd operand and <&N faces use)
                // into a carrier file, then let the ordinary input arm
                // below open it and deliver it through the same env /
                // pin channels as a file input redirect, so fd 3 and
                // fd 0's body (apply_external_stdin_redirect) obey one
                // installation contract. Without this arm the entry
                // fell into the write bucket and "opened" the delimiter
                // as an output file, leaving the child's fd unbound.
                let Some(body) = self.external_fd_heredoc_input(cmd, fd) else {
                    continue;
                };
                let Ok(carrier) = self.write_process_substitution_temp(&body) else {
                    continue;
                };
                self.shell_state
                    .procsub_adhoc_carriers
                    .borrow_mut()
                    .push(carrier.clone());
                target = carrier.display().to_string();
                write = false;
            }
            // rubash#2298: a `<>` entry classifies as input for the
            // stash lookup above, but its open is neither the input
            // ladder (O_RDONLY — the child then holds a read-only
            // description and a write through the slot fails EBADF)
            // nor the output ladder: GNU r_input_output opens
            // O_RDWR|O_CREAT (make_cmd.c:682; redir.c:725 redir_open)
            // and the single description serves both directions in
            // the child. probe_input_redirect_readwrite is that
            // classified readwrite open (the same ladder the builtin
            // faces probe `<>` with).
            let readwrite = redirect.kind == crate::parser::RedirectKind::ReadWrite;
            let mut opened_file: Option<crate::fd::RedirectFile> = None;
            let raw = if let Some(file) = &stashed {
                file.handle
            } else {
                let opened = if write {
                    if redirect.append {
                        open_redirect_append(&self.session_path(
                            self.redirect_target_filesystem_path_for(redirect, &target),
                        ))
                        .map(crate::fd::RedirectFile::from)
                    } else {
                        self.create_redirect_output_for(Some(redirect), &target, redirect.clobber)
                            .map_err(|error| crate::posix_errors::path_error(&target, error))
                    }
                } else if readwrite {
                    self.probe_input_redirect_readwrite(&target)
                } else {
                    self.open_input_redirect(&target)
                };
                let Ok(file) = opened else {
                    continue;
                };
                let raw = file.as_raw();
                opened_file = Some(file);
                raw
            };
            let Ok(dup) = crate::fd::duplicate_handle_inheritable(raw) else {
                continue;
            };
            #[cfg(unix)]
            command_fd_pins.push((dup, fd));
            let path_label = match &stashed {
                Some(file) => file.path.to_string_lossy().into_owned(),
                None => target.clone(),
            };
            // rubash#2298: a self-opened `<>` description serves
            // both directions, so stamp BOTH env channels with the
            // one dup — the child's startup restore pairs equal
            // HANDLE/WHANDLE values into a single shared FileFd
            // (init.rs), and the pin above already delivers the
            // descriptor itself to foreign children. A stash-backed
            // entry keeps the read-channel stamp only: the stash is
            // an earlier entry's description, whose access mode is
            // that entry's own.
            let stamp_read = !write;
            let stamp_write = write || (readwrite && (opened_file.is_some() || pending_readwrite));
            if stamp_read {
                process.env(format!("__RUBASH_FD_HANDLE_{fd}"), format!("{dup:#x}"));
                process.env(format!("__RUBASH_FD_PATH_{fd}"), path_label.clone());
            }
            if stamp_write {
                process.env(format!("__RUBASH_FD_WHANDLE_{fd}"), format!("{dup:#x}"));
                process.env(format!("__RUBASH_FD_WPATH_{fd}"), path_label);
            }
            parent_side_dups.push(dup);
            fd_carriers.push((dup, fd));
            // rubash#2272: remember the description delivered at this
            // slot for a later {var} dup in the same list (see
            // walk_opened above).
            let walk_file = match (&stashed, &opened_file) {
                (Some(file), _) => Some(file.clone()),
                (None, Some(file)) => file.try_clone().ok().map(|clone| {
                    crate::executor::fd_table::FileFd::from_redirect_file(
                        clone,
                        target.clone().into(),
                    )
                }),
                (None, None) => None,
            };
            if let Some(file) = walk_file {
                walk_opened.insert(fd, file);
            }
            // The parent's own open was transient (GNU closes it after the
            // fork); the dup above is what the child holds.
            drop(opened_file);
        }
        // rubash#2281: closes whose position is the list's last
        // entry (or any defensive remainder) land now, before the
        // heredoc deliveries below and before the ambient pin
        // computation reads the table.
        while pending_close_idx < pending_closes.len() {
            let fd = pending_closes[pending_close_idx].1;
            pending_close_idx += 1;
            apply_pending_close_at(
                self,
                process,
                &mut command_fd_pins,
                &mut walk_opened,
                &mut numbered_dup_bindings,
                &mut fd_carriers,
                &mut dead_carriers,
                fd,
            );
        }
        // rubash#2272: `{var}<<EOF` bindings live in
        // heredoc_redirects, not redirects; the applier installed
        // their bodies as Text endpoints in the fd table. Deliver
        // each at its var's number through the same carrier shape as
        // the redirects-list text arm (deliver_fd_var_redirect).
        for redirect in &cmd.heredoc_redirects {
            let Some(name) = redirect.fd_var.as_deref() else {
                continue;
            };
            let Some(var_fd) = self.dynamic_fd_variable_value(name) else {
                continue;
            };
            fd_var_claimed.insert(var_fd);
            self.deliver_fd_var_text_binding(
                var_fd,
                var_fd,
                process,
                &mut command_fd_pins,
                &mut parent_side_dups,
                &mut fd_carriers,
            );
        }
        // rubash#1626: the env channel above only reaches rubash children
        // (init.rs restores the named handles at startup); a foreign child
        // — the /usr/bin/bash, cat, ls of the report — gets neither the
        // descriptor nor a usable number, and the table's handles are all
        // opened O_CLOEXEC, so nothing leaks through the raw fd space
        // either: every ambient fd bound by `exec N>file` / `exec N<file`
        // / `exec N<>file` fails EBADF there. GNU's fork simply inherits
        // the descriptors at their numbers. Mirror that on Unix with a
        // pre_exec pin (registered below); the pin table itself is
        // computed by ambient_fd_pins_for so hand-built pipeline stage
        // processes inherit the same descriptors (rubash#1688).
        #[cfg(unix)]
        let ambient_delivery = {
            let mut delivery = self.ambient_fd_pins_for(cmd);
            // rubash#1686: the command's own redirect descriptors ride
            // the same registration, appended after the ambient pins so
            // a command binding wins any slot both sides name (the pin
            // helper dup2's in list order).
            delivery.pins.extend(command_fd_pins);
            delivery
        };
        // rubash#1626: pin the ambient descriptors at their slot numbers
        // (see the pin table built above). The caller registers the
        // plan (FdPinPlan::register) before the /dev/fd operand attach
        // so a command-scoped operand pin — the most local binding —
        // wins any slot collision. rubash#2688: the same closure
        // retires the carriers the delivery stamped (see fd_carriers
        // above) once their slots are pinned — a foreign child then
        // sees each file at its slot number only. Carriers of unpinned
        // slots stay open as the rubash-child restore's fallback.
        #[cfg(unix)]
        parent_side_dups.extend(ambient_delivery.backing_dups.iter().copied());
        #[cfg(not(unix))]
        let _ = (&fd_carriers, &dead_carriers);
        ExternalFdDelivery {
            parent_side_dups,
            pins: FdPinPlan {
                #[cfg(unix)]
                pins: ambient_delivery.pins,
                #[cfg(unix)]
                devices: ambient_delivery.devices,
                #[cfg(unix)]
                carriers: fd_carriers,
                #[cfg(unix)]
                dead: dead_carriers,
            },
        }
    }

    /// rubash#2272: the env + pin stamp the numbered walk's tail
    /// performs, factored for the {var} delivery arms: duplicate the
    /// source handle as inheritable, name it in the child's
    /// environment at `fd`, and (on Unix) record the pre_exec pin so
    /// a foreign child receives the raw descriptor at that number —
    /// the same two channels as every other spawn delivery.
    #[allow(clippy::too_many_arguments)]
    fn stamp_child_fd_handle(
        &mut self,
        process: &mut Command,
        command_fd_pins: &mut FdPinVec,
        parent_side_dups: &mut Vec<crate::fd::HANDLE>,
        fd_carriers: &mut Vec<(crate::fd::HANDLE, u32)>,
        fd: u32,
        write: bool,
        raw: crate::fd::HANDLE,
        path_label: String,
    ) {
        let Ok(dup) = crate::fd::duplicate_handle_inheritable(raw) else {
            return;
        };
        #[cfg(unix)]
        command_fd_pins.push((dup, fd));
        #[cfg(not(unix))]
        let _ = &*command_fd_pins;
        process.env(
            format!("__RUBASH_FD_{}HANDLE_{fd}", if write { "W" } else { "" }),
            format!("{dup:#x}"),
        );
        process.env(
            format!("__RUBASH_FD_{}PATH_{fd}", if write { "W" } else { "" }),
            path_label,
        );
        parent_side_dups.push(dup);
        fd_carriers.push((dup, fd));
    }

    /// rubash#2531: stamp ONE resolved description on BOTH env
    /// channels at `fd` — the spawn-side shape of GNU's dup2
    /// (redir.c:1193): the child receives the descriptor itself, and
    /// its startup restore pairs equal HANDLE/WHANDLE values into a
    /// single shared FileFd (init.rs), so both directions move one
    /// offset (the numbered walk's `<>` arm stamps the same way).
    /// A {var} dup resolved against the list's own at-position
    /// bindings must stamp this way: the ambient stamp loop ran
    /// before the walk and already stamped the var's slot from the
    /// applier's AMBIENT copy of the source, and a single-channel
    /// stamp leaves the other channel's ambient value in place — a
    /// `>&N` dup then wrote through the at-position description
    /// while reads still served the ambient one (rubash#2562).
    // wide flat parameter list mirrors the upstream bash call shape
    #[allow(clippy::too_many_arguments)]
    fn stamp_child_fd_description(
        &mut self,
        process: &mut Command,
        command_fd_pins: &mut FdPinVec,
        parent_side_dups: &mut Vec<crate::fd::HANDLE>,
        fd_carriers: &mut Vec<(crate::fd::HANDLE, u32)>,
        fd: u32,
        raw: crate::fd::HANDLE,
        path_label: String,
    ) {
        let Ok(dup) = crate::fd::duplicate_handle_inheritable(raw) else {
            return;
        };
        #[cfg(unix)]
        command_fd_pins.push((dup, fd));
        #[cfg(not(unix))]
        let _ = &*command_fd_pins;
        process.env(format!("__RUBASH_FD_HANDLE_{fd}"), format!("{dup:#x}"));
        process.env(format!("__RUBASH_FD_PATH_{fd}"), path_label.clone());
        process.env(format!("__RUBASH_FD_WHANDLE_{fd}"), format!("{dup:#x}"));
        process.env(format!("__RUBASH_FD_WPATH_{fd}"), path_label);
        parent_side_dups.push(dup);
        fd_carriers.push((dup, fd));
    }

    /// rubash#2272: deliver one `{var}` redirect's binding to the
    /// spawn. The dynamic-fd applier (trap_exec.rs
    /// apply_dynamic_fd_var_redirects) ran ahead of dispatch and
    /// bound the var's descriptor into the fd table — the mirror of
    /// GNU binding in the forked child (redir.c:237 do_redirections;
    /// the {var} assignment proper is redir_varassign, redir.c:1010
    /// and :1113). Delivery then splits by what the applier
    /// installed:
    ///
    /// - File kinds (`<`, `>`, `>>`, `<>`): a File endpoint in the
    ///   table — the ambient stamp/pin in apply_external_fd_delivery
    ///   already delivers it at the var's number. Nothing to add.
    /// - Close forms: the applier recorded the close with this
    ///   entry's position; the delivery walk applies it when the
    ///   walk passes that position (apply_pending_close_at), so the
    ///   ambient stamp is revoked for the slot and the child
    ///   inherits it closed, as GNU's child does. Nothing to add.
    /// - Heredoc / here-string: a Text endpoint — no OS descriptor
    ///   exists to stamp. Materialize the body into a carrier file
    ///   and deliver the carrier at the var's number (the #2270
    ///   shape for numbered heredocs).
    /// - Dup forms: the applier copied the source endpoint into the
    ///   var's slot. A File copy rides the ambient delivery, but a
    ///   text or stdio copy has no stampable handle, and a source
    ///   bound earlier in the command's OWN list was never visible
    ///   to the applier (it resolves against the ambient table
    ///   only). GNU walks ONE ordered list in the child
    ///   (redir.c:237), so deliver_fd_var_dup resolves the source
    ///   here — own list first, then the ambient table.
    // wide flat parameter list mirrors the upstream bash call shape
    #[allow(clippy::too_many_arguments)]
    fn deliver_fd_var_redirect(
        &mut self,
        cmd: &CommandNode,
        position: usize,
        redirect: &crate::parser::Redirect,
        process: &mut Command,
        command_fd_pins: &mut FdPinVec,
        parent_side_dups: &mut Vec<crate::fd::HANDLE>,
        fd_carriers: &mut Vec<(crate::fd::HANDLE, u32)>,
        walk_opened: &std::collections::HashMap<
            u32,
            std::rc::Rc<crate::executor::fd_table::FileFd>,
        >,
        fd_var_claimed: &mut std::collections::HashSet<u32>,
    ) {
        let Some(name) = redirect.fd_var.as_deref() else {
            return;
        };
        match redirect.kind {
            crate::parser::RedirectKind::HereDoc | crate::parser::RedirectKind::HereString => {
                if let Some(var_fd) = self.dynamic_fd_variable_value(name) {
                    fd_var_claimed.insert(var_fd);
                    self.deliver_fd_var_text_binding(
                        var_fd,
                        var_fd,
                        process,
                        command_fd_pins,
                        parent_side_dups,
                        fd_carriers,
                    );
                }
            }
            crate::parser::RedirectKind::DuplicateInput
            | crate::parser::RedirectKind::DuplicateOutput => {
                self.deliver_fd_var_dup(
                    cmd,
                    position,
                    redirect,
                    name,
                    process,
                    command_fd_pins,
                    parent_side_dups,
                    fd_carriers,
                    walk_opened,
                    fd_var_claimed,
                );
            }
            // File kinds and close forms ride the ambient delivery
            // (see the doc comment above).
            _ => {}
        }
    }

    /// rubash#2272: materialize the text body bound at
    /// `snapshot_fd` (a heredoc / here-string body the dynamic-fd
    /// applier stored as a Text endpoint) into a carrier file and
    /// stamp/pin the carrier at `deliver_fd` — the installation the
    /// numbered heredoc arm performs with
    /// external_fd_heredoc_input (#2270), except the body here
    /// comes from the fd table's snapshot: the applier already
    /// expanded it, and a partially consumed persistent binding
    /// delivers its remaining text, as a GNU descriptor positioned
    /// at the same offset would. The two numbers differ only for
    /// the numbered dup arm (#2278), which reads the snapshot at
    /// the dup's source and delivers at the dup's target.
    fn deliver_fd_var_text_binding(
        &mut self,
        snapshot_fd: u32,
        deliver_fd: u32,
        process: &mut Command,
        command_fd_pins: &mut FdPinVec,
        parent_side_dups: &mut Vec<crate::fd::HANDLE>,
        fd_carriers: &mut Vec<(crate::fd::HANDLE, u32)>,
    ) {
        let Some((text, offset)) = self.fd_table.input_snapshot(snapshot_fd) else {
            return;
        };
        let body = text.get(offset.min(text.len())..).unwrap_or("").to_string();
        let Ok(carrier) = self.write_process_substitution_temp(&body) else {
            return;
        };
        self.shell_state
            .procsub_adhoc_carriers
            .borrow_mut()
            .push(carrier.clone());
        let carrier = carrier.display().to_string();
        let Ok(file) = self.open_input_redirect(&carrier) else {
            return;
        };
        let raw = file.as_raw();
        self.stamp_child_fd_handle(
            process,
            command_fd_pins,
            parent_side_dups,
            fd_carriers,
            deliver_fd,
            false,
            raw,
            carrier,
        );
    }

    /// rubash#2272: the descriptor number a `{var}` delivery lands
    /// on: the number the applier recorded in the var when it bound
    /// the entry. When the applier could not bind — its source
    /// resolution sees only the ambient table, and an own-list
    /// source is the case in point — allocate the number the way
    /// the applier's allocator does (fd_table.rs
    /// allocate_dynamic_with_limit): the lowest slot >= 10 free in
    /// the fd table, not claimed by the command's own numbered
    /// redirects, and not already claimed by an earlier {var}
    /// delivery in this walk. The parent variable itself stays
    /// untouched: GNU's assignment for an external command happens
    /// in the child and never reaches the parent (redir.c
    /// redir_varassign in the fork), so only the child's slot needs
    /// the number.
    fn fd_var_delivery_fd(
        &self,
        cmd: &CommandNode,
        name: &str,
        claimed: &mut std::collections::HashSet<u32>,
    ) -> u32 {
        if let Some(fd) = self.dynamic_fd_variable_value(name) {
            claimed.insert(fd);
            return fd;
        }
        let mut candidate = 10u32;
        loop {
            let taken = claimed.contains(&candidate)
                || cmd
                    .redirects
                    .iter()
                    .any(|entry| entry.fd == Some(candidate))
                || cmd
                    .heredoc_redirects
                    .iter()
                    .any(|entry| entry.fd == Some(candidate))
                || self.fd_table.entries.get(&candidate).is_some_and(|entry| {
                    !entry.closed && (entry.read.is_some() || entry.write.is_some())
                });
            if !taken {
                claimed.insert(candidate);
                return candidate;
            }
            candidate += 1;
        }
    }

    /// rubash#2272: deliver a `{var}` dup entry (`{v}<&N`, `{v}>&N`,
    /// and the move spellings — GNU's child observes a move as a
    /// copy plus a close of the source, and the close rides
    /// fd_var_pending_closes). Resolution order mirrors GNU's
    /// single ordered walk (redir.c:237 do_redirections):
    /// (1) a binding this walk already delivered for the source,
    /// (2) the fd-0 replay for the command's own stdin binding,
    /// (3) the applier's ambient copy when it is a File endpoint
    /// (already delivered by the ambient stamp), (4) the applier's
    /// copy when it is a text snapshot (carrier), (5) a stdio
    /// source, pinned child-locally.
    #[allow(clippy::too_many_arguments)]
    fn deliver_fd_var_dup(
        &mut self,
        cmd: &CommandNode,
        position: usize,
        redirect: &crate::parser::Redirect,
        name: &str,
        process: &mut Command,
        command_fd_pins: &mut FdPinVec,
        parent_side_dups: &mut Vec<crate::fd::HANDLE>,
        fd_carriers: &mut Vec<(crate::fd::HANDLE, u32)>,
        walk_opened: &std::collections::HashMap<
            u32,
            std::rc::Rc<crate::executor::fd_table::FileFd>,
        >,
        fd_var_claimed: &mut std::collections::HashSet<u32>,
    ) {
        let target = self.expand_redirect_target(redirect);
        let Some((source_fd, _move_source)) = redirect_target_fd_and_move(&target) else {
            return;
        };
        let write = matches!(redirect.kind, crate::parser::RedirectKind::DuplicateOutput);
        // (1) The command's own earlier binding for the source.
        // rubash#2531: the dup copies the descriptor whole
        // (redir.c:1193), so the delivery stamps the one description
        // on both channels — a write-only stamp left the ambient
        // loop's read stamp (the applier's ambient copy) in place
        // and the child read the WRONG file through the var's fd.
        if let Some(file) = walk_opened.get(&source_fd).cloned() {
            let var_fd = self.fd_var_delivery_fd(cmd, name, fd_var_claimed);
            let path = file.path.to_string_lossy().into_owned();
            self.stamp_child_fd_description(
                process,
                command_fd_pins,
                parent_side_dups,
                fd_carriers,
                var_fd,
                file.handle,
                path,
            );
            return;
        }
        // (2) fd-0 sources: fd-0 entries never enter this walk (the
        // stdin face owns them), so resolve the command's own stdin
        // binding through the #2235 replay. Same whole-description
        // stamp as (1): the replayed binding IS fd 0's at-position
        // descriptor, and a stale ambient write stamp for the var's
        // slot must not survive beside it.
        if !write && source_fd == 0 {
            if let Some(file) = self.own_input_binding_before(cmd, 0, position) {
                let var_fd = self.fd_var_delivery_fd(cmd, name, fd_var_claimed);
                let path = file.path.to_string_lossy().into_owned();
                self.stamp_child_fd_description(
                    process,
                    command_fd_pins,
                    parent_side_dups,
                    fd_carriers,
                    var_fd,
                    file.handle,
                    path,
                );
                return;
            }
        }
        let Some(var_fd) = self.dynamic_fd_variable_value(name) else {
            // The applier bound nothing and no own binding resolves
            // the source: the dup already failed with GNU's
            // diagnostic on the preflight face (the dup-before-bind
            // shapes) — there is nothing to deliver.
            return;
        };
        fd_var_claimed.insert(var_fd);
        // (3) The applier's copy is a File endpoint: the ambient
        // stamp already delivers it at the var's number.
        let file_delivered = if write {
            matches!(
                self.fd_table.write_endpoint(var_fd),
                Some(crate::executor::fd_table::FdWriteEndpoint::File(_))
            )
        } else {
            matches!(
                self.fd_table.read_endpoint(var_fd),
                Some(crate::executor::fd_table::FdReadEndpoint::File(_))
            )
        };
        if file_delivered {
            return;
        }
        // (4) The applier's copy is a text snapshot (a heredoc
        // body, a materialized stdin): deliver its remaining bytes
        // through a carrier, like the heredoc arm.
        if !write && self.fd_table.input_snapshot(var_fd).is_some() {
            self.deliver_fd_var_text_binding(
                var_fd,
                var_fd,
                process,
                command_fd_pins,
                parent_side_dups,
                fd_carriers,
            );
            return;
        }
        // (5) A stdio source: the description the child must share
        // is its OWN wired stdio slot, which exists only in the
        // child — pin the slot number across the fork.
        // std::process arranges the child's stdio before the
        // pre_exec callbacks run, and the pin helper stages sources
        // above the pin ceiling before dup2'ing, so the pin copies
        // the wired slot (the command's redirected stdin/stdout),
        // never the parent's, and never clobbers the slot itself.
        if source_fd <= 2 {
            #[cfg(unix)]
            command_fd_pins.push((source_fd as std::os::unix::io::RawFd, var_fd));
            #[cfg(not(unix))]
            let _ = &*command_fd_pins;
        }
    }

    /// rubash#2278: deliver one NUMBERED dup entry (`3<&0`,
    /// `4>&3`, `3>&1`) to the spawn. The numbered walk skipped dup
    /// spellings outright, so the child's slot stayed unbound
    /// (EBADF) even though GNU's single ordered walk services
    /// every dup with a dup2 of the source as bound at that walk
    /// position (redir.c:237 do_redirections; redir.c:1138
    /// do_redirection_internal, dup2 at :1193). Resolution order
    /// mirrors deliver_fd_var_dup's ladder, adapted to a walk with
    /// no dynamic-fd applier: (1) a binding this walk already
    /// delivered for the source slot, (2) the fd-0 replay for the
    /// command's own stdin binding, (3) the ambient fd table's
    /// endpoint at the source (a File endpoint stamps/pins
    /// directly; a symbolic standard-stream endpoint is captured
    /// from its process standard handle, rubash#4443; a text
    /// snapshot rides a carrier), (4) a stdio
    /// source — pinned child-locally when no later entry rebinds
    /// the source slot (the wired slot then IS the at-position
    /// binding), or captured parent-side from the shell's ambient
    /// stdio descriptor when a later entry does rebind it
    /// (`3<&0 <seed` must deliver the AMBIENT stdin, not the seed
    /// the later entry wires into the child's fd 0). An
    /// rubash#4599: the plain-file binding this command's own list
    /// gives a stdio slot before `position`, as an opened FileFd.
    /// GNU's ordered walk binds the slot when the earlier entry
    /// runs (redir.c:237 do_redirections), so a numbered dup
    /// sourcing the slot copies THAT file binding — `>bound.txt
    /// 3>&1` makes fd 3 a dup of bound.txt, not of the process
    /// stdout. Returns None when the winning earlier entry is not
    /// a plain file (dup chain, close, heredoc, alias spelling):
    /// the caller's ambient resolution keeps those shapes.
    #[cfg(not(unix))]
    fn in_list_stdio_file(
        &mut self,
        cmd: &CommandNode,
        position: usize,
        source_fd: u32,
        preopened: Option<
            &std::collections::HashMap<usize, std::rc::Rc<crate::executor::fd_table::FileFd>>,
        >,
    ) -> Option<std::rc::Rc<crate::executor::fd_table::FileFd>> {
        use crate::executor::external_setup::InListBinding;
        let path = match self.in_list_binding(cmd, position, source_fd) {
            InListBinding::File(path) => path,
            _ => return None,
        };
        // The winning entry (the last one binding the slot before
        // the dup) decides the open mode; confirm it is the plain
        // entry in_list_binding resolved to `path`.
        for (entry_pos, entry) in cmd.redirects[..position].iter().enumerate().rev() {
            if entry.fd_var.is_some() {
                continue;
            }
            let binds = match entry.kind {
                crate::parser::RedirectKind::CombinedOutput
                | crate::parser::RedirectKind::CombinedAppend => matches!(source_fd, 1 | 2),
                crate::parser::RedirectKind::Input
                | crate::parser::RedirectKind::DuplicateInput
                | crate::parser::RedirectKind::CloseInput
                | crate::parser::RedirectKind::HereDoc
                | crate::parser::RedirectKind::HereString
                | crate::parser::RedirectKind::ReadWrite => entry.fd.unwrap_or(0) == source_fd,
                crate::parser::RedirectKind::Output
                | crate::parser::RedirectKind::Append
                | crate::parser::RedirectKind::ClobberOutput
                | crate::parser::RedirectKind::DuplicateOutput
                | crate::parser::RedirectKind::CloseOutput => entry.fd.unwrap_or(1) == source_fd,
                _ => false,
            };
            if !binds {
                continue;
            }
            if !matches!(
                entry.kind,
                crate::parser::RedirectKind::Output
                    | crate::parser::RedirectKind::Append
                    | crate::parser::RedirectKind::ClobberOutput
                    | crate::parser::RedirectKind::CombinedOutput
                    | crate::parser::RedirectKind::CombinedAppend
                    | crate::parser::RedirectKind::ReadWrite
            ) {
                return None;
            }
            let target = self.expand_redirect_target(entry);
            let resolved = self.session_path(self.redirect_target_filesystem_path(&target));
            if resolved != path {
                return None;
            }
            // rubash#4719: share the preflight/planner's already-opened FileFd
            // for this redirect position so fd 1/2 and the stamped dup (`3>&1`)
            // refer to the same kernel file description and file offset.
            if let Some(file_fd) = preopened.and_then(|opened| opened.get(&entry_pos)) {
                return Some(std::rc::Rc::clone(file_fd));
            }
            let append = matches!(
                entry.kind,
                crate::parser::RedirectKind::Append | crate::parser::RedirectKind::CombinedAppend
            );
            let read_write = matches!(entry.kind, crate::parser::RedirectKind::ReadWrite);
            let file = std::fs::OpenOptions::new()
                .write(true)
                .read(read_write)
                .append(append)
                .create(true)
                .open(&path)
                .ok()?;
            return Some(crate::executor::fd_table::FileFd::from_file(file, path));
        }
        None
    }

    /// unresolvable source delivers nothing: a closed source was
    /// already diagnosed on the redirect preflight face, exactly
    /// as in the {var} ladder.
    #[allow(clippy::too_many_arguments)]
    fn deliver_numbered_dup(
        &mut self,
        cmd: &CommandNode,
        position: usize,
        redirect: &crate::parser::Redirect,
        fd: u32,
        source_fd: u32,
        process: &mut Command,
        command_fd_pins: &mut FdPinVec,
        parent_side_dups: &mut Vec<crate::fd::HANDLE>,
        fd_carriers: &mut Vec<(crate::fd::HANDLE, u32)>,
        walk_opened: &mut std::collections::HashMap<
            u32,
            std::rc::Rc<crate::executor::fd_table::FileFd>,
        >,
        numbered_dup_bindings: &mut std::collections::HashMap<u32, NumberedDupBinding>,
        stage_stdio: Option<&StageStdioContext>,
        preopened: Option<
            &std::collections::HashMap<usize, std::rc::Rc<crate::executor::fd_table::FileFd>>,
        >,
    ) {
        #[cfg(unix)]
        let _ = preopened;
        let write = matches!(redirect.kind, crate::parser::RedirectKind::DuplicateOutput);
        // (1) A binding this walk already delivered for the source.
        if let Some(file) = walk_opened.get(&source_fd).cloned() {
            let path = file.path.to_string_lossy().into_owned();
            // rubash#2562: the walk opened ONE description for the
            // source (an input or readwrite binding of this list) —
            // the dup clones that description, so stamp the WHOLE
            // description (both channels off one dup) instead of
            // only the channel this dup's direction names. The
            // single-channel stamp left the child's other channel
            // to whatever the ambient delivery held for the slot —
            // the stale pattern rubash#2531 fixed in
            // deliver_fd_var_dup.
            self.stamp_child_fd_description(
                process,
                command_fd_pins,
                parent_side_dups,
                fd_carriers,
                fd,
                file.handle,
                path,
            );
            walk_opened.insert(fd, file);
            return;
        }
        if let Some(binding) = numbered_dup_bindings.get(&source_fd).copied() {
            #[cfg(unix)]
            {
                let source = match binding {
                    NumberedDupBinding::ChildSlot(slot) => slot as std::os::unix::io::RawFd,
                    NumberedDupBinding::Handle(handle) => handle,
                };
                command_fd_pins.push((source, fd));
            }
            #[cfg(not(unix))]
            let _ = &*command_fd_pins;
            numbered_dup_bindings.insert(fd, binding);
            return;
        }
        // (2) fd-0 sources: fd-0 entries never enter this walk
        // (the stdin face owns them), so resolve the command's own
        // stdin binding through the #2235 replay, as the {var}
        // ladder's step (2) does.
        if !write && source_fd == 0 {
            if let Some(file) = self.own_input_binding_before(cmd, 0, position) {
                let path = file.path.to_string_lossy().into_owned();
                self.stamp_child_fd_handle(
                    process,
                    command_fd_pins,
                    parent_side_dups,
                    fd_carriers,
                    fd,
                    false,
                    file.handle,
                    path,
                );
                walk_opened.insert(fd, file);
                return;
            }
        }
        // (3) The ambient fd table's endpoint at the source.
        let table_file = if write {
            match self.fd_table.write_endpoint(source_fd) {
                Some(crate::executor::fd_table::FdWriteEndpoint::File(file)) => Some(file),
                Some(crate::executor::fd_table::FdWriteEndpoint::CoprocStdin {
                    fd: file, ..
                }) => Some(file),
                _ => None,
            }
        } else {
            match self.fd_table.read_endpoint(source_fd) {
                Some(crate::executor::fd_table::FdReadEndpoint::File(file)) => Some(file),
                Some(crate::executor::fd_table::FdReadEndpoint::CoprocStdout {
                    fd: file, ..
                }) => Some(file),
                _ => None,
            }
        };
        if let Some(file) = table_file {
            let path = file.path.to_string_lossy().into_owned();
            self.stamp_child_fd_handle(
                process,
                command_fd_pins,
                parent_side_dups,
                fd_carriers,
                fd,
                write,
                file.handle,
                path,
            );
            walk_opened.insert(fd, file);
            return;
        }
        // (3b) rubash#4443: a symbolic standard-stream endpoint at the
        // source - an earlier `exec N>&1` / `N>&2` / `N<&0` bound the
        // shell's own stdio description into the table with no FileFd
        // behind it (FdWriteEndpoint::Stdout/Stderr,
        // FdReadEndpoint::InheritedProcessStdin). The ambient delivery
        // resolves the same endpoints through standard_backing
        // (rubash#2212); this ladder skipped them, so a self-dup
        // `8>&8` of an `exec 8>&2` binding - the modernish LOOP find
        // generator's shape - delivered nothing and the child exec'd
        // with the slot unbound (or, when the entry also carried a
        // stale read endpoint, with that stale binding). Capture the
        // backing descriptor parent-side, like step (4)'s rebound
        // capture: pinning the raw 0/1/2 number would read the
        // child's wired stdio slot at pre_exec time, which a list
        // entry rebinding that slot would corrupt.
        // Only aliases bound onto NUMBERED slots (>= 3) are served
        // here: such an alias froze the ambient description at exec
        // time, and pipeline stages inherit slots >= 3 unchanged
        // (a stage rewires only 0/1/2), so the ambient backing is
        // the description the dup must share. A symbolic endpoint
        // AT a stdio slot (source <= 2) is not an alias - it is the
        // slot's own description, whose at-position backing in a
        // pipeline stage is the stage's wired channel, not this
        // process's ambient handle; step (4) owns those sources and
        // already prefers the stage binding (dup_channels /
        // stdin_channel) when one is wired, falling back to the
        // child's wired slot. Resolving them here through
        // standard_backing captured the ambient handle and broke
        // the stage stdio-dup pins (rubash#2278/#2293).
        let standard_backing = if source_fd <= 2 {
            None
        } else if write {
            self.fd_table
                .write_endpoint(source_fd)
                .and_then(|endpoint| endpoint.standard_backing())
        } else {
            self.fd_table
                .read_endpoint(source_fd)
                .and_then(|endpoint| endpoint.standard_backing())
        };
        if let Some((handle, label)) = standard_backing {
            #[cfg(windows)]
            let usable = handle != 0;
            #[cfg(not(windows))]
            let usable = true;
            if usable {
                if let Ok(dup) = crate::fd::duplicate_handle_inheritable(handle) {
                    #[cfg(unix)]
                    command_fd_pins.push((dup, fd));
                    process.env(
                        format!("__RUBASH_FD_{}HANDLE_{fd}", if write { "W" } else { "" }),
                        format!("{dup:#x}"),
                    );
                    process.env(
                        format!("__RUBASH_FD_{}PATH_{fd}", if write { "W" } else { "" }),
                        label,
                    );
                    parent_side_dups.push(dup);
                    fd_carriers.push((dup, fd));
                    numbered_dup_bindings.insert(fd, NumberedDupBinding::Handle(dup));
                    return;
                }
            }
        }
        if !write && self.fd_table.input_snapshot(source_fd).is_some() {
            // A text endpoint (a heredoc body, a materialized
            // stdin): deliver its remaining bytes through a
            // carrier, like the {var} ladder's step (4).
            self.deliver_fd_var_text_binding(
                source_fd,
                fd,
                process,
                command_fd_pins,
                parent_side_dups,
                fd_carriers,
            );
            return;
        }
        // (4) A stdio source: the binding at this position is the
        // shell's ambient stdio, or an own-list binding of the
        // slot that the stdio faces already wired (an earlier
        // `>file` for a `3>&1`) — both are exactly what the
        // child's wired slot holds UNLESS a later entry rebinds
        // the slot, in which case the ambient descriptor must be
        // captured parent-side before the spawn rewires it.
        if source_fd <= 2 {
            if self.fd_table.is_closed(source_fd) {
                return;
            }
            let rebound_later = cmd.redirects.iter().enumerate().any(|(index, entry)| {
                index > position
                    && entry.fd_var.is_none()
                    && entry
                        .fd
                        .unwrap_or(if entry.is_input_side() { 0 } else { 1 })
                        == source_fd
            });
            if rebound_later {
                // rubash#2293: on the pipeline stage face the
                // at-position binding is the stage channel, not the
                // shell's ambient descriptor — GNU binds the
                // element's stdio to the inter-element pipes before
                // the element's own walk runs (execute_cmd.c:2620
                // execute_pipeline). Fd 0 is wired to the later
                // WINNER by the stdin face, so its at-position
                // binding is the payload channel the spawner
                // materialized as the context's stdin_channel; when
                // the stage's fd 0 is the live inherited descriptor
                // the channel is None and the ambient capture below
                // already names it. Fds 1/2 are wired to the stage's
                // capture pipes, but the routing walk places a
                // slot's captured payload WHOLE at the slot's final
                // target — a dup sharing fd 1's capture would land
                // in the file `1>f.txt` installs, not on the stage
                // pipe the dup copied. When the spawner materialized
                // a carrier for this dup (StageStdioContext::
                // dup_channels), pinning the carrier's write end is
                // the delivery; the child-local pin below remains
                // for stages the spawner served without a carrier.
                if let Some(stage) = stage_stdio {
                    if source_fd == 0 {
                        if let Some(channel) = stage.stdin_channel {
                            #[cfg(unix)]
                            command_fd_pins.push((channel, fd));
                            #[cfg(not(unix))]
                            let _ = &*command_fd_pins;
                            numbered_dup_bindings.insert(fd, NumberedDupBinding::Handle(channel));
                            return;
                        }
                    } else if let Some(channel) = stage
                        .dup_channels
                        .iter()
                        .find(|(target_fd, source, _)| *target_fd == fd && *source == source_fd)
                        .map(|(_, _, handle)| *handle)
                    {
                        #[cfg(unix)]
                        command_fd_pins.push((channel, fd));
                        #[cfg(not(unix))]
                        let _ = &*command_fd_pins;
                        numbered_dup_bindings.insert(fd, NumberedDupBinding::Handle(channel));
                        return;
                    } else {
                        #[cfg(unix)]
                        command_fd_pins.push((source_fd as std::os::unix::io::RawFd, fd));
                        #[cfg(not(unix))]
                        let _ = &*command_fd_pins;
                        numbered_dup_bindings.insert(fd, NumberedDupBinding::ChildSlot(source_fd));
                        return;
                    }
                }
                #[cfg(unix)]
                if let Ok(dup) =
                    crate::fd::duplicate_handle_inheritable(source_fd as std::os::unix::io::RawFd)
                {
                    command_fd_pins.push((dup, fd));
                    parent_side_dups.push(dup);
                    fd_carriers.push((dup, fd));
                    numbered_dup_bindings.insert(fd, NumberedDupBinding::Handle(dup));
                    return;
                }
                // The ambient descriptor could not be captured
                // (or the platform has no raw stdio handle to
                // capture): fall through to the child-local pin,
                // which at least delivers the slot's final binding.
            }
            #[cfg(unix)]
            command_fd_pins.push((source_fd as std::os::unix::io::RawFd, fd));
            #[cfg(not(unix))]
            {
                let _ = &*command_fd_pins;
                // rubash#4599: an earlier entry of THIS list bound the
                // source stdio slot to a plain file (`>bound.txt
                // 3>&1`): the dup copies that file binding, not the
                // process standard stream (see in_list_stdio_file).
                // The stdio faces own the slot's own wiring; this
                // stamp only names the dup's target.
                let in_list_file = if write {
                    self.in_list_stdio_file(cmd, position, source_fd, preopened)
                } else {
                    None
                };
                // rubash#4535: on Windows, child shells learn fd >= 3 from the
                // `__RUBASH_FD_*` env channel; stamp `3>&1` / `3>&2` / `3<&0`
                // directly (preferring the live capture write end for fd 1).
                let capture_file = if in_list_file.is_some() {
                    None
                } else if write && source_fd == 1 {
                    crate::executor::shell_options::active_capture_stream()
                        .and_then(|stream| crate::fd::duplicate_handle_cloexec(stream).ok())
                        .map(|handle| {
                            std::rc::Rc::new(crate::executor::fd_table::FileFd {
                                handle,
                                closed: std::cell::Cell::new(false),
                                adopted: false,
                                path: std::path::PathBuf::from("ambient:stdout"),
                                is_socket: crate::fd::is_socket_handle(handle),
                                datagram_buf: Default::default(),
                            })
                        })
                        .or_else(|| {
                            crate::executor::shell_options::background_capture_write_end().map(
                                |file| {
                                    crate::executor::fd_table::FileFd::from_file(
                                        file,
                                        std::path::PathBuf::from("ambient:stdout"),
                                    )
                                },
                            )
                        })
                } else {
                    None
                };
                if let Some(file) = in_list_file.or(capture_file) {
                    if let Ok(dup) = crate::fd::duplicate_handle_inheritable(file.handle) {
                        process.env(format!("__RUBASH_FD_WHANDLE_{fd}"), format!("{dup:#x}"));
                        process.env(
                            format!("__RUBASH_FD_WPATH_{fd}"),
                            file.path.to_string_lossy().into_owned(),
                        );
                        parent_side_dups.push(dup);
                        fd_carriers.push((dup, fd));
                    }
                } else {
                    let std_backing = match source_fd {
                        0 => crate::executor::fd_table::FdReadEndpoint::InheritedProcessStdin
                            .standard_backing(),
                        1 => crate::executor::fd_table::FdWriteEndpoint::Stdout.standard_backing(),
                        2 => crate::executor::fd_table::FdWriteEndpoint::Stderr.standard_backing(),
                        _ => None,
                    };
                    if let Some((handle, label)) = std_backing {
                        #[cfg(windows)]
                        let usable = handle != 0;
                        #[cfg(not(windows))]
                        let usable = true;
                        if usable {
                            if let Ok(dup) = crate::fd::duplicate_handle_inheritable(handle) {
                                process.env(
                                    format!(
                                        "__RUBASH_FD_{}HANDLE_{fd}",
                                        if write { "W" } else { "" }
                                    ),
                                    format!("{dup:#x}"),
                                );
                                process.env(
                                    format!(
                                        "__RUBASH_FD_{}PATH_{fd}",
                                        if write { "W" } else { "" }
                                    ),
                                    label,
                                );
                                parent_side_dups.push(dup);
                                fd_carriers.push((dup, fd));
                            }
                        }
                    }
                }
            }
            numbered_dup_bindings.insert(fd, NumberedDupBinding::ChildSlot(source_fd));
        }
    }
}
