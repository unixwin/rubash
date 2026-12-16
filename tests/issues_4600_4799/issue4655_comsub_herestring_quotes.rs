//! Regression tests for rubash#4655:
//! `$(( $(cat <<< "3") + 1 ))` used the `&self` `command_substitution_heredoc_output`
//! shortcut -> `stdin_string_for_command`, which expanded unnumbered `<<<` via
//! `expand_embedded_parameters_for_heredoc` and therefore kept surrounding quotes.

use std::process::Command;

fn run_rubash(script: &str) -> (i32, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .env_remove("BASH_ENV")
        .env_remove("ENV")
        .arg("-c")
        .arg(script)
        .output()
        .expect("spawn rubash");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn issue4655_arithmetic_comsub_cat_herestring_quotes_removed() {
    let (code, stdout, stderr) = run_rubash(
        r#"
echo "$(( $(cat <<< "3") + 1 ))"
echo "$(( $(cat <<< '3') + 1 ))"
echo "$(( $(cat <<< \3) + 1 ))"
echo "$(( $(cat <<< "1"'2'\3) + 1 ))"
echo "$(( $(cat <<< $'10') + 5 ))"
"#,
    );
    assert_eq!(code, 0, "stderr={stderr:?}");
    assert_eq!(stdout, "4\n4\n4\n124\n15\n");
    assert!(stderr.is_empty(), "stderr={stderr:?}");
}

#[test]
fn issue4655_arithmetic_comsub_cat_herestring_with_variables_and_single_quotes() {
    let (code, stdout, stderr) = run_rubash(
        r#"
x=42
echo "$(( $(cat <<< "$x") + 8 ))"
echo "$(( $(cat <<< "x") + 8 ))"
echo "[$(cat <<< "hello")]"
echo "[$(cat <<< '$x')]"
echo "[$(cat <<< "")]"
echo "[$(cat <<< '')]"
"#,
    );
    assert_eq!(code, 0, "stderr={stderr:?}");
    assert_eq!(stdout, "50\n50\n[hello]\n[$x]\n[]\n[]\n");
    assert!(stderr.is_empty(), "stderr={stderr:?}");
}

#[test]
fn issue4655_unquoted_arithmetic_and_trailing_noop_parity() {
    let (code, stdout, stderr) = run_rubash(
        r#"
echo $(( $(cat <<< "3") + 1 ))
echo $(( $(cat <<< "3"; :) + 1 ))
echo "$(( $(cat <<< "3"; :) + 1 ))"
"#,
    );
    assert_eq!(code, 0, "stderr={stderr:?}");
    assert_eq!(stdout, "4\n4\n4\n");
    assert!(stderr.is_empty(), "stderr={stderr:?}");
}
