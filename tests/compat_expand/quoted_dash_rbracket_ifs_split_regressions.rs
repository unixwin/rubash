//! Regression tests for rubash#5590: a double-quoted `-` or `]` carries a
//! CTLESC mark from the lexer (`lexer/quotes.rs`, rubash#4126), so the raw-to-
//! cooked simulation in `mark_quoted_ifs_from_raw_checked` must include `]` and
//! `-` in the double-quoted CTLESC set; otherwise the simulation mismatches
//! `cooked` and bails out, leaving quoted spaces/IFS chars unprotected.

use std::process::Command;

fn rubash(script: &str) -> (String, String, i32) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code().unwrap_or(-1),
    )
}

#[test]
fn double_quoted_dash_and_rbracket_preserve_quoted_spaces_beside_expansion() {
    let script = r#"w=1
printf '<%s>' "a-b c"$w "a] b"$w "a b"$w; echo"#;
    let expected = "<a-b c1><a] b1><a b1>\n";
    assert_eq!(rubash(script), (expected.to_string(), String::new(), 0));
}

#[test]
fn double_quoted_dash_and_rbracket_preserve_custom_ifs_and_split_unquoted_tail() {
    let script = r#"w='x y'
printf '<%s>' "a-b c"$w "a] b"$w; echo
IFS='- '
w=1
printf '<%s>' "a-b c"$w "a] b"$w; echo
IFS='] '
printf '<%s>' "a]b c"$w; echo"#;
    let expected = "<a-b cx><y><a] bx><y>\n<a-b c1><a] b1>\n<a]b c1>\n";
    assert_eq!(rubash(script), (expected.to_string(), String::new(), 0));
}
