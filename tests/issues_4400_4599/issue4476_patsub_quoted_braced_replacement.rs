//! rubash#4476 & rubash#4513: `${y//a/'${B}'}` / `${v//q/'}'}` / `y=${v//q/'}'}`
//! previously truncated at the inner `}` inside quoted pattern/replacement segments
//! because `matching_parameter_brace_in_context` disabled quote tracking under
//! `replacement_context`.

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
    let (out, err, code) = run_c(r#"B=hit; y=aaa; printf '[%s]\n' "${y//a/'${B}'}""#);
    assert_eq!(code, Some(0), "stderr:\n{err}");
    assert_eq!(out, "[${B}${B}${B}]\n", "stderr:\n{err}");
}

#[test]
fn issue4476_patsub_quoted_braced_param_compat42_and_double_quoted() {
    let (out, err, code) =
        run_c(r#"shopt -s compat42; B=hit; y=aaa; printf '[%s]\n' "${y//a/'${B}'}""#);
    assert_eq!(code, Some(0), "stderr:\n{err}");
    assert_eq!(out, "['hit''hit''hit']\n", "stderr:\n{err}");

    let (out, err, code) = run_c(r#"B=hit; y=aaa; printf '[%s]\n' "${y//a/"${B}"}""#);
    assert_eq!(code, Some(0), "stderr:\n{err}");
    assert_eq!(out, "[hithithit]\n", "stderr:\n{err}");
}

#[test]
fn issue4513_patsub_quoted_braces_in_word_and_assignment() {
    let (out, err, code) = run_c(
        r##"v=x; v2='a}b'; printf 'A=[%s]\n' "${v//q/'}'}"; printf 'B=[%s]\n' "${v2/'}'/X}"; printf 'C=[%s]\n' "${v2/"}"/X}"; y=${v//q/'}'}; printf 'D=[%s] len=%s\n' "$y" "${#y}""##,
    );
    assert_eq!(code, Some(0), "stderr:\n{err}");
    assert_eq!(
        out,
        "A=[x]\nB=[aXb]\nC=[aXb]\nD=[x] len=1\n",
        "stderr:\n{err}"
    );
}
