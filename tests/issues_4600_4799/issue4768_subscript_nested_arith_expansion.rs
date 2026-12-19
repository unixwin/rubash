//! Issue rubash#4768 regression: arithmetic expansion nested inside an array
//! subscript (`${words[$((${#words[@]}-1))]}` and sibling forms) must expand
//! nested parameter, command, and arithmetic substitutions inside `$((...))` /
//! `$[...]` before evaluating the arithmetic expression, matching GNU bash.

use std::io::Write;
use std::process::{Command, Stdio};

fn run_script(script: &str) -> (Option<i32>, String, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_remove("BASH_ENV")
        .env_remove("WINUXSH_ROOT")
        .spawn()
        .expect("spawn rubash");
    child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(script.as_bytes())
        .expect("write script");
    let output = child.wait_with_output().expect("wait for rubash");
    (
        output.status.code(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn issue4768_indexed_array_subscript_nested_arith_with_parameter_expansion() {
    let script = r#"
words=(zero one two three)
i=1
set -- x y z
echo "1:${words[$((${#words[@]}-1))]}"
echo "2:${words[$((i+1))]}"
echo "3:${words[$(($# - 1))]}"
echo "4:${words[$((${i}+1))]}"
echo "5:${words[$((${words[1]}+1))]}"
echo "6:${words[$(( $(echo 1) + 1 ))]}"
echo "7:${words[$(( $((1+1)) + 1 ))]}"
echo "8:${words[$[${#words[@]}-1]]}"
echo "9:${#words[$((${#words[@]}-1))]}"
echo "10:${words[$((1))+$((${#words[@]}-2))]}"
echo "11:${words[${#words[@]}-1]}"
"#;
    let (code, stdout, stderr) = run_script(script);
    assert_eq!(code, Some(0), "stdout={stdout:?} stderr={stderr:?}");
    assert_eq!(stderr, "", "unexpected stderr: {stderr:?}");
    assert_eq!(
        stdout,
        "1:three\n2:two\n3:two\n4:two\n5:one\n6:two\n7:three\n8:three\n9:5\n10:three\n11:three\n"
    );
}

#[test]
fn issue4768_assoc_and_double_quoted_subscript_nested_arith_expansion() {
    let script = r#"
words=(zero one two three)
declare -A map=([3]=mapped)
echo "q:\"${words[$((${#words[@]}-1))]}\""
echo "a:${map[$((${#words[@]}-1))]}"
echo "al:${#map[$((${#words[@]}-1))]}"
"#;
    let (code, stdout, stderr) = run_script(script);
    assert_eq!(code, Some(0), "stdout={stdout:?} stderr={stderr:?}");
    assert_eq!(stderr, "", "unexpected stderr: {stderr:?}");
    assert_eq!(stdout, "q:\"three\"\na:mapped\nal:6\n");
}
