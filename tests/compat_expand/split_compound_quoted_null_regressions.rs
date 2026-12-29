//! `$v""` / `""$v` in a compound array assignment: the quoted null beside an
//! unquoted parameter still makes a field (subst.c expand_word_internal adds
//! CTLNUL, list_string keeps it). Expected output is GNU Bash 5.3.20's.

use std::process::Command;

fn rubash(script: &str) -> (String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn empty_parameter_beside_quotes_keeps_one_field() {
    let script = r#"e=; set --
t=($e""); declare -p t
t=(""$e); declare -p t
t=(${e}""); declare -p t
t=($3""); declare -p t
t=(""${1}); declare -p t
t=($e"" x); declare -p t"#;
    let expected = r#"declare -a t=([0]="")
declare -a t=([0]="")
declare -a t=([0]="")
declare -a t=([0]="")
declare -a t=([0]="")
declare -a t=([0]="" [1]="x")
"#;
    assert_eq!(rubash(script), (expected.to_string(), String::new()));
}

#[test]
fn delimiter_between_value_and_quoted_null_adds_a_field() {
    let script = r#"v='a '; w=' a'; s=' '; c='a:'; d=':'
t=($v""); declare -p t
t=(""$w); declare -p t
t=(""$s""); declare -p t
t=($w""); declare -p t
IFS=:; t=($c""); declare -p t
t=($d""); declare -p t
IFS=; t=($s""); declare -p t"#;
    let expected = r#"declare -a t=([0]="a" [1]="")
declare -a t=([0]="" [1]="a")
declare -a t=([0]="" [1]="")
declare -a t=([0]="a")
declare -a t=([0]="a" [1]="")
declare -a t=([0]="" [1]="")
declare -a t=([0]=" ")
"#;
    assert_eq!(rubash(script), (expected.to_string(), String::new()));
}

#[test]
fn mixed_delimiters_and_positional_suffixes_beside_nulls() {
    let script = r#"set -- one 2 3 4 5 6 7 8 9 ten
IFS=': '; v=' :a: '
t=(""$v ""${v}"" $10"" ${10}"" ""$11); declare -p t"#;
    let expected = r#"declare -a t=([0]="" [1]="a" [2]="" [3]="a" [4]="" [5]="one0" [6]="ten" [7]="one1")
"#;
    assert_eq!(rubash(script), (expected.to_string(), String::new()));
}
