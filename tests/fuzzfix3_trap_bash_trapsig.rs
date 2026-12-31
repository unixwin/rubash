//! trap.c run_exit_trap and _run_trap_internal bind BASH_TRAPSIG while the action runs.
//! GNU Bash 5.3.20, trap.c:297-321. The signal numbers depend on the target.

use rubash::Platform;
use std::process::Command;

// trap.h:40-42 and the two signal numbering schemes in platform_signals.rs.
const BSD: bool = matches!(Platform::host(), Platform::MacOs | Platform::FreeBsd);
const USR1: i32 = if BSD { 30 } else { 10 };
const DEBUG: i32 = if BSD { 32 } else { 65 };
const ERR: i32 = DEBUG + 1;
const RETURN: i32 = DEBUG + 2;

fn check(script: &str, expected: &str) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .env("LC_ALL", "C")
        .env_remove("BASH_ENV")
        .env_remove("BASH_TRAPSIG")
        .output()
        .expect("run rubash");
    assert!(
        output.status.success() && output.stderr.is_empty(),
        "script: {script}\n{output:?}"
    );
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
        &format!("D={DEBUG}\nD={DEBUG}\nafter=unset\n"),
    );
    check(
        r#"trap 'echo R=$BASH_TRAPSIG' ERR; false; echo after=${BASH_TRAPSIG-unset}"#,
        &format!("R={ERR}\nafter=unset\n"),
    );
    check(
        r#"set -T; trap 'echo Rt=$BASH_TRAPSIG' RETURN; f(){ :; }; f; echo after=${BASH_TRAPSIG-unset}"#,
        &format!("Rt={RETURN}\nafter=unset\n"),
    );
}

#[test]
fn nested_trap_restores_the_outer_number() {
    check(
        r#"trap 'echo R=$BASH_TRAPSIG' ERR; trap 'echo U=$BASH_TRAPSIG; false; echo U2=$BASH_TRAPSIG' USR1; kill -USR1 $$; :"#,
        &format!("U={USR1}\nR={ERR}\nU2={USR1}\n"),
    );
}

#[test]
fn the_previous_value_is_restored_after_the_action() {
    check(
        r#"trap 'declare -p BASH_TRAPSIG' USR1; kill -USR1 $$; echo ${BASH_TRAPSIG-unset}"#,
        &format!("declare -- BASH_TRAPSIG=\"{USR1}\"\nunset\n"),
    );
    check(
        r#"trap 'echo $BASH_TRAPSIG' USR1; BASH_TRAPSIG=zz; kill -USR1 $$; echo $BASH_TRAPSIG"#,
        &format!("{USR1}\nzz\n"),
    );
}

#[test]
fn err_can_promote_a_scalar_to_an_array() {
    check(
        r#"BASH_TRAPSIG=seed
           trap 'BASH_TRAPSIG[1]=kept; echo "$? $BASH_TRAPSIG ${BASH_TRAPSIG[1]}"' ERR
           false
           declare -p BASH_TRAPSIG"#,
        &format!("0 {ERR} kept\ndeclare -a BASH_TRAPSIG=([0]=\"seed\" [1]=\"kept\")\n"),
    );
}

#[test]
fn err_preserves_sibling_elements_and_the_failing_status() {
    check(
        r#"BASH_TRAPSIG=(seed old spare)
           trap 'echo "$? ${BASH_TRAPSIG[*]}"; BASH_TRAPSIG[1]=kept' ERR
           (exit 42)
           echo "$? ${BASH_TRAPSIG[*]}""#,
        &format!("42 {ERR} old spare\n42 seed kept spare\n"),
    );
}

#[test]
fn err_writes_to_associative_keys_survive() {
    check(
        r#"declare -A BASH_TRAPSIG=([0]=base [1]=old [key]=spare)
           trap 'BASH_TRAPSIG[1]=new' ERR
           false
           echo "$BASH_TRAPSIG ${BASH_TRAPSIG[1]} ${BASH_TRAPSIG[key]}""#,
        "base new spare\n",
    );
}

#[test]
fn an_empty_string_is_a_saved_value() {
    check(
        r#"BASH_TRAPSIG=''
           trap 'BASH_TRAPSIG[1]=kept' ERR
           false
           echo "[$BASH_TRAPSIG] ${BASH_TRAPSIG[1]-missing}""#,
        "[] kept\n",
    );
}

#[test]
fn a_missing_element_zero_unbinds_the_whole_variable() {
    check(
        r#"BASH_TRAPSIG[3]=spare
           trap 'echo "$BASH_TRAPSIG ${BASH_TRAPSIG[3]}"; BASH_TRAPSIG[1]=gone' ERR
           false
           echo "${BASH_TRAPSIG-unset} ${BASH_TRAPSIG[1]-unset} ${BASH_TRAPSIG[3]-unset}"
           BASH_TRAPSIG=again
           declare -p BASH_TRAPSIG"#,
        &format!("{ERR} spare\nunset unset unset\ndeclare -- BASH_TRAPSIG=\"again\"\n"),
    );
}

#[test]
fn nested_err_write_survives_both_restores() {
    check(
        r#"BASH_TRAPSIG=seed
           trap 'BASH_TRAPSIG[1]=$BASH_TRAPSIG' ERR
           trap 'false; echo "${BASH_TRAPSIG[*]}"' USR1
           kill -USR1 $$
           echo "${BASH_TRAPSIG[*]}""#,
        &format!("{USR1} {ERR}\nseed {ERR}\n"),
    );
}
