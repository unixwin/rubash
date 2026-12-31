use super::super::*;

use super::super::command_registry::timed_followup_claims;

pub(super) fn timed_read_value(
    input: &TimedPipelineInput,
    start: f64,
    timeout: f64,
    char_limit: Option<(usize, bool)>,
) -> (String, i32) {
    if timeout == 0.0 {
        let ready = input.chunks.iter().any(|(at, _)| *at <= start) || input.eof_at <= start;
        return (String::new(), if ready { 0 } else { 1 });
    }
    // read.def: a -n/-N quota of 0 is satisfied before any byte arrives.
    if char_limit.is_some_and(|(limit, _)| limit == 0) {
        return (String::new(), 0);
    }

    let deadline = start + timeout;
    let mut value = String::new();
    for (at, chunk) in &input.chunks {
        if *at > deadline {
            break;
        }
        value.push_str(chunk);
        // GNU read.def:884-886: -n stops at the limit OR the delimiter,
        // -N ignores the delimiter and reads the quota exactly.
        if let Some(&(limit, _)) = char_limit.as_ref() {
            if value.chars().count() >= limit {
                return (value.chars().take(limit).collect(), 0);
            }
        }
        if char_limit.map(|(_, exact)| !exact).unwrap_or(true) {
            if let Some(newline) = value.find('\n') {
                value.truncate(newline);
                // CRLF input (`read -t`): the '\r' that precedes the newline is
                // part of the terminator on Windows, matching `read`'s non-timed
                // path. Unix keeps the '\r' — GNU read removes only the '\n'
                // delimiter (WSL baseline: `printf 'a\r\n' | read x` -> "a\r").
                if cfg!(windows) && value.ends_with('\r') {
                    value.pop();
                }
                return (value, 0);
            }
        }
    }

    if input.eof_at <= deadline {
        return match char_limit {
            // GNU read.def:949: EOF before -n/-N's quota is an unterminated
            // record — the partial value is still assigned but the builtin
            // fails. -N keeps the record raw (no delimiter processing);
            // -n trims the capture terminator.
            Some((_, true)) => (value, 1),
            Some((_, false)) => (value.trim_capture_terminator().to_string(), 1),
            None => (
                value.trim_capture_terminator().to_string(),
                if value.is_empty() { 1 } else { 0 },
            ),
        };
    }

    (value, 142)
}

/// rubash#1581: may the timed consumer model execute this followup
/// command itself? Followups run with an empty stdin, so only commands
/// that provably never read the pipeline stream qualify: the stream is
/// untouched by `echo`/`printf` (they only write), by the no-op
/// builtins, and by `sleep`; an assignment-only command runs no
/// program at all; and a followup that rebinds its own fd 0 (input
/// redirect, heredoc, here-string) reads that binding, not the stream.
/// Everything else — a second `read`, `mapfile`, an external command,
/// a name reached through expansion to one of those — declines.
pub(super) fn timed_followup_keeps_stream(command: &CommandNode, name: &str) -> bool {
    // rubash#4893: `timed_read_followup_output` runs `execute_pipeline_stage`
    // without applying command-level output/stderr/fd redirections, so any
    // non-stdin redirect on a followup command must decline the synthetic
    // timed-pipeline fast path and fall through to the sequential stage path.
    if command.redirect_out.is_some()
        || command.append.is_some()
        || command.redirect_err.is_some()
        || command.redirect_err_append.is_some()
        || command.redirects.iter().any(|redirect| {
            redirect.fd_var.is_some()
                || !(redirect.fd.is_none() || redirect.fd == Some(0))
                || !matches!(
                    redirect.kind,
                    crate::parser::RedirectKind::Input
                        | crate::parser::RedirectKind::DuplicateInput
                        | crate::parser::RedirectKind::CloseInput
                        | crate::parser::RedirectKind::ReadWrite
                        | crate::parser::RedirectKind::HereString
                )
        })
    {
        return false;
    }
    if command.redirect_in.is_some()
        || command.heredoc.is_some()
        || command.here_string.is_some()
        || command.redirects.iter().any(|redirect| {
            // rubash#3894: a `{var}` entry binds an allocated fd,
            // never fd 0 — it does not rebind the command's stdin.
            redirect.fd_var.is_none()
                && (redirect.fd.is_none() || redirect.fd == Some(0))
                && matches!(
                    redirect.kind,
                    crate::parser::RedirectKind::Input
                        | crate::parser::RedirectKind::DuplicateInput
                        | crate::parser::RedirectKind::CloseInput
                        | crate::parser::RedirectKind::ReadWrite
                        | crate::parser::RedirectKind::HereString
                )
        })
    {
        return true;
    }
    if command.words.is_empty() {
        return true;
    }
    // The claim set is the registry's TimedFollowup projection
    // (rubash#2036 S4).
    timed_followup_claims(name)
}

#[cfg(windows)]
pub(super) fn stdio_from_transferred_handle<T>(handle: T) -> Stdio
where
    T: std::os::windows::io::IntoRawHandle,
{
    use std::os::windows::io::FromRawHandle;
    unsafe { Stdio::from_raw_handle(handle.into_raw_handle()) }
}

#[cfg(unix)]
pub(super) fn stdio_from_transferred_handle<T>(handle: T) -> Stdio
where
    T: std::os::unix::io::IntoRawFd,
{
    use std::os::unix::io::FromRawFd;
    unsafe { Stdio::from_raw_fd(handle.into_raw_fd()) }
}

#[cfg(any(windows, unix))]
pub(super) fn internal_pipeline_program(name: &str) -> std::path::PathBuf {
    std::path::PathBuf::from(format!("<rubash-internal-{name}>"))
}

/// Where a drain thread sends the last member's stdout bytes.
#[derive(Clone, Copy)]
#[cfg(any(windows, unix))]
pub(super) enum PipelineDrainTarget {
    /// Collect the bytes and hand them back to the caller — command
    /// substitution, a stage-redirect walk, or a prefix that feeds a
    /// sequential tail all need the whole payload up front.
    Collect,
    /// Forward each chunk to the host process stdout as it arrives and
    /// return an empty buffer: the GNU shape where execute_cmd.c:2620
    /// leaves the rightmost element's fd 1 on the shell's own stdout, so
    /// `A | B` never withholds its payload until every member exits
    /// (niubash D4). The caller's deferred write then sees no bytes.
    StreamHostStdout,
}

/// rubash#3308: how one stage of a concurrent external pipeline wires
/// its fd 2. GNU `execute_cmd.c:2620 execute_pipeline` forks each
/// element with the shell's fd 2 exactly as `redir.c:237
/// do_redirections` bound it — an enclosing `2>file`, `2>/dev/null`,
/// `exec 2>...` or `2>&1` binding IS the child's fd 2, never the raw
/// process stderr. The spawn loops used to leave every non-last
/// stage's stderr unset (process inherit) unless fd 2 was merged
/// onto fd 1, and the last stage's collected stderr was written back
/// through the raw process stderr, so both bypassed the fd-table
/// binding. rubash#3402: the Windows spawn loops resolve the same
/// plan (the enum and its resolver are platform-neutral — the fd
/// table and the inheritable-dup primitive exist on both).
pub(super) enum ConcurrentPipelineStderr {
    /// fd 2 is the shell's own stderr (or unbound): inherit the
    /// process descriptor.
    Inherit,
    /// fd 2 is closed (`2>&-`): the child gets /dev/null — GNU's
    /// write to a closed fd 2 fails EBADF and shows nothing.
    Null,
    /// fd 2 names a real file object (plain `2>file`, a coproc's
    /// input): the fd-table handle, dup'd per stage at spawn time —
    /// GNU's dup2 snapshot, shared offset and all.
    Direct(crate::fd::HANDLE),
    /// fd 2 has no direct handle (`2>&1`, /dev/full, `>(...)`, an
    /// in-memory channel, a synthetic /proc entry): pipe it; the
    /// parent collects the bytes and re-emits them through the
    /// fd-table face.
    Piped,
}

impl ConcurrentPipelineStderr {
    /// Wire one stage's fd 2 per the plan. `Direct` hands the child a
    /// fresh inheritable dup of the fd-table handle (the shared slot's
    /// inherit flag is never mutated); `Piped` leaves the caller to
    /// drain `child.stderr` and relay it through the fd-table face.
    pub(super) fn wire(&self, process: &mut std::process::Command) -> Result<(), ExecuteError> {
        match self {
            ConcurrentPipelineStderr::Inherit => {
                process.stderr(Stdio::inherit());
            }
            ConcurrentPipelineStderr::Null => {
                process.stderr(Stdio::null());
            }
            ConcurrentPipelineStderr::Direct(handle) => {
                let dup = crate::fd::duplicate_handle_inheritable(*handle)
                    .map_err(ExecuteError::IoError)?;
                process.stderr(Stdio::from(crate::fd::handle_to_file(dup)));
            }
            ConcurrentPipelineStderr::Piped => {
                process.stderr(Stdio::piped());
            }
        }
        Ok(())
    }
}

/// Drain one end of a child's pipe on a reader thread so the child can keep
/// writing while the parent waits on other pipeline members (niubash#158).
#[cfg(any(windows, unix))]
pub(super) fn spawn_pipe_drain<R>(
    mut reader: R,
    target: PipelineDrainTarget,
) -> std::thread::JoinHandle<std::io::Result<Vec<u8>>>
where
    R: std::io::Read + Send + 'static,
{
    std::thread::spawn(move || match target {
        PipelineDrainTarget::Collect => {
            let mut output = Vec::new();
            reader.read_to_end(&mut output)?;
            Ok(output)
        }
        PipelineDrainTarget::StreamHostStdout => {
            // Forward live (niubash D4). After the first host-write failure
            // keep reading and drop the bytes: abandoning the reader would
            // back up the pipe and re-create the niubash#158 deadlock this
            // drain exists to prevent. The first error is reported at join,
            // where the collecting path would have surfaced it from the
            // deferred write anyway.
            let mut buffer = [0u8; 16 * 1024];
            let mut first_error = None;
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) => break,
                    Ok(read) => {
                        if first_error.is_none() {
                            if let Err(error) =
                                crate::executor::shell_options::write_real_stdout_uncaptured(
                                    &buffer[..read],
                                )
                            {
                                first_error = Some(error);
                            }
                        }
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(error) => return Err(error),
                }
            }
            match first_error {
                Some(error) => Err(error),
                None => Ok(Vec::new()),
            }
        }
    })
}

#[cfg(any(windows, unix))]
pub(super) fn join_pipe_drain(
    drain: Option<std::thread::JoinHandle<std::io::Result<Vec<u8>>>>,
) -> Result<Vec<u8>, ExecuteError> {
    match drain {
        Some(handle) => handle
            .join()
            .map_err(|_| ExecuteError::IoError(std::io::Error::other("pipeline reader panicked")))?
            .map_err(ExecuteError::IoError),
        None => Ok(Vec::new()),
    }
}

#[cfg(any(windows, unix))]
pub(super) fn pipe_writer_handle(writer: &os_pipe::PipeWriter) -> crate::fd::HANDLE {
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        writer.as_raw_handle() as crate::fd::HANDLE
    }
    #[cfg(unix)]
    {
        use std::os::unix::io::AsRawFd;
        writer.as_raw_fd() as crate::fd::HANDLE
    }
}

#[cfg(any(windows, unix))]
pub(super) fn internal_pipeline_program_name(program: &std::path::Path) -> Option<&str> {
    let name = program.to_str()?.strip_prefix("<rubash-internal-")?;
    name.strip_suffix('>')
}

/// The exit status a hard-killed pipeline lingerer must report.
///
/// GNU ground truth (rubash#382): a producer that outlives its consumer
/// dies of SIGPIPE — `wait_for` (jobs.c:3064) reaps WIFSIGNALED /
/// WTERMSIG==SIGPIPE and jobs.c:2958 process_exit_status surfaces
/// 128 + 13 = 141. The shell never rewrites the status; PIPESTATUS[0] of
/// `yes | head -3` is 141 and `set -o pipefail` propagates it. Windows
/// has no SIGPIPE and `Child::kill` is TerminateProcess(1), so the killed
/// lingerer would report 1; this synthesizes the SIGPIPE-shaped exit code
/// as the observable contract (same convention as builtins/kill.rs
/// signal_process's TerminateProcess(128+signal)). Death notices are not
/// affected: exit_status_signal stays None on Windows, matching GNU's
/// silence for SIGPIPE deaths of foreground members in scripts. Since
/// rubash#2250 the hard-kill feeding this synthesis is armed only by
/// non-Unix waits; on Unix a member's reaped status is reported verbatim
/// and a reported 141 is always a genuine kernel SIGPIPE death.
pub(super) fn lingerer_sigpipe_status() -> std::process::ExitStatus {
    // SIGPIPE is 13 on every platform bash models (builtins/kill.rs signal
    // table). Windows: the raw value IS the exit code (GetExitCodeProcess)
    // -> exit code 141. Unix: the wait-status layout is code<<8, and a real
    // SIGPIPE death never reaches this arm (the child dies of the signal
    // before try_wait returns None), so the synthesized value only covers
    // our own kill() of a stuck lingerer -> exit code 141 either way.
    #[cfg(windows)]
    {
        use std::os::windows::process::ExitStatusExt;
        std::process::ExitStatus::from_raw(128 + 13)
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        std::process::ExitStatus::from_raw(141 << 8)
    }
}

/// Terminate a hard-killed lingerer AND every descendant it left behind.
///
/// D10 (niubash defects 2026-10-23): winuxcmd's `powershell` is a 63 KB
/// dispatcher that `CreateProcess`es the real `pwsh.exe`. `Child::kill`
/// only terminates the dispatcher; the grandchild keeps the inheritable
/// niu stdout-pump write end open, so `piped_stdout::finish` never sees
/// EOF and `niu -c 'powershell … | head -3'` hangs after every child the
/// parent knows about is gone. A tree walk matches the semantic that
/// killing a pipeline member ends its whole job tree.
#[cfg(windows)]
pub(super) fn terminate_lingerer_process_tree(pid: u32) {
    use std::collections::HashMap;
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};

    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if snapshot == INVALID_HANDLE_VALUE {
        return;
    }

    let mut children_of: HashMap<u32, Vec<u32>> = HashMap::new();
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..unsafe { std::mem::zeroed() }
    };
    unsafe {
        if Process32FirstW(snapshot, &mut entry) != 0 {
            loop {
                children_of
                    .entry(entry.th32ParentProcessID)
                    .or_default()
                    .push(entry.th32ProcessID);
                if Process32NextW(snapshot, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snapshot);
    }

    // Deepest-first so a dispatcher cannot respawn mid-walk.
    let mut stack = vec![pid];
    let mut ordered = Vec::new();
    while let Some(current) = stack.pop() {
        ordered.push(current);
        if let Some(kids) = children_of.get(&current) {
            stack.extend(kids.iter().copied());
        }
    }

    for victim in ordered.into_iter().rev() {
        let handle = unsafe { OpenProcess(PROCESS_TERMINATE, 0, victim) };
        if handle.is_null() {
            continue;
        }
        let _ = unsafe { TerminateProcess(handle, 128 + 13) };
        unsafe { CloseHandle(handle) };
    }
}

/// Kill a lingerer: whole process tree first, then the `Child` itself so
/// the reaper path still observes a terminated status.
pub(super) fn kill_lingerer(process: &mut std::process::Child) {
    #[cfg(windows)]
    {
        terminate_lingerer_process_tree(process.id());
    }
    let _ = process.kill();
}

/// Keeps the pipe of a respawned shell writer open for a moment after its
/// reader ended. GNU's writer is a fork that writes at once, so its short
/// output is in the pipe before the reader is gone and it exits 0. Ours has
/// to start first, and would nearly always die of SIGPIPE instead. Hold the
/// pipe until the writer has exited, has paused after its first output, or
/// has used up the time a start may take. The shell waits for the writer
/// after this in any case, and an endless one is held for 50 ms at most once
/// it writes.
#[cfg(any(windows, unix))]
pub(super) fn hold_pipe_for_shell_writer(
    reader: &FileFd,
    writer: &mut std::process::Child,
    started: std::time::Instant,
) {
    use std::time::{Duration, Instant};
    const START: Duration = Duration::from_millis(500);
    const OUTPUT: Duration = Duration::from_millis(50);
    const PAUSE: Duration = Duration::from_millis(10);
    let mut waiting = 0;
    let mut last_growth = None;
    let mut limit = started + START;
    while !reader.closed.get() && matches!(writer.try_wait(), Ok(None)) {
        let Some(now_waiting) = crate::fd::pipe_bytes_waiting(reader.handle) else {
            return;
        };
        let now = Instant::now();
        if now_waiting != waiting {
            waiting = now_waiting;
            if last_growth.replace(now).is_none() {
                limit = now + OUTPUT;
            }
        }
        if now >= limit || last_growth.is_some_and(|last| now >= last + PAUSE) {
            return;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[cfg(any(windows, unix))]
pub(super) fn wait_for_windows_pipeline_member(
    executor: &mut Executor,
    process: &mut std::process::Child,
    downstream: Option<&mut std::process::Child>,
) -> Result<std::process::ExitStatus, ExecuteError> {
    // Bash waits for the pipeline job to publish each member's status
    // (execute_cmd.c:2620 execute_pipeline forks every left element on
    // pipe(2); jobs.c:3064 wait_for blocks with no wall-clock cap) and never
    // terminates a member on a timer: a producer whose consumer is still
    // reading is doing legitimate work, and SIGPIPE — not the shell — ends a
    // producer that outlives its consumer. Windows has no SIGPIPE, so the
    // bounded hard-kill remains necessary for a producer lingering after its
    // downstream closed the pipe; it may apply ONLY then. The window starts
    // when the downstream exit is first observed, not at call time — the old
    // unconditional deadline killed healthy producers mid-stream and
    // truncated `seq 5000000 | wc -l`-shaped pipelines at whatever had flowed
    // by the cap (silent data loss, rc=0, per-run drift).
    //
    // rubash#2250: the deadline is a Windows-only emulation and must never
    // arm on Unix. A downstream exit proves only that this member's write
    // end reached EOF — not that the member died. A member in exit transit
    // (an interpreter child's teardown after its last write, EXIT-trap
    // work, plain scheduling latency on a loaded host) is still a live
    // process, and GNU's wait_for reports the status it eventually exits
    // with, verbatim (jobs.c process_exit_status). Arming the deadline on
    // Unix converted that transit into a fabricated SIGPIPE death: the
    // member was SIGKILLed and PIPESTATUS recorded 141 instead of its real
    // status (~50% for shell-process producers in the #2236 battery). On
    // Unix the emulation is also unnecessary: SIGPIPE is SIG_DFL
    // process-wide since rubash#1333, so a member that keeps writing into
    // the dead pipe dies of the kernel's SIGPIPE on its own and this wait
    // reaps that genuine 141. The arming and kill below are therefore
    // runtime-gated with cfg!(not(unix)) — compiled everywhere (the
    // Windows path stays byte-identical), never armed on Unix.
    // rubash#4332: on unix the member wait blocks in waitpid; the
    // interval now serves only the non-unix poll.
    #[cfg_attr(unix, allow(dead_code))]
    const POLL_INTERVAL: std::time::Duration = std::time::Duration::from_millis(5);
    const NATURAL_EXIT_WINDOW: std::time::Duration = std::time::Duration::from_millis(100);
    let mut downstream = downstream;
    let mut kill_deadline: Option<std::time::Instant> = None;
    loop {
        if let Some(status) = process.try_wait().map_err(ExecuteError::IoError)? {
            // rubash#1776: sample the reaped member's CPU for the
            // Windows CHILDREN half while its handle is live.
            super::read_helpers::note_reaped_child_cpu(process);
            return Ok(status);
        }
        let downstream_gone = match downstream.as_deref_mut() {
            // try_wait is non-destructive: the later formal wait/with_output
            // of that child still reaps it.
            Some(next) => next.try_wait().map_err(ExecuteError::IoError)?.is_some(),
            None => true,
        };
        if cfg!(not(unix)) && downstream_gone && kill_deadline.is_none() {
            kill_deadline = Some(std::time::Instant::now() + NATURAL_EXIT_WINDOW);
        }
        if cfg!(not(unix))
            && kill_deadline.is_some_and(|deadline| std::time::Instant::now() >= deadline)
        {
            // D10: hard-kill the whole tree — winuxcmd `powershell` is a
            // dispatcher whose `pwsh` grandchild would otherwise outlive
            // this Child and hold the niu stdout-pump write end open.
            kill_lingerer(process);
            // Reap the terminated child, then report the SIGPIPE shape GNU
            // observes for a producer whose consumer closed the pipe
            // (rubash#382; see lingerer_sigpipe_status).
            let _ = process.wait().map_err(ExecuteError::IoError)?;
            super::read_helpers::note_reaped_child_cpu(process);
            return Ok(lingerer_sigpipe_status());
        }
        // rubash#2020: poll the engine signal mailbox while blocked — the
        // Windows port of GNU's handler-installed foreground wait. jobs.c:3064
        // wait_for installs wait_sigint_handler (jobs.c:3090-3101, handler at
        // jobs.c:2908) for the wait so a ^C recorded by trap.c:545
        // trap_handler is OBSERVED while the shell is blocked instead of
        // sleeping through it, and the job settles 128+SIGINT. rubash#3284:
        // the poll is unix too now — the unix kernel does deliver group
        // signals to the members, but a delivery the shell CATCHES (an
        // EXIT trap is armed, or the host mailbox) is only recorded, and
        // the plain poll loop never observes the record until the member
        // ends (the 5s-vs-0.05s gap in the issue). Trapped deliveries are
        // re-queued by observe and deferred to the command boundary
        // (execute_cmd.c:643 run_pending_traps), exactly GNU's
        // trap-completes-first rule. The try_wait above runs first in
        // every iteration, so a member the group delivery already
        // killed still reports its own signal death before the drain
        // can adjudicate the shell's copy.
        if let Err(error) = executor.observe_signals_while_blocked() {
            // Untrapped terminating delivery: GNU's ^C is a process-group
            // signal — every pipeline member dies of it and wait_for
            // settles the job at once. The mailbox event killed nothing,
            // so end what this wait can reach the way the group signal
            // would have: tree-kill the member and its downstream, reap
            // both (observe already recorded 128+sig in exit_code), and
            // unwind. Members further right collapse on the broken pipe,
            // like the lingerer path above.
            kill_lingerer(process);
            let _ = process.wait();
            super::read_helpers::note_reaped_child_cpu(process);
            if let Some(downstream) = downstream.as_deref_mut() {
                kill_lingerer(downstream);
                let _ = downstream.wait();
                super::read_helpers::note_reaped_child_cpu(downstream);
            }
            return Err(error);
        }
        // rubash#4332: on unix, block in a raw waitpid for this
        // member instead of sleeping out the poll interval (the
        // hard-kill deadline above never arms on unix,
        // rubash#2250, and the downstream handle's formal wait
        // happens elsewhere); a handled delivery interrupts the
        // block and the loop's observe drain runs on the next
        // iteration.
        #[cfg(unix)]
        match crate::fd::waitpid_blocking(process.id()) {
            Ok(status) => {
                super::read_helpers::note_reaped_child_cpu(process);
                return Ok(status);
            }
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(ExecuteError::IoError(error)),
        }
        #[cfg(not(unix))]
        crate::fd::sleep_wait_slice(POLL_INTERVAL);
    }
}

/// Wait for a pipeline member whose output nobody else waits on — a
/// pipeline's LAST member (its stdout is the shell's or the capture
/// drain's, so no downstream can ever make it a broken-pipe lingerer and
/// the hard-kill window of `wait_for_windows_pipeline_member` must not
/// apply), or a sequential stage's external child while its output drains
/// on a reader thread (`wait_pipeline_stage_output`).
///
/// rubash#2020: the wait polls the engine signal mailbox between slices
/// on Windows — the same leg `wait_external_child` already serves for a
/// single foreground external (#1996's face): jobs.c:3064 wait_for stays
/// interruptible for a recorded ^C, and the job settles 128+SIGINT
/// instead of running to the member's natural end. rubash#3284: the
/// unix face gets the same drain — the kernel delivers group signals
/// to the members themselves, but a delivery the shell CATCHES (an
/// EXIT trap is armed, or the host mailbox) is only recorded, and a
/// plain blocking wait never observes the record until the member
/// ends. The unix branch therefore runs the shared draining wait
/// (wait_fg_child_draining): try_wait slices, mailbox drain between
/// them, termsig-death abort with the member killed and reaped first.
#[cfg(any(windows, unix))]
pub(in crate::executor) fn wait_pipeline_member_interruptibly(
    executor: &mut Executor,
    process: &mut std::process::Child,
) -> Result<std::process::ExitStatus, ExecuteError> {
    #[cfg(not(unix))]
    {
        const SLICE: std::time::Duration = std::time::Duration::from_millis(50);
        loop {
            if let Some(status) =
                crate::fd::wait_child_slice(process, SLICE).map_err(ExecuteError::IoError)?
            {
                super::read_helpers::note_reaped_child_cpu(process);
                return Ok(status);
            }
            if let Err(error) = executor.observe_signals_while_blocked() {
                // The mailbox ^C killed no Windows member (the console
                // event was recorded, not delivered as a group signal):
                // end the job tree the way GNU's group ^C would have, so
                // the wait settles 128+sig immediately instead of after
                // the member's natural end.
                kill_lingerer(process);
                let _ = process.wait();
                super::read_helpers::note_reaped_child_cpu(process);
                return Err(error);
            }
        }
    }
    #[cfg(unix)]
    {
        // rubash#3284: the same draining wait as the single
        // foreground external (wait_external_child): a plain blocking
        // wait never observes a mailbox-recorded terminating delivery
        // (EXIT trap armed, or the host mailbox), so the job settles
        // only at the member's natural end. The draining wait slices
        // with try_wait and aborts on the termsig-death unwind,
        // killing and reaping the member first — the non-unix branch's
        // abort model, with the unix slice primitive.
        super::external_inner::wait_fg_child_draining(executor, process)
    }
}

/// Wait a sequential pipeline stage's external child while its captured
/// stdout/stderr drain on reader threads, and hand back the usual
/// `wait_with_output` shape. The Windows face replaces the inline blocking
/// drain (the parent used to sit in `read_to_end` for the member's whole
/// lifetime, where a recorded ^C was never observed — rubash#2020) with a
/// `spawn_pipe_drain` pair plus `wait_pipeline_member_interruptibly`;
/// rubash#3284 gives the unix face the same interruptible wait — the
/// drains already run on threads, so the sliced mailbox drain fits
/// without changing the collected bytes.
#[cfg(any(windows, unix))]
pub(in crate::executor) fn wait_pipeline_stage_output(
    executor: &mut Executor,
    child: &mut std::process::Child,
) -> Result<std::process::Output, ExecuteError> {
    #[cfg(not(unix))]
    {
        let stdout_drain = child
            .stdout
            .take()
            .map(|reader| spawn_pipe_drain(reader, PipelineDrainTarget::Collect));
        let stderr_drain = child
            .stderr
            .take()
            .map(|reader| spawn_pipe_drain(reader, PipelineDrainTarget::Collect));
        let status = match wait_pipeline_member_interruptibly(executor, child) {
            Ok(status) => status,
            Err(error) => {
                // The tree-kill above closed the pipes, so both drains are
                // already at EOF; fold them away before unwinding.
                let _ = join_pipe_drain(stdout_drain);
                let _ = join_pipe_drain(stderr_drain);
                return Err(error);
            }
        };
        Ok(std::process::Output {
            status,
            stdout: join_pipe_drain(stdout_drain)?,
            stderr: join_pipe_drain(stderr_drain)?,
        })
    }
    #[cfg(unix)]
    {
        // `wait_with_output` consumes the child, but this signature only
        // borrows it, so spell out that call's own recipe instead: take
        // both pipes, drain them on reader threads, wait, then join.
        // rubash#3284: the wait is the interruptible one, not a plain
        // blocking wait — the drains run on threads, so the sliced
        // mailbox drain fits exactly as on the non-unix face.
        let stdout_drain = child
            .stdout
            .take()
            .map(|reader| spawn_pipe_drain(reader, PipelineDrainTarget::Collect));
        let stderr_drain = child
            .stderr
            .take()
            .map(|reader| spawn_pipe_drain(reader, PipelineDrainTarget::Collect));
        let status = match wait_pipeline_member_interruptibly(executor, child) {
            Ok(status) => status,
            Err(error) => {
                // The tree-kill above closed the pipes, so both drains
                // are already at EOF; fold them away before unwinding.
                let _ = join_pipe_drain(stdout_drain);
                let _ = join_pipe_drain(stderr_drain);
                return Err(error);
            }
        };
        Ok(std::process::Output {
            status,
            stdout: join_pipe_drain(stdout_drain)?,
            stderr: join_pipe_drain(stderr_drain)?,
        })
    }
}

/// Wait a sequential pipeline stage's external child while ONE merged pipe
/// (fd 1 and fd 2 on one open description — `2>&1 |`, `|&`) drains on a
/// reader thread, and hand back (status, merged bytes) in true write
/// order. The Windows face is rubash#2020's (see
/// `wait_pipeline_stage_output`); rubash#3284 gives the unix face the
/// same interruptible wait — the read moves onto the drain thread so
/// the sliced mailbox drain can run while the pipe fills, instead of
/// the blocking read-to-EOF-then-wait that never observes a recorded
/// terminating delivery.
#[cfg(any(windows, unix))]
pub(in crate::executor) fn wait_pipeline_stage_merged_output(
    executor: &mut Executor,
    child: &mut std::process::Child,
    reader: impl std::io::Read + Send + 'static,
) -> Result<(std::process::ExitStatus, Vec<u8>), ExecuteError> {
    #[cfg(not(unix))]
    {
        let drain = spawn_pipe_drain(reader, PipelineDrainTarget::Collect);
        let status = match wait_pipeline_member_interruptibly(executor, child) {
            Ok(status) => status,
            Err(error) => {
                let _ = join_pipe_drain(Some(drain));
                return Err(error);
            }
        };
        Ok((status, join_pipe_drain(Some(drain))?))
    }
    #[cfg(unix)]
    {
        let drain = spawn_pipe_drain(reader, PipelineDrainTarget::Collect);
        let status = match wait_pipeline_member_interruptibly(executor, child) {
            Ok(status) => status,
            Err(error) => {
                // The tree-kill above closed the pipe, so the drain is
                // already at EOF; fold it away before unwinding.
                let _ = join_pipe_drain(Some(drain));
                return Err(error);
            }
        };
        Ok((status, join_pipe_drain(Some(drain))?))
    }
}

#[derive(Debug, Clone)]
pub(super) struct TimedPipelineInput {
    pub(super) chunks: Vec<(f64, String)>,
    pub(super) eof_at: f64,
}

/// rubash#2246: does any stdio-slot mirror target of this compound
/// command need the process-substitution rewrite
/// (materialize_compound_output_process_substitutions)? That pass only
/// ever rewrites a mirror target that starts with `>(` (both of its
/// arms require the prefix), so with no such target the materialize
/// call is the identity returning an empty vec — and the wrapper may
/// borrow the command node instead of deep-cloning it just to feed a
/// mutation that cannot happen. The same gate the subshell and
/// brace-group wrappers already inline (rubash#117 whitelist
/// discipline: the condition is a necessary condition of the mutation
/// arms themselves, so a false negative is impossible).
/// rubash#3491: the gate also fires on a LIST-ONLY output procsub —
/// every fd >= 3 entry, and any fd-1/2 entry that lost the mirror
/// race to a later same-fd redirect, lives solely in the ordered
/// `redirects` list (nodes.rs `is_list_only_redirect`), and the
/// materializer now rewrites those too. The list predicate is the
/// same `>(` prefix the mirror predicate uses (the materializer's
/// recorded-span filter only narrows it further), so the gate stays
/// a necessary condition of the mutation arms.
pub(in crate::executor) fn compound_redirect_needs_procsub_rewrite(command: &CommandNode) -> bool {
    let mirror = [
        command.redirect_out.as_deref(),
        command.append.as_deref(),
        command.redirect_err.as_deref(),
        command.redirect_err_append.as_deref(),
    ]
    .into_iter()
    .flatten()
    .any(|redirect| redirect.target.starts_with(">("));
    mirror
        || command.redirects.iter().any(|redirect| {
            redirect.fd_var.is_none()
                && matches!(
                    redirect.kind,
                    crate::parser::RedirectKind::Output
                        | crate::parser::RedirectKind::Append
                        | crate::parser::RedirectKind::ClobberOutput
                )
                && redirect.target.starts_with(">(")
        })
}

/// rubash#2255 (§8 face): a list-only redirect that merely DUPS a
/// stdio descriptor (`3>&1`, `4<&0`, move forms included) does not
/// trigger the shell-writer decline in execute_shell_writer_pipeline.
/// At the two-stage composition this path demonstrably delivers such
/// a dup: the producer child's only foreign pipe is its own stream
/// pipe — the stdio alias the pin guard (rubash#1626/#2284)
/// recognizes — so the dup of fd 1/2 lands. Declining would reroute
/// the producer to the sequential stage spawner, whose fd delivery
/// cannot dup a capture-pipe stdio endpoint onto a numbered slot
/// today (`sh -c 'echo o >&3' 3>&1 | wc -c` regressed from printing
/// 2 to a child EBADF when the decline covered dups) — a
/// pre-existing sequential-face defect, visible at mid/last stage
/// positions on master, and not one of §8's shapes. File, close,
/// and dup-of-a-non-stdio-fd bindings keep the decline: those are
/// exactly the pins the consumer-chain pipes break. (At ≥3 stages
/// the stdio dup is lost on BOTH paths today; the exemption
/// preserves master behaviour there instead of changing its shape.)
pub(super) fn redirect_is_stdio_dup(redirect: &crate::parser::Redirect) -> bool {
    redirect.fd_var.is_none()
        && matches!(
            redirect.kind,
            crate::parser::RedirectKind::DuplicateInput
                | crate::parser::RedirectKind::DuplicateOutput
        )
        && super::execution_misc::dup_spelling_source_fd(&redirect.target).is_some_and(|fd| fd <= 2)
}

/// rubash#3491: one materialized compound output process substitution:
/// the carrier the owning command's writes land in, the consumer body,
/// and the redirect-prefix fd plan the consumer runs under (see
/// `with_procsub_spawn_plan`) — the same plan the simple path computes
/// for its spawned children.
pub(in crate::executor) struct CompoundOutputProcsub {
    pub(super) path: std::path::PathBuf,
    pub(super) source: String,
    pub(super) spawn_plan: super::external_setup::ProcsubSpawnPlan,
}

/// rubash#3491: the list entry a stdio-mirror field is the twin of.
/// The parser pushes every redirect to the ordered `redirects` list
/// AND clones fd-1/2 entries into the mirror fields (see
/// assign_output_redirect_raw), overwriting the mirror on each
/// assignment — so the mirror always holds the LAST list entry with
/// its fd, kind, and target text. The compound materializer consumes
/// that entry so the list arm never materializes the same
/// substitution twice.
pub(super) fn compound_procsub_mirror_twin(
    redirects: &[crate::parser::Redirect],
    fd: u32,
    kind: crate::parser::RedirectKind,
    target: &str,
) -> Option<usize> {
    redirects.iter().rposition(|redirect| {
        redirect.fd.unwrap_or(1) == fd && redirect.kind == kind && redirect.target == target
    })
}

/// rubash#3491: writer-before-reader order for one finish batch of
/// compound consumers: a consumer whose prefix fds name another
/// consumer's carrier must run AFTER that writer has appended,
/// because the reader's input is snapshotted from the carrier at
/// its own turn (the sequential in-process equivalent of the simple
/// path's live pipes, which keep both ends concurrent). The order is
/// stable — materialization order among unconstrained consumers —
/// and a dependency cycle falls back to materialization order for
/// its members (GNU runs them concurrently, so no sequential order
/// is faithful there; the fallback keeps the pre-fix order).
pub(super) fn compound_output_execution_order(outputs: &[CompoundOutputProcsub]) -> Vec<usize> {
    let mut remaining: Vec<usize> = (0..outputs.len()).collect();
    let mut order = Vec::new();
    while !remaining.is_empty() {
        let mut progressed = false;
        let mut index = 0;
        while index < remaining.len() {
            let candidate = remaining[index];
            // Blocked while some still-unrun consumer writes
            // into this candidate's carrier: the reader must wait
            // for its writers (a writer itself is never blocked by
            // its own target — it runs first).
            let blocked = remaining.iter().any(|other| {
                *other != candidate
                    && outputs[*other]
                        .spawn_plan
                        .fds()
                        .iter()
                        .any(|(_, disposition)| {
                            matches!(
                                disposition,
                                super::external_setup::ProcsubSpawnFd::CarrierWrite(carrier)
                                if *carrier == outputs[candidate].path
                            )
                        })
            });
            if !blocked {
                order.push(candidate);
                remaining.remove(index);
                progressed = true;
            } else {
                index += 1;
            }
        }
        if !progressed {
            // Cycle: keep the rest in materialization order.
            order.extend(remaining.iter().copied());
            break;
        }
    }
    order
}

/// rubash#3434: true when a redirect entry (re)binds fd 2 — the only
/// redirects that may decline the #2483 live-stderr channel (see
/// pipeline_stage_stderr_may_stream). An entry claims fd 2 when its fd
/// is literally 2 (any kind, including `2>&-` / `2<&1`), when it is a
/// combined-output redirect (`&>f` / `&>>f`, which binds fd 1 and fd 2
/// together), or when its target fd is dynamic (`{var}`, unknowable
/// statically — decline conservatively). Every other entry (`3>&1`,
/// `>f`, `3>file`, `<f`) leaves fd 2's disposition untouched, so the
/// stage's diagnostics may still stream live.
pub(super) fn redirect_claims_fd2(redirect: &crate::parser::Redirect) -> bool {
    redirect.fd_var.is_some()
        || matches!(
            redirect.kind,
            crate::parser::RedirectKind::CombinedOutput
                | crate::parser::RedirectKind::CombinedAppend
        )
        || redirect.fd == Some(2)
}
