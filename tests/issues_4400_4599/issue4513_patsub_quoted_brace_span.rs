//! rubash#4513 — quoted `}` inside `${var/pat/repl}` pattern or replacement
//! must be treated as quoted data rather than prematurely closing `${...}`
//! (modernish `shellquote.t` 001-004).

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
fn issue4513_patsub_quoted_closing_brace_in_word_and_assignment() {
    let script = concat!(
        "v=x; v2='a}b'\n",
        "printf 'A=[%s]\\n' \"${v//q/'}'}\"\n",
        "printf 'B=[%s]\\n' \"${v2/'}'/X}\"\n",
        "printf 'C=[%s]\\n' \"${v2/\"}\"/X}\"\n",
        "y=${v//q/'}'}\n",
        "printf 'D=[%s] len=%s\\n' \"$y\" \"${#y}\"\n",
        "CC01=$'\\001'\n",
        "_Msh_qV=\"a${CC01}b\"\n",
        "_Msh_qV=${_Msh_qV//$CC01/'${CC01}'}\n",
        "printf 'E=[%s]\\n' \"$_Msh_qV\"\n",
    );
    let (stdout, stderr, code) = run_rubash(script);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(
        stdout,
        "A=[x]\nB=[aXb]\nC=[aXb]\nD=[x] len=1\nE=[a${CC01}b]\n"
    );
}

#[test]
fn issue4513_patsub_quoted_closing_brace_in_posix_mode() {
    let script = concat!(
        "set -o posix\n",
        "v=x; v2='a}b'\n",
        "printf 'A=[%s]\\n' \"${v//q/'}'}\"\n",
        "printf 'B=[%s]\\n' \"${v2/'}'/X}\"\n",
        "y=${v//q/'}'}\n",
        "printf 'D=[%s] len=%s\\n' \"$y\" \"${#y}\"\n",
    );
    let (stdout, stderr, code) = run_rubash(script);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(stdout, "A=[x]\nB=[aXb]\nD=[x] len=1\n");
}
