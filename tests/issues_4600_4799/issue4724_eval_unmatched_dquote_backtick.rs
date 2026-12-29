//! Regression pins for rubash#4724 — unmatched backticks inside double quotes
//! in `eval` source must report a matching-backtick EOF syntax error (exit 2),
//! never rewrite the backtick to `0x1a` (`DATA_BACKTICK`), while single-quoted
//! backticks (including after a single-quoted span ending in `\`) and matched
//! or escaped double-quoted backticks stay intact.

use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_rubash");

struct Outcome {
    stdout: String,
    stderr: String,
    rc: i32,
}

fn run_script(script: &str) -> Outcome {
    let out = Command::new(BIN)
        .arg("-c")
        .arg(script)
        .env("LC_ALL", "C.UTF-8")
        .output()
        .expect("run rubash");
    Outcome {
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        rc: out.status.code().unwrap_or(-1),
    }
}

#[test]
fn eval_unmatched_backtick_in_double_quotes_is_syntax_error() {
    for case in [
        r#"eval 'printf "%s|" "a`b"'"#,
        r#"eval 'x="a`b"; printf "%s|" "$x"'"#,
        r#"eval 'echo "a`echo hi"'"#,
        r#"eval 'echo "a`b'"#,
    ] {
        let out = run_script(case);
        assert_eq!(out.rc, 2, "expected syntax error status 2 for {case}");
        assert_eq!(
            out.stdout, "",
            "expected no stdout (and no 0x1a byte) for {case}"
        );
        assert!(
            out.stderr
                .contains("unexpected EOF while looking for matching ``'"),
            "expected matching-backtick EOF diagnostic for {case}, got: {:?}",
            out.stderr
        );
    }
}

#[test]
fn eval_escaped_and_matched_double_quoted_backticks_and_single_quotes_stay_intact() {
    let script = r#"
mapfile -t L <<'INNER'
printf '%s|' '\''"`'
printf '%s|' '\' '"`'
printf '%s|' '\'"x"'"`'
printf '%s|' '\''x"y`'
printf '%s|' \$'\' '"`'
printf "%s|" "a\`b"
printf "%s|" "a`echo hi`b"
printf "%s|" "a`: "("`b"
INNER
for l in "${L[@]}"; do
  v=$(eval "$l" 2>&1)
  rc=$?
  printf '%d|%s\n' "$rc" "$v"
done
"#;
    let out = run_script(script);
    assert_eq!(out.rc, 0, "stderr: {:?}", out.stderr);
    assert_eq!(
        out.stdout,
        "0|\\\"`|\n0|\\|\"`|\n0|\\x\"`|\n0|\\x\"y`|\n0|$\\|\"`|\n0|a`b|\n0|ahib|\n0|ab|\n"
    );
    assert!(
        !out.stdout.as_bytes().contains(&0x1a),
        "stdout must never contain 0x1a (SUB): {:?}",
        out.stdout
    );
}
