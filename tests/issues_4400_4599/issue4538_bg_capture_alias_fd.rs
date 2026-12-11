//! rubash#4538: a background job's `>&3` or `>&2` inside `$(...)` must write
//! into the active capture when fd 3 / fd 2 was dup'd from the capture (`3>&1`
//! / `2>&1`) instead of leaking to the shell's real stdout.

#[path = "../common/mod.rs"]
mod common;

use common::run_rubash_script_in_dir;

#[test]
fn issue4538_background_job_capture_alias_fd_is_captured() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let script = r#"
echo "1:[$( { echo a >&3 & wait; } 3>&1 )]"
echo "2:[$( { echo b >&2 & wait; } 2>&1 )]"
echo "3:[$( { (echo c) >&3 & wait; } 3>&1 )]"
"#;
    let out = run_rubash_script_in_dir(script, tmp.path());
    assert_eq!(out.status.code(), Some(0), "stderr={}", out.stderr);
    assert_eq!(out.stdout, "1:[a]
2:[b]
3:[c]
", "stderr={}", out.stderr);
}
