//! rubash#4323 (evaluation-entry half): the conditional arithmetic
//! entries (`eval_conditional_arith_value` and its with-writes
//! siblings) used to clone the entire variable table on every call,
//! so any evaluation — `declare -i x=1` included — paid O(#variables).
//! They now seed a scratch table with only the entries the evaluation
//! can reach (identifier closure through stored values).
//!
//! These pins lock the reachability semantics the seeding must
//! preserve: recursive value-as-expression reads, nameref targets,
//! assoc/integer attribute behavior, and write capture through the
//! `&self` subscript path. GNU bash 5.3.20 is the baseline.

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

/// A `declare -i` value is evaluated as an arithmetic expression; a
/// plain literal must bind without any table work changing the value.
#[test]
fn declare_integer_literal() {
    let (stdout, stderr, _) = rubash("declare -i a=1; echo \"a=$a\"");
    assert_eq!(stderr, "", "{stderr:?}");
    assert_eq!(stdout, "a=1\n");
}

/// The evaluated value may read another variable (closure depth 1).
#[test]
fn declare_integer_reads_variable() {
    let (stdout, stderr, _) = rubash("k=41; declare -i a=k+1; echo \"a=$a\"");
    assert_eq!(stderr, "", "{stderr:?}");
    assert_eq!(stdout, "a=42\n");
}

/// A variable's stored value is itself an expression: reading it
/// re-evaluates through the chain (closure depth 2).
#[test]
fn declare_integer_recursive_value_chain() {
    let (stdout, stderr, _) = rubash("y=5; x='y+1'; declare -i a=x; echo \"a=$a\"");
    assert_eq!(stderr, "", "{stderr:?}");
    assert_eq!(stdout, "a=6\n");
}

/// A nameref read resolves through the stored target name.
#[test]
fn declare_integer_nameref_read() {
    let (stdout, stderr, _) = rubash("y=7; declare -n r=y; declare -i a='r+1'; echo \"a=$a\"");
    assert_eq!(stderr, "", "{stderr:?}");
    assert_eq!(stdout, "a=8\n");
}

/// An assoc element read keeps assoc subscript semantics (the seeded
/// entry must carry its attribute word).
#[test]
fn declare_integer_assoc_element_read() {
    let (stdout, stderr, _) =
        rubash("declare -A h=([key]=3); declare -i a='h[key]+1'; echo \"a=$a\"");
    assert_eq!(stderr, "", "{stderr:?}");
    assert_eq!(stdout, "a=4\n");
}

/// An indexed element read with an arithmetic subscript expression.
#[test]
fn declare_integer_indexed_element_read() {
    let (stdout, stderr, _) = rubash("a=(10 20 30); i=1; declare -i b='a[i+1]'; echo \"b=$b\"");
    assert_eq!(stderr, "", "{stderr:?}");
    assert_eq!(stdout, "b=30\n");
}

/// Write capture through the with-writes entry: a side effect inside
/// a subscript arithmetic expansion still lands exactly once.
#[test]
fn subscript_side_effect_still_captured() {
    let (stdout, stderr, _) = rubash("i=0; a=(p q); echo ${a[$(( i++ ))]}; echo \"i=$i\"");
    assert_eq!(stderr, "", "{stderr:?}");
    assert_eq!(stdout, "p\ni=1\n");
}

/// An unset name in a conditional evaluation still reads as 0 (the
/// seeded table must not invent bindings).
#[test]
fn declare_integer_unset_reads_zero() {
    let (stdout, stderr, _) = rubash("declare -i a='never_set+1'; echo \"a=$a\"");
    assert_eq!(stderr, "", "{stderr:?}");
    assert_eq!(stdout, "a=1\n");
}

/// The evaluator probes nounset off the table (the `__RUBASH_SETOPT_*`
/// state keys), so the scratch must carry them: an integer assignment
/// whose RHS names an unbound variable still traps under `set -u`.
#[test]
fn conditional_eval_nounset_integer_rhs_traps() {
    let (stdout, stderr, _) = rubash("set -u; declare -i di; di=undef+1; echo AFTER");
    assert!(!stdout.contains("AFTER"), "stdout: {stdout}");
    assert!(
        stderr.contains("undef: unbound variable"),
        "stderr: {stderr}"
    );
}

/// A declared-but-unset nameref has an attribute word but no value
/// entry; the scratch must still carry the mark, or a bind through it
/// inside a subscript silently becomes a plain variable bind instead
/// of the "not a valid identifier" face (the value still binds).
#[test]
fn conditional_eval_unset_nameref_subscript_bind() {
    let (stdout, stderr, _) = rubash("declare -n ref; a=(x y z); echo \"v=${a[ref=1]} rc=$?\"");
    assert_eq!(stdout, "v=y rc=0\n");
    assert!(
        stderr.contains("`1': not a valid identifier"),
        "stderr: {stderr}"
    );
    assert!(!stderr.contains("echo:"), "stderr: {stderr}");
}
