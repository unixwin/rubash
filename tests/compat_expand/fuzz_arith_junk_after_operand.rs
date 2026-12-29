//! A character no arithmetic token can start with is rejected as soon as the
//! operand before it is read (GNU expr.c exp0 calls readtok), so a pending
//! assignment never binds. Expectations are GNU bash 5.3.20 output.

use std::process::Command;

#[test]
fn junk_after_an_operand_fails_before_the_assignment() {
    let script = r#"
unset e; (( e= 1.5 )); echo "$? ${e-unset}"
unset e; let 'e=1.5'; echo "$? ${e-unset}"
unset e; (( e=2, 1.5 )); echo "$? $e"
unset e; (( e=1 2 )); echo "$? $e"
unset e; (( e += x.y )); echo "$? ${e-unset}"
unset e; (( e=(1.5) )); echo "$? ${e-unset}"
e=0; (( e++ . )); echo "$? $e"
e=0; (( e=1 ? 2.5 : 3 )); echo "$? $e"
set -- 7; unset e; (( e=$1@2 )); echo "$? ${e-unset}"
a=(4 5); unset e; (( e=a[1].5 )); echo "$? ${e-unset}"
x=5; let "x'"
"#;
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .output()
        .expect("run rubash");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains(
        "x': arithmetic syntax error: invalid arithmetic operator (error token is \"'\")"
    ));
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "1 unset\n1 unset\n1 2\n1 1\n1 unset\n1 unset\n1 1\n1 0\n1 unset\n1 unset\n"
    );
}
