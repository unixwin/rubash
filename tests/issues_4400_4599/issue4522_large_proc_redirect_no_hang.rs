//! rubash#4522 — `< /proc/self/environ` and `exec 3< /proc/self/environ` must
//! not hang on Windows when the synthetic `/proc` snapshot exceeds the 4 KiB
//! default anonymous pipe buffer.

#[cfg(any(target_os = "linux", windows))]
#[test]
fn issue4522_large_proc_self_environ_redirect_does_not_hang() {
    use std::process::Command;

    let pad = "A".repeat(12 * 1024);
    let script = concat!(
        "read -r -d '' first < /proc/self/environ; ",
        "exec 3< /proc/self/environ; ",
        "read -r -d '' -u 3 second; ",
        "exec 3<&-; ",
        r#"printf 'first=%d second=%d\n' "${#first}" "${#second}""#,
    );
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .env("RUBASH_4522_PAD", &pad)
        .args(["-c", script])
        .output()
        .expect("run rubash with >12 KiB /proc/self/environ");

    assert!(
        output.status.success(),
        "rubash failed: status={:?}, stderr={}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("first=") && stdout.contains("second="),
        "unexpected stdout: {stdout:?}"
    );
}

#[cfg(any(target_os = "linux", windows))]
#[test]
fn issue4522_large_proc_self_environ_full_drain_contains_payload() {
    use std::process::Command;

    let pad = "Z".repeat(12 * 1024);
    let script = r#"tr '\0' '\n' < /proc/self/environ | grep -c '^RUBASH_4522_PAD='"#;
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .env("RUBASH_4522_PAD", &pad)
        .args(["-c", script])
        .output()
        .expect("run rubash full drain of >12 KiB /proc/self/environ");

    assert!(
        output.status.success(),
        "rubash failed: status={:?}, stderr={}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(stdout.trim(), "1", "unexpected stdout: {stdout:?}");
}
