//! niubash#1508: a foreign `BASH_FUNC_*%%` birth must import
//! function bodies that use extglob patterns.
//!
//! The field case is a cmd-launched niu whose parent environment
//! carries the bash-completion `_comp_*` family exported by an
//! MSYS2/Git-bash session: `_comp_complete_longopt`,
//! `_comp_abspath` and `_comp_compgen_usage` all died at startup with
//! `syntax error near unexpected token `('` at their first extglob
//! pattern, followed by `error importing function definition`.
//!
//! Root cause: the cold-start import was the one reader of a
//! definition text that forgot the extglob parse gate.
//! `classify_exported_function_value` tokenized the rebuilt
//! definition under the process-default gate (off at startup), while
//! function_body's `parse_definition` — used by `export_reparses`
//! ("read as the startup import reads it (with the gate open)") and
//! by `parse_pending` — reads the same text with the gate open, and
//! the respawn import seeds it too (niubash#1183). The import now
//! reads with the gate open and restores the ambient gate, so the
//! definition is admitted exactly as the exporting shell parsed it.
//!
//! Admission is not runtime semantics: once admitted, the body's
//! patterns match under the shell's LIVE extglob option, the same
//! rule a body defined with the option on and called after
//! `shopt -u extglob` follows (rubash#4935 pins the resulting
//! `miss`). The pattern pins below therefore call the imported
//! functions after `shopt -s extglob` — the state the completion
//! machinery itself runs in — and one pin keeps the option off to
//! document the degraded matching. Ordinary script text is
//! untouched: the last pin keeps the script face gated on the
//! script's own shopt cadence.

use std::process::Command;

fn run_with_env(script: &str, envs: &[(&str, &str)]) -> (String, String, Option<i32>) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rubash"));
    cmd.arg("-c").arg(script);
    for (key, value) in envs {
        cmd.env(key, value);
    }
    let output = cmd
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

fn assert_imported(script: &str, envs: &[(&str, &str)], expected_stdout: &str) {
    let (stdout, stderr, code) = run_with_env(script, envs);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, expected_stdout, "stderr: {stderr}");
    assert!(
        !stderr.contains("error importing function definition"),
        "stderr: {stderr}"
    );
    assert!(!stderr.contains("syntax error"), "stderr: {stderr}");
}

const LONGOPT_ENV: (&str, &str) = (
    "BASH_FUNC_probe_longopt%%",
    r"() { case $1 in --!(no-*)dir*) echo dir;; --!(no-*)@(file|path)*) echo file;; *) echo other;; esac; }",
);

/// The `_comp_complete_longopt` shape: `!(...)` in the middle of a
/// case pattern, plus an `@(...)` alternation.
#[test]
fn import_extglob_bang_and_at_patterns() {
    assert_imported(
        "shopt -s extglob\nprobe_longopt --dir; probe_longopt --xpath; probe_longopt --nofile; probe_longopt --plain",
        &[LONGOPT_ENV],
        "dir\nfile\nfile\nother\n",
    );
}

/// The `_comp_abspath` shapes: `?(...)` closing a case pattern, and
/// `+(...)` in a `${var//pattern/replacement}` expansion.
#[test]
fn import_extglob_question_and_plus_patterns() {
    assert_imported(
        "shopt -s extglob\nprobe_up /..; probe_up /../x; probe_up /a; probe_norm //a//b",
        &[
            (
                "BASH_FUNC_probe_up%%",
                r"() { case $1 in /..?(/*)) echo up;; *) echo stay;; esac; }",
            ),
            (
                "BASH_FUNC_probe_norm%%",
                r"() { local v=${1//+(\/)/\/}; echo $v; }",
            ),
        ],
        "up\nup\nstay\n/a/b\n",
    );
}

/// The `_comp_compgen_usage` shape: an optional group and a
/// one-or-more bracket class in one case pattern.
#[test]
fn import_extglob_usage_pattern() {
    assert_imported(
        "shopt -s extglob\nprobe_usage '-['; probe_usage '-[abc'; probe_usage plain",
        &[(
            "BASH_FUNC_probe_usage%%",
            r"() { case $1 in -?(\[)+([a-zA-Z0-9?])) echo opt;; *) echo other;; esac; }",
        )],
        "other\nopt\nother\n",
    );
}

/// Admission does not depend on the runtime option: with extglob
/// left off, the imported function is defined and runs, its
/// patterns matching by the non-extglob rules (the rubash#4935
/// doctrine for a body outliving the option that parsed it).
#[test]
fn import_admission_with_extglob_runtime_off() {
    assert_imported(
        "declare -F probe_longopt; probe_longopt --dir",
        &[LONGOPT_ENV],
        "probe_longopt\nother\n",
    );
}

/// Control: a plain exported function with no extglob imports and
/// runs exactly as before.
#[test]
fn import_plain_function_control() {
    assert_imported(
        "probe_plain",
        &[("BASH_FUNC_probe_plain%%", "() { echo plain-ok; }")],
        "plain-ok\n",
    );
}

/// The fix is import-face only: an ordinary `-c` script whose text
/// uses an extglob pattern with the option off is still a syntax
/// error, and the same text parses once the script itself enables
/// extglob (the read-execute cadence flips the gate line by line),
/// with `?(...)` keeping its zero-or-one meaning.
#[test]
fn script_face_still_gated_by_shopt() {
    let (stdout, stderr, code) =
        run_with_env("case a in ?(a)) echo hit;; *) echo miss;; esac", &[]);
    assert_ne!(code, Some(0), "stdout: {stdout}");
    assert!(stderr.contains("syntax error"), "stderr: {stderr}");

    let (stdout, stderr, code) = run_with_env(
        "shopt -s extglob\ncase a in ?(a)) echo hit;; *) echo miss;; esac\ncase x in ?(a)) echo hit;; *) echo miss;; esac",
        &[],
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "hit\nmiss\n");
}
