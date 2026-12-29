//! `(( ))` opens each redirection once (GNU execute_cmd.c do_redirections),
//! so `set -C` accepts the file the command itself creates. Expected output
//! from GNU bash 5.3.20.
#![cfg(unix)]

use std::process::Command;

fn run(name: &str, script: &str) -> (String, String, Vec<String>) {
    let dir = std::env::temp_dir().join(format!("rubash-arith-{name}-{}", std::process::id()));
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

#[test]
fn noclobber_accepts_the_file_the_command_creates() {
    for (i, redirect) in [">a", "2>a", "3>a", "&>a", ">&a"].iter().enumerate() {
        let script = format!("set -C; ((1)) {redirect}; echo $?");
        assert_eq!(
            run(&format!("new{i}"), &script),
            ("0\n".to_string(), String::new(), vec!["a".to_string()]),
            "{script}"
        );
    }
}

#[test]
fn noclobber_still_protects_an_existing_file() {
    let script = "echo x >a; set -C; ((1)) >a; echo $?";
    assert_eq!(
        run("old", script),
        (
            "1\n".to_string(),
            "sh: line 1: a: cannot overwrite existing file\n".to_string(),
            vec!["a".to_string()]
        ),
        "{script}"
    );
}
