//! Regression tests for rubash#5594: an unquoted `$(f)` where `f` is a shell
//! function that prints nothing must vanish (GNU subst.c:12026-12052,
//! `expand_word_internal`) rather than leaving an empty argument.

use std::process::Command;

fn rubash(script: &str) -> (String, String, i32) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code().unwrap_or(-1),
    )
}

#[test]
fn unquoted_function_comsub_empty_output_drops_argument_and_keeps_status() {
    let script = r#"n() { echo "$#"; }
e() { :; }
r() { return 3; }
n $(e) a
n $(e | cat) a
n $(e)
$(r); echo "rc=$?""#;
    let expected = "1\n1\n0\nrc=3\n";
    assert_eq!(rubash(script), (expected.to_string(), String::new(), 0));
}

#[test]
fn unquoted_function_comsub_empty_with_empty_ifs_and_adjacent_comsub() {
    let script = r#"n() { echo "$#"; }
e() { :; }
p() { echo "x y"; }
n $(e )$(e) a
IFS=''
n $(e) a
unset IFS
n $(p) a"#;
    let expected = "1\n1\n3\n";
    assert_eq!(rubash(script), (expected.to_string(), String::new(), 0));
}

#[test]
fn quoted_and_partially_quoted_function_comsub_keeps_empty_field() {
    let script = r#"n() { echo "$#"; }
e() { :; }
x=""
n "$(e)" a
n $(e)"" a
n $(e )"$x"$(e) a
[[ -z $(e) ]] && echo "cond=ok""#;
    let expected = "2\n2\n2\ncond=ok\n";
    assert_eq!(rubash(script), (expected.to_string(), String::new(), 0));
}
