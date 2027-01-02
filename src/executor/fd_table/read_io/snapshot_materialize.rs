use super::super::*;

impl FdTable {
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
