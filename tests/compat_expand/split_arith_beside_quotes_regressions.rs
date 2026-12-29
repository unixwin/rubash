//! Only a word that is exactly one `$((...))` is left verbatim at the word
//! level. Text beside it is ordinary word text: its quotes are removed and
//! protect their contents from field splitting (GNU subst.c:11229
//! expand_word_internal). Expected output is GNU Bash 5.3.20's.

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
fn quoted_text_after_a_leading_arithmetic_expansion_is_not_split() {
    let script = r#"p(){ printf '<%s>' "$#" "$@"; echo; }
n=' x  y '; set -- 'a b'
p $((1+1))"$n"
p $((1+1))'q r'
p $((1+1))"$(echo 'a b')"
p $((1+1))"$1"
p $((1+1))"$n"$((2))
p $((1+1))\ a
p $((1+1))$'a b'
p $((1+1))"$@""#;
    let expected = "<1><2 x  y >\n<1><2q r>\n<1><2a b>\n<1><2a b>\n<1><2 x  y 2>\n<1><2 a>\n<1><2a b>\n<1><2a b>\n";
    assert_eq!(rubash(script), (expected.to_string(), String::new()));
}

#[test]
fn the_rule_holds_in_assignments_lists_case_and_custom_ifs() {
    let script = r#"p(){ printf '<%s>' "$#" "$@"; echo; }
n=' x  y '
x=$((1+1))"$n"; p "$x"
t=($((1))"$n"); p "${t[@]}"
for i in $((1))"$n"; do p "$i"; done
case $((1))"$n" in "1$n") echo m;; *) echo no;; esac
p $((1))${u:-"a b"} $[1+1]"$n"
IFS=:; v=a:b; p $((1))"$v"; p $((1)):"$v"$v"#;
    let expected = "<1><2 x  y >\n<1><1 x  y >\n<1><1 x  y >\nm\n<2><1a b><2 x  y >\n<1><1a:b>\n<2><1:a:ba><b>\n";
    assert_eq!(rubash(script), (expected.to_string(), String::new()));
}
