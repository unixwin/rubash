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

#[test]
fn end_of_options_still_allows_clean_assignments() {
    for prefix in ["env -i --", "env -- -"] {
        assert_eq!(
            clean_output(&format!(
                "{prefix} SystemRoot=first WINDIR= SystemRoot=last"
            )),
            "SystemRoot=last\nWINDIR=\n"
        );
    }
}

#[cfg(unix)]
#[test]
fn clean_assignments_reach_the_child_after_double_dash() {
    // Command may reorder entries when building the native environment.
    let output = clean_output("env -i -- SystemRoot=explicit WINDIR= A=1 /usr/bin/env");
    let mut entries: Vec<_> = output.lines().collect();
    entries.sort_unstable();
    assert_eq!(entries, ["A=1", "SystemRoot=explicit", "WINDIR="]);
    // Once assignments start, the next non-assignment is the program.
    assert_eq!(clean_output("env -i A=1 -i /usr/bin/env; echo $?"), "127\n");
}

#[cfg(unix)]
#[test]
fn clean_unix_children_receive_no_exports() {
    // Exercise descriptor transport even when the runner inherits no extra fds.
    assert_eq!(clean_output("exec 9>/dev/null; exec -c /usr/bin/env"), "");
    assert_eq!(
        clean_output("exec 9>&1; exec -c /bin/sh -c 'echo ok >&9'"),
        "ok\n"
    );
    for prefix in ["exec -c", "env -i"] {
        assert_eq!(clean_output(&format!("{prefix} /usr/bin/env")), "");
    }
}

#[cfg(windows)]
fn native_environment(prefix: &str) -> String {
    // Resolve before clearing the environment. This test does not depend on PATH.
    let root = std::env::var("SystemRoot").unwrap();
    clean_output(&format!(r"{prefix} '{root}\System32\cmd.exe' /d /c set"))
}

#[cfg(windows)]
#[test]
fn native_children_get_system_directories_without_other_exports() {
    for prefix in [
        "exec -c",
        "env -i",
        "unset SystemRoot WINDIR; exec -c",
        "unset SystemRoot WINDIR; env -i",
    ] {
        let output = native_environment(prefix);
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

#[cfg(windows)]
#[test]
fn explicit_native_assignment_survives_default_insertion() {
    let output = native_environment("env -i -- WinDir=explicit");
    let windir: Vec<_> = output
        .lines()
        .filter(|line| line.to_ascii_uppercase().starts_with("WINDIR="))
        .collect();
    assert_eq!(windir.len(), 1, "{output}");
    assert!(
        windir[0].eq_ignore_ascii_case("WinDir=explicit"),
        "{output}"
    );
    assert!(
        output
            .lines()
            .any(|line| line.eq_ignore_ascii_case(&format!(
                "SystemRoot={}",
                std::env::var("SystemRoot").unwrap()
            ))),
        "{output}"
    );
}
