//! trap.c run_debug_trap: under extdebug, status 2 inside a function or
//! sourced script forces a `return`. Expected output is GNU bash 5.3.20's.

use std::process::{Command, Output};

fn assert_output(output: Output, expected: &str, script: &str) {
    assert_eq!(output.status.code(), Some(0), "{script}\n{output:?}");
    assert!(output.stderr.is_empty(), "{script}\n{output:?}");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        expected,
        "{script}"
    );
}

fn check(script: &str, expected: &str) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .env("LC_ALL", "C")
        .env_remove("BASH_ENV")
        .output()
        .expect("run rubash");
    assert_output(output, expected, script);
}

const TRAP: &str = r#"shopt -s extdebug
trap 'case $BASH_COMMAND in "echo stop") (exit 2);; esac' DEBUG
"#;

#[test]
fn status_two_returns_from_the_function() {
    check(
        &format!("{TRAP}f() {{ echo 1; echo stop; echo 2; }}; f; echo after $?"),
        "1\nafter 2\n",
    );
    check(
        &format!(
            "{TRAP}h() {{ for i in 1 2; do echo h$i; echo stop; done; echo no; }}; h; echo h=$?"
        ),
        "h1\nh=2\n",
    );
    check(
        &format!("{TRAP}g() {{ if echo stop; then echo no; fi; echo no2; }}; g; echo g=$?"),
        "g=2\n",
    );
}

#[test]
fn status_two_at_top_level_only_skips_the_command() {
    check(&format!("{TRAP}echo stop; echo top=$?"), "top=0\n");
}

fn check_source(tag: &str, script: &str, inner: &str, expected: &str) {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("debug-return-{tag}-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("inner"), inner).unwrap();
    std::fs::write(dir.join("driver"), script).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .current_dir(&dir)
        .arg("driver")
        .env("LC_ALL", "C")
        .env_remove("BASH_ENV")
        .output()
        .expect("run rubash");
    std::fs::remove_dir_all(dir).unwrap();
    assert_output(output, expected, script);
}

#[test]
fn status_two_returns_from_the_sourced_body() {
    check_source(
        "body",
        &format!(
            r#"{TRAP}set -- caller two
source ./inner temporary
echo "after $? $# $*"
"#
        ),
        "echo before \"$1\"\necho stop\necho unreachable\n",
        "before temporary\nafter 2 2 caller two\n",
    );
}

const ONE_SHOT: &str = r#"set -- caller two
shopt -s extdebug
trap 'case $armed in yes) armed=no; (exit 2);; esac' DEBUG
trap 'echo "ret $# $*"' RETURN
"#;

// Only the first echo in RETURN is skipped. The file's own return
// target has already expired, so the second echo must still run.
#[test]
fn top_level_source_completion_keeps_the_caller_arguments() {
    for builtin in ["source", "."] {
        let script = format!(
            r#"set -- 'outer a' '' end
shopt -s extdebug
trap 'case $armed in yes) armed=no; (exit 2);; esac' DEBUG
trap 'armed=yes; echo skipped; echo kept' RETURN
{builtin} ./inner temp
printf 'after %s %s <%s> <%s> <%s>\n' "$?" "$#" "$1" "$2" "$3"
"#
        );
        check_source(
            "eof",
            &script,
            "echo \"in $# $1\"\n",
            "in 1 temp\nkept\nafter 0 3 <outer a> <> <end>\n",
        );
        check_source(
            "return",
            &script,
            "return 7\n",
            "kept\nafter 7 3 <outer a> <> <end>\n",
        );
    }
}

#[test]
fn completing_an_inner_source_can_still_return_from_the_outer_file() {
    check_source(
        "nested",
        &format!("{ONE_SHOT}source ./inner\necho \"after $? $# $*\"\n"),
        r#"if [[ $1 == caller ]]; then
    . ./inner temp
    echo unreachable
else
    armed=yes
fi
"#,
        "ret 2 caller two\nafter 2 2 caller two\n",
    );
}

#[test]
fn returning_to_a_function_fires_its_trap_before_argument_cleanup() {
    check_source(
        "function",
        &format!("{ONE_SHOT}f() {{ . ./inner temp; echo unreachable; }}\nf arg\necho \"after $? $# $*\"\n"),
        "armed=yes\n",
        "ret 1 temp\nafter 2 2 caller two\n",
    );
}
