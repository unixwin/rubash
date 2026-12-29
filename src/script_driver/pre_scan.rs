#[path = "pre_scan_modes.rs"]
mod modes;

use modes::line_enables_history;
pub use modes::{script_may_toggle_verbose, script_uses_aliases, script_uses_runtime_parse_gates};

/// bashhist.c: does this script turn history on? Detects the long-form
/// option (set -o history / -o histexpand) and the short flag cluster
/// containing -H, which is how the histexp tests enable expansion.
///
/// The scan is a whitelist admission like script_uses_aliases: it may
/// over-admit (a `set -o history` inside a string takes the grouped
/// driver too — slower, never wrong), but it must not under-admit.
/// GNU's reader is incremental, so a `set` in ANY command position —
/// line start, or after `;`/`&`/`|`/`(` — enables history for every
/// later line. The old line-initial-only scan missed
/// `shopt -s histverify; set -o history; set -H` (rubash#1072): the
/// script fell to the whole-file fast path, which does no history
/// processing at all, so `!!` stayed literal and histverify was moot.
pub fn script_uses_history(contents: &str) -> bool {
    contents.lines().any(line_enables_history)
}

/// rubash#2960: over-admitting routing scan in the
/// `script_uses_history` shape — the script may leave `onecmd`
/// standing (`set -t`, a bundled `-…t…`, `set -o onecmd`), or it
/// may run a `.`/`source`/`eval` unit whose body sets the flag
/// where a text scan cannot see it. Such scripts take the grouped
/// reader, whose per-unit consultation (Executor::onecmd_reader_
/// stop) adjudicates the live state after every unit; the
/// whole-file fast path has no unit boundary to consult at. A false
/// positive only costs the incremental driver; a missed vector
/// (the flag smuggled through a variable, `set $flags`) leaves the
/// run on the fast path with the flag unhonored — the same
/// admitted-miss class as the history scan's.
pub fn script_may_set_onecmd(contents: &str) -> bool {
    contents.lines().any(line_may_set_onecmd)
}

fn line_may_set_onecmd(line: &str) -> bool {
    let bytes = line.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let boundary = i == 0
            || matches!(
                bytes[i - 1],
                b' ' | b'\t' | b';' | b'&' | b'|' | b'(' | b'{'
            );
        if boundary {
            // A `.` in command position sources a file whose body
            // can set the flag invisibly to this scan.
            if bytes[i] == b'.' && dot_is_command_position(bytes, i) {
                return true;
            }
            for word in ["set", "eval", "source"] {
                let w = word.as_bytes();
                if bytes.len() - i >= w.len()
                    && &bytes[i..i + w.len()] == w
                    && (i + w.len() == bytes.len()
                        || matches!(bytes[i + w.len()], b' ' | b'\t' | b';' | b'&' | b'|'))
                {
                    // An eval/source body can set the flag where the
                    // scan cannot see it; the reader consultation
                    // after their unit is what GNU adjudicates.
                    if word != "set" {
                        return true;
                    }
                    if set_args_may_set_onecmd(&line[i + w.len()..])
                        || set_option_words_contain(&line[i + w.len()..], "onecmd")
                    {
                        return true;
                    }
                }
            }
        }
        i += 1;
    }
    false
}

/// The `.` at `i` is a sourcing command (not a path or argument
/// dot) when, walking back over blanks, it sits at the start of
/// the line or right behind a command separator.
fn dot_is_command_position(bytes: &[u8], i: usize) -> bool {
    if i + 1 < bytes.len() && !matches!(bytes[i + 1], b' ' | b'\t') {
        return false;
    }
    let mut j = i;
    while j > 0 && matches!(bytes[j - 1], b' ' | b'\t') {
        j -= 1;
    }
    j == 0 || matches!(bytes[j - 1], b';' | b'&' | b'|' | b'(' | b'{')
}

/// A word of a `set` command's arguments that GNU's option scan can
/// reach, in order, tagged by role. The walk models the pre-scan
/// (builtins/set.def:671-691, `internal_getopt` with optflags
/// `"+<flags>o;"`, flags.c:372-382) together with the apply loop's
/// `o` arm (set.def:737-762):
///
/// * `--` and a lone `-` end option interpretation (bashgetopt.c
///   returns the end-of-options marker; the apply loop stops there
///   too) — rubash#3410: everything after them is positional.
/// * A `-`/`+` word is a flag bundle; every `o` in it consumes one
///   following word as the option name, but only when that word is
///   not itself an option word (a dash word is scanned as a bundle
///   in its own right — `set -o -t` sets onecmd via the `-t`).
/// * The first non-option word that no `o` consumed ends option
///   interpretation (`set foo -t` leaves `-t` positional).
/// * `++` is skipped, never a bundle: the validation pass rejects
///   it before anything applies.
///
/// Words past the stop point are never returned, so no caller can
/// mistake a positional for a flag again.
#[derive(Clone, Copy, PartialEq, Eq)]
enum SetWordRole {
    /// A `-`/`+` flag bundle.
    Bundle,
    /// A word consumed as an `-o`/`+o` option name.
    Operand,
}

fn set_option_words(args: &str) -> Vec<(&str, SetWordRole)> {
    let mut words = Vec::new();
    let mut operands_due = 0usize;
    for token in args.split(|c: char| c.is_whitespace() || matches!(c, ';' | '&' | '|')) {
        if token.is_empty() {
            continue;
        }
        if operands_due > 0 {
            if token.starts_with('-') || token.starts_with('+') {
                // Not consumed: a dash word is a bundle, and the
                // `o` that waited for a name prints the table
                // instead — no later `o` consumes this word either.
                operands_due = 0;
            } else {
                operands_due -= 1;
                words.push((token, SetWordRole::Operand));
                continue;
            }
        }
        if token == "--" || token == "-" {
            break;
        }
        if token.starts_with('-') || token.starts_with('+') {
            if token.starts_with("++") {
                continue;
            }
            let body = &token[1..];
            operands_due += body.chars().filter(|c| *c == 'o').count();
            words.push((token, SetWordRole::Bundle));
            continue;
        }
        break;
    }
    words
}

/// Whether the option name `needle` appears in a `set` command's
/// option region — inside a flag bundle (`set -oonecmd`) or as an
/// `-o` operand (`set -o onecmd`). The old bare-substring check
/// fired for the name anywhere on the line, including past `--`
/// (`set -- -o onecmd`) and in comments; the option region is the
/// only place the name can act (rubash#3410).
fn set_option_words_contain(args: &str, needle: &str) -> bool {
    set_option_words(args)
        .iter()
        .any(|(word, _)| word.contains(needle))
}

fn set_args_may_set_onecmd(args: &str) -> bool {
    // A flag bundle carrying `t` in any position counts:
    // GNU's apply loop walks the bundle letter by letter
    // (builtins/set.def:726-766), and an `o` takes its
    // option name from the NEXT WORD, never from the bundle
    // remainder (set.def:737-762) — after listing options
    // (no next word) or setting the named option it
    // CONTINUES with the next letter, so `set -ot` sets
    // onecmd AND lists the option table (verified against
    // GNU bash 5.3.20: `FLAGS=htBc`, table printed), the
    // same letter-by-letter rule the verbose scanner
    // already uses for `set -ov`. The old `split('o')`
    // truncation assumed the rest was swallowed as the
    // option name; it is not. A false positive (an `o`
    // whose next word is an invalid option name aborts
    // before the `t`, or a bundle the validation pass
    // rejects) only costs the incremental driver.
    //
    // rubash#3410: the walk stops at `--` (and at a lone `-`,
    // and at the first non-option word) — a `t` bundle past
    // the stop point is a positional parameter, never a flag.
    set_option_words(args).iter().any(|(word, role)| {
        *role == SetWordRole::Bundle && word.starts_with('-') && word[1..].contains('t')
    })
}
