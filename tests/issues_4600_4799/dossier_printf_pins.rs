//! printf performance dossier — fail-first pins on the executor routes.
//!
//! The patch replaces printf's one-chunk-per-pass output with GNU's
//! line-buffered stdio flush points, compiles the format once per
//! invocation, counts `%n` in bytes per pass, and treats a width or
//! precision digit run that overflows usize as the overflow it is. These
//! scripts pin the observable GNU bash 5.3.20 results through the real
//! dispatch faces (plain, redirected, merged 2>&1, pipeline stage,
//! command substitution, -v). Every expectation below was recorded from
//! bash 5.3.20 (third_party/bash pin 9c465866, LC_ALL=C.UTF-8) and fails
//! on the pre-patch tree.

#![cfg(unix)]

use std::process::Command;

fn run_script(tag: &str, script: &str) -> (String, String, Option<i32>) {
    let dir = std::env::temp_dir().join(format!(
        "rubash-printf-dossier-{tag}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create tempdir");
    let case = dir.join("case.sh");
    std::fs::write(&case, script).expect("write fixture");
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .current_dir(&dir)
        .env("LC_ALL", "C.UTF-8")
        .arg(&case)
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run rubash");
    let _ = std::fs::remove_dir_all(&dir);
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

#[test]
fn dossier_merged_stream_order_without_newline() {
    let (stdout, _, code) =
        run_script("order-nonl", "printf '%d,' 5 bad 7 2>&1; echo \" rc=$?\"\n");
    assert_eq!(code, Some(0));
    let prefix = &stdout[..stdout.find("printf:").expect("diagnostic present")];
    assert!(prefix.ends_with(": line 1: "), "{stdout:?}");
    assert_eq!(
        stdout,
        format!("{prefix}printf: bad: invalid number\n5,0,7, rc=1\n")
    );
}

#[test]
fn dossier_merged_stream_order_mid_line() {
    let (stdout, _, _) = run_script("order-mixed", "printf '%d,%d\\n' 5 bad 7 2>&1\n");
    let prefix = &stdout[..stdout.find("printf:").expect("diagnostic present")];
    assert_eq!(
        stdout,
        format!("{prefix}printf: bad: invalid number\n5,0\n7,0\n")
    );
}

#[test]
fn dossier_fatal_error_precedes_unflushed_text() {
    let (stdout, _, _) = run_script("fatal", "printf 'a\\nb%yc' 2>&1; echo \" rc=$?\"\n");
    let prefix_end = stdout.find("printf:").expect("diagnostic present");
    let prefix = &stdout[2..prefix_end];
    assert_eq!(
        stdout,
        format!("a\n{prefix}printf: `y': invalid format character\nb rc=1\n")
    );
}

#[test]
fn dossier_percent_n_bytes_and_per_pass_through_dispatch() {
    let (stdout, _, code) = run_script(
        "n",
        "printf 'é%n|' a; echo \"[$a]\"\n\
         printf '%s%n\\n' ab x cd y; echo \"x=$x y=$y\"\n\
         printf -v out '%s%n' héllo k; echo \"k=$k out=$out\"\n",
    );
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "é|[2]\nab\ncd\nx=2 y=2\nk=6 out=héllo\n");
}

#[test]
fn dossier_overflowing_digit_runs() {
    let (stdout, stderr, _) = run_script(
        "overflow",
        "printf '%99999999999999999999999s|\\n' a; echo rc=$?\n\
         printf '%.99999999999999999999999s|\\n' abc; echo rc=$?\n\
         printf '%99999999999999999999999b|\\n' a; echo rc=$?\n",
    );
    assert_eq!(stdout, "rc=1\nrc=1\na|\nrc=1\n");
    assert_eq!(
        stderr
            .matches("Value too large for defined data type")
            .count(),
        2
    );
    assert!(stderr.contains("printf: 99999999999999999999999: Numerical result out of range"));
}

#[test]
fn dossier_rescan_runs_inline() {
    let (stdout, _, _) = run_script(
        "rescan",
        "printf '%(%d)Y|after\\n' zz 2>/dev/null; echo rc=$?\n\
         printf '%()%d|\\n' 5 2>/dev/null; echo rc=$?\n",
    );
    assert_eq!(stdout, "%(0)Y|after\nrc=1\n%()5|\nrc=0\n");
}

#[test]
fn dossier_pipeline_and_comsub_faces_keep_order() {
    let (stdout, _, _) = run_script(
        "faces",
        "printf '%d,' 5 bad 7 2>&1 | cat; echo\n\
         x=$(printf '%d,' 1 bad 2 2>&1); echo \"[$x]\"\n",
    );
    let lines: Vec<&str> = stdout.lines().collect();
    assert!(
        lines[0].ends_with("printf: bad: invalid number"),
        "{stdout:?}"
    );
    assert_eq!(lines[1], "5,0,7,");
    assert!(
        lines[2].starts_with('[') && lines[2].contains("printf: bad: invalid number"),
        "{stdout:?}"
    );
    assert_eq!(lines[3], "1,0,2,]");
}

#[test]
fn dossier_closed_stdout_reports_unflushed_pass_diagnostics() {
    // GNU: nothing reaches write(2) until PRETURN's fflush when no newline
    // is printed, so every pass's diagnostic prints before the write error.
    let (_, stderr, _) = run_script("closed", "exec >&-; printf '%d,' 1 x 2 y; echo rc=$? >&2\n");
    let lines: Vec<&str> = stderr.lines().collect();
    assert_eq!(lines.len(), 4, "{stderr:?}");
    assert!(
        lines[0].ends_with("printf: x: invalid number"),
        "{stderr:?}"
    );
    assert!(
        lines[1].ends_with("printf: y: invalid number"),
        "{stderr:?}"
    );
    assert!(
        lines[2].ends_with("printf: write error: Bad file descriptor"),
        "{stderr:?}"
    );
    assert_eq!(lines[3], "rc=1");
}
