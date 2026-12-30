//! niubash#1183: a function whose body uses extglob patterns must
//! survive transport into the input process-substitution child.
//!
//! Since rubash#3250 the parser judges extglob legality at read time
//! against the live parse gate (`PARSE_EXTENDED_GLOB`); a fresh process
//! starts with the gate off, and `Executor::new` imports the
//! transported `BASH_FUNC_*%%` definitions before any shopt state is
//! applied. The input-procsub spawn (`spawn_input_process_substitution
//! _child`) is the one fork-emulation birth whose functions ride those
//! env entries (its sibling forms ride the respawn state channel or a
//! source prelude), so its import rejected every extglob-bodied
//! definition the parent had parsed legally — in the field, the
//! bash-completion `_comp_*` family vanished at every niu startup
//! whose prompt machinery built a `<(...)` child (first bad release:
//! niubash 1.5.1, when the read-time gate landed). GNU's procsub child
//! is a real fork: it inherits the parsed function and the parent's
//! parser state wholesale and never re-parses.
//!
//! The fix seeds the parse gate from the transported
//! `__RUBASH_SHOPT_STATE` for a validated internal respawn immediately
//! before the import. The import itself reads every definition with
//! the gate open (classify_exported_function_value, niubash#1508) —
//! the reading function_body's export_reparses pins as the startup
//! import's own — so a foreign birth imports extglob bodies too, and
//! the control below pins that.

use std::process::Command;

// Every consumer below is a windows-gated transport pin (the procsub
// birth is windows-only), so the helpers gate with it to stay live in
// step with their callers.
#[cfg(windows)]
fn run_rubash(script: &str) -> (String, String, Option<i32>) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .env_remove("BASH_ENV")
        .env_remove("WINUXSH_ROOT")
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

// One definition per line: each line is its own read unit, so the
// `shopt` on line 1 has flipped the parent's gate before line 2 is
// parsed (the read-execute cadence) — the plugin-loader contract.
#[cfg(windows)]
const DEFINE: &str =
    "shopt -s extglob\n_comp_x() { case $1 in ?(a)) echo hit;; *) echo miss;; esac; }\n";

/// The procsub transport is a process birth only on Windows
/// (elsewhere the child is a real fork and inherits the parsed
/// function directly), so the transport pins are Windows-gated.
#[cfg(windows)]
#[test]
fn input_procsub_inherits_extglob_function_not_exported() {
    // The field configuration: plugin-defined functions are not
    // `export -f`ed; the procsub transport carries the whole table.
    let (stdout, stderr, code) = run_rubash(&format!("{DEFINE}cat <(_comp_x a)"));
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "hit\n");
    assert!(
        !stderr.contains("error importing function definition"),
        "stderr: {stderr}"
    );
}

#[cfg(windows)]
#[test]
fn input_procsub_inherits_extglob_function_exported() {
    let (stdout, stderr, code) =
        run_rubash(&format!("{DEFINE}export -f _comp_x\ncat <(_comp_x a)"));
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "hit\n");
    assert!(
        !stderr.contains("error importing function definition"),
        "stderr: {stderr}"
    );
}

#[cfg(windows)]
#[test]
fn pipeline_stage_inherits_extglob_function() {
    // Sibling respawn form (state channel): must keep working.
    let (stdout, stderr, code) = run_rubash(&format!(
        "{DEFINE}export -f _comp_x\n_comp_x a | cat; _comp_x z | cat"
    ));
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "hit\nmiss\n");
    assert!(
        !stderr.contains("error importing function definition"),
        "stderr: {stderr}"
    );
}

/// Portable control (niubash#1508): a foreign `BASH_FUNC_` birth
/// carrying an extglob body imports cleanly — the import reads the
/// definition with the extglob parse gate open, the reading
/// function_body's export_reparses pins as the startup import's own,
/// so the definition is admitted exactly as the exporting shell
/// parsed it. The call below enables extglob first because pattern
/// matching follows the LIVE option (the rubash#4935 doctrine).
#[test]
fn foreign_env_extglob_function_is_imported() {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg("shopt -s extglob\n_comp_x a")
        .env(
            "BASH_FUNC__comp_x%%",
            "() { case $1 in ?(a)) echo hit;; *) echo miss;; esac; }",
        )
        .env_remove("BASH_ENV")
        .env_remove("WINUXSH_ROOT")
        .output()
        .expect("run rubash");
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert_eq!(output.status.code(), Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "hit\n");
    assert!(
        !stderr.contains("error importing function definition"),
        "stderr: {stderr}"
    );
}

/// rubash#4935: a function parsed while `extglob` is enabled must still
/// survive transport into an internal process-substitution child after
/// `shopt -u extglob` disables the option, while the child executes with
/// `extglob` off (matching GNU bash).
#[cfg(windows)]
#[test]
fn input_procsub_inherits_extglob_function_after_disable() {
    let (stdout, stderr, code) = run_rubash(&format!("{DEFINE}shopt -u extglob\ncat <(_comp_x a)"));
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "miss\n");
    assert!(
        !stderr.contains("error importing function definition"),
        "stderr: {stderr}"
    );
}

#[test]
fn issue4935_procsub_keeps_private_extglob_functions_out_of_grandchild_env() {
    let script = r#"
shopt -s extglob
_comp_x() { case $1 in ?(a)) echo hit;; *) echo miss;; esac; }
public_fn() { echo exported; }
export -f public_fn
shopt -u extglob
cat <(_comp_x a; "$NEXT_SHELL" -c 'type -t _comp_x || echo private; public_fn')
"#;
    let bin = env!("CARGO_BIN_EXE_rubash");
    let out = Command::new(bin)
        .args(["-c", script])
        .env("NEXT_SHELL", bin)
        .env_remove("BASH_ENV")
        .env_remove("WINUXSH_ROOT")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert!(out.stderr.is_empty(), "{out:?}");
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "miss\nprivate\nexported\n"
    );
}
