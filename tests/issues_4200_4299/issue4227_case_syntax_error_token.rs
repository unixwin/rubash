//! rubash#4227 — a `case` grammar error must name the token that
//! actually triggered it. The filed face: `case x in ;; esac`
//! reported `esac` (the parser had already skipped past the `;;`)
//! where GNU bash 5.3.20 reports `;;`. On current master the whole
//! neighbourhood already matches GNU; these pins hold all twelve
//! probed shapes byte-for-byte (stderr text, the source-line echo,
//! and the exit status) so the token choice cannot drift again.
//!
//! Expectations measured against GNU bash 5.3.20 (script files,
//! cloud oracle, 2026-11-30). Unix-only: the harness relies on
//! relative script invocation spelling matching the diagnostic
//! prefix, which is platform-independent, but the bucket convention
//! for process-level pins is unix.

#![cfg(unix)]

use std::process::Command;

fn run_script(script: &str) -> (String, String, Option<i32>) {
    let dir = std::env::temp_dir().join(format!(
        "rubash-issue4227-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    std::fs::write(dir.join("probe.sh"), script).expect("write probe.sh");
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("probe.sh")
        .current_dir(&dir)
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

/// GNU's two-line form for a token error: the report line, then the
/// offending source line echoed in backquotes.
fn token_error(script: &str, token: &str) -> String {
    format!(
        "probe.sh: line 1: syntax error near unexpected token `{token}'\n\
         probe.sh: line 1: `{script}'\n"
    )
}

fn assert_token_error(script: &str, token: &str) {
    let (stdout, stderr, code) = run_script(&format!("{script}\n"));
    assert_eq!(stdout, "", "script {script:?}");
    assert_eq!(stderr, token_error(script, token), "script {script:?}");
    assert_eq!(code, Some(2), "script {script:?}");
}

fn assert_eof_error(script: &str) {
    let (stdout, stderr, code) = run_script(&format!("{script}\n"));
    assert_eq!(stdout, "", "script {script:?}");
    assert_eq!(
        stderr,
        "probe.sh: line 2: syntax error: unexpected end of file \
         from `case' command on line 1\n",
        "script {script:?}"
    );
    assert_eq!(code, Some(2), "script {script:?}");
}

#[test]
fn issue4227_empty_body_first_token_is_dsemi() {
    // The filed face (c01) and its immediate neighbours: a leading
    // `;;` is the offending token, never the later `esac`.
    assert_token_error("case x in ;; esac", ";;");
    assert_token_error("case x in ;; ;; esac", ";;");
    assert_token_error("case x in x) echo hi ;; ;; esac", ";;");
    assert_token_error("case x in ( ;; esac", ";;");
}

#[test]
fn issue4227_missing_in_and_eof_shapes() {
    assert_token_error("case x ;; esac", ";;");
    assert_token_error("case x in ;;", ";;");
    assert_eof_error("case x in x) ;;");
    assert_eof_error("case x in");
}

#[test]
fn issue4227_other_offending_tokens_named_verbatim() {
    assert_token_error("case x in | esac", "|");
    assert_token_error("case x in ) esac", ")");
    assert_token_error("case x in x) ;; esac extra", "extra");
}

#[test]
fn issue4227_legal_case_still_runs() {
    let (stdout, stderr, code) = run_script("case x in x) echo a; esac\n");
    assert_eq!(stdout, "a\n");
    assert_eq!(stderr, "");
    assert_eq!(code, Some(0));
}
