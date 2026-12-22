//! History timestamp parsing/formatting and HISTIGNORE fnmatch helpers.

use std::collections::HashMap;
use std::hash::BuildHasher;

use crate::history_expand::HistLookup;

/// lib/readline/history.c:304 history_get_time: the entry's stamp read
/// as a time — `#` followed by a strtol parse of the rest. strtol
/// consumes leading digits and ignores the remainder (`#12x` yields
/// 12); a missing `#`, no digits, or an ERANGE overflow all yield 0.
pub fn stamp_epoch(stamp: &str) -> i64 {
    let Some(text) = stamp.strip_prefix('#') else {
        return 0;
    };
    strtol_seconds(text)
}

/// strtol's base-10 prefix parse with this platform's long (i64)
/// range: skips leading whitespace, takes an optional sign, consumes
/// digits; overflow clamps the parse into the ERANGE case, reported
/// here as 0 like history_get_time does.
fn strtol_seconds(text: &str) -> i64 {
    let bytes = text.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() && bytes[index].is_ascii_whitespace() {
        index += 1;
    }
    let mut negative = false;
    if index < bytes.len() && (bytes[index] == b'+' || bytes[index] == b'-') {
        negative = bytes[index] == b'-';
        index += 1;
    }
    let mut value: i64 = 0;
    let mut digits = false;
    let mut overflow = false;
    while index < bytes.len() && bytes[index].is_ascii_digit() {
        digits = true;
        if !overflow {
            let digit = i64::from(bytes[index] - b'0');
            let next = if negative {
                value.checked_mul(10).and_then(|v| v.checked_sub(digit))
            } else {
                value.checked_mul(10).and_then(|v| v.checked_add(digit))
            };
            match next {
                Some(v) => value = v,
                None => overflow = true,
            }
        }
        index += 1;
    }
    if !digits || overflow {
        0
    } else {
        value
    }
}

/// builtins/history.def histtime: render one entry's stamp through
/// HISTTIMEFORMAT. A stamp that parses to a nonzero time localtime
/// can represent renders through strftime; a stamp that parses to 0
/// (or whose local year does not fit a C int) with non-empty text
/// renders `<stamp text>: invalid timestamp`; an entry carrying no
/// stamp at all renders `??`.
pub fn render_timestamp<S: BuildHasher>(
    stamp: Option<&str>,
    format: &str,
    env_vars: &HashMap<String, String, S>,
) -> String {
    let stamp = stamp.unwrap_or("");
    let epoch = stamp_epoch(stamp);
    if epoch != 0 {
        if let Some(rendered) =
            crate::builtins::printf::time::format_epoch_time_if_valid(format, epoch, env_vars)
        {
            return rendered;
        }
    }
    if !stamp.is_empty() {
        let shown = stamp.strip_prefix('#').unwrap_or(stamp);
        return format!("{shown}: invalid timestamp");
    }
    "??".to_string()
}

/// A point-in-time view of the list, satisfying the engine's HistLookup
/// (keeps the expand() borrow split clean).
pub(super) struct HistSnapshot {
    pub(super) base: usize,
    pub(super) lines: Vec<String>,
}

impl HistLookup for HistSnapshot {
    fn base(&self) -> usize {
        self.base
    }

    fn length(&self) -> usize {
        self.lines.len()
    }

    fn get(&self, offset: usize) -> Option<&str> {
        if offset >= self.base {
            self.lines.get(offset - self.base).map(String::as_str)
        } else {
            None
        }
    }
}

/// bashhist.c history_should_ignore: HISTIGNORE patterns are fnmatched
/// against the whole line; a literal ampersand in a pattern expands to the
/// previous entry before matching.
pub(super) fn history_should_ignore(line: &str, histignore: &str, previous: Option<&str>) -> bool {
    if histignore.is_empty() {
        return false;
    }
    for pattern in histignore.split(':') {
        let mut pattern = pattern.trim().to_string();
        if pattern.is_empty() {
            continue;
        }
        if pattern.contains('&') {
            let Some(previous) = previous else { continue };
            pattern = pattern.replace('&', previous);
        }
        if fnmatch(&pattern, line) {
            return true;
        }
    }
    false
}

/// A small full-string glob matcher (fnmatch without FNM_PATHNAME): star,
/// question mark, and bracket classes.
fn fnmatch(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    fnmatch_at(&p, 0, &t, 0)
}

fn fnmatch_at(p: &[char], mut pi: usize, t: &[char], mut ti: usize) -> bool {
    while pi < p.len() {
        match p[pi] {
            '*' => {
                // collapse consecutive stars
                while pi < p.len() && p[pi] == '*' {
                    pi += 1;
                }
                if pi == p.len() {
                    return true;
                }
                for skip in ti..=t.len() {
                    if fnmatch_at(p, pi, t, skip) {
                        return true;
                    }
                }
                return false;
            }
            '?' => {
                if ti >= t.len() {
                    return false;
                }
                pi += 1;
                ti += 1;
            }
            '[' => {
                if ti >= t.len() {
                    return false;
                }
                let mut j = pi + 1;
                let mut negate = false;
                if j < p.len() && (p[j] == '!' || p[j] == '^') {
                    negate = true;
                    j += 1;
                }
                let mut matched = false;
                let mut first = true;
                while j < p.len() && (p[j] != ']' || first) {
                    first = false;
                    if j + 2 < p.len() && p[j + 1] == '-' && p[j + 2] != ']' {
                        if t[ti] >= p[j] && t[ti] <= p[j + 2] {
                            matched = true;
                        }
                        j += 3;
                    } else {
                        if t[ti] == p[j] {
                            matched = true;
                        }
                        j += 1;
                    }
                }
                if j >= p.len() {
                    // unterminated class: treat the bracket literally
                    if t[ti] != '[' {
                        return false;
                    }
                    pi += 1;
                    ti += 1;
                    continue;
                }
                if matched == negate {
                    return false;
                }
                pi = j + 1;
                ti += 1;
            }
            c => {
                if ti >= t.len() || t[ti] != c {
                    return false;
                }
                pi += 1;
                ti += 1;
            }
        }
    }
    ti == t.len()
}
