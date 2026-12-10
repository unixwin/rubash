//! Issue rubash#4489: `skip_raw_command_substitution` fell through to
//! `index += 1` after `skip_raw_quote` / `skip_raw_backtick`, skipping a
//! closing `)` immediately following `'...'`, `"..."`, or `` `...` `` and
//! desyncing raw-word quote/alternate segmentation.

use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_rubash");

fn run_rubash(script: &str) -> (Option<i32>, String, String) {
    let out = Command::new(BIN)
        .args(["-c", script])
        .stdin(Stdio::null())
        .output()
        .expect("run rubash");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn issue4489_comsub_ending_with_quote_preserves_trailing_quoted_empty() {
    for script in [
        "printf '<%s>\n' $(printf '')\"\"",
        "printf '<%s>\n' $(printf \"\")\"\"",
        "printf '<%s>\n' $(echo `true`)\"\"",
    ] {
        let (code, stdout, stderr) = run_rubash(script);
        assert_eq!(code, Some(0), "script={script}, stderr={stderr}");
        assert_eq!(stdout, "<>\n", "script={script}");
    }
}

#[test]
fn issue4489_alternate_word_comsub_ending_with_quote_keeps_following_fields() {
    let script = r#"set -- "a b" "c d"; x=1; printf '<%s>\n' ${x+"$(printf '%s' 'hi')" "$@"}"#;
    let (code, stdout, stderr) = run_rubash(script);
    assert_eq!(code, Some(0), "stderr={stderr}");
    assert_eq!(stdout, "<hi>\n<a b>\n<c d>\n");
}
