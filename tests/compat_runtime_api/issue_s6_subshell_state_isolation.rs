//! Governance S6 / doc 3.6: a `( )` subshell is GNU execute_cmd.c:1576
//! execute_in_subshell — a forked child whose whole mutable shell state is a
//! copy of the parent's. Alias and function definitions/mutations inside the
//! subshell must not reach the parent (previously they leaked: the flat
//! subshell save/restore list covered ~8 fields and never included
//! aliases/functions). Verified byte-for-byte against WSL GNU Bash 5.3.0.

use std::process::Command;

fn rubash(script: &str) -> (String, String, Option<i32>) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

#[test]
fn alias_defined_in_subshell_does_not_leak() {
    let (stdout, stderr, _) = rubash(
        "alias ll='echo PARENT'\n( alias ll='echo CHILD'; alias newa='echo NEW' )\nalias ll\nalias newa",
    );
    assert_eq!(stdout, "alias ll='echo PARENT'\n");
    assert!(
        stderr.contains("alias: newa: not found"),
        "stderr: {stderr}"
    );
}

#[test]
fn function_defined_in_subshell_does_not_leak() {
    let (stdout, stderr, _) = rubash(
        "f() { echo PARENT_F; }\n( f() { echo CHILD_F; }; g() { echo NEW_G; } )\ndeclare -F f\ndeclare -F g",
    );
    assert_eq!(stdout, "f\n");
    assert_eq!(stderr, "");
}

#[test]
fn subshell_alias_override_restores_parent_alias() {
    let (stdout, _, _) = rubash("alias ll='echo PARENT'\n( alias ll='echo CHILD' )\nalias ll");
    assert_eq!(stdout, "alias ll='echo PARENT'\n");
}

#[test]
fn nested_subshell_definitions_do_not_leak() {
    let (stdout, stderr, _) =
        rubash("( ( alias d='echo DEEP'; df() { echo DF; } ) )\nalias d\ndeclare -F df");
    assert_eq!(stdout, "");
    assert!(stderr.contains("alias: d: not found"), "stderr: {stderr}");
}

#[test]
fn function_body_paren_subshell_does_not_leak() {
    let (stdout, stderr, _) =
        rubash("h() ( alias hb='echo HB'; hbf() { echo HBF; } )\nh\nalias hb\ndeclare -F hbf");
    assert_eq!(stdout, "");
    assert!(stderr.contains("alias: hb: not found"), "stderr: {stderr}");
}

#[test]
fn command_substitution_definitions_do_not_leak() {
    let (stdout, _, _) =
        rubash("x=$( alias cx='echo CS'; cf() { echo CF; }; echo done )\necho $x\ndeclare -F cf");
    assert_eq!(stdout, "done\n");
}

#[test]
fn subshell_function_mutation_restores_parent_body() {
    let (stdout, _, _) = rubash("f() { echo PARENT_F; }\n( f() { echo CHILD_F; } )\nf");
    assert_eq!(stdout, "PARENT_F\n");
}

#[test]
fn subshell_set_positional_and_vars_still_isolated() {
    // Regression guard: the wholesale state restore must keep the
    // historically-isolated fields isolated too.
    let (stdout, _, _) = rubash("v=P\n( v=C; set -- a b c )\necho $v\necho $#");
    assert_eq!(stdout, "P\n0\n");
}

// GNU subst.c:7258 forks for $(...), while subst.c:6925
// function_substitute executes ${ ...; } in the current shell.
#[test]
fn nested_function_tables_keep_their_own_body_and_definition() {
    let (stdout, stderr, status) = rubash(
        r#"f() { printf '%s' root; } 2>/dev/null
shopt -s extdebug
loc=$(declare -F f)
body=$(declare -f f)
x=$(f() { printf '%s' mid; }; y=$(unset -f f; f() { printf '%s' leaf; }; f); printf '%s:' "$y"; f)
printf '%s:' "$x"; f; printf '\n'
[[ $(declare -F f) == "$loc" && $(declare -f f) == "$body" ]] || exit 19
( unset -f f; ! declare -F f ) || exit 20
f; printf '\n'"#,
    );
    assert_eq!(status, Some(0), "{stderr}");
    assert_eq!(stderr, "");
    assert_eq!(stdout, "leaf:mid:root\nroot\n");
}

#[test]
fn child_redefinition_does_not_drop_parent_redirects() {
    let (stdout, stderr, status) =
        rubash("h() { echo hidden >&2; } 2>/dev/null\n( h() { echo child; }; h )\nh");
    assert_eq!(
        (stdout.as_str(), stderr.as_str(), status),
        ("child\n", "", Some(0))
    );
}

#[test]
fn current_shell_substitution_rebinds_the_live_function() {
    let (stdout, stderr, status) =
        rubash("f() { echo parent; }\nv=${ f() { echo child; }; f; }\nprintf '%s:' \"$v\"; f");
    assert_eq!(
        (stdout.as_str(), stderr.as_str(), status),
        ("child:child\n", "", Some(0))
    );
}
