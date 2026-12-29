//! A glob word whose directory part ends in `/` (`*//`) adds no second slash
//! to the matches. Expected output recorded from GNU bash 5.3.20 (glob.c
//! glob_dir_to_array adds `/` only when the directory lacks one).

use std::process::Command;

#[test]
fn trailing_double_slash_globs_yield_one_slash() {
    let dir = std::env::temp_dir().join(format!("rubash-glob-slash-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("d/e")).expect("scratch tree");
    std::fs::create_dir_all(dir.join("d2")).expect("scratch tree");
    std::fs::write(
        dir.join("s.sh"),
        r#"p(){ printf '<%s>' "$#" "$@"; echo; }
p *//
y=*//; p $y
p d*/ d*// d/*//
shopt -s globstar
p **//
"#,
    )
    .expect("script");
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("s.sh")
        .current_dir(&dir)
        .env("LC_ALL", "C")
        .output()
        .expect("run rubash");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "<2><d/><d2/>\n<2><d/><d2/>\n<5><d/><d2/><d/><d2/><d/e/>\n<3><d/><d/e/><d2/>\n"
    );
}
