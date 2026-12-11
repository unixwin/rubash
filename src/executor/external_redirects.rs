use super::*;

/// One resolved child-stdio endpoint for an external command's fd 1/2,
/// produced by the ordered walk in [`Executor::plan_external_stdio`].
/// Values follow POSIX dup2 semantics: cloning a slot duplicates the SAME
/// open file description (`File::try_clone` on Windows is a
/// `DuplicateHandle` onto the same kernel object, so the file pointer and a
/// console screen buffer stay shared) — redir.c:1169-1170
/// `/* This is correct.  2>&1 means dup2 (1, 2); */`.
pub(in crate::executor) enum ExternalStdioSlot {
    /// The live fd-1 object: the active capture pipe when a command
    /// substitution owns fd 1 (GNU subst.c:7143 command_substitute hands the
    /// child the pipe write end), otherwise the real process stdout. Every
    /// fd holding this slot shares ONE pipe/handle so merged writes
    /// interleave in true write order.
    LiveStdout,
    /// The live fd-2 object (real process stderr; stderr has no in-process
    /// capture on the external spawn path).
    LiveStderr,
    /// A dup2 snapshot of the REAL process stdout object taken when an
    /// earlier `exec 2>&1`-style dup bound this fd (rubash#170/#223: the
    /// record was taken with no capture active, so the object is the raw
    /// process stdout, never a later-rebound fd 1).
    RealStdoutSnapshot,
    /// A concrete open description: a redirect-opened file, a dup of an
    /// fd-table File endpoint, or a dup of a real stdio handle.
    Handle(crate::fd::RedirectFile),
    /// A file redirect onto fd>=3 (`3>g`): the child's binding is owned by
    /// the `__RUBASH_FD_*` env-key channel in spawn_external_process, which
    /// opens the file itself — the plan must NOT open it too (a second
    /// noclobber open of the just-created file would fail and silently drop
    /// the child's fd). Resolving this slot as a dup source declines the
    /// whole plan (`3>g 2>&3` keeps the legacy route).
    EnvChannelFile,
    Null,
}

impl ExternalStdioSlot {
    fn try_clone(&self) -> Option<Self> {
        match self {
            Self::LiveStdout | Self::LiveStderr | Self::RealStdoutSnapshot | Self::Null => {
                Some(match self {
                    Self::LiveStdout => Self::LiveStdout,
                    Self::LiveStderr => Self::LiveStderr,
                    Self::RealStdoutSnapshot => Self::RealStdoutSnapshot,
                    _ => Self::Null,
                })
            }
            Self::Handle(file) => file.try_clone().ok().map(Self::Handle),
            Self::EnvChannelFile => None,
        }
    }
}

/// Outcome of a successful external stdio plan (see
/// [`Executor::plan_external_stdio`]). Debug skips the reader (a pipe
/// handle with no meaningful debug text).
pub(in crate::executor) enum ExternalStdioOutcome {
    /// The child owns real live handles for fd 1/2; nothing to drain.
    LiveHandles,
    /// The plan bound one or both fds to the active capture through ONE
    /// shared pipe: drain this reader to EOF and write the bytes into the
    /// capture (the merge order is already inside the stream). The second
    /// field is the capture generation the pipe was materialized for —
    /// the drain addresses THAT capture scope, never fd 1's current
    /// endpoint: a function-call wrap between the plan and the drain may
    /// have rebound fd 1 (rubash#2031: `$(f 2>&1 >/dev/null)` with an
    /// external leaf in f sent the merged bytes into the /dev/null-bound
    /// fd 1's file instead of the substitution capture).
    CapturePipe(os_pipe::PipeReader, usize),
}

impl std::fmt::Debug for ExternalStdioOutcome {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::LiveHandles => f.write_str("LiveHandles"),
            Self::CapturePipe(..) => f.write_str("CapturePipe(..)"),
        }
    }
}

/// The realized stdio plan handed to `std::process::Command`: which of the
/// child's fd 1/fd 2 stay inherited, and the reader side of the shared
/// capture pipe (when the plan bound any fd to the active capture) that
/// `spawn_external_process` drains into the capture after the child exits.
struct ExternalStdioPlan {
    stdout: Option<Stdio>,
    stderr: Option<Stdio>,
    capture_reader: Option<os_pipe::PipeReader>,
    /// Capture generation `capture_reader`'s pipe was materialized for
    /// (meaningful only when `capture_reader` is Some).
    capture_generation: usize,
    /// Fds among 1/2 whose final slot is closed (a `>&-` binding, an
    /// ambient `exec >&-`, a moved-from source): GNU redir.c
    /// r_close_this leaves them CLOSED in the child, so the spawn
    /// inherits the descriptor and a pre_exec close removes it — a
    /// null device would let the child's writes succeed invisibly
    /// (rubash#2378).
    closed_fds: Vec<u32>,
}

/// Registers a pre_exec close of the given std fds on a spawn, so the
/// child execs with those descriptors genuinely closed and its writes
/// fail EBADF inside the child (redir.c r_close_this; rubash#2378). A
/// child that reports its own write failures (dash's printf `I/O
/// error` on the surviving stream) is observable behavior of GNU's
/// model; a capture pipe or /dev/null in that slot would swallow the
/// writes silently instead.
#[cfg(unix)]
fn attach_child_stdio_closes(process: &mut Command, closed_fds: &[u32]) {
    if closed_fds.is_empty() {
        return;
    }
    let fds: Vec<std::os::unix::io::RawFd> = closed_fds
        .iter()
        .map(|fd| *fd as std::os::unix::io::RawFd)
        .collect();
    unsafe {
        use std::os::unix::process::CommandExt;
        process.pre_exec(move || {
            for fd in &fds {
                libc::close(*fd);
            }
            Ok(())
        });
    }
}

/// rubash#2550: the child stdio slot for an fd-table /dev/full
/// binding (rubash#1898's symbolic `FdWriteEndpoint::FullDevice`).
/// GNU's permanent `exec 1>/dev/full` installs the OPENED device in
/// the shell's own descriptor table (redir.c:237 do_redirections ->
/// redir.c:790 do_redirection_internal, the open at redir.c:725
/// redir_open) and a forked child inherits that descriptor
/// (execute_cmd.c make_child): its writes fail ENOSPC inside the
/// child, which diagnoses itself and exits nonzero. The symbolic
/// endpoint carries no handle, so where the platform has the kernel
/// device, open it fresh for the child — an independent open of
/// /dev/full is indistinguishable (the device keeps no offset or
/// state). Where no device exists behind the spelling (the Windows
/// simulation) or the open fails, the binding stays unresolvable
/// here and the caller declines to the legacy route, keeping the
/// #1898 sink contract for the in-shell faces.
/// rubash#2533/#3312: the spawn-side open of a `/dev/full` output
/// target. GNU redir_open (redir.c:725) consults only its special
/// filename list (/dev/fd, /dev/std*, /dev/tcp|udp) and opens
/// anything else — /dev/full included — with a plain open(2); the
/// forked or exec'd image inherits that device, its write fails
/// ENOSPC inside the child, and the child diagnoses itself and
/// exits nonzero. Where the platform has the kernel device, open
/// it; None (no such class, the Windows simulation, or a failed
/// open) leaves the caller on the #1898 stand-in sink, which only
/// serves the faces that need the open itself to succeed.
pub(in crate::executor) fn open_spawn_full_device(target: &str, append: bool) -> Option<File> {
    if !crate::special_paths::is_full_device(target) {
        return None;
    }
    #[cfg(unix)]
    {
        let opened = if append {
            OpenOptions::new().write(true).append(true).open(target)
        } else {
            OpenOptions::new().write(true).open(target)
        };
        if let Ok(file) = opened {
            return Some(file);
        }
    }
    #[cfg(not(unix))]
    let _ = append;
    None
}

fn full_device_stdio_slot() -> Option<ExternalStdioSlot> {
    #[cfg(unix)]
    {
        if let Ok(file) = OpenOptions::new().write(true).open("/dev/full") {
            return Some(ExternalStdioSlot::Handle(file.into()));
        }
    }
    None
}

impl Executor {
    pub(in crate::executor) fn apply_external_redirects(
        &mut self,
        cmd: &CommandNode,
        process: &mut Command,
        mut preopened: Option<
            &mut std::collections::HashMap<usize, std::rc::Rc<crate::executor::fd_table::FileFd>>,
        >,
    ) -> Result<(), ExecuteError> {
        self.apply_external_stdin_redirect(cmd, process)?;
        // niubash#144: for EXTERNAL children the merged-output family gets
        // real shared handles (one open file description, or one capture
        // pipe) — the single true path; there is no capture-replay route
        // anymore. The planner declines only shapes it cannot express as
        // live handles; those flow into the per-fd legacy branches below,
        // which mark any stream they pipe so the parent drains it
        // (external_stdio_piped_fallback).
        self.external_stdio_piped_fallback = false;
        // rubash#2235: a fresh command recomputes its own numbered
        // input bindings (see Executor::own_input_bindings).
        self.own_input_bindings.clear();
        // rubash#3875: the planner consumes the preopened map as it
        // walks and may still decline AFTER adopting an entry (a
        // later list entry it cannot express) — the adopted entries
        // would be lost to the legacy branches below, which then
        // re-open a target the gate already created (the
        // probe-then-bind residual of rubash#3828). Run the planner
        // on a duplicate-handle clone of the map instead: on
        // acceptance, drop from the caller's map exactly the
        // positions the planner consumed (the fd>=3 remainder rides
        // to the spawn delivery); on decline, the clone drops and
        // the caller's map stays intact for the legacy branches.
        // When a handle cannot be duplicated, lend the planner the
        // caller's map directly (the pre-#3875 shape).
        let mut plan_clone = preopened
            .as_deref()
            .and_then(|map| self.clone_preopened_map(map));
        let plan_result = match &mut plan_clone {
            Some(clone) => self.plan_external_stdio(cmd, Some(clone))?,
            None => {
                self.plan_external_stdio(cmd, preopened.as_mut().map(|opened| &mut **opened))?
            }
        };
        match plan_result {
            Some(plan) => {
                if let (Some(clone), Some(original)) = (&plan_clone, preopened.as_deref_mut()) {
                    let consumed: Vec<usize> = original
                        .keys()
                        .filter(|position| !clone.contains_key(position))
                        .copied()
                        .collect();
                    for position in consumed {
                        original.remove(&position);
                    }
                }
                let ExternalStdioPlan {
                    stdout,
                    stderr,
                    capture_reader,
                    capture_generation,
                    closed_fds,
                } = plan;
                if let Some(stdio) = stdout {
                    process.stdout(stdio);
                }
                if let Some(stdio) = stderr {
                    process.stderr(stdio);
                }
                #[cfg(unix)]
                attach_child_stdio_closes(process, &closed_fds);
                #[cfg(not(unix))]
                let _ = &closed_fds;
                self.external_stdio_outcome = Some(match capture_reader {
                    Some(reader) => ExternalStdioOutcome::CapturePipe(reader, capture_generation),
                    None => ExternalStdioOutcome::LiveHandles,
                });
                return Ok(());
            }
            None => self.external_stdio_outcome = None,
        }
        // GNU redir.c r_close_this (do_redirection_internal): a closed fd
        // 1/2 stays closed in the child, its write() fails EBADF inside
        // the child, and the shell reports NOTHING — the child's own
        // exit status stands (sh_chkwrite, builtins/common.c:320-334,
        // folds only a BUILTIN's flush failure into a status; a foreign
        // child's failed writes are invisible to the parent). The closed
        // fd therefore stays closed in the child here too (inherit +
        // pre_exec close): piping it would let the child's writes
        // succeed into the pipe, and the child would never report the
        // failure GNU's child reports on its surviving stream (a dash
        // printf's `I/O error` line). The OPEN sibling keeps the capture
        // pipe; the parent routes its drained bytes through the ordered
        // state (write_external_captured_streams) in foreign-drain mode,
        // which discards anything bound for a closed target and likewise
        // leaves the child's status alone (rubash#2378).
        if self.external_output_fds_closed(cmd) {
            let (closed1, closed2) = self.external_final_closed_stdio(cmd);
            #[cfg(unix)]
            {
                let mut closes = Vec::new();
                if closed1 {
                    closes.push(1u32);
                } else {
                    process.stdout(Stdio::piped());
                }
                if closed2 {
                    closes.push(2u32);
                } else {
                    process.stderr(Stdio::piped());
                }
                attach_child_stdio_closes(process, &closes);
            }
            #[cfg(not(unix))]
            {
                let _ = (closed1, closed2);
                process.stdout(Stdio::piped());
                process.stderr(Stdio::piped());
            }
            self.external_stdio_piped_fallback = true;
            return Ok(());
        }
        // rubash#3875: the legacy branches adopt the gate's recorded
        // opens by list position — when the plan declines, its
        // refusal must not send them back to a by-path open of a
        // target the gate already created (the probe-then-bind
        // residual of rubash#3828).
        if self.apply_external_combined_output_redirect(
            cmd,
            process,
            preopened.as_mut().map(|opened| &mut **opened),
        )? {
            return Ok(());
        }
        self.apply_external_stdout_redirect(
            cmd,
            process,
            preopened.as_mut().map(|opened| &mut **opened),
        )?;
        self.apply_external_stderr_redirect(cmd, process, preopened)?;
        Ok(())
    }

    /// rubash#3875: duplicate-handle clone of a preopened map (see
    /// the planner handoff in apply_external_redirects) — None when
    /// any handle cannot be duplicated, so the caller falls back
    /// to lending the planner the original map.
    fn clone_preopened_map(
        &self,
        map: &std::collections::HashMap<usize, std::rc::Rc<crate::executor::fd_table::FileFd>>,
    ) -> Option<std::collections::HashMap<usize, std::rc::Rc<crate::executor::fd_table::FileFd>>>
    {
        let mut clone = std::collections::HashMap::with_capacity(map.len());
        for (position, file_fd) in map {
            let file = file_fd.duplicate_redirect_file().ok()?;
            clone.insert(
                *position,
                crate::executor::fd_table::FileFd::from_redirect_file(file, file_fd.path.clone()),
            );
        }
        Some(clone)
    }

    /// rubash#3875: adopt the preflight gate's open for the entry at
    /// `position` as a stdio File — a dup of the gate's handle, so
    /// the child shares the gate's ONE open file description (GNU's
    /// fork+dup2 shape) instead of re-opening the path. None when
    /// the gate recorded no open for the position (the caller's
    /// by-path open is then the entry's one open).
    fn take_preopened_stdio_file(
        &self,
        preopened: &mut Option<
            &mut std::collections::HashMap<usize, std::rc::Rc<crate::executor::fd_table::FileFd>>,
        >,
        position: usize,
    ) -> Option<crate::fd::RedirectFile> {
        let file_fd = preopened.as_deref_mut()?.remove(&position)?;
        file_fd.duplicate_redirect_file().ok()
    }

    /// GNU redir.c r_close_this: `>&-` / `2>&-` (RedirectKind::CloseOutput,
    /// which also covers `>&N-`-with-N-closed via the parser's kind
    /// classification) leaves fd 1/2 CLOSED in the child, and an ambient
    /// fd-table close (`exec >&-`) has the same effect. True when either
    /// std fd of this command resolves closed.
    fn external_output_fds_closed(&self, cmd: &CommandNode) -> bool {
        (1..=2).any(|fd| self.fd_table.has_entry(fd) && !self.fd_table.is_open_for_write(fd))
            || cmd.redirects.iter().any(|redirect| {
                // rubash#2522: a `{var}` entry has no static redirector
                // (`fd` is None; the name lives in `fd_var`), so it must
                // never fall into the defaulted-fd arm below, which
                // reads None as fd 1. varfd_close_hits_stdio judges
                // those entries by the descriptor the variable names.
                redirect.fd_var.is_none()
                    && redirect.fd.map_or(true, |fd| fd <= 2)
                    && matches!(redirect.kind, crate::parser::RedirectKind::CloseOutput)
            })
            || self.varfd_close_hits_stdio(cmd)
    }

    /// rubash#2522: whether the recorded `{var}` close at `position`
    /// in `cmd`'s list is an output-side close — its owning entry is
    /// a `{var}>&-` close or the move source of a `{var}>&N-` dup.
    fn varfd_close_record_is_output_close(&self, cmd: &CommandNode, position: usize) -> bool {
        cmd.redirects.get(position).is_some_and(|entry| {
            matches!(
                entry.kind,
                crate::parser::RedirectKind::CloseOutput
                    | crate::parser::RedirectKind::DuplicateOutput
            )
        })
    }

    /// rubash#2522: whether any `{var}` output close in this
    /// command's list closes fd 1 or 2. GNU's walk closes the
    /// descriptor the variable's value names (do_redirection_internal,
    /// case r_close_this, redir.c:1239; the REDIR_VARASSIGN arm
    /// resolves `redirector = redir_varvalue(redirect)`,
    /// redir.c:1244), never a defaulted fd 1. The dynamic-fd applier
    /// records exactly those descriptors in fd_var_pending_closes
    /// (generation-guarded, the same records the redirect gate
    /// folds); where the spawn delivery has already consumed the
    /// records — the post-wait routing caller — the variable's
    /// current value is the same resolution the applier performed
    /// (dynamic_fd_variable_value).
    fn varfd_close_hits_stdio(&self, cmd: &CommandNode) -> bool {
        if self.fd_var_pending_close_generation == self.fd_var_close_generation
            && self.fd_var_pending_closes.iter().any(|&(position, fd)| {
                fd <= 2 && self.varfd_close_record_is_output_close(cmd, position)
            })
        {
            return true;
        }
        cmd.redirects.iter().any(|redirect| {
            let Some(name) = redirect.fd_var.as_deref() else {
                return false;
            };
            matches!(redirect.kind, crate::parser::RedirectKind::CloseOutput)
                && self
                    .dynamic_fd_variable_value(name)
                    .is_some_and(|fd| fd <= 2)
        })
    }

    /// rubash#2522: whether the dup spelling `target` on std fd
    /// `fd` of this command duplicates a descriptor this command's
    /// own list binds before the dup's position. GNU's walk
    /// resolves the source AT the dup's position (redir.c:237
    /// do_redirections); the legacy stdio arms below resolve dup
    /// sources against the AMBIENT fd table only, so a list-bound
    /// source must take the piped drain, whose post-wait routing
    /// walk resolves the binding positionally — the division of
    /// labor the stdio planner's own decline names (rubash#2329:
    /// a list-bound spelling "declines to the legacy route, whose
    /// walks resolve the binding positionally"). Without this, the
    /// arm dup'd the ambient descriptor (`9>seed` in the parent
    /// beat the list's own `9>o1.txt` for a `2>&9`).
    fn dup_source_bound_by_own_list(&self, cmd: &CommandNode, fd: u32, target: &str) -> bool {
        let Some((source, _)) = redirect_target_fd_and_move(target) else {
            return false;
        };
        // Self-dup is a no-op (redir.c redir_fd != redirector
        // guard; rubash#1236) and needs no drain.
        if source == fd {
            return false;
        }
        let position = cmd
            .redirects
            .iter()
            .rposition(|entry| {
                entry.fd_var.is_none()
                    && matches!(entry.kind, crate::parser::RedirectKind::DuplicateOutput)
                    && entry.fd.unwrap_or(1) == fd
                    && self.expand_redirect_target(entry) == target
            })
            .unwrap_or(cmd.redirects.len());
        !matches!(
            self.in_list_binding(cmd, position, source),
            crate::executor::external_setup::InListBinding::NotBound
        )
    }

    /// rubash#2522: fold this command's recorded `{var}` output
    /// closes with list position < `before` into `state`, in walk
    /// order (the positional fold the redirect gate performs,
    /// redirection.rs). `folded` counts the records consumed so far;
    /// the generation stamp confines the fold to this command's
    /// applier run.
    fn fold_varfd_output_closes(
        &self,
        cmd: &CommandNode,
        state: &mut std::collections::HashMap<u32, bool>,
        folded: &mut usize,
        before: usize,
    ) {
        if self.fd_var_pending_close_generation != self.fd_var_close_generation {
            return;
        }
        while *folded < self.fd_var_pending_closes.len()
            && self.fd_var_pending_closes[*folded].0 < before
        {
            let (position, closed_fd) = self.fd_var_pending_closes[*folded];
            if self.varfd_close_record_is_output_close(cmd, position) {
                state.insert(closed_fd, true);
            }
            *folded += 1;
        }
    }

    /// Final closed state of fd 1/2 for `cmd`: the ambient fd-table
    /// state walked through the command's own redirects in order (GNU
    /// do_redirections applies them left to right and only the final
    /// binding reaches the child — a `>&-` an earlier `>file` reopens
    /// is not closed, and vice versa). Only the open/closed bit is
    /// tracked per fd; handle identity stays with the ordered routes.
    fn external_final_closed_stdio(&self, cmd: &CommandNode) -> (bool, bool) {
        use crate::parser::RedirectKind;
        let mut state: std::collections::HashMap<u32, bool> = std::collections::HashMap::from([
            (
                1,
                self.fd_table.has_entry(1) && !self.fd_table.is_open_for_write(1),
            ),
            (
                2,
                self.fd_table.has_entry(2) && !self.fd_table.is_open_for_write(2),
            ),
        ]);
        // rubash#2522: `{var}` entries are skipped by the static
        // walk: a `{var}` bind allocates a fresh descriptor (never
        // fd 1/2), and a `{var}` close's effect is its recorded
        // (position, descriptor) pair, folded in at its list
        // position. Reading the entry's missing static fd as the
        // defaulted fd 1 (the pre-fix walk) marked fd 1 closed for
        // EVERY `{var}>&-` and let a `{var}>file` bind reopen it.
        let mut folded_closes = 0usize;
        for (index, redirect) in cmd.redirects.iter().enumerate() {
            self.fold_varfd_output_closes(cmd, &mut state, &mut folded_closes, index);
            if redirect.fd_var.is_some() {
                continue;
            }
            let fd = redirect.fd.unwrap_or(1);
            match redirect.kind {
                RedirectKind::CloseOutput => {
                    state.insert(fd, true);
                }
                RedirectKind::Output | RedirectKind::Append | RedirectKind::ClobberOutput => {
                    state.insert(fd, is_closed_redirect_target(&redirect.target));
                }
                RedirectKind::DuplicateOutput => {
                    if is_closed_redirect_target(&redirect.target) {
                        state.insert(fd, true);
                    } else if let Some((source, move_source)) =
                        redirect_target_fd_and_move(&redirect.target)
                    {
                        let source_closed = state.get(&source).copied().unwrap_or(false);
                        state.insert(fd, source_closed);
                        if move_source && source != fd {
                            state.insert(source, true);
                        }
                    } else {
                        // `>&word` opens the word: the fd ends open.
                        state.insert(fd, false);
                    }
                }
                _ => {}
            }
        }
        self.fold_varfd_output_closes(cmd, &mut state, &mut folded_closes, usize::MAX);
        (
            state.get(&1).copied().unwrap_or(false),
            state.get(&2).copied().unwrap_or(false),
        )
    }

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
    fn plan_external_stdio(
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
            let is_default_slot = |slot: &ExternalStdioSlot| match (fd, slot) {
                (1, ExternalStdioSlot::LiveStdout) | (2, ExternalStdioSlot::LiveStderr) => true,
                _ => false,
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
                    ExternalStdioSlot::Handle(file_fd.duplicate_redirect_file()?)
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
                        let alias_is_capture = slot_is_live_capture
                            || (ambient_is_stdout && ambient_has_capture_gen);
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
                    let stderr = file.try_clone().ok().map(ExternalStdioSlot::Handle);
                    let Some(stderr) = stderr else {
                        return Ok(None);
                    };
                    slots.insert(1, ExternalStdioSlot::Handle(file));
                    slots.insert(2, stderr);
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
                    let slot = ExternalStdioSlot::Handle(file);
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
                    } else if is_fd1 {
                        None
                    } else {
                        Some(dup_process_handle(1)?.into_stdio())
                    }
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
            closed_fds,
        }))
    }

    /// rubash#3828: adopt the gate's own open for this list position
    /// when the preflight recorded one (see
    /// `OutputFdState::preopened`) — the walk already opened this
    /// plain-file target, so a second open by path would fail EACCES
    /// when the created mode lacks owner-write, although GNU opens
    /// each redirect target exactly once per entry (redir.c
    /// do_redirections). The adopted description is duplicated (the
    /// gate keeps its own handle); a position with no recorded open
    /// falls through to `open_external_combined_target` unchanged
    /// (fd-alias / synthetic / device targets, and callers whose
    /// preflight never ran).
    fn adopt_preopened_combined_target(
        &self,
        position: usize,
        mut preopened: Option<
            &mut std::collections::HashMap<usize, std::rc::Rc<crate::executor::fd_table::FileFd>>,
        >,
        target: &str,
        redirect: &Redirect,
    ) -> Result<Option<crate::fd::RedirectFile>, ExecuteError> {
        if let Some(file_fd) = preopened
            .as_deref_mut()
            .and_then(|opened| opened.remove(&position))
        {
            return Ok(Some(file_fd.duplicate_redirect_file()?));
        }
        self.open_external_combined_target(target, redirect)
    }

    /// Opens one output target for the external stdio plan: `/dev/null` maps
    /// to the null slot, append forms open O_APPEND, plain/clobber forms go
    /// through the shell's noclobber-aware `create_redirect_output`. Returns
    /// `Ok(None)` for shapes the planner declines (fd-target words).
    fn open_external_combined_target(
        &self,
        target: &str,
        redirect: &Redirect,
    ) -> Result<Option<crate::fd::RedirectFile>, ExecuteError> {
        if is_null_device(target) {
            // A null target needs a plain writable handle. File::create's
            // truncate-bearing open shape does not apply to a device (and
            // stricter hosts reject it for device objects); the write-only
            // open is what the fd layer's device arms use (niubash#519).
            let null = if cfg!(windows) {
                OpenOptions::new().write(true).open("NUL")
            } else {
                File::create("/dev/null")
            }
            .map_err(|e| crate::posix_errors::path_error(target, e))?;
            return Ok(Some(null.into()));
        }
        if redirect_target_fd(target).is_some() || dev_stdio_redirect_fd(target).is_some() {
            return Ok(None);
        }
        // rubash#2533: a /dev/full target gets the REAL device handle
        // wherever the platform has one. GNU hands the child the
        // opened device itself (redir.c do_redirections, dup2 onto
        // the child's fd), so the write fails ENOSPC inside the
        // child, which diagnoses itself (`/bin/echo: write error:
        // No space left on device`) and exits nonzero — the failure
        // stays the child's, in status and in wording. The stand-in
        // sink create_redirect_output returns for this class
        // (rubash#1898) absorbs the writes instead: right for the
        // faces that only need the open to succeed where /dev/full
        // is a simulated spelling with no kernel device behind it,
        // wrong for a spawn. On unix the device is a kernel object —
        // open it directly; where that open fails, the sink contract
        // below stands.
        if let Some(file) = open_spawn_full_device(target, redirect.append) {
            return Ok(Some(file.into()));
        }
        let file = if redirect.append {
            // The append open error must carry the target word like every
            // other redirect diagnostic (redir.c:149-176 redirection_error,
            // issue #518): a bare OS error renders message-only and drops
            // `$FIX/b` from `$FIX/b: No such file or directory`. The open
            // classifies through the registry (rubash#1964) — a net
            // target connects instead of raw-opening its mapped name.
            self.open_append_target_for(Some(redirect), target)
                .map_err(|e| crate::posix_errors::path_error(target, e))?
        } else {
            self.create_redirect_output_for(Some(redirect), target, redirect.clobber)?
        };
        Ok(Some(file))
    }

    fn apply_external_combined_output_redirect(
        &self,
        cmd: &CommandNode,
        process: &mut Command,
        mut preopened: Option<
            &mut std::collections::HashMap<usize, std::rc::Rc<crate::executor::fd_table::FileFd>>,
        >,
    ) -> Result<bool, ExecuteError> {
        if let (Some(stdout_redirect), Some(stderr_redirect)) =
            (&cmd.redirect_out, &cmd.redirect_err_append)
        {
            let stdout_target = self.expand_redirect_target(stdout_redirect);
            let stderr_target = self.expand_redirect_target(stderr_redirect);
            // rubash#4531: descriptor targets (`>&3 2>&1`) are not filenames;
            // decline here so the separate stdout/stderr redirectors dup fd 3.
            if stdout_target == stderr_target
                && redirect_target_fd(&stdout_target).is_none()
                && dev_stdio_redirect_fd(&stdout_target).is_none()
            {
                // rubash#3875: adopt the gate's one open for the
                // combined entry when the plan declined (the
                // plan-side adoption, reused for the legacy branch);
                // the by-path create below stays for entries the
                // gate never recorded.
                let position = self.output_entry_position(cmd, 1, &stdout_target);
                let file = match self.adopt_preopened_combined_target(
                    position,
                    preopened.as_mut().map(|opened| &mut **opened),
                    &stdout_target,
                    stdout_redirect,
                )? {
                    Some(file) => file,
                    None => self.create_redirect_output_for(
                        Some(stdout_redirect),
                        &stdout_target,
                        stdout_redirect.clobber,
                    )?,
                };
                process.stderr(file.try_clone()?.into_stdio());
                process.stdout(file.into_stdio());
                return Ok(true);
            }
        }

        if let (Some(stdout_redirect), Some(stderr_redirect)) =
            (&cmd.append, &cmd.redirect_err_append)
        {
            let stdout_target = self.expand_redirect_target(stdout_redirect);
            let stderr_target = self.expand_redirect_target(stderr_redirect);
            // rubash#4531: descriptor targets are not filenames (see above).
            if stdout_target == stderr_target
                && redirect_target_fd(&stdout_target).is_none()
                && dev_stdio_redirect_fd(&stdout_target).is_none()
            {
                // rubash#3875: same adoption as the truncating pair
                // above; the classified append open (rubash#1964)
                // stays for entries the gate never recorded.
                let position = self.output_entry_position(cmd, 1, &stdout_target);
                let file = match self.adopt_preopened_combined_target(
                    position,
                    preopened.as_mut().map(|opened| &mut **opened),
                    &stdout_target,
                    stdout_redirect,
                )? {
                    Some(file) => file,
                    None => self
                        .open_append_target_for(Some(stdout_redirect), &stdout_target)
                        .map_err(|e| crate::posix_errors::path_error(&stdout_target, e))?,
                };
                process.stderr(file.try_clone()?.into_stdio());
                process.stdout(file.into_stdio());
                return Ok(true);
            }
        }

        Ok(false)
    }

    /// rubash#2329: the list position of the output entry a mirror
    /// field projects — the last output-side entry for `fd` whose
    /// expanded target is `target` — or one past the end when the
    /// field has no list twin (synthesized commands). The alias
    /// resolvers judge an in-list binding at the spelling's own
    /// position (redir.c:237 do_redirections).
    pub(in crate::executor) fn output_entry_position(
        &self,
        cmd: &CommandNode,
        fd: u32,
        target: &str,
    ) -> usize {
        cmd.redirects
            .iter()
            .rposition(|entry| {
                entry.fd_var.is_none()
                    && matches!(
                        entry.kind,
                        crate::parser::RedirectKind::Output
                            | crate::parser::RedirectKind::Append
                            | crate::parser::RedirectKind::ClobberOutput
                            | crate::parser::RedirectKind::CombinedOutput
                            | crate::parser::RedirectKind::CombinedAppend
                    )
                    && entry.fd.unwrap_or(1) == fd
                    && self.expand_redirect_target(entry) == target
            })
            .unwrap_or(cmd.redirects.len())
    }

    fn apply_external_stdout_redirect(
        &mut self,
        cmd: &CommandNode,
        process: &mut Command,
        mut preopened: Option<
            &mut std::collections::HashMap<usize, std::rc::Rc<crate::executor::fd_table::FileFd>>,
        >,
    ) -> Result<(), ExecuteError> {
        let mut redirected = false;
        if let Some(ref redirect) = cmd.redirect_out {
            let target = self.expand_redirect_target(redirect);
            if let Some(fd) = redirect_target_fd(&target) {
                if self.apply_external_coproc_output(process, fd, true)? {
                    redirected = true;
                }
            }
            if redirected {
                return Ok(());
            }
            self.apply_external_stdout_target(
                cmd,
                process,
                &target,
                redirect.clobber,
                Some(redirect),
                preopened.as_mut().map(|opened| &mut **opened),
            )?;
            redirected = true;
        }

        if let Some(ref redirect) = cmd.append {
            // Injected group redirect already bound on fd 1: fall through to
            // the fd-table dup below so the child inherits the group's shared
            // open file description (see injected_redirect_fd_is_bound).
            if !self.injected_redirect_fd_is_bound(redirect, 1) {
                let target = self.expand_redirect_target(redirect);
                if let Some(fd) = redirect_target_fd(&target) {
                    if self.apply_external_coproc_output(process, fd, true)? {
                        redirected = true;
                    }
                }
                if redirected {
                    return Ok(());
                }
                if is_closed_redirect_target(&target) {
                    process.stdout(Stdio::null());
                } else if redirect_target_fd(&target) == Some(2)
                    || self.output_fd_redirects_to_stderr(&target)
                    || self.dup_source_bound_by_own_list(cmd, 1, &target)
                {
                    process.stdout(Stdio::piped());
                    self.external_stdio_piped_fallback = true;
                } else if self.output_fd_redirects_to_stdout(&target) {
                    // rubash#4529: pipe when a capture is active so the parent
                    // routes stdout by the target fd's stdout_alias_generation.
                    if self.stdout_capture.is_some()
                        || crate::executor::shell_options::stdout_capture_active()
                    {
                        process.stdout(Stdio::piped());
                        self.external_stdio_piped_fallback = true;
                    }
                } else if let Some(opened) = self.open_alias_spelling_fresh_output_positional(
                    cmd,
                    self.output_entry_position(cmd, 1, &target),
                    &target,
                    true,
                    true,
                ) {
                    // rubash#2285: append form of the alias arm in
                    // apply_external_stdout_target — a fresh
                    // O_APPEND open of the resolved regular file.
                    process.stdout(opened?.into_stdio());
                } else if self.apply_external_complementary_target(process, &target, false)? {
                    // rubash#2385: complementary-end target (see
                    // apply_external_stdout_target's arm).
                } else if self.has_output_fd_target(&target) {
                    process.stdout(self.open_output_fd_append(&target)?.into_stdio());
                } else if let Some(source) = self.writeless_dup_source(&target) {
                    // rubash#3941: append form of the write-less dup
                    // arm in apply_external_stdout_target.
                    return Err(Self::bad_fd_dup_error(source));
                } else if redirect_target_fd(&target).is_none() {
                    // rubash#3875: adopt the gate's one open for this
                    // entry when the plan declined and the gate
                    // recorded one; the classified append open below
                    // (rubash#1964) stays for unrecorded entries.
                    let position = self.output_entry_position(cmd, 1, &target);
                    let file = match self.take_preopened_stdio_file(&mut preopened, position) {
                        Some(file) => file,
                        None => self
                            .open_append_target_for(Some(redirect), &target)
                            .map_err(|e| crate::posix_errors::path_error(&target, e))?,
                    };
                    process.stdout(file.into_stdio());
                }
                redirected = true;
            }
        }

        if !redirected {
            if self.fd_table.has_entry(1) && !self.fd_table.is_open_for_write(1) {
                process.stdout(Stdio::null());
            } else if matches!(
                self.fd_table.write_endpoint(1),
                Some(FdWriteEndpoint::Stderr)
            ) {
                process.stdout(Stdio::piped());
                self.external_stdio_piped_fallback = true;
            } else if let Some(FdWriteEndpoint::File(file_fd)) = self.fd_table.write_endpoint(1) {
                let file = file_fd.duplicate_redirect_file()?;
                process.stdout(file.into_stdio());
            } else if self.stdout_capture.is_some()
                || crate::executor::shell_options::stdout_capture_active()
            {
                // The thread-local capture covers builtin pipeline stages
                // (execute_builtin_pipeline_stage): a builtin that spawns an
                // external command transitively (`command find`, `eval
                // "find ..."`, `env find`) must pipe that child's stdout into
                // the stage capture instead of inheriting the process
                // stdout, where it would leak past the downstream pipe
                // element (unixwin/niubash#93).
                process.stdout(Stdio::piped());
                self.external_stdio_piped_fallback = true;
            }
        }

        Ok(())
    }

    /// rubash#2385: realize a complementary-end target for an
    /// external child — the target is a PATH spelling naming a pipe
    /// READ end, so no branch of the callers' chains fires (the
    /// source has no write endpoint to dup, no file to reopen) and
    /// without this arm the child silently inherits the real
    /// stdout/stderr (the #2285 disease, complementary class).
    /// A kernel-pipe complementary end is a real file description:
    /// the child holds a dup of it and writes the pipe itself. An
    /// in-memory channel cannot cross the spawn boundary, so the
    /// child writes a capture pipe and the post-external routing
    /// walk appends the drained bytes to the queue (the
    /// piped-fallback transport). Returns true when it set the
    /// process's stdio.
    fn apply_external_complementary_target(
        &mut self,
        process: &mut Command,
        target: &str,
        stderr: bool,
    ) -> Result<bool, ExecuteError> {
        let Some(source) = dev_stdio_redirect_fd(target) else {
            return Ok(false);
        };
        if self.fd_table.output_endpoint(source).is_some() {
            return Ok(false);
        }
        let Some(endpoint) = self.fd_alias_complementary_write_endpoint(source) else {
            return Ok(false);
        };
        match endpoint {
            FdWriteEndpoint::File(file_fd) => {
                let file = file_fd.duplicate_redirect_file()?;
                if stderr {
                    process.stderr(file.into_stdio());
                } else {
                    process.stdout(file.into_stdio());
                }
            }
            FdWriteEndpoint::PipeChannel(_) => {
                if stderr {
                    process.stderr(Stdio::piped());
                } else {
                    process.stdout(Stdio::piped());
                }
                self.external_stdio_piped_fallback = true;
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// rubash#3941: an output dup target (`>&N` / `N>&M`, plain or
    /// append form) whose source slot is OPEN but has no write
    /// endpoint — a read-only description, e.g. an inherited
    /// input-only slot or a procsub body's plan-restored fd. The
    /// stdio planner declines the shape (its dup resolution finds
    /// no write slot) and the legacy chains below have no arm for
    /// it either: they fell through with the child's stdio
    /// untouched, so the child silently inherited the ambient
    /// stream and a procsub body's bytes leaked onto the shell's
    /// stdout instead of failing EBADF. The routing walk models
    /// the same source as write-less and fails the redirect
    /// (redirection.rs `ListBound::ReadOnly`); mirror that verdict
    /// here: the redirect fails and the command does not run. A
    /// source the table does not hold open at all returns None and
    /// keeps the existing missing-fd handling; a closed source is
    /// claimed by the closed-target arms.
    fn writeless_dup_source(&self, target: &str) -> Option<u32> {
        let source = redirect_target_fd(target)?;
        if self.fd_table.is_closed(source) || self.fd_table.output_endpoint(source).is_some() {
            return None;
        }
        self.fd_table.entries.get(&source).map(|_| source)
    }

    /// The bad-fd redirect failure for a write-less dup source, in
    /// the shape the input side established for its mirror case
    /// (external_setup.rs, rubash#3792): the executor renders it
    /// with the command's diagnostic envelope and the command
    /// never spawns.
    fn bad_fd_dup_error(source: u32) -> ExecuteError {
        io::Error::new(
            io::ErrorKind::Other,
            format!("{source}: Bad file descriptor"),
        )
        .into()
    }

    /// rubash#3372: `redirect` is the node being applied — the create
    /// arm below resolves its byte spelling through the node's own
    /// record, never the folded-string record a sibling redirect may
    /// own (e.g. `true >"$b" 2>"$a"` created the raw-byte file for
    /// the genuine leg).
    fn apply_external_stdout_target(
        &mut self,
        cmd: &CommandNode,
        process: &mut Command,
        target: &str,
        clobber: bool,
        redirect: Option<&crate::parser::Redirect>,
        mut preopened: Option<
            &mut std::collections::HashMap<usize, std::rc::Rc<crate::executor::fd_table::FileFd>>,
        >,
    ) -> Result<(), ExecuteError> {
        if is_closed_redirect_target(target) {
            process.stdout(Stdio::null());
        } else if redirect_target_fd(target) == Some(2)
            || self.output_fd_redirects_to_stderr(target)
            || self.dup_source_bound_by_own_list(cmd, 1, target)
        {
            process.stdout(Stdio::piped());
            self.external_stdio_piped_fallback = true;
        } else if self.output_fd_redirects_to_stdout(target) {
            // rubash#4529: pipe when a capture is active so the parent routes
            // stdout by the target fd's stdout_alias_generation instead of
            // letting the child inherit process stdout.
            if self.stdout_capture.is_some()
                || crate::executor::shell_options::stdout_capture_active()
            {
                process.stdout(Stdio::piped());
                self.external_stdio_piped_fallback = true;
            }
        } else if let Some(opened) = self.open_alias_spelling_fresh_output_positional(
            cmd,
            self.output_entry_position(cmd, 1, target),
            target,
            false,
            clobber,
        ) {
            // rubash#2285: fd-alias PATH spelling resolving to a
            // regular file — fresh open (see the stdio plan's alias
            // arm); a read-bound source has no write endpoint, so
            // without this arm no branch fired and the child
            // inherited the real stdout.
            process.stdout(opened?.into_stdio());
        } else if self.apply_external_complementary_target(process, target, false)? {
            // rubash#2385: the spelling names a pipe read end — the
            // child writes the pipe's other end (see the helper).
        } else if self.has_output_fd_target(target) {
            process.stdout(self.open_output_fd_append(target)?.into_stdio());
        } else if let Some(source) = self.writeless_dup_source(target) {
            // rubash#3941: write-less dup source — fail the redirect
            // instead of leaving the child on the ambient stdout.
            return Err(Self::bad_fd_dup_error(source));
        } else if redirect_target_fd(target).is_none() {
            // rubash#3875: adopt the gate's one open for this entry
            // when the plan declined and the gate recorded one; the
            // by-path create stays for unrecorded entries.
            let position = self.output_entry_position(cmd, 1, target);
            let file = match self.take_preopened_stdio_file(&mut preopened, position) {
                Some(file) => file,
                None => self.create_redirect_output_for(redirect, target, clobber)?,
            };
            process.stdout(file.into_stdio());
        }
        Ok(())
    }

    fn apply_external_stderr_redirect(
        &mut self,
        cmd: &CommandNode,
        process: &mut Command,
        mut preopened: Option<
            &mut std::collections::HashMap<usize, std::rc::Rc<crate::executor::fd_table::FileFd>>,
        >,
    ) -> Result<(), ExecuteError> {
        let mut redirected = false;
        if let Some(ref redirect) = cmd.redirect_err {
            let target = self.expand_redirect_target(redirect);
            if let Some(fd) = redirect_target_fd(&target) {
                if self.apply_external_coproc_output(process, fd, false)? {
                    redirected = true;
                }
            }
            if redirected {
                return Ok(());
            }
            if is_closed_redirect_target(&target) {
                process.stderr(Stdio::null());
            } else if redirect_target_fd(&target) == Some(1)
                || self.output_fd_redirects_to_stdout(&target)
                || self.dup_source_bound_by_own_list(cmd, 2, &target)
            {
                process.stderr(Stdio::piped());
                self.external_stdio_piped_fallback = true;
            } else if self.output_fd_redirects_to_stderr(&target) {
            } else if let Some(opened) = self.open_alias_spelling_fresh_output_positional(
                cmd,
                self.output_entry_position(cmd, 2, &target),
                &target,
                false,
                redirect.clobber,
            ) {
                // rubash#2285: fd-2 form of the alias arm in
                // apply_external_stdout_target.
                process.stderr(opened?.into_stdio());
            } else if self.apply_external_complementary_target(process, &target, true)? {
                // rubash#2385: complementary-end target, fd-2 form.
            } else if self.has_output_fd_target(&target) {
                process.stderr(self.open_output_fd_append(&target)?.into_stdio());
            } else if let Some(source) = self.writeless_dup_source(&target) {
                // rubash#3941: fd-2 form of the write-less dup arm in
                // apply_external_stdout_target.
                return Err(Self::bad_fd_dup_error(source));
            } else if redirect_target_fd(&target).is_none() {
                // rubash#3875: adopt the gate's one open for this
                // entry when the plan declined and the gate recorded
                // one; the by-path create stays for unrecorded
                // entries.
                let position = self.output_entry_position(cmd, 2, &target);
                let file = match self.take_preopened_stdio_file(&mut preopened, position) {
                    Some(file) => file,
                    None => {
                        self.create_redirect_output_for(Some(redirect), &target, redirect.clobber)?
                    }
                };
                process.stderr(file.into_stdio());
            }
            redirected = true;
        }

        if let Some(ref redirect) = cmd.redirect_err_append {
            // Injected group redirect already bound on fd 2: fall through to
            // the fd-table dup below so the child inherits the group's shared
            // open file description.
            if !self.injected_redirect_fd_is_bound(redirect, 2) {
                let target = self.expand_redirect_target(redirect);
                if let Some(fd) = redirect_target_fd(&target) {
                    if self.apply_external_coproc_output(process, fd, false)? {
                        redirected = true;
                    }
                }
                if redirected {
                    return Ok(());
                }
                if is_closed_redirect_target(&target) {
                    process.stderr(Stdio::null());
                } else if redirect_target_fd(&target) == Some(1)
                    || self.output_fd_redirects_to_stdout(&target)
                    || self.dup_source_bound_by_own_list(cmd, 2, &target)
                {
                    process.stderr(Stdio::piped());
                    self.external_stdio_piped_fallback = true;
                } else if self.output_fd_redirects_to_stderr(&target) {
                } else if let Some(opened) = self.open_alias_spelling_fresh_output_positional(
                    cmd,
                    self.output_entry_position(cmd, 2, &target),
                    &target,
                    true,
                    true,
                ) {
                    // rubash#2285: append form of the fd-2 alias arm
                    // above.
                    process.stderr(opened?.into_stdio());
                } else if self.apply_external_complementary_target(process, &target, true)? {
                    // rubash#2385: complementary-end target, fd-2
                    // append form.
                } else if self.has_output_fd_target(&target) {
                    process.stderr(self.open_output_fd_append(&target)?.into_stdio());
                } else if let Some(source) = self.writeless_dup_source(&target) {
                    // rubash#3941: append form of the fd-2 write-less
                    // dup arm in apply_external_stdout_target.
                    return Err(Self::bad_fd_dup_error(source));
                } else if redirect_target_fd(&target).is_none() {
                    // rubash#3875: adopt the gate's one open for
                    // this entry when the plan declined and the gate
                    // recorded one; the classified append open
                    // (rubash#1964), the fd-2 twin of the stdout arm
                    // above, stays for unrecorded entries.
                    let position = self.output_entry_position(cmd, 2, &target);
                    let file = match self.take_preopened_stdio_file(&mut preopened, position) {
                        Some(file) => file,
                        None => self
                            .open_append_target_for(Some(redirect), &target)
                            .map_err(|e| crate::posix_errors::path_error(&target, e))?,
                    };
                    process.stderr(file.into_stdio());
                }
                redirected = true;
            }
        }

        if !redirected {
            if self.fd_table.has_entry(2) && !self.fd_table.is_open_for_write(2) {
                process.stderr(Stdio::null());
            } else if matches!(
                self.fd_table.write_endpoint(2),
                Some(FdWriteEndpoint::Stdout)
            ) {
                process.stderr(Stdio::piped());
                self.external_stdio_piped_fallback = true;
            } else if let Some(FdWriteEndpoint::File(file_fd)) = self.fd_table.write_endpoint(2) {
                let file = file_fd.duplicate_redirect_file()?;
                process.stderr(file.into_stdio());
            }
        }

        Ok(())
    }

    fn apply_external_coproc_output(
        &mut self,
        process: &mut Command,
        fd: u32,
        stdout: bool,
    ) -> Result<bool, ExecuteError> {
        let Some(FdWriteEndpoint::CoprocStdin { fd: pipe, .. }) = self.fd_table.write_endpoint(fd)
        else {
            return Ok(false);
        };
        let dup = crate::fd::duplicate_handle_inheritable(pipe.handle)
            .map_err(|_| io::Error::new(io::ErrorKind::BrokenPipe, "coprocess input is closed"))?;
        let writer = crate::fd::handle_to_redirect_file(dup);
        if stdout {
            process.stdout(writer.into_stdio());
        } else {
            process.stderr(writer.into_stdio());
        }
        Ok(true)
    }

    /// Does this external command's spawn need the parent to drain piped
    /// streams and route the bytes after exit? Only for shapes the stdio
    /// planner declined AND that carry an active capture (a child writing
    // the real stdout would leak past the capture, unixwin/niubash#93), a
    /// stream one of the per-fd fallback branches piped
    /// (external_stdio_piped_fallback), or a closed fd 1/2 whose write
    /// failure must be reported. A command the stdio plan owns never gets
    /// here (external_stdio_outcome is Some).
    pub(in crate::executor) fn external_needs_fd_copy_capture(&self, cmd: &CommandNode) -> bool {
        if self.external_stdio_outcome.is_some() {
            return false;
        }
        self.stdout_capture.is_some()
            || crate::executor::shell_options::stdout_capture_active()
            || self.external_stdio_piped_fallback
            || self.external_output_fds_closed(cmd)
    }

    /// Routes the drained stream pair of a piped-fallback external child.
    /// Every piped shape routes through the command's ordered redirect
    /// state (route_builtin_buffered_output / apply_ordered_output_
    /// redirects) so the bytes land where the command's `>&N` dups point —
    /// the fd table's live bindings — with the plain fd-1/fd-2 defaults
    /// only when the walk declines. The routing runs in foreign-drain
    /// mode: bytes bound for a closed target are discarded silently,
    /// because in GNU the child's write to that closed fd failed inside
    /// the child and the shell reports nothing (rubash#2378) — the
    /// sh_chkwrite `write error` verdict belongs to builtins, whose own
    /// buffered route keeps it.
    pub(in crate::executor) fn write_external_captured_streams(
        &mut self,
        cmd: &CommandNode,
        stdout: &[u8],
        stderr: &[u8],
    ) -> Result<(), ExecuteError> {
        if self.external_output_fds_closed(cmd) {
            let _ =
                self.route_builtin_buffered_output_resolve_only_numbered(cmd, stdout, stderr)?;
            return Ok(());
        }
        // rubash#370: the piped-fallback bytes belong wherever the command's
        // redirects point, NOT at fd 1/2's ambient aliases. GNU forks the
        // child with descriptors already dup2'd (redir.c:1170), so a
        // `cmd >&3` after `exec 3>&2` writes through fd 3's stderr object;
        // draining to write_default_stdout instead landed them on the real
        // stdout (the fd-1 alias). Route through the same ordered redirect
        // walk the builtin flush uses (apply_ordered_output_redirects
        // resolves `>&N` against the live fd table); when the walk declines
        // (no output redirects) the previous default routing stands. This
        // restores the drain contract ba69f0d9's deleted ordered-replay
        // family carried (its write_ordered_command_output call site).
        // The walk runs in resolve-only-numbered mode: the child held
        // real descriptors for its numbered bindings, so re-opening a
        // numbered target here would truncate what it wrote
        // (rubash#2368).
        if self.route_builtin_buffered_output_resolve_only_numbered(cmd, stdout, stderr)? {
            return Ok(());
        }
        if !stdout.is_empty() {
            self.write_default_stdout(stdout)?;
        }
        if !stderr.is_empty() {
            self.write_default_stderr(stderr)?;
        }
        Ok(())
    }
}

/// A DuplicateHandle of the shell's own stdio object for fd 1/2 — the
/// handle-level equivalent of GNU's inherited descriptor: same console
/// screen buffer / file object, shared file pointer, written live by the
/// child (redir.c:1169-1170 dup2 semantics). Falls back to the null device
/// when the process has no such handle (GUI-subsystem edge).
pub(in crate::executor) fn dup_process_handle(fd: u32) -> std::io::Result<crate::fd::RedirectFile> {
    let handle = crate::fd::process_std_handle(fd);
    if handle == 0 || handle == -1 {
        // Plain write open for the null device (see
        // open_external_combined_target: no create/truncate shape on a
        // device target, niubash#519).
        return if cfg!(windows) {
            OpenOptions::new().write(true).open("NUL")
        } else {
            File::create("/dev/null")
        }
        .map(crate::fd::RedirectFile::from);
    }
    let dup = crate::fd::duplicate_handle(handle)?;
    Ok(crate::fd::handle_to_redirect_file(dup))
}

impl Executor {}
