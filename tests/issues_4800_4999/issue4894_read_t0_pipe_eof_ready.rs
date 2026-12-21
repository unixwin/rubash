//! rubash#4894: `read -t 0` on a pipe that has reached EOF (closed empty pipe
//! or already-consumed pipe at EOF) must return 0 (GNU `input_avail`/`select(0)`
//! reports EOF/HUP as readable) without assigning or consuming data, while a
//! still-open pipe with no bytes ready yet must still return 1.

use std::process::Command;

fn run_rubash(script: &str) -> (String, String, Option<i32>) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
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
fn issue4894_read_t0_closed_empty_and_consumed_pipes_return_zero() {
    let (stdout, stderr, code) = run_rubash(
        r#"
printf '' | { sleep 0.05; read -t 0 x; printf 'empty_eof=%d:%s\n' "$?" "${x-unset}"; }
printf 'abc\n' | { read y; sleep 0.05; read -t 0 x; printf 'consumed_eof=%d:%s:%s\n' "$?" "${x-unset}" "$y"; }
printf 'abc\n' | { sleep 0.05; read -t 0 x; rc=$?; read y; printf 'nonempty=%d:%s:%s\n' "$rc" "${x-unset}" "$y"; }
"#,
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(
        stdout,
        concat!(
            "empty_eof=0:unset\n",
            "consumed_eof=0:unset:abc\n",
            "nonempty=0:unset:abc\n",
        )
    );
}

#[test]
fn issue4894_read_t0_open_empty_pipe_still_returns_one() {
    let (stdout, stderr, code) = run_rubash(
        r#"
(sleep 0.25) | { read -t 0 x; printf 'open_empty=%d:%s\n' "$?" "${x-unset}"; }
(sleep 0.25; printf 'hi\n') | { read -t 0 x; printf 'open_delayed=%d:%s\n' "$?" "${x-unset}"; }
"#,
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(stdout, "open_empty=1:unset\nopen_delayed=1:unset\n");
}
