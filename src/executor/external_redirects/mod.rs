mod plan;
mod targets;

use super::*;

/// One child-facing pipe per output substitution, shared by stdio
/// and inherited numbered aliases of the same open description.
#[derive(Debug, Default)]
pub(super) struct ProcsubCaptures {
    writers: HashMap<PathBuf, os_pipe::PipeWriter>,
    pub(super) drains: Vec<(os_pipe::PipeReader, File)>,
}

impl ProcsubCaptures {
    pub(super) fn writer(
        &mut self,
        path: &std::path::Path,
        carrier: impl FnOnce() -> std::io::Result<File>,
    ) -> std::io::Result<&os_pipe::PipeWriter> {
        use std::collections::hash_map::Entry;
        Ok(match self.writers.entry(path.to_owned()) {
            Entry::Occupied(entry) => entry.into_mut(),
            Entry::Vacant(entry) => {
                let (reader, writer) = os_pipe::pipe()?;
                self.drains.push((reader, carrier()?));
                entry.insert(writer)
            }
        })
    }
}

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
    /// A materialized >(...) binding. Keep the open description for
    /// delivery and its path for sharing a pipe across duplicate slots.
    Procsub(PathBuf, crate::fd::RedirectFile),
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
            Self::Procsub(path, file) => Some(Self::Procsub(path.clone(), file.try_clone().ok()?)),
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
pub(super) struct ExternalStdioPlan {
    stdout: Option<Stdio>,
    stderr: Option<Stdio>,
    capture_reader: Option<os_pipe::PipeReader>,
    /// Capture generation `capture_reader`'s pipe was materialized for
    /// (meaningful only when `capture_reader` is Some).
    capture_generation: usize,
    procsub_captures: ProcsubCaptures,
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
            OpenOptions::new().append(true).open(target)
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

pub(super) fn full_device_stdio_slot() -> Option<ExternalStdioSlot> {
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
            None => self.plan_external_stdio(cmd, preopened.as_deref_mut())?,
        };
        match plan_result {
            Some(plan) => {
                // rubash#4719: keep stdio-slot entries in `preopened` rather
                // than stripping them on planner acceptance so `deliver_numbered_dup`
                // (`>out.txt 3>&1` on Windows) can duplicate the SAME opened
                // FileFd description and share its kernel file offset with fd 1/2.
                let ExternalStdioPlan {
                    stdout,
                    stderr,
                    capture_reader,
                    capture_generation,
                    procsub_captures,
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
                self.procsub_captures = procsub_captures;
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
        if self.apply_external_combined_output_redirect(cmd, process, preopened.as_deref_mut())? {
            return Ok(());
        }
        self.apply_external_stdout_redirect(cmd, process, preopened.as_deref_mut())?;
        self.apply_external_stderr_redirect(cmd, process, preopened)?;
        self.apply_external_readwrite_output(cmd, process)
    }

    /// The legacy branches read the stdio mirrors, which carry no `1<>f` /
    /// `2<>f`. Follow the list in order (redir.c:237 do_redirections) and
    /// bind fd 1/2 where its final binding is a `<>` open, or a dup of one.
    fn apply_external_readwrite_output(
        &mut self,
        cmd: &CommandNode,
        process: &mut Command,
    ) -> Result<(), ExecuteError> {
        use crate::parser::RedirectKind;
        let binds_output = |redirect: &crate::parser::Redirect| {
            redirect.kind == RedirectKind::ReadWrite && matches!(redirect.fd, Some(1 | 2))
        };
        if !cmd.redirects.iter().any(binds_output) {
            return Ok(());
        }
        // Per fd 1/2, the index of the `<>` entry it ends on.
        let mut bound: [Option<usize>; 2] = [None, None];
        for (index, redirect) in cmd.redirects.iter().enumerate() {
            let default_fd = u32::from(!redirect.is_input_side());
            let fd = redirect.fd.unwrap_or(default_fd);
            if redirect.fd_var.is_some() || !matches!(fd, 1 | 2) {
                continue;
            }
            bound[fd as usize - 1] = match redirect.kind {
                RedirectKind::ReadWrite => Some(index),
                RedirectKind::DuplicateOutput => {
                    match redirect_target_fd(&self.expand_redirect_target(redirect)) {
                        Some(source @ (1 | 2)) => bound[source as usize - 1],
                        _ => None,
                    }
                }
                _ => None,
            };
        }
        let mut opened: Option<(usize, crate::fd::RedirectFile)> = None;
        for (slot, index) in bound.into_iter().enumerate() {
            let Some(index) = index else {
                continue;
            };
            let file = match &opened {
                Some((shared, file)) if *shared == index => Some(file.try_clone()?),
                _ => self.readwrite_output_file(&cmd.redirects[index])?,
            };
            let Some(file) = file else {
                continue;
            };
            if opened.is_none() {
                opened = Some((index, file.try_clone()?));
            }
            if slot == 0 {
                process.stdout(file.into_stdio());
            } else {
                process.stderr(file.into_stdio());
            }
        }
        Ok(())
    }

    /// rubash#3875: duplicate-handle clone of a preopened map (see
    /// the planner handoff in apply_external_redirects) — None when
    /// any handle cannot be duplicated, so the caller falls back
    /// to lending the planner the original map.
    pub(super) fn clone_preopened_map(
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
    pub(super) fn take_preopened_stdio_file(
        &self,
        preopened: &mut Option<
            &mut std::collections::HashMap<usize, std::rc::Rc<crate::executor::fd_table::FileFd>>,
        >,
        position: usize,
    ) -> Option<crate::fd::RedirectFile> {
        // rubash#4719: borrow rather than remove so a later in-list numbered
        // dup (`>out.txt 3>&1`) can share this exact opened description.
        let file_fd = preopened.as_deref()?.get(&position)?;
        file_fd.duplicate_redirect_file().ok()
    }

    /// GNU redir.c r_close_this: `>&-` / `2>&-` (RedirectKind::CloseOutput,
    /// which also covers `>&N-`-with-N-closed via the parser's kind
    /// classification) leaves fd 1/2 CLOSED in the child, and an ambient
    /// fd-table close (`exec >&-`) has the same effect. True when either
    /// std fd of this command resolves closed.
    pub(super) fn external_output_fds_closed(&self, cmd: &CommandNode) -> bool {
        (1..=2).any(|fd| self.fd_table.has_entry(fd) && !self.fd_table.is_open_for_write(fd))
            || cmd.redirects.iter().any(|redirect| {
                // rubash#2522: a `{var}` entry has no static redirector
                // (`fd` is None; the name lives in `fd_var`), so it must
                // never fall into the defaulted-fd arm below, which
                // reads None as fd 1. varfd_close_hits_stdio judges
                // those entries by the descriptor the variable names.
                redirect.fd_var.is_none()
                    && redirect.fd.is_none_or(|fd| fd <= 2)
                    && matches!(redirect.kind, crate::parser::RedirectKind::CloseOutput)
            })
            || self.varfd_close_hits_stdio(cmd)
    }

    /// rubash#2522: whether the recorded `{var}` close at `position`
    /// in `cmd`'s list is an output-side close — its owning entry is
    /// a `{var}>&-` close or the move source of a `{var}>&N-` dup.
    pub(super) fn varfd_close_record_is_output_close(
        &self,
        cmd: &CommandNode,
        position: usize,
    ) -> bool {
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
    pub(super) fn varfd_close_hits_stdio(&self, cmd: &CommandNode) -> bool {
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
    pub(super) fn dup_source_bound_by_own_list(
        &self,
        cmd: &CommandNode,
        fd: u32,
        target: &str,
    ) -> bool {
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
    pub(super) fn fold_varfd_output_closes(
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
    pub(super) fn external_final_closed_stdio(&self, cmd: &CommandNode) -> (bool, bool) {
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

    /// Does this external command's spawn need the parent to drain piped
    /// streams and route the bytes after exit? Planned process substitutions
    /// require the parent to drain to the carrier. For declined plans,
    /// check for an active capture (a child writing
    /// the real stdout would leak past the capture, unixwin/niubash#93), a
    /// stream one of the per-fd fallback branches piped
    /// (external_stdio_piped_fallback), or a closed fd 1/2 whose write
    /// failure must be reported.
    pub(in crate::executor) fn external_needs_fd_copy_capture(&self, cmd: &CommandNode) -> bool {
        if !self.procsub_captures.drains.is_empty() {
            return true;
        }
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
