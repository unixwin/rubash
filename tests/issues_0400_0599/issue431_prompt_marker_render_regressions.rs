//! rubash#431 regressions: PS1 `\[`/`\]` ignore-markers must never reach a
//! terminal-bound render path — neither as the raw \x01/\x02 bytes nor as
//! literal `\[`/`\]` text.
//!
//! The piped `-i` driver filter (wt70) covered only the terminal-write
//! channel. The leak persisted in the remaining render consumers: the host
//! line-editor channel (`Shell::expand_prompt_string_mut`, the bridge
//! niubash's BashPrompt renders through) and the `${var@P}` prompt
//! transform. The fix funnels every PS1 consumer through
//! `prompt_expansion::strip_prompt_ignore_markers`, keeping real control
//! bytes (ESC color sequences) intact so cursor-positioning geometry
//! survives.

use std::io::Write;
use std::process::{Command, Stdio};

fn run_stdin(stdin: &[u8], env: &[(&str, &str)]) -> Vec<u8> {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rubash"));
    cmd.args(["--norc", "-i"])
        .env_remove("PS1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in env {
        cmd.env(key, value);
    }
    let mut child = cmd.spawn().expect("spawn rubash");
    child
        .stdin
        .as_mut()
        .expect("piped stdin")
        .write_all(stdin)
        .expect("write stdin");
    drop(child.stdin.take());
    let output = child.wait_with_output().expect("wait rubash");
    [output.stdout, output.stderr].concat()
}

/// The oh-my-bash inretio theme shape: every colored segment wrapped in
/// `\[`/`\]`. The rendered prompt stream must carry the ESC color bytes but
/// neither the marker bytes nor literal bracket text. The PS1 arrives via
/// the environment, so nothing in the echoed input can smuggle the markers.
#[test]
fn inretio_theme_shape_renders_no_markers() {
    let ps1 = "\\[\\e[01;32m\\]\\u@\\h\\[\\e[00m\\]:\\[\\e[01;34m\\]\\w\\[\\e[00m\\]\\$ ";
    let stream = run_stdin(b"exit\n", &[("PS1", ps1)]);
    assert!(!stream.contains(&0x01), "\\x01 leaked: {stream:?}");
    assert!(!stream.contains(&0x02), "\\x02 leaked: {stream:?}");
    assert!(
        !stream.windows(2).any(|w| w == b"\\["),
        "literal \\[ leaked: {}",
        String::from_utf8_lossy(&stream)
    );
    assert!(
        !stream.windows(2).any(|w| w == b"\\]"),
        "literal \\] leaked: {}",
        String::from_utf8_lossy(&stream)
    );
    assert!(
        stream.windows(8).any(|w| w == b"\x1b[01;32m"),
        "ESC[01;32m missing — stripping destroyed the color payload: {}",
        String::from_utf8_lossy(&stream)
    );
}

/// bash-it theme shape (lib/themes base): PS1 assembled from many
/// `\[`-wrapped segments, partly delivered through PROMPT_COMMAND and a
/// command substitution. The PS1 text is built with printf octal escapes
/// (`\134` = backslash, `\133` = `[`), so the echoed input line cannot
/// contaminate the scan. The built PS1 ends in an UNBALANCED `\[`, which
/// renders literally once per prompt — see the readjudication note in
/// the test body for the exact GNU fragment counts.
#[test]
fn bashit_theme_shape_leaks_zero_fragments() {
    let stream = run_stdin(
        concat!(
            "PROMPT_COMMAND='PS1=\"$(printf \"\\134[\\033[33m\\134]dir\\134[\\033[0m\\134]\\134[\")\\134[\\044 \"'\n",
            "true\n",
            "exit\n"
        )
        .as_bytes(),
        &[],
    );
    let text = String::from_utf8_lossy(&stream);
    // READJUDICATION (adj-cli §issue431): the PS1 this printf builds
    // ends in an unbalanced `\[` before the `$ ` — a balanced pair
    // is stripped, but the lone trailing marker has no closing
    // partner and both shells render it literally. GNU bash 5.3.20
    // under this identical harness emits exactly 2 `\[` fragments
    // (one per rendered prompt: `ESC[33mdirESC[0m\[$ true`,
    // `... \[$ exit`) and 0 `\]`, with prompt streams
    // byte-identical to rubash's. The original pin demanded zero
    // fragments, which contradicts the oracle; pin GNU's counts.
    // (The test name predates the readjudication.)
    let open_fragments = text.matches("\\[").count();
    let close_fragments = text.matches("\\]").count();
    assert_eq!(
        open_fragments, 2,
        "unbalanced trailing \\[ must render literally once per prompt, as GNU: {text:?}"
    );
    assert_eq!(close_fragments, 0, "no \\] fragment may appear: {text:?}");
    assert!(!stream.contains(&0x01), "\\x01 leaked: {text:?}");
    assert!(!stream.contains(&0x02), "\\x02 leaked: {text:?}");
    assert!(
        text.contains("dir"),
        "theme text lost from the rendered prompt: {text:?}"
    );
}

/// The host line-editor channel (`expand_prompt_string_mut`): a themed PS1
/// (octal-built so the echo stays clean) plus a starship-style PS0/arithmetic
/// assignment — the expanded prompt the host renders must be marker-free.
#[test]
fn host_channel_expanded_prompt_is_marker_free() {
    let stream = run_stdin(
        concat!(
            "PS1=\"$(printf '\\134[\\033[36m\\134]> \\134[\\033[0m\\134] ')\"\n",
            "STARSHIP_START_TIME=0\n",
            "true\n",
            "exit\n"
        )
        .as_bytes(),
        &[],
    );
    assert!(!stream.contains(&0x01), "\\x01 leaked: {stream:?}");
    assert!(!stream.contains(&0x02), "\\x02 leaked: {stream:?}");
}

/// `${PS1@P}` (GNU subst.c string_transform 'P'): marker-free on this
/// channel because decode_prompt_string drops a `\[`/`\]` pair inline when
/// no line editor is active (the piped `-i` runs without emacs/vi), not
/// because the transform strips bytes — a literal \x01 in the VALUE must
/// survive ${var@P} (GNU exp.right:253), so the transform itself never
/// filters. ESC payload survives; no literal `\[`/`\]` text either.
#[test]
fn prompt_transform_strips_ignore_markers() {
    let stream = run_stdin(
        concat!(
            "PS1=\"$(printf '\\134[\\033[35m\\134]inretio\\134[\\033[0m\\134] \\044 ')\"\n",
            "printf '%s' \"${PS1@P}\" | od -An -c\n",
            "exit\n"
        )
        .as_bytes(),
        &[],
    );
    let text = String::from_utf8_lossy(&stream);
    assert!(!stream.contains(&0x01), "\\x01 leaked: {text:?}");
    assert!(!stream.contains(&0x02), "\\x02 leaked: {text:?}");
    assert!(
        !text.contains("\\[") && !text.contains("\\]"),
        "literal markers leaked through @P: {text:?}"
    );
    assert!(
        text.contains("i   n   r   e   t   i   o"),
        "@P lost the prompt text: {text:?}"
    );
    assert!(
        text.contains("033") && text.contains("3   5   m"),
        "@P lost the ESC color payload: {text:?}"
    );
}
