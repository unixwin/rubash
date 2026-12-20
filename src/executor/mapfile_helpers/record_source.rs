use super::*;

/// Record stream for the callback form of mapfile (rubash#1586).
pub(in crate::executor) enum MapfileRecordSource {
    /// Already-materialized input as a shared raw-byte stream: the
    /// driver extracts records from the same (data, offset) cell a
    /// callback's reads of the input descriptor serve, so the two
    /// consumers share ONE cursor exactly like GNU's single fd
    /// (builtins/mapfile.def:195-197 zsyncfd before run_callback;
    /// lib/sh/zread.c:294 — rubash#3660). Records are extracted in
    /// the raw-byte domain with the same scan split_mapfile_input's
    /// general path performs over the decoded bytes, so the values
    /// are identical to the pre-split form this replaces.
    Values {
        stream: Rc<RefCell<crate::executor::fd_table::TextInput>>,
        /// For an fd-0 text source consumed with callbacks: the
        /// stream is ALSO staged as the FUNCTION_STDIN mirror, the
        /// store every nested command's stdin is carved from (with
        /// the consumption folded back at function exit,
        /// function_calls.rs) — the driver extracts from the byte
        /// copy and the share protocol translates the cursor between
        /// the two domains at each callback boundary (rubash#3660).
        mirror: Option<MapfileMirrorSync>,
    },
    /// Incremental pull in the raw-byte domain.
    Pull(MapfileRecordPuller),
}

/// The staged-mirror half of an fd-0 Values source (rubash#3660):
/// the input text as staged in FUNCTION_STDIN, the byte→text offset
/// map between the driver's decoded-byte cursor and the mirror's
/// text cursor, and the mirror pair the staging displaced (restored
/// when the driver finishes).
pub(in crate::executor) struct MapfileMirrorSync {
    text: String,
    byte_to_text: Vec<usize>,
    saved_stdin: Option<String>,
    saved_offset: Option<String>,
    /// The fd-0 entry the staging displaced (restored at unstage):
    /// the staged mirror IS fd 0's binding for the driver's duration
    /// (the bind_command_fd0_input mirror branch's discipline,
    /// rubash#2170) — an ambient endpoint left in place would govern
    /// the callback's readers instead of the mapfile stream.
    saved_fd0_entry: Option<crate::executor::fd_table::FdEntry>,
}

impl MapfileRecordSource {
    pub(super) fn values(input: String) -> Self {
        MapfileRecordSource::Values {
            stream: Rc::new(RefCell::new(
                crate::executor::fd_table::TextInput::from_data(
                    crate::executor::substitution_metadata::shell_text_to_raw_bytes(&input),
                ),
            )),
            mirror: None,
        }
    }

    /// A record stream over an already-shared text endpoint cell
    /// (a `-u` descriptor's materialized stream): extraction advances
    /// the endpoint's own cursor, so a callback reading that
    /// descriptor serves the same stream (rubash#3660).
    pub(super) fn values_shared(stream: Rc<RefCell<crate::executor::fd_table::TextInput>>) -> Self {
        MapfileRecordSource::Values {
            stream,
            mirror: None,
        }
    }

    /// An fd-0 text source for the callback driver: stage the input
    /// as the FUNCTION_STDIN mirror (saving the displaced pair for
    /// unstage_mirror) so a callback's reads are carved from — and
    /// folded back into — the one cursor the driver itself consumes,
    /// the same discipline loop input follows (rubash#3660). When
    /// the carrier round-trip is not exact for this text, the offset
    /// map could lie, so fall back to the unstaged stream.
    pub(super) fn values_mirrored(input: String, executor: &mut Executor) -> Self {
        let decoded = crate::executor::substitution_metadata::shell_text_to_raw_bytes(&input);
        if crate::executor::substitution_metadata::bytes_to_shell_text(&decoded) != input {
            return Self::values(input);
        }
        // The encode is byte-local, so prefix lengths accumulate:
        // byte_to_text[b] is the staged-text length of the first b
        // decoded bytes.
        let mut byte_to_text = Vec::with_capacity(decoded.len() + 1);
        let mut text_len = 0usize;
        byte_to_text.push(0);
        for byte in &decoded {
            text_len += crate::executor::substitution_metadata::bytes_to_shell_text(
                std::slice::from_ref(byte),
            )
            .len();
            byte_to_text.push(text_len);
        }
        let saved_stdin = executor
            .shell_state
            .env_vars
            .insert(FUNCTION_STDIN.to_string(), input.clone());
        let saved_offset = executor
            .shell_state
            .env_vars
            .insert(FUNCTION_STDIN_OFFSET.to_string(), "0".to_string());
        let saved_fd0_entry = executor.fd_table.entries.remove(&0);
        MapfileRecordSource::Values {
            stream: Rc::new(RefCell::new(
                crate::executor::fd_table::TextInput::from_data(decoded),
            )),
            mirror: Some(MapfileMirrorSync {
                text: input,
                byte_to_text,
                saved_stdin,
                saved_offset,
                saved_fd0_entry,
            }),
        }
    }

    /// Restore the FUNCTION_STDIN pair values_mirrored displaced.
    /// Called on every exit of the callback driver once a source
    /// exists; a no-op for unstaged sources.
    pub(super) fn unstage_mirror(&mut self, executor: &mut Executor) {
        if let MapfileRecordSource::Values {
            mirror: Some(sync), ..
        } = self
        {
            match &sync.saved_stdin {
                Some(value) => {
                    executor
                        .shell_state
                        .env_vars
                        .insert(FUNCTION_STDIN.to_string(), value.clone());
                }
                None => {
                    executor.shell_state.env_vars.remove(FUNCTION_STDIN);
                }
            }
            match &sync.saved_offset {
                Some(value) => {
                    executor
                        .shell_state
                        .env_vars
                        .insert(FUNCTION_STDIN_OFFSET.to_string(), value.clone());
                }
                None => {
                    executor.shell_state.env_vars.remove(FUNCTION_STDIN_OFFSET);
                }
            }
            match &sync.saved_fd0_entry {
                Some(entry) => {
                    executor.fd_table.entries.insert(0, entry.clone());
                }
                None => {
                    executor.fd_table.entries.remove(&0);
                }
            }
        }
    }

    /// Incremental pull over the staged FUNCTION_STDIN mirror
    /// (rubash#2779). `origin` is the FUNCTION_STDIN_OFFSET the mirror
    /// was read at; `taken` counts consumed bytes, so the publish
    /// target is `origin + taken` — idempotent across repeated syncs.
    pub(super) fn staged(text: String, origin: u64) -> Self {
        MapfileRecordSource::Pull(MapfileRecordPuller {
            source: MapfilePullSource::StagedText {
                bytes: text.into_bytes(),
                pos: 0,
                origin,
            },
            buffer: Vec::new(),
            eof: false,
            taken: 0,
            rewind: None,
            next_fill_offset: 0,
            home_endpoint: None,
        })
    }

    /// Absolute FUNCTION_STDIN_OFFSET a staged-text pull consumed to,
    /// or None for every other source kind.
    pub(in crate::executor) fn staged_target_offset(&self) -> Option<u64> {
        match self {
            MapfileRecordSource::Pull(puller) => match &puller.source {
                MapfilePullSource::StagedText { origin, .. } => Some(origin + puller.taken),
                _ => None,
            },
            _ => None,
        }
    }

    pub(super) fn from_endpoint(endpoint: &FdReadEndpoint) -> Option<Self> {
        match endpoint {
            FdReadEndpoint::File(file) => {
                let handle = file.handle;
                let disk = crate::fd::is_disk_file(handle);
                let rewind = if disk {
                    crate::fd::file_position(handle).ok()
                } else {
                    None
                };
                Some(MapfileRecordSource::Pull(MapfileRecordPuller {
                    source: MapfilePullSource::Handle {
                        handle,
                        chunked: disk,
                    },
                    buffer: Vec::new(),
                    eof: false,
                    taken: 0,
                    rewind,
                    next_fill_offset: 0,
                    home_endpoint: Some(endpoint.clone()),
                }))
            }
            FdReadEndpoint::CoprocStdout { fd: file, .. } => {
                Some(MapfileRecordSource::Pull(MapfileRecordPuller {
                    source: MapfilePullSource::Handle {
                        handle: file.handle,
                        chunked: false,
                    },
                    buffer: Vec::new(),
                    eof: false,
                    taken: 0,
                    rewind: None,
                    next_fill_offset: 0,
                    home_endpoint: Some(endpoint.clone()),
                }))
            }
            FdReadEndpoint::Text(_) | FdReadEndpoint::ProcessSubstitution(_) => {
                // Fully materialized already; drain is handled by the
                // caller through FdTable::read_all_bytes (needs &mut).
                None
            }
            FdReadEndpoint::InheritedProcessStdin => {
                Some(MapfileRecordSource::Pull(MapfileRecordPuller {
                    source: MapfilePullSource::InheritedStdin,
                    buffer: Vec::new(),
                    eof: false,
                    taken: 0,
                    rewind: None,
                    next_fill_offset: 0,
                    home_endpoint: Some(endpoint.clone()),
                }))
            }
            // rubash#1937: a directory endpoint has no record
            // source; the read face itself reports EISDIR.
            FdReadEndpoint::Directory => None,
        }
    }

    pub(in crate::executor) fn next_record(
        &mut self,
        delimiter: u8,
        trim_newline: bool,
    ) -> Option<String> {
        match self {
            MapfileRecordSource::Values { stream, .. } => {
                // The puller's scan over the shared stream: one
                // record from the cursor, delimiter consumed, the
                // cursor left just past it — the same segmentation
                // split_mapfile_input performs (its trailing partial
                // segment is the cursor-to-EOF record here).
                let (record, next_offset) = {
                    let stream = stream.borrow();
                    let data = stream.data();
                    let start = stream.offset();
                    if start >= data.len() {
                        return None;
                    }
                    let rest = &data[start..];
                    match rest.iter().position(|byte| *byte == delimiter) {
                        Some(pos) => {
                            let mut raw = rest[..=pos].to_vec();
                            if trim_newline || delimiter == 0 {
                                raw.pop();
                            }
                            (finish_mapfile_record(raw, delimiter), start + pos + 1)
                        }
                        None => (finish_mapfile_record(rest.to_vec(), delimiter), data.len()),
                    }
                };
                stream.borrow_mut().set_offset(next_offset);
                Some(record)
            }
            MapfileRecordSource::Pull(puller) => puller.next_record(delimiter, trim_newline),
        }
    }

    pub(in crate::executor) fn sync_offset(&mut self) {
        if let MapfileRecordSource::Pull(puller) = self {
            puller.sync_offset();
        }
    }

    /// Bind this source's stream to the mapfile input descriptor for
    /// one callback invocation (rubash#3660): GNU runs the callback
    /// in-process with the builtin's own input fd (builtins/
    /// mapfile.def:108-131 run_callback → evalstring), so a callback
    /// `read` consumes the very stream mapfile is pulling records
    /// from, interleaved record by record. Materialized sources bind
    /// their shared (data, offset) cell as the descriptor's text
    /// endpoint; a path-opened file binds a dup of its handle (the
    /// dup shares the open file description, so both readers move
    /// one offset); handle and inherited-stdin sources already
    /// resolve through the descriptor's own endpoint and need no
    /// binding. The caller must pair every call with
    /// end_callback_share, on error paths too.
    pub(super) fn begin_callback_share(
        &mut self,
        executor: &mut Executor,
        input_fd: u32,
    ) -> MapfileCallbackShare {
        match self {
            MapfileRecordSource::Values {
                stream,
                mirror: Some(sync),
            } => {
                // The mirror is the share: point its cursor at the
                // driver's consumed boundary, and the callback's
                // reads carve from there (function_call_stdin) with
                // the consumption folded back at function exit —
                // end_callback_share translates the folded cursor
                // back into the byte domain. No endpoint is bound:
                // an fd-0 text endpoint would make the carve gate
                // decline and snapshot instead (rubash#3660).
                let byte_cursor = stream.borrow().offset();
                let text_cursor = sync
                    .byte_to_text
                    .get(byte_cursor)
                    .copied()
                    .unwrap_or(sync.text.len());
                executor
                    .shell_state
                    .env_vars
                    .insert(FUNCTION_STDIN_OFFSET.to_string(), text_cursor.to_string());
                MapfileCallbackShare::Unbound
            }
            MapfileRecordSource::Values {
                stream,
                mirror: None,
            } => executor
                .bind_mapfile_callback_stream(input_fd, FdReadEndpoint::Text(stream.clone())),
            MapfileRecordSource::Pull(puller) => puller.begin_callback_share(executor, input_fd),
        }
    }

    /// Undo begin_callback_share and fold any bytes the callback
    /// consumed through the shared descriptor back into the puller's
    /// bookkeeping, so the driver's next record continues exactly
    /// where the callback stopped (GNU: one fd, one offset).
    pub(super) fn end_callback_share(
        &mut self,
        executor: &mut Executor,
        input_fd: u32,
        share: MapfileCallbackShare,
    ) {
        if let MapfileCallbackShare::Bound { saved } = share {
            executor.unbind_mapfile_callback_stream(input_fd, saved);
        }
        if let MapfileRecordSource::Values {
            stream,
            mirror: Some(sync),
        } = self
        {
            // Fold the mirror cursor the callback left behind back
            // into the driver's byte cursor (rubash#3660).
            let text_cursor = executor
                .shell_state
                .env_vars
                .get(FUNCTION_STDIN_OFFSET)
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(0)
                .min(sync.text.len());
            let mut end = text_cursor;
            while end > 0 && !sync.text.is_char_boundary(end) {
                end -= 1;
            }
            let byte_cursor =
                crate::executor::substitution_metadata::shell_text_to_raw_bytes(&sync.text[..end])
                    .len();
            stream.borrow_mut().set_offset(byte_cursor);
        }
        if let MapfileRecordSource::Pull(puller) = self {
            puller.resync_after_callback();
            puller.fold_staged_callback_consumption(executor);
        }
    }
}

/// What begin_callback_share installed on the input descriptor, to
/// be restored by end_callback_share (rubash#3660).
pub(in crate::executor) enum MapfileCallbackShare {
    /// Nothing installed: the source already resolves through the
    /// descriptor's own endpoint (handle / inherited-stdin sources).
    Unbound,
    /// An endpoint was installed over the descriptor's saved entry.
    Bound {
        saved: Option<crate::executor::fd_table::FdEntry>,
    },
}

pub(super) enum MapfilePullSource {
    /// fd-table handle: chunked reads for disk files, byte-wise for
    /// pipes (the offset is shared with later readers — byte-wise
    /// reads can never over-consume a pipe, matching zgetline's
    /// unbuffered mode for non-regular files, mapfile.def:160-170).
    Handle {
        handle: crate::fd::HANDLE,
        chunked: bool,
    },
    /// The staged FUNCTION_STDIN mirror: already materialized, so the
    /// fill delivers the unread tail in one chunk and `taken` tracks
    /// the byte boundary the caller folds back into
    /// FUNCTION_STDIN_OFFSET (rubash#2779).
    StagedText {
        bytes: Vec<u8>,
        pos: usize,
        origin: u64,
    },
    /// A plain file opened by path for the `< file` form. The path
    /// is kept so a callback share can bind a dup of the handle into
    /// the fd table (FileFd carries the path for its read face).
    File {
        file: std::fs::File,
        path: std::path::PathBuf,
    },
    /// The process's inherited stdin (byte-wise, like a pipe).
    InheritedStdin,
}

/// Pull-based record reader over raw bytes. `taken` counts the bytes
/// extracted into records so far; for seekable sources `rewind`
/// holds the origin position so sync_offset can move the shared
/// offset back to the consumed boundary — over-read bytes stay
/// valid in `buffer`, and `next_fill_offset` makes the next fill
/// skip the overlap it re-reads.
pub(in crate::executor) struct MapfileRecordPuller {
    pub(super) source: MapfilePullSource,
    pub(super) buffer: Vec<u8>,
    pub(super) eof: bool,
    pub(super) taken: u64,
    pub(super) rewind: Option<u64>,
    pub(super) next_fill_offset: u64,
    /// The fd-table endpoint this puller was built from, when it was
    /// built from one (rubash#3660): a callback share installs it at
    /// the mapfile input descriptor — which is not always the
    /// descriptor the endpoint lives on (an fd-alias redirect target
    /// resolves to the aliased descriptor's endpoint while the
    /// callback reads the builtin's own input fd) — so the callback
    /// and the driver serve the one underlying stream.
    pub(super) home_endpoint: Option<FdReadEndpoint>,
}

impl MapfileRecordPuller {
    fn next_record(&mut self, delimiter: u8, trim_newline: bool) -> Option<String> {
        loop {
            if let Some(pos) = self.buffer.iter().position(|byte| *byte == delimiter) {
                let mut raw: Vec<u8> = self.buffer.drain(..=pos).collect();
                self.taken += raw.len() as u64;
                if trim_newline || delimiter == 0 {
                    raw.pop();
                }
                return Some(finish_mapfile_record(raw, delimiter));
            }
            if self.eof {
                if self.buffer.is_empty() {
                    return None;
                }
                let raw = std::mem::take(&mut self.buffer);
                self.taken += raw.len() as u64;
                return Some(finish_mapfile_record(raw, delimiter));
            }
            self.fill();
        }
    }

    fn fill(&mut self) {
        let chunk = match &mut self.source {
            MapfilePullSource::Handle { handle, chunked } => {
                let size = if *chunked { 8192 } else { 1 };
                match crate::fd::read_some(*handle, size) {
                    Ok(bytes) if !bytes.is_empty() => bytes,
                    _ => {
                        self.eof = true;
                        return;
                    }
                }
            }
            MapfilePullSource::File { file, .. } => {
                let mut buf = [0u8; 8192];
                match std::io::Read::read(file, &mut buf) {
                    Ok(n) if n > 0 => buf[..n].to_vec(),
                    _ => {
                        self.eof = true;
                        return;
                    }
                }
            }
            MapfilePullSource::StagedText { bytes, pos, .. } => {
                if *pos >= bytes.len() {
                    self.eof = true;
                    return;
                }
                let chunk = bytes[*pos..].to_vec();
                *pos = bytes.len();
                chunk
            }
            MapfilePullSource::InheritedStdin => {
                match crate::fd::read_some(crate::fd::process_std_handle(0), 1) {
                    Ok(bytes) if !bytes.is_empty() => bytes,
                    _ => {
                        self.eof = true;
                        return;
                    }
                }
            }
        };
        // After a sync_offset rewind, the head of the next chunk
        // duplicates bytes still held in `buffer`; skip the overlap.
        let logical_end = self.taken + self.buffer.len() as u64;
        let overlap = logical_end.saturating_sub(self.next_fill_offset) as usize;
        self.next_fill_offset += chunk.len() as u64;
        let skip = overlap.min(chunk.len());
        self.buffer.extend_from_slice(&chunk[skip..]);
    }

    /// Move a seekable source's shared offset back to the consumed
    /// boundary (origin + taken). No-op for pipes/stdin, whose reads
    /// never over-consume. The seek is unconditional (zsyncfd,
    /// mapfile.def:195): once a callback may have read through a dup
    /// of the handle, an empty buffer no longer proves the shared
    /// position already sits at the boundary — the last sync may
    /// predate records the buffer alone supplied (rubash#3660).
    fn sync_offset(&mut self) {
        let Some(origin) = self.rewind else {
            return;
        };
        self.seek_source(origin + self.taken);
        self.next_fill_offset = self.taken;
    }

    /// The source's current OS-level position, when it has one.
    fn source_position(&mut self) -> Option<u64> {
        match &mut self.source {
            MapfilePullSource::Handle { handle, .. } => crate::fd::file_position(*handle).ok(),
            MapfilePullSource::File { file, .. } => std::io::Seek::stream_position(file).ok(),
            MapfilePullSource::StagedText { .. } | MapfilePullSource::InheritedStdin => None,
        }
    }

    fn seek_source(&mut self, position: u64) {
        match &mut self.source {
            MapfilePullSource::Handle { handle, .. } => {
                let _ = crate::fd::seek_absolute(*handle, position);
            }
            MapfilePullSource::File { file, .. } => {
                let _ = std::io::Seek::seek(file, std::io::SeekFrom::Start(position));
            }
            MapfilePullSource::InheritedStdin => {}
            MapfilePullSource::StagedText { .. } => {}
        }
    }

    /// Bind this pull source to the input descriptor for one
    /// callback invocation (rubash#3660). A puller built from an
    /// fd-table endpoint rebinds that endpoint (see home_endpoint).
    /// A path-opened file is private to the puller, so bind a dup of
    /// its handle: the dup shares the open file description (one
    /// offset for both readers), and dropping the endpoint at unbind
    /// closes only the dup. Inherited stdin is the process stream —
    /// shared by construction.
    fn begin_callback_share(
        &mut self,
        executor: &mut Executor,
        input_fd: u32,
    ) -> MapfileCallbackShare {
        // A puller built from an fd-table endpoint serves the stream
        // that endpoint names; bind that endpoint at the input
        // descriptor for the callback — the same stream, reached
        // through the descriptor the callback reads (rubash#3660).
        if let Some(endpoint) = &self.home_endpoint {
            return executor.bind_mapfile_callback_stream(input_fd, endpoint.clone());
        }
        match &self.source {
            MapfilePullSource::File { file, path } => match file.try_clone() {
                Ok(dup) => executor.bind_mapfile_callback_stream(
                    input_fd,
                    FdReadEndpoint::File(crate::executor::fd_table::FileFd::from_file(
                        dup,
                        path.clone(),
                    )),
                ),
                Err(_) => MapfileCallbackShare::Unbound,
            },
            // A staged-text puller needs no endpoint bind: the share
            // IS the FUNCTION_STDIN mirror mapfile_source_sync just
            // published `origin + taken` into — the callback's fd-0
            // reads carve that mirror through function_call_stdin
            // (function_calls.rs), and end_callback_share folds the
            // advanced offset back into `taken` (rubash#3660 ×
            // rubash#2779).
            MapfilePullSource::Handle { .. }
            | MapfilePullSource::StagedText { .. }
            | MapfilePullSource::InheritedStdin => MapfileCallbackShare::Unbound,
        }
    }

    /// Fold bytes the callback consumed through the shared
    /// descriptor back into the puller's bookkeeping (rubash#3660).
    /// The descriptor's position beyond the driver's logical cursor
    /// (origin + taken) is what the callback read: those bytes leave
    /// the buffered prefix first, then count as taken, and the
    /// source is re-aligned so the next fill continues exactly
    /// behind them. Unseekable sources never moved a shared offset,
    /// so there is nothing to fold.
    fn resync_after_callback(&mut self) {
        let Some(origin) = self.rewind else {
            return;
        };
        let Some(position) = self.source_position() else {
            return;
        };
        let logical = origin + self.taken;
        if position <= logical {
            return;
        }
        let consumed = position - logical;
        let from_buffer = (consumed as usize).min(self.buffer.len());
        self.buffer.drain(..from_buffer);
        self.taken += consumed;
        self.seek_source(origin + self.taken);
        self.next_fill_offset = self.taken;
    }

    /// Fold the FUNCTION_STDIN_OFFSET advancement a callback left
    /// behind back into a staged-text puller's bookkeeping
    /// (rubash#3660 × rubash#2779). For a StagedText source the share
    /// is the FUNCTION_STDIN mirror itself: mapfile_source_sync
    /// published `origin + taken` before the callback ran, the call's
    /// function_call_stdin carve advanced the offset by however much
    /// the callback read, and those bytes leave the buffered prefix
    /// exactly like a handle's shared-offset advance — one fd, one
    /// cursor (builtins/mapfile.def:195-197 zsyncfd). No-op for every
    /// other source kind.
    fn fold_staged_callback_consumption(&mut self, executor: &Executor) {
        let MapfilePullSource::StagedText { origin, .. } = &self.source else {
            return;
        };
        let published = *origin + self.taken;
        let current = executor
            .shell_state
            .env_vars
            .get(FUNCTION_STDIN_OFFSET)
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(published);
        if current <= published {
            return;
        }
        // The staged fill materialized the whole unread tail, so the
        // consumed prefix always sits at the buffer's head; the min
        // only guards a cursor that somehow ran past it.
        let consumed = (current - published) as usize;
        let drained = consumed.min(self.buffer.len());
        self.buffer.drain(..drained);
        self.taken += drained as u64;
    }
}

/// Raw-byte record to shell text, in the slurp path's domain
/// (split_mapfile_input): NUL bytes truncate the segment unless NUL
/// is itself the delimiter, then bytes convert via the same locale
/// boundary the whole-input path uses.
fn finish_mapfile_record(mut raw: Vec<u8>, delimiter: u8) -> String {
    if delimiter != 0 {
        if let Some(pos) = raw.iter().position(|byte| *byte == 0) {
            raw.truncate(pos);
        }
    }
    bytes_to_shell_text(&raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mapfile_origin_and_count_enforce_gnu_uint_bounds_and_whitespace() {
        let ex = Executor::new();
        let mut err = Vec::new();
        assert_eq!(
            ex.parse_mapfile_usize(
                "mapfile",
                "18446744073709551615",
                "invalid array origin",
                &mut err
            ),
            Err(1)
        );
        assert!(String::from_utf8_lossy(&err).contains("invalid array origin"));

        err.clear();
        assert_eq!(
            ex.parse_mapfile_usize("mapfile", "4294967296", "invalid array origin", &mut err),
            Err(1)
        );

        err.clear();
        assert_eq!(
            ex.parse_mapfile_usize("mapfile", " +2 ", "invalid line count", &mut err),
            Ok(2)
        );
        assert!(err.is_empty());
    }
}
