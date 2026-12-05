//! niubash#1153 (engine face in rubash): on Windows, a CRLF script run
//! directly joined a backslash-CRLF continuation, but the SAME file
//! sourced (`.`) ran the first line truncated and the continuation line
//! as its own command (`second: command not found`, rc 127). LF files
//! were correct in both modes; GNU bash (the reporter's MSYS build)
//! joins in both modes.
//!
//! Root cause: whether a sourced file's lines gather into one group is
//! decided over the RAW text by `lexer::stdin_line_ends_with_continuation`,
//! which stripped only the trailing '\n' before the ends-in-backslash
//! test. With CRLF the last byte is '\r', so the probe answered false
//! and the gather closed the group one line early. The lexer's own
//! per-line feeding strips the CR first (push_main_line, rubash#140),
//! which is why direct execution was already correct, and why function
//! definitions and heredocs survived (their gather is held open by
//! compound/heredoc state, and once both lines sit in one group the
//! group parse joins the continuation). The fix mirrors push_main_line's
//! rule inside the probe under cfg!(windows): after the '\n', strip one
//! trailing '\r'. The raw accumulated text is untouched, so verbose
//! echo / history / line numbers keep the original bytes. Both call
//! sites heal through the one change: the grouped/source gather
//! (script_driver.rs GroupTextScans::needs_more) and the stdin
//! submission verdict (script_driver.rs stdin path).
//!
//! Two-layer contract (#731): on Unix the CR stays an escaped carriage
//! return -- GNU bash does not treat backslash-CR as a continuation --
//! so the Unix expectations below pin the SPLIT behaviour; the fix must
//! not leak past the cfg gate.

use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use rubash::lexer::stdin_line_ends_with_continuation;

const RUBASH: &str = env!("CARGO_BIN_EXE_rubash");

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rubash-issue1153-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

fn write_script(dir: &PathBuf, name: &str, body_lf: &str, crlf: bool) -> PathBuf {
    let path = dir.join(name);
    let bytes = if crlf {
        body_lf.replace('\n', "\r\n")
    } else {
        body_lf.to_string()
    };
    fs::write(&path, bytes).expect("write script");
    path
}

fn source_arg(path: &PathBuf) -> String {
    format!(". '{}'", path.to_string_lossy().replace('\\', "/"))
}

fn run_source(path: &PathBuf) -> (String, String, Option<i32>) {
    let output = Command::new(RUBASH)
        .args(["-c", &source_arg(path)])
        .output()
        .expect("run rubash -c source");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

fn run_direct(path: &PathBuf) -> (String, String, Option<i32>) {
    let output = Command::new(RUBASH)
        .arg(path)
        .output()
        .expect("run rubash script");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

/// The platform contract for a sourced CRLF continuation, shared by the
/// reporter cases: Windows joins (rc 0, joined stdout); Unix keeps the
/// GNU split (the continuation line runs as its own command, rc 127).
fn assert_sourced_crlf_contract(tag: &str, path: &PathBuf, joined_stdout: &str) {
    let (stdout, stderr, code) = run_source(path);
    if cfg!(windows) {
        assert_eq!(code, Some(0), "{tag}: rc, stderr={stderr}");
        assert_eq!(stdout, joined_stdout, "{tag}: stdout");
        assert!(
            !stderr.contains("command not found"),
            "{tag}: continuation line leaked as a command: {stderr}"
        );
    } else {
        // #731 GNU parity: backslash-CR is an escaped CR, not a
        // continuation -- the group still splits and line 2 is its own
        // (unknown) command.
        assert_eq!(
            code,
            Some(127),
            "{tag}: rc, stdout={stdout:?} stderr={stderr}"
        );
        assert!(
            stderr.contains("command not found"),
            "{tag}: expected the split-group error, stderr={stderr}"
        );
        assert!(
            !stdout.contains(joined_stdout.trim_end()),
            "{tag}: the fix leaked past the cfg gate: stdout={stdout:?}"
        );
    }
}

/// Probe level: the one function both call sites share. The CRLF case
/// is the platform fork; every other shape must agree on both.
#[test]
fn issue1153_probe_crlf_continuation_platform_contract() {
    // Backslash-CRLF: a continuation exactly where push_main_line's
    // strip applies (Windows), an escaped CR everywhere else.
    assert_eq!(
        stdin_line_ends_with_continuation("echo first \\\r\n"),
        cfg!(windows),
        "backslash-CRLF probe must mirror the lexer line split"
    );
    // Backslash-LF is a continuation on every platform.
    assert!(stdin_line_ends_with_continuation("echo first \\\n"));
    // No trailing newline at all (EOF mid-line): still a continuation.
    assert!(stdin_line_ends_with_continuation("echo first \\"));
    // No backslash: never a continuation, CRLF or not.
    assert!(!stdin_line_ends_with_continuation("echo first\r\n"));
    assert!(!stdin_line_ends_with_continuation("echo first\n"));
    // An ESCAPED backslash before CRLF is a complete line, not a
    // continuation, on both platforms (parity epilogue still rules).
    assert!(!stdin_line_ends_with_continuation("echo \\\\\r\n"));
    // A backslash inside single quotes is quoted text, not a
    // continuation, CRLF included.
    assert!(!stdin_line_ends_with_continuation("echo 'x\\\r\n"));
}

/// Reporter case 1: `echo first \` + CRLF + `  second`, sourced.
#[test]
fn issue1153_sourced_crlf_continuation_echo() {
    let dir = scratch("m1");
    let path = write_script(&dir, "m1.sh", "echo first \\\n  second\n", true);
    assert_sourced_crlf_contract("m1", &path, "first second\n");
}

/// Reporter case 2: the printf-with-arguments variant, sourced.
#[test]
fn issue1153_sourced_crlf_continuation_printf_args() {
    let dir = scratch("x");
    let path = write_script(
        &dir,
        "x.sh",
        "printf \"A=%s B=%s\\n\" \\\n  \"1\" \"2\"\n",
        true,
    );
    assert_sourced_crlf_contract("x", &path, "A=1 B=2\n");
}

/// Nested source: an LF outer file sources a CRLF inner file whose
/// continuation must join (the gather verdict is per-file).
#[test]
fn issue1153_nested_source_crlf_continuation() {
    let dir = scratch("nested");
    let inner = write_script(&dir, "inner.sh", "echo inner \\\n  joined\n", true);
    let outer_body = format!("{}\n", source_arg(&inner));
    let outer = write_script(&dir, "outer.sh", &outer_body, false);
    assert_sourced_crlf_contract("nested", &outer, "inner joined\n");
}

/// The stdin submission path (script_driver.rs's second call site of
/// the same probe): a session fed on a pipe sources the CRLF file.
#[test]
fn issue1153_stdin_session_sourced_crlf_continuation() {
    let dir = scratch("stdin");
    let path = write_script(&dir, "m1.sh", "echo first \\\n  second\n", true);
    let mut child = Command::new(RUBASH)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn rubash stdin session");
    child
        .stdin
        .as_mut()
        .expect("stdin pipe")
        .write_all(format!("{}\n", source_arg(&path)).as_bytes())
        .expect("feed source line");
    let output = child.wait_with_output().expect("collect session output");
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    if cfg!(windows) {
        assert_eq!(output.status.code(), Some(0), "stdin: rc, stderr={stderr}");
        assert!(
            stdout.contains("first second"),
            "stdin: continuation must join: stdout={stdout:?}"
        );
        assert!(
            !stderr.contains("command not found"),
            "stdin: continuation line leaked as a command: {stderr}"
        );
    } else {
        assert!(
            stderr.contains("command not found"),
            "stdin: expected the split-group error, stderr={stderr}"
        );
        assert!(
            !stdout.contains("first second"),
            "stdin: the fix leaked past the cfg gate: stdout={stdout:?}"
        );
    }
}

/// Non-regression: an LF sourced continuation joins on every platform,
/// exactly as before the fix.
#[test]
fn issue1153_sourced_lf_continuation_unchanged() {
    let dir = scratch("lf");
    let path = write_script(&dir, "m1.sh", "echo first \\\n  second\n", false);
    let (stdout, stderr, code) = run_source(&path);
    assert_eq!(code, Some(0), "lf: rc, stderr={stderr}");
    assert_eq!(stdout, "first second\n", "lf: stdout");
}

/// Non-regression: direct execution of the CRLF file is untouched --
/// Windows joins (the lexer strip always applied there); Unix keeps
/// the GNU split.
#[test]
fn issue1153_direct_crlf_execution_unchanged() {
    let dir = scratch("direct");
    let path = write_script(&dir, "m1.sh", "echo first \\\n  second\n", true);
    let (stdout, stderr, code) = run_direct(&path);
    if cfg!(windows) {
        assert_eq!(code, Some(0), "direct: rc, stderr={stderr}");
        assert_eq!(stdout, "first second\n", "direct: stdout");
    } else {
        assert_eq!(
            code,
            Some(127),
            "direct: rc, stdout={stdout:?} stderr={stderr}"
        );
        assert!(
            stderr.contains("command not found"),
            "direct: expected the split-group error, stderr={stderr}"
        );
        assert!(
            !stdout.contains("first second"),
            "direct: stdout must not join on Unix: {stdout:?}"
        );
    }
}

/// Non-regression (Windows): a backslash-CRLF continuation inside a
/// sourced function definition already worked before the fix -- the
/// compound state holds the gather open and the group parse joins it.
/// It must keep working.
#[test]
#[cfg(windows)]
fn issue1153_sourced_crlf_function_definition_unchanged() {
    let dir = scratch("func");
    let path = write_script(
        &dir,
        "func.sh",
        "f() {\n  echo func \\\n    body\n}\nf\n",
        true,
    );
    let (stdout, stderr, code) = run_source(&path);
    assert_eq!(code, Some(0), "func: rc, stderr={stderr}");
    assert_eq!(stdout, "func body\n", "func: stdout");
}
