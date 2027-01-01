//! GNU Bash 5.3.20 parse.y:1064 function_body, execute_cmd.c:5395,
//! redir.c:963-1010. The stored redirect runs in each invocation.
#![cfg(unix)]

use std::process::{Command, Stdio};
use std::time::Duration;

fn check(script: &str, stdout: &[u8], stderr: &[u8]) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let out = crate::common::wait_bounded(&mut child, Duration::from_secs(10));
    assert!(!out.timed_out, "pid {} left a pipe open", out.pid);
    assert_eq!(out.code, Some(0));
    assert_eq!(out.stderr, stderr);
    assert_eq!(out.stdout, stdout);
}

#[test]
fn output_uses_call_arguments_and_survives_return() {
    check(
        r#"
unset fd
f() { test -p /dev/fd/"$fd" && echo "during=$fd" >&2; echo first >&"$fd"; } {fd}> >(echo "arg=$1"; cat; echo EOF; exit 7)
echo "before=${fd-unset}" >&2
f inner
pid=$!
echo "after=$fd" >&2
echo second >&"$fd"
exec {fd}>&-
wait "$pid"
echo "wait=$?"
"#,
        b"arg=inner\nfirst\nsecond\nEOF\nwait=7\n",
        b"before=unset\nduring=10\nafter=10\n",
    );
}

#[test]
fn input_binds_caller_local_on_each_call() {
    check(
        r#"
fd=outer
f() { echo "during=$fd"; } {fd}< <(echo "$1"; exit 7)
caller() {
  local fd=before v
  echo "$fd"
  f "$1"
  pid=$!
  read -r v <&"$fd"
  echo "after=$fd:$v"
  exec {fd}<&-
  wait "$pid"
  echo "wait=$?"
}
caller one
caller two
echo "$fd"
"#,
        b"before\nduring=10\nafter=10:one\nwait=7\nbefore\nduring=10\nafter=10:two\nwait=7\nouter\n",
        b"",
    );
}

#[test]
fn varredir_close_releases_writer_on_return() {
    check(
        r#"
shopt -s varredir_close
f() { echo hi >&"$fd"; unset fd; shopt -u varredir_close; return 4; } {fd}> >(cat; echo EOF)
f
r=$?
wait "$!"
echo "call=$r wait=$? fd=${fd-unset}"
: {next}>/dev/null
echo "next=$next"
"#,
        b"hi\nEOF\ncall=4 wait=0 fd=unset\nnext=10\n",
        b"",
    );
}

#[test]
fn consumer_sees_eof_after_last_duplicate_closes() {
    check(
        r#"
f() { echo one >&"$fd"; } {fd}> >(cat; echo EOF)
f
p=$!
exec 8>&"$fd"
exec {fd}>&-
echo two >&8
exec 8>&-
wait "$p"
"#,
        b"one\ntwo\nEOF\n",
        b"",
    );
}

#[test]
fn parenthesized_body_keeps_descriptor_in_child() {
    check(
        r#"
unset fd
f() ( echo hi >&"$fd" ) {fd}> >(cat)
f
echo "${fd-unset}" >&2
"#,
        b"hi\n",
        b"unset\n",
    );
}
