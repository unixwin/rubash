use super::super::*;

#[path = "puller_callback.rs"]
mod puller_callback;

pub(super) use puller_callback::{finish_mapfile_record, finish_mapfile_record_slice};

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

pub(in crate::executor::mapfile_helpers) enum MapfilePullSource {
    /// fd-table handle: chunked reads for disk files, byte-wise for
    /// pipes (the offset is shared with later readers — byte-wise
    /// reads can never over-consume a pipe, matching zgetline's
    /// unbuffered mode for non-regular files, mapfile.def:160-170).
    Handle {
        handle: crate::fd::HANDLE,
        chunked: bool,
    },
    /// The unread tail of the FUNCTION_STDIN mirror. When it spells raw
    /// bytes as marker pairs (`encoded`) it is decoded to the stream's
    /// bytes as the records ask for them; otherwise it is those bytes
    /// already, marker-range characters included. `published` counts the
    /// bytes already reflected in the mirror's cursor, which
    /// `commit_stdin_bytes` advances by the difference to `taken`.
    /// `cursor` is where that left the mirror (text offset and rewrite
    /// count), so a callback's own reads can be told apart.
    StagedText {
        text: String,
        pos: usize,
        encoded: bool,
        mirror_encoded: bool,
        published: u64,
        cursor: (usize, u64),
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
    pub(in crate::executor::mapfile_helpers) source: MapfilePullSource,
    pub(in crate::executor::mapfile_helpers) buffer: Vec<u8>,
    pub(in crate::executor::mapfile_helpers) eof: bool,
    pub(in crate::executor::mapfile_helpers) taken: u64,
    pub(in crate::executor::mapfile_helpers) rewind: Option<u64>,
    pub(in crate::executor::mapfile_helpers) next_fill_offset: u64,
    /// The fd-table endpoint this puller was built from, when it was
    /// built from one (rubash#3660): a callback share installs it at
    /// the mapfile input descriptor — which is not always the
    /// descriptor the endpoint lives on (an fd-alias redirect target
    /// resolves to the aliased descriptor's endpoint while the
    /// callback reads the builtin's own input fd) — so the callback
    /// and the driver serve the one underlying stream.
    pub(in crate::executor::mapfile_helpers) home_endpoint: Option<FdReadEndpoint>,
}

impl MapfileRecordPuller {
    pub(super) fn next_record(&mut self, delimiter: u8, trim_newline: bool) -> Option<String> {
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

    /// Batch-pull up to `limit` records (after skipping `skip` records) using
    /// a local cursor over `self.buffer`, draining once per chunk instead of
    /// shifting the remaining buffer on every line.
    pub(super) fn pull_records(
        &mut self,
        delimiter: u8,
        trim_newline: bool,
        skip: usize,
        limit: usize,
    ) -> Vec<String> {
        let mut values = Vec::with_capacity(limit.min(65_536));
        let mut skipped = 0usize;
        let strip = trim_newline || delimiter == 0;
        while values.len() < limit {
            let mut cursor = 0usize;
            while values.len() < limit {
                let Some(rel) = self.buffer[cursor..].iter().position(|&b| b == delimiter) else {
                    break;
                };
                let end = cursor + rel;
                let next = end + 1;
                self.taken += (next - cursor) as u64;
                if skipped < skip {
                    skipped += 1;
                } else {
                    let rec = if strip {
                        &self.buffer[cursor..end]
                    } else {
                        &self.buffer[cursor..next]
                    };
                    values.push(finish_mapfile_record_slice(rec, delimiter));
                }
                cursor = next;
            }
            if cursor > 0 {
                self.buffer.drain(..cursor);
            }
            if values.len() >= limit {
                break;
            }
            if self.eof {
                if !self.buffer.is_empty() {
                    self.taken += self.buffer.len() as u64;
                    if skipped >= skip {
                        values.push(finish_mapfile_record_slice(&self.buffer, delimiter));
                    }
                    self.buffer.clear();
                }
                break;
            }
            self.fill();
        }
        values
    }

    pub(super) fn fill(&mut self) {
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
                    Ok(n) if n > 0 => {
                        let logical_end = self.taken + self.buffer.len() as u64;
                        let skip = logical_end
                            .saturating_sub(self.next_fill_offset)
                            .min(n as u64) as usize;
                        self.next_fill_offset += n as u64;
                        self.buffer.extend_from_slice(&buf[skip..n]);
                        return;
                    }
                    _ => {
                        self.eof = true;
                        return;
                    }
                }
            }
            MapfilePullSource::StagedText {
                text,
                pos,
                encoded: false,
                ..
            } => {
                if *pos >= text.len() {
                    self.eof = true;
                    return;
                }
                let chunk = text.as_bytes()[*pos..].to_vec();
                *pos = text.len();
                chunk
            }
            MapfilePullSource::StagedText { text, pos, .. } => {
                let mut chunk = Vec::new();
                while chunk.len() < 4096 {
                    let Some(end) = read_helpers::next_text_unit(text, *pos, &mut chunk) else {
                        break;
                    };
                    *pos = end;
                }
                if chunk.is_empty() {
                    self.eof = true;
                    return;
                }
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
    pub(super) fn sync_offset(&mut self) {
        let Some(origin) = self.rewind else {
            return;
        };
        self.seek_source(origin + self.taken);
        self.next_fill_offset = self.taken;
    }

    /// The source's current OS-level position, when it has one.
    pub(super) fn source_position(&mut self) -> Option<u64> {
        match &mut self.source {
            MapfilePullSource::Handle { handle, .. } => crate::fd::file_position(*handle).ok(),
            MapfilePullSource::File { file, .. } => std::io::Seek::stream_position(file).ok(),
            MapfilePullSource::StagedText { .. } | MapfilePullSource::InheritedStdin => None,
        }
    }

    pub(super) fn seek_source(&mut self, position: u64) {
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
}
