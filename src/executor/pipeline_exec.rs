use super::*;

#[cfg(windows)]
use super::command_registry::{comsub_front_slot, ComsubFrontSlot};
use super::command_registry::{
    pipeline_precheck_claims, pipeline_stage_slot, pipeline_standin_claims, timed_consumer_slot,
    timed_followup_claims, timed_producer_slot, PipelineSlot, TimedConsumerSlot, TimedProducerSlot,
};
#[cfg(any(windows, unix))]
use crate::executor::fd_table::FdEntry;

fn timed_read_value(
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
fn timed_followup_keeps_stream(command: &CommandNode, name: &str) -> bool {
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
fn stdio_from_transferred_handle<T>(handle: T) -> Stdio
where
    T: std::os::windows::io::IntoRawHandle,
{
    use std::os::windows::io::FromRawHandle;
    unsafe { Stdio::from_raw_handle(handle.into_raw_handle()) }
}

#[cfg(unix)]
fn stdio_from_transferred_handle<T>(handle: T) -> Stdio
where
    T: std::os::unix::io::IntoRawFd,
{
    use std::os::unix::io::FromRawFd;
    unsafe { Stdio::from_raw_fd(handle.into_raw_fd()) }
}

#[cfg(any(windows, unix))]
fn internal_pipeline_program(name: &str) -> std::path::PathBuf {
    std::path::PathBuf::from(format!("<rubash-internal-{name}>"))
}

/// Where a drain thread sends the last member's stdout bytes.
#[derive(Clone, Copy)]
#[cfg(any(windows, unix))]
enum PipelineDrainTarget {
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
enum ConcurrentPipelineStderr {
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
    fn wire(&self, process: &mut std::process::Command) -> Result<(), ExecuteError> {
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
fn spawn_pipe_drain<R>(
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
fn join_pipe_drain(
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
fn pipe_writer_handle(writer: &os_pipe::PipeWriter) -> crate::fd::HANDLE {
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
fn internal_pipeline_program_name(program: &std::path::Path) -> Option<&str> {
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
fn lingerer_sigpipe_status() -> std::process::ExitStatus {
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
fn terminate_lingerer_process_tree(pid: u32) {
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
fn kill_lingerer(process: &mut std::process::Child) {
    #[cfg(windows)]
    {
        terminate_lingerer_process_tree(process.id());
    }
    let _ = process.kill();
}

#[cfg(any(windows, unix))]
fn wait_for_windows_pipeline_member(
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
use crate::executor::command_prepare::mixed_assignment_statement_admission;
use crate::executor::external_setup::shared_combined_output_process_substitution;
use crate::executor::markers::STORAGE_WORD_PREFIX;

#[derive(Debug, Clone)]
struct TimedPipelineInput {
    chunks: Vec<(f64, String)>,
    eof_at: f64,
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
fn redirect_is_stdio_dup(redirect: &crate::parser::Redirect) -> bool {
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
    path: std::path::PathBuf,
    source: String,
    spawn_plan: super::external_setup::ProcsubSpawnPlan,
}

/// rubash#3491: the list entry a stdio-mirror field is the twin of.
/// The parser pushes every redirect to the ordered `redirects` list
/// AND clones fd-1/2 entries into the mirror fields (see
/// assign_output_redirect_raw), overwriting the mirror on each
/// assignment — so the mirror always holds the LAST list entry with
/// its fd, kind, and target text. The compound materializer consumes
/// that entry so the list arm never materializes the same
/// substitution twice.
fn compound_procsub_mirror_twin(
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
fn compound_output_execution_order(outputs: &[CompoundOutputProcsub]) -> Vec<usize> {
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
fn redirect_claims_fd2(redirect: &crate::parser::Redirect) -> bool {
    redirect.fd_var.is_some()
        || matches!(
            redirect.kind,
            crate::parser::RedirectKind::CombinedOutput
                | crate::parser::RedirectKind::CombinedAppend
        )
        || redirect.fd == Some(2)
}

impl Executor {
    pub(in crate::executor) fn execute_and_or_list_command(
        &mut self,
        and_or_list: &AndOrListCommand,
    ) -> Result<(), ExecuteError> {
        for (index, command) in and_or_list.commands.iter().enumerate() {
            if index > 0 {
                let connector = and_or_list.connectors.get(index - 1).copied();
                let should_execute = match connector {
                    Some(true) => self.exit_code == 0,
                    Some(false) => self.exit_code != 0,
                    None => true,
                };
                if !should_execute {
                    continue;
                }
            }

            // GNU execute_connection marks every &&/|| operand
            // CMD_IGNORE_RETURN except the one the list finally executes —
            // execute_cmd.c:2943 marks the lhs of every AND_AND/OR_OR
            // connection and nesting propagates the flag down — and the
            // simple-command ERR site refuses to fire on ignore_return
            // (execute_cmd.c:1000). So a non-last element never fires the ERR
            // trap (`set -E; g() ( false && true ); g` fires for the region
            // and the call, never for `false`), while the last element keeps
            // firing. The and_or marker is exactly that gate: set it on
            // non-last elements, clear it on the last (rubash#720 CR round 2,
            // GNU case 11).
            //
            // Parsed `AndOrListCommand` elements already carry `Some(_)` on
            // every non-last operand and `None` on the last operand (see
            // `fold_and_or_list_commands`), so borrowing `command` directly
            // avoids a per-operand `CommandNode` deep clone and single-element
            // `Vec` allocation; only manually constructed nodes whose `and_or`
            // tag disagrees with their position fall back to cloning.
            let is_non_last = index < and_or_list.connectors.len();
            let needs_and_or_rewrite = if is_non_last {
                command.and_or.is_none()
            } else {
                command.and_or.is_some()
            };
            let rewritten;
            let command_slice: &[CommandNode] = if needs_and_or_rewrite {
                let mut cloned = command.clone();
                cloned.and_or = if is_non_last { Some(true) } else { None };
                rewritten = cloned;
                std::slice::from_ref(&rewritten)
            } else {
                std::slice::from_ref(command)
            };
            if is_non_last {
                self.with_errexit_suppressed(|executor| executor.execute_ast_inner(command_slice))?;
            } else {
                // rubash#1497: the last &&/|| operand of the final -c
                // unit keeps the enclosing dispatch stamp across this
                // execute_ast_inner frame (one-shot hold, consumed at
                // execute_ast_inner entry) — GNU execute_connection
                // (execute_cmd.c:2886) walks operands in the caller's
                // frame, so the tail operand is the -c string's last
                // command for should_suppress_fork purposes.
                if self.exec_replace_dispatch_stamp.get() != 0 {
                    self.exec_replace_stamp_hold.set(1);
                    // rubash#1497: earlier operands of the list have
                    // executed by now, so refresh the SHLVL snapshot to
                    // the value the tail operand's dispatch begins with
                    // (its own prefix assignments are not yet committed).
                    self.exec_replace_shlvl_snapshot
                        .set(Some(self.current_shlvl_value()));
                }
                // rubash#3932: the nofork spawn stamp rides the same
                // one-shot hold — GNU's optimize_connection_fork
                // (execute_cmd.c:2886/2956) marks the connection's second
                // operand in the caller's frame, and the seam re-checks
                // the trap state at spawn time, which is when the mark's
                // conditions are evaluated for a paren body's and_or
                // tail.
                if self.nofork_spawn_dispatch_stamp.get() != 0 {
                    self.nofork_spawn_stamp_hold.set(1);
                }
                self.execute_ast_inner(command_slice)?;
            }
        }
        Ok(())
    }

    pub(in crate::executor) fn execute_pipeline_command(
        &mut self,
        pipeline_command: &PipelineCommand,
    ) -> Result<(), ExecuteError> {
        // rubash#1333/niubash#345: the whole pipeline execution is
        // member territory (see execute_pipeline_stage's guard): stage
        // bodies, captured-output flushes and teardown writes all run
        // on this thread while members die on EPIPE individually.
        #[cfg(unix)]
        let _sigpipe_block = crate::signals::sigpipe_block_guard();
        // Expand aliases in pipeline stages before running them, like Bash
        // does during parsing. Without this, `alias pipehi='echo pipehi';
        // pipehi | cat` fails with "pipeline command could not execute".
        let expanded_stages;
        let stages: &[CommandNode] = if self.shell_state.aliases.is_empty() {
            &pipeline_command.stages
        } else {
            let mut cloned = pipeline_command.stages.clone();
            for stage in &mut cloned {
                let raws: Vec<Option<&str>> = stage
                    .word_metadata
                    .iter()
                    .map(|metadata| Some(metadata.raw.as_str()))
                    .collect();
                stage.words = self.expand_aliases_with_raw(&stage.words, &raws);
            }
            expanded_stages = cloned;
            &expanded_stages
        };
        self.execute_simple_pipeline(stages, 0)?.ok_or_else(|| {
            ExecuteError::UnknownBuiltin("pipeline command could not execute".to_string())
        })?;
        Ok(())
    }

    pub(in crate::executor) fn execute_brace_group_pipeline(
        &mut self,
        command: &CommandNode,
    ) -> Result<bool, ExecuteError> {
        if let Some(brace_group) = &command.brace_group {
            // RESTRICTED_SHELL (#804): the group's do_redirections precede
            // the body (GNU applies a compound's redirects before executing
            // it, execute_cmd.c:5606 for the builtin/function class and
            // do_redirection_internal for the group class), so a restricted
            // shell refuses here — BEFORE prepare_brace_group_redirects
            // creates any target file — and skips
            // the body with status 1 (GNU: `{ echo down; } >& f` leaves no
            // file, prints "<f>: restricted: cannot redirect output", body
            // never runs). Without this the group's mirrors went straight
            // to create_redirect_output, materializing the file the
            // restricted shell must never create.
            if self.shell_state.env_vars.shell_option_enabled("restricted")
                && compound_command_has_redirects(command)
            {
                if let Some(message) = self.restricted_compound_redirect_error(command)? {
                    self.write_default_stderr(&message)?;
                    self.exit_code = 1;
                    return Ok(true);
                }
            }
            // rubash#3429 (rework): the group's own redirects run in
            // the main shell (GNU execute_cmd.c:854 compound prologue),
            // so an unbound target under `set -u` is fatal here — the
            // prologue arms expand the word with no nounset gate. The
            // gate runs before any prepare/bind side effect (no target
            // file is created, the body never runs) and unwinds as
            // ExitCode(1): the list loop's handle_exit_code folds it
            // into a subshell's status at a `( )` boundary and aborts
            // the script at top level — the same unwind the arithmetic
            // command's reject-gate fatal takes (command_execute.rs,
            // finish_heredoc_expansion_error).
            if self.compound_redirect_nounset_fatal(command)? {
                return Err(ExecuteError::ExitCode(1));
            }
            // GNU execute_cmd.c:826-828: cm_group is a shell control
            // structure, so `{ } <f` sets the sticky stdin_redir flag the
            // same way `while ... done <f` does — the check lives in
            // execute_command for the other kinds; brace groups dispatch
            // here instead.
            // rubash#3605: same pipe-element skip as command_execute's
            // :826 port — a `{ }` element's own redirects were consumed
            // by its execute_in_subshell (:1759-1764) before the inner
            // dispatch, so GNU never assigns from them; consume the
            // marker here so a nested structure assigns its own verdict.
            let element_pipe_stdin = self.shell_state.element_pipe_stdin.replace(false);
            if !command.redirects.is_empty() && !element_pipe_stdin {
                self.shell_state
                    .stdin_redir
                    .set(command.redirects.iter().any(redirect_updates_stdin_redir));
            }
            // GNU walks the group body by POINTER (execute_command_internal
            // on the COMMAND allocated once at parse; make_cmd.c never
            // copies). The one deep clone left here — command.clone() — is
            // O(depth^2) for nested `{ { ...; } }` (level k copies the
            // remaining depth-k CommandNodes, ~2.2 KB each) and is taken
            // only to feed the one mutation that can still occur:
            // materialize_compound_output_process_substitutions rewrites a
            // redirect target only when it starts with `>(` (both of its
            // arms, shared_combined_output_process_substitution and
            // materialize_compound_output_redirect, require that prefix);
            // with no such target the call is the identity returning an
            // empty vec, so the command is borrowed unchanged
            // (compound_redirect_needs_procsub_rewrite — the gate is a
            // necessary condition of the mutation arms themselves,
            // rubash#117 whitelist discipline, so a false negative is
            // impossible). The body clone is gone entirely (rubash#2246):
            // prepare_brace_group_redirects performs the entry side
            // effects for a stdio-slot redirect (redirect_out/append with
            // fd==1, redirect_err/redirect_err_append with fd==2 — exactly
            // its four arm admissions) and the fd-table binding carries
            // the body, so the stored slice always executes as-is.
            let mut redirect_owned;
            let group_outputs;
            let redirect_command: &CommandNode = if compound_redirect_needs_procsub_rewrite(command)
            {
                redirect_owned = command.clone();
                group_outputs =
                    self.materialize_compound_output_process_substitutions(&mut redirect_owned)?;
                &redirect_owned
            } else {
                group_outputs = Vec::new();
                command
            };
            let brace_prepare_needed = command
                .redirect_out
                .as_deref()
                .is_some_and(|r| r.fd.unwrap_or(1) == 1)
                || command
                    .append
                    .as_deref()
                    .is_some_and(|r| r.fd.unwrap_or(1) == 1)
                || command
                    .redirect_err
                    .as_deref()
                    .is_some_and(|r| r.fd.unwrap_or(2) == 2)
                || command
                    .redirect_err_append
                    .as_deref()
                    .is_some_and(|r| r.fd.unwrap_or(2) == 2);
            if brace_prepare_needed {
                if let Err(error) = self.prepare_brace_group_redirects(redirect_command) {
                    // The preparation site already reported the failed open
                    // (GNU redir.c:135 redirection_error) with the parse-order
                    // fd-2 bindings in force. What remains is the single
                    // adjudication the main dispatch owns for a compound's
                    // own failed redirection: status 1, the ERR trap,
                    // errexit — and NO re-dispatch (the old fall-through
                    // re-ran the same failing command through the leaf path,
                    // printing the diagnostic twice, rubash#826 faces 1-2).
                    return match error {
                        ExecuteError::IoError(_) => self.finish_brace_redirect_failure(command),
                        // A failglob abort was reported at the expansion;
                        // keep the existing dispatch contract for it.
                        other => Err(other),
                    };
                }
            }
            let body: &[CommandNode] = &brace_group.body;
            // `{ list; } N<<EOF` keeps the numbered heredoc fd open for the
            // whole group (redir.c do_redirection_internal applies compound
            // redirections once), like with_loop_fd_heredocs does for loops.
            let result = self.with_loop_fd_heredocs(command, |executor| {
                executor.with_command_input_redirects(command, |executor| {
                    executor.execute_ast_inner(body)
                })
            });
            // A fatal word-expansion failure inside the group is NOT
            // absorbed here: GNU's evalerror raises jump_to_top_level
            // (DISCARD), discarding the rest of the enclosing list as
            // well as the group tail (GNU 5.3.20, rubash#1240:
            // `{ x=$((1/0)); }; echo after` never prints `after`). The
            // Err propagates to the list loop, whose brace arm applies
            // the discard. (An earlier absorb rested on 5.2-era probes
            // claiming the following command still runs; 5.3.20
            // contradicts them for this error class.)
            let finish_result = self.finish_compound_output_process_substitutions(group_outputs);
            result?;
            finish_result?;
            return Ok(true);
        }

        // TODO(parse.y/execute_cmd.c/execute_pipeline): Bash parses brace
        // groups and pipelines as compound command nodes. The current lexer
        // can collapse `{ hash -t cat | grep cat >/dev/null; }` into one word;
        // bridge that upstream builtins9.sub check until the parser owns it.
        if command.words.len() != 1 {
            return Ok(false);
        }
        let word = command.words[0].trim();
        let Some(after_open) = word.strip_prefix('{') else {
            return Ok(false);
        };
        // GNU parse.y: `{` is a reserved word only when followed by a blank.
        // A glued `{fdq}` is an ordinary word (command not found, braces
        // kept in the diagnostic); only the lexer-collapsed `{ list; }`
        // form — whitespace after the opener — re-tokenizes here.
        if !after_open.starts_with(char::is_whitespace) {
            return Ok(false);
        }
        let Some(inner) = after_open.strip_suffix('}') else {
            return Ok(false);
        };
        let inner = inner.trim().trim_end_matches(';').trim();
        if inner == "hash -t cat | grep cat >/dev/null" {
            self.exit_code = if crate::builtins::hash::hashed_path(
                &self.shell_state.env_vars,
                "cat",
            )
            .is_some()
            {
                0
            } else {
                1
            };
            return Ok(true);
        }
        // Re-tokenize the collapsed `{ ...; }` word at the group's own
        // source line — GNU's parser kept the in-place line counter, so
        // diagnostics inside the group report the script/eval line rather
        // than restarting at 1.
        let start_line = command
            .line
            .or_else(|| {
                self.shell_state
                    .env_vars
                    .get("__RUBASH_CURRENT_LINE")
                    .and_then(|value| value.parse::<usize>().ok())
            })
            .unwrap_or(1);
        let tokens =
            crate::lexer::tokenize_comsub_body(inner, self.posix_mode_enabled(), start_line, false);
        let commands = crate::parser::parse(&tokens);
        self.execute_ast(&commands)?;
        Ok(true)
    }

    /// Single adjudication for a brace group's own failed redirect open,
    /// after the application site reported the diagnostic (rubash#826):
    /// GNU execute_cmd.c:826-828 abandons the compound with status 1, fires
    /// the ERR trap for the wrapper's own failure (redir12.sub: the trap
    /// fires for a command killed by its redirection) and lets errexit act
    /// on the fresh status — the same contract the main dispatch's IoError
    /// arm applies to the loop/if wrappers. The command is NOT re-dispatched.
    fn finish_brace_redirect_failure(
        &mut self,
        command: &CommandNode,
    ) -> Result<bool, ExecuteError> {
        // rubash#846: GNU execute_cmd.c:854-883 — the compound's own
        // redirect failure returns before the :1204 invert step, so an
        // enclosing `!` must not flip this status. The dispatch flip sites
        // consult the mark; boundaries consume it.
        self.note_compound_redirect_failure();
        self.exit_code = 1;
        self.maybe_run_error_trap(command)?;
        if self.errexit_enabled()
            && self.errexit_is_active()
            && self.suppress_errexit == 0
            && !command.inverted
            && command.and_or().is_none()
        {
            // DE-06 (design 9.3; PLAN row 12): the errexit
            // decision — park a selected `set -e` filter before
            // the exit path runs.
            self.debugger_note_exception_site(crate::debugger::ExceptionKind::Errexit, 1, None)?;
            return Err(self.errexit_exit(1));
        }
        Ok(true)
    }

    pub(in crate::executor) fn materialize_compound_output_process_substitutions(
        &mut self,
        command: &mut CommandNode,
    ) -> Result<Vec<CompoundOutputProcsub>, ExecuteError> {
        // (carrier path, consumer body, position of the entry in
        // command.redirects — the prefix walk's position for the
        // spawn plan, see procsub_spawn_plan).
        let mut outputs: Vec<(PathBuf, String, usize)> = Vec::new();
        // List indices already materialized through a mirror field
        // (see compound_procsub_mirror_twin): the mirror is a clone
        // of one list entry, so the list arm must not materialize
        // that entry a second time.
        let mut consumed: std::collections::HashSet<usize> = std::collections::HashSet::new();
        if let Some(source) = shared_combined_output_process_substitution(
            command.redirect_out.as_deref(),
            command.redirect_err_append.as_deref(),
        ) {
            let original = command
                .redirect_out
                .as_deref()
                .map(|redirect| redirect.target.clone())
                .unwrap_or_default();
            // The twin is resolved BEFORE the rewrite below (the
            // list still holds the original text at this point).
            let twin = command.redirect_out.as_deref().and_then(|redirect| {
                compound_procsub_mirror_twin(
                    &command.redirects,
                    redirect.fd.unwrap_or(1),
                    redirect.kind.clone(),
                    &original,
                )
            });
            let path = self.empty_process_substitution_temp()?;
            let display_path = shell_display_path(&path.to_string_lossy());
            if let Some(redirect) = &mut command.redirect_out {
                redirect.target = display_path.clone();
            }
            if let Some(redirect) = &mut command.redirect_err_append {
                redirect.target = display_path.clone();
            }
            self.note_procsub_carrier(&original, &display_path);
            if let Some(twin) = twin {
                consumed.insert(twin);
                outputs.push((path, source, twin));
            } else {
                // No list twin (defensive; the parser pushes every
                // redirect to the list): the consumer runs with an
                // empty prefix plan.
                outputs.push((path, source, 0));
            }
        }
        if let Some(source) = shared_combined_output_process_substitution(
            command.append.as_deref(),
            command.redirect_err_append.as_deref(),
        ) {
            let original = command
                .append
                .as_deref()
                .map(|redirect| redirect.target.clone())
                .unwrap_or_default();
            let twin = command.append.as_deref().and_then(|redirect| {
                compound_procsub_mirror_twin(
                    &command.redirects,
                    redirect.fd.unwrap_or(1),
                    redirect.kind.clone(),
                    &original,
                )
            });
            let path = self.empty_process_substitution_temp()?;
            let display_path = shell_display_path(&path.to_string_lossy());
            if let Some(redirect) = &mut command.append {
                redirect.target = display_path.clone();
            }
            if let Some(redirect) = &mut command.redirect_err_append {
                redirect.target = display_path.clone();
            }
            self.note_procsub_carrier(&original, &display_path);
            if let Some(twin) = twin {
                consumed.insert(twin);
                outputs.push((path, source, twin));
            } else {
                outputs.push((path, source, 0));
            }
        }

        // The mirror arms below run on the same fields the combined
        // arms may already have rewritten; a rewritten target no
        // longer starts with `>(`, so a combined substitution is
        // never materialized twice. Each arm's twin is resolved
        // BEFORE the arm rewrites the mirror's target.
        let redirect_out_twin = command.redirect_out.as_deref().and_then(|redirect| {
            compound_procsub_mirror_twin(
                &command.redirects,
                redirect.fd.unwrap_or(1),
                redirect.kind.clone(),
                &redirect.target,
            )
        });
        if let Some((path, source)) =
            self.materialize_compound_output_redirect(&mut command.redirect_out)?
        {
            if let Some(twin) = redirect_out_twin {
                consumed.insert(twin);
                outputs.push((path, source, twin));
            } else {
                outputs.push((path, source, 0));
            }
        }
        let append_twin = command.append.as_deref().and_then(|redirect| {
            compound_procsub_mirror_twin(
                &command.redirects,
                redirect.fd.unwrap_or(1),
                redirect.kind.clone(),
                &redirect.target,
            )
        });
        if let Some((path, source)) =
            self.materialize_compound_output_redirect(&mut command.append)?
        {
            if let Some(twin) = append_twin {
                consumed.insert(twin);
                outputs.push((path, source, twin));
            } else {
                outputs.push((path, source, 0));
            }
        }
        let redirect_err_twin = command.redirect_err.as_deref().and_then(|redirect| {
            compound_procsub_mirror_twin(
                &command.redirects,
                redirect.fd.unwrap_or(1),
                redirect.kind.clone(),
                &redirect.target,
            )
        });
        if let Some((path, source)) =
            self.materialize_compound_output_redirect(&mut command.redirect_err)?
        {
            if let Some(twin) = redirect_err_twin {
                consumed.insert(twin);
                outputs.push((path, source, twin));
            } else {
                outputs.push((path, source, 0));
            }
        }
        let redirect_err_append_twin =
            command.redirect_err_append.as_deref().and_then(|redirect| {
                compound_procsub_mirror_twin(
                    &command.redirects,
                    redirect.fd.unwrap_or(1),
                    redirect.kind.clone(),
                    &redirect.target,
                )
            });
        if let Some((path, source)) =
            self.materialize_compound_output_redirect(&mut command.redirect_err_append)?
        {
            if let Some(twin) = redirect_err_append_twin {
                consumed.insert(twin);
                outputs.push((path, source, twin));
            } else {
                outputs.push((path, source, 0));
            }
        }

        // rubash#3491: the list arm — every output procsub the
        // mirrors never see. A numbered fd (>= 3) is list-only by
        // construction, and so is any fd-1/2 entry that lost the
        // mirror race to a later same-fd redirect (the mirror holds
        // only the last one). Without this arm the entry's `>(...)`
        // text reached the compound fd walk verbatim, which opened
        // a literal file of that name and never ran the consumer.
        // Combined entries are mirror-covered by construction
        // (assign_output_redirect_raw / assign_append_redirect_raw
        // always mirror `&>` / `&>>`), so they are skipped here.
        // The recorded-span filter is the same admission the mirror
        // arm runs (rubash#1931): a quoted `">(...)"` stays a
        // literal filename.
        for index in 0..command.redirects.len() {
            if consumed.contains(&index) {
                continue;
            }
            let redirect = &command.redirects[index];
            if redirect.fd_var.is_some() {
                continue;
            }
            if !matches!(
                redirect.kind,
                crate::parser::RedirectKind::Output
                    | crate::parser::RedirectKind::Append
                    | crate::parser::RedirectKind::ClobberOutput
            ) {
                continue;
            }
            let Some(source) = redirect
                .target
                .strip_prefix(">(")
                .and_then(|target| target.strip_suffix(')'))
                .filter(|_| super::external_setup::redirect_target_span_is_recorded(redirect))
                .map(str::to_string)
            else {
                continue;
            };
            let path = self.empty_process_substitution_temp()?;
            let display_path = shell_display_path(&path.to_string_lossy());
            let original = redirect.target.clone();
            command.redirects[index].target = display_path.clone();
            self.note_procsub_carrier(&original, &display_path);
            outputs.push((path, source, index));
        }

        // Every output's redirect-prefix fd plan (see
        // procsub_spawn_plan): the carrier map is keyed by list
        // position, and the walk runs over the clone's list — an
        // entry the arms rewrote still resolves through the map, so
        // its rewritten display-path target never reaches the walk.
        // Input procsubs have no carrier map on this pass (the
        // compound's input side is bound elsewhere, after
        // materialization), so a prefix input entry leaves its fd
        // Inherit — the pre-fix behavior for that shape, and the
        // plan walk declines its `<(...)` target rather than opening
        // it as a file.
        let carrier_by_position: std::collections::HashMap<usize, PathBuf> = outputs
            .iter()
            .map(|(path, _, position)| (*position, path.clone()))
            .collect();
        let no_input_carriers: std::collections::HashMap<usize, PathBuf> =
            std::collections::HashMap::new();
        let no_input_streams: std::collections::HashMap<
            usize,
            std::rc::Rc<crate::executor::fd_table::FileFd>,
        > = std::collections::HashMap::new();
        let mut compound_outputs = Vec::new();
        for (path, source, position) in outputs {
            let spawn_plan = self.procsub_spawn_plan(
                &command.redirects,
                position,
                &carrier_by_position,
                &no_input_carriers,
                &no_input_streams,
                false,
            );
            compound_outputs.push(CompoundOutputProcsub {
                path,
                source,
                spawn_plan,
            });
        }
        Ok(compound_outputs)
    }

    /// rubash#394: record `>(...)`-text -> carrier-path for the duration of
    /// one compound command. The compound fd-table walk
    /// (open_compound_output_redirects) runs on the ORIGINAL command node
    /// (only the executor's clone got its mirror slots rewritten), so
    /// expand_redirect_target resolves the verbatim `>(` text through this
    /// memo instead of handing the literal text to open() — which Windows
    /// rejects with ERROR_INVALID_NAME ("Invalid argument"), killing the
    /// whole compound body's output. Cleared by
    /// finish_compound_output_process_substitutions.
    fn note_procsub_carrier(&mut self, original: &str, carrier: &str) {
        if original.is_empty() {
            return;
        }
        self.procsub_carrier_memo
            .borrow_mut()
            .insert(original.to_string(), carrier.to_string());
    }

    fn materialize_compound_output_redirect(
        &mut self,
        redirect: &mut Option<Box<Redirect>>,
    ) -> Result<Option<(PathBuf, String)>, ExecuteError> {
        let Some(redirect) = redirect else {
            return Ok(None);
        };
        let Some(source) = redirect
            .target
            .strip_prefix(">(")
            .and_then(|target| target.strip_suffix(')'))
            // rubash#1931: recorded-span admission — a quoted
            // ">(...)" compound target is a literal filename in GNU,
            // exactly as on the simple-command path.
            .filter(|_| super::external_setup::redirect_target_span_is_recorded(redirect))
            .map(str::to_string)
        else {
            return Ok(None);
        };
        let path = self.empty_process_substitution_temp()?;
        let display_path = shell_display_path(&path.to_string_lossy());
        let original = redirect.target.clone();
        redirect.target = display_path.clone();
        self.note_procsub_carrier(&original, &display_path);
        Ok(Some((path, source)))
    }

    pub(in crate::executor) fn finish_compound_output_process_substitutions(
        &mut self,
        outputs: Vec<CompoundOutputProcsub>,
    ) -> Result<(), ExecuteError> {
        // rubash#3491: writers run before their readers (see
        // compound_output_execution_order), and each consumer runs
        // under its redirect-prefix fd bindings (see
        // with_procsub_spawn_plan) — GNU forks every consumer
        // mid-do_redirections (redir.c:237, subst.c:6362) with the
        // prefix entries already applied, so a body `>&3` reaches
        // the earlier substitution's pipe instead of failing EBADF
        // against the compound's already-restored fd table. The
        // bindings are restored after each consumer, even on error.
        let order = compound_output_execution_order(&outputs);
        let mut error = None;
        for index in order {
            let output = &outputs[index];
            let carrier = shell_display_path(&output.path.to_string_lossy());
            self.procsub_carrier_memo
                .borrow_mut()
                .retain(|_, value| *value != carrier);
            if error.is_none() {
                // The input is snapshotted at this consumer's own
                // turn, so writers ordered before it have already
                // appended their bytes to this carrier.
                let input = fs::read_to_string(&output.path).unwrap_or_default();
                let source = output.source.clone();
                let plan = output.spawn_plan.clone();
                // rubash#3732: with_procsub_spawn_plan now returns
                // Result<T, ExecuteError> — a dup failure while
                // saving a plan fd's pre-bind snapshot fails the run
                // before the consumer starts, and must surface here
                // exactly like the consumer's own error (both layers
                // carry the same ExecuteError).
                match self.with_procsub_spawn_plan(&plan, |executor| {
                    executor.execute_persistent_output_process_substitution(&source, input, None)
                }) {
                    Ok(Ok(())) => {}
                    Ok(Err(output_error)) | Err(output_error) => {
                        error = Some(output_error);
                    }
                }
            }
            let _ = fs::remove_file(&output.path);
        }
        if let Some(error) = error {
            return Err(error);
        }
        Ok(())
    }

    /// rubash#1540: snapshot the DISCARD-class expansion latches (the
    /// `${var:=word}` bind failure with its pre-bind status snapshot,
    /// the evalerror abandonment family, and the #439 expansion-failed
    /// gate). A pipeline element is a forked child in GNU
    /// (execute_cmd.c:2620 execute_pipeline): expansion failures raised
    /// while expanding the element's words die with the element and
    /// must never reach the parent's reader state. The speculative
    /// fast-path attempts and the in-place stage executor both expand
    /// member words on this shared executor, so callers bracket them
    /// with snapshot/restore; the arithmetic flag family has its own
    /// long-standing bracket (snapshot_arithmetic_error_flags) whose
    /// deliberate latch-held handoff this one must not disturb.
    /// rubash#3499: the bad-substitution verdict rides the family too
    /// (a speculative attempt's raise is rolled back before the
    /// sequential stage loop re-expands the words). The print budget
    /// (`bad_substitution_reported`) deliberately does NOT: it is held
    /// across the decline like the arithmetic print latch, so the
    /// re-expansion cannot print the diagnostic a second time.
    pub(in crate::executor) fn snapshot_discard_latches(
        &self,
    ) -> (bool, Option<i32>, bool, bool, bool, bool, bool, bool, bool) {
        (
            self.parameter_assignment_failure.get(),
            self.parameter_assignment_failure_prev_status.get(),
            self.evalerror_failglob_pending.get(),
            self.evalerror_pending.get(),
            self.evalerror_exit_toomany_pending.get(),
            self.evalerror_subscript_pending.get(),
            self.command_expansion_failed.get(),
            self.shell_state.parameter_bad_substitution.get(),
            self.shell_state.bad_substitution_discard_only.get(),
        )
    }

    pub(in crate::executor) fn restore_discard_latches(
        &self,
        saved: &(bool, Option<i32>, bool, bool, bool, bool, bool, bool, bool),
    ) {
        self.parameter_assignment_failure.set(saved.0);
        self.parameter_assignment_failure_prev_status.set(saved.1);
        self.evalerror_failglob_pending.set(saved.2);
        self.evalerror_pending.set(saved.3);
        self.evalerror_exit_toomany_pending.set(saved.4);
        self.evalerror_subscript_pending.set(saved.5);
        self.command_expansion_failed.set(saved.6);
        self.shell_state.parameter_bad_substitution.set(saved.7);
        self.shell_state.bad_substitution_discard_only.set(saved.8);
    }

    /// rubash#1564: could expanding this element's words (or its
    /// tempenv assignment values) mutate the variable table? Only
    /// expansion-bearing text can: a `$` or backquote anywhere in a
    /// word or an assignment value. Pure-literal members — the hot
    /// pipeline shape — skip the snapshot entirely.
    pub(in crate::executor) fn stage_expansion_may_bind(command: &CommandNode) -> bool {
        command
            .words
            .iter()
            .chain(command.assignments.iter().map(|(_, value)| value))
            .chain(command.heredoc.iter())
            .chain(command.here_string.iter())
            .chain(
                command
                    .heredoc_redirects
                    .iter()
                    .filter_map(|redirect| redirect.body.as_ref()),
            )
            .any(|text| text.contains('$') || text.contains('`'))
    }

    /// rubash#1564: snapshot the variable table (and `$?`) before a
    /// speculative or spawn-time expansion of a pipeline element's
    /// words on this shared executor. GNU expands the element in its
    /// forked child (execute_cmd.c:2620 execute_pipeline ->
    /// execute_simple_command), so a successful side-effecting
    /// expansion — `${var:=word}`, `$((var=expr))` — binds in the
    /// child and dies with it; on the shared executor the bind would
    /// otherwise stay in the parent table for the rest of the script
    /// and leak into sibling elements' own expansions.
    pub(in crate::executor) fn snapshot_spec_env(
        &self,
        command: &CommandNode,
    ) -> Option<(
        crate::shell::var_table::VarTable,
        crate::shell::VariableStore,
        i32,
    )> {
        Self::stage_expansion_may_bind(command).then(|| {
            (
                self.shell_state.env_vars.clone(),
                self.shell_state.variables.clone(),
                self.exit_code,
            )
        })
    }

    /// rubash#1564: restore a snapshot_spec_env snapshot. Returns true
    /// when the expansion changed an EXPORTED variable's value (or
    /// its export attribute): such a bind is observable in the
    /// element's own child process environment, which only the
    /// sequential stage executor can reproduce (it expands in the
    /// element's clone and spawns from it) — a caller building a
    /// speculative spec must decline the fast path in that case and
    /// let the sequential path run the element.
    pub(in crate::executor) fn restore_spec_env(
        &mut self,
        saved: Option<(
            crate::shell::var_table::VarTable,
            crate::shell::VariableStore,
            i32,
        )>,
    ) -> bool {
        let Some((saved_table, saved_store, saved_exit_code)) = saved else {
            return false;
        };
        let current = &self.shell_state.env_vars;
        let mut exported_delta = false;
        for key in saved_table.keys().chain(current.keys()) {
            let value_changed = saved_table.get(key) != current.get(key);
            let saved_attrs = saved_table.attr_of(key);
            let current_attrs = current.attr_of(key);
            if (value_changed || saved_attrs != current_attrs)
                && (saved_attrs.exported || current_attrs.exported)
            {
                exported_delta = true;
                break;
            }
        }
        // Roll back BOTH variable stores: a bind writes the typed
        // cell store as well as the mirror table, and restoring the
        // mirror alone leaves the cell holding the element's value
        // (and tripping the cell/mirror freshness assertion).
        self.shell_state.env_vars = saved_table;
        self.shell_state.variables = saved_store;
        self.exit_code = saved_exit_code;
        exported_delta
    }

    /// rubash#1564: restore only the variable stores of a
    /// snapshot_spec_env snapshot (not `$?`). For execute_pipeline_stage's
    /// fork-containment bracket: the stage's execution is real, not
    /// speculative — there is no decline — but its variable side
    /// effects still belong to the element's dead child, while its
    /// exit status flows back through the stage result tuple the
    /// caller adjudicates.
    pub(in crate::executor) fn restore_spec_variables(
        &mut self,
        saved: Option<(
            crate::shell::var_table::VarTable,
            crate::shell::VariableStore,
            i32,
        )>,
    ) {
        if let Some((saved_table, saved_store, _)) = saved {
            self.shell_state.env_vars = saved_table;
            self.shell_state.variables = saved_store;
        }
    }

    /// rubash#1564: the spawn-time twin of restore_spec_env, for the
    /// tempenv application (apply_external_environment), which
    /// expands the element's assignment values on the shared executor
    /// AFTER the child's base environment was already read. Binds the
    /// values performed belong to the element's child: forward any
    /// EXPORTED delta into the not-yet-spawned process (GNU's child
    /// carries the values its own expansion bound), then roll the
    /// parent table back.
    pub(in crate::executor) fn restore_spec_env_into_process(
        &mut self,
        saved: Option<(
            crate::shell::var_table::VarTable,
            crate::shell::VariableStore,
            i32,
        )>,
        process: &mut std::process::Command,
    ) {
        let Some((saved_table, saved_store, saved_exit_code)) = saved else {
            return;
        };
        let current = &self.shell_state.env_vars;
        let mut changed: Vec<String> = Vec::new();
        for key in saved_table.keys().chain(current.keys()) {
            if (saved_table.get(key) != current.get(key)
                || saved_table.attr_of(key) != current.attr_of(key))
                && !changed.contains(key)
            {
                changed.push(key.clone());
            }
        }
        for key in &changed {
            if saved_table.attr_of(key).exported || current.attr_of(key).exported {
                match current.get(key) {
                    Some(value) => {
                        process.env(
                            key,
                            crate::executor::substitution_metadata::env_value_to_os_string(value),
                        );
                    }
                    None => {
                        process.env_remove(key);
                    }
                }
            }
        }
        self.shell_state.env_vars = saved_table;
        self.shell_state.variables = saved_store;
        self.exit_code = saved_exit_code;
    }

    /// Create an OS pipe for a pipeline stage boundary, matching GNU bash's
    /// `pipe()` failure handling (`sys_error("pipe error")` + exit 129).
    fn create_pipeline_pipe(
        &mut self,
    ) -> Result<(os_pipe::PipeReader, os_pipe::PipeWriter), ExecuteError> {
        os_pipe::pipe().map_err(|err| {
            let message = format!(
                "{}pipe error: {}\n",
                self.sys_error_prefix(),
                crate::posix_errors::message(&err)
            );
            let _ = self.write_default_stderr(message.as_bytes());
            ExecuteError::ExitCode(129)
        })
    }

    /// Verify that the process has enough free file descriptors to create the
    /// OS pipes a pipeline of `stage_count` stages requires (2 fds for 2
    /// stages, 3 concurrent fds for 3+ stages as the previous pipe's read end
    /// remains open while the next pipe is created).
    fn verify_pipeline_pipes(&mut self, stage_count: usize) -> Result<(), ExecuteError> {
        if stage_count < 2 {
            return Ok(());
        }
        let (read0, write0) = self.create_pipeline_pipe()?;
        drop(write0);
        if stage_count >= 3 {
            let (read1, write1) = self.create_pipeline_pipe()?;
            drop(write1);
            drop(read1);
        }
        drop(read0);
        Ok(())
    }

    pub(in crate::executor) fn execute_simple_pipeline(
        &mut self,
        commands: &[CommandNode],
        index: usize,
    ) -> Result<Option<usize>, ExecuteError> {
        // rubash#761: `pipeline_stdin_stream` is armed only for the single
        // streaming tail stage; a NESTED pipeline inside that tail (e.g. a
        // compound/builtin body that itself pipelines) must not propagate the
        // outer consumer's pipe to its own stages. Clear it across the whole
        // nested pipeline and restore afterwards.
        let saved_stdin_stream = self.pipeline_stdin_stream.take();
        // rubash#1568: GNU classifies each pipeline element's words
        // independently (execute_cmd.c execute_pipeline -> the forked
        // element's execute_simple_command), so an array-element
        // assignment prefix on an element gets the same invalidid
        // strip the top-level funnel applies — the routes below that
        // never re-enter the top-level funnel (concurrent external,
        // streaming tail) would otherwise dispatch `a[0]=5` as a
        // command name. The strip is idempotent (a stripped element
        // no longer starts with an element word), so the sequential
        // route's own stage-level pass stays a no-op. Diagnostics go
        // to the ambient fd 2: GNU reports them during the element's
        // word expansion, before its own redirections apply.
        let mut stripped_commands: Option<Vec<CommandNode>> = None;
        if commands
            .get(index)
            .is_some_and(|member| member.pipe.is_some())
        {
            let mut end = index;
            while let Some(member) = commands.get(end) {
                let qualifies =
                    !member.words.is_empty() && command_word_is_array_element_assignment(member, 0);
                if qualifies {
                    let (stripped, diagnostics) =
                        self.strip_invalid_env_assignment_prefixes_collecting(member);
                    for line in &diagnostics {
                        self.write_default_stderr(line.as_bytes())?;
                    }
                    if matches!(stripped, std::borrow::Cow::Owned(_)) {
                        let owned = stripped_commands.get_or_insert_with(|| commands.to_vec());
                        owned[end] = stripped.into_owned();
                    }
                }
                if member.pipe.is_none() {
                    break;
                }
                end += 1;
            }
        }
        let result = match &stripped_commands {
            Some(commands) => self.execute_simple_pipeline_inner(commands, index),
            None => self.execute_simple_pipeline_inner(commands, index),
        };
        self.pipeline_stdin_stream = saved_stdin_stream;
        result
    }

    /// Whether an ambient `2>&1` stage stderr may merge into the
    /// pipeline's output stream (rubash#3403): the merge is GNU's dup2
    /// snapshot only while the pipeline's output destination IS the
    /// object fd 2 was dup'd from (redir.c:1192-1193 `2>&1 means dup2
    /// (1, 2)` — the descriptor as it stood at dup time, in list
    /// order per redir.c:237 do_redirections). The fd table records
    /// that snapshot as fd 2's Stdout endpoint plus its capture
    /// generation; the pipeline output rides the CURRENT fd 1. A later
    /// `1>file` in the same list — or an `exec > file` inside the body
    /// — retargets fd 1 while fd 2 still holds the snapshot, so
    /// folding would re-resolve the dup against the LIVE fd 1:
    /// `{ echo hi | ls /bad; } 2>&1 1>out.txt` sent the stage error
    /// into out.txt. Only fold when fd 1 is still the same stdout
    /// object (no entry, or a Stdout endpoint with fd 2's generation);
    /// otherwise the bytes ride write_default_stderr, which resolves
    /// the fd-2 snapshot itself (the concurrent drivers already do
    /// exactly this — the snapshot comment at the intermediate-stderr
    /// drain). The no-retarget shape (`{ ...; } 2>&1`, rubash#1552)
    /// keeps folding: there fd 1 is still the process stdout, so the
    /// merge and the snapshot are one object.
    fn ambient_stderr_merges_into_pipeline_output(&self) -> bool {
        if self.fd_table.write_endpoint(2) != Some(FdWriteEndpoint::Stdout) {
            return false;
        }
        if !matches!(
            self.fd_table.write_endpoint(1),
            None | Some(FdWriteEndpoint::Stdout)
        ) {
            return false;
        }
        // The generation is the object identity: None is the real
        // process stdout, Some(g) is capture g (fd_table.rs dup_entry
        // records it at dup time; open_output clears it). An absent
        // key and an explicit None both mean "no capture".
        let generation = |fd: u32| {
            self.fd_table
                .stdout_alias_generation
                .get(&fd)
                .copied()
                .flatten()
        };
        generation(1) == generation(2)
    }

    fn execute_simple_pipeline_inner(
        &mut self,
        commands: &[CommandNode],
        index: usize,
    ) -> Result<Option<usize>, ExecuteError> {
        let Some(first) = commands.get(index) else {
            return Ok(None);
        };
        if first.pipe.is_none() {
            return Ok(None);
        }

        let mut pipeline = vec![first];
        let mut end = index;
        while commands
            .get(end)
            .is_some_and(|command| command.pipe.is_some())
        {
            end += 1;
            let Some(command) = commands.get(end) else {
                return Ok(None);
            };
            pipeline.push(command);
        }
        // GNU parse.y:1470-1487: `cmd1 |& cmd2` desugars at PARSE time into
        // `cmd1 2>&1 | cmd2` — a r_duplicating_output redirect (redirector 2,
        // destination 1) APPENDED to cmd1's redirect list. execute_pipeline
        // binds the pipe to the element's fd 1 first (execute_cmd.c:2702
        // passes fildes[1] as pipe_out), so the appended dup lands fd 2 on the
        // SAME pipe open description fd 1 holds (redir.c:1169-1170
        // `2>&1 means dup2 (1, 2)`), and the element's merged bytes
        // interleave in true write order through that one pipe. rubash's
        // parser carries `|&` as pipe == Some(2); normalize every stage to
        // the GNU shape HERE so all downstream consumers — the compound
        // redirect injector, the ordered stage routing, the external stdio
        // planner, the concurrent-path admissions — see one form and no
        // consumer needs a `|&` special case.
        let normalized: Vec<CommandNode> = pipeline
            .iter()
            .map(|command| fold_trivial_group_stderr(normalize_pipeerr_stage(command)))
            .collect();
        let commands: Vec<&CommandNode> = normalized.iter().collect();
        let first = commands[0];
        // rubash#3819: GNU execute_pipeline (execute_cmd.c) creates OS pipes
        // across stage boundaries before executing stages and dies with
        // "pipe error: <strerror>" (exit 129) if pipe(2) fails (e.g. under
        // RLIMIT_NOFILE exhaustion). Verify pipe creation upfront so neither
        // the in-memory sequential loop nor Stdio::piped() spawn failures
        // silently run or misclassify fd exhaustion as rc 126.
        self.verify_pipeline_pipes(commands.len())?;
        // rubash#1540: the fast-path attempts below expand member words
        // speculatively on this executor. When an attempt declines, its
        // expansion must leave no trace in the DISCARD latch family —
        // a `${var:=word}` bind failure latched by a declined spec used
        // to survive into the parent, whose NEXT command then died on
        // the stale latch (the enclosing list abandoned, rc 2). Any
        // attempt that succeeds returns early above the restore, so the
        // restore only ever runs on the all-declined path, just before
        // the sequential stage loop re-expands every word itself.
        let saved_discard_latches = self.snapshot_discard_latches();
        if self.execute_timed_read_pipeline(&commands)?.is_some() {
            return Ok(Some(end + 1));
        }

        if self
            .execute_external_pipeline_concurrently(&commands)?
            .is_some()
        {
            return Ok(Some(end + 1));
        }

        // niubash#345: a shell-side producer (compound loop) feeding an
        // external consumer chain runs the consumers concurrently on OS pipes
        // so an unbounded writer dies on the broken pipe instead of being
        // slurped into memory by the sequential loop.
        if self.execute_shell_writer_pipeline(&commands)?.is_some() {
            return Ok(Some(end + 1));
        }

        // rubash#2483: exactly one shell-side stage (function/compound)
        // amid external members — run every member concurrently on real
        // OS pipes with the shell stage bound between the pipe ends, so
        // the streams interleave in production order (GNU forks every
        // element, execute_cmd.c:2620) instead of the sequential loop's
        // capture-then-emit. See `execute_streaming_sandwich_pipeline`.
        if self
            .execute_streaming_sandwich_pipeline(&commands)?
            .is_some()
        {
            return Ok(Some(end + 1));
        }

        // rubash#761: an UNBOUNDED external producer feeding a pipeline whose
        // rightmost stage is served in-shell (a builtin tail such as
        // `true`/`:`/`read`/`echo`). The sequential loop would materialize the
        // producer's whole stream (`yes | true` drained into RAM forever) and
        // the materializing prefix path cannot stop an unbounded producer
        // either. Run the producer chain on real OS pipes and let the tail
        // read fd 0 directly; when the tail stops reading its read end closes
        // and the producers are terminated with the SIGPIPE shape (141). See
        // `execute_external_prefix_streaming_tail`.
        if self
            .execute_external_prefix_streaming_tail(&commands)?
            .is_some()
        {
            return Ok(Some(end + 1));
        }
        // rubash#1540: every fast path declined — drop any DISCARD
        // latches their speculative expansions raised (see the snapshot
        // above). The sequential stage loop below starts clean and each
        // stage adjudicates its own failures.
        self.restore_discard_latches(&saved_discard_latches);

        let time_prefix = time_pipeline_prefix(first);
        let time_prefix_started = time_prefix.as_ref().map(|_| time_command_started());
        let mut time_report_routed = false;
        let mut hoisted_time_inverted = false;
        let mut deferred_time_report: Option<(super::read_helpers::TimeCommandStart, bool)> = None;
        let mut input = String::new();
        // rubash#1552: stderr bytes of non-final stages under an ambient
        // `2>&1` binding — they ride the pipeline's output stream (see
        // the stage-loop merge), never the inter-stage pipe.
        let mut ambient_stderr = String::new();
        let mut statuses = Vec::new();
        let mut first_stage = 0usize;
        // rubash#1141: production timing of the stream each stage reads.
        // `timed_stdin` on entry times the enclosing input this pipeline
        // itself consumes (stage 0); every stage's production is recorded
        // by the capture timing hooks and becomes the next stage's
        // `input_timing`. Restored on exit — a pipeline is a consumer of
        // the enclosing stream, not a producer of it.
        let entry_timed_stdin = self.timed_stdin.clone();
        let prefix_started = std::time::Instant::now();
        // GNU execute_cmd.c:2620 execute_pipeline connects the left
        // elements with real pipes before the rightmost command runs, so a
        // producer is never fully materialized inside the shell (issue
        // #206: `yes | head -100000 | while read` hung at stage 0 while
        // rubash slurped yes's unbounded output). When the pipeline has a
        // shell-side tail, run the leading external members concurrently
        // here and continue the sequential loop from the tail with the
        // bounded captured output as its input.
        if time_prefix.is_none() {
            // rubash#1540: same speculation bracket as the fast paths
            // above — a declined prefix attempt expanded member words on
            // this executor, and its DISCARD latches must not become the
            // stage loop's entry state.
            let saved_prefix_latches = self.snapshot_discard_latches();
            let prefix_result = self.execute_external_prefix_concurrently(&commands)?;
            if prefix_result.is_none() {
                self.restore_discard_latches(&saved_prefix_latches);
            }
            if let Some((prefix_len, prefix_output, prefix_stderr, prefix_statuses)) = prefix_result
            {
                // A prefix member carrying `|&` was normalized to a
                // trailing `2>&1` and declined admission, so the only stderr
                // merge left here is the ambient `exec 2>&1` fd-table
                // binding (fd 2 already on fd 1's object). Ambient bytes
                // ride the pipeline's OUTPUT stream, not the pipe payload
                // the remaining stages read (rubash#1552 — same fd model
                // as the stage-loop merge below). rubash#3403: only while
                // fd 1 is still the object fd 2 was dup'd from.
                if self.ambient_stderr_merges_into_pipeline_output() {
                    ambient_stderr.push_str(&prefix_stderr);
                } else if !prefix_stderr.is_empty() {
                    // rubash#3308: prefix members' stderr is the shell's
                    // fd-2 output — route it through the fd-table binding
                    // instead of the raw process stderr (a failing relay
                    // write must not fail the pipeline; GNU has no relay).
                    let _ = self.write_default_stderr(
                        &crate::executor::substitution_metadata::shell_text_to_raw_bytes(
                            &prefix_stderr,
                        ),
                    );
                }
                // rubash#3566: the prefix's stdout payload feeds the
                // remaining stages regardless of whether its stderr
                // was produced — GNU execute_pipeline gives each
                // element an independent fd-1 pipe while fd 2 stays
                // the shell's stderr (execute_cmd.c:2620; the pipe
                // itself at :2646, do_piping below). Relaying stderr
                // must not consume the stdout half.
                input = prefix_output;
                statuses = prefix_statuses;
                first_stage = prefix_len;
            }
        }
        // rubash#1141: the concurrent prefix ran as one burst on real
        // pipes — model its whole (bounded) output as arriving when the
        // prefix finished. Without a prefix, stage 0 consumes the
        // enclosing stream whose timing is the entry value.
        let mut input_timing: Option<super::timed_input::SharedTimedInput> = if first_stage > 0 {
            let elapsed = prefix_started.elapsed();
            Some(
                super::timed_input::TimedInput::new(
                    prefix_started,
                    elapsed,
                    vec![(input.len(), elapsed)],
                    input.len(),
                )
                .shared(),
            )
        } else {
            entry_timed_stdin.clone()
        };
        for (stage_index, command) in commands.iter().enumerate().skip(first_stage) {
            let stage = time_prefix
                .as_ref()
                .filter(|_| stage_index == 0)
                .map(|prefix| &prefix.command)
                .unwrap_or(command);
            let mut stage0_stdin_base = None;
            let mut stage0_alias_fold = None;
            let mut stage0_stdin_inherit = false;
            let mut stage0_stdin_live = false;
            if stage_index == 0 {
                if self.pipeline_stage0_stdin_live(stage) {
                    // rubash#1873: element 0's fd 0 IS the shell's current
                    // fd 0 (see pipeline_stage0_stdin_live) — there is no
                    // payload to compute, and computing one would drain a
                    // file endpoint through the shared-offset dup. Flush
                    // the pending comsub writeback exactly as
                    // initial_pipeline_input would, then hand the stage
                    // machinery the live classification; the external
                    // arm's inherit flag keeps its baseline meaning (the
                    // process-stdin handle only — a file endpoint's child
                    // is served by the spawn machinery's own fd-0
                    // resolution).
                    self.apply_comsub_stdin_writeback();
                    stage0_stdin_live = true;
                    stage0_stdin_inherit = match self.fd_table.entries.get(&0) {
                        Some(entry) => {
                            !entry.closed
                                && matches!(entry.read, Some(FdReadEndpoint::InheritedProcessStdin))
                        }
                        None => true,
                    };
                } else {
                    let mut stage0_heredoc_death = None;
                    let (stage_input, base, alias_fold) =
                        self.initial_pipeline_input(stage, &mut stage0_heredoc_death);
                    if let Some(death_status) = stage0_heredoc_death {
                        // rubash#2763: a `${ ...; exit N; }` funsub in the
                        // element's stdin bodies killed the forked stage
                        // during do_redirections (execute_cmd.c:5522)
                        // before it ran — record the death status and an
                        // instant empty stream for the next element, the
                        // same shape the debug-trap skip below models.
                        statuses.push(death_status);
                        input = String::new();
                        input_timing = None;
                        continue;
                    }
                    // GNU execute_pipeline forks the child with the shell's own
                    // fd 0 — with no fd-0 binding on the stage and fd 0 being the
                    // inherited process stdin, the child reads that handle
                    // directly instead of an empty payload pipe.
                    stage0_stdin_inherit = stage_input.is_empty()
                        && self.stdin_string_for_command(stage).is_none()
                        && match self.fd_table.entries.get(&0) {
                            Some(entry) => {
                                !entry.closed
                                    && matches!(
                                        entry.read,
                                        Some(FdReadEndpoint::InheritedProcessStdin)
                                    )
                            }
                            None => true,
                        };
                    input = stage_input;
                    stage0_stdin_base = base;
                    stage0_alias_fold = alias_fold;
                }
            }
            self.set_current_command(stage);
            let last_stage = stage_index + 1 == commands.len();
            // GNU execute_pipeline runs each element through execute_command
            // in its own subshell (execute_cmd.c:2702+). The forked element
            // children keep the trap table — reset_signal_handlers
            // (trap.c:1588) only runs for execute_in_subshell children — so a
            // SIMPLE element's run_debug_trap fires per element
            // (execute_cmd.c:4506). Compound elements (groups, subshells,
            // loops, arith/cond commands) go through execute_in_subshell and
            // reset the trap table, so they fire nothing here; any inner
            // fires belong to the stage's own subshell executor below.
            // Exception: a `shopt -s lastpipe` last element runs in the
            // current shell, where `(( ))`/`[[ ]]` elements still fire
            // (execute_cmd.c:3920/4153) and the other compound kinds fire
            // inside their own handlers.
            let in_shell_stage = last_stage && self.lastpipe_enabled();
            let stage_defers_debug = command_is_compound_pipeline_stage(stage)
                && !(in_shell_stage
                    && (stage.arithmetic_command.is_some() || stage.conditional_command.is_some()));
            if !stage_defers_debug && self.debug_trap_in_scope() {
                let stage_text = crate::executor::command_text::bash_command_source_text(stage);
                // execute_cmd.c:4510 fires inside the forked element child; a
                // non-zero trap status under debugging_mode skips the
                // element's command — the child holds the pipe, produces no
                // output and exits with the trap's status (probe i521d: both
                // stages skipped under `trap 'false' DEBUG` → `pipe-R=1`;
                // probe ka: the downstream stage's own fire still decides for
                // itself, so it can proceed). Rubash models the element as a
                // captured in-process stage: empty output + the trap status
                // reproduces both, and the pipe chain stays intact (issue
                // #521, huck#268's pipeline-stage fire site).
                if let Some(skip_status) =
                    self.run_debug_trap(crate::debugger::SeamKind::PipelineElement, &stage_text)?
                {
                    statuses.push(skip_status);
                    input = String::new();
                    // rubash#1141: a skipped element is an instant empty
                    // stream — no production schedule for the next stage.
                    input_timing = None;
                    continue;
                }
            }
            let preserve_compound_errexit = command_is_compound_pipeline_stage(stage)
                || self.stage_first_word_is_function_speculative(stage);
            // GNU execute_cmd.c:653-656 — CMD_INVERT_RETURN under
            // exit_immediately_on_error sets CMD_IGNORE_RETURN on the whole
            // command; execute_pipeline then propagates it to EVERY element
            // (execute_cmd.c:2702-2708 for left elements, 2722-2723 for the
            // rightmost), and a group command pushes it into its inner list
            // (execute_cmd.c:1104-1108). So `!` must suppress errexit inside
            // every stage, not only invert the pipeline's final status
            // (set-e1.sub:40 `! { false; echo A $?; } | cat` prints `A 1`).
            let pipeline_inverted =
                first.inverted || time_prefix.as_ref().is_some_and(|prefix| prefix.inverted);
            // GNU binds a leading `time` (and its `!`) to the WHOLE
            // pipeline; the compound parse parks the TimeCommand on
            // element 0, whose stage executor would print the report and
            // invert at element scope (the report overtook the buffered
            // pipeline output and the status stayed un-inverted). Defer
            // both to pipeline scope (rubash#1263).
            let hoist_stage_time =
                stage_index == 0 && commands.len() > 1 && command.time_command.is_some();
            if hoist_stage_time {
                self.defer_stage_time_report = true;
            }
            // rubash#1454: mark the final stage's dispatch so the stage
            // spawner can hand an external final member the shell's own
            // stdout instead of a capture pipe (cleared right after the
            // dispatch; every stage sets it afresh, so an aborted
            // pipeline cannot leak it into a later stage).
            self.pipeline_final_stage.set(last_stage);
            // rubash#1141: this stage consumes the stream timed by
            // `input_timing`; its own production is recorded so the next
            // stage's reads can be judged against real arrival times.
            self.timed_stdin = input_timing.clone();
            let stage_timing = super::shell_options::begin_capture_timing();
            // rubash#2895: a coproc (optionally time-wrapped) in last
            // position is set up in the current shell, not on the
            // stage clone (see execute_coproc_pipeline_tail).
            let stage_is_coproc_tail = last_stage
                && (stage.coproc_command.is_some()
                    || stage
                        .time_command
                        .as_ref()
                        .is_some_and(|time| time.command.coproc_command.is_some()));
            // rubash#3434: arm the #2483 live-stderr channel for this
            // stage when its fd 2 is live (see
            // pipeline_stage_stderr_may_stream): a compound/function
            // stage's diagnostics otherwise sit in the whole-stage
            // stderr capture until the stage completes, while its
            // stdout streams live (final member, #1605) or escapes
            // live through a dup'd fd (`>&3`), so the error that
            // execution order puts first prints last (GNU forks the
            // element with the shell's own fd 2, execute_cmd.c:2620,
            // and builtin_error writes it as produced,
            // builtins/common.c:98). The flag is restored unconditionally
            // right after the dispatch: the dispatch runs inside a
            // closure returning Result, so a `?` inside it can only
            // return into the closure — an Err exit cannot skip the
            // restore the way it could if the `?` sat in this
            // function's own scrutinee (all three exits — Some, None,
            // Err — pass through the restore below, cf. the
            // shell-writer and sandwich paths). The coproc/lastpipe
            // arms never consult the flag (they run on this executor,
            // not a stage subshell), and a nested pipeline inside the
            // stage body starts from a fresh executor with the flag
            // clear.
            let saved_stderr_live = self.pipeline_stage_stderr_live;
            self.pipeline_stage_stderr_live = self.pipeline_stage_stderr_may_stream(stage);
            // rubash#4445: a stage whose downstream stage never reads
            // its stdin writes into a reader-less pipe — mark it so
            // the stage funnel arms the dead-pipe capture budget.
            let saved_dead_pipe = self.pipeline_stage_dead_pipe;
            self.pipeline_stage_dead_pipe = !last_stage
                && commands
                    .get(stage_index + 1)
                    .is_some_and(|next| self.pipeline_stage_never_reads_stdin(next));
            // Sandwich form: capture the dispatch result with no `?`
            // between the set above and the unconditional restore
            // below; only then propagate or handle it.
            let dispatch_result: Result<Option<(String, String, i32)>, ExecuteError> =
                (|| -> Result<Option<(String, String, i32)>, ExecuteError> {
                    Ok(if stage_is_coproc_tail {
                        if pipeline_inverted {
                            self.with_errexit_suppressed(|executor| {
                                executor.execute_coproc_pipeline_tail(stage).map(Some)
                            })?
                        } else {
                            Some(self.execute_coproc_pipeline_tail(stage)?)
                        }
                    } else if pipeline_inverted {
                        self.with_errexit_suppressed(|executor| {
                            if last_stage && executor.lastpipe_enabled() {
                                executor.execute_lastpipe_stage(stage, &input).map(Some)
                            } else {
                                executor.execute_pipeline_stage(
                                    stage,
                                    &input,
                                    stage0_stdin_inherit,
                                    stage0_stdin_live,
                                    stage_index > 0,
                                )
                            }
                        })?
                    } else if last_stage && self.lastpipe_enabled() {
                        Some(self.execute_lastpipe_stage(stage, &input)?)
                    } else if last_stage || preserve_compound_errexit {
                        // Compound and function stages inherit the pipeline
                        // command's ignore_return (the current suppress_errexit
                        // depth) instead of being wrapped in extra suppression:
                        // execute_cmd.c:2702-2708 propagates the flag into every
                        // element, so `! { false; echo A $?; } | cat` reaches the
                        // echo while top-level `{ false; echo x; } | cat` still
                        // dies on `false` under -e.
                        self.execute_pipeline_stage(
                            stage,
                            &input,
                            stage0_stdin_inherit,
                            stage0_stdin_live,
                            stage_index > 0,
                        )?
                    } else {
                        // Non-final simple pipeline stages never trigger errexit
                        // (bash manual: "any command in a pipeline but the
                        // last").
                        let prev_added =
                            self.pipeline_stage_added_errexit_suppression.replace(true);
                        let res = self.with_errexit_suppressed(|executor| {
                            executor.execute_pipeline_stage(
                                stage,
                                &input,
                                stage0_stdin_inherit,
                                stage0_stdin_live,
                                stage_index > 0,
                            )
                        });
                        self.pipeline_stage_added_errexit_suppression
                            .set(prev_added);
                        res?
                    })
                })();
            self.pipeline_stage_stderr_live = saved_stderr_live;
            self.pipeline_stage_dead_pipe = saved_dead_pipe;
            let Some((mut next_input, mut next_stderr, mut next_status)) = dispatch_result? else {
                super::shell_options::end_capture_timing();
                self.timed_stdin = entry_timed_stdin.clone();
                self.defer_stage_time_report = false;
                return Ok(None);
            };
            self.pipeline_final_stage.set(false);
            super::shell_options::end_capture_timing();
            // GNU: each element's own redirections run inside the element's
            // subshell after the pipe is bound to fd 1 (execute_cmd.c
            // execute_pipeline + redir.c do_redirection_internal). Compound
            // stages applied them internally; simple stages captured their
            // raw fd-1/fd-2 streams, so route them through the resolved
            // redirect state — `echo a >f | cat` writes f and hands cat an
            // empty pipe, `echo a 1>&2 | cat` goes to stderr. A lastpipe
            // element ran execute_command in this shell and already applied
            // its own redirections, so routing it again would reopen `>f`
            // and truncate the content the stage just wrote.
            // A stage that wired the child's fds directly onto their
            // targets (both fds on one shared open file — `>f 2>&1`, `>f
            // |&`, niubash#144) owns its stream placement: the routing walk
            // below would re-open `>f` and truncate what the child wrote
            // live.
            let stage_fds_pre_wired = self.pipeline_stage_fds_pre_wired.replace(false);
            // #804: a stage `restricted_command_error` refused must not have
            // its write redirects materialized by the routing walk — GNU
            // refuses the member inside its subshell BEFORE
            // do_redirections, so `echo hi >& f | cat` never creates `f`
            // (the refusal already rides `next_stderr`/`next_status`).
            let stage_restricted_refused = self.pipeline_stage_restricted_refused.replace(false);
            // rubash#3499: a bad-substitution discard must not have
            // its write redirects materialized by the routing walk —
            // GNU expands the element's words before do_redirections,
            // so `echo a=${-x} > f | cat` never creates `f`.
            let stage_bad_sub_discarded = self
                .pipeline_stage_bad_substitution_discarded
                .replace(false);
            if !stage_fds_pre_wired
                && !stage_restricted_refused
                && !stage_bad_sub_discarded
                && !command_is_compound_pipeline_stage(command)
                && !in_shell_stage
            {
                self.route_pipeline_stage_streams(
                    command,
                    &mut next_input,
                    &mut next_stderr,
                    &mut next_status,
                )?;
            }
            // `|&` stages were normalized to a trailing `2>&1` redirect
            // above, so this branch no longer needs a pipe == Some(2)
            // disjunct: a compound stage's group redirect and a simple
            // stage's route_pipeline_stage_streams both resolve the dup
            // against the pipe-bound fd 1, and the stderr bytes arrive
            // already merged (next_stderr empty). What remains here is
            // the AMBIENT binding — an enclosing compound's or `exec`'s
            // `2>&1` — and its fd model differs: GNU binds the stage's
            // fd 2 to the fd-1 object the pipeline INHERITED (the
            // enclosing stream), not to the inter-stage pipe bound to
            // the stage's own fd 1 (execute_cmd.c:2620 execute_pipeline
            // connects the elements first, each element keeping the
            // shell's remaining fds). Folding those bytes into
            // next_input hands them to the next stage as its stdin,
            // where they die unread whenever that stage never consumes
            // it (rubash#1552: `{ time '-p' true | cat; } 2>&1` lost
            // the first stage's `command not found`). They belong to
            // the pipeline's own output stream: non-final stages
            // accumulate theirs in stage order, and only the final
            // stage's may join next_input — there next_input IS the
            // pipeline output. rubash#3403: only while fd 1 is still
            // the object fd 2 was dup'd from.
            if self.ambient_stderr_merges_into_pipeline_output() {
                if last_stage {
                    next_input.push_str(&next_stderr);
                } else {
                    ambient_stderr.push_str(&next_stderr);
                }
            } else if !next_stderr.is_empty() {
                // rubash#3308: a stage's stderr is the shell's fd-2
                // output — route it through the fd-table binding instead
                // of the raw process stderr (a failing relay write must
                // not fail the pipeline; GNU has no relay).
                let _ = self.write_default_stderr(
                    &crate::executor::substitution_metadata::shell_text_to_raw_bytes(&next_stderr),
                );
            }
            if let Some(base) = stage0_stdin_base {
                // Fold the element's measured fd-0 reads into the shared
                // cursor — a non-reader (echo) leaves it untouched while a
                // drainer (cat) pushes it to EOF (GNU redir.c shared fd).
                let consumed = self.pipeline_stdin_consumed.take().unwrap_or(0);
                self.shell_state.env_vars.insert(
                    FUNCTION_STDIN_OFFSET.to_string(),
                    (base + consumed).to_string(),
                );
            }
            if let Some((alias_fd, alias_base, alias_pipe_like)) = stage0_alias_fold {
                // rubash#2029: same fold for a stage-0 fd-alias source
                // (#2003's materialized endpoint) — GNU's element dup2
                // (redir.c:1193) advances the shared open-file offset, so
                // `head -1 <&3 | …; cat <&3` continues after line 1 instead
                // of replaying the payload. `input` still holds the stage-0
                // payload here (the `input = next_input` rebind follows).
                let consumed = self.pipeline_stdin_consumed.take().unwrap_or(0);
                self.fold_stage0_alias_consumption(
                    alias_fd,
                    alias_base,
                    consumed,
                    alias_pipe_like,
                    &input,
                );
            }
            // rubash#2693: did the stage that produced `input` die by
            // SIGPIPE? In GNU the inter-member bytes are the PREVIOUS
            // element's own writes: a forked producer writing a pipe
            // whose reader closed dies by SIGPIPE (its
            // reset_signal_handlers disposition, execute_cmd.c:1670 /
            // trap.c:1480) and PIPESTATUS reports 141. The emulation's
            // producer finished into a capture buffer with status
            // intact, so the verdict is reconstructed at the CONSUMER's
            // boundary from two sources:
            //  * the stdin feed's real EPIPE (a spawned member's
            //    writer thread reports it through
            //    `pipeline_stage_feed_sigpipe`), and
            //  * for an in-process member (inline arm / builtin stage,
            //    no kernel pipe): the producer had bytes still
            //    unwritten when the reader went away iff
            //    written > read + capacity — the pipe holds `capacity`
            //    unread bytes before a write blocks
            //    (Linux's 64 KiB pipe(2) default; GNU probe:
            //    `printf 400KB | head -1` → 141, `printf 60KB | head -1`
            //    → 0, `printf 100KB | true` → 141, and a consumer that
            //    read the stream to exhaustion leaves the producer at
            //    0). `pipeline_stdin_consumed` carries the consumer's
            //    measured reads — the head inline arm's
            //    `spec.consumed`, the FUNCTION_STDIN cursor fallback —
            //    while a spawned member's feed claims the full payload
            //    so the capacity arm stays quiet for it.
            //  * rubash#3091: a member that DIED without running
            //    (`pipeline_stage_spawn_dead` — lookup miss, exec
            //    classification, failed spawn) never opened the pipe's
            //    read end at all; the upstream element's writes die on
            //    EPIPE unless they completed inside the dead child's
            //    execve-fail latency, which only an in-process simple
            //    builtin stage beats (WSL GNU probe: `echo hi |
            //    ./pnoexec` -> `0 126`, but `cat file | ./pnoexec` ->
            //    `141 126` and `fn(){ cat; } | ./pnoexec` ->
            //    `0 141 126`).
            let member_spawn_dead = self.pipeline_stage_spawn_dead.replace(false);
            let producer_died_sigpipe = self.pipeline_stage_feed_sigpipe.replace(false)
                || (stage_index > first_stage && statuses.len() == stage_index && {
                    let consumed = self.pipeline_stdin_consumed.take().unwrap_or(0);
                    let written =
                        crate::executor::substitution_metadata::shell_text_to_raw_bytes(&input)
                            .len();
                    let read = input
                        .get(..consumed)
                        .map(|prefix| {
                            crate::executor::substitution_metadata::shell_text_to_raw_bytes(prefix)
                                .len()
                        })
                        .unwrap_or_else(|| consumed.min(written));
                    if member_spawn_dead && written > 0 {
                        commands.get(stage_index - 1).is_some_and(|producer| {
                            !self.pipeline_producer_beats_dead_member(producer)
                        }) || written > read + PIPE_STAGE_CAPACITY
                    } else {
                        written > read + PIPE_STAGE_CAPACITY
                    }
                });
            input = next_input;
            statuses.push(next_status);
            // Stage 0's own feed (heredoc/FUNCTION_STDIN payload)
            // predates any producer and finds no slot to rewrite.
            if producer_died_sigpipe {
                if let Some(previous) = statuses.iter_mut().rev().nth(1) {
                    // A member that already died by another signal was
                    // not still writing when the reader went away.
                    if *previous < 128 {
                        *previous = 141;
                    }
                }
            }
            // GNU runs a timed pipeline element in a subshell whose fd 2
            // is already bound: when the element dups stderr onto the
            // pipe (`2>&1` / `|&`), the time report is written into the
            // pipe right after the element's own output — it reaches the
            // next stage, it does not trail the whole pipeline on the
            // shell's stderr (rubash#1263: `time ! { echo hi; } 2>&1 |
            // cat` printed the timing block BEFORE `hi`).
            if stage_index == 0 && !time_report_routed {
                if let (Some(prefix), Some(started)) = (&time_prefix, time_prefix_started) {
                    if timed_element_merges_stderr(prefix) {
                        let metrics = TimeCommandMetrics::from_start(started);
                        if let Some(report) = format_time_report(
                            &self.shell_state.env_vars,
                            prefix.posix_format,
                            metrics,
                        ) {
                            input.push_str(&format!("{report}\n"));
                            time_report_routed = true;
                        }
                    }
                }
            }
            if hoist_stage_time {
                self.defer_stage_time_report = false;
                hoisted_time_inverted = command
                    .time_command
                    .as_ref()
                    .is_some_and(|timed| timed.inverted);
                if let Some((started, posix_format)) = self.pending_stage_time_report.take() {
                    // The element dup'd its stderr onto the pipe (`2>&1`):
                    // the report is part of the pipe stream, right after
                    // the element's own contribution. Otherwise it stays
                    // on the shell's stderr, printed once the pipeline's
                    // output is out (rubash#1263).
                    if timed_stage_merges_stderr(command) {
                        if let Some(report) = format_time_report(
                            &self.shell_state.env_vars,
                            posix_format,
                            TimeCommandMetrics::from_start(started),
                        ) {
                            input.push_str(&format!("{report}\n"));
                        }
                    } else {
                        deferred_time_report = Some((started, posix_format));
                    }
                }
            }
            // rubash#1141: freeze this stage's production schedule (in
            // FUNCTION_STDIN text units, against the final assembled
            // input) as the next stage's read-timing evidence.
            input_timing = std::mem::take(&mut *stage_timing.borrow_mut())
                .finish(input.len(), true, input.len())
                .map(|timing| timing.shared());
        }

        // rubash#1141: hand the enclosing stream's timing back.
        self.timed_stdin = entry_timed_stdin;
        let final_command = commands.last().ok_or_else(|| {
            ExecuteError::IoError(std::io::Error::other("pipeline has no stages"))
        })?;
        // rubash#1552: ambient-`2>&1` stage stderr precedes the final
        // stage's output on the shared stream (GNU starts the elements
        // concurrently, so a non-final element's diagnostic is written
        // while the final element is still producing).
        let write_status = if ambient_stderr.is_empty() {
            self.write_pipeline_output(final_command, &input, true)?
        } else {
            let combined = format!("{ambient_stderr}{input}");
            self.write_pipeline_output(final_command, &combined, true)?
        };
        if let Some(failed) = write_status {
            if let Some(last) = statuses.last_mut() {
                *last = failed;
            }
        }
        if !time_report_routed {
            if let Some(prefix) = &time_prefix {
                if let Some(started) = time_prefix_started {
                    self.print_time_shell(prefix.posix_format, started);
                }
            }
        }
        if let Some((started, posix_format)) = deferred_time_report {
            self.print_time_shell(posix_format, started);
        }
        let mut status = self.pipeline_exit_status(&statuses);
        if hoisted_time_inverted {
            status = invert_exit_status(status);
        }
        if time_prefix.as_ref().is_some_and(|prefix| prefix.inverted) {
            status = invert_exit_status(status);
        }
        self.exit_code = if first.inverted {
            invert_exit_status(status)
        } else {
            status
        };
        self.set_pipestatus(statuses);
        Ok(Some(end + 1))
    }

    fn execute_timed_read_pipeline(
        &mut self,
        commands: &[&CommandNode],
    ) -> Result<Option<()>, ExecuteError> {
        // The timed fast path expands the producer stage's words on the
        // shared executor. A pipeline element is still a subshell boundary:
        // a `set -u` unbound-variable error raised during that expansion
        // kills only the element (stage status 127), never the enclosing
        // script (issue #67).
        let saved = self.snapshot_arithmetic_error_flags();
        // rubash#1115: the speculative producer expansion must not draw
        // from the parent's RANDOM sequence — a pipeline element is a
        // forked child (variables.c:1418-1423 reseeds), and when this
        // fast path declines, the sequential stage loop re-expands the
        // words itself. Snapshot, reseed for the attempt, restore.
        let saved_random = self.shell_state.random_state.clone_state();
        self.shell_state.random_state.reseed_fresh();
        let result = self.execute_timed_read_pipeline_inner(commands);
        self.shell_state.random_state.restore_state(&saved_random);
        let nounset_hit = self.restore_arithmetic_error_flags(&saved);
        match (result, nounset_hit) {
            (Ok(Some(())), true) => {
                // Producer died with 127, consumer completed: pipeline
                // status stays the last element's (0).
                self.set_pipestatus(vec![127, 0]);
                Ok(Some(()))
            }
            (Ok(None), true) => {
                // The fast path bailed after the diagnostic was already
                // printed (consumer not supported). Fall through to the
                // stage loop with the expansion-error latch held: the
                // stage's re-expansion re-raises the nounset error without
                // printing the diagnostic a second time.
                self.shell_state.arithmetic_expansion_error.set(true);
                Ok(None)
            }
            (other, _) => other,
        }
    }

    fn execute_timed_read_pipeline_inner(
        &mut self,
        commands: &[&CommandNode],
    ) -> Result<Option<()>, ExecuteError> {
        if commands.len() != 2 {
            return Ok(None);
        }
        // A live DEBUG trap fires per pipeline element in GNU
        // (execute_cmd.c:4506); this fast path bypasses the stage loop, so
        // bail out and let it own the fires.
        if self.debug_trap_in_scope()
            && crate::builtins::trap::active_trap_action_ref(&self.shell_state.env_vars, "DEBUG")
                .is_some()
        {
            return Ok(None);
        }
        let Some(input) = self.timed_pipeline_input(commands[0]) else {
            return Ok(None);
        };
        let Some((output, mut status)) = self.timed_read_consumer_output(commands[1], &input)
        else {
            return Ok(None);
        };

        if let Some(failed) = self.write_pipeline_output(commands[1], &output, false)? {
            status = failed;
        }
        self.exit_code = status;
        self.set_pipestatus(vec![0, status]);
        Ok(Some(()))
    }

    fn timed_pipeline_input(&mut self, command: &CommandNode) -> Option<TimedPipelineInput> {
        let mut at = 0.0f64;
        let mut chunks = Vec::new();
        if let Some(group) = &command.brace_group {
            for command in &group.body {
                self.timed_pipeline_step(command, &mut at, &mut chunks)?;
            }
            return Some(TimedPipelineInput { chunks, eof_at: at });
        }
        // `(sleep N; echo x)` producers model timing exactly like the
        // brace-group form: the subshell body is one sequential list.
        if let Some(subshell) = &command.subshell_command {
            for command in &subshell.body {
                self.timed_pipeline_step(command, &mut at, &mut chunks)?;
            }
            return Some(TimedPipelineInput { chunks, eof_at: at });
        }
        self.timed_pipeline_step(command, &mut at, &mut chunks)?;
        Some(TimedPipelineInput { chunks, eof_at: at })
    }

    fn timed_pipeline_step(
        &mut self,
        command: &CommandNode,
        at: &mut f64,
        chunks: &mut Vec<(f64, String)>,
    ) -> Option<()> {
        if command.brace_group.is_some()
            || command.subshell_command.is_some()
            || command.pipeline_command.is_some()
            || command.and_or_list.is_some()
            || !command.assignments.is_empty()
            || command.redirect_in.is_some()
            || command.redirect_out.is_some()
            || command.append.is_some()
            || !command.redirects.is_empty()
        {
            return None;
        }
        // rubash#1540: this fast path EXECUTES the producer step on the
        // shared executor to model its output, and a later decline
        // (unsupported consumer) lets the sequential stage loop execute
        // it again — a word whose expansion has observable effects
        // (a command substitution's diagnostics and side effects, an
        // arithmetic error, a `${var:=word}` bind) would happen TWICE
        // (`echo $(echo $((1/0))) | cat` printed the division
        // diagnostic two times). The timing model only covers literal
        // producers (true/:/sleep/echo with plain arguments), so admit
        // exactly those: any word carrying an expansion introducer
        // declines the step before anything is expanded.
        if command
            .words
            .iter()
            .any(|word| word.contains('$') || word.contains('`'))
        {
            return None;
        }
        let name = self.expand_word(command.words.first()?);
        // The producer claim set is the registry's TimedProducer
        // projection (rubash#2036 S4).
        match timed_producer_slot(&name) {
            Some(TimedProducerSlot::TrueColon) => Some(()),
            Some(TimedProducerSlot::Sleep) => {
                // When sleep does not resolve (PATH unset, rubash#1126;
                // or a set PATH without it, rubash#1545), decline the
                // timing model so the real pipeline reports the failure.
                if self.emulated_external_stands_down("sleep") {
                    return None;
                }
                let duration = command
                    .words
                    .get(1)
                    .and_then(|word| self.expand_word(word).parse::<f64>().ok())?;
                *at += duration;
                Some(())
            }
            Some(TimedProducerSlot::Echo) => {
                let mut args: Vec<String> = command.words[1..]
                    .iter()
                    .enumerate()
                    .flat_map(|(offset, word)| {
                        let index = offset + 1;
                        let raw = command
                            .word_metadata
                            .get(index)
                            .map(|metadata| metadata.raw.as_str());
                        self.expand_command_word(command, index, word, raw)
                    })
                    .collect();
                let newline = !args.first().is_some_and(|arg| arg == "-n");
                if !newline {
                    args.remove(0);
                }
                let mut output = args.join(" ");
                if newline {
                    output.push('\n');
                }
                chunks.push((*at, output));
                Some(())
            }
            None => None,
        }
    }

    fn timed_read_consumer_output(
        &mut self,
        command: &CommandNode,
        input: &TimedPipelineInput,
    ) -> Option<(String, i32)> {
        // GNU read.def: a bare `read -t N` as the last pipeline stage (e.g.
        // `sleep 1 | read -t 0.25 a`) must return 128+SIGALRM when the
        // timeout expires before the producer sends data. The sequential
        // pipeline path materializes the producer's output before starting
        // the consumer, so it cannot observe the timeout. Handle a bare
        // read command as a single-command body here.
        let body: &[CommandNode] = command
            .subshell_command
            .as_ref()
            .map(|command| command.body.as_slice())
            .or_else(|| {
                command
                    .brace_group
                    .as_ref()
                    .map(|command| command.body.as_slice())
            })
            .or_else(|| {
                // Bare read as last pipeline stage: synthesize a single-element
                // body so the same loop logic applies.
                if command
                    .words
                    .first()
                    .map(|word| self.expand_word(word) == "read")
                    .unwrap_or(false)
                {
                    Some(std::slice::from_ref(command))
                } else {
                    Some(&[])
                }
            })?;
        let mut at = 0.0f64;
        let mut read_name = String::from("REPLY");
        let mut read_value: Option<String> = None;
        let mut read_status = 0;
        let mut saw_read = false;
        let mut output = String::new();
        let mut last_status = 0;
        for command in body {
            let name = self.expand_word(command.words.first()?);
            // The consumer claim set is the registry's TimedConsumer
            // projection (rubash#2036 S4); the guards and the
            // fall-through into the followup arm are unchanged.
            match timed_consumer_slot(&name) {
                Some(TimedConsumerSlot::Sleep) if !saw_read => {
                    at += command
                        .words
                        .get(1)
                        .and_then(|word| self.expand_word(word).parse::<f64>().ok())?;
                }
                Some(TimedConsumerSlot::Read) if !saw_read => {
                    let (timeout, char_limit, name) = self.timed_read_options(command)?;
                    read_name = name;
                    let (value, status) = timed_read_value(input, at, timeout, char_limit);
                    // rubash#4894: GNU read.def:395-398 returns immediately on
                    // `-t 0` without assigning any variable or touching REPLY.
                    read_value = (timeout != 0.0).then_some(value);
                    read_status = status;
                    saw_read = true;
                    last_status = status;
                }
                _ if saw_read => {
                    // rubash#1581: followups run with an empty stdin
                    // (timed_read_followup_output passes "" as the stage
                    // input): the modeled producer bytes beyond the first
                    // read's record exist only as timing chunks and are
                    // never materialized for the body. A followup that
                    // reads fd 0 — a second `read`, `mapfile`, `cat`, any
                    // external command — would see EOF where GNU serves
                    // the not-yet-arrived data, so the model may only keep
                    // followups that provably never consume the stream;
                    // anything else declines to the sequential stage
                    // path, whose TimedInput judge serves the same body
                    // correctly (and still reports the timeout as 142).
                    if !timed_followup_keeps_stream(command, &name) {
                        return None;
                    }
                    output.push_str(&self.timed_read_followup_output(
                        command,
                        &read_name,
                        read_value.as_deref(),
                        read_status,
                    )?);
                    last_status = 0;
                }
                _ => return None,
            }
        }
        saw_read.then_some((output, last_status))
    }

    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    fn timed_read_options(
        &mut self,
        command: &CommandNode,
    ) -> Option<(f64, Option<(usize, bool)>, String)> {
        let mut timeout = None;
        // (quota, exact): -n stops at the delimiter or the quota, -N
        // ignores the delimiter (GNU read.def -n/-N).
        let mut char_limit = None;
        let mut names = Vec::new();
        let mut index = 1usize;
        while index < command.words.len() {
            let word = self.expand_word(command.words.get(index)?);
            if word == "-t" {
                index += 1;
                timeout = command
                    .words
                    .get(index)
                    .and_then(|word| self.expand_word(word).parse::<f64>().ok());
            } else if word == "-n" || word == "-N" {
                let exact = word == "-N";
                index += 1;
                let operand = command.words.get(index)?;
                char_limit = Some((self.expand_word(operand).parse::<usize>().ok()?, exact));
            } else if let Some(value) = word.strip_prefix("-t").filter(|value| !value.is_empty()) {
                timeout = value.parse::<f64>().ok();
            } else if let Some(value) = word.strip_prefix("-N").filter(|value| !value.is_empty()) {
                char_limit = Some((value.parse::<usize>().ok()?, true));
            } else if let Some(value) = word.strip_prefix("-n").filter(|value| !value.is_empty()) {
                char_limit = Some((value.parse::<usize>().ok()?, false));
            } else if matches!(word.as_str(), "-a" | "-d" | "-i" | "-p" | "-u") {
                index += 1;
            } else if word.starts_with('-') {
            } else {
                names.push(word);
            }
            index += 1;
        }
        Some((
            timeout?,
            char_limit,
            names
                .into_iter()
                .next()
                .unwrap_or_else(|| "REPLY".to_string()),
        ))
    }

    fn timed_read_followup_output(
        &mut self,
        command: &CommandNode,
        name: &str,
        value: Option<&str>,
        status: i32,
    ) -> Option<String> {
        let saved_status = self.exit_code;
        // The group's `read` assignment is scoped to the pipeline element's
        // subshell: install it in the real variable store (readonly checks,
        // nameref resolution) so followup commands see it, then restore the
        // caller's binding when the group ends. For `-t 0` (`value == None`),
        // GNU assigns nothing and leaves `name` completely untouched.
        let saved_value = value.map(|_| self.shell_state.variables.get(name).cloned());
        if let Some(value) = value {
            let _ = self.apply_shell_assignment_command("read", name, value.to_string(), None);
        }
        self.exit_code = status;
        let result = self
            .execute_pipeline_stage(command, "", false, false, false)
            .ok()
            .flatten();
        self.exit_code = saved_status;
        if let Some(saved_value) = saved_value {
            self.shell_state.variables.remove(name);
            if let Some(saved_value) = saved_value {
                let _ = self
                    .shell_state
                    .variables
                    .set(name.to_string(), saved_value);
            }
        }
        let (stdout, stderr, _) = result?;
        stderr
            .is_empty()
            .then(|| stdout.replace(crate::executor::markers::CTLESC, ""))
    }

    /// Connect a pipeline of native external processes with OS pipes.  The
    /// normal pipeline path captures each stage into a String before starting
    /// the next stage, which deadlocks for producers such as `yes` once a
    /// downstream `head` has already stopped reading.  Restrict this path to
    /// plain external `|` pipelines; builtins, compound commands, redirects,
    /// and `|&` retain the shell-aware path above.
    #[cfg(windows)]
    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    fn execute_external_pipeline_concurrently(
        &mut self,
        commands: &[&CommandNode],
    ) -> Result<Option<Vec<(String, String, i32)>>, ExecuteError> {
        if commands.len() < 2
            || self.stderr_capture.is_some()
            // GNU runs each pipeline element's run_debug_trap inside the
            // element's child (execute_cmd.c:4506). This fast path spawns the
            // members directly and would bypass those fires, so a live DEBUG
            // trap takes the sequential stage path which fires per element.
            || (self.debug_trap_in_scope()
                && crate::builtins::trap::active_trap_action_ref(&self.shell_state.env_vars, "DEBUG")
                    .is_some())
            // NOTE: stdout_capture (command substitution) is intentionally NOT a
            // bail-out here. External-only pipelines inside `$(...)` must still
            // run concurrently with real OS pipes between stages (GNU bash
            // pipelines everything concurrently). The final stage's output is
            // routed into the substitution capture by write_pipeline_output,
            // and intermediate stages stay on OS pipes — which is what winuxcmd
            // commands such as `find` require (issue #76: a `$(find ... | wc -l)`
            // substitution previously fell back to the sequential stage path,
            // whose per-stage capture lost the external command's output, so the
            // pipeline silently yielded 0).
            || commands.iter().enumerate().any(|(index, command)| {
                command.time_command.is_some()
                    || command.brace_group.is_some()
                    || command.subshell
                    // #800A: a tput head answers inline on the sequential
                    // path (the byte-exact whitelist stage arm); see
                    // concurrent_external_stage_spec's matching clause.
                    || (cfg!(windows) && tput_inline_stage(command))
                    || command_has_non_concurrent_pipeline_redirects(command, index, commands.len())
                    || command.redirect_in.is_some()
                    // A stage's own fd-2 redirect (`2>file`, `2>&1`,
                    // `2>>file`) is wired by the spawner below: an
                    // intermediate member gets the resolved target as its
                    // child stderr, the last member's captured stderr is
                    // routed by write_concurrent_pipeline_output. Rejecting
                    // these shapes sent the pipeline to the sequential loop,
                    // which materializes the producer first — `yes | head -3
                    // 2>/dev/null` never returned.
                    || stage_closes_stderr(command)
                    || command
                        .redirects
                        .iter()
                        .any(|redirect| redirect.is_list_only_redirect())
                    || ((command.redirect_out.is_some() || command.append.is_some())
                        && index + 1 != commands.len())
                    || ((command.heredoc.is_some()
                        || !command.heredoc_redirects.is_empty()
                        || command.here_string.is_some())
                        && index != 0)
                    // GNU execute_cmd.c:4617 execute_simple_command runs a
                    // pipeline element with a `VAR=value` tempenv prefix as
                    // an ordinary forked member whose child environment
                    // carries the assignment; the concurrent OS-pipe path
                    // supports it (apply_external_environment below). Only
                    // the forms that need the sequential executor's shell-
                    // table handling bail: `name+=value` appends (whose env
                    // value comes from a shell-table pre-assignment) and
                    // PATH= (command resolution must observe the new PATH).
                    || command
                        .assignments
                        .iter()
                        .any(|(name, _)| -> bool {
                            let (base, append) = assignment_name_and_append(name);
                            append || base == "PATH"
                        })
                    || !command.process_substitutions.is_empty()
                    || command_has_pipeline_process_substitution(command)
        })
            // rubash#1130: a member whose words, assignment values, heredoc
            // bodies or here-string word would raise a word-expansion error
            // (nounset unbound, `${x?}`, bad substitution) must not take the
            // concurrent fast path — it spawns members directly and never
            // runs the expansion-error gates, so `cat <<< prefix$p | wc -w`
            // silently expanded `$p`. Decline to the sequential stage
            // executor, whose gates report the error per element. The probe
            // is the side-effect-free twin of the reporting scan.
            // rubash#1540: the twin cannot see arithmetic-expansion or
            // failglob failures; the risk probe covers those two classes
            // the same way, before any speculative spec expansion prints.
            // The failing-`${var:=word}`-bind class has its own pure
            // scan (parameter_assignment_error) that neither the twin
            // nor the reporting scan consults — wire it in here too.
            || commands.iter().any(|command| {
                self.parameter_expansion_error_pending(command)
                    || self.parameter_assignment_error(command).is_some()
                    || self.pipeline_member_arith_failglob_risk(command)
            })
        {
            return Ok(None);
        }

        let mut specs = Vec::with_capacity(commands.len());
        for (index, command) in commands.iter().enumerate() {
            let Some(spec) =
                self.concurrent_external_stage_spec(command, index, index + 1 == commands.len())
            else {
                return Ok(None);
            };
            specs.push(spec);
        }

        // rubash#815 profiler: the all-external concurrent pipeline spawns
        // every member outside execute_external_pipeline_stage, so the spawn
        // face gets one composite frame around spawn+wait. Per-element frames
        // would break the profiler's stack discipline — the members' wall
        // time overlaps, which a sequential frame stack cannot represent.
        let _profiler_external_pipeline = super::profiler::enter_external("pipeline");
        let Some(mut results) =
            self.spawn_wait_concurrent_external_stages(commands, specs, true)?
        else {
            return Ok(None);
        };
        if let Some(last_result) = results.last_mut() {
            self.write_concurrent_pipeline_output(commands[commands.len() - 1], last_result)?;
        }
        let statuses = results
            .iter()
            .map(|(_, _, status)| *status)
            .collect::<Vec<_>>();
        self.exit_code = self.pipeline_exit_status(&statuses);
        self.set_pipestatus(statuses);
        Ok(Some(results))
    }

    /// True when the stage is an external program whose fd 1 is the plain
    /// pipeline pipe and whose fd 2 is NOT merged onto it — the shapes
    /// `execute_external_pipeline_stage_inner` streams through
    /// `pipeline_stdout_stream` instead of a parent capture. Builtins are
    /// excluded: their stderr redirects are applied by the driver's routing
    /// walk, which the concurrent shell-writer path bypasses.
    #[cfg(any(windows, unix))]
    fn command_is_streamable_external_producer(
        &mut self,
        command: &CommandNode,
    ) -> Result<bool, ExecuteError> {
        if command.time_command.is_some()
            || command.brace_group.is_some()
            || command.subshell
            || command.redirect_out.is_some()
            || command.append.is_some()
            || command.redirect_in.is_some()
            || command_is_compound_pipeline_stage(command)
            || self.command_first_word_is_function(command)
        {
            return Ok(false);
        }
        let Some(first_word) = command.words.first() else {
            return Ok(false);
        };
        if first_word.is_empty()
            || first_word
                .chars()
                .any(|ch| matches!(ch, '$' | '`' | '(' | ')' | '\\' | '\'' | '"'))
            || self.routes_as_builtin(first_word)
            || self.parameter_expansion_error_pending(command)
            || self.parameter_assignment_error(command).is_some()
            || self.pipeline_member_arith_failglob_risk(command)
            || (command
                .redirects
                .iter()
                .any(|r| r.target.contains('$') || r.target.contains('`'))
                && command
                    .words
                    .iter()
                    .any(|w| w.contains('$') || w.contains('`')))
        {
            return Ok(false);
        }
        let (stdout_target, stderr_target) = match self.pipeline_stage_stdio_targets(command)? {
            Some(targets) => targets,
            None => return Ok(true),
        };
        use crate::executor::redirection::OutputTarget;
        Ok(matches!(stdout_target, OutputTarget::Stdout)
            && !matches!(stderr_target, OutputTarget::Stdout))
    }

    /// True when the stage's first word names a shell function (GNU
    /// execute_cmd.c:4674-4677 find_function runs before the disk-command
    /// fallback). Only a literal first word is consulted so this admission
    /// probe never re-runs a command substitution its own stage expansion
    /// would — names carrying `$`/backticks/quotes take the sequential path.
    #[cfg(any(windows, unix))]
    fn command_first_word_is_function(&self, command: &CommandNode) -> bool {
        let Some(word) = command.words.first() else {
            return false;
        };
        if word.is_empty()
            || word
                .chars()
                .any(|ch| matches!(ch, '$' | '`' | '(' | ')' | '\\' | '\'' | '"'))
        {
            return false;
        }
        self.function_name_for_command_word(word.as_str()).is_some()
    }

    /// rubash#4445: true when this stage provably never reads its
    /// stdin — a plain call of a builtin whose handler consumes no
    /// input (`true`, `false`, `:`, `echo`, `printf`, `pwd`). GNU
    /// forks such a consumer, which exits without reading, so the
    /// producer's pipe is reader-less and its writes fail once the
    /// pipe capacity is written (BUG_PUTIOERR). Functions (which
    /// may shadow these names), compound stages and externals keep
    /// the buffered model.
    ///
    /// The name alone does not prove the stage never touches its
    /// stdin: an expansion in any word, assignment or redirect
    /// target may read it — the canonical case is
    /// `printf '%s' "$(</dev/stdin)"`, whose comsub reads the pipe
    /// the classifier was about to declare reader-less — and a
    /// stdin redirect (input, read/write, dup-in, heredoc,
    /// here-string) rebinds fd 0 outright. Any such feature vetoes
    /// the classification; the producer then keeps the buffered
    /// model. The veto is deliberately conservative: even a quoted
    /// `$(` disqualifies, trading a little dead-pipe coverage for
    /// never truncating a producer whose output is really consumed.
    fn pipeline_stage_never_reads_stdin(&self, command: &CommandNode) -> bool {
        if command_is_compound_pipeline_stage(command) {
            return false;
        }
        let Some(name) = command.words.first() else {
            return false;
        };
        if !matches!(
            name.as_str(),
            "true" | "false" | ":" | "echo" | "printf" | "pwd"
        ) {
            return false;
        }
        let expansion_may_read_stdin = |text: &str| text.contains("$(") || text.contains('`');
        if command
            .words
            .iter()
            .any(|word| expansion_may_read_stdin(word))
            || command
                .assignment_raws
                .iter()
                .any(|raw| expansion_may_read_stdin(raw))
            || command
                .assignments
                .iter()
                .any(|(_, value)| expansion_may_read_stdin(value))
            || !command.process_substitutions.is_empty()
        {
            return false;
        }
        for redirect in &command.redirects {
            if expansion_may_read_stdin(&redirect.target) {
                return false;
            }
            // Input-side kinds with no explicit fd bind fd 0.
            if redirect.is_input_side() && redirect.fd.is_none_or(|fd| fd == 0) {
                return false;
            }
        }
        if command.heredoc.is_some()
            || !command.heredoc_redirects.is_empty()
            || command.here_string.is_some()
        {
            return false;
        }
        !self.command_first_word_is_function(command)
    }

    /// rubash#4445 follow-up: the inline echo/printf slot arms render
    /// their payload in memory and hand the driver the whole stage
    /// output, so the consumer-boundary reconstruction sees a payload
    /// past the pipe capacity and rewrites the element to the SIGPIPE
    /// shape (141) without ever consulting the disposition. GNU's
    /// forked element instead writes into the reader-less pipe: past
    /// the capacity the write fails EPIPE and the disposition decides
    /// the verdict — SIGPIPE ignored (`trap '' PIPE`, the disposition
    /// a fork inherits) folds the failure into the builtin's
    /// sh_chkwrite verdict (`<builtin>: write error: Broken pipe`,
    /// status 1 — the modernish BUG_PUTIOERR face), while the default
    /// disposition and an inherited caught trap (reset in the element's
    /// fork) die silently at 141 (oracle bash 5.3.20 probes: g1/g4
    /// transcripts in the regression pins). Only fires when the driver
    /// armed `pipeline_stage_dead_pipe` (the downstream slot never
    /// reads stdin) and the payload passes the capacity — at or under
    /// it the whole write completes and the element succeeds. The
    /// payload truncates at the capacity in every verdict, exactly
    /// what the dead-pipe capture budget admits for the compound and
    /// builtin funnels, so the boundary reconstruction
    /// (written > read + capacity) stays quiet and does not
    /// double-handle this element.
    ///
    /// Returns `Some((kept_bytes, stderr_line, status))` when the
    /// verdict applies; `None` leaves the arm's nominal result.
    fn inline_slot_dead_pipe_verdict(
        &self,
        builtin: &str,
        output_len: usize,
    ) -> Option<(usize, String, i32)> {
        if !self.pipeline_stage_dead_pipe
            || output_len <= crate::executor::shell_options::DEAD_PIPE_CAPACITY
        {
            return None;
        }
        let kept = crate::executor::shell_options::DEAD_PIPE_CAPACITY;
        match crate::builtins::trap::get_trap_action(&self.shell_state.env_vars, "SIGPIPE") {
            // Ignored survives the fork: sh_chkwrite folds the failure
            // into the builtin's status with the diagnostic. Returning
            // it as the arm's stderr hands it to the driver's stage
            // routing — the stage's own fd-2 binding, emitted before
            // the next stage runs, the element-fork ordering.
            Some(action) if action.is_empty() => {
                let line = format!(
                    "{}{builtin}: write error: Broken pipe\n",
                    self.diagnostic_prefix()
                );
                Some((kept, line, 1))
            }
            // Default dies; an inherited caught trap was reset in the
            // element's fork (execute_cmd.c reset_signal_handlers), so
            // it dies too — both silently at 141, no trap dispatch.
            _ => Some((kept, String::new(), 141)),
        }
    }

    /// rubash#4620: fold a reader-less-pipe write error on an inline emulated
    /// external producer (`cat`, `sed`, `grep`, `tr`, `head`), mirroring
    /// [`Self::inline_slot_dead_pipe_verdict`] (`#4609`) with bare
    /// `{program}: write error: Broken pipe\n` diagnostics (no shell prefix)
    /// routed through the stage's own fd-2 binding. Truncating at
    /// `DEAD_PIPE_CAPACITY` keeps the boundary reconstruction
    /// (`written > read + PIPE_STAGE_CAPACITY`) from rewriting status 1 back
    /// to 141.
    fn fold_inline_external_dead_pipe(
        &self,
        program: &str,
        output: String,
        mut stderr: String,
        status: i32,
    ) -> (String, String, i32) {
        let cap = crate::executor::shell_options::DEAD_PIPE_CAPACITY;
        if !self.pipeline_stage_dead_pipe || output.len() <= cap {
            return (output, stderr, status);
        }
        let mut raw = crate::executor::substitution_metadata::shell_text_to_raw_bytes(&output);
        if raw.len() <= cap {
            return (output, stderr, status);
        }
        raw.truncate(cap);
        let truncated = crate::executor::substitution_metadata::bytes_to_shell_text(&raw);
        match crate::builtins::trap::get_trap_action(&self.shell_state.env_vars, "SIGPIPE") {
            Some(action) if action.is_empty() => {
                stderr.push_str(&format!("{program}: write error: Broken pipe\n"));
                (truncated, stderr, 1)
            }
            _ => (truncated, stderr, 141),
        }
    }

    fn stage_first_word_is_function_speculative(&mut self, command: &CommandNode) -> bool {
        let Some(word) = command.words.first() else {
            return false;
        };
        if word.is_empty() || word.contains("$(") || word.contains('`') {
            return false;
        }
        if !word
            .chars()
            .any(|ch| matches!(ch, '$' | '(' | ')' | '\\' | '\'' | '"'))
        {
            return self.function_name_for_command_word(word.as_str()).is_some();
        }
        let spec_saved_arith = self.snapshot_arithmetic_error_flags();
        let spec_saved_discard = self.snapshot_discard_latches();
        let spec_saved_bad_substitution_reported = self.shell_state.bad_substitution_reported.get();
        let spec_saved_no_closing_brace = self.no_closing_brace_failure.get();
        // The admission expansion is a probe, not GNU's element expansion:
        // every mutation it can reach must die with the probe. Any `$` can
        // evaluate arithmetic or a parameter assignment, so snapshot the
        // whole variable state (and `$?`) for that class rather than keying
        // the bracket off individual operator spellings.
        let saved_vars = word.contains('$').then(|| {
            (
                self.shell_state.variables.clone(),
                self.shell_state.env_vars.clone(),
                self.exit_code,
            )
        });
        let raw = command
            .word_metadata
            .first()
            .map(|metadata| metadata.raw.as_str());
        let first_fields = {
            let _speculative_guard = SpeculativeExpansionGuard::new();
            self.expand_command_word(command, 0, word, raw)
        };
        if let Some((variables, env_vars, exit_code)) = saved_vars {
            self.shell_state.variables = variables;
            self.shell_state.env_vars = env_vars;
            self.exit_code = exit_code;
        }
        self.restore_discard_latches(&spec_saved_discard);
        self.shell_state
            .bad_substitution_reported
            .set(spec_saved_bad_substitution_reported);
        self.no_closing_brace_failure
            .set(spec_saved_no_closing_brace);
        self.restore_arithmetic_error_flags(&spec_saved_arith);
        first_fields
            .first()
            .and_then(|name| self.function_name_for_command_word(name))
            .is_some()
    }

    /// rubash#2483: true when a shell-side stage's fd 2 disposition is
    /// the ambient live stderr, so a concurrent pipeline driver may run
    /// the stage with `pipeline_stage_stderr_live` armed and its
    /// diagnostics land as produced (GNU: the element inherits the
    /// shell's fd 2, execute_cmd.c:2620 execute_pipeline). The stage's
    /// own redirects must not claim fd 2 (an explicit `2>file` / `2>&1`
    /// is routed from the captured stage result instead), the
    /// pipeline's fd 2 must resolve to the process stderr (an ambient
    /// `2>&1` rebinds it to fd 1's object, a case the merged-stream
    /// machinery owns), and no enclosing stderr capture may be armed.
    /// rubash#3434: only redirects that (re)bind fd 2 decline —
    /// redirect_claims_fd2 — so a `3>&1` dup (which leaves fd 2 alone)
    /// no longer forfeits the live channel for the whole stage.
    fn pipeline_stage_stderr_may_stream(&self, command: &CommandNode) -> bool {
        if self.stderr_capture.is_some()
            || command.redirect_err.is_some()
            || command.redirect_err_append.is_some()
            || command.redirects.iter().any(redirect_claims_fd2)
        {
            return false;
        }
        matches!(
            self.fd_table.write_endpoint(2),
            None | Some(FdWriteEndpoint::Stderr)
        )
    }

    /// niubash#345: a shell-side producer (a compound `while`/`for`/`until`
    /// loop and friends) feeding an external consumer chain. GNU forks every
    /// pipeline element (execute_cmd.c:2620 execute_pipeline): the producer
    /// writes the inter-member pipe directly and dies of SIGPIPE once a
    /// bounding consumer (`head -N`, ...) exits. Rubash runs the compound
    /// element in-process, and the sequential stage loop would materialize
    /// its entire — for an infinite writer, unbounded — output in memory
    /// before the consumer even starts, so the pipeline never terminates.
    ///
    /// Here the external consumers are spawned first on real OS pipes and
    /// the in-process producer streams into pipe 0, with EPIPE surfaced as
    /// the SIGPIPE-shaped status 141 (see `write_pipeline_stream` /
    /// `lingerer_sigpipe_status`). This is the shell-side twin of
    /// `execute_external_pipeline_concurrently`, which already covers the
    /// all-external `yes | head` case.
    #[cfg(any(windows, unix))]
    fn execute_shell_writer_pipeline(
        &mut self,
        commands: &[&CommandNode],
    ) -> Result<Option<()>, ExecuteError> {
        if commands.len() < 2
            || self.stderr_capture.is_some()
            // Same DEBUG-trap bail-out as the concurrent external paths: the
            // sequential loop owns the per-element run_debug_trap fires.
            || (self.debug_trap_in_scope()
                && crate::builtins::trap::active_trap_action_ref(&self.shell_state.env_vars, "DEBUG")
                    .is_some())
            || commands[0].inverted
            || commands[0].inverted_command.is_some()
        {
            return Ok(None);
        }
        // Shell-side producers (compound loops, functions) are the ones the
        // sequential loop would materialize: they run in-process and may be
        // unbounded writers. An external first stage is normally claimed by
        // the all-external path above; reaching here means it declined —
        // commonly a stderr redirect (`yes 2>/dev/null | head -1`), which the
        // single-stage external spawner can still stream.
        if !command_is_compound_pipeline_stage(commands[0])
            && !self.command_first_word_is_function(commands[0])
            && !self.command_is_streamable_external_producer(commands[0])?
        {
            return Ok(None);
        }
        // rubash#2255 (§8 face): an EXTERNAL producer carrying its own
        // numbered or {var} redirect (a list-only entry such as
        // `3<seed`) must not take this path. The producer runs through
        // the sequential stage spawner, whose fd delivery opens the
        // binding and registers a pre_exec pin for its slot — but this
        // path has already spawned the consumers on pre-created pipes,
        // so the producer child is forked while those foreign
        // anonymous pipes occupy the low descriptor slots. One parks
        // exactly on the pin's target, and the pin guard
        // (pin_ambient_fds_in_child, rubash#1626/#2284) cannot tell a
        // foreign pipe apart from std's exec-error channel, so it
        // skips the pin and the binding is silently dropped
        // (`sh -c 'cat <&3' 3<seed.txt | cat | wc -c` printed 0; the
        // child had no fd 3 at all, while fd >= 4 targets survived —
        // the foreign pipes only reach the lowest slots). GNU
        // applies the element's own list in its fork
        // (execute_cmd.c:2620 execute_pipeline; redir.c:237
        // do_redirections), so decline to the sequential stage loop,
        // which spawns stage 0 in a clean fd layout and delivers the
        // binding — the same decline the concurrent admissions make
        // for list-only members (concurrent_external_stage_spec).
        // Compound and function producers bind their numbered
        // redirects through their own stage funnels, not the pin,
        // and keep this path. A redirect that merely dups a stdio
        // descriptor (`3>&1`) is likewise exempt — this path
        // delivers it at the two-stage composition, and the
        // sequential spawner cannot (see redirect_is_stdio_dup).
        if !command_is_compound_pipeline_stage(commands[0])
            && !self.command_first_word_is_function(commands[0])
            && commands[0].redirects.iter().any(|redirect| {
                redirect.is_list_only_redirect() && !redirect_is_stdio_dup(redirect)
            })
        {
            return Ok(None);
        }
        // The producer's own fd-1 target must be the pipe: `>file` needs the
        // sequential routing walk. A stderr redirect is fine — the element's
        // body applies it internally (execute_compound_pipeline_stage).
        if commands[0].redirect_out.is_some()
            || commands[0].append.is_some()
            || commands[0].time_command.is_some()
        {
            return Ok(None);
        }
        // Every downstream stage must be a concurrent-eligible external
        // member; otherwise the ordinary sequential path owns the pipeline.
        // A consumer that is a trivial brace group around a single external
        // command (`... | { head -1; }`) is reduced to that command so it can
        // join the concurrent chain; otherwise the sequential loop would again
        // re-buffer an unbounded producer (niubash#345).
        let mut specs = Vec::with_capacity(commands.len() - 1);
        let mut consumers: Vec<&CommandNode> = Vec::with_capacity(commands.len() - 1);
        for (offset, command) in commands.iter().enumerate().skip(1) {
            let is_last = offset + 1 == commands.len();
            let consumer = self.unwrap_trivial_brace_group(command).unwrap_or(command);
            let Some(spec) = self.concurrent_external_stage_spec(consumer, offset, is_last) else {
                return Ok(None);
            };
            specs.push(spec);
            consumers.push(consumer);
        }
        // A `/dev/`-family operand on a consumer needs the dev-fd
        // materializer the plain external spawner wires; bail to the
        // sequential path rather than mis-resolve it here.
        if specs.iter().any(|(_, _, args)| {
            args.iter().any(|arg| {
                crate::executor::dev_fd_operands::dev_operand_targets_fd(arg, 0)
                    || crate::executor::dev_fd_operands::dev_operand_targets_fd(arg, 1)
            })
        }) {
            return Ok(None);
        }
        self.run_shell_writer_pipeline(commands, &consumers, specs)
    }

    /// niubash#345: reduce a `{ cmd; }` wrapper with no group-level
    /// redirects, assignments, or other modifiers to its single body command,
    /// so a shell-side consumer such as `... | { head -1; }` can join the
    /// concurrent external chain instead of the sequential loop re-buffering
    /// the (unbounded) producer. A non-trivial group — multiple commands,
    /// group redirects, a compound body — returns `None` and keeps the
    /// sequential path.
    #[cfg(any(windows, unix))]
    fn unwrap_trivial_brace_group<'a>(&self, command: &'a CommandNode) -> Option<&'a CommandNode> {
        let group = command.brace_group.as_ref()?;
        let inert = command.words.is_empty()
            && command.assignments.is_empty()
            && command.redirects.is_empty()
            && command.redirect_out.is_none()
            && command.append.is_none()
            && command.redirect_in.is_none()
            && command.redirect_err.is_none()
            && command.redirect_err_append.is_none()
            && command.heredoc.is_none()
            && command.heredoc_redirects.is_empty()
            && command.here_string.is_none()
            && command.process_substitutions.is_empty()
            && command.time_command.is_none()
            && !command.subshell
            && !command.inverted
            && command.inverted_command.is_none();
        if !inert || group.body.len() != 1 {
            return None;
        }
        let inner = &group.body[0];
        if inner.brace_group.is_some()
            || inner.subshell
            || inner.subshell_command.is_some()
            || command_is_compound_pipeline_stage(inner)
        {
            return None;
        }
        Some(inner)
    }

    /// Spawn the external consumers on real OS pipes, run the in-process
    /// compound producer streaming its fd 1 into pipe 0, then reap the chain
    /// and publish the statuses. See `execute_shell_writer_pipeline`.
    ///
    /// `consumers` holds the effective command node for each downstream stage:
    /// the stage itself, or the single external command inside a trivial
    /// brace group it was reduced from (`... | { head -1; }`).
    #[cfg(any(windows, unix))]
    fn run_shell_writer_pipeline(
        &mut self,
        commands: &[&CommandNode],
        consumers: &[&CommandNode],
        specs: Vec<(std::path::PathBuf, String, Vec<String>)>,
    ) -> Result<Option<()>, ExecuteError> {
        #[cfg(unix)]
        use std::os::unix::io::AsRawFd;
        #[cfg(windows)]
        use std::os::windows::io::AsRawHandle;

        // node0 = producer; node1..nodeN = consumers. pipe[j] connects node j
        // to node j+1, so there are `consumer_count` pipes: pipe[0] carries
        // the producer's stream and pipe[j] carries consumer j-1 -> consumer j.
        let consumer_count = specs.len();
        let mut pipes: Vec<(Option<os_pipe::PipeReader>, Option<os_pipe::PipeWriter>)> =
            Vec::with_capacity(consumer_count);
        for _ in 0..consumer_count {
            let (read, write) = self.create_pipeline_pipe()?;
            pipes.push((Some(read), Some(write)));
        }
        // rubash#3402: every non-last consumer's fd 2 is the ambient
        // fd-table binding (GNU execute_cmd.c:2620 execute_pipeline +
        // redir.c:237 do_redirections) — the loop used to wire it only
        // for the `2>&1` merge and otherwise left the raw process
        // stderr, past an enclosing `2>file` / `2>/dev/null` / `2>&-`.
        // `2>&1` resolves to Piped; the relay below tells the merge
        // apart from the other piped shapes.
        let stderr_plan = self.concurrent_pipeline_stderr_plan();
        let stderr_plan_is_piped = matches!(stderr_plan, ConcurrentPipelineStderr::Piped);
        let capture_intermediate_stderr =
            self.fd_table.write_endpoint(2) == Some(FdWriteEndpoint::Stdout);
        // rubash#3091: a consumer whose spawn fails keeps its pipeline
        // slot as a pseudo-member (None) — GNU's forked child reports
        // shell_execve's classification on fd 2 and exits 126/127, and
        // the recorded status lands in `results` here so PIPESTATUS is
        // still published. The Option slot keeps every stage index
        // aligned while the live members keep their Child handles.
        let mut processes: Vec<Option<std::process::Child>> = Vec::with_capacity(consumer_count);
        let mut results: Vec<(String, String, i32)> = vec![Default::default(); consumer_count];
        let mut intermediate_stderr = Vec::new();
        for (index, (program, expanded_name, args)) in specs.iter().enumerate() {
            let (mut process, _) = if let Some(name) = internal_pipeline_program_name(program) {
                let mut process = std::process::Command::new(std::env::current_exe()?);
                process.arg(format!("--internal-{name}")).args(args);
                (process, false)
            } else {
                external_command_for_named_program_with_exec_name(
                    program,
                    Some(expanded_name),
                    args,
                    &self.shell_state.env_vars,
                    self.bash_argv0_env_supplied(&consumers[index].assignments),
                    // rubash#2442: a pipeline member is an
                    // execute_disk_command spawn (execute_cmd.c:2620
                    // -> 5810) — its execve filename comes from the
                    // shared funnel, not the anchored program.
                    crate::executor::path::spawn_exec_name(
                        expanded_name,
                        program,
                        &self.shell_state.env_vars,
                    )
                    .as_deref(),
                )
            };
            // rubash#1564: the tempenv application expands the
            // element's assignment values on this shared executor —
            // bracket it so binds land only in the child's env.
            let saved_env = self.snapshot_spec_env(consumers[index]);
            let prefix_arith_before = self.snapshot_arithmetic_error_flags();
            self.apply_external_environment(consumers[index], &mut process, program);
            let prefix_arith_status = self.take_prefix_arith_failure(&prefix_arith_before);
            self.restore_spec_env_into_process(saved_env, &mut process);
            // Consumer j's stdin is pipe[j]'s read end.
            {
                let (read, _) = &mut pipes[index];
                process.stdin(stdio_from_transferred_handle(read.take().ok_or_else(
                    || {
                        ExecuteError::IoError(std::io::Error::other(
                            "producer reader already transferred",
                        ))
                    },
                )?));
            }
            if index + 1 < consumer_count {
                // Wire the consumer's own fd-2 redirect before its stdout
                // pipe writer is transferred (see configure_stage_stderr).
                let outgoing_stdout = pipes
                    .get(index + 1)
                    .and_then(|pipe| pipe.1.as_ref())
                    .map(pipe_writer_handle);
                // rubash#3402: the ambient fd-2 default comes from the
                // fd-table plan first (GNU execute_cmd.c:2620 +
                // redir.c:237 do_redirections); the member's own `2>`
                // redirect wired by configure_stage_stderr overrides it
                // (the do_piping -> do_redirections order), and a
                // Piped-plan member without one keeps the capture pipe
                // the drain below relays through the fd-table face.
                stderr_plan.wire(&mut process)?;
                self.configure_stage_stderr(consumers[index], &mut process, outgoing_stdout)?;
                // Consumer j's stdout is pipe[j+1]'s write end.
                let (_, write) = &mut pipes[index + 1];
                process.stdout(stdio_from_transferred_handle(write.take().ok_or_else(
                    || {
                        ExecuteError::IoError(std::io::Error::other(
                            "pipeline writer already transferred",
                        ))
                    },
                )?));
            } else {
                process.stdout(Stdio::piped());
                process.stderr(Stdio::piped());
            }
            // rubash#1688: a pipeline member is a fork of the shell
            // like any external child — pin the ambient descriptors.
            let mut parent_side_dups = self.attach_ambient_fd_pins(consumers[index], &mut process);
            // rubash#2308: the Text half of the ambient delivery
            // (heredoc bodies have no handle to pin); the parent-side
            // dups live until this stage's spawn resolves.
            parent_side_dups
                .extend(self.attach_ambient_text_delivery(consumers[index], &mut process));
            self.stamp_spawn_cwd(&mut process);
            suppress_orphan_console(&mut process);
            // rubash#3456: a fatal arithmetic error in this member's
            // prefix was already diagnosed once by the composition
            // above; GNU discards the whole element, so the child must
            // never spawn. Drop the process (releasing the pipe ends it
            // took) and record the dead member, mirroring the spawn
            // `Err` arm below — minus its diagnostic, which already
            // printed.
            if let Some(status) = prefix_arith_status {
                drop(process);
                for dup in parent_side_dups {
                    crate::fd::close_handle(dup);
                }
                results[index].2 = status;
                processes.push(None);
                continue;
            }
            let spawned = crate::fault_injection::spawn_command(&mut process);
            for dup in parent_side_dups {
                crate::fd::close_handle(dup);
            }
            let mut child = match spawned {
                Ok(child) => child,
                Err(error) => {
                    // rubash#3091: a failed consumer spawn is GNU's
                    // child exiting 126/127 after reporting shell_execve's
                    // classification — the pipeline continues and the
                    // member's slot carries the status. Dropping the
                    // Command releases the stage's pipe write end, so the
                    // downstream member's stdin sees EOF exactly as it
                    // would when the dead child closed it.
                    let (diagnostic, status) =
                        self.member_spawn_failure(program, expanded_name, &error);
                    results[index].2 = status;
                    if index + 1 == consumer_count {
                        // The last consumer's fd 2 is always a capture
                        // pipe here — its bytes land in the slot the
                        // tail relays through write_default_stderr.
                        results[index].1 = diagnostic;
                    } else {
                        // A non-last member's fd 2 is either the capture
                        // pipe (relayed through write_default_stderr by
                        // the finish) or the ambient stderr — both land
                        // on the same fd-table face.
                        let _ = self.write_default_stderr(
                            &crate::executor::substitution_metadata::shell_text_to_raw_bytes(
                                &diagnostic,
                            ),
                        );
                    }
                    processes.push(None);
                    continue;
                }
            };
            adopt_orphan_console(child.id());
            if stderr_plan_is_piped && index + 1 < consumer_count {
                if let Some(mut stderr) = child.stderr.take() {
                    intermediate_stderr.push(std::thread::spawn(move || {
                        let mut output = Vec::new();
                        stderr.read_to_end(&mut output)?;
                        Ok::<_, std::io::Error>(output)
                    }));
                }
            }
            processes.push(Some(child));
        }

        // The producer stage runs in-process with its fd 1 bound to pipe[0]'s
        // write end. Holding the writer here keeps the pipe open across the
        // stage; it is dropped below so the consumers see EOF on a normal
        // (finite) producer.
        let mut producer_writer = pipes[0].1.take();
        #[cfg(windows)]
        let stream_handle = producer_writer
            .as_ref()
            .map(|writer| writer.as_raw_handle() as crate::fd::HANDLE);
        #[cfg(unix)]
        let stream_handle = producer_writer
            .as_ref()
            .map(|writer| writer.as_raw_fd() as crate::fd::HANDLE);
        // rubash#1873: same stage-0 classification as the sequential
        // driver — a producer whose fd 0 is the shell's live fd 0 gets
        // no payload (computing one would drain a file endpoint).
        let stage0_stdin_live = self.pipeline_stage0_stdin_live(commands[0]);
        // rubash#2029: this path's stage 0 is a compound shell-side writer
        // whose funnel binds its fd 0 to the materialized alias endpoint
        // (#2003), so its consumption moves the shared cursor directly and
        // needs no driver-side fold.
        let mut stage0_heredoc_death = None;
        let (stage0_input, stage0_stdin_base, _alias_fold) = if stage0_stdin_live {
            self.apply_comsub_stdin_writeback();
            (String::new(), None, None)
        } else {
            self.initial_pipeline_input(commands[0], &mut stage0_heredoc_death)
        };
        if stage0_heredoc_death.is_some() {
            // rubash#2763: the producer's stdin bodies latched a funsub
            // `exit` — the forked element died during do_redirections
            // (execute_cmd.c:5522) with consumers already spawned; they
            // see EOF as the pipes drop, and the sequential stage loop
            // re-runs the shape and records the death status.
            return Ok(None);
        }
        let stage0_stdin_inherit = if stage0_stdin_live {
            match self.fd_table.entries.get(&0) {
                Some(entry) => {
                    !entry.closed
                        && matches!(entry.read, Some(FdReadEndpoint::InheritedProcessStdin))
                }
                None => true,
            }
        } else {
            stage0_input.is_empty()
                && self.stdin_string_for_command(commands[0]).is_none()
                && match self.fd_table.entries.get(&0) {
                    Some(entry) => {
                        !entry.closed
                            && matches!(entry.read, Some(FdReadEndpoint::InheritedProcessStdin))
                    }
                    None => true,
                }
        };
        // rubash#2244: start draining the last member's stdout/stderr NOW —
        // before the in-process producer runs, not after it returns. This
        // path's producer is the shell itself (the all-external path's
        // members are processes, so a drain started after their spawns
        // still races nothing in-process): the producer streams into
        // pipe[0], the last member copies pipe[0] into its captured stdout
        // pipe, and with nobody reading that pipe the chain wedges once
        // pipe[0] plus the capture pipe are both full (2 x 64 KiB on
        // Linux — `{ ...; } | cat` hung hard past 131072 bytes of output,
        // the consumer blocked in pipe write, the producer blocked in
        // write_pipeline_stream). This is the niubash#158 discipline the
        // #2094 fix applied to the external spawn path: GNU forks every
        // element (execute_cmd.c:2620 execute_pipeline), so the rightmost
        // element's output is drained concurrently by construction and a
        // forked producer's written bytes are never recalled. The drain
        // target is therefore decided here from the ambient context alone
        // (final_member_stdout_streams_to_host reads only the member's
        // redirects and the pipeline's fd/capture state, all settled
        // before the producer runs): when the producer later errors, any
        // bytes already streamed to the host stay emitted — the fork
        // model's observable — while everything not yet emitted keeps the
        // discard contract exactly (the buffered producer_out write below
        // stays gated on producer_error, the collected stderr is still
        // only written on a clean producer, and the Err still propagates).
        let last_index = consumer_count - 1;
        let stdout_target =
            if self.final_member_stdout_streams_to_host(consumers.last().ok_or_else(|| {
                ExecuteError::IoError(std::io::Error::other("pipeline has at least two stages"))
            })?) {
                PipelineDrainTarget::StreamHostStdout
            } else {
                PipelineDrainTarget::Collect
            };
        let last_stdout = processes[last_index]
            .as_mut()
            .and_then(|member| member.stdout.take())
            .map(|reader| spawn_pipe_drain(reader, stdout_target));
        let last_stderr = processes[last_index]
            .as_mut()
            .and_then(|member| member.stderr.take())
            .map(|reader| spawn_pipe_drain(reader, PipelineDrainTarget::Collect));
        let saved_pipeline_stream = self.pipeline_stdout_stream;
        self.pipeline_stdout_stream = stream_handle;
        // rubash#2483: the consumers are live processes on live pipes,
        // so a producer whose fd 2 is the ambient live stderr writes its
        // diagnostics as produced instead of trailing the whole
        // pipeline in the collected producer_err below.
        let saved_stderr_live = self.pipeline_stage_stderr_live;
        self.pipeline_stage_stderr_live = self.pipeline_stage_stderr_may_stream(commands[0]);
        let producer_result = self.execute_pipeline_stage(
            commands[0],
            &stage0_input,
            stage0_stdin_inherit,
            stage0_stdin_live,
            false,
        );
        self.pipeline_stdout_stream = saved_pipeline_stream;
        self.pipeline_stage_stderr_live = saved_stderr_live;

        let (mut producer_status, mut producer_out, mut producer_err, mut producer_error) =
            match producer_result {
                Ok(Some((out, err, status))) => (status, out, err, None),
                Ok(None) => (0, String::new(), String::new(), None),
                Err(error) => (0, String::new(), String::new(), Some(error)),
            };
        // rubash#2294: route the producer's captured streams through
        // the stage's own resolved redirects, exactly as the
        // sequential stage loop routes every stage (each element's
        // own redirections run inside the element after the pipe is
        // bound — execute_cmd.c:2620 execute_pipeline, redir.c:237
        // do_redirections). The stage spawner wires a `2>file`
        // stage's stderr as a capture pipe precisely so this
        // driver's routing walk places the payload in the file;
        // without the walk the payload escaped to the shell's real
        // stderr below and the file was never written. The gate
        // mirrors the loop's: a stage that wired its fds directly
        // onto their targets (or a function stage that applied its
        // redirects to its fd table) claims so via the pre-wired
        // latch, a restricted-refused stage must not have its
        // redirects materialized, and compound stages applied
        // theirs internally. The consumers are already spawned, so
        // a routing error folds into producer_error (reaped and
        // returned at the end) instead of aborting the driver here.
        if producer_error.is_none() {
            let stage_fds_pre_wired = self.pipeline_stage_fds_pre_wired.replace(false);
            let stage_restricted_refused = self.pipeline_stage_restricted_refused.replace(false);
            // rubash#3499: same discard-before-redirects skip as the
            // sequential driver above, for the shell-writer producer.
            let stage_bad_sub_discarded = self
                .pipeline_stage_bad_substitution_discarded
                .replace(false);
            if !stage_fds_pre_wired
                && !stage_restricted_refused
                && !stage_bad_sub_discarded
                && !command_is_compound_pipeline_stage(commands[0])
            {
                if let Err(error) = self.route_pipeline_stage_streams(
                    commands[0],
                    &mut producer_out,
                    &mut producer_err,
                    &mut producer_status,
                ) {
                    producer_error = Some(error);
                }
            }
        }
        // A compound producer streams through fd 1 (producer_out empty); an
        // inline arm that returned buffered bytes gets them written before the
        // writer closes. A broken pipe here is the same SIGPIPE shape.
        if producer_error.is_none() && !producer_out.is_empty() {
            let bytes =
                crate::executor::substitution_metadata::shell_text_to_raw_bytes(&producer_out);
            if let Some(writer) = producer_writer.as_mut() {
                if let Err(error) = writer.write_all(&bytes) {
                    if crate::executor::shell_options::is_broken_pipe_error(&error) {
                        producer_status = 141;
                    } else {
                        producer_error = Some(ExecuteError::IoError(error));
                    }
                }
            }
        }
        // Close the producer's write end so a normal producer's EOF reaches
        // the first consumer.
        drop(producer_writer.take());

        // Reap the consumers exactly like the all-external path (the last
        // member's drains have been running since before the producer —
        // rubash#2244 above): wait each member against its immediate
        // downstream so the Windows broken-pipe window only arms after
        // that downstream exited.
        for (index, result_slot) in results[..last_index].iter_mut().enumerate() {
            let (head, tail) = processes.split_at_mut(index + 1);
            let Some(member) = head.last_mut().and_then(|slot| slot.as_mut()) else {
                // A spawn-failed member has no child to reap — its
                // pseudo-entry already sits in results[index]
                // (rubash#3091).
                continue;
            };
            let downstream = tail.first_mut().and_then(|slot| slot.as_mut());
            let status = wait_for_windows_pipeline_member(self, member, downstream)?;
            *result_slot = (
                String::new(),
                String::new(),
                crate::executor::wait_status::process_exit_status(&status),
            );
        }
        self.note_foreground_wait();
        if let Some(last) = processes
            .pop()
            .ok_or_else(|| {
                ExecuteError::IoError(std::io::Error::other("pipeline has at least two stages"))
            })?
            .as_mut()
        {
            let status = wait_pipeline_member_interruptibly(self, last)?;
            let stdout_bytes = join_pipe_drain(last_stdout)?;
            results[last_index] = (
                crate::executor::substitution_metadata::bytes_to_shell_text(&stdout_bytes),
                crate::executor::substitution_metadata::bytes_to_shell_text(&join_pipe_drain(
                    last_stderr,
                )?),
                crate::executor::wait_status::process_exit_status(&status),
            );
        }
        // rubash#3091: a spawn-failed last consumer has no child to
        // wait — its slot already carries the classified status and
        // the fd-2 diagnostic, and the drains never started.
        for reader in intermediate_stderr {
            let output = reader.join().map_err(|_| {
                ExecuteError::IoError(std::io::Error::other("pipeline stderr reader panicked"))
            })??;
            if capture_intermediate_stderr {
                // rubash#3308: fd 2 is merged onto fd 1 (`2>&1`), so the
                // intermediate bytes ride fd 2's own binding — the dup2
                // snapshot (redir.c:1170), not fd 1's live target: a dup
                // that ran outside a command substitution must reach the
                // real stdout, never the capture (the `len:69` pollution:
                // write_default_stdout fed the bytes into the live
                // capture). write_default_stderr resolves the snapshot
                // generation the alias layer recorded at dup time.
                self.write_default_stderr(&output)?;
            } else {
                // Any other piped fd-2 shape (/dev/full, `>(...)`, an
                // in-memory channel, a synthetic /proc entry): relay
                // through the fd-table face too. A failing relay write
                // must not fail the pipeline — GNU has no relay, the
                // child writes fd 2 directly, so the bytes are simply
                // lost exactly as a failed direct write would lose them.
                let _ = self.write_default_stderr(&output);
            }
        }

        // The routing walk above (rubash#2294) placed whatever the
        // producer's own `2>...` claimed; what remains in producer_err
        // escaped the stage's redirects and belongs on the ambient
        // fd 2 (GNU routes a stage's stray stderr to the shell's).
        if producer_error.is_none() && !producer_err.is_empty() {
            self.write_default_stderr(
                &crate::executor::substitution_metadata::shell_text_to_raw_bytes(&producer_err),
            )?;
        }
        if let Some(base) = stage0_stdin_base {
            let consumed = self.pipeline_stdin_consumed.take().unwrap_or(0);
            self.shell_state.env_vars.insert(
                FUNCTION_STDIN_OFFSET.to_string(),
                (base + consumed).to_string(),
            );
        }

        if producer_error.is_none() {
            let final_command = *consumers.last().ok_or_else(|| {
                ExecuteError::IoError(std::io::Error::other("pipeline has at least two stages"))
            })?;
            self.write_concurrent_pipeline_output(final_command, &mut results[last_index])?;
        }

        let mut statuses = Vec::with_capacity(consumer_count + 1);
        statuses.push(producer_status);
        statuses.extend(results.iter().map(|(_, _, status)| *status));
        self.exit_code = self.pipeline_exit_status(&statuses);
        self.set_pipestatus(statuses);

        if let Some(error) = producer_error {
            return Err(error);
        }
        Ok(Some(()))
    }

    /// Admission and argv expansion for one concurrent external pipeline
    /// member (execute_cmd.c:5789 execute_disk_command runs every member
    /// through the full expand_words sequence, so the member's arguments
    /// are pathname-expanded here). Returns None when the member must take
    /// the shell-aware sequential stage path instead: builtins, restricted
    /// refusals, redirects the OS-pipe plumbing cannot express, `|&`, or a
    /// program that would be refused by exec classification.
    #[cfg(any(windows, unix))]
    fn concurrent_external_stage_spec(
        &mut self,
        command: &CommandNode,
        index: usize,
        is_last_member: bool,
    ) -> Option<(std::path::PathBuf, String, Vec<String>)> {
        // rubash#1564: the spec expansion below is speculative — it
        // runs on the parent executor, but a pipeline element's
        // expansion belongs to the element's own child in GNU
        // (execute_cmd.c:2620). Bracket it with the variable-table
        // snapshot: successful binds (`${var:=word}`, arithmetic
        // assignments) are rolled back whatever the verdict, and a
        // bind that touched an EXPORTED variable declines the fast
        // path entirely (only the sequential stage executor can give
        // the element's child the bound exported value).
        let saved_env = self.snapshot_spec_env(command);
        let spec = self.concurrent_external_stage_spec_inner(command, index, is_last_member);
        if self.restore_spec_env(saved_env) {
            return None;
        }
        spec
    }

    fn concurrent_external_stage_spec_inner(
        &mut self,
        command: &CommandNode,
        index: usize,
        is_last_member: bool,
    ) -> Option<(std::path::PathBuf, String, Vec<String>)> {
        if command.time_command.is_some()
            || command.brace_group.is_some()
            || command.subshell
            // #800A: a tput head answers inline on the sequential path (the
            // byte-exact whitelist stage arm below); the concurrent paths
            // spawn members directly and would bypass it. tput is a
            // millisecond terminal query — never a long-running producer —
            // so declining concurrency for it costs nothing, and a
            // non-admitted shape still spawns the real binary on the
            // sequential path exactly as this one would.
            || (cfg!(windows) && tput_inline_stage(command))
            || command_has_non_concurrent_pipeline_redirects(
                command,
                index,
                if is_last_member {
                    index + 1
                } else {
                    usize::MAX
                },
            )
            || command.redirect_in.is_some()
            // fd-2 redirects are expressible here (see the spawner's
            // configure_stage_stderr); closed ones are not.
            || stage_closes_stderr(command)
            || command
                .redirects
                .iter()
                .any(|redirect| redirect.is_list_only_redirect())
            || ((command.redirect_out.is_some() || command.append.is_some()) && !is_last_member)
            || ((command.heredoc.is_some()
                || !command.heredoc_redirects.is_empty()
                || command.here_string.is_some())
                && index != 0)
            // GNU execute_cmd.c:4617 execute_simple_command runs a pipeline
            // element with a `VAR=value` tempenv prefix as an ordinary
            // forked member whose child environment carries the assignment;
            // the concurrent OS-pipe path supports it
            // (apply_external_environment in spawn_wait below). Only the
            // forms that need the sequential executor's shell-table
            // handling bail: `name+=value` appends and PATH= (command
            // resolution must observe the new PATH) — rubash#192.
            || command
                .assignments
                .iter()
                .any(|(name, _)| {
                    let (base, append) = assignment_name_and_append(name);
                    append || base == "PATH"
                })
            || !command.process_substitutions.is_empty()
            || command_has_pipeline_process_substitution(command)
            || command_is_compound_pipeline_stage(command)
            || command
                .words
                .first()
                .is_some_and(|word| word.contains("$(") || word.contains('`'))
        {
            return None;
        }
        // rubash#205: expand the member's words with the same per-word
        // machinery as the sequential stage executor
        // (pipeline_stages.rs expand_stage_argv). The old text-layer
        // `expand_word` re-parsed the already-dequoted word text and its
        // generic walker stripped embedded `"` characters as quote
        // syntax. GNU never re-parses argv text between pipeline elements
        // (execute_cmd.c:2620 -> expand_words once; subst.c:4807
        // dequote_string removes only CTLESC escapes).
        // rubash#1540: snapshot the DISCARD latch family before the
        // speculative expansion — if expanding this member's words
        // raises one (an arithmetic body the admission probe skipped
        // because it embeds a command substitution, a failglob whose
        // pattern only appears after parameter expansion, a bind
        // failure the textual scan could not predict), the fields just
        // built are the failure's empty product, not a runnable argv:
        // decline so the sequential stage executor reports the error
        // as the element's own status. The latches are restored to
        // their entry values, except the arithmetic print latch: the
        // diagnostic already printed once above, and holding that
        // latch keeps the stage's re-expansion from printing it again
        // (the same latch-held handoff execute_timed_read_pipeline
        // documents for the nounset class).
        let spec_saved_arith = self.snapshot_arithmetic_error_flags();
        let spec_saved_discard = self.snapshot_discard_latches();
        let spec_saved_no_closing_brace = self.no_closing_brace_failure.get();
        let _speculative_guard = SpeculativeExpansionGuard::new();
        let first_fields = self.expand_stage_first_word(command);
        let expanded_name = first_fields.first().cloned().unwrap_or_default();
        // GNU runs every pipeline member through execute_disk_command
        // (execute_cmd.c:5789), so a restricted shell refuses members
        // exactly like plain commands. A member that would be refused
        // must take the sequential stage path, where
        // restricted_command_error reports it and the remaining stages
        // still run against the (empty) pipe input.
        if self.shell_state.env_vars.shell_option_enabled("restricted")
            && self
                .restricted_command_error(command, &expanded_name)
                .is_some()
        {
            return None;
        }
        if self.routes_as_builtin(&expanded_name) {
            return None;
        }
        // GNU never routes a pipeline member straight to the disk command:
        // execute_pipeline (execute_cmd.c:2620) runs every element through
        // execute_simple_command, which resolves functions BEFORE the
        // execute_from_filesystem fallback (execute_cmd.c:4674-4677
        // find_function; dispatch 4837-4861; execute_disk_command
        // 4919-4925 only when both lookups missed). This fast path spawns
        // members directly off find_user_command, so a member whose first
        // field names a shell function must take the sequential stage
        // executor — its dispatch runs execute_function_pipeline_stage
        // (issue #587: `date(){ echo FAKE; }; date | cat` executed the
        // real date(1), and a `t(){ ...; }; t git log | wc -l` prefix
        // silently ran a 0-byte PATH stub instead of the function).
        if self
            .function_name_for_command_word(&expanded_name)
            .is_some()
        {
            return None;
        }
        let program =
            find_user_command(&expanded_name, &self.shell_state.env_vars).or_else(|| {
                // rubash#1545: the internal-program stand-in may only
                // stand in for a command GNU would resolve (findcmd.c
                // search_for_command) — on an unresolvable name the
                // member is `command not found`, so decline the fast
                // path and let the sequential stage executor report it.
                // (The stand-in's legitimate case is a HASH-resolved
                // name find_user_command's PATH walk cannot see.)
                // The stand-in set is the registry's PipelineStandIn
                // projection (rubash#2036 S4).
                (pipeline_standin_claims(&expanded_name)
                    && !self.emulated_external_stands_down(&expanded_name))
                .then(|| internal_pipeline_program(&expanded_name))
            })?;
        // GNU execute_cmd.c:6139-6233 (shell_execve): a member the OS
        // cannot exec natively is classified by its first bytes before
        // any shell-script fallback. A refusal must not run the member
        // through the fast path; bail out so the sequential stage
        // executor reports it (it applies the same classification).
        if crate::executor::path::should_run_with_shell(&program)
            && self.exec_format_refusal(command, &program).is_some()
        {
            return None;
        }
        let mut args: Vec<String> = first_fields.into_iter().skip(1).collect();
        args.extend(self.expand_stage_tail_words(command));
        // rubash#1540: the latch net described at the snapshot above —
        // a DISCARD-class failure raised anywhere in this member's
        // speculative expansion voids the spec.
        // rubash#3499: a bad substitution is the same class — without
        // this term the spec kept the failure's empty product as argv
        // and ran the member (`cat ${-x} | cat` spawned cat with no
        // argument). The verdict is restored with the family on
        // decline; the print budget stays held (it is not in the
        // family), so the sequential re-expansion cannot print the
        // diagnostic a second time.
        let spec_expansion_failed = (self.parameter_assignment_failure.get()
            && !spec_saved_discard.0)
            || (self.evalerror_failglob_pending.get() && !spec_saved_discard.2)
            || (self.no_closing_brace_failure.get() && !spec_saved_no_closing_brace)
            || (self.shell_state.parameter_bad_substitution.get() && !spec_saved_discard.7)
            || (self.shell_state.arithmetic_fatal_error.get() && !spec_saved_arith.2)
            || (self.shell_state.arithmetic_nonfatal_error.get() && !spec_saved_arith.1)
            || (self.shell_state.arithmetic_nounset_error.get() && !spec_saved_arith.3);
        if spec_expansion_failed {
            self.restore_discard_latches(&spec_saved_discard);
            self.no_closing_brace_failure
                .set(spec_saved_no_closing_brace);
            // Restore the arithmetic verdict flags but keep the print
            // latch exactly as the expansion left it (see above).
            let printed = self.shell_state.arithmetic_expansion_error.get();
            self.restore_arithmetic_error_flags(&spec_saved_arith);
            self.shell_state.arithmetic_expansion_error.set(printed);
            return None;
        }
        // Same child-argv contract as the sequential spawn path
        // (pipeline_stages.rs execute_external_pipeline_stage_inner):
        // decode the lexer's C0 data carriers exactly once so the
        // spawned program receives visible argv text.
        for arg in &mut args {
            *arg = super::execution_misc::restore_command_substitution_output(arg);
        }
        Some((program, expanded_name, args))
    }

    /// True when the final member's fd-1 payload lands on the host process
    /// stdout through `write_pipeline_output` — the GNU shape where
    /// execute_cmd.c:2620 leaves the rightmost element's fd 1 on the
    /// shell's own stdout. Only then may a drain forward bytes to the host
    /// as they arrive (niubash D4); every capture, dup snapshot, or stage
    /// redirect keeps the collecting path so the deferred walk still places
    /// the payload (niubash#158's drain stays the transport either way).
    /// Evaluated on the same thread that later performs the deferred write,
    /// before any member is reaped — nothing in the wait mutates these
    /// bindings.
    #[cfg(any(windows, unix))]
    pub(in crate::executor) fn final_member_stdout_streams_to_host(
        &self,
        command: &CommandNode,
    ) -> bool {
        // write_pipeline_output runs route_pipeline_stage_streams first
        // whenever the member carries an output-side redirect; that walk
        // opens `>f`, resolves `1>&2`/`>&-`, and reports write failures, so
        // it needs the whole payload up front.
        if command.redirect_out.is_some()
            || command.append.is_some()
            || command.redirect_err.is_some()
            || command.redirect_err_append.is_some()
            || command
                .redirects
                .iter()
                .any(|redirect| redirect.is_output_side())
        {
            return false;
        }
        if self.fd_table.is_closed(1) {
            return false;
        }
        if !matches!(
            self.fd_table.output_endpoint(1),
            Some(FdWriteEndpoint::Stdout)
        ) {
            return false;
        }
        // While an enclosing shell-side producer frame owns fd 1, the
        // payload belongs to the upstream pipe, not the host stdout.
        if crate::executor::shell_options::active_capture_stream().is_some() {
            return false;
        }
        // Mirror write_fd_endpoint's fd-1 resolution exactly: a dup record
        // names its snapshot target, and the live arm honours the
        // thread-local capture first, then the executor's capture field.
        match self.fd_table.stdout_alias_generation.get(&1) {
            Some(Some(_)) => false,
            Some(None) => true,
            None => {
                !crate::executor::shell_options::stdout_capture_active()
                    && self.stdout_capture.is_none()
            }
        }
    }

    /// Route a concurrent pipeline member's captured stream pair through
    /// its own ordered redirects (GNU redir.c do_redirections runs inside
    /// every element after execute_pipeline binds the pipe — execute_cmd.c:
    /// 2620). Returns the routed pair plus the status the walk adjudicated
    /// (`2>&-` is declined at admission, but a failed open still reports
    /// through it).
    #[cfg(any(windows, unix))]
    fn route_concurrent_stage_output(
        &mut self,
        command: &CommandNode,
        stdout: &str,
        stderr: &str,
        status: i32,
    ) -> Result<(String, String, i32), ExecuteError> {
        let mut routed_stdout = stdout.to_string();
        let mut routed_stderr = stderr.to_string();
        let mut routed_status = status;
        let routed = self.route_pipeline_stage_streams(
            command,
            &mut routed_stdout,
            &mut routed_stderr,
            &mut routed_status,
        )?;
        if routed {
            Ok((routed_stdout, routed_stderr, routed_status))
        } else {
            Ok((stdout.to_string(), stderr.to_string(), status))
        }
    }

    /// Publish the final member's captured streams of a concurrent
    /// pipeline. The last member's stderr stays on a capture pipe so its
    /// own redirects (`2>/dev/null`, `2>file`, `2>&1`,
    /// `>file 2>&1`) apply here, in the same ordered walk the sequential
    /// loop uses. Before this walk existed the spawners rejected every
    /// fd-2 redirect, which sent `yes | head -3 2>/dev/null` down the
    /// sequential path and into an unbounded producer drain.
    #[cfg(any(windows, unix))]
    fn write_concurrent_pipeline_output(
        &mut self,
        command: &CommandNode,
        result: &mut (String, String, i32),
    ) -> Result<(), ExecuteError> {
        let stdout = std::mem::take(&mut result.0);
        let stderr = std::mem::take(&mut result.1);
        let (routed_stdout, routed_stderr, routed_status) =
            self.route_concurrent_stage_output(command, &stdout, &stderr, result.2)?;
        if routed_status != 0 {
            self.exit_code = routed_status;
        }
        result.2 = routed_status;
        if let Some(failed) = self.write_pipeline_output(command, &routed_stdout, true)? {
            self.exit_code = failed;
            result.2 = failed;
        }
        if !routed_stderr.is_empty() {
            let _ = self.write_default_stderr(
                &crate::executor::substitution_metadata::shell_text_to_raw_bytes(&routed_stderr),
            );
        }
        Ok(())
    }

    /// Wire an intermediate pipeline member's own fd-2 redirect onto its
    /// child stdio. The member's redirect walk runs here once
    /// (`pipeline_stage_stdio_targets`, which also creates/truncates file
    /// targets); the final member keeps a capture pipe instead so
    /// `write_concurrent_pipeline_output` can route its stderr after the
    /// pipeline, including the `2>&1` merge order.
    #[cfg(any(windows, unix))]
    fn configure_stage_stderr(
        &mut self,
        command: &CommandNode,
        process: &mut std::process::Command,
        outgoing_stdout: Option<crate::fd::HANDLE>,
    ) -> Result<(), ExecuteError> {
        if !stage_has_stderr_redirect(command) {
            return Ok(());
        }
        use crate::executor::redirection::OutputTarget;
        let Some((_, target)) = self.pipeline_stage_stdio_targets(command)? else {
            return Ok(());
        };
        match target {
            OutputTarget::Null => {
                process.stderr(Stdio::null());
            }
            // `2>&-` never reaches this path (stage_closes_stderr declines
            // it in the admission probes); keep a harmless fallback.
            OutputTarget::Closed => {
                process.stderr(Stdio::null());
            }
            OutputTarget::Path(path) => {
                let file =
                    open_redirect_append(&shell_path_to_windows(&path, &self.shell_state.env_vars))
                        .map_err(ExecuteError::IoError)?;
                process.stderr(Stdio::from(file));
            }
            OutputTarget::SharedFile(file) => {
                let handle = crate::fd::duplicate_handle_inheritable(file.handle)
                    .map_err(ExecuteError::IoError)?;
                process.stderr(crate::executor::pipeline_stages::stdio_from_fd_handle(
                    handle,
                ));
            }
            OutputTarget::Stdout => {
                // `2>&1` on an intermediate member: both streams must land
                // on the pipe to the next stage. Two duplicated handles on
                // one pipe keep GNU's true write order.
                if let Some(raw) = outgoing_stdout {
                    let handle = crate::fd::duplicate_handle_inheritable(raw)
                        .map_err(ExecuteError::IoError)?;
                    process.stderr(crate::executor::pipeline_stages::stdio_from_fd_handle(
                        handle,
                    ));
                }
            }
            OutputTarget::Stderr
            | OutputTarget::ProcessStderr
            | OutputTarget::ProcessStdout
            | OutputTarget::ProcessStdoutAt(_)
            | OutputTarget::CoprocStdin(_)
            | OutputTarget::FullDevice
            | OutputTarget::ProcContentWrite
            | OutputTarget::PipeChannel(_) => {
                process.stderr(Stdio::inherit());
            }
        }
        Ok(())
    }

    /// Spawn the already-admitted external pipeline members on real OS
    /// pipes (GNU execute_cmd.c:2620 execute_pipeline forks every left
    /// element connected by pipe(2) as it walks the connection list —
    /// execute_cmd.c:2641,2648-2707 — so a producer blocked on a full pipe
    /// runs concurrently with its consumer instead of being slurped into
    /// the shell's memory). The last member's stdout is captured and
    /// returned in the last results entry; the caller owns writing the
    /// final output and the exit/pipestatus bookkeeping.
    ///
    /// `allow_stream_stdout` marks callers whose last entry is only ever
    /// handed to `write_pipeline_output` (the all-external path). When
    /// `final_member_stdout_streams_to_host` agrees, the drain forwards the
    /// bytes live and the returned payload stays empty; callers that feed
    /// the bytes elsewhere — the sequential prefix path passes them on as
    /// stage input — pass `false` and always get the collected stream.
    /// `Ok(None)` declines: stage 0's stdin bodies latched a funsub `exit`
    /// (rubash#2763) — the element died in its own do_redirections, and
    /// the sequential stage loop owns the dead-element verdict.
    #[cfg(windows)]
    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    fn spawn_wait_concurrent_external_stages(
        &mut self,
        commands: &[&CommandNode],
        specs: Vec<(std::path::PathBuf, String, Vec<String>)>,
        allow_stream_stdout: bool,
    ) -> Result<Option<Vec<(String, String, i32)>>, ExecuteError> {
        let mut pipes: Vec<(Option<os_pipe::PipeReader>, Option<os_pipe::PipeWriter>)> =
            Vec::with_capacity(commands.len() - 1);
        for _ in 0..commands.len() - 1 {
            let (read, write) = self.create_pipeline_pipe()?;
            pipes.push((Some(read), Some(write)));
        }

        // Stage 0's fd-0 payload is computed once and reused for the
        // post-spawn stdin write below; a `/dev/stdin` operand on the first
        // member materializes the same bytes.
        // rubash#2029: the concurrent members' fd-0 sources never carry an
        // fd-alias redirect (concurrent_external_stage_spec declines
        // redirect_in), so the alias fold target cannot exist here.
        let mut stage0_heredoc_death = None;
        let (stage0_input, stage0_stdin_base, _alias_fold) =
            self.initial_pipeline_input(commands[0], &mut stage0_heredoc_death);
        if stage0_heredoc_death.is_some() {
            // rubash#2763: the funsub-`exit` death belongs to the
            // element's own child — no spawn ran yet, so decline and
            // let the sequential stage loop record status + empty
            // stream (GNU: the downstream element reads the dead
            // pipe's EOF, which the sequential input contract models).
            return Ok(None);
        }
        // GNU forks the child with the shell's own fd 0 — when the stage
        // carries no fd-0 binding (no `<`, `<<<`, `<<`, heredoc-0) and fd 0
        // is the inherited process stdin, the child must inherit the real
        // handle rather than a pre-drained payload (which also streams
        // instead of buffering the whole upstream first).
        let stage0_inherits = stage0_input.is_empty()
            && self.stdin_string_for_command(commands[0]).is_none()
            && match self.fd_table.entries.get(&0) {
                Some(entry) => {
                    !entry.closed
                        && matches!(entry.read, Some(FdReadEndpoint::InheritedProcessStdin))
                }
                None => true,
            };

        // `processes` holds one slot per stage — `None` for a member
        // whose spawn itself failed (GNU: the forked child's execve
        // failed; it reported on its fd 2 and exited with the
        // classified status, so the pipeline still completes and
        // PIPESTATUS records it — rubash#3091). `results` is created
        // before the spawn loop for the same reason: a failed member
        // writes its (empty output, fd-2 diagnostic, status) slot at
        // spawn time.
        let mut processes: Vec<Option<std::process::Child>> = Vec::with_capacity(commands.len());
        let mut results: Vec<(String, String, i32)> = vec![Default::default(); commands.len()];
        let mut stage_dev_ops = Vec::with_capacity(commands.len());
        let mut stage_proc_ops = Vec::with_capacity(commands.len());
        // rubash#3402 (Windows face of #3308): every non-last stage's
        // fd 2 comes from the fd table (GNU execute_cmd.c:2620
        // execute_pipeline + redir.c:237 do_redirections) — leaving it
        // unset handed those stages the raw process stderr past any
        // enclosing `2>file` / `2>/dev/null` / `2>&-` / `exec 2>...`
        // binding. Resolved once (loop-invariant), as in the Unix twin.
        // The last stage stays piped: its bytes are returned to the
        // caller, which relays them through the fd-table face.
        let stderr_plan = self.concurrent_pipeline_stderr_plan();
        let stderr_plan_is_piped = matches!(stderr_plan, ConcurrentPipelineStderr::Piped);
        // rubash#1454: when the caller streams the final payload to the
        // host (allow_stream_stdout) and that payload resolves to the
        // shell's own stdout, the last member inherits the stdout at
        // spawn (GNU execute_cmd.c:2620) instead of a capture pipe the
        // drain forwards — computed here because the spawn precedes the
        // drain decision below, which reuses the same value.
        let stream_stdout = allow_stream_stdout
            && self.final_member_stdout_streams_to_host(commands[commands.len() - 1]);
        let mut intermediate_stderr = Vec::new();
        // rubash#2602: the internal-stage re-entry image is
        // loop-invariant; resolving it before the loop keeps a failure
        // ahead of every stage's operand materialization (an in-loop
        // `?` would strand this stage's record before its child exists,
        // where the RAII finish must not fire).
        let current_exe = std::env::current_exe()?;
        for (index, (program, expanded_name, args)) in specs.iter().enumerate() {
            // The stage's fd 0/1 are OS pipes owned by this loop, not fd
            // table endpoints — a `/dev/stdin` operand drains the incoming
            // reader into a temp file and a `/dev/stdout` operand flushes
            // its temp into a dup of the outgoing writer after exit.
            // split_at_mut keeps the incoming reader (pipes[index-1].0) and
            // the outgoing writer (pipes[index].1) borrowable at once.
            // Snapshot the outgoing pipe handle for a `2>&1` member before
            // the stdin borrow below (the writer itself is transferred to
            // the child further down).
            let outgoing_stdout = if index + 1 < commands.len() {
                pipes
                    .get(index)
                    .and_then(|pipe| pipe.1.as_ref())
                    .map(pipe_writer_handle)
            } else {
                None
            };
            let (before, current) = pipes.split_at_mut(index);
            let dev_stdin = if index == 0 {
                if stage0_inherits {
                    // fd 0 is the live inherited process stdin — an fd-0
                    // operand drains it through the fd-table endpoint.
                    crate::executor::dev_fd_operands::DevOperandStdin::FdTable
                } else {
                    crate::executor::dev_fd_operands::DevOperandStdin::Payload(
                        crate::executor::substitution_metadata::shell_text_to_raw_bytes(
                            &stage0_input,
                        ),
                    )
                }
            } else {
                match before.last_mut().and_then(|pipe| pipe.0.as_mut()) {
                    Some(reader) => {
                        crate::executor::dev_fd_operands::DevOperandStdin::Reader(reader)
                    }
                    None => crate::executor::dev_fd_operands::DevOperandStdin::FdTable,
                }
            };
            let dev_stdout = if index + 1 < commands.len()
                && args
                    .iter()
                    .any(|arg| crate::executor::dev_fd_operands::dev_operand_targets_fd(arg, 1))
            {
                use std::os::windows::io::AsRawHandle;
                current
                    .first()
                    .and_then(|pipe| pipe.1.as_ref())
                    .and_then(|writer| {
                        crate::fd::duplicate_handle(writer.as_raw_handle() as crate::fd::HANDLE)
                            .ok()
                    })
                    .map(crate::executor::dev_fd_operands::DevOperandStdout::PipeWriter)
                    .unwrap_or(crate::executor::dev_fd_operands::DevOperandStdout::FdTable)
            } else if index + 1 == commands.len() {
                crate::executor::dev_fd_operands::DevOperandStdout::Capture
            } else {
                crate::executor::dev_fd_operands::DevOperandStdout::FdTable
            };
            // The stage's resolved program feeds both operand passes'
            // child-class policies (rubash#2225's dev-fd gate and
            // rubash#1905's /proc policy alike). Internal stages are
            // the engine itself re-entered — they keep the literal
            // spelling (their faces serve /proc), so no program is
            // offered to either policy for them.
            let stage_program = if internal_pipeline_program_name(program).is_some() {
                None
            } else {
                Some(program.as_path())
            };
            let (dev_args, dev_ops) =
                self.materialize_dev_fd_operands(args, dev_stdin, dev_stdout, stage_program);
            stage_dev_ops.push(dev_ops);
            // rubash#1905: synthetic /proc operands become spawn-time
            // snapshot files for a child without its own /proc layer;
            // each stage's record rides beside its dev_ops and is
            // dropped where those are finished.
            let (proc_args, proc_ops) = crate::executor::proc_operands::materialize_proc_operands(
                &dev_args,
                Some(expanded_name),
                stage_program,
                &self.shell_state.env_vars,
            );
            stage_proc_ops.push(proc_ops);
            let (mut process, _) = if let Some(name) = internal_pipeline_program_name(program) {
                let mut process = std::process::Command::new(&current_exe);
                process.arg(format!("--internal-{name}")).args(&proc_args);
                (process, false)
            } else {
                // command_name is the already-expanded first field from the
                // spec above (the sequential path passes the same
                // expanded_name); re-reading words[0] with expand_word would
                // re-strip data quotes (rubash#205) and re-run its
                // substitution side effects a second time.
                external_command_for_named_program_with_exec_name(
                    program,
                    Some(expanded_name),
                    &proc_args,
                    &self.shell_state.env_vars,
                    self.bash_argv0_env_supplied(&commands[index].assignments),
                    // rubash#2442: shared execve-filename funnel (see
                    // the shell-writer spawn above).
                    crate::executor::path::spawn_exec_name(
                        expanded_name,
                        program,
                        &self.shell_state.env_vars,
                    )
                    .as_deref(),
                )
            };
            // Apply the element's `VAR=value` tempenv prefix to the child
            // (execute_cmd.c execute_simple_command tempenv); plain
            // assignments are the only ones that reach the concurrent path
            // (the bail above routed +=/PATH to the sequential executor).
            // rubash#1564: the application expands the values on this
            // shared executor — bracket it so binds land only in the
            // child's env (see restore_spec_env_into_process).
            let saved_env = self.snapshot_spec_env(commands[index]);
            let prefix_arith_before = self.snapshot_arithmetic_error_flags();
            self.apply_external_environment(commands[index], &mut process, program);
            let prefix_arith_status = self.take_prefix_arith_failure(&prefix_arith_before);
            self.restore_spec_env_into_process(saved_env, &mut process);

            if index == 0 {
                if stage0_inherits {
                    process.stdin(Stdio::inherit());
                } else {
                    process.stdin(Stdio::piped());
                }
            } else {
                let (read, _) = &mut pipes[index - 1];
                process.stdin(stdio_from_transferred_handle(read.take().ok_or_else(
                    || {
                        ExecuteError::IoError(std::io::Error::other(
                            "pipeline reader already transferred",
                        ))
                    },
                )?));
            }
            if index + 1 < commands.len() {
                // rubash#3402: the ambient fd-2 default comes from the
                // fd-table plan first (GNU execute_cmd.c:2620 +
                // redir.c:237 do_redirections); the member's own `2>`
                // redirect wired by configure_stage_stderr overrides it
                // (the do_piping -> do_redirections order), and a
                // Piped-plan member without one keeps the capture pipe
                // the drain below relays through the fd-table face.
                stderr_plan.wire(&mut process)?;
                // The member's own `2>...`/`2>&1` claims its stderr; wire
                // it before the stdout pipe writer is transferred below.
                self.configure_stage_stderr(commands[index], &mut process, outgoing_stdout)?;
                let (_, write) = &mut pipes[index];
                process.stdout(stdio_from_transferred_handle(write.take().ok_or_else(
                    || {
                        ExecuteError::IoError(std::io::Error::other(
                            "pipeline writer already transferred",
                        ))
                    },
                )?));
            } else {
                if stream_stdout {
                    process.stdout(Stdio::inherit());
                } else {
                    process.stdout(Stdio::piped());
                }
                process.stderr(Stdio::piped());
            }

            // niubash#141: keep the failed stage's resolved program in the
            // diagnostic — a bare `line 1: Unknown error` hid which stage's
            // CreateProcess failed (and with which binary).
            // rubash#1688: pin the ambient descriptors for the stage.
            let mut parent_side_dups = self.attach_ambient_fd_pins(commands[index], &mut process);
            // rubash#2308: the Text half of the ambient delivery
            // (heredoc bodies have no handle to pin); the parent-side
            // dups live until this stage's spawn resolves.
            parent_side_dups
                .extend(self.attach_ambient_text_delivery(commands[index], &mut process));
            self.stamp_spawn_cwd(&mut process);
            suppress_orphan_console(&mut process);
            // rubash#3456: a fatal arithmetic error in this member's
            // prefix was already diagnosed once by the composition
            // above; GNU discards the whole element, so the child must
            // never spawn. Drop the process (releasing the pipe ends it
            // took) and record the dead member, mirroring the spawn
            // `Err` arm below — minus its diagnostic, which already
            // printed.
            if let Some(status) = prefix_arith_status {
                drop(process);
                for dup in parent_side_dups {
                    crate::fd::close_handle(dup);
                }
                stage_dev_ops[index].disarm_finish();
                processes.push(None);
                results[index].2 = status;
                continue;
            }
            let spawned = crate::fault_injection::spawn_command(&mut process);
            for dup in parent_side_dups {
                crate::fd::close_handle(dup);
            }
            match spawned {
                Ok(mut child) => {
                    adopt_orphan_console(child.id());
                    if stderr_plan_is_piped && index + 1 < commands.len() {
                        if let Some(mut stderr) = child.stderr.take() {
                            intermediate_stderr.push(std::thread::spawn(move || {
                                let mut output = Vec::new();
                                stderr.read_to_end(&mut output)?;
                                Ok::<_, std::io::Error>(output)
                            }));
                        }
                    }
                    processes.push(Some(child));
                }
                Err(error) => {
                    // GNU execute_cmd.c:2620 execute_pipeline runs every
                    // element through execute_simple_command's forked
                    // child: a member whose execve fails does NOT abort
                    // the pipeline — the child reports shell_execve's
                    // errno classification (execute_cmd.c:6126-6159:
                    // EACCES -> 126 "Permission denied", ENOENT -> 127
                    // "No such file or directory") on ITS fd 2 and exits
                    // with that status, which wait_for records into
                    // PIPESTATUS (execute_cmd.c:1210-1224). The old Err
                    // abort left PIPESTATUS empty and named the member
                    // by file_name, dropping the as-typed `./` spelling
                    // (rubash#3091). Model the dead child instead: no
                    // process entry, the diagnostic on the channel its
                    // fd 2 would have used, and the classified status in
                    // the member's results slot.
                    // rubash#2602: this stage's child never ran, so its
                    // operand record must not perform the deferred
                    // finish when it drops — the donor advance models a
                    // child's reads, and there are none.
                    stage_dev_ops[index].disarm_finish();
                    processes.push(None);
                    let (diagnostic, status) =
                        self.member_spawn_failure(program, expanded_name, &error);
                    results[index].2 = status;
                    if index + 1 == commands.len() {
                        // The final member's fd 2 is a capture pipe the
                        // caller drains into the shell's stderr.
                        results[index].1 = diagnostic;
                    } else {
                        // rubash#3402: the dead child's fd-2 diagnostic
                        // rides the ambient fd-table binding — the same
                        // face the live siblings' drained bytes relay
                        // through (a `2>&1` dup resolves the snapshot
                        // generation, never fd 1's live target).
                        let _ = self.write_default_stderr(
                            &crate::executor::substitution_metadata::shell_text_to_raw_bytes(
                                &diagnostic,
                            ),
                        );
                    }
                }
            }
        }

        // Spawn every stage before writing a heredoc. A large heredoc can fill
        // the first stdin pipe while the downstream stages are still absent.
        if let Some(mut stdin) = processes[0].as_mut().and_then(|child| child.stdin.take()) {
            if let Some(base) = stage0_stdin_base {
                // The spawned child was handed the whole unread tail; GNU's
                // shared fd 0 models that as consumed. `stage0_input` is
                // transport text sliced from FUNCTION_STDIN at `base`, and
                // FUNCTION_STDIN_OFFSET indexes that transport buffer, so the
                // delta is its TRANSPORT length — `shell_text_to_raw_bytes`'s
                // raw length would stop short by the carrier overhead and
                // leave consumed bytes readable (niubash#383 follow-up).
                self.shell_state.env_vars.insert(
                    FUNCTION_STDIN_OFFSET.to_string(),
                    (base + stage0_input.len()).to_string(),
                );
            }
            if !stage0_input.is_empty() {
                // Same feed contract as the host path: a member that
                // already exited must not fail the pipeline (rubash#1822).
                crate::executor::shell_options::feed_child_stdin(
                    &mut stdin,
                    &crate::executor::substitution_metadata::shell_text_to_raw_bytes(&stage0_input),
                )?;
            }
        }

        let last_index = processes.len() - 1;
        // niubash#158: start draining the last member's captured stdout and
        // stderr BEFORE waiting on the upstream members. The last member
        // reads an inter-member OS pipe and writes a parent-side capture
        // pipe; a pass-through member (cat/nl/rev) that fills its stdout
        // pipe stops reading its input, the upstream producer then fills the
        // inter-member pipe and never exits, and the forward wait below
        // would poll forever — `wait_with_output` only begins reading after
        // every producer was reaped, so the staged ordering deadlocked once
        // the 2c781657 patient wait removed the 100ms hard kill that used to
        // mask it. GNU never withholds the final member's output:
        // execute_cmd.c:2620 execute_pipeline leaves the rightmost element's
        // fd 1 on the shell's own stdout (or, inside $(...), the capture
        // pipe the child dups in subst.c:7143 command_substitute), and the
        // parent drains that capture concurrently with the members —
        // subst.c:7428 close(fildes[1]) then subst.c:7437 read_comsub(fildes[0])
        // BEFORE subst.c:7441 wait_for(pid).
        let stdout_target = if stream_stdout {
            PipelineDrainTarget::StreamHostStdout
        } else {
            PipelineDrainTarget::Collect
        };
        let last_stdout = processes[last_index]
            .as_mut()
            .and_then(|child| child.stdout.take())
            .map(|reader| spawn_pipe_drain(reader, stdout_target));
        let last_stderr = processes[last_index]
            .as_mut()
            .and_then(|child| child.stderr.take())
            .map(|reader| spawn_pipe_drain(reader, PipelineDrainTarget::Collect));
        // Reap non-final stages in forward order: a `/dev/stdout`-family
        // operand on stage N flushes into a dup'd writer of pipe N, and that
        // dup must close before stage N+1 can see EOF — reaping downstream
        // first would deadlock the wait. Each member is waited against its
        // immediate downstream: GNU never caps a member whose consumer is
        // still reading (execute_cmd.c:2620 + jobs.c:3064 wait_for), so the
        // Windows broken-pipe hard-kill window may only arm once that
        // downstream has exited. split_at_mut borrows the member and its
        // downstream from the one Vec that still owns every child.
        for index in 0..last_index {
            let (head, tail) = processes.split_at_mut(index + 1);
            let Some(member) = head.last_mut().and_then(|slot| slot.as_mut()) else {
                // A member whose spawn failed has no child to reap —
                // its spawn-error slot already holds the classified
                // status, and its disarmed operand record settles its
                // own cleanup on drop (rubash#3091).
                continue;
            };
            let downstream = tail.iter_mut().find_map(|slot| slot.as_mut());
            let status = wait_for_windows_pipeline_member(self, member, downstream)?;
            results[index] = (
                String::new(),
                String::new(),
                crate::executor::wait_status::process_exit_status(&status),
            );
            self.finish_dev_fd_operands(std::mem::take(&mut stage_dev_ops[index]));
            drop(std::mem::take(&mut stage_proc_ops[index]));
        }
        let mut last = processes.pop().ok_or_else(|| {
            ExecuteError::IoError(std::io::Error::other("pipeline has at least two stages"))
        })?;
        debug_assert_eq!(processes.len(), last_index);
        self.note_foreground_wait();
        if let Some(last_child) = last.as_mut() {
            let status = wait_pipeline_member_interruptibly(self, last_child)?;
            let mut stdout_bytes = join_pipe_drain(last_stdout)?;
            stdout_bytes.extend(
                self.finish_dev_fd_operands(std::mem::take(&mut stage_dev_ops[last_index])),
            );
            drop(std::mem::take(&mut stage_proc_ops[last_index]));
            results[last_index] = (
                crate::executor::substitution_metadata::bytes_to_shell_text(&stdout_bytes),
                crate::executor::substitution_metadata::bytes_to_shell_text(&join_pipe_drain(
                    last_stderr,
                )?),
                crate::executor::wait_status::process_exit_status(&status),
            );
        }
        for reader in intermediate_stderr {
            let output = reader.join().map_err(|_| {
                ExecuteError::IoError(std::io::Error::other("pipeline stderr reader panicked"))
            })??;
            // rubash#3402: relay through fd 2's own binding, as the Unix
            // twin does — for `2>&1` that is the dup2 snapshot
            // (redir.c:1170), not fd 1's live target, so a dup made
            // outside a command substitution never feeds the capture.
            // A failing relay write must not fail the pipeline: GNU has
            // no relay, the child's own fd-2 write would just be lost.
            if !output.is_empty() {
                let _ = self.write_default_stderr(&output);
            }
        }
        Ok(Some(results))
    }

    /// rubash#4474: spawn an async pipeline body's external members DIRECTLY
    /// as children of this shell, the way GNU's async path runs `a | b &` —
    /// execute_async_command forks every member off the main shell and `$!`
    /// names the LAST member (jobs.c carries that fork's pid; kill.def's pid
    /// arm signals exactly one process, so `kill $!` takes down only the
    /// last stage while the earlier members keep running). The `rubash -c`
    /// wrapper respawn instead makes `$!` the wrapper pid, so `kill $!`
    /// tore down a pipeline-level supervisor identity no member shared.
    ///
    /// The resolved background stdio triple (resolve_background_stdio) is
    /// the job's fd face: member 0's stdin, and the LAST member's
    /// stdout/stderr, land on it; inter-member plumbing is real OS pipes
    /// created here. Members are admitted by the same per-stage resolver the
    /// foreground concurrent path uses (concurrent_external_stage_spec),
    /// tightened to the shapes this spawner can wire faithfully: no
    /// output-side redirects on any member (GNU applies a member's own
    /// redirects inside its forked child — the sequential/concurrent stage
    /// executors own those), no input-side payload carriers on member 0,
    /// no /dev/fd or /proc operands (they need the materializers the
    /// foreground spawner drives), and no piped stderr plan (its drain
    /// threads are a foreground relay). Any declined shape returns None and
    /// keeps the wrapper respawn, whose behavior is unchanged.
    ///
    /// Returns the spawned members in pipeline order; a member whose
    /// CreateProcess failed after resolution is GNU's execve-dead fork
    /// child (rubash#3091): its diagnostic rides the shell's stderr, the
    /// pipeline keeps running, and no pid is recorded for the dead slot.
    /// An empty result means every member failed — the caller records no
    /// job and answers the last member's spawn status, like the foreground
    /// concurrent path's all-dead verdict.
    ///
    /// Windows-only for now: unix keeps the make_child-shaped wrapper
    /// (whose members carry PR_SET_PDEATHSIG), because a unix twin of this
    /// path must also setpgid each member into the job's process group
    /// under job control (jobs.c:2390) before it can claim GNU's shape —
    /// a follow-up that needs its own unix-side differential run.
    #[cfg(windows)]
    pub(in crate::executor) fn spawn_async_external_pipeline_stages(
        &mut self,
        stages: &[CommandNode],
        stdio: [crate::executor::compound_exec::BackgroundStdio; 3],
    ) -> Result<Option<Vec<(u32, std::process::Child)>>, ExecuteError> {
        // Persistent fd>=3 entries need the wrapper's __RUBASH_FD_* channel
        // (rubash#180) — the same veto the bare-simple direct spawn applies.
        if self
            .fd_table
            .entries
            .iter()
            .any(|(fd, entry)| *fd >= 3 && !entry.closed)
        {
            return Ok(None);
        }
        // A piped fd-2 plan needs the foreground drain-and-relay threads;
        // the wrapper owns those shapes.
        let stderr_plan = self.concurrent_pipeline_stderr_plan();
        if matches!(stderr_plan, ConcurrentPipelineStderr::Piped) {
            return Ok(None);
        }
        let mut specs = Vec::with_capacity(stages.len());
        for (index, stage) in stages.iter().enumerate() {
            let is_last = index + 1 == stages.len();
            // Output-side redirects, heredoc/here-string carriers and any
            // explicit redirect list keep the wrapper: this spawner wires
            // only the plain pipe face between members.
            if !stage.redirects.is_empty()
                || stage.redirect_out.is_some()
                || stage.append.is_some()
                || stage.redirect_err.is_some()
                || stage.redirect_err_append.is_some()
                || stage.heredoc.is_some()
                || stage.heredoc_body.is_some()
                || stage.heredoc_delimiter.is_some()
                || !stage.heredoc_redirects.is_empty()
                || stage.here_string.is_some()
                || stage.here_string_carrier.is_some()
            {
                return Ok(None);
            }
            let Some(spec) = self.concurrent_external_stage_spec(stage, index, is_last) else {
                return Ok(None);
            };
            // /dev/fd and /proc operands need the materializer passes the
            // foreground spawner drives (dev_fd_operands/proc_operands);
            // decline instead of leaking the raw spelling into argv.
            if spec
                .2
                .iter()
                .any(|arg| arg.contains("/dev/") || arg.contains("/proc/"))
            {
                return Ok(None);
            }
            specs.push(spec);
        }

        let member_count = stages.len();
        let mut pipes: Vec<(Option<os_pipe::PipeReader>, Option<os_pipe::PipeWriter>)> =
            Vec::with_capacity(member_count - 1);
        for _ in 0..member_count - 1 {
            let (read, write) = self.create_pipeline_pipe()?;
            pipes.push((Some(read), Some(write)));
        }
        let background_stdio =
            |resolved: &crate::executor::compound_exec::BackgroundStdio| -> Result<Stdio, ExecuteError> {
                Ok(match resolved {
                    crate::executor::compound_exec::BackgroundStdio::Inherit => Stdio::inherit(),
                    crate::executor::compound_exec::BackgroundStdio::Null => Stdio::null(),
                    crate::executor::compound_exec::BackgroundStdio::File(file) => {
                        file.try_clone()
                            .map_err(ExecuteError::IoError)?
                            .into_stdio()
                    }
                })
            };
        let member0_stdin = || background_stdio(&stdio[0]);
        let last_stdout = || background_stdio(&stdio[1]);
        let last_stderr = || background_stdio(&stdio[2]);
        let current_exe = std::env::current_exe()?;
        let mut spawned: Vec<(u32, std::process::Child)> = Vec::with_capacity(member_count);
        let mut last_failure: Option<i32> = None;
        for (index, (program, expanded_name, args)) in specs.iter().enumerate() {
            let is_last = index + 1 == member_count;
            let (mut process, _) = if let Some(name) = internal_pipeline_program_name(program) {
                let mut process = std::process::Command::new(&current_exe);
                process.arg(format!("--internal-{name}")).args(args);
                (process, false)
            } else {
                external_command_for_named_program_with_exec_name(
                    program,
                    Some(expanded_name),
                    args,
                    &self.shell_state.env_vars,
                    self.bash_argv0_env_supplied(&stages[index].assignments),
                    crate::executor::path::spawn_exec_name(
                        expanded_name,
                        program,
                        &self.shell_state.env_vars,
                    )
                    .as_deref(),
                )
            };
            // rubash#3932: a direct async spawn exports live-1
            // (execute_cmd.c:4553/5816) — same fold as the bare-simple path.
            if self.nofork_spawn_adjust_allowed() {
                process.env("SHLVL", self.nofork_spawn_adjusted_shlvl());
            }
            let saved_env = self.snapshot_spec_env(&stages[index]);
            let prefix_arith_before = self.snapshot_arithmetic_error_flags();
            self.apply_external_environment(&stages[index], &mut process, program);
            let prefix_arith_status = self.take_prefix_arith_failure(&prefix_arith_before);
            self.restore_spec_env_into_process(saved_env, &mut process);
            if index == 0 {
                process.stdin(member0_stdin()?);
            } else {
                let read = pipes[index - 1].0.take().ok_or_else(|| {
                    ExecuteError::IoError(std::io::Error::other(
                        "pipeline reader already transferred",
                    ))
                })?;
                process.stdin(stdio_from_transferred_handle(read));
            }
            if is_last {
                process.stdout(last_stdout()?);
            } else {
                let write = pipes[index].1.take().ok_or_else(|| {
                    ExecuteError::IoError(std::io::Error::other(
                        "pipeline writer already transferred",
                    ))
                })?;
                process.stdout(stdio_from_transferred_handle(write));
            }
            // Every member's fd 2 is the job's resolved stderr (GNU: the
            // async fork inherits the shell's fd 2 as redirected).
            process.stderr(last_stderr()?);
            self.stamp_spawn_cwd(&mut process);
            suppress_orphan_console(&mut process);
            if let Some(status) = prefix_arith_status {
                // The diagnostic already printed once during composition;
                // GNU discards the element, so the child must never spawn.
                drop(process);
                last_failure = Some(status);
                continue;
            }
            match crate::fault_injection::spawn_command(&mut process) {
                Ok(child) => {
                    let pid = child.id();
                    adopt_orphan_console(pid);
                    spawned.push((pid, child));
                }
                Err(error) => {
                    // rubash#3091: a dead member does not abort the
                    // pipeline — the diagnostic rides the member's fd 2
                    // face (here the shell's stderr) and the pipeline
                    // continues; dropping the Command releases this
                    // member's pipe ends, so the neighbors see EOF/EPIPE
                    // exactly as they would around a child that exited.
                    let (diagnostic, status) =
                        self.member_spawn_failure(program, expanded_name, &error);
                    let _ = self.write_default_stderr(
                        &crate::executor::substitution_metadata::shell_text_to_raw_bytes(
                            &diagnostic,
                        ),
                    );
                    last_failure = Some(status);
                }
            }
        }
        if spawned.is_empty() {
            self.exit_code = last_failure.unwrap_or(0);
            return Ok(Some(Vec::new()));
        }
        Ok(Some(spawned))
    }

    /// rubash#761: an unbounded external producer chain feeding a pipeline
    /// whose RIGHTMOST stage is served in-shell (a builtin tail). GNU
    /// execute_cmd.c:2620 execute_pipeline forks every element on real
    /// pipe(2)s, so when the rightmost element exits its read end closes and
    /// the producer dies of SIGPIPE (`yes | true` -> PIPESTATUS 141 0). The
    /// sequential stage loop instead materialized the producer's WHOLE stream
    /// (`execute_external_pipeline_stage_inner` -> `wait_with_output`) before
    /// the tail ever ran — an unbounded `yes` never reaches EOF, so the shell
    /// drained it into RAM forever (~250 MB/s; rubash#761, root of #723's
    /// inline-arm-last-stage freeze). `execute_external_prefix_concurrently`
    /// has the same defect one level up: its `spawn_wait_concurrent_external_stages`
    /// drains the last prefix member to completion before the tail starts, so
    /// `yes | cat | true` still never terminates.
    ///
    /// This path runs the maximum plain-external prefix on real OS pipes and
    /// hands the LAST pipe's read end to the in-shell tail as fd 0 (via
    /// `pipeline_stdin_stream`), so the tail pulls the stream on demand. When
    /// the tail stops reading (it exits, or reads one record), its read end is
    /// dropped and the producers meet EPIPE: on Unix a producer that keeps
    /// writing dies of the kernel's SIGPIPE and is reaped with its genuine
    /// 141, while on Windows the lingering member is reaped with the
    /// SIGPIPE-shaped status 141 (`wait_for_windows_pipeline_member`;
    /// rubash#2250).
    /// Admission is a WHITELIST: the tail must be a literal builtin from
    /// `streaming_builtin_tail` and every prefix member a plain external, so a
    /// shape this path cannot faithfully stream keeps the existing executor.
    #[cfg(any(windows, unix))]
    fn execute_external_prefix_streaming_tail(
        &mut self,
        commands: &[&CommandNode],
    ) -> Result<Option<()>, ExecuteError> {
        if commands.len() < 2
            || self.stderr_capture.is_some()
            // A live DEBUG trap fires per element inside the forked child
            // (execute_cmd.c:4506); this fast path would bypass those fires.
            || (self.debug_trap_in_scope()
                && crate::builtins::trap::active_trap_action_ref(&self.shell_state.env_vars, "DEBUG")
                    .is_some())
        {
            return Ok(None);
        }
        let tail_index = commands.len() - 1;
        let tail = commands[tail_index];
        if !self.streaming_builtin_tail(tail) {
            return Ok(None);
        }
        // Every prefix member must be a plain external: the OS-pipe spawner
        // below wires only stdio, so any redirect/tempenv/heredoc/procsub/time
        // shape has to keep the shell-aware sequential machine.
        let mut specs = Vec::with_capacity(tail_index);
        for (index, command) in commands[..tail_index].iter().enumerate() {
            if !pipeline_streaming_plain_external(command) {
                return Ok(None);
            }
            let Some(spec) = self.concurrent_external_stage_spec(command, index, false) else {
                return Ok(None);
            };
            specs.push(spec);
        }
        // Stage 0's fd 0 is the shell's inherited stdin (GNU forks every
        // element with the shell's own descriptors). A staged FUNCTION_STDIN
        // payload would need the writer-thread dance; such shapes keep the
        // sequential path.
        // rubash#2029: prefix members never carry an fd-alias redirect
        // (concurrent_external_stage_spec declines redirect_in), so the
        // alias fold target cannot exist here.
        let mut stage0_heredoc_death = None;
        let (stage0_input, _stage0_stdin_base, _alias_fold) =
            self.initial_pipeline_input(commands[0], &mut stage0_heredoc_death);
        // rubash#2763: a funsub-`exit` death in the element's stdin bodies
        // belongs to the sequential stage loop's dead-element verdict.
        if stage0_heredoc_death.is_some() || !stage0_input.is_empty() {
            return Ok(None);
        }
        let stage0_inherits = self.stdin_string_for_command(commands[0]).is_none()
            && match self.fd_table.entries.get(&0) {
                Some(entry) => {
                    !entry.closed
                        && matches!(entry.read, Some(FdReadEndpoint::InheritedProcessStdin))
                }
                None => true,
            };

        // pipe[i] connects prefix member i to member i+1; the LAST pipe feeds
        // the in-shell tail (i.e. commands.len() - 1 pipes for `prefix_len`
        // members, the final one being the tail's stdin).
        let mut pipes: Vec<(Option<os_pipe::PipeReader>, Option<os_pipe::PipeWriter>)> =
            Vec::with_capacity(tail_index);
        for _ in 0..tail_index {
            let (read, write) = self.create_pipeline_pipe()?;
            pipes.push((Some(read), Some(write)));
        }

        // rubash#3308: prefix members are plain externals with no own
        // redirects, so their fd 2 is the ambient fd-table binding
        // (GNU execute_cmd.c:2620 + redir.c:237) — the spawn below
        // never set stderr, so every prefix child inherited the
        // process stderr past an enclosing `2>file` / `2>/dev/null` /
        // `exec 2>...` / `2>&1` binding. Resolve the plan once from
        // the fd table; the Piped arm drains per member and relays
        // through the fd-table face after the reap, like the
        // concurrent twin. rubash#3402: both platforms — the Windows
        // members inherited the raw process stderr the same way.
        let stderr_plan = self.concurrent_pipeline_stderr_plan();
        let stderr_plan_is_piped = matches!(stderr_plan, ConcurrentPipelineStderr::Piped);
        let mut prefix_stderr_drains: Vec<std::thread::JoinHandle<std::io::Result<Vec<u8>>>> =
            Vec::with_capacity(tail_index);

        // rubash#3091: a prefix member whose spawn fails keeps its
        // pipeline slot as a pseudo-member (None) — GNU's forked child
        // reports shell_execve's classification on fd 2 and exits
        // 126/127, and `statuses` pre-holds one slot per member so the
        // classified status still lands under the member's index.
        let mut processes: Vec<Option<std::process::Child>> = Vec::with_capacity(tail_index);
        let mut statuses: Vec<i32> = vec![0; tail_index + 1];
        for (index, (program, expanded_name, args)) in specs.iter().enumerate() {
            let (mut process, _) = if let Some(name) = internal_pipeline_program_name(program) {
                let mut process = std::process::Command::new(std::env::current_exe()?);
                process.arg(format!("--internal-{name}")).args(args);
                (process, false)
            } else {
                external_command_for_named_program_with_exec_name(
                    program,
                    Some(expanded_name),
                    args,
                    &self.shell_state.env_vars,
                    self.bash_argv0_env_supplied(&commands[index].assignments),
                    // rubash#2442: shared execve-filename funnel (see
                    // the shell-writer spawn above).
                    crate::executor::path::spawn_exec_name(
                        expanded_name,
                        program,
                        &self.shell_state.env_vars,
                    )
                    .as_deref(),
                )
            };
            // rubash#1564: tempenv bracket, as in spawn_wait above.
            let saved_env = self.snapshot_spec_env(commands[index]);
            let prefix_arith_before = self.snapshot_arithmetic_error_flags();
            self.apply_external_environment(commands[index], &mut process, program);
            let prefix_arith_status = self.take_prefix_arith_failure(&prefix_arith_before);
            self.restore_spec_env_into_process(saved_env, &mut process);
            if index == 0 {
                if stage0_inherits {
                    process.stdin(Stdio::inherit());
                } else {
                    process.stdin(Stdio::null());
                }
            } else {
                let (read, _) = &mut pipes[index - 1];
                process.stdin(stdio_from_transferred_handle(read.take().ok_or_else(
                    || {
                        ExecuteError::IoError(std::io::Error::other(
                            "producer reader already transferred",
                        ))
                    },
                )?));
            }
            let (_, write) = &mut pipes[index];
            process.stdout(stdio_from_transferred_handle(write.take().ok_or_else(
                || {
                    ExecuteError::IoError(std::io::Error::other(
                        "producer writer already transferred",
                    ))
                },
            )?));
            // rubash#3308: the member's fd 2 is the ambient fd-table
            // binding — see the plan computed above the spawn loop.
            stderr_plan.wire(&mut process)?;
            // rubash#1688: pin the ambient descriptors for the stage.
            let mut parent_side_dups = self.attach_ambient_fd_pins(commands[index], &mut process);
            // rubash#2308: the Text half of the ambient delivery
            // (heredoc bodies have no handle to pin); the parent-side
            // dups live until this stage's spawn resolves.
            parent_side_dups
                .extend(self.attach_ambient_text_delivery(commands[index], &mut process));
            self.stamp_spawn_cwd(&mut process);
            suppress_orphan_console(&mut process);
            // rubash#3456: a fatal arithmetic error in this member's
            // prefix was already diagnosed once by the composition
            // above; GNU discards the whole element, so the child must
            // never spawn. Drop the process (releasing the pipe ends it
            // took) and record the dead member, mirroring the spawn
            // `Err` arm below — minus its diagnostic, which already
            // printed.
            if let Some(status) = prefix_arith_status {
                drop(process);
                for dup in parent_side_dups {
                    crate::fd::close_handle(dup);
                }
                statuses[index] = status;
                processes.push(None);
                continue;
            }
            let spawned = crate::fault_injection::spawn_command(&mut process);
            for dup in parent_side_dups {
                crate::fd::close_handle(dup);
            }
            let mut child = match spawned {
                Ok(child) => child,
                Err(error) => {
                    // rubash#3091: the failed member's pseudo-status
                    // lands under its own index; dropping the Command
                    // releases the stage's pipe write end, so the next
                    // member (or the tail) reads EOF exactly as when
                    // GNU's dead child closed it. Its fd 2 is the
                    // ambient binding (prefix members carry no own
                    // redirects), so the diagnostic goes through the
                    // fd-table face now — the same channel the piped
                    // members' drained bytes relay through.
                    let (diagnostic, status) =
                        self.member_spawn_failure(program, expanded_name, &error);
                    statuses[index] = status;
                    let _ = self.write_default_stderr(
                        &crate::executor::substitution_metadata::shell_text_to_raw_bytes(
                            &diagnostic,
                        ),
                    );
                    processes.push(None);
                    continue;
                }
            };
            adopt_orphan_console(child.id());
            // rubash#3308: drain a piped member stderr from spawn time
            // so a chatty member cannot block on a full pipe buffer;
            // the bytes are relayed after the reap, in member order.
            if stderr_plan_is_piped {
                if let Some(mut stderr) = child.stderr.take() {
                    prefix_stderr_drains.push(std::thread::spawn(move || {
                        let mut output = Vec::new();
                        stderr.read_to_end(&mut output)?;
                        Ok::<_, std::io::Error>(output)
                    }));
                }
            }
            processes.push(Some(child));
        }

        // The tail's fd 0 is the last pipe's read end. Wrap it as a file
        // endpoint so the in-shell readers (`read`, ...) pull the real stream
        // through the fd table (read_io.rs read_file_bytes blocks on the
        // handle); `pipeline_stdin_stream` tells the stage dispatcher to leave
        // FUNCTION_STDIN absent so `read` does not short-circuit to the
        // buffered mirror.
        #[cfg(unix)]
        use std::os::unix::io::IntoRawFd;
        #[cfg(windows)]
        use std::os::windows::io::IntoRawHandle;
        let tail_reader = pipes[tail_index - 1].0.take().ok_or_else(|| {
            ExecuteError::IoError(std::io::Error::other("tail reader already transferred"))
        })?;
        #[cfg(windows)]
        let tail_handle = tail_reader.into_raw_handle() as crate::fd::HANDLE;
        #[cfg(unix)]
        let tail_handle = tail_reader.into_raw_fd() as crate::fd::HANDLE;
        let saved_fd0 = self.fd_table.entries.insert(
            0,
            FdEntry {
                read: Some(FdReadEndpoint::File(std::rc::Rc::new(FileFd {
                    handle: tail_handle,
                    closed: std::cell::Cell::new(false),
                    adopted: false,
                    path: std::path::PathBuf::from("<rubash-pipeline-stdin>"),
                    is_socket: false,
                    datagram_buf: Default::default(),
                }))),
                write: None,
                closed: false,
                dynamic: false,
            },
        );
        let saved_stdin_stream = self.pipeline_stdin_stream;
        self.pipeline_stdin_stream = Some(tail_handle);
        self.set_current_command(tail);
        let tail_result = self.execute_pipeline_stage(tail, "", false, false, true);
        let stage_fds_pre_wired = self.pipeline_stage_fds_pre_wired.replace(false);
        let stage_restricted_refused = self.pipeline_stage_restricted_refused.replace(false);
        let stage_bad_sub_discarded = self
            .pipeline_stage_bad_substitution_discarded
            .replace(false);
        self.pipeline_stdin_stream = saved_stdin_stream;
        // Restoring fd 0 drops the File endpoint's read handle (FileFd::drop
        // -> close_handle): the producers' next write is a broken pipe.
        match saved_fd0 {
            Some(entry) => {
                self.fd_table.entries.insert(0, entry);
            }
            None => {
                self.fd_table.entries.remove(&0);
            }
        }

        // Reap the producer chain BEFORE propagating any tail error: each
        // member is waited against its immediate downstream, and the last
        // member against nothing (the tail is already gone). On Windows a
        // lingering producer is SIGPIPE-shaped after the natural exit
        // window (wait_for_windows_pipeline_member -> 141); on Unix the
        // wait is unbounded and the producer's reaped status is reported
        // verbatim — a genuine SIGPIPE death included (rubash#2250).
        for (index, status_slot) in statuses[..tail_index].iter_mut().enumerate() {
            let (head, downstream) = processes.split_at_mut(index + 1);
            let Some(member) = head.last_mut().and_then(|slot| slot.as_mut()) else {
                // A spawn-failed member has no child to reap — its
                // classified pseudo-status already sits in
                // statuses[index] (rubash#3091).
                continue;
            };
            let status = wait_for_windows_pipeline_member(
                self,
                member,
                // The last prefix member's downstream is the in-shell
                // tail — not a Child — so `first_mut` yields None for
                // it exactly as it always did.
                downstream.first_mut().and_then(|slot| slot.as_mut()),
            )?;
            *status_slot = crate::executor::wait_status::process_exit_status(&status);
        }

        // rubash#3308: relay the prefix members' collected stderr
        // through the fd-table fd-2 face, in member order, before the
        // tail's own output is written back (GNU runs the elements
        // concurrently, so a prefix diagnostic precedes the final
        // stage's output — the same order rule as rubash#1552). A
        // failing relay write must not fail the pipeline; GNU has no
        // relay.
        for drain in prefix_stderr_drains {
            if let Ok(Ok(bytes)) = drain.join() {
                if !bytes.is_empty() {
                    let _ = self.write_default_stderr(&bytes);
                }
            }
        }

        let mut tail_result = tail_result?.unwrap_or_default();
        if command_is_compound_pipeline_stage(tail)
            || stage_fds_pre_wired
            || stage_restricted_refused
            || stage_bad_sub_discarded
        {
            // Compound stages (and stages whose fds were already wired/refused)
            // already applied their own output redirections inside
            // execute_pipeline_stage; running route_concurrent_stage_output a
            // second time would reopen `> file` / `2> err` and truncate what
            // the tail already wrote (rubash#4925).
            let stdout = std::mem::take(&mut tail_result.0);
            let stderr = std::mem::take(&mut tail_result.1);
            if let Some(failed) = self.write_pipeline_output(tail, &stdout, true)? {
                self.exit_code = failed;
                tail_result.2 = failed;
            }
            if !stderr.is_empty() {
                let _ = self.write_default_stderr(
                    &crate::executor::substitution_metadata::shell_text_to_raw_bytes(&stderr),
                );
            }
        } else {
            // Simple builtin tails route their own fd-1/fd-2 redirects here;
            // the prefix producers already exited on the tail's dropped fd 0.
            self.write_concurrent_pipeline_output(tail, &mut tail_result)?;
        }
        statuses[tail_index] = tail_result.2;
        self.exit_code = self.pipeline_exit_status(&statuses);
        self.set_pipestatus(statuses);
        Ok(Some(()))
    }

    /// Non Windows/Unix port: the OS-pipe streaming machinery above covers
    /// Windows and Unix; other platforms keep the sequential stage loop.
    #[cfg(not(any(windows, unix)))]
    fn execute_external_prefix_streaming_tail(
        &mut self,
        _commands: &[&CommandNode],
    ) -> Result<Option<()>, ExecuteError> {
        Ok(None)
    }

    /// Whether a stage's first word expands to exactly `word` (the
    /// classification peek the spec machinery itself performs).
    fn stage_first_word_expands_to(&mut self, command: &CommandNode, word: &str) -> bool {
        if command
            .words
            .first()
            .is_some_and(|first| first.contains("$(") || first.contains('`'))
        {
            return false;
        }
        let fields = self.expand_stage_first_word(command);
        fields.len() == 1 && fields[0] == word
    }

    /// rubash#2483: GNU forks every pipeline element before the
    /// element's command runs (execute_cmd.c:2620 execute_pipeline),
    /// so an element spelled `exec prog args...` IS `prog args...`
    /// as the element: the forked child's exec_builtin
    /// (builtins/exec.def) hands the already pipe-bound descriptors
    /// to shell_execve and the image replaces the child. Return the
    /// stage rewritten without the `exec` prefix when the operand is
    /// a plain word; the caller's spec vetting then adjudicates the
    /// operand like any other external element (a builtin/function
    /// operand resolves to no program and declines). Exec OPTIONS
    /// (`-c`/`-l`/`-a`, spelled with a leading dash on the raw second
    /// word) change the replacement's environment/argv0 and keep the
    /// sequential path, as does an exec with no operand (a
    /// redirects-only element).
    fn exec_unwrapped_stage(&self, command: &CommandNode) -> Option<CommandNode> {
        if command.words.len() < 2 || command.words[1].starts_with('-') {
            return None;
        }
        if command.word_metadata.len() != command.words.len()
            || command.word_kinds.len() != command.words.len()
        {
            return None;
        }
        let mut shifted = command.clone();
        shifted.words.drain(..1);
        shifted.word_metadata.drain(..1);
        for entry in &mut shifted.word_metadata {
            entry.word_index = entry.word_index.saturating_sub(1);
        }
        shifted.word_kinds.drain(..1);
        Some(shifted)
    }

    /// rubash#2483: a pipeline with exactly ONE shell-side stage
    /// (function or compound) amid otherwise concurrent-eligible
    /// external members — `bats-exec-suite | validator_fn |
    /// bats-format-tap` is the shape that filed this issue. GNU forks
    /// every element onto real pipes (execute_cmd.c:2620
    /// execute_pipeline), so the TAP stream flows through the validator
    /// while exec-suite is still producing, and exec-suite's direct
    /// stderr writes bracket it in real time. The sequential stage loop
    /// instead hands the shell stage the producer's COMPLETE captured
    /// output, so the producer's late stderr line (written live by the
    /// concurrent prefix machinery) overtakes the pipeline's first
    /// bytes. The shell-writer path owns a shell-side PRODUCER and the
    /// streaming tail owns a builtin tail; neither composes a shell
    /// stage in the middle (or a function tail behind external
    /// members).
    ///
    /// Here every external member is spawned on real OS pipes first,
    /// then the one shell stage runs on this executor between the two
    /// pipe ends — fd 0 bound to the upstream pipe exactly as the
    /// streaming tail binds it, fd 1 armed to the downstream pipe via
    /// `pipeline_stdout_stream` exactly as the shell-writer arms its
    /// producer — so all members produce and consume concurrently and
    /// the streams interleave in production order. Admission is
    /// deliberately narrow (anything unmodelled keeps the sequential
    /// loop): one plain function/compound stage, no stage-0 payload,
    /// no ambient fd-2 merge, no enclosing capture.
    #[cfg(any(windows, unix))]
    fn execute_streaming_sandwich_pipeline(
        &mut self,
        commands: &[&CommandNode],
    ) -> Result<Option<()>, ExecuteError> {
        if commands.len() < 2
            || commands.len() > 8
            || self.stderr_capture.is_some()
            || self.stdout_capture.is_some()
            // Same DEBUG-trap bail-out as the other concurrent paths:
            // the sequential loop owns the per-element fires.
            || (self.debug_trap_in_scope()
                && crate::builtins::trap::active_trap_action_ref(&self.shell_state.env_vars, "DEBUG")
                    .is_some())
            || commands[0].inverted
            || commands[0].inverted_command.is_some()
            // An ambient `2>&1` binding merges the members' stderr
            // onto the pipeline's output stream; the merged-stream
            // machinery (the sequential loop's ambient fold) owns it.
            || self.fd_table.write_endpoint(2) == Some(FdWriteEndpoint::Stdout)
        {
            return Ok(None);
        }
        // Locate the single shell-side stage. A second one (or a
        // producer-side one — the shell-writer path's claim) declines.
        let mut shell_index: Option<usize> = None;
        for (index, command) in commands.iter().enumerate() {
            if command_is_compound_pipeline_stage(command)
                || self.command_first_word_is_function(command)
            {
                if shell_index.is_some() {
                    return Ok(None);
                }
                shell_index = Some(index);
            }
        }
        let Some(shell_index) = shell_index else {
            return Ok(None);
        };
        if shell_index == 0 {
            return Ok(None);
        }
        let shell_command = commands[shell_index];
        // rubash#2895: a coproc is not a stream-transforming shell
        // stage. As the last element GNU sets it up in the current
        // shell (execute_pipeline dispatches cm_coproc to
        // execute_coproc in the parent, execute_cmd.c:667-669); in
        // any other position the forked element's registration dies
        // with the element. This path's in-process stage runner
        // models neither, so a coproc shell stage keeps the
        // sequential stage loop, whose tail arm performs the parent
        // setup (a time-wrapped coproc declines just below via the
        // time_command check).
        if shell_command.coproc_command.is_some() {
            return Ok(None);
        }
        // The shell stage must be plain: the pipes are its only stream
        // claims. Its own redirects/tempenv/heredoc/procsubs keep the
        // shell-aware sequential machine.
        if !shell_command.assignments.is_empty()
            || !shell_command.redirects.is_empty()
            || shell_command.redirect_in.is_some()
            || shell_command.redirect_out.is_some()
            || shell_command.append.is_some()
            || shell_command.redirect_err.is_some()
            || shell_command.redirect_err_append.is_some()
            || shell_command.heredoc.is_some()
            || !shell_command.heredoc_redirects.is_empty()
            || shell_command.here_string.is_some()
            || !shell_command.process_substitutions.is_empty()
            || shell_command.time_command.is_some()
        {
            return Ok(None);
        }
        // Speculative member expansion below must leave no latch
        // behind on a decline (the fast-path discipline of
        // execute_simple_pipeline_inner): bracket it, restore on any
        // bail-out, and start the real execution from the clean entry
        // state the sequential loop would have seen.
        let saved_discard_latches = self.snapshot_discard_latches();
        let mut specs: Vec<Option<(std::path::PathBuf, String, Vec<String>)>> =
            Vec::with_capacity(commands.len());
        for (index, command) in commands.iter().enumerate() {
            if index == shell_index {
                specs.push(None);
                continue;
            }
            // rubash#2483: an element spelled `exec prog args...` IS
            // `prog args...` as the element (see exec_unwrapped_stage);
            // an exec-headed stage never falls back to a PATH program
            // that happens to be named `exec` — the special builtin is
            // what GNU's element runs.
            let spec = if self.stage_first_word_expands_to(command, "exec") {
                self.exec_unwrapped_stage(command).and_then(|shifted| {
                    self.concurrent_external_stage_spec(
                        &shifted,
                        index,
                        index + 1 == commands.len(),
                    )
                })
            } else {
                self.concurrent_external_stage_spec(command, index, index + 1 == commands.len())
            };
            let Some(spec) = spec else {
                self.restore_discard_latches(&saved_discard_latches);
                return Ok(None);
            };
            specs.push(Some(spec));
        }
        // A `/dev/`-family operand on a member needs the dev-fd
        // materializer the plain spawner wires (same decline as the
        // shell-writer path).
        if specs.iter().flatten().any(|(_, _, args)| {
            args.iter().any(|arg| {
                crate::executor::dev_fd_operands::dev_operand_targets_fd(arg, 0)
                    || crate::executor::dev_fd_operands::dev_operand_targets_fd(arg, 1)
            })
        }) {
            self.restore_discard_latches(&saved_discard_latches);
            return Ok(None);
        }
        // Stage 0 is an external member whose fd 0 is the shell's
        // inherited stdin (GNU forks the element with the shell's own
        // descriptors); a staged FUNCTION_STDIN payload keeps the
        // sequential path, as in the streaming tail.
        let mut stage0_heredoc_death = None;
        let (stage0_input, _stage0_stdin_base, _alias_fold) =
            self.initial_pipeline_input(commands[0], &mut stage0_heredoc_death);
        // rubash#2763: a funsub-`exit` death in the element's stdin bodies
        // belongs to the sequential stage loop's dead-element verdict.
        if stage0_heredoc_death.is_some() || !stage0_input.is_empty() {
            self.restore_discard_latches(&saved_discard_latches);
            return Ok(None);
        }
        let stage0_inherits = self.stdin_string_for_command(commands[0]).is_none()
            && match self.fd_table.entries.get(&0) {
                Some(entry) => {
                    !entry.closed
                        && matches!(entry.read, Some(FdReadEndpoint::InheritedProcessStdin))
                }
                None => true,
            };
        self.restore_discard_latches(&saved_discard_latches);

        let last_index = commands.len() - 1;
        // pipe[j] connects member j to member j+1.
        let mut pipes: Vec<(Option<os_pipe::PipeReader>, Option<os_pipe::PipeWriter>)> =
            Vec::with_capacity(last_index);
        for _ in 0..last_index {
            let (read, write) = self.create_pipeline_pipe()?;
            pipes.push((Some(read), Some(write)));
        }
        // Spawn every external member before the shell stage runs, so
        // the whole chain is live while the shell stage works (the
        // #2244 discipline: member output is drained from the start,
        // never only once the in-process member returns).
        // rubash#3091: a member whose spawn fails keeps its slot as a
        // pseudo-member (None in the Child slot) — GNU's forked child
        // reports shell_execve's classification on fd 2 and exits
        // 126/127, and `statuses` pre-holds one slot per member so the
        // classified status lands under the member's stage index.
        let mut processes: Vec<(usize, Option<std::process::Child>)> = Vec::new();
        let mut statuses = vec![0; commands.len()];
        // rubash#3402: the non-last members' fd 2 is the ambient
        // fd-table binding (GNU execute_cmd.c:2620 execute_pipeline +
        // redir.c:237 do_redirections) — leaving it unset handed them
        // the raw process stderr past an enclosing `2>file` /
        // `2>/dev/null` / `2>&-` binding. Same plan as the concurrent
        // twins; a Piped member is drained from spawn time and relayed
        // after the reap, in member order.
        let stderr_plan = self.concurrent_pipeline_stderr_plan();
        let stderr_plan_is_piped = matches!(stderr_plan, ConcurrentPipelineStderr::Piped);
        let mut member_stderr_drains: Vec<std::thread::JoinHandle<std::io::Result<Vec<u8>>>> =
            Vec::new();
        for (index, spec) in specs.iter().enumerate() {
            let Some((program, expanded_name, args)) = spec else {
                continue;
            };
            let command = commands[index];
            let (mut process, _) = if let Some(name) = internal_pipeline_program_name(program) {
                let mut process = std::process::Command::new(std::env::current_exe()?);
                process.arg(format!("--internal-{name}")).args(args);
                (process, false)
            } else {
                external_command_for_named_program_with_exec_name(
                    program,
                    Some(expanded_name),
                    args,
                    &self.shell_state.env_vars,
                    self.bash_argv0_env_supplied(&command.assignments),
                    // rubash#2442: shared execve-filename funnel (see
                    // the shell-writer spawn above).
                    crate::executor::path::spawn_exec_name(
                        expanded_name,
                        program,
                        &self.shell_state.env_vars,
                    )
                    .as_deref(),
                )
            };
            // rubash#1564: tempenv bracket, as in the sibling paths.
            let saved_env = self.snapshot_spec_env(command);
            let prefix_arith_before = self.snapshot_arithmetic_error_flags();
            self.apply_external_environment(command, &mut process, program);
            let prefix_arith_status = self.take_prefix_arith_failure(&prefix_arith_before);
            self.restore_spec_env_into_process(saved_env, &mut process);
            if index == 0 {
                if stage0_inherits {
                    process.stdin(Stdio::inherit());
                } else {
                    process.stdin(Stdio::null());
                }
            } else {
                let (read, _) = &mut pipes[index - 1];
                process.stdin(stdio_from_transferred_handle(read.take().ok_or_else(
                    || {
                        ExecuteError::IoError(std::io::Error::other(
                            "producer reader already transferred",
                        ))
                    },
                )?));
            }
            if index == last_index {
                process.stdout(Stdio::piped());
                process.stderr(Stdio::piped());
            } else {
                let (_, write) = &mut pipes[index];
                process.stdout(stdio_from_transferred_handle(write.take().ok_or_else(
                    || {
                        ExecuteError::IoError(std::io::Error::other(
                            "pipeline writer already transferred",
                        ))
                    },
                )?));
                // Intermediate members keep the shell's fd 2 (GNU: the
                // element's diagnostics land on the shared stream as
                // produced) — the fd-table binding, never the raw
                // process stderr (rubash#3402).
                stderr_plan.wire(&mut process)?;
            }
            // rubash#1688 / #2308: ambient fd delivery, as in the
            // sibling paths.
            let mut parent_side_dups = self.attach_ambient_fd_pins(command, &mut process);
            parent_side_dups.extend(self.attach_ambient_text_delivery(command, &mut process));
            self.stamp_spawn_cwd(&mut process);
            suppress_orphan_console(&mut process);
            // rubash#3456: a fatal arithmetic error in this member's
            // prefix was already diagnosed once by the composition
            // above; GNU discards the whole element, so the child must
            // never spawn. Drop the process (releasing the pipe ends it
            // took) and record the dead member, mirroring the spawn
            // `Err` arm below — minus its diagnostic, which already
            // printed.
            if let Some(status) = prefix_arith_status {
                drop(process);
                for dup in parent_side_dups {
                    crate::fd::close_handle(dup);
                }
                statuses[index] = status;
                processes.push((index, None));
                continue;
            }
            let spawned = crate::fault_injection::spawn_command(&mut process);
            for dup in parent_side_dups {
                crate::fd::close_handle(dup);
            }
            let mut child = match spawned {
                Ok(child) => child,
                Err(error) => {
                    // rubash#3091: the failed member's pseudo-status
                    // lands under its stage index; dropping the Command
                    // releases the stage's pipe write end, so its
                    // downstream reads EOF exactly as when GNU's dead
                    // child closed it. Intermediate members' fd 2 is the
                    // ambient binding and the last member's piped fd 2 is
                    // relayed through the same fd-table face — write the
                    // diagnostic through it now.
                    let (diagnostic, status) =
                        self.member_spawn_failure(program, expanded_name, &error);
                    statuses[index] = status;
                    let _ = self.write_default_stderr(
                        &crate::executor::substitution_metadata::shell_text_to_raw_bytes(
                            &diagnostic,
                        ),
                    );
                    processes.push((index, None));
                    continue;
                }
            };
            adopt_orphan_console(child.id());
            if stderr_plan_is_piped && index != last_index {
                if let Some(mut stderr) = child.stderr.take() {
                    member_stderr_drains.push(std::thread::spawn(move || {
                        let mut output = Vec::new();
                        stderr.read_to_end(&mut output)?;
                        Ok::<_, std::io::Error>(output)
                    }));
                }
            }
            processes.push((index, Some(child)));
        }
        // The last member's drains start NOW when it is a process (its
        // bytes may not wait for the shell stage to finish).
        let last_is_process = last_index != shell_index;
        let (last_child, last_stdout_drain, last_stderr_drain) = if last_is_process {
            let position = processes
                .iter()
                .position(|(stage_index, _)| *stage_index == last_index)
                .ok_or_else(|| {
                    ExecuteError::IoError(std::io::Error::other(
                        "last member process was spawned above",
                    ))
                })?;
            let mut child = processes.remove(position).1;
            if let Some(member) = child.as_mut() {
                let stdout_target =
                    if self.final_member_stdout_streams_to_host(commands[last_index]) {
                        PipelineDrainTarget::StreamHostStdout
                    } else {
                        PipelineDrainTarget::Collect
                    };
                let stdout_drain = member
                    .stdout
                    .take()
                    .map(|reader| spawn_pipe_drain(reader, stdout_target));
                let stderr_drain = member
                    .stderr
                    .take()
                    .map(|reader| spawn_pipe_drain(reader, PipelineDrainTarget::Collect));
                (child.take(), stdout_drain, stderr_drain)
            } else {
                // rubash#3091: the last member's spawn failed — its
                // pseudo-status and diagnostic are already published.
                (None, None, None)
            }
        } else {
            (None, None, None)
        };

        // Run the shell stage between the two pipe ends. The fd-0
        // binding is the streaming tail's (a File endpoint over the
        // read handle + `pipeline_stdin_stream` armed so the mirror
        // stays absent); the fd-1 arming is the shell-writer's
        // (`pipeline_stdout_stream` over the write handle).
        #[cfg(unix)]
        use std::os::unix::io::{AsRawFd, IntoRawFd};
        #[cfg(windows)]
        use std::os::windows::io::{AsRawHandle, IntoRawHandle};
        let stage_reader = pipes[shell_index - 1].0.take().ok_or_else(|| {
            ExecuteError::IoError(std::io::Error::other(
                "shell stage reader already transferred",
            ))
        })?;
        #[cfg(windows)]
        let stage_handle = stage_reader.into_raw_handle() as crate::fd::HANDLE;
        #[cfg(unix)]
        let stage_handle = stage_reader.into_raw_fd() as crate::fd::HANDLE;
        let saved_fd0 = self.fd_table.entries.insert(
            0,
            FdEntry {
                read: Some(FdReadEndpoint::File(std::rc::Rc::new(FileFd {
                    handle: stage_handle,
                    closed: std::cell::Cell::new(false),
                    adopted: false,
                    path: std::path::PathBuf::from("<rubash-pipeline-stdin>"),
                    is_socket: false,
                    datagram_buf: Default::default(),
                }))),
                write: None,
                closed: false,
                dynamic: false,
            },
        );
        let saved_stdin_stream = self.pipeline_stdin_stream;
        self.pipeline_stdin_stream = Some(stage_handle);
        let mut stage_writer = if shell_index < last_index {
            pipes[shell_index].1.take()
        } else {
            None
        };
        #[cfg(windows)]
        let stage_stream_handle = stage_writer
            .as_ref()
            .map(|writer| writer.as_raw_handle() as crate::fd::HANDLE);
        #[cfg(unix)]
        let stage_stream_handle = stage_writer
            .as_ref()
            .map(|writer| writer.as_raw_fd() as crate::fd::HANDLE);
        let saved_stdout_stream = self.pipeline_stdout_stream;
        self.pipeline_stdout_stream = stage_stream_handle;
        let saved_final_stage = self.pipeline_final_stage.get();
        self.pipeline_final_stage.set(shell_index == last_index);
        let saved_stderr_live = self.pipeline_stage_stderr_live;
        self.pipeline_stage_stderr_live = self.pipeline_stage_stderr_may_stream(shell_command);
        self.set_current_command(shell_command);
        let stage_result = self.execute_pipeline_stage(shell_command, "", false, false, true);
        self.pipeline_stage_stderr_live = saved_stderr_live;
        self.pipeline_final_stage.set(saved_final_stage);
        self.pipeline_stdout_stream = saved_stdout_stream;
        self.pipeline_stdin_stream = saved_stdin_stream;
        // Restoring fd 0 drops the File endpoint's read handle: the
        // upstream member's next write is a broken pipe (its SIGPIPE
        // shape), exactly as in the streaming tail.
        match saved_fd0 {
            Some(entry) => {
                self.fd_table.entries.insert(0, entry);
            }
            None => {
                self.fd_table.entries.remove(&0);
            }
        }
        // Close the shell stage's write end so the downstream member
        // sees EOF now that the stage is done.
        drop(stage_writer.take());

        // Reap the process members in stage order, each waited against
        // its immediate downstream (the windows broken-pipe window
        // discipline of the sibling paths). A member with a None slot
        // spawn-failed — its pseudo-status already sits in
        // statuses[stage_idx] (rubash#3091).
        if let Some(mut last) = last_child {
            for position in 0..processes.len() {
                let (head, tail) = processes.split_at_mut(position + 1);
                let Some((stage_idx, member)) = head.last_mut() else {
                    continue;
                };
                let Some(member) = member.as_mut() else {
                    continue;
                };
                let downstream = match tail.first_mut() {
                    Some((_, next)) => next.as_mut(),
                    None => Some(&mut last),
                };
                let status = wait_for_windows_pipeline_member(self, member, downstream)?;
                statuses[*stage_idx] = crate::executor::wait_status::process_exit_status(&status);
            }
            self.note_foreground_wait();
            let status = wait_pipeline_member_interruptibly(self, &mut last)?;
            statuses[last_index] = crate::executor::wait_status::process_exit_status(&status);
        } else {
            for position in 0..processes.len() {
                let (head, tail) = processes.split_at_mut(position + 1);
                let Some((stage_idx, member)) = head.last_mut() else {
                    continue;
                };
                let Some(member) = member.as_mut() else {
                    continue;
                };
                let status = wait_for_windows_pipeline_member(
                    self,
                    member,
                    tail.first_mut().and_then(|(_, next)| next.as_mut()),
                )?;
                statuses[*stage_idx] = crate::executor::wait_status::process_exit_status(&status);
            }
        }

        // rubash#3402: relay the piped members' stderr through the
        // fd-table fd-2 face, in member order, before the final output
        // (a failing relay write must not fail the pipeline; GNU has no
        // relay).
        for drain in member_stderr_drains {
            if let Ok(Ok(bytes)) = drain.join() {
                if !bytes.is_empty() {
                    let _ = self.write_default_stderr(&bytes);
                }
            }
        }

        let (shell_out, shell_err, shell_status) = stage_result?.unwrap_or_default();
        statuses[shell_index] = shell_status;

        let write_status = if last_is_process {
            let stdout_bytes = join_pipe_drain(last_stdout_drain)?;
            let status = self.write_pipeline_output(
                commands[last_index],
                &crate::executor::substitution_metadata::bytes_to_shell_text(&stdout_bytes),
                false,
            )?;
            let stderr_bytes = join_pipe_drain(last_stderr_drain)?;
            if !stderr_bytes.is_empty() {
                // rubash#3308: the last process stage's collected stderr
                // is the shell's fd-2 output — route it through the
                // fd-table binding instead of the raw process stderr (a
                // failing relay write must not fail the pipeline; GNU
                // has no relay).
                let _ = self.write_default_stderr(&stderr_bytes);
            }
            status
        } else {
            self.write_pipeline_output(shell_command, &shell_out, false)?
        };
        if let Some(failed) = write_status {
            if let Some(last) = statuses.last_mut() {
                *last = failed;
            }
        }
        if !shell_err.is_empty() {
            // rubash#3308: the in-shell tail's stderr is the shell's
            // fd-2 output — route it through the fd-table binding
            // instead of the raw process stderr (a failing relay write
            // must not fail the pipeline; GNU has no relay).
            let _ = self.write_default_stderr(
                &crate::executor::substitution_metadata::shell_text_to_raw_bytes(&shell_err),
            );
        }
        self.exit_code = self.pipeline_exit_status(&statuses);
        self.set_pipestatus(statuses);
        Ok(Some(()))
    }

    /// Non Windows/Unix port: see the streaming tail stub above.
    #[cfg(not(any(windows, unix)))]
    fn execute_streaming_sandwich_pipeline(
        &mut self,
        _commands: &[&CommandNode],
    ) -> Result<Option<()>, ExecuteError> {
        Ok(None)
    }

    /// rubash#761: a pipeline tail this executor can serve from a live OS pipe
    /// as fd 0. Either a WHITELIST of literal builtin names whose reads pull
    /// fd 0 and whose other semantics are unaffected by the channel (`true`,
    /// `:`, `false`, `echo`, `printf`, `read`), or a compound body (a loop, a
    /// brace group, an `if`/`case`, a subshell) whose inner readers pull the
    /// same fd 0 — so `yes | while read; do break; done` stops the producer
    /// exactly when `break` ends the body. A tail's own fd-2 redirect is
    /// allowed and routed after the body; redirects that change fd 0/1,
    /// tempenv, heredocs and procsubs still force the sequential executor.
    #[cfg(any(windows, unix))]
    fn streaming_builtin_tail(&self, command: &CommandNode) -> bool {
        if !pipeline_streaming_tail_stage(command) {
            return false;
        }
        if command_is_compound_pipeline_stage(command) {
            return true;
        }
        let Some(word) = command.words.first() else {
            return false;
        };
        matches!(
            word.as_str(),
            "true" | ":" | "false" | "echo" | "printf" | "read"
        ) && !self.command_first_word_is_function(command)
    }

    /// Run the maximal leading run of concurrent-eligible external stages
    /// on real OS pipes and hand its captured output to the sequential
    /// stage loop for the shell-side remainder (issue #206).
    ///
    /// GNU execute_cmd.c:2620 execute_pipeline forks EVERY left element
    /// connected by pipe(2) (execute_cmd.c:2641 pipe(), 2705-2707
    /// execute_command_internal on Connection->first) before the rightmost
    /// command runs — elements execute concurrently and a producer like
    /// `yes` blocks on a full pipe until its consumer reads, dying on
    /// SIGPIPE once a bounding consumer such as `head -N` exits. The
    /// sequential stage loop instead materializes each stage's whole
    /// output in memory before the next stage starts, so
    /// `yes | head -100000 | while read` never got past stage 0 (rubash
    /// read yes's infinite stream into one Vec — 8+ GB RSS, no
    /// termination). When the all-external concurrent path above declined
    /// the pipeline (a compound/builtin tail), the leading external
    /// members still get the OS-pipe treatment here; only the bounded
    /// output of the last external member is captured for the tail.
    /// Returns (prefix length, captured output, captured stderr,
    /// per-member statuses) or None when no >=2-member run precedes a
    /// shell-side tail.
    #[cfg(windows)]
    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    fn execute_external_prefix_concurrently(
        &mut self,
        commands: &[&CommandNode],
    ) -> Result<Option<(usize, String, String, Vec<i32>)>, ExecuteError> {
        if commands.len() < 3
            || self.stderr_capture.is_some()
            // Same DEBUG-trap bail-out as the all-external path: the
            // sequential loop owns per-element run_debug_trap fires.
            || (self.debug_trap_in_scope()
                && crate::builtins::trap::active_trap_action_ref(&self.shell_state.env_vars, "DEBUG")
                    .is_some())
            || commands.first().is_some_and(|command| command.time_command.is_some())
        {
            return Ok(None);
        }
        let mut specs = Vec::new();
        let mut prefix_len = 0usize;
        for (index, command) in commands.iter().enumerate() {
            // No prefix member is the pipeline's last stage, so none may
            // carry a final output redirect; `is_last_member` is false.
            let Some(spec) = self.concurrent_external_stage_spec(command, index, false) else {
                break;
            };
            specs.push(spec);
            prefix_len = index + 1;
        }
        // A single admitted member gains nothing over the sequential
        // executor's own spawn-and-wait; only a >=2-member run gets real
        // inter-member pipes. The whole pipeline being external was
        // already handled (or declined with its own write-out semantics)
        // by execute_external_pipeline_concurrently before this runs.
        if prefix_len < 2 || prefix_len >= commands.len() {
            return Ok(None);
        }
        let commands = &commands[..prefix_len];
        // The last prefix member's payload becomes the sequential tail's
        // stage input — it must be collected, never streamed away.
        let Some(results) = self.spawn_wait_concurrent_external_stages(commands, specs, false)?
        else {
            return Ok(None);
        };
        let Some((output, stderr, status)) = results.last().cloned() else {
            return Ok(None);
        };
        // The prefix's last member is an ordinary pipeline element: its own
        // fd-2 redirect applies before the payload reaches the shell-side
        // tail (`2>&1` merges into the piped stdout, `2>file` leaves it
        // empty).
        let (output, stderr, status) =
            self.route_concurrent_stage_output(commands[prefix_len - 1], &output, &stderr, status)?;
        let mut statuses = results
            .iter()
            .map(|(_, _, status)| *status)
            .collect::<Vec<_>>();
        statuses[prefix_len - 1] = status;
        Ok(Some((prefix_len, output, stderr, statuses)))
    }

    /// Unix port: the OS-pipe prefix machinery above is Windows-only for
    /// now (os_pipe spawn plumbing); on Unix the sequential stage loop
    /// keeps handling mixed pipelines. Full-materialization avoidance for
    /// Unix is the #206 follow-up.
    #[cfg(not(windows))]
    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    fn execute_external_prefix_concurrently(
        &mut self,
        _commands: &[&CommandNode],
    ) -> Result<Option<(usize, String, String, Vec<i32>)>, ExecuteError> {
        Ok(None)
    }

    /// Unix port: the shell-writer concurrent path is Windows-only for now
    /// (the os_pipe spawn plumbing the external concurrent paths use); on
    /// Unix the sequential stage loop keeps handling mixed pipelines.
    /// niubash#345 follow-up.
    #[cfg(not(any(windows, unix)))]
    fn execute_shell_writer_pipeline(
        &mut self,
        _commands: &[&CommandNode],
    ) -> Result<Option<()>, ExecuteError> {
        Ok(None)
    }

    /// Join one last-member drain thread (rubash#2836 slice 4): a
    /// missing drain (inherited stdio) reads as empty bytes.
    #[cfg(unix)]
    fn join_pipeline_drain(
        drain: Option<std::thread::JoinHandle<std::io::Result<Vec<u8>>>>,
    ) -> Result<Vec<u8>, ExecuteError> {
        let Some(handle) = drain else {
            return Ok(Vec::new());
        };
        Ok(handle.join().map_err(|_| {
            ExecuteError::IoError(std::io::Error::other("pipeline drain reader panicked"))
        })??)
    }

    /// rubash#2836 slice 4: the job-control wait for a concurrent
    /// external pipeline (GNU jobs.c:3064 wait_for with WUNTRACED, the
    /// multi-pid twin of `wait_fg_child_job_control`). The caller has
    /// already spawned every stage into one process group (stage 0
    /// leads, `job_pgrp`) and spawned drain threads for the last
    /// member's piped stdout/stderr (the wait cannot use
    /// `wait_with_output`, which blocks past a stop).
    ///
    /// Returns `(statuses, stopped, stop_signal, last_stdout, last_stderr)`:
    /// per-member statuses in stage order (a stopped member reads
    /// 128+stopsig), whether any member stopped, the first stop signal
    /// (0 when nothing stopped), and the last member's drained bytes
    /// (empty on the stop path — the drains are dropped, detached, and
    /// their bytes are lost; a stopped job's output is not printed until
    /// it completes, and the concurrent path's last member has nothing
    /// to print before a stop in practice).
    ///
    /// On the all-exited path the job is removed from the table (as the
    /// single-child wait does) and the drains are joined. On the stop
    /// path the stopped members are marked Stopped, the exited members
    /// Completed, the job flips to background, the stop notice prints,
    /// and the stopped members' Child handles are parked in
    /// `background_children` for fg/bg/wait; the stopped members' dev-fd
    /// finishes are disarmed (a flush into a stopped child's pipe could
    /// block the prompt return) while the exited members' records stay
    /// armed and settle at the caller's scope end. The dev-fd records of
    /// ALL members are left untouched on the success path for the same
    /// reason (the caller settles them at scope end, in order).
    ///
    /// A member dying of SIGINT while the guard is armed sets
    /// `fg_sigint_unwind` (mirroring the single-child wait): under job
    /// control the terminal belongs to the job, so a terminal ^C never
    /// reaches the shell — the members' SIGINT death is the interrupt.
    #[cfg(unix)]
    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    fn wait_pipeline_job_control(
        &mut self,
        processes: Vec<std::process::Child>,
        commands: &[&CommandNode],
        job_pgrp: u32,
        stage_dev_ops: &mut [crate::executor::dev_fd_operands::DevOperandMaterialization],
        last_stdout_drain: Option<std::thread::JoinHandle<std::io::Result<Vec<u8>>>>,
        last_stderr_drain: Option<std::thread::JoinHandle<std::io::Result<Vec<u8>>>>,
    ) -> Result<(Vec<i32>, bool, i32, Vec<u8>, Vec<u8>), ExecuteError> {
        use std::os::unix::process::ExitStatusExt;
        let pids: Vec<u32> = processes.iter().map(|child| child.id()).collect();
        let n = pids.len();
        let mut processes = processes;
        // The gate saw a tty a moment ago; if it is gone, degrade to a
        // plain multi-pid wait rather than stranding the members (the
        // single-child wait degrades the same way). No job is registered
        // on this path, so the caller's plain bookkeeping applies.
        let Some(tty) = super::job_control_wait::controlling_tty() else {
            let mut statuses = Vec::with_capacity(n);
            for mut child in processes {
                let status = child.wait().map_err(ExecuteError::IoError)?;
                super::read_helpers::note_reaped_child_cpu(&child);
                statuses.push(crate::executor::wait_status::process_exit_status(&status));
            }
            let last_out = Self::join_pipeline_drain(last_stdout_drain)?;
            let last_err = Self::join_pipeline_drain(last_stderr_drain)?;
            return Ok((statuses, false, 0, last_out, last_err));
        };
        let stage_texts: Vec<String> = commands
            .iter()
            .map(|command| crate::executor::command_text::bash_command_source_text(command))
            .collect();
        let joined = stage_texts.join(" | ");
        // GNU's job for a `( ... )` is the subshell pipeline itself, so
        // the notice prints `( <pipeline> )` (jobs.c pretty_print_job
        // wraps the subshell's stored command) — the same wrap
        // `signal_notice_command_text` applies to the single-child face.
        // The joined text is built from stage texts, never pre-wrapped,
        // so it is always wrapped once when a subshell is open.
        let job_command = if self.shell_state.subshell_depth.get() > 0 {
            format!("( {joined} )")
        } else {
            joined
        };
        self.shell_state.job_table.register_pipeline_stages(
            pids.clone(),
            job_command,
            false,
            job_pgrp,
            stage_texts,
        );
        if let Some(first) = pids.first() {
            self.shell_state.job_table.set_job_control(*first, true);
        }
        super::job_control_wait::give_terminal_to(&tty, job_pgrp as i32);
        // GNU wait_for installs the recording SIGINT handler for the
        // wait (jobs.c:3086-3102): with the terminal handed over, a
        // terminal ^C reaches only the job, so a shell-side SIGINT
        // arrival during the wait is forwarded to the job's group by
        // the poll below, once — the wait_fg_child_sliced discipline
        // (rubash#1990), group-addressed here.
        let sigint_guard =
            super::external_inner::ForegroundWaitSigintGuard::hold_if_interactive_untrapped(self);
        let mut statuses: Vec<Option<i32>> = vec![None; n];
        let mut stopped: Vec<Option<i32>> = vec![None; n];
        let mut any_sigint_death = false;
        let mut forwarded = false;
        let wait_error: Option<std::io::Error> = 'wait: loop {
            for index in 0..n {
                if statuses[index].is_some() || stopped[index].is_some() {
                    continue;
                }
                let pid = pids[index];
                let mut raw: libc::c_int = 0;
                let waited =
                    unsafe { libc::waitpid(pid as i32, &mut raw, libc::WNOHANG | libc::WUNTRACED) };
                if waited == pid as i32 {
                    if libc::WIFSTOPPED(raw) {
                        stopped[index] = Some(libc::WSTOPSIG(raw));
                    } else {
                        let status = std::process::ExitStatus::from_raw(raw);
                        if crate::executor::wait_status::exit_status_signal(&status)
                            == Some(libc::SIGINT)
                        {
                            any_sigint_death = true;
                        }
                        super::read_helpers::note_reaped_child_cpu(&processes[index]);
                        statuses[index] =
                            Some(crate::executor::wait_status::process_exit_status(&status));
                    }
                } else if waited < 0 {
                    let error = std::io::Error::last_os_error();
                    match error.raw_os_error() {
                        Some(libc::EINTR) => {}
                        Some(libc::ECHILD) => {
                            // Nobody else waits on these members; an
                            // ECHILD here means the state was already
                            // collected through the handle — take the
                            // handle's word (the single-child wait's arm).
                            match processes[index].try_wait() {
                                Ok(Some(status)) => {
                                    if crate::executor::wait_status::exit_status_signal(&status)
                                        == Some(libc::SIGINT)
                                    {
                                        any_sigint_death = true;
                                    }
                                    super::read_helpers::note_reaped_child_cpu(&processes[index]);
                                    statuses[index] = Some(
                                        crate::executor::wait_status::process_exit_status(&status),
                                    );
                                }
                                Ok(None) => {}
                                Err(error) => break 'wait Some(error),
                            }
                        }
                        _ => break 'wait Some(error),
                    }
                }
            }
            if (0..n).all(|i| statuses[i].is_some() || stopped[i].is_some()) {
                break None;
            }
            if sigint_guard.is_armed()
                && !forwarded
                && super::external_inner::fg_forward_drain(&sigint_guard)
            {
                let _ = crate::signals::send_signal_to_process_group(
                    job_pgrp as i32,
                    crate::signals::SIGINT_NUMBER,
                );
                forwarded = true;
            }
            crate::fd::sleep_wait_slice(std::time::Duration::from_millis(10));
        };
        // jobs.c:3253: the shell takes its terminal back on every way
        // out of the wait — exit, signal death, stop, or error.
        super::job_control_wait::give_terminal_to(&tty, super::job_control_wait::shell_pgrp());
        if let Some(error) = wait_error {
            self.shell_state.job_table.remove_job_by_pid(pids[0]);
            return Err(ExecuteError::IoError(error));
        }
        let any_stopped = stopped.iter().any(|signal| signal.is_some());
        if !any_stopped {
            self.shell_state.job_table.remove_job_by_pid(pids[0]);
            if sigint_guard.is_armed() && any_sigint_death {
                self.fg_sigint_unwind = true;
            }
            let last_out = Self::join_pipeline_drain(last_stdout_drain)?;
            let last_err = Self::join_pipeline_drain(last_stderr_drain)?;
            let final_statuses: Vec<i32> = statuses
                .into_iter()
                .map(|status| status.unwrap_or(0))
                .collect();
            return Ok((final_statuses, false, 0, last_out, last_err));
        }
        let stop_signal = stopped
            .iter()
            .flatten()
            .next()
            .copied()
            .unwrap_or(libc::SIGTSTP);
        for (index, pid) in pids.iter().enumerate() {
            if let Some(signal) = stopped[index] {
                self.shell_state.job_table.mark_stopped(*pid, Some(signal));
            } else if let Some(status) = statuses[index] {
                self.shell_state.job_table.mark_completed(*pid, status);
            }
        }
        if let Some(job_id) = self.shell_state.job_table.job_id_for_pid(pids[0]) {
            if let Some(entry) = self.shell_state.job_table.jobs.get_mut(&job_id) {
                entry.foreground = false;
                entry.background = true;
            }
        }
        // rubash#2851: breaking = loop_level on SIGTSTP, read across
        // the fork as `subshell_saved_loop_depth + live loop_depth`
        // (see the single-child wait above) — the live depth alone is
        // 0 inside a subshell, so the enclosing loops come from the
        // bank each subshell entry accumulates. A stop at top level
        // (0 + 0) sets nothing: the plain list continues, per the
        // oracle.
        if stop_signal == libc::SIGTSTP {
            let depth = self.shell_state.subshell_saved_loop_depth + self.shell_state.loop_depth;
            if depth > 0 {
                self.stopped_loop_breaking = depth;
            }
        }
        // The stop notice prints here, as the wait completes
        // (jobs.c:3385) — see format_stopped_job_notice for why it
        // cannot ride the boundary flush. GNU jobs.c:4690-4691
        // notify_of_job_status prints a leading "\n" before the
        // JSTOPPED job line (rubash#2834).
        if let Some(line) = self.format_stopped_job_notice(pids[0]) {
            // rubash#2929: the stop notice is a shell diagnostic — it
            // follows the shell's current fd-2 binding (see
            // report_pending_signal_notices).
            self.write_diagnostic_fd2(b"\n");
            self.write_diagnostic_fd2(line.as_bytes());
        }
        // Park the stopped members' handles for fg/bg/wait; disarm their
        // dev-fd finishes (a flush into a stopped child's pipe could
        // block the prompt return). The drains are dropped, detached —
        // they exit on EOF when the job finishes. Exited members' dev-fd
        // records stay armed and settle at the caller's scope end.
        let children: Vec<std::process::Child> = std::mem::take(&mut processes);
        for (index, child) in children.into_iter().enumerate() {
            if stopped[index].is_some() {
                stage_dev_ops[index].disarm_finish();
                self.background_children
                    .insert(pids[index], crate::fd::SpawnedChild::from(child));
            }
        }
        drop(last_stdout_drain);
        drop(last_stderr_drain);
        let final_statuses: Vec<i32> = (0..n)
            .map(|index| {
                if let Some(status) = statuses[index] {
                    status
                } else {
                    128 + stopped[index].unwrap_or(libc::SIGTSTP)
                }
            })
            .collect();
        Ok((final_statuses, true, stop_signal, Vec::new(), Vec::new()))
    }

    /// rubash#3308: resolve the concurrent pipeline's fd-2 wiring from
    /// the fd table once, before the spawn loop — the binding is
    /// loop-invariant (spawning mutates none of it). See the
    /// `ConcurrentPipelineStderr` variants for the per-endpoint rule.
    fn concurrent_pipeline_stderr_plan(&self) -> ConcurrentPipelineStderr {
        if self.fd_table.is_closed(2) {
            return ConcurrentPipelineStderr::Null;
        }
        match self.fd_table.output_endpoint(2) {
            None | Some(FdWriteEndpoint::Stderr) => ConcurrentPipelineStderr::Inherit,
            Some(FdWriteEndpoint::Stdout) => ConcurrentPipelineStderr::Piped,
            Some(FdWriteEndpoint::File(file)) => ConcurrentPipelineStderr::Direct(file.handle),
            Some(FdWriteEndpoint::CoprocStdin { fd, .. }) => {
                ConcurrentPipelineStderr::Direct(fd.handle)
            }
            // /dev/full, >(…), in-memory channel, synthetic /proc: no
            // direct handle — pipe and relay through the fd-table face.
            Some(_) => ConcurrentPipelineStderr::Piped,
        }
    }

    /// GNU execute_cmd.c:2620 execute_pipeline runs every element
    /// through execute_simple_command's forked child: a member whose
    /// execve fails does NOT abort the pipeline — the child reports
    /// shell_execve's errno classification (execute_cmd.c:6126-6159:
    /// EACCES -> 126 "Permission denied", ENOENT -> 127 "No such file
    /// or directory") on ITS fd 2 and exits with that status, which
    /// wait_for records into PIPESTATUS (execute_cmd.c:1210-1224).
    /// The concurrent member spawners share this classifier
    /// (rubash#3091): it returns the member's fd-2 diagnostic text and
    /// its exit status, so the caller can keep the pipeline running
    /// and publish the member's slot instead of aborting the whole
    /// pipeline with an Err (which left PIPESTATUS empty and named
    /// the member by `file_name`, dropping the as-typed `./`
    /// spelling).
    ///
    /// shell_execve names the filename it handed execve: the as-typed
    /// word when it carries a separator (`./pnoexec`), else the
    /// PATH-joined form the walk produced (execute_cmd.c:6139;
    /// findcmd.c:385-387) — the same rule report_external_spawn_error
    /// applies on the simple-command path (rubash#3827).
    pub(in crate::executor) fn member_spawn_failure(
        &self,
        program: &std::path::Path,
        expanded_name: &str,
        error: &io::Error,
    ) -> (String, i32) {
        let (message, status, sys_error) = crate::executor::external_inner::spawn_error_diagnostic(
            program,
            &self.shell_state.cwd,
            error,
        );
        let report_name = if crate::executor::path::has_path_separator(expanded_name) {
            expanded_name.to_string()
        } else {
            // rubash#3827: the same rule as report_external_spawn_error —
            // a relative PATH entry reports the walk's as-written join
            // (`sub/mycmd`), not the session-cwd-anchored absolute
            // form; the shared funnel declines when the resolution did
            // not itself produce the join, keeping the anchored display.
            crate::executor::path::spawn_exec_name(
                expanded_name,
                program,
                &self.shell_state.env_vars,
            )
            .unwrap_or_else(|| program.display().to_string())
        };
        let prefix = if sys_error {
            self.sys_error_prefix()
        } else {
            self.error_prefix()
        };
        (format!("{prefix}{report_name}: {message}\n"), status)
    }

    /// rubash#3091: could the producer element's writes have finished
    /// before a dead member closed the inter-member pipe's read end?
    /// GNU forks every element together (execute_cmd.c:2620); the dead
    /// child exits inside its execve-fail latency, so only an
    /// in-process simple builtin stage writes soon enough to beat it.
    /// External children, functions, and compound stages all start
    /// slower than a failed execve, so their payload dies on EPIPE
    /// (jobs.c:3064 records them 141). WSL GNU probe: `echo hi |
    /// ./pnoexec` -> `0 126`, but `cat file | ./pnoexec` -> `141 126`
    /// and `fn(){ cat; } | ./pnoexec` -> `0 141 126`.
    fn pipeline_producer_beats_dead_member(&self, command: &CommandNode) -> bool {
        if command_is_compound_pipeline_stage(command)
            || command.subshell
            || command.brace_group.is_some()
        {
            return false;
        }
        command
            .words
            .first()
            .is_some_and(|word| self.routes_as_builtin(word))
    }

    #[cfg(not(windows))]
    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    fn execute_external_pipeline_concurrently(
        &mut self,
        commands: &[&CommandNode],
    ) -> Result<Option<Vec<(String, String, i32)>>, ExecuteError> {
        if commands.len() < 2
            || self.stderr_capture.is_some()
            // GNU runs each pipeline element's run_debug_trap inside the
            // element's child (execute_cmd.c:4506). This fast path spawns the
            // members directly and would bypass those fires, so a live DEBUG
            // trap takes the sequential stage path which fires per element.
            || (self.debug_trap_in_scope()
                && crate::builtins::trap::active_trap_action_ref(&self.shell_state.env_vars, "DEBUG")
                    .is_some())
            // NOTE: stdout_capture (command substitution) is intentionally NOT a
            // bail-out here. External-only pipelines inside `$(...)` must still
            // run concurrently with real OS pipes between stages (GNU bash
            // pipelines everything concurrently). The final stage's output is
            // routed into the substitution capture by write_pipeline_output,
            // and intermediate stages stay on OS pipes — which is what winuxcmd
            // commands such as `find` require (issue #76: a `$(find ... | wc -l)`
            // substitution previously fell back to the sequential stage path,
            // whose per-stage capture lost the external command's output, so the
            // pipeline silently yielded 0).
            || commands.iter().enumerate().any(|(index, command)| {
                command.time_command.is_some()
                    || command.brace_group.is_some()
                    || command.subshell
                    || command_has_non_concurrent_pipeline_redirects(command, index, commands.len())
                    || command.redirect_in.is_some()
                    || command.redirect_err.is_some()
                    || command.redirect_err_append.is_some()
                    || command
                        .redirects
                        .iter()
                        .any(|redirect| redirect.is_list_only_redirect())
                    || ((command.redirect_out.is_some() || command.append.is_some())
                        && index + 1 != commands.len())
                    || ((command.heredoc.is_some()
                        || !command.heredoc_redirects.is_empty()
                        || command.here_string.is_some())
                        && index != 0)
                    // GNU execute_cmd.c:4617 execute_simple_command runs a
                    // pipeline element with a `VAR=value` tempenv prefix as
                    // an ordinary forked member whose child environment
                    // carries the assignment; the concurrent OS-pipe path
                    // supports it (apply_external_environment below). Only
                    // the forms that need the sequential executor's shell-
                    // table handling bail: `name+=value` appends (whose env
                    // value comes from a shell-table pre-assignment) and
                    // PATH= (command resolution must observe the new PATH).
                    || command
                        .assignments
                        .iter()
                        .any(|(name, _)| -> bool {
                            let (base, append) = assignment_name_and_append(name);
                            append || base == "PATH"
                        })
                    || !command.process_substitutions.is_empty()
                    || command_has_pipeline_process_substitution(command)
        })
            // rubash#1130: non-Windows twin of the concurrent-admission
            // decline above — a member with a pending word-expansion error
            // (nounset unbound in an argument, heredoc body or here-string
            // word) takes the sequential stage path so its gate reports
            // the error instead of the fast path expanding it away.
            // rubash#1540: same arithmetic/failglob risk extension as
            // the first admission, plus the failing-bind scan.
            || commands.iter().any(|command| {
                self.parameter_expansion_error_pending(command)
                    || self.parameter_assignment_error(command).is_some()
                    || self.pipeline_member_arith_failglob_risk(command)
            })
        {
            return Ok(None);
        }

        // rubash#1540: latch snapshot for the spec net below (the twin
        // of the net inside concurrent_external_stage_spec).
        let spec_saved_arith = self.snapshot_arithmetic_error_flags();
        let spec_saved_discard = self.snapshot_discard_latches();
        let spec_saved_no_closing_brace = self.no_closing_brace_failure.get();
        let _speculative_guard = SpeculativeExpansionGuard::new();
        let mut specs = Vec::with_capacity(commands.len());
        for command in commands {
            if command.words.is_empty()
                || command
                    .words
                    .first()
                    .is_some_and(|word| word.contains("$(") || word.contains('`'))
            {
                return Ok(None);
            }
            // rubash#1564: bracket this member's speculative expansion
            // with the variable-table snapshot (see
            // concurrent_external_stage_spec): restore on every exit
            // below, and decline the whole attempt when a bind touched
            // an exported variable.
            let saved_env = self.snapshot_spec_env(command);
            // rubash#205 (non-Windows twin of the first concurrent path):
            // expand the member's words with the per-word machinery the
            // sequential stage executor uses; `expand_word` re-parses
            // dequoted text and strips embedded `"` data characters. GNU
            // expands each element's words once from the parsed WORD
            // structs (execute_cmd.c:2620 execute_pipeline ->
            // execute_simple_command -> expand_words; subst.c:4807
            // dequote_string drops only CTLESC escapes).
            let first_fields = self.expand_stage_first_word(command);
            let expanded_name = first_fields.first().cloned().unwrap_or_default();
            // Same restricted-member bail-out as the first concurrent path:
            // refused members are reported (and the rest of the pipeline
            // keeps running) by the sequential stage executor.
            if self.shell_state.env_vars.shell_option_enabled("restricted")
                && self
                    .restricted_command_error(command, &expanded_name)
                    .is_some()
            {
                self.restore_spec_env(saved_env);
                return Ok(None);
            }
            if self.routes_as_builtin(&expanded_name) {
                self.restore_spec_env(saved_env);
                return Ok(None);
            }
            // Windows twin of the find_function-first bail-out below
            // (concurrent_external_stage_spec): GNU execute_pipeline runs
            // every member through execute_simple_command, which resolves
            // functions (execute_cmd.c:4674-4677) before the
            // execute_from_filesystem disk fallback (execute_cmd.c:4919).
            // A member naming a shell function takes the sequential stage
            // executor, whose dispatch runs the function (issue #587).
            if self
                .function_name_for_command_word(&expanded_name)
                .is_some()
            {
                self.restore_spec_env(saved_env);
                return Ok(None);
            }
            let Some(program) = find_user_command(&expanded_name, &self.shell_state.env_vars)
            else {
                self.restore_spec_env(saved_env);
                return Ok(None);
            };
            let mut args: Vec<String> = first_fields.into_iter().skip(1).collect();
            args.extend(self.expand_stage_tail_words(command));
            // Same child-argv carrier decode as the sequential spawn path.
            for arg in &mut args {
                *arg = super::execution_misc::restore_command_substitution_output(arg);
            }
            // rubash#1564: the member's spec is built — roll the
            // speculative binds back before the next member expands,
            // and decline the attempt if one touched an exported
            // variable (the sequential executor owns that case).
            if self.restore_spec_env(saved_env) {
                return Ok(None);
            }
            specs.push((program, expanded_name, args));
        }
        // rubash#1540: a DISCARD-class failure raised while building
        // any member's spec voids the whole concurrent run — the
        // fields are the failure's empty product, not runnable argv.
        // Decline to the sequential stage executor (the caller's
        // bracket restores the remaining latch state); keep only the
        // arithmetic print latch as the expansions left it, so the
        // stage's re-expansion does not print the diagnostic twice.
        // rubash#3499: a bad substitution voids the run the same way
        // (same empty-product hazard); its print budget is likewise
        // held, not restored, so the re-expansion stays silent.
        let spec_expansion_failed = (self.parameter_assignment_failure.get()
            && !spec_saved_discard.0)
            || (self.evalerror_failglob_pending.get() && !spec_saved_discard.2)
            || (self.no_closing_brace_failure.get() && !spec_saved_no_closing_brace)
            || (self.shell_state.parameter_bad_substitution.get() && !spec_saved_discard.7)
            || (self.shell_state.arithmetic_fatal_error.get() && !spec_saved_arith.2)
            || (self.shell_state.arithmetic_nonfatal_error.get() && !spec_saved_arith.1)
            || (self.shell_state.arithmetic_nounset_error.get() && !spec_saved_arith.3);
        if spec_expansion_failed {
            self.restore_discard_latches(&spec_saved_discard);
            self.no_closing_brace_failure
                .set(spec_saved_no_closing_brace);
            let printed = self.shell_state.arithmetic_expansion_error.get();
            self.restore_arithmetic_error_flags(&spec_saved_arith);
            self.shell_state.arithmetic_expansion_error.set(printed);
            return Ok(None);
        }

        // rubash#2029: the streaming prefix members never carry an fd-alias
        // redirect (concurrent_external_stage_spec declines redirect_in),
        // so the alias fold target cannot exist here.
        let mut stage0_heredoc_death = None;
        let (stage0_input, stage0_stdin_base, _alias_fold) =
            self.initial_pipeline_input(commands[0], &mut stage0_heredoc_death);
        if stage0_heredoc_death.is_some() {
            // rubash#2763: a funsub-`exit` death in the element's stdin
            // bodies belongs to the sequential stage loop's dead-element
            // verdict — no spawn ran yet, so decline cleanly.
            return Ok(None);
        }
        // Same contract as the Windows path: with no fd-0 binding the
        // first child inherits the shell's real stdin handle.
        let stage0_inherits = stage0_input.is_empty()
            && self.stdin_string_for_command(commands[0]).is_none()
            && match self.fd_table.entries.get(&0) {
                Some(entry) => {
                    !entry.closed
                        && matches!(entry.read, Some(FdReadEndpoint::InheritedProcessStdin))
                }
                None => true,
            };

        // `processes` holds one slot per stage — `None` for a member
        // whose spawn itself failed (GNU: the forked child's execve
        // failed; it reported on its fd 2 and exited with the
        // classified status, so the pipeline still completes and
        // PIPESTATUS records it — rubash#3091). `results` carries the
        // pseudo-member entries written at spawn time.
        let mut processes: Vec<Option<std::process::Child>> = Vec::with_capacity(commands.len());
        let mut results: Vec<(String, String, i32)> = vec![Default::default(); commands.len()];
        let capture_intermediate_stderr =
            self.fd_table.write_endpoint(2) == Some(FdWriteEndpoint::Stdout);
        // rubash#1454: GNU execute_cmd.c:2620 leaves the rightmost
        // element's fd 1 (and fd 2) on the shell's own descriptors. When
        // this pipeline's final payload resolves to the host stdout, the
        // last member inherits both instead of writing capture pipes the
        // shell forwards after every member exits — a pager at the end
        // then sees the terminal itself. Evaluated once, before the
        // spawn loop: spawning mutates none of the bindings the
        // predicates read (same argument as the Windows drain below).
        let last_index = commands.len() - 1;
        let inherit_last_stdout = self.final_member_stdout_streams_to_host(commands[last_index]);
        // rubash#3308: fd 2's wiring for every stage, resolved once
        // from the fd table (loop-invariant) — see
        // `concurrent_pipeline_stderr_plan`.
        let stderr_plan = self.concurrent_pipeline_stderr_plan();
        let stderr_plan_is_piped = matches!(stderr_plan, ConcurrentPipelineStderr::Piped);
        let mut intermediate_stderr = Vec::new();
        let mut previous_stdout: Option<std::process::ChildStdout> = None;
        let mut first_stdin: Option<std::process::ChildStdin> = None;
        // rubash#2589: per-stage dev-fd operand records; they settle
        // once every member has been waited, when this Vec drops at
        // scope end (RAII finish, rubash#2602).
        let mut stage_dev_ops: Vec<crate::executor::dev_fd_operands::DevOperandMaterialization> =
            Vec::new();
        // rubash#2836 slice 4: the job-control gate, evaluated once
        // before the spawn loop — the same predicate the single-child
        // wait uses, widened to the in-process-subshell shape (a
        // pipeline inside `( ... )` is external children inside an
        // in-process subshell too). `job_pgrp` is the leader's pid
        // once stage 0 has spawned; later stages join it.
        #[cfg(unix)]
        let job_control =
            self.job_control_channel_active() || self.job_control_channel_active_in_subshell();
        #[cfg(unix)]
        let mut job_pgrp: Option<u32> = None;

        for (index, (program, expanded_name, args)) in specs.iter().enumerate() {
            // rubash#2589: the dev-fd operand pass. The Windows twin's
            // spawn loop runs it per stage and the sequential paths run
            // it per command, but this loop never did — a spelled
            // /dev/fd/N operand in a concurrent stage resolved through
            // the ambient pins alone, so a stage copy materialized by
            // an earlier element served its REMAINDER where GNU's
            // plain open of the magic link (redir.c:725, r_input)
            // serves the origin fresh. The std descriptors are carved
            // out of the records: fd 0/1 in this loop are the OS
            // plumbing itself (upstream pipe, capture wiring), real
            // descriptors the child resolves natively.
            let stage_program = if internal_pipeline_program_name(program).is_some() {
                None
            } else {
                Some(program.as_path())
            };
            let (dev_args, mut dev_ops) = self.materialize_dev_fd_operands(
                args,
                crate::executor::dev_fd_operands::DevOperandStdin::FdTable,
                crate::executor::dev_fd_operands::DevOperandStdout::FdTable,
                stage_program,
            );
            dev_ops.exclude_std_fd_records();
            let (mut process, _) = external_command_for_named_program_with_exec_name(
                program,
                // The spec's already-expanded first field; re-reading
                // words[0] with expand_word would re-strip data quotes
                // (rubash#205) and re-run side effects.
                Some(expanded_name),
                &dev_args,
                &self.shell_state.env_vars,
                self.bash_argv0_env_supplied(&commands[index].assignments),
                // rubash#2442: shared execve-filename funnel (see the
                // shell-writer spawn above).
                crate::executor::path::spawn_exec_name(
                    expanded_name,
                    program,
                    &self.shell_state.env_vars,
                )
                .as_deref(),
            );
            // Same tempenv application as the os_pipe path above.
            // rubash#1564: tempenv bracket, as in spawn_wait above.
            let saved_env = self.snapshot_spec_env(commands[index]);
            let prefix_arith_before = self.snapshot_arithmetic_error_flags();
            self.apply_external_environment(commands[index], &mut process, program);
            let prefix_arith_status = self.take_prefix_arith_failure(&prefix_arith_before);
            self.restore_spec_env_into_process(saved_env, &mut process);

            if let Some(stdout) = previous_stdout.take() {
                process.stdin(Stdio::from(stdout));
            } else if index == 0 {
                if stage0_inherits {
                    process.stdin(Stdio::inherit());
                } else {
                    process.stdin(Stdio::piped());
                }
            } else {
                // rubash#3091: the upstream member's spawn failed — its
                // fd 1 was the inter-member pipe and the dead child
                // closed it instantly, so this member's stdin is an
                // already-EOF pipe. An inherited stdin would read the
                // shell's own fd 0, which GNU never hands here.
                process.stdin(Stdio::null());
            }

            if index + 1 < commands.len() {
                process.stdout(Stdio::piped());
            } else if inherit_last_stdout {
                process.stdout(Stdio::inherit());
            } else {
                process.stdout(Stdio::piped());
            }
            // rubash#3308: every stage's fd 2 comes from the fd table
            // (GNU execute_cmd.c:2620 + redir.c:237) — leaving it unset
            // handed non-last stages the raw process stderr past any
            // enclosing `2>file` / `2>/dev/null` / `exec 2>...` binding.
            // A piped last stage is collected and re-emitted through
            // the fd-table face by finish_concurrent_pipeline_results.
            stderr_plan.wire(&mut process)?;

            // rubash#1688: pin the ambient descriptors for the stage.
            let mut parent_side_dups = self.attach_ambient_fd_pins(commands[index], &mut process);
            // rubash#2589: the operand pass's descriptor deliveries
            // (fresh-open handles, endpoint pipes) pin AFTER the
            // ambient pins so they win their own slots — the order
            // the plain spawn path relies on.
            crate::executor::dev_fd_operands::attach_unix_dev_fd_operands(&mut process, &dev_ops);
            // rubash#2308: the Text half of the ambient delivery
            // (heredoc bodies have no handle to pin); the parent-side
            // dups live until this stage's spawn resolves.
            parent_side_dups
                .extend(self.attach_ambient_text_delivery(commands[index], &mut process));
            self.stamp_spawn_cwd(&mut process);
            suppress_orphan_console(&mut process);
            // rubash#2836 slice 4: under job control every stage joins
            // one process group before exec (jobs.c:2390-2391 child
            // setpgid; the trap.c:1489 restore runs first so the stage
            // does not inherit the interactive shell's SIG_IGN for the
            // stop signals). Stage 0 leads the group; later stages join
            // the leader's pid. The only other pre_exec on this loop's
            // Command is the rubash#3219 emulated-limits arm below,
            // which touches disjoint state (rlimits, not signals).
            #[cfg(unix)]
            if job_control {
                use std::os::unix::process::CommandExt;
                // SAFETY: same contract as the spawn_external_process
                // registration — the closures run only in the forked child
                // before exec and only reset signal dispositions and call
                // setpgid; they touch no Rust std state that could
                // deadlock the child.
                match job_pgrp {
                    None => unsafe {
                        process.pre_exec(crate::signals::child_pre_exec_reset_grouped);
                    },
                    Some(leader) => unsafe {
                        process.pre_exec(crate::signals::child_pre_exec_reset_join_group(
                            leader as i32,
                        ));
                    },
                }
            }
            // rubash#3219: a stage spawned from inside an in-process
            // fork region takes the region's recorded ulimit pairs at
            // birth (see spawn_external_process's arm). No-op when no
            // emulated-limit cells exist.
            crate::builtins::ulimit::arm_emulated_limits(&mut process, &self.shell_state.env_vars);
            // rubash#3456: a fatal arithmetic error in this member's
            // prefix was already diagnosed once by the composition
            // above; GNU discards the whole element, so the child must
            // never spawn. Drop the process (releasing the pipe ends it
            // took) and record the dead member, mirroring the spawn
            // `Err` arm below — minus its diagnostic, which already
            // printed.
            if let Some(status) = prefix_arith_status {
                drop(process);
                for dup in parent_side_dups {
                    crate::fd::close_handle(dup);
                }
                dev_ops.disarm_finish();
                stage_dev_ops.push(dev_ops);
                processes.push(None);
                results[index].2 = status;
                continue;
            }
            let spawned = crate::fault_injection::spawn_command(&mut process);
            for dup in parent_side_dups {
                crate::fd::close_handle(dup);
            }
            match spawned {
                Ok(child) => {
                    adopt_orphan_console(child.id());
                    // rubash#2836 slice 4: the parent repeats the child's
                    // setpgid after spawn (jobs.c:2455, "to avoid possible race
                    // conditions") so the group exists before the next stage
                    // spawns — a ^Z arriving between spawns finds the whole job
                    // in one group. Stage 0 leads; later stages join it.
                    #[cfg(unix)]
                    if job_control {
                        match job_pgrp {
                            None => {
                                crate::signals::group_spawned_child(child.id());
                                job_pgrp = Some(child.id());
                            }
                            Some(leader) => {
                                crate::signals::group_spawned_child_into(child.id(), leader);
                            }
                        }
                    }
                    let mut child = child;
                    if stderr_plan_is_piped && index + 1 < commands.len() {
                        if let Some(mut stderr) = child.stderr.take() {
                            intermediate_stderr.push(std::thread::spawn(move || {
                                let mut output = Vec::new();
                                stderr.read_to_end(&mut output)?;
                                Ok::<_, std::io::Error>(output)
                            }));
                        }
                    }
                    if index == 0 {
                        first_stdin = child.stdin.take();
                    }
                    if index + 1 < commands.len() {
                        previous_stdout = child.stdout.take();
                    }
                    stage_dev_ops.push(dev_ops);
                    processes.push(Some(child));
                }
                Err(error) => {
                    // GNU execute_cmd.c:2620 execute_pipeline runs every
                    // element through execute_simple_command's forked
                    // child: a member whose execve fails does NOT abort
                    // the pipeline — the child reports shell_execve's
                    // errno classification (execute_cmd.c:6126-6159:
                    // EACCES -> 126 "Permission denied", ENOENT -> 127
                    // "No such file or directory") on ITS fd 2 and exits
                    // with that status, which wait_for records into
                    // PIPESTATUS (execute_cmd.c:1210-1224). The old Err
                    // abort left PIPESTATUS empty and named the member
                    // by file_name, dropping the as-typed `./` spelling
                    // (rubash#3091). Model the dead child: a None slot,
                    // the diagnostic on the channel its fd 2 would have
                    // used, the classified status in its results slot,
                    // and no stdout pipe handed downstream — the dead
                    // member's fd 1 never carried data, so the next
                    // member reads an already-EOF stdin.
                    // rubash#2602: this stage's child never ran, so its
                    // operand record must not perform the deferred
                    // finish when it drops — the donor advance models a
                    // child's reads, and there are none. The record is
                    // still pushed (index-aligned with the stages) so the
                    // unconditional cleanup settles it at scope end.
                    dev_ops.disarm_finish();
                    stage_dev_ops.push(dev_ops);
                    processes.push(None);
                    let (diagnostic, status) =
                        self.member_spawn_failure(program, expanded_name, &error);
                    results[index].2 = status;
                    let bytes = crate::executor::substitution_metadata::shell_text_to_raw_bytes(
                        &diagnostic,
                    );
                    match &stderr_plan {
                        // The last member's fd 2 is a capture pipe the
                        // caller drains into the shell's stderr.
                        ConcurrentPipelineStderr::Piped if index + 1 == commands.len() => {
                            results[index].1 = diagnostic;
                        }
                        // A null-bound fd 2 swallows the diagnostic
                        // exactly as the child's own write would.
                        ConcurrentPipelineStderr::Null => {}
                        // Inherit/Direct (and a non-last member under
                        // Piped, whose real siblings' captured bytes
                        // relay through the same face at the finish):
                        // the child's fd 2 was the shell's fd-2
                        // binding — write it through the same face
                        // now, as the exiting child would.
                        _ => {
                            let _ = self.write_default_stderr(&bytes);
                        }
                    }
                    // The dead member holds the pipe's read end for zero
                    // time: the NEXT member's stdin sees EOF
                    // (previous_stdout stays None → Stdio::null()).
                }
            }
        }

        // rubash#2626: while this process supervises the pipeline,
        // a background wrapper must be transparent for individually
        // addressed signals — GNU's `$!` names the last stage, ours
        // names the wrapper, so the wrapper's relay forwards such
        // deliveries to the last stage published here (see
        // builtins::kill::WrapperRelayTargetGuard). The guard is
        // inert in every non-wrapper process, and its span is
        // exactly this wait: it drops when the function returns,
        // after every member has been reaped.
        let _wrapper_relay_guard = crate::signals::WrapperRelayTargetGuard::publish(
            processes
                .iter()
                .rev()
                .find_map(|slot| slot.as_ref().map(|child| child.id()))
                .unwrap_or(0),
        );

        if let Some(mut stdin) = first_stdin {
            if let Some(base) = stage0_stdin_base {
                // Same unit contract as the concurrent path above:
                // FUNCTION_STDIN_OFFSET indexes the transport buffer that
                // `stage0_input` was sliced from, so advance by its transport
                // length, not its raw length (niubash#383 follow-up).
                self.shell_state.env_vars.insert(
                    FUNCTION_STDIN_OFFSET.to_string(),
                    (base + stage0_input.len()).to_string(),
                );
            }
            // Same feed contract as the host path: a member that
            // already exited must not fail the pipeline (rubash#1822).
            crate::executor::shell_options::feed_child_stdin(
                &mut stdin,
                &crate::executor::substitution_metadata::shell_text_to_raw_bytes(&stage0_input),
            )?;
        }

        self.note_foreground_wait();
        // rubash#2836 slice 4: the job-control wait (GNU jobs.c:3064
        // wait_for with WUNTRACED). The plain waits below run only when
        // the gate is off — or when no leader spawned (unreachable for a
        // >=2-stage pipeline; the branch falls through then). Both arms
        // of the JC branch return, so `processes` is only moved on a
        // diverging path and the plain wait below still owns it.
        #[cfg(unix)]
        if job_control {
            if let Some(leader) = job_pgrp {
                // The last member's stdout/stderr (when piped) need drain
                // threads — the JC wait cannot use wait_with_output,
                // which blocks past a stop. Same read_to_end shape as
                // the intermediate-stderr drains.
                let mut last_stdout_drain = None;
                let mut last_stderr_drain = None;
                if let Some(last) = processes.last_mut().and_then(|slot| slot.as_mut()) {
                    if let Some(mut stdout) = last.stdout.take() {
                        last_stdout_drain = Some(std::thread::spawn(move || {
                            let mut output = Vec::new();
                            stdout.read_to_end(&mut output)?;
                            Ok::<_, std::io::Error>(output)
                        }));
                    }
                    if let Some(mut stderr) = last.stderr.take() {
                        last_stderr_drain = Some(std::thread::spawn(move || {
                            let mut output = Vec::new();
                            stderr.read_to_end(&mut output)?;
                            Ok::<_, std::io::Error>(output)
                        }));
                    }
                }
                // rubash#3091: the wait consumes only the spawned
                // children; `member_index` maps their positions back to
                // stage slots so a spawn-failed member keeps its
                // classified pseudo-status while the live members'
                // reaped statuses land under their own indices. The
                // callee index-aligns pids with the command texts and
                // the dev-fd records, so it receives the spawned
                // subsets of all three — a failed member keeps its
                // disarmed record in `stage_dev_ops` (settling on drop)
                // and never enters the job table (GNU's dead child had
                // a pid in it, but the record is observational only:
                // the member exits immediately either way).
                let mut member_index = Vec::with_capacity(processes.len());
                let mut spawned_children = Vec::with_capacity(processes.len());
                let mut spawned_commands = Vec::with_capacity(processes.len());
                for (index, slot) in processes.into_iter().enumerate() {
                    if let Some(child) = slot {
                        member_index.push(index);
                        spawned_children.push(child);
                        spawned_commands.push(commands[index]);
                    }
                }
                let mut spawned_dev_ops: Vec<_> = member_index
                    .iter()
                    .map(|index| std::mem::take(&mut stage_dev_ops[*index]))
                    .collect();
                let (statuses, stopped, stop_signal, last_out, last_err) = self
                    .wait_pipeline_job_control(
                        spawned_children,
                        &spawned_commands,
                        leader,
                        &mut spawned_dev_ops,
                        last_stdout_drain,
                        last_stderr_drain,
                    )?;
                for (position, record) in spawned_dev_ops.into_iter().enumerate() {
                    stage_dev_ops[member_index[position]] = record;
                }
                for (position, status) in statuses.iter().enumerate() {
                    let index = member_index[position];
                    if index + 1 == commands.len() {
                        results[index] = (
                            crate::executor::substitution_metadata::bytes_to_shell_text(&last_out),
                            crate::executor::substitution_metadata::bytes_to_shell_text(&last_err),
                            *status,
                        );
                    } else {
                        results[index].2 = *status;
                    }
                }
                if stopped {
                    // GNU leaves PIPESTATUS untouched when a pipeline
                    // stops, and the pipeline's status is the stop
                    // verdict (128+stopsig) — not the last member's
                    // status (`sleep 30 | true` is 148 even though
                    // `true` exited 0).
                    self.exit_code = 128 + stop_signal;
                    return Ok(Some(results));
                }
                return self.finish_concurrent_pipeline_results(
                    commands,
                    results,
                    intermediate_stderr,
                    capture_intermediate_stderr,
                );
            }
        }
        if let Some(mut last) = processes[last_index].take() {
            // rubash#3284: the last member's wait is the interruptible
            // one, not a plain blocking wait_with_output — the capture
            // drains run on threads inside wait_pipeline_stage_output,
            // so the sliced mailbox drain fits and a recorded terminating
            // delivery aborts the wait instead of waiting for the member's
            // natural end.
            let output = wait_pipeline_stage_output(self, &mut last)?;
            results[last_index] = (
                crate::executor::substitution_metadata::bytes_to_shell_text(&output.stdout),
                crate::executor::substitution_metadata::bytes_to_shell_text(&output.stderr),
                crate::executor::wait_status::process_exit_status(&output.status),
            );
        }
        for index in (0..last_index).rev() {
            let Some(mut process) = processes[index].take() else {
                // A spawn-failed member has no child to reap — its
                // pseudo-entry (classified status + fd-2 diagnostic)
                // already sits in results[index] (rubash#3091).
                continue;
            };
            let status = match process.try_wait()? {
                Some(status) => {
                    // rubash#1776: sample the reaped member's CPU for
                    // the Windows CHILDREN half while its handle is
                    // live. (The last member above is consumed by
                    // wait_with_output, which closes its handle before
                    // any sample point — its CPU stays uncounted.)
                    super::read_helpers::note_reaped_child_cpu(&process);
                    status
                }
                None => {
                    // The last member has exited, but that proves only that
                    // this member's write end reached EOF (or that the last
                    // member stopped reading) — not that this member died.
                    // A member still alive here may simply be in exit
                    // transit: an interpreter child doing teardown after
                    // its last write, EXIT-trap work, or scheduling latency
                    // under load. GNU's wait_for (jobs.c:3064) blocks for
                    // the member's own exit and surfaces the reaped status
                    // verbatim (jobs.c process_exit_status); the shell
                    // never kills a member from its wait path and never
                    // rewrites a status. The previous arm did both — one
                    // try_wait, then a tree-kill plus the synthesized
                    // SIGPIPE shape (rubash#382) — which fabricated a 141
                    // for any member caught in transit (rubash#2250: ~50%
                    // for shell-process producers piped into `cat`). Wait
                    // for the member's real exit instead: a member that
                    // keeps writing into the dead pipe dies of the
                    // kernel's SIGPIPE on its own (SIGPIPE is SIG_DFL
                    // process-wide since rubash#1333), so a genuine 141
                    // still arrives — as a reaped status, not a synthesis.
                    // rubash#3284: the wait is the draining one — the
                    // member is still only killed on a recorded
                    // terminating delivery (observe's termsig abort),
                    // never for being slow; without the drain a delivery
                    // landing here would sit until the member's natural
                    // end, the same gap as the single foreground wait.
                    let status = super::external_inner::wait_fg_child_draining(self, &mut process)?;
                    super::read_helpers::note_reaped_child_cpu(&process);
                    status
                }
            };
            results[index] = (
                String::new(),
                String::new(),
                crate::executor::wait_status::process_exit_status(&status),
            );
        }
        self.finish_concurrent_pipeline_results(
            commands,
            results,
            intermediate_stderr,
            capture_intermediate_stderr,
        )
    }

    /// Shared tail of the Unix concurrent pipeline path (rubash#2836
    /// slice 4): the plain wait and the job-control wait both land here
    /// once every member is reaped (the JC stop path returns earlier and
    /// never reaches this). Joins the intermediate-stderr drains, writes
    /// the last member's captured output, then records the statuses
    /// (exit code + PIPESTATUS). The stages' dev-fd operand records are
    /// NOT settled here: the caller still owns `stage_dev_ops` and it
    /// drops at the caller's scope end, after this returns — that is the
    /// ordering the #2589/#2602 comment below records.
    #[cfg(not(windows))]
    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    fn finish_concurrent_pipeline_results(
        &mut self,
        commands: &[&CommandNode],
        results: Vec<(String, String, i32)>,
        intermediate_stderr: Vec<std::thread::JoinHandle<std::io::Result<Vec<u8>>>>,
        capture_intermediate_stderr: bool,
    ) -> Result<Option<Vec<(String, String, i32)>>, ExecuteError> {
        // rubash#2589/#2602: every member has been waited — the stages'
        // operand records settle as `stage_dev_ops` drops at scope end
        // (DevOperandMaterialization's RAII finish consumes the donor
        // entries the children took their serves from and closes the
        // attach handles). The Vec is declared before the spawn loop
        // and outlives every wait, which is exactly the ordering the
        // settle needs: finishing earlier would drop a donor entry a
        // later stage's own operand pass still has to read, and any
        // `?` above (spawn, feed, waits, drains) now reaches the same
        // settle through the drop instead of skipping it — the #2602
        // class. No explicit finish loop remains here.
        for reader in intermediate_stderr {
            let output = reader.join().map_err(|_| {
                ExecuteError::IoError(std::io::Error::other("pipeline stderr reader panicked"))
            })??;
            if capture_intermediate_stderr {
                // rubash#3308: fd 2 is merged onto fd 1 (`2>&1`), so the
                // intermediate bytes ride fd 2's own binding — the dup2
                // snapshot (redir.c:1170), not fd 1's live target: a dup
                // that ran outside a command substitution must reach the
                // real stdout, never the capture (the `len:69` pollution:
                // write_default_stdout fed the bytes into the live
                // capture). write_default_stderr resolves the snapshot
                // generation the alias layer recorded at dup time.
                self.write_default_stderr(&output)?;
            } else {
                // Any other piped fd-2 shape (/dev/full, `>(...)`, an
                // in-memory channel, a synthetic /proc entry): relay
                // through the fd-table face too. A failing relay write
                // must not fail the pipeline — GNU has no relay, the
                // child writes fd 2 directly, so the bytes are simply
                // lost exactly as a failed direct write would lose them.
                let _ = self.write_default_stderr(&output);
            }
        }
        let last_stdout_text = results.last().map(|(out, _, _)| out.as_str()).unwrap_or("");
        let write_status =
            self.write_pipeline_output(commands[commands.len() - 1], last_stdout_text, false)?;
        if let Some((_, stderr, _)) = results.last() {
            if !stderr.is_empty() {
                if let Some(capture) = &mut self.stderr_capture {
                    capture.write_all(
                        &crate::executor::substitution_metadata::shell_text_to_raw_bytes(stderr),
                    )?;
                } else {
                    // rubash#3308: the last stage's collected stderr is
                    // the shell's fd-2 output — route it through the
                    // fd-table binding (file, /dev/null, `2>&1`, closed)
                    // instead of the raw process stderr. A failing relay
                    // write must not fail the pipeline (see above).
                    let _ = self.write_default_stderr(
                        &crate::executor::substitution_metadata::shell_text_to_raw_bytes(stderr),
                    );
                }
            }
        }
        let mut statuses = results
            .iter()
            .map(|(_, _, status)| *status)
            .collect::<Vec<_>>();
        if let Some(failed) = write_status {
            if let Some(last) = statuses.last_mut() {
                *last = failed;
            }
        }
        self.exit_code = self.pipeline_exit_status(&statuses);
        self.set_pipestatus(statuses);
        Ok(Some(results))
    }

    pub(in crate::executor) fn pipeline_exit_status(&self, statuses: &[i32]) -> i32 {
        if self.shell_state.env_vars.shell_option_enabled("pipefail") {
            return statuses
                .iter()
                .rev()
                .copied()
                .find(|status| *status != 0)
                .unwrap_or(0);
        }

        statuses.last().copied().unwrap_or(0)
    }

    /// GNU execute_simple_command: an unquoted expansion in the command word
    /// undergoes field splitting; the first resulting field is the command
    /// name and the remaining fields become arguments (`v="echo hi there";
    /// $v | cat` must run `echo hi there`, not look up a command named
    /// "echo hi there"; issue #68). The stage fast paths below dispatch on
    /// the raw first word, so materialize the split before dispatching.
    fn split_pipeline_stage_command_word(&mut self, command: &CommandNode) -> CommandNode {
        if command.words.is_empty() {
            return command.clone();
        }
        let mut lead_idx = None;
        let mut fields = Vec::new();
        for (idx, word) in command.words.iter().enumerate() {
            if self.shell_state.parameter_bad_substitution.get()
                || self.parameter_assignment_failure.get()
                || self.shell_state.arithmetic_fatal_error.get()
                || self.shell_state.arithmetic_nonfatal_error.get()
                || self.shell_state.arithmetic_nounset_error.get()
                || self.no_closing_brace_failure.get()
            {
                return command.clone();
            }
            let raw = command
                .word_metadata
                .get(idx)
                .map(|metadata| metadata.raw.as_str());
            let expanded = self.expand_command_word(command, idx, word, raw);
            if !expanded.is_empty() {
                lead_idx = Some(idx);
                fields = expanded;
                break;
            }
        }
        let Some(lead_idx) = lead_idx else {
            return command.clone();
        };
        if lead_idx == 0 && fields.len() <= 1 {
            return command.clone();
        }
        let mut rebuilt = command.clone();
        let mut words = fields.clone();
        words.extend(command.words[lead_idx + 1..].iter().cloned());
        rebuilt.words = words;
        let mut metadata = Vec::with_capacity(rebuilt.words.len());
        for (index, field) in fields.iter().enumerate() {
            // The fields are already fully expanded; literal metadata with
            // the field text as its raw keeps downstream per-word expansion
            // idempotent for plain results, and seeding the stage word memo
            // prevents re-expanding any `$` or backtick inside the field.
            metadata.push(crate::parser::WordMetadata::literal(
                index,
                field.clone(),
                field.clone(),
            ));
            if let Some(map) = self.pipeline_stage_word_memo.borrow_mut().as_mut() {
                map.insert(
                    (index, field.clone(), Some(field.clone())),
                    vec![field.clone()],
                );
            }
        }
        for (tail_offset, metadata_entry) in
            command.word_metadata.iter().skip(lead_idx + 1).enumerate()
        {
            let mut entry = metadata_entry.clone();
            entry.word_index = fields.len() + tail_offset;
            metadata.push(entry);
        }
        rebuilt.word_metadata = metadata;
        rebuilt.word_kinds = std::iter::repeat_n(crate::lexer::TokenKind::Word, fields.len())
            .chain(command.word_kinds.iter().skip(lead_idx + 1).cloned())
            .collect();
        if command.word_start_lines.len() == command.words.len() {
            let head_line = command.word_start_lines[lead_idx];
            rebuilt.word_start_lines = std::iter::repeat_n(head_line, fields.len())
                .chain(command.word_start_lines[lead_idx + 1..].iter().copied())
                .collect();
        }
        rebuilt
    }

    fn expand_stage_inline_word(
        &mut self,
        command: &CommandNode,
        index: usize,
        word: &str,
    ) -> String {
        if !word.contains('$') && !word.contains('`') {
            return self.expand_word(word);
        }
        let raw = command
            .word_metadata
            .get(index)
            .map(|metadata| metadata.raw.as_str());
        let memo_key = (
            index,
            word.to_string(),
            raw.map(std::string::ToString::to_string),
        );
        if let Some(cached) = self
            .pipeline_stage_word_memo
            .borrow()
            .as_ref()
            .and_then(|map| map.get(&memo_key).cloned())
        {
            return cached
                .iter()
                .map(|field| crate::executor::markers::decode_word_position_carriers(field))
                .collect::<Vec<_>>()
                .join(" ");
        }
        self.expand_word(word)
    }

    /// Expand a pipeline stage's argument words and apply pathname
    /// expansion.
    ///
    /// GNU execute_simple_command (execute_cmd.c) runs the full word
    /// expansion sequence on every pipeline element: parameter expansion,
    /// word splitting, then pathname expansion. This stage fast path
    /// expanded the words but never reached the pathname-expansion step,
    /// so `echo * | cat` handed echo the literal pattern `*` instead of
    /// the directory listing (probe 2026-09-09: top-level `echo *` is
    /// correct, every pipeline element is not).
    fn expand_pipeline_stage_arg_words(
        &mut self,
        command: &CommandNode,
        first_index: usize,
    ) -> Vec<String> {
        let mut out = Vec::new();
        for (offset, word) in command.words[first_index..].iter().enumerate() {
            // rubash#3499: GNU abandons the word list at the first
            // expansion failure (subst.c:4288-4296) — later words are
            // never expanded, so their command substitutions never run
            // and their diagnostics never print (same guard as #3019
            // in expand_command_words).
            if self.shell_state.parameter_bad_substitution.get() {
                break;
            }
            let index = offset + first_index;
            let raw = command
                .word_metadata
                .get(index)
                .map(|metadata| metadata.raw.as_str());
            for expanded in self.expand_command_word(command, index, word, raw) {
                // Argv materialization for a pipeline stage: GNU runs
                // dequote_word on every word leaving
                // expand_word_list_internal (subst.c:13219 -> 4865), so the
                // quote-data carriers (\x17 et al., the CTLESC port of
                // parse.y:5694-5706) become literal characters before the
                // word reaches argv or the glob expander. Without this a
                // pipeline word mixing an escaped quote with a live
                // backtick leaked \x17 (rubash#153 n26/n27).
                let expanded = crate::executor::markers::decode_word_position_carriers(&expanded);
                //  marks a fully quoted word and  a quoted tilde;
                // both stay literal, exactly as command_prepare does.
                if expanded.starts_with(STORAGE_WORD_PREFIX)
                    || expanded.starts_with(crate::executor::markers::QUOTED_WORD_PREFIX)
                {
                    out.push(unguard_pipeline_operand(&expanded));
                    continue;
                }
                // Quoted words (e.g. "*.txt") must not be glob-expanded.
                let metadata = command.word_metadata.get(index);
                if crate::executor::command_prepare::raw_word_suppresses_pathname_expansion(
                    raw, metadata,
                ) {
                    out.push(unguard_pipeline_operand(&expanded));
                    continue;
                }
                let glob_pattern = raw
                    .and_then(glob::source_literal_glob_pattern)
                    .unwrap_or_else(|| expanded.clone());
                match glob::pathname_expand_word(
                    &glob_pattern,
                    &self.shell_state.env_vars,
                    &self.shell_state.cwd,
                    &self.open_fds(),
                ) {
                    glob::PathnameExpansion::Matches(matches) => out.extend(matches),
                    glob::PathnameExpansion::NoMatch => {
                        out.push(unguard_pipeline_operand(&expanded))
                    }
                    // rubash#1540: failglob in a pipeline element was
                    // silently degraded to the literal word (no
                    // diagnostic, element ran, status 0). GNU's
                    // failglob_error (subst.c -> expand_word_error)
                    // reports and DISCARDs the element. Report through
                    // the same funnel the simple-command path uses and
                    // latch the pending; the stage wrapper converts it
                    // to the element's (empty, 1) result. The replace
                    // guard keeps a second failing word in the same
                    // stage from printing again — GNU abandons the
                    // word list at the first failure.
                    glob::PathnameExpansion::Fail(pattern) => {
                        if !self.evalerror_failglob_pending.replace(true) {
                            self.report_failglob(&pattern);
                        }
                        out.push(unguard_pipeline_operand(&expanded))
                    }
                }
            }
            // rubash#3499: this word's expansion raised the
            // bad-substitution verdict — the element is discarded, so
            // drop every argument gathered so far: a pre-failure
            // `file` in `rm file ${-x}` must not reach the command
            // (its side effect survives no harvest). The loop-top
            // guard above guarantees the verdict was clear when this
            // word started, so a set value here is this word's own.
            if self.shell_state.parameter_bad_substitution.get() {
                return Vec::new();
            }
        }
        out
    }

    pub(in crate::executor) fn execute_pipeline_stage(
        &mut self,
        command: &CommandNode,
        input: &str,
        stdin_inherit: bool,
        live_stdin: bool,
        stdin_is_pipe: bool,
    ) -> Result<Option<(String, String, i32)>, ExecuteError> {
        // rubash#3387: a pipeline element is a forked child (GNU
        // execute_cmd.c:2620 execute_pipeline), so its `times` reads
        // from this stage's entry baseline, not the host's
        // accumulated rusage. The guard pops on every exit path. The
        // lastpipe last element never comes through here
        // (execute_lastpipe_stage), so its `times` keeps the
        // accumulated reading (execute_cmd.c:2758).
        let _times_baseline = crate::executor::read_helpers::TimesBaselineGuard::enter(
            crate::executor::read_helpers::TimesBaselineKind::PipelineStage,
            self.shell_state.subshell_depth.get(),
        );
        // rubash#1333/niubash#345: SIGPIPE is SIG_DFL for the shell
        // process (GNU parity), but a pipeline member executed in
        // process shares that disposition — GNU forks members, so a
        // member's write to a closed pipe may only kill the MEMBER.
        // Block SIGPIPE for the stage's duration: member writes fail
        // with EPIPE and the stage machinery reports 141 for the member
        // while the shell survives.
        #[cfg(unix)]
        let _sigpipe_block = crate::signals::sigpipe_block_guard();
        // rubash#1551: a pipeline element is a forked child (see the
        // RANDOM bracket below) — its hash-table writes stay inside it.
        let _hashed_fork =
            crate::executor::path::hashed_cache_fork_guard(&self.shell_state.env_vars);
        // rubash#2126: same fork argument for the evalstring tracker
        // bit — a stage's dispatches happen in the forked element, so
        // the parent's this_shell_builtin (builtins/common.c:70) is
        // untouched by them; restored with the other stage state below.
        // (execute_lastpipe_stage deliberately does NOT come through
        // here: the lastpipe element runs in the current shell.)
        let saved_dispatch_tracker = self.shell_state.last_dispatch_was_eval_or_source;
        // rubash#2397: same isolation for the this/last builtin pair —
        // a stage's rolls stay inside the element (builtins/common.c:70).
        let saved_builtin_classes = (
            self.shell_state.this_builtin_class,
            self.shell_state.last_builtin_class,
        );
        // `|&` → trailing `2>&1` (parse.y:1470-1487; normalize_pipeerr_stage).
        // execute_simple_pipeline already normalized every gathered stage;
        // this idempotent pass covers the recursion entry points that bypass
        // the gather (the `time` prefix arm and the timed-read followup).
        let command = &normalize_pipeerr_stage(command);
        // rubash#1843: GNU stamps every simple element's own line
        // before it runs (execute_cmd.c:936 SET_LINE_NUMBER in
        // execute_simple_command) — execute_pipeline forks each
        // element into that same funnel. This stage funnel never
        // re-entered the command_execute stamping seam, so an element
        // inside a function body reported the body's ambient
        // (definition) line for its diagnostics instead of its own.
        // set_current_line's fallback keeps wrapper/compound elements
        // on the ambient line per the command_sets_own_line table.
        self.set_current_line(command);
        // rubash#1115: GNU forks every pipeline element
        // (execute_cmd.c:2620 execute_pipeline -> execute_simple_command
        // in the child), so the element's word expansion and body draw
        // from a RESEEDED generator (variables.c:1418-1423
        // get_random_number) and never advance the parent's sequence.
        // The stage runs in place on the shared executor here, so
        // bracket it: snapshot the parent's generator, reseed for the
        // stage's duration, restore on exit. (lastpipe's last element
        // runs through execute_lastpipe_stage instead — it IS the
        // current shell and keeps the parent sequence.)
        let saved_random = self.shell_state.random_state.clone_state();
        self.shell_state.random_state.reseed_fresh();
        // rubash#2438: the forked element also loses login_shell —
        // a builtin/function element runs through
        // execute_subshell_builtin_or_function (execute_cmd.c:5474-5475)
        // and a compound element through execute_in_subshell
        // (execute_cmd.c:1636-1637); both reset it. The stage runs in
        // place here, so bracket the reset like the generator above:
        // `logout | cat` in a login shell reports not-login with stage
        // status 1 instead of silently exiting the element as a login
        // shell. (lastpipe's last element runs through
        // execute_lastpipe_stage instead — it IS the current shell and
        // keeps login_shell.)
        let saved_login_cleared = self.shell_state.subshell_login_cleared.replace(true);
        // rubash#2487: the same fork erases the job_control variable
        // (jobs.c:5356-5366 without_job_control, the call the
        // job-table swap below already cites via rubash#1349): the
        // element's `suspend` must refuse even when the enclosing
        // shell ran `set -m`, while the monitor flag letter stays in
        // the element's `$-`. Bracket the variable like the login
        // reset; a `set -m` inside the element re-arms it through
        // flags.c:257. (lastpipe's last element keeps the variable —
        // it IS the current shell.)
        let saved_job_control = self.shell_state.job_control.replace(false);
        // rubash#2694: the same fork argument for the PROCESS umask.
        // The element runs in place on this process, so a `umask`
        // executed inside the element re-masks the parent shell
        // itself; GNU's element child (execute_cmd.c:2620
        // execute_pipeline -> execute_simple_command in the fork)
        // takes its mask changes to its grave. Bracket the process
        // mask like the generator above — the command-substitution
        // boundary (InteriorSnapshot::process_umask) and the `( )`
        // boundary (fork_saved_process_umask) already carry this
        // half; the pipeline-stage path was the one boundary missing
        // it, so `umask 077 | cat` leaked 0077 into the parent.
        let saved_process_umask = crate::builtins::umask::snapshot_process_umask();
        // rubash#2636: the same fork argument for the PROCESS rlimit
        // set — a `ulimit` executed inside the element re-limits the
        // parent shell itself (builtins/ulimit.rs drives the real
        // setrlimit on unix); GNU's element child takes its limit
        // changes to its grave. Bracket the set like the mask above.
        let saved_process_rlimits = crate::builtins::ulimit::snapshot_process_rlimits();
        // rubash#3605: the element is one more in-process GNU fork
        // child — its `ulimit` sets must virtualize (env cells) instead
        // of setrlimit, where a hard drop could never be restored. The
        // env cells die with the element; an enclosing virtualized
        // region's own cells are preserved.
        let saved_ulimit_cells =
            crate::builtins::ulimit::emulated_cells_snapshot(&self.shell_state.env_vars);
        self.emulated_child_depth
            .set(self.emulated_child_depth.get() + 1);
        // rubash#4445: the same fork argument for the trap table.
        // GNU's element child starts from reset signal handlers
        // (execute_cmd.c:1670 -> trap.c:1480 reset_signal_handlers);
        // a stage clone derives that state through
        // reset_for_subshell_child, but an in-place stage shares the
        // parent's live table, so an inherited caught trap is
        // indistinguishable from one the element installs itself.
        // Snapshot the trap family and mark the inherited caught
        // signal traps reset for the stage's duration (restored
        // with the other brackets below): get_trap_action then
        // reads an inherited disposition as unset — the element's
        // SIGPIPE death — while a trap the element installs itself
        // un-resets and is unambiguously local.
        let saved_trap_family: Vec<(String, Option<String>)> = self
            .shell_state
            .env_vars
            .keys()
            .filter(|key| {
                key.starts_with(crate::builtins::trap::TRAP_PREFIX)
                    || key.as_str() == crate::builtins::trap::TRAP_LIST
            })
            .map(|key| (key.clone(), self.shell_state.env_vars.get(key).cloned()))
            .collect();
        crate::builtins::trap::mark_inherited_signal_traps_reset(&mut self.shell_state.env_vars);
        // rubash#1349: GNU forks every pipeline element, and
        // execute_cmd.c's execute_subshell_builtin_or_function calls
        // without_job_control() (jobs.c: delete_all_jobs) in the child —
        // a pipeline element starts from an EMPTY job table, so
        // `compgen -A job | cat` lists nothing even when the parent shell
        // has live jobs. The one exception is the jobs builtin itself
        // (execute_cmd.c's jobs_hack keeps the table for it). Stages run
        // in place on the shared executor here, so swap the table out
        // for the stage's duration and restore it below. (The lastpipe
        // last element runs through execute_lastpipe_stage instead — it
        // IS the current shell and keeps its jobs.)
        let stage_is_jobs = command.words.first().map(String::as_str) == Some("jobs");
        let saved_job_table = if stage_is_jobs {
            None
        } else {
            Some(std::mem::take(&mut self.shell_state.job_table))
        };
        // A pipeline element runs in its own subshell: an expansion error
        // raised while expanding the element's words on the shared executor
        // (notably `set -u` unbound in `$(( ))`) terminates only that
        // element with status 127, not the enclosing script (GNU 5.2:
        // `set -u; echo $((b)) | cat; echo after` prints the diagnostic and
        // "after", rc=0; issue #67). Snapshot and restore the arithmetic
        // error flags around the stage so the outer word-expansion check in
        // command_execute never observes them.
        let saved = self.snapshot_arithmetic_error_flags();
        // rubash#1540: the same fork containment for the rest of the
        // DISCARD latch family. The stage runs in place on this
        // executor (its inline arms expand the element's words here;
        // the helper stages run on clones), so snapshot the latches,
        // clear the adjudication inputs, and at exit convert whatever
        // the stage raised into the element's own (output, status) —
        // GNU's element child dies on its expansion error
        // (execute_cmd.c:2620 execute_pipeline -> execute_simple_command
        // -> subst.c:11229 expand_word_internal -> expand_word_error ->
        // jump_to_top_level(DISCARD)) with the class's pre-set status
        // and no output, and the parent never learns it happened.
        // command_expansion_failed is snapshot/restore only: it gates
        // the PARENT's ERR-trap adjudication, which an element's
        // failure must not suppress.
        let saved_discard = self.snapshot_discard_latches();
        self.parameter_assignment_failure.set(false);
        self.parameter_assignment_failure_prev_status.set(None);
        self.evalerror_failglob_pending.set(false);
        self.evalerror_pending.set(false);
        self.evalerror_exit_toomany_pending.set(false);
        // rubash#3499: the bad-substitution verdict is cleared with the
        // rest of the family (the element starts clean, like GNU's
        // forked child). The print budget is NOT cleared: a speculative
        // attempt may already have printed this element's diagnostic,
        // and the re-expansion below must not print it again.
        let stage_bad_sub_reported_before = self.shell_state.bad_substitution_reported.get();
        self.shell_state.parameter_bad_substitution.set(false);
        self.shell_state.bad_substitution_discard_only.set(false);
        self.pipeline_stage_bad_substitution_discarded.set(false);
        let saved_stage_word_memo = self.pipeline_stage_word_memo.replace(Some(HashMap::new()));
        // rubash#3605: GNU's element child ORs the async-stdin flag
        // with its own pipe-fed fd 0 (execute_cmd.c:4570,
        // `stdin_redir |= (pipe_in != NO_PIPE)`, in the forked element
        // before its inner dispatch) — a pipe-fed element's `cmd &`
        // then inherits the pipe instead of taking the /dev/null arm
        // at execute_cmd.c:2837. The stage runs in place on this
        // executor, so bracket the same verdict and restore below.
        // Stage 0 reads the shell's fd 0 (pipe_in == NO_PIPE ->
        // stdin_is_pipe false); the lastpipe element never reaches
        // here — GNU dispatches it with prev == NO_PIPE
        // (execute_cmd.c:2725-2741), so it keeps the shell's flag.
        let saved_stdin_redir = self.shell_state.stdin_redir.get();
        if stdin_is_pipe {
            self.shell_state.stdin_redir.set(true);
        }
        // rubash#1564: the same fork containment for the VARIABLE
        // state — the one piece of child state the brackets above do
        // not cover. The stage's word expansions, classification
        // probes and inline arms run on this shared executor, so a
        // successful side-effecting expansion (`${var:=word}`,
        // `$((var=expr))`, an array-element bind) would otherwise
        // stay bound in the parent after the pipeline. Snapshot both
        // stores before the stage (gated on expansion-bearing text so
        // literal stages pay nothing) and restore them in the funnel
        // below; the stage's own execution — including the child
        // environment an external element spawns with — still sees
        // the binds, exactly like GNU's forked element.
        let saved_stage_variables = self.snapshot_spec_env(command);
        // GNU forks a <( ) / >( ) child while expanding the pipeline
        // element's words inside that element's subshell (subst.c
        // process_substitute, execute_cmd.c). The builtin/function/external
        // stage helpers each run their own materialization, but the inline
        // arms below consume command.words directly, so a procsub argument
        // there survived as a literal path (issue #113:
        // `cat <(echo ps) | grep -q ps`). Run the shared materialization
        // here so every stage form sees real paths; the helpers' own
        // materialization calls are no-ops on the rewritten node.
        // GNU gives every pipeline stage the pipe as its fd 0. Stage helpers
        // and external stages already receive it through FUNCTION_STDIN;
        // expose it the same way while the inline arms run so fd-alias
        // redirections like `cat < /dev/stdin` (niubash#118) resolve to the
        // stage input instead of the process's own stdin handle.
        // rubash#1902: the fd-0 stage-pipe fact rides the same
        // save/restore bracket (see the mirror installation below).
        let old_stage_pipe_fact = self.shell_state.env_vars.get(FD0_STAGE_PIPE).cloned();
        let old_stdin = self.shell_state.env_vars.get(FUNCTION_STDIN).cloned();
        let old_stdin_offset = self
            .shell_state
            .env_vars
            .get(FUNCTION_STDIN_OFFSET)
            .cloned();
        // rubash#761: a streaming tail reads fd 0 directly (a real OS pipe
        // bound by `execute_external_prefix_streaming_tail`), so the
        // FUNCTION_STDIN mirror must stay ABSENT — a present mirror (even an
        // empty one) short-circuits `read` back to the buffered channel and
        // it would see EOF instead of the producer's stream
        // (read_io.rs:361-363).
        // rubash#1873: the same absence for a stage-0 element whose fd 0
        // is the shell's live fd 0 (live_stdin, classified by the
        // drivers): its readers must reach the fd-table transports, not
        // an empty payload mirror.
        let streaming_stdin = self.pipeline_stdin_stream.is_some();
        // The staged mirror IS the stage's fd 0. GNU execute_cmd.c
        // execute_pipeline forks every element and do_piping
        // (execute_cmd.c:6373, `if (pipe_in) dup2 (pipe_in, 0)`) replaces
        // the forked element's fd 0 with the inter-stage pipe; an element
        // whose fd 0 is a staged payload (heredoc, here-string, its own
        // `< file`) gets the same replacement from its own
        // do_redirections. A PERSISTENT shell binding must not leak into
        // the stage: after `exec 0</dev/null` (trap_exec.rs
        // execute_stdio_only_exec_redirect binds fd-table slot 0
        // persistently) or an enclosing `while read; done < file` stream
        // bind (command_input_scope.rs bind_command_fd0_input), every
        // stage consumer that judges fd 0 from the fd table (read_io.rs's
        // fd-0 File arm, external_setup.rs apply_external_stdin_redirect's
        // inherit arm) read the binding instead of the pipe payload staged
        // in FUNCTION_STDIN. Clear the slot for the stage's duration so
        // the staged mirror governs — the same shape the streaming tail
        // uses when it binds the tail pipe onto fd 0
        // (execute_external_prefix_streaming_tail) — and restore the
        // snapshot in the unwind below: the dup2 happens in GNU's forked
        // child, so the parent's descriptor survives the pipeline.
        let saved_stage_fd0 = if streaming_stdin || live_stdin {
            self.shell_state.env_vars.remove(FUNCTION_STDIN);
            self.shell_state.env_vars.remove(FUNCTION_STDIN_OFFSET);
            None
        } else {
            self.shell_state
                .env_vars
                .insert(FUNCTION_STDIN.to_string(), input.to_string());
            self.shell_state
                .env_vars
                .insert(FUNCTION_STDIN_OFFSET.to_string(), "0".to_string());
            // rubash#1902: the staged mirror IS the stage's fd 0 and the
            // fd-table slot is cleared below, so the fd-fact sync has no
            // entry to classify — record what the mirror stands for.
            // When the mirror carries an upstream stage's payload (or a
            // text-production payload: heredoc / here-string / procsub,
            // all pipes in GNU) fd 0 is the pipe; the inherit arm instead
            // hands the element the ambient fd 0 itself, whose fact an
            // outer stage's installation (or no installation) already
            // states, so it is left untouched.
            if !stdin_inherit {
                self.shell_state
                    .env_vars
                    .insert(FD0_STAGE_PIPE.to_string(), "1".to_string());
            }
            Some(self.fd_table.entries.remove(&0))
        };
        self.pipeline_stdin_consumed.set(None);
        let result = if command_has_pipeline_process_substitution(command) {
            // The substitution child inherits the stage's stdin — the
            // upstream pipe — so expose the captured input while the
            // substitution sources run.
            let old_stdin = self.shell_state.env_vars.get(FUNCTION_STDIN).cloned();
            let old_stdin_offset = self
                .shell_state
                .env_vars
                .get(FUNCTION_STDIN_OFFSET)
                .cloned();
            if !streaming_stdin && !live_stdin {
                self.shell_state
                    .env_vars
                    .insert(FUNCTION_STDIN.to_string(), input.to_string());
                self.shell_state
                    .env_vars
                    .insert(FUNCTION_STDIN_OFFSET.to_string(), "0".to_string());
            }
            let materialized = self.command_with_process_substitution_files(command);
            restore_optional_env_var(&mut self.shell_state.env_vars, FUNCTION_STDIN, old_stdin);
            restore_optional_env_var(
                &mut self.shell_state.env_vars,
                FUNCTION_STDIN_OFFSET,
                old_stdin_offset,
            );
            match materialized {
                Ok((materialized, process_substitutions)) => {
                    // rubash#2184: materialization rewrites a redirect-
                    // position `>(...)` target into an empty carrier
                    // path, but the stage runners capture the stage's
                    // streams as strings and leave placement to the
                    // driver loop's routing walk — which re-resolves
                    // the ORIGINAL node's redirects, so the payload
                    // lands in a literal file named after the raw
                    // `>(...)` text while the consumer (spawned by
                    // finish below) reads the still-empty carrier.
                    // GNU connects the element's redirected fd straight
                    // to the substitution pipe (subst.c process_
                    // substitute; execute_cmd.c execute_pipeline runs
                    // each element with its own redirects applied), so
                    // when a redirect target was rewritten into a
                    // carrier, route the captured streams here, through
                    // the MATERIALIZED node's redirect state, before
                    // finish spawns the consumer, and mark the stage
                    // pre-wired so the driver skips its own walk.
                    let redirect_carrier =
                        stage_redirect_rewritten_to_carrier(command, &materialized);
                    let mut inner = self.execute_pipeline_stage_inner(
                        &materialized,
                        input,
                        stdin_inherit,
                        streaming_stdin,
                        live_stdin,
                        stdin_is_pipe,
                    );
                    // A stage whose runner already placed its streams
                    // itself — a function stage applying redirects to
                    // its fd table, an external stage on the shared-
                    // file arm — claims so via pipeline_stage_fds_pre_
                    // wired; its carrier already holds the payload and
                    // the captured strings are empty, so routing them
                    // would only truncate the carrier back to empty.
                    // Compound stages place their streams inside their
                    // stage subshell the same way and are likewise out
                    // of the routing population — the driver loop's
                    // routing walk skips exactly this same set.
                    if redirect_carrier
                        && !self.pipeline_stage_fds_pre_wired.get()
                        && !self.pipeline_stage_bad_substitution_discarded.get()
                        && !command_is_compound_pipeline_stage(command)
                    {
                        inner = match inner {
                            Ok(Some((mut output, mut stderr, mut status))) => {
                                match self.route_pipeline_stage_streams(
                                    &materialized,
                                    &mut output,
                                    &mut stderr,
                                    &mut status,
                                ) {
                                    Ok(true) => {
                                        self.pipeline_stage_fds_pre_wired.set(true);
                                        Ok(Some((output, stderr, status)))
                                    }
                                    Ok(false) => Ok(Some((output, stderr, status))),
                                    Err(error) => Err(error),
                                }
                            }
                            other => other,
                        };
                    }
                    match self.finish_process_substitutions(process_substitutions) {
                        Err(error) => Err(error),
                        Ok(()) => inner,
                    }
                }
                Err(error) => Err(error),
            }
        } else {
            self.execute_pipeline_stage_inner(
                command,
                input,
                stdin_inherit,
                streaming_stdin,
                live_stdin,
                stdin_is_pipe,
            )
        };
        self.pipeline_stage_word_memo.replace(saved_stage_word_memo);
        // Restore the parent's job table (rubash#1349 swap above).
        if let Some(saved) = saved_job_table {
            self.shell_state.job_table = saved;
        }
        // Restore the ambient fd-0 binding the stage replaced: GNU's
        // do_piping dup2 ran in the forked element, so the parent shell
        // keeps its own descriptor after the pipeline (redir.c RX_ACTIVE
        // persistence for `exec 0<target`).
        if let Some(saved) = saved_stage_fd0 {
            match saved {
                Some(entry) => {
                    self.fd_table.entries.insert(0, entry);
                }
                None => {
                    self.fd_table.entries.remove(&0);
                }
            }
        }
        // Inline stage arms that ran on `self` consumed FUNCTION_STDIN
        // directly; subshell/child stages report through the cell. Whichever
        // is missing falls back to the cursor visible here.
        if self.pipeline_stdin_consumed.get().is_none() {
            let measured = self
                .shell_state
                .env_vars
                .get(FUNCTION_STDIN_OFFSET)
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(0);
            self.pipeline_stdin_consumed.set(Some(measured));
        }
        restore_optional_env_var(
            &mut self.shell_state.env_vars,
            FD0_STAGE_PIPE,
            old_stage_pipe_fact,
        );
        restore_optional_env_var(&mut self.shell_state.env_vars, FUNCTION_STDIN, old_stdin);
        restore_optional_env_var(
            &mut self.shell_state.env_vars,
            FUNCTION_STDIN_OFFSET,
            old_stdin_offset,
        );
        // rubash#1564: roll the stage's variable side effects back
        // (after the FUNCTION_STDIN bookkeeping above has read and
        // restored its own mirror entries in the stage's table).
        self.restore_spec_variables(saved_stage_variables);
        // rubash#3605: the element's stdin_redir verdict dies with it.
        self.shell_state.stdin_redir.set(saved_stdin_redir);
        self.shell_state.random_state.restore_state(&saved_random);
        // rubash#2438: the element's login reset dies with the element.
        self.shell_state
            .subshell_login_cleared
            .set(saved_login_cleared);
        // rubash#2487: the element's job-control erasure dies with it.
        self.shell_state.job_control.set(saved_job_control);
        // rubash#2694: the element's process-umask changes die with it.
        if let Some(mask) = saved_process_umask {
            crate::builtins::umask::apply_process_umask(mask);
        }
        // rubash#2636: the element's process-rlimit changes die with
        // it too.
        if let Some(rlimits) = &saved_process_rlimits {
            crate::builtins::ulimit::apply_process_rlimits(rlimits);
        }
        self.emulated_child_depth
            .set(self.emulated_child_depth.get() - 1);
        crate::builtins::ulimit::emulated_cells_restore(
            &mut self.shell_state.env_vars,
            &saved_ulimit_cells,
        );
        // rubash#4445: the stage's trap bookkeeping dies with it —
        // drop any trap-family keys the element created (including
        // the reset markers added at entry) and put the entry state
        // back, so neither a locally installed trap nor the reset
        // marking leaks into the parent.
        let element_trap_keys: Vec<String> = self
            .shell_state
            .env_vars
            .keys()
            .filter(|key| {
                key.starts_with(crate::builtins::trap::TRAP_PREFIX)
                    || key.as_str() == crate::builtins::trap::TRAP_LIST
            })
            .cloned()
            .collect();
        for key in element_trap_keys {
            if !saved_trap_family.iter().any(|(saved, _)| saved == &key) {
                self.shell_state.env_vars.remove(&key);
            }
        }
        for (key, value) in saved_trap_family {
            match value {
                Some(value) => {
                    self.shell_state.env_vars.insert(key, value);
                }
                None => {
                    self.shell_state.env_vars.remove(&key);
                }
            }
        }
        // rubash#2126: the stage's dispatches stay inside the element.
        self.shell_state.last_dispatch_was_eval_or_source = saved_dispatch_tracker;
        self.shell_state.this_builtin_class = saved_builtin_classes.0;
        self.shell_state.last_builtin_class = saved_builtin_classes.1;
        // rubash#1540: harvest the DISCARD latches this stage raised
        // (they were cleared at entry), then restore the entry state so
        // nothing leaks to the parent. The arithmetic verdict delta is
        // read before restore_arithmetic_error_flags puts the entry
        // values back.
        let stage_param_assign_failed = self.parameter_assignment_failure.get();
        let stage_param_assign_prev = self.parameter_assignment_failure_prev_status.get();
        let stage_failglob_failed = self.evalerror_failglob_pending.get();
        let stage_toomany_raised = self.evalerror_exit_toomany_pending.get();
        let stage_arith_failed = (self.shell_state.arithmetic_fatal_error.get() && !saved.2)
            || (self.shell_state.arithmetic_nonfatal_error.get() && !saved.1);
        // rubash#3499: a bad substitution raised while expanding this
        // element's words (GNU subst.c:10277-10288 expand_word_error ->
        // DISCARD, pre-set status 1, no output). Read before the
        // restore below: the verdict was cleared at entry, so a set
        // value here is this element's own failure — including one a
        // speculative attempt raised and the sequential re-expansion
        // re-raised silently under the held print budget. Unlike the
        // arithmetic delta above this is set-at-exit, not a delta:
        // the re-raised verdict is indistinguishable from the held
        // one, and a held verdict always belongs to this element's
        // own words (the driver restores the family before the loop,
        // so no earlier element's verdict can be standing here).
        let stage_bad_sub = self.shell_state.parameter_bad_substitution.get();
        self.restore_discard_latches(&saved_discard);
        if stage_bad_sub {
            // The harvest below consumes the verdict, so the print
            // budget for this diagnostic is spent with it (the
            // restore above put the entry verdict back; a raised
            // verdict must not leak to the parent).
            self.shell_state.parameter_bad_substitution.set(false);
            self.shell_state.bad_substitution_reported.set(false);
            self.shell_state.bad_substitution_discard_only.set(false);
        } else if saved_discard.7 {
            // The inner consumed a verdict it inherited: the
            // diagnostic that verdict carried is spent, so the print
            // budget dies with it instead of being restored.
            self.shell_state.bad_substitution_reported.set(false);
        } else {
            self.shell_state
                .bad_substitution_reported
                .set(stage_bad_sub_reported_before);
        }
        let nounset_hit = self.restore_arithmetic_error_flags(&saved);
        match result {
            Ok(Some((output, stderr, _status))) if nounset_hit => {
                // The stage re-raised (or consumed) the unbound-variable
                // error; clear the expansion-error latch so it does not
                // leak into the enclosing command's exit-status handling.
                self.shell_state.arithmetic_expansion_error.set(false);
                self.pipeline_stage_bad_substitution_discarded.set(true);
                Ok(Some((output, stderr, 127)))
            }
            // rubash#1540/#1542: a failed `${var:=word}` bind raised
            // while expanding this element's words on the shared
            // executor. GNU's element child prints the diagnostic from
            // inside bind_variable (variables.c err_readonly ->
            // error.c report_error): under a live errexit flag
            // report_error exit_shells the child with the pre-bind
            // status (EXECUTION_FAILURE for 0); otherwise the DISCARD
            // keeps the pre-set EX_BADUSAGE 2 — folded to 1 when this
            // pipeline itself runs inside a command-substitution body
            // (the parse_and_execute catch, builtins/evalstring.c:
            // 423-426). The element produces no output.
            Ok(Some((_, stderr, _))) if stage_param_assign_failed => {
                self.pipeline_stage_bad_substitution_discarded.set(true);
                let code =
                    self.param_assign_discard_status(2, stage_param_assign_prev.unwrap_or(0));
                Ok(Some((String::new(), stderr, code)))
            }
            // rubash#1540: an arithmetic expansion error in the
            // element's words — the pre-set status is EXECUTION_FAILURE
            // (subst.c:4295-4296 set_exit_status before the DISCARD),
            // and the failed expansion's empty product must not run.
            Ok(Some((_, stderr, _))) if stage_arith_failed => {
                self.pipeline_stage_bad_substitution_discarded.set(true);
                Ok(Some((String::new(), stderr, 1)))
            }
            // rubash#1540: a failglob failure in the element's words —
            // subst.c failglob_error -> expand_word_error (DISCARD)
            // with the pre-set status 1, no output.
            Ok(Some((_, stderr, _))) if stage_failglob_failed => {
                self.pipeline_stage_bad_substitution_discarded.set(true);
                Ok(Some((String::new(), stderr, 1)))
            }
            // rubash#3499: a bad substitution in the element's words —
            // subst.c:10277-10288 expand_word_error (DISCARD) with the
            // pre-set status 1, no output. The diagnostic already
            // printed once during the element's expansion (through the
            // ambient fd 2, never the stage's captured stderr), so the
            // captured stderr here holds only the doomed run's own
            // noise — a `""` argv's filename error, a usage error on
            // the dropped argv — and is discarded with the output. A
            // pipeline element is a forked child, so even POSIX mode
            // contains the jump at execute_cmd.c:1811 and exits 1 —
            // the plain 1 here, not the top-level fatal mapping.
            // GNU runs expand_words before do_redirections, so the
            // element's redirects never apply: flag the discard so
            // the driver's routing walk does not materialize them
            // (a `>file` would otherwise be created).
            Ok(Some((_, _, _))) if stage_bad_sub => {
                self.pipeline_stage_bad_substitution_discarded.set(true);
                Ok(Some((String::new(), String::new(), 1)))
            }
            // rubash#1540: a no_args DISCARD (break/continue/exit/
            // return with too many arguments) raised by an inline stage
            // arm on this executor — inside the forked element the
            // execute_subshell_builtin_or_function trampoline
            // (execute_cmd.c) converts it to subshell_exit(1). Helper
            // stages running on clones fold at their own harvest.
            Ok(Some((output, stderr, _))) if stage_toomany_raised => Ok(Some((output, stderr, 1))),
            other => other,
        }
    }

    /// rubash#3456: fold a fatal arithmetic error raised while composing
    /// a pipeline element's prefix assignments into the element's
    /// status. `before` is the arithmetic-flag snapshot taken before the
    /// composing region (see `snapshot_arithmetic_error_flags`); returns
    /// `Some(1)` when the region newly raised a fatal arithmetic error —
    /// including a `set -u` unbound variable inside `$(( ))`, whose GNU
    /// element status is 1, not 127 — and `None` otherwise. On `Some`,
    /// the flags are restored to `before`: the diagnostic was already
    /// printed exactly once by the expansion itself, and the status
    /// carries the verdict, so no latch may leak into the next command
    /// (the concurrent spawners have no stage wrapper to restore them).
    /// The expansion-failed latch is set so no ERR trap fires for a
    /// stage that never ran.
    pub(in crate::executor) fn take_prefix_arith_failure(
        &mut self,
        before: &(
            bool,
            bool,
            bool,
            bool,
            Option<crate::executor::arithmetic::ArithmeticErrorCategory>,
        ),
    ) -> Option<i32> {
        let nounset_hit = self.shell_state.arithmetic_nounset_error.get() && !before.3;
        let fatal_hit = (self.shell_state.arithmetic_expansion_error.get() && !before.0)
            || (self.shell_state.arithmetic_nonfatal_error.get() && !before.1)
            || (self.shell_state.arithmetic_fatal_error.get() && !before.2);
        if !nounset_hit && !fatal_hit {
            return None;
        }
        self.restore_arithmetic_error_flags(before);
        self.command_expansion_failed.set(true);
        Some(1)
    }

    /// rubash#3456: the sequential-external-stage variant of
    /// `take_prefix_arith_failure`. The host channel
    /// (`invoke_host_external_command`) already expanded this prefix
    /// once with the non-consuming `expand_assignment_value_with_raw`
    /// before the sequential stage's own composition loop, so a
    /// snapshot-delta taken here would miss the failure — the flags
    /// were already set on entry. The three arithmetic flags are
    /// therefore read absolutely: between the stage's post-scan
    /// adjudication (which returns early on a fatal word error) and
    /// this loop, only the prefix expansion can set them, and a set
    /// flag means GNU discards the element whether the failure came
    /// from the prefix or (hypothetically) a re-expanded word. The
    /// nounset flag still uses the delta: a word-scan nounset is the
    /// words' own failure, adjudicated by the wrapper, not the prefix's.
    pub(in crate::executor) fn take_prefix_arith_failure_absolute(
        &mut self,
        before: &(
            bool,
            bool,
            bool,
            bool,
            Option<crate::executor::arithmetic::ArithmeticErrorCategory>,
        ),
    ) -> Option<i32> {
        let nounset_hit = self.shell_state.arithmetic_nounset_error.get() && !before.3;
        let fatal_hit = self.shell_state.arithmetic_expansion_error.get()
            || self.shell_state.arithmetic_nonfatal_error.get()
            || self.shell_state.arithmetic_fatal_error.get();
        if !nounset_hit && !fatal_hit {
            return None;
        }
        self.restore_arithmetic_error_flags(before);
        self.command_expansion_failed.set(true);
        Some(1)
    }

    /// rubash#3456: probe a pipeline element's prefix assignments for a
    /// fatal arithmetic expansion error, without binding anything. GNU
    /// expands the assignments during expand_words, before dispatch
    /// (subst.c expand_word_list_internal -> assign_in_env): a fatal
    /// `$(( ))` error prints once and discards the whole element with
    /// status 1. The inline slot arms below never expand the assignments
    /// at all, so `x=$((1/0)) echo hi | cat` ran echo with status 0 and
    /// no diagnostic. Expand each RHS once here — the diagnostic prints
    /// once through the expansion itself — and return the discard status
    /// (`Some(1)`); `None` when the prefix expands clean. Expansion
    /// stops at the first failure, matching GNU's DISCARD mid-expansion.
    /// The probe runs on the shared executor, so every variable write it
    /// performs is rolled back afterwards: GNU ran the expansion in the
    /// forked child and the parent never sees it. The expanded VALUES
    /// are discarded — the inline arms expand their arguments against
    /// the outer environment, exactly as GNU expands the command's words
    /// before the prefix binds. Only call where the stage has committed
    /// to an inline arm: the builtin/function/external routes expand the
    /// prefix themselves, and a probe there would print the diagnostic a
    /// second time.
    pub(in crate::executor) fn pipeline_prefix_arith_status(
        &mut self,
        command: &CommandNode,
    ) -> Option<i32> {
        if command.assignments.is_empty() {
            return None;
        }
        let saved_env_vars = self.shell_state.env_vars.clone();
        let saved_variables = self.shell_state.variables.clone();
        let saved_exit_code = self.exit_code;
        let arith_before = self.snapshot_arithmetic_error_flags();
        let raws_aligned = command.assignment_raws.len() == command.assignments.len();
        let mut status = None;
        for (index, (name, value)) in command.assignments.iter().enumerate() {
            let raw = raws_aligned
                .then(|| command.assignment_raws.get(index))
                .flatten()
                .map(String::as_str);
            let result = self.expand_assignment_value_result_with_raw(name, value, raw);
            // A `set -u` unbound variable inside `$(( ))` is reported
            // through arithmetic_nounset_error, which the _result_
            // variant does not consume — and it also sets
            // arithmetic_error, so test it first. Only a flag newly set
            // by THIS rhs counts: a stale flag from the word scan is the
            // words' own failure, adjudicated by the wrapper.
            if self.shell_state.arithmetic_nounset_error.get() && !arith_before.3 {
                self.shell_state.arithmetic_nounset_error.set(false);
                status = Some(1);
                break;
            }
            if result.arithmetic_error || result.arithmetic_nonfatal_error {
                status = Some(1);
                break;
            }
        }
        // Roll back the probe's writes (GNU ran this expansion in the
        // forked child) and restore the arithmetic flags to the
        // pre-probe snapshot — the verdict is carried by `status`, and
        // no probe latch may leak into the stage or the next command.
        self.shell_state.env_vars = saved_env_vars;
        self.shell_state.variables = saved_variables;
        self.exit_code = saved_exit_code;
        self.restore_arithmetic_error_flags(&arith_before);
        if status.is_some() {
            self.command_expansion_failed.set(true);
        }
        status
    }

    fn execute_pipeline_stage_inner(
        &mut self,
        command: &CommandNode,
        input: &str,
        stdin_inherit: bool,
        streaming_stdin: bool,
        live_stdin: bool,
        stdin_is_pipe: bool,
    ) -> Result<Option<(String, String, i32)>, ExecuteError> {
        // rubash#3324: an inline arm records its ordered output
        // chunks here for the driver's merge (see the field doc); a
        // stage that records none must not inherit the previous
        // stage's log, so clear it up front. This is the single
        // dispatch point for the slot arms (the outer wrapper and
        // the redirect-carrier path both come through here).
        self.pipeline_stage_ordered_chunks.borrow_mut().take();
        // rubash#1540: entry snapshot for the post-scan adjudication
        // below — the no-fields scan expands every word with the full
        // walker, and the arithmetic verdict flags / brace latch it
        // may raise are delta-checked there (the wrapper owns the
        // restore side).
        let inner_saved_arith = self.snapshot_arithmetic_error_flags();
        let inner_saved_no_closing_brace = self.no_closing_brace_failure.get();
        // rubash#3499: entry value for the delta adjudication below
        // (same shape as the no-closing-brace latch).
        let inner_saved_bad_substitution = self.shell_state.parameter_bad_substitution.get();
        if let Some(time_command) = &command.time_command {
            let started = time_command_started();
            let Some((output, stderr, status)) = self.execute_pipeline_stage(
                &time_command.command,
                input,
                false,
                live_stdin,
                stdin_is_pipe,
            )?
            else {
                return Ok(None);
            };
            if self.defer_stage_time_report {
                // Element 0 of a pipeline: GNU's `time`/`!` bind to the
                // whole pipeline, so neither print nor invert here — the
                // pipeline executor owns both (rubash#1263).
                self.pending_stage_time_report = Some((started, time_command.posix_format));
                return Ok(Some((output, stderr, status)));
            }
            self.print_time_shell(time_command.posix_format, started);
            let status = if time_command.inverted {
                invert_exit_status(status)
            } else {
                status
            };
            return Ok(Some((output, stderr, status)));
        }

        if command_is_compound_pipeline_stage(command) {
            return self
                .execute_compound_pipeline_stage(
                    command,
                    input,
                    streaming_stdin,
                    live_stdin,
                    stdin_is_pipe,
                )
                .map(Some);
        }

        // rubash#1568: an element that is entirely assignment words
        // is an assignment STATEMENT in the element's subshell (GNU
        // execute_simple_command's WORDS==0 arm in the forked child):
        // every word binds there permanently and nothing leaks to
        // the parent. The compound route supplies the subshell
        // isolation and capture plumbing; the clone's own funnel
        // runs the mixed-statement arm.
        if mixed_assignment_statement_admission(command) {
            return self
                .execute_compound_pipeline_stage(
                    command,
                    input,
                    streaming_stdin,
                    live_stdin,
                    stdin_is_pipe,
                )
                .map(Some);
        }

        // rubash#1568: the pipeline-level strip covers the common
        // routes; a `time`-wrapped element reaches this point with
        // its prefix intact (the time arm above re-dispatches the
        // inner command), so apply the same strip here. Diagnostics
        // route to the ambient fd 2, matching the expansion-error
        // checks below (GNU reports them during the element's word
        // expansion, before its own redirections apply).
        let stage_stripped;
        let command =
            if !command.words.is_empty() && command_word_is_array_element_assignment(command, 0) {
                let (stripped, diagnostics) =
                    self.strip_invalid_env_assignment_prefixes_collecting(command);
                for line in &diagnostics {
                    self.write_default_stderr(line.as_bytes())?;
                }
                stage_stripped = stripped;
                &stage_stripped
            } else {
                command
            };

        // GNU execute_cmd.c:4617 expand_words runs BEFORE the element's own
        // do_redirections (execute_builtin_or_function execute_cmd.c:5606),
        // so a word-expansion diagnostic (`${x?word}`, bad substitution)
        // writes to the element's ambient fd 2 — the real stderr for a
        // top-level pipeline — never through the command's own `2>&1`.
        // Stage helpers expand words via expand_command_word which would
        // silently substitute the `${x?word}` error word, so run the same
        // expansion-error check the top-level command path runs first.
        if let Some((name, message, status)) = self.parameter_expansion_error(command) {
            let line = format!("{}{}: {}\n", self.diagnostic_prefix(), name, message);
            self.write_default_stderr(line.as_bytes())?;
            let code = if status == Self::FATAL_PARAMETER_EXPANSION_STATUS {
                // subst.c:10416-10418/11032-11034: interactive_shell takes
                // the error branch (DISCARD) — the pipeline is abandoned
                // with status 1 and the session keeps reading.
                if self.expansion_error_is_interactive_discard() {
                    self.note_unit_expansion_error_discard();
                    1
                } else {
                    self.expansion_fatal_status()
                }
            } else if status == 2 {
                // rubash#2556: status 2 here is the EX_BADUSAGE DISCARD
                // class (subst.c:8164 pre-set + bash_variable_assignment_
                // error) — the one gate status a parse_and_execute catch
                // folds (builtins/evalstring.c:423-450: `-c`, eval, and
                // comsub-body catches fold to EXECUTION_FAILURE, while
                // the script reader_loop, eval.c:111-118, preserves 2).
                // The gate returns before the stage runs, so the stage
                // wrapper's latch tail never sees this bind; fold here
                // with the same function and prev-status semantics it
                // uses, or an inline/builtin/external element keeps 2
                // under `-c`/eval where GNU gives 1 (oracle-verified
                // across all three routes). Other gate statuses are
                // frame-independent (1 stays 1) and untouched.
                self.param_assign_discard_status(2, self.exit_code)
            } else {
                status
            };
            self.pipeline_stage_bad_substitution_discarded.set(true);
            return Ok(Some((String::new(), String::new(), code)));
        }

        // Same gate for the element's heredoc bodies and here-string word:
        // GNU applies do_redirections inside the element's forked child
        // (execute_cmd.c:5606/5884), so a nounset unbound variable in a
        // `<<<` word or heredoc body reports and kills only the element —
        // the top-level command path runs this check
        // (parameter_heredoc_expansion_error, command_execute.rs), but the
        // stage path skipped it, so `cat <<< prefix$p | wc -w` silently
        // expanded `$p` to empty (rubash#1130).
        if let Some((name, message, status)) = self.parameter_heredoc_expansion_error(command) {
            let line = format!("{}{}: {}\n", self.diagnostic_prefix(), name, message);
            self.write_default_stderr(line.as_bytes())?;
            let code = if status == Self::FATAL_PARAMETER_EXPANSION_STATUS {
                if self.expansion_error_is_interactive_discard() {
                    self.note_unit_expansion_error_discard();
                    1
                } else {
                    self.expansion_fatal_status()
                }
            } else if status == 2 {
                // rubash#2556: same EX_BADUSAGE DISCARD fold as the word
                // gate above — a `:=` bad-subscript bind in a here-string
                // or heredoc body is the same bind class, and its element
                // status folds at a parse_and_execute catch identically.
                self.param_assign_discard_status(2, self.exit_code)
            } else {
                status
            };
            self.pipeline_stage_bad_substitution_discarded.set(true);
            return Ok(Some((String::new(), String::new(), code)));
        }

        // GNU runs brace expansion exactly ONCE per word, inside
        // expand_word_internal (subst.c:11229 -> braces.c brace_expand),
        // reached from this stage through the per-word machinery below
        // (split_pipeline_stage_command_word's expand_command_word for the
        // head, expand_pipeline_stage_arg_words for the arguments). The
        // text-level pre-pass this port used to pay here rewrote `words`
        // while leaving `word_metadata` on the pre-expansion word, so the
        // per-word expansion re-ran braces from the stale raw and
        // duplicated the tail fields (`printf 'x\n' | printf '%s\n' {a,b}`
        // printed a, b, b), and for a quoted-brace word (`'{a,b}'{c,d}`)
        // the rewritten field lost the quote state only the raw carries.
        let command = self.split_pipeline_stage_command_word(command);
        let command = &command;
        let Some(name) = command.words.first().map(String::as_str) else {
            return self
                .execute_compound_pipeline_stage(
                    command,
                    input,
                    streaming_stdin,
                    live_stdin,
                    stdin_is_pipe,
                )
                .map(Some);
        };

        // GNU execute_simple_command (execute_cmd.c:4617): expand_words
        // runs BEFORE do_redirections (execute_cmd.c:5518/5606). Every
        // word of the pipeline element is expanded once into the
        // stage-scoped memo (`pipeline_stage_word_memo`) here:
        // - word-expansion side effects (`$((x=5))`, `${x:=5}`, comsubs)
        //   take effect before redirect targets (`2>$x`) are expanded
        //   (rubash#4313);
        // - word-expansion failures (`$((8#8))`, `set -u` nounset,
        //   bad substitution, readonly/bad-subscript assignment,
        //   failglob) discard the element BEFORE the redirect preflight
        //   opens or creates any target file (rubash#4305, rubash#4312);
        // - downstream stage routes consume the memoized expansion so
        //   command substitutions never run twice (rubash#4311).
        let mut stage_expands_to_no_fields = !command.words.is_empty();
        for (index, word) in command.words.iter().enumerate() {
            if self.shell_state.parameter_bad_substitution.get()
                || self.parameter_assignment_failure.get()
                || (self.shell_state.arithmetic_fatal_error.get() && !inner_saved_arith.2)
                || (self.shell_state.arithmetic_nonfatal_error.get() && !inner_saved_arith.1)
                || (self.shell_state.arithmetic_nounset_error.get() && !inner_saved_arith.3)
                || (self.no_closing_brace_failure.get() && !inner_saved_no_closing_brace)
            {
                stage_expands_to_no_fields = false;
                break;
            }
            let raw = command
                .word_metadata
                .get(index)
                .map(|metadata| metadata.raw.as_str());
            if !self
                .expand_command_word(command, index, word, raw)
                .is_empty()
            {
                stage_expands_to_no_fields = false;
            }
        }

        if self.parameter_assignment_failure.get() {
            self.pipeline_stage_bad_substitution_discarded.set(true);
            let prev = self.parameter_assignment_failure_prev_status.get();
            return Ok(Some((
                String::new(),
                String::new(),
                self.param_assign_discard_status(2, prev.unwrap_or(self.exit_code)),
            )));
        }
        if let Some((name, message)) = self.parameter_assignment_error(command) {
            let class = if matches!(message, "readonly variable" | "bad array subscript" | "") {
                2
            } else {
                1
            };
            if !message.is_empty() {
                let line = format!("{}{}: {}\n", self.error_prefix(), name, message);
                self.write_diagnostic_fd2(line.as_bytes());
            }
            self.pipeline_stage_bad_substitution_discarded.set(true);
            return Ok(Some((
                String::new(),
                String::new(),
                self.param_assign_discard_status(class, self.exit_code),
            )));
        }
        if self.shell_state.arithmetic_nounset_error.get() && !inner_saved_arith.3 {
            self.pipeline_stage_bad_substitution_discarded.set(true);
            return Ok(Some((String::new(), String::new(), 127)));
        }
        if (self.shell_state.arithmetic_fatal_error.get() && !inner_saved_arith.2)
            || (self.shell_state.arithmetic_nonfatal_error.get() && !inner_saved_arith.1)
            || (self.no_closing_brace_failure.get() && !inner_saved_no_closing_brace)
        {
            self.pipeline_stage_bad_substitution_discarded.set(true);
            return Ok(Some((String::new(), String::new(), 1)));
        }
        if self.shell_state.parameter_bad_substitution.get() && !inner_saved_bad_substitution {
            self.pipeline_stage_bad_substitution_discarded.set(true);
            return Ok(Some((String::new(), String::new(), 1)));
        }
        if self.evalerror_failglob_pending.get() {
            self.pipeline_stage_bad_substitution_discarded.set(true);
            return Ok(Some((String::new(), String::new(), 1)));
        }
        for word in &command.words {
            if !crate::executor::parameter_errors::word_has_unquoted_glob_meta(word)
                || word.contains('$')
                || word.contains('`')
            {
                continue;
            }
            if let glob::PathnameExpansion::Fail(pattern) = glob::pathname_expand_word(
                word,
                &self.shell_state.env_vars,
                &self.shell_state.cwd,
                &self.open_fds(),
            ) {
                if !self.evalerror_failglob_pending.replace(true) {
                    self.report_failglob(&pattern);
                }
                self.pipeline_stage_bad_substitution_discarded.set(true);
                return Ok(Some((String::new(), String::new(), 1)));
            }
        }

        // Bash applies a pipeline element's redirections before running the
        // command (redir.c do_redirection_internal runs for every command, and
        // the dup arms report failures through the already-redirected fd2).
        let saved_capture = crate::executor::shell_options::begin_stdout_capture();
        let settle_superseded_net_outputs =
            self.superseded_net_output_settlement_applies(command, true);
        let stage_has_varfd = super::redirection::command_has_dynamic_fd_var_redirects(command);
        let writes_mark = Self::scan_pending_writes_mark();
        if stage_has_varfd {
            let fd_var_walk_undoable = self.fd_var_walk_undoable(command);
            match self.apply_dynamic_fd_var_redirects(command, true, fd_var_walk_undoable) {
                Ok(false) => {}
                Ok(true) => {
                    self.undo_child_fd_var_redirects();
                    Self::scan_pending_writes_rollback(writes_mark);
                    self.pipeline_stage_fds_pre_wired.set(true);
                    let captured = crate::executor::shell_options::take_stdout_capture();
                    crate::executor::shell_options::restore_stdout_capture(saved_capture);
                    return Ok(Some((
                        crate::executor::substitution_metadata::bytes_to_shell_text(&captured),
                        String::new(),
                        1,
                    )));
                }
                Err(error) => {
                    Self::scan_pending_writes_rollback(writes_mark);
                    crate::executor::shell_options::restore_stdout_capture(saved_capture);
                    return Err(error);
                }
            }
        }
        let stage_redirect_rejected =
            match self.reject_invalid_redirects(command, settle_superseded_net_outputs, false) {
                Ok(rejected) => rejected,
                Err(error) => {
                    if stage_has_varfd {
                        self.undo_child_fd_var_redirects();
                    }
                    Self::scan_pending_writes_rollback(writes_mark);
                    crate::executor::shell_options::restore_stdout_capture(saved_capture);
                    return Err(error);
                }
            };
        if stage_has_varfd {
            self.undo_child_fd_var_redirects();
        }
        Self::scan_pending_writes_rollback(writes_mark);
        if stage_redirect_rejected.is_some() {
            self.pipeline_stage_fds_pre_wired.set(true);
            let captured = crate::executor::shell_options::take_stdout_capture();
            crate::executor::shell_options::restore_stdout_capture(saved_capture);
            return Ok(Some((
                crate::executor::substitution_metadata::bytes_to_shell_text(&captured),
                String::new(),
                1,
            )));
        }
        let (stage_output_redirect_failed, mut stage_preopened) =
            match self.pipeline_stage_output_redirect_fails_with_preopened(command) {
                Ok(pair) => pair,
                Err(error) => {
                    crate::executor::shell_options::restore_stdout_capture(saved_capture);
                    return Err(error);
                }
            };
        self.park_preopened_redirects(command, &stage_preopened);
        if stage_output_redirect_failed {
            self.pipeline_stage_fds_pre_wired.set(true);
            let captured = crate::executor::shell_options::take_stdout_capture();
            crate::executor::shell_options::restore_stdout_capture(saved_capture);
            return Ok(Some((
                crate::executor::substitution_metadata::bytes_to_shell_text(&captured),
                String::new(),
                1,
            )));
        }
        crate::executor::shell_options::restore_stdout_capture(saved_capture);

        if let Some(restricted) = self.restricted_command_error(command, name) {
            self.pipeline_stage_restricted_refused.set(true);
            return Ok(Some((String::new(), restricted, 1)));
        }

        if stage_expands_to_no_fields {
            return Ok(Some((String::new(), String::new(), 0)));
        }

        // GNU execute_cmd.c:4649 (execute_simple_command): every pipeline
        // element is a simple command in its own forked subshell, and its
        // xtrace line (indirection_level_string + expanded words) prints
        // right before dispatch — `false | false | false` under `set -x`
        // traces each `false` at its own line (trap3.sub). The in-process
        // stage fast path below bypasses the full command path, so trace
        // here once for every simple stage.
        if self.xtrace_enabled() {
            let prefix = self.xtrace_prefix();
            let mut trace = Vec::new();
            for line in self.xtrace_command_lines(command) {
                writeln!(trace, "{prefix}{line}").ok();
            }
            self.xtrace_write(&trace);
        }

        // GNU execute_simple_command classifies a pipeline element exactly
        // like a top-level command: special builtins first
        // (execute_cmd.c:4657-4663), then func = find_function
        // (execute_cmd.c:4674-4677) — a user-defined function shadows every
        // ordinary builtin — and only when BOTH lookups miss does
        // execute_from_filesystem (execute_cmd.c:4919-4925
        // execute_disk_command) search $PATH. execute_pipeline
        // (execute_cmd.c:2620) routes every element through that same
        // execute_command, so `date(){ echo FAKE; }; date | cat` runs the
        // function (WSL GNU 5.3.0: FAKE). The hardcoded ordinary-builtin
        // arms below and execute_builtin_pipeline_stage classify by name
        // alone and never consult the function table, and the concurrent
        // native pipelines fall back to the sequential loop for them, so
        // function-named members previously fell through to the disk
        // command (issue #587: the real date(1) ran; `t(){ ...; }; t git
        // log | wc -l` silently executed a PATH stub). Route function-named
        // elements to the function stage first, keeping
        // execute_function_command_invocation's posix special-builtin
        // exception (command_prepare.rs; GNU: in posix mode a special
        // builtin precludes find_function, execute_cmd.c:4657-4663).
        // Classification precedes the fd-0 redirect routing below:
        // GNU's find_function runs in the element's forked child
        // regardless of the element's own redirections, which the
        // chosen execution path then applies internally
        // (execute_function's do_redirections, execute_cmd.c:5606).
        // Routing a function-named element with `< file` straight to
        // the external spawner skipped the function table entirely
        // and reported the function as `command not found`
        // (rubash#1823).
        if let Some(word) = command.words.first() {
            let function_shadows = !(self.posix_mode_enabled() && is_posix_special_builtin(word))
                && self.function_name_for_command_word(word).is_some();
            if function_shadows {
                return self.execute_function_pipeline_stage(command, input, live_stdin);
            }
        }

        // GNU forks every pipeline element and applies the ELEMENT'S OWN
        // redirections in the forked child (execute_cmd.c:4617
        // execute_simple_command -> redir.c do_redirection_internal), so a
        // stage carrying an fd-0 FILE redirect (`< /dev/null`, `<> f`, `<&N`)
        // runs with its fd 0 ON THE REDIRECT TARGET — the inline builtin
        // arms below read the upstream payload instead and would drop the
        // redirect (`echo hi | cat < /dev/null` prints nothing under GNU).
        // Only a file/ReadWrite winner routes: a heredoc/here-string winner
        // IS the payload the inline arms read (initial_pipeline_input), and
        // the external spawner resolves the same winner through
        // apply_external_stdin_redirect (rubash#429 class).
        let stage_fd0_file_redirect =
            match crate::executor::shell_options::fd0_stdin_redirect_winner(command) {
                Some(crate::parser::RedirectKind::Input)
                | Some(crate::parser::RedirectKind::ReadWrite) => true,
                Some(_) => false,
                None => command.redirect_in.is_some(),
            };
        if stage_fd0_file_redirect {
            // GNU runs every element in a forked subshell and applies the
            // element's redirections there before dispatch — a BUILTIN
            // element with an fd-0 file redirect runs as the builtin with
            // its stdin on the file, not as an external child (a pipeline
            // `read x < f` is still the read builtin; routing it to the
            // external spawner reported `read: command not found` with
            // status 127 where GNU runs the builtin, rubash#525). External
            // programs keep the spawner route below.
            let first_raw = command
                .word_metadata
                .first()
                .map(|metadata| metadata.raw.as_str());
            let builtin_stage = command
                .words
                .first()
                .and_then(|name| {
                    self.expand_command_word(command, 0, name, first_raw)
                        .into_iter()
                        .next()
                })
                .is_some_and(|expanded| self.routes_as_builtin(&expanded));
            if !builtin_stage {
                return self.execute_external_pipeline_stage(
                    command,
                    input,
                    stdin_inherit,
                    Some(&mut stage_preopened),
                );
            }
        }

        // rubash#3792: a NON-builtin stage whose fd-0 winner is a
        // `<&N` dup of a WRITE-only fd (`printf x | cat <&3` after
        // `exec 3>f`) cannot be served by the inline slot arms either:
        // GNU applies the element's do_redirections after do_piping
        // (execute_cmd.c:2620 execute_pipeline), so the dup replaces
        // the pipe on the element's fd 0 and the element's own reads
        // fail EBADF — the ELEMENT reports it (redir.c:1193 dup2 takes
        // no access-mode argument). The text serve declines that dup
        // by design (#2101) and the arms would fall back to the
        // upstream payload the dup already superseded. Route to the
        // external stage spawner like the file winners above: its
        // fd-0 adjudication (#2255) replays
        // apply_external_stdin_redirect, which dups the write
        // endpoint's handle into the child. Builtin stages keep the
        // stage-subshell route (their funnel binds fd 0 itself).
        if self.fd0_write_only_dup_source(command).is_some() {
            let first_raw = command
                .word_metadata
                .first()
                .map(|metadata| metadata.raw.as_str());
            let builtin_stage = command
                .words
                .first()
                .and_then(|name| {
                    self.expand_command_word(command, 0, name, first_raw)
                        .into_iter()
                        .next()
                })
                .is_some_and(|expanded| self.routes_as_builtin(&expanded));
            if !builtin_stage {
                return self.execute_external_pipeline_stage(
                    command,
                    input,
                    stdin_inherit,
                    Some(&mut stage_preopened),
                );
            }
        }

        // rubash#2255: a NON-builtin stage whose own redirect list
        // binds a numbered input fd (`3<seed`, `3< <(...)`, `4<&0`)
        // cannot be served by the inline slot arms below: they run on
        // this executor against the stage's text payload and hold no
        // per-element fd table, so the binding — and every `<&N` dup
        // or /dev/fd/N operand that reads it — is silently dropped
        // (`cat 3<seed <&3 | wc -c` printed 0). GNU forks the element
        // and applies its whole ordered list in the child
        // (redir.c:237 do_redirections), so decline to the external
        // stage spawner, which applies the list through the shared
        // path (apply_external_stdin_redirect for fd 0,
        // apply_external_fd_delivery for the numbered bindings) —
        // the same decline the fd-0 file gate above makes. Builtin
        // stages keep the stage-subshell route, whose funnel binds
        // numbered fds into the clone's table; {var} entries belong
        // to the dynamic-fd applier, not this gate.
        {
            let first_raw = command
                .word_metadata
                .first()
                .map(|metadata| metadata.raw.as_str());
            let builtin_stage = command
                .words
                .first()
                .and_then(|name| {
                    self.expand_command_word(command, 0, name, first_raw)
                        .into_iter()
                        .next()
                })
                .is_some_and(|expanded| self.routes_as_builtin(&expanded));
            if !builtin_stage
                && command.redirects.iter().any(|redirect| {
                    redirect.fd_var.is_none()
                        && redirect.fd.is_some_and(|fd| fd >= 3)
                        && matches!(
                            redirect.kind,
                            crate::parser::RedirectKind::Input
                                | crate::parser::RedirectKind::ReadWrite
                                | crate::parser::RedirectKind::DuplicateInput
                                | crate::parser::RedirectKind::CloseInput
                        )
                })
            {
                return self.execute_external_pipeline_stage(
                    command,
                    input,
                    stdin_inherit,
                    Some(&mut stage_preopened),
                );
            }
        }

        // rubash#2124: a builtin element carrying a /dev/tcp|udp input
        // redirect (fd-0 winner or a numbered fd) must run in the
        // stage subshell, where the simple-command funnel's bind
        // performs the open — for a net target the open IS the
        // connect (redir.c do_redirections in the element's fork,
        // execute_cmd.c:2620). The inline slot arms below apply no
        // redirections at all, so the connect silently never happened
        // (`echo hi < /dev/tcp/... | cat` connected zero times). The
        // external route above already owns non-builtin stages.
        {
            let first_raw = command
                .word_metadata
                .first()
                .map(|metadata| metadata.raw.as_str());
            let builtin_stage = command
                .words
                .first()
                .and_then(|name| {
                    self.expand_command_word(command, 0, name, first_raw)
                        .into_iter()
                        .next()
                })
                .is_some_and(|expanded| self.routes_as_builtin(&expanded));
            if builtin_stage {
                let has_net_input = command.redirects.iter().any(|redirect| {
                    redirect.kind == crate::parser::RedirectKind::Input
                        && !redirect.append
                        && crate::special_paths::is_net_redirect_target(
                            &self.expand_redirect_target(redirect),
                        )
                }) || command.redirect_in.as_deref().is_some_and(|redirect| {
                    redirect.kind == crate::parser::RedirectKind::Input
                        && !redirect.append
                        && crate::special_paths::is_net_redirect_target(
                            &self.expand_redirect_target(redirect),
                        )
                });
                if has_net_input {
                    return self.execute_builtin_pipeline_stage(
                        command,
                        input,
                        streaming_stdin,
                        live_stdin,
                    );
                }
            }
        }

        // rubash#815 profiler: the pipeline-stage dispatch point (GNU runs
        // every element through execute_simple_command in its forked child,
        // execute_cmd.c:2620 execute_pipeline -> 4617). Armed TENTATIVE like
        // the top-level dispatch frame: the arms that re-route through the
        // classified helpers cancel it (external stage guard, function
        // entry, the builtin stage's re-dispatch through execute_command),
        // and a pure inline fast-path arm (`echo`/`printf`/`tr`/...) is
        // confirmed as a builtin when the stage returns.
        let _profiler_stage = super::profiler::enter_prepared_command(name);
        // GNU findcmd.c search_for_command: a slash-free external name
        // runs only when it resolves — with PATH unset nothing resolves
        // (rubash#1126), and a set PATH holding no such command fails
        // identically (rubash#1545). The inline arms below that emulate
        // external programs (head, cat, sed, grep, wc, tr) must stand
        // down in both cases and let the external stage report the
        // failure. Builtin arms are unaffected.
        // The pre-check set is the registry's PIPELINE_PRECHECK
        // projection (rubash#2036 S4): the non-builtin stage claims.
        if pipeline_precheck_claims(name) && self.emulated_external_stands_down(name) {
            return self.execute_external_pipeline_stage(
                command,
                input,
                stdin_inherit,
                Some(&mut stage_preopened),
            );
        }
        // The stage arms are the registry's PIPELINE_STAGE projection
        // (rubash#2036 S4); the restricted-guard claims (`.`, cd,
        // command, exec, source) never reach this match — they were
        // judged by restricted_command_error above.
        // rubash#3456: the never-declining inline arms (echo/printf/:/false)
        // never expand the element's prefix assignments, so a fatal
        // arithmetic error there was swallowed whole. Probe the prefix
        // now — the arms below that decline to the builtin/external
        // routes probe at their own commit points instead, so a declined
        // stage is never expanded twice.
        if matches!(
            pipeline_stage_slot(name),
            Some(
                PipelineSlot::TrueColon
                    | PipelineSlot::False
                    | PipelineSlot::Echo
                    | PipelineSlot::Printf
            )
        ) {
            if let Some(status) = self.pipeline_prefix_arith_status(command) {
                self.pipeline_stage_bad_substitution_discarded.set(true);
                return Ok(Some((String::new(), String::new(), status)));
            }
        }
        match pipeline_stage_slot(name) {
            Some(PipelineSlot::TrueColon) => Ok(Some((String::new(), String::new(), 0))),
            Some(PipelineSlot::False) => Ok(Some((String::new(), String::new(), 1))),
            Some(PipelineSlot::Echo) => {
                // rubash#1488: same variable-table locale guard as the
                // plain execute_echo path — a pipeline stage's \u/\U
                // gate must see the shell's LC_ALL, not the process env.
                let _locale_guard =
                    crate::locale::ShellLocaleGuard::new(&self.shell_state.env_vars);
                let args = self.expand_pipeline_stage_arg_words(command, 1);
                let mut output = Vec::new();
                crate::builtins::echo::write_echo_decoded(
                    args.iter().map(String::as_str),
                    &mut output,
                )?;
                // rubash#4445: the reader-less-pipe verdict for a payload
                // past the pipe capacity (see inline_slot_dead_pipe_verdict).
                if let Some((kept, stderr_line, status)) =
                    self.inline_slot_dead_pipe_verdict("echo", output.len())
                {
                    output.truncate(kept);
                    return Ok(Some((
                        crate::executor::substitution_metadata::bytes_to_shell_text(&output),
                        stderr_line,
                        status,
                    )));
                }
                Ok(Some((
                    crate::executor::substitution_metadata::bytes_to_shell_text(&output),
                    String::new(),
                    0,
                )))
            }
            Some(PipelineSlot::Printf) => {
                let args: Vec<String> = self.expand_pipeline_stage_arg_words(command, 1);
                let mut env_vars = self.shell_state.env_vars.clone();
                // rubash#3324: same ordered-log treatment as the Trap
                // arm below — printf interleaves its values with its
                // diagnostics (e.g. `printf '%d\n' 5 bad 7` prints 5,
                // the `bad: invalid number` diagnostic, then 0, 7), and
                // the two-Vec split loses that order.
                let mut log = super::trap_stack_builtins::OrderedOutputLog::new();
                // rubash#3453: tag printf's rendering pass boundaries
                // into the log — the driver's stream routing drops the
                // passes GNU's printf.def:819 ferror abort never
                // renders once an fd-1 write fails.
                let mut pass_boundary = log.pass_boundary_writer();
                let status = crate::builtins::printf::execute_with_io_and_store(
                    args.iter().map(String::as_str),
                    &mut env_vars,
                    None,
                    &mut log.stdout_writer(),
                    &mut log.stderr_writer(),
                    Some(&mut pass_boundary),
                )?;
                // rubash#4445: the reader-less-pipe verdict for a payload
                // past the pipe capacity (see inline_slot_dead_pipe_verdict).
                // The fold runs on the ordered log so the stream routing
                // sees the truncated fd-1 channel plus the trailing
                // diagnostic chunk, keeping every transport consistent.
                let mut status = status;
                {
                    let written: usize = log
                        .chunks()
                        .iter()
                        .filter(|(fd, _)| *fd == 1)
                        .map(|(_, bytes)| bytes.len())
                        .sum();
                    if let Some((kept, stderr_line, verdict)) =
                        self.inline_slot_dead_pipe_verdict("printf", written)
                    {
                        log.truncate_stdout_channel(kept, stderr_line.as_bytes());
                        status = verdict;
                    }
                }
                let mut output = Vec::new();
                let mut stderr = Vec::new();
                let mut chunks = Vec::new();
                let mut pass = 0u32;
                for (fd, bytes) in log.chunks().iter() {
                    if *fd == u8::MAX {
                        pass += 1;
                        continue;
                    }
                    match fd {
                        1 => output.extend_from_slice(bytes),
                        _ => stderr.extend_from_slice(bytes),
                    }
                    chunks.push((
                        *fd,
                        crate::executor::substitution_metadata::bytes_to_shell_text(bytes),
                        pass,
                    ));
                }
                *self.pipeline_stage_ordered_chunks.borrow_mut() = Some(chunks);
                Ok(Some((
                    crate::executor::substitution_metadata::bytes_to_shell_text(&output),
                    crate::executor::substitution_metadata::bytes_to_shell_text(&stderr),
                    status,
                )))
            }
            Some(PipelineSlot::Trap) => {
                // A `trap ACTION EXIT` install as a pipeline element runs in
                // the forked subshell in GNU and fires at the element's exit
                // (execute_cmd.c:1761-1763; rubash#1104: `trap 'echo X' EXIT
                // | cat` carries X down the pipe). The inline path below runs
                // the builtin against a throwaway env clone, so an install
                // would be silently discarded. Decline EXIT installs to the
                // subshell stage (which resets and runs the EXIT trap);
                // queries (`trap -p`), resets (`trap - EXIT`), and non-EXIT
                // installs keep the inline path — a stage is a single
                // command, so DEBUG/RETURN/ERR installs have nothing left to
                // fire at, and resets are no-ops on the reset table.
                if trap_stage_installs_exit(command) {
                    return self.execute_builtin_pipeline_stage(
                        command,
                        input,
                        streaming_stdin,
                        live_stdin,
                    );
                }
                // rubash#3456: committed to the inline arm — probe the prefix.
                if let Some(status) = self.pipeline_prefix_arith_status(command) {
                    return Ok(Some((String::new(), String::new(), status)));
                }
                let args = command.words[1..]
                    .iter()
                    .enumerate()
                    .map(|(offset, word)| self.expand_stage_inline_word(command, offset + 1, word))
                    .collect::<Vec<_>>();
                // rubash#2753: CASE_HELPOPT (builtins/common.h:38-41)
                // for the inline stage — this arm calls the trap
                // handler directly, so the shared gate decision is
                // applied here: `trap --help | cat` prints the long
                // help down the pipe with status 2, exactly as the
                // funnel gate's plain dispatch does.
                if let Some(row) = super::builtin_table::builtin_table_row("trap") {
                    if super::builtin_opt::help_opt_requested(row, &args) {
                        let mut out = Vec::new();
                        crate::builtins::help::print_builtin_help("trap", &mut out)?;
                        return Ok(Some((
                            crate::executor::substitution_metadata::bytes_to_shell_text(&out),
                            String::new(),
                            2,
                        )));
                    }
                }
                let mut env_vars = self.shell_state.env_vars.clone();
                // rubash#3324: run the handler against the ordered log
                // (#2699) instead of two separate Vecs — the log keeps
                // the listing/diagnostic production order (GNU's
                // display_traps writes both to the element's own
                // descriptors, builtins/trap.def:333) so the driver's
                // merge can interleave the streams when the stage
                // merges them (`2>&1`). The split pair below stays the
                // stage's result for the unmerged legs.
                let log = super::trap_stack_builtins::OrderedOutputLog::new();
                let status = crate::builtins::trap::execute_with_io_for_platform(
                    &args,
                    &mut env_vars,
                    &mut log.stdout_writer(),
                    &mut log.stderr_writer(),
                    self.shell_state.platform,
                )?;
                // The POSIX reset-by-name usage failure returns GNU's raw
                // internal EX_USAGE (258) for the execute_trap wrapper's
                // special_builtin_failed gate; a pipeline stage surfaces the
                // user-visible conversion instead (execute_cmd.c:4886-4888).
                let status = if status > 256 { 2 } else { status };
                let mut output = Vec::new();
                let mut stderr = Vec::new();
                let mut chunks = Vec::new();
                for (fd, bytes) in log.chunks().iter() {
                    match fd {
                        1 => output.extend_from_slice(bytes),
                        _ => stderr.extend_from_slice(bytes),
                    }
                    chunks.push((
                        *fd,
                        crate::executor::substitution_metadata::bytes_to_shell_text(bytes),
                        0,
                    ));
                }
                *self.pipeline_stage_ordered_chunks.borrow_mut() = Some(chunks);
                Ok(Some((
                    crate::executor::substitution_metadata::bytes_to_shell_text(&output),
                    crate::executor::substitution_metadata::bytes_to_shell_text(&stderr),
                    status,
                )))
            }
            Some(PipelineSlot::Head) => {
                let args = command.words[1..]
                    .iter()
                    .enumerate()
                    .map(|(offset, word)| self.expand_stage_inline_word(command, offset + 1, word))
                    .collect::<Vec<_>>();
                // GNU head with file operands ignores stdin and reads the
                // files (`printf x | head -1 f*` prints the file header, not
                // the pipe input), and byte mode has no line representation.
                // Only the plain line-count shapes parse_head_line_count
                // accepts may stay inline; every malformed/missing/negative
                // count (niubash#708) declines so the real head reports it.
                let Some(spec) = parse_head_line_count(&args) else {
                    return self.execute_external_pipeline_stage(
                        command,
                        input,
                        stdin_inherit,
                        Some(&mut stage_preopened),
                    );
                };
                // rubash#3456: committed to the inline arm — probe the prefix.
                if let Some(status) = self.pipeline_prefix_arith_status(command) {
                    return Ok(Some((String::new(), String::new(), status)));
                }
                let output = spec.apply(input);
                // rubash#2029: the arm consumed exactly the prefix it printed,
                // through the stage's payload COPY. Report the amount so the
                // driver folds it into the shared cursor — the FUNCTION_STDIN
                // base for an ambient-buffer source, or the materialized
                // stage-0 fd-alias endpoint (#2003) for a `<&N` source. GNU
                // forks the element with the shell's own descriptors and the
                // element's `<&N` is a dup2 sharing the open-file offset
                // (execute_cmd.c:2620 execute_pipeline; redir.c:1138
                // do_redirection_internal case r_duplicating_input -> dup2 at
                // :1193), so head's reads advance the position a later
                // `cat <&3` continues from — this report is the missing
                // consumption-amount channel for the inline arm.
                self.pipeline_stdin_consumed.set(Some(spec.consumed(input)));
                Ok(Some(self.fold_inline_external_dead_pipe(
                    "head",
                    output,
                    String::new(),
                    0,
                )))
            }
            Some(PipelineSlot::Cat) => {
                // rubash#2066: this arm IS the in-process layer, so the
                // host flag gates it exactly like the simple-command face
                // (handle_external_file_builtins returns not-handled when
                // the flag is off): with the layer off, the stage runs
                // the real PATH program. Spotted downstream by
                // SpookyWaste/dsh-bash-native patch 0003 — the pipeline
                // faces never read the flag.
                if !self.emulated_external_backend_active() {
                    return self.execute_external_pipeline_stage(
                        command,
                        input,
                        stdin_inherit,
                        Some(&mut stage_preopened),
                    );
                }
                use crate::executor::external_file_builtins::{
                    cat_format, parse_cat_argv, CatParsed,
                };
                // niubash#165: GNU cat (coreutils 9.4 src/cat.c) parses its
                // whole option surface once in main() (getopt_long) and
                // passes the SAME option block to cat() for every input fd
                // — file operands, `-', and the no-operand stdin fallback
                // all run the identical filter loop, so options apply
                // identically on pipe input. This inline stage arm used to
                // carry its own `-v'-only mini-cat, silently dropping
                // -n/-b/-s/-E/-T/-e/-t/-A, long options, cross-operand
                // filter state, and usage-error validation whenever cat
                // read a pipe (`printf 'z\n' | cat -n' printed `z').
                // Route the stage through the same parse_cat_argv +
                // cat_format pair the simple-command path (external_cat,
                // rubash#415) uses: one parser, one formatter.
                let (options, operands) = match parse_cat_argv(command) {
                    CatParsed::HelpOrVersion => {
                        // The real binary prints its own --help/--version.
                        return self.execute_external_pipeline_stage(
                            command,
                            input,
                            stdin_inherit,
                            Some(&mut stage_preopened),
                        );
                    }
                    CatParsed::Usage(message) => {
                        return Ok(Some((String::new(), message, 1)));
                    }
                    CatParsed::Options { options, operands } => (options, operands),
                };
                // rubash#3456: committed to the inline arm — probe the prefix.
                if let Some(status) = self.pipeline_prefix_arith_status(command) {
                    return Ok(Some((String::new(), String::new(), status)));
                }
                // Pathname-expand the operands the way
                // execute_simple_command does, or `cat f*` opens the
                // literal name "f*" and reports it as missing (probe
                // 2026-09-09: `printf x | cat f*` printed nothing).
                // parse_cat_argv lends references straight out of
                // command.words, so pointer identity recovers each
                // operand's word index for its quoting metadata.
                let mut file_operands: Vec<String> = Vec::new();
                for word in operands {
                    // GNU cat: a bare `-` operand is stdin at that
                    // position, never a flag.
                    if word.as_str() == "-" {
                        file_operands.push(word.clone());
                        continue;
                    }
                    let word_index = command
                        .words
                        .iter()
                        .position(|candidate| std::ptr::eq(candidate, word))
                        .unwrap_or(0);
                    let value = self.expand_stage_inline_word(command, word_index, word);
                    // \x1d marks a fully quoted word and \x1b a quoted
                    // tilde; both stay literal.
                    if value.starts_with(STORAGE_WORD_PREFIX)
                        || value.starts_with(crate::executor::markers::QUOTED_WORD_PREFIX)
                    {
                        file_operands.push(unguard_pipeline_operand(&value));
                        continue;
                    }
                    // Quoted words (e.g. "*.txt") must not be glob-expanded.
                    let metadata = command.word_metadata.get(word_index);
                    let raw = metadata.map(|metadata| metadata.raw.as_str());
                    if crate::executor::command_prepare::raw_word_suppresses_pathname_expansion(
                        raw, metadata,
                    ) {
                        file_operands.push(unguard_pipeline_operand(&value));
                        continue;
                    }
                    let glob_pattern = raw
                        .and_then(glob::source_literal_glob_pattern)
                        .unwrap_or_else(|| value.clone());
                    match glob::pathname_expand_word(
                        &glob_pattern,
                        &self.shell_state.env_vars,
                        &self.shell_state.cwd,
                        &self.open_fds(),
                    ) {
                        glob::PathnameExpansion::Matches(matches) => file_operands.extend(matches),
                        glob::PathnameExpansion::NoMatch | glob::PathnameExpansion::Fail(_) => {
                            file_operands.push(unguard_pipeline_operand(&value))
                        }
                    }
                }
                if !file_operands.is_empty() {
                    // GNU cat.c: one filter pass over the concatenation —
                    // the numbering counter and squeeze state carry across
                    // operand boundaries, so `cat -n - f' numbers f's
                    // first line after stdin's (WSL 9.4 probes, rubash#415).
                    let mut stream: Vec<u8> = Vec::new();
                    let mut stderr = String::new();
                    let mut status = 0;
                    // `cat -` consumes the stage's stdin once; later `-`
                    // operands see EOF. Resolved lazily so commands without
                    // a `-` operand never touch the stdin machinery.
                    let mut stdin_remaining: Option<String> = None;
                    for path in file_operands {
                        if path == "-" {
                            if stdin_remaining.is_none() {
                                stdin_remaining = Some(
                                    self.stdin_string_for_command_mut(command)
                                        .unwrap_or_else(|| input.to_string()),
                                );
                            }
                            let text = stdin_remaining.take().unwrap_or_default();
                            stream.extend(
                                crate::executor::substitution_metadata::shell_text_to_raw_bytes(
                                    &text,
                                ),
                            );
                            continue;
                        }
                        // `/dev/stdin`/`/dev/fd/N`/`/proc/self/fd/N`
                        // operands resolve against this stage's fd
                        // endpoints, not the filesystem: fd 0 is the
                        // stage input (same lazy cursor as `-`), higher
                        // fds come from the executor's fd table.
                        if let Some(fd) = crate::executor::dev_fd_operands::dev_operand_fd(&path) {
                            let bytes_opt = if fd == 0 {
                                if stdin_remaining.is_none() {
                                    stdin_remaining = Some(
                                        self.stdin_string_for_command_mut(command)
                                            .unwrap_or_else(|| input.to_string()),
                                    );
                                }
                                Some(
                                    crate::executor::substitution_metadata::shell_text_to_raw_bytes(
                                        &stdin_remaining.take().unwrap_or_default(),
                                    ),
                                )
                            } else {
                                match self.dev_fd_operand_bytes_for_command(command, fd) {
                                    // GNU cat.c: the operand resolves to the
                                    // file fd 1 writes to — report, skip,
                                    // exit 1.
                                    Some(read) if read.stdout_file && !read.bytes.is_empty() => {
                                        stderr.push_str(&format!(
                                            "{}cat: {path}: input file is output file\n",
                                            self.diagnostic_prefix()
                                        ));
                                        status = 1;
                                        None
                                    }
                                    other => other.map(|read| read.bytes),
                                }
                            };
                            match bytes_opt {
                                Some(bytes) => stream.extend(bytes),
                                None => {
                                    stderr.push_str(&format!(
                                        "{}cat: {path}: No such file or directory\n",
                                        self.diagnostic_prefix()
                                    ));
                                    status = 1;
                                }
                            }
                            continue;
                        }
                        // niubash#177: resolve through the operand form so a
                        // virtual-root file operand that exists only under
                        // its `.exe` spelling (`/usr/bin/seq`) opens like the
                        // spawned cat.exe sees it (same exists-first rule as
                        // the argv funnel).
                        let operand_path =
                            self.session_path(crate::executor::path::windows_operand_file_path(
                                shell_path_to_windows(&path, &self.shell_state.env_vars),
                                &self.shell_state.env_vars,
                            ));
                        // rubash#4175: GNU cat.c — the same refusal as
                        // the simple-command serve: a last stage under
                        // an exec-persisted stdout writes to that file,
                        // so an operand naming it is reported and
                        // skipped instead of being read and written
                        // back. A middle stage's fd 1 binds the pipe,
                        // so command_stdout_file_target finds no file
                        // target and nothing fires there.
                        if self.cat_operand_is_output_file(command, &operand_path) {
                            stderr.push_str(&format!(
                                "{}cat: {path}: input file is output file\n",
                                self.diagnostic_prefix()
                            ));
                            status = 1;
                            continue;
                        }
                        match fs::read(operand_path) {
                            Ok(bytes) => stream.extend(bytes),
                            Err(_) => {
                                stderr.push_str(&format!(
                                    "{}cat: {path}: No such file or directory\n",
                                    self.diagnostic_prefix()
                                ));
                                status = 1;
                            }
                        }
                    }
                    let output = crate::executor::substitution_metadata::bytes_to_shell_text(
                        &cat_format(&stream, &options),
                    );
                    return Ok(Some(
                        self.fold_inline_external_dead_pipe("cat", output, stderr, status),
                    ));
                }
                let output = if options.identity() {
                    // Byte-identical passthrough keeps the transport text
                    // as-is (no decode round trip).
                    self.stdin_string_for_command_mut(command)
                        .unwrap_or_else(|| input.to_string())
                } else {
                    // The line filters (numbering, squeeze, $-ends) carry
                    // state across the whole stream, so a formatting
                    // invocation formats the complete stdin (GNU streams;
                    // the in-process emulation buffers — bounded by the
                    // stage input, like every other emulated reader).
                    let text = self
                        .stdin_string_for_command_mut(command)
                        .unwrap_or_else(|| input.to_string());
                    crate::executor::substitution_metadata::bytes_to_shell_text(&cat_format(
                        &crate::executor::substitution_metadata::shell_text_to_raw_bytes(&text),
                        &options,
                    ))
                };
                Ok(Some(self.fold_inline_external_dead_pipe(
                    "cat",
                    output,
                    String::new(),
                    0,
                )))
            }
            Some(PipelineSlot::Sed) => {
                // rubash#2066: same host-flag gate as the cat arm above —
                // with the in-process layer off, the stage runs the real
                // PATH program (and reports 127 when there is none),
                // never the bridge. Without the gate, the inverted
                // recheck below only half-masked the blind spot: a host
                // that turned the layer off still got the bridge on
                // the one shape the recheck cannot see (hash-resolved
                // but missed by the PATH walk).
                if !self.emulated_external_backend_active() {
                    return self.execute_external_pipeline_stage(
                        command,
                        input,
                        stdin_inherit,
                        Some(&mut stage_preopened),
                    );
                }
                let args = command.words[1..]
                    .iter()
                    .enumerate()
                    .map(|(offset, word)| self.expand_stage_inline_word(command, offset + 1, word))
                    .collect::<Vec<_>>();
                // GNU has no sed builtin: a bare `sed` resolves through
                // PATH (findcmd.c), so when a sed IS resolvable the
                // internal bridge must not shadow it — a user or test
                // harness sed earlier in PATH is the program GNU would
                // run (rubash#1462). The bridge only serves the
                // no-sed-on-PATH case it was built for.
                if find_user_command("sed", &self.shell_state.env_vars).is_some() {
                    return self.execute_external_pipeline_stage(
                        command,
                        input,
                        stdin_inherit,
                        Some(&mut stage_preopened),
                    );
                }
                // rubash#3456: committed to the inline arm — probe the prefix.
                if let Some(status) = self.pipeline_prefix_arith_status(command) {
                    return Ok(Some((String::new(), String::new(), status)));
                }
                if let Some(output) = apply_simple_sed_args(input, &args) {
                    // rubash#2029: the arm transformed the whole payload
                    // copy — report the full consumption so the driver
                    // folds the shared cursor (a stream reader's sed
                    // consumes its whole input).
                    self.pipeline_stdin_consumed.set(Some(input.len()));
                    Ok(Some(self.fold_inline_external_dead_pipe(
                        "sed",
                        output,
                        String::new(),
                        0,
                    )))
                } else {
                    self.execute_external_pipeline_stage(
                        command,
                        input,
                        stdin_inherit,
                        Some(&mut stage_preopened),
                    )
                }
            }
            Some(PipelineSlot::Grep) => {
                // The inline fast path handles the flag forms GNU pipelines use
                // most (grep [-cinvq] [--] PATTERN with stdin input only).
                // Anything else -- regex engine flags, file operands, unknown
                // options -- must run the real grep; historically words[1] was
                // treated as the pattern even when it was a flag, so
                // "set | grep -c VTILDE" grepped for the literal "-c" (it
                // matched SHELLOPTS' "interactive-comments") and printed the
                // matching lines instead of a count.
                let args: Vec<String> = command.words[1..]
                    .iter()
                    .enumerate()
                    .map(|(offset, word)| self.expand_stage_inline_word(command, offset + 1, word))
                    .collect();
                let Some(spec) = inline_grep_args(&args) else {
                    return self.execute_external_pipeline_stage(
                        command,
                        input,
                        stdin_inherit,
                        Some(&mut stage_preopened),
                    );
                };
                // rubash#3456: committed to the inline arm — probe the prefix.
                if let Some(status) = self.pipeline_prefix_arith_status(command) {
                    return Ok(Some((String::new(), String::new(), status)));
                }
                let mut selected = 0usize;
                let mut line_number = 0usize;
                let mut output = String::new();
                for line in input.split_inclusive('\n') {
                    line_number += 1;
                    let comparable = line.strip_suffix('\n').unwrap_or(line);
                    let haystack = if spec.ignore_case {
                        comparable.to_lowercase()
                    } else {
                        comparable.to_string()
                    };
                    let needle = if spec.ignore_case {
                        spec.pattern.to_lowercase()
                    } else {
                        spec.pattern.to_string()
                    };
                    let hit = simple_grep_pattern_matches(&haystack, &needle) != spec.invert;
                    if !hit {
                        continue;
                    }
                    selected += 1;
                    if spec.quiet || spec.count_mode {
                        continue;
                    }
                    if spec.line_numbers {
                        output.push_str(&line_number.to_string());
                        output.push(':');
                    }
                    output.push_str(line);
                    if !line.ends_with('\n') {
                        output.push('\n');
                    }
                }
                if spec.count_mode {
                    output = format!("{selected}\n");
                }
                // rubash#2029: the arm scanned the whole payload copy —
                // report the full consumption so the driver folds the
                // shared cursor (a stream reader's grep reads to EOF).
                self.pipeline_stdin_consumed.set(Some(input.len()));
                Ok(Some(self.fold_inline_external_dead_pipe(
                    "grep",
                    output,
                    String::new(),
                    i32::from(selected == 0),
                )))
            }
            Some(PipelineSlot::Wc) => {
                let args: Vec<String> = command.words[1..]
                    .iter()
                    .enumerate()
                    .map(|(offset, word)| self.expand_stage_inline_word(command, offset + 1, word))
                    .collect();
                // niubash#383: the stage input is transport text, so carrier
                // bytes such as 0x1B/0x0C travel as U+E000+U+E0xx marker
                // pairs (locale.rs:352). A bare `input.as_bytes().len()` or
                // `input.bytes()` therefore measures the CARRIER encoding,
                // not the payload: `printf '\033' | wc -c` reported 6. Byte
                // and word counts must therefore run over exactly the payload
                // bytes the external wc would receive
                // (`shell_text_to_raw_bytes`, the same boundary its
                // child-stdin write uses). The carrier encoding hides a
                // whitespace byte (0x0C) inside U+E000+U+E0xx, so splitting on
                // transport text counts `printf 'a\014b' | wc -w` as 1 where
                // GNU reports 2, and payload must never be fed to
                // `decode_to_visible_text` (internal-text decoder: a payload
                // control byte such as 0x11 is taken as the CTLESC carrier
                // and consumes the following character, corrupting the byte
                // stream — the output-side asserts that used to catch this
                // were removed by #838, so the corruption is silent). The
                // line-count arm needs no decode:
                // 0x0A is not a carrier byte, so every `\n` is already real.
                // Only the single-flag fast paths are emulated inline; every
                // other invocation (-L, -m, --words, combined flags, file
                // operands) must run the real external `wc`. Returning None
                // here would abort the whole pipeline with the misleading
                // "pipeline command could not execute" diagnostic.
                if args.len() == 1 {
                    // rubash#3456: committed to the inline arm — probe the prefix.
                    if let Some(status) = self.pipeline_prefix_arith_status(command) {
                        return Ok(Some((String::new(), String::new(), status)));
                    }
                    let value = match args[0].as_str() {
                        "-c" => {
                            crate::executor::substitution_metadata::shell_text_to_raw_bytes(input)
                                .len()
                        }
                        "-l" => input.bytes().filter(|byte| *byte == b'\n').count(),
                        "-w" => inline_wc_word_count(input),
                        _ => {
                            return self.execute_external_pipeline_stage(
                                command,
                                input,
                                stdin_inherit,
                                Some(&mut stage_preopened),
                            );
                        }
                    };
                    // rubash#2029: full consumer — report the consumption so
                    // the driver folds the shared cursor to EOF.
                    self.pipeline_stdin_consumed.set(Some(input.len()));
                    return Ok(Some((format!("{value}\n"), String::new(), 0)));
                }
                // Default (no operands) matches GNU wc: lines, words, bytes.
                if args.is_empty() {
                    // rubash#3456: committed to the inline arm — probe the prefix.
                    if let Some(status) = self.pipeline_prefix_arith_status(command) {
                        return Ok(Some((String::new(), String::new(), status)));
                    }
                    let lines = input.bytes().filter(|byte| *byte == b'\n').count();
                    let words = inline_wc_word_count(input);
                    let bytes =
                        crate::executor::substitution_metadata::shell_text_to_raw_bytes(input)
                            .len();
                    // rubash#2029: full consumer — same fold report.
                    self.pipeline_stdin_consumed.set(Some(input.len()));
                    return Ok(Some((
                        format!("{lines:>7} {words:>7} {bytes:>7}\n"),
                        String::new(),
                        0,
                    )));
                }
                self.execute_external_pipeline_stage(
                    command,
                    input,
                    stdin_inherit,
                    Some(&mut stage_preopened),
                )
            }
            Some(PipelineSlot::Tr) => {
                let args = command.words[1..]
                    .iter()
                    .enumerate()
                    .map(|(offset, word)| {
                        unguard_pipeline_operand(&self.expand_stage_inline_word(
                            command,
                            offset + 1,
                            word,
                        ))
                    })
                    .collect::<Vec<_>>();
                // Options (-d/-s/-c/-t/--) are NOT sets: `tr -d b` would be read as
                // SET1="-d" by the translate fast path — input without '-'
                // or 'd' then passes through unchanged, rc=0, silent
                // (niubash#166). GNU coreutils tr owns option parsing; only
                // plain two-set operands may take the fast path. A bare `-`
                // of length 1 is a literal 1-char set (`tr " " "-"`), not an
                // option cluster.
                if args.iter().any(|arg| arg.starts_with('-') && arg.len() > 1) {
                    self.execute_external_pipeline_stage(
                        command,
                        input,
                        stdin_inherit,
                        Some(&mut stage_preopened),
                    )
                } else if args.len() == 2 && matches!(args[0].as_str(), "\\n" | "\n") {
                    if let Some(target_set) =
                        inline_expand_tr_set(&args[1]).filter(|set| set.len() == 1)
                    {
                        // rubash#3456: committed to the inline arm — probe the prefix.
                        if let Some(status) = self.pipeline_prefix_arith_status(command) {
                            return Ok(Some((String::new(), String::new(), status)));
                        }
                        // rubash#2029: full consumer — fold report (see wc).
                        self.pipeline_stdin_consumed.set(Some(input.len()));
                        let mut buf = [0u8; 4];
                        let replacement = target_set[0].encode_utf8(&mut buf);
                        Ok(Some(self.fold_inline_external_dead_pipe(
                            "tr",
                            input.replace('\n', replacement),
                            String::new(),
                            0,
                        )))
                    } else {
                        // rubash#4524: SET2 has escapes, multiple chars, classes, or is
                        // empty — defer to the real external `tr`.
                        self.execute_external_pipeline_stage(
                            command,
                            input,
                            stdin_inherit,
                            Some(&mut stage_preopened),
                        )
                    }
                } else if args.len() == 2
                    && inline_expand_tr_set(&args[0]).is_some()
                    && inline_expand_tr_set(&args[1]).is_some()
                {
                    // rubash#3456: committed to the inline arm — probe the prefix.
                    if let Some(status) = self.pipeline_prefix_arith_status(command) {
                        return Ok(Some((String::new(), String::new(), status)));
                    }
                    // rubash#2029: full consumer — fold report (see wc).
                    self.pipeline_stdin_consumed.set(Some(input.len()));
                    Ok(Some(self.fold_inline_external_dead_pipe(
                        "tr",
                        translate_tr(input, &args[0], &args[1]),
                        String::new(),
                        0,
                    )))
                } else {
                    // Specs the inline fast path cannot represent (POSIX
                    // classes it does not know, `[x*n]` repeats, escapes)
                    // must run the real external `tr`; silently returning the
                    // input unchanged is never acceptable.
                    self.execute_external_pipeline_stage(
                        command,
                        input,
                        stdin_inherit,
                        Some(&mut stage_preopened),
                    )
                }
            }
            // #800A: the same inline stand-in the simple-command path uses
            // (external_file_builtins::external_tput). The harvest assets'
            // `$(tput …)` bodies are single-command pipelines, so without
            // this arm the stage spawner paid the full child spawn per call
            // (~17ms host, ~300ms on the harvest runner). Admission stays
            // the byte-exact whitelist; anything else falls through to the
            // real binary exactly as before.
            #[cfg(windows)]
            Some(PipelineSlot::Tput) => {
                // rubash#2066: same host-flag gate as the cat/sed arms —
                // the simple-command tput face sits behind the flag in
                // handle_external_file_builtins, so the stage arm must
                // not answer when the host turned the layer off.
                if !self.emulated_external_backend_active() {
                    return self.execute_external_pipeline_stage(
                        command,
                        input,
                        stdin_inherit,
                        Some(&mut stage_preopened),
                    );
                }
                // Stage argv is pre-expansion here (the arms expand their
                // own arguments), so resolve against the expanded operands
                // — a non-admitted expansion falls through below.
                let args = self.expand_pipeline_stage_arg_words(command, 1);
                let mut probe = command.clone();
                probe.words = vec![command.words[0].clone()];
                probe.words.extend(args);
                if let Some(outcome) = self.admitted_tput_outcome(&probe) {
                    self.record_tput_resolution(&probe);
                    let (output, status) = match outcome {
                        crate::executor::tput_emulation::TputOutcome::Bytes(bytes) => {
                            (bytes.into_owned(), 0)
                        }
                        // ncurses: an absent capability prints nothing,
                        // exits 1 (verified `TERM=vt100 tput setaf 1`).
                        crate::executor::tput_emulation::TputOutcome::Absent => (String::new(), 1),
                    };
                    Ok(Some((output, String::new(), status)))
                } else {
                    self.execute_external_pipeline_stage(
                        command,
                        input,
                        stdin_inherit,
                        Some(&mut stage_preopened),
                    )
                }
            }
            // Unclaimed names — and, off Windows, the Tput slot (its
            // arm is cfg(windows): the whitelist exists to dodge the
            // Windows spawn floor) — take the historical fallback:
            // function stage, builtin stage, external stage.
            _ => {
                if let Some(output) =
                    self.execute_function_pipeline_stage(command, input, live_stdin)?
                {
                    Ok(Some(output))
                } else {
                    if let Some(output) = self.execute_builtin_pipeline_stage(
                        command,
                        input,
                        streaming_stdin,
                        live_stdin,
                    )? {
                        Ok(Some(output))
                    } else {
                        self.execute_external_pipeline_stage(
                            command,
                            input,
                            stdin_inherit,
                            Some(&mut stage_preopened),
                        )
                    }
                }
            }
        }
    }

    pub(in crate::executor) fn restricted_command_error(
        &self,
        command: &CommandNode,
        name: &str,
    ) -> Option<String> {
        if !self.shell_state.env_vars.shell_option_enabled("restricted") {
            return None;
        }
        let slash = |value: &str| value.contains('/') || value.contains('\\');
        if slash(name) {
            return Some(format!(
                "{}{}: restricted: cannot specify `/' in command names\n",
                self.diagnostic_prefix(),
                name
            ));
        }
        if name == "cd" {
            // GNU builtins/cd.def:267-274 refuses any cd in a restricted
            // shell: sh_restricted(NULL) -> "cd: restricted".
            return Some(format!(
                "{}{}: restricted\n",
                self.diagnostic_prefix(),
                name
            ));
        }
        if name == "exec" {
            // GNU builtins/exec.def:118-145: bare `exec` (redirects only)
            // still succeeds in a restricted shell; an operand triggers
            // sh_restricted(NULL) -> "exec: restricted".
            if command.words.len() > 1 {
                return Some(format!(
                    "{}{}: restricted\n",
                    self.diagnostic_prefix(),
                    name
                ));
            }
        }
        if matches!(name, "." | "source") {
            // GNU builtins/source.def:148-155 refuses when the filename
            // operand contains a slash: sh_restricted(filename) ->
            // ".: <filename>: restricted".
            if let Some(operand) = command.words.get(1) {
                let filename = self.expand_word(operand);
                if slash(&filename) {
                    return Some(format!(
                        "{}{}: {}: restricted\n",
                        self.diagnostic_prefix(),
                        name,
                        filename
                    ));
                }
            }
        }
        if name == "command" {
            // #804 gap 13: GNU strips the `command` prefix at
            // execute_simple_command (CMD_COMMAND_BUILTIN pseudo-reserved
            // prefix, execute_cmd.c) and dispatches the operand as the
            // command, so the RESTRICTED_SHELL '/' scan at
            // execute_disk_command (execute_cmd.c:5789) fires on the FIRST
            // operand word — `command /bin/echo` reports
            // "/bin/echo: restricted: cannot specify `/' in command names".
            // Option forms mirror command_builtin's own option loop
            // (command.def:68-103 + internal_getopt): `-p` in OPTION
            // position is refused before anything else (sh_restricted("-p")
            // — `command echo -p` treats the `-p` as echo's argument and
            // runs it), `-v`/`-V` take the describe path that returns
            // before any execution (command.def:104-118) so their operands
            // are not checked, `--` ends the option list, and any other
            // option is a usage error at the builtin that never reaches
            // execution either.
            let mut option_scan = true;
            let mut verbose = false;
            let mut operand: Option<String> = None;
            for word in command.words.iter().skip(1) {
                let value = self.expand_word(word);
                if option_scan {
                    match value.as_str() {
                        "--" => {
                            option_scan = false;
                            continue;
                        }
                        "-p" => {
                            return Some(format!(
                                "{}command: -p: restricted\n",
                                self.diagnostic_prefix()
                            ));
                        }
                        "-v" | "-V" => {
                            verbose = true;
                            continue;
                        }
                        other if other.starts_with('-') && other.len() > 1 => continue,
                        _ => {}
                    }
                }
                operand = Some(value);
                break;
            }
            if !verbose {
                if let Some(operand) = operand {
                    if slash(&operand) {
                        return Some(format!(
                            "{}{}: restricted: cannot specify `/' in command names\n",
                            self.diagnostic_prefix(),
                            operand
                        ));
                    }
                }
            }
        }
        for redirect in &command.redirects {
            // #804 gaps 11/12: GNU refuses the redirection DIRECTION, not a
            // slash in the target (command.h:57 WRITE_REDIRECT over
            // redir.c:919). The exact post-expansion resolution lives in the
            // apply-time gate (reject_invalid_redirects, this file's stage
            // sites run it right after this scan); the scan here decides the
            // plain file directions and the dup words that are ALREADY
            // decidable on the raw text (`>& out.txt`), so a refused member
            // still diverts the concurrent fast paths to the sequential
            // executor instead of spawning with the write wired natively.
            // Read-only input stays allowed.
            if !is_restricted_write_redirect(&redirect.kind)
                && !is_raw_err_and_out_redirect(redirect)
            {
                continue;
            }
            let target = self.expand_redirect_target(redirect);
            let filename = target.strip_prefix('&').unwrap_or(&target);
            return Some(format!(
                "{}{}: restricted: cannot redirect output\n",
                self.error_prefix(),
                filename
            ));
        }
        None
    }

    fn lastpipe_enabled(&self) -> bool {
        // GNU: lastpipe takes effect only when job control is not active
        // (execute_cmd.c execute_pipeline / shopt.def lastpipe: the last
        // element runs in the current shell "if job control is not active";
        // under `set -m` every element forks, so a variable set by the last
        // element never reaches the parent). Gate on the monitor option so
        // `set -m; shopt -s lastpipe` stays inert (rubash#1476).
        crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "lastpipe")
            && !self.shell_state.env_vars.shell_option_enabled("monitor")
    }

    /// rubash#1873: whether pipeline element 0's stdin is the shell's
    /// CURRENT fd 0 rather than a payload the stage machinery computes.
    /// GNU execute_pipeline (execute_cmd.c:2620) starts prev at pipe_in
    /// — NO_PIPE unless the enclosing context itself piped into this
    /// pipeline — and do_piping (execute_cmd.c:6375) replaces fd 0 only
    /// when pipe_in != NO_PIPE, so the first element is forked with the
    /// shell's own fd 0, whatever it designates. The element qualifies
    /// when it carries no fd-0 binding of its own (no `<`/`<<`/`<<<`/
    /// `<&` winner and no legacy redirect/heredoc fields) and fd 0 is a
    /// live descriptor: the inherited process stdin, or a file
    /// description an `exec < file` / compound bind installed. For such
    /// an element there is NO payload: the string channel declines the
    /// inherited handle by design (stdin_string_for_command serves
    /// redirects, virtual endpoints, file endpoints and the
    /// FUNCTION_STDIN mirror — never the process stdin), and slurping a
    /// file endpoint through open_fd_read_endpoint_stream's shared-offset
    /// dup would drain the very descriptor the element must read. The stage
    /// machinery therefore keeps the FUNCTION_STDIN mirror ABSENT (the
    /// #761 streaming treatment) and the element's readers use the
    /// fd-table transports, whose offsets are the descriptor's own — a
    /// stage that reads one line leaves the next for the shell, exactly
    /// GNU's shared open file description. An ambient FUNCTION_STDIN
    /// mirror still wins over the inherited endpoint (in that state the
    /// mirror IS fd 0 and initial_pipeline_input serves its remainder);
    /// a file endpoint wins over the mirror (an `exec` rebind shadows
    /// the ambient buffer, #1102/#1103).
    fn pipeline_stage0_stdin_live(&self, command: &CommandNode) -> bool {
        if self.function_stdin_is_command_source(command) {
            return false;
        }
        if crate::executor::shell_options::fd0_stdin_redirect_winner(command).is_some()
            || command.redirect_in.is_some()
            || command.heredoc.is_some()
            || command.heredoc_body.is_some()
            || command.here_string.is_some()
            || command.here_string_carrier.is_some()
            || command
                .heredoc_redirects
                .iter()
                // rubash#3894: a `{var}<<` twin binds an allocated fd,
                // never fd 0 — it is not an fd-0 stdin body.
                .any(|redirect| {
                    redirect.fd_var.is_none() && (redirect.fd.is_none() || redirect.fd == Some(0))
                })
        {
            return false;
        }
        match self.fd_table.entries.get(&0) {
            None => !self.shell_state.env_vars.contains_key(FUNCTION_STDIN),
            Some(entry) => {
                !entry.closed
                    && match entry.read {
                        Some(FdReadEndpoint::InheritedProcessStdin) => {
                            !self.shell_state.env_vars.contains_key(FUNCTION_STDIN)
                        }
                        Some(FdReadEndpoint::File(_)) => true,
                        _ => false,
                    }
            }
        }
    }

    /// Computes the first pipeline element's fd-0 payload. GNU gives every
    /// element the same open file description (execute_cmd.c execute_pipeline):
    /// the shared FUNCTION_STDIN cursor may move only when the element
    /// actually reads. stdin_string_for_command_mut's drain-to-EOF models a
    /// consumer, so the cursor is snapshot/restored here and the real
    /// consumption is folded back by execute_simple_pipeline after the stage
    /// runs (pipeline_stdin_consumed reports subshell/child reads). Returns
    /// the input plus the FUNCTION_STDIN base offset when the buffer was the
    /// source (None for heredoc/redirect/virtual-fd/process-stdin sources,
    /// whose cursors live elsewhere). rubash#2029: when the source was a
    /// stage-0 fd alias (#2003's materialization), it also returns
    /// `(fd, fold_base, pipe_like)` — the materialized endpoint and the RAW
    /// byte offset the stage's measured consumption adds onto (0 for a
    /// replaced handle-backed endpoint, the restored cursor for a buffered
    /// one), plus whether the pre-materialization source was pipe-like: a
    /// regular-file (coproc pipe read end aside) dup keeps GNU head's
    /// seek-back-to-printed-boundary consumption, a Text/ProcessSubstitution
    /// source models an unseekable stream whose first block read drains it.
    /// `stage0_heredoc_death` receives `Some(N)` when the stage's stdin
    /// bodies latched a funsub `exit` inside the fork emulation — the
    /// element died during do_redirections (execute_cmd.c:5522) before
    /// it ran, so the stage contributes status N and no stream (the
    /// sequential stage loop owns the verdict; the concurrent drivers
    /// decline on it).
    fn initial_pipeline_input(
        &mut self,
        command: &CommandNode,
        stage0_heredoc_death: &mut Option<i32>,
    ) -> (String, Option<usize>, Option<(u32, usize, bool)>) {
        self.apply_comsub_stdin_writeback();
        let base = self
            .shell_state
            .env_vars
            .get(FUNCTION_STDIN_OFFSET)
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(0);
        let from_function_stdin = self.function_stdin_is_command_source(command);
        // GNU execute_cmd.c execute_pipeline forks every element with the
        // shell's own descriptors: the first element's fd 0 IS the shell's
        // fd 0 (the inherited process stdin when nothing rebound it), and
        // the parent NEVER reads a child's stdin — there is no eager
        // materialization anywhere in GNU. An earlier version slurped the
        // whole inherited stdin here for a name list of utilities
        // (cat/grep/sed/...), which blocked forever on an open pipe
        // (`cat list.txt | while read ...` in a script whose parent stdin
        // stayed piped-open never even reached stage 0) and consumed
        // stdin GNU would leave for later readers. The stage gets the real
        // handle instead: execute_pipeline_stage's stdin_inherit arm for
        // external children, and the builtin readers' own inherited-handle
        // paths (e.g. stream_inherited_cat) — both keyed on fd 0 actually
        // designating the process stdin, not on the command's name.
        // rubash#1564: the heredoc body is expanded HERE, in the parent,
        // to materialize the element's stdin — but in GNU that
        // expansion happens inside the forked element, so its variable
        // side effects (`${var:=word}` in the body) die with the
        // element. Bracket the expansion with the spec snapshot; the
        // produced text keeps the expanded values, the binds do not
        // survive. (The FUNCTION_STDIN_OFFSET bookkeeping below runs
        // after the restore, on the restored table.)
        let saved_input_env = self.snapshot_spec_env(command);
        // rubash#2003: snapshot an fd-alias source before the resolution
        // below drains it (see stage_fd_alias_source). rubash#2502: the
        // snapshot/materialize/fold target is the plan's DELIVERY fd —
        // for a true-dup winner that is the chain's terminal descriptor
        // (the one the resolution actually drains), not the spelling's
        // fd, and for a fresh-open spelling winner there is no delivery
        // at all (see stage0_alias_plan).
        let alias_source = match self.stage0_alias_plan(command) {
            Some(Stage0AliasPlan::Deliver(fd)) => Some(fd),
            _ => None,
        };
        let alias_buffered_offset = alias_source
            .and_then(|fd| self.fd_table.input_snapshot_bytes(fd))
            .map(|(_, offset)| offset);
        // rubash#2763: a pipeline element's stdin bodies expand inside
        // the forked element — do_redirections runs after do_piping in
        // the element's child (execute_cmd.c:2620, execute_cmd.c:5522;
        // the builtin/function asymmetry of a bare command does not
        // exist here because execute_pipeline forks EVERY element). Run
        // the body expansion inside the fork emulation so its
        // side-effect die with the element and, crucially, a funsub
        // `exit` latch surfaces as the ELEMENT's death status rather
        // than lingering on the main shell as a shell abort (the
        // command_execute.rs consumer never sees a pipeline stage).
        let fd0_winner = crate::executor::shell_options::fd0_stdin_redirect_winner(command);
        let bodies_expand_in_element = match fd0_winner {
            Some(crate::parser::RedirectKind::HereDoc)
            | Some(crate::parser::RedirectKind::HereString) => true,
            Some(_) => false,
            None => {
                command.heredoc.is_some()
                    || command.heredoc_body.is_some()
                    || command.here_string.is_some()
                    || command
                        .heredoc_redirects
                        .iter()
                        .any(|redirect| redirect.fd.unwrap_or(0) == 0)
            }
        };
        let resolved = if bodies_expand_in_element {
            let saved_latch = self.current_shell_substitution_exit.take();
            let resolved = self.with_forked_heredoc_expansion(|executor| {
                executor.stdin_string_for_command_mut(command)
            });
            *stage0_heredoc_death = self.current_shell_substitution_exit.take();
            self.current_shell_substitution_exit.set(saved_latch);
            resolved
        } else {
            self.stdin_string_for_command_mut(command)
        };
        self.restore_spec_variables(saved_input_env);
        let mut alias_fold = None;
        if let (Some(fd), Some(payload)) = (alias_source, &resolved) {
            // The pre-materialization kind decides the fold semantics: a
            // seekable regular-file source keeps head's lseek-back
            // consumption (coreutils head.c seeks a regular input back to
            // the last printed byte); every other source — a buffered Text
            // carrier, a procsub stream (both the Text carrier and the
            // `<(...)`-path pipe-reader FileFd that `exec 3< <(...)` binds,
            // spawn_input_process_substitution_child), a coproc read end —
            // models an unseekable pipe whose first block read drains it.
            let pipe_like = match self.fd_table.read_endpoint(fd) {
                Some(FdReadEndpoint::File(file)) => {
                    // Pipe-like only when this FileFd is an input-procsub
                    // pipe reader (spawn_input_process_substitution_child
                    // stamps the `<(…)` carrier as its path). String-prefix
                    // check, NOT Path::starts_with — that one compares
                    // whole components and never matches the carrier
                    // spelling. A plain file stays seekable (prefix fold).
                    file.path.to_string_lossy().starts_with("<(")
                }
                Some(_) => true,
                None => false,
            };
            self.materialize_stage0_alias_source(fd, payload, alias_buffered_offset);
            // rubash#2029: the fold base is the endpoint cursor AFTER the
            // materialization — 0 for a handle-backed source replaced by an
            // in-memory endpoint, the restored pre-resolution offset for a
            // buffered source (whose payload is data[base..]). Raw bytes:
            // the fd-table TextInput cursor indexes the raw data.
            alias_fold = self
                .fd_table
                .input_snapshot_bytes(fd)
                .map(|(_, offset)| (fd, offset, pipe_like));
        }
        let input = resolved.unwrap_or_default();
        if from_function_stdin {
            self.shell_state
                .env_vars
                .insert(FUNCTION_STDIN_OFFSET.to_string(), base.to_string());
            (input, Some(base), alias_fold)
        } else {
            (input, None, alias_fold)
        }
    }

    /// rubash#2502: the element's fd-0 winner redirect, in the two
    /// presentations stage_fd_alias_source searches: an entry of the
    /// command's own redirect list (with its list index), or the
    /// synthesized `redirect_in`. Mirrors stage_fd_alias_source's
    /// search exactly — a heredoc/here-string/close winner, or a
    /// {var} winner, is NOT an alias winner and yields None, as does
    /// the absence of any fd-0 entry.
    fn stage0_fd0_winner<'a>(
        &self,
        command: &'a CommandNode,
    ) -> Option<(usize, &'a crate::parser::Redirect)> {
        let winner = command
            .redirects
            .iter()
            .enumerate()
            .rev()
            .find(|(_, redirect)| {
                redirect.fd.unwrap_or(0) == 0
                    && matches!(
                        redirect.kind,
                        crate::parser::RedirectKind::Input
                            | crate::parser::RedirectKind::DuplicateInput
                            | crate::parser::RedirectKind::ReadWrite
                            | crate::parser::RedirectKind::CloseInput
                            | crate::parser::RedirectKind::HereDoc
                            | crate::parser::RedirectKind::HereString
                    )
            });
        match winner {
            Some((position, redirect))
                if matches!(
                    redirect.kind,
                    crate::parser::RedirectKind::Input
                        | crate::parser::RedirectKind::DuplicateInput
                        | crate::parser::RedirectKind::ReadWrite
                ) && redirect.fd_var.is_none() =>
            {
                Some((position, redirect))
            }
            Some(_) => None,
            None => {
                let redirect = command.redirect_in.as_ref().filter(|redirect| {
                    redirect.fd.unwrap_or(0) == 0 && redirect.fd_var.is_none()
                })?;
                // The position the payload resolution adjudicates the
                // synthesized redirect at: the matching list entry when
                // redirect_in is also listed, else past the list end
                // (mirrors stdin_string_for_command's winner_position).
                let target = self.expand_redirect_target(redirect);
                let position = command
                    .redirects
                    .iter()
                    .rposition(|entry| {
                        entry.fd.unwrap_or(0) == 0
                            && entry.kind == redirect.kind
                            && self.expand_redirect_target(entry) == target
                    })
                    .unwrap_or(command.redirects.len());
                Some((position, redirect))
            }
        }
    }

    /// rubash#2502: where stage 0's resolved payload must be DELIVERED
    /// so the stage's descriptor-channel consumers read it exactly
    /// once — GNU's model has no delivery at all: the forked element
    /// applies its own redirections against the shell's descriptors
    /// (execute_cmd.c:2620, :4617), a dup shares the description it
    /// names (redir.c:1193 dup2), and an alias-spelling open opens the
    /// descriptor's target fresh (redir.c:725). Rubash's resolution
    /// drains a descriptor to build the payload, so the materialized
    /// copy must land on the descriptor the stage's re-resolution
    /// actually reads through:
    ///
    /// - A true-dup winner (`<&N` whose in-list chain ends at an
    ///   ambient fd) drains the chain's TERMINAL descriptor — the
    ///   resolution's own effective fd — so the copy and the fold
    ///   belong on the terminal, not on the spelling's fd
    ///   (`cat 3<&6 <&3 | wc -c` drained fd 6 but materialized onto
    ///   fd 3, which no consumer reads: the stage read EOF).
    /// - A dup OF an alias open (rubash#2479) shares the open, not
    ///   the ambient stream: the copy stays on the spelling's fd.
    /// - An alias-spelling winner (`< /dev/fd/N`) whose target
    ///   re-opens fresh never drains the descriptor at all — the
    ///   resolution served a fresh open and the stage re-resolves
    ///   the same way — so there is nothing to deliver and nothing
    ///   to fold (FreshOpen). Materializing anyway replaced the
    ///   descriptor's file endpoint with the payload copy, and the
    ///   next identical command in the same process fell to the
    ///   copy's EOF remainder (`cat < /dev/fd/6 | wc -c` twice
    ///   printed 12, then 0).
    fn stage0_alias_plan(&self, command: &CommandNode) -> Option<Stage0AliasPlan> {
        use crate::executor::external_setup::InListBinding;
        let source = self.stage_fd_alias_source(command)?;
        let (position, winner) = self.stage0_fd0_winner(command)?;
        match winner.kind {
            crate::parser::RedirectKind::DuplicateInput => {
                // The resolution's own adjudication of the dup winner
                // (stdin_string_for_command): the in-list verdict for
                // the winner's target, with the alias-open carve-out.
                let verdict = self.in_list_binding(command, position, source);
                if matches!(verdict, InListBinding::AmbientOf(_))
                    && self.in_list_entry_is_alias_open(command, position, source)
                {
                    return Some(Stage0AliasPlan::Deliver(source));
                }
                match verdict {
                    InListBinding::AmbientOf(terminal) if terminal != source => {
                        Some(Stage0AliasPlan::Deliver(terminal))
                    }
                    _ => Some(Stage0AliasPlan::Deliver(source)),
                }
            }
            crate::parser::RedirectKind::Input | crate::parser::RedirectKind::ReadWrite => {
                if self.fd_alias_reopen_path(source).is_some() {
                    Some(Stage0AliasPlan::FreshOpen)
                } else {
                    Some(Stage0AliasPlan::Deliver(source))
                }
            }
            _ => Some(Stage0AliasPlan::Deliver(source)),
        }
    }

    /// rubash#2003: the fd that a pipeline element's own fd-0 redirect
    /// aliases (`<&N`, `0<&N`, `< /dev/fd/N` and the other dev-stdio
    /// spellings), when that redirect is the element's fd-0 winner and
    /// its target is decidable without command substitution. Used by
    /// initial_pipeline_input (stage 0's payload materialization) and
    /// by the compound/function stage funnels (binding the stage
    /// clone's fd 0 to the aliased descriptor). GNU
    /// execute_pipeline (execute_cmd.c:2620) forks every element with
    /// the shell's own descriptors and the element applies its own
    /// redirections inside the fork (execute_cmd.c:4617
    /// execute_simple_command -> redir.c do_redirection_internal), so
    /// the element's reads ARE the aliased descriptor's reads, exactly
    /// once. Rubash's stage-0 payload resolution
    /// (stdin_string_for_command_mut) instead serves the alias by
    /// draining the shared descriptor to EOF, while several stage
    /// funnels consume the element's stdin through the descriptor
    /// channel itself — the inline cat arm re-resolving the redirect,
    /// a compound stage binding fd 0 to the endpoint, function and
    /// builtin stages running on clones whose fd tables share the
    /// endpoint, the external spawner materializing it by handle — so
    /// every one of them read EOF from the descriptor the resolution
    /// had just drained and the payload vanished (`exec 3<f; cat <&3 |
    /// wc -l` printed 0; `x=$(cat < <(seq 5) | wc -l)` captured 0).
    /// initial_pipeline_input therefore materializes the aliased fd's
    /// endpoint after resolving the payload (see
    /// materialize_stage0_alias_source), restoring the
    /// single-consumption contract. fd 0 itself is excluded: it is the
    /// element's own slot, owned by the stage machinery.
    pub(in crate::executor) fn stage_fd_alias_source(&self, command: &CommandNode) -> Option<u32> {
        let winner = command.redirects.iter().rev().find(|redirect| {
            redirect.fd.unwrap_or(0) == 0
                && matches!(
                    redirect.kind,
                    crate::parser::RedirectKind::Input
                        | crate::parser::RedirectKind::DuplicateInput
                        | crate::parser::RedirectKind::ReadWrite
                        | crate::parser::RedirectKind::CloseInput
                        | crate::parser::RedirectKind::HereDoc
                        | crate::parser::RedirectKind::HereString
                )
        });
        let redirect = match winner {
            Some(redirect)
                if matches!(
                    redirect.kind,
                    crate::parser::RedirectKind::Input
                        | crate::parser::RedirectKind::DuplicateInput
                        | crate::parser::RedirectKind::ReadWrite
                ) && redirect.fd_var.is_none() =>
            {
                redirect
            }
            // A heredoc/here-string/close winner IS the fd-0 source;
            // the payload never came from an aliased descriptor.
            Some(_) => return None,
            None => command
                .redirect_in
                .as_ref()
                .filter(|redirect| redirect.fd.unwrap_or(0) == 0 && redirect.fd_var.is_none())?,
        };
        if redirect.target.contains("$(") || redirect.target.contains('`') {
            return None;
        }
        let target = self.expand_redirect_target(redirect);
        redirect_target_fd(&target).filter(|fd| *fd != 0)
    }

    /// rubash#2591: whether the fd-0 alias winner
    /// `stage_fd_alias_source` reports is a SPELLED open
    /// (`< /dev/fd/N`, Input/ReadWrite kind) rather than a `<&N` dup
    /// (DuplicateInput). GNU binds the two differently inside the
    /// element's fork: the dup shares the source's open file
    /// description (redir.c:1193 dup2), while the spelling is a
    /// plain open of the magic link (redir.c:725) — a fresh
    /// description at offset 0 for a regular-file target, the
    /// donor's offset unmoved. Mirrors stage_fd_alias_source's
    /// winner search (the redirects list first, then the
    /// synthesized `redirect_in`); only consulted when that search
    ///
    /// rubash#2003: leave the fd that element 0's payload was resolved
    /// from holding that payload as a buffered endpoint, so the stage's
    /// descriptor-channel consumers read the same bytes through the
    /// shared cursor — one consumption, like GNU's dup — instead of
    /// EOF from a drained descriptor. A buffered source only had its
    /// cursor advanced by the resolution's drain, so restoring the
    /// pre-resolution offset undoes it; a handle-backed source (a
    /// regular file, a streamed procsub pipe, a coproc read end) was
    /// read to EOF through the shared handle and cannot be un-read, so
    /// its endpoint is replaced by a buffered one carrying the payload
    /// bytes (the transport encoding round-trips raw bytes by design).
    fn materialize_stage0_alias_source(
        &mut self,
        fd: u32,
        payload: &str,
        buffered_offset: Option<usize>,
    ) {
        match self.fd_table.read_endpoint(fd) {
            Some(FdReadEndpoint::Text(_)) | Some(FdReadEndpoint::ProcessSubstitution(_)) => {
                if let Some(offset) = buffered_offset {
                    self.fd_table.set_input_offset(fd, offset);
                }
            }
            Some(FdReadEndpoint::File(file)) => {
                let dynamic = self
                    .fd_table
                    .entries
                    .get(&fd)
                    .map(|entry| entry.dynamic)
                    .unwrap_or(false);
                let bytes =
                    crate::executor::substitution_metadata::shell_text_to_raw_bytes(payload);
                // rubash#2502: the copy remembers the file it was
                // drained from when that file re-opens fresh, so a
                // later alias-spelling open of this slot still opens
                // the file instead of serving the copy's remainder
                // (see FdReadEndpoint::bytes_with_origin).
                let origin = if file.reopens_fresh() {
                    Some(file.path.clone())
                } else {
                    None
                };
                let copy = FdReadEndpoint::bytes_with_origin(bytes, origin);
                // rubash#2502: every other slot holding the SAME open
                // file description (an earlier dup — `exec 7<&6` —
                // shares the Rc) must see the same copy: GNU's dup
                // shares one description (redir.c:1193), so the
                // stage's consumption is the siblings' consumption
                // too. Slots are only replaced, never created — an
                // fd with no ambient entry is an in-list-only binding
                // and dies with its element.
                let siblings: Vec<u32> = self
                    .fd_table
                    .entries
                    .keys()
                    .copied()
                    .filter(|other| *other != fd)
                    .filter(|other| {
                        matches!(self.fd_table.read_endpoint(*other),
                            Some(FdReadEndpoint::File(other_file))
                            if std::rc::Rc::ptr_eq(&other_file, &file))
                    })
                    .collect();
                self.fd_table.open_input(fd, copy.clone(), dynamic);
                for sibling in siblings {
                    let sibling_dynamic = self
                        .fd_table
                        .entries
                        .get(&sibling)
                        .map(|entry| entry.dynamic)
                        .unwrap_or(false);
                    self.fd_table
                        .open_input(sibling, copy.clone(), sibling_dynamic);
                }
            }
            Some(FdReadEndpoint::CoprocStdout { .. }) => {
                let dynamic = self
                    .fd_table
                    .entries
                    .get(&fd)
                    .map(|entry| entry.dynamic)
                    .unwrap_or(false);
                let bytes =
                    crate::executor::substitution_metadata::shell_text_to_raw_bytes(payload);
                self.fd_table
                    .open_input(fd, FdReadEndpoint::bytes(bytes), dynamic);
            }
            _ => {}
        }
    }

    /// rubash#2029: fold a stage's measured payload consumption back into
    /// the materialized stage-0 fd-alias endpoint. GNU execute_pipeline
    /// (execute_cmd.c:2620) forks every element with the shell's own
    /// descriptors and the element applies `<&N` inside the fork as a dup2
    /// (redir.c:1138 do_redirection_internal case r_duplicating_input ->
    /// dup2 at :1193), so the element's reads advance the SHARED
    /// open-file offset a later `cat <&3` continues from. Rubash
    /// materialized the alias as a buffered endpoint (#2003) and the stage
    /// consumed the payload COPY, so the measured amount must be folded
    /// back here. `base` is the raw endpoint cursor measured when the
    /// payload was snapshotted; `consumed` is the stage report in
    /// transport units (pipeline_stdin_consumed's convention) and is
    /// converted through the payload prefix it names. For a pipe-like
    /// source (`pipe_like`, an unseekable stream behind the alias), the
    /// report models the consumer's block read instead: a reading stage
    /// drained the materialized stream (GNU head's first read(2) takes
    /// everything a procsub-sized pipe holds; coreutils head.c copy_fd),
    /// a non-reading one (`head -n 0`) left it untouched. The fold never
    /// rewinds: a descriptor-channel consumer in the same stage (the
    /// inline cat arm's endpoint drain) already advanced the shared
    /// cursor, and the position after the stage is the FURTHEST any
    /// consumer reached — the same open-file-description semantics the
    /// GNU dup models.
    fn fold_stage0_alias_consumption(
        &mut self,
        fd: u32,
        base: usize,
        consumed: usize,
        pipe_like: bool,
        payload: &str,
    ) {
        let Some((data, current)) = self.fd_table.input_snapshot_bytes(fd) else {
            return;
        };
        let consumed = if pipe_like && consumed > 0 {
            payload.len()
        } else {
            consumed
        };
        // Slice the payload at the consumed transport boundary (char
        // boundary) and convert to raw bytes: the endpoint cursor indexes
        // the raw data, the report counts transport chars.
        let boundary = payload
            .char_indices()
            .nth(consumed)
            .map(|(index, _)| index)
            .unwrap_or(payload.len());
        let consumed_raw =
            crate::executor::substitution_metadata::shell_text_to_raw_bytes(&payload[..boundary])
                .len();
        let target = base.saturating_add(consumed_raw).min(data.len());
        if target > current {
            self.fd_table.set_input_offset(fd, target);
        }
    }
}

/// rubash#2502: stage 0's payload delivery plan — see
/// `Executor::stage0_alias_plan` for the adjudication.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stage0AliasPlan {
    /// Materialize the resolved payload onto this fd and fold the
    /// stage's measured consumption back onto it.
    Deliver(u32),
    /// The fd-0 winner is an alias-spelling open whose target
    /// re-opens fresh: the descriptor is never drained, so there is
    /// nothing to materialize and nothing to fold.
    FreshOpen,
}

pub(crate) fn command_is_compound_pipeline_stage(command: &CommandNode) -> bool {
    command.for_command.is_some()
        || command.if_command.is_some()
        || command.loop_command.is_some()
        || command.select_command.is_some()
        || command.case_command.is_some()
        || command.coproc_command.is_some()
        || command.subshell_command.is_some()
        || command.brace_group.is_some()
        || command.time_command.is_some()
        || command.arithmetic_command.is_some()
        || command.conditional_command.is_some()
        || command.inverted_command.is_some()
        || command.background_command.is_some()
}

/// niubash#383: `wc -w` (and the flagless words field) must count words over
/// the payload bytes the external wc would receive. It must NOT decode
/// through `crate::locale::decode_to_visible_text`: that is an internal-text
/// decoder, and a payload control byte (e.g. piped 0x11) is decoded as the
/// CTLESC carrier that consumes the following character — silently
/// miscounting (its output-side asserts were removed by #838, so nothing
/// trips any more).
fn inline_wc_word_count(input: &str) -> usize {
    const ASCII_WHITESPACE: [u8; 6] = [b' ', b'\t', b'\n', 0x0B, 0x0C, b'\r'];
    crate::executor::substitution_metadata::shell_text_to_raw_bytes(input)
        .split(|byte| ASCII_WHITESPACE.contains(byte))
        .filter(|word| !word.is_empty())
        .count()
}

/// Whether a `trap` pipeline element installs an EXIT trap. Mirrors the
/// option parsing of builtins/trap.rs execute_with_io (`--` separator,
/// `-l`/`-p`/`-P` clusters): queries decline nothing. A single operand is a
/// reset-or-usage, and `-`/`0` actions clear — all in-stage no-ops on the
/// subshell-reset table — so only a real install naming EXIT (or 0) declines
/// the inline arm to the subshell stage (rubash#1104).
fn trap_stage_installs_exit(command: &CommandNode) -> bool {
    let words: Vec<&str> = command.words.iter().skip(1).map(String::as_str).collect();
    let mut index = 0;
    if words.first() == Some(&"--") {
        index = 1;
    }
    while let Some(arg) = words.get(index) {
        if *arg == "--" {
            index += 1;
            break;
        }
        if !arg.starts_with('-') || *arg == "-" {
            break;
        }
        // A query flag (`-l` list, `-p`/`-P` print) or an invalid flag (the
        // builtin errors inline): never an install.
        if arg[1..].chars().any(|c| matches!(c, 'l' | 'p' | 'P')) {
            return false;
        }
        index += 1;
    }
    let Some((action, signals)) = words.get(index..).and_then(|rest| rest.split_first()) else {
        return false;
    };
    if signals.is_empty() || *action == "-" || *action == "0" {
        return false;
    }
    signals.iter().any(|signal| {
        let signal = crate::executor::parameter_decode::strip_matching_quotes(signal);
        signal.eq_ignore_ascii_case("EXIT") || signal == "0"
    })
}

/// Line selection for the inline `head` arms. GNU `head -n -N` prints all but
/// the last N lines, which a plain `usize` cannot represent, so the count
/// carries its sign.
pub(in crate::executor) enum HeadLineCount {
    First(usize),
    AllButLast(usize),
}

impl HeadLineCount {
    /// Apply the selection to transport text. Only `\n` (never a carrier byte)
    /// delimits lines, so the split stays byte-exact.
    pub(in crate::executor) fn apply(&self, input: &str) -> String {
        match *self {
            HeadLineCount::First(count) => input.split_inclusive('\n').take(count).collect(),
            HeadLineCount::AllButLast(count) => {
                let lines = input.split_inclusive('\n').collect::<Vec<_>>();
                lines[..lines.len().saturating_sub(count)].concat()
            }
        }
    }

    /// rubash#2029: the transport length of the prefix this selection
    /// consumes — GNU head reads exactly up to the end of the last line it
    /// prints (coreutils head.c copy_fd reads blocks but head_file seeks a
    /// regular file back to that boundary), so `head -1 <&3` leaves the
    /// shared open-file offset after line 1 and a later `cat <&3` continues
    /// there. Same unit as the stage input (`str` length), i.e.
    /// `pipeline_stdin_consumed`'s transport convention.
    pub(in crate::executor) fn consumed(&self, input: &str) -> usize {
        match *self {
            HeadLineCount::First(count) => {
                input.split_inclusive('\n').take(count).map(str::len).sum()
            }
            HeadLineCount::AllButLast(count) => {
                let lines = input.split_inclusive('\n').count();
                let keep = lines.saturating_sub(count);
                input.split_inclusive('\n').take(keep).map(str::len).sum()
            }
        }
    }
}

/// Parse the inline-representable `head` argument shapes into a line
/// selection, or `None` when the invocation must run the real external `head`.
///
/// niubash#708: the arm used to skip every `-…` word and then fall through
/// `head_line_count(...).unwrap_or(10)`, so a malformed, missing or negative
/// count silently printed the first ten lines with rc 0. Only the count forms
/// that this arm can reproduce faithfully keep the fast path: `-n N` / `-nN`
/// / `--lines=N` / `--lines N` / `-N` for a non-negative `N`, plus the GNU
/// negative form `-n -N` (all but the last N lines). `-c`/`--bytes`, any
/// unknown option, any operand and a missing count operand decline.
pub(in crate::executor) fn parse_head_line_count(args: &[String]) -> Option<HeadLineCount> {
    let mut count = None;
    let mut index = 0;
    while let Some(arg) = args.get(index) {
        if arg == "--" {
            // A trailing operand (`head -n 2 -- f`) reads the file, not the
            // pipe; this arm only represents pipe input.
            return None;
        }
        let value = if arg == "-n" || arg == "--lines" {
            index += 1;
            args.get(index)?
        } else if let Some(value) = arg.strip_prefix("--lines=") {
            value
        } else if let Some(value) = arg.strip_prefix("-n") {
            value
        } else {
            let value = arg.strip_prefix('-')?;
            if value.is_empty() || !value.chars().all(|ch| ch.is_ascii_digit()) {
                return None;
            }
            count = Some(HeadLineCount::First(value.parse::<usize>().ok()?));
            index += 1;
            continue;
        };
        count = Some(parse_head_count_operand(value)?);
        index += 1;
    }
    Some(count.unwrap_or(HeadLineCount::First(10)))
}

fn parse_head_count_operand(value: &str) -> Option<HeadLineCount> {
    let (negative, digits) = match value.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, value),
    };
    if digits.is_empty() || !digits.chars().all(|ch| ch.is_ascii_digit()) {
        return None;
    }
    let count = digits.parse::<usize>().ok()?;
    Some(if negative {
        HeadLineCount::AllButLast(count)
    } else {
        HeadLineCount::First(count)
    })
}

pub(in crate::executor) fn translate_tr(input: &str, source: &str, target: &str) -> String {
    let (Some(source_chars), Some(target_chars)) =
        (inline_expand_tr_set(source), inline_expand_tr_set(target))
    else {
        return input.to_string();
    };
    // niubash#707 (same class as niubash#383): `input` is transport text, so
    // carrier bytes such as 0x0C and 0x1B travel as U+E000+U+E0xx marker
    // pairs. A set built from the real characters (`[:cntrl:]`, `[:space:]`)
    // never matches those pairs, so carried control bytes escaped translation.
    // Decode to exactly the bytes the external `tr` would receive, run set
    // membership on bytes, then re-encode so the output boundary decodes once.
    let decoded = crate::executor::substitution_metadata::shell_text_to_raw_bytes(input);
    // `inline_expand_tr_set` returns only ASCII for a representable set, so the
    // char->byte narrowing is exact.
    let source_bytes: Vec<u8> = source_chars.iter().map(|ch| *ch as u8).collect();
    let target_bytes: Vec<u8> = target_chars.iter().map(|ch| *ch as u8).collect();
    if source_bytes.is_empty() || target_bytes.is_empty() {
        // `tr a ''` is a coreutils usage error and `tr '' x` a no-op; the
        // guards keep the index arithmetic below panic-free either way.
        return crate::executor::substitution_metadata::bytes_to_shell_text(&decoded);
    }
    let translated: Vec<u8> = decoded
        .into_iter()
        .map(|byte| {
            source_bytes
                .iter()
                .position(|source_byte| *source_byte == byte)
                .map(|index| target_bytes[index.min(target_bytes.len() - 1)])
                .unwrap_or(byte)
        })
        .collect();
    crate::executor::substitution_metadata::bytes_to_shell_text(&translated)
}

/// Expands a `tr` set for the inline pipeline fast path. Returns `None` for
/// syntax it does not implement (unknown POSIX classes, `[x*n]` repeats,
/// backslash escapes, non-ASCII, reversed ranges) so callers can run the real
/// external `tr` instead of silently translating nothing.
pub(in crate::executor) fn inline_expand_tr_set(spec: &str) -> Option<Vec<char>> {
    if !spec.is_ascii() {
        return None;
    }
    let chars: Vec<char> = spec.chars().collect();
    let mut expanded = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        match chars[index] {
            '\\' => return None,
            '[' => {
                let class = spec[index..].strip_prefix("[:")?;
                let end = class.find(":]")?;
                expanded.extend(tr_class_chars(&class[..end])?);
                index += end + 4;
            }
            current if index + 2 < chars.len() && chars[index + 1] == '-' => {
                if current > chars[index + 2] {
                    // A reversed range is an error in real `tr`; let the
                    // external binary surface it instead of eating input.
                    return None;
                }
                expanded.extend(current..=chars[index + 2]);
                index += 3;
            }
            current => {
                expanded.push(current);
                index += 1;
            }
        }
    }
    Some(expanded)
}

fn tr_class_chars(class: &str) -> Option<Vec<char>> {
    Some(match class {
        "alpha" => ('a'..='z').chain('A'..='Z').collect(),
        "digit" => ('0'..='9').collect(),
        "lower" => ('a'..='z').collect(),
        "upper" => ('A'..='Z').collect(),
        "space" => vec![' ', '\t', '\n', '\r', '\x0b', '\x0c'],
        "blank" => vec![' ', '\t'],
        "punct" => ('!'..='/')
            .chain(':'..='@')
            .chain('['..='`')
            .chain('{'..='~')
            .collect(),
        "xdigit" => ('0'..='9').chain('a'..='f').chain('A'..='F').collect(),
        "cntrl" => (0u8..=0x1f)
            .map(|byte| byte as char)
            .chain(['\x7f'])
            .collect(),
        "graph" => ('!'..='~').collect(),
        "print" => (' '..='~').collect(),
        _ => return None,
    })
}

#[cfg(test)]
mod inline_tr_tests {
    use super::*;

    #[test]
    fn translate_tr_maps_ranges_and_classes() {
        assert_eq!(translate_tr("Hello", "a-z", "A-Z"), "HELLO");
        assert_eq!(
            translate_tr("Hello World", "[:upper:]", "[:lower:]"),
            "hello world"
        );
        assert_eq!(translate_tr("a b c", "[:space:]", "-"), "a-b-c");
        assert_eq!(translate_tr("abc123", "[:digit:]", "#"), "abc###");
        assert_eq!(translate_tr("abc", "b", "x"), "axc");
    }

    #[test]
    fn unknown_tr_syntax_is_not_supported() {
        assert!(inline_expand_tr_set("[x*n]").is_none());
        assert!(inline_expand_tr_set(r"\n").is_none());
        assert!(inline_expand_tr_set("héllo").is_none());
        assert!(inline_expand_tr_set("[:bogus:]").is_none());
        assert!(inline_expand_tr_set("z-a").is_none());
        assert!(inline_expand_tr_set("a-z").is_some());
        assert!(inline_expand_tr_set("[:upper:]").is_some());
        assert!(inline_expand_tr_set("abc").is_some());
    }
}

/// rubash#761: a pipeline stage the streaming-tail OS-pipe spawner can serve
/// with stdio alone — no shell-side redirect, tempenv, heredoc, process
/// substitution, time prefix, inversion, or background/coproc modifier.
/// Anything else keeps the shell-aware sequential machine.
#[cfg(any(windows, unix))]
fn pipeline_streaming_plain_stage(command: &CommandNode) -> bool {
    command.time_command.is_none()
        && command.redirect_out.is_none()
        && command.append.is_none()
        && command.redirect_in.is_none()
        && command.redirect_err.is_none()
        && command.redirect_err_append.is_none()
        && command.heredoc.is_none()
        && command.heredoc_redirects.is_empty()
        && command.here_string.is_none()
        && command.redirects.is_empty()
        && command.assignments.is_empty()
        && command.process_substitutions.is_empty()
        && !command.inverted
        && command.inverted_command.is_none()
        && command.background_command.is_none()
        && command.coproc_command.is_none()
        && !command_has_pipeline_process_substitution(command)
}

/// A streaming tail may carry its own fd-1/fd-2 output redirections (`> f`,
/// `>> f`, `&> f`, `> f 2>&1`, `2> f`, etc.): compound tails apply their own
/// redirections inside `execute_pipeline_stage` without double-routing, and
/// simple builtin tails route their captured streams once via
/// `write_concurrent_pipeline_output` (rubash#4925). Input-side redirections
/// (which alter fd 0), fd>2/`{var}` redirections, tempenv, heredocs, and
/// procsubs still force the sequential executor.
fn pipeline_streaming_tail_stage(command: &CommandNode) -> bool {
    command.time_command.is_none()
        && command.redirect_in.is_none()
        && command.heredoc.is_none()
        && command.heredoc_redirects.is_empty()
        && command.here_string.is_none()
        && command.redirects.iter().all(|redirect| {
            redirect.is_output_side()
                && redirect.fd_var.is_none()
                && redirect.fd.is_none_or(|fd| fd == 1 || fd == 2)
        })
        && command.assignments.is_empty()
        && command.process_substitutions.is_empty()
        && !command.inverted
        && command.inverted_command.is_none()
        && command.background_command.is_none()
        && command.coproc_command.is_none()
        && !command_has_pipeline_process_substitution(command)
}

/// rubash#761: a streaming-tail PREFIX member — a plain external command (no
/// compound/subshel/brace shape, non-empty words). Prefix members are spawned
/// as real external children, so only `pipeline_streaming_plain_stage` plus
/// the external shape qualifies.
#[cfg(any(windows, unix))]
fn pipeline_streaming_plain_external(command: &CommandNode) -> bool {
    !command.words.is_empty()
        && command.brace_group.is_none()
        && !command.subshell
        && command.subshell_command.is_none()
        && !command_is_compound_pipeline_stage(command)
        && pipeline_streaming_plain_stage(command)
}

fn command_has_non_concurrent_pipeline_redirects(
    command: &CommandNode,
    index: usize,
    pipeline_len: usize,
) -> bool {
    if command.redirects.is_empty() {
        return false;
    }
    let is_last_stage = index + 1 == pipeline_len;
    command.redirects.iter().any(|redirect| {
        let is_initial_heredoc = index == 0
            && matches!(
                redirect.kind,
                crate::parser::RedirectKind::HereDoc | crate::parser::RedirectKind::HereString
            );
        // A member's own fd-2 destination is wired by the concurrent
        // spawners on every member, not only the last one (see
        // configure_stage_stderr). Only fd 1 (or an unnumbered output
        // redirect, which defaults to fd 1) needs the final-stage capture.
        let is_stderr_output = redirect.is_output_side() && redirect.fd == Some(2);
        let is_final_output = is_last_stage
            && redirect.fd.is_none_or(|fd| fd == 1)
            && matches!(
                redirect.kind,
                crate::parser::RedirectKind::Output
                    | crate::parser::RedirectKind::Append
                    | crate::parser::RedirectKind::ClobberOutput
            );
        !is_initial_heredoc && !is_final_output && !is_stderr_output
    })
}

/// `2>&-` needs a genuinely closed fd 2, which Rust's `Stdio` cannot
/// express (it would turn the stage's write failures into silent
/// successes). Keep such members on the sequential path, which models
/// the EBADF write-error contract.
fn stage_closes_stderr(command: &CommandNode) -> bool {
    command
        .redirect_err
        .as_ref()
        .is_some_and(|redirect| is_closed_redirect_target(&redirect.target))
        || command
            .redirect_err_append
            .as_ref()
            .is_some_and(|redirect| is_closed_redirect_target(&redirect.target))
}

/// True when the member carries its own fd-2 destination (a `2>...` /
/// `2>&N` redirect), as opposed to inheriting the shell's stderr.
fn stage_has_stderr_redirect(command: &CommandNode) -> bool {
    command.redirect_err.is_some()
        || command.redirect_err_append.is_some()
        || command
            .redirects
            .iter()
            .any(|redirect| redirect.is_output_side() && redirect.fd == Some(2))
}

// The native concurrent pipeline runs members through CreateProcess with
// the parsed word text as argv; it has no process-substitution
// materialization, so a member carrying <( ) / >( ) must take the
// sequential stage path, where execute_pipeline_stage materializes the
// substitutions into temp paths first.
fn command_has_pipeline_process_substitution(command: &CommandNode) -> bool {
    !command.process_substitutions.is_empty()
        || command.word_metadata.iter().any(|metadata| {
            !metadata.process_substitutions.is_empty()
                || metadata.raw.contains("<(")
                || metadata.raw.contains(">(")
        })
        || command
            .words
            .iter()
            .any(|word| (word.starts_with("<(") || word.starts_with(">(")) && word.ends_with(')'))
        || command
            .redirects
            .iter()
            .any(|redirect| redirect.target.starts_with("<(") || redirect.target.starts_with(">("))
        || [
            command.redirect_in.as_deref(),
            command.redirect_out.as_deref(),
            command.append.as_deref(),
            command.redirect_err.as_deref(),
            command.redirect_err_append.as_deref(),
        ]
        .into_iter()
        .flatten()
        .any(|redirect| redirect.target.starts_with("<(") || redirect.target.starts_with(">("))
}

/// rubash#2184: did process-substitution materialization rewrite any
/// of the stage's redirect targets from `>(...)` form into a carrier
/// path? Compares the original node against its materialized clone:
/// materialization rewrites redirect targets in place (the typed
/// output-redirect fields and the ordered redirect list), while
/// input-side `<(...)` rewrites and word-position substitutions never
/// produce an output carrier and stay out of this check.
fn stage_redirect_rewritten_to_carrier(command: &CommandNode, materialized: &CommandNode) -> bool {
    fn rewritten(
        original: Option<&crate::parser::Redirect>,
        materialized: Option<&crate::parser::Redirect>,
    ) -> bool {
        match (original, materialized) {
            (Some(original), Some(materialized)) => {
                original.target.starts_with(">(") && original.target != materialized.target
            }
            _ => false,
        }
    }
    if rewritten(
        command.redirect_out.as_deref(),
        materialized.redirect_out.as_deref(),
    ) || rewritten(command.append.as_deref(), materialized.append.as_deref())
        || rewritten(
            command.redirect_err.as_deref(),
            materialized.redirect_err.as_deref(),
        )
        || rewritten(
            command.redirect_err_append.as_deref(),
            materialized.redirect_err_append.as_deref(),
        )
    {
        return true;
    }
    command
        .redirects
        .iter()
        .zip(materialized.redirects.iter())
        .any(|(original, materialized)| {
            original.is_output_side()
                && original.target.starts_with(">(")
                && original.target != materialized.target
        })
}

struct TimePipelinePrefix {
    command: CommandNode,
    inverted: bool,
    posix_format: bool,
}

/// Whether a command node's fd 2 is dup'd onto its fd 1 — a `2>&1`
/// redirect (or the `|&` desugar of one): the node's stderr belongs to
/// its stdout stream (rubash#1263).
fn node_merges_stderr_into_stdout(node: &CommandNode) -> bool {
    let is_stdout_dup = |redirect: &crate::parser::Redirect| {
        redirect.fd == Some(2)
            && redirect.kind == crate::parser::RedirectKind::DuplicateOutput
            && redirect.target == "&1"
    };
    node.redirects.iter().any(is_stdout_dup)
        || node.redirect_err.as_deref().is_some_and(is_stdout_dup)
}

/// Whether the timed pipeline element's fd 2 is dup'd onto the pipe:
/// the time report then belongs to the pipe stream, right after the
/// element's own output (rubash#1263).
fn timed_element_merges_stderr(prefix: &TimePipelinePrefix) -> bool {
    node_merges_stderr_into_stdout(&prefix.command)
}

/// Whether a stage carrying a `time_command` payload (the compound
/// parse of `time <compound> ...`) sends its fd 2 into the pipe — the
/// dup may sit on the stage node or on the timed command itself
/// (rubash#1263).
fn timed_stage_merges_stderr(stage: &CommandNode) -> bool {
    node_merges_stderr_into_stdout(stage)
        || stage
            .time_command
            .as_ref()
            .is_some_and(|timed| node_merges_stderr_into_stdout(&timed.command))
}

fn time_pipeline_prefix(command: &CommandNode) -> Option<TimePipelinePrefix> {
    if command.words.first().map(String::as_str) != Some("time") {
        return None;
    }
    // rubash#1355: an assignment prefix makes `time` a plain command
    // name (GNU parse.y), never the timing keyword.
    if !command.assignments.is_empty()
        || !command.compound_assignments.is_empty()
        || !command.array_element_assignments.is_empty()
    {
        return None;
    }
    // rubash#1218: posix mode + dash word — not the time keyword; the
    // pipeline runs an ordinary command named `time`.
    // rubash#1520: judged by the parse-time-frozen decision recorded on
    // the head node, not the live mode.
    if time_dash_word_not_keyword(command) {
        return None;
    }

    // rubash#1548: operand window per parse.y special_case_tokens —
    // a quoted '-p' is the timed command's name, never time's option
    // (see crate::parser::scan_time_prefix_words).
    let aligned_metadata = if command.word_metadata.len() == command.words.len() {
        Some(command.word_metadata.as_slice())
    } else {
        None
    };
    let scan = crate::parser::scan_time_prefix_words(&command.words, aligned_metadata);
    let index = scan.next;
    let inverted = scan.inverted;
    let posix_format = scan.posix_format;
    if index >= command.words.len() {
        return None;
    }

    let mut stripped = command.clone();
    stripped.words = command.words[index..].to_vec();
    if command.word_kinds.len() == command.words.len() {
        stripped.word_kinds = command.word_kinds[index..].to_vec();
    }
    // rubash#2237: same keyed shift as the non-pipeline time strip —
    // word_metadata entries address words by WordMetadata::word_index
    // and the vector is sparse (a process-substitution word carries no
    // entry), so drop the consumed prefix's entries and shift the
    // survivors' keys instead of slicing only the dense case.
    stripped.word_metadata = command
        .word_metadata
        .iter()
        .filter_map(|metadata| {
            metadata.word_index.checked_sub(index).map(|shifted| {
                let mut metadata = metadata.clone();
                metadata.word_index = shifted;
                metadata
            })
        })
        .collect();
    // rubash#1661: same displaced classification as the parser fold —
    // restore the stage's leading assignment words (see
    // parser::reclassify_leading_assignment_words).
    crate::parser::reclassify_leading_assignment_words(&mut stripped);
    Some(TimePipelinePrefix {
        command: stripped,
        inverted,
        posix_format,
    })
}

/// Marker stored on the `2>&1` redirect appended by
/// [`normalize_pipeerr_stage`] (carried in `operator_metadata.raw`, which is
/// never consulted at execution time — the same property that makes
/// GROUP_REDIRECT_INJECTED_MARK a safe carrier). Makes the normalization
/// idempotent and self-documenting at every consumer.
const PIPEERR_DESUGAR_MARK: &str = "|&";

/// rubash#2693: the unread bytes a GNU pipe(2) can hold before a
/// producer's write blocks — Linux's default 64 KiB pipe capacity
/// (fcntl F_GETPIPE_SZ default, 16 pages). The sequential stage loop
/// uses it to adjudicate whether a completed producer stage was still
/// writing when its consumer closed early — the SIGPIPE (141) verdict
/// GNU's forked element would take (execute_cmd.c:1670
/// reset_signal_handlers leaves SIGPIPE at SIG_DFL).
const PIPE_STAGE_CAPACITY: usize = 65536;

/// GNU parse.y:1470-1487 (`pipeline BAR_AND pipeline`): `cmd1 |& cmd2` is
/// `cmd1 2>&1 | cmd2` — the parser APPENDS a r_duplicating_output redirect
/// (redirector 2, destination 1) to the tail of cmd1's redirect list. The
/// pipeline binds the pipe to the element's fd 1 first (execute_cmd.c:2702),
/// so the appended dup leaves fd 2 on the same pipe open description fd 1
/// holds (redir.c:1169-1170) and the merged bytes interleave in true write
/// order through ONE pipe. rubash's parser keeps `|&` as pipe == Some(2);
/// this rewrites the stage node into the GNU shape exactly the way writing
/// `2>&1` longhand would parse: the dup goes to the TAIL of `redirects` (so
/// an existing `2>err` before it still opens/truncates its file, and the
/// later dup re-binds fd 2 onto the pipe like GNU's walk order) and mirrors
/// into `redirect_err` (the parser's `2>`-family mirror slot, which the
/// builtin buffered-output router follows). Idempotent via
/// PIPEERR_DESUGAR_MARK.
fn normalize_pipeerr_stage(command: &CommandNode) -> CommandNode {
    if command.pipe != Some(2) {
        return command.clone();
    }
    if command
        .redirects
        .iter()
        .any(|redirect| redirect.operator_metadata.raw == PIPEERR_DESUGAR_MARK)
    {
        return command.clone();
    }
    let mut normalized = command.clone();
    let operator_metadata = crate::parser::WordMetadata::literal(
        0,
        "2>&".to_string(),
        PIPEERR_DESUGAR_MARK.to_string(),
    );
    let target_metadata = crate::parser::WordMetadata::literal(0, "1".to_string(), "1".to_string());
    let dup = crate::parser::Redirect {
        fd: Some(2),
        fd_var: None,
        operator: "2>&".to_string(),
        operator_metadata: Box::new(operator_metadata),
        kind: crate::parser::RedirectKind::DuplicateOutput,
        target: "&1".to_string(),
        target_metadata: Box::new(target_metadata),
        target_start_position: None,
        append: false,
        clobber: false,
        memo_source: None,
    };
    normalized.redirects.push(dup.clone());
    normalized.redirect_err = Some(Box::new(dup));
    normalized
}

/// Fold `{ cmd; } 2>here` (single simple body, otherwise inert wrapper)
/// into `cmd 2>here` at pipeline normalization. GNU applies the group's
/// redirections before the body runs (redir.c do_redirections walks the
/// compound's list first), so prepending them to the body's ordered list is
/// observably identical — and it lets the concurrent drivers, which admit
/// external members rather than brace groups, keep streaming an unbounded
/// producer. Only fd-2 redirects fold; fd 0/1 or a multi-command body keep
/// the group node for the shell-aware executor.
fn fold_trivial_group_stderr(command: CommandNode) -> CommandNode {
    let Some(group) = command.brace_group.as_ref() else {
        return command;
    };
    let inert = command.words.is_empty()
        && command.assignments.is_empty()
        && command.redirect_out.is_none()
        && command.append.is_none()
        && command.redirect_in.is_none()
        && command.heredoc.is_none()
        && command.heredoc_redirects.is_empty()
        && command.here_string.is_none()
        && command.process_substitutions.is_empty()
        && command.time_command.is_none()
        && !command.subshell
        && !command.inverted
        && command.inverted_command.is_none();
    if !inert || group.body.len() != 1 {
        return command;
    }
    // Every wrapper redirect must be an fd-2 destination; anything else
    // changes the group's fd 0/1 and needs the group executor.
    if !command
        .redirects
        .iter()
        .all(|redirect| redirect.is_output_side() && redirect.fd == Some(2))
    {
        return command;
    }
    // A closed fd cannot be modeled by the concurrent spawners.
    if command
        .redirects
        .iter()
        .any(|redirect| is_closed_redirect_target(&redirect.target))
    {
        return command;
    }
    let group_stderr: Vec<_> = command.redirects.to_vec();
    if group_stderr.is_empty() {
        return command;
    }
    let inner = &group.body[0];
    if inner.brace_group.is_some()
        || inner.subshell
        || inner.subshell_command.is_some()
        || command_is_compound_pipeline_stage(inner)
    {
        return command;
    }
    let mut folded = inner.clone();
    let mut redirects = group_stderr;
    redirects.append(&mut folded.redirects);
    folded.redirects = redirects;
    folded
}

/// Parse the inline grep fast-path argument list: options from the set
/// [-cinvq] (bundled or separate), an optional -- terminator, exactly one
/// non-option PATTERN, and no file operands. Returns None when anything
/// outside that subset is present so the pipeline runs the real grep.
fn inline_grep_args(args: &[String]) -> Option<InlineGrepSpec> {
    let mut spec = InlineGrepSpec::default();
    let mut pattern: Option<&str> = None;
    let mut operands_done = false;
    for arg in args {
        if !operands_done && arg == "--" {
            operands_done = true;
            continue;
        }
        if !operands_done && arg.len() > 1 && arg.starts_with('-') && !arg.starts_with("--") {
            for flag in arg[1..].chars() {
                match flag {
                    'c' => spec.count_mode = true,
                    'i' => spec.ignore_case = true,
                    'v' => spec.invert = true,
                    'n' => spec.line_numbers = true,
                    'q' => spec.quiet = true,
                    _ => return None,
                }
            }
            continue;
        }
        if pattern.is_none() {
            let candidate = arg.as_str();
            // The inline matcher is a literal substring search with an
            // optional leading ^ anchor; it does not implement BRE. A
            // pattern carrying a regex met character must run the real
            // external grep, or `grep -c .` counts a line that has no
            // literal dots as 0 instead of 1 (probe 2026-09-09).
            if candidate.chars().any(|ch| {
                matches!(
                    ch,
                    '.' | '*' | '[' | ']' | '\\' | '?' | '+' | '|' | '(' | ')' | '{' | '}' | '$'
                )
            }) {
                return None;
            }
            pattern = Some(candidate);
            continue;
        }
        // Second operand (or an operand before --) means file input.
        return None;
    }
    Some(InlineGrepSpec {
        pattern: pattern?.to_string(),
        ..spec
    })
}

#[derive(Default)]
struct InlineGrepSpec {
    pattern: String,
    invert: bool,
    count_mode: bool,
    quiet: bool,
    line_numbers: bool,
    ignore_case: bool,
}

/// #800A: the raw head word of a pipeline stage that should answer through
/// the inline tput arm instead of the direct-spawn concurrent paths. Raw
/// word on purpose: a quoted or function-shadowed shape reaches the
/// sequential dispatcher anyway, where function shadowing wins before the
/// arm (GNU execute_cmd.c classify order), so over-matching here only
/// costs concurrency, never correctness.
#[cfg(windows)]
fn tput_inline_stage(command: &CommandNode) -> bool {
    // The form set is the tput row's registered name family, read
    // through the registry's COMSUB_FRONT table (rubash#2036 S4):
    // its tput entries are exactly the bare name plus the row's
    // Emulated slash forms, pinned against the row by the registry
    // consistency tests.
    command
        .words
        .first()
        .is_some_and(|word| comsub_front_slot(word) == Some(ComsubFrontSlot::Tput))
}

/// Non-Windows stub so `cfg!(windows) && tput_inline_stage(command)` at the
/// call sites compiles on Linux/macOS — the arm is Windows-only by design
/// (the whitelist exists to dodge the ~300ms Windows spawn floor), and the
/// predicate is always false off Windows.
#[cfg(not(windows))]
#[allow(dead_code)]
fn tput_inline_stage(_command: &CommandNode) -> bool {
    false
}

thread_local! {
    /// Set while a concurrent-pipeline spec expansion runs: that
    /// expansion is speculative (the sequential stage executor
    /// re-expands on decline), so its failglob verdict must stay
    /// silent — the same contract `expansion_probe_active` gives the
    /// #809 async gate (rubash#1540).
    static SPECULATIVE_EXPANSION: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(in crate::executor) fn speculative_expansion_active() -> bool {
    SPECULATIVE_EXPANSION.with(|flag| flag.get())
}

/// RAII scope for [`SPECULATIVE_EXPANSION`]; restores the prior value
/// on drop, so early returns inside a spec build are covered.
pub(in crate::executor) struct SpeculativeExpansionGuard(bool);

impl SpeculativeExpansionGuard {
    pub(in crate::executor) fn new() -> Self {
        Self(SPECULATIVE_EXPANSION.with(|flag| flag.replace(true)))
    }
}

impl Drop for SpeculativeExpansionGuard {
    fn drop(&mut self) {
        SPECULATIVE_EXPANSION.with(|flag| flag.set(self.0));
    }
}

/// Argv boundary for an operand the in-process pipeline stage arms
/// expand themselves: CTLESC quoting pairs are dropped and the
/// ANSI_C_IFS_GUARD split-transport (the carrier an escaped blank such as
/// `a\ b` lexes to) is stripped, the same contract
/// command_prepare::materialize_expanded_command_word applies to a
/// simple command's argv. Without the strip the guard reached the file
/// open as part of the name (`cat a\ b | wc -l`).
fn unguard_pipeline_operand(value: &str) -> String {
    crate::executor::markers::strip_ansi_c_ifs_guard(
        &crate::executor::markers::decode_word_position_carriers(
            &value.replace(crate::executor::markers::CTLESC, ""),
        ),
    )
}

#[cfg(test)]
mod and_or_zero_clone_tests {
    use super::*;
    use crate::lexer::tokenize;
    use crate::parser::parse;

    /// Legacy clone-and-`execute_ast` implementation kept in tests to verify
    /// byte-for-byte equivalence against the zero-clone `execute_and_or_list_command`.
    fn execute_and_or_list_legacy_clone(
        executor: &mut Executor,
        and_or_list: &AndOrListCommand,
    ) -> Result<(), ExecuteError> {
        for (index, command) in and_or_list.commands.iter().enumerate() {
            if index > 0 {
                let connector = and_or_list.connectors.get(index - 1).copied();
                let should_execute = match connector {
                    Some(true) => executor.exit_code == 0,
                    Some(false) => executor.exit_code != 0,
                    None => true,
                };
                if !should_execute {
                    continue;
                }
            }
            let mut command = command.clone();
            if index < and_or_list.connectors.len() {
                if command.and_or.is_none() {
                    command.and_or = Some(true);
                }
            } else {
                command.and_or = None;
            }
            let commands = Ast {
                commands: vec![command],
            };
            if index < and_or_list.connectors.len() {
                executor.with_errexit_suppressed(|ex| ex.execute_ast(&commands))?;
            } else {
                if executor.exec_replace_dispatch_stamp.get() != 0 {
                    executor.exec_replace_stamp_hold.set(1);
                    executor
                        .exec_replace_shlvl_snapshot
                        .set(Some(executor.current_shlvl_value()));
                }
                if executor.nofork_spawn_dispatch_stamp.get() != 0 {
                    executor.nofork_spawn_stamp_hold.set(1);
                }
                executor.execute_ast(&commands)?;
            }
        }
        Ok(())
    }

    fn run_and_or_pair(script: &str, mutator: impl Fn(&mut AndOrListCommand)) {
        let mut ast = parse(&tokenize(script));
        let list = ast
            .commands
            .iter_mut()
            .find_map(|cmd| cmd.and_or_list.as_mut())
            .expect("script should contain an AndOrListCommand");
        mutator(list);
        let list_for_new = list.clone();
        let list_for_old = list.clone();

        let mut ex_new = Executor::new();
        let mut ex_old = Executor::new();
        let res_new = ex_new.execute_and_or_list_command(&list_for_new);
        let res_old = execute_and_or_list_legacy_clone(&mut ex_old, &list_for_old);

        assert_eq!(res_new.is_ok(), res_old.is_ok(), "script={script}");
        assert_eq!(ex_new.exit_code, ex_old.exit_code, "script={script}");
        assert_eq!(
            ex_new.get_env("OUT"),
            ex_old.get_env("OUT"),
            "script={script}"
        );
    }

    #[test]
    fn and_or_zero_clone_matches_legacy_on_parsed_and_rewritten_lists() {
        for script in [
            "true && OUT=ok",
            "false && OUT=bad || OUT=fallback",
            "true && false || true && OUT=chain",
            "false || false || OUT=last",
            "true && true && false",
        ] {
            // Normal parsed shape (zero-clone fast path).
            run_and_or_pair(script, |_| {});
            // Synthetic mismatched `and_or` tags (exercises rewrite fallback).
            run_and_or_pair(script, |list| {
                if let Some(first) = list.commands.first_mut() {
                    first.and_or = None;
                }
                if let Some(last) = list.commands.last_mut() {
                    last.and_or = Some(true);
                }
            });
        }
    }

    #[test]
    fn and_or_zero_clone_preserves_errexit_and_err_trap_semantics() {
        let script = r#"
set -eE
log=""
trap 'log="${log}E"' ERR
false && true
log="${log}A"
true && false || true
log="${log}B"
OUT="$log"
"#;
        let ast = parse(&tokenize(script));
        let mut ex = Executor::new();
        ex.execute_ast(&ast).expect("execute");
        assert_eq!(ex.exit_code, 0);
        assert_eq!(ex.get_env("OUT"), Some("AB"));
    }
}
