use super::*;

fn run_fc(args: &[&str], entries: &[&str]) -> (String, String, FcResult) {
    // Interactive model: the fc line itself is the last entry and
    // remember_on_history is on.
    run_fc_model(args, entries, true, true)
}

fn run_fc_model(
    args: &[&str],
    entries: &[&str],
    last_line_added: bool,
    remember_on_history: bool,
) -> (String, String, FcResult) {
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let entries: Vec<String> = entries.iter().map(|s| s.to_string()).collect();
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let result = execute_with_history(
        &args,
        "",
        entries,
        1,
        last_line_added,
        remember_on_history,
        false,
        &mut stdout,
        &mut stderr,
    )
    .unwrap();
    (
        String::from_utf8(stdout).unwrap(),
        String::from_utf8(stderr).unwrap(),
        result,
    )
}

fn expect_lines(out: &str, lines: &[&str]) {
    let actual: Vec<&str> = out.lines().collect();
    assert_eq!(actual, lines);
}

fn expect_status(result: &FcResult, status: i32) {
    match result {
        FcResult::Status(s) => assert_eq!(*s, status),
        FcResult::Reexec { .. } | FcResult::EditWith { .. } => panic!("expected Status"),
    }
}

// --- -n (no numbering) ---

#[test]
fn test_fc_no_numbering() {
    let (out, _, result) = run_fc(&["-ln"], &["a", "b", "c", "fc"]);
    expect_status(&result, EXECUTION_SUCCESS);
    expect_lines(&out, &["\t a", "\t b", "\t c"]);
}

// --- -r (reverse) ---

#[test]
fn test_fc_reverse_all() {
    let (out, _, result) = run_fc(&["-lr"], &["a", "b", "c", "d", "fc"]);
    expect_status(&result, EXECUTION_SUCCESS);
    expect_lines(&out, &["4\t d", "3\t c", "2\t b", "1\t a"]);
}

#[test]
fn test_fc_reverse_with_range() {
    let (out, _, result) = run_fc(&["-lr", "2", "4"], &["a", "b", "c", "d", "fc"]);
    expect_status(&result, EXECUTION_SUCCESS);
    expect_lines(&out, &["4\t d", "3\t c", "2\t b"]);
}

#[test]
fn test_fc_reverse_no_numbers() {
    let (out, _, result) = run_fc(&["-lnr"], &["a", "b", "c", "fc"]);
    expect_status(&result, EXECUTION_SUCCESS);
    expect_lines(&out, &["\t c", "\t b", "\t a"]);
}

// --- negative first ---

#[test]
fn test_fc_negative_first_minus_one() {
    let (out, _, result) = run_fc(&["-ln", "-1"], &["a", "b", "c", "git status", "fc"]);
    expect_status(&result, EXECUTION_SUCCESS);
    expect_lines(&out, &["\t git status"]);
}

#[test]
fn test_fc_negative_first_minus_two() {
    let (out, _, result) = run_fc(&["-ln", "-2"], &["a", "b", "c", "git status", "fc"]);
    expect_status(&result, EXECUTION_SUCCESS);
    expect_lines(&out, &["\t c", "\t git status"]);
}

#[test]
fn test_fc_negative_first_clamped_to_zero() {
    let (out, _, result) = run_fc(&["-ln", "-10"], &["a", "b", "c", "fc"]);
    expect_status(&result, EXECUTION_SUCCESS);
    expect_lines(&out, &["\t a", "\t b", "\t c"]);
}

// --- last argument ---

#[test]
fn test_fc_positive_range() {
    let (out, _, result) = run_fc(&["-l", "2", "4"], &["a", "b", "c", "d", "fc"]);
    expect_status(&result, EXECUTION_SUCCESS);
    expect_lines(&out, &["2\t b", "3\t c", "4\t d"]);
}

#[test]
fn test_fc_negative_first_and_last() {
    let (out, _, result) = run_fc(&["-ln", "-3", "-1"], &["a", "b", "c", "d", "fc"]);
    expect_status(&result, EXECUTION_SUCCESS);
    expect_lines(&out, &["\t b", "\t c", "\t d"]);
}

#[test]
fn test_fc_last_clamped() {
    let (out, _, result) = run_fc(&["-l", "1", "100"], &["a", "b", "c", "d", "fc"]);
    expect_status(&result, EXECUTION_SUCCESS);
    expect_lines(&out, &["1\t a", "2\t b", "3\t c", "4\t d"]);
}

#[test]
fn test_fc_out_of_range_first_clamps_to_start() {
    // fc.def: n - base >= i with HN_FIRST clamps to index 0, and the
    // inverted range swaps to ascending order with reverse forced.
    let (out, _, result) = run_fc(&["-l", "5", "3"], &["a", "b", "c", "d", "fc"]);
    expect_status(&result, EXECUTION_SUCCESS);
    expect_lines(&out, &["1\t a", "2\t b", "3\t c"]);
}

// --- defaults ---

#[test]
fn test_fc_default_all_entries() {
    let (out, _, result) = run_fc(&["-l"], &["a", "b", "c", "fc"]);
    expect_status(&result, EXECUTION_SUCCESS);
    expect_lines(&out, &["1\t a", "2\t b", "3\t c"]);
}

#[test]
fn test_fc_empty_entries() {
    let (out, _, result) = run_fc(&["-l"], &[]);
    expect_status(&result, EXECUTION_SUCCESS);
    assert_eq!(out, "");
}

#[test]
fn test_fc_s_empty_history_no_command_found() {
    // rubash#1123: GNU fc.def's execute form reports "no command
    // found" (rc 1) on an empty history; the list form above stays 0.
    let (_, stderr, result) = run_fc(&["-s"], &[]);
    expect_status(&result, EXECUTION_FAILURE);
    assert_eq!(stderr, "fc: no command found\n");
    let (_, stderr, result) = run_fc(&["-e", "-"], &[]);
    expect_status(&result, EXECUTION_FAILURE);
    assert_eq!(stderr, "fc: no command found\n");
}

// --- string specification ---

#[test]
fn test_fc_string_spec_not_found() {
    let (_, stderr, result) = run_fc(&["-l", "zzz"], &["a", "b", "fc"]);
    expect_status(&result, EXECUTION_FAILURE);
    assert_eq!(stderr, "fc: no command found\n");
}

#[test]
fn test_fc_string_spec_prefix_match() {
    let (out, _, result) = run_fc(&["-ln", "git"], &["a", "git status", "fc"]);
    expect_status(&result, EXECUTION_SUCCESS);
    expect_lines(&out, &["\t git status"]);
}

// --- fc -s (re-execution) ---

#[test]
fn test_fc_s_substitution() {
    let (_, stderr, result) = run_fc(&["-s", "a=x"], &["echo aa ab ac", "fc"]);
    match result {
        FcResult::Reexec { command } => assert_eq!(command, "echo xx xb xc"),
        other => panic!(
            "expected Reexec, got {:?}",
            match other {
                FcResult::Status(s) => s.to_string(),
                FcResult::Reexec { .. } | FcResult::EditWith { .. } => String::new(),
            }
        ),
    }
    assert_eq!(stderr, "echo xx xb xc\n");
}

// --- fc -s with an empty pattern (rubash#3645) ---

#[test]
fn test_fc_s_empty_pattern_substitution() {
    // GNU treats any argument containing `=` as a substitution
    // (fc.def execute form), so the pattern is empty and strsub
    // replaces every byte with `x`: `true` becomes `xxxx`.
    let (_, stderr, result) = run_fc(&["-s", "=x"], &["true", "fc"]);
    match result {
        FcResult::Reexec { command } => assert_eq!(command, "xxxx"),
        _ => panic!("expected Reexec"),
    }
    assert_eq!(stderr.lines().collect::<Vec<_>>(), ["xxxx"]);
}

#[test]
fn test_fc_s_empty_pattern_multi_char_rep() {
    let (_, _, result) = run_fc(&["-s", "=xy"], &["true", "fc"]);
    match result {
        FcResult::Reexec { command } => assert_eq!(command, "xyxyxyxy"),
        _ => panic!("expected Reexec"),
    }
}

#[test]
fn test_fc_s_empty_pattern_empty_rep_is_identity() {
    // GNU stringlib.c strsub: with an empty pattern and an empty
    // replacement nothing is ever appended, so the command is
    // returned unchanged.
    let (_, stderr, result) = run_fc(&["-s", "="], &["true", "fc"]);
    match result {
        FcResult::Reexec { command } => assert_eq!(command, "true"),
        _ => panic!("expected Reexec"),
    }
    assert_eq!(stderr.lines().collect::<Vec<_>>(), ["true"]);
}

#[test]
fn test_fc_s_empty_pattern_multibyte_is_per_byte() {
    // strsub walks bytes: the two-byte e-acute becomes `xx`.
    let (_, _, result) = run_fc(&["-s", "=x"], &["é", "fc"]);
    match result {
        FcResult::Reexec { command } => assert_eq!(command, "xx"),
        _ => panic!("expected Reexec"),
    }
}

#[test]
fn test_fc_s_empty_pattern_with_spec() {
    // `fc -s =x true` resolves the `true` entry, then substitutes.
    let (_, _, result) = run_fc(&["-s", "=x", "true"], &["true", "echo hi", "fc"]);
    match result {
        FcResult::Reexec { command } => assert_eq!(command, "xxxx"),
        _ => panic!("expected Reexec"),
    }
}

#[test]
fn test_fc_s_empty_pattern_two_subs_apply_in_order() {
    // Each substitution runs on the previous result: `echo ab`
    // becomes seven `x`, then seven `y`.
    let (_, _, result) = run_fc(&["-s", "=x", "=y"], &["echo ab", "fc"]);
    match result {
        FcResult::Reexec { command } => assert_eq!(command, "yyyyyyy"),
        _ => panic!("expected Reexec"),
    }
}

#[test]
fn test_fc_s_empty_replacement_of_whole_command_returns_original() {
    // rubash#3391 face 1: GNU strsub (stringlib.c:136-171) returns the
    // ORIGINAL string when the pattern eats the whole command with an
    // empty replacement, so `fc -s true=` on `true` re-executes `true`.
    let (_, stderr, result) = run_fc(&["-s", "true="], &["true", "fc"]);
    match result {
        FcResult::Reexec { command } => assert_eq!(command, "true"),
        _ => panic!("expected Reexec"),
    }
    assert_eq!(stderr, "true\n");
}

#[test]
fn test_fc_s_chained_subs_empty_result_returns_original() {
    // rubash#3391: the quirk applies per strsub call (fc_dosubs):
    // `truex` -x-> `true` -true=-> `true`, not "".
    let (_, stderr, result) = run_fc(&["-s", "x=", "true="], &["truex", "fc"]);
    match result {
        FcResult::Reexec { command } => assert_eq!(command, "true"),
        _ => panic!("expected Reexec"),
    }
    assert_eq!(stderr, "true\n");
}

#[test]
fn test_fc_execute_form_empty_history() {
    // rubash#1178: the execute form (fc -s / fc -e -) over an empty
    // history list is "no command found" (fc.def fc_gethist NULL);
    // the list and edit forms succeed silently (fc.def: hlist == 0).
    let (_, stderr, result) = run_fc(&["-e", "-", "5"], &[]);
    expect_status(&result, EXECUTION_FAILURE);
    assert_eq!(stderr, "fc: no command found\n");

    let (_, stderr, result) = run_fc(&["-s"], &[]);
    expect_status(&result, EXECUTION_FAILURE);
    assert_eq!(stderr, "fc: no command found\n");

    let (_, _, result) = run_fc(&["5"], &[]);
    expect_status(&result, EXECUTION_SUCCESS);
}

#[test]
fn test_fc_s_no_command_found() {
    let (_, stderr, result) = run_fc(&["-s", "cc"], &["echo aa ab ac", "fc"]);
    expect_status(&result, EXECUTION_FAILURE);
    assert_eq!(stderr, "fc: no command found\n");
}

// --- non-interactive model (remember_on_history off) ---

#[test]
fn test_fc_list_after_s_pushes_uses_raw_last_hist() {
    // rubash#1117: entries fed only by `history -s` (each push sets
    // hist_last_line_added via really_add_history, bashhist.c:961)
    // with remember_on_history off: last_hist = count - 0 - 1, so
    // -2 covers both pushed entries.
    let (out, _, result) = run_fc_model(
        &["-ln", "-2"],
        &["echo FIRST_CMD", "echo SECOND_CMD"],
        true,
        false,
    );
    expect_status(&result, EXECUTION_SUCCESS);
    expect_lines(&out, &["\t echo FIRST_CMD", "\t echo SECOND_CMD"]);
}

#[test]
fn test_fc_edit_drops_last_pushed_entry() {
    // fc.def:403-421 + fc16 probe: the default edit range points at
    // the last entry; the not-listing deletion removes that entry
    // first, so the range backs off to the previous one and the
    // executor must drop the entry from the live session.
    let (_, _, result) = run_fc_model(&["-e", ":"], &["echo U1", "echo U2"], true, false);
    match result {
        FcResult::EditWith {
            start,
            end,
            drop_last_entry,
            ..
        } => {
            assert_eq!((start, end), (0, 0));
            assert!(drop_last_entry);
        }
        _ => panic!("expected EditWith"),
    }
}

#[test]
fn test_fc_s_substitution_on_pushed_entries() {
    // fc15 probe: `fc -s BBB=CCC` resolves the last pushed entry
    // (last_hist = count - rh - added = 1), not the one before it.
    let (_, _, result) = run_fc_model(&["-s", "BBB=CCC"], &["echo AAA", "echo BBB"], true, false);
    match result {
        FcResult::Reexec { command } => assert_eq!(command, "echo CCC"),
        _ => panic!("expected Reexec"),
    }
}

// --- --help ---

#[test]
fn test_fc_help_flag() {
    let (out, _, result) = run_fc(&["--help"], &[]);
    expect_status(&result, EXECUTION_SUCCESS);
    assert!(out.contains("display or execute commands"));
}

#[test]
fn test_fc_negative_last_hist_on_sole_current_entry_clamps_to_zero() {
    // rubash#4247: with only the in-flight fc line on the history
    // list, fc.def:593-600 makes fc_gethnum return the ordinary
    // integer -1 BEFORE even parsing the specification. fc_builtin
    // then clamps that negative index to zero (fc.def:395-399), so
    // every listing specification — even a string that cannot match
    // or a huge offset — lists the sole current entry with rc 0.
    for args in [
        &["-l"][..],
        &["-l", "0"][..],
        &["-l", "1", "2"][..],
        &["-l", "-1"][..],
        &["-l", "99"][..],
        &["-l", "-99"][..],
        &["-l", "nosuchcmd"][..],
    ] {
        let entry = format!("fc {}", args.join(" "));
        let (out, err, result) = run_fc(args, &[&entry]);
        expect_status(&result, EXECUTION_SUCCESS);
        assert_eq!(err, "", "unexpected stderr for {args:?}");
        assert_eq!(out, format!("1\t {entry}\n"), "args: {args:?}");
    }
}

#[test]
fn test_fc_s_negative_last_hist_on_sole_current_entry_is_not_found() {
    // fc_gethist accepts only non-negative fc_gethnum results
    // (fc.def:679-684), so the same plain -1 is NULL for the execute
    // form. In particular, bare `fc -s` must not re-execute the fc
    // line itself recursively.
    for args in [
        &["-s"][..],
        &["-s", "0"][..],
        &["-s", "1"][..],
        &["-s", "nosuchcmd"][..],
    ] {
        let entry = format!("fc {}", args.join(" "));
        let (out, err, result) = run_fc(args, &[&entry]);
        expect_status(&result, EXECUTION_FAILURE);
        assert_eq!(out, "", "unexpected stdout for {args:?}");
        assert_eq!(err, "fc: no command found\n", "args: {args:?}");
    }
}

#[test]
fn test_fc_zero_spec_with_prior_entry_still_selects_prior_entry() {
    // Control for the clamp above: once a real prior entry exists,
    // last_hist is non-negative and numeric zero resolves there
    // (fc.def:641-642), not to the in-flight fc entry.
    let (out, err, result) = run_fc(&["-l", "0"], &[":", "fc -l 0"]);
    expect_status(&result, EXECUTION_SUCCESS);
    assert_eq!(err, "");
    assert_eq!(out, "1\t :\n");
}
