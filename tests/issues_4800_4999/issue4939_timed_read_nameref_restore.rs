//! rubash#4939: `read -t` through a nameref in the last segment of a timed
//! pipeline (`{ ... }`) must restore the resolved target variable (both when
//! initially unset and when initially set) after the synthetic subshell exits.

use std::process::Command;

fn run_rubash(script: &str) -> (String, String, Option<i32>) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .env_remove("BASH_ENV")
        .env("LC_ALL", "C")
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

#[test]
fn issue4939_timed_read_nameref_restores_unset_target() {
    let (stdout, stderr, code) = run_rubash(
        r#"declare -n r=v; { sleep 0.05; echo y; } | { read -t 1 r; echo "in=[$r]"; }; echo "out: v=[${v-UNSET}] r=[${r-UNSET}]""#,
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "in=[y]\nout: v=[UNSET] r=[UNSET]\n");
}

#[test]
fn issue4939_timed_read_nameref_restores_existing_target() {
    let (stdout, stderr, code) = run_rubash(
        r#"v=old; declare -n r=v; { sleep 0.05; echo y; } | { read -t 1 r; echo "in=[$r]"; }; echo "out: v=[${v-UNSET}] r=[${r-UNSET}]""#,
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "in=[y]\nout: v=[old] r=[old]\n");
}

#[test]
fn issue4939_timed_read_chained_nameref_restores_final_target() {
    let (stdout, stderr, code) = run_rubash(
        r#"declare -n r1=r2 r2=v; { sleep 0.05; echo y; } | { read -t 1 r1; echo "in=[$r1]"; }; echo "out: v=[${v-UNSET}] r2=[${r2-UNSET}] r1=[${r1-UNSET}]""#,
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "in=[y]\nout: v=[UNSET] r2=[UNSET] r1=[UNSET]\n");
}
