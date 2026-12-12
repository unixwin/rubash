//! rubash#2902 — `$` + `$` is one token (GNU parse.y:5614-5626
//! read_token_word), so `$$'bar'` is the shell PID followed by the
//! decoded `$'bar'` data, never `$` + variable name `bar`.
//!
//! The defect this pins: the quote-removal walks pushed the first `$`
//! and re-entered at the second, so the ANSI-C span glued onto it and
//! cooked to `$bar`. Under `set -u` that aborted modernish's
//! shellquote.t at line 91 (`bar: unbound variable`), taking the rest
//! of the file down with it. Site 3 was the flat pre-decode of a
//! double-quoted `${name:-word}` RHS (`decode_double_quotes_in_quoted_
//! parameter_word`), which ran before the expansion walker and had the
//! same missing pairing.
//!
//! GNU expectations below are the raw output of GNU bash 5.3.9
//! (`/usr/bin/bash`, script files; the Actions oracle runs 5.3.20
//! patch 20 from the vendored tree) with the PID normalized to `$p`.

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
fn double_dollar_ansi_c_span_in_all_word_positions() {
    let stdout = run(
        "words",
        r#"p=$$
bar=VAL
printf 'w1:[%s]\n' $$'bar'
printf 'w2:[%s]\n' $$$'bar'
printf 'w3:[%s]\n' $$$$'bar'
x=$$'bar'
printf 'asg:[%s]\n' "$x"
printf 'cs:[%s]\n' "$(printf %s $$'bar')"
printf 'dq:[%s]\n' "$$'bar'"
printf 'exp:[%s][%s]\n' "$p"'bar' "$p"
"#,
    );
    let mut lines = stdout.lines();
    let p_line = lines.next().expect("w1 line").to_string();
    let p = p_line
        .strip_prefix("w1:[")
        .and_then(|rest| rest.strip_suffix("bar]"))
        .expect("w1 shape")
        .to_string();
    assert!(!p.is_empty() && p.chars().all(|c| c.is_ascii_digit()));
    assert_eq!(
        stdout,
        format!(
            "w1:[{p}bar]\nw2:[{p}bar]\nw3:[{p}{p}bar]\nasg:[{p}bar]\ncs:[{p}bar]\ndq:[{p}'bar']\nexp:[{p}bar][{p}]\n"
        )
    );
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
