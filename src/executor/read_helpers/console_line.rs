//! Console line discipline, VEOF handling, and `read_stdin_until`.

use super::*;

/// rubash#1250: poll the pending-signal mailbox for an untrapped
/// SIGINT held by the foreground guard (the caller's `poll_sigint_abort`
/// is the guard's armed state). Consumes the SIGINT, re-queues any
/// other signal for its own boundary handling. Mirrors
/// ForegroundBuiltinSigintGuard::take_sigint_abort for this free
/// function's loops.
fn take_untrapped_sigint() -> bool {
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
        interrupted
    }
    #[cfg(not(unix))]
    false
}

/// niubash#684: true when a 0x04 byte read from fd 0 carries canonical
/// line-discipline VEOF semantics. GNU gets Ctrl-D EOF for free: in
/// canonical mode the kernel line discipline turns the VEOF char into
/// a zero-length read (builtins/read.def's zread, lib/sh/zread.c:99,
/// sees EOF; read.def:767 breaks with eof=1). A Windows console in
/// cooked (line-input) mode has no such discipline — conhost delivers
/// the 0x04 as ordinary line data — so the read transports translate it
/// themselves: at an empty record the byte IS the EOF; mid-record it
/// merely flushes the buffered prefix, which a byte-wise reader has
/// already received, so the byte is dropped and the record continues.
/// Armed only when the handle is a console in line-input mode AND the
/// read did not switch it to one-char mode (read.def:570-590): in
/// one-char mode ICANON is off and 0x04 is data, exactly as GNU sees
/// it. On Unix canonical ttys the kernel consumes VEOF itself, so the
/// translation simply never fires there.
pub(in crate::executor) fn stdin_veof_armed(
    stdin_handle: crate::fd::HANDLE,
    onechar_active: bool,
) -> bool {
    !onechar_active
        && crate::fd::is_console_handle(stdin_handle)
        && crate::fd::console_line_input_mode(stdin_handle)
}

/// The canonical line discipline's verdict for one received byte
/// (rubash#4149): the VEOF byte (0x04, Ctrl-D) at an empty line buffer
/// is the EOF — a zero-length read (lib/sh/zread.c:99 sees EOF;
/// read.def:767 breaks with eof=1); with bytes buffered it flushes
/// exactly those bytes to the reader with no EOF and no newline;
/// every other byte is data. GNU gets all three from the kernel's
/// canonical mode (termios VEOF); a Windows cooked console has no
/// such discipline (see stdin_veof_armed), so the engine's transports
/// apply the verdict themselves — the read transports (#684) and the
/// foreground-child stdin discipline below share this one decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::executor) enum VeofVerdict {
    /// Not the VEOF byte: ordinary data.
    Data,
    /// VEOF with a non-empty buffer: deliver the buffered bytes now,
    /// no EOF, no newline appended.
    Flush,
    /// VEOF at an empty buffer: the read returns 0 (EOF).
    Eof,
}

pub(in crate::executor) fn veof_verdict(byte: u8, buffer_empty: bool) -> VeofVerdict {
    if byte != 0x04 {
        return VeofVerdict::Data;
    }
    if buffer_empty {
        VeofVerdict::Eof
    } else {
        VeofVerdict::Flush
    }
}

/// The canonical line discipline for a foreground child's console
/// stdin, as a byte-stream state machine (rubash#4149). GNU hands a
/// foreground child the tty in canonical mode and the KERNEL applies
/// the discipline: VEOF flush/EOF (see veof_verdict) and ICRNL (a CR,
/// an LF, or a CRLF pair each terminate a line and arrive as one
/// '\n'). A Windows cooked console applies neither — it assembles a
/// line and hands its raw bytes, CRLF and 0x04 included, to whoever
/// reads — so the engine's own stdin transports for foreground
/// consumers (the emulated cat's inherited-stdin readers) run the
/// stream through this machine when stdin_veof_armed holds. Bytes
/// past an EOF verdict are never consumed: feed() reports the
/// verdict and the caller stops reading, leaving the rest of the
/// stream to the next reader exactly as the kernel discipline does.
/// All other bytes — other C0 controls included — are the child's
/// data and pass through untouched (this is a line discipline, not
/// the shell reader's bridge normalization, #434).
pub(in crate::executor) struct ConsoleLineDiscipline {
    line: Vec<u8>,
    pending_cr: bool,
    eof: bool,
}

impl ConsoleLineDiscipline {
    pub(in crate::executor) fn new() -> Self {
        Self {
            line: Vec::new(),
            pending_cr: false,
            eof: false,
        }
    }

    /// Feed one byte; newly deliverable bytes are appended to `out`.
    /// Returns true when the EOF verdict fired — the caller stops
    /// reading at once.
    pub(in crate::executor) fn feed(&mut self, byte: u8, out: &mut Vec<u8>) -> bool {
        if self.eof {
            return true;
        }
        if self.pending_cr {
            self.pending_cr = false;
            // The held CR terminated the buffered line (ICRNL: a CR
            // arrives as NL). A following LF is the CRLF pair's
            // second half and is swallowed; anything else is the
            // next line's first byte and falls through.
            out.append(&mut self.line);
            out.push(b'\n');
            if byte == b'\n' {
                return false;
            }
        }
        match veof_verdict(byte, self.line.is_empty()) {
            VeofVerdict::Eof => {
                self.eof = true;
                true
            }
            VeofVerdict::Flush => {
                out.append(&mut self.line);
                false
            }
            VeofVerdict::Data => match byte {
                b'\r' => {
                    self.pending_cr = true;
                    false
                }
                b'\n' => {
                    out.append(&mut self.line);
                    out.push(b'\n');
                    false
                }
                _ => {
                    self.line.push(byte);
                    false
                }
            },
        }
    }

    /// The source itself reached EOF: flush a buffered partial line
    /// (and a held CR's line ending) into `out`.
    pub(in crate::executor) fn finish(&mut self, out: &mut Vec<u8>) {
        if self.pending_cr {
            self.pending_cr = false;
            out.append(&mut self.line);
            out.push(b'\n');
        } else {
            out.append(&mut self.line);
        }
    }

    /// Whole-buffer form for buffered consumers: the disciplined
    /// bytes, truncated at an EOF verdict (the remainder belongs to
    /// the next reader; a drain-style consumer cannot leave it
    /// unread, which is that consumer's pre-existing model), plus
    /// whether the verdict fired.
    pub(in crate::executor) fn disciplined(input: &[u8]) -> (Vec<u8>, bool) {
        let mut discipline = Self::new();
        let mut out = Vec::new();
        for &byte in input {
            if discipline.feed(byte, &mut out) {
                return (out, true);
            }
        }
        discipline.finish(&mut out);
        (out, false)
    }

    /// Text form of the whole-buffer transform, for the drain-style
    /// inherited-stdin consumer (read_inherited_process_stdin_to_string,
    /// rubash#4172): that consumer drains the console text first and
    /// consumes it whole, so the verdicts are computed over the
    /// drained text — truncated at an EOF verdict, the remainder
    /// dropped (the drain already took it; it cannot be left unread,
    /// which is that consumer's pre-existing model). The transform
    /// only drops or rewrites bytes below 0x80 (the VEOF byte, CR,
    /// LF) and truncates at the VEOF byte itself, so a multi-byte
    /// UTF-8 sequence (all bytes >= 0x80) is never split: valid UTF-8
    /// in, valid UTF-8 out.
    pub(in crate::executor) fn disciplined_text(input: &str) -> String {
        let (bytes, _eof) = Self::disciplined(input.as_bytes());
        // Cannot fail by the invariant above (the transform never
        // splits a multi-byte sequence); fall back to empty rather
        // than lossy replacement bytes, which would invent data.
        String::from_utf8(bytes).unwrap_or_default()
    }
}

// wide flat parameter list mirrors the upstream bash call shape
#[allow(clippy::too_many_arguments)]
pub(in crate::executor) fn read_stdin_until(
    deadline: Option<std::time::Instant>,
    silent: bool,
    delimiter: char,
    word_first_byte: Option<u8>,
    char_limit: Option<usize>,
    exact_char_limit: bool,
    poll_sigint_abort: bool,
    escape_aware: bool,
    raw: bool,
) -> std::io::Result<(usize, String, bool, bool, bool)> {
    if char_limit == Some(0) {
        return Ok((0, String::new(), false, false, false));
    }

    // GNU builtins/read.def reads fd 0 through zread (lib/sh/zread.c) — one
    // raw read syscall per byte, no userspace buffer. std::io::stdin()
    // instead owns a process-wide BufReader whose fill_buf prefetches the
    // whole pipe/file: a child sharing the parent's stdin offset (async
    // `{ read; } &` inside a `done <file` loop — redir.tests) would find the
    // descriptor already at EOF. Read the raw OS handle directly so the
    // shared file offset advances only by what was actually consumed.
    let stdin_handle = crate::fd::process_std_handle(0);
    // read.def:570-590: a -n/-d read from a tty runs in one-char mode and
    // restores the terminal when the builtin exits — a console in cooked
    // line mode would hold every keystroke until Enter, breaking both the
    // -n record shape and the -t deadline. The mode gate:
    // read.def:570-590 switches the tty to one-char mode only for -n/-N
    // counts or a non-newline delimiter; a plain newline-terminated read
    // stays in canonical mode, and -s alone only silences the echo
    // (read.def:603-621 ttfd_noecho).
    //
    // rubash#806: a deadline on a CONSOLE also takes the one-char path.
    // The cooked line discipline and the raw input queue are two different
    // buffers: the first cooked ReadFile(1) pulls the WHOLE typed line into
    // conhost's pending read state (returning only its first byte), so the
    // raw-queue readiness gate then sees an empty queue and burns the whole
    // deadline (`read -t 3 a` + typed `hello` + Enter returned 142 with
    // a=`h`, and the orphaned `ello\r` leaked into the NEXT read). One-char
    // mode keeps every keystroke a raw record the gate can see, so the
    // deadline cuts where GNU's select() would and the line stays atomic.
    // GNU never buffers ahead here either: read.def:736 reads a -n/-d tty
    // byte-wise through zread, and a deadline read gates per byte
    // (read.def:659 check_read_timeout at the top of every iteration).
    let onechar = if char_limit.is_some()
        || delimiter != '\n'
        || (deadline.is_some() && crate::fd::is_console_handle(stdin_handle))
    {
        crate::fd::enter_console_onechar_mode(stdin_handle)
    } else if silent {
        crate::fd::enter_console_noecho_mode(stdin_handle)
    } else {
        None
    };
    // niubash#684: canonical-console VEOF translation state for the byte
    // loop below (see stdin_veof_armed).
    let veof_armed = stdin_veof_armed(stdin_handle, onechar.is_some());
    // Echo ownership follows the mode guard: on a console the onechar mode
    // silenced the driver's echo, so a non-silent read re-emits each
    // consumed unit itself (read.def ttfd_onechar keeps ECHO on).
    let manual_echo = onechar.is_some() && !silent;
    let echo_unit = |unit: &StdinUnit| {
        if let Some(guard) = onechar.as_ref() {
            match unit {
                StdinUnit::Char(ch) => {
                    let mut buf = [0u8; 4];
                    for byte in ch.encode_utf8(&mut buf).as_bytes() {
                        guard.echo_byte(*byte);
                    }
                }
                StdinUnit::RawByte { text } => {
                    for byte in substitution_metadata::shell_text_to_raw_bytes(text) {
                        guard.echo_byte(byte);
                    }
                }
            }
        }
    };
    let mut output = String::new();
    let mut read = 0;
    let mut decoder = StdinCharDecoder::new();
    let mut units = 0usize;
    // GNU read.def escape state for the -n/-N budget (rubash#1328).
    let _escaped = false;
    let mut eof = false;
    let mut timed_out = false;
    let mut interrupted = false;
    // rubash#1300: in a non-raw read an escaped unit is literal data,
    // never the delimiter (read.def zread escape consumption).
    let mut escaped = false;
    loop {
        if !decoder.has_queued() {
            // read.def check_read_timeout (read.def:659) runs at the top of
            // every read-loop iteration: wait out the remaining deadline for
            // the handle to become readable before the blocking read.
            // rubash#1250: the wait runs in slices polling for an
            // untrapped SIGINT, and with no deadline an armed guard
            // gates the blocking read on sliced readability (a canonical
            // tty reports readable only with a complete line buffered,
            // so the record shape is unchanged).
            if let Some(deadline) = deadline {
                let mut ready = false;
                loop {
                    let now = std::time::Instant::now();
                    if now >= deadline {
                        timed_out = true;
                        break;
                    }
                    if poll_sigint_abort && take_untrapped_sigint() {
                        interrupted = true;
                        break;
                    }
                    let slice = (deadline - now).min(std::time::Duration::from_millis(50));
                    if crate::fd::wait_readable(stdin_handle, slice) != crate::fd::ReadWait::Timeout
                    {
                        ready = true;
                        break;
                    }
                }
                if timed_out || interrupted {
                    break;
                }
                let _ = ready;
            } else if poll_sigint_abort && crate::fd::is_console_handle(stdin_handle) {
                loop {
                    if take_untrapped_sigint() {
                        interrupted = true;
                        break;
                    }
                    if crate::fd::wait_readable(stdin_handle, std::time::Duration::from_millis(50))
                        != crate::fd::ReadWait::Timeout
                    {
                        break;
                    }
                }
                if interrupted {
                    break;
                }
            }
            match crate::fd::read_some(stdin_handle, 1)? {
                buf if buf.is_empty() => {
                    eof = true;
                    break;
                }
                buf => {
                    // niubash#684: canonical-console VEOF — the
                    // shared verdict (veof_verdict, gated by
                    // stdin_veof_armed). At an empty record the marker
                    // IS the EOF; do not count it as a read byte (the
                    // callers key EOF-with-nothing-served on the byte
                    // count, exactly like a zread that returned 0).
                    // Mid-record the marker only flushes the buffered
                    // prefix — already delivered byte-wise — so it is
                    // dropped and the record continues.
                    if veof_armed {
                        match veof_verdict(buf[0], output.is_empty()) {
                            VeofVerdict::Eof => {
                                eof = true;
                                break;
                            }
                            VeofVerdict::Flush => continue,
                            VeofVerdict::Data => {}
                        }
                    }
                    read += buf.len();
                    decoder.queue_byte(buf[0]);
                }
            }
        }
        let Some(mut unit) = decoder.next_unit() else {
            continue;
        };
        // shtty.c:115 tt_setonechar: `c_iflag |= ICRNL` — one-char tty reads
        // get CR->NL on input (read.def:570-590 installs this for every -n,
        // -N and -d tty read; the deadline console path above joins it).
        // ConPTY delivers VK_RETURN as a CR record in every console mode, so
        // the translation is what keeps `read -n1` + Enter at the delimiter
        // (zero chars) and a `read -t` line completing on the typed CR
        // instead of hanging for an LF that never comes. Pipe/file reads
        // keep raw CRs HERE (GNU reads them untranslated: input.c never
        // touches a non-tty) — but only at this translation gate: on
        // Windows `trim_read_input_literal`'s wave-2 pop still strips a
        // record's trailing CR afterwards, so a CRLF pipe is NOT byte-GNU
        // end to end (`printf 'x\r\n' | read x; ${#x}` = 5 vs GNU 6) — see
        // the trim layer's NOTE below; pre-existing, cr-816 NIT-2.
        if onechar.is_some() && delimiter == '\n' && matches!(unit, StdinUnit::Char('\r')) {
            unit = StdinUnit::Char('\n');
        }
        if manual_echo {
            echo_unit(&unit);
        }
        // rubash#1300: the escape introducer itself is consumed as an
        // escape, never as the delimiter — with `-d '\\'` a non-raw read
        // can therefore never match (GNU read.def/zread consumes the
        // backslash first), it reads to EOF and fails. rubash#1328: an
        // escaped unit is likewise data, never the delimiter — the check
        // uses the un-gated escape state, so a `\\<newline>` continuation
        // does not end a newline-delimited record either.
        let is_introducer = escape_aware && matches!(unit, StdinUnit::Char('\\'));
        if !exact_char_limit
            && !escaped
            && !is_introducer
            && stdin_unit_is_delimiter(&unit, delimiter, word_first_byte)
        {
            break;
        }
        let unit_char = match &unit {
            StdinUnit::Char(ch) => Some(*ch),
            StdinUnit::RawByte { .. } => None,
        };
        match unit {
            StdinUnit::Char(ch) => {
                output.push(ch);
            }
            StdinUnit::RawByte { text } => {
                output.push_str(&text);
            }
        }
        // Post-escape counting, as in read_inherited_process_stdin
        // (rubash#1328).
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
    // Third element: read.def:949 eof — the handle closed before the
    // delimiter (a char-limit break or timeout is not EOF). Fourth element:
    // read.def:553 — the deadline expired; the caller maps it to
    // 128+SIGALRM while still assigning the partial record. Fifth element
    // (rubash#1250): an untrapped SIGINT aborted the read; the caller
    // assigns NOTHING and returns 128+SIGINT.
    Ok((
        read,
        trim_read_input(
            output,
            delimiter,
            word_first_byte,
            char_limit,
            exact_char_limit,
            escape_aware,
            raw,
        ),
        eof,
        timed_out,
        interrupted,
    ))
}

#[cfg(test)]
mod console_line_discipline_tests {
    use super::{veof_verdict, ConsoleLineDiscipline, VeofVerdict};

    /// Drive the discipline the way the streaming consumers do: feed
    /// byte-wise, stop the moment the EOF verdict fires (unfed bytes
    /// stay with the source), and call finish() only when the source
    /// itself ended without a verdict. Returns (delivered bytes,
    /// eof verdict fired, bytes consumed).
    fn run(input: &[u8]) -> (Vec<u8>, bool, usize) {
        let mut discipline = ConsoleLineDiscipline::new();
        let mut out = Vec::new();
        let mut consumed = 0usize;
        let mut eof = false;
        for &byte in input {
            consumed += 1;
            if discipline.feed(byte, &mut out) {
                eof = true;
                break;
            }
        }
        if !eof {
            discipline.finish(&mut out);
        }
        (out, eof, consumed)
    }

    #[test]
    fn veof_verdict_table() {
        assert_eq!(veof_verdict(0x04, true), VeofVerdict::Eof);
        assert_eq!(veof_verdict(0x04, false), VeofVerdict::Flush);
        assert_eq!(veof_verdict(b'x', true), VeofVerdict::Data);
        assert_eq!(veof_verdict(b'x', false), VeofVerdict::Data);
        assert_eq!(veof_verdict(b'\n', true), VeofVerdict::Data);
    }

    /// rubash#4149, reporter byte table: `abc` + Enter reaches the
    /// child as `abc\n` (4 bytes) under GNU — the CRLF a cooked
    /// console delivers is normalized by the discipline (ICRNL).
    /// Niubash 1.5.1 delivered the raw 5 bytes.
    #[test]
    fn crlf_line_arrives_as_lf() {
        let (out, eof, _) = run(b"abc\r\n");
        assert_eq!(out, b"abc\n");
        assert!(!eof);
    }

    /// rubash#4149 (the p.txt script): a line typed and submitted,
    /// then ^D at an empty buffer + Enter — the ^D is the EOF, it
    /// fires the moment the byte is fed (the rest of that cooked
    /// line is never consumed), and the file keeps only the first
    /// line's 4 disciplined bytes.
    #[test]
    fn empty_buffer_veof_is_eof_and_stops_the_stream() {
        let (out, eof, consumed) = run(b"abc\r\n\x04\r\n");
        assert_eq!(out, b"abc\n");
        assert!(eof);
        assert_eq!(consumed, 6, "only the ^D byte itself is consumed");
    }

    /// rubash#4149 (the q.txt script): three empty lines then ^D —
    /// 3 bytes under GNU (one LF each), not the 6 raw CRLF bytes
    /// 1.5.1 delivered.
    #[test]
    fn blank_lines_then_veof() {
        let (out, eof, consumed) = run(b"\r\n\r\n\r\n\x04\r\n");
        assert_eq!(out, b"\n\n\n");
        assert!(eof);
        assert_eq!(consumed, 7);
    }

    /// rubash#4149 (the r.txt script): `x` + ^D flushes `x` with no
    /// newline and no EOF; the Enter after it completes an empty
    /// line; a second empty line; a final ^D at an empty buffer is
    /// the EOF. GNU total: `x\n\n`.
    #[test]
    fn midline_veof_flushes_without_newline_or_eof() {
        let (out, eof, _) = run(b"x\x04\r\n\r\n\x04\r\n");
        assert_eq!(out, b"x\n\n");
        assert!(eof);
    }

    /// GNU table row `abc` + ^D + ^D: the first ^D flushes `abc`
    /// (child still running), the second, at the now-empty buffer,
    /// is the EOF.
    #[test]
    fn second_veof_after_flush_is_eof() {
        let (out, eof, _) = run(b"abc\x04\x04");
        assert_eq!(out, b"abc");
        assert!(eof);
    }

    /// The original report's cut line: ^D at the head of a line
    /// makes that read the EOF; the text after it on the same typed
    /// line is NOT the child's data — it stays unread for the
    /// shell's next read (here: never fed at all).
    #[test]
    fn veof_at_line_head_leaves_the_tail_unread() {
        let (out, eof, consumed) = run(b"\x04echo hi\r\n");
        assert_eq!(out, b"");
        assert!(eof);
        assert_eq!(consumed, 1);
    }

    /// A lone CR is a line ending too (ICRNL maps CR to NL): `a`,
    /// Enter, `b`, Enter is two lines.
    #[test]
    fn lone_cr_terminates_a_line() {
        let (out, eof, _) = run(b"a\rb\n");
        assert_eq!(out, b"a\nb\n");
        assert!(!eof);
    }

    /// A genuine source EOF flushes a partial line with no newline
    /// appended.
    #[test]
    fn source_eof_flushes_partial_line() {
        let (out, eof, _) = run(b"abc");
        assert_eq!(out, b"abc");
        assert!(!eof);
    }

    /// A genuine source EOF right after a CR still completes that
    /// line (the CR was a line ending, not data).
    #[test]
    fn source_eof_after_cr_completes_the_line() {
        let (out, eof, _) = run(b"abc\r");
        assert_eq!(out, b"abc\n");
        assert!(!eof);
    }

    /// The discipline is not the bridge normalization (#434): other
    /// C0 bytes in a child's input are the child's data.
    #[test]
    fn other_control_bytes_are_data() {
        let (out, eof, _) = run(b"a\x01b\n");
        assert_eq!(out, b"a\x01b\n");
        assert!(!eof);
    }

    /// The buffered form truncates at the EOF verdict: bytes after
    /// it belong to the next reader, never to this consumer.
    #[test]
    fn disciplined_truncates_at_the_verdict() {
        let (out, eof) = ConsoleLineDiscipline::disciplined(b"abc\r\n\x04\r\necho x\r\n");
        assert_eq!(out, b"abc\n");
        assert!(eof);
        let (out, eof) = ConsoleLineDiscipline::disciplined(b"abc\r\n");
        assert_eq!(out, b"abc\n");
        assert!(!eof);
    }

    /// rubash#4172: the drain consumer's text form runs the same
    /// verdicts over the drained text. The byte table mirrors the
    /// streaming table above (the reporter's p/q/r rows on #4149),
    /// at the text layer the drain serves.
    #[test]
    fn disciplined_text_byte_table() {
        let text = ConsoleLineDiscipline::disciplined_text;
        // ICRNL: a CRLF line arrives as one LF-terminated line.
        assert_eq!(text("abc\r\n"), "abc\n");
        // A line-start VEOF truncates the served text at the verdict;
        // the drained tail past it is dropped (a drain cannot leave
        // it unread — the consumer's pre-existing model).
        assert_eq!(text("abc\r\n\x04\r\necho x\r\n"), "abc\n");
        // An immediate VEOF serves empty text: the consumer was
        // served an instant EOF.
        assert_eq!(text("\x04"), "");
        assert_eq!(text("\x04abc\r\n"), "");
        // Mid-line VEOF flushes the buffered bytes, no EOF, no
        // newline; the following lines continue (reporter r row).
        assert_eq!(text("x\x04\r\n\r\n\x04\r\n"), "x\n\n");
        // abc + ^D + ^D: flush, then EOF at the emptied buffer.
        assert_eq!(text("abc\x04\x04"), "abc");
        // Three blank lines then VEOF: one LF each, not raw CRLF.
        assert_eq!(text("\r\n\r\n\r\n\x04\r\n"), "\n\n\n");
        // Source EOF flushes a partial line; a trailing CR still
        // completes its line.
        assert_eq!(text("abc"), "abc");
        assert_eq!(text("abc\r"), "abc\n");
        // A lone CR is a line ending too (ICRNL).
        assert_eq!(text("a\rb\n"), "a\nb\n");
        // Other C0 bytes are the consumer's data, untouched.
        assert_eq!(text("a\x01b\n"), "a\x01b\n");
        // Multi-byte UTF-8 is never split by the transform.
        assert_eq!(text("héllo\r\n"), "héllo\n");
    }
}
