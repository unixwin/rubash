//! Observable command text and status, checked against GNU Bash 5.3.20.

use super::rubash_command;

fn check(script: &str, stdout: &str, status: i32) {
    let output = rubash_command()
        .env_remove("BASH_ENV")
        .env("LC_ALL", "C")
        .args(["-c", script])
        .output()
        .expect("run rubash");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "", "{script}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), stdout, "{script}");
    assert_eq!(output.status.code(), Some(status), "{script}");
}

const DEBUG: &str = "trap 'echo \"<$BASH_COMMAND>\"' DEBUG\n";

#[test]
fn debug_can_distinguish_empty_arithmetic_from_two_spaces() {
    // A change to the spelling alone can change the script's exit status.
    let trap = r#"trap 'echo "<$BASH_COMMAND>"; case "$BASH_COMMAND" in "(())") exit 41 ;; "((  ))") exit 42 ;; esac' DEBUG"#;
    for (body, status) in [
        ("", 41),
        (" ", 1),
        ("  ", 42),
        ("   ", 1),
        ("\t", 1),
        (" \t ", 1),
        ("0", 1),
        ("1+1", 0),
        (" 2 + 2  ", 0),
    ] {
        let command = format!("(({body}))");
        check(
            &format!("{trap}\n{command}"),
            &format!("<{command}>\n"),
            status,
        );
    }
}

#[test]
fn debug_wraps_each_arithmetic_for_section() {
    check(
        &format!("{DEBUG}for ((  i = 0; i<1; i++ )); do :; done"),
        "<((i = 0))>\n<((i<1))>\n<:>\n<((i++ ))>\n<((i<1))>\n",
        0,
    );
}

#[test]
fn debug_sees_omitted_sections_as_one_only_when_reached() {
    check(
        &format!("{DEBUG}for ((;;)); do break; done"),
        "<((1))>\n<((1))>\n<break>\n",
        0,
    );
    check(
        &format!("{DEBUG}for ((i=0; i<1;  )); do ((++i)); done"),
        "<((i=0))>\n<((i<1))>\n<((++i))>\n<((1))>\n<((i<1))>\n",
        0,
    );
}

#[test]
fn debug_shows_implicit_unary_tests_and_keeps_quoted_operands() {
    check(
        &format!("{DEBUG}x=a; [[ $x && ! y ]]"),
        "<x=a>\n<[[ -n $x && ! -n y ]]>\n",
        1,
    );
    check(
        &format!(r#"{DEBUG}x=a; [[ "&&" && ( -n "$x" || $x == b ) ]]"#),
        "<x=a>\n<[[ -n \"&&\" && ( -n \"$x\" || $x == b ) ]]>\n",
        0,
    );
}

#[test]
fn err_sees_the_same_arithmetic_spelling_without_changing_status() {
    check(
        "trap 'echo \"$?:$BASH_COMMAND\"' ERR\n((0)); ((  )); (())",
        "1:((0))\n1:((  ))\n1:(())\n",
        1,
    );
}

#[test]
fn extdebug_skips_only_the_two_space_command() {
    let trap = r#"shopt -s extdebug
trap '[[ "$BASH_COMMAND" != "((  ))" ]]' DEBUG"#;
    check(&format!("{trap}\n((  ))"), "", 0);
    check(&format!("{trap}\n(())"), "", 1);
}

#[test]
fn debug_preserves_trailing_tabs_in_arithmetic_for_sections() {
    check(
        &format!("{DEBUG}for ((\ti=\"0\"\t;\ti<1\t;\ti++\t)); do :; done"),
        "<((i=0\t))>\n<((i<1\t))>\n<:>\n<((i++\t))>\n<((i<1\t))>\n",
        0,
    );
}

#[test]
fn debug_distinguishes_bare_words_from_operators_by_position() {
    check(
        &format!("{DEBUG}[[ ! ! == && a == ! || ! -eq ]]"),
        "<[[ -n == && a == ! || ! -n -eq ]]>\n",
        1,
    );
}

#[test]
fn debug_renders_arithmetic_and_conditions_nested_in_substitutions() {
    check(
        &format!(
            r#"{DEBUG}echo "$( [[ x ]] && echo yes )"
echo "$( ((  )) || echo no )""#
        ),
        "<echo \"$([[ -n x ]] && echo yes)\">\nyes\n<echo \"$( ((  )) || echo no)\">\nno\n",
        0,
    );
}
