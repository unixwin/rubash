//! GNU Bash 5.3.20 execute_cmd.c:5340,5395,854 applies the stored
//! redirections inside the call, once for the entire function body.
#![cfg(unix)]

use std::fs;
use std::process::{Command, Stdio};
use std::time::Duration;

fn check(tag: &str, script: &str, stdout: &[u8], stderr: &[u8]) {
    let dir = std::env::temp_dir().join(format!("rubash-fn-procsub-{tag}-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .current_dir(&dir)
        .args(["-c", script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let out = crate::common::wait_bounded(&mut child, Duration::from_secs(15));
    let files: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    fs::remove_dir_all(dir).unwrap();
    assert!(!out.timed_out, "pid {} did not close its pipes", out.pid);
    assert_eq!(out.code, Some(0));
    assert_eq!(out.stderr, stderr);
    assert_eq!(out.stdout, stdout);
    assert!(files.is_empty(), "unexpected files: {files:?}");
}

#[test]
fn p13_definition_reads_one_producer_per_call() {
    check(
        "read",
        r#"
f() { read a; read b; echo "$a/$b"; } < <(echo "$1"; echo end; exit 7)
f one
wait "$!"
echo wait=$?
f two
wait "$!"
echo wait=$?
"#,
        b"one/end\nwait=7\ntwo/end\nwait=7\n",
        b"",
    );
}

#[test]
fn p40_definition_runs_one_consumer_per_call() {
    check(
        "write",
        r#"
f() { echo a; echo b; return 4; } > >(echo mark >&2; echo "$1"; cat; echo EOF; exit 7)
f inner >outer
r=$?
wait "$!"
echo ret=$r wait=$?
cat outer
rm outer
"#,
        b"ret=4 wait=7\ninner\na\nb\nEOF\n",
        b"mark\n",
    );
}

#[test]
fn p40_definition_preserves_consumer_until_last_close() {
    check(
        "dup",
        r#"
f() { exec 8>&1; echo x; } > >(cat; echo EOF)
f
echo y >&8
exec 8>&-
wait "$!"
"#,
        b"x\ny\nEOF\n",
        b"",
    );
}

#[test]
fn p13_definition_ignores_literal_file_and_restores_stdin() {
    check(
        "literal",
        r#"
echo disk > '<(echo pipe)'
f() { read v; echo "$v"; return 3; } < <(echo pipe)
{ f <<<call; echo rc=$?; read v; echo "$v"; } <<<caller
cat '<(echo pipe)'
rm '<(echo pipe)'
"#,
        b"pipe\nrc=3\ncaller\ndisk\n",
        b"",
    );
}

#[test]
fn definition_substitutions_follow_redirect_order() {
    check(
        "order",
        r#"
f() { pid=$!; read v; echo "$v"; } < <(echo "$1"; exit 7) > >(cat; exit 9)
f input
wait "$pid"
echo wait=$?
"#,
        b"input\nwait=9\n",
        b"",
    );
}

#[test]
fn p40_definition_feeds_call_site_consumer() {
    check(
        "nested",
        r#"
f() { echo hi; } > >(cat; exit 7)
f > >(cat; exit 9)
wait "$!"
echo wait=$? >&2
"#,
        b"hi\n",
        b"wait=7\n",
    );
}

#[test]
fn p13_definition_undoes_stdin_in_reverse_order() {
    check(
        "undo",
        r#"
f() { read x; echo "$x"; } < <(echo item) 0<&3
{ f 3<<<other; read y; echo "$y"; } <<<parent
"#,
        b"other\nparent\n",
        b"",
    );
}

#[test]
fn p40_partial_failure_reports_through_consumer_and_restores_stderr() {
    check(
        "failure",
        r#"
f() { echo bad; } 2> >(grep -o 'missing/out'; exit 7) >missing/out
f
r=$?
wait "$!"
echo rc=$r wait=$? >&2
"#,
        b"missing/out\n",
        b"rc=1 wait=7\n",
    );
}

#[test]
fn p40_definition_stdout_tests_as_a_pipe() {
    check(
        "pipe",
        r#"
f() { [ -p /dev/stdout ] && echo pipe; } > >(cat)
f
"#,
        b"pipe\n",
        b"",
    );
}
