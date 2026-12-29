use super::super::builtin_diag::Prolog;
use super::super::builtin_table::{
    builtin_table_row, BuiltinFlags, BuiltinRow, DocId, HandlerSlot,
};
// `Introspection` is `pub(crate)` in the registry but only
// privately imported by the table module — import it here
// directly (E0603 if taken through the table).
use super::super::command_registry::Introspection;
use super::*;

/// The prolog the flushed diagnostics render under
/// (`"t.sh: line 1: "`), for the sink assertions below.
fn test_prolog() -> Prolog {
    Prolog {
        interactive: false,
        shell_basename: "bash".to_string(),
        error_name: "bash".to_string(),
        script_file: Some("t.sh".to_string()),
        line: Some("1".to_string()),
    }
}

fn diag_for<'a>(name: &str, sink: &'a mut Vec<u8>) -> Diag<'a> {
    Diag::new(builtin_table_row(name).unwrap(), sink)
}

fn words(ss: &[&str]) -> Vec<String> {
    ss.iter().map(|s| s.to_string()).collect()
}

fn drain<'a, 'd>(opt: &mut BuiltinOpt<'a, 'd>) -> Vec<OptEvent<'a>> {
    let mut events = Vec::new();
    loop {
        let ev = opt.next();
        let end = ev == OptEvent::End;
        events.push(ev);
        if end {
            break;
        }
    }
    events
}

#[test]
fn scans_plain_and_clustered_options() {
    let mut sink = Vec::new();
    let mut diag = diag_for("cd", &mut sink);
    let w = words(&["-L", "-P"]);
    let mut opt = BuiltinOpt::new(cd_row(), &w, &mut diag, false);
    assert_eq!(
        drain(&mut opt),
        [OptEvent::Opt(b'L'), OptEvent::Opt(b'P'), OptEvent::End]
    );
    assert!(opt.operands().is_empty());
    diag.flush_with(test_prolog);
    assert!(sink.is_empty());

    let mut sink = Vec::new();
    let mut diag = diag_for("cd", &mut sink);
    let w = words(&["-LP", "dir"]);
    let mut opt = BuiltinOpt::new(cd_row(), &w, &mut diag, false);
    assert_eq!(
        drain(&mut opt),
        [OptEvent::Opt(b'L'), OptEvent::Opt(b'P'), OptEvent::End]
    );
    assert_eq!(opt.operands(), ["dir"]);
}

fn cd_row() -> &'static BuiltinRow {
    builtin_table_row("cd").unwrap()
}

#[test]
fn required_arg_attached_separate_and_missing() {
    // wait -p VAR / -pVAR / -p (missing).
    let mut sink = Vec::new();
    let mut diag = diag_for("wait", &mut sink);
    let w = words(&["-p", "VAR"]);
    let mut opt = BuiltinOpt::new(builtin_table_row("wait").unwrap(), &w, &mut diag, false);
    assert_eq!(
        drain(&mut opt),
        [OptEvent::OptArg(b'p', "VAR"), OptEvent::End]
    );
    diag.flush_with(test_prolog);
    assert!(sink.is_empty());

    let mut sink = Vec::new();
    let mut diag = diag_for("wait", &mut sink);
    let w = words(&["-pVAR"]);
    let mut opt = BuiltinOpt::new(builtin_table_row("wait").unwrap(), &w, &mut diag, false);
    assert_eq!(
        drain(&mut opt),
        [OptEvent::OptArg(b'p', "VAR"), OptEvent::End]
    );

    let mut sink = Vec::new();
    let mut diag = diag_for("wait", &mut sink);
    let w = words(&["-p"]);
    let mut opt = BuiltinOpt::new(builtin_table_row("wait").unwrap(), &w, &mut diag, false);
    assert_eq!(drain(&mut opt), [OptEvent::End]);
    // Canonical order: the machine is dead before the Diag is
    // read, and the sink is read (moved) only after the Diag's
    // last use — the sink is borrowed by the Diag until then.
    assert_eq!(diag.status(), EX_USAGE);
    diag.flush_with(test_prolog);
    assert_eq!(
        String::from_utf8(sink).unwrap(),
        "t.sh: line 1: wait: -p: option requires an argument\n"
    );
}

#[test]
fn required_arg_takes_an_option_looking_word() {
    // ':' takes the next word whatever it looks like.
    let mut sink = Vec::new();
    let mut diag = diag_for("wait", &mut sink);
    let w = words(&["-p", "-x"]);
    let mut opt = BuiltinOpt::new(builtin_table_row("wait").unwrap(), &w, &mut diag, false);
    assert_eq!(
        drain(&mut opt),
        [OptEvent::OptArg(b'p', "-x"), OptEvent::End]
    );
    diag.flush_with(test_prolog);
    assert!(sink.is_empty());
}

#[test]
fn optional_arg_rules() {
    // set -o (optional arg): "-o" + non-option word takes it;
    // "-o" + option word takes nothing and keeps scanning.
    let mut sink = Vec::new();
    let mut diag = diag_for("set", &mut sink);
    let w = words(&["-o", "vi"]);
    let mut opt = BuiltinOpt::new(builtin_table_row("set").unwrap(), &w, &mut diag, false);
    assert_eq!(
        drain(&mut opt),
        [OptEvent::OptArg(b'o', "vi"), OptEvent::End]
    );

    let mut sink = Vec::new();
    let mut diag = diag_for("set", &mut sink);
    let w = words(&["-o", "-x"]);
    let mut opt = BuiltinOpt::new(builtin_table_row("set").unwrap(), &w, &mut diag, false);
    assert_eq!(
        drain(&mut opt),
        [OptEvent::Opt(b'o'), OptEvent::Opt(b'x'), OptEvent::End]
    );
    diag.flush_with(test_prolog);
    assert!(sink.is_empty());

    let mut sink = Vec::new();
    let mut diag = diag_for("set", &mut sink);
    let w = words(&["-o"]);
    let mut opt = BuiltinOpt::new(builtin_table_row("set").unwrap(), &w, &mut diag, false);
    assert_eq!(drain(&mut opt), [OptEvent::Opt(b'o'), OptEvent::End]);
    diag.flush_with(test_prolog);
    assert!(sink.is_empty(), "';' with no arg is silent");
}

#[test]
fn numeric_arg_rules() {
    // The `#` (numeric-argument) spec kind has NO row in the
    // table — ulimit's `n` is Optional `;`, not `#` (its
    // `-nX` takes "X" as the attached argument; that shape is
    // pinned by `optional_arg_rules`). So the `#` path is
    // pinned with a synthetic row carrying the `n#` spec.
    // Cases: attached digit, attached non-digit (silent, no
    // argument), separate valid number, separate invalid word,
    // separate negative number.
    let row = BuiltinRow {
        name: "synthetic-numeric",
        handler: HandlerSlot::Ulimit,
        flags: BuiltinFlags::DISABLEABLE,
        opt_spec: OptSpec::Getopt("n#"),
        doc: DocId::Topic("ulimit"),
        introspection: Introspection::Builtin,
        help_entry: true,
    };
    let mut sink = Vec::new();
    let mut diag = diag_for("ulimit", &mut sink);
    let w = words(&["-n1024"]);
    let mut opt = BuiltinOpt::new(&row, &w, &mut diag, false);
    assert_eq!(
        drain(&mut opt),
        [OptEvent::OptArg(b'n', "1024"), OptEvent::End]
    );

    let mut sink = Vec::new();
    let mut diag = diag_for("ulimit", &mut sink);
    let w = words(&["-nX"]);
    let mut opt = BuiltinOpt::new(&row, &w, &mut diag, false);
    assert_eq!(drain(&mut opt), [OptEvent::Opt(b'n'), OptEvent::End]);
    diag.flush_with(test_prolog);
    assert!(sink.is_empty(), "attached non-digit is silent");

    let mut sink = Vec::new();
    let mut diag = diag_for("ulimit", &mut sink);
    let w = words(&["-n", "42"]);
    let mut opt = BuiltinOpt::new(&row, &w, &mut diag, false);
    assert_eq!(
        drain(&mut opt),
        [OptEvent::OptArg(b'n', "42"), OptEvent::End]
    );

    let mut sink = Vec::new();
    let mut diag = diag_for("ulimit", &mut sink);
    let w = words(&["-n", "xyz"]);
    let mut opt = BuiltinOpt::new(&row, &w, &mut diag, false);
    assert_eq!(drain(&mut opt), [OptEvent::End]);
    diag.flush_with(test_prolog);
    assert_eq!(
        String::from_utf8(sink).unwrap(),
        "t.sh: line 1: ulimit: -n: numeric argument required\n"
    );

    let mut sink = Vec::new();
    let mut diag = diag_for("ulimit", &mut sink);
    let w = words(&["-n", "-1"]);
    let mut opt = BuiltinOpt::new(&row, &w, &mut diag, false);
    assert_eq!(
        drain(&mut opt),
        [OptEvent::OptArg(b'n', "-1"), OptEvent::End]
    );
}

#[test]
fn invalid_option_reports_once_and_ends() {
    // B6-F3: `cd -zx` reports only -z (the .def loop's default
    // arm returns EX_USAGE on the first '?').
    let mut sink = Vec::new();
    let mut diag = diag_for("cd", &mut sink);
    let w = words(&["-zx"]);
    let mut opt = BuiltinOpt::new(cd_row(), &w, &mut diag, false);
    assert_eq!(drain(&mut opt), [OptEvent::End]);
    assert!(opt.operands().is_empty());
    // Canonical order (see the wait missing-arg case above).
    assert_eq!(diag.status(), EX_USAGE);
    diag.flush_with(test_prolog);
    assert_eq!(
        String::from_utf8(sink).unwrap(),
        "t.sh: line 1: cd: -z: invalid option\n"
    );
}

#[test]
fn plus_mode_scans_plus_words_and_keeps_the_sign() {
    // shopt has no plus mode (spec "psuoq" opens with no '+'):
    // "+z" is an operand, and the machine reports nothing —
    // the "invalid shell option name" comes from shopt's own
    // operand handling (verified byte-identical on the oracle:
    // `shopt +z` -> "shopt: +z: invalid shell option name",
    // rc 1, on both shells). declare +a scans as an option.
    let mut sink = Vec::new();
    let mut diag = diag_for("shopt", &mut sink);
    let w = words(&["+z"]);
    let mut opt = BuiltinOpt::new(builtin_table_row("shopt").unwrap(), &w, &mut diag, false);
    assert_eq!(drain(&mut opt), [OptEvent::End]);
    assert_eq!(opt.operands(), ["+z"]);
    diag.flush_with(test_prolog);
    assert!(sink.is_empty(), "the machine reports nothing here");

    let mut sink = Vec::new();
    let mut diag = diag_for("declare", &mut sink);
    let w = words(&["+a", "-r"]);
    let mut opt = BuiltinOpt::new(builtin_table_row("declare").unwrap(), &w, &mut diag, false);
    assert_eq!(
        drain(&mut opt),
        [OptEvent::Opt(b'a'), OptEvent::Opt(b'r'), OptEvent::End]
    );
    diag.flush_with(test_prolog);
    assert!(sink.is_empty());
}

#[test]
fn plus_words_are_operands_without_plus_mode() {
    let mut sink = Vec::new();
    let mut diag = diag_for("cd", &mut sink);
    let w = words(&["+L"]);
    let mut opt = BuiltinOpt::new(cd_row(), &w, &mut diag, false);
    assert_eq!(drain(&mut opt), [OptEvent::End]);
    assert_eq!(opt.operands(), ["+L"]);
}

#[test]
fn help_and_dashdash_positions() {
    let mut sink = Vec::new();
    let mut diag = diag_for("cd", &mut sink);
    let w = words(&["--help"]);
    let mut opt = BuiltinOpt::new(cd_row(), &w, &mut diag, false);
    // Help ends the scan; the drain's next step is End.
    assert_eq!(drain(&mut opt), [OptEvent::Help, OptEvent::End]);
    assert_eq!(opt.operands(), ["--help"]);

    let mut sink = Vec::new();
    let mut diag = diag_for("cd", &mut sink);
    let w = words(&["-L", "--help"]);
    let mut opt = BuiltinOpt::new(cd_row(), &w, &mut diag, false);
    assert_eq!(
        drain(&mut opt),
        [OptEvent::Opt(b'L'), OptEvent::Help, OptEvent::End]
    );

    let mut sink = Vec::new();
    let mut diag = diag_for("cd", &mut sink);
    let w = words(&["--", "--help"]);
    let mut opt = BuiltinOpt::new(cd_row(), &w, &mut diag, false);
    assert_eq!(drain(&mut opt), [OptEvent::End]);
    assert_eq!(opt.operands(), ["--help"]);

    let mut sink = Vec::new();
    let mut diag = diag_for("cd", &mut sink);
    let w = words(&["dir", "--help"]);
    let mut opt = BuiltinOpt::new(cd_row(), &w, &mut diag, false);
    assert_eq!(drain(&mut opt), [OptEvent::End]);
    assert_eq!(opt.operands(), ["dir", "--help"]);

    let mut sink = Vec::new();
    let mut diag = diag_for("cd", &mut sink);
    let w = words(&["-"]);
    let mut opt = BuiltinOpt::new(cd_row(), &w, &mut diag, false);
    assert_eq!(drain(&mut opt), [OptEvent::End]);
    assert_eq!(opt.operands(), ["-"]);
}

#[test]
fn issue3338_option_region_end_stops_like_internal_getopt() {
    // The region is the maximal option-word prefix: it ends
    // before the first operand, before `--`, and before
    // `--help` (bashgetopt.c:77-84) — the same boundaries the
    // machine above stops at, for scans that read letters off
    // the raw word list instead of driving the machine.
    assert_eq!(option_region_end(&words(&[]), true), 0);
    assert_eq!(option_region_end(&words(&["x", "-i"]), true), 0);
    assert_eq!(option_region_end(&words(&["-i", "x", "-p"]), true), 1);
    assert_eq!(option_region_end(&words(&["-i", "--", "-p"]), true), 1);
    assert_eq!(option_region_end(&words(&["-i", "--help"]), true), 1);
    assert_eq!(option_region_end(&words(&["--help", "-i"]), true), 0);
    assert_eq!(option_region_end(&words(&["-", "-i"]), true), 0);
    assert_eq!(option_region_end(&words(&["-p", "-i"]), true), 2);
    // Plus mode admits `+` words into the region; without it a
    // `+` word is the first operand.
    assert_eq!(option_region_end(&words(&["+x", "-i"]), true), 2);
    assert_eq!(option_region_end(&words(&["+x", "-i"]), false), 0);
    assert_eq!(option_region_end(&words(&["-f", "-v"]), false), 2);
}

#[test]
fn help_opt_requested_positions() {
    let row = |name: &str| builtin_table_row(name).unwrap();
    // First word and after a no-arg option: help.
    assert!(help_opt_requested(row("cd"), &words(&["--help"])));
    assert!(help_opt_requested(row("cd"), &words(&["-L", "--help"])));
    assert!(help_opt_requested(row("wait"), &words(&["-n", "--help"])));
    // After an operand or after `--`: an operand, not help.
    assert!(!help_opt_requested(row("cd"), &words(&["dir", "--help"])));
    assert!(!help_opt_requested(row("cd"), &words(&["--", "--help"])));
    // A required-argument option consumes the word, even `--help`
    // (`wait -p var`, `read -p prompt`, `printf -v var`).
    assert!(!help_opt_requested(row("wait"), &words(&["-p", "--help"])));
    assert!(!help_opt_requested(row("read"), &words(&["-p", "--help"])));
    assert!(help_opt_requested(
        row("read"),
        &words(&["-p", "prompt", "--help"])
    ));
    // An invalid option before the word ends the scan in error.
    assert!(!help_opt_requested(row("cd"), &words(&["-Z", "--help"])));
    // Grammar rows (kill/let): CHECK_HELPOPT first word only.
    assert!(help_opt_requested(row("kill"), &words(&["--help"])));
    assert!(!help_opt_requested(row("kill"), &words(&["-l", "--help"])));
    assert!(!help_opt_requested(row("let"), &words(&["x=1", "--help"])));
    // `local`: first word only (declare.def:126-141) — a later
    // `--help` belongs to the context check, not the help path.
    assert!(help_opt_requested(row("local"), &words(&["--help"])));
    assert!(!help_opt_requested(row("local"), &words(&["-p", "--help"])));
    // help_entry == false rows never take the help path.
    assert!(!help_opt_requested(row("echo"), &words(&["--help"])));
    assert!(!help_opt_requested(row("test"), &words(&["--help"])));
    assert!(!help_opt_requested(row(":"), &words(&["--help"])));
    assert!(!help_opt_requested(row("true"), &words(&["--help"])));
}

#[test]
fn no_options_rows_reject_any_option_word() {
    // times -z: no_options -> invalid + usage, EX_USAGE.
    let mut sink = Vec::new();
    let mut diag = diag_for("times", &mut sink);
    let w = words(&["-z"]);
    let mut opt = BuiltinOpt::new(builtin_table_row("times").unwrap(), &w, &mut diag, false);
    assert_eq!(drain(&mut opt), [OptEvent::End]);
    diag.flush_with(test_prolog);
    assert_eq!(
        String::from_utf8(sink).unwrap(),
        "t.sh: line 1: times: -z: invalid option\n"
    );
}

#[test]
fn grammar_and_noscan_rows_do_not_scan() {
    for name in ["test", "[", "kill", "let", ":", "echo", "break", "exit"] {
        let mut sink = Vec::new();
        let mut diag = diag_for(name, &mut sink);
        let w = words(&["-z", "--help", "x"]);
        let mut opt = BuiltinOpt::new(builtin_table_row(name).unwrap(), &w, &mut diag, false);
        assert_eq!(drain(&mut opt), [OptEvent::End], "row {name} scanned");
        assert_eq!(opt.operands(), ["-z", "--help", "x"]);
        diag.flush_with(test_prolog);
        assert!(sink.is_empty(), "row {name} reported");
    }
}

#[test]
fn empty_words_end_immediately() {
    let mut sink = Vec::new();
    let mut diag = diag_for("cd", &mut sink);
    let w: Vec<String> = Vec::new();
    let mut opt = BuiltinOpt::new(cd_row(), &w, &mut diag, false);
    assert_eq!(drain(&mut opt), [OptEvent::End]);
    assert!(opt.operands().is_empty());
}

#[test]
fn posix_bit_changes_nothing_in_phase_0() {
    // bashgetopt.c has no posixly_correct branch: the scan is
    // identical with the bit on or off.
    let row = cd_row();
    let w = words(&["-L", "dir"]);
    let mut sink = Vec::new();
    let mut diag = diag_for("cd", &mut sink);
    let mut off = BuiltinOpt::new(row, &w, &mut diag, false);
    let ev_off = drain(&mut off);
    let ops_off = off.operands().to_vec();
    let mut sink = Vec::new();
    let mut diag = diag_for("cd", &mut sink);
    let mut on = BuiltinOpt::new(row, &w, &mut diag, true);
    let ev_on = drain(&mut on);
    assert_eq!(ev_off, ev_on);
    assert_eq!(ops_off, on.operands());
}

#[test]
fn optopt_records_the_error_character() {
    // set.def:684-686 reads list_optopt after the scan: an
    // error on '?' itself maps to EXECUTION_SUCCESS, any other
    // bad character to EX_USAGE.
    let mut sink = Vec::new();
    let mut diag = diag_for("set", &mut sink);
    let w = words(&["-?"]);
    let mut opt = BuiltinOpt::new(builtin_table_row("set").unwrap(), &w, &mut diag, false);
    assert_eq!(drain(&mut opt), [OptEvent::End]);
    assert_eq!(opt.optopt(), Some(b'?'));

    let mut sink = Vec::new();
    let mut diag = diag_for("set", &mut sink);
    let w = words(&["-z?"]);
    let mut opt = BuiltinOpt::new(builtin_table_row("set").unwrap(), &w, &mut diag, false);
    assert_eq!(drain(&mut opt), [OptEvent::End]);
    assert_eq!(opt.optopt(), Some(b'z'), "the FIRST bad character is kept");

    // A clean scan leaves optopt empty.
    let mut sink = Vec::new();
    let mut diag = diag_for("set", &mut sink);
    let w = words(&["-e", "-o", "vi"]);
    let mut opt = BuiltinOpt::new(builtin_table_row("set").unwrap(), &w, &mut diag, false);
    assert_eq!(
        drain(&mut opt),
        [
            OptEvent::Opt(b'e'),
            OptEvent::OptArg(b'o', "vi"),
            OptEvent::End
        ]
    );
    assert_eq!(opt.optopt(), None);
}

#[test]
fn opttype_tracks_the_event_words_sign() {
    // set.def:677-683 builds the `set -i` refusal's errstr from
    // list_opttype — the sign of the word carrying the 'i'.
    let mut sink = Vec::new();
    let mut diag = diag_for("set", &mut sink);
    let w = words(&["-ei"]);
    let mut opt = BuiltinOpt::new(builtin_table_row("set").unwrap(), &w, &mut diag, false);
    assert_eq!(opt.next(), OptEvent::Opt(b'e'));
    assert_eq!(opt.next(), OptEvent::Opt(b'i'));
    assert_eq!(opt.opttype(), b'-');

    let mut sink = Vec::new();
    let mut diag = diag_for("set", &mut sink);
    let w = words(&["+i"]);
    let mut opt = BuiltinOpt::new(builtin_table_row("set").unwrap(), &w, &mut diag, false);
    assert_eq!(opt.next(), OptEvent::Opt(b'i'));
    assert_eq!(opt.opttype(), b'+');
}

#[test]
fn stack_parse_matches_vec_parse_for_every_table_spec() {
    // The stack parse (parse_spec_into) replaced the global
    // memoized parse on the construction path (E4, PR #2968):
    // pin that it agrees with the Vec parse (parse_spec) on
    // every row spec in the table, and that every row spec
    // fits the stack buffer — a spec that outgrew the buffer
    // would silently take the Shared fallback (correct, but
    // the hot path would pay the lock again unnoticed).
    use super::super::builtin_table::BUILTIN_TABLE;
    let mut checked = 0;
    for row in BUILTIN_TABLE {
        let OptSpec::Getopt(spec) = row.opt_spec else {
            continue;
        };
        let mut buffer = [(0, ArgKind::None); MAX_SPEC_PAIRS];
        let len = parse_spec_into(spec, &mut buffer)
            .unwrap_or_else(|| panic!("spec for {} exceeds the stack buffer", row.name));
        assert_eq!(
            &buffer[..len],
            parse_spec(spec).as_slice(),
            "stack parse disagrees with vec parse for {}",
            row.name
        );
        checked += 1;
    }
    assert!(checked > 0);
}

#[test]
fn fc_leading_colon_in_spec_is_inert() {
    let mut sink = Vec::new();
    let mut diag = diag_for("fc", &mut sink);
    let w = words(&["-e", "vi"]);
    let mut opt = BuiltinOpt::new(builtin_table_row("fc").unwrap(), &w, &mut diag, false);
    assert_eq!(
        drain(&mut opt),
        [OptEvent::OptArg(b'e', "vi"), OptEvent::End]
    );
    diag.flush_with(test_prolog);
    assert!(sink.is_empty());
}
