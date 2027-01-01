//! `n<&-` and `n>&-` both close descriptor n (GNU parse.y:772-793,
//! r_close_this). Expected output from GNU bash 5.3.20.
#![cfg(unix)]

use std::process::Command;

fn run(name: &str, script: &str) -> (String, String, Vec<String>) {
    let dir = std::env::temp_dir().join(format!("rubash-closedir-{name}-{}", std::process::id()));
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
fn input_spelled_close_of_stdout_closes_it() {
    for (i, script) in [
        "echo o 1<&-; echo $?",
        "{ echo o; } 1<&-; echo $?",
        "f() { echo o; } 1<&-; f; echo $?",
        "( echo o ) 1<&-; echo $?",
        "echo o 4<&- 1<&-; echo $?",
    ]
    .iter()
    .enumerate()
    {
        let (stdout, stderr, _) = run(&format!("out{i}"), script);
        assert_eq!(stdout, "1\n", "{script}");
        assert!(stderr.contains("Bad file descriptor"), "{script}: {stderr}");
    }
}

#[test]
fn output_spelled_close_of_stdin_closes_it() {
    for (i, script) in [
        "echo hi | { cat 0>&- 2>/dev/null; echo $?; }",
        "echo hi | { { cat; } 0>&- 2>/dev/null; echo $?; }",
    ]
    .iter()
    .enumerate()
    {
        let (stdout, _, _) = run(&format!("in{i}"), script);
        assert_eq!(stdout, "1\n", "{script}");
    }
}
