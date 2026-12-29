//! rubash#2666 — under `set -u`, the `${name@x}` attribute-transform
//! boundness rule diverges from GNU bash 5.3.20 for array operands.
//!
//! GNU law (probed against vendored GNU bash 5.3.20, new-exp15.sub):
//!
//! * the attribute-display transforms `${name@a}` / `${name@A}` are bound
//!   when the array has ANY element — variables.c:1912 `var_isset`
//!   (`var->value != 0`) is the cell test, an array cell pointer is
//!   non-NULL the moment one element exists, and parameter_brace_transform
//!   (subst.c:8927) explicitly admits a NULL value for `xc == 'a'/'A'`.
//!   `declare -a A=([1]=one)` keeps `${A@a}` bound (prints `a`) while the
//!   scalar form `${A}` (array.c:657 `array_reference(cell, 0)`) is
//!   unbound.
//! * every other transform (`@Q`, `@K`, `@P`, `@E`, `@U`) consumes the
//!   scalar value, so the unbound check uses the element-0 rule: sparse
//!   (`A=([1]=one)`) and empty (`A=()`) arrays both report
//!   `A: unbound variable` for `${A@Q}`.
//!
//! rubash applied the element-0 rule to `@a`/`@A` (false unbound on sparse
//! arrays) and skipped the unbound check entirely for the other transforms
//! (silent empty expansion where GNU reports unbound).

use std::path::{Path, PathBuf};
use std::process::Command;

fn tempdir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rubash2666-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create tempdir");
    dir
}

struct Run {
    stdout: String,
    stderr: String,
}

fn run_script(dir: &Path, name: &str, body: &str) -> Run {
    let script = dir.join(name);
    std::fs::write(&script, body).expect("write script");
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg(name)
        .current_dir(dir)
        .output()
        .expect("run rubash");
    Run {
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

#[test]
fn issue2666_sparse_indexed_array_attribute_transform_is_bound() {
    // GNU: `set -u; declare -a A=([1]=one); echo ${A@a}` prints `a`.
    let dir = tempdir("sparse-a");
    let run = run_script(
        &dir,
        "s.sh",
        "set -u\ndeclare -a A=([1]=one)\necho \"<${A@a}>\"\n",
    );
    assert_eq!(run.stdout, "<a>\n", "stdout");
    assert!(
        !run.stderr.contains("unbound variable"),
        "stderr must not report unbound: {:?}",
        run.stderr
    );
}

#[test]
fn issue2666_sparse_assoc_array_attribute_transform_is_bound() {
    // GNU: `set -u; declare -A B=([k]=v); echo ${B@a}` prints `A`
    // (the associative attribute letter).
    let dir = tempdir("sparse-assoc");
    let run = run_script(
        &dir,
        "s.sh",
        "set -u\ndeclare -A B=([k]=v)\necho \"<${B@a}>\"\n",
    );
    assert_eq!(run.stdout, "<A>\n", "stdout");
    assert!(
        !run.stderr.contains("unbound variable"),
        "stderr must not report unbound: {:?}",
        run.stderr
    );
}

#[test]
fn issue2666_sparse_array_declare_transform_is_bound() {
    // GNU: `set -u; declare -a A=([1]=one); echo ${A@A}` prints
    // `declare -a A` (attribute display with no element-0 value).
    let dir = tempdir("sparse-declare");
    let run = run_script(
        &dir,
        "s.sh",
        "set -u\ndeclare -a A=([1]=one)\necho \"<${A@A}>\"\n",
    );
    assert_eq!(run.stdout, "<declare -a A>\n", "stdout");
    assert!(
        !run.stderr.contains("unbound variable"),
        "stderr must not report unbound: {:?}",
        run.stderr
    );
}

#[test]
fn issue2666_sparse_array_value_transform_reports_unbound() {
    // GNU: `set -u; declare -a A=([1]=one); echo ${A@Q}` reports
    // `A: unbound variable` (the @Q transform consumes the scalar value,
    // array.c:657 element-0 rule).
    let dir = tempdir("sparse-q");
    let run = run_script(
        &dir,
        "s.sh",
        "set -u\ndeclare -a A=([1]=one)\necho \"<${A@Q}>\"\necho done\n",
    );
    assert!(
        run.stderr.contains("A: unbound variable"),
        "stderr must report A: unbound variable: {:?}",
        run.stderr
    );
    assert!(
        !run.stdout.contains("<'"),
        "stdout must not contain an expansion: {:?}",
        run.stdout
    );
}

#[test]
fn issue2666_empty_array_value_transform_reports_unbound() {
    // GNU: `set -u; declare -a A=(); echo ${A@Q}` reports
    // `A: unbound variable`.
    let dir = tempdir("empty-q");
    let run = run_script(&dir, "s.sh", "set -u\ndeclare -a A=()\necho \"<${A@Q}>\"\n");
    assert!(
        run.stderr.contains("A: unbound variable"),
        "stderr must report A: unbound variable: {:?}",
        run.stderr
    );
}

#[test]
fn issue2666_sparse_array_indirect_attribute_transform_is_bound() {
    // GNU: `set -u; declare -a A=([1]=one); bar=A; echo ${!bar@a}` prints `a`
    // (new-exp15.sub line 29 -uc block).
    let dir = tempdir("sparse-indirect");
    let run = run_script(
        &dir,
        "s.sh",
        "set -u\ndeclare -a A=([1]=one)\nbar=A\necho \"<${!bar@a}>\"\n",
    );
    assert_eq!(run.stdout, "<a>\n", "stdout");
    assert!(
        !run.stderr.contains("unbound variable"),
        "stderr must not report unbound: {:?}",
        run.stderr
    );
}

#[test]
fn issue2666_empty_array_attribute_transform_stays_unbound() {
    // GNU: `set -u; declare -a A=(); echo ${A@a}` still reports unbound —
    // the any-element rule has zero elements to find (new-exp15.sub line
    // 20 -uc block, `.right` carries the diagnostic).
    let dir = tempdir("empty-a");
    let run = run_script(&dir, "s.sh", "set -u\ndeclare -a A=()\necho \"<${A@a}>\"\n");
    assert!(
        run.stderr.contains("A: unbound variable"),
        "stderr must report A: unbound variable: {:?}",
        run.stderr
    );
}

#[test]
fn issue2666_scalar_attribute_transform_unchanged() {
    // Guard: a set scalar keeps `${s@a}` bound; an unset scalar keeps the
    // unbound diagnostic for every transform.
    let dir = tempdir("scalar");
    let run = run_script(
        &dir,
        "s.sh",
        "set -u\ns=hi\necho \"<${s@a}>\"\necho \"<${s@Q}>\"\n",
    );
    assert!(
        !run.stderr.contains("unbound variable"),
        "set scalar must stay bound: {:?}",
        run.stderr
    );
    let run2 = run_script(&dir, "s2.sh", "set -u\necho \"<${unsetvar2666@Q}>\"\n");
    assert!(
        run2.stderr.contains("unsetvar2666: unbound variable"),
        "unset scalar must report unbound: {:?}",
        run2.stderr
    );
}
