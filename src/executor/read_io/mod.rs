use super::*;
use crate::executor::fd_table::{FdRecordScan, FdScanAction};
use crate::executor::substitution_metadata::bytes_to_shell_text;

mod command_reader;
mod streams;

/// Re-emit a consumed stdin unit to the terminal while a one-char console
/// read is active (the driver's own echo is off in that mode; read.def
/// ttfd_onechar keeps ECHO on through the tty).
fn echo_stdin_unit(guard: &Option<crate::fd::ConsoleOnecharGuard>, unit: &StdinUnit) {
    let Some(guard) = guard.as_ref() else {
        return;
    };
    match unit {
        StdinUnit::Char(ch) => {
            let mut buf = [0u8; 4];
            for byte in ch.encode_utf8(&mut buf).as_bytes() {
                guard.echo_byte(*byte);
            }
        }
        StdinUnit::RawByte { text } => {
            for byte in crate::executor::substitution_metadata::shell_text_to_raw_bytes(text) {
                guard.echo_byte(byte);
            }
        }
    }
}

/// rubash#3293: move a timed stream's arrival segments into the mirror
/// a byte-served record is about to rewrite, where `offset..end`
/// becomes `replacement` (the re-encoded unread bytes) and the text
/// after `end` is unchanged. Segments fully consumed before
/// the cut drop out; a boundary inside the re-encoded bytes resolves to
/// the end of its transport unit, the position at which its bytes can
/// be served. Segments landing on the same position keep the earliest
/// arrival, as CaptureTiming::finish does.
fn remap_arrivals(
    timing: &super::timed_input::TimedInput,
    input: &str,
    offset: usize,
    end: usize,
    consumed_bytes: usize,
    replacement: &str,
) -> Vec<(usize, std::time::Duration)> {
    let decoded_len = |cum: usize| {
        substitution_metadata::decode_raw_byte_markers(&input.as_bytes()[offset..cum]).len()
    };
    let mut mapped: Vec<(usize, std::time::Duration)> = Vec::new();
    for &(cum, elapsed) in timing.arrivals() {
        if cum <= offset {
            continue;
        }
        let new_cum = if cum > end {
            offset + replacement.len() + (cum - end)
        } else {
            let arrived = decoded_len(cum);
            if arrived <= consumed_bytes {
                continue;
            }
            offset + byte_resume(replacement, arrived - consumed_bytes).unit_end()
        };
        match mapped.last_mut() {
            Some((c, t)) if *c == new_cum => *t = (*t).min(elapsed),
            _ => mapped.push((new_cum, elapsed)),
        }
    }
    mapped
}

impl Executor {
    pub(in crate::executor) fn finish_read_error(
        &mut self,
        cmd: &CommandNode,
        stderr: &[u8],
        status: i32,
    ) -> i32 {
        self.write_buffered_builtin_output(cmd, &[], stderr)
            .map(|_| status)
            .unwrap_or(1)
    }

    pub(in crate::executor) fn continue_read_line_after_backslash(
        &mut self,
        cmd: &CommandNode,
        read_fd: Option<u32>,
        silent: bool,
        mut line: String,
    ) -> String {
        // GNU read.def:802-830: only an UNESCAPED trailing backslash is a
        // line continuation — an odd trailing run. An even run is `\\`
        // pairs (literal backslash data) and ends the record (rubash#1300).
        while line.bytes().rev().take_while(|&b| b == b'\\').count() % 2 == 1 {
            line.pop();
            // Read dossier H9: a backslash the input ENDS on has no next
            // character to escape. GNU's loop sets pass_next, its next
            // zread returns 0 (eof = 1, read.def:767), and the
            // trailing CTLESC is backed over (read.def:885-891): the
            // value is the record without the backslash, status 1
            // (read.def:949). The record readers never stop on an
            // escaped delimiter, so an odd trailing backslash only
            // reaches here at EOF — and asking again must not happen:
            // the slurp transports (`read v < file`, `read v <<< 'a\\'`,
            // heredocs) re-open or re-slurp the same text and served the
            // same record forever (a 100%-CPU hang; GNU returns at once).
            if self.read_eof_no_delimiter || self.fd_table.read_eof_no_delimiter {
                break;
            }
            let Some(next) =
                self.read_input_for_command(cmd, read_fd, silent, '\n', None, false, false, false)
            else {
                // GNU read.def:802-830: the `\<newline>` pair is swallowed
                // and reading continues; a continuation that hits EOF is
                // still an unterminated record (eof=1), so the builtin
                // fails with status 1 even though the partial value is
                // assigned (`printf 'a\\\n' | read x` -> x=a, rc=1). The
                // recursive call above reset read_eof_no_delimiter before
                // its transports answered EOF as "no record" — restore it.
                self.read_eof_no_delimiter = true;
                break;
            };
            line.push_str(&next);
        }
        line
    }

    /// GNU read.def read_timeout gate: before each blocking byte read, wait
    /// out the remaining deadline for the handle to become readable
    /// (shtimer_select → select). Returns true when the read must stop.
    fn read_wait_timed_out(&mut self, handle: crate::fd::HANDLE) -> bool {
        let Some(deadline) = self.read_deadline else {
            return false;
        };
        // rubash#1250: wait in slices and poll for an untrapped SIGINT
        // between them — a single full-deadline poll (EINTR-retried in
        // fd::wait_readable) made `read -t 30` ride out the whole timeout
        // after Ctrl-C instead of returning 128+SIGINT at once.
        loop {
            let now = std::time::Instant::now();
            if now >= deadline {
                self.read_timed_out = true;
                return true;
            }
            if self.take_read_sigint_abort() {
                return true;
            }
            // rubash#2810: cooperative cancel abandons the acquisition
            // like the aborts above; the boundary poll then raises the
            // dedicated unwind (no signal verdict is recorded here).
            if self.host_cancel_requested() {
                return true;
            }
            // rubash#3401 (face 2): the `-t` deadline loop polled SIGINT
            // only — a termsig rode out the whole timeout. Drain it per
            // slice too; the caller abandons on `read_interrupted_signal`
            // (the inherited-stdin loop checks it right after this
            // returns true).
            #[cfg(unix)]
            if self.read_termsig_abort() {
                return true;
            }
            let remaining = deadline - now;
            let slice = remaining.min(std::time::Duration::from_millis(50));
            if crate::fd::wait_readable(handle, slice) == crate::fd::ReadWait::Timeout {
                if slice >= remaining {
                    self.read_timed_out = true;
                    return true;
                }
                continue;
            }
            return false;
        }
    }

    /// rubash#1250: consume an untrapped SIGINT routed to the pending
    /// mailbox by the foreground guard held across this read (the same
    /// partition ForegroundBuiltinSigintGuard::take_sigint_abort
    /// performs for the `sleep` fast path): the SIGINT is consumed, any
    /// other pending signal is re-queued for its own boundary handling.
    /// On success the caller abandons the read WITHOUT assigning (GNU
    /// read.def: an interrupted read returns 128+SIGINT and the
    /// variables keep their previous values).
    fn take_read_sigint_abort(&mut self) -> bool {
        if !self.read_sigint_guard_armed || self.read_interrupted_signal.is_some() {
            return self.read_interrupted_signal.is_some();
        }
        #[cfg(unix)]
        {
            let pending =
                crate::signals::take_pending_signals_now(std::process::id()).unwrap_or_default();
            if pending.is_empty() {
                return false;
            }
            let mut rest = Vec::new();
            let mut interrupted = false;
            for signal in pending {
                if signal == libc::SIGINT && crate::signals::kernel_handler_installed(signal) {
                    interrupted = true;
                } else {
                    rest.push(signal);
                }
            }
            crate::signals::requeue_pending_signals(rest);
            if interrupted {
                self.read_interrupted_signal = Some(libc::SIGINT);
                return true;
            }
        }
        false
    }

    /// rubash#3401 (face 2): termsig drain for a blocking `read` — the
    /// `observe_signals_while_blocked` verdict for a delivery that is
    /// NOT SIGINT. SIGINT stays on the `take_read_sigint_abort` path
    /// (consumed there, never re-queued, never a death — GNU read.def
    /// returns 128+SIGINT and the shell continues). A termsig death is
    /// recorded on `read_interrupted_signal` so the acquisition cascade
    /// abandons the read without assigning and without falling through
    /// to the fallback second read (rubash#1250), and the raw signal is
    /// re-queued so the next command boundary poll unwinds the shell in
    /// GNU order (EXIT trap first, then death by the signal; read.def
    /// :766 CHECK_TERMSIG after every read attempt). Returns true when
    /// the read must abandon. A SIGINT that raced in between the abort
    /// check and this drain is consumed as a plain interrupt: `observe`
    /// may have armed the termsig mark for it (non-interactive + EXIT
    /// trap), which is undone here — the mark can only be this SIGINT's,
    /// never a pre-existing one (a set mark stops the reader before any
    /// command runs, so no command starts with one standing).
    #[cfg(unix)]
    fn read_termsig_abort(&mut self) -> bool {
        match self.observe_signals_while_blocked() {
            Ok(()) => false,
            Err(ExecuteError::ExitCode(code)) => {
                let sig = code - 128;
                if sig == libc::SIGINT {
                    if self.termsig_death_pending() == Some(sig) {
                        let _ = self.take_termsig_death_pending();
                        self.termsig_death_trap_status.take();
                    }
                    self.read_interrupted_signal = Some(sig);
                    return true;
                }
                self.read_interrupted_signal = Some(sig);
                crate::signals::requeue_pending_signals(vec![sig]);
                true
            }
            // observe_signals_while_blocked only raises ExitCode.
            Err(_) => false,
        }
    }

    /// GNU read.def:482 `input_is_pipe = fd_ispipe (fd)`: whether the
    /// descriptor the read will consume is a FIFO/pipe — the
    /// classification that opens GNU's reap-recording window. A `read`
    /// on a pipe blocks: during that window the SIGCHLD handler's
    /// waitchld records a dead coproc's status (jobs.c:4173
    /// coproc_pidchk -> execute_cmd.c:2323 coproc_setstatus sets
    /// COPROC_DEAD). The read itself only publishes that record; the
    /// pipe-read retirement gate additionally requires evidence that
    /// this coproc's output pipe reached EOF, so no unread producer
    /// bytes can be lost to coproc_dispose's close (execute_cmd.c:2166
    /// -> :2199). A read of a regular file has no such window:
    /// `read -t 1 </dev/null` leaves the array bound (GNU 5.3.20
    /// probes).
    fn read_source_is_pipe(&mut self, cmd: &CommandNode, read_fd: Option<u32>) -> bool {
        let fd = read_fd.unwrap_or(0);
        if fd == 0 {
            if let Some(redirect) = &cmd.redirect_in {
                let target = self.expand_redirect_target(redirect);
                // `<&N` dup: fd_ispipe answers for the SOURCE
                // descriptor's open file description.
                if let Some((source, _)) = redirect_target_fd_and_move(&target) {
                    return self.fd_read_endpoint_is_pipe(source);
                }
                // `<(cmd)` binds a process-substitution pipe.
                if target.starts_with("<(") {
                    return true;
                }
                // A plain `< path` may not be bound in the table at
                // this point — a FIFO path classifies as a pipe the
                // same way the fd probe below would.
                if !target.starts_with('&') && !is_closed_redirect_target(&target) {
                    // The gate leaves only regular files open.
                    if self
                        .has_pending_preopened(self.redirect_list_position(cmd, redirect), &target)
                    {
                        return false;
                    }
                    let path = self.session_path(crate::executor::path::windows_operand_file_path(
                        shell_path_to_windows(&target, &self.shell_state.env_vars),
                        &self.shell_state.env_vars,
                    ));
                    return std::fs::metadata(&path)
                        .map(|m| {
                            #[cfg(unix)]
                            {
                                std::os::unix::fs::FileTypeExt::is_fifo(&m.file_type())
                            }
                            #[cfg(not(unix))]
                            {
                                m.is_file()
                            }
                        })
                        .unwrap_or(false);
                }
            }
        }
        self.fd_read_endpoint_is_pipe(fd)
    }

    // wide flat parameter list mirrors the upstream bash call shape
    #[allow(clippy::too_many_arguments)]
    fn fd_read_endpoint_is_pipe(&mut self, fd: u32) -> bool {
        match self.fd_table.read_endpoint(fd) {
            Some(FdReadEndpoint::CoprocStdout { .. })
            | Some(FdReadEndpoint::ProcessSubstitution(_)) => true,
            Some(FdReadEndpoint::File(file)) => {
                let (is_pipe, is_disk) = crate::fd::handle_pipe_disk(file.handle);
                self.fd_table.read_kind_hint = Some((file.handle, is_pipe, is_disk));
                is_pipe
            }
            Some(FdReadEndpoint::InheritedProcessStdin) => {
                crate::fd::is_pipe_handle(crate::fd::process_std_handle(0))
            }
            _ => false,
        }
    }

    // wide flat parameter list mirrors the upstream bash call shape
    #[allow(clippy::too_many_arguments)]
    pub(in crate::executor) fn read_input_for_command(
        &mut self,
        cmd: &CommandNode,
        read_fd: Option<u32>,
        silent: bool,
        delimiter: char,
        char_limit: Option<usize>,
        exact_char_limit: bool,
        escape_aware: bool,
        raw: bool,
    ) -> Option<String> {
        self.fd_table.read_coproc_pipe_eof = None;
        self.fd_table.read_kind_hint = None;
        // GNU read.def:482 input_is_pipe: a read whose descriptor is a
        // pipe is where a blocking builtin hands the SIGCHLD handler a
        // synchronous window — the dead coproc's reap (record) lands in
        // that window. Publication is deliberately narrower than the
        // window: the read itself only records, and the boundary gate
        // below retires a coproc solely when this same read observed
        // EOF on that coproc's output pipe. A delimiter-terminated
        // successful read is not EOF evidence, so a sibling coproc —
        // or this coproc while unread bytes remain buffered — survives
        // the boundary (the #2053 named-coproc fd race invariant).
        let source_is_pipe = self.read_source_is_pipe(cmd, read_fd);
        if source_is_pipe {
            self.note_blocking_read();
        }
        // rubash#3944: mirror the `-d` word's first byte (read.def:385)
        // onto the fd table for the record scanners, and retire it with
        // this acquisition — a serve outside a `read` (`select`) must
        // never key on a stale delimiter byte.
        self.fd_table.read_delim_word_byte = self.read_delim_word_byte;
        // GNU builtins/read.def: NUL bytes in the input are skipped as
        // the record is read — they never reach the assigned value,
        // the IFS field splitting, or a -a array (rubash#1419:
        // `printf 'a\0b\n' | read -r v` binds "ab", not "a\0b"). Every
        // transport below serves the record with NULs intact, so strip
        // them at this single funnel. The delimiter itself is excluded
        // by the readers, and a NUL delimiter stops the record before
        // any NUL can appear, so `read -d ''` is unaffected.
        let line = self.read_input_for_command_inner(
            cmd,
            read_fd,
            silent,
            delimiter,
            char_limit,
            exact_char_limit,
            escape_aware,
            raw,
        );
        self.fd_table.read_kind_hint = None;
        self.fd_table.read_delim_word_byte = None;
        let stopped_early = self.read_timed_out
            || self.fd_table.read_timed_out
            || self.read_interrupted_signal.is_some();
        if source_is_pipe
            && !stopped_early
            && (line.is_none() || self.read_eof_no_delimiter || self.fd_table.read_eof_no_delimiter)
        {
            self.pipe_read_saw_eof.set(true);
        }
        if let Some(pid) = self.fd_table.read_coproc_pipe_eof.take() {
            if !self.pipe_read_drained_coprocs.contains(&pid) {
                self.pipe_read_drained_coprocs.push(pid);
            }
        }
        let line = line?;
        // A record WAS served (possibly by a fallback transport after a
        // probed endpoint failed): any recorded hard read error belongs
        // to the abandoned probe, not to this read (rubash#1495).
        self.fd_table.read_error = None;
        Some(if line.contains('\0') {
            line.replace('\0', "")
        } else {
            line
        })
    }

    /// rubash#2339: the `read -e`/`-E` editor acquisition — GNU
    /// read.def:685-710 routes the read through edit_line when the
    /// input descriptor is a terminal. Returns Some(result) when the
    /// editor owned the acquisition (result mirrors the funnel: the
    /// edited record, or None with the eof/timeout/interrupt flags
    /// set), and None when the gate fails — edit was cleared by the
    /// caller's circumstances exactly as read.def:489-497 clears it —
    /// so the caller falls through to the raw transports untouched.
    ///
    /// The gate: no staged body may feed the read descriptor (a
    /// heredoc/herestring IS the input, never a terminal), and the
    /// descriptor must be the process's own stdin (or a `-u` dup of
    /// it) with a real terminal behind it. A `< file`, a pipe, a
    /// procsub or a `< /dev/tty` open all bind concrete endpoints and
    /// stay on the raw path (the /dev/tty spelling is the known edge:
    /// GNU would edit there; the endpoint cannot be told apart from
    /// any other opened file here).
    fn try_read_with_line_editor(
        &mut self,
        cmd: &CommandNode,
        read_fd: Option<u32>,
        silent: bool,
        delimiter: char,
        char_limit: Option<usize>,
    ) -> Option<Option<String>> {
        if matches!(read_fd, None | Some(0))
            && (cmd.heredoc_body.is_some() || cmd.heredoc.is_some() || cmd.here_string.is_some())
        {
            return None;
        }
        let fd: i32 = match read_fd {
            None | Some(0) => {
                if self.fd_table.fd0_bound_away_from_process_stdin() {
                    return None;
                }
                0
            }
            Some(n) => {
                if !matches!(
                    self.fd_table.read_endpoint(n),
                    Some(FdReadEndpoint::InheritedProcessStdin)
                ) {
                    return None;
                }
                n as i32
            }
        };
        let history: Vec<String> = self
            .get_session_history()
            .map(|history| history.borrow().entries.clone())
            .unwrap_or_default();
        let initial = self.read_edit_initial_text.as_deref().unwrap_or("");
        let mut editor = crate::readline_editor::LineEditor::new(
            initial,
            history,
            char_limit,
            if delimiter == '\n' {
                None
            } else {
                Some(delimiter)
            },
        );
        let registry = self.shell_state.bind_registry.clone();
        let mut kill_ring = registry.borrow().kill_ring.clone();
        let outcome = self.pump_line_editor(&mut editor, &mut kill_ring, fd, silent);
        registry.borrow_mut().kill_ring = kill_ring;
        outcome
    }

    /// Repaint the edited line on stderr (readline's rl_redisplay
    /// surface). Silent reads (-s) never repaint: the typed text must
    /// not leak (the rs15/rs16 pins).
    fn repaint_read_editor(&self, editor: &crate::readline_editor::LineEditor, clear: bool) {
        use std::io::Write;
        let prompt = self.read_edit_prompt.as_deref().unwrap_or("");
        let mut stderr = std::io::stderr().lock();
        if clear {
            let _ = stderr.write_all(b"\x1b[H\x1b[2J");
        }
        let frame = crate::console_readline::redraw_line(prompt, editor.buffer(), editor.cursor());
        let _ = stderr.write_all(frame.as_bytes());
        let _ = stderr.flush();
    }

    /// Feed decoded characters into the editor until it ends the
    /// session; returns the funnel-shaped outcome, or None when this
    /// platform/fd has no terminal editor (gate failure — the caller
    /// falls through to the raw transports).
    #[cfg(unix)]
    fn pump_line_editor(
        &mut self,
        editor: &mut crate::readline_editor::LineEditor,
        kill_ring: &mut Vec<String>,
        fd: i32,
        silent: bool,
    ) -> Option<Option<String>> {
        use crate::readline_editor::{EditEnd, Feed};
        if unsafe { libc::isatty(fd) } != 1 {
            return None;
        }
        let _tty_guard = crate::readline_editor::TtyRawGuard::new(fd)?;
        // read.def:1291 edit_line starts readline with an empty prompt
        // by default. With no initial text there is nothing to redraw.
        if !silent
            && (!editor.buffer().is_empty()
                || self
                    .read_edit_prompt
                    .as_deref()
                    .is_some_and(|p| !p.is_empty()))
        {
            self.repaint_read_editor(editor, false);
        }
        let mut pending: Vec<u8> = Vec::new();
        loop {
            // Slice discipline (the read loops' own): poll in short
            // slices so an untrapped SIGINT and the -t deadline are
            // honored while the editor waits (read.def's readline
            // timeout/interrupt shape).
            if self.take_read_sigint_abort() {
                return Some(None);
            }
            // rubash#2810: cooperative cancel abandons the editor wait;
            // the boundary poll raises the dedicated unwind after.
            if self.host_cancel_requested() {
                return Some(None);
            }
            if let Some(deadline) = self.read_deadline {
                if std::time::Instant::now() >= deadline {
                    self.read_timed_out = true;
                    let partial = editor.buffer().to_string();
                    if partial.is_empty() {
                        return Some(None);
                    }
                    self.read_eof_no_delimiter = true;
                    return Some(Some(partial));
                }
            }
            let mut pfd = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            let ready = unsafe { libc::poll(&mut pfd, 1, 50) };
            if ready < 0 {
                if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                return Some(self.read_editor_stream_eof(editor));
            }
            if ready == 0 {
                continue;
            }
            if pfd.revents & (libc::POLLHUP | libc::POLLERR) != 0 && pfd.revents & libc::POLLIN == 0
            {
                return Some(self.read_editor_stream_eof(editor));
            }
            // rubash#5124: read one byte at a time (matching GNU readline's
            // rl_getc) so a single read(2) never over-reads past an accepted
            // newline/CR and discards subsequent lines queued on the tty for
            // later `read -e`, plain `read`, or child commands.
            let mut buf = [0u8; 1];
            let count = unsafe { libc::read(fd, buf.as_mut_ptr() as *mut libc::c_void, buf.len()) };
            if count < 0 {
                if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                return Some(self.read_editor_stream_eof(editor));
            }
            if count == 0 {
                return Some(self.read_editor_stream_eof(editor));
            }
            pending.extend_from_slice(&buf[..count as usize]);
            let chars = drain_decoded_chars(&mut pending);
            let mut clear = false;
            let mut ended: Option<Option<String>> = None;
            for c in chars {
                match editor.feed(c, kill_ring) {
                    Feed::Continue => {}
                    Feed::ClearScreen => clear = true,
                    Feed::End(EditEnd::Accepted(line)) => {
                        if !silent {
                            use std::io::Write;
                            let _ = std::io::stderr().write_all(b"\n");
                        }
                        ended = Some(Some(line));
                        break;
                    }
                    Feed::End(EditEnd::Eof) => {
                        self.read_eof_no_delimiter = true;
                        ended = Some(None);
                        break;
                    }
                    Feed::End(EditEnd::EofPartial(partial)) => {
                        self.read_eof_no_delimiter = true;
                        ended = Some(Some(partial));
                        break;
                    }
                }
            }
            if let Some(result) = ended {
                return Some(result);
            }
            if !silent {
                self.repaint_read_editor(editor, clear);
            }
        }
    }

    /// The Windows console pump: RawConsole delivers whole key events
    /// as char batches (ENABLE_PROCESSED_INPUT is off in raw mode, so
    /// Ctrl-C arrives as a 0x03 char rather than a signal — it aborts
    /// the read like the Unix SIGINT path, 128+SIGINT, assigning
    /// nothing). Console waits are bounded in <= 50 ms slices (matching
    /// the Unix poll slice) so `read -e -t` returns at its deadline
    /// without waiting for a keypress (rubash#5124).
    #[cfg(windows)]
    fn pump_line_editor(
        &mut self,
        editor: &mut crate::readline_editor::LineEditor,
        kill_ring: &mut Vec<String>,
        fd: i32,
        silent: bool,
    ) -> Option<Option<String>> {
        use crate::readline_editor::{EditEnd, Feed};
        if fd != 0 {
            return None;
        }
        let mut console = crate::console_readline::RawConsole::acquire()?;
        // read.def:1291 edit_line starts readline with an empty prompt
        // by default. With no initial text there is nothing to redraw.
        if !silent
            && (!editor.buffer().is_empty()
                || self
                    .read_edit_prompt
                    .as_deref()
                    .is_some_and(|p| !p.is_empty()))
        {
            self.repaint_read_editor(editor, false);
        }
        loop {
            if self.host_cancel_requested() {
                return Some(None);
            }
            let wait_ms = if let Some(deadline) = self.read_deadline {
                let now = std::time::Instant::now();
                if now >= deadline {
                    self.read_timed_out = true;
                    let partial = editor.buffer().to_string();
                    if partial.is_empty() {
                        return Some(None);
                    }
                    self.read_eof_no_delimiter = true;
                    return Some(Some(partial));
                }
                deadline
                    .saturating_duration_since(now)
                    .as_millis()
                    .clamp(1, 50) as u32
            } else {
                50
            };
            let batch = match console.next_key_timeout(wait_ms) {
                Ok(Some(chars)) if chars.is_empty() => continue,
                Ok(Some(chars)) => chars,
                Ok(None) => return Some(self.read_editor_stream_eof(editor)),
                Err(_) => return Some(self.read_editor_stream_eof(editor)),
            };
            if batch.contains(&'\x03') {
                self.read_interrupted_signal = Some(2);
                return Some(None);
            }
            let mut clear = false;
            let mut ended: Option<Option<String>> = None;
            for c in batch {
                match editor.feed(c, kill_ring) {
                    Feed::Continue => {}
                    Feed::ClearScreen => clear = true,
                    Feed::End(EditEnd::Accepted(line)) => {
                        if !silent {
                            use std::io::Write;
                            let _ = std::io::stderr().write_all(b"\n");
                        }
                        ended = Some(Some(line));
                        break;
                    }
                    Feed::End(EditEnd::Eof) => {
                        self.read_eof_no_delimiter = true;
                        ended = Some(None);
                        break;
                    }
                    Feed::End(EditEnd::EofPartial(partial)) => {
                        self.read_eof_no_delimiter = true;
                        ended = Some(Some(partial));
                        break;
                    }
                }
            }
            if let Some(result) = ended {
                return Some(result);
            }
            if !silent {
                self.repaint_read_editor(editor, clear);
            }
        }
    }

    #[cfg(not(any(unix, windows)))]
    fn pump_line_editor(
        &mut self,
        _editor: &mut crate::readline_editor::LineEditor,
        _kill_ring: &mut Vec<String>,
        _fd: i32,
        _silent: bool,
    ) -> Option<Option<String>> {
        None
    }

    /// The editor's input stream ended (read EOF, hangup, or a hard
    /// read error): a non-empty buffer is the unterminated record
    /// (read.def:949), an empty one is plain EOF.
    fn read_editor_stream_eof(
        &mut self,
        editor: &crate::readline_editor::LineEditor,
    ) -> Option<String> {
        self.read_eof_no_delimiter = true;
        let partial = editor.buffer();
        if partial.is_empty() {
            None
        } else {
            Some(partial.to_string())
        }
    }
}

/// Incremental UTF-8 decoding for the `read -e` editor pump
/// (rubash#2339): complete characters are drained from the pending
/// byte buffer, an incomplete trailing sequence stays buffered for
/// the next chunk, and an invalid byte becomes U+FFFD (the editing
/// surface is byte-tolerant in the REPL dispatcher's shape too).
#[cfg(unix)]
fn drain_decoded_chars(pending: &mut Vec<u8>) -> Vec<char> {
    let mut out = Vec::new();
    let mut consumed = 0;
    while consumed < pending.len() {
        match std::str::from_utf8(&pending[consumed..]) {
            Ok(text) => {
                out.extend(text.chars());
                consumed = pending.len();
            }
            Err(err) => {
                let valid = err.valid_up_to();
                if valid > 0 {
                    let text = String::from_utf8_lossy(&pending[consumed..consumed + valid]);
                    out.extend(text.chars());
                    consumed += valid;
                    continue;
                }
                match err.error_len() {
                    Some(bad) => {
                        out.push('\u{fffd}');
                        consumed += bad;
                    }
                    None => break,
                }
            }
        }
    }
    pending.drain(..consumed);
    out
}
