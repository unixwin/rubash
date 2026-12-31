//! Regression tests for rubash#5591: the output of a quoted command
//! substitution (or quoted parameter) beside an unquoted glob must have its
//! glob metacharacters treated as literals (GNU subst.c:4773 `quote_string`),
//! both in simple commands and in `for` word lists.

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
fn quoted_comsub_glob_chars_stay_literal_beside_unquoted_glob() {
    let script = r#"d=$(mktemp -d)
cd "$d"
touch x
echo "$(echo '*')"*
for i in "$(echo '*')"*; do echo "$i"; done
echo "$(echo '?')"*
for i in "$(echo '?')"*; do echo "$i"; done
echo "$(echo '[a-z]')"*
for i in "$(echo '[a-z]')"*; do echo "$i"; done
v='*'
for i in "$v"*; do echo "$i"; done
rm -rf "$d""#;
    let expected = "**\n**\n?*\n?*\n[a-z]*\n[a-z]*\n**\n";
    assert_eq!(rubash(script), (expected.to_string(), String::new(), 0));
}

#[test]
fn quoted_comsub_in_for_list_with_spaces_and_empty_output_has_no_marker_leaks() {
    let script = r#"d=$(mktemp -d)
cd "$d"
touch a b
for i in "$(echo 'a b')"*; do printf '<%s>\n' "$i"; done
for i in "$(echo '')"*; do printf '<%s>\n' "$i"; done
rm -rf "$d""#;
    let expected = "<a b*>\n<a>\n<b>\n";
    assert_eq!(rubash(script), (expected.to_string(), String::new(), 0));
}
