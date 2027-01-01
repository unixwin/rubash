use super::*;

impl Executor {
    // GNU builtins/read.def:907-915: a failed syscall ends the read before
    // assignment. Interrupts and deadlines have their own status paths.
    pub(in crate::executor) fn record_stdin_read_error(&mut self, error: std::io::Error) {
        if !matches!(
            error.kind(),
            std::io::ErrorKind::Interrupted | std::io::ErrorKind::TimedOut
        ) {
            self.fd_table.read_error = Some(crate::posix_errors::message(&error));
        }
    }

    /// Transports for a descriptor that is a dup of the process stdin
    /// (`exec 8<&0` then `read -u 8` / `read <&8`): POSIX dup shares fd 0's
    /// open file description, so the copy is served exactly like an fd 0
    /// read — the stage mirror, the flag-armed inherited-stdin reader, and
    /// finally the raw byte-wise handle reader (read_stdin_until). The
    /// fd0-bound-early guard does not apply: the dup keeps its own reference
    /// to the process stdin object even after fd 0 is rebound (niubash#279).
    pub(super) fn read_dup_of_stdin(
        &mut self,
        silent: bool,
        delimiter: char,
        char_limit: Option<usize>,
        exact_char_limit: bool,
        escape_aware: bool,
        raw: bool,
    ) -> Option<String> {
        if let Some(line) =
            self.read_function_stdin(delimiter, char_limit, exact_char_limit, escape_aware, raw)
        {
            return Some(line);
        }
        if let Some(line) = self.read_inherited_process_stdin(
            silent,
            delimiter,
            char_limit,
            exact_char_limit,
            escape_aware,
            raw,
        ) {
            return Some(line);
        }
        // niubash#684: the inherited transport already delivered fd 0's
        // EOF or hard error — the raw fallback reader would only re-block on
        // the same descriptor and swallow the next input line as a
        // record GNU never assigns (read.def:767/:949 end the builtin
        // at the first EOF).
        if self.read_process_stdin_eof || self.fd_table.read_error.is_some() {
            return None;
        }
        match read_stdin_until(
            self.read_deadline,
            silent,
            delimiter,
            self.read_delim_word_byte,
            char_limit,
            exact_char_limit,
            self.read_sigint_guard_armed,
            escape_aware,
            raw,
        ) {
            // rubash#1250: an untrapped SIGINT aborted the raw read —
            // record it so the acquisition cascade stops here.
            Ok((_, _, _, _, true)) => {
                #[cfg(unix)]
                {
                    self.read_interrupted_signal = Some(libc::SIGINT);
                }
                #[cfg(not(unix))]
                {
                    self.read_interrupted_signal = Some(2);
                }
                None
            }
            // EOF with nothing consumed: no record to serve — the caller's
            // EOF handling (read.def:762-768) decides the status.
            Ok((0, _, false, false, false)) => None,
            Ok((_, line, stdin_eof, timed_out, _)) => {
                self.read_eof_no_delimiter |= stdin_eof;
                self.read_timed_out |= timed_out;
                Some(line)
            }
            Err(error) => {
                self.record_stdin_read_error(error);
                None
            }
        }
    }

    pub(in crate::executor) fn read_coproc_stdout(
        &mut self,
        fd: u32,
        delimiter: char,
        char_limit: Option<usize>,
        exact_char_limit: bool,
        escape_aware: bool,
        raw: bool,
    ) -> Option<String> {
        // Bash exposes the coprocess output as COPROC[0] (and NAME[0]).
        // Rubash stores that endpoint as a PipeReader keyed by the child PID.
        // A zero descriptor retains the legacy unnamed-coproc behavior; named
        // coprocess arrays carry their PID as a virtual descriptor.
        // The pipe read end lives in fd_table as a real HANDLE; read_some
        // maps a drained anonymous pipe's ERROR_BROKEN_PIPE to EOF.
        let (pid, pipe) = if fd == 0 {
            self.first_coproc_read()?
        } else if let Some(FdReadEndpoint::CoprocStdout { pid, fd: pipe }) =
            self.fd_table.read_endpoint(fd)
        {
            (pid, pipe)
        } else {
            // Named coprocess arrays carry their PID as a virtual descriptor.
            let pipe = self.coproc_read_file(fd)?;
            (fd, pipe)
        };
        let mut bytes = Vec::new();
        let mut consumed = false;
        let mut ended = false;
        let mut source_eof = false;
        // rubash#2892: EOF (empty read or a read error) ends the loop
        // exactly like a deadline break — in no case does the read
        // close the descriptor (read.def keeps the fd across builtin
        // calls; see the note at the end of this function).
        // rubash#3305: the same FdRecordScan replay of GNU's read loop the
        // fd-table serves drive (read.def:834 delimiter compare against the
        // `-d` word's FIRST byte, only at a read_mbchar unit start;
        // read.def:884-886 the -n/-N budget counted per completed unit,
        // post-escape; an escaped unit and the escape introducer never
        // terminate, rubash#1300/#1328). The old per-byte compare matched
        // the delimiter's lead byte inside the record, cut -n units at an
        // invalid sequence's first byte, and let a continuation-byte
        // delimiter fire mid-character.
        let mut scan = FdRecordScan::new(
            delimiter,
            self.fd_table.read_delim_word_byte,
            char_limit,
            exact_char_limit,
            raw,
        );
        let _ = escape_aware;

        // Bash keeps the coprocess descriptor open across read builtin calls.
        // Read only one logical input record (or the requested character
        // limit), then retain the pipe for the next call instead of
        // draining it and losing unread records.
        loop {
            if self.read_wait_timed_out(pipe.handle) {
                ended = true;
                break;
            }
            match crate::fd::read_some(pipe.handle, 1) {
                Ok(buf) if buf.is_empty() => {
                    source_eof = true;
                    ended = true;
                    break;
                }
                Ok(buf) => {
                    consumed = true;
                    bytes.push(buf[0]);
                    let seq_end = scan.sequence_ending_at(&bytes, bytes.len());
                    match scan.on_byte(buf[0], seq_end) {
                        FdScanAction::Data => {}
                        FdScanAction::DataLimit => break,
                        FdScanAction::Delimiter { drop } => {
                            // Consumed, never returned.
                            bytes.truncate(bytes.len() - drop);
                            break;
                        }
                    }
                }
                Err(_) => {
                    ended = true;
                    break;
                }
            }
        }

        if source_eof {
            self.fd_table.read_coproc_pipe_eof = Some(pid);
        }
        // read.def:949 eof: the pipe drained (or errored) before the
        // delimiter arrived; a timeout break is not EOF. A delimiter or
        // budget stop never reaches `ended`.
        if ended && !self.read_timed_out && consumed {
            self.read_eof_no_delimiter = true;
        }
        // rubash#2892: EOF on a coproc read end does NOT close the
        // descriptor — GNU's read builtin (builtins/read.def) never
        // closes its input fd at EOF, so a repeated `read <&N` after
        // the child closed its stdout simply reports EOF again
        // (status 1, no diagnostic) while the child still lives. The
        // endpoint is disposed only when the coproc is reaped
        // (coproc_dispose, execute_cmd.c:2166). (An earlier arm closed
        // the input here, so the second read failed with
        // "Bad file descriptor".)
        // EOF before any byte: no record. A delimiter-only record (empty
        // line, read.def:731-738) IS a record — served as the empty string
        // (niubash#275); `consumed` keeps the two apart now that the
        // delimiter byte is dropped from `bytes`.
        if !consumed {
            return None;
        }
        Some(trim_read_input(
            bytes_to_shell_text(&bytes),
            delimiter,
            self.read_delim_word_byte,
            char_limit,
            exact_char_limit,
            escape_aware,
            raw,
        ))
    }

    pub(crate) fn process_substitution_output(&mut self, source: &str) -> Option<String> {
        self.process_substitution_output_bytes(source)
            .map(|output| bytes_to_shell_text(&output))
    }

    /// rubash#396: text behind a `/dev/fd/N` (or `/proc/self/fd/N`) word —
    /// the `source <(cmd)` / `. <(cmd)` route once the expansion layer has
    /// materialized the process substitution into an fd-table endpoint.
    /// GNU source.def hands the expanded word to `_evalfile`, whose open()
    /// (builtins/evalfile.c:104) reopens the pipe end process_substitute
    /// parked at fd >= 64 (subst.c:6392 move_to_high_fd); on Windows the
    /// bytes live in the fd table, so the read consults it — the same
    /// endpoint lookup the comsub operand path uses. `None` (no live
    /// Text/ProcessSubstitution read endpoint at N) falls through to the
    /// filesystem open, which stays correct for real files.
    pub(crate) fn sourced_dev_fd_text(&self, filename: &str) -> Option<String> {
        // The spelling judgment is the registry's (redundancy audit
        // R3/D6): the local strip+parse also accepted `/dev/fd/+3`,
        // which GNU rejects on every face (the literal open fails
        // ENOENT in procfs).
        let fd = crate::special_paths::fd_alias_target(filename)?;
        // rubash#2256 (wave 2): GNU source.def hands the word to
        // _evalfile, whose open() resolves the alias through the
        // kernel — a regular-file source therefore reads FRESH from
        // offset 0 (and a second `source /dev/fd/N` re-reads it),
        // while the snapshot serve below only models byte-channel
        // endpoints (it declines File endpoints outright, which sent
        // `source /dev/fd/6` with `6<file` to the literal filesystem
        // open and ENOENT). Ask the alias-layer resolver first.
        if let Some(path) = self.fd_alias_reopen_path(fd) {
            let bytes = std::fs::read(path).ok()?;
            return Some(bytes_to_shell_text(&bytes));
        }
        // rubash#1952: a streamed input process substitution is a live
        // pipe read end (a File endpoint named `<(...)`), which has no
        // snapshot; _evalfile reads the descriptor to EOF.
        if let Some(FdReadEndpoint::File(file)) = self.fd_table.read_endpoint(fd) {
            if file.path.to_string_lossy().starts_with("<(") {
                let mut bytes = Vec::new();
                loop {
                    let chunk = crate::fd::read_some(file.handle, 8192).ok()?;
                    if chunk.is_empty() {
                        break;
                    }
                    bytes.extend_from_slice(&chunk);
                }
                return Some(bytes_to_shell_text(&bytes));
            }
        }
        let (data, offset) = self.fd_table.input_snapshot_bytes(fd)?;
        let content = data.get(offset..)?.to_vec();
        Some(bytes_to_shell_text(&content))
    }

    pub(crate) fn process_substitution_output_bytes(&mut self, source: &str) -> Option<Vec<u8>> {
        self.process_substitution_output_bytes_timed(source)
            .map(|(bytes, _timing)| bytes)
    }

    /// rubash#1141: `process_substitution_output_bytes` plus the body's
    /// production schedule. GNU runs the body concurrently on a pipe
    /// (subst.c:6362 process_substitute), so a consumer's read deadline
    /// observes real arrival times; rubash materializes the bytes, so
    /// the schedule recorded while the body ran is the consumer's only
    /// timing evidence (timed_input.rs). Raw-byte units: fd-table
    /// endpoints serve bytes, not shell text.
    pub(crate) fn process_substitution_output_bytes_timed(
        &mut self,
        source: &str,
    ) -> Option<(Vec<u8>, Option<super::timed_input::SharedTimedInput>)> {
        let ast = super::command_substitution::parse_procsub_body(self, source);
        if ast.commands.is_empty() {
            return None;
        }

        // G-02: no process-cwd save/restore — the procsub subshell is a
        // clone with its own session cwd field.
        let mut subshell = self.command_substitution_executor();
        // GNU subst.c:6618 runs the process-substitution body through
        // parse_and_execute ("process substitution") → evalstring.c:348
        // indirection_level++, so `<(...)` bodies trace one PS4 level deeper
        // than the command carrying them (`cat <(echo hi)` under `set -x`:
        // `+ cat /dev/fd/63` then `++ echo hi`) — the same body-reader bump
        // as the command-substitution paths (rubash#254).
        subshell
            .shell_state
            .xtrace_indirection_level
            .set(subshell.shell_state.xtrace_indirection_level.get() + 1);
        crate::builtins::trap::reset_for_subshell(&mut subshell.shell_state.env_vars);
        // rubash#1551: the body is a forked child (subst.c:6362
        // process_substitute) running in place here — bracket the
        // process-global hash-table mirror for its duration.
        let _hashed_fork =
            crate::executor::path::hashed_cache_fork_guard(&self.shell_state.env_vars);
        subshell.stdout_capture = Some(Vec::new());
        // rubash#4526: rebind fd 1 to Stdout so an enclosing stdout redirect
        // (e.g. `{ mapfile -t x < <(echo a); } > out`) routes writes into this
        // capture rather than the outer redirect target. `subshell` is a fresh
        // clone, so the caller's fd_table is unaffected.
        subshell.fd_table.entries.insert(
            1,
            crate::executor::fd_table::FdEntry {
                read: None,
                write: Some(crate::executor::fd_table::FdWriteEndpoint::Stdout),
                closed: false,
                dynamic: false,
            },
        );
        // Direct-stdout builtins inside the substitution consult the
        // thread-local capture, which belongs to an enclosing pipeline
        // stage when this substitution runs inside one; give the body its
        // own capture.
        let timing_recorder = crate::executor::shell_options::begin_capture_timing();
        // rubash#3387: the process-substitution body runs in a forked
        // child (GNU subst.c:6362 process_substitute) — its `times`
        // reads from this body's entry baseline. The guard lives for
        // the body execution below and pops when it ends.
        let _times_baseline = crate::executor::read_helpers::TimesBaselineGuard::enter(
            crate::executor::read_helpers::TimesBaselineKind::ComsubBody,
            subshell.shell_state.subshell_depth.get(),
        );
        // rubash#3932: the process-substitution body runs parse_and_execute
        // in the forked child (subst.c:6362 process_substitute ->
        // parse_and_execute "process substitution"), and
        // should_suppress_fork passes the SUBSHELL_PROCSUB bit to
        // should_optimize_fork (evalstring.c:106-117: `subshell ||`
        // relaxes the redirects==0 arm) — so the body's single plain
        // command exports live-1 even carrying redirects (GNU 5.3.20:
        // `cat <(printenv SHLVL >/tmp/f)` still reads 5). The trap gate
        // is re-checked at the spawn seam.
        subshell.nofork_spawn_face_allows_redirects.set(true);
        subshell.nofork_spawn_body_walk_pending.set(true);
        subshell.nofork_spawn_body_candidate_pending.set(
            crate::executor::Executor::nofork_spawn_body_tail_ok(&ast.commands, true),
        );
        let (thread_captured, result) =
            crate::executor::shell_options::capture_stdout(|| subshell.execute_ast(&ast));
        crate::executor::shell_options::end_capture_timing();
        let mut output = subshell.stdout_capture.take().unwrap_or_default();
        // rubash#1141: field-sink bytes precede thread-sink bytes.
        crate::executor::shell_options::capture_timing_set_prefix(&output);
        output.extend_from_slice(&thread_captured);
        let body_timing = std::mem::take(&mut *timing_recorder.borrow_mut())
            .finish(output.len(), false, output.len())
            .map(|timing| timing.shared());
        // GNU process_substitute leaves the fork's status for `wait $!`
        // (subst.c:6362+); rubash ran the substitution inline, so register
        // the finished subshell status under $! before returning.
        let status = match &result {
            Ok(()) => subshell.exit_code,
            Err(ExecuteError::ExitCode(code))
            | Err(ExecuteError::ExpansionFailure(code))
            | Err(ExecuteError::Return(code)) => *code,
            _ => 1,
        };
        let pid = self.register_process_substitution_status(status);
        // GNU jobs.c: the input procsub's body finished before the outer
        // command even started, and the SIGCHLD handler reaps it at the
        // next command boundary — by the time `$!` is observable the child
        // is gone (rubash#1022: `cat <(echo hi); kill -0 $!` fails on GNU
        // too). Reap the placeholder now so `kill -0` reports ESRCH the
        // same way; `wait $!` still reports the recorded status. (The
        // output form keeps its placeholder live: with /dev/fd pipes the
        // child outlives the command.)
        self.reap_procsub_placeholder(pid, true);

        match result {
            Ok(())
            | Err(ExecuteError::ExitCode(_))
            | Err(ExecuteError::ExpansionFailure(_))
            | Err(ExecuteError::Return(_)) => Some((output, body_timing)),
            Err(_) => None,
        }
    }

    // wide flat parameter list mirrors the upstream bash call shape
    #[allow(clippy::too_many_arguments)]
    pub(in crate::executor) fn read_virtual_fd_stdin(
        &mut self,
        fd: u32,
        silent: bool,
        delimiter: char,
        char_limit: Option<usize>,
        exact_char_limit: bool,
        escape_aware: bool,
        raw: bool,
    ) -> Option<String> {
        if self.fd_table.is_open_for_read(fd) {
            if let Some(line) = self.fd_table.read_text(
                fd,
                delimiter,
                char_limit,
                exact_char_limit,
                escape_aware,
                raw,
            ) {
                if let Some(offset) = self.fd_table.input_offset(fd) {
                    self.shell_state
                        .env_vars
                        .insert(fd_stdin_offset_key(fd), offset.to_string());
                }
                return Some(trim_read_input(
                    line,
                    delimiter,
                    self.read_delim_word_byte,
                    char_limit,
                    exact_char_limit,
                    escape_aware,
                    raw,
                ));
            }
            if self.fd_table.is_closed(fd) {
                return None;
            }
        }
        // GNU builtins/read.def:911 — a descriptor that is open but
        // not readable (write-only) fails the read with EBADF; it is
        // not EOF. The `-u` arm diagnoses this before the transports
        // (read_fd_is_available consults is_open_for_read), but a
        // plain `read` reaches this funnel with no such gate: after
        // `exec 0<<A 0>out.txt` #3655 retires fd 0's read arm, so the
        // table owns a write-only fd 0 and every transport below
        // returns None silently (rubash#3770). Record the hard
        // failure for the read builtin's error arm — the same channel
        // the EISDIR endpoint (rubash#1495) and hard read failures in
        // read_file_bytes use. `is_open` without `is_open_for_read`
        // is exactly "open, read arm absent": an entry with no read
        // arm at all (a pipeline stage's fd 0) has is_open false, so
        // the transports below still own it, and a read arm present
        // but exhausted is a real EOF, not an error.
        if !self.fd_table.is_open_for_read(fd)
            && self.fd_table.is_open(fd)
            && self.fd_table.read_error.is_none()
        {
            self.fd_table.read_error = Some("Bad file descriptor".to_string());
        }
        // Coprocess readers are stream endpoints, not text mirrors. Once the
        // pipe reaches EOF, do not interpret the legacy environment adapter
        // value as shell input.
        if matches!(
            self.fd_table.read_endpoint(fd),
            Some(FdReadEndpoint::CoprocStdout { .. })
        ) {
            return None;
        }
        if matches!(
            self.fd_table.read_endpoint(fd),
            Some(FdReadEndpoint::InheritedProcessStdin)
        ) {
            return self.read_inherited_process_stdin(
                silent,
                delimiter,
                char_limit,
                exact_char_limit,
                escape_aware,
                raw,
            );
        }
        None
    }
}

mod stdin_readers;
