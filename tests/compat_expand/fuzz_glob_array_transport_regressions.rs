//! Pathname expansion of compound-array element words that hold an expansion
//! (`t=($dir/*.c)`) under nullglob and failglob. Expected output recorded from
//! GNU bash 5.3.20 (arrayfunc.c:574 expand_compound_array_assignment expands
//! each word once; pathexp.c / subst.c:13219 glob the expanded word).

use std::process::Command;

fn rubash(name: &str, script: &str) -> (String, String) {
    let dir = std::env::temp_dir().join(format!("rubash-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("d")).expect("scratch tree");
    for file in ["d/a.c", "d/b.c"] {
        std::fs::write(dir.join(file), "").expect("scratch file");
    }
    std::fs::write(dir.join("s.sh"), script).expect("script");
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("s.sh")
        .current_dir(&dir)
        .env("LC_ALL", "C")
        .output()
        .expect("run rubash");
    let _ = std::fs::remove_dir_all(&dir);
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn nullglob_keeps_matches_of_expanded_array_words() {
    let (stdout, stderr) = rubash(
        "glob-array-nullglob",
        r#"p(){ printf '<%s>' "$#" "$@"; echo; }
shopt -s nullglob
x=d; t=($x/*.c); p "${t[@]}"
t=(${x}/*.c z $x/*.none); p "${t[@]}"
t=(k); t+=($x/*.c); p "${t[@]}"
t=($(echo d)/*.c); p "${t[@]}"
"#,
    );
    assert_eq!(stderr, "");
    assert_eq!(
        stdout,
        "<2><d/a.c><d/b.c>\n<3><d/a.c><d/b.c><z>\n<3><k><d/a.c><d/b.c>\n<2><d/a.c><d/b.c>\n"
    );
}

#[test]
fn failglob_matches_and_reports_the_expanded_pattern() {
    let (stdout, stderr) = rubash(
        "glob-array-failglob",
        r#"p(){ printf '<%s>' "$#" "$@"; echo; }
shopt -s failglob
x=d
t=($x/*.c); p "${t[@]}"
t=($x/*.none); echo no
p after "${t[@]}"
"#,
    );
    assert_eq!(stderr, "s.sh: line 5: no match: d/*.none\n");
    assert_eq!(stdout, "<2><d/a.c><d/b.c>\n<3><after><d/a.c><d/b.c>\n");
}
