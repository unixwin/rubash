//! rubash#4679: piped `--norc -i` interactive sessions must preserve readline
//! history-navigation and replay control bytes (`C-n` 0x0e, `C-o` 0x0f,
//! `C-p` 0x10, `C-r` 0x12) so `reverse-i-search`, `previous-history`,
//! `next-history`, and `operate-and-get-next` replay sequences match GNU bash
//! (including under bounded `HISTSIZE`).

use std::io::Write;
use std::process::{Command, Output, Stdio};

fn run_piped_interactive(input: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["--norc", "-i"])
        .env("PS1", "")
        .env("PS2", "")
        .env("HISTFILE", "")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn rubash --norc -i");
    child
        .stdin
        .as_mut()
        .expect("stdin piped")
        .write_all(input)
        .expect("write stdin");
    child.wait_with_output().expect("wait rubash")
}

#[test]
fn piped_interactive_ctrl_r_and_ctrl_o_replay() {
    let out = run_piped_interactive(
        b"HISTSIZE=\necho left\necho mid\necho right\n\x12left\x0f\x0f\x0f\n",
    );
    assert!(
        out.status.success(),
        "status={:?} stderr={:?}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "left\nmid\nright\nleft\nmid\nright\nleft\n"
    );
}

#[test]
fn piped_interactive_ctrl_r_and_ctrl_o_bounded_histsize() {
    let out = run_piped_interactive(
        b"HISTSIZE=8\necho one\necho two\necho three\necho left\necho mid\necho right\n\x12left\x0f\x0f\x0f\n",
    );
    assert!(
        out.status.success(),
        "status={:?} stderr={:?}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "one\ntwo\nthree\nleft\nmid\nright\nleft\nmid\nright\nleft\n"
    );
}

#[test]
fn piped_interactive_ctrl_p_and_ctrl_o_replay() {
    let out = run_piped_interactive(
        b"HISTSIZE=\necho alpha\necho beta\necho gamma\n\x10\x10\x10\x0f\x0f\n",
    );
    assert!(
        out.status.success(),
        "status={:?} stderr={:?}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "alpha\nbeta\ngamma\nalpha\nbeta\ngamma\n"
    );
}

#[test]
fn piped_interactive_ctrl_p_and_ctrl_o_bounded_histsize() {
    let out = run_piped_interactive(
        b"HISTSIZE=6\necho h1\necho h2\necho alpha\necho beta\necho gamma\n\x10\x10\x10\x0f\x0f\n",
    );
    assert!(
        out.status.success(),
        "status={:?} stderr={:?}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "h1\nh2\nalpha\nbeta\ngamma\nalpha\nbeta\ngamma\n"
    );
}

#[test]
fn piped_interactive_ctrl_p_and_ctrl_n_navigation() {
    let out = run_piped_interactive(b"HISTSIZE=\necho first\necho second\n\x10\x10\x0e\n");
    assert!(
        out.status.success(),
        "status={:?} stderr={:?}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "first\nsecond\nsecond\n"
    );
}

#[test]
fn forked_heredoc_keeps_parent_history_for_fc() {
    let script = r#"set -o history
history -c
cat <<END
one
END
fc -s cat
(exit 42)
fc -s -1
echo $?
"#;
    let out = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", script])
        .env("HISTFILE", "")
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "one\none\n42\n",
        "{out:?}"
    );
}
