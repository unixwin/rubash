//! `${param/%pat/rep}` with a literal pattern longer than the value
//! panicked debug builds: the suffix length was subtracted before the
//! match verdict was consulted. GNU `match_upattern()` (subst.c:5330,
//! MATCH_END arm) reports "no match" and the value is left unchanged.
//!
//! UNVERIFIED-BY-CAPTAIN. Expectations captured from GNU Bash 5.3.20
//! with script files.

use std::process::Command;

fn run_script(name: &str, script: &str) -> (i32, String, String) {
    let path = std::env::temp_dir().join(format!(
        "rubash_fuzz_suffix_{name}_{}.sh",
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
fn anchored_suffix_longer_than_value_is_no_match() {
    let script = r#"p(){ printf '<%s>' "$#" "$@"; echo; }
set -f; set -- p1 'p 2' '' x
e=; a=(one two)
p ${@/%a/b}
p "${@/%a/b}"
p "${e/%a/b}" "${1/%longer/b}" "${1/%1/Z}"
p "${a[@]/%three/X}"
"#;
    assert_eq!(
        run_script("case_sensitive", script),
        (
            0,
            "<4><p1><p><2><x>\n<4><p1><p 2><><x>\n<3><><p1><pZ>\n<2><one><two>\n".to_string(),
            String::new()
        )
    );
}

#[test]
fn anchored_suffix_longer_than_value_is_no_match_under_nocasematch() {
    let script = r#"shopt -s nocasematch
e=; v=p1
echo "<${e/%a/b}><${v/%LONGER/b}><${v/%P1/Z}>"
"#;
    assert_eq!(
        run_script("nocase", script),
        (0, "<><p1><Z>\n".to_string(), String::new())
    );
}
