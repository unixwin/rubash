//! `[[ ]]`: a shell metacharacter ends the right-hand word of `==`/`!=`/`=~`
//! even without a space before it.
//!
//! GNU bash 5.3.20 parse.y:5305 read_token_word ends a word at a shellbreak
//! character; under PST_REGEXP (parse.y:5443) only `(` groups and `|` stay in
//! the word. Expected bytes come from GNU bash 5.3.20 running the same files.

use std::process::Command;

fn run_script(name: &str, script: &str) -> (String, String, Option<i32>) {
    let dir = std::env::temp_dir().join(format!("rubash_cond_rhs_{}_{name}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create probe dir");
    std::fs::write(dir.join("s.sh"), script).expect("write probe");
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("./s.sh")
        .current_dir(&dir)
        .env("LC_ALL", "C")
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run rubash");
    let _ = std::fs::remove_dir_all(&dir);
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

#[test]
fn glued_logical_operator_ends_the_right_hand_word() {
    let script = r#"n=; v=1
[[ n = a&&"" = \< ]]; echo $?
[[ "" = a&&(nope) ]]; echo $?
[[ ab = [||n = "" ]]; echo $?
[[ a =~ ()&&$n ]]; echo $?
[[ "" = *()''||-v 1 ]]; echo $?
[[ a == a&&b ]]; echo $?
[[ a == b||a == a ]]; echo $?
[[ a != a||-n x ]]; echo $?
[[ abc == a*&&x == x ]]; echo $?
[[ a =~ b&&c ]]; echo $?
[[ b =~ a||b ]]; echo $?
[[ a =~ && b ]]; echo $?
[[ X && ! \( == '' ]]; echo $?
x=a; if [[ $x == a||$x == b ]]; then echo T; else echo F; fi
[[ a == @(a|b)&&c ]]; echo $?
set -x
[[ a == a&&b ]]
[[ q == z||q == q ]]
[[ "" =~ ()&&$n ]]
"#;
    let (stdout, stderr, code) = run_script("logical", script);
    assert_eq!(stdout, "1\n1\n1\n1\n0\n0\n0\n0\n0\n1\n0\n0\n0\nT\n0\n");
    assert_eq!(
        stderr,
        "+ [[ a == a ]]\n+ [[ -n b ]]\n+ [[ q == z ]]\n+ [[ q == q ]]\n\
         + [[ '' =~ () ]]\n+ [[ -n '' ]]\n"
    );
    assert_eq!(code, Some(1));
}

#[test]
fn glued_control_operators_are_reported_as_their_own_tokens() {
    let binary = |token: &str, near: &str, line: &str| {
        format!(
            "./s.sh: line 1: syntax error in conditional expression: unexpected token `{token}'\n\
             ./s.sh: line 1: syntax error near `{near}'\n./s.sh: line 1: `{line}'\n"
        )
    };
    let argument = |token: &str, near: &str, line: &str| {
        format!(
            "./s.sh: line 1: unexpected argument `{token}' to conditional binary operator\n\
             ./s.sh: line 1: syntax error near `{near}'\n./s.sh: line 1: `{line}'\n"
        )
    };
    for (name, line, expected) in [
        (
            "pipe",
            "[[ a == a|b ]]",
            binary("|", "|b", "[[ a == a|b ]]"),
        ),
        (
            "redir",
            "[[ a == a>b ]]",
            binary(">", "a>b", "[[ a == a>b ]]"),
        ),
        (
            "semi",
            "[[ a == a;b ]]",
            binary(";", ";b", "[[ a == a;b ]]"),
        ),
        ("amp", "[[ a == a&b ]]", binary("&", "&b", "[[ a == a&b ]]")),
        (
            "reamp",
            "[[ a =~ a&b ]]",
            binary("&", "&b", "[[ a =~ a&b ]]"),
        ),
        (
            "lead_pipe",
            "[[ a == |b ]]",
            argument("|", "|b", "[[ a == |b ]]"),
        ),
    ] {
        let (stdout, stderr, code) = run_script(name, &format!("{line}\n"));
        assert_eq!(
            (stdout.as_str(), stderr.as_str(), code),
            ("", expected.as_str(), Some(2))
        );
    }
}
