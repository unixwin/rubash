//! Regression pins for rubash#5176: leading and mid-word backslash-escaped
//! command words inside pipeline elements must be dequoted like GNU bash
//! (`echo h | \cat`, `\echo h | cat`, `x=$(\builtin echo h | cat)`,
//! `printf 'b\na\n' | \sort`, `echo h | c\at`).

use std::process::Command;

fn run_script(script: &str) -> (String, String, i32) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .env_remove("BASH_ENV")
        .env("LC_ALL", "C")
        .output()
        .expect("spawn rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code().unwrap_or(-1),
    )
}

#[test]
fn pipeline_dequotes_leading_and_midword_backslash_command_words() {
    let script = concat!(
        "echo h | \\cat\n",
        "\\echo h | cat; echo \"rc=$?\"\n",
        "x=$(\\builtin echo h | cat); echo \"[$x]\"\n",
        "y=$(\\command echo h | cat); echo \"[$y]\"\n",
        "printf 'b\\na\\n' | \\sort\n",
        "echo h | c\\at\n",
        "ec\\ho h | c\\at\n",
    );
    let (stdout, stderr, status) = run_script(script);
    assert_eq!(status, 0, "stderr: {stderr}");
    assert_eq!(stderr, "", "unexpected stderr: {stderr}");
    assert_eq!(stdout, "h\nh\nrc=0\n[h]\n[h]\na\nb\nh\nh\n");
}
