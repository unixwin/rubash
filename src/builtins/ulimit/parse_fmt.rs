//! Option scanning, numeric parsing, and output formatting helpers for `ulimit`.

use super::*;

// ---- option scan (bashgetopt.c internal_getopt for this optstring) --------

pub(super) struct Scan {
    pub(super) all_limits: bool,
    pub(super) mode: u8,
    pub(super) cmdlist: Vec<(char, Option<String>)>,
    pub(super) operands: Vec<String>,
}

pub(super) enum ScanOutcome {
    Parsed(Scan),
    /// sh_invalidopt + builtin_usage + EX_USAGE (ulimit.def:382-384).
    InvalidOption(char),
    /// CASE_HELPOPT (common.h:31): builtin_help then EX_USAGE.
    Help,
}

/// A word is a non-option (bashgetopt.c:37 NOTOPT, plus==false here) when
/// it does not start with `-` or is exactly `-`.
fn notopt(word: &str) -> bool {
    !word.starts_with('-') || word == "-"
}

pub(super) fn scan(args: &[String]) -> ScanOutcome {
    let mut all_limits = false;
    let mut mode: u8 = 0;
    let mut cmdlist: Vec<(char, Option<String>)> = Vec::new();
    let mut index = 0usize;
    // sp: byte offset within the current word, starting after the leading
    // '-' (bashgetopt.c keeps sp = 1 for exactly this).
    let mut sp = 1usize;

    while index < args.len() {
        let word = args[index].as_str();
        if sp == 1 {
            if notopt(word) {
                break;
            }
            if word == "--help" {
                return ScanOutcome::Help;
            }
            if word == "--" {
                index += 1;
                break;
            }
        }
        let Some(ch) = word.get(sp..).and_then(|s| s.chars().next()) else {
            index += 1;
            sp = 1;
            continue;
        };
        let step = ch.len_utf8();
        match ch {
            'a' => {
                all_limits = true;
                sp += step;
                if sp >= word.len() {
                    index += 1;
                    sp = 1;
                }
            }
            'S' => {
                mode |= LIMIT_SOFT;
                sp += step;
                if sp >= word.len() {
                    index += 1;
                    sp = 1;
                }
            }
            'H' => {
                mode |= LIMIT_HARD;
                sp += step;
                if sp >= word.len() {
                    index += 1;
                    sp = 1;
                }
            }
            _ if findlim(ch).is_some() => {
                // `';'` option (bashgetopt.c:104-136): an attached rest
                // (`-n2048`) or the following non-option word is the
                // argument; otherwise none.
                let attached = &word[sp + step..];
                if !attached.is_empty() {
                    cmdlist.push((ch, Some(attached.to_string())));
                    index += 1;
                    sp = 1;
                } else if index + 1 < args.len() && notopt(&args[index + 1]) {
                    cmdlist.push((ch, Some(args[index + 1].clone())));
                    index += 2;
                    sp = 1;
                } else {
                    cmdlist.push((ch, None));
                    index += 1;
                    sp = 1;
                }
            }
            _ => return ScanOutcome::InvalidOption(ch),
        }
    }

    ScanOutcome::Parsed(Scan {
        all_limits,
        mode,
        cmdlist,
        operands: args[index.min(args.len())..].to_vec(),
    })
}

/// The ulimit.def:483 gate: first byte a digit, and the second byte a digit
/// or end-of-string (deeper validation happens in the full parse).
pub(super) fn digit_gate(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.first().is_some_and(|b| b.is_ascii_digit())
        && (bytes.len() == 1 || bytes.get(1).is_some_and(|b| b.is_ascii_digit()))
}

/// string_to_rlimtype (ulimit.def:138): full-string decimal conversion.
/// Returns None when any trailing character is left (the caller reports
/// sh_invalidnum); saturates at u64::MAX like strtoull.
pub(super) fn parse_rlimtype(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(s.parse::<u64>().unwrap_or(u64::MAX))
}

/// sh_invalidnum (builtins/common.c:214-226): "0"+digit reports an octal
/// number, a "0x" prefix a hex number, everything else a plain number.
pub(super) fn sh_invalidnum<E>(s: &str, prefix: &str, stderr: &mut E) -> io::Result<()>
where
    E: Write,
{
    let bytes = s.as_bytes();
    let msg = if bytes.first() == Some(&b'0') && bytes.get(1).is_some_and(|b| b.is_ascii_digit()) {
        "invalid octal number"
    } else if s.starts_with("0x") {
        "invalid hex number"
    } else {
        "invalid number"
    };
    writeln!(stderr, "{prefix}ulimit: {s}: {msg}")
}

/// printone (ulimit.def:754-777).
pub(super) fn printone<W>(
    spec: &LimitSpec,
    curlim: u64,
    pdesc: bool,
    posix_mode: bool,
    stdout: &mut W,
) -> io::Result<()>
where
    W: Write,
{
    if pdesc {
        let unitstr = match spec.units {
            Some(units) => format!("({units}, -{}) ", spec.option),
            None => format!("(-{}) ", spec.option),
        };
        write!(stdout, "{:<20} {:>20}", spec.description, unitstr)?;
    }
    if curlim == UNLIMITED {
        writeln!(stdout, "unlimited")
    } else {
        let factor = blocksize(spec.block, posix_mode);
        writeln!(stdout, "{}", curlim / factor)
    }
}
