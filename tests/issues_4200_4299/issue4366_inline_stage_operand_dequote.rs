// rubash#4366: the inline pipeline stage arms (tr, grep, cat, trap) read
// their operands through `expand_word`, which leaves the CTLESC quoting
// marks in place — `echo abc-def | tr "a-z" "A-Z"` printed `AZZ-ZZZ`.
//
// GNU removes them before any command sees argv: expand_word_list_internal
// (subst.c:13219) ends in dequote_list (subst.c:13267 -> dequote_word 4866).
// Expected bytes are from WSL GNU Bash 5.3.20.

use std::process::Command;

fn assert_stdout(script: &str, expected: &str) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .output()
        .expect("spawn rubash");
    assert_eq!(
        (
            String::from_utf8_lossy(&output.stdout).as_ref(),
            String::from_utf8_lossy(&output.stderr).as_ref(),
            output.status.code()
        ),
        (expected, "", Some(0)),
        "script: {script}"
    );
}

#[test]
fn tr_quoted_sets_carry_no_quoting_marks() {
    assert_stdout(r#"echo abc-def | tr "a-z" "A-Z""#, "ABC-DEF\n");
    assert_stdout(r#"echo 'a b' | tr " " "-""#, "a-b\n");
    assert_stdout(r#"echo 'a-b' | tr "-" " ""#, "a b\n");
    assert_stdout(r#"echo 'a*b' | tr "*" x"#, "axb\n");
    assert_stdout(r#"echo 'a b' | tr \  _"#, "a_b\n");
    assert_stdout(r#"v=a-z; echo abc | tr "$v" "A-Z""#, "ABC\n");
    assert_stdout(r#"printf 'a\nb\n' | tr $'\n' ' '"#, "a b ");
    assert_stdout(r#"echo abc-def | tr "a-z" "A-Z" | cat"#, "ABC-DEF\n");
}

#[test]
fn grep_quoted_pattern_carries_no_quoting_marks() {
    assert_stdout(r#"printf 'a-b\nab\n' | grep "a-b""#, "a-b\n");
    assert_stdout(r#"printf 'a b\nab\n' | grep a\ b"#, "a b\n");
    assert_stdout(r#"printf 'a-b\nab\n' | grep -- "-b""#, "a-b\n");
}

#[test]
fn cat_reads_quoted_and_expanded_options_as_options() {
    assert_stdout(r#"printf 'x\n' | cat "-n""#, "     1\tx\n");
    assert_stdout(r#"v=-n; printf 'x\n' | cat $v"#, "     1\tx\n");
    assert_stdout(r#"printf 'y\n' | cat "-""#, "y\n");
}

#[test]
fn trap_quoted_option_is_an_option() {
    assert_stdout(r#"trap "-p" | cat"#, "");
}
