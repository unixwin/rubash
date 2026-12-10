//! rubash#4476: `${y//a/'${B}'}` previously truncated at the inner `}` inside
//! the single-quoted replacement because `matching_parameter_brace_in_context`
//! passed `replacement_context: true` to `scan_braced_parameter_body`, leaking
//! a trailing `}` into the expanded word.

use std::process::{Command, Stdio};

fn run_c(script: &str) -> (String, String, Option<i32>) {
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
fn issue4476_patsub_single_quoted_braced_param_no_trailing_brace() {
    let (out, err, code) =
        run_c("B=hit; y=aaa; printf '[%s]\n' "${y//a/'${B}'}"");
    assert_eq!(code, Some(0), "stderr:\n{err}");
    assert_eq!(out, "[${B}${B}${B}]\n", "stderr:\n{err}");
}

#[test]
fn issue4476_patsub_quoted_braced_param_compat42_and_double_quoted() {
    let (out, err, code) =
        run_c("shopt -s compat42; B=hit; y=aaa; printf '[%s]\n' "${y//a/'${B}'}"");
    assert_eq!(code, Some(0), "stderr:\n{err}");
    assert_eq!(out, "['hit''hit''hit']\n", "stderr:\n{err}");

    let (out, err, code) =
        run_c("B=hit; y=aaa; printf '[%s]\n' "${y//a/\"${B}\"}"");
    assert_eq!(code, Some(0), "stderr:\n{err}");
    assert_eq!(out, "[hithithit]\n", "stderr:\n{err}");

    let (out, err, code) =
        run_c("y='a}b'; printf '[%s]\n' "${y//a/'}'}" "${y//a/\"}\"}"");
    assert_eq!(code, Some(0), "stderr:\n{err}");
    assert_eq!(out, "[}}b]\n[}}b]\n", "stderr:\n{err}");
}
