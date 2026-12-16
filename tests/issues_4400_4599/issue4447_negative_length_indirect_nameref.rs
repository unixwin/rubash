//! Issue rubash#4447: negative length in `${param:offset:length}` — the
//! indirection and nameref operand paths.
//!
//! The headline forms (scalar / `$@` / array, direct spellings) were
//! already GNU-conformant on master and are pinned in
//! `issue4447_negative_length_declare_slice.rs`. This file pins the two
//! operand families the negative-length verdict still misjudged, each
//! verified against GNU bash 5.3.20:
//!
//! * a NAMEREF operand must judge the RESOLVED target's value
//!   (find_variable follows namerefs), not the nameref cell text — the
//!   cell text made `${r:1:-1}` false-error against a scalar target
//!   (`x` is one character, so any offset >= 1 "computed" a negative
//!   end) and `${r:1:-6}` false-pass when the target name was longer
//!   than the offset/length arithmetic needed;
//! * a `!src` operand must resolve t = the parameter the source's value
//!   names (parameter_brace_find_indir) before the verdict — the raw
//!   `!src` spelling had no env cell, so the scan's null probe read it
//!   as unset and the expansion silently clamped the negative length
//!   to an empty result where GNU reports
//!   `substring expression < 0`.
//!
//! Also pinned here: the indirect list-target slice (`!y` with
//! y="arr[@]") must treat an out-of-range negative offset as an EMPTY
//! selection (GNU array slices never clamp to element 0).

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

// ---- Nameref operands: scalar semantics on the RESOLVED target. ----

#[test]
fn issue4447_nameref_negative_length_counts_from_end() {
    let (stdout, stderr, code) =
        rubash("x=abcdef; declare -n r=x; echo \"${r:1:-1}\"; echo after");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "bcde\nafter\n");
    assert_eq!(stderr, "");
}

#[test]
fn issue4447_nameref_negative_length_errors_like_gnu() {
    let (stdout, stderr, code) =
        rubash("x=abcdef; declare -n r=x; echo \"${r:1:-6}\"; echo after");
    assert_eq!(code, Some(1));
    assert_eq!(stdout, "");
    assert!(
        stderr.contains("-6: substring expression < 0"),
        "stderr: {stderr}"
    );
}

#[test]
fn issue4447_nameref_offset_zero_negative_length_scales_with_target() {
    // The cell-text bug's cleanest distinguisher: the cell is "x"
    // (1 char, so 1-0-2 < 0 false-errored) but the resolved value is
    // 6 chars — GNU answers abcd.
    let (stdout, stderr, code) =
        rubash("x=abcdef; declare -n r=x; echo \"${r:0:-2}\"; echo after");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "abcd\nafter\n");
    assert_eq!(stderr, "");
}

#[test]
fn issue4447_nameref_verdict_tracks_target_name_not_cell_text() {
    // The mirror-image false-pass: the cell text "target7" is 7 chars,
    // so 7-1-6 == 0 looked in-range on master while the resolved value
    // (6 chars) computes 6-1-6 < 0 — GNU errors.
    let (stdout, stderr, code) =
        rubash("target7=abcdef; declare -n r=target7; echo \"${r:1:-6}\"; echo after");
    assert_eq!(code, Some(1));
    assert_eq!(stdout, "");
    assert!(
        stderr.contains("-6: substring expression < 0"),
        "stderr: {stderr}"
    );
}

#[test]
fn issue4447_nameref_list_spelling_counts_from_end_for_scalar_target() {
    let (stdout, stderr, code) =
        rubash("x=abcdef; declare -n r=x; echo \"${r[@]:1:-1}\"; echo after");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "bcde\nafter\n");
    assert_eq!(stderr, "");
}

#[test]
fn issue4447_nameref_chain_stops_at_first_non_nameref() {
    // r -> y (plain, value "x"): GNU reads y's VALUE ("x", 1 char), so
    // offset 1 with length -1 computes end 0 < 1 — an error, exactly
    // like the cell-text accident produced on master.
    let (stdout, stderr, code) =
        rubash("x=abcdef; y=x; declare -n r=y; echo \"${r:1:-1}\"; echo after");
    assert_eq!(code, Some(1));
    assert_eq!(stdout, "");
    assert!(
        stderr.contains("-1: substring expression < 0"),
        "stderr: {stderr}"
    );
}

#[test]
fn issue4447_nameref_declare_compound_fans_out() {
    let (stdout, _, code) =
        rubash("x=abcdef; declare -n r=x; declare -a y=(\"${r:1:-1}\"); declare -p y");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "declare -a y=([0]=\"bcde\")\n");
}

#[test]
fn issue4447_nameref_negative_length_errors_in_assignment_context() {
    let (stdout, stderr, code) = rubash(
        "x=abcdef; declare -n r=x; v=\"${r:1:-6}\"; echo \"v=$v rc=$?\"; echo after",
    );
    assert_eq!(code, Some(1));
    assert_eq!(stdout, "");
    assert!(
        stderr.contains("-6: substring expression < 0"),
        "stderr: {stderr}"
    );
}

// ---- Indirect operands: verdict runs on the parameter t names. ----

#[test]
fn issue4447_indirect_negative_length_counts_from_end() {
    // Control (already correct on master): the slice applies to
    // parameter x.
    let (stdout, stderr, code) = rubash("y=x; x=abcdef; echo \"${!y:1:-1}\"; echo after");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "bcde\nafter\n");
    assert_eq!(stderr, "");
}

#[test]
fn issue4447_indirect_negative_length_errors_like_gnu() {
    let (stdout, stderr, code) = rubash("y=x; x=abcdef; echo \"${!y:1:-6}\"; echo after");
    assert_eq!(code, Some(1));
    assert_eq!(stdout, "");
    assert!(
        stderr.contains("-6: substring expression < 0"),
        "stderr: {stderr}"
    );
}

#[test]
fn issue4447_indirect_negative_length_beyond_errors() {
    let (stdout, stderr, code) = rubash("y=x; x=abcdef; echo \"${!y:1:-9}\"; echo after");
    assert_eq!(code, Some(1));
    assert_eq!(stdout, "");
    assert!(
        stderr.contains("-9: substring expression < 0"),
        "stderr: {stderr}"
    );
}

#[test]
fn issue4447_indirect_arith_negative_length_errors() {
    let (stdout, stderr, code) =
        rubash("y=x; x=abcdef; echo \"${!y:1:$((-1))}\"; echo after");
    assert_eq!(code, Some(1));
    assert_eq!(stdout, "");
    assert!(
        stderr.contains("-1: substring expression < 0"),
        "stderr: {stderr}"
    );
}

#[test]
fn issue4447_indirect_digit_source_scales_source_positional() {
    // t = value of $2 ("b", 1 char): end 0 < offset 1 — an error. With
    // b=xyz set the same form slices parameter b instead (GNU probe).
    let (stdout, stderr, code) = rubash("set -- a b c; y=2; echo \"${!y:1:-1}\"; echo after");
    assert_eq!(code, Some(1));
    assert_eq!(stdout, "");
    assert!(
        stderr.contains("-1: substring expression < 0"),
        "stderr: {stderr}"
    );
    let (stdout, stderr, code) =
        rubash("set -- a b c; b=xyz; y=2; echo \"${!y:1:-1}\"; echo after");
    assert_eq!(code, Some(1));
    assert_eq!(stdout, "");
    assert!(
        stderr.contains("-1: substring expression < 0"),
        "stderr: {stderr}"
    );
}

#[test]
fn issue4447_indirect_literal_digit_source_slices_named_target() {
    // ${!2} -> t = "b" -> parameter b (GNU: "${!2:1:-1}" with b=xyz is
    // "y" — xyz minus both ends).
    let (stdout, stderr, code) =
        rubash("set -- a b c; b=xyz; echo \"${!2:1:-1}\"; echo after");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "y\nafter\n");
    assert_eq!(stderr, "");
}

#[test]
fn issue4447_indirect_at_source_errors_unconditionally() {
    // t = "@" names the positional list: a negative length is the
    // VT_POSPARMS unconditional error.
    let (stdout, stderr, code) = rubash("set -- a b c; y=@; echo \"${!y:1:-1}\"; echo after");
    assert_eq!(code, Some(1));
    assert_eq!(stdout, "");
    assert!(
        stderr.contains("-1: substring expression < 0"),
        "stderr: {stderr}"
    );
}

#[test]
fn issue4447_indirect_list_target_negative_length_errors() {
    let (stdout, stderr, code) =
        rubash("arr=(aa bb cc dd); y=\"arr[@]\"; echo \"${!y:1:-1}\"; echo after");
    assert_eq!(code, Some(1));
    assert_eq!(stdout, "");
    assert!(
        stderr.contains("-1: substring expression < 0"),
        "stderr: {stderr}"
    );
}

#[test]
fn issue4447_indirect_list_target_negative_length_in_range_errors() {
    let (stdout, stderr, code) =
        rubash("arr=(aa bb cc dd); y=\"arr[@]\"; echo \"${!y:2:-2}\"; echo after");
    assert_eq!(code, Some(1));
    assert_eq!(stdout, "");
    assert!(
        stderr.contains("-2: substring expression < 0"),
        "stderr: {stderr}"
    );
}

#[test]
fn issue4447_indirect_bare_array_name_reads_element_zero() {
    // t = "arr" reads element 0 ("abcdef", 6 chars): 6-1-7 < 0 — GNU
    // errors.
    let (stdout, stderr, code) = rubash("arr=(abcdef); y=arr; echo \"${!y:1:-7}\"; echo after");
    assert_eq!(code, Some(1));
    assert_eq!(stdout, "");
    assert!(
        stderr.contains("-7: substring expression < 0"),
        "stderr: {stderr}"
    );
}

// ---- Indirect list-target slices: offset semantics. ----

#[test]
fn issue4447_indirect_list_target_out_of_range_negative_offset_is_empty() {
    // GNU array slices never clamp an out-of-range negative offset to
    // element 0 — master printed the whole array here.
    let (stdout, stderr, code) =
        rubash("arr=(aa bb cc dd); y=\"arr[@]\"; echo \"${!y: -9:-1}\"; echo after");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "\nafter\n");
    assert_eq!(stderr, "");
}

#[test]
fn issue4447_indirect_list_target_positive_controls() {
    let (stdout, stderr, code) =
        rubash("arr=(aa bb cc dd); y=\"arr[@]\"; echo \"${!y:1:2}\"; echo after");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "bb cc\nafter\n");
    assert_eq!(stderr, "");
    let (stdout, stderr, code) =
        rubash("arr=(aa bb cc dd); y=\"arr[@]\"; echo \"${!y: -2:1}\"; echo after");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "cc\nafter\n");
    assert_eq!(stderr, "");
}

#[test]
fn issue4447_indirect_scalar_negative_offset_controls() {
    let (stdout, stderr, code) = rubash("y=x; x=abcdef; echo \"${!y: -2}\"; echo after");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "ef\nafter\n");
    assert_eq!(stderr, "");
    let (stdout, stderr, code) = rubash("y=x; x=abcdef; echo \"${!y: -9:-1}\"; echo after");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "\nafter\n");
    assert_eq!(stderr, "");
}
