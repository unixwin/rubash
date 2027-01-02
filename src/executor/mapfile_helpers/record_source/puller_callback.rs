use super::super::super::*;
use super::{MapfileCallbackShare, MapfilePullSource, MapfileRecordPuller};
use crate::executor::substitution_metadata::shell_text_to_raw_bytes;

impl MapfileRecordPuller {
    /// Bind this pull source to the input descriptor for one
    /// callback invocation (rubash#3660). A puller built from an
    /// fd-table endpoint rebinds that endpoint (see home_endpoint).
    /// A path-opened file is private to the puller, so bind a dup of
    /// its handle: the dup shares the open file description (one
    /// offset for both readers), and dropping the endpoint at unbind
    /// closes only the dup. Inherited stdin is the process stream —
    /// shared by construction.
    pub(in crate::executor::mapfile_helpers::record_source) fn begin_callback_share(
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
    pub(in crate::executor::mapfile_helpers::record_source) fn resync_after_callback(&mut self) {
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
    pub(in crate::executor::mapfile_helpers::record_source) fn fold_staged_callback_consumption(
        &mut self,
        executor: &Executor,
    ) {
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
pub(in crate::executor::mapfile_helpers::record_source) fn finish_mapfile_record_slice(
    raw: &[u8],
    delimiter: u8,
) -> String {
    let slice = if delimiter != 0 {
        match raw.iter().position(|&byte| byte == 0) {
            Some(pos) => &raw[..pos],
            None => raw,
        }
    } else {
        raw
    };
    let plain = !slice
        .iter()
        .any(|&b| crate::lexer::ansi::is_assignment_carrier_byte(u32::from(b)) || b == 0xEE);
    if let Some(text) = plain.then(|| std::str::from_utf8(slice).ok()).flatten() {
        return text.to_string();
    }
    bytes_to_shell_text(slice)
}

pub(in crate::executor::mapfile_helpers::record_source) fn finish_mapfile_record(
    raw: Vec<u8>,
    delimiter: u8,
) -> String {
    finish_mapfile_record_slice(&raw, delimiter)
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
