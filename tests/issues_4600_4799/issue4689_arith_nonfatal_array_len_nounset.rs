//! rubash#4689: under `set -u`, `${#name[@]}` and `${#name[*]}` on an absent,
//! declared-unset, or scalar (non-array) variable produce a single non-fatal
//! `unbound variable` expansion error (matching GNU bash `subst.c:7502-7517`
//! `array_length_reference`), abandoning the current arithmetic command /
//! arithmetic `for` header with `$?=1` without emitting duplicate diagnostics
//! or follow-on arithmetic syntax errors, and without leaking the error flag
//! across subsequent lines.

use std::process::{Command, Output};

fn run_script(script: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", script])
        .output()
        .expect("rubash binary runs")
}

fn stderr_lines(out: &Output) -> Vec<String> {
    String::from_utf8_lossy(&out.stderr)
        .lines()
        .map(ToOwned::to_owned)
        .collect()
}

#[test]
fn arith_cmd_and_for_undef_array_len_are_nonfatal_single_diagnostic() {
    for script in [
        "set -u\n(( i < ${#UNDEF[@]} ))\necho after=$?",
        "set -u\n(( i < ${#UNDEF[*]} ))\necho after=$?",
        "set -u\nfor ((i=0; i<${#UNDEF[@]}; i++)); do echo x; done\necho after=$?",
        "set -u\nfor ((i=0; i<${#UNDEF[*]}; i++)); do echo x; done\necho after=$?",
    ] {
        let out = run_script(script);
        assert_eq!(
            out.status.code(),
            Some(0),
            "script={script:?} stderr={:?}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&out.stdout), "after=1\n");
        let errs = stderr_lines(&out);
        assert_eq!(
            errs.len(),
            1,
            "expected exactly 1 diagnostic for {script:?}, got {errs:?}"
        );
        assert!(
            errs[0].ends_with("UNDEF: unbound variable"),
            "unexpected diagnostic for {script:?}: {errs:?}"
        );
    }
}

#[test]
fn arith_cmd_and_for_scalar_array_len_no_spurious_syntax_error() {
    for (script, var_name) in [
        ("set -u\nSCALAR=abc\n(( i < ${#SCALAR[@]} ))\necho after=$?", "SCALAR"),
        (
            "set -u\nSCALAR=abc\nfor ((i=0; i<${#SCALAR[@]}; i++)); do echo x; done\necho after=$?",
            "SCALAR",
        ),
        (
            "set -u\nSCALAR=abc\nfor ((i=0; i<${#SCALAR[*]}; i++)); do echo x; done\necho after=$?",
            "SCALAR",
        ),
        (
            "set -u\nf() { for ((i=0; i<${#COMP_WORDS[@]}; i++)); do echo x; done; }\nCOMP_WORDS=() f\necho after=$?",
            "COMP_WORDS",
        ),
        (
            "set -u\ndeclare -a ARR\nfor ((i=0; i<${#ARR[@]}; i++)); do echo x; done\necho after=$?",
            "ARR",
        ),
    ] {
        let out = run_script(script);
        assert_eq!(
            out.status.code(),
            Some(0),
            "script={script:?} stderr={:?}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&out.stdout), "after=1\n");
        let errs = stderr_lines(&out);
        assert_eq!(
            errs.len(),
            1,
            "expected exactly 1 diagnostic for {script:?}, got {errs:?}"
        );
        assert!(
            errs[0].ends_with(&format!("{var_name}: unbound variable")),
            "unexpected diagnostic for {script:?}: {errs:?}"
        );
    }
}

#[test]
fn nonfatal_array_len_discards_same_line_but_continues_next_line() {
    for script in [
        "set -u\n(( i < ${#UNDEF[@]} )); echo same_line=$?\necho next_line=$?",
        "set -u\nfor ((i=0; i<${#UNDEF[@]}; i++)); do echo x; done; echo same_line=$?\necho next_line=$?",
        "set -u\n(( i < ${#UNDEF[@]} )) || echo fallback=$?\necho next_line=$?",
    ] {
        let out = run_script(script);
        assert_eq!(
            out.status.code(),
            Some(0),
            "script={script:?} stderr={:?}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&out.stdout), "next_line=1\n");
        let errs = stderr_lines(&out);
        assert_eq!(
            errs.len(),
            1,
            "expected exactly 1 diagnostic for {script:?}, got {errs:?}"
        );
        assert!(errs[0].ends_with("UNDEF: unbound variable"));
    }
}

#[test]
fn set_eu_and_controls_preserve_gnu_behavior() {
    // Under set -eu, the non-fatal status 1 still triggers errexit.
    for script in [
        "set -eu\n(( i < ${#UNDEF[@]} ))\necho never",
        "set -eu\nfor ((i=0; i<${#UNDEF[@]}; i++)); do echo x; done\necho never",
    ] {
        let out = run_script(script);
        assert_eq!(out.status.code(), Some(1), "script={script:?}");
        assert_eq!(String::from_utf8_lossy(&out.stdout), "");
        let errs = stderr_lines(&out);
        assert_eq!(errs.len(), 1, "script={script:?} errs={errs:?}");
        assert!(errs[0].ends_with("UNDEF: unbound variable"));
    }

    // Scalar length `${#UNDEF}` (without `[@]`/`[*]`) remains fatal under `set -u` (GNU bash rc=127).
    let out = run_script("set -u\n(( i < ${#UNDEF} ))\necho never");
    assert_eq!(out.status.code(), Some(127));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "");
    let errs = stderr_lines(&out);
    assert_eq!(errs.len(), 1, "errs={errs:?}");
    assert!(errs[0].ends_with("UNDEF: unbound variable"));

    // An initialized empty indexed array succeeds cleanly under `set -u`.
    let out = run_script(
        "set -u\ndeclare -a EMPTY=()\nfor ((i=0; i<${#EMPTY[@]}; i++)); do echo x; done\necho after=$?",
    );
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "after=0\n");
    assert!(stderr_lines(&out).is_empty());
}

#[test]
fn arith_expansion_aborts_before_side_effects_on_unbound_array_len() {
    // GNU bash 5.2+: `${#UNDEF[@]}` inside `$(( ... ))` under `set -u` is a
    // non-fatal expansion error: it abandons the `echo` command with status 1
    // before evaluating `(x=7)`, then continues the script with `x=0`.
    let out = run_script(
        r#"
set -u
x=0
echo $(( ${#UNDEF[@]} + (x=7) ))
echo "x=$x status=$?"
"#,
    );
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "x=0 status=1\n");
    let errs = stderr_lines(&out);
    assert_eq!(errs.len(), 1, "errs={errs:?}");
    assert!(errs[0].ends_with("UNDEF: unbound variable"));
}

#[test]
fn arith_command_stops_assign_default_binds_after_unbound_array_len() {
    // GNU bash 5.2+ left-to-right expansion: `${#UNDEF[@]}` before `${y:=7}`
    // aborts before binding `y`, while `${y:=7}` before `${#UNDEF[@]}` binds `y=7`.
    let out = run_script(
        r#"
set -u
y=
(( ${#UNDEF[@]} + ${y:=7} ))
echo "after_unbound: rc=$? y=$y"
(( ${y:=7} + ${#UNDEF[@]} ))
echo "before_unbound: rc=$? y=$y"
"#,
    );
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "after_unbound: rc=1 y=\nbefore_unbound: rc=1 y=7\n"
    );
    let errs = stderr_lines(&out);
    assert_eq!(errs.len(), 2, "errs={errs:?}");
    assert!(errs[0].ends_with("UNDEF: unbound variable"));
    assert!(errs[1].ends_with("UNDEF: unbound variable"));
}

#[test]
fn arith_cutoff_follows_arith_quotes_cmdsub_nested_defaults_and_recomputes_binds() {
    // Thread 0: single quotes in arithmetic text do not suppress parameter expansion.
    let out = run_script("set -u\ny=\n(( '${#U[@]}' + ${y:=7} ))\necho \"rc=$? y=<$y>\"");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "rc=1 y=<>\n");

    // Thread 1: $(...) child subshell failure does not cut off parent ${y:=7}.
    let out =
        run_script("set -u\ny=\n(( $(printf 1; : ${#U[@]}) + ${y:=7} ))\necho \"rc=$? y=<$y>\"");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "rc=0 y=<7>\n");

    // Thread 2: active nested default containing unbound ${#U[@]} stops later binds.
    let out = run_script("set -u\ny=\n(( ${v:-${#U[@]}} + ${y:=7} ))\necho \"rc=$? y=<$y>\"");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "rc=1 y=<>\n");

    // Thread 3: earlier bind defines `a` so `${#a[@]}` succeeds and `${y:=7}` binds.
    let out = run_script(
        "set -u\ny=\n(( ${a[0]:=1} + ${#a[@]} + ${y:=7} ))\necho \"rc=$? y=<$y> a=<${a[0]}>\"",
    );
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "rc=0 y=<7> a=<1>\n");
}

#[test]
fn arith_fatal_nounset_and_errexit_precedence_with_array_len() {
    // Thread 4a: earlier fatal `$MISSING` takes precedence over later `${#U[@]}` (rc=127).
    let out = run_script("set -u\necho $(( $MISSING + ${#U[@]} ))\necho never");
    assert_eq!(out.status.code(), Some(127));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "");
    let errs = stderr_lines(&out);
    assert_eq!(errs.len(), 1, "errs={errs:?}");
    assert!(
        errs[0].ends_with("MISSING: unbound variable"),
        "errs={errs:?}"
    );

    // Thread 4b: earlier `${#U[@]}` stops before `$MISSING` (non-fatal rc=1).
    let out = run_script("set -u\necho $(( ${#U[@]} + $MISSING ))\necho after=$?");
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "after=1\n");
    let errs = stderr_lines(&out);
    assert_eq!(errs.len(), 1, "errs={errs:?}");
    assert!(errs[0].ends_with("U: unbound variable"), "errs={errs:?}");

    // Thread 5: `set -eu` triggers errexit on `$(( ${#U[@]} ))` in command words.
    let out = run_script("set -eu\necho $(( ${#U[@]} ))\necho never");
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "");
    let errs = stderr_lines(&out);
    assert_eq!(errs.len(), 1, "errs={errs:?}");
    assert!(errs[0].ends_with("U: unbound variable"), "errs={errs:?}");
}
