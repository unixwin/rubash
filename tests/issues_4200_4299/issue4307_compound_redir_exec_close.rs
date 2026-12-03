//! rubash#4307 — `exec 1>&-` inside a compound-redirected sourced script
//! (or eval / function / brace / subshell) must keep fd 1 closed for both
//! emulated `cat` and builtins like `echo`, failing writes with GNU's
//! write-error diagnostics and status 1 instead of writing to the outer
//! compound target.
//!
//! GNU anchor (`third_party/bash` @ 9c465866):
//! - `execute_cmd.c:5606` (`execute_builtin_or_function`) and
//!   `execute_cmd.c:854` (`execute_command_internal`) apply compound /
//!   builtin redirections once around the execution unit via
//!   `do_redirections(..., RX_ACTIVE|RX_UNDOABLE)` and unwind on exit.
//! - `redir.c:1239-1272` (`do_redirection_internal` `r_close_this` ->
//!   `close_buffered_fd`) + `builtins/exec.def:132-136` (`exec_builtin`)
//!   close fd 1 persistently for the remaining body when `exec` has no
//!   operands (`dispose_redirects (redirection_undo_list)`).
//! - `builtins/echo.def:201` -> `builtins/common.c:320-333` (`sh_chkwrite`
//!   -> `sh_wrerror`) flushes stdout and reports `<name>: write error:
//!   Bad file descriptor` with status 1 when a non-empty write fails.
//! - GNU coreutils `cat` fails on the closed stdout (`cat: standard
//!   output: Bad file descriptor`, rc=1).
//!
//! Expectations below were verified byte-for-byte against WSL GNU Bash 5.3.20.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

fn tempdir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rubash4307-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create tempdir");
    dir
}

fn run_script(dir: &Path, name: &str, script: &str) -> (Option<i32>, Vec<u8>, Vec<u8>) {
    std::fs::write(dir.join(name), script).expect("write script");
    let mut command = Command::new(env!("CARGO_BIN_EXE_rubash"));
    command
        .arg(format!("./{name}"))
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_remove("BASH_ENV")
        .env_remove("ENV");
    let mut child = command.spawn().expect("spawn rubash");
    let outcome = crate::common::wait_bounded(&mut child, Duration::from_secs(10));
    assert!(
        !outcome.timed_out,
        "rubash timed out (pid {}); stdout={:?} stderr={:?}",
        outcome.pid,
        String::from_utf8_lossy(&outcome.stdout),
        String::from_utf8_lossy(&outcome.stderr)
    );
    (outcome.code, outcome.stdout, outcome.stderr)
}

fn run_sourced(inner: &str, dir: &Path) -> (Option<i32>, Vec<u8>, Vec<u8>) {
    std::fs::write(dir.join("inner.sh"), inner).expect("write inner.sh");
    run_script(
        dir,
        "outer.sh",
        ". ./inner.sh > out.txt 2> err.txt\nrc=$?\necho \"rc=$rc\"\necho \"outer_ok\"\n",
    )
}

fn read(dir: &Path, name: &str) -> Vec<u8> {
    std::fs::read(dir.join(name)).unwrap_or_else(|_| panic!("{name} missing"))
}

#[test]
fn sourced_script_exec_close_stops_cat_and_echo_and_fails() {
    let dir = tempdir("repro");
    let inner = "printf 'abc' > s3\nexec 1>&-\ncat s3\necho \"[done]\"\n";
    let (code, stdout, stderr) = run_sourced(inner, &dir);
    assert_eq!(
        code,
        Some(0),
        "outer stderr: {:?}",
        String::from_utf8_lossy(&stderr)
    );
    assert_eq!(stdout, b"rc=1\nouter_ok\n");
    assert_eq!(stderr, b"");
    assert_eq!(
        read(&dir, "out.txt"),
        b"",
        "outer compound target must stay empty after exec 1>&-"
    );
    assert_eq!(
        String::from_utf8_lossy(&read(&dir, "err.txt")),
        "cat: standard output: Bad file descriptor\n\
         ./inner.sh: line 4: echo: write error: Bad file descriptor\n"
    );
}

#[test]
fn sourced_script_exec_close_then_reopen_writes_only_after_reopen() {
    let dir = tempdir("reopen");
    let inner = "printf 'abc' > s3\n\
                 exec 1>&-\n\
                 cat s3\n\
                 echo \"[closed]\"\n\
                 exec 1> reopened.txt\n\
                 cat s3\n\
                 echo \"[reopened]\"\n";
    let (code, stdout, stderr) = run_sourced(inner, &dir);
    assert_eq!(
        code,
        Some(0),
        "outer stderr: {:?}",
        String::from_utf8_lossy(&stderr)
    );
    assert_eq!(stdout, b"rc=0\nouter_ok\n");
    assert_eq!(stderr, b"");
    assert_eq!(read(&dir, "out.txt"), b"");
    assert_eq!(read(&dir, "reopened.txt"), b"abc[reopened]\n");
    assert_eq!(
        String::from_utf8_lossy(&read(&dir, "err.txt")),
        "cat: standard output: Bad file descriptor\n\
         ./inner.sh: line 4: echo: write error: Bad file descriptor\n"
    );
}

#[test]
fn sourced_script_exec_close_persists_into_nested_compounds_and_heredoc() {
    let dir = tempdir("nested");
    let inner = "printf 'abc' > s3\n\
                 exec 1>&-\n\
                 { cat s3; echo b1; }\n\
                 ( cat s3; echo s1 )\n\
                 cat <<EOF\n\
                 hello\n\
                 EOF\n\
                 echo \"[after]\"\n";
    let (code, stdout, stderr) = run_sourced(inner, &dir);
    assert_eq!(
        code,
        Some(0),
        "outer stderr: {:?}",
        String::from_utf8_lossy(&stderr)
    );
    assert_eq!(stdout, b"rc=1\nouter_ok\n");
    assert_eq!(stderr, b"");
    assert_eq!(read(&dir, "out.txt"), b"");
    assert_eq!(
        String::from_utf8_lossy(&read(&dir, "err.txt")),
        "cat: standard output: Bad file descriptor\n\
         ./inner.sh: line 3: echo: write error: Bad file descriptor\n\
         cat: standard output: Bad file descriptor\n\
         ./inner.sh: line 4: echo: write error: Bad file descriptor\n\
         cat: standard output: Bad file descriptor\n\
         ./inner.sh: line 8: echo: write error: Bad file descriptor\n"
    );
}

#[test]
fn sourced_script_exec_close_in_pipeline() {
    let dir = tempdir("pipeline");
    let inner = "exec 1>&-\n\
                 printf 'abc\\n' | cat\n\
                 printf 'abc\\n' | echo \"[pipe]\"\n";
    let (code, stdout, stderr) = run_sourced(inner, &dir);
    assert_eq!(
        code,
        Some(0),
        "outer stderr: {:?}",
        String::from_utf8_lossy(&stderr)
    );
    assert_eq!(stdout, b"rc=1\nouter_ok\n");
    assert_eq!(stderr, b"");
    assert_eq!(read(&dir, "out.txt"), b"");
    assert_eq!(
        String::from_utf8_lossy(&read(&dir, "err.txt")),
        "cat: standard output: Bad file descriptor\n\
         ./inner.sh: line 3: echo: write error: Bad file descriptor\n"
    );
}

#[test]
fn compound_forms_exec_close_stops_cat_and_echo() {
    let dir = tempdir("compounds");
    let script = "\
printf 'abc' > s3
( exec 1>&-; cat s3; echo \"[done]\" ) > out_sub.txt 2> err_sub.txt
echo \"sub=$?\"
{ exec 1>&-; cat s3; echo \"[done]\"; } > out_brace.txt 2> err_brace.txt
echo \"brace=$?\"
fn() { exec 1>&-; cat s3; echo \"[done]\"; }
fn > out_fn.txt 2> err_fn.txt
echo \"fn=$?\"
eval 'exec 1>&-; cat s3; echo \"[done]\"' > out_eval.txt 2> err_eval.txt
echo \"eval=$?\"
";
    let (code, stdout, stderr) = run_script(&dir, "matrix.sh", script);
    assert_eq!(
        code,
        Some(0),
        "outer stderr: {:?}",
        String::from_utf8_lossy(&stderr)
    );
    assert_eq!(stdout, b"sub=1\nbrace=1\nfn=1\neval=1\n");
    assert_eq!(stderr, b"");
    for (out, err, line) in [
        ("out_sub.txt", "err_sub.txt", 2),
        ("out_brace.txt", "err_brace.txt", 4),
        ("out_fn.txt", "err_fn.txt", 6),
        ("out_eval.txt", "err_eval.txt", 9),
    ] {
        assert_eq!(read(&dir, out), b"", "{out} must be empty");
        assert_eq!(
            String::from_utf8_lossy(&read(&dir, err)),
            format!(
                "cat: standard output: Bad file descriptor\n\
                 ./matrix.sh: line {line}: echo: write error: Bad file descriptor\n"
            ),
            "{err} mismatch"
        );
    }
}

#[test]
fn sourced_script_exec_close_empty_cat_fails_while_empty_echo_succeeds() {
    let dir = tempdir("empty");
    let inner = ": > empty\n\
                 exec 1>&-\n\
                 cat empty\n\
                 cat_rc=$?\n\
                 echo -n\n\
                 echo_rc=$?\n\
                 printf 'cat=%d echo=%d\\n' \"$cat_rc\" \"$echo_rc\" >&2\n";
    let (code, stdout, stderr) = run_sourced(inner, &dir);
    assert_eq!(
        code,
        Some(0),
        "outer stderr: {:?}",
        String::from_utf8_lossy(&stderr)
    );
    assert_eq!(stdout, b"rc=0\nouter_ok\n");
    assert_eq!(stderr, b"");
    assert_eq!(read(&dir, "out.txt"), b"");
    assert_eq!(
        String::from_utf8_lossy(&read(&dir, "err.txt")),
        "cat: standard output: Bad file descriptor\ncat=1 echo=0\n"
    );
}

#[test]
fn sourced_script_exec_rebinds_to_stderr_and_dev_full() {
    let dir = tempdir("rebinds");
    let inner_err = "printf 'abc' > s3\nexec 1>&2\ncat s3\necho \"[to_err]\"\n";
    let (code, stdout, stderr) = run_sourced(inner_err, &dir);
    assert_eq!(code, Some(0));
    assert_eq!(stdout, b"rc=0\nouter_ok\n");
    assert_eq!(stderr, b"");
    assert_eq!(read(&dir, "out.txt"), b"");
    assert_eq!(read(&dir, "err.txt"), b"abc[to_err]\n");

    let inner_full = "printf 'abc' > s3\nexec 1>/dev/full\ncat s3\necho \"[full]\"\n";
    let (code, stdout, stderr) = run_sourced(inner_full, &dir);
    assert_eq!(code, Some(0));
    assert_eq!(stdout, b"rc=1\nouter_ok\n");
    assert_eq!(stderr, b"");
    assert_eq!(read(&dir, "out.txt"), b"");
    assert_eq!(
        String::from_utf8_lossy(&read(&dir, "err.txt")),
        "cat: write error: No space left on device\n\
         ./inner.sh: line 4: echo: write error: No space left on device\n"
    );
}
