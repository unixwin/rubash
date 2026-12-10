//! Issue rubash#2905 regression: `printf -v` did not retire the
//! declared-unset bit.
//!
//! A `local NAME` (or bare `declare NAME`) creates the cell
//! att_invisible — rubash's DECLARED_UNSET_VARS mark. Every bind
//! path retires that bit when it stores a value (the state_views
//! discipline: "binding a value retires the declared-unset bit
//! alone"), EXCEPT `printf -v`, whose assign_printf_output stored
//! into the mirror and the typed store but never unmarked. A
//! callee filling the caller's local via `printf -v "words[i]"`
//! therefore left the name marked unbound: `${words[*]}` and
//! `declare -p words` saw the elements, but the nounset length
//! form `${#words[@]}` died with `words: unbound variable`.
//!
//! That pattern is bash-completion's `_comp__reassemble_words`
//! (and the whole `_comp_upvars` family): locals filled by
//! printf -v, then counted with `${#arr[@]}` under the test
//! suite's `set -u` shell — one of the root causes of the
//! bash-completion suite's mass empty-completion failures.
//!
//! GNU semantics (variables.c / subst.c:7502-7517): a variable
//! with a stored value is bound, whatever path stored it; a
//! declared-but-never-bound variable in the length form is
//! unbound (`name: unbound variable`). All expectations below
//! were byte-verified against GNU bash 5.3.20 (script-file
//! probes, 2026-12-09).

use std::process::Command;

/// Run a script FILE in its own scratch directory and return
/// (stdout, stderr, code) — the issue311 harness shape.
fn rubash_file(script: &str) -> (String, String, Option<i32>) {
    let dir = std::env::temp_dir().join(format!(
        "rubash-i2905-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    std::fs::write(dir.join("case.sh"), script).expect("write case.sh");
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("case.sh")
        .current_dir(&dir)
        .output()
        .expect("run rubash file");
    let _ = std::fs::remove_dir_all(&dir);
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

/// The reported shape: a callee fills the caller's `local` array
/// element-by-element with printf -v (the _comp__reassemble_words
/// copy loop); the caller then counts it under `set -u`.
/// GNU prints `count=2 star=[val0 val1]`, rc=0, no stderr.
#[test]
fn printf_v_filled_local_array_counts_under_nounset() {
    let (stdout, stderr, code) = rubash_file(
        "set -u\n\
         setter() { local i; for i in 0 1; do printf -v \"$1[i]\" %s \"val$i\"; done; }\n\
         caller() { local words; setter words; echo \"count=${#words[@]} star=[${words[*]}]\"; }\n\
         caller\n",
    );
    assert_eq!(stdout, "count=2 star=[val0 val1]\n");
    assert!(stderr.is_empty(), "stderr not empty: {stderr}");
    assert_eq!(code, Some(0));
}

/// The scalar form of the same bind: printf -v into a declared
/// local, then the plain length form.
#[test]
fn printf_v_filled_local_scalar_lengths_under_nounset() {
    let (stdout, stderr, code) = rubash_file(
        "set -u\n\
         setter() { printf -v \"$1\" %s filled; }\n\
         caller() { local word; setter word; echo \"len=${#word} val=[$word]\"; }\n\
         caller\n",
    );
    assert_eq!(stdout, "len=6 val=[filled]\n");
    assert!(stderr.is_empty(), "stderr not empty: {stderr}");
    assert_eq!(code, Some(0));
}

/// The associative form: printf -v 'm[key]' from a callee, then
/// the count form under nounset.
#[test]
fn printf_v_filled_local_assoc_counts_under_nounset() {
    let (stdout, stderr, code) = rubash_file(
        "set -u\n\
         setter() { printf -v \"$1[one]\" %s 1; printf -v \"$1[two]\" %s 2; }\n\
         caller() { local -A m; setter m; echo \"count=${#m[@]} one=${m[one]}\"; }\n\
         caller\n",
    );
    assert_eq!(stdout, "count=2 one=1\n");
    assert!(stderr.is_empty(), "stderr not empty: {stderr}");
    assert_eq!(code, Some(0));
}

/// Guard: the fix must not weaken nounset — a declared local that
/// was never bound is still unbound in the length form, with the
/// GNU diagnostic (bare name) and the enclosing command abandoned.
#[test]
fn never_bound_local_still_unbound_in_length_form() {
    let (stdout, stderr, _code) = rubash_file(
        "set -u\n\
         guard() { local never; echo \"count=${#never[@]}\"; echo survived; }\n\
         guard\n\
         echo after\n",
    );
    assert!(!stdout.contains("count="), "stdout: {stdout}");
    assert!(!stdout.contains("survived"), "stdout: {stdout}");
    assert!(stdout.contains("after"), "stdout: {stdout}");
    assert!(
        stderr.contains("never: unbound variable"),
        "stderr: {stderr}"
    );
}
