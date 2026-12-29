//! The single getopt for builtins (Stage-2 project ④, D2).
//!
//! A state machine porting `builtins/bashgetopt.c:61-192`
//! (`internal_getopt`) — behavior ported, not code translated —
//! over the spec string the declaration table carries for the
//! builtin. One instance per call: GNU's global getopt state
//! (`reset_internal_getopt`) is dissolved by ownership, so nested
//! builtin calls each hold their own machine and there is no
//! save/restore protocol. The `getopts` builtin's `OPTIND` is user
//! visible state and unrelated to this machine.
//!
//! Spec syntax (same shape as GNU's): plain letters, `':'`
//! (required argument), `';'` (optional argument), `'#'` (numeric
//! argument, `valid_number` grammar), a leading `'+'` (plus mode:
//! `+x` words are option words too). A leading `':'` in a spec
//! (fc's `":e:lnrs"`) is inert — `bashgetopt.c` rejects the option
//! character `':'` before consulting the spec.
//!
//! The scan rules, from `bashgetopt.c`:
//!
//! * A word is an option word when it starts with `-` (or with
//!   `+` in plus mode) and has a second character (`ISOPT` /
//!   `NOTOPT`, `bashgetopt.c:36-37`); a bare `-` / `+` is an
//!   operand. Scanning stops at the first non-option word — there
//!   is no permutation in `internal_getopt`, POSIX mode or not
//!   (the file has no `posixly_correct` branch; the `posix`
//!   constructor bit is the hook project ② owns, and in Phase 0 it
//!   changes nothing — pinned by test).
//! * `--help` exactly (`ISHELP`, `common.h:27`) in option position
//!   yields `Help`; `--` exactly ends scanning (consumed).
//! * An option character absent from the spec (or `':'` itself)
//!   reports `"{sign}{char}: invalid option"` through the `Diag`
//!   and ends scanning (`End`, status `EX_USAGE`) — the `.def`
//!   loops' `default:` arm then prints usage and returns
//!   `EX_USAGE`, so only the first bad character is ever reported.
//! * `':'` / `';'`: an attached rest-of-word is the argument; else
//!   the next word is taken when it exists (for `':'` always; for
//!   `';'` only when it does not look like an option); else `';'`
//!   yields the option with no argument, while `':'` reports
//!   `"{errstr}: option requires an argument"` and ends.
//! * `'#'`: an attached rest-of-word starting with a digit is the
//!   argument; an attached non-digit yields the option with no
//!   argument and NO error; else the next word is taken when it
//!   exists and is a valid number, else `"{errstr}: numeric
//!   argument required"` is reported and scanning ends.
//!
//! `Grammar` / `NoScan` rows are never scanned: the first `next()`
//! returns `End` with all words as operands (their `--help`
//! behaviour, if any, is the `CHECK_HELPOPT` first-word check the
//! dispatcher performs per the row's `help_entry` bit — Phase 1).

use super::builtin_diag::{valid_number, Diag, DiagKind, EX_USAGE};
use super::builtin_table::{BuiltinRow, OptSpec};

/// One step of the option scan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OptEvent<'a> {
    /// An option character with no argument.
    Opt(u8),
    /// An option character with its argument.
    OptArg(u8, &'a str),
    /// `--help` in option position (`GETOPT_HELP`).
    Help,
    /// Scanning is over: `--` was consumed, the first non-option
    /// word arrived, the words ran out, or an error was reported
    /// (status `EX_USAGE` then). `operands()` gives the rest.
    End,
}

/// How an option character takes its argument, from the spec.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArgKind {
    None,
    Required,
    Optional,
    Numeric,
}

/// The option scanner for one builtin call.
///
/// Two lifetimes, deliberately: `'a` is the words/row/sink region
/// (everything the events and the `Diag` borrow), `'d` is the
/// borrow of the `Diag` itself. A single lifetime ties the diag
/// borrow's duration to the sink's, so a test (or a future caller)
/// that reads the `Diag`'s status after the scan cannot borrow it —
/// the borrow would last until the sink's last use. Splitting `'d`
/// lets the machine be dropped (or simply go dead) and the `Diag`
/// be read afterwards.
pub struct BuiltinOpt<'a, 'd> {
    words: &'a [String],
    diag: &'d mut Diag<'a>,
    /// The parsed spec: (option byte, argument kind) pairs, plus
    /// whether the spec opens with `'+'` (plus mode). Parsed into
    /// a fixed stack buffer at construction (`parse_spec_into`):
    /// the declare family's predicate probes construct this
    /// machine several times per call, and the earlier shared
    /// memoization put a global mutex lock + hash lookup on every
    /// construction — itself a measurable per-call tax on the
    /// fast builtins (E4, PR #2968). Only a spec too large for the
    /// buffer (none in the table; the longest carries 25 pairs)
    /// falls back to the memoized leaked parse (`parsed_spec`).
    spec: SpecPairs,
    plus: bool,
    /// Index of the word being scanned.
    index: usize,
    /// Byte offset within the current word (1 = just past the sign).
    sp: usize,
    /// Whether the scan has finished (an `End` was returned).
    done: bool,
    /// The option character that ended the scan in error
    /// (`list_optopt` in GNU's globals), or `None` if no error
    /// character has been seen. `set`'s scan switch reads it: an
    /// error on `'?'` itself maps to EXECUTION_SUCCESS
    /// (builtins/set.def:684-686).
    optopt: Option<u8>,
    /// The sign byte (`-` or `+`) of the word that produced the
    /// most recent event (`list_opttype` in GNU's globals).
    /// `set`'s `'i'` refusal builds its errstr from it
    /// (builtins/set.def:677-683).
    opttype: u8,
    /// Whether the row is scanned at all (`Getopt` rows only).
    scannable: bool,
    /// The POSIX-mode context bit (project ②'s hook; no effect in
    /// Phase 0 — `bashgetopt.c` has no POSIX branch).
    #[allow(dead_code)]
    posix: bool,
}

impl<'a, 'd> BuiltinOpt<'a, 'd> {
    pub fn new(
        row: &'a BuiltinRow,
        words: &'a [String],
        diag: &'d mut Diag<'a>,
        posix: bool,
    ) -> Self {
        let (spec, plus, scannable) = match row.opt_spec {
            OptSpec::Getopt(spec) => {
                let plus = spec.starts_with('+');
                let mut buffer = [(0, ArgKind::None); MAX_SPEC_PAIRS];
                let spec = match parse_spec_into(spec, &mut buffer) {
                    Some(len) => SpecPairs::Stack(buffer, len),
                    None => SpecPairs::Shared(parsed_spec(spec)),
                };
                (spec, plus, true)
            }
            OptSpec::Grammar | OptSpec::NoScan => (
                SpecPairs::Stack([(0, ArgKind::None); MAX_SPEC_PAIRS], 0),
                false,
                false,
            ),
        };
        BuiltinOpt {
            words,
            diag,
            spec,
            plus,
            index: 0,
            sp: 1,
            done: false,
            optopt: None,
            opttype: b'-',
            scannable,
            posix,
        }
    }

    /// The words after the scan point (`loptend`): the operands.
    /// After `Help`, the `--help` word itself is included (GNU's
    /// `loptend = lcurrent` on the help path); after an error, the
    /// word holding the error is skipped.
    pub fn operands(&self) -> &'a [String] {
        &self.words[self.index.min(self.words.len())..]
    }

    /// The option character that ended the scan in error
    /// (`list_optopt`), or `None` when the scan ended cleanly.
    pub fn optopt(&self) -> Option<u8> {
        self.optopt
    }

    /// The sign byte of the word that produced the most recent
    /// event (`list_opttype`): `b'-'` or `b'+'`.
    pub fn opttype(&self) -> u8 {
        self.opttype
    }

    /// The next scan step. Illegal characters, missing arguments
    /// and bad numeric arguments are reported through the `Diag`
    /// (status `EX_USAGE`) and yield `End`.
    pub fn next(&mut self) -> OptEvent<'a> {
        if self.done || !self.scannable {
            self.done = true;
            return OptEvent::End;
        }
        if self.index >= self.words.len() {
            self.done = true;
            return OptEvent::End;
        }
        let word = &self.words[self.index];
        if self.sp == 1 {
            // At a word boundary: decide whether this word is an
            // option word at all.
            if !is_option_word(word.as_bytes(), self.plus) {
                self.done = true;
                return OptEvent::End;
            }
            if word == "--help" {
                // ISHELP: the help word itself stays in operands().
                self.done = true;
                return OptEvent::Help;
            }
            if word == "--" {
                self.index += 1;
                self.sp = 1;
                self.done = true;
                return OptEvent::End;
            }
        }
        let bytes = word.as_bytes();
        let sign = bytes[0];
        self.opttype = sign;
        let c = bytes[self.sp];
        // An option character of ':' is always invalid, whatever
        // the spec says (bashgetopt.c:99).
        let kind = if c == b':' {
            None
        } else {
            self.spec
                .as_slice()
                .iter()
                .find(|(b, _)| *b == c)
                .map(|(_, k)| *k)
        };
        let Some(kind) = kind else {
            // Invalid: errstr is the sign + the one character.
            let errstr = format!("{}{}", sign as char, diagnostic_byte(c));
            self.optopt = Some(c);
            self.diag.error(DiagKind::InvalidOpt(errstr));
            debug_assert_eq!(self.diag.status(), EX_USAGE);
            self.advance_past_bad_char();
            self.done = true;
            return OptEvent::End;
        };
        match kind {
            ArgKind::None => {
                self.advance_sp();
                OptEvent::Opt(c)
            }
            ArgKind::Required | ArgKind::Optional => {
                // Attached rest-of-word is the argument.
                if self.sp + 1 < bytes.len() {
                    let arg = &word[self.sp + 1..];
                    self.index += 1;
                    self.sp = 1;
                    return OptEvent::OptArg(c, arg);
                }
                // Else the next word, when it exists (for ':'
                // always; for ';' only when it is not an option).
                let take_next = match self.words.get(self.index + 1) {
                    Some(next) => {
                        kind == ArgKind::Required || !is_option_word(next.as_bytes(), self.plus)
                    }
                    None => false,
                };
                if take_next {
                    let arg = &self.words[self.index + 1];
                    self.index += 2;
                    self.sp = 1;
                    return OptEvent::OptArg(c, arg);
                }
                if kind == ArgKind::Optional {
                    self.index += 1;
                    self.sp = 1;
                    return OptEvent::Opt(c);
                }
                let errstr = format!("{}{}", sign as char, diagnostic_byte(c));
                self.optopt = Some(c);
                self.diag.error(DiagKind::NeedArg(errstr));
                debug_assert_eq!(self.diag.status(), EX_USAGE);
                self.sp = 1;
                self.done = true;
                OptEvent::End
            }
            ArgKind::Numeric => {
                if self.sp + 1 < bytes.len() {
                    // Attached rest: a leading digit takes it as
                    // the argument; a non-digit yields no argument
                    // and no error (bashgetopt.c:145-153).
                    if bytes[self.sp + 1].is_ascii_digit() {
                        let arg = &word[self.sp + 1..];
                        self.index += 1;
                        self.sp = 1;
                        return OptEvent::OptArg(c, arg);
                    }
                    self.index += 1;
                    self.sp = 1;
                    return OptEvent::Opt(c);
                }
                match self.words.get(self.index + 1) {
                    Some(next) if valid_number(next).is_some() => {
                        let arg = &self.words[self.index + 1];
                        self.index += 2;
                        self.sp = 1;
                        OptEvent::OptArg(c, arg)
                    }
                    _ => {
                        let errstr = format!("{}{}", sign as char, diagnostic_byte(c));
                        self.optopt = Some(c);
                        self.diag.error(DiagKind::NeedNumArg(errstr));
                        debug_assert_eq!(self.diag.status(), EX_USAGE);
                        self.sp = 1;
                        self.done = true;
                        OptEvent::End
                    }
                }
            }
        }
    }

    /// Advance one character; at the end of the word move to the
    /// next word.
    fn advance_sp(&mut self) {
        let word = &self.words[self.index];
        self.sp += 1;
        if self.sp >= word.len() {
            self.index += 1;
            self.sp = 1;
        }
    }

    /// Advance past a bad option character (`bashgetopt.c:99-105`).
    /// The operands then start after the error word (GNU's
    /// `loptend` after an error points one word further when the
    /// bad character ended the word — unobservable, since the
    /// builtin returns `EX_USAGE` without consulting it — so the
    /// machine takes the uniform "after the error word" reading).
    fn advance_past_bad_char(&mut self) {
        self.index += 1;
        self.sp = 1;
    }
}

/// Whether this builtin call carries `--help` in option position —
/// the one shared CHECK_HELPOPT / CASE_HELPOPT decision for every
/// builtin (rubash#2753).
///
/// GNU has no per-builtin help logic: `internal_getopt`
/// (`builtins/bashgetopt.c:61-192`) returns `GETOPT_HELP` when it
/// meets the `--help` word during the option scan, and the
/// `Grammar` / `NoScan` builtins test the first word with
/// `CHECK_HELPOPT` (`builtins/common.h:29-36`). This helper replays
/// exactly that decision from the declaration-table row, so a caller
/// (the dispatch gate) does not re-implement any builtin's parser:
///
/// * `help_entry == false` rows (`:`, `true`, `false`, `echo`,
///   `test`, `[`, `env`) never take the help path — `--help` is an
///   operand or ignored there (oracle-probed; see builtin_table.rs).
/// * `Grammar` / `NoScan` rows follow `CHECK_HELPOPT`: only a first
///   word of exactly `--help` counts (`kill -l --help` lists signals;
///   `let x=1 --help` evaluates both words).
/// * `Getopt` rows drive a throwaway `BuiltinOpt` over the words
///   with the diagnostics sunk into a scratch buffer: the scan is
///   the same machine the migrated handlers run, so option
///   arguments are consumed exactly as GNU consumes them (`read -p
///   --help` takes `--help` as the prompt, `wait -p --help` as the
///   variable name — neither is a help request), an invalid option
///   or a missing argument before `--help` ends the scan in error
///   (GNU's loop returns `EX_USAGE` there and never reaches the
///   help word), and `--` or the first operand ends it cleanly.
/// * `local` is the one `Getopt` row whose `.def` does NOT run the
///   getopt loop unconditionally: `local_builtin`
///   (builtins/declare.def:126-141) catches a straight first-word
///   `--help` itself and otherwise refuses outside a function
///   before any scanning, so `local -p --help` at top level is the
///   context error, not help. It therefore takes the first-word
///   rule like a `CHECK_HELPOPT` row.
pub(crate) fn help_opt_requested(row: &BuiltinRow, words: &[String]) -> bool {
    if !row.help_entry {
        return false;
    }
    match row.opt_spec {
        OptSpec::Grammar | OptSpec::NoScan => words.first().map(String::as_str) == Some("--help"),
        OptSpec::Getopt(_) => {
            if row.name == "local" {
                return words.first().map(String::as_str) == Some("--help");
            }
            let mut sink = Vec::new();
            let mut diag = Diag::new(row, &mut sink);
            let mut opt = BuiltinOpt::new(row, words, &mut diag, false);
            loop {
                match opt.next() {
                    OptEvent::Help => return true,
                    OptEvent::End => return false,
                    OptEvent::Opt(_) | OptEvent::OptArg(_, _) => {}
                }
            }
        }
    }
}

/// Render one option byte for a diagnostic string. The byte comes
/// from user argv, so it can be a UTF-8 continuation byte (>= 0x80)
/// and must never be widened with `as char` — that Latin-1 widening
/// is exactly what `scripts/check-utf8-boundary-hygiene.sh` guards.
/// ASCII bytes render as themselves (so every covered diagnostic is
/// byte-identical to the `as char` form); a non-ASCII byte degrades
/// to U+FFFD, the codebase's standard lossy rendering for arbitrary
/// bytes in a `String` (cf. `command_substitution.rs`, `identity.rs`).
/// (GNU echoes the raw byte here — `enable -$'\xa0'` prints the
/// 0xA0 byte — so a non-ASCII invalid-option byte is a pre-existing
/// diagnostic corner either way, not something this helper newly
/// diverges on.)
fn diagnostic_byte(byte: u8) -> String {
    String::from_utf8_lossy(&[byte]).into_owned()
}

/// `ISOPT` / `NOTOPT` (`bashgetopt.c:36-37`): a word is an option
/// word when it starts with `-` (or `+` in plus mode) and has a
/// second character. A bare `-` / `+` is an operand.
pub(super) fn is_option_word(word: &[u8], plus: bool) -> bool {
    if word.len() < 2 {
        return false;
    }
    word[0] == b'-' || (plus && word[0] == b'+')
}

/// The length of the option region at the head of `words`: the
/// maximal prefix of option words. `internal_getopt` stops the
/// scan before the first non-option word (`bashgetopt.c:77-84`),
/// before `--` (consumed as the delimiter), and before `--help`
/// (GETOPT_HELP ends the scan with the word itself left in
/// `loptend`); the region ends at the same three boundaries, so
/// `words[..option_region_end(words, plus)]` is exactly the set of
/// words a GNU scan reads option letters from, and every word from
/// the returned index on is an operand (plus the `--` delimiter
/// itself when the region ended there).
///
/// Every declare-family scan that reads option letters off the raw
/// word list — instead of driving the machine above — must bound
/// itself to this prefix: a word like `-i` behind an operand is a
/// NAME in GNU, and a scan that roams past the first operand
/// misreads it as an option (rubash#3338). The family specs
/// (declare's `+acfgilnprtuxAFGI`, unset's `fnv`) are flag-only —
/// no option takes an argument — so no word inside the region
/// consumes a following word, and a pure prefix computation is
/// the whole rule.
pub(super) fn option_region_end(words: &[String], plus: bool) -> usize {
    let mut end = 0;
    for word in words {
        if word == "--" || word == "--help" {
            break;
        }
        if !is_option_word(word.as_bytes(), plus) {
            break;
        }
        end += 1;
    }
    end
}

/// Capacity of the stack parse buffer (`parse_spec_into`): the
/// longest spec in the builtin table (`complete`'s) carries 25
/// pairs, so 64 leaves wide headroom; the table-walk test in this
/// module pins that every row spec fits.
const MAX_SPEC_PAIRS: usize = 64;

/// A parsed spec: the (option byte, argument kind) pairs of one
/// row's spec string, held either in the machine's own stack
/// buffer (the universal case) or, for a spec too large for the
/// buffer, in the memoized leaked slice (`parsed_spec`).
enum SpecPairs {
    Stack([(u8, ArgKind); MAX_SPEC_PAIRS], usize),
    Shared(&'static [(u8, ArgKind)]),
}

impl SpecPairs {
    fn as_slice(&self) -> &[(u8, ArgKind)] {
        match self {
            SpecPairs::Stack(buffer, len) => &buffer[..*len],
            SpecPairs::Shared(slice) => slice,
        }
    }
}

/// Parse a spec string into (option byte, argument kind) pairs,
/// writing them into `out`; returns the pair count, or `None`
/// when the spec carries more pairs than the buffer holds. The
/// parse mirrors `parse_spec` step for step: a leading `'+'`
/// enables plus mode and is not an option; the `':'` / `';'` /
/// `'#'` after a letter sets its argument kind; a `':'` where a
/// letter is expected (fc's leading one) is skipped as inert.
fn parse_spec_into(spec: &str, out: &mut [(u8, ArgKind); MAX_SPEC_PAIRS]) -> Option<usize> {
    let bytes = spec.as_bytes();
    let mut n = 0;
    let mut i = 0;
    if bytes.first() == Some(&b'+') {
        i = 1;
    }
    while i < bytes.len() {
        let c = bytes[i];
        if c == b':' {
            // A ':' where an option letter is expected (only the
            // leading one, in practice) is not an option.
            i += 1;
            continue;
        }
        let kind = match bytes.get(i + 1) {
            Some(b':') => {
                i += 1;
                ArgKind::Required
            }
            Some(b';') => {
                i += 1;
                ArgKind::Optional
            }
            Some(b'#') => {
                i += 1;
                ArgKind::Numeric
            }
            _ => ArgKind::None,
        };
        if n >= MAX_SPEC_PAIRS {
            return None;
        }
        out[n] = (c, kind);
        n += 1;
        i += 1;
    }
    Some(n)
}

/// The oversized-spec fallback: `parse_spec` memoized per distinct
/// spec string — the parse is a pure function of the row's static
/// spec, so it is computed once and the result leaked into a
/// shared slice. Bounded by the number of distinct row specs (one
/// per builtin). Steady-state constructions never reach this (see
/// `parse_spec_into`); it exists so a hypothetical spec larger
/// than the stack buffer still parses exactly as before.
fn parsed_spec(spec: &'static str) -> &'static [(u8, ArgKind)] {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    static CACHE: OnceLock<Mutex<HashMap<&'static str, &'static [(u8, ArgKind)]>>> =
        OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    let mut cache = cache
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(hit) = cache.get(spec) {
        return hit;
    }
    let parsed: &'static [(u8, ArgKind)] = Box::leak(parse_spec(spec).into_boxed_slice());
    cache.insert(spec, parsed);
    parsed
}

fn parse_spec(spec: &str) -> Vec<(u8, ArgKind)> {
    let bytes = spec.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    if bytes.first() == Some(&b'+') {
        i = 1;
    }
    while i < bytes.len() {
        let c = bytes[i];
        if c == b':' {
            // A ':' where an option letter is expected (only the
            // leading one, in practice) is not an option.
            i += 1;
            continue;
        }
        let kind = match bytes.get(i + 1) {
            Some(b':') => {
                i += 1;
                ArgKind::Required
            }
            Some(b';') => {
                i += 1;
                ArgKind::Optional
            }
            Some(b'#') => {
                i += 1;
                ArgKind::Numeric
            }
            _ => ArgKind::None,
        };
        out.push((c, kind));
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests;
