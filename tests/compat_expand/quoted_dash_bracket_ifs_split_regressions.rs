//! Regression tests for rubash#5590: a double-quoted `-` or `]` must not
//! desync `mark_quoted_ifs_from_raw_checked` against the lexer's CTLESC set
//! (rubash#4126) and cause quoted spaces or custom IFS delimiters in the same
//! word to split when adjacent to an unquoted expansion.

use std::process::Command;

fn rubash(script: &str) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .output()
        .expect("run rubash");
    assert!(
        output.status.success(),
        "rubash failed: stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn double_quoted_dash_or_rbracket_keeps_quoted_spaces_intact() {
    assert_eq!(
        rubash(r#"w=1; printf '<%s>' "a-b c"$w "a] b"$w "a b"$w; echo"#),
        "<a-b c1><a] b1><a b1>\n"
    );
}

#[test]
fn double_quoted_dash_or_rbracket_keeps_custom_ifs_and_splits_unquoted_tail() {
    assert_eq!(
        rubash(r#"IFS=:; w="x:y"; printf '<%s>' "a-b:c"$w "a]:b"$w; echo"#),
        "<a-b:cx><y><a]:bx><y>\n"
    );
}

#[test]
fn double_quoted_dash_as_ifs_delimiter_stays_protected() {
    assert_eq!(
        rubash(r#"IFS=-; w="x-y"; printf '<%s>' "a-b"$w; echo"#),
        "<a-bx><y>\n"
    );
}
