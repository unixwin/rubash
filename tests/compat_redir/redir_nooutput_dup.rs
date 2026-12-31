//! Dup words on commands that write nothing (`:`, `((`, assignments).
//! Expected output from GNU bash 5.3.20.
#![cfg(unix)]

use std::process::Command;

fn run(name: &str, script: &str) -> (String, String) {
    let dir = std::env::temp_dir().join(format!("rubash-nodup-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    let out = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .current_dir(&dir)
        .args(["-c", script, "sh"])
        .output()
        .expect("run rubash");
    let _ = std::fs::remove_dir_all(&dir);
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn move_word_on_fd_2_creates_no_file() {
    for (i, command) in [": >a 2>&1-", "((1)) >a 2>&1-", "x=1 >a 2>&1-", ">a 2>&1-"]
        .iter()
        .enumerate()
    {
        let (out, err) = run(&format!("move{i}"), &format!("{command}; echo *"));
        assert_eq!((out.as_str(), err.as_str()), ("a\n", ""), "{command}");
    }
}

#[test]
fn closed_fd_duplicated_onto_itself_succeeds() {
    for (i, command) in [": 5>&5", ": 5<&5", "x=1 5>&5", "((1)) 5>&5", "true 7>&7-"]
        .iter()
        .enumerate()
    {
        let (out, err) = run(&format!("self{i}"), &format!("{command}; echo $?"));
        assert_eq!((out.as_str(), err.as_str()), ("0\n", ""), "{command}");
    }
}
