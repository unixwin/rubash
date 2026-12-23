use super::*;

impl Executor {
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
        // EOF verdict — the raw fallback reader would only re-block on
        // the same descriptor and swallow the next input line as a
        // record GNU never assigns (read.def:767/:949 end the builtin
        // at the first EOF).
        if self.read_process_stdin_eof {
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
            Err(_) => None,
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

    pub(in crate::executor) fn read_function_stdin(
        &mut self,
        delimiter: char,
        char_limit: Option<usize>,
        exact_char_limit: bool,
        escape_aware: bool,
        raw: bool,
    ) -> Option<String> {
        self.apply_comsub_stdin_writeback();
        // GNU read builtin: one zread record off the shared fd-0 cursor
        // (builtins/read.def:731-738) — O(record), never a copy of the
        // remaining stream. The FUNCTION_STDIN mirror must match that
        // cost: borrowing here keeps `while read` over an S-byte pipeline
        // input at O(S) total instead of the O(S) clone per record that
        // made 100k-line loops take minutes and ballooned RSS (rubash
        // issue #206 consumer side).
        let offset = self
            .shell_state
            .env_vars
            .get(FUNCTION_STDIN_OFFSET)
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(0);

        if self
            .shell_state
            .env_vars
            .get(FUNCTION_STDIN)
            .is_none_or(|input| offset >= input.len())
        {
            // rubash#1141: EOF is itself a timed event — it "arrives"
            // when production ends, so an EOF read against a stream
            // whose production outlasts the deadline is a timeout, not
            // an EOF (GNU: the alarm fires while zread blocks).
            if let (Some(input), Some(timing)) = (
                self.shell_state.env_vars.get(FUNCTION_STDIN),
                self.timed_stdin.clone(),
            ) {
                let mut timing = timing.borrow_mut();
                if timing.matches_len(input.len())
                    && matches!(
                        timing.judge(None, offset, self.read_deadline),
                        super::timed_input::TimedVerdict::Timeout { .. }
                    )
                {
                    self.read_timed_out = true;
                }
            }
            return None;
        }
        if char_limit == Some(0) {
            return Some(String::new());
        }

        // One record scan over a window of the stream; re-run on the
        // in-time prefix when the timing judge cuts the record short.
        //
        // Perf (read dossier H4): the scan walks the window LAZILY and
        // stops at the delimiter / budget, so a record costs O(record).
        // The previous form collected `char_indices()` of the WHOLE
        // remaining mirror into a Vec before every record (16 bytes per
        // remaining character), which made `producer | while read` and
        // heredoc/herestring-fed loops O(S^2) over an S-byte stream.
        // Unit semantics are unchanged: the one-character lookahead the
        // marker-pair test needs is a `peek`.
        let word_byte = self.read_delim_word_byte;
        let scan_record = |slice: &str,
                           mut gate: Option<&mut ByteDomainGate>|
         -> Option<(String, usize, bool, bool)> {
            let mut output = String::new();
            let mut consumed = 0usize;
            let mut took_any = false;
            let mut delimiter_found = false;
            let mut limit_reached = false;
            // The mirror stores RAW stream bytes, so a carrier delimiter
            // (e.g. `-d $'\x1b'`) appears as its literal char here, while
            // the normalized needle is the marker pair, and a byte-locale
            // high-byte delimiter arrives as the single-byte marker pair
            // of the raw byte itself (rubash#2662) — match every form
            // and advance by the form that matched.
            let delimiter_needle = read_delimiter_needle(delimiter);
            let delimiter_single = read_delimiter_single_form(delimiter, word_byte);
            // Count *decoded* units, not transport chars: a raw-byte marker
            // pair (E000 + E001..=E100) is ONE input byte and consumes ONE
            // unit of the -n/-N budget, and the pair is emitted whole so a
            // limit break can never land inside it (#714). GNU counts one
            // per character and stops at the limit: read.def:874
            // `i += read_mbchar(...)` consumes a multibyte character whole,
            // read.def:884 `nr++`, read.def:886
            // `if (nchars > 0 && nr >= nchars) break;`. ESC is such a
            // character here. This is the same pairing discipline as
            // `read_split::logical_units`, the buffered splitter's unit walk.
            let mut chars = slice.char_indices().peekable();
            let mut units = 0usize;
            // GNU read.def escape state for the -n/-N budget: the budget
            // is spent on POST-ESCAPE characters (an escape pair counts
            // once, a backslash-newline continuation counts zero), and an
            // escaped delimiter is data, not a terminator (rubash#1328);
            // the escape introducer itself never matches either
            // (rubash#1300).
            let mut escaped = false;
            while let Some((index, ch)) = chars.next() {
                if !exact_char_limit && !escaped && !(escape_aware && ch == '\\') {
                    if let Some(form_len) = read_delimiter_match_len(
                        &slice[index..],
                        &delimiter_needle,
                        delimiter_single.as_deref(),
                        delimiter,
                    ) {
                        if let Some(gate) = gate.as_deref_mut() {
                            let form = &slice[index..index + form_len];
                            if form.chars().any(|unit| gate.feed(unit)) {
                                return None;
                            }
                        }
                        consumed = index + form_len;
                        took_any = true;
                        delimiter_found = true;
                        break;
                    }
                }

                let pair = ch as u32 == RAW_BYTE_MARKER_ESCAPE
                    && chars.peek().is_some_and(|&(_, payload)| {
                        let code = payload as u32;
                        (RAW_BYTE_MARKER_FIRST..=RAW_BYTE_MARKER_LAST).contains(&code)
                    });
                if pair {
                    let Some((payload_index, payload)) = chars.next() else {
                        unreachable!("peeked marker payload is present");
                    };
                    output.push(ch);
                    output.push(payload);
                    consumed = payload_index + payload.len_utf8();
                    if let Some(gate) = gate.as_deref_mut() {
                        if gate.feed(ch) || gate.feed(payload) {
                            return None;
                        }
                    }
                    // A marker pair is one raw byte: consumed as a
                    // whole, it is the escaped character when an escape
                    // was pending and never an escape introducer itself.
                    escaped = false;
                } else {
                    output.push(ch);
                    consumed = index + ch.len_utf8();
                    if gate.as_deref_mut().is_some_and(|gate| gate.feed(ch)) {
                        return None;
                    }
                }
                took_any = true;
                if escaped {
                    if ch != '\n' {
                        units += 1;
                    }
                    escaped = false;
                } else if !raw && ch == '\\' && !pair {
                    escaped = true;
                } else {
                    units += 1;
                }
                if char_limit.is_some_and(|limit| units >= limit) {
                    limit_reached = true;
                    break;
                }
            }
            if !took_any {
                return None;
            }
            Some((output, consumed, delimiter_found, limit_reached))
        };
        let input_len = self.shell_state.env_vars.get(FUNCTION_STDIN)?.len();
        let mut gate = ByteDomainGate::new(delimiter, word_byte, char_limit);
        let char_scan = {
            let input = self.shell_state.env_vars.get(FUNCTION_STDIN)?;
            scan_record(&input[offset..], gate.as_mut())
        };

        // rubash#3212: when the delimiter byte is joined into a literal
        // character of the mirror text it exists in no form the
        // character scan above can match — serve the record from the
        // decoded byte domain.
        // rubash#3294: a -n/-N budget over raw bytes takes the same
        // byte-domain serve, because the character scan counts each
        // byte of an invalid sequence as its own unit while GNU's
        // read_mbchar consumes the run as one.
        // rubash#3293: the byte serve is judged against the stream's
        // production schedule exactly like the character scan's
        // records, and a mirror rewrite re-bases the schedule into the
        // rewritten mirror's coordinates.
        if gate.as_ref().is_some_and(|gate| gate.tripped) {
            let input = self.shell_state.env_vars.get(FUNCTION_STDIN)?;
            let slice = &input[offset..];
            let scan_bytes = |text: &str| {
                scan_text_record_bytes(
                    text,
                    delimiter,
                    word_byte,
                    char_limit,
                    exact_char_limit,
                    escape_aware,
                    raw,
                )
            };
            let scan = scan_bytes(slice);
            let mut resume = byte_resume(slice, scan.consumed_bytes);
            let mut record = scan.record;
            let mut consumed_bytes = scan.consumed_bytes;
            let mut timed_out = false;
            let mut schedule_matched = false;
            if let Some(timing) = self.timed_stdin.clone() {
                let mut timing = timing.borrow_mut();
                if timing.matches_len(input_len) {
                    schedule_matched = true;
                    let record_end = if scan.delimiter_found || scan.limit_reached {
                        Some(offset + resume.unit_end())
                    } else {
                        None
                    };
                    if let super::timed_input::TimedVerdict::Timeout { available_end } =
                        timing.judge(record_end, offset, self.read_deadline)
                    {
                        timed_out = true;
                        self.read_timed_out = true;
                        // Serve only the in-time prefix (read.def's
                        // timeout assigns the input that had arrived
                        // by the deadline); the rest of the stream
                        // stays for later reads.
                        let mut end = available_end;
                        while end > offset && !input.is_char_boundary(end) {
                            end -= 1;
                        }
                        let partial = scan_bytes(&input[offset..end]);
                        record = partial.record;
                        consumed_bytes = partial.consumed_bytes;
                        resume = byte_resume(slice, consumed_bytes);
                    }
                }
            }
            self.read_eof_no_delimiter = !timed_out && !scan.delimiter_found && !scan.limit_reached;
            let value = trim_read_input(
                record,
                delimiter,
                word_byte,
                char_limit,
                exact_char_limit,
                escape_aware,
                raw,
            );
            match resume {
                // The consumption ends on a transport boundary: advance
                // the offset and leave the mirror (and its arrival
                // schedule) untouched.
                ByteResume::At(end) => {
                    self.shell_state.env_vars.insert(
                        FUNCTION_STDIN_OFFSET.to_string(),
                        (offset + end).to_string(),
                    );
                }
                // The next record starts inside a character, which only
                // the raw-byte form can spell: rewrite the mirror at
                // the cursor, the offset staying put. The first such
                // split re-encodes the whole remainder; after that the
                // remainder is known canonical, and only what was
                // consumed, up to the split character's end, is
                // replaced by that character's unread bytes.
                ByteResume::Inside { end, rest } => {
                    let (end, replacement) = if self.shell_state.env_vars.canonical_stdin() {
                        (
                            offset + end,
                            substitution_metadata::bytes_to_shell_text(&rest),
                        )
                    } else {
                        let bytes =
                            substitution_metadata::decode_raw_byte_markers(slice.as_bytes());
                        (
                            input_len,
                            substitution_metadata::bytes_to_shell_text(&bytes[consumed_bytes..]),
                        )
                    };
                    let rebased = match &self.timed_stdin {
                        Some(timing) if schedule_matched => {
                            let timing = timing.borrow();
                            let mapped = remap_arrivals(
                                &timing,
                                input,
                                offset,
                                end,
                                consumed_bytes,
                                &replacement,
                            );
                            let new_len = input_len - (end - offset) + replacement.len();
                            Some(timing.rebased(mapped, new_len))
                        }
                        _ => None,
                    };
                    self.shell_state
                        .env_vars
                        .get_mut(FUNCTION_STDIN)?
                        .replace_range(offset..end, &replacement);
                    self.shell_state.env_vars.mark_stdin_canonical();
                    self.shell_state
                        .env_vars
                        .insert(FUNCTION_STDIN_OFFSET.to_string(), offset.to_string());
                    if let (Some(timing), Some(rebased)) = (&self.timed_stdin, rebased) {
                        *timing.borrow_mut() = rebased;
                    }
                }
            }
            return Some(value);
        }

        let (mut output, mut consumed, delimiter_found, limit_reached) = char_scan?;

        // rubash#1141: judge the record against the stream's production
        // schedule. GNU's read blocks in zread until the record's bytes
        // arrive or the deadline fires (read.def), so a record completed
        // only by bytes that arrive after the deadline is a timeout:
        // serve just the in-time prefix and report through
        // read_timed_out (the caller still assigns the partial value,
        // matching read.def's timeout path to assign_vars).
        let mut timed_out = false;
        if let Some(timing) = self.timed_stdin.clone() {
            let mut timing = timing.borrow_mut();
            if timing.matches_len(input_len) {
                let record_end = if delimiter_found || limit_reached {
                    Some(offset + consumed)
                } else {
                    None
                };
                if let super::timed_input::TimedVerdict::Timeout { available_end } =
                    timing.judge(record_end, offset, self.read_deadline)
                {
                    timed_out = true;
                    self.read_timed_out = true;
                    let (p_output, p_consumed, _, _) = {
                        let input = self.shell_state.env_vars.get(FUNCTION_STDIN)?;
                        let mut end = available_end;
                        while end > offset && !input.is_char_boundary(end) {
                            end -= 1;
                        }
                        scan_record(&input[offset..end], None).unwrap_or((
                            String::new(),
                            0,
                            false,
                            false,
                        ))
                    };
                    output = p_output;
                    consumed = p_consumed;
                }
            }
        }

        // read.def:949 eof: the buffered stdin ran out before the
        // delimiter (a -n/-N limit break is not EOF).
        self.read_eof_no_delimiter = !delimiter_found && !limit_reached;
        if timed_out {
            self.read_eof_no_delimiter = false;
        }
        self.shell_state.env_vars.insert(
            FUNCTION_STDIN_OFFSET.to_string(),
            (offset + consumed).to_string(),
        );
        Some(trim_read_input(
            output,
            delimiter,
            self.read_delim_word_byte,
            char_limit,
            exact_char_limit,
            escape_aware,
            raw,
        ))
    }

    pub(in crate::executor) fn read_inherited_process_stdin(
        &mut self,
        silent: bool,
        delimiter: char,
        char_limit: Option<usize>,
        exact_char_limit: bool,
        escape_aware: bool,
        raw: bool,
    ) -> Option<String> {
        if self
            .shell_state
            .env_vars
            .get(INHERIT_PROCESS_STDIN)
            .map(String::as_str)
            != Some("1")
        {
            return None;
        }
        // rubash#1250: an interrupt already consumed for this `read`
        // ends every transport instantly (no re-blocking).
        if self.read_interrupted_signal.is_some() {
            return None;
        }
        if char_limit == Some(0) {
            return Some(String::new());
        }

        // GNU builtins/read.def reads fd 0 through zread — one raw syscall
        // per byte. io::stdin() owns a process-wide BufReader that prefetches
        // far past the delimiter, so a sibling process sharing this stdin's
        // file offset (async `{ read; } &` under a redirected compound —
        // redir.tests) would inherit an already-drained descriptor. Read the
        // raw OS handle byte-wise so only the consumed bytes move the offset.
        let stdin_handle = crate::fd::process_std_handle(0);
        // read.def:570-590: a -n/-d read from a tty runs in one-char mode —
        // a console in cooked line mode holds every keystroke until Enter —
        // while a plain newline-terminated read stays canonical and -s only
        // silences the echo (read.def:603-621).
        //
        // rubash#806: a deadline on a CONSOLE also takes the one-char path —
        // see read_helpers::read_stdin_until for the cooked-ahead analysis
        // (the first cooked ReadFile(1) swallowed the whole typed line into
        // conhost's pending read state, the raw-queue gate then timed out
        // with a one-byte record and the rest of the line orphaned into the
        // next reader).
        let onechar = if char_limit.is_some()
            || delimiter != '\n'
            || (self.read_deadline.is_some() && crate::fd::is_console_handle(stdin_handle))
        {
            crate::fd::enter_console_onechar_mode(stdin_handle)
        } else if silent {
            crate::fd::enter_console_noecho_mode(stdin_handle)
        } else {
            None
        };
        let manual_echo = onechar.is_some() && !silent;
        // niubash#684: canonical-console VEOF translation state for the
        // byte loop below (see read_helpers::stdin_veof_armed).
        let veof_armed = super::read_helpers::stdin_veof_armed(stdin_handle, onechar.is_some());
        let mut output = String::new();
        let mut decoder = StdinCharDecoder::new();
        let mut units = 0usize;
        // GNU read.def escape state for the -n/-N budget (see the counting
        // below): true when the previous unit was an unquoted backslash.
        let _escaped = false;
        let mut eof = false;
        let mut delimiter_found = false;
        // rubash#1300: an escaped unit is never the delimiter.
        let mut escaped = false;
        loop {
            if !decoder.has_queued() {
                if self.read_wait_timed_out(stdin_handle) {
                    // rubash#1250: timeout breaks with the partial
                    // record; an interrupt abandons the read outright
                    // (no assignment, status 128+SIGINT upstream).
                    if self.read_interrupted_signal.is_some() {
                        return None;
                    }
                    break;
                }
                // rubash#3401 (face 2): the blocking byte read below had
                // no observe point at all — a termsig delivered while
                // `read` waits on a held-open pipe sat in the mailbox
                // until the pipe closed. Gate EVERY blocking read on
                // sliced readability (GNU read.def:766 CHECK_TERMSIG
                // after every read attempt): each 50ms slice polls the
                // SIGINT abort first (existing path, consumed, never a
                // death) and then the termsig drain, which abandons the
                // read on a death verdict. The gate is no longer confined
                // to the interactive SIGINT guard: a non-interactive
                // script's `read` blocks the same way. A readable fd
                // (data or EOF) breaks at once, so the record shape is
                // unchanged — poll() on a canonical tty reports readable
                // only when a complete line is buffered, and a regular
                // file / data-ready pipe is readable immediately.
                if self.read_deadline.is_none() {
                    loop {
                        if self.take_read_sigint_abort() {
                            return None;
                        }
                        // rubash#2810: cooperative cancel abandons the
                        // byte read; the boundary poll raises the
                        // dedicated unwind after.
                        if self.host_cancel_requested() {
                            return None;
                        }
                        #[cfg(unix)]
                        if self.read_termsig_abort() {
                            return None;
                        }
                        if crate::fd::wait_readable(
                            stdin_handle,
                            std::time::Duration::from_millis(50),
                        ) != crate::fd::ReadWait::Timeout
                        {
                            break;
                        }
                    }
                }
                let buf = crate::fd::read_some(stdin_handle, 1).ok()?;
                if buf.is_empty() {
                    eof = true;
                    break;
                }
                // niubash#684: canonical-console VEOF — the shared
                // verdict (read_helpers::veof_verdict, gated by
                // read_helpers::stdin_veof_armed). At an empty record
                // the 0x04 marker IS the EOF (and the verdict
                // recording below treats it exactly like the
                // zero-length read); mid-record it flushes the
                // buffered prefix — already delivered byte-wise — so
                // it is dropped and the record continues.
                if veof_armed {
                    match super::read_helpers::veof_verdict(buf[0], output.is_empty()) {
                        super::read_helpers::VeofVerdict::Eof => {
                            eof = true;
                            break;
                        }
                        super::read_helpers::VeofVerdict::Flush => continue,
                        super::read_helpers::VeofVerdict::Data => {}
                    }
                }
                decoder.queue_byte(buf[0]);
            }
            let Some(mut unit) = decoder.next_unit() else {
                continue;
            };
            // shtty.c:115 tt_setonechar forces ICRNL for one-char tty reads —
            // see read_helpers::read_stdin_until. ConPTY delivers VK_RETURN
            // as a CR record in every mode; the translation keeps a deadline
            // line read completing on the typed CR. "Pipe/file reads keep
            // raw CRs" holds only at this gate: on Windows
            // `trim_read_input_literal`'s wave-2 pop still strips a record's
            // trailing CR afterwards (CRLF pipes are not byte-GNU end to
            // end) — see the trim layer's NOTE; cr-816 NIT-2.
            if onechar.is_some() && delimiter == '\n' && matches!(unit, StdinUnit::Char('\r')) {
                unit = StdinUnit::Char('\n');
            }
            if manual_echo {
                echo_stdin_unit(&onechar, &unit);
            }
            if !exact_char_limit
                && !escaped
                && !(escape_aware && matches!(unit, StdinUnit::Char('\\')))
                && stdin_unit_is_delimiter(&unit, delimiter, self.read_delim_word_byte)
            {
                delimiter_found = true;
                break;
            }
            let unit_char = match &unit {
                StdinUnit::Char(ch) => Some(*ch),
                StdinUnit::RawByte { .. } => None,
            };
            match unit {
                StdinUnit::Char(ch) => output.push(ch),
                StdinUnit::RawByte { text } => output.push_str(&text),
            }
            // GNU builtins/read.def processes backslash escapes inline
            // while counting: an escape pair appends ONE character (the
            // -n/-N budget is spent on stored characters) and a
            // backslash-newline continuation appends none (rubash#1328).
            // -r disables escape processing entirely.
            if escaped {
                if unit_char != Some('\n') {
                    units += 1;
                }
                escaped = false;
            } else if !raw && unit_char == Some('\\') {
                escaped = true;
            } else {
                units += 1;
            }
            if char_limit.is_some_and(|limit| units >= limit) {
                break;
            }
        }
        if eof {
            decoder.flush(&mut output);
        }
        // read.def:731-738: a record that is just the delimiter (`printf
        // '\n' | read v` — GNU rc 0, v empty) is a SERVED record, not EOF.
        // Only EOF with nothing consumed yields None here (read.def:762-768
        // break with eof=1); conflating the two made the empty line fail the
        // builtin and swallow the following record (niubash#275).
        if output.is_empty() && !delimiter_found {
            // niubash#684: a genuine EOF (the raw read returned empty)
            // with nothing served is the builtin's verdict, recorded so
            // the caller's fallback cascade does not re-block on a
            // second transport — GNU reads ONE descriptor and zread's
            // EOF ends the builtin (read.def:767, :949). Timeout and
            // interrupt breaks reach here with `eof` clear and leave
            // the flag untouched; those verdicts have their own arms.
            if eof {
                self.read_process_stdin_eof = true;
            }
            return None;
        }
        // read.def:949 eof: the handle closed before the delimiter.
        // Served-record invariant: only a returned record may set the eof
        // flag — a None-returning probe must leave it untouched so a later
        // fallback path's record is not poisoned with a bogus EOF status.
        self.read_eof_no_delimiter = eof;

        Some(trim_read_input(
            output,
            delimiter,
            self.read_delim_word_byte,
            char_limit,
            exact_char_limit,
            escape_aware,
            raw,
        ))
    }

    pub(in crate::executor) fn read_inherited_process_stdin_to_string(&self) -> Option<String> {
        if self
            .shell_state
            .env_vars
            .get(INHERIT_PROCESS_STDIN)
            .map(String::as_str)
            != Some("1")
        {
            return None;
        }
        // A captured pipeline-stage stdin IS the command's fd 0, empty or
        // not: execute_cmd.c execute_pipeline dup2s the pipe over fd 0 for
        // every element after the first (execute_cmd.c:2702+), so an empty
        // buffer is the drained pipe — EOF for this command — never an
        // invitation to read the shell's own stdin. The fallback below
        // guards the child-shell case (`printf x | rubash -c 'cat'`, where
        // fd 0 is genuinely the inherited process stdin); inside an
        // in-process pipeline stage (execute_pipeline_stage arms
        // FUNCTION_STDIN for every stage) it would consume input GNU leaves
        // for the shell's own reader — under an interactive driver it
        // drained the session's pending input lines, and on a live console
        // it blocked forever (rubash#436). external_finish's
        // function-stdin arm already removes INHERIT_PROCESS_STDIN for the
        // function-call shape (external_finish.rs function_call_stdin);
        // the pipeline-stage arm keeps the flag armed, so the armed-buffer
        // check here is the boundary.
        if self.shell_state.env_vars.contains_key(FUNCTION_STDIN) {
            return None;
        }

        let mut stdin = io::stdin().lock();
        let mut output = String::new();
        stdin.read_to_string(&mut output).ok()?;
        if output.is_empty() {
            return None;
        }
        // rubash#4172: a live console stdin is served through the
        // canonical line discipline, like the streaming foreground
        // readers (#4149) — GNU hands every tty consumer the kernel-
        // disciplined stream (VEOF verdicts + ICRNL), so the drained
        // text gets the same verdicts computed over it via the
        // whole-buffer form. This consumer's model is drain-first,
        // so a line-start VEOF truncates the served text at the
        // verdict but cannot stop the drain or leave the tail
        // unread; a transform that empties the text still serves
        // Some("") — the consumer was served an instant EOF (GNU sed
        // prints nothing and exits 0; GNU mapfile yields an empty
        // array), where None would re-enter the fallback cascade.
        // Unarmed sources (pipes, files, Unix ttys) keep the raw
        // drain byte-for-byte.
        if self.console_line_discipline_armed() {
            output = super::read_helpers::ConsoleLineDiscipline::disciplined_text(&output);
        }
        Some(output)
    }
}
