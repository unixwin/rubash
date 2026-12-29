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

#[test]
fn pipeline_leading_escape_preserves_comsub_memo_identity() {
    let temp = std::env::temp_dir().join(format!(
        "rubash_issue5176_hits_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    let hits = temp.join("hits");
    std::fs::create_dir_all(&temp).expect("mkdir temp");
    let script = format!(
        "\\e$(printf x >>'{}'; printf c)ho h | cat\n",
        hits.display()
    );
    let (stdout, stderr, status) = run_script(&script);
    let recorded = std::fs::read_to_string(&hits).unwrap_or_default();
    let _ = std::fs::remove_dir_all(&temp);
    assert_eq!(status, 0, "stderr: {stderr}");
    assert_eq!(stderr, "", "unexpected stderr: {stderr}");
    assert_eq!(stdout, "h\n");
    assert_eq!(recorded, "x", "command substitution ran more than once");
}

#[test]
fn pipeline_midword_backslash_fallback_preserves_quoted_backslash() {
    let (stdout, stderr, status) = run_script("e\\c'\\ho' h | cat\n");
    assert_eq!(status, 0, "stderr: {stderr}");
    assert_eq!(stdout, "");
    assert!(
        stderr.contains("ec\\ho: command not found"),
        "expected unresolved ec\\ho diagnostic, got: {stderr:?}"
    );
}

#[test]
fn pipeline_dequote_skips_substitution_body_backslashes() {
    let (stdout, stderr, status) = run_script("ec$(: '\\z')\\ho h\nec$(: '\\z')\\ho h | cat\n");
    assert_eq!(status, 0, "stderr: {stderr}");
    assert_eq!(stderr, "", "unexpected stderr: {stderr}");
    assert_eq!(stdout, "h\nh\n");
}

#[test]
fn pipeline_escaped_function_head_with_fd0_redirect_invokes_function() {
    let temp = std::env::temp_dir().join(format!(
        "rubash_issue5176_fn_fd0_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    ));
    let input_file = temp.join("in.txt");
    std::fs::create_dir_all(&temp).expect("mkdir temp");
    std::fs::write(&input_file, "from-file\n").expect("write input");
    let script = format!("f(){{ cat; }}; echo h | \\f 0<'{}'\n", input_file.display());
    let (stdout, stderr, status) = run_script(&script);
    let _ = std::fs::remove_dir_all(&temp);
    assert_eq!(status, 0, "stderr: {stderr}");
    assert_eq!(stderr, "", "unexpected stderr: {stderr}");
    assert_eq!(stdout, "from-file\n");
}

#[test]
fn pipeline_variable_value_backslash_stays_literal() {
    let (stdout, stderr, status) = run_script("x='ec\\ho'; \"$x\" h | cat\n");
    assert_eq!(status, 0, "stderr: {stderr}");
    assert_eq!(stdout, "");
    assert!(
        stderr.contains("ec\\ho: command not found"),
        "expected literal ec\\ho diagnostic, got: {stderr:?}"
    );
}
