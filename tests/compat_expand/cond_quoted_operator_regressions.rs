//! `[[ ]]`: a quoted or escaped `(`, `)`, `&&`, `||`, `!` or `]]` is an
//! operand, never structure.
//!
//! GNU bash 5.3.20 parse.y:5080 cond_term tests the token type for `(`, `)`
//! and the logical operators, so a quoted word cannot be one. Expected bytes
//! come from GNU bash 5.3.20 running the same files.

use std::process::Command;

fn run_script(name: &str, script: &str) -> (String, String, Option<i32>) {
    let dir = std::env::temp_dir().join(format!("rubash_cond_qop_{}_{name}", std::process::id()));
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
fn quoted_operator_spellings_are_operands() {
    let script = r#"[[ x && (\( != z) ]]; echo $?
[[ \( =~ ^a() ]]; echo $?
[[ "(" == ")" ]]; echo $?
[[ "&&" == x ]]; echo $?
[[ x == "&&" || y == y ]]; echo $?
[[ "!" == "!" ]]; echo $?
[[ \! == x ]]; echo $?
[[ \( ]]; echo $?
[[ x && \) ]]; echo $?
[[ ( "(" == "(" ) && ")" == ")" ]]; echo $?
[[ ! ( "||" == '||' ) ]]; echo $?
[[ x == \|\| || z ]]; echo $?
[[ -n \( ]]; echo $?
[[ ( -n ")" ) ]]; echo $?
[[ a != "!" && b ]]; echo $?
a='('; [[ $a == \( && x ]]; echo $?
[[ \) < \( ]]; echo $?
[[ '!' ]]; echo $?
[[ '!' == x ]]; echo $?
[[ ! '!' == x ]]; echo $?
[[ "]]" == "]]" && a ]]; echo $?
[[ a && "]]" ]]; echo $?
unset u; a=('(' ')')
[[ x == ${u:-\(} && y ]]; echo $?
[[ \( == ${u:-\(} && ")" != ${?} ]]; echo $?
[[ x == ${u:-(} && y ]]; echo $?
[[ x == ${u:-)} || y ]]; echo $?
[[ '(' == ${a[0]} && ${u:-(} ]]; echo $?
[[ \) == ${u-\)} && y ]]; echo $?
[[ x == a\(b && y ]]; echo $?
set -- '(' ')' '&&' '||' '!'; a=("$@")
[[ $1 == \( && $2 == \) && "$3" == "&&" && ${a[3]} == "||" && "$5" == "!" ]]; echo $?
IFS=:
[[ "$*" == "(:):&&:||:!" && "$#" == 5 && $- != "&&" ]]; echo $?
unset IFS
set -x
[[ x && (\( != z) ]]
[[ "&&" || ")" ]]
"#;
    let (stdout, stderr, code) = run_script("operands", script);
    assert_eq!(
        stdout,
        "0\n1\n1\n1\n0\n0\n1\n0\n0\n0\n1\n0\n0\n0\n0\n0\n1\n0\n1\n0\n0\n0\n1\n0\n1\n0\n0\n0\n1\n0\n0\n"
    );
    assert_eq!(stderr, "+ [[ -n x ]]\n+ [[ ( != z ]]\n+ [[ -n && ]]\n");
    assert_eq!(code, Some(0));
}
