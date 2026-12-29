//! Issue rubash#4447: negative length in `${param:offset:length}`.
//!
//! GNU bash 5.3.20 semantics (verified with script-file probes against
//! the oracle): an in-range negative length on a list form (`$@`,
//! `$*`, `name[@]`, `name[*]`) is an expansion error
//! (`substring expression < 0`); a scalar negative length counts back
//! from the end of the string; a slice whose start resolves out of
//! range is a silent EMPTY result. The plain expansion paths already
//! implemented all of this on master, but the declaration-builtin
//! compound path (`declare`/`local`/`typeset -a y=("${@: -9:-1}")`)
//! misread the slice body as a `${name-word}` expansion -- the `:-`
//! of the length looks like the default operator -- claimed it as ONE
//! glued value, and stored a single empty element for an out-of-range
//! slice where GNU stores zero elements. The fix declines the
//! single-value claim for valid list-form substrings in
//! `whole_word_parameter_single_value`, leaving them to the slice
//! fan-out arms.
//!
//! Expected outputs verified against GNU bash 5.3.20.

use std::process::Command;

fn rubash(script: &str) -> (String, String, Option<i32>) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

// ---- The issue's headline forms (already correct on master; pinned
// ---- so the behaviour cannot regress silently). ----

#[test]
fn issue4447_at_negative_length_errors_like_gnu() {
    let (stdout, stderr, code) = rubash("set -- a b c\necho \"${@:1:-1}\"\necho after");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "after\n");
    assert!(
        stderr.contains("-1: substring expression < 0"),
        "stderr: {stderr}"
    );
}

#[test]
fn issue4447_scalar_negative_length_counts_from_end_and_errors() {
    let (stdout, stderr, code) =
        rubash("x=abcdef\necho \"${x:1:-1}\"\necho \"${x:1:-6}\"\necho after");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "bcde\nafter\n");
    assert!(
        stderr.contains("-6: substring expression < 0"),
        "stderr: {stderr}"
    );
}

#[test]
fn issue4447_declare_in_range_negative_length_errors() {
    let (stdout, stderr, _) =
        rubash("set -- a b c d\ndeclare -a y=(\"${@:1:-1}\")\necho \"drc=$?\"");
    assert_eq!(stdout, "drc=1\n");
    assert!(
        stderr.contains("-1: substring expression < 0"),
        "stderr: {stderr}"
    );
}

// ---- The divergent corner fixed by this issue: declaration-builtin
// ---- compounds must store ZERO elements for an out-of-range list
// ---- slice (these failed on master, storing [0]=""). ----

#[test]
fn issue4447_declare_at_out_of_range_negative_length_stores_no_elements() {
    let (stdout, stderr, code) =
        rubash("set -- a b c d\ndeclare -a y=(\"${@: -9:-1}\")\ndeclare -p y");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "declare -a y=()\n");
    assert_eq!(stderr, "");
}

#[test]
fn issue4447_declare_array_out_of_range_negative_length_stores_no_elements() {
    let (stdout, stderr, code) =
        rubash("arr=(aa bb cc dd)\ndeclare -a y=(\"${arr[@]: -9:-1}\")\ndeclare -p y");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "declare -a y=()\n");
    assert_eq!(stderr, "");
}

#[test]
fn issue4447_local_at_out_of_range_negative_length_stores_no_elements() {
    // Inside the function the positional list is empty, so offset 2
    // resolves out of range: GNU stores zero elements, no error.
    let (stdout, stderr, code) = rubash("f() { local -a y=(\"${@:2:-1}\"); declare -p y; }\nf");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "declare -a y=()\n");
    assert_eq!(stderr, "");
}

#[test]
fn issue4447_declare_at_out_of_range_positive_length_stores_no_elements() {
    let (stdout, _, code) = rubash("set -- a b c d\ndeclare -a y=(\"${@: -9:2}\")\ndeclare -p y");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "declare -a y=()\n");
}

#[test]
fn issue4447_typeset_at_out_of_range_negative_length_stores_no_elements() {
    let (stdout, _, code) = rubash("set -- a b c d\ntypeset -a y=(\"${@: -9:-1}\")\ndeclare -p y");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "declare -a y=()\n");
}

// ---- Neighbouring behaviour the fix must not disturb. ----

#[test]
fn issue4447_declare_scalar_empty_slice_stays_one_element() {
    // A scalar substring is always exactly one field, even when empty.
    let (stdout, _, code) = rubash("x=abcdef\ndeclare -a y=(\"${x:10}\")\ndeclare -p y");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "declare -a y=([0]=\"\")\n");
}

#[test]
fn issue4447_declare_in_range_slice_still_fans_out() {
    let (stdout, _, code) =
        rubash("arr=(aa bb cc dd)\ndeclare -a y=(\"${arr[@]:1:2}\")\ndeclare -p y");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "declare -a y=([0]=\"bb\" [1]=\"cc\")\n");
}

#[test]
fn issue4447_declare_word_operator_still_claims_single_value() {
    // A genuine `${name:-word}` / `${name:=word}` body is NOT a slice:
    // the glued single-value claim must keep working.
    let (stdout, _, code) = rubash("declare -a y=(\"${v:=x y}\")\ndeclare -p y");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "declare -a y=([0]=\"x y\")\n");
    let (stdout, _, code) = rubash("declare -a y=(\"${v:-x y}\")\ndeclare -p y");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "declare -a y=([0]=\"x y\")\n");
}

// ---- Indirect (`${!p:offset:length}`) and nameref (`declare -n r=...`) ----
// ---- negative-length substring slices (follow-up gaps for #4447).      ----

#[test]
fn issue4447_indirect_list_and_positional_negative_length_errors() {
    for (label, script) in [
        (
            "ind_pos_at",
            "set -- a b c\np='@'\necho \"<${!p:1:-1}>\"\necho after",
        ),
        (
            "ind_pos_star",
            "set -- a b c\np='*'\necho \"<${!p:1:-1}>\"\necho after",
        ),
        (
            "ind_arr_at",
            "a=(a b c)\np='a[@]'\necho \"<${!p:1:-1}>\"\necho after",
        ),
        (
            "ind_arr_star",
            "a=(a b c)\np='a[*]'\necho \"<${!p:1:-1}>\"\necho after",
        ),
        (
            "ind_assoc_at",
            "declare -A m=([k]=v)\np='m[@]'\necho \"<${!p:0:-1}>\"\necho after",
        ),
        (
            "ind_pos1_arr",
            "a=(x y z)\nset -- 'a[@]'\necho \"<${!1:1:-1}>\"\necho after",
        ),
    ] {
        let (stdout, stderr, code) = rubash(script);
        assert_eq!(code, Some(0), "{label}: code");
        assert_eq!(stdout, "after\n", "{label}: stdout");
        assert!(
            stderr.contains("-1: substring expression < 0"),
            "{label}: stderr={stderr:?}"
        );
    }

    // Empty array and empty $@ via indirect take GNU's NULL early return (no error).
    for (label, script) in [
        ("ind_arr_empty", "a=()\np='a[@]'\necho \"<${!p:0:-1}>\""),
        ("ind_pos_empty", "set --\np='@'\necho \"<${!p:1:-1}>\""),
    ] {
        let (stdout, stderr, code) = rubash(script);
        assert_eq!(code, Some(0), "{label}: code");
        assert_eq!(stdout, "<>\n", "{label}: stdout");
        assert_eq!(stderr, "", "{label}: stderr");
    }
}

#[test]
fn issue4447_indirect_scalar_and_nameref_name_negative_length() {
    for (label, script, expected_err) in [
        (
            "ind_str_err",
            "s=abcde\np=s\necho \"<${!p:3:-3}>\"\necho after",
            "-3: substring expression < 0",
        ),
        (
            "ind_str_at_err",
            "s=abcde\np='s[@]'\necho \"<${!p:3:-3}>\"\necho after",
            "-3: substring expression < 0",
        ),
        (
            "ind_arr_elem_err",
            "a=(abcde)\np='a[0]'\necho \"<${!p:3:-3}>\"\necho after",
            "-3: substring expression < 0",
        ),
        (
            "ind_empty_str",
            "s=''\np=s\necho \"<${!p:0:-1}>\"\necho after",
            "-1: substring expression < 0",
        ),
        (
            "ind_nameref_name_err",
            "s=abcde\ndeclare -n r=s\necho \"<${!r:0:-2}>\"\necho after",
            "-2: substring expression < 0",
        ),
        (
            "ind_pos1_str",
            "s=abcde\nset -- s\necho \"<${!1:3:-3}>\"\necho after",
            "-3: substring expression < 0",
        ),
        (
            "ind_arr_src_str",
            "s=abcde\np=(s)\necho \"<${!p[0]:3:-3}>\"\necho after",
            "-3: substring expression < 0",
        ),
        (
            "ind_raw_len_expr",
            "s=abcde\np=s\nn=3\necho \"<${!p:3: -n}>\"\necho after",
            " -n: substring expression < 0",
        ),
    ] {
        let (stdout, stderr, code) = rubash(script);
        assert_eq!(code, Some(0), "{label}: code");
        assert_eq!(stdout, "after\n", "{label}: stdout");
        assert!(
            stderr.contains(expected_err),
            "{label}: expected {expected_err:?} in stderr={stderr:?}"
        );
    }

    // Valid negative-length indirect scalar slice under both `s` and `s[@]`.
    let (stdout, stderr, code) =
        rubash("s=abcde\np=s\nq='s[@]'\necho \"<${!p:1:-1}><${!q:1:-1}>\"");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "<bcd><bcd>\n");
    assert_eq!(stderr, "");
}

#[test]
fn issue4447_nameref_scalar_negative_length_dereferences_target() {
    // Previously `parameter_error_value` read the nameref's cell text ("s",
    // len 1) instead of dereferencing to `s` ("abcde", len 5), causing a false
    // error on valid `${r:1:-1}`, silent clamping on invalid `${r:3:-3}`, and
    // a false error on unset short targets (`unset x; declare -n r=x; ${r:0:-2}`).
    let (stdout, stderr, code) = rubash("s=abcde\ndeclare -n r=s\necho \"<${r:1:-1}>\"");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "<bcd>\n");
    assert_eq!(stderr, "");

    let (stdout, stderr, code) = rubash("unset x\ndeclare -n r=x\necho \"<${r:0:-2}>\"");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "<>\n");
    assert_eq!(stderr, "");

    for (label, script, expected_err) in [
        (
            "nr_str_err",
            "s=abcde\ndeclare -n r=s\necho \"<${r:3:-3}>\"\necho after",
            "-3: substring expression < 0",
        ),
        (
            "nr_str_at_err",
            "s=abcde\ndeclare -n r=s\necho \"<${r[@]:3:-3}>\"\necho after",
            "-3: substring expression < 0",
        ),
        (
            "nr_chain_err",
            "s=abcde\ndeclare -n r1=s\ndeclare -n r2=r1\necho \"<${r2:3:-3}>\"\necho after",
            "-3: substring expression < 0",
        ),
        (
            "nr_empty_str",
            "s=''\ndeclare -n r=s\necho \"<${r:0:-1}>\"\necho after",
            "-1: substring expression < 0",
        ),
        (
            "nr_raw_len_expr",
            "s=abcde\ndeclare -n r=s\nn=3\necho \"<${r:3: -n}>\"\necho after",
            " -n: substring expression < 0",
        ),
    ] {
        let (stdout, stderr, code) = rubash(script);
        assert_eq!(code, Some(0), "{label}: code");
        assert_eq!(stdout, "after\n", "{label}: stdout");
        assert!(
            stderr.contains(expected_err),
            "{label}: expected {expected_err:?} in stderr={stderr:?}"
        );
    }
}
