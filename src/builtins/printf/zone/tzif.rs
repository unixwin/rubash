use super::{
    epoch_to_parts, parse_posix_timezone, shifted_epoch_fits_tm_year, LocalTimeParts, TimeZoneRule,
};

/// One ttinfo record from a TZif file: a fixed UTC offset, its DST
/// flag, and the abbreviation %Z renders.
#[derive(Debug, Clone)]
struct TzifType {
    offset: i32,
    is_dst: bool,
    abbrev: String,
}

/// A parsed TZif file (RFC 8536): the transition table plus the POSIX
/// footer rule that extrapolates past the last transition.
#[derive(Debug, Clone)]
pub(super) struct TzifZone {
    transitions: Vec<i64>,
    transition_types: Vec<usize>,
    types: Vec<TzifType>,
    /// Type for epochs before the first transition: the first
    /// standard-time type in file order (glibc's choice), else type 0.
    first_type: usize,
    footer: Option<Box<TimeZoneRule>>,
}

impl TzifZone {
    pub(super) fn local_time(&self, epoch: i64) -> LocalTimeParts {
        // Past the explicit table the file's POSIX footer rule owns
        // the rendering (glibc extrapolates the same way); at the
        // last transition itself both agree by construction.
        if let (Some(last), Some(footer)) = (self.transitions.last(), &self.footer) {
            if epoch >= *last {
                return footer.local_time(epoch);
            }
        }
        let effective_epoch =
            if shifted_epoch_fits_tm_year(epoch, self.types[self.type_index_at(epoch)].offset) {
                epoch
            } else {
                // GNU builtins/printf.def:635-638: localtime EOVERFLOW resets secs = 0.
                0
            };
        let ty = &self.types[self.type_index_at(effective_epoch)];
        let mut parts = epoch_to_parts(effective_epoch.saturating_add(i64::from(ty.offset)));
        parts.zone_name = ty.abbrev.clone();
        parts.offset = ty.offset;
        parts.epoch = effective_epoch;
        parts
    }

    fn type_index_at(&self, epoch: i64) -> usize {
        if self.transitions.is_empty() || epoch < self.transitions[0] {
            return self.first_type;
        }
        let passed = self.transitions.partition_point(|at| *at <= epoch);
        self.transition_types[passed - 1]
    }
}

/// Zoneinfo directories glibc searches when TZDIR is not set (its
/// compiled-in TZDIR is /usr/share/zoneinfo; the lib path and the
/// Android location cover the other hosts this engine ships on).
const DEFAULT_ZONEINFO_DIRS: &[&str] = &[
    "/usr/share/zoneinfo",
    "/usr/share/lib/zoneinfo",
    "/system/usr/share/zoneinfo",
];

/// Resolve a TZ name to a TZif zone, glibc tzfile order: an absolute
/// name is the path itself; a relative name is looked up under TZDIR
/// when TZDIR is set (that directory alone), else under the default
/// zoneinfo directories. A `..` path element never resolves (glibc
/// refuses parent traversal in TZ names). Any failure — missing file,
/// malformed contents — returns None and the caller falls through to
/// the POSIX parse, exactly like tzset.
pub(super) fn load_tzif(name: &str, tzdir: Option<&str>) -> Option<TzifZone> {
    if name.is_empty() || name.split('/').any(|part| part == "..") {
        return None;
    }
    let mut candidates: Vec<std::path::PathBuf> = Vec::new();
    if name.starts_with('/') {
        candidates.push(std::path::PathBuf::from(name));
    } else if let Some(dir) = tzdir.filter(|dir| !dir.is_empty()) {
        candidates.push(std::path::PathBuf::from(dir).join(name));
    } else {
        candidates.extend(
            DEFAULT_ZONEINFO_DIRS
                .iter()
                .map(|dir| std::path::PathBuf::from(dir).join(name)),
        );
    }
    for path in candidates {
        if let Ok(bytes) = std::fs::read(&path) {
            if let Some(zone) = parse_tzif(&bytes) {
                return Some(zone);
            }
        }
    }
    None
}

/// A byte cursor over a TZif image; every read is bounds-checked so a
/// malformed file degrades to None instead of panicking.
struct TzifCursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> TzifCursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn take(&mut self, count: usize) -> Option<&'a [u8]> {
        let slice = self.data.get(self.pos..self.pos.checked_add(count)?)?;
        self.pos += count;
        Some(slice)
    }

    fn skip(&mut self, count: usize) -> Option<()> {
        self.take(count).map(|_| ())
    }

    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|slice| slice[0])
    }

    fn be_u32(&mut self) -> Option<u32> {
        let slice = self.take(4)?;
        let bytes: [u8; 4] = slice.try_into().ok()?;
        Some(u32::from_be_bytes(bytes))
    }

    fn be_i32(&mut self) -> Option<i32> {
        self.be_u32().map(|value| value as i32)
    }

    fn be_i64(&mut self) -> Option<i64> {
        let slice = self.take(8)?;
        let bytes: [u8; 8] = slice.try_into().ok()?;
        Some(i64::from_be_bytes(bytes))
    }
}

/// The six header counters of one TZif block (RFC 8536 section 3.1).
/// The cursor must sit just past the 4-byte magic; the version byte
/// and the 15 reserved bytes (16 total) precede the counters.
struct TzifCounts {
    isutcnt: usize,
    isstdcnt: usize,
    leapcnt: usize,
    timecnt: usize,
    typecnt: usize,
    charcnt: usize,
}

fn read_tzif_counts(cursor: &mut TzifCursor) -> Option<TzifCounts> {
    cursor.skip(16)?;
    Some(TzifCounts {
        isutcnt: cursor.be_u32()? as usize,
        isstdcnt: cursor.be_u32()? as usize,
        leapcnt: cursor.be_u32()? as usize,
        timecnt: cursor.be_u32()? as usize,
        typecnt: cursor.be_u32()? as usize,
        charcnt: cursor.be_u32()? as usize,
    })
}

fn parse_tzif(data: &[u8]) -> Option<TzifZone> {
    if data.len() < 44 || &data[0..4] != b"TZif" {
        return None;
    }
    let version = data[4];
    let mut cursor = TzifCursor::new(data);
    cursor.skip(4)?;
    let counts = read_tzif_counts(&mut cursor)?;
    if version == 0 {
        // Version 1: the single block uses 32-bit transition times and
        // 8-byte leap-second records, and carries no footer.
        return parse_tzif_block(&mut cursor, &counts, false, None);
    }
    // Versions 2-4: skip the v1 block, parse the 64-bit block, then
    // read the footer TZ string enclosed in newlines.
    skip_tzif_block(&mut cursor, &counts, false)?;
    cursor.skip(4)?;
    let counts = read_tzif_counts(&mut cursor)?;
    let mut zone = parse_tzif_block(&mut cursor, &counts, true, None)?;
    let rest = cursor
        .take(data.len().saturating_sub(cursor.pos))
        .unwrap_or_default();
    if rest.len() >= 2 && rest[0] == b'\n' {
        if let Some(end) = rest[1..].iter().position(|byte| *byte == b'\n') {
            let footer_text = String::from_utf8_lossy(&rest[1..1 + end]).into_owned();
            if !footer_text.is_empty() {
                zone.footer = parse_posix_timezone(&footer_text).map(Box::new);
            }
        }
    }
    Some(zone)
}

fn skip_tzif_block(cursor: &mut TzifCursor, counts: &TzifCounts, wide: bool) -> Option<()> {
    let time_size = if wide { 8 } else { 4 };
    let leap_size = if wide { 12 } else { 8 };
    cursor.skip(counts.timecnt.checked_mul(time_size)?)?;
    cursor.skip(counts.timecnt)?;
    cursor.skip(counts.typecnt.checked_mul(6)?)?;
    cursor.skip(counts.charcnt)?;
    cursor.skip(counts.leapcnt.checked_mul(leap_size)?)?;
    cursor.skip(counts.isstdcnt)?;
    cursor.skip(counts.isutcnt)?;
    Some(())
}

fn parse_tzif_block(
    cursor: &mut TzifCursor,
    counts: &TzifCounts,
    wide: bool,
    footer: Option<Box<TimeZoneRule>>,
) -> Option<TzifZone> {
    if counts.typecnt == 0 {
        return None;
    }
    let mut transitions = Vec::with_capacity(counts.timecnt);
    for _ in 0..counts.timecnt {
        transitions.push(if wide {
            cursor.be_i64()?
        } else {
            i64::from(cursor.be_i32()?)
        });
    }
    let mut transition_types = Vec::with_capacity(counts.timecnt);
    for _ in 0..counts.timecnt {
        let index = cursor.u8()? as usize;
        if index >= counts.typecnt {
            return None;
        }
        transition_types.push(index);
    }
    let mut raw_types = Vec::with_capacity(counts.typecnt);
    for _ in 0..counts.typecnt {
        let offset = cursor.be_i32()?;
        let is_dst = cursor.u8()? != 0;
        let abbrev_index = cursor.u8()? as usize;
        raw_types.push((offset, is_dst, abbrev_index));
    }
    let abbrev_bytes = cursor.take(counts.charcnt)?;
    let mut types = Vec::with_capacity(counts.typecnt);
    for (offset, is_dst, abbrev_index) in raw_types {
        let tail = abbrev_bytes.get(abbrev_index..)?;
        let end = tail
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(tail.len());
        types.push(TzifType {
            offset,
            is_dst,
            abbrev: String::from_utf8_lossy(&tail[..end]).into_owned(),
        });
    }
    let leap_size = if wide { 12 } else { 8 };
    cursor.skip(counts.leapcnt.checked_mul(leap_size)?)?;
    cursor.skip(counts.isstdcnt)?;
    cursor.skip(counts.isutcnt)?;
    let first_type = types.iter().position(|ty| !ty.is_dst).unwrap_or(0);
    Some(TzifZone {
        transitions,
        transition_types,
        types,
        first_type,
        footer,
    })
}
