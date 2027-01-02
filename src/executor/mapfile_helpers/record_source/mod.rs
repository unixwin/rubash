use super::*;

mod puller;

pub(super) use puller::MapfilePullSource;
use puller::{finish_mapfile_record, finish_mapfile_record_slice};
pub(in crate::executor) use puller::{MapfileCallbackShare, MapfileRecordPuller};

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

/// Whether `text` spells any byte as a raw-byte marker pair.
fn has_raw_byte_pair(text: &str) -> bool {
    use crate::executor::markers::{
        RAW_BYTE_MARKER_ESCAPE, RAW_BYTE_MARKER_FIRST, RAW_BYTE_MARKER_LAST,
    };
    let mut after_escape = false;
    text.chars().any(|ch| {
        let code = ch as u32;
        let pair = after_escape && (RAW_BYTE_MARKER_FIRST..=RAW_BYTE_MARKER_LAST).contains(&code);
        after_escape = !after_escape && code == RAW_BYTE_MARKER_ESCAPE;
        pair
    })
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
    /// (rubash#2779). `cursor` is the mirror's position `text` was read
    /// from.
    pub(super) fn staged(text: String, cursor: (usize, u64)) -> Self {
        let encoded = has_raw_byte_pair(&text);
        MapfileRecordSource::Pull(MapfileRecordPuller {
            source: MapfilePullSource::StagedText {
                encoded,
                mirror_encoded: encoded,
                text,
                pos: 0,
                published: 0,
                cursor,
            },
            buffer: Vec::new(),
            eof: false,
            taken: 0,
            rewind: None,
            next_fill_offset: 0,
            home_endpoint: None,
        })
    }

    /// Commit what a staged-text pull consumed since the last call to the
    /// mirror's cursor. A no-op for every other source kind.
    pub(in crate::executor) fn publish_staged(&mut self, executor: &mut Executor) {
        let MapfileRecordSource::Pull(puller) = self else {
            return;
        };
        let taken = puller.taken;
        let MapfilePullSource::StagedText {
            mirror_encoded,
            published,
            cursor,
            ..
        } = &mut puller.source
        else {
            return;
        };
        let (offset, rewrites) = executor.stdin_cursor();
        let read = (taken - *published) as usize;
        let plain_end = offset + read;
        let on_boundary = executor
            .shell_state
            .env_vars
            .get(FUNCTION_STDIN)
            .is_some_and(|input| input.is_char_boundary(plain_end));
        if !*mirror_encoded && on_boundary {
            executor
                .shell_state
                .env_vars
                .insert(FUNCTION_STDIN_OFFSET.to_string(), plain_end.to_string());
        } else {
            executor.commit_stdin_bytes(offset, read);
        }
        *published = taken;
        let next_cursor = executor.stdin_cursor();
        *mirror_encoded |= next_cursor.1 != rewrites;
        *cursor = next_cursor;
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

    pub(in crate::executor) fn pull_records(
        &mut self,
        delimiter: u8,
        trim_newline: bool,
        skip: usize,
        limit: usize,
    ) -> Vec<String> {
        match self {
            MapfileRecordSource::Values { stream, .. } => {
                let strip = trim_newline || delimiter == 0;
                let (values, next_offset) = {
                    let stream = stream.borrow();
                    let data = stream.data();
                    let mut cursor = stream.offset();
                    let mut values = Vec::with_capacity(limit.min(65_536));
                    let mut skipped = 0usize;
                    while values.len() < limit && cursor < data.len() {
                        let rest = &data[cursor..];
                        match rest.iter().position(|&b| b == delimiter) {
                            Some(pos) => {
                                let end = cursor + pos;
                                let next = end + 1;
                                if skipped < skip {
                                    skipped += 1;
                                } else {
                                    let rec = if strip {
                                        &data[cursor..end]
                                    } else {
                                        &data[cursor..next]
                                    };
                                    values.push(finish_mapfile_record_slice(rec, delimiter));
                                }
                                cursor = next;
                            }
                            None => {
                                if skipped >= skip {
                                    values.push(finish_mapfile_record_slice(rest, delimiter));
                                }
                                cursor = data.len();
                            }
                        }
                    }
                    (values, cursor)
                };
                stream.borrow_mut().set_offset(next_offset);
                values
            }
            MapfileRecordSource::Pull(puller) => {
                puller.pull_records(delimiter, trim_newline, skip, limit)
            }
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
