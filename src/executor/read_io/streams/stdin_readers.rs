use super::super::*;

impl Executor {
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
                        super::super::timed_input::TimedVerdict::Timeout { .. }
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
                    if let super::super::timed_input::TimedVerdict::Timeout { available_end } =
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
                if let super::super::timed_input::TimedVerdict::Timeout { available_end } =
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
        let veof_armed =
            super::super::read_helpers::stdin_veof_armed(stdin_handle, onechar.is_some());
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
                let buf = match crate::fd::read_some(stdin_handle, 1) {
                    Ok(buf) => buf,
                    Err(error) => {
                        self.record_stdin_read_error(error);
                        return None;
                    }
                };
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
                    match super::super::read_helpers::veof_verdict(buf[0], output.is_empty()) {
                        super::super::read_helpers::VeofVerdict::Eof => {
                            eof = true;
                            break;
                        }
                        super::super::read_helpers::VeofVerdict::Flush => continue,
                        super::super::read_helpers::VeofVerdict::Data => {}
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
            output = super::super::read_helpers::ConsoleLineDiscipline::disciplined_text(&output);
        }
        Some(output)
    }
}
