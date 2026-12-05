//! rubash#4323: the simple-command word pre-scan used to fully evaluate
//! every `$((...))` body it reached (clone the evolved variable table,
//! evaluate in a scratch clone, diff the whole table) purely to record
//! the body's simulated binds. The scan now skips that verdict when no
//! later judgment of the same scan can read the records (nounset off
//! and no `${...}` fragment anywhere in the command).
//!
//! These pins lock the semantics on BOTH sides of the gate: plain
//! arithmetic commands (gate off) must evaluate exactly once with GNU
//! results, and the cross-fragment faces that consume the simulated
//! binds (gate on) must keep adjudicating against the evolved state.
//! GNU bash 5.3.20 is the baseline for every expectation below.

use std::process::Command;

fn rubash(script: &str) -> (String, String, Option<i32>) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .env("LC_ALL", "C.UTF-8")
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

/// Gate off (no `${`, no nounset): an assignment-form arithmetic
/// expansion evaluates once and stores the GNU value.
#[test]
fn assign_form_evaluates_once() {
    let (stdout, stderr, code) = rubash("i=0; i=$(( i + 1 )); i=$(( i + 1 )); echo \"i=$i\"");
    assert_eq!(stderr, "", "{stderr:?}");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "i=2\n");
}

/// Gate off: constant and operator-free bodies keep their values.
#[test]
fn const_and_nooper_bodies() {
    let (stdout, stderr, _) = rubash("i=7; x=$(( 1 + 2 )); y=$(( i )); echo \"$x $y\"");
    assert_eq!(stderr, "", "{stderr:?}");
    assert_eq!(stdout, "3 7\n");
}

/// Gate off: two expansions in one word each evaluate once, left to
/// right, and a nested expansion composes.
#[test]
fn two_expansions_and_nesting() {
    let (stdout, stderr, _) =
        rubash("i=0; x=$(( i + 1 ))$(( i + 1 )); z=$(( $(( i + 1 )) + 1 )); echo \"$x $z\"");
    assert_eq!(stderr, "", "{stderr:?}");
    assert_eq!(stdout, "11 2\n");
}

/// Gate off: a side-effecting body in argument position runs exactly
/// once per expansion — the pre-scan's scratch evaluation must never
/// leak a second increment, and skipping it must not lose the real one.
#[test]
fn argument_position_side_effect_once() {
    let (stdout, stderr, _) = rubash("k=0; echo $(( k += 1 )); echo $(( k += 1 )); echo \"k=$k\"");
    assert_eq!(stderr, "", "{stderr:?}");
    assert_eq!(stdout, "1\n2\nk=2\n");
}

/// Gate off: an unset name inside a body is 0 when nounset is off (the
/// skipped verdict must not invent a nounset trap).
#[test]
fn unset_name_in_body_without_nounset() {
    let (stdout, stderr, code) = rubash("echo $(( never_set + 1 )); echo after");
    assert_eq!(stderr, "", "{stderr:?}");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "1\nafter\n");
}

/// Gate on (`${` present): a later fragment is judged against the
/// arithmetic bind recorded by the walk (rubash#3563 rows 2-3).
#[test]
fn later_fragment_sees_arith_bind() {
    let (stdout, stderr, _) = rubash("echo $(( k=1 )) ${k:?missing}");
    assert_eq!(stderr, "", "{stderr:?}");
    assert_eq!(stdout, "1 1\n");
}

/// Gate on (`${` present): an assoc element write recorded by the
/// walk answers the later element read.
#[test]
fn later_element_read_sees_arith_write() {
    let (stdout, stderr, _) = rubash("declare -A h; echo $(( h[k]=4 )) ${h[k]}");
    assert_eq!(stderr, "", "{stderr:?}");
    assert_eq!(stdout, "4 4\n");
}

/// Gate on (nounset): a later unbraced `$name` is judged against the
/// recorded bind, not the pre-command table.
#[test]
fn nounset_later_plain_read_sees_arith_bind() {
    let (stdout, stderr, code) = rubash("set -u; echo $(( k=1 )) $k");
    assert_eq!(stderr, "", "{stderr:?}");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "1 1\n");
}

/// Gate on (nounset): a genuinely unbound later fragment still traps
/// after the arithmetic bind is recorded.
#[test]
fn nounset_unbound_fragment_still_traps() {
    let (stdout, stderr, _) = rubash("set -u; echo $(( k=1 )) ${never_set:?boom}; echo after");
    assert_eq!(stdout, "", "{stdout:?}");
    assert!(stderr.contains("boom"), "{stderr:?}");
}

/// Cross-unit reads inside one command keep working with the gate
/// off: the second body reads the first body's real bind.
#[test]
fn cross_unit_read_in_one_command() {
    let (stdout, stderr, _) = rubash("echo $(( j=2 )) $(( j+=1 ))");
    assert_eq!(stderr, "", "{stderr:?}");
    assert_eq!(stdout, "2 3\n");
}
