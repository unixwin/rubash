//! rubash#4421: escaped and single-quoted backticks inside parameter
//! expansion pattern words (`${v#\`}`, `${v%\`}`, `${v%%\`}`,
//! `${v//\`/X}`, `${v/#\`/X}`, `${v//'`'/X}`) must decode DATA_BACKTICK
//! back to literal backtick before fnmatch, matching GNU bash.

use std::process::Command;

fn run_rubash_file(name: &str, script: &str) -> (i32, String, String) {
    let pid = std::process::id();
    let path = std::env::temp_dir().join(format!("rubash-issue4421-{pid}-{name}.sh"));
    std::fs::write(&path, script).expect("write script");
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg(&path)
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
fn issue4421_escaped_backtick_in_pattern_words_matches_literal() {
    let script = concat!(
        "z='p`q'
",
        "printf 'gsub=%s\n' "${z//\`/X}"
",
        "printf 'sgsub=%s\n' "${z//'`'/X}"
",
        "z='`pq'
",
        "printf 'trim_pre=%s\n' "${z#\`}"
",
        "printf 'anchor_pre=%s\n' "${z/#\`/X}"
",
        "z='x`'
",
        "printf 'trim_suf=%s\n' "${z%\`}"
",
        "z='x`y`'
",
        "printf 'trim_suf_greedy=%s\n' "${z%%\`*}"
",
    );
    let (code, stdout, stderr) = run_rubash_file("literal", script);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(
        stdout,
        "gsub=pXq
sgsub=pXq
trim_pre=pq
anchor_pre=Xpq
trim_suf=x
trim_suf_greedy=x
"
    );
}
