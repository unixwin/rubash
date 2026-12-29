// GNU builtins/exec.def:202 exec_builtin clears exports. Native Windows
// programs still need the system directories to initialize OS libraries.
use std::process::Command;

fn clean_output(script: &str) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["--noprofile", "--norc", "-c", script])
        .env("RUBASH_5189_SENTINEL", "must-not-leak")
        .output()
        .unwrap();
    assert!(output.status.success(), "{script}: {output:?}");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn clean_listing_stays_empty() {
    assert_eq!(clean_output("env -i"), "");
}

#[cfg(unix)]
#[test]
fn clean_unix_children_receive_no_exports() {
    for prefix in ["exec -c", "env -i"] {
        assert_eq!(clean_output(&format!("{prefix} /usr/bin/env")), "");
    }
}

#[cfg(windows)]
#[test]
fn native_children_get_system_directories_without_other_exports() {
    for prefix in ["exec -c", "env -i"] {
        let output = clean_output(&format!("{prefix} cmd.exe /d /c set"));
        for key in ["SystemRoot", "WINDIR"] {
            let expected = std::env::var(key).unwrap();
            assert!(
                output
                    .lines()
                    .any(|line| line.eq_ignore_ascii_case(&format!("{key}={expected}"))),
                "{prefix}: {output}"
            );
        }
        assert!(!output
            .to_ascii_uppercase()
            .contains("RUBASH_5189_SENTINEL="));
    }
}
