//! `[[ x == "pat" ]]`: the right-hand word is expanded once, and `set -x`
//! prints it with its quoted pattern characters backslashed.
//!
//! GNU bash 5.3.20 execute_cmd.c:4040-4075 expands each operand once
//! (cond_expand_word mode 1) and traces that result, which
//! pathexp.c:212 quote_string_for_globbing has backslashed for the
//! characters of pathexp.c:164 glob_char_p. Expected bytes come from GNU
//! bash 5.3.20 running the same files.

use std::process::Command;

fn run_script(name: &str, script: &str) -> (String, String, Option<i32>) {
    let dir = std::env::temp_dir().join(format!("rubash_cond_xt_{}_{name}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create probe dir");
    std::fs::write(dir.join("s.sh"), script).expect("write probe");
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("./s.sh")
        .current_dir(&dir)
        .env("LC_ALL", "C.UTF-8")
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
fn xtrace_backslashes_the_quoted_pattern_characters() {
    let script = r##"v="*?"; e='\a'
set -x
[[ "" = "*" ]]
[[ x != "a*b?[c]" ]]
[[ x == \a\*\ b ]]
[[ x == "a b.c-d=e:f!g^h%i#j(k)|l+(m@(" ]]
[[ x == "$v" ]]
[[ x == $v ]]
[[ x == "é*" ]]
[[ x == "*" && y == "?" ]]
[[ x == $e"*" ]]
[[ x == ~"*" ]]
[[ x == "$@"\\ ]]
[[ x == ~"" ]]
"##;
    let (stdout, stderr, _) = run_script("trace", script);
    assert_eq!(stdout, "");
    assert_eq!(
        stderr,
        r##"+ [[ '' = \* ]]
+ [[ x != a\*b\?\[c\] ]]
+ [[ x == a\* b ]]
+ [[ x == a b\.c\-d\=e\:f\!g\^h\%i\#j\(k\)\|l+\(m@\( ]]
+ [[ x == \*\? ]]
+ [[ x == *? ]]
+ [[ x == é\* ]]
+ [[ x == \* ]]
+ [[ x == \a\* ]]
+ [[ x == ~\* ]]
+ [[ x == \\ ]]
+ [[ x == ~ ]]
"##
    );
}

#[test]
fn a_quoted_right_hand_word_is_expanded_once() {
    let script = r##"i=0
[[ 1 == "$((i++))" ]]; echo $? $i
[[ 2 != "$((i++))" ]]; echo $? $i
[[ -n x && 9 == $((i++))\* ]]; echo $? $i
f() { echo ran >&2; echo a; }
[[ a == "$(f)" ]]; echo $?
[[ a == $(f)\* ]]; echo $?
[[ $HOME"*" == ~"*" ]]; echo $?
"##;
    let (stdout, stderr, code) = run_script("once", script);
    assert_eq!(stdout, "1 1\n0 2\n1 3\n0\n1\n1\n");
    assert_eq!(stderr, "ran\nran\n");
    assert_eq!(code, Some(0));
}
