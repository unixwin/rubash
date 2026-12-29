use super::*;

impl FdTable {
    pub(crate) fn read_text(
        &mut self,
        fd: u32,
        delimiter: char,
        char_limit: Option<usize>,
        exact: bool,
        escape_aware: bool,
        raw: bool,
    ) -> Option<String> {
        self.read_bytes(fd, delimiter, char_limit, exact, escape_aware, raw)
            .map(|bytes| bytes_to_shell_text(&bytes))
    }

    pub(crate) fn read_bytes(
        &mut self,
        fd: u32,
        delimiter: char,
        char_limit: Option<usize>,
        exact: bool,
        escape_aware: bool,
        raw: bool,
    ) -> Option<Vec<u8>> {
        self.read_error = None;
        let endpoint = self.entries.get(&fd)?.read.as_ref()?.resolve_promoted();
        self.sync_text_handout(fd);
        // rubash#1937: a directory descriptor fails every read with
        // EISDIR (read.def:911) — record the strerror the read
        // builtin's error channel renders, and serve no record.
        if matches!(endpoint, FdReadEndpoint::Directory) {
            self.read_error = Some("Is a directory".to_string());
            return None;
        }
        let coproc_pid = match &endpoint {
            FdReadEndpoint::CoprocStdout { pid, .. } => Some(*pid),
            _ => None,
        };
        let file = match &endpoint {
            FdReadEndpoint::File(file) | FdReadEndpoint::CoprocStdout { fd: file, .. } => {
                Some(file.clone())
            }
            _ => None,
        };
        if let Some(file) = file {
            return self.read_file_bytes(
                file,
                delimiter,
                char_limit,
                exact,
                escape_aware,
                raw,
                coproc_pid,
            );
        }
        let input = match endpoint {
            FdReadEndpoint::Text(input) | FdReadEndpoint::ProcessSubstitution(input) => input,
            _ => return None,
        };
        let mut input = input.borrow_mut();
        // rubash#1141: a materialized stream (process substitution) whose
        // production was timed is judged against the armed read deadline
        // exactly like a real pipe: GNU's consumer blocks in zread
        // (read.def) and the alarm fires at the deadline, so a record
        // whose bytes — or the EOF itself — only "arrive" after the
        // deadline is a timeout (128+SIGALRM at the read builtin), and
        // only the prefix that arrived in time may be served. The
        // schedule is consulted on every read (deadline or not) so the
        // virtual clock keeps accounting untimed consumption.
        let timing = input.timing.clone();
        if input.offset >= input.data.len() {
            if let Some(timing) = &timing {
                let mut timing = timing.borrow_mut();
                if timing.matches_len(input.data.len())
                    && matches!(
                        timing.judge(None, input.offset, self.read_deadline),
                        crate::executor::timed_input::TimedVerdict::Timeout { .. }
                    )
                {
                    self.read_timed_out = true;
                }
            }
            return None;
        }
        if char_limit == Some(0) {
            return Some(Vec::new());
        }
        // One scan of a byte window, returning (consumed, delimiter
        // found, delimiter length, char limit reached, payload length).
        // Runs once on the full remaining slice and, on a timing timeout,
        // once more on the in-time prefix. The scan itself is the shared
        // FdRecordScan replay of the GNU read loop (unit consumption,
        // first-byte delimiter compare, post-escape budget).
        let scan = |slice: &[u8]| -> (usize, bool, usize, bool, usize) {
            let mut scan =
                FdRecordScan::new(delimiter, self.read_delim_word_byte, char_limit, exact, raw);
            let mut consumed = 0;
            let mut delimiter_found = false;
            let mut delimiter_len = 0usize;
            let mut limit_reached = false;
            let mut result_len = 0usize;
            for (index, byte) in slice.iter().copied().enumerate() {
                let seq_end = scan.sequence_ending_at(slice, index + 1);
                consumed = index + 1;
                match scan.on_byte(byte, seq_end) {
                    FdScanAction::Data => {
                        result_len = index + 1;
                    }
                    FdScanAction::DataLimit => {
                        result_len = index + 1;
                        limit_reached = true;
                        break;
                    }
                    FdScanAction::Delimiter { drop } => {
                        result_len = index + 1 - drop;
                        delimiter_found = true;
                        delimiter_len = drop;
                        break;
                    }
                }
            }
            (
                consumed,
                delimiter_found,
                delimiter_len,
                limit_reached,
                result_len,
            )
        };
        let slice = &input.data[input.offset..];
        let (consumed, delimiter_found, _delimiter_len, limit_reached, result_len) = scan(slice);
        // read.def:949 eof rule: the slice ran out without the delimiter
        // (and without a -n/-N limit ending the record). Served-record
        // invariant: only a returned record may set the eof flag (see
        // read_file_bytes).
        if consumed == 0 {
            return None;
        }
        if let Some(timing) = &timing {
            let mut timing = timing.borrow_mut();
            if timing.matches_len(input.data.len()) {
                // A record that runs to the end of the materialized data
                // without delimiter or limit is bounded by the EOF, whose
                // arrival is the production duration.
                let record_end = if delimiter_found || limit_reached {
                    Some(input.offset + consumed)
                } else {
                    None
                };
                if let crate::executor::timed_input::TimedVerdict::Timeout { available_end } =
                    timing.judge(record_end, input.offset, self.read_deadline)
                {
                    let prefix = &input.data[input.offset..available_end];
                    let (p_consumed, _, _, _, p_result_len) = scan(prefix);
                    self.read_timed_out = true;
                    self.read_eof_no_delimiter = false;
                    let result = prefix[..p_result_len].to_vec();
                    input.offset += p_consumed;
                    return Some(result);
                }
            }
        }
        self.read_eof_no_delimiter = !delimiter_found && !limit_reached;
        let result = slice[..result_len].to_vec();
        input.offset += consumed;
        Some(result)
    }

    /// rubash#1141: preset a materialized endpoint's read offset (an
    /// fd-0 binding serving a process-substitution stream starts at the
    /// stream's shared offset, not at 0). No-op for other endpoint
    /// kinds.
    pub(crate) fn set_input_offset(&self, fd: u32, offset: usize) {
        if let Some(FdReadEndpoint::Text(input) | FdReadEndpoint::ProcessSubstitution(input)) =
            self.entries.get(&fd).and_then(|entry| entry.read.as_ref())
        {
            let mut input = input.borrow_mut();
            input.offset = offset.min(input.data.len());
        }
    }

    /// rubash#1141: attach a production schedule to a materialized
    /// Text/ProcessSubstitution endpoint (registered after the endpoint
    /// is opened, e.g. for a process-substitution fd). No-op for other
    /// endpoint kinds.
    pub(crate) fn set_input_timing(
        &mut self,
        fd: u32,
        timing: crate::executor::timed_input::SharedTimedInput,
    ) {
        if let Some(FdReadEndpoint::Text(input) | FdReadEndpoint::ProcessSubstitution(input)) =
            self.entries.get(&fd).and_then(|entry| entry.read.as_ref())
        {
            input.borrow_mut().timing = Some(timing);
        }
    }

    pub(crate) fn read_all_text(&mut self, fd: u32) -> Option<String> {
        self.read_all_bytes(fd)
            .map(|bytes| bytes_to_shell_text(&bytes))
    }

    /// Byte-wise ReadFile loop for handle-backed endpoints. Reads exactly
    /// up to the delimiter / character limit without over-consuming — the
    /// offset is shared across every duplicate of this file object, so
    /// prefetching would steal bytes from sibling slots (GNU zread reads
    /// one byte at a time off unbuffered fds for the same reason).
    // wide flat parameter list mirrors the upstream bash call shape
    #[allow(clippy::too_many_arguments)]
    fn read_file_bytes(
        &mut self,
        file: Rc<FileFd>,
        delimiter: char,
        char_limit: Option<usize>,
        exact: bool,
        escape_aware: bool,
        raw: bool,
        coproc_pid: Option<u32>,
    ) -> Option<Vec<u8>> {
        if char_limit == Some(0) {
            return Some(Vec::new());
        }
        // Seekable disk file without a read deadline: GNU buffers this
        // case (read.def:664-671 keeps unbuffered_read == 0 for non-tty,
        // non-pipe input and read.def:737 zreadc serves from a buffer),
        // then rewinds the descriptor to the consumed boundary at exit
        // (read.def:940 zsyncfd) so the shared offset lands exactly past
        // the record. Chunked reads + explicit rewind reproduce that
        // syscall profile — a 1-byte ReadFile loop would make a
        // while-read over a large file O(bytes) syscalls where GNU is
        // O(bytes/chunk). Deadline reads stay byte-wise (per-byte
        // wait_readable, read.def check_read_timeout).
        let is_disk = match self.read_kind_hint {
            Some((handle, _, disk)) if handle == file.handle => disk,
            _ => crate::fd::is_disk_file(file.handle),
        };
        // GNU general.c:634 fd_ispipe probes SEEK_CUR before buffered
        // input. Disk classification alone does not prove seekability.
        if self.read_deadline.is_none() && is_disk && self.can_rewind_reader(&file) {
            return self.read_file_bytes_buffered(
                file,
                delimiter,
                char_limit,
                exact,
                escape_aware,
                raw,
            );
        }
        let mut result = Vec::new();
        let mut consumed = false;
        let mut delimiter_found = false;
        let mut limit_reached = false;
        let mut source_eof = false;
        // The shared FdRecordScan replay of the GNU read loop (unit
        // consumption, first-byte delimiter compare, post-escape
        // budget), as in read_bytes.
        let mut scan =
            FdRecordScan::new(delimiter, self.read_delim_word_byte, char_limit, exact, raw);
        let is_datagram = file.is_datagram();
        loop {
            let byte = if is_datagram {
                // rubash#4482: pop the overage buffer first (the RefMut is
                // dropped before any recv below re-borrows to extend it).
                let buffered = file.datagram_buf.borrow_mut().pop_front();
                if let Some(buffered) = buffered {
                    buffered
                } else {
                    // read.def check_read_timeout + shtimer_select: each
                    // byte read is bounded by the remaining deadline.
                    if let Some(deadline) = self.read_deadline {
                        let now = std::time::Instant::now();
                        let timed_out = now >= deadline
                            || crate::fd::wait_readable(file.handle, deadline - now)
                                == crate::fd::ReadWait::Timeout;
                        if timed_out {
                            self.read_timed_out = true;
                            break;
                        }
                    }
                    // rubash#4482: receive a full UDP datagram (up to max
                    // payload 65535 bytes) in one recv so Winsock never
                    // fails with WSAEMSGSIZE and POSIX never drops the tail.
                    match crate::fd::read_some(file.handle, 65536) {
                        Ok(buf) if buf.is_empty() => {
                            source_eof = true;
                            break;
                        }
                        Ok(buf) => {
                            let mut iter = buf.into_iter();
                            let Some(first) = iter.next() else {
                                source_eof = true;
                                break;
                            };
                            file.datagram_buf.borrow_mut().extend(iter);
                            first
                        }
                        Err(error) => {
                            // A hard read failure (EISDIR on a directory
                            // descriptor, EIO, ...) is NOT EOF: GNU
                            // read.def:911 reports it (`read: 0: read
                            // error: Is a directory`) and fails the
                            // builtin. Record the first such failure for
                            // the read builtin's None handling
                            // (rubash#1495); bytes already consumed keep
                            // the plain partial-record path.
                            if result.is_empty() && self.read_error.is_none() {
                                self.read_error = Some(crate::posix_errors::message(&error));
                            }
                            break;
                        }
                    }
                }
            } else {
                // read.def check_read_timeout + shtimer_select: each byte read
                // is bounded by the remaining deadline.
                if let Some(deadline) = self.read_deadline {
                    let now = std::time::Instant::now();
                    let timed_out = now >= deadline
                        || crate::fd::wait_readable(file.handle, deadline - now)
                            == crate::fd::ReadWait::Timeout;
                    if timed_out {
                        self.read_timed_out = true;
                        break;
                    }
                }
                match crate::fd::read_some(file.handle, 1) {
                    Ok(buf) if buf.is_empty() => {
                        source_eof = true;
                        break;
                    }
                    Ok(buf) => buf[0],
                    Err(error) => {
                        // A hard read failure (EISDIR on a directory
                        // descriptor, EIO, ...) is NOT EOF: GNU read.def:911
                        // reports it (`read: 0: read error: Is a directory`)
                        // and fails the builtin. Record the first such
                        // failure for the read builtin's None handling
                        // (rubash#1495); bytes already consumed keep the
                        // plain partial-record path.
                        if result.is_empty() && self.read_error.is_none() {
                            self.read_error = Some(crate::posix_errors::message(&error));
                        }
                        break;
                    }
                }
            };
            consumed = true;
            result.push(byte);
            let seq_end = scan.sequence_ending_at(&result, result.len());
            match scan.on_byte(byte, seq_end) {
                FdScanAction::Data => {}
                FdScanAction::DataLimit => {
                    limit_reached = true;
                    break;
                }
                FdScanAction::Delimiter { drop } => {
                    // The delimiter is consumed but not returned.
                    result.truncate(result.len() - drop);
                    delimiter_found = true;
                    break;
                }
            }
        }
        if source_eof {
            if let Some(pid) = coproc_pid {
                self.read_coproc_pipe_eof = Some(pid);
            }
        }
        // EOF with zero bytes read must surface as None — `read` at EOF
        // exits 1, distinct from an empty line (delimiter consumed).
        // read.def:949 eof rule: the stream ended without the delimiter
        // (a -n/-N limit ending the record is not EOF). The flag is a
        // property of the SERVED record only: a reader that yields no
        // record must not leave it set, or a later fallback path's record
        // (e.g. FUNCTION_STDIN after this endpoint was probed empty —
        // `exec 0</dev/null; while read w; done <<EOF`) inherits a bogus
        // EOF status and the loop exits after zero iterations.
        if !consumed {
            return None;
        }
        self.read_eof_no_delimiter = !delimiter_found && !limit_reached && !self.read_timed_out;
        Some(result)
    }

    fn can_rewind_reader(&mut self, file: &Rc<FileFd>) -> bool {
        if self.seekable_reader.ptr_eq(&Rc::downgrade(file)) {
            return true;
        }
        if crate::fd::file_position(file.handle).is_err() {
            return false;
        }
        self.seekable_reader = Rc::downgrade(file);
        true
    }

    /// Chunked record read for seekable disk files (see read_file_bytes):
    /// read 8 KiB chunks, scan for the delimiter / char limit, then seek
    /// the shared handle back to the consumed boundary — zreadc + zsyncfd
    /// parity (read.def:737, :940). Byte accounting matches the byte-wise
    /// loop exactly (the shared FdRecordScan replay: delimiter consumed
    /// but not returned in non-exact mode; the budget counts completed
    /// read_mbchar units).
    fn read_file_bytes_buffered(
        &mut self,
        file: Rc<FileFd>,
        delimiter: char,
        char_limit: Option<usize>,
        exact: bool,
        _escape_aware: bool,
        raw: bool,
    ) -> Option<Vec<u8>> {
        // GNU read.def zsyncfd: read a chunk at the live shared offset, then
        // rewind RELATIVELY over the unconsumed suffix. No origin query is
        // needed and every record is served from bytes read by this call,
        // so the shared offset and the data can never go stale.
        let mut result: Vec<u8> = Vec::new();
        let mut consumed = false;
        let mut delimiter_found = false;
        let mut limit_reached = false;
        let mut rewind: Option<u64> = None;
        // GNU builtins/read.def:834 read_builtin, :1193-1209 read_mbchar:
        // ASCII bytes (0x00..=0x7F) are never UTF-8 continuations; even after
        // a malformed lead byte an ASCII delimiter byte is pushed back for the
        // delimiter test. With -r and no character budget, the first matching
        // ASCII delimiter byte alone decides the boundary.
        let raw_ascii_delim = if raw
            && !exact
            && char_limit.is_none()
            && delimiter.is_ascii()
            && self
                .read_delim_word_byte
                .is_none_or(|byte| byte == delimiter as u8)
        {
            Some(delimiter as u8)
        } else {
            None
        };
        let mut scan = raw_ascii_delim.is_none().then(|| {
            FdRecordScan::new(delimiter, self.read_delim_word_byte, char_limit, exact, raw)
        });
        let mut chunk_buf = [0u8; 4096];
        'chunks: loop {
            // All previous chunks were consumed in full. Only result and
            // scan carry state across reads; keep the prefetched suffix
            // in the current chunk until the shared offset is rewound.
            let got = match crate::fd::read_into(file.handle, &mut chunk_buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(error) => {
                    // rubash#3777: the byte-wise loop records the first
                    // hard read error on an otherwise empty record
                    // (rubash#1495); the buffered loop swallowed it, so
                    // a directory bound to the fd read as silent EOF
                    // instead of `read: 0: read error: Is a directory`
                    // (read.def:911). Bytes already consumed keep the
                    // plain partial-record path, as in the byte-wise arm.
                    if result.is_empty() && self.read_error.is_none() {
                        self.read_error = Some(crate::posix_errors::message(&error));
                    }
                    break;
                }
            };
            let chunk = &chunk_buf[..got];
            if let Some(delim_byte) = raw_ascii_delim {
                consumed = true;
                if let Some(end) = chunk.iter().position(|&b| b == delim_byte) {
                    // GNU lib/sh/zread.c:294 zsyncfd rewinds the unread suffix.
                    rewind = Some((chunk.len() - end - 1) as u64);
                    result.extend_from_slice(&chunk[..end]);
                    delimiter_found = true;
                    break;
                }
                result.extend_from_slice(chunk);
                continue;
            }
            let scan = scan.as_mut().expect("scan initialized for non-fast path");
            for (index, &byte) in chunk.iter().enumerate() {
                consumed = true;
                result.push(byte);
                let seq_end = scan.sequence_ending_at(&result, result.len());
                match scan.on_byte(byte, seq_end) {
                    FdScanAction::Data => {}
                    FdScanAction::DataLimit => {
                        limit_reached = true;
                        rewind = Some((chunk.len() - index - 1) as u64);
                        break 'chunks;
                    }
                    FdScanAction::Delimiter { drop } => {
                        // Delimiter consumed but not returned; everything
                        // after its end position is prefetched data to
                        // rewind over.
                        result.truncate(result.len() - drop);
                        delimiter_found = true;
                        rewind = Some((chunk.len() - index - 1) as u64);
                        break 'chunks;
                    }
                }
            }
        }
        if let Some(back) = rewind.filter(|&back| back > 0) {
            if let Err(error) = crate::fd::seek_back(file.handle, back) {
                self.seekable_reader = std::rc::Weak::new();
                self.read_error = Some(crate::posix_errors::message(&error));
                return None;
            }
        }
        if !consumed {
            return None;
        }
        // read.def:949 eof rule: the stream ended before the delimiter (a
        // -n/-N limit ending the record is not EOF). The byte-wise path
        // (:553) and the in-memory path (:454) both set this; the seekable
        // fast path used to serve the trailing partial record with the flag
        // still clear, so `{ read l; } < f` and `read l <&9` reported
        // success at EOF-without-newline and `while read` ran one extra
        // iteration (niubash#701).
        self.read_eof_no_delimiter = !delimiter_found && !limit_reached && !self.read_timed_out;
        Some(result)
    }

    pub(crate) fn read_all_bytes(&mut self, fd: u32) -> Option<Vec<u8>> {
        let endpoint = self.entries.get(&fd)?.read.as_ref()?.resolve_promoted();
        self.sync_text_handout(fd);
        if let FdReadEndpoint::File(file) | FdReadEndpoint::CoprocStdout { fd: file, .. } = endpoint
        {
            // rubash#4482: serve any buffered datagram overage first, and
            // read datagram sockets in full-datagram chunks (65535-byte max
            // payload) so Winsock never rejects a small recv with
            // WSAEMSGSIZE.
            let mut out: Vec<u8> = file.datagram_buf.borrow_mut().drain(..).collect();
            let chunk_size = if file.is_datagram() { 65536 } else { 8192 };
            loop {
                match crate::fd::read_some(file.handle, chunk_size) {
                    Ok(buf) if buf.is_empty() => break,
                    Ok(buf) => out.extend_from_slice(&buf),
                    Err(error) => {
                        // rubash#2101: a hard read error on an
                        // otherwise empty drain is a fact a caller
                        // may own — the same first-error discipline
                        // read_file_bytes keeps for the read builtin
                        // (rubash#1495). A directory bound to the fd
                        // reads EISDIR; swallowing it made a draining
                        // consumer (the emulated cat) report success
                        // where GNU's reader fails with its own
                        // diagnostic. read_bytes resets the slot at
                        // entry, so recording here cannot leak into an
                        // unrelated later read.
                        if out.is_empty() && self.read_error.is_none() {
                            self.read_error = Some(crate::posix_errors::message(&error));
                        }
                        break;
                    }
                }
            }
            return Some(out);
        }
        let input = match endpoint {
            FdReadEndpoint::Text(input) | FdReadEndpoint::ProcessSubstitution(input) => input,
            _ => return None,
        };
        let mut input = input.borrow_mut();
        let result = input.data.get(input.offset..)?.to_vec();
        input.offset = input.data.len();
        Some(result)
    }

    /// GNU redir.c: a consumer handed this fd's stream through a dup owns
    /// the shared offset — bytes it took are gone for the next reader
    /// (procsub.tests count_lines: five `wc -l < $1` calls see 1,0,0,0,0).
    /// `&self` variant of consume_all_text for the pure-read serving
    /// paths (Text/ProcessSubstitution carry their offset in a RefCell).
    pub(crate) fn drain_input_to_eof(&self, fd: u32) {
        let endpoint = self
            .entries
            .get(&fd)
            .and_then(|entry| entry.read.as_ref().map(FdReadEndpoint::resolve_promoted));
        if let Some(FdReadEndpoint::Text(input) | FdReadEndpoint::ProcessSubstitution(input)) =
            endpoint
        {
            let mut input = input.borrow_mut();
            input.offset = input.data.len();
        }
    }

    /// rubash#4729: record a carrier hand-out on a text endpoint
    /// (see [`Self::sync_text_handout`]). A later hand-out replaces
    /// the record: the superseded carrier's consumption up to that
    /// moment has already been folded in by the snapshot sync that
    /// precedes every materialization.
    pub(crate) fn record_text_handout(&self, fd: u32, carrier: Rc<FileFd>, base: usize) {
        let endpoint = self.entries.get(&fd).and_then(|entry| entry.read.clone());
        if let Some(FdReadEndpoint::Text(input) | FdReadEndpoint::ProcessSubstitution(input)) =
            endpoint
        {
            input.borrow_mut().handout = Some(TextHandout { carrier, base });
        }
    }

    /// rubash#4729: fold a handed-out carrier's real consumption
    /// back into the in-memory cursor before the cursor is
    /// consulted. The carrier a background / procsub / coproc child
    /// was handed is a real file whose kernel position the child's
    /// duplicate shares (GNU's shared open file description), so
    /// the position's advance past the hand-out base is exactly
    /// what the child actually read — no more (a child that never
    /// reads moves nothing; the rubash#4720 item-4 hand-out drain
    /// moved the cursor to EOF regardless, rubash#4729) and no
    /// less (a child that reads to EOF consumes the stream for the
    /// next reader, rubash#4598 item 4). The fold is monotonic:
    /// bytes the parent itself read since hand-out are never
    /// rewound. A carrier observed at its end retires the record,
    /// so its handle is not held past its usefulness.
    pub(crate) fn sync_text_handout(&self, fd: u32) {
        let endpoint = self.entries.get(&fd).and_then(|entry| entry.read.clone());
        let input = match endpoint {
            Some(FdReadEndpoint::Text(input) | FdReadEndpoint::ProcessSubstitution(input)) => input,
            _ => return,
        };
        let mut input = input.borrow_mut();
        let Some(handout) = input.handout.take() else {
            return;
        };
        let carrier_pos = crate::fd::file_position(handout.carrier.handle).unwrap_or(0);
        let candidate = handout
            .base
            .saturating_add(carrier_pos as usize)
            .min(input.data.len());
        if candidate > input.offset {
            input.offset = candidate;
        }
        if candidate < input.data.len() {
            input.handout = Some(handout);
        }
    }

    pub(crate) fn consume_all_text(&mut self, fd: u32) -> Option<usize> {
        let endpoint = self.entries.get(&fd)?.read.as_ref()?.resolve_promoted();
        endpoint.consume_deferred()
    }

    /// Current read offset of a materialized (Text /
    /// ProcessSubstitution) endpoint, without copying its bytes.
    /// Callers that only mirror the cursor (the `read` builtin's
    /// per-record offset write-back, scope restore, existence probes)
    /// must use this rather than [`Self::input_snapshot`]: GNU serves
    /// each record off the shared descriptor cursor in O(record)
    /// (read.def zreadc), so consulting the cursor after a record
    /// must not clone and re-convert the whole stream — doing so made
    /// every `read` on a procsub endpoint cost O(stream), i.e.
    /// `while read; done < <(...)` quadratic in the stream size
    /// (perf-round F6: subst.lad_procsub_read@20000 at 27x GNU).
    pub(crate) fn input_offset(&self, fd: u32) -> Option<usize> {
        self.sync_text_handout(fd);
        let endpoint = self.entries.get(&fd)?.read.as_ref()?.resolve_promoted();
        let input = match endpoint {
            FdReadEndpoint::Text(input) | FdReadEndpoint::ProcessSubstitution(input) => input,
            _ => return None,
        };
        let offset = input.borrow().offset;
        Some(offset)
    }

    pub(crate) fn input_snapshot_bytes(&self, fd: u32) -> Option<(Vec<u8>, usize)> {
        self.sync_text_handout(fd);
        let endpoint = self.entries.get(&fd)?.read.as_ref()?.resolve_promoted();
        let input = match endpoint {
            FdReadEndpoint::Text(input) | FdReadEndpoint::ProcessSubstitution(input) => input,
            _ => return None,
        };
        let input = input.borrow();
        Some((input.data.clone(), input.offset))
    }

    /// rubash#1952: drain a live File read endpoint (a streamed
    /// procsub's pipe, an exec-bound file) from its current offset to
    /// EOF through the shared OS handle — the &self counterpart of
    /// read_all_bytes for expansion-time readers (the comsub
    /// quick-read ladder) that cannot take &mut. The reads advance
    /// the shared offset, exactly like a GNU fork child's reads.
    pub(crate) fn read_file_endpoint_bytes(&self, fd: u32) -> Option<Vec<u8>> {
        let FdReadEndpoint::File(file) = self.read_endpoint(fd)? else {
            return None;
        };
        let mut out = Vec::new();
        loop {
            match crate::fd::read_some(file.handle, 8192) {
                Ok(buf) if buf.is_empty() => break,
                Ok(buf) => out.extend_from_slice(&buf),
                Err(_) => break,
            }
        }
        Some(out)
    }

    pub(crate) fn input_snapshot(&self, fd: u32) -> Option<(String, usize)> {
        self.input_snapshot_bytes(fd)
            .map(|(bytes, offset)| (bytes_to_shell_text(&bytes), offset))
    }

    /// Pull one `\n`-terminated line from a buffered text read endpoint,
    /// advancing the shared offset so the `read` builtin and the script
    /// driver consume the fd sequentially like GNU's buffered fd-0 stream
    /// (input.c bash_input). Returns `None` when the fd is not a buffered
    /// text endpoint, `Some(vec![])` at end of the buffer.
    pub(crate) fn take_buffered_input_line(&self, fd: u32) -> Option<Vec<u8>> {
        self.sync_text_handout(fd);
        let resolved = self
            .entries
            .get(&fd)
            .filter(|entry| !entry.closed)
            .and_then(|entry| entry.read.as_ref().map(FdReadEndpoint::resolve_promoted));
        if let Some(FdReadEndpoint::File(file) | FdReadEndpoint::CoprocStdout { fd: file, .. }) =
            resolved
        {
            let mut line = Vec::new();
            loop {
                match crate::fd::read_some(file.handle, 1) {
                    Ok(buf) if buf.is_empty() => break,
                    Ok(buf) => {
                        line.push(buf[0]);
                        if buf[0] == b'\n' {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
            if line.is_empty() {
                return None;
            }
            return Some(line);
        }
        let input = match self
            .entries
            .get(&fd)
            .filter(|entry| !entry.closed)?
            .read
            .as_ref()?
        {
            FdReadEndpoint::Text(input) | FdReadEndpoint::ProcessSubstitution(input) => {
                input.clone()
            }
            _ => return None,
        };
        let mut input = input.borrow_mut();
        if input.offset >= input.data.len() {
            return Some(Vec::new());
        }
        let rest = &input.data[input.offset..];
        let line_len = rest
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(rest.len(), |position| position + 1);
        let line = rest[..line_len].to_vec();
        input.offset += line_len;
        Some(line)
    }

    pub(crate) fn output_endpoint(&self, fd: u32) -> Option<FdWriteEndpoint> {
        self.entries.get(&fd)?.write.clone()
    }

    /// `materialize_for_child()[fd].read` for one descriptor, without
    /// materializing the rest of the table (rubash#3232: every function
    /// call asked for fd 0 through the whole-table snapshot).
    pub(crate) fn materialize_read_of(&self, fd: u32) -> Option<MaterializedRead> {
        let entry = self.entries.get(&fd).filter(|entry| !entry.closed)?;
        entry.read.as_ref().map(materialize_read)
    }

    #[cfg(test)]
    pub(crate) fn materialize_for_child(&self) -> BTreeMap<u32, MaterializedFd> {
        self.entries
            .iter()
            .filter(|(_, entry)| !entry.closed)
            .map(|(fd, entry)| {
                let read = entry.read.as_ref().map(materialize_read);
                let write = entry.write.as_ref().map(|endpoint| match endpoint {
                    FdWriteEndpoint::Stdout => MaterializedWrite::Stdout,
                    FdWriteEndpoint::Stderr => MaterializedWrite::Stderr,
                    FdWriteEndpoint::File(file) => MaterializedWrite::File(file.path.clone()),
                    FdWriteEndpoint::CoprocStdin { pid, .. } => {
                        MaterializedWrite::CoprocStdin(*pid)
                    }
                    FdWriteEndpoint::ProcessSubstitution { path, command, .. } => {
                        MaterializedWrite::ProcessSubstitution {
                            path: path.clone(),
                            command: command.clone(),
                        }
                    }
                    FdWriteEndpoint::FullDevice => {
                        // rubash#1898: materializing a /dev/full
                        // binding for a child stage hands it an
                        // absorbed sink file — the ENOSPC failure
                        // profile cannot cross this boundary (the
                        // in-shell write faces carry it exactly);
                        // GNU hands the child the real device.
                        let path = std::env::temp_dir().join(format!(
                            "rubash-full-sink-{}-{}",
                            std::process::id(),
                            fd
                        ));
                        let _ = std::fs::File::create(&path);
                        MaterializedWrite::File(path)
                    }
                    FdWriteEndpoint::ProcContentWrite => {
                        // rubash#2042: same boundary as FullDevice —
                        // the child gets an absorbed sink file; the
                        // EINVAL write profile cannot cross into a
                        // child handle (the in-shell write faces
                        // carry it exactly); GNU hands the child the
                        // real procfs entry.
                        let path = std::env::temp_dir().join(format!(
                            "rubash-proc-sink-{}-{}",
                            std::process::id(),
                            fd
                        ));
                        let _ = std::fs::File::create(&path);
                        MaterializedWrite::File(path)
                    }
                    FdWriteEndpoint::PipeChannel(_) => {
                        // rubash#2385: same boundary as FullDevice —
                        // the in-memory queue cannot cross the spawn
                        // boundary, so a child inheriting a
                        // complementary write fd gets an absorbed
                        // sink file; the in-shell write faces append
                        // to the queue exactly. (Kernel-pipe
                        // complementary ends are plain File endpoints
                        // and DO reach children as working
                        // descriptors.) GNU hands the child the real
                        // pipe write end.
                        let path = std::env::temp_dir().join(format!(
                            "rubash-channel-sink-{}-{}",
                            std::process::id(),
                            fd
                        ));
                        let _ = std::fs::File::create(&path);
                        MaterializedWrite::File(path)
                    }
                });
                (*fd, MaterializedFd { read, write })
            })
            .collect()
    }

    /// Bind `fd` to `endpoint`, write-only like `open_output`, for one
    /// builtin, leaving the displaced descriptions open. `return_output`
    /// must follow.
    pub(crate) fn lend_output(&mut self, fd: u32, endpoint: FdWriteEndpoint) -> LentOutput {
        let alias = self.stdout_alias_generation.remove(&fd);
        let dynamic = self.entries.get(&fd).is_some_and(|entry| entry.dynamic);
        let prior = self.entries.insert(
            fd,
            FdEntry {
                read: None,
                write: Some(endpoint),
                closed: false,
                dynamic,
            },
        );
        LentOutput { fd, prior, alias }
    }

    pub(crate) fn return_output(&mut self, lent: LentOutput) {
        let LentOutput { fd, prior, alias } = lent;
        match prior {
            Some(entry) => self.entries.insert(fd, entry),
            None => self.entries.remove(&fd),
        };
        if let Some(generation) = alias {
            self.stdout_alias_generation.insert(fd, generation);
        }
    }
}

fn materialize_read(endpoint: &FdReadEndpoint) -> MaterializedRead {
    let resolved = endpoint.resolve_promoted();
    match &resolved {
        FdReadEndpoint::Text(input) | FdReadEndpoint::ProcessSubstitution(input) => {
            let input = input.borrow();
            MaterializedRead::Bytes(input.data[input.offset..].to_vec())
        }
        FdReadEndpoint::File(file) => MaterializedRead::File(file.path.clone()),
        FdReadEndpoint::InheritedProcessStdin => MaterializedRead::InheritedProcessStdin,
        FdReadEndpoint::CoprocStdout { pid, .. } => MaterializedRead::CoprocStdout(*pid),
        FdReadEndpoint::Directory => {
            // rubash#1937: the snapshot has no directory
            // shape; the rebound fd reads as empty
            // instead of failing EISDIR (cross-boundary
            // residual — the in-shell faces are exact).
            MaterializedRead::Bytes(Vec::new())
        }
    }
}
