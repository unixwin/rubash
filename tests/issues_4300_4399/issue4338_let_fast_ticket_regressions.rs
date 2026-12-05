//! rubash#4338: `let` operands paid the full per-evaluation ticket on
//! every operand (shopt lookups, the EXP_EXPANDED marker insert/remove,
//! the PIPESTATUS reconcile, the dynamic-context snapshot, the write
//! sync) while the `(( ))` entry skipped that ticket for
//! identity-alphabet expressions via the #607 fast ticket. The gate now
//! admits the no-expand entry too: the identity alphabet spells no `[`
//! or `$`, and the state gate admits only unset / plain-decimal reads,
//! so no subscript is ever resolved and the EXP_EXPANDED marker — whose
//! only reader is subscript resolution — is unobservable on the fast
//! path.
//!
//! These pins lock the semantics on BOTH sides of the gate: admitted
//! shapes (plain assignments, writes, plain-decimal reads) and the
//! shapes that must stay on the slow ticket (`$` operands, subscript
//! operands, expression-valued variables, dynamic names, `__RUBASH_`
//! spellings) behave exactly as before. GNU bash 5.3.20 is the
//! baseline for every expectation below.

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

/// Fast-admitted shapes: assignment and plain-decimal reads evaluate
/// with GNU values, including the leading-zero octal read.
#[test]
fn let_plain_assignment_and_decimal_reads() {
    let (stdout, stderr, code) = rubash("x=41; let 'i=x+1'; y=010; let 'j=y'; echo \"i=$i j=$j\"");
    assert_eq!(stderr, "", "{stderr:?}");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "i=42 j=8\n");
}

/// Fast-admitted shapes: operands evaluate left to right with side
/// effects in order, and the exit status is the LAST operand's value
/// (zero -> 1, nonzero -> 0).
#[test]
fn let_multi_operand_order_and_status() {
    let (stdout, stderr, _) = rubash(
        "i=0; let 'i=i+1' 'i=i*10' 'j=i+2'; r1=$?; let '1+1' '0'; r2=$?; \
         let '0' '5'; r3=$?; echo \"i=$i j=$j $r1 $r2 $r3\"",
    );
    assert_eq!(stderr, "", "{stderr:?}");
    assert_eq!(stdout, "i=10 j=12 0 1 0\n");
}

/// Fast-admitted write shapes: pre/post increment, compound
/// assignment, shifts and the ternary keep their values, and each
/// side effect lands exactly once.
#[test]
fn let_write_forms_evaluate_once() {
    let (stdout, stderr, _) =
        rubash("i=1; let 'i++' '++i' 'i+=5' 'i*=2'; echo \"i=$i\"; let 'i<<=1' 'k=i>10?7:9'; echo \"i=$i k=$k\"");
    assert_eq!(stderr, "", "{stderr:?}");
    assert_eq!(stdout, "i=16\ni=32 k=7\n");
}

/// nounset: an identifier-free fast operand skips the scan but keeps
/// the verdict; an unbound identifier read still traps at the
/// evaluator's own read point.
#[test]
fn let_nounset_faces() {
    let (stdout, stderr, code) =
        rubash("set -u; let '1+2'; echo \"rc=$?\"; v=4; let 'i=v+1'; echo \"i=$i\"");
    assert_eq!(stderr, "", "{stderr:?}");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "rc=0\ni=5\n");

    let (stdout, stderr, code) = rubash("set -u; let 'undefvar+1'; echo after");
    assert_eq!(code, Some(127));
    assert_eq!(stdout, "");
    assert!(stderr.contains("undefvar: unbound variable"), "{stderr:?}");
}

/// Slow side of the gate: a `$` in the operand is EXP_EXPANDED data —
/// readtok junk ("operand expected"), never re-expanded — while the
/// same text after ordinary word expansion evaluates normally.
#[test]
fn let_dollar_operand_is_data_not_reexpanded() {
    let (stdout, stderr, _) = rubash("x=7; let 'i=$x+1'; echo \"rc=$? i=[$i]\"");
    assert_eq!(stdout, "rc=1 i=[]\n");
    assert!(stderr.contains("operand expected"), "{stderr:?}");

    let (stdout, stderr, _) = rubash("x=7; i=0; let i=$x+1; echo \"i=$i\"");
    assert_eq!(stderr, "", "{stderr:?}");
    assert_eq!(stdout, "i=8\n");
}

/// Slow side of the gate: a variable holding an expression string
/// still recurses into the nested evaluator (the state gate rejects
/// non-plain-decimal bindings).
#[test]
fn let_expression_valued_variable_recurses() {
    let (stdout, stderr, _) = rubash("x='y+1'; y=3; let 'i=x'; echo \"i=$i\"");
    assert_eq!(stderr, "", "{stderr:?}");
    assert_eq!(stdout, "i=4\n");
}

/// Slow side of the gate: dynamic-context names are rejected by the
/// shape gate and still resolve through the snapshot.
#[test]
fn let_dynamic_name_resolves() {
    let (stdout, stderr, _) =
        rubash("let 'b=BASHPID'; case $b in ''|*[!0-9]*) echo nonnum;; *) echo num;; esac");
    assert_eq!(stderr, "", "{stderr:?}");
    assert_eq!(stdout, "num\n");
}

/// Slow side of the gate: subscript operands keep the
/// `array_expand_once` verbatim-key semantics — `a[""]` under the
/// option is junk, not a quote-removed empty key.
#[test]
fn let_expand_once_verbatim_subscript() {
    // The verbatim `""` subscript error is an expansion-time evalerror:
    // it aborts the -c script (stock behavior, pinned as observed).
    let (stdout, stderr, code) = rubash(
        "shopt -s array_expand_once; a=(10 20 30); i=1; let 'a[i+1]=99'; \
         echo \"a2=${a[2]}\"; let 'a[\"\"]=26'; echo unreachable",
    );
    assert_eq!(code, Some(1));
    assert_eq!(stdout, "a2=99\n");
    assert!(stderr.contains("operand expected"), "{stderr:?}");
}

/// An error operand stops the list: later operands never evaluate
/// and the status is 1.
#[test]
fn let_error_stops_operand_list() {
    let (stdout, stderr, _) = rubash("i=0; let 'i=1' '%' 'i=2'; echo \"rc=$? i=$i\"");
    assert_eq!(stdout, "rc=1 i=1\n");
    assert!(stderr.contains("operand expected"), "{stderr:?}");
}

/// Readonly and integer-attribute faces ride the same entries and
/// keep their diagnostics and coercion.
#[test]
fn let_readonly_and_integer_attribute() {
    let (stdout, stderr, _) = rubash("readonly r=1; let 'r=2'; echo \"rc=$? r=$r\"");
    assert_eq!(stdout, "rc=1 r=1\n");
    assert!(stderr.contains("readonly variable"), "{stderr:?}");

    let (stdout, stderr, _) = rubash("declare -i d; let 'd=3+4'; echo \"d=$d\"");
    assert_eq!(stderr, "", "{stderr:?}");
    assert_eq!(stdout, "d=7\n");
}
