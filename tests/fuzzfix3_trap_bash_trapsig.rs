//! trap.c run_exit_trap and _run_trap_internal bind BASH_TRAPSIG while the action runs.
//! Expected output is GNU bash 5.3.20's.

use std::process::Command;

fn check(script: &str, expected: &str) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .env("LC_ALL", "C")
        .output()
        .expect("run rubash");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        expected,
        "script: {script}\nstderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn exit_debug_err_and_return_traps_see_their_number() {
    check(
        r#"trap 'echo E=$BASH_TRAPSIG $(echo $BASH_TRAPSIG)' EXIT"#,
        "E=0 0\n",
    );
    check(
        r#"trap 'echo D=$BASH_TRAPSIG' DEBUG; true; trap - DEBUG; echo after=${BASH_TRAPSIG-unset}"#,
        "D=65\nD=65\nafter=unset\n",
    );
    check(
        r#"trap 'echo R=$BASH_TRAPSIG' ERR; false; echo after=${BASH_TRAPSIG-unset}"#,
        "R=66\nafter=unset\n",
    );
    check(
        r#"set -T; trap 'echo Rt=$BASH_TRAPSIG' RETURN; f(){ :; }; f; echo after=${BASH_TRAPSIG-unset}"#,
        "Rt=67\nafter=unset\n",
    );
}

#[test]
fn nested_trap_restores_the_outer_number() {
    check(
        r#"trap 'echo R=$BASH_TRAPSIG' ERR; trap 'echo U=$BASH_TRAPSIG; false; echo U2=$BASH_TRAPSIG' USR1; kill -USR1 $$; :"#,
        "U=10\nR=66\nU2=10\n",
    );
}

#[test]
fn the_previous_value_is_restored_after_the_action() {
    check(
        r#"trap 'declare -p BASH_TRAPSIG' USR1; kill -USR1 $$; echo ${BASH_TRAPSIG-unset}"#,
        "declare -- BASH_TRAPSIG=\"10\"\nunset\n",
    );
    check(
        r#"trap 'echo $BASH_TRAPSIG' USR1; BASH_TRAPSIG=zz; kill -USR1 $$; echo $BASH_TRAPSIG"#,
        "10\nzz\n",
    );
}
