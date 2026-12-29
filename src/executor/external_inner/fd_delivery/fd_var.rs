//! `{var}` fd-variable delivery and numbered fd duplication helpers.

use super::*;

impl Executor {
    /// rubash#2272: the env + pin stamp the numbered walk's tail
    /// performs, factored for the {var} delivery arms: duplicate the
    /// source handle as inheritable, name it in the child's
    /// environment at `fd`, and (on Unix) record the pre_exec pin so
    /// a foreign child receives the raw descriptor at that number —
    /// the same two channels as every other spawn delivery.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn stamp_child_fd_handle(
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
    pub(super) fn stamp_child_fd_description(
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
    pub(super) fn deliver_fd_var_redirect(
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
    pub(super) fn deliver_fd_var_text_binding(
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
    pub(super) fn deliver_fd_var_dup(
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
    pub(super) fn in_list_stdio_file(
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
    pub(super) fn deliver_numbered_dup(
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
