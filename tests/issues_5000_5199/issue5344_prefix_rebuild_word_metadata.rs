//! rubash#5344 (item 4, follow-up to #5222 / #5175): prefix rebuilds for
//! `command` and `builtin` must keep `word_metadata` aligned with the
//! shifted `words` slice (and drop metadata when lengths diverge).
//!
//! When a subsequent argument retains metadata (such as `'<('`), leaving
//! the unshifted `word_metadata` on the rebuilt `CommandNode` caused the
//! mid-word backslash fallback behind `command` / `builtin` to inspect
//! `"command"` or `"--"` instead of `"ec\\ho"`, suppressing dequoting.

use std::io::Write;
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_rubash");

fn run_script(script: &str) -> (String, String, Option<i32>) {
    static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let mut path = std::env::temp_dir();
    path.push(format!("rubash5344_{}_{}.sh", std::process::id(), seq));
    {
        let mut f = std::fs::File::create(&path).expect("create probe");
        f.write_all(script.as_bytes()).expect("write probe");
    }
    let output = Command::new(BIN)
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
fn issue5344_command_prefix_retains_aligned_word_metadata() {
    let (stdout, stderr, code) =
        run_script("command ec\\ho '<('\ncommand -- ec\\ho '<('\ncommand command ec\\ho '<('\n");
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "<(\n<(\n<(\n", "stderr: {stderr}");
}

#[test]
fn issue5344_builtin_prefix_retains_aligned_word_metadata() {
    let (stdout, stderr, code) = run_script(
        "builtin -- ec\\ho '<('\nbuiltin builtin -- ec\\ho '<('\nbuiltin command ec\\ho '<('\n",
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "<(\n<(\n<(\n", "stderr: {stderr}");
}

#[test]
fn issue5344_quoted_or_expanded_name_behind_prefix_stays_literal() {
    let (stdout, _stderr, code) = run_script(
        "command 'ec\\ho' '<('\necho rc1=$?\nx='ec\\ho'\ncommand \"$x\" '<('\necho rc2=$?\nbuiltin -- 'ec\\ho' '<('\necho rc3=$?\n",
    );
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "rc1=127\nrc2=127\nrc3=1\n");
}

#[test]
fn issue5445_prefix_does_not_reparse_expanded_backslashes() {
    let (stdout, stderr, code) = run_script(
        r#"c='ec\ho'
builtin $c hi; echo $?
command $c hi; echo $?
builtin "$c" hi; echo $?
command -p "$c" hi; echo $?
d='command ec\ho'; $d hi; echo $?
builtin $c hi | cat; echo "${PIPESTATUS[*]}"
command ec\ho literal
builtin ec\ho literal
"#,
    );
    assert_eq!(code, Some(0));
    assert_eq!(
        stdout, "1\n127\n1\n127\n127\n1 0\nliteral\nliteral\n",
        "{stderr}"
    );
}

#[test]
fn issue5445_splitting_other_words_preserves_lexical_escapes() {
    let (stdout, stderr, code) = run_script(
        r#"p='command --'
args='a b'
$p ec\ho text
command ec\ho $args
builtin ec\ho $args
command $empty ec\ho $args
d='command ec\ho'
$d hi; echo $?
"#,
    );
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "text\na b\na b\na b\n127\n", "{stderr}");
}
