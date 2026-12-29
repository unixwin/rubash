use super::*;
use crate::executor::builtin_opt::{BuiltinOpt, OptEvent};
use crate::executor::builtin_table::{builtin_table_row, BuiltinRow, OptSpec};

/// Scan a declare/typeset command line the way GNU's internal getopt
/// scans it (declare.def DECLARE_OPTS "acfgilnprtuxAFGI"): every
/// `-`/`+` word contributes its letters in order, up to a `--`
/// terminator or the first letter outside the option set — getopt
/// reports that letter and the scan goes no further. Returns the valid
/// letters seen and the first invalid letter, if any. Substring tests
/// like `word.contains('f')` mistake operand text for options — the
/// word `--badflag` contains both `f` and `a`, which routed plain
/// `declare --badflag` into the function path and reported `-a`
/// (rubash#1259).
/// Pair each subscript-rewritten declare operand with its written form
/// (see WrittenOperandHints in builtins::declare): right after
/// rewrite_declare_operand_subscripts the two lists are positionally
/// aligned, so zip them and keep only the operands the rewrite actually
/// changed, keyed by the rewritten `name[subscript]` prefix.
pub(super) fn declare_written_operand_hints(
    written_args: &[String],
    rewritten_args: &[String],
) -> crate::builtins::declare::WrittenOperandHints {
    let mut hints = crate::builtins::declare::WrittenOperandHints::default();
    for (written, rewritten) in written_args.iter().zip(rewritten_args.iter()) {
        if written != rewritten {
            if let Some(key) = crate::builtins::declare::element_word_prefix(rewritten) {
                hints.entry(key).or_default().push_back(written.clone());
            }
        }
    }
    hints
}

/// The declare-family option letters, derived from the table
/// row (D1 — the spec IS the table, declare.def:145
/// `DECLARE_OPTS "+acfgilnprtuxAFGI"`), never a hand-copied
/// constant: rubash#2582 was three hand-copied tables disagreeing
/// in both directions. The row's spec string carries its leading
/// `+` (plus mode); the letters are everything after it.
pub(in crate::executor) fn declare_option_letters() -> &'static str {
    let Some(row) = builtin_table_row("declare") else {
        return "";
    };
    match row.opt_spec {
        OptSpec::Getopt(spec) => spec.trim_start_matches(['+', '-']),
        _ => "",
    }
}

/// Whether a declare-family invocation carries NAME operands (as
/// opposed to only option clusters): the walk mirrors
/// declare_option_scan's stop rules — `--` ends the option run and
/// every later word is an operand, a lone `-`/`+` is an operand, and
/// any word that does not open an option cluster is an operand.
pub(super) fn declare_invocation_has_operands(args: &[String]) -> bool {
    let mut options_open = true;
    for arg in args {
        if options_open && arg == "--" {
            options_open = false;
            continue;
        }
        if options_open && (arg.starts_with('-') || arg.starts_with('+')) && arg.len() > 1 {
            continue;
        }
        return true;
    }
    false
}

/// Scan the option region of a declare-family invocation with the
/// row's own machine: BuiltinOpt stops at the first non-option word
/// exactly like GNU internal_getopt, so `-f` after an operand is an
/// operand, never a diversion (the old `scan_declare_options`
/// skipped operands and kept scanning). Returns the (letter, set?)
/// pairs seen in the option region, in order, plus the first
/// invalid letter, if any. The invalid letter is rendered lossy
/// (U+FFFD for a non-ASCII byte, the codebase's standard rendering
/// — cf. `builtin_opt::diagnostic_byte`): it comes from user argv
/// and must never be widened with `as char`. Diagnostics go to a
/// discard sink: the callers that REPORT an invalid letter (the
/// function face, the local validator) do so themselves from the
/// returned value.
pub(super) fn declare_option_scan(
    row: &'static BuiltinRow,
    args: &[String],
) -> (Vec<(char, bool)>, Option<String>) {
    // Fast path: when the row's spec takes no option arguments
    // (no `:`/`;`/`#` kinds), the machine is a pure byte scan —
    // every event is a flag letter, `OptArg` cannot occur, and the
    // scan below reproduces the machine's stop rules exactly
    // (option-word gate, `--help`, `--`, first invalid byte ends
    // the scan with that byte as `optopt`). This predicate runs
    // several times per declare-family call (the function-face
    // gate, the allexport post-pass, `local`), and constructing
    // the full machine + a discard Diag for it was a measurable
    // per-call tax (E4, PR #2968). Specs with argument kinds keep
    // the machine path.
    if let OptSpec::Getopt(spec) = row.opt_spec {
        if let Some(scanned) = scan_flag_only_spec(spec, args) {
            return scanned;
        }
    }
    let mut sink = Vec::new();
    let mut diag = Diag::new(row, &mut sink);
    let mut opt = BuiltinOpt::new(row, args, &mut diag, false);
    let mut letters = Vec::new();
    loop {
        match opt.next() {
            OptEvent::Opt(c) => letters.push((c as char, opt.opttype() == b'-')),
            OptEvent::OptArg(_, _) => {}
            OptEvent::Help | OptEvent::End => break,
        }
    }
    (
        letters,
        opt.optopt()
            .map(|c| String::from_utf8_lossy(&[c]).into_owned()),
    )
}

/// The byte-scan form of `declare_option_scan` for a flag-only
/// spec (see the fast path there): returns the (letter, set?)
/// pairs in scan order and the first invalid byte rendered lossy,
/// or `None` when the spec is not flag-only (an argument-kind
/// marker is present) and the caller must use the machine.
// nested aggregate named by its use sites; an alias would only restate it
#[allow(clippy::type_complexity)]
pub(super) fn scan_flag_only_spec(
    spec: &'static str,
    args: &[String],
) -> Option<(Vec<(char, bool)>, Option<String>)> {
    let bytes = spec.as_bytes();
    let plus = bytes.first() == Some(&b'+');
    let letter_bytes: &[u8] = if plus { &bytes[1..] } else { bytes };
    // A `:` in letter position is inert to the parser (fc's
    // leading one), but any argument-kind marker anywhere means
    // some letter takes an argument — not flag-only.
    if letter_bytes.iter().any(|b| matches!(b, b':' | b';' | b'#')) {
        return None;
    }
    let mut letters = Vec::new();
    let mut optopt = None;
    'words: for word in args {
        let word_bytes = word.as_bytes();
        if !super::builtin_opt::is_option_word(word_bytes, plus) {
            break;
        }
        if word == "--help" || word == "--" {
            break;
        }
        let sign = word_bytes[0];
        for &c in &word_bytes[1..] {
            // An option character of ':' is always invalid,
            // whatever the spec says (bashgetopt.c:99) — the
            // guard above already excludes it from the set.
            if c == b':' || !letter_bytes.contains(&c) {
                optopt = Some(c);
                break 'words;
            }
            letters.push((c as char, sign == b'-'));
        }
    }
    Some((
        letters,
        optopt.map(|c| String::from_utf8_lossy(&[c]).into_owned()),
    ))
}

/// Whether a declare/typeset/local invocation diverts to the
/// function face: a MINUS-signed `f`/`F` in the option region.
/// `+f`/`+F` clear att_function and stay on the variable path
/// (declare.def: the function branch keys on `flags_on &
/// att_function`).
pub(super) fn declare_has_function_option(args: &[String]) -> bool {
    let Some(row) = builtin_table_row("declare") else {
        return false;
    };
    let (letters, _) = declare_option_scan(row, args);
    letters
        .iter()
        .any(|(letter, set)| *set && (*letter == 'f' || *letter == 'F'))
}

/// Whether a declare/typeset/local invocation's -a/-A attribute ends up
/// SET. The last occurrence wins and `+a`/`+A` unset, so `declare +a s=1`
/// binds a scalar (and marks under set -a) while `declare -a s=1` binds
/// an array element (and does not). The scan stops at the first
/// operand — an `-a` after an operand is a name, not an option.
pub(super) fn declare_invocation_sets_array_attribute(args: &[String]) -> bool {
    let Some(row) = builtin_table_row("declare") else {
        return false;
    };
    let (letters, _) = declare_option_scan(row, args);
    let mut sets = false;
    for (letter, set) in letters {
        if letter == 'a' || letter == 'A' {
            sets = set;
        }
    }
    sets
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The machine-driven scan, spelled out the way
    /// `declare_option_scan`'s slow path performs it — the
    /// reference the flag-only fast path must agree with.
    fn machine_scan(
        row: &'static BuiltinRow,
        args: &[String],
    ) -> (Vec<(char, bool)>, Option<String>) {
        let mut sink = Vec::new();
        let mut diag = Diag::new(row, &mut sink);
        let mut opt = BuiltinOpt::new(row, args, &mut diag, false);
        let mut letters = Vec::new();
        loop {
            match opt.next() {
                OptEvent::Opt(c) => letters.push((c as char, opt.opttype() == b'-')),
                OptEvent::OptArg(_, _) => {}
                OptEvent::Help | OptEvent::End => break,
            }
        }
        (
            letters,
            opt.optopt()
                .map(|c| String::from_utf8_lossy(&[c]).into_owned()),
        )
    }

    #[test]
    fn flag_only_fast_scan_agrees_with_machine() {
        let row = builtin_table_row("declare").expect("declare row");
        let OptSpec::Getopt(spec) = row.opt_spec else {
            panic!("declare row must carry a getopt spec");
        };
        let shapes: &[&[&str]] = &[
            &[],
            &["x=1"],
            &["-a", "x"],
            &["-aA", "x=1"],
            &["+a", "x"],
            &["-p"],
            &["--", "-a"],
            &["--help"],
            &["-a", "--help", "x"],
            &["-Z"],
            &["-aZ", "x"],
            &["-"],
            &["+"],
            &["++"],
            &["-p", "--", "-f"],
            &["x", "-a"],
            &["-ai", "x=1", "-r"],
            &["-\u{c3}\u{a9}"],
            &["-fF", "g"],
            &["-g", "-n", "r=v"],
        ];
        for shape in shapes {
            let args: Vec<String> = shape.iter().map(|s| s.to_string()).collect();
            let fast = scan_flag_only_spec(spec, &args)
                .expect("declare spec is flag-only and must take the fast path");
            assert_eq!(fast, machine_scan(row, &args), "shape {shape:?}");
            assert_eq!(declare_option_scan(row, &args), fast, "shape {shape:?}");
        }
    }

    #[test]
    fn flag_only_fast_scan_declines_argument_specs() {
        let args: Vec<String> = vec!["-e".to_string(), "vi".to_string()];
        assert!(scan_flag_only_spec("e:lnrs", &args).is_none());
        assert!(scan_flag_only_spec("o;v", &args).is_none());
        assert!(scan_flag_only_spec("n#", &args).is_none());
        assert!(scan_flag_only_spec(":e:lnrs", &args).is_none());
    }
}
