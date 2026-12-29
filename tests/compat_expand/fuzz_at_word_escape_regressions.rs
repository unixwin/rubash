//! A backslash escape anywhere in the word made the word-list scanner decline,
//! so `"$@"\:` joined every positional into one field. An escaped character is
//! quoted data (GNU `expand_word_internal()`, subst.c:11614) and leaves `"$@"`
//! a word list. Double-quoted neighbours follow double-quote rules, so their
//! backslashes and single quotes are data too.
//!
//! UNVERIFIED-BY-CAPTAIN. Expectations captured from GNU Bash 5.3.20 with
//! script files.

use std::process::Command;

fn run_script(name: &str, script: &str) -> (i32, String, String) {
    let path = std::env::temp_dir().join(format!(
        "rubash_fuzz_at_word_escape_regressions_{name}_{}.sh",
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
fn escaped_character_beside_quoted_at_keeps_the_word_list() {
    let script = r#"p(){ printf '<%s>' "$#" "$@"; echo; }
v='a b'; set -- p1 'p 2' '' x:y
p "$@"\:; p \:"$@"; p "$@"\ x; p "$@"\$v; p "$@"\*; p "$@"\'
p "$@"\\; p "$@"\:"$@"; p "$@"\:$v; p "$@"$v\:; p "${@:2}"\:
a=(one 'two 3'); p "${a[@]}"\:; p $@\:; for i in "$@"\:; do p "$i"; done
"#;
    let expected = r#"<4><p1><p 2><><x:y:>
<4><:p1><p 2><><x:y>
<4><p1><p 2><><x:y x>
<4><p1><p 2><><x:y$v>
<4><p1><p 2><><x:y*>
<4><p1><p 2><><x:y'>
<4><p1><p 2><><x:y\>
<7><p1><p 2><><x:y:p1><p 2><><x:y>
<5><p1><p 2><><x:y:a><b>
<5><p1><p 2><><x:ya><b:>
<3><p 2><><x:y:>
<2><one><two 3:>
<4><p1><p><2><x:y:>
<1><p1>
<1><p 2>
<1><>
<1><x:y:>
"#;
    assert_eq!(
        run_script(
            "escaped_character_beside_quoted_at_keeps_the_word_list",
            script
        ),
        (0, expected.to_string(), String::new())
    );
}

#[test]
fn escapes_with_ifs_and_empty_lists() {
    let script = r#"p(){ printf '<%s>' "$#" "$@"; echo; }
set -- p1 'p 2' '' x:y
IFS=:; p "$@"\:; p "$@"\:x
unset IFS; set --; p "$@"\:; p \:"$@"
set -- ''; p "$@"\:
"#;
    let expected = r#"<4><p1><p 2><><x:y:>
<4><p1><p 2><><x:y:x>
<1><:>
<1><:>
<1><:>
"#;
    assert_eq!(
        run_script("escapes_with_ifs_and_empty_lists", script),
        (0, expected.to_string(), String::new())
    );
}

#[test]
fn double_quoted_neighbours_follow_double_quote_rules() {
    let script = r#"p(){ printf '<%s>' "$#" "$@"; echo; }
v='a b'; set -- p1 'p 2'
p "$@""a\$b"; p "$@""a\\b"; p "$@""a\b"; p "a\$b""$@"; p "$@"$"a\$b"
p "$@""it's"; p "$@""'x' $v"; p "'x'""$@"
"#;
    let expected = r#"<2><p1><p 2a$b>
<2><p1><p 2a\b>
<2><p1><p 2a\b>
<2><a$bp1><p 2>
<2><p1><p 2a$b>
<2><p1><p 2it's>
<2><p1><p 2'x' a b>
<2><'x'p1><p 2>
"#;
    assert_eq!(
        run_script("double_quoted_neighbours_follow_double_quote_rules", script),
        (0, expected.to_string(), String::new())
    );
}
