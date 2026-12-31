//! Bash 5.4-devel current-shell substitution (T73 F01, 8ea1a222).
use std::process::Command;

fn check(script: &str, stdout: &[u8], stderr: &[u8]) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["--noprofile", "--norc", "-c", script, "p"])
        .env("LC_ALL", "C")
        .env_remove("BASH_ENV")
        .output()
        .expect("run rubash");
    assert_eq!(output.stdout, stdout, "{script}");
    assert_eq!(output.stderr, stderr, "{script}");
    assert_eq!(output.status.code(), Some(0), "{script}");
}

#[test]
fn semicolon_funsub_preserves_stdout_and_updates_the_current_shell() {
    check(
        r#"printf '<%s>' "${; x=1; echo X; }" "$x""#,
        b"<X\n><1>",
        b"",
    );
}

#[test]
fn semicolon_funsub_keeps_trailing_newlines_only_for_its_own_capture() {
    check(
        r#"v=${; printf 'a\n\n'; }; printf '<%s>' "$v" "${ echo b; }" "${| REPLY=c; }" "$(echo d)""#,
        b"<a\n\n><b><c><d>",
        b"",
    );
}

// T73 B49 (19133527). Suppressing recursive traces during PS4 expansion
// must still allow a current-shell body to turn off subsequent traces.
#[test]
fn ps4_funsub_can_disable_tracing() {
    check(
        r#"PS4='${ set +x; }'; set -x; :; echo done"#,
        b"done\n",
        b":\n",
    );
}

#[test]
fn ps4_command_substitution_keeps_its_option_changes_local() {
    check(
        r#"PS4='$(set +x)'; set -x; :; echo done"#,
        b"done\n",
        b":\necho done\n",
    );
}
