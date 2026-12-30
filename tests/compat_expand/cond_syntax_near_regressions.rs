//! `[[ ]]` syntax errors: `syntax error near` names the break character
//! the reader stopped on.
//!
//! GNU bash 5.3.20 parse.y:6772-6808 error_token_from_text is anchored at the
//! reader index; a glued `;`, `|` or `&` is reported alone, and a bare `&&`
//! is cut after one character. Expected bytes come from GNU bash 5.3.20
//! running the same files.

use std::process::Command;

fn run_script(name: &str, script: &str) -> (String, String, Option<i32>) {
    let dir = std::env::temp_dir().join(format!("rubash_cond_near_{}_{name}", std::process::id()));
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
fn a_word_before_a_glued_operator_is_reported_by_its_break_character() {
    for (name, operator) in [("or", "|"), ("and", "&")] {
        let line = format!("[[ a b{operator}{operator}c ]]");
        let (stdout, stderr, code) = run_script(&format!("term_{name}"), &format!("{line}\n"));
        assert_eq!(stdout, "");
        assert_eq!(
            stderr,
            format!(
                "./s.sh: line 1: unexpected token `b', conditional binary operator expected\n\
                 ./s.sh: line 1: syntax error near `{operator}'\n./s.sh: line 1: `{line}'\n"
            )
        );
        assert_eq!(code, Some(2));
    }
}

#[test]
fn a_leading_logical_operator_is_reported_with_one_following_character() {
    let line = "[[ a == &&b ]]";
    let (stdout, stderr, code) = run_script("lead_and", &format!("{line}\n"));
    assert_eq!(stdout, "");
    assert_eq!(
        stderr,
        format!(
            "./s.sh: line 1: unexpected argument `&&' to conditional binary operator\n\
             ./s.sh: line 1: syntax error near `&b'\n./s.sh: line 1: `{line}'\n"
        )
    );
    assert_eq!(code, Some(2));
}
