//! rubash#4524: the inline pipeline `tr` fast path for SET1 == `\n` must not
//! splice raw SET2 text when SET2 contains escapes (`\0`, `\t`), multiple
//! characters (`xy`), POSIX classes (`[:upper:]`), or is empty.

use std::process::{Command, Stdio};

fn run_rubash_bytes(script: &str) -> (Vec<u8>, String, Option<i32>) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("run rubash");
    (
        output.stdout,
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

#[test]
fn issue4524_inline_tr_newline_parses_escapes_and_multichar_set2() {
    let (stdout, stderr, code) = run_rubash_bytes(r#"printf 'a\nb\n' | tr '\n' '\0'"#);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, b"a\0b\0");

    let (stdout, stderr, code) = run_rubash_bytes(r#"printf 'a\nb\n' | tr '\n' '\t'"#);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, b"a\tb\t");

    let (stdout, stderr, code) = run_rubash_bytes(r#"printf 'a\nb\n' | tr '\n' 'xy'"#);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, b"axbx");

    let (stdout, stderr, code) = run_rubash_bytes(r#"printf 'a\nb\n' | tr '\n' ' '"#);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, b"a b ");
}

#[test]
fn issue4524_inline_tr_newline_does_not_insert_literal_class_name() {
    let (stdout, _stderr, _code) = run_rubash_bytes(r#"printf 'a\nb\n' | tr '\n' '[:upper:]'"#);
    assert_ne!(stdout, b"a[:upper:]b[:upper:]");
}
