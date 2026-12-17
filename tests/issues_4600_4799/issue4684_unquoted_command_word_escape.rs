//! rubash#4684: unquoted leading parse-time backslash escape in a command word
//! (`\exit`, `\command`, `\.`) must resolve as the builtin/function while
//! preserving alias-bypass semantics, quoted-backslash controls (`'\exit'`,
//! `"\ex"it`, `\\exit`), and the owner-ruled rubash#2919 Windows-path contract.

use std::io::Write;
use std::process::Command;

fn run_script(script: &str) -> (String, String, Option<i32>) {
    static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let mut path = std::env::temp_dir();
    path.push(format!("rubash4684_{}_{}.sh", std::process::id(), seq));
    {
        let mut f = std::fs::File::create(&path).expect("create probe script");
        f.write_all(script.as_bytes()).expect("write probe script");
    }
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg(&path)
        .env("LC_ALL", "C")
        .output()
        .expect("run rubash");
    let _ = std::fs::remove_file(&path);
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

#[test]
fn unquoted_leading_backslash_command_words_resolve_builtins() {
    let (stdout, stderr, code) = run_script("\\exit 5\necho AFTER\n");
    assert_eq!(code, Some(5), "stderr: {stderr}");
    assert_eq!(stdout, "");

    let (stdout, stderr, code) = run_script("\\command -v command\n");
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "command\n");

    let (stdout, _stderr, code) = run_script("\\command unalias x-nonalias 2>/dev/null\n");
    assert_eq!(code, Some(1));
    assert_eq!(stdout, "");

    let (stdout, stderr, code) = run_script("\\ex\"it\" 5\necho AFTER\n");
    assert_eq!(code, Some(5), "stderr: {stderr}");
    assert_eq!(stdout, "");

    let (stdout, stderr, code) = run_script("f() { \\local x=\"a b\"; echo \"[$x]\"; }\nf\n");
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "[a b]\n");
}

#[test]
fn unquoted_leading_backslash_still_bypasses_aliases() {
    let script = "\
shopt -s expand_aliases
f() { echo FN; }
alias f='echo ALIASED'
alias exit='echo ALIASED'
\\f
\\exit 7
echo AFTER
";
    let (stdout, stderr, code) = run_script(script);
    assert_eq!(code, Some(7), "stderr: {stderr}");
    assert_eq!(stdout, "FN\n");
}

#[test]
fn quoted_and_double_backslash_command_words_stay_literal() {
    for script in ["'\\exit' 5\n", "\"\\ex\"it 5\n", "\\\\exit 5\n"] {
        let (stdout, _stderr, code) = run_script(script);
        assert_eq!(code, Some(127), "script: {script:?}");
        assert_eq!(stdout, "", "script: {script:?}");
    }

    let (stdout, _stderr, code) = run_script("command -v '\\exit'\n");
    assert_eq!(code, Some(1));
    assert_eq!(stdout, "");
}
