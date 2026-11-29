//! Regression pins for rubash#4254: an arithmetic evaluation error
//! inside a function must report through the function's (redirected)
//! stderr, fail the call with status 1, and abandon only the current
//! command list — never leak to the script's own stderr, never leave
//! the redirect target empty, and never terminate the shell.
//!
//! Status note (captain lane verification, 2026-11-30): the defect was
//! filed against niubash 1.5.2, where the diagnostic leaked to the
//! script's stderr and the redirect target stayed empty. On master
//! @ 60ed70e5 the whole face already matches GNU bash 5.3.20
//! byte-for-byte (also verified earlier @ 55b0aebb on Windows/Linux);
//! these pins lock the behaviour in. Every expectation below is the
//! literal GNU bash 5.3.20 output for the same script (cloud tarball
//! oracle `~/oracle/bash-5.3.20/bin/bash`, LC_ALL=C), cross-checked
//! against master on macOS over a 32-probe matrix (the six shapes
//! below plus top-level, if/for, command-substitution and combined
//! redirect neighbours).

use std::collections::HashMap;
use std::process::Command;

struct Outcome {
    stdout: String,
    stderr: String,
    code: Option<i32>,
    files: HashMap<String, String>,
}

fn run_script(script: &str) -> Outcome {
    let dir = std::env::temp_dir().join(format!(
        "rubash-issue4254-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    std::fs::write(dir.join("case.sh"), script).expect("write case.sh");
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("case.sh")
        .current_dir(&dir)
        .env("LC_ALL", "C")
        .output()
        .expect("run rubash");
    let mut files = HashMap::new();
    for name in ["err.txt", "err2.txt", "out.txt"] {
        if let Ok(content) = std::fs::read_to_string(dir.join(name)) {
            files.insert(name.to_string(), content);
        }
    }
    let outcome = Outcome {
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        code: output.status.code(),
        files,
    };
    let _ = std::fs::remove_dir_all(&dir);
    outcome
}

const DIV_ZERO: &str = "case.sh: line 1: 1/0: division by 0 (error token is \"0\")\n";

/// The filed repro: `f 2>err.txt` must capture the diagnostic, the
/// script's own stderr must stay empty, and the script must continue
/// with the call's status 1.
#[test]
fn diagnostic_follows_function_stderr_redirect() {
    let out = run_script("f(){ x=$((1/0)); }\nf 2>err.txt\necho \"call-rc=$?\"\n");
    assert_eq!(out.stdout, "call-rc=1\n");
    assert_eq!(out.stderr, "");
    assert_eq!(out.code, Some(0));
    assert_eq!(out.files.get("err.txt").map(String::as_str), Some(DIV_ZERO));
}

/// Redirecting only stdout must not capture the diagnostic: it stays
/// on the script's stderr and out.txt stays empty.
#[test]
fn diagnostic_not_captured_by_stdout_redirect() {
    let out = run_script("f(){ x=$((1/0)); }\nf 1>out.txt\necho \"call-rc=$?\"\n");
    assert_eq!(out.stdout, "call-rc=1\n");
    assert_eq!(out.stderr, DIV_ZERO);
    assert_eq!(out.code, Some(0));
    assert_eq!(out.files.get("out.txt").map(String::as_str), Some(""));
}

/// GNU jump_to_top_level (DISCARD): the error abandons the rest of
/// the current command list only; the next line still runs.
#[test]
fn error_discards_only_the_current_list() {
    let out = run_script("echo $((1/0)); echo after\necho \"alive\"\n");
    assert_eq!(out.stdout, "alive\n");
    assert_eq!(out.stderr, DIV_ZERO);
    assert_eq!(out.code, Some(0));
}

/// The `(( ))` command and `let` report the same way through a
/// function-level stderr redirect.
#[test]
fn arith_command_and_let_diagnostics_follow_redirect() {
    let out = run_script(
        "f(){ (( 1/0 )); }\n\
         f 2>err.txt\n\
         echo \"arith-rc=$?\"\n\
         g(){ let \"x = 1/0\"; }\n\
         g 2>err2.txt\n\
         echo \"let-rc=$?\"\n",
    );
    assert_eq!(out.stdout, "arith-rc=1\nlet-rc=1\n");
    assert_eq!(out.stderr, "");
    assert_eq!(out.code, Some(0));
    assert_eq!(
        out.files.get("err.txt").map(String::as_str),
        Some("case.sh: line 1: ((: 1/0 : division by 0 (error token is \"0 \")\n")
    );
    assert_eq!(
        out.files.get("err2.txt").map(String::as_str),
        Some("case.sh: line 4: let: x = 1/0: division by 0 (error token is \"0\")\n")
    );
}

/// An error in a nested function unwinds the caller's current list
/// too (`f-after` never prints), but the script itself continues.
#[test]
fn nested_function_error_unwinds_callers_list() {
    let out = run_script(
        "g(){ x=$((1/0)); }\n\
         f(){ g 2>err.txt; echo \"f-after\"; }\n\
         f\n\
         echo \"alive\"\n",
    );
    assert_eq!(out.stdout, "alive\n");
    assert_eq!(out.stderr, "");
    assert_eq!(out.code, Some(0));
    assert_eq!(out.files.get("err.txt").map(String::as_str), Some(DIV_ZERO));
}

/// `declare -i` value evaluation errors follow the redirect as well.
#[test]
fn declare_i_diagnostic_follows_redirect() {
    let out = run_script("f(){ declare -i n=1/0; }\nf 2>err.txt\necho \"call-rc=$?\"\n");
    assert_eq!(out.stdout, "call-rc=1\n");
    assert_eq!(out.stderr, "");
    assert_eq!(out.code, Some(0));
    assert_eq!(
        out.files.get("err.txt").map(String::as_str),
        Some("case.sh: line 1: declare: 1/0: division by 0 (error token is \"0\")\n")
    );
}
