/// The byte sequences that terminate a `read` record for `delimiter`
/// (builtins/read.def zread matches raw bytes): the delimiter's UTF-8
/// encoding, plus — for a delimiter char in U+0080..=U+00FF, which a
/// byte-oriented locale yields from ONE raw byte — that single byte. The
/// old `delimiter as u8` truncation searched for a byte that never occurs
/// in a UTF-8 stream, so `read -d é` over a captured pipeline record ran
/// to EOF and reported failure (rubash#1062).
pub(crate) struct ReadDelimiterSeqs {
    seqs: [[u8; 4]; 2],
    lens: [usize; 2],
    count: usize,
}

pub(crate) fn read_delimiter_seqs(delimiter: char) -> ReadDelimiterSeqs {
    let mut seqs = [[0u8; 4]; 2];
    let mut lens = [0usize; 2];
    let mut count = 0;
    let mut buf = [0u8; 4];
    let utf8 = delimiter.encode_utf8(&mut buf).as_bytes().to_vec();
    seqs[count][..utf8.len()].copy_from_slice(&utf8);
    lens[count] = utf8.len();
    count += 1;
    let code = delimiter as u32;
    if (0x80..=0xFF).contains(&code) && utf8.len() > 1 {
        seqs[count][0] = code as u8;
        lens[count] = 1;
        count += 1;
    }
    ReadDelimiterSeqs { seqs, lens, count }
}

/// Length of a delimiter sequence ending at `end` (exclusive) in `bytes`,
/// if any.
pub(crate) fn delimiter_seq_ending_at(
    seqs: &ReadDelimiterSeqs,
    bytes: &[u8],
    end: usize,
) -> Option<usize> {
    for i in 0..seqs.count {
        let len = seqs.lens[i];
        if len <= end && bytes[end - len..end] == seqs.seqs[i][..len] {
            return Some(len);
        }
    }
    None
}

/// What one fed byte means for the record a byte-oriented reader is
/// accumulating (the caller has already appended the byte to its
/// accumulation buffer).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FdScanAction {
    /// The byte is record data; keep scanning.
    Data,
    /// The byte is record data and completes the `-n`/`-N` budget:
    /// stop here (the byte stays in the record).
    DataLimit,
    /// The byte terminates the record as the delimiter: stop here and
    /// drop `drop` bytes from the tail of the accumulation (the
    /// delimiter is consumed but never returned).
    Delimiter { drop: usize },
}

/// Incremental replay of GNU's read loop (builtins/read.def) over a
/// raw byte stream, shared by the fd_table byte readers (in-memory
/// scan, byte-wise file reader, buffered file reader).
///
/// The loop's unit is one read_mbchar consumption: in a multibyte
/// locale a whole valid character, or the bytes of an invalid
/// sequence up to and including the byte that invalidated it (a
/// truncated tail is one unit); in a byte locale every byte is a
/// unit. The delimiter is tested ONLY at a unit start, before the
/// unit is consumed (read.def:834 compares the stream byte against
/// the FIRST byte of the `-d` word) — a multibyte character's inner
/// bytes never terminate a record, but when an invalid sequence is
/// invalidated BY the delimiter byte, read_mbchar's pushback
/// (delim_ind) makes that byte a unit start of its own, so it
/// terminates after all. The previous sequence match
/// (`delimiter_seq_ending_at` over the whole UTF-8 encoding) consumed
/// the continuation byte into the delimiter in a multibyte locale:
/// for stream `a C3 A9 b C3 A9` with `-d é` the second record lost
/// its leading 0xA9 (rubash#3291); it remains the rule in byte
/// locales, where the sequence forms are how the delimiter word's
/// bytes can appear (rubash#1062/#2662).
///
/// The `-n`/`-N` budget counts POST-ESCAPE units (rubash#1328) at
/// unit COMPLETION (read.def:884-886 `nr++` after read_mbchar): an
/// escape pair costs one unit, a backslash-newline continuation zero,
/// and the budget never stops inside a character — the earlier
/// lead-byte accounting stopped after a multibyte character's first
/// byte (rubash#3294). Escape state follows the read.def order at a
/// unit start: an escaped unit is data (never a terminator), a
/// backslash is the escape introducer (never a terminator without
/// -r; rubash#1300), only then does the delimiter compare run.
pub(crate) struct FdRecordScan {
    /// Multibyte mode: the delimiter's first stream byte
    /// (read_helpers::delimiter_stream_byte). None selects the
    /// byte-locale sequence forms.
    first_byte: Option<u8>,
    seqs: ReadDelimiterSeqs,
    char_limit: Option<usize>,
    exact: bool,
    raw: bool,
    /// Post-escape unit count (the -n/-N budget).
    chars: usize,
    /// The next unit is an escaped character (a backslash unit start
    /// was just consumed).
    escaped: bool,
    /// Continuation bytes still expected for the in-progress unit;
    /// zero means the next byte starts a unit.
    unit_left: usize,
    /// First byte of the in-progress unit (its identity for the
    /// post-escape count: an escaped newline costs zero).
    unit_first: u8,
    /// The in-progress unit is an escaped character.
    unit_escaped: bool,
}

impl FdRecordScan {
    pub(crate) fn new(
        delimiter: char,
        word_first_byte: Option<u8>,
        char_limit: Option<usize>,
        exact: bool,
        raw: bool,
    ) -> Self {
        let multi_byte = crate::locale::is_multi_byte();
        FdRecordScan {
            // rubash#3944: the operative delimiter byte is the `-d` WORD's
            // first raw byte (read.def:385 `delim = (unsigned char)
            // *list_optarg`), not the first byte of the widened char's
            // UTF-8 encoding — a byte word (`-d $'\377'`) widens to a
            // Latin-1 char whose encoding starts with 0xC3, a byte GNU
            // never compares. Callers without the word (select, mapfile
            // serves) pass None and keep the derived form.
            first_byte: multi_byte.then(|| {
                word_first_byte.unwrap_or_else(|| {
                    crate::executor::read_helpers::delimiter_stream_byte(delimiter, true)
                })
            }),
            seqs: read_delimiter_seqs(delimiter),
            char_limit,
            exact,
            raw,
            chars: 0,
            escaped: false,
            unit_left: 0,
            unit_first: 0,
            unit_escaped: false,
        }
    }

    /// Length of a delimiter sequence ending at `end` (exclusive) in
    /// the caller's accumulation, in byte-locale sequence mode; the
    /// caller computes it after appending the current byte. Always
    /// None in multibyte first-byte mode.
    pub(crate) fn sequence_ending_at(&self, bytes: &[u8], end: usize) -> Option<usize> {
        if self.first_byte.is_some() {
            return None;
        }
        delimiter_seq_ending_at(&self.seqs, bytes, end)
    }

    /// Begin the unit whose first byte is `byte`; returns its action
    /// when the unit completes on this same byte (width one).
    fn begin_unit(&mut self, byte: u8, escaped: bool) -> Option<FdScanAction> {
        self.unit_first = byte;
        self.unit_escaped = escaped;
        let width = if self.first_byte.is_some() {
            crate::executor::read_helpers::utf8_lead_width(byte)
        } else {
            1
        };
        self.unit_left = width - 1;
        if self.unit_left == 0 {
            Some(self.complete_unit())
        } else {
            None
        }
    }

    /// Count the just-completed unit (post-escape rules) and report
    /// whether the budget stops the record at this byte.
    fn complete_unit(&mut self) -> FdScanAction {
        if self.unit_escaped {
            if self.unit_first != b'\n' {
                self.chars += 1;
            }
        } else {
            self.chars += 1;
        }
        if self.char_limit.is_some_and(|limit| self.chars >= limit) {
            FdScanAction::DataLimit
        } else {
            FdScanAction::Data
        }
    }

    /// Feed one byte (already appended to the caller's accumulation).
    /// `seq_end` is the caller's `sequence_ending_at` result for this
    /// byte (byte-locale mode only).
    pub(crate) fn on_byte(&mut self, byte: u8, seq_end: Option<usize>) -> FdScanAction {
        if self.unit_left > 0 {
            // Inside a unit: continuation bytes are data. A
            // non-continuation byte invalidates the sequence —
            // read_mbchar consumes it into the unit, EXCEPT the
            // delimiter byte, which is pushed back and terminates
            // the record as the next unit start (delim_ind).
            if (byte & 0xC0) == 0x80 {
                self.unit_left -= 1;
                if self.unit_left == 0 {
                    return self.complete_unit();
                }
                return FdScanAction::Data;
            }
            if !self.exact && self.first_byte == Some(byte) {
                let _ = self.complete_unit();
                return FdScanAction::Delimiter { drop: 1 };
            }
            self.unit_left = 0;
            return self.complete_unit();
        }
        // Unit start. An escaped unit is data, never a terminator.
        if self.escaped {
            self.escaped = false;
            if let Some(action) = self.begin_unit(byte, true) {
                return action;
            }
            return FdScanAction::Data;
        }
        // A backslash introduces an escape (never a terminator).
        if !self.raw && byte == b'\\' {
            self.escaped = true;
            return FdScanAction::Data;
        }
        // The delimiter compare (read.def:834), before consumption.
        if !self.exact {
            if let Some(delim) = self.first_byte {
                if byte == delim {
                    return FdScanAction::Delimiter { drop: 1 };
                }
            } else if let Some(len) = seq_end {
                return FdScanAction::Delimiter { drop: len };
            }
        }
        if let Some(action) = self.begin_unit(byte, false) {
            return action;
        }
        FdScanAction::Data
    }
}
