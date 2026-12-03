//! rubash#4346: inside `"$( ... )"`, a single-quoted string containing `"`
//! followed by `?(` / `*(` / `+(` / `@(` / `!(` must not break the outer
//! double-quote scan or be rejected as an unquoted extglob pattern when
//! `shopt extglob` is off.

use std::process::{Command, Stdio};

fn run_script(script: &str) -> (i32, String, String) {
    let dir = std::env::temp_dir().join(format!(
        "rubash-4346-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    let file = dir.join("repro.sh");
    std::fs::write(&file, script).expect("write script");
    let out = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg(&file)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("run rubash");
    let _ = std::fs::remove_dir_all(&dir);
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).replace('\r', ""),
        String::from_utf8_lossy(&out.stderr).replace('\r', ""),
    )
}

#[test]
fn quoted_comsub_with_single_quoted_double_quote_and_extglob_operators_succeeds() {
    let script = r#"
x1="$(echo 'a"?(b')"
x2="$(echo 'a"*(b')"
x3="$(echo 'a"+(b')"
x4="$(echo 'a"@(b')"
x5="$(echo 'a"!(b')"
x6="$(echo 'a"b?(c')"
x7="$(echo 'a"b(c')"
x8=$(echo 'a"?(b')
printf '<%s>\n' "$x1" "$x2" "$x3" "$x4" "$x5" "$x6" "$x7" "$x8"
echo "$(echo 'cmd"?(word')"
"#;
    let (status, stdout, stderr) = run_script(script);
    assert_eq!(status, 0, "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(
        stdout,
        "<a\"?(b>\n<a\"*(b>\n<a\"+(b>\n<a\"@(b>\n<a\"!(b>\n<a\"b?(c>\n<a\"b(c>\n<a\"?(b>\ncmd\"?(word\n"
    );
}

#[test]
fn real_unquoted_extglob_with_gate_off_still_fails_with_syntax_error() {
    let (status, stdout, stderr) = run_script("echo a?(b\n");
    assert_eq!(status, 2, "stdout={stdout:?} stderr={stderr:?}");
    assert!(
        stderr.contains("syntax error near unexpected token `('"),
        "expected syntax error on `(`, got stderr: {stderr:?}"
    );
}
