use super::super::*;
use crate::executor::substitution_metadata::shell_text_to_raw_bytes;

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
                    Ok(n) if n > 0 => buf[..n].to_vec(),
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

    /// Bind this pull source to the input descriptor for one
    /// callback invocation (rubash#3660). A puller built from an
    /// fd-table endpoint rebinds that endpoint (see home_endpoint).
    /// A path-opened file is private to the puller, so bind a dup of
    /// its handle: the dup shares the open file description (one
    /// offset for both readers), and dropping the endpoint at unbind
    /// closes only the dup. Inherited stdin is the process stream —
    /// shared by construction.
    pub(super) fn begin_callback_share(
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
    pub(super) fn resync_after_callback(&mut self) {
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

    /// Fold what a callback read from the shared stream back into a
    /// staged-text puller's bookkeeping
    /// (rubash#3660 × rubash#2779). For a StagedText source the share
    /// is the FUNCTION_STDIN mirror itself: mapfile_source_sync
    /// committed `taken` before the callback ran, whatever the callback
    /// read moved that cursor on, and those bytes leave the stream
    /// exactly like a handle's shared-offset advance — one fd, one
    /// cursor (builtins/mapfile.def:195-197 zsyncfd). No-op for every
    /// other source kind.
    pub(super) fn fold_staged_callback_consumption(&mut self, executor: &Executor) {
        let MapfilePullSource::StagedText {
            text,
            encoded,
            mirror_encoded,
            published,
            cursor,
            ..
        } = &self.source
        else {
            return;
        };
        let (offset, rewrites) = executor.stdin_cursor();
        if (offset, rewrites) == *cursor {
            return;
        }
        let Some(input) = executor.shell_state.env_vars.get(FUNCTION_STDIN) else {
            return;
        };
        // In the same buffer the callback's bytes are the ones between
        // the two cursors; in a rewritten one (which spells raw bytes as
        // marker pairs), what is left over says.
        let rewritten = rewrites != cursor.1;
        let stream_len = |part: &str, is_encoded: bool| {
            if is_encoded {
                shell_text_to_raw_bytes(part).len()
            } else {
                part.len()
            }
        };
        let consumed = if rewritten {
            let left = input
                .get(offset..)
                .map_or(0, |part| shell_text_to_raw_bytes(part).len());
            stream_len(text, *encoded).saturating_sub(left + *published as usize)
        } else {
            input
                .get(cursor.0..offset)
                .map_or(0, |part| stream_len(part, *mirror_encoded))
        };
        let mut remaining = consumed;
        while remaining > 0 {
            if self.buffer.is_empty() {
                if self.eof {
                    break;
                }
                self.fill();
                continue;
            }
            let drained = remaining.min(self.buffer.len());
            self.buffer.drain(..drained);
            self.taken += drained as u64;
            remaining -= drained;
        }
        if let MapfilePullSource::StagedText {
            mirror_encoded,
            published,
            cursor: seen,
            ..
        } = &mut self.source
        {
            *mirror_encoded |= rewritten;
            *published = self.taken;
            *seen = (offset, rewrites);
        }
    }
}

/// Raw-byte record to shell text, in the slurp path's domain
/// (split_mapfile_input): NUL bytes truncate the segment unless NUL
/// is itself the delimiter, then bytes convert via the same locale
/// boundary the whole-input path uses.
pub(super) fn finish_mapfile_record(mut raw: Vec<u8>, delimiter: u8) -> String {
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
