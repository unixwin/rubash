//! #2902: preserve PID pairs when decoding quoted parameter defaults.
//! GNU parse.y:5614-5626 read_token_word, checked with Bash 5.3.20.

use std::path::PathBuf;
use std::process::{Command, Stdio};

fn run(tag: &str, body: &str) -> String {
    let dir: PathBuf =
        std::env::temp_dir().join(format!("rubash-2902-dd-{}-{}", std::process::id(), tag));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let script = dir.join("probe.sh");
    std::fs::write(&script, body).expect("write script");
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg(&script)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("run rubash");
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        output.status.code(),
        Some(0),
        "script must exit 0; stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    stdout
}

#[test]
fn double_dollar_ansi_c_span_in_quoted_braced_rhs() {
    // Site 3: the rhs runs through the flat double-quote pre-decode, where
    // `$$` must stay one unit or the decoded text is re-expanded as the
    // variable `bar`.
    let stdout = run(
        "braced",
        r#"p=$$
bar=VAL
u=
printf 'br1:[%s]\n' "${u:-$$'bar'}"
printf 'br2:[%s]\n' "${u:-x$$'bar'}"
printf 'br3:[%s]\n' "${u:-$'bar'}"
printf 'br4:[%s]\n' "${u:-$$$'bar'}"
"#,
    );
    let p = stdout
        .lines()
        .next()
        .and_then(|line| line.strip_prefix("br1:["))
        .and_then(|rest| rest.strip_suffix("'bar']"))
        .expect("br1 shape")
        .to_string();
    assert_eq!(
        stdout,
        format!("br1:[{p}'bar']\nbr2:[x{p}'bar']\nbr3:[bar]\nbr4:[{p}bar]\n")
    );
}

#[test]
fn double_dollar_ansi_c_span_survives_nounset() {
    // The modernish shellquote.t:91 death: with `set -u` and no `bar`
    // variable the old `$bar` fusion aborted the suite. GNU evaluates the
    // `$$'bar'` rhs of an unset-var default and prints the PID + 'bar'.
    let stdout = run(
        "nounset",
        r#"set -u
p=$$
u=
printf 'n1:[%s]\n' "${u:-$$'bar'}"
printf 'n2:[%s]\n' $$'bar'
"#,
    );
    let p = stdout
        .lines()
        .find_map(|line| line.strip_prefix("n2:["))
        .and_then(|rest| rest.strip_suffix("bar]"))
        .expect("n2 shape")
        .to_string();
    assert_eq!(stdout, format!("n1:[{p}'bar']\nn2:[{p}bar]\n"));
}
