//! rubash#4530: after `exec >&3` restores stdout, `$(cmd1; cmd2)` and
//! `${ cmd1; cmd2; }` must still capture their body's stdout instead of
//! bypassing capture via a stale `stdout_alias_generation` entry on fd 1.

use std::fs;
use std::process::{Command, Stdio};

fn run_rubash_in_dir(script: &str, dir: &std::path::Path) -> (String, String, Option<i32>) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", script])
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

#[test]
fn issue4530_comsub_and_funsub_capture_after_exec_stdout_restore() {
    let dir = std::env::temp_dir().join(format!("rubash_issue4530_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");

    let (stdout, stderr, code) = run_rubash_in_dir(
        r#"exec 3>&1 >log
echo logged
exec >&3 3>&-
v=$(echo a; echo b); echo "1:[$v]"
v=$(for i in 1 2; do echo $i; done); echo "2:[$v]"
{ v=$(echo c; echo d); echo "3:[$v]"; } 4>&1 >&4
v=${ echo e; echo f; }; echo "4:[$v]"
"#,
        &dir,
    );

    let log_text = fs::read_to_string(dir.join("log")).unwrap_or_default();
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(log_text, "logged\n");
    assert_eq!(stdout, "1:[a\nb]\n2:[1\n2]\n3:[c\nd]\n4:[e\nf]\n");
}
