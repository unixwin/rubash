//! GNU sets W_ASSIGNMENT from general.c:480 assignment() applied to the RAW
//! token (parse.y:5786): a quote in the name, on a bracket or on the operator,
//! or a word that only an expansion shapes like `name[sub]=value`, is a
//! command name. Expected output is GNU Bash 5.3.20's.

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
fn quoted_element_shaped_word_is_a_command() {
    let script = r#"t=()
"t[0]=x"; echo $?
't[1]=x'; echo $?
"t"[2]=x; echo $?
t[3]"="x; echo $?
t"["4]=x; echo $?
t\[5]=x; echo $?
t[6]\=x; echo $?
t[7]+"="x; echo $?
A=1 "t[8]=x"; echo $?
! "t[9]=x"; echo $?
echo "${#t[@]}""#;
    let (stdout, stderr) = rubash(script);
    assert_eq!(
        stdout,
        "127\n127\n127\n127\n127\n127\n127\n127\n127\n0\n0\n"
    );
    assert_eq!(stderr.matches(": command not found").count(), 10);
}

#[test]
fn expanded_element_shaped_word_is_a_command() {
    let script = r#"t=(); c='t[9]=v'; e=
$c; echo $?
"$c"; echo $?
$c arg; echo $?
$e t[0]=x; echo $?
$e"t[1]=x"; echo $?
$(echo 't[2]=v'); echo $?
echo "${#t[@]}""#;
    let (stdout, stderr) = rubash(script);
    assert_eq!(stdout, "127\n127\n127\n127\n127\n127\n0\n");
    assert_eq!(stderr.matches(": command not found").count(), 6);
}

#[test]
fn quoting_inside_the_subscript_or_value_still_assigns() {
    let script = r#"declare -A h; v=k
t[0]=x"y"; t["1"]=a; t[$v]=b; t["$v"]+=c; h["a b"]=d; h["]"]=e
t\
[2]=z
echo "${t[0]}|${t[1]}|${t[2]}|${h[a b]}|${h["]"]}""#;
    assert_eq!(rubash(script), ("bc|a|z|d|e\n".to_string(), String::new()));
}
