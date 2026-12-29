//! Issue rubash#4479: shell pathname expansion must enumerate synthetic
//! `/dev/fd` on Windows (matching `/proc/self/fd`), so `echo /dev/fd/*`
//! expands live fd numbers instead of staying literal `/dev/fd/*`.

use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_rubash");

#[test]
fn issue4479_glob_enumerates_dev_fd_entries() {
    let out = Command::new(BIN)
        .args(["-c", "exec 7>/dev/null; echo /dev/fd/*"])
        .stdin(Stdio::null())
        .output()
        .expect("run rubash");

    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "stderr: {stderr}");
    let words: Vec<&str> = stdout.split_whitespace().collect();
    assert!(
        !words.contains(&"/dev/fd/*"),
        "expected /dev/fd/* to expand rather than stay literal, got: {stdout}"
    );
    assert!(
        words.contains(&"/dev/fd/0") && words.contains(&"/dev/fd/7"),
        "expected /dev/fd/0 and /dev/fd/7 in glob output, got: {stdout}"
    );
}
