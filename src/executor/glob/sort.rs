//! `GLOBSORT` match sorting (`pathexp.c` `setup_globsort` / `sh_sortglob`).

use super::*;

// ===== GLOBSORT (pathexp.c setup_globsort / sh_sortglob) ====================

const SORT_NONE: u8 = 0;
const SORT_NAME: u8 = 1;
const SORT_SIZE: u8 = 2;
const SORT_MTIME: u8 = 3;
const SORT_ATIME: u8 = 4;
const SORT_CTIME: u8 = 5;
const SORT_BLOCKS: u8 = 6;
const SORT_NUMERIC: u8 = 7;
const SORT_NOSORT: u8 = 8;
const SORT_REVERSE: u8 = 128;

struct GlobSortSpec {
    kind: u8,
}

/// Port of pathexp.c setup_globsort: leading whitespace skipped, a leading
/// `+` is ignored, a leading `-` reverses, an unknown name collapses to
/// SORT_NONE (the reverse bit is dropped with it).
fn globsort_spec<S: BuildHasher>(
    env_vars: &std::collections::HashMap<String, String, S>,
) -> GlobSortSpec {
    let default = GlobSortSpec { kind: SORT_NONE };
    let Some(value) = env_vars.get("GLOBSORT") else {
        return default;
    };
    let mut rest = value.as_str();
    while let Some(first) = rest.chars().next() {
        if first.is_whitespace() {
            rest = &rest[1..];
        } else {
            break;
        }
    }
    let mut reverse = false;
    if let Some(stripped) = rest.strip_prefix('+') {
        rest = stripped;
    } else if let Some(stripped) = rest.strip_prefix('-') {
        reverse = true;
        rest = stripped;
    }
    if rest.is_empty() {
        // A bare `+` is the default ascending name sort; a bare `-` is the
        // descending name sort.
        return GlobSortSpec {
            kind: if reverse {
                SORT_NAME | SORT_REVERSE
            } else {
                SORT_NAME
            },
        };
    }
    let kind = match rest {
        "name" => SORT_NAME,
        "size" => SORT_SIZE,
        "mtime" => SORT_MTIME,
        "atime" => SORT_ATIME,
        "ctime" => SORT_CTIME,
        "blocks" => SORT_BLOCKS,
        "numeric" => SORT_NUMERIC,
        "nosort" => SORT_NOSORT,
        _ => SORT_NONE,
    };
    GlobSortSpec {
        kind: if kind == SORT_NONE {
            SORT_NONE
        } else if reverse {
            kind | SORT_REVERSE
        } else {
            kind
        },
    }
}

/// Port of pathexp.c sh_sortglob. Sorts the collected match list in place.
/// `physical` maps each match to its backing path for stat-based sorts.
pub(super) fn globsort_matches<S: BuildHasher>(
    matches: &mut Vec<String>,
    env_vars: &std::collections::HashMap<String, String, S>,
) {
    let spec = globsort_spec(env_vars);
    if spec.kind == SORT_NOSORT || spec.kind == (SORT_NOSORT | SORT_REVERSE) {
        return;
    }
    if spec.kind == SORT_NONE || spec.kind == SORT_NAME || spec.kind == (SORT_NAME | SORT_REVERSE) {
        let reverse = spec.kind & SORT_REVERSE != 0;
        if reverse {
            crate::locale::sort_collated_reverse(matches);
        } else {
            crate::locale::sort_collated(matches);
        }
        return;
    }
    let reverse = spec.kind & SORT_REVERSE != 0;
    let base = spec.kind & !SORT_REVERSE;
    // globsort_buildarray: stat each name once; failures get the null stat
    // (size -1, times -1), sorting failed entries first. The match names
    // are the session's logical spellings, so a relative name anchors at
    // the session cwd (path.rs anchor_at_session_cwd) — the glob ran in
    // the directory `cd` moved to, not the process cwd (rubash#2666: with
    // GLOBSORT=-mtime every stat failed after a `cd`, all keys collapsed
    // to the null stat, and the reversed name tiebreak surfaced as an
    // inverted GLOBSORT=±mtime order).
    let stats: Vec<(i64, i64, i64, i64)> = matches
        .iter()
        .map(|name| {
            let physical = anchor_at_session_cwd(shell_path_to_windows(name, env_vars), env_vars);
            match std::fs::metadata(&physical) {
                Ok(meta) => {
                    let size = meta.len() as i64;
                    let mtime = meta
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_nanos() as i64)
                        .unwrap_or(-1);
                    let atime = meta
                        .accessed()
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_nanos() as i64)
                        .unwrap_or(-1);
                    let ctime = meta
                        .created()
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_nanos() as i64)
                        .unwrap_or(-1);
                    (size, mtime, atime, ctime)
                }
                Err(_) => (-1, -1, -1, -1),
            }
        })
        .collect();
    // One locale resolution for the whole tie-break sort (rubash#681
    // slice b): byte order under the C collation, host collation
    // otherwise — identical results either way (see collation_is_c).
    let c_locale = crate::locale::collation_is_c();
    let name_cmp = |a: &str, b: &str| {
        if c_locale {
            if reverse {
                b.cmp(a)
            } else {
                a.cmp(b)
            }
        } else if reverse {
            crate::locale::strcoll_posixcmp(b, a)
        } else {
            crate::locale::strcoll_posixcmp(a, b)
        }
    };
    let indices: Vec<usize> = (0..matches.len()).collect();
    let mut sorted = indices;
    sorted.sort_by(|&ia, &ib| {
        let (na, nb) = (&matches[ia], &matches[ib]);
        let x = match base {
            SORT_SIZE | SORT_MTIME | SORT_ATIME | SORT_CTIME => {
                let key = |s: &(i64, i64, i64, i64)| match base {
                    SORT_SIZE => s.0,
                    SORT_MTIME => s.1,
                    SORT_ATIME => s.2,
                    _ => s.3,
                };
                let o = key(&stats[ia]).cmp(&key(&stats[ib]));
                if reverse {
                    o.reverse()
                } else {
                    o
                }
            }
            SORT_NUMERIC => {
                let va = all_digits(na);
                let vb = all_digits(nb);
                match (va, vb) {
                    (true, true) => {
                        let o = numeric_value(na).cmp(&numeric_value(nb));
                        if reverse {
                            o.reverse()
                        } else {
                            o
                        }
                    }
                    (false, false) => name_cmp(na, nb),
                    (true, false) => {
                        if reverse {
                            std::cmp::Ordering::Greater
                        } else {
                            std::cmp::Ordering::Less
                        }
                    }
                    (false, true) => {
                        if reverse {
                            std::cmp::Ordering::Less
                        } else {
                            std::cmp::Ordering::Greater
                        }
                    }
                }
            }
            // atime/blocks are not ported: no suite exercises them; fall back
            // to the name comparison (documented deviation).
            _ => name_cmp(na, nb),
        };
        // Ties fall back to the (possibly reversed) name comparison
        // (globsort_sizecmp / globsort_timecmp).
        if x == std::cmp::Ordering::Equal {
            name_cmp(na, nb)
        } else {
            x
        }
    });
    let ordered: Vec<String> = sorted.into_iter().map(|i| matches[i].clone()).collect();
    *matches = ordered;
}

fn all_digits(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
}

fn numeric_value(s: &str) -> u128 {
    s.chars().fold(0u128, |acc, c| {
        acc.wrapping_mul(10)
            .wrapping_add(c.to_digit(10).unwrap_or(0) as u128)
    })
}
