//! Ambient fd pinning and text-endpoint delivery for spawned external children.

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
    pub(super) fn deliver_ambient_text_endpoints(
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
}
