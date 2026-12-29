//! `$"..."` in a here-document delimiter is a double-quoted string after
//! translation (parse.y read_token_word), so the `$` is not part of the
//! delimiter; `$$` stays two literal characters.

use std::process::Command;

fn check(tag: &str, script: &str, status: i32, stdout: &str, stderr: &str) {
    let dir = std::env::temp_dir().join(format!("rubash-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    std::fs::write(dir.join("s.sh"), script).expect("write script");
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .current_dir(&dir)
        .env("HOME", "/home/x")
        .arg("s.sh")
        .output()
        .expect("run rubash");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(String::from_utf8_lossy(&output.stdout), stdout, "{script}");
    assert_eq!(String::from_utf8_lossy(&output.stderr), stderr, "{script}");
    assert_eq!(output.status.code(), Some(status), "{script}");
}

#[test]
fn h1_dq_dollar() {
    check(
        "h1_dq_dollar",
        r##"cat <<$"E"
$HOME
E
echo rc=$?
"##,
        0,
        r##"$HOME
rc=0
"##,
        r##""##,
    );
}

#[test]
fn h1_dq_dollar_mid() {
    check(
        "h1_dq_dollar_mid",
        r##"cat <<a$"b c"d
$HOME
ab cd
echo rc=$?
"##,
        0,
        r##"$HOME
rc=0
"##,
        r##""##,
    );
}

#[test]
fn h1_dq_dollar_tabs() {
    check(
        "h1_dq_dollar_tabs",
        r##"cat <<-$"E"
	$x
	E
echo rc=$?
"##,
        0,
        r##"$x
rc=0
"##,
        r##""##,
    );
}

#[test]
fn h1_pid_dq() {
    check(
        "h1_pid_dq",
        r##"cat <<$$"E"
$HOME
$$E
echo rc=$?
"##,
        0,
        r##"$HOME
rc=0
"##,
        r##""##,
    );
}

#[test]
fn h1_pid_sq() {
    check(
        "h1_pid_sq",
        r##"cat <<$$'E'
$HOME
$$E
echo rc=$?
"##,
        0,
        r##"$HOME
rc=0
"##,
        r##""##,
    );
}

#[test]
fn h1_comsub() {
    check(
        "h1_comsub",
        r##"v=$(cat <<$"E"
$HOME
E
)
echo "$v"
"##,
        0,
        r##"$HOME
"##,
        r##""##,
    );
}

#[test]
fn h1_declare_f() {
    check(
        "h1_declare_f",
        r##"f() { cat <<$"E"
$HOME
E
}
f
declare -f f
"##,
        0,
        r##"$HOME
f () 
{ 
    cat <<'E'
$HOME
E

}
"##,
        r##""##,
    );
}

#[test]
fn h1_two() {
    check(
        "h1_two",
        r##"cat <<$"A"; cat <<B
$HOME
A
$((1+1))
B
"##,
        0,
        r##"$HOME
2
"##,
        r##""##,
    );
}

#[test]
fn h1_ansi() {
    check(
        "h1_ansi",
        r##"cat <<$'E\tF'
$HOME
E	F
echo rc=$?
"##,
        0,
        r##"$HOME
rc=0
"##,
        r##""##,
    );
}
