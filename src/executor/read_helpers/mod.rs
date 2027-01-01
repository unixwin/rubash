mod console_line;
mod delimiter;
mod split_assign;
mod timing;
pub(in crate::executor) use console_line::{
    read_stdin_until, stdin_veof_armed, veof_verdict, ConsoleLineDiscipline, VeofVerdict,
};
pub(in crate::executor) use delimiter::{
    delimiter_stream_byte, read_delimiter_char, read_delimiter_first_byte,
    read_delimiter_match_len, read_delimiter_needle, read_delimiter_single_form,
};

pub(in crate::executor) use split_assign::{
    split_read_array_words, split_read_array_words_with_backslashes, trim_read_input,
    unescape_read_backslashes,
};
pub(in crate::executor) use timing::{
    format_time_report, note_reaped_child_cpu, print_time, time_command_started,
    TimeCommandMetrics, TimeCommandStart,
};
pub(crate) use timing::{
    pop_times_baseline_if, process_times, push_times_baseline, TimesBaselineGuard,
    TimesBaselineKind,
};

use super::*;
use crate::executor::builtin_diag::Diag;
use std::cell::RefCell;
use std::hash::BuildHasher;

pub(in crate::executor) fn read_char_limit_argument<S>(
    word: Option<&S>,
) -> Result<Option<usize>, String>
where
    S: AsRef<str> + ?Sized,
{
    let Some(word) = word else {
        return Ok(None);
    };
    let value = word.as_ref();
    value
        .parse::<usize>()
        .map(Some)
        .map_err(|_| value.to_string())
}

/// One unit produced by [`StdinCharDecoder`]: either a decoded UTF-8
/// character or a single input byte that is not valid UTF-8, carried as its
/// raw-byte marker text (the `substitution_metadata::bytes_to_shell_text`
/// contract, so executor output paths re-emit the original byte).
pub(in crate::executor) enum StdinUnit {
    Char(char),
    RawByte { text: String },
}

/// Incremental UTF-8 decoder for byte-wise process-stdin reads (the `read`
/// builtin's unbuffered path and the inherited-stdin fallback). Widening
/// each byte with `byte as char` Latin-1-encodes multibyte input and lets a
/// `-n`/`char_limit` break land mid-character; in a multibyte locale this
/// decoder instead reads a lead byte, waits for its continuation bytes,
/// and surfaces undecodable bytes as raw-byte markers, while in a
/// single-byte locale one byte is one unit (rubash#3334: GNU never groups
/// bytes there, read.def:874). `lookahead` holds at most a few bytes that
/// could not join the pending sequence, so at most the bytes of one
/// character are ever consumed ahead of the current unit.
pub(in crate::executor) struct StdinCharDecoder {
    /// Bytes of the in-progress sequence; never holds a completed unit.
    pending: Vec<u8>,
    /// Read-ahead bytes that could not continue `pending`.
    lookahead: std::collections::VecDeque<u8>,
}

impl StdinCharDecoder {
    pub(in crate::executor) fn new() -> Self {
        Self {
            pending: Vec::new(),
            lookahead: std::collections::VecDeque::new(),
        }
    }

    pub(in crate::executor) fn queue_byte(&mut self, byte: u8) {
        self.lookahead.push_back(byte);
    }

    /// True while a queued byte still waits for a sequence decision. Callers
    /// must not `read` more stdin until this returns false, so a
    /// delimiter/limit break leaves at most the in-flight character's bytes
    /// consumed.
    pub(in crate::executor) fn has_queued(&self) -> bool {
        !self.lookahead.is_empty()
    }

    /// Pop the next completed unit, or `None` while the queued bytes
    /// are a valid-but-incomplete UTF-8 prefix awaiting more bytes.
    ///
    /// In a multibyte locale the unit is GNU's read_mbchar consumption
    /// (rubash#3294): a valid character, or an invalid sequence's
    /// whole run — lead byte, continuation bytes, and the byte that
    /// invalidated it — as ONE raw-byte unit, where the historical
    /// decoder surfaced each byte of the run separately and a `-n`
    /// budget therefore stopped inside it. A run whose fate is not
    /// yet decided (a proper prefix of a sequence) still waits for
    /// more bytes. In a single-byte locale there is no grouping at
    /// all: GNU builtins/read.def:874 only calls read_mbchar when
    /// `mb_cur_max > 1`, so with MB_CUR_MAX == 1 every byte is one
    /// unit (`nr++` per byte, read.def:880-886) and `read -n 1` over
    /// `é` (c3 a9) takes just the lead byte (rubash#3334).
    pub(in crate::executor) fn next_unit(&mut self) -> Option<StdinUnit> {
        // At a unit boundary ASCII (including NUL) decodes identically in
        // both locales. Avoid a locale lookup and UTF-8 buffer construction
        // per byte. A pending lead can consume an invalidating ASCII byte
        // as part of its unit (GNU builtins/read.def:874, read_mbchar).
        if self.pending.is_empty() && self.lookahead.front().is_some_and(u8::is_ascii) {
            return self
                .lookahead
                .pop_front()
                .map(|b| StdinUnit::Char(char::from(b)));
        }
        if crate::locale::is_multi_byte() {
            let mut avail = std::mem::take(&mut self.pending);
            avail.extend(self.lookahead.drain(..));
            if avail.is_empty() {
                return None;
            }
            let decided = match std::str::from_utf8(&avail) {
                Ok(text) => text.chars().next().map(|ch| (ch.len_utf8(), Some(ch))),
                Err(error) => {
                    let valid = error.valid_up_to();
                    if valid > 0 {
                        std::str::from_utf8(&avail[..valid])
                            .ok()
                            .and_then(|text| text.chars().next())
                            .map(|ch| (ch.len_utf8(), Some(ch)))
                    } else if error.error_len().is_some() {
                        Some((decoded_unit_len(&avail, 0, true), None))
                    } else {
                        None
                    }
                }
            };
            return match decided {
                None => {
                    self.pending = avail;
                    None
                }
                Some((len, ch)) => {
                    let unit_bytes = avail[..len].to_vec();
                    self.lookahead = avail[len..].iter().copied().collect();
                    Some(match ch {
                        Some(ch) => StdinUnit::Char(ch),
                        None => StdinUnit::RawByte {
                            text: substitution_metadata::bytes_to_shell_text(&unit_bytes),
                        },
                    })
                }
            };
        }
        // rubash#3334: single-byte locale — one byte is one unit
        // (read.def:874-886, see the doc comment above). The historical
        // branch grouped a valid UTF-8 sequence into one Char unit, so
        // `read -n 1` over `é` took both bytes; ASCII bytes stay Char
        // and high bytes ride as raw-byte units, whose marker text
        // re-emits the original byte (and which stdin_unit_is_delimiter
        // compares by first byte, exactly like the Char form).
        let byte = if self.pending.is_empty() {
            self.lookahead.pop_front()?
        } else {
            self.pending.remove(0)
        };
        Some(if byte < 0x80 {
            StdinUnit::Char(byte as char)
        } else {
            Self::raw_byte_unit(byte)
        })
    }

    /// Drain any bytes still pending at end of input (a truncated UTF-8
    /// sequence) into `output` as raw-byte markers.
    pub(in crate::executor) fn flush(&mut self, output: &mut String) {
        while let Some(unit) = self.next_unit() {
            match unit {
                StdinUnit::Char(ch) => output.push(ch),
                StdinUnit::RawByte { text } => output.push_str(&text),
            }
        }
        for byte in self.pending.drain(..).chain(self.lookahead.drain(..)) {
            output.push_str(&substitution_metadata::bytes_to_shell_text(&[byte]));
        }
    }

    fn raw_byte_unit(byte: u8) -> StdinUnit {
        StdinUnit::RawByte {
            text: substitution_metadata::bytes_to_shell_text(&[byte]),
        }
    }
}

/// Whether a record must be served by the byte-domain scan
/// (`scan_text_record_bytes`) because the character-domain walkers
/// cannot see the delimiter byte, or count -n/-N units GNU would not.
/// The verdict is fed one stored char at a time, so a `read` pays for
/// its own record only: the character scan stops at the first char
/// that decides it, and never walks past its own record end.
///
/// Delimiter half: the canonical storage encoder stores a whole valid
/// UTF-8 chunk as ONE literal character, so a delimiter byte joined
/// into a character (0xC3 followed by data byte 0xA9 arrives as 'é')
/// exists in none of the three testable forms (needle / single-byte
/// marker / literal) and every text serve read to EOF, losing the
/// record (rubash#3212). Deliberately narrow so unaffected reads keep
/// the historical walkers exactly: ASCII and newline delimiters never
/// join (their bytes cannot occur inside a multibyte character); in a
/// byte locale it engages only when a literal multibyte character is
/// present (a split or a -n/-N budget cut can then land inside it); in
/// a multibyte locale it engages when a literal character is or
/// contains the delimiter's first byte in a position the character
/// scan would not split at identically — the delimiter character
/// itself counts, because a character split there leaves the
/// character's tail bytes to the NEXT record (GNU consumes only the
/// first byte: builtins/read.def read_builtin compares `(unsigned
/// char)c == delim` before read_mbchar), which only the byte serve can
/// observe. A raw-byte marker pair holding the delimiter byte that
/// comes first settles this half as "no": the historical single-byte
/// form matches it exactly.
///
/// Budget half (rubash#3294/#3785): in a multibyte locale any raw byte
/// can join an invalid sequence whose bytes the walkers count one by
/// one while GNU's read_mbchar consumes the run as one unit; in a
/// single-byte locale the budget counts BYTES, so a literal multibyte
/// character is as many units as its bytes.
pub(in crate::executor) struct ByteDomainGate {
    multi_byte: bool,
    delimiter: char,
    delim_byte: u8,
    delimiter_open: bool,
    budget: bool,
    pending: Option<char>,
    /// Set once some fed char decides for the byte domain.
    pub(in crate::executor) tripped: bool,
}

impl ByteDomainGate {
    /// `None` when no text can need the byte domain (an ASCII delimiter
    /// without a budget), which also skips the locale lookup.
    pub(in crate::executor) fn new(
        delimiter: char,
        word_first_byte: Option<u8>,
        char_limit: Option<usize>,
    ) -> Option<Self> {
        let budget = char_limit.is_some();
        let mut delimiter_open = (delimiter as u32) > 0x7F;
        if !delimiter_open && !budget {
            return None;
        }
        let multi_byte = crate::locale::is_multi_byte();
        if delimiter_open && !multi_byte {
            // Byte locale: only a literal multibyte character can hide
            // the delimiter byte; raw-byte marker pairs are single
            // bytes the historical forms already match.
            delimiter_open = read_delimiter_single_form(delimiter, word_first_byte).is_some();
        }
        let delim_byte =
            word_first_byte.unwrap_or_else(|| delimiter_stream_byte(delimiter, multi_byte));
        Some(Self {
            multi_byte,
            delimiter,
            delim_byte,
            delimiter_open,
            budget,
            pending: None,
            tripped: false,
        })
    }

    /// Feed the next stored char; true once the byte domain must serve.
    pub(in crate::executor) fn feed(&mut self, ch: char) -> bool {
        self.tripped |= self.decides(ch);
        self.tripped
    }

    fn decides(&mut self, ch: char) -> bool {
        if self.budget {
            let counts_differently = if self.multi_byte {
                ch as u32 == RAW_BYTE_MARKER_ESCAPE
            } else {
                (ch as u32) > 0x7F
            };
            if counts_differently {
                return true;
            }
        }
        if !self.delimiter_open {
            return false;
        }
        if !self.multi_byte {
            return (ch as u32) > 0x7F && !crate::executor::markers::is_marker_zone_char(ch);
        }
        let mut buf = [0u8; 4];
        match self.pending.take() {
            Some(escape) if escape as u32 == RAW_BYTE_MARKER_ESCAPE => {
                if (RAW_BYTE_MARKER_FIRST..=RAW_BYTE_MARKER_LAST).contains(&(ch as u32))
                    && (ch as u32 - RAW_BYTE_MARKER_FIRST) as u8 == self.delim_byte
                {
                    self.delimiter_open = false;
                }
                false
            }
            // E400 + c stores the literal character c.
            Some(_) => ch
                .encode_utf8(&mut buf)
                .as_bytes()
                .contains(&self.delim_byte),
            None => {
                if ch as u32 == RAW_BYTE_MARKER_ESCAPE
                    || ch == crate::executor::markers::LITERAL_CHAR_ESCAPE
                {
                    self.pending = Some(ch);
                    return false;
                }
                ch == self.delimiter
                    || ((ch as u32) > 0x7F
                        && ch
                            .encode_utf8(&mut buf)
                            .as_bytes()
                            .contains(&self.delim_byte))
            }
        }
    }
}

/// The delimiter half of [`ByteDomainGate`] over a whole slurped text.
pub(in crate::executor) fn joined_delimiter_scan_applies(
    text: &str,
    delimiter: char,
    word_first_byte: Option<u8>,
) -> bool {
    ByteDomainGate::new(delimiter, word_first_byte, None)
        .is_some_and(|mut gate| text.chars().any(|ch| gate.feed(ch)))
}

/// One unit of the decoded stream under GNU's consumption rules
/// (builtins/read.def + read_mbchar): a byte locale consumes single
/// bytes; a multibyte locale consumes a whole valid character, or the
/// bytes of an invalid sequence up to and including the byte that
/// invalidated it (a truncated tail is consumed as one unit, matching
/// read_mbchar's EOF return). The invalid-sequence length is an
/// approximation of glibc's mbrtowc walk — it can differ by one byte
/// for some invalid shapes, which only moves a -n budget cut inside
/// already-invalid data.
/// Nominal UTF-8 sequence width of a lead byte under glibc's
/// mbrtowc walk: only 0xC2..=0xF4 introduce a multibyte sequence
/// (0xC0/0xC1 are overlong leads and stray continuation bytes are
/// invalid on sight — each is a one-byte unit).
pub(in crate::executor) fn utf8_lead_width(lead: u8) -> usize {
    match lead {
        0xC2..=0xDF => 2,
        0xE0..=0xEF => 3,
        0xF0..=0xF4 => 4,
        _ => 1,
    }
}

fn decoded_unit_len(bytes: &[u8], index: usize, multi_byte: bool) -> usize {
    if !multi_byte {
        return 1;
    }
    let lead = bytes[index];
    if lead <= 0x7F {
        return 1;
    }
    let width = utf8_lead_width(lead);
    if width == 1 {
        return 1;
    }
    let available = bytes.len() - index;
    if available < width {
        return available;
    }
    if std::str::from_utf8(&bytes[index..index + width]).is_ok() {
        return width;
    }
    let mut consumed = 1;
    while consumed < width && (bytes[index + consumed] & 0xC0) == 0x80 {
        consumed += 1;
    }
    if consumed < width {
        consumed += 1;
    }
    consumed
}

/// The product of a byte-domain record scan. The unconsumed remainder
/// is not materialized: [`byte_resume`] locates it in the text.
pub(in crate::executor) struct ByteRecordScan {
    pub record: String,
    pub delimiter_found: bool,
    pub limit_reached: bool,
    /// Decoded bytes consumed in total (record + delimiter, or the
    /// record alone when the budget or the stream end stopped it).
    pub consumed_bytes: usize,
}

/// Decode the transport unit starting at `pos` of `text`, mirroring
/// `decode_raw_byte_markers` exactly: append its bytes to `out` and
/// return the position after it, or None at the end. A literal char is
/// its own UTF-8 bytes, a raw-byte marker pair is one byte, a
/// literal-char escape is the escaped char's bytes, and an escaped
/// literal U+E000 is its own bytes.
pub(in crate::executor) fn next_text_unit(
    text: &str,
    pos: usize,
    out: &mut Vec<u8>,
) -> Option<usize> {
    let mut chars = text.get(pos..)?.chars();
    let ch = chars.next()?;
    let mut end = pos + ch.len_utf8();
    let mut buf = [0u8; 4];
    if ch == crate::executor::markers::LITERAL_CHAR_ESCAPE {
        let literal = chars.next();
        end += literal.map_or(0, char::len_utf8);
        out.extend_from_slice(literal.unwrap_or(ch).encode_utf8(&mut buf).as_bytes());
        return Some(end);
    }
    if ch as u32 == RAW_BYTE_MARKER_ESCAPE {
        if let Some(next) = chars.next() {
            let code = next as u32;
            if (RAW_BYTE_MARKER_FIRST..=RAW_BYTE_MARKER_LAST).contains(&code) {
                out.push((code - RAW_BYTE_MARKER_FIRST) as u8);
                return Some(end + next.len_utf8());
            }
            if code == RAW_BYTE_MARKER_ESCAPE {
                end += next.len_utf8();
            }
        }
    }
    out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
    Some(end)
}

/// Where a byte-domain consumption leaves the cursor in the text.
pub(in crate::executor) enum ByteResume {
    /// On a transport-unit boundary: the remainder is already spelled
    /// there.
    At(usize),
    /// Inside the unit ending at `end`: `rest` are its unread bytes,
    /// which only the raw-byte form can spell.
    Inside { end: usize, rest: Vec<u8> },
}

impl ByteResume {
    /// The text position at which the consumed bytes have all arrived: a
    /// character split there arrived (and can only be served) whole.
    pub(in crate::executor) fn unit_end(&self) -> usize {
        match self {
            ByteResume::At(end) | ByteResume::Inside { end, .. } => *end,
        }
    }
}

/// Locate the decoded byte offset `byte_len` in `text`, walking only
/// the consumed units.
pub(in crate::executor) fn byte_resume(text: &str, byte_len: usize) -> ByteResume {
    let mut pos = 0usize;
    let mut total = 0usize;
    let mut unit = Vec::with_capacity(4);
    while total < byte_len {
        unit.clear();
        let Some(end) = next_text_unit(text, pos, &mut unit) else {
            break;
        };
        pos = end;
        total += unit.len();
        if total > byte_len {
            let rest = unit.split_off(unit.len() - (total - byte_len));
            return ByteResume::Inside { end, rest };
        }
    }
    ByteResume::At(pos)
}

/// Replay GNU's read loop over the DECODED BYTES of a text-domain
/// serve (rubash#3212): the delimiter is its first byte
/// (read.def:385) compared byte-by-byte (read.def:834) BEFORE the
/// unit consumption that keeps a multibyte character's inner bytes
/// from terminating the record (read_mbchar); a backslash escapes the
/// following unit (the escaped unit's bytes are data even when its
/// first byte is the delimiter; a backslash-newline pair vanishes and
/// costs no budget); the -n/-N budget counts post-escape units
/// (read.def:884-886 `nr++; if (nchars > 0 && nr >= nchars) break;`).
/// The bytes are decoded as the loop asks for them, so a record costs
/// its own length, not the remaining stream's.
/// Callers gate on `ByteDomainGate`; the record is
/// re-encoded whole with `bytes_to_shell_text`, so the text the
/// assignment walkers receive is the canonical storage form the byte
/// readers produce.
pub(in crate::executor) fn scan_text_record_bytes(
    text: &str,
    delimiter: char,
    word_first_byte: Option<u8>,
    char_limit: Option<usize>,
    exact_char_limit: bool,
    escape_aware: bool,
    raw: bool,
) -> ByteRecordScan {
    let multi_byte = crate::locale::is_multi_byte();
    let mut bytes: Vec<u8> = Vec::new();
    let mut text_pos = 0usize;
    let delim = word_first_byte.unwrap_or_else(|| delimiter_stream_byte(delimiter, multi_byte));
    let mut index = 0usize;
    let mut units = 0usize;
    let mut escaped = false;
    let (record_end, consumed, delimiter_found, limit_reached) = loop {
        // One unit never looks further than four bytes ahead.
        while bytes.len() < index + 4 {
            let Some(end) = next_text_unit(text, text_pos, &mut bytes) else {
                break;
            };
            text_pos = end;
        }
        if index >= bytes.len() {
            break (bytes.len(), bytes.len(), false, false);
        }
        let byte = bytes[index];
        if !exact_char_limit && !escaped && !(escape_aware && byte == b'\\') && byte == delim {
            break (index, index + 1, true, false);
        }
        let (len, counts) = if escaped {
            escaped = false;
            let len = decoded_unit_len(&bytes, index, multi_byte);
            // An escaped newline is a line continuation: the pair
            // vanishes and spends no budget (read.def pass_next).
            (len, !(len == 1 && byte == b'\n'))
        } else if !raw && byte == b'\\' {
            escaped = true;
            (1, false)
        } else {
            (decoded_unit_len(&bytes, index, multi_byte), true)
        };
        index += len;
        if counts {
            units += 1;
        }
        if char_limit.is_some_and(|limit| units >= limit) {
            break (index, index, false, true);
        }
    };
    ByteRecordScan {
        record: substitution_metadata::bytes_to_shell_text(&bytes[..record_end]),
        delimiter_found,
        limit_reached,
        consumed_bytes: consumed,
    }
}

/// Serve one record from a whole-text slurp (heredocs, here-strings,
/// file and procsub slurps): the (record, eof_no_delimiter) pair the
/// call sites used to derive from `slurped_record_eof_no_delimiter` +
/// `trim_read_input`. When the delimiter byte is joined into a literal
/// character of the text (rubash#3212) the character walkers cannot
/// see it, so the byte-domain scan decides the record and the EOF
/// verdict, and `trim_read_input` only normalizes the result (its
/// delimiter split cannot fire on a record the scan already cut —
/// every delimiter form's bytes contain the delimiter byte, whose
/// first unescaped occurrence is where the scan stopped — and its
/// budget truncation counts text units, which never exceed the scan's
/// byte-domain units). All other inputs keep the historical pair.
pub(in crate::executor) fn slurped_record(
    input: String,
    delimiter: char,
    word_first_byte: Option<u8>,
    char_limit: Option<usize>,
    exact_char_limit: bool,
    escape_aware: bool,
    raw: bool,
) -> (String, bool) {
    if joined_delimiter_scan_applies(&input, delimiter, word_first_byte) {
        let scan = scan_text_record_bytes(
            &input,
            delimiter,
            word_first_byte,
            char_limit,
            exact_char_limit,
            escape_aware,
            raw,
        );
        let eof_no_delimiter = !scan.delimiter_found && !scan.limit_reached;
        return (
            trim_read_input(
                scan.record,
                delimiter,
                word_first_byte,
                char_limit,
                exact_char_limit,
                escape_aware,
                raw,
            ),
            eof_no_delimiter,
        );
    }
    let eof_no_delimiter = slurped_record_eof_no_delimiter(
        &input,
        delimiter,
        word_first_byte,
        char_limit,
        exact_char_limit,
        escape_aware,
        raw,
    );
    (
        trim_read_input(
            input,
            delimiter,
            word_first_byte,
            char_limit,
            exact_char_limit,
            escape_aware,
            raw,
        ),
        eof_no_delimiter,
    )
}

/// EOF accounting for the slurp transports — the serves that hold the
/// whole remaining input as one text (the fd-0 regular-file and procsub
/// serves, here-strings, heredocs, and the `-u N` same-command redirect
/// serve in read_redirected_fd.rs). GNU builtins/read.def consumes one
/// character at a time: its loop breaks on the delimiter (read.def:834),
/// breaks when the -n/-N budget is spent (read.def:880-881: `nr++; if
/// (nchars > 0 && nr >= nchars) break;`), and sets `eof` only when the
/// descriptor itself reports EOF (read.def:767); the builtin then
/// returns `eof ? EXECUTION_FAILURE : EXECUTION_SUCCESS` (read.def:949).
/// Replaying that walk over the slurped text decides whether THIS record
/// ended at the delimiter or at the budget (not EOF) or by exhaustion
/// (EOF, no delimiter). Testing the whole text for the delimiter alone
/// (the old `!record_contains_delimiter` formula) misjudges both ways:
/// a satisfied -n budget over delimiter-less input reported EOF, and a
/// serve that never set the flag reported success at EOF. The unit model
/// is the one read_function_stdin and truncate_read_post_escape use:
/// post-escape characters, a raw-byte marker pair is one unit — grouped
/// into one read_mbchar unit when consecutive pairs form an invalid
/// multibyte sequence (rubash#3294) — and a backslash-newline
/// continuation costs zero.
pub(in crate::executor) fn slurped_record_eof_no_delimiter(
    input: &str,
    delimiter: char,
    word_first_byte: Option<u8>,
    char_limit: Option<usize>,
    exact_char_limit: bool,
    escape_aware: bool,
    raw: bool,
) -> bool {
    let needle = read_delimiter_needle(delimiter);
    let single = read_delimiter_single_form(delimiter, word_first_byte);
    // Perf (read dossier H1): the locale verdict is constant for the
    // whole walk — resolving it per character (locale_name: four
    // locale-variable lookups through the session overlay and getenv,
    // plus the UTF-8 activation check) cost ~7.5k instructions per
    // input character, which made a single long record (`read -d ''`
    // slurping a file, a 1 MiB line) 23-29x slower than GNU. The walk
    // is also lazy now: it stops at the delimiter / budget instead of
    // first collecting `char_indices()` of the whole input (16 bytes
    // per character of the entire slurp, even when the delimiter is
    // the tenth byte).
    let multi_byte = crate::locale::is_multi_byte();
    let is_payload = |c: char| (RAW_BYTE_MARKER_FIRST..=RAW_BYTE_MARKER_LAST).contains(&(c as u32));
    let char_at = |pos: usize| input.get(pos..).and_then(|rest| rest.chars().next());
    let mut pos = 0usize;
    let mut units = 0usize;
    let mut escaped = false;
    while let Some(ch) = char_at(pos) {
        let index = pos;
        if !exact_char_limit
            && !escaped
            && !(escape_aware && ch == '\\')
            && read_delimiter_match_len(&input[index..], &needle, single.as_deref(), delimiter)
                .is_some()
        {
            return false;
        }
        let next = pos + ch.len_utf8();
        let pair = ch as u32 == RAW_BYTE_MARKER_ESCAPE && char_at(next).is_some_and(is_payload);
        if pair {
            // A marker pair is one raw byte: consumed as a whole, it is
            // the escaped character when an escape was pending and never
            // an escape introducer itself (as in read_function_stdin).
            // In a multibyte locale the pair can also open an invalid
            // sequence whose read_mbchar unit spans several raw bytes
            // (rubash#3294): group the maximal run — this pair, the
            // pairs after it, and, while the run is still an undecided
            // prefix, the first byte of a following literal character
            // (the invalidating byte read_mbchar consumes into the
            // unit) — into the one unit it is. (When the unit overflows
            // into that character, its remaining bytes are consumed
            // with it here; GNU would count them as separate stray
            // units, a difference that can only move a budget cut
            // inside an already-invalid sequence.) Byte locales keep
            // one byte per unit.
            let was_escaped = escaped;
            escaped = false;
            if multi_byte {
                let mut run: Vec<u8> = Vec::new();
                // Text position just past each collected pair.
                let mut pair_ends: Vec<usize> = Vec::new();
                let mut look = pos;
                while let Some(head) = char_at(look) {
                    if head as u32 != RAW_BYTE_MARKER_ESCAPE {
                        break;
                    }
                    let payload_pos = look + head.len_utf8();
                    match char_at(payload_pos) {
                        Some(payload) if is_payload(payload) => {
                            run.push((payload as u32 - RAW_BYTE_MARKER_FIRST) as u8);
                            look = payload_pos + payload.len_utf8();
                            pair_ends.push(look);
                        }
                        _ => break,
                    }
                }
                let mut unit_len = decoded_unit_len(&run, 0, true);
                let mut spanned_literal = false;
                if matches!(std::str::from_utf8(&run), Err(e) if e.error_len().is_none())
                    && look < input.len()
                {
                    unit_len = run.len() + 1;
                    spanned_literal = true;
                }
                // `pair` guarantees run.len() >= 1 and decoded_unit_len
                // is at least one, so at least one pair is consumed.
                pos = pair_ends[unit_len.min(run.len()) - 1];
                if spanned_literal {
                    pos += char_at(pos).map_or(0, char::len_utf8);
                }
                if !(was_escaped && unit_len == 1 && run.first() == Some(&b'\n')) {
                    units += 1;
                }
            } else {
                pos = next + char_at(next).map_or(0, char::len_utf8);
                units += 1;
            }
        } else {
            pos = next;
            // rubash#3785: in a single-byte locale a literal character
            // costs one unit per BYTE (read.def:851,874,880-886) — an
            // escaped multibyte character's first byte is the escaped unit
            // and its remaining bytes are fresh units, so the count is the
            // character's byte length either way; the multibyte locale
            // keeps one unit per character.
            let unit_cost = if multi_byte { 1 } else { ch.len_utf8() };
            if escaped {
                if ch != '\n' {
                    units += unit_cost;
                }
                escaped = false;
            } else if !raw && ch == '\\' {
                escaped = true;
            } else {
                units += unit_cost;
            }
        }
        if char_limit.is_some_and(|limit| units >= limit) {
            return false;
        }
    }
    true
}

/// Normalize a served `read` record into the shell's storage domain: every
/// ASCII byte the assignment walkers use as an internal carrier
/// (lexer/ansi.rs is_assignment_carrier_byte) travels as the E000 raw-byte
/// marker pair, exactly like `bytes_to_shell_text` (file/coproc inputs) and
/// `push_ansi_c_byte` ($'...' words) already do. Without this, a record
/// served from the byte transports (process stdin, the FUNCTION_STDIN
/// mirror) carries 0x1b/0x0c as literal chars that collide with the lexer's
/// marker system (QUOTED_WORD_PREFIX is 0x1b): declare -p drops them as
/// markers and pattern comparison against $'\x1b' never matches. Idempotent:
/// pair chars are >= 0xE000 and pass through untouched.
/// Owned form of [`tag_read_carrier_text`]: returns `input` itself when
/// no carrier byte needs tagging (the overwhelmingly common case), so a
/// long record is not copied once more on its way out of the trim.
pub(in crate::executor) fn tag_read_carrier_string(input: String) -> String {
    if !read_record_needs_carrier_tagging(&input) {
        return input;
    }
    tag_read_carrier_text(&input)
}

fn read_record_needs_carrier_tagging(input: &str) -> bool {
    input.chars().any(|ch| {
        let code = ch as u32;
        code < 0x80 && crate::lexer::ansi::is_assignment_carrier_byte(code)
    })
}

pub(in crate::executor) fn tag_read_carrier_text(input: &str) -> String {
    let needs_tagging = input.chars().any(|ch| {
        let code = ch as u32;
        code < 0x80 && crate::lexer::ansi::is_assignment_carrier_byte(code)
    });
    if !needs_tagging {
        return input.to_string();
    }
    let mut output = String::with_capacity(input.len());
    for ch in input.chars() {
        let code = ch as u32;
        if code < 0x80 && crate::lexer::ansi::is_assignment_carrier_byte(code) {
            output.push_str(&substitution_metadata::encode_raw_byte_marker(code as u8));
        } else {
            output.push(ch);
        }
    }
    output
}

/// True when a raw stream byte can terminate a record for `delimiter`.
/// Byte-wise readers stop at the delimiter's first byte: for a delimiter
/// that arrived as a raw byte (read_delimiter_char's first-byte form,
/// U+0000..=U+00FF) that is the byte itself; for a real multibyte
/// character (rubash#1062: -d é is U+00E9) it is the first byte of its
/// UTF-8 encoding — the byte GNU's readchar comparison keys on before
/// the buffered readers hand the record to the character-level trim.
///
/// rubash#3943: with the `-d` word's first byte the match is EXACTLY
/// that byte (read.def:385+834) — the old `delimiter as u8` arm compared
/// the char's codepoint truncated to a byte, so a typed ð (U+00F0)
/// stopped on every stream byte 0xF0, an emoji lead byte included, and
/// a typed é stopped on a lone 0xE9 GNU reads straight through.
pub(in crate::executor) fn delimiter_byte_matches(
    byte: u8,
    delimiter: char,
    word_first_byte: Option<u8>,
) -> bool {
    match word_first_byte {
        Some(word_byte) => byte == word_byte,
        None => {
            if byte == delimiter as u8 {
                return true;
            }
            let mut encoded = [0u8; 4];
            byte == delimiter.encode_utf8(&mut encoded).as_bytes()[0]
        }
    }
}

/// True when a decoded stdin unit is the delimiter byte (GNU read.def
/// compares `c == delim` on input bytes). Raw bytes surface as RawByte
/// marker units; a multibyte char is compared by its first byte, matching
/// GNU's byte-level `readchar` semantics.
pub(in crate::executor) fn stdin_unit_is_delimiter(
    unit: &StdinUnit,
    delimiter: char,
    word_first_byte: Option<u8>,
) -> bool {
    let byte = match unit {
        StdinUnit::Char(ch) => {
            let mut encoded = [0u8; 4];
            ch.encode_utf8(&mut encoded).as_bytes()[0]
        }
        StdinUnit::RawByte { text } => {
            match substitution_metadata::shell_text_to_raw_bytes(text).first() {
                Some(byte) => *byte,
                None => return false,
            }
        }
    };
    delimiter_byte_matches(byte, delimiter, word_first_byte)
}
