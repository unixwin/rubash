//! rubash#4895: `eval` syntax-error diagnostics must honor stderr redirections
//! (`2>/dev/null`, `2>file`, `2>&1` — including the pipeline neighbor shape,
//! and subshell/group outer `2>`) instead of bypassing the fd-2 redirection
//! table via raw `eprintln!`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

struct TestTempDir(PathBuf);

impl TestTempDir {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("{prefix}_{}_{}", std::process::id(), id));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create test tempdir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestTempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run_rubash(dir: &Path, script: &str) -> (String, String, Option<i32>) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .current_dir(dir)
        .env_remove("BASH_ENV")
        .env("LC_ALL", "C")
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

#[test]
fn issue4895_eval_syntax_error_honors_stderr_redirects() {
    let dir = TestTempDir::new("rubash_4895_direct");
    let (stdout, stderr, code) = run_rubash(
        dir.path(),
        r#"
eval 'if true; then' 2>/dev/null
printf 'direct_devnull=%d\n' "$?"

eval 'if true; then' 2>err.txt
printf 'direct_file=%d:' "$?"
if [ -s err.txt ]; then printf 'HAS_ERR\n'; else printf 'EMPTY_ERR\n'; fi

captured=$(eval 'if true; then' 2>&1)
printf 'direct_2to1=%d:' "$?"
if [ -n "$captured" ]; then printf 'CAPTURED\n'; else printf 'EMPTY\n'; fi

(eval 'if true; then') 2>/dev/null
printf 'subshell_devnull=%d\n' "$?"

{ eval 'if true; then'; } 2>/dev/null
printf 'group_devnull=%d\n' "$?"

eval "eval 'if true; then'" 2>/dev/null
printf 'nested_devnull=%d\n' "$?"
"#,
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "", "syntax error diagnostic leaked to stderr");
    assert_eq!(
        stdout,
        concat!(
            "direct_devnull=2\n",
            "direct_file=2:HAS_ERR\n",
            "direct_2to1=2:CAPTURED\n",
            "subshell_devnull=2\n",
            "group_devnull=2\n",
            "nested_devnull=2\n",
        )
    );
}

#[test]
fn issue4895_eval_cond_and_compound_syntax_errors_honor_stderr_redirects() {
    let dir = TestTempDir::new("rubash_4895_cond");
    let (stdout, stderr, code) = run_rubash(
        dir.path(),
        r#"
eval '[[ a ==' 2>/dev/null
printf 'cond_eof=%d\n' "$?"

eval '[[ a == ]]' 2>cond_err.txt
printf 'cond_near=%d:' "$?"
if [ -s cond_err.txt ]; then printf 'HAS_ERR\n'; else printf 'EMPTY_ERR\n'; fi

eval 'for x in a; do' 2>/dev/null
printf 'for_eof=%d\n' "$?"

eval 'case a in' 2>/dev/null
printf 'case_eof=%d\n' "$?"
"#,
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "", "syntax error diagnostic leaked to stderr");
    assert_eq!(
        stdout,
        concat!(
            "cond_eof=2\n",
            "cond_near=2:HAS_ERR\n",
            "for_eof=2\n",
            "case_eof=2\n",
        )
    );
}

#[test]
fn issue4895_eval_unredirected_syntax_error_still_prints_to_stderr() {
    let dir = TestTempDir::new("rubash_4895_unredir");
    let (stdout, stderr, code) =
        run_rubash(dir.path(), "eval 'if true; then'; printf 'rc=%d\\n' \"$?\"");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "rc=2\n");
    assert!(
        stderr.contains("syntax error: unexpected end of file from `if'"),
        "expected syntax error on stderr when unredirected, got: {stderr}"
    );
}

#[test]
fn issue4895_eval_syntax_error_2_to_1_enters_pipeline() {
    let dir = TestTempDir::new("rubash_4895_pipe");
    let (stdout, stderr, code) = run_rubash(dir.path(), "eval 'if true; then' 2>&1 | cat");
    assert_eq!(code, Some(0));
    assert_eq!(stderr, "", "syntax error diagnostic bypassed the pipeline");
    assert!(
        stdout.contains("syntax error: unexpected end of file from `if'"),
        "expected syntax error in pipeline stdout, got: {stdout}"
    );
}
