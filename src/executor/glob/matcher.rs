//! `GLOBIGNORE` filtering and GNU `lib/glob` pathname pattern matching.

use super::*;

mod engine;

pub(super) use engine::gmatch;

mod globignore;

pub(super) use globignore::{
    apply_globignore, globignore_assigned, globignore_patterns, synthetic_dot_names,
};

// ===== GNU pathname-expansion match engine (lib/glob) ======================

/// Rubash's in-word quote marker (bash CTLESC): the next character is quoted
/// data, not a pattern character.
const CTLESC: char = crate::executor::markers::CTLESC;

const STACK_ALT_CAP: usize = 8;

/// Stack-backed slice list for top-level extglob alternatives, avoiding heap
/// allocation for groups with up to 8 alternatives.
pub(super) enum TopAlternatives<'a> {
    Inline {
        buf: [&'a [char]; STACK_ALT_CAP],
        len: usize,
    },
    Heap(Vec<&'a [char]>),
}

impl<'a> TopAlternatives<'a> {
    #[inline]
    pub(super) fn as_slice(&self) -> &[&'a [char]] {
        match self {
            Self::Inline { buf, len } => &buf[..*len],
            Self::Heap(vec) => vec.as_slice(),
        }
    }

    #[inline]
    fn push(&mut self, slice: &'a [char]) {
        match self {
            Self::Inline { buf, len } => {
                if *len < STACK_ALT_CAP {
                    buf[*len] = slice;
                    *len += 1;
                } else {
                    let mut vec = Vec::with_capacity(STACK_ALT_CAP * 2);
                    vec.extend_from_slice(&buf[..*len]);
                    vec.push(slice);
                    *self = Self::Heap(vec);
                }
            }
            Self::Heap(vec) => vec.push(slice),
        }
    }
}

/// Port of pathexp.c unquoted_glob_pattern_p (pathexp.c:66-134): the shell-side
/// decision of whether a word is a pathname pattern. Implements POSIX 2.13.3:
/// an unquoted `/` cannot appear in a bracket expression, so `[qwe/qwe]` and
/// `[qwe/` are literal words, not patterns (glob7.tests). Quoted characters
/// (CTLESC-marked) are never special.
pub(super) fn unquoted_glob_pattern_p(string: &str, extended_glob: bool) -> bool {
    if string.is_ascii() && !CTLESC.is_ascii() {
        let bytes = string.as_bytes();
        let mut i = 0usize;
        let mut open = 0usize;
        while i < bytes.len() {
            let b = bytes[i];
            i += 1;
            match b {
                b'?' | b'*' => return true,
                b'[' => open += 1,
                b']' => {
                    if open > 0 {
                        return true;
                    }
                }
                b'/' => {
                    if open > 0 {
                        open = 0;
                    }
                }
                b'+' | b'@' | b'!' => {
                    if extended_glob && bytes.get(i) == Some(&b'(') {
                        return true;
                    }
                }
                b'\\' => {
                    // An unquoted backslash quotes (hides) the next character.
                    if i >= bytes.len() {
                        return false;
                    }
                    i += 1;
                }
                _ => {}
            }
        }
        return false;
    }

    let mut iter = string.chars().peekable();
    let mut open = 0usize;
    while let Some(c) = iter.next() {
        match c {
            '?' | '*' => return true,
            '[' => open += 1,
            ']' => {
                if open > 0 {
                    return true;
                }
            }
            '/' => {
                if open > 0 {
                    open = 0;
                }
            }
            '+' | '@' | '!' => {
                if extended_glob && iter.peek() == Some(&'(') {
                    return true;
                }
            }
            '\\' => {
                if iter.peek() == Some(&CTLESC) {
                    iter.next();
                    if iter.peek() == Some(&CTLESC) {
                        iter.next();
                    }
                } else if iter.next().is_none() {
                    // An unquoted backslash quotes (hides) the next character.
                    return false;
                }
            }
            CTLESC => {
                if iter.next().is_none() {
                    return false;
                }
            }
            _ => {}
        }
    }
    false
}

/// Which leading-dot rule is in force while matching a pathname component
/// (glob.c:774: FNM_PERIOD when dotglob is off, FNM_DOTDOT when on).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DotMode {
    /// The leading-dot flags have been dropped (sm_loop.c xflags): no guard.
    Off,
    /// dotglob off: a leading `.` in the name must be matched by a literal
    /// pattern dot; `*` and `?` can never match it (sm_loop.c:104,150).
    Period,
    /// dotglob on: `*`/`?` match dotfiles but never exactly `.` or `..`
    /// (sm_loop.c:114,160).
    DotDot,
}

fn is_dot_or_dotdot(name: &str) -> bool {
    name == "." || name == ".."
}

/// smatch.c SDOT_OR_DOTDOT: the name starting at `n` is exactly `.` or `..`.
fn sdot_or_dotdot_at(name: &[char], n: usize) -> bool {
    name.get(n) == Some(&'.')
        && (name.len() == n + 1 || (name.get(n + 1) == Some(&'.') && name.len() == n + 2))
}

/// True when the pattern begins with a literal dot as glob.c skipname counts
/// it (glob.c:271-272,287-288): a raw `.` or an escaped `\.`. GNU sees the
/// escaped form as `\` + `.` because shell_glob_filename re-quotes the word
/// with quote_string_for_globbing (pathexp.c:447-453), translating the
/// lexer's CTLESC back to a backslash — so the CTLESC-quoted dot counts too.
fn pattern_leading_dot(pattern: &[char]) -> bool {
    match pattern.first() {
        Some('.') => true,
        Some(&c) if c == '\\' || c == CTLESC => pattern.get(1) == Some(&'.'),
        _ => false,
    }
}

/// Find the `)` closing the extglob group whose `(` is at `open_idx`, with
/// PATSCAN semantics (sm_loop.c): backslash/CTLESC escapes, bracket nesting
/// (including a leading `!`/`^` and POSIX `[:...:]`/`[. .]`/`[= =]` spans) and
/// paren nesting are respected. Returns the index of the closing `)`.
fn patscan_group_end(pattern: &[char], open_idx: usize) -> Option<usize> {
    let mut pnest = 0i32;
    let mut bnest = 0i32;
    let mut bfirst: Option<usize> = None;
    let mut i = open_idx + 1;
    while i < pattern.len() {
        let c = pattern[i];
        if matches!(c, '\\' | CTLESC) {
            i += 2;
            continue;
        }
        match c {
            '[' => {
                if bnest == 0 {
                    let mut first = i + 1;
                    if matches!(pattern.get(first), Some('!') | Some('^')) {
                        first += 1;
                    }
                    bfirst = Some(first);
                    bnest += 1;
                } else if matches!(pattern.get(i + 1), Some(':') | Some('.') | Some('=')) {
                    // POSIX sub-bracket span: skip to its terminator.
                    let open = pattern[i + 1];
                    let mut j = i + 2;
                    while j + 1 < pattern.len() {
                        if pattern[j] == open && pattern[j + 1] == ']' {
                            i = j + 1;
                            break;
                        }
                        j += 1;
                    }
                }
            }
            ']' => {
                if bnest > 0 && bfirst != Some(i) {
                    bnest -= 1;
                    bfirst = None;
                }
            }
            '(' => {
                if bnest == 0 {
                    pnest += 1;
                }
            }
            ')' if bnest == 0 => {
                if pnest <= 0 {
                    return Some(i);
                }
                pnest -= 1;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// Split an extglob group body on top-level `|` (PATSCAN with delim '|'):
/// escapes, brackets and nested parens are respected. Empty alternatives are
/// kept (`@(|foo)` has a first alternative that matches the empty string).
fn split_top_alternatives<'a>(body: &'a [char]) -> TopAlternatives<'a> {
    let mut result = TopAlternatives::Inline {
        buf: [&[]; STACK_ALT_CAP],
        len: 0,
    };
    let mut seg_start = 0usize;
    let mut pnest = 0i32;
    let mut bnest = 0i32;
    let mut bfirst: Option<usize> = None;
    let mut i = 0usize;
    while i < body.len() {
        let c = body[i];
        if matches!(c, '\\' | CTLESC) {
            i += 2;
            continue;
        }
        match c {
            '[' => {
                if bnest == 0 {
                    let mut first = i + 1;
                    if matches!(body.get(first), Some('!') | Some('^')) {
                        first += 1;
                    }
                    bfirst = Some(first);
                    bnest += 1;
                }
            }
            ']' => {
                if bnest > 0 && bfirst != Some(i) {
                    bnest -= 1;
                    bfirst = None;
                }
            }
            '(' => {
                if bnest == 0 {
                    pnest += 1;
                }
            }
            ')' => {
                if bnest == 0 && pnest > 0 {
                    pnest -= 1;
                }
            }
            '|' if bnest == 0 && pnest == 0 => {
                result.push(&body[seg_start..i]);
                seg_start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    result.push(&body[seg_start..]);
    result
}

/// True when the pattern starts with an extglob operator followed by `(`.
fn extglob_at(pattern: &[char], p: usize) -> bool {
    matches!(pattern.get(p), Some('+' | '*' | '?' | '@' | '!')) && pattern.get(p + 1) == Some(&'(')
}

/// Port of glob.c skipname (glob.c:256-292) plus extglob_skipname
/// (glob.c:190-253): the directory-scan pre-filter deciding whether a dirent
/// is even considered. Returns true when the name must be skipped.
pub(super) fn skipname(
    pattern: &[char],
    name: &str,
    dot_mode: DotMode,
    globskipdots: bool,
) -> bool {
    if extglob_at(pattern, 0) {
        return extglob_skipname(pattern, name, dot_mode, globskipdots);
    }
    if globskipdots && is_dot_or_dotdot(name) {
        return true;
    }
    if pattern_leading_dot(pattern) {
        return false;
    }
    let first = match name.as_bytes().first() {
        Some(&b) => b,
        None => return false,
    };
    if first != b'.' {
        return false;
    }
    match dot_mode {
        // glob.c:271-274: with dotglob on only `.`/`..` require a literal dot.
        DotMode::DotDot => is_dot_or_dotdot(name),
        // glob.c:287-289: with dotglob off every dotfile requires one.
        DotMode::Period | DotMode::Off => true,
    }
}

/// Port of glob.c extglob_skipname (glob.c:190-253).
fn extglob_skipname(pattern: &[char], name: &str, dot_mode: DotMode, globskipdots: bool) -> bool {
    let op = pattern[0];
    let wild = op == '*' || op == '?';
    let Some(close) = patscan_group_end(pattern, 1) else {
        // Invalid extglob pattern: glob.c returns 0 (do not skip).
        return false;
    };
    let inner = &pattern[2..close];
    let after = &pattern[close + 1..];
    let alternatives_storage = split_top_alternatives(inner);
    let alternatives = alternatives_storage.as_slice();

    // glob.c:209-218: a whole-pattern group with a single alternative
    // recurses on that alternative (the GX_NEGATE flag is ignored by
    // skipname, so negation does not change dot visibility here).
    if after.is_empty() && alternatives.len() == 1 {
        return skipname(alternatives[0], name, dot_mode, globskipdots);
    }

    // glob.c:225-242: if any alternative says "do not skip", we do not skip.
    for alt in alternatives {
        if !skipname(alt, name, dot_mode, globskipdots) {
            return false;
        }
    }

    // glob.c:249-250: `*()`/`?()` can match zero occurrences, so a pattern
    // with trailing characters checks the trailing part with the original
    // flags. `!(bar).foo` (wild == false) falls through and skips dotfiles,
    // while `*(bar).foo` / `?(bar).foo` make them visible again.
    if wild && !after.is_empty() {
        return skipname(after, name, dot_mode, globskipdots);
    }
    true
}
