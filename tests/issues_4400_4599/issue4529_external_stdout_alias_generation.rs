//! rubash#4529: external `cmd >&3` and `{ cmd; } >&3` must route to fd 3's
//! outer capture generation instead of escaping to process stdout or landing
//! in the inner `$(...)`, and `2>&3` must preserve fd 3's recorded generation.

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
fn issue4529_external_fd3_and_stderr_dup_route_to_outer_capture() {
    let dir = std::env::temp_dir().join(format!("rubash_issue4529_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");

    let (stdout, stderr, code) = run_rubash_in_dir(
        r#"printf 'X\n' > in
echo "1:[$( { v=$(sort in >&3); echo "v=$v"; } 3>&1 )]"
{ v=$(sort in >&3); echo "v=$v"; } 3>&1 | sed 's/^/2:/'
echo "3:[$( { v=$( { echo err >&2; } 2>&3 ); echo "v=$v"; } 3>&1 )]"
echo "4:[$( { v=$( { sort in; } >&3 ); echo "v=$v"; } 3>&1 )]"
"#,
        &dir,
    );

    let _ = fs::remove_dir_all(&dir);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(
        stdout,
        "1:[X\nv=]\n2:X\n2:v=\n3:[err\nv=]\n4:[X\nv=]\n"
    );
}
