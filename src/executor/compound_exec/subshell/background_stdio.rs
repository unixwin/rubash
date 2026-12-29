use super::super::BackgroundStdio;
use crate::executor::*;

impl Executor {
    /// Mirror of GNU do_redirections (redir.c) restricted to fds 0-2 for the
    /// spawned background subshell: walk the command's redirections in parse
    /// order so `2>&1 >/dev/null` keeps stderr on the inherited pipe while
    /// `>/dev/null 2>&1` releases both, exactly as GNU's sequential dup2
    /// ordering does. Best-effort: a target that cannot be resolved here
    /// (virtual fds, failed opens, expansion side effects) is left in the
    /// returned `consumed` map as false so it stays in the child's `-c`
    /// source, where the child re-runs it and reports the same diagnostic
    /// GNU's subshell would.
    ///
    /// rubash#1862: one class is NOT resolved here even when its open
    /// would succeed — FIFO targets. GNU's async child applies the
    /// redirections on its own descriptors after the fork
    /// (execute_cmd.c:1761-1763 execute_in_subshell), so a FIFO open's
    /// rendezvous wait happens in the child; resolving it in this
    /// parent walk deadlocks the shell's own execution thread when the
    /// peer is a command that has not run yet (`( ... ) > fifo &` with
    /// the reader still to come). A FIFO redirect therefore defers its
    /// whole fd (background_stdio_defer_fifo_fds), and the child
    /// replays that fd's redirect subsequence in order.
    pub(in super::super) fn resolve_background_stdio(
        &mut self,
        command: &CommandNode,
    ) -> ([BackgroundStdio; 3], Vec<bool>, bool) {
        use crate::parser::RedirectKind;
        // GNU execute_cmd.c:2837-2841 (execute_connection '&') + :595
        // async_redirect_stdin: CMD_STDIN_REDIR is set — and the spawned
        // child dups /dev/null onto fd 0 — only when the shell is in a
        // subshell or lacks job control AND the enclosing control structure
        // did not redirect stdin. The global stdin_redir (execute_cmd.c:828,
        // cleared per reader command at eval.c:181) decides: `{ read; } &`
        // inside `while ... done <<EOF` inherits the heredoc, while a bare
        // `sleep 5 &` gets /dev/null.
        let job_control = self.shell_state.env_vars.shell_option_enabled("monitor");
        let subshell_environment = self.shell_state.subshell_depth.get() > 0
            || self.shell_state.in_command_substitution.get();
        let mut stdio: [BackgroundStdio; 3] = [
            if (subshell_environment || !job_control) && !self.shell_state.stdin_redir.get() {
                BackgroundStdio::Null
            } else {
                self.inherited_async_stdin()
            },
            BackgroundStdio::Inherit,
            BackgroundStdio::Inherit,
        ];
        // rubash#169: GNU's substitution child holds a real capture pipe as
        // fd 1 (subst.c:7143 command_substitute), and an async child forked
        // inside (`{ ...; } & wait` — nvm `nvm ls`) inherits THAT pipe, so
        // its output is captured. In-process captures are Vec buffers an
        // OS-spawned child cannot write into, so `Inherit` (duplicating the
        // process stdout) leaks the output past the capture. When a capture
        // scope is live, replace the inherited fd 1 with a duplicate of the
        // scope's shared background pipe — every background child of the
        // scope shares one write end and the kernel merges their writes, and
        // the drain at reap/capture-end reads it back in that order. The
        // command's own fd-1 redirects below still override this, and
        // `2>&1`-style dups copy it, matching the sequential dup2 ordering a
        // forked GNU child would apply on top of the inherited pipe.
        // rubash#2660: the base stdio above starts from the PROCESS
        // descriptors, but an enclosing compound command's
        // redirections live in this executor's fd table — the flat
        // body never touches the process's real descriptors. GNU's
        // async child is a fork of the shell AS REDIRECTED
        // (execute_cmd.c:2837 execute_connection '&' forks after the
        // compound applied do_redirections to its own descriptors),
        // so it is born holding the compound's bindings. Seed slots
        // 1/2 from the live fd table — the same source a foreground
        // spawn inherits from — before the capture override below:
        // an explicit binding (e.g. `>/dev/null`) beats the capture
        // pipe, exactly like GNU's ordering (the subshell's redirect
        // rebinds the capture child's fd 1 before the body forks).
        let mut captured_pipe_writer = false;
        for slot in 1..=2u32 {
            if let Some((seeded, is_capture)) = self.background_stdio_from_fd_table(slot) {
                stdio[slot as usize] = seeded;
                if is_capture {
                    captured_pipe_writer = true;
                }
            }
        }
        if matches!(stdio[1], BackgroundStdio::Inherit) {
            if let Some(write) = crate::executor::shell_options::background_capture_write_end() {
                stdio[1] = BackgroundStdio::File(write.into());
                // Registration is conservative: a later fd-1 redirect may drop
                // the pipe for THIS child, but reaping it then only drains an
                // empty pipe — never another child's bytes (the drain fires when
                // the whole writer set is reaped).
                captured_pipe_writer = true;
            }
        }
        // rubash#1862 bookkeeping for the FIFO deferral further down:
        // the stdio the child spawns with before any of the command's
        // own redirects (base_stdio), plus per-slot stacks of the
        // redirects this walk has consumed — (redirect index, slot
        // value after the write, dup source fd, staged-heredoc flag) —
        // so a deferral can roll each slot back to exactly the value
        // its surviving writes imply.
        let base_stdio = stdio.clone();
        // nested aggregate named by its use sites; an alias would only restate it
        #[allow(clippy::type_complexity)]
        let mut slot_writes: [Vec<(usize, BackgroundStdio, Option<u32>, bool)>; 3] =
            [Vec::new(), Vec::new(), Vec::new()];
        let mut deferred_fd = [false; 3];
        let mut consumed = vec![false; command.redirects.len()];

        for (index, redirect) in command.redirects.iter().enumerate() {
            match redirect.kind {
                // GNU here_document_to_fd (redir.c): a forked async subshell
                // finds the heredoc already staged on a real fd — the body
                // text cannot ride the child's `-c` source, so expand and
                // materialize it into a temp file here and hand the child
                // that descriptor, exactly like do_redirections does in the
                // subshell.
                RedirectKind::HereDoc | RedirectKind::HereString => {
                    let fd = redirect.fd.unwrap_or(0);
                    if fd > 2 || redirect.fd_var.is_some() {
                        continue;
                    }
                    // rubash#1862: a heredoc on an already-deferred fd
                    // stays in the child's source with the rest of that
                    // fd's redirect subsequence.
                    if deferred_fd[fd as usize] {
                        continue;
                    }
                    match self.materialize_async_stdin_body(command, index) {
                        Some((file, _path)) => {
                            let value = BackgroundStdio::File(file.into());
                            stdio[fd as usize] = value.clone();
                            slot_writes[fd as usize].push((index, value, None, true));
                            consumed[index] = true;
                        }
                        None => continue,
                    }
                    continue;
                }
                _ => {}
            }
            // `{fd}>file` dynamic fd bindings and `<(cmd)`/`>(cmd)` process
            // substitutions are owned by the child's executor, which knows
            // how to bind them; do not mistake them for plain fd 0-2 files.
            if redirect.fd_var.is_some()
                || redirect.target.starts_with("<(")
                || redirect.target.starts_with(">(")
            {
                continue;
            }
            let fd = redirect.fd.unwrap_or(match redirect.kind {
                RedirectKind::Input
                | RedirectKind::DuplicateInput
                | RedirectKind::CloseInput
                | RedirectKind::ReadWrite => 0,
                _ => 1,
            });
            if fd > 2 {
                continue;
            }
            // rubash#1862: once an fd is deferred to the child (a FIFO
            // redirect below), every later redirect on that fd stays
            // unconsumed as well — the child replays the fd's whole
            // redirect subsequence in order on top of the spawn stdio,
            // which is the only ordering that stays GNU-faithful.
            if deferred_fd[fd as usize] {
                continue;
            }
            // rubash#4099: a redirect word carrying a parameter-
            // expansion error (nounset hit, `${x:?}`, bad
            // substitution) is never resolved here — the silent
            // expander returns a bogus target for an erroring word
            // (the `:?` message text becomes a created file, a
            // nounset word becomes an unopenable empty string), the
            // redirect is consumed, and the diagnostic GNU's async
            // child reports (execute_cmd.c:1761-1763
            // execute_in_subshell applies do_redirections after the
            // fork) is lost or displaced by a later word's error.
            // The word joins this walk's cannot-resolve class (see
            // the doc comment above): leave it unconsumed, and the
            // respawned child re-runs it through the ordinary reject
            // gate, which reports the first error in list order.
            // The child's diagnostic routes through fd 2 as bound
            // AT this list position, so fd 2's subsequence defers
            // with it (the rubash#1862 rollback): a later `2>file`
            // or `2>/dev/null` this walk already resolved into the
            // spawn stdio would otherwise hand the child a binding
            // GNU's child has not applied yet at the error point —
            // and a deferred `2>file` also keeps the parent from
            // creating a file GNU's child dies before reaching.
            if self.redirect_word_expansion_error(redirect).is_some() {
                Self::background_stdio_defer_fifo_fds(
                    &mut stdio,
                    &base_stdio,
                    &mut slot_writes,
                    &mut consumed,
                    &mut deferred_fd,
                    &[2],
                );
                continue;
            }
            let mut dup_source: Option<u32> = None;
            let resolved = match redirect.kind {
                RedirectKind::Input => {
                    let target = self.expand_redirect_target(redirect);
                    if is_closed_redirect_target(&target) {
                        BackgroundStdio::Null
                    } else if redirect_target_fd(&target).is_some() {
                        continue;
                    } else if self.background_redirect_target_is_fifo(&target)
                        && Self::background_stdio_defer_fifo_fds(
                            &mut stdio,
                            &base_stdio,
                            &mut slot_writes,
                            &mut consumed,
                            &mut deferred_fd,
                            &[fd as usize],
                        )
                    {
                        // rubash#1862: the FIFO open belongs to the
                        // child; this redirect stays in its source.
                        continue;
                    } else {
                        match self.open_input_redirect(&target) {
                            Ok(file) => BackgroundStdio::File(file),
                            Err(_) => continue,
                        }
                    }
                }
                RedirectKind::DuplicateInput | RedirectKind::DuplicateOutput => {
                    let target = self.expand_redirect_target(redirect);
                    if is_closed_redirect_target(&target) {
                        BackgroundStdio::Null
                    } else if let Some(source_fd) = redirect_target_fd(&target) {
                        // `N>&M`: fd N ends up wherever fd M currently
                        // points — GNU's dup2 ordering semantics. Source fds
                        // above 2 are the child's own virtual fd table, so
                        // leave them for the child to resolve.
                        if source_fd > 2 {
                            continue;
                        }
                        // rubash#1862: a dup OF a deferred fd is
                        // replayed by the child too — this walk's slot
                        // for the source still holds the spawn value,
                        // not the FIFO the child will open onto it.
                        if deferred_fd[source_fd as usize] {
                            continue;
                        }
                        dup_source = Some(source_fd);
                        stdio[source_fd as usize].clone()
                    } else {
                        continue;
                    }
                }
                RedirectKind::CloseInput | RedirectKind::CloseOutput => BackgroundStdio::Null,
                RedirectKind::Output | RedirectKind::ClobberOutput => {
                    let target = self.expand_redirect_target(redirect);
                    if is_closed_redirect_target(&target) {
                        BackgroundStdio::Null
                    } else if redirect_target_fd(&target).is_some() {
                        continue;
                    } else if is_null_device(&target) {
                        BackgroundStdio::Null
                    } else if self.background_redirect_target_is_fifo(&target)
                        && Self::background_stdio_defer_fifo_fds(
                            &mut stdio,
                            &base_stdio,
                            &mut slot_writes,
                            &mut consumed,
                            &mut deferred_fd,
                            &[fd as usize],
                        )
                    {
                        // rubash#1862: the FIFO open belongs to the
                        // child; this redirect stays in its source.
                        continue;
                    } else {
                        match self.create_redirect_output_for(
                            Some(redirect),
                            &target,
                            redirect.clobber,
                        ) {
                            Ok(file) => BackgroundStdio::File(file),
                            Err(_) => continue,
                        }
                    }
                }
                RedirectKind::Append => {
                    let target = self.expand_redirect_target(redirect);
                    if is_closed_redirect_target(&target) {
                        BackgroundStdio::Null
                    } else if redirect_target_fd(&target).is_some() {
                        continue;
                    } else if is_null_device(&target) {
                        BackgroundStdio::Null
                    } else if self.background_redirect_target_is_fifo(&target)
                        && Self::background_stdio_defer_fifo_fds(
                            &mut stdio,
                            &base_stdio,
                            &mut slot_writes,
                            &mut consumed,
                            &mut deferred_fd,
                            &[fd as usize],
                        )
                    {
                        // rubash#1862: the FIFO open belongs to the
                        // child; this redirect stays in its source.
                        continue;
                    } else {
                        let append_path = self
                            .session_path(self.redirect_target_filesystem_path_for_write(&target));
                        match open_redirect_append(&append_path) {
                            Ok(file) => BackgroundStdio::File(file.into()),
                            Err(_) => continue,
                        }
                    }
                }
                RedirectKind::ReadWrite => {
                    let target = self.expand_redirect_target(redirect);
                    let path =
                        self.session_path(self.redirect_target_filesystem_path_for_write(&target));
                    // rubash#1862: keep the parent's hands off FIFO
                    // opens uniformly, even though `<>` itself would
                    // not block — the open belongs to the child.
                    if crate::executor::shell_options::redirect_path_is_fifo(&path)
                        && Self::background_stdio_defer_fifo_fds(
                            &mut stdio,
                            &base_stdio,
                            &mut slot_writes,
                            &mut consumed,
                            &mut deferred_fd,
                            &[fd as usize],
                        )
                    {
                        continue;
                    }
                    // niubash#519: CON rejects a read+write handle; the
                    // stdin side needs only its CONIN$ half.
                    // rubash#4470: with no controlling terminal the
                    // console device cannot stand for /dev/tty — the
                    // shell-side bind's gate already failed the redirect
                    // ENXIO, so this defer falls through like any other
                    // open failure instead of binding the console.
                    let opened = if is_con_device_path(&path) {
                        if crate::fd::controlling_terminal_missing() {
                            continue;
                        }
                        File::open("CONIN$")
                    } else {
                        OpenOptions::new()
                            .read(true)
                            .write(true)
                            .create(true)
                            .truncate(false)
                            .open(&path)
                    };
                    match opened {
                        Ok(file) => BackgroundStdio::File(file.into()),
                        Err(_) => continue,
                    }
                }
                RedirectKind::CombinedOutput | RedirectKind::CombinedAppend => {
                    // `&>file` / `&>>file`: one open, both fds share it.
                    // rubash#1862: fd 2 already deferred (fd 1 is gated
                    // by the loop-top check) defers the pair as well.
                    if deferred_fd[2] {
                        continue;
                    }
                    let target = self.expand_redirect_target(redirect);
                    if self.background_redirect_target_is_fifo(&target)
                        && Self::background_stdio_defer_fifo_fds(
                            &mut stdio,
                            &base_stdio,
                            &mut slot_writes,
                            &mut consumed,
                            &mut deferred_fd,
                            &[1, 2],
                        )
                    {
                        // The FIFO open belongs to the child; this
                        // redirect stays in its source.
                        continue;
                    }
                    let file = if is_null_device(&target) {
                        stdio[1] = BackgroundStdio::Null;
                        stdio[2] = BackgroundStdio::Null;
                        slot_writes[1].push((index, BackgroundStdio::Null, None, false));
                        slot_writes[2].push((index, BackgroundStdio::Null, None, false));
                        consumed[index] = true;
                        continue;
                    } else {
                        let opened = if redirect.kind == RedirectKind::CombinedAppend {
                            open_redirect_append(&self.session_path(shell_path_to_windows(
                                &target,
                                &self.shell_state.env_vars,
                            )))
                            .map(crate::fd::RedirectFile::from)
                        } else {
                            self.create_redirect_output_for(Some(redirect), &target, false)
                        };
                        match opened {
                            Ok(file) => file,
                            Err(_) => continue,
                        }
                    };
                    stdio[1] = match file.try_clone() {
                        Ok(clone) => BackgroundStdio::File(clone),
                        Err(_) => continue,
                    };
                    stdio[2] = BackgroundStdio::File(file);
                    slot_writes[1].push((index, stdio[1].clone(), None, false));
                    slot_writes[2].push((index, stdio[2].clone(), None, false));
                    consumed[index] = true;
                    continue;
                }
                _ => continue,
            };
            stdio[fd as usize] = resolved.clone();
            slot_writes[fd as usize].push((index, resolved, dup_source, false));
            consumed[index] = true;
        }

        (stdio, consumed, captured_pipe_writer)
    }

    /// rubash#2660: the async spawn's base for one stdio slot, read
    /// from the executor's LIVE fd table — the bindings an enclosing
    /// compound command's redirections installed (`( ... ) >/dev/null`,
    /// `{ ...; } >file`, `exec >file`, a function's redirects). GNU's
    /// async child forks from the shell holding exactly these
    /// descriptors (execute_cmd.c:2837), so a file-backed binding
    /// hands the child a duplicate of the same open file description
    /// (shared offset, like dup2). Returns None to keep the caller's
    /// default (process inherit) when the slot carries no spawnable
    /// binding: unbound slots, the process-stdio markers naming the
    /// slot itself, and the in-process channel endpoints
    /// (process-substitution / pipe-channel writers), which a spawned
    /// child cannot hold — the same shapes the foreground faces serve
    /// in-process instead. A CLOSED slot maps to Null, matching this
    /// resolver's own treatment of the command's `>&-` redirects.
    /// True when `fd` carries a `stdout_alias_generation` matching the
    /// currently active capture scope (rubash#4538).
    pub(in super::super) fn fd_alias_matches_active_capture(&self, fd: u32) -> bool {
        crate::executor::shell_options::stdout_capture_active()
            && self
                .fd_table
                .stdout_alias_generation
                .get(&fd)
                .copied()
                .flatten()
                == Some(crate::executor::shell_options::stdout_capture_generation())
    }

    fn background_stdio_from_fd_table(&self, fd: u32) -> Option<(BackgroundStdio, bool)> {
        use crate::executor::fd_table::FdWriteEndpoint;
        if self.fd_table.is_closed(fd) {
            return Some((BackgroundStdio::Null, false));
        }
        let dup_file = |handle: crate::fd::HANDLE| -> Option<(BackgroundStdio, bool)> {
            crate::fd::duplicate_handle(handle).ok().map(|dup| {
                (
                    BackgroundStdio::File(crate::fd::handle_to_redirect_file(dup)),
                    false,
                )
            })
        };
        match self.fd_table.write_endpoint(fd) {
            Some(FdWriteEndpoint::File(file_fd)) => dup_file(file_fd.handle),
            Some(FdWriteEndpoint::CoprocStdin { fd: file_fd, .. }) => dup_file(file_fd.handle),
            // The slot was dup'd from the sibling stdio slot (e.g.
            // `2>&1` at compound level): when it aliases the active capture
            // scope (rubash#4538), hand the child the shared capture pipe
            // write end rather than the process's real stdout.
            Some(FdWriteEndpoint::Stdout) if fd != 1 => {
                if self.fd_alias_matches_active_capture(fd) {
                    if let Some(write) =
                        crate::executor::shell_options::background_capture_write_end()
                    {
                        return Some((BackgroundStdio::File(write.into()), true));
                    }
                }
                dup_file(1)
            }
            Some(FdWriteEndpoint::Stderr) if fd != 2 => dup_file(2),
            // A symbolic /dev/full holds no handle: open the device, which
            // the child cannot tell from the descriptor GNU's fork inherits
            // (the fd >= 3 delivery does the same, rubash#3997).
            Some(FdWriteEndpoint::FullDevice) => {
                crate::executor::external_redirects::open_spawn_full_device("/dev/full", false)
                    .map(|file| (BackgroundStdio::File(file.into()), false))
            }
            _ => None,
        }
    }

    /// True when a background redirect target resolves to an existing
    /// FIFO (rubash#1862): the one real open of such a target carries
    /// rendezvous semantics, so it must happen in the async child,
    /// never in the parent walk of resolve_background_stdio.
    fn background_redirect_target_is_fifo(&self, target: &str) -> bool {
        let path = self.session_path(shell_path_to_windows(target, &self.shell_state.env_vars));
        if crate::executor::shell_options::redirect_path_is_fifo(&path) {
            return true;
        }
        // rubash#3286: the joined-path check above misses from a
        // deleted cwd — the anchor's fstatat classifies there, and a
        // FIFO still defers its open to the child exactly as above
        // (rubash#1862: the parent must not take the rendezvous).
        #[cfg(unix)]
        {
            let fs_operand = self.redirect_target_filesystem_path(target);
            if fs_operand.is_relative() && self.anchor_operand_is_fifo(&fs_operand) == Some(true) {
                return true;
            }
        }
        false
    }

    /// Defer fds to the background child (rubash#1862): mark them
    /// deferred and roll back every redirect this walk already
    /// consumed for them — plus every consumed dup whose SOURCE is one
    /// of them — so the child replays each deferred fd's whole
    /// redirect subsequence, in order, on top of the spawn stdio, and
    /// performs the FIFO open itself. Slots keep the value their
    /// surviving writes imply (base_stdio when none survive). Returns
    /// false — deferring nothing — when a target fd already carries a
    /// staged heredoc: its parent-materialized temp file cannot be
    /// replayed from the child's source, so that fd mix keeps today's
    /// parent resolution.
    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    fn background_stdio_defer_fifo_fds(
        stdio: &mut [BackgroundStdio; 3],
        base_stdio: &[BackgroundStdio; 3],
        // nested aggregate named by its use sites; an alias would only restate it
        #[allow(clippy::type_complexity)] slot_writes: &mut [Vec<(usize, BackgroundStdio, Option<u32>, bool)>;
                 3],
        consumed: &mut [bool],
        deferred_fd: &mut [bool; 3],
        fds: &[usize],
    ) -> bool {
        for &fd in fds {
            if slot_writes[fd].iter().any(|entry| entry.3) {
                return false;
            }
        }
        for &fd in fds {
            deferred_fd[fd] = true;
        }
        for slot in 0..3 {
            let writes = &mut slot_writes[slot];
            let mut i = 0;
            while i < writes.len() {
                let entry_index = writes[i].0;
                let entry_source = writes[i].2;
                if fds.contains(&slot)
                    || entry_source.is_some_and(|source| fds.contains(&(source as usize)))
                {
                    consumed[entry_index] = false;
                    writes.remove(i);
                } else {
                    i += 1;
                }
            }
            stdio[slot] = writes
                .last()
                .map(|entry| entry.1.clone())
                .unwrap_or_else(|| base_stdio[slot].clone());
        }
        true
    }

    /// GNU make_child fork semantics for an async command that inherits
    /// fd 0 (stdin_redir set, or job-control shell outside a subshell):
    /// the child shares the parent's open file description, file offset
    /// included. Handle-backed endpoints map to DuplicateHandle dups, which
    /// share the file pointer exactly like a fork. Text endpoints and the
    /// FUNCTION_STDIN channel have no kernel object, so the unread tail is
    /// written to a temp file and fd 0 is moved onto it — the same trick
    /// GNU gets for free because here-documents already live in an
    /// unlinked temp file (redir.c here_document_to_fd).
    fn inherited_async_stdin(&mut self) -> BackgroundStdio {
        // FUNCTION_STDIN is the newest fd-0 authority when present: a
        // compound `done <<EOF` stages the body on the text channel while a
        // previous `exec 0<real` may still hold a File endpoint on slot 0 —
        // the virtual text wins, exactly like GNU's dup2 of the heredoc
        // temp file over the earlier descriptor.
        if let Some(remaining) = self.function_stdin_remaining() {
            let bytes = crate::executor::substitution_metadata::shell_text_to_raw_bytes(&remaining);
            match self.materialize_virtual_stdin_fd0(&bytes) {
                Some(file) => {
                    // fd 0 now owns a real endpoint; drop the text channel
                    // so no consumer double-sources it. The compound-command
                    // restore puts the parent's FUNCTION_STDIN back when the
                    // scope ends.
                    self.shell_state.env_vars.remove(FUNCTION_STDIN);
                    self.shell_state.env_vars.remove(FUNCTION_STDIN_OFFSET);
                    return BackgroundStdio::File(file.into());
                }
                None => return BackgroundStdio::Null,
            }
        }
        match self.fd_table.read_endpoint(0) {
            Some(FdReadEndpoint::File(file))
            | Some(FdReadEndpoint::CoprocStdout { fd: file, .. }) => {
                match crate::fd::duplicate_handle_inheritable(file.handle) {
                    Ok(dup) => BackgroundStdio::File(crate::fd::handle_to_redirect_file(dup)),
                    Err(_) => BackgroundStdio::Null,
                }
            }
            Some(FdReadEndpoint::Text(_)) | Some(FdReadEndpoint::ProcessSubstitution(_)) => {
                let bytes = self
                    .fd_table
                    .input_snapshot_bytes(0)
                    .map(|(data, offset)| data[offset.min(data.len())..].to_vec())
                    .unwrap_or_default();
                match self.materialize_virtual_stdin_fd0(&bytes) {
                    Some(file) => BackgroundStdio::File(file.into()),
                    None => BackgroundStdio::Null,
                }
            }
            Some(FdReadEndpoint::InheritedProcessStdin) => BackgroundStdio::Inherit,
            // rubash#1937: a directory endpoint has no spawnable
            // handle; the null device is the closest state (the
            // child's reads see EOF instead of EISDIR — the
            // cross-boundary residual class).
            Some(FdReadEndpoint::Directory) => BackgroundStdio::Null,
            // fd 0 closed or absent: the closest spawnable state to GNU's
            // inherited-but-unreadable descriptor.
            None => BackgroundStdio::Null,
        }
    }

    /// Move fd 0 onto a real temp file holding `bytes`: the FileFd on the
    /// slot keeps the parent's read position in lockstep with any child's
    /// dup (shared file object), which is exactly what GNU's inherited fd
    /// gives a forked async subshell.
    pub(in crate::executor) fn materialize_virtual_stdin_fd0(
        &mut self,
        bytes: &[u8],
    ) -> Option<std::fs::File> {
        let path = self.process_substitution_temp_path().ok()?;
        // rubash#2409: GNU's here_document_to_fd (redir.c:423) makes the
        // document "really temporary" (redir.c:548-551): the scratch
        // file is written through one handle, re-opened by name for
        // reading, and the name is unlinked before the descriptor is
        // ever used — the temp file has no directory entry for its
        // whole working life. The previous body wrote the file and
        // opened it but never unlinked, so every async subshell that
        // inherited a virtual fd 0 (FUNCTION_STDIN text channel or a
        // Text/ProcessSubstitution fd-0 endpoint) leaked a named
        // rubash-process-subst*.tmp into the temp dir — the #2395 leak
        // class on this face (the exec face's fix in
        // materialize_exec_stdin_bytes is the sibling). Mirror GNU:
        // scratch write handle, read re-open while it is alive,
        // immediate unlink on Unix; FILE_FLAG_DELETE_ON_CLOSE carries
        // the same lifetime on Windows (the re-opened handle keeps the
        // delete pending until fd 0 itself closes).
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create(true).truncate(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt as _;
            // FILE_FLAG_DELETE_ON_CLOSE.
            options.custom_flags(0x0400_0000);
        }
        let mut scratch = options.open(&path).ok()?;
        {
            use std::io::Write as _;
            scratch.write_all(bytes).ok()?;
        }
        let file_fd = FileFd::open_read(path).ok()?;
        #[cfg(unix)]
        {
            // The descriptor stays valid after the name is unlinked.
            let _ = std::fs::remove_file(&file_fd.path);
        }
        drop(scratch);
        let dup = crate::fd::duplicate_handle_inheritable(file_fd.handle).ok()?;
        self.set_fd_input_file(0, file_fd, false);
        Some(crate::fd::handle_to_file(dup))
    }

    /// rubash#2681: both callers stage the body for a SPAWNED child
    /// (the async stdio builder and the spawn redirect replay), which
    /// is GNU's forked-child do_redirections context
    /// (execute_cmd.c:5522) — the body's expansion effects belong to
    /// the child and must not leak into the parent, so the expansion
    /// runs inside the fork boundary. A body already expanded at the
    /// do_redirections point rides as a Preexpanded carrier and reads
    /// back verbatim, so the boundary is inert for it.
    pub(in crate::executor) fn materialize_async_stdin_body(
        &mut self,
        command: &CommandNode,
        index: usize,
    ) -> Option<(std::fs::File, std::path::PathBuf)> {
        self.with_forked_heredoc_expansion(|executor| {
            executor.materialize_async_stdin_body_inner(command, index)
        })
    }

    /// Expand the body behind `command.redirects[index]` (a HereDoc or
    /// HereString entry) and stage it on a real temp file, mirroring GNU's
    /// here_document_to_fd so the spawned `-c` child reads an actual
    /// descriptor. `heredoc_redirects` is the parallel store for bodies; an
    /// entry correlates by fd, here-string flag, and ordinal among the
    /// matching `redirects` entries, with the fd-0 legacy fields
    /// (`heredoc`/`here_string` and their carriers) as fallback.
    fn materialize_async_stdin_body_inner(
        &mut self,
        command: &CommandNode,
        index: usize,
    ) -> Option<(std::fs::File, std::path::PathBuf)> {
        use crate::parser::RedirectKind;
        let redirect = &command.redirects[index];
        let want_string = matches!(redirect.kind, RedirectKind::HereString);
        let ordinal = command.redirects[..index]
            .iter()
            .filter(|entry| {
                matches!(entry.kind, RedirectKind::HereDoc | RedirectKind::HereString)
                    && matches!(entry.kind, RedirectKind::HereString) == want_string
                    && entry.fd == redirect.fd
            })
            .count();
        let expanded = command
            .heredoc_redirects
            .iter()
            .filter(|entry| entry.fd == redirect.fd && entry.here_string == want_string)
            .nth(ordinal)
            .map(|entry| self.expand_heredoc_redirect_text(entry))
            .or_else(|| {
                if redirect.fd.is_some() {
                    return None;
                }
                if want_string {
                    // rubash#2409 (same-wave residual): a here-string's
                    // bytes are the expanded word PLUS a trailing
                    // newline (GNU heredoc_expand for r_reading_string,
                    // redir.c:396-397; the correlated path above appends
                    // it in expand_heredoc_redirect_text). The legacy
                    // fallback returned the bare word, so every async
                    // here-string (`cat <<<word &`) lost its newline.
                    let mut expanded = if command.here_string_carrier.is_some() {
                        self.expand_here_string_mut_from_carrier(&command.here_string_carrier)
                    } else {
                        let body = command.here_string.clone()?;
                        self.expand_here_string_mut(&body)
                    };
                    expanded.push('\n');
                    Some(expanded)
                } else if command.heredoc_body.is_some() {
                    Some(self.expand_heredoc_body_mut_from_carrier(&command.heredoc_body))
                } else {
                    let body = command.heredoc.clone()?;
                    Some(self.expand_heredoc_body_mut(&body))
                }
            })?;
        let path = self.process_substitution_temp_path().ok()?;
        // rubash#2409: same leak class as materialize_virtual_stdin_fd0
        // above — the carrier was created by name and never unlinked,
        // so every background command carrying its own heredoc /
        // here-string redirect left a rubash-process-subst*.tmp in the
        // temp dir. GNU's here_document_to_fd (redir.c:423) unlinks
        // the name before the descriptor is used (redir.c:548-551);
        // mirror it here so both callers (the background-stdio face,
        // which discarded the path, and the redirect-replay face,
        // which keeps it only as the FileFd name record) inherit the
        // anonymous lifetime. The returned path is a name record only
        // from here on.
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create(true).truncate(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt as _;
            // FILE_FLAG_DELETE_ON_CLOSE.
            options.custom_flags(0x0400_0000);
        }
        let mut scratch = options.open(&path).ok()?;
        {
            use std::io::Write as _;
            scratch.write_all(expanded.as_bytes()).ok()?;
        }
        let file = std::fs::File::open(&path).ok()?;
        #[cfg(unix)]
        {
            let _ = std::fs::remove_file(&path);
        }
        drop(scratch);
        Some((file, path))
    }
}
