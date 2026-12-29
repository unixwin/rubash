//! rubash#4857: two pre-existing `parameter_replace` literal-tail prune defects:
//! 1. With `shopt -s nocasematch`, the case-sensitive `pattern_literal_tail_ends`
//!    prune skipped valid case-folded matches such as `${v/*bar/X}` on `hello_BAR`.
//! 2. Advancing `search += found + 1` by 1 byte instead of 1 UTF-8 character
//!    panicked on multibyte literal tails such as `${v/*é/X}` on `aééb`.

use std::process::Command;

fn run_rubash(locale: &str, script: &str) -> (String, String, Option<i32>) {
    let out = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .env("LC_ALL", locale)
        .args(["-c", script])
        .output()
        .expect("rubash binary runs");
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        out.status.code(),
    )
}

#[test]
fn patsub_nocasematch_wildcard_literal_tail_matches_case_insensitively() {
    let script = r#"
shopt -s nocasematch
v="hello_BAR"
printf 'single=%s\n' "${v/*bar/X}"
printf 'global=%s\n' "${v//*bar/X}"
v="foo_BAZ_bar"
printf 'longest=%s\n' "${v/*BAR/Y}"
v="aÉÉb"
printf 'utf8_nocase=%s\n' "${v/*é/Z}"
"#;
    let (stdout, stderr, code) = run_rubash("C.UTF-8", script);
    assert_eq!(code, Some(0), "stderr={stderr:?}");
    assert_eq!(stderr, "");
    assert_eq!(stdout, "single=X\nglobal=X\nlongest=Y\nutf8_nocase=Zb\n");
}

#[test]
fn patsub_multibyte_literal_tail_advances_by_char_without_panic() {
    let script = r#"
v="aééb"
printf 'single=%s\n' "${v/*é/X}"
v="éé"
printf 'global=%s\n' "${v//*é/X}"
v="αβαβγ"
printf 'overlap=%s\n' "${v/*αβ/Z}"
v="😀😀x"
printf 'emoji=%s\n' "${v/*😀/W}"
"#;
    let (stdout, stderr, code) = run_rubash("C.UTF-8", script);
    assert_eq!(code, Some(0), "stderr={stderr:?}");
    assert_eq!(stderr, "");
    assert_eq!(stdout, "single=Xb\nglobal=X\noverlap=Zγ\nemoji=Wx\n");
}
