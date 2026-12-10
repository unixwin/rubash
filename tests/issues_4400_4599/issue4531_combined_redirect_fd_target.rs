//! rubash#4531: `cmd >&3 2>&1` with an external command must duplicate fd 3
//! onto stdout and stderr instead of creating a literal file named `&3`.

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
fn issue4531_external_cmd_dup_fd3_and_stderr_to_stdout_does_not_create_amp3_file() {
    let dir = std::env::temp_dir().join(format!("rubash_issue4531_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");

    let (stdout, stderr, code) = run_rubash_in_dir(
        r#"printf 'X\n' > in
exec 3>out
sort in >&3 2>&1
exec 3>&-
printf 'out:[%s]\n' "$(cat out)"
"#,
        &dir,
    );

    let amp3_exists = dir.join("&3").exists();
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert!(!amp3_exists, "unexpected literal '&3' file created");
    assert_eq!(stdout, "out:[X]\n");
}
