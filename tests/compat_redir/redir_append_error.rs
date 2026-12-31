//! A compound command's failed `>>` names the target once (GNU redir.c
//! redirection_error). Expected output from GNU bash 5.3.20.
#![cfg(unix)]

use std::process::Command;

fn stderr_of(script: &str) -> String {
    let dir = std::env::temp_dir().join(format!("rubash-append-err-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("dir")).expect("create scratch dir");
    let out = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .current_dir(&dir)
        .args(["-c", script, "sh"])
        .output()
        .expect("run rubash");
    String::from_utf8_lossy(&out.stderr).into_owned()
}

#[test]
fn compound_append_to_a_directory_names_it_once() {
    for script in [
        "{ :; } >>dir",
        "for i in 1; do :; done >>dir",
        "if :; then :; fi >>dir",
        "{ :; } &>>dir",
        "f() { :; }; f >>dir",
    ] {
        assert_eq!(
            stderr_of(script),
            "sh: line 1: dir: Is a directory\n",
            "{script}"
        );
    }
}
