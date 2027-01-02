mod ambient;
mod fd_var;

use super::fd_setup::*;
use super::*;

impl Executor {
    /// GNU execute_cmd.c:5606 installs a function's redirects before
    /// its body. An exec in that body inherits the pipe at its numbered
    /// slot (redir.c:1017 dup2), even when stdio goes elsewhere.
    #[cfg(unix)]
    pub(super) fn pin_inherited_procsub_writers(
        &mut self,
        plan: &mut FdPinPlan,
    ) -> std::io::Result<()> {
        use std::os::fd::AsRawFd;

        if self.output_procsub_carriers.is_empty() {
            return Ok(());
        }
        for (source, slot) in &mut plan.pins {
            let Some(FdWriteEndpoint::File(file)) = self.fd_table.write_endpoint(*slot) else {
                continue;
            };
            // Only replace an actual ambient pin. A child-local open,
            // close or dup has already superseded that inherited binding.
            if *source == file.handle && self.output_procsub_carriers.contains(&file.path) {
                let writer = self.procsub_captures.writer(&file.path, || {
                    file.duplicate_redirect_file().map(|carrier| carrier.0)
                })?;
                *source = writer.as_raw_fd();
            }
        }
        Ok(())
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
}
