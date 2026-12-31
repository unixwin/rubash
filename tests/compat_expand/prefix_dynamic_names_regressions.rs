//! Issue #5584: `${!PREFIX*}` and `${!PREFIX@}` must include GNU's
//! `initialize_dynamic_variables` cells (`BASHPID`, `BASH_MONOSECONDS`,
//! `BASH_COMMAND`, `BASH_SUBSHELL`, `EPOCH*`, `RANDOM`, `SRANDOM`, `SECONDS`,
//! `LINENO`, `HISTCMD`, `GROUPS`, `PIPESTATUS`) in `strcmp` order unless
//! unbound via `unset`.

use std::process::Command;

fn run(script: &str) -> (String, bool) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .env("LC_ALL", "C.UTF-8")
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        output.status.success(),
    )
}

#[test]
fn bash_prefix_includes_bashpid_and_bash_monoseconds_in_order() {
    let (star_out, ok1) = run(r#"printf '%s\n' "${!BASH*}""#);
    assert!(ok1);
    let star_names: Vec<&str> = star_out.trim().split(' ').collect();
    for expected in [
        "BASHPID",
        "BASH_COMMAND",
        "BASH_MONOSECONDS",
        "BASH_SUBSHELL",
    ] {
        assert!(
            star_names.contains(&expected),
            "expected {expected} in `${{!BASH*}}`, got: {star_names:?}"
        );
    }
    let mut sorted = star_names.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(
        star_names, sorted,
        "`${{!BASH*}}` must be sorted and unique"
    );

    let (at_out, ok2) = run(r#"printf '%s\n' "${!BASH@}""#);
    assert!(ok2);
    let at_names: Vec<&str> = at_out.lines().collect();
    assert_eq!(
        at_names, star_names,
        "`${{!BASH@}}` must match `${{!BASH*}}`"
    );
}

#[test]
fn compound_and_glued_prefix_forms_include_dynamic_names() {
    let (out, ok) = run(r#"
a=("${!BASH@}")
printf '%s\n' "${a[@]}"
echo "---"
b=(p"${!BASH@}"s)
printf '%s\n' "${b[@]}"
"#);
    assert!(ok);
    let mut parts = out.split("---\n");
    let plain: Vec<&str> = parts.next().unwrap_or("").lines().collect();
    let glued: Vec<&str> = parts.next().unwrap_or("").lines().collect();
    assert!(
        plain.contains(&"BASHPID"),
        "compound a=() missing BASHPID: {plain:?}"
    );
    assert!(
        plain.contains(&"BASH_MONOSECONDS"),
        "compound a=() missing BASH_MONOSECONDS: {plain:?}"
    );
    assert!(
        glued.contains(&"BASHPID"),
        "glued b=() missing BASHPID: {glued:?}"
    );
    assert!(
        glued.contains(&"BASH_MONOSECONDS"),
        "glued b=() missing BASH_MONOSECONDS: {glued:?}"
    );
}

#[test]
fn other_dynamic_variable_prefixes_are_listed() {
    let (out, ok) = run(
        r#"printf '%s|%s|%s|%s|%s|%s|%s\n' "${!EPOCH*}" "${!RANDOM*}" "${!SRANDOM*}" "${!SECONDS*}" "${!LINENO*}" "${!GROUPS*}" "${!PIPESTATUS*}""#,
    );
    assert!(ok);
    assert_eq!(
        out,
        "EPOCHREALTIME EPOCHSECONDS|RANDOM|SRANDOM|SECONDS|LINENO|GROUPS|PIPESTATUS\n"
    );
    let (hist, ok_h) = run(r#"printf '%s\n' "${!HIST@}""#);
    assert!(ok_h);
    assert!(
        hist.lines().any(|line| line == "HISTCMD"),
        "missing HISTCMD in {hist:?}"
    );
}

#[test]
fn unset_removes_dynamic_names_and_reassign_restores_without_dups() {
    let (out, ok) = run(r#"
unset BASHPID BASH_MONOSECONDS
printf 'after_unset:%s\n' "${!BASH*}"
BASHPID=42
printf 'after_assign:%s\n' "${!BASH*}"
"#);
    assert!(ok);
    let mut lines = out.lines();
    let after_unset = lines
        .next()
        .unwrap_or("")
        .strip_prefix("after_unset:")
        .unwrap_or("");
    let after_assign = lines
        .next()
        .unwrap_or("")
        .strip_prefix("after_assign:")
        .unwrap_or("");
    let unset_names: Vec<&str> = after_unset.split(' ').collect();
    assert!(
        !unset_names.contains(&"BASHPID"),
        "unset BASHPID still listed: {unset_names:?}"
    );
    assert!(
        !unset_names.contains(&"BASH_MONOSECONDS"),
        "unset BASH_MONOSECONDS still listed: {unset_names:?}"
    );
    let assign_names: Vec<&str> = after_assign.split(' ').collect();
    assert_eq!(
        assign_names.iter().filter(|&&n| n == "BASHPID").count(),
        1,
        "reassigned BASHPID should appear exactly once: {assign_names:?}"
    );
    assert!(
        !assign_names.contains(&"BASH_MONOSECONDS"),
        "unset BASH_MONOSECONDS should stay absent: {assign_names:?}"
    );
}
