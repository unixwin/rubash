//! A failed `{var}` redirection is reported under the variable's name
//! (GNU redir.c:141 redirection_error). Expected output from GNU bash 5.3.20.
#![cfg(unix)]

use std::process::Command;

fn run(name: &str, script: &str) -> (String, String, Vec<String>) {
    let dir = std::env::temp_dir().join(format!("rubash-varname-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    let out = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .current_dir(&dir)
        .args(["-c", script, "sh"])
        .output()
        .expect("run rubash");
    let mut files: Vec<String> = std::fs::read_dir(&dir)
        .expect("read scratch dir")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    files.sort();
    let _ = std::fs::remove_dir_all(&dir);
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        files,
    )
}

fn check(name: &str, script: &str, message: &str) {
    let (stdout, stderr, _) = run(name, script);
    assert_eq!(
        (stdout.as_str(), stderr.as_str()),
        ("1\n", message),
        "{script}"
    );
}

#[test]
fn ambiguous_word_names_the_variable() {
    for (i, script) in [
        ": {v}>$u; echo $?",
        "exec {v}>>$u; echo $?",
        "{ :; } {v}<$u; echo $?",
        "sp='p q'; echo {v}<>$sp; echo $?",
    ]
    .iter()
    .enumerate()
    {
        check(
            &format!("word{i}"),
            script,
            "sh: line 1: v: ambiguous redirect\n",
        );
    }
}

#[test]
fn noclobber_refusal_names_the_variable() {
    for (i, script) in [
        "set -C; echo >a; : {v}>a; echo $?",
        "set -C; echo >a; exec {v}>a; echo $?",
        "set -C; echo >a; { :; } {v}>a; echo $?",
    ]
    .iter()
    .enumerate()
    {
        check(
            &format!("clobber{i}"),
            script,
            "sh: line 1: v: cannot overwrite existing file\n",
        );
    }
}
