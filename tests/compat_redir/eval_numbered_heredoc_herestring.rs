//! `eval` with numbered here-strings (`3<<<word`) and numbered heredocs
//! (`3<<EOF`): GNU `execute_builtin_or_function` binds all redirections on
//! `eval` before `parse_and_execute` (rubash#5581).
#![cfg(unix)]

use std::process::Command;

fn run(script: &str) -> (Option<i32>, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", script])
        .output()
        .expect("run rubash");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn eval_numbered_herestring_builtin_read() {
    let got = run(r#"eval 'read -r x <&3; echo "1: $x"' 3<<<x"#);
    assert_eq!(got, (Some(0), "1: x\n".into(), String::new()));
}

#[test]
fn eval_numbered_herestring_external_cat() {
    let got = run(r#"eval 'cat <&3' 3<<<y"#);
    assert_eq!(got, (Some(0), "y\n".into(), String::new()));
}

#[test]
fn eval_numbered_heredoc_builtin_read() {
    let got = run(r#"eval 'read -r x <&3; echo "3: $x"' 3<<X
h
X"#);
    assert_eq!(got, (Some(0), "3: h\n".into(), String::new()));
}

#[test]
fn eval_multiple_numbered_herestrings_and_stdin() {
    let got = run(
        r#"eval 'read -r a; read -r b <&3; read -r c <&4; echo "$a|$b|$c"' <<<zero 3<<<three 4<<<four"#,
    );
    assert_eq!(got, (Some(0), "zero|three|four\n".into(), String::new()));
}

#[test]
fn eval_numbered_herestring_does_not_leak_after_eval() {
    let got = run(r#"eval 'read -r x <&3; echo "$x"' 3<<<inside; : 2>/dev/null <&3; echo "rc=$?""#);
    assert_eq!(got, (Some(0), "inside\nrc=1\n".into(), String::new()));
}

#[test]
fn eval_numbered_herestring_binds_in_left_to_right_order() {
    let got =
        run(r#"exec 3<<<old; eval 'read -r x <&4; read -r y <&3; echo "$x|$y"' 4<&3 3<<<new"#);
    assert_eq!(got, (Some(0), "old|new\n".into(), String::new()));
}
