//! rubash#4520: `for n in "$@"` / `for n in "${a[@]}"` must strip CTLESC
//! glob-protection sentinels before binding the loop variable.
//!
//! Commit 32c91e9d (#4452) added CTLESC protection for glob metacharacters
//! (`* ? [ ] - @ + !`) inside `protect_quoted_field_chars` (used by
//! `quoted_positional_at_word_values_with_raw`). The for-list early-return
//! arms in `expand_for_word_values_impl` bypassed `finalize_for_list_value`,
//! leaking `\x11` into `n` (`${#n}` == 4 for `b-y`, breaking `[[ == ]]`,
//! `case`, and `${x/"$n"/...}`).

use std::process::{Command, Stdio};

fn run_rubash(script: &str) -> (String, String, Option<i32>) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

#[test]
fn issue4520_for_quoted_positional_at_does_not_leak_ctlesc() {
    let (stdout, stderr, code) = run_rubash(
        "set -- b-y 'c*d' 'e?f' '[g]'
         for n in "$@"; do
           printf '%s:%s\n' "${#n}" "$n"
           if [[ ' a-x b-y ' == *" $n "* ]]; then echo "match:$n"; fi
         done
",
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(stdout, "3:b-y
match:b-y
3:c*d
3:e?f
3:[g]
");
}

#[test]
fn issue4520_for_quoted_array_at_and_braced_default_match_cleanly() {
    let (stdout, stderr, code) = run_rubash(
        "a=(b-y 'c*d')
         for n in "${a[@]}"; do
           case "$n" in
             b-y) printf 'case:%s:%s\n' "${#n}" "$n" ;;
             *) printf 'other:%s:%s\n' "${#n}" "$n" ;;
           esac
         done
         for n in "${a[@]:-}"; do
           x="pre $n post"
           printf 'sub:%s:%s\n' "${#n}" "${x/"$n"/Z}"
         done
",
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(
        stdout,
        "case:3:b-y
other:3:c*d
sub:3:pre Z post
sub:3:pre Z post
"
    );
}
