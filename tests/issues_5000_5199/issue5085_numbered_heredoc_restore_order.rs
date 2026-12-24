//! Regression pins for repeated numbered-heredoc restore order (Refs #5085).
//!
//! When a compound command binds multiple heredocs to the same file descriptor
//! (e.g. `3<<EOF1 3<<EOF2`), `bind_numbered_heredoc_redirects` saves each
//! displaced entry in left-to-right order. `restore_numbered_heredoc_redirects`
//! must unwind that stack in reverse order (LIFO) so the caller's original
//! descriptor — or unbound state — is restored instead of leaking an
//! intermediate heredoc binding.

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
fn repeated_numbered_heredoc_restores_caller_original_fd() {
    let script = r#"
exec 3<<<"orig"
for i in 1; do
    read -u 3 a
    echo "in=$a"
done 3<<"EOF1" 3<<"EOF2"
first
EOF1
second
EOF2
read -u 3 b
echo "after=$b"
"#;
    let (stdout, stderr, code) = run_script(script);
    assert_eq!(code, 0, "stderr={stderr:?}");
    assert_eq!(stdout, "in=second\nafter=orig\n", "stderr={stderr:?}");
}

#[test]
fn repeated_numbered_heredoc_does_not_leak_unbound_fd() {
    let script = r#"
if true; then
    read -u 3 a
    echo "in=$a"
fi 3<<"EOF1" 3<<"EOF2"
first
EOF1
second
EOF2
if read -u 3 b 2>/dev/null; then
    echo "leaked=$b"
else
    echo "closed_ok"
fi
"#;
    let (stdout, stderr, code) = run_script(script);
    assert_eq!(code, 0, "stderr={stderr:?}");
    assert_eq!(stdout, "in=second\nclosed_ok\n", "stderr={stderr:?}");
}

#[test]
fn triple_numbered_heredoc_restores_caller_original_fd() {
    let script = r#"
exec 3<<<"orig"
for i in 1; do
    read -u 3 a
    echo "in=$a"
done 3<<"EOF1" 3<<"EOF2" 3<<"EOF3"
first
EOF1
second
EOF2
third
EOF3
read -u 3 b
echo "after=$b"
"#;
    let (stdout, stderr, code) = run_script(script);
    assert_eq!(code, 0, "stderr={stderr:?}");
    assert_eq!(stdout, "in=third\nafter=orig\n", "stderr={stderr:?}");
}
