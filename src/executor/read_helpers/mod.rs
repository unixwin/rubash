mod split_assign;
mod timing;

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

/// GNU read.def takes `-d` as the first *byte* of the option word
/// (`delim = (unsigned char)*optarg`). Decode raw-byte markers so
/// `$'\200'` yields byte 0x80; `char::from` keeps `delimiter as u8`
/// byte-compare sites working unchanged.
pub(in crate::executor) fn read_delimiter_char(word: &str) -> char {
    let bytes = substitution_metadata::shell_text_to_raw_bytes(word);
    // Perf (read dossier H5): an empty word (`-d ''`) or an ASCII first
    // byte is the same delimiter in every locale — the multibyte branch
    // below decodes it to the very same char — so the locale lookup
    // (several environment reads per call, once per `read` command) is
    // skipped for it.
    match bytes.first() {
        None => return '\0',
        Some(&first) if first < 0x80 => return char::from(first),
        Some(_) => {}
    }
    // GNU builtins/read.def: the -d delimiter is the first CHARACTER of
    // the argument (read_builtin decodes it with the locale's multibyte
    // rules, and zread compares decoded characters via read_mbchar). In a
    // multibyte locale `-d é` is the character é, not its first byte 0xC3:
    // taking byte 0 made the delimiter U+00C3, which neither the literal
    // text nor the marker-pair needle in the buffered FUNCTION_STDIN
    // mirror ever matches — a builtin producer's `read -d é` read to EOF
    // (rubash#1062). Single-byte locales (and words that are not valid
    // UTF-8, e.g. -d $'\xff') keep the first-byte rule.
    if crate::locale::is_multi_byte() {
        if let Ok(text) = std::str::from_utf8(&bytes) {
            if let Some(ch) = text.chars().next() {
                return ch;
            }
        }
    }
    bytes.first().copied().map(char::from).unwrap_or('\0')
}

/// The delimiter needle inside buffered shell text: raw bytes live in text
/// as marker pairs, so a >=0x80 delimiter matches its encoded pair. Carrier
/// bytes (0x0c, 0x11, 0x13, 0x14..=0x1f) are stored the same way once the
/// record has been normalized by `tag_read_carrier_text`, so `-d $'\x1b'`
/// matches the tagged record too.
pub(in crate::executor) fn read_delimiter_needle(delimiter: char) -> String {
    let code = delimiter as u32;
    if code >= 0x80 || crate::lexer::ansi::is_assignment_carrier_byte(code) {
        // The needle must be the marker form of the delimiter's bytes AS
        // THEY APPEAR IN THE STREAM: a multibyte delimiter travels as its
        // UTF-8 byte sequence, not as its codepoint truncated to one byte
        // (the old `[code as u8]` form made `read -d é` over a pipe never
        // register the delimiter, so the read reported EOF failure even
        // though the value was split correctly — rubash#1062).
        let mut buf = [0u8; 4];
        substitution_metadata::bytes_to_shell_text(delimiter.encode_utf8(&mut buf).as_bytes())
    } else {
        delimiter.to_string()
    }
}

/// The single-byte marker form of a byte-locale delimiter: a delimiter
/// char in U+0080..=U+00FF stands for ONE raw stream byte (GNU
/// builtins/read.def:385 takes the first byte of the `-d` word), and
/// that byte travels in shell text as the single marker pair
/// `bytes_to_shell_text(&[byte])` — not as the marker pairs of the
/// char's UTF-8 encoding (the `read_delimiter_needle` form). A
/// text-domain scan that never tests this form never sees the
/// delimiter: the read runs to EOF and the record is lost
/// (rubash#2662).
///
/// rubash#3943: the byte is the `-d` WORD's first raw byte whenever the
/// caller holds it — a widened byte word and a typed Latin-1 char widen
/// to the same char, but GNU compares the word's byte (`-d é` keys on
/// 0xC3, `-d $'\xe9'` keys on 0xE9), never the char's codepoint.
/// Without the word the codepoint byte stays the derivation (byte-locale
/// delimiters, serves that never see the option word).
pub(in crate::executor) fn read_delimiter_single_form(
    delimiter: char,
    word_first_byte: Option<u8>,
) -> Option<String> {
    let code = delimiter as u32;
    if !(0x80..=0xFF).contains(&code) {
        return None;
    }
    let byte = word_first_byte.unwrap_or(code as u8);
    Some(substitution_metadata::bytes_to_shell_text(&[byte]))
}

/// Byte length of the delimiter form matching at the START of `text`:
/// the needle (tagged / multibyte transport form), the single-byte
/// form, or the literal char. The forms are mutually exclusive at any
/// one position (their first units differ), so the check order only
/// preserves the needle priority the split chains historically gave
/// it; callers precompute `needle` and `single` once per scan.
pub(in crate::executor) fn read_delimiter_match_len(
    text: &str,
    needle: &str,
    single: Option<&str>,
    delimiter: char,
) -> Option<usize> {
    if text.starts_with(needle) {
        return Some(needle.len());
    }
    if let Some(form) = single {
        if text.starts_with(form) {
            return Some(form.len());
        }
    }
    text.starts_with(delimiter).then(|| delimiter.len_utf8())
}

/// The stream byte a `read` record scan terminates on. GNU
/// builtins/read.def:385 takes the FIRST BYTE of the `-d` word and
/// read.def:834 compares it against raw stream bytes, in every locale.
/// In a byte locale `read_delimiter_char` already widened that byte to
/// U+0000..=U+00FF, so the byte is the char itself; in a multibyte
/// locale the delimiter is a character (rubash#1062) and the operative
/// byte is the first byte of its UTF-8 encoding — the byte read_mbchar
/// consumption keys on. (A byte-derived word that is not valid UTF-8,
/// e.g. `-d $'\351'` inside a multibyte locale, is indistinguishable
/// from the same widened char at this layer; the whole
/// read_delimiter_char contract carries that conflation.)
///
/// rubash#3944: the conflation is resolved by
/// [`read_delimiter_first_byte`] — callers holding the `-d` word pass
/// its byte directly and this derivation stays only for serves that
/// never see the option word.
pub(in crate::executor) fn delimiter_stream_byte(delimiter: char, multi_byte: bool) -> u8 {
    if multi_byte {
        let mut buf = [0u8; 4];
        delimiter.encode_utf8(&mut buf).as_bytes()[0]
    } else {
        delimiter as u8
    }
}

/// rubash#3944: the `-d` option word's FIRST RAW BYTE — GNU
/// builtins/read.def:385 `delim = (unsigned char)*list_optarg`, the
/// byte the record scan compares stream unit-start bytes against
/// (read.def:834), in every locale. The widened delimiter char loses
/// this for a lone-byte word (`-d $'\377'` widens to U+00FF whose
/// UTF-8 encoding starts with 0xC3); the raw word carries it.
pub(in crate::executor) fn read_delimiter_first_byte(word: &str) -> u8 {
    substitution_metadata::shell_text_to_raw_bytes(word)
        .first()
        .copied()
        .unwrap_or(0)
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
