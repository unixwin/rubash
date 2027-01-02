mod plan;
mod stdio_state;
mod targets;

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
pub(super) struct ExternalStdioPlan {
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
