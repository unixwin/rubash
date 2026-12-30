//! GNU Bash 5.3.20, parse.y:1373,1401 simple_list and
//! builtins/common.c:888 find_shell_builtin.
use std::process::Command;

#[test]
fn eval_checks_list_syntax_before_assigning() {
    for (source, expected) in [
        (";x=1", "2::"),
        ("x=1;;y=2", "2::"),
        ("x=1; ;y=2", "2::"),
        ("x=1; y=2;", "0:1:2"),
    ] {
        let script = format!(r#"unset x y; eval '{source}'; echo "$?:$x:$y""#);
        let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
            .args(["-c", &script])
            .output()
            .unwrap();
        assert!(output.status.success());
        assert_eq!(
            String::from_utf8_lossy(&output.stdout).trim(),
            expected,
            "{source}"
        );
    }
}

#[cfg(unix)]
#[test]
fn eval_respects_disabled_colon() {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", "enable -n :; PATH=/dev/null; eval ': 1'"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(127));
}

#[test]
fn eval_reads_the_live_command() {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", r#"eval 'x=$BASH_COMMAND'; echo "$x""#])
        .output()
        .unwrap();
    assert_eq!(output.stdout, b"x=$BASH_COMMAND\n");
}
