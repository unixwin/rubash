//! Unquoted `$1`..`$9` glued to other text was never field-split, and
//! quoted text glued to `${1}`..`${9}` was split: both raw-word predicates
//! behind the split decision listed only `0` of the positional digits.
//! GNU `param_expand()` (subst.c:10464) treats all ten digits in one arm,
//! and the result splits like any other unquoted expansion.
//!
//! UNVERIFIED-BY-CAPTAIN. Expectations captured from GNU Bash 5.3.20 with
//! script files.

use std::process::Command;

fn run_script(name: &str, script: &str) -> (i32, String, String) {
    let path = std::env::temp_dir().join(format!(
        "rubash_fuzz_positional_digit_split_regressions_{name}_{}.sh",
        std::process::id()
    ));
    std::fs::write(&path, script).expect("write case");
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg(&path)
        .env("LC_ALL", "C")
        .output()
        .expect("run rubash");
    let _ = std::fs::remove_file(&path);
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn positional_digit_glued_to_text_field_splits() {
    let script = r#"p(){ printf '<%s>' "$#" "$@"; echo; }
set -- p1 'p 2' '' x:y
p $3$2; p $2$3; p $2"x"; p $2x; p x$2; p $2$2; p x$2y$2; p $2""
p "$2"$2; p x=$2; p $2/$3; p {$2,x}
f(){ p $1$2; }; f 'a b' 'c d'
printf '%s|' $2"x" y$2; echo
"#;
    let expected = r#"<2><p><2>
<2><p><2>
<2><p><2x>
<2><p><2x>
<2><xp><2>
<3><p><2p><2>
<3><xp><2yp><2>
<2><p><2>
<2><p 2p><2>
<2><x=p><2>
<2><p><2/>
<3><p><2><x>
<3><a><bc><d>
p|2x|yp|2|
"#;
    assert_eq!(
        run_script("positional_digit_glued_to_text_field_splits", script),
        (0, expected.to_string(), String::new())
    );
}

#[test]
fn positional_digit_keeps_quoted_neighbour_whole() {
    let script = r#"p(){ printf '<%s>' "$#" "$@"; echo; }
set -- p1 'p 2' '' x:y
p $2"a b"; p ${2}"a b"; p "a b"$2; p "a b"${2}; p a\ b$2
IFS=:
p $4"a:b"; p ${4}"a:b"; p a:b$4; p a:b${4}
"#;
    let expected = r#"<2><p><2a b>
<2><p><2a b>
<2><a bp><2>
<2><a bp><2>
<2><a bp><2>
<2><x><ya:b>
<2><x><ya:b>
<2><a:bx><y>
<2><a:bx><y>
"#;
    assert_eq!(
        run_script("positional_digit_keeps_quoted_neighbour_whole", script),
        (0, expected.to_string(), String::new())
    );
}

#[test]
fn positional_digit_edge_whitespace_ends_the_field() {
    let script = r#"p(){ printf '<%s>' "$#" "$@"; echo; }
set -- ' a' 'b ' ' '
p x$1; p $2x; p $2$2; p $3$3; p x$3; p $3x
"#;
    let expected = r#"<2><x><a>
<2><b><x>
<2><b><b>
<0>
<1><x>
<1><x>
"#;
    assert_eq!(
        run_script("positional_digit_edge_whitespace_ends_the_field", script),
        (0, expected.to_string(), String::new())
    );
}

#[test]
fn positional_digit_contexts_that_do_not_split() {
    let script = r#"p(){ printf '<%s>' "$#" "$@"; echo; }
set -- p1 'p 2'
t=$2"x"; p "$t"; declare u=$2x; p "$u"; p "$2"x; p x"$2"y
[[ $2"x" == "p 2x" ]]; p $?
case $2"x" in "p 2x") p y;; esac
IFS=; p $2"x"
"#;
    let expected = r#"<1><p 2x>
<1><p 2x>
<1><p 2x>
<1><xp 2y>
<1><0>
<1><y>
<1><p 2x>
"#;
    assert_eq!(
        run_script("positional_digit_contexts_that_do_not_split", script),
        (0, expected.to_string(), String::new())
    );
}

#[test]
fn positional_digits_keep_quotes_after_bang_and_brace_expansion() {
    let script = r#"p(){ printf '<%s>' "$#" "$@"; echo; }
set -- p1 'p 2' ''
p !"a b"$3
p $1{'a',b}" x "
p !"a b"$2
p $2{'a',b}" x "
"#;
    let expected = "<1><!a b>\n<2><p1a x ><p1b x >\n<2><!a bp><2>\n<4><p><2a x ><p><2b x >\n";
    assert_eq!(
        run_script("bang_braces", script),
        (0, expected.to_string(), String::new())
    );
}
