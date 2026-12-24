use super::*;

pub(crate) fn write_stdout_bytes(output: &[u8]) -> io::Result<()> {
    // Builtins that write directly to the process stdout (set -o, declare,
    // alias, ...) must still be captured by command substitution and
    // pipeline stage capture. Thread-local capture makes that visible to
    // every writer, not just the Executor-aware write_default_stdout path.
    if stdout_capture_active() {
        return stdout_capture_write(output);
    }
    write_real_stdout_uncaptured(output)
}

/// Flush the process stdio stdout buffer (rubash#2174). The uncaptured
/// write path above ends at the Rust std stdout handle, whose internal
/// line buffer keeps a block pending when it carries no newline; bytes
/// in that buffer belong to the REAL process stdout by construction
/// (capture writes never enter it). GNU never lets such bytes linger
/// across a command boundary (execute_cmd.c:5648
/// execute_builtin_or_function: fflush (stdout) after each builtin or
/// function, before undoing redirections), because any foreign writer
/// on the shared fd — an external command, a pipeline stage, a
/// process-substitution consumer, a background child — writes straight
/// to the fd and would overtake the pending bytes. The caller
/// (execute_materialized_command) invokes this at the completion of
/// every simple command, which keeps the invariant that the buffer is
/// empty at every command boundary. With an empty buffer this is a
/// no-op check (no syscall); stderr needs no twin — both of its write
/// arms (write_stderr_bytes) write through unbuffered handles.
pub(crate) fn flush_process_stdout() {
    use std::io::Write;
    let _ = std::io::stdout().flush();
}

/// Write to the REAL process stdout object, ignoring any active thread-local
/// capture. This is the destination a `Stdout` endpoint's dup record `None`
/// names: GNU `N>&M` (redir.c:1169-1170 `dup2 (redir_fd, redirector)`)
/// copies the open file description CURRENT at dup time, so a dup made while
/// fd 1 was the process stdout keeps referring to that object. The
/// command-substitution child later installs its capture pipe with
/// `dup2 (fildes[1], 1)` (subst.c:7320) — a NEW open file description that
/// replaces only fd 1 — so writes through the dup'd fd still reach the
/// process stdout and escape the substitution (rubash#368:
/// `{ v=$(cmd 3>&1 1>&4); } 4>&1` must print the fd-1 half outside).
pub(crate) fn write_real_stdout_uncaptured(output: &[u8]) -> io::Result<()> {
    #[cfg(windows)]
    {
        trace_stdio_write("stdout", output.len(), || {
            windows_raw_stdio::write_stdout(output)
        })
    }

    #[cfg(not(windows))]
    {
        trace_stdio_write("stdout", output.len(), || {
            std::io::stdout().lock().write_all(output)
        })
    }
}

/// Global stdout write honoring the thread-local capture used by command
/// substitution and pipeline stages. Builtins that write through a plain
/// `std::io::Stdout` handle (set -o, declare -p, shopt) must route through
/// here so their output is captured too.
pub(crate) fn write_global_stdout(output: &[u8]) -> io::Result<()> {
    if stdout_capture_active() {
        return stdout_capture_write(output);
    }
    write_stdout_bytes(output)
}

/// A `std::io::Write` adapter over the global capture-aware stdout.
pub(crate) struct GlobalStdout;

impl std::io::Write for GlobalStdout {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        write_global_stdout(buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

thread_local! {
    static STDOUT_CAPTURE: std::cell::RefCell<Option<Vec<u8>>> =
        const { std::cell::RefCell::new(None) };
    /// Outer capture buffers parked by nested `begin_stdout_capture`
    /// scopes, oldest first. A dup2'd fd (`2>&1`) keeps writing to the
    /// pipe it was dup'd under — the parked buffer of its generation —
    /// even while a nested command substitution owns the active slot
    /// (rubash#223).
    static STDOUT_CAPTURE_PARKED: std::cell::RefCell<Vec<Vec<u8>>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// niubash#345: the shell-side pipeline producer's fd-1 destination,
    /// attached to the capture FRAME that `run_shell_writer_pipeline` opened
    /// for the producing stage. While this frame is on top, fd-1 writes go
    /// to the next stage's OS pipe (SIGPIPE-shaped 141 when the consumer
    /// exits). Nested capture scopes (an inner pipeline's stage bodies, a
    /// command substitution) get `None`, so only the producing element's own
    /// stream — and its pipeline's final placement — leaves through the pipe.
    static STDOUT_CAPTURE_STREAM: std::cell::RefCell<Option<crate::fd::HANDLE>> =
        const { std::cell::RefCell::new(None) };
    /// The enclosing frames' stream targets, parked by `begin_stdout_capture`
    /// and restored by `restore_stdout_capture` (parallel to
    /// `STDOUT_CAPTURE_PARKED`).
    static STDOUT_STREAM_PARKED: std::cell::RefCell<Vec<Option<crate::fd::HANDLE>>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// rubash#4445: the active capture frame's dead-pipe byte budget.
    /// Armed by a pipeline stage funnel when the downstream stage
    /// never reads its stdin: the frame then models a reader-less
    /// pipe, so appends fail with a broken pipe once the budget —
    /// the OS pipe capacity — is exhausted (GNU BUG_PUTIOERR
    /// semantics). Nested frames park it like the stream target.
    static STDOUT_CAPTURE_BUDGET: std::cell::RefCell<Option<usize>> =
        const { std::cell::RefCell::new(None) };
    /// The enclosing frames' budgets, parked by `begin_stdout_capture`
    /// and restored by `restore_stdout_capture`.
    static STDOUT_CAPTURE_BUDGET_PARKED: std::cell::RefCell<Vec<Option<usize>>> =
        const { std::cell::RefCell::new(Vec::new()) };
    /// rubash#1141: the armed production-timing recorder (timed_input.rs)
    /// for the producer currently executing on this thread — a pipeline
    /// stage or a process-substitution body. Capture appends note their
    /// arrival against it; nested producers park the outer recorder.
    static CAPTURE_TIMING: std::cell::RefCell<Option<crate::executor::timed_input::SharedCaptureTiming>> =
        const { std::cell::RefCell::new(None) };
    static CAPTURE_TIMING_PARKED: std::cell::RefCell<
        Vec<Option<crate::executor::timed_input::SharedCaptureTiming>>,
    > = const { std::cell::RefCell::new(Vec::new()) };
}

/// rubash#1141: arm a fresh production-timing recorder for the producer
/// about to run (a pipeline stage in the sequential driver, or a
/// process-substitution body), parking any outer one. Returns the
/// recorder the caller finishes into a `TimedInput` once production
/// completes; pair with `end_capture_timing`.
pub(in crate::executor) fn begin_capture_timing(
) -> crate::executor::timed_input::SharedCaptureTiming {
    let recorder = std::rc::Rc::new(std::cell::RefCell::new(
        crate::executor::timed_input::CaptureTiming::new(),
    ));
    CAPTURE_TIMING.with(|slot| {
        let previous = slot.borrow_mut().replace(recorder.clone());
        CAPTURE_TIMING_PARKED.with(|parked| parked.borrow_mut().push(previous));
    });
    recorder
}

/// rubash#1141: disarm the current timing recorder, restoring the
/// parked outer one (counterpart of `begin_capture_timing`).
pub(in crate::executor) fn end_capture_timing() {
    CAPTURE_TIMING.with(|slot| {
        let previous = CAPTURE_TIMING_PARKED.with(|parked| parked.borrow_mut().pop());
        *slot.borrow_mut() = previous.flatten();
    });
}

fn capture_timing_with(f: impl FnOnce(&mut crate::executor::timed_input::CaptureTiming)) {
    CAPTURE_TIMING.with(|slot| {
        let recorder = slot.borrow().clone();
        if let Some(recorder) = recorder {
            f(&mut recorder.borrow_mut());
        }
    });
}

/// rubash#1141: note one append to the thread-local capture against the
/// armed timing recorder (no-op when none is armed).
pub(in crate::executor) fn capture_timing_note_thread(appended: &[u8], new_raw_len: usize) {
    capture_timing_with(|timing| timing.note_thread(appended, new_raw_len));
}

/// rubash#1141: note one append to an executor's field capture against
/// the armed timing recorder (no-op when none is armed).
pub(in crate::executor) fn capture_timing_note_field(appended: &[u8], new_raw_len: usize) {
    capture_timing_with(|timing| timing.note_field(appended, new_raw_len));
}

/// rubash#1141: snapshot the field (prefix) sink's totals at a
/// field++thread capture assembly merge point.
pub(in crate::executor) fn capture_timing_set_prefix(field_bytes: &[u8]) {
    capture_timing_with(|timing| timing.set_prefix(field_bytes));
}

/// niubash#345: the active capture frame's pipeline-pipe target, if this
/// frame belongs to a shell-side pipeline producer.
pub(in crate::executor) fn active_capture_stream() -> Option<crate::fd::HANDLE> {
    STDOUT_CAPTURE_STREAM.with(|stream| *stream.borrow())
}

/// niubash#345: bind (or clear) the active capture frame's pipeline-pipe
/// target. Called by the pipeline stage helpers right after they open their
/// capture frame, so a producing element streams while every nested frame
/// (inner pipeline stages, substitutions) keeps capturing.
pub(in crate::executor) fn set_capture_stream(stream: Option<crate::fd::HANDLE>) {
    STDOUT_CAPTURE_STREAM.with(|slot| *slot.borrow_mut() = stream);
}

/// rubash#4445: byte capacity of the pipe a dead-pipe capture frame
/// models — the Linux default pipe capacity (16 pages). The
/// modernish BUG_PUTIOERR probe writes ~67,000 bytes, just past it.
pub(in crate::executor) const DEAD_PIPE_CAPACITY: usize = 65536;

/// rubash#4445: arm (or clear) the active capture frame's dead-pipe
/// byte budget. Called by the pipeline stage funnels when the
/// driver marked the stage's downstream as never reading stdin.
pub(in crate::executor) fn set_stdout_capture_budget(budget: Option<usize>) {
    STDOUT_CAPTURE_BUDGET.with(|slot| *slot.borrow_mut() = budget);
}

/// rubash#5080: whether the active capture frame has a dead-pipe byte budget
/// armed (downstream pipeline stage never reads stdin).
pub(in crate::executor) fn stdout_capture_budget_armed() -> bool {
    STDOUT_CAPTURE_BUDGET.with(|budget| budget.borrow().is_some())
}

/// rubash#4445: how many of the next `len` capture bytes fit the
/// active frame's dead-pipe budget (all of them when no budget is
/// armed). Consumes the budget for the returned count; the caller
/// appends that prefix and fails the write as a broken pipe when
/// it is short — the reader-less pipe is full.
pub(super) fn stdout_capture_budget_take(len: usize) -> usize {
    STDOUT_CAPTURE_BUDGET.with(|budget| {
        let mut budget = budget.borrow_mut();
        match &mut *budget {
            Some(remaining) => {
                let take = (*remaining).min(len);
                *remaining -= take;
                take
            }
            None => len,
        }
    })
}

/// rubash#4445: the io error a dead-pipe capture write fails with
/// once its budget is exhausted.
pub(super) fn dead_pipe_error() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::BrokenPipe, "Broken pipe")
}

/// Background-output capture pipe for async children spawned while a stdout
/// capture is active (rubash#169). GNU's command-substitution child holds a
/// REAL pipe as fd 1 (subst.c:7143 command_substitute), so `{ cmd; } & wait`
/// inside `$( )` captures the async child's output: every forked async child
/// inherits the same pipe write end and the kernel merges their writes.
/// rubash runs substitution bodies in-process against a Vec capture, so an
/// OS-spawned background child cannot write into it — instead the first
/// background spawn under an active capture creates ONE pipe for the capture
/// scope; every background child's stdout is a duplicate of its write end
/// (kernel-order merge, exactly GNU), and the read end is drained into the
/// capture buffer when the writers are reaped (`wait`) or when the capture
/// scope ends — the blocking drain-to-EOF reproduces GNU's semantics where
/// the parent reading the substitution pipe waits for every async child that
/// inherited fd 1.
struct BackgroundCapture {
    read: std::fs::File,
    /// The pipe's original write handle, kept open for the scope so later
    /// background spawns can duplicate it. Closed by the drain before
    /// reading (EOF then means "every spawned writer has exited").
    write: crate::fd::HANDLE,
    write_open: bool,
    writer_pids: std::collections::HashSet<u32>,
}

impl BackgroundCapture {
    /// Hand out one more write end (owned File) for a background child.
    fn duplicate_write(&self) -> Option<std::fs::File> {
        if !self.write_open {
            return None;
        }
        let dup = crate::fd::duplicate_handle(self.write).ok()?;
        Some(crate::fd::handle_to_file(dup))
    }

    /// Read every byte currently sitting in the pipe WITHOUT waiting for EOF
    /// (the scope's original write end is still open, so a blocking read
    /// would never see EOF). Called when the last registered child exits:
    /// everything a dead child wrote is already in the pipe, so a
    /// read-until-empty loop collects exactly its output at the moment the
    /// shell observed the exit — the ordering GNU's shared pipe gets from
    /// the kernel.
    fn drain_available(&mut self) -> std::io::Result<Vec<u8>> {
        crate::fd::read_available(&self.read)
    }

    /// Close the original write end, then read to EOF. EOF arrives once every
    /// background child that holds a duplicated write end has exited — the
    /// same condition GNU's substitution-pipe read blocks on.
    fn drain(&mut self) -> std::io::Result<Vec<u8>> {
        if self.write_open {
            crate::fd::close_handle(self.write);
            self.write_open = false;
        }
        let mut buffer = Vec::new();
        self.read.read_to_end(&mut buffer)?;
        Ok(buffer)
    }
}

thread_local! {
    static BG_CAPTURE: std::cell::RefCell<Option<BackgroundCapture>> =
        const { std::cell::RefCell::new(None) };
    static BG_CAPTURE_SAVED: std::cell::RefCell<Vec<Option<BackgroundCapture>>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Reserve a stdout pipe write end for a background child spawned under an
/// active capture. Creates the scope's pipe on first use; subsequent calls
/// duplicate the same write end so every background child of the capture
/// scope shares one pipe (kernel-order merge).
pub(in crate::executor) fn background_capture_write_end() -> Option<std::fs::File> {
    if !stdout_capture_active() {
        return None;
    }
    BG_CAPTURE.with(|capture| {
        let mut capture = capture.borrow_mut();
        if capture.is_none() {
            let (read, write) = crate::fd::create_capture_pipe().ok()?;
            *capture = Some(BackgroundCapture {
                read: crate::fd::handle_to_file(read),
                write,
                write_open: true,
                writer_pids: std::collections::HashSet::new(),
            });
        }
        capture
            .as_ref()
            .and_then(BackgroundCapture::duplicate_write)
    })
}

/// Record that the just-spawned background child `pid` holds a capture write
/// end (called after a successful spawn).
pub(in crate::executor) fn register_background_capture_writer(pid: u32) {
    BG_CAPTURE.with(|capture| {
        if let Some(state) = capture.borrow_mut().as_mut() {
            state.writer_pids.insert(pid);
        }
    });
}

/// A background child that held a capture write end left the live set
/// (reaped by `wait` / refresh). When it was the last writer, drain the pipe
/// now — bytes already written land in the capture buffer at the point the
/// shell observed the child's exit, preserving the `& ... wait; echo after`
/// ordering GNU's single shared pipe produces. Returns the drained bytes (empty
/// when writers remain or no capture pipe exists).
pub(in crate::executor) fn retire_background_capture_writer(pid: u32) -> Vec<u8> {
    BG_CAPTURE.with(|capture| {
        let mut capture = capture.borrow_mut();
        let Some(state) = capture.as_mut() else {
            return Vec::new();
        };
        let was_writer = state.writer_pids.remove(&pid);
        if was_writer && state.writer_pids.is_empty() {
            state.drain_available().unwrap_or_default()
        } else {
            Vec::new()
        }
    })
}

/// rubash#4599: drain whatever the background capture pipe
/// already holds, WITHOUT touching the writer set — the mid-wait
/// counterpart of retire_background_capture_writer's last-writer
/// drain. A blocking wait is a drain point: a background writer
/// blocked on a full capture pipe can never exit, so a wait that
/// never drains deadlocks against it (the writer waits for the
/// reader, the reader's wait waits for the writer). GNU has no
/// such wedge — the substitution pipe's reader is the parent
/// process, draining concurrently by construction; rubash's
/// in-process capture must drain at its blocking points instead.
/// The retire path stays the accounting authority: bytes drained
/// here are simply no longer in the pipe when the last writer is
/// retired, and every drain appends in pipe order, so the merged
/// byte order GNU's single pipe produces is preserved.
pub(in crate::executor) fn drain_background_capture_available() -> Vec<u8> {
    BG_CAPTURE.with(|capture| {
        capture
            .borrow_mut()
            .as_mut()
            .and_then(|state| state.drain_available().ok())
            .unwrap_or_default()
    })
}

pub(in crate::executor) fn stdout_capture_active() -> bool {
    STDOUT_CAPTURE.with(|capture| capture.borrow().is_some())
}

/// Write one chunk to a capture stream (a frame's armed pipeline pipe),
/// normalizing a broken pipe to `io::ErrorKind::BrokenPipe` so callers
/// that translate io errors can recover the SIGPIPE shape.
fn write_capture_stream(stream: crate::fd::HANDLE, output: &[u8]) -> io::Result<()> {
    crate::fd::write_all(stream, output).map_err(|error| {
        if is_broken_pipe_error(&error) {
            io::Error::new(
                io::ErrorKind::BrokenPipe,
                "pipeline consumer closed the pipe",
            )
        } else {
            error
        }
    })
}

pub(in crate::executor) fn stdout_capture_write(output: &[u8]) -> io::Result<()> {
    // rubash#1237 (item 4): a capture frame armed with a pipeline stream
    // (the niubash#345 shell-writer producer frame, or a streaming tail)
    // has the OS pipe as its fd-1 destination. GNU binds the element's
    // pipe to fd 1 and dups fd 2 onto the SAME open file description
    // (execute_cmd.c:2702-2723 execute_pipeline, redir.c:1169-1170 dup2),
    // so every write resolving to the element's stdout object lands on
    // the one channel in write order. Buffering this frame's writes
    // while the fd-1 endpoint arm streams its writes live splits the
    // merged fd1/fd2 pair across two sinks flushed at different times
    // (the stream in real time, the frame at stage end) and destroys
    // the interleave — `(echo o1; echo e >&2; echo o2) 2>&1 | cat`
    // printed o1/o2/e. Route the frame's writes to its stream at write
    // time, whatever fd or helper carried them; unarmed frames keep
    // buffering exactly as before.
    if let Some(stream) = active_capture_stream() {
        return write_capture_stream(stream, output);
    }
    // rubash#4445: a frame modeling a reader-less pipe accepts only
    // its remaining budget; the excess write fails as a broken pipe.
    let take = stdout_capture_budget_take(output.len());
    let fitted = &output[..take];
    STDOUT_CAPTURE.with(|capture| {
        if let Some(buffer) = capture.borrow_mut().as_mut() {
            // rubash#4189: bytes a background writer (a `<(...)`
            // producer whose fd 2 resolved to this scope, rubash#2484)
            // already pushed into the background capture pipe were
            // written BEFORE this foreground chunk in GNU's order —
            // GNU's substitution child and the foreground share one
            // pipe and the kernel merges by arrival (subst.c:7143).
            // Drain what has arrived before appending, so the merge
            // point is the write point instead of the scope-end drain
            // (which stays as the backstop for bytes that arrive
            // after the last foreground write).
            let drained = BG_CAPTURE.with(|bg| {
                bg.borrow_mut()
                    .as_mut()
                    .and_then(|state| state.drain_available().ok())
            });
            if let Some(drained) = drained {
                if !drained.is_empty() {
                    buffer.write_all(&drained)?;
                    capture_timing_note_thread(&drained, buffer.len());
                }
            }
            buffer.write_all(fitted)?;
            capture_timing_note_thread(fitted, buffer.len());
        }
        Ok::<(), std::io::Error>(())
    })?;
    if take < output.len() {
        return Err(dead_pipe_error());
    }
    Ok(())
}

/// `stdout_capture_write` with the SIGPIPE shape restored for
/// `ExecuteError` contexts: when the frame's stream reports a broken
/// pipe, the write is the element's SIGPIPE death
/// (`ExecuteError::BrokenPipe`, status 141), not a generic io failure —
/// the buffered frame could never fail before its writes learned to
/// stream (rubash#1237 item 4).
pub(in crate::executor) fn stdout_capture_write_mapped(output: &[u8]) -> Result<(), ExecuteError> {
    stdout_capture_write(output).map_err(|error| {
        if error.kind() == io::ErrorKind::BrokenPipe && active_capture_stream().is_some() {
            ExecuteError::BrokenPipe
        } else {
            ExecuteError::IoError(error)
        }
    })
}

/// Zero-based generation of the currently active capture scope (0 = first).
/// `FdTable::stdout_alias_generation` records this at dup time so a dup2'd
/// `Stdout` marker can resolve back to the buffer that was active then
/// (rubash#223).
pub(in crate::executor) fn stdout_capture_generation() -> usize {
    STDOUT_CAPTURE_PARKED.with(|parked| parked.borrow().len())
}

/// Write to the capture buffer of `generation` — the active one when it is
/// the current scope, the parked outer buffer while a nested capture owns
/// the active slot. A generation beyond every live scope (its reader is
/// gone, or the fd crossed onto a worker thread with its own capture
/// stack) falls back to the live resolution rather than dropping
/// (rubash#223).
pub(in crate::executor) fn write_stdout_capture_at_generation(
    output: &[u8],
    generation: usize,
) -> io::Result<()> {
    let parked_len = stdout_capture_generation();
    if generation == parked_len {
        return stdout_capture_write(output);
    }
    if generation < parked_len {
        // A parked frame that was armed with a pipeline stream has the
        // pipe as its destination (see stdout_capture_write): a dup2'd fd
        // holding this generation writes the pipe in write order, not
        // the parked copy (rubash#1237 item 4). The stream stack is
        // parked in parallel with the buffer stack, same index.
        let parked_stream =
            STDOUT_STREAM_PARKED.with(|parked| parked.borrow().get(generation).copied().flatten());
        if let Some(stream) = parked_stream {
            return write_capture_stream(stream, output);
        }
        return STDOUT_CAPTURE_PARKED.with(|parked| {
            if let Some(buffer) = parked.borrow_mut().get_mut(generation) {
                buffer.write_all(output)?;
            }
            Ok(())
        });
    }
    if stdout_capture_active() {
        stdout_capture_write(output)
    } else {
        write_stdout_bytes(output)
    }
}

/// niubash#345: write a shell-side pipeline producer's fd-1 bytes to the
/// next stage's OS pipe. A broken pipe means the downstream consumer closed
/// its read end — GNU's SIGPIPE — so the producing stage terminates with the
/// synthesized SIGPIPE status (141), matching `lingerer_sigpipe_status` and
/// the external-member contract. Any other IO error propagates normally.
pub(in crate::executor) fn write_pipeline_stream(
    handle: crate::fd::HANDLE,
    output: &[u8],
) -> Result<(), ExecuteError> {
    match crate::fd::write_all(handle, output) {
        Ok(()) => Ok(()),
        Err(error) if is_broken_pipe_error(&error) => Err(ExecuteError::BrokenPipe),
        Err(error) => Err(ExecuteError::IoError(error)),
    }
}

mod redirect_probes;
pub(in crate::executor) use redirect_probes::*;

/// Begins thread-local stdout capture, returning the previous capture buffer
/// (if any) so callers can nest captures and restore afterwards. The
/// background-capture pipe state is saved alongside: a nested capture scope
/// is a fresh substitution pipe in GNU terms, so background children spawned
/// inside it bind to the inner scope's pipe, never the outer one's.
pub(in crate::executor) fn begin_stdout_capture() -> Option<Vec<u8>> {
    let previous = STDOUT_CAPTURE.with(|capture| {
        let previous = capture.borrow_mut().take();
        *capture.borrow_mut() = Some(Vec::new());
        previous
    });
    // Park a copy of the outer buffer for dup2'd fds still holding its
    // generation (rubash#223): their writes during this nested scope append
    // to the parked copy, and `restore_stdout_capture` merges it back.
    STDOUT_CAPTURE_PARKED.with(|parked| {
        parked
            .borrow_mut()
            .push(previous.clone().unwrap_or_default());
    });
    let saved_bg = BG_CAPTURE.with(|state| state.borrow_mut().take());
    BG_CAPTURE_SAVED.with(|saved| saved.borrow_mut().push(saved_bg));
    // niubash#345: a nested capture frame starts with no pipeline-pipe
    // target of its own; the enclosing frame's target is parked and comes
    // back in `restore_stdout_capture`.
    let enclosing_stream = STDOUT_CAPTURE_STREAM.with(|slot| slot.borrow_mut().take());
    STDOUT_STREAM_PARKED.with(|parked| parked.borrow_mut().push(enclosing_stream));
    // rubash#4445: a nested capture frame is not the pipe either —
    // park the enclosing frame's dead-pipe budget alongside its
    // stream target.
    let enclosing_budget = STDOUT_CAPTURE_BUDGET.with(|slot| slot.borrow_mut().take());
    STDOUT_CAPTURE_BUDGET_PARKED.with(|parked| parked.borrow_mut().push(enclosing_budget));
    previous
}

/// Ends thread-local stdout capture and returns the captured bytes. Any
/// background child still holding a capture write end is drained first —
/// read-to-EOF blocks until it exits, which is exactly what GNU's
/// substitution-pipe reader does (the parent's read completes only after
/// every async child that inherited fd 1 is gone).
pub(in crate::executor) fn take_stdout_capture() -> Vec<u8> {
    let mut buffer = STDOUT_CAPTURE.with(|capture| capture.borrow_mut().take().unwrap_or_default());
    let drained = BG_CAPTURE.with(|state| {
        let drained = state
            .borrow_mut()
            .as_mut()
            .map(BackgroundCapture::drain)
            .and_then(Result::ok)
            .unwrap_or_default();
        *state.borrow_mut() = None;
        drained
    });
    buffer.extend_from_slice(&drained);
    buffer
}

/// Restores a previously saved capture buffer (used after nested captures).
pub(in crate::executor) fn restore_stdout_capture(previous: Option<Vec<u8>>) {
    // Merge the parked outer-generation copy back (rubash#223): it began as
    // a clone of `previous` and only ever APPENDED (dup2'd fds writing
    // during the nested scope), so when it is a superset it carries the
    // nested scope's marker writes and becomes the restored active buffer.
    // An unrelated buffer (asymmetric begin/restore use) falls back to the
    // caller's `previous` unchanged.
    let parked = STDOUT_CAPTURE_PARKED.with(|parked| parked.borrow_mut().pop());
    let merged = match (previous, parked) {
        (Some(previous), Some(parked)) if parked.len() >= previous.len() => Some(parked),
        (previous, _) => previous,
    };
    STDOUT_CAPTURE.with(|capture| {
        *capture.borrow_mut() = merged;
    });
    let saved_bg = BG_CAPTURE_SAVED.with(|saved| saved.borrow_mut().pop().flatten());
    if let Some(state) = saved_bg {
        BG_CAPTURE.with(|state_slot| *state_slot.borrow_mut() = Some(state));
    }
    // niubash#345: reinstate the enclosing capture frame's pipeline-pipe
    // target (parallel to the buffer popped above).
    let enclosing_stream = STDOUT_STREAM_PARKED
        .with(|parked| parked.borrow_mut().pop())
        .flatten();
    STDOUT_CAPTURE_STREAM.with(|slot| *slot.borrow_mut() = enclosing_stream);
    // rubash#4445: reinstate the enclosing frame's dead-pipe budget
    // (parallel to the stream target above).
    let enclosing_budget = STDOUT_CAPTURE_BUDGET_PARKED
        .with(|parked| parked.borrow_mut().pop())
        .flatten();
    STDOUT_CAPTURE_BUDGET.with(|slot| *slot.borrow_mut() = enclosing_budget);
}

/// Runs `body` under a fresh thread-local stdout capture and returns the
/// captured bytes together with the body's result.
///
/// Command substitutions, process substitutions, and pipeline stages run
/// bodies on executors whose `stdout_capture` field only intercepts the
/// `write_default_stdout` path. Builtins that write the process stdout
/// directly (`write_stdout_bytes` / `write_global_stdout`) consult the
/// thread-local capture — which, when the substitution runs inside a
/// pipeline stage, belongs to the enclosing stage, leaking substitution
/// output into the stage's pipe (GNU subst.c command_substitute forks and
/// captures the fd itself). Installing a fresh capture for the body keeps
/// every write in the substitution's own output; the outer buffer is
/// restored afterwards.
pub(in crate::executor) fn capture_stdout<R>(body: impl FnOnce() -> R) -> (Vec<u8>, R) {
    let saved = begin_stdout_capture();
    let result = body();
    let captured = take_stdout_capture();
    restore_stdout_capture(saved);
    (captured, result)
}

/// niubash#345: `capture_stdout` for a shell-side pipeline producer. The
/// frame opened here carries `stream` as its fd-1 destination, so the body's
/// writes go to the next stage's OS pipe instead of the capture buffer; a
/// nested frame the body opens (an inner pipeline stage, a substitution)
/// still captures normally.
pub(in crate::executor) fn capture_stdout_streamed<R>(
    stream: Option<crate::fd::HANDLE>,
    body: impl FnOnce() -> R,
) -> (Vec<u8>, R) {
    let saved = begin_stdout_capture();
    set_capture_stream(stream);
    let result = body();
    let captured = take_stdout_capture();
    restore_stdout_capture(saved);
    (captured, result)
}

pub(crate) fn write_stderr_bytes(output: &[u8]) -> io::Result<()> {
    #[cfg(windows)]
    {
        windows_raw_stdio::write_stderr(output)
    }

    #[cfg(not(windows))]
    {
        std::io::stderr().lock().write_all(output)
    }
}

fn trace_stdio_write(
    stream: &str,
    bytes: usize,
    write: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    // The trace switch is a debug env var fixed for the process lifetime,
    // so read it once. A raw getenv/std::env::var_os on every builtin
    // write was a visible per-iteration cost in loops that run a builtin
    // a few times per command (`while [ ... ]` -> execute_test_words ->
    // write_buffered_builtin_output -> here): each call took the
    // std::env lock and scanned the (potentially large) environment
    // (rubash#437). OnceLock collapses it to one relaxed load.
    static TRACE_ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let enabled = *TRACE_ENABLED.get_or_init(|| std::env::var_os("RUBASH_STDIO_TRACE").is_some());
    if !enabled {
        return write();
    }

    let start = std::time::Instant::now();
    let result = write();
    if bytes >= 1024 {
        let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
        let _ = writeln!(
            std::io::stderr().lock(),
            "rubash_stdio_trace stream={stream} bytes={bytes} elapsed_ms={elapsed_ms:.1}"
        );
    }
    result
}

#[cfg(windows)]
mod windows_raw_stdio {
    use std::io;
    use std::ptr;
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::WriteFile;
    use windows_sys::Win32::System::Console::{GetStdHandle, SetConsoleOutputCP};

    const CP_UTF8: u32 = 65001;
    const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
    const STD_ERROR_HANDLE: u32 = -12i32 as u32;
    const WRITE_CHUNK_SIZE: usize = 1024 * 1024;

    pub(super) fn write_stdout(output: &[u8]) -> io::Result<()> {
        write_handle(STD_OUTPUT_HANDLE, output)
    }

    pub(super) fn write_stderr(output: &[u8]) -> io::Result<()> {
        write_handle(STD_ERROR_HANDLE, output)
    }

    fn write_handle(std_handle: u32, mut output: &[u8]) -> io::Result<()> {
        if output.is_empty() {
            return Ok(());
        }

        let handle = unsafe { GetStdHandle(std_handle) };
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }

        unsafe {
            SetConsoleOutputCP(CP_UTF8);
        }

        while !output.is_empty() {
            let chunk_len = output.len().min(WRITE_CHUNK_SIZE);
            let mut written = 0u32;
            let ok = unsafe {
                WriteFile(
                    handle,
                    output.as_ptr().cast(),
                    chunk_len as u32,
                    &mut written,
                    ptr::null_mut(),
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error());
            }
            if written == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "failed to write stdout bytes",
                ));
            }
            output = &output[written as usize..];
        }

        Ok(())
    }
}
