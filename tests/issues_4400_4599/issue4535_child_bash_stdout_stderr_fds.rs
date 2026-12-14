//! Regression pins for rubash#4535:
//! A child rubash (`"$BASH" -c ...`) must inherit descriptors created in the
//! parent via `exec 3>&1`, `exec 3>&2`, `exec 3<&0`, `3>&1`, or a capture-scoped
//! `{ ...; } 3>&1` inside `$(...)`.

use std::process::{Command, Stdio};

fn run_rubash(script: &str) -> std::process::Output {
    let bin = env!("CARGO_BIN_EXE_rubash");
    let bin_escaped = bin.replace('\\', "/");
    let full = script.replace("__RUBASH__", &bin_escaped);
    Command::new(bin)
        .arg("-c")
        .arg(full)
        .stdin(Stdio::null())
        .output()
        .expect("run rubash")
}

#[test]
fn issue4535_child_inherits_exec_3_to_stdout_and_stderr() {
    let out = run_rubash(
        "exec 3>&1\n\"__RUBASH__\" -c 'echo a >&3'\n\
         exec 3>&2\n\"__RUBASH__\" -c 'echo b >&3'\n",
    );
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "a\n");
    assert_eq!(String::from_utf8_lossy(&out.stderr), "b\n");
}

#[test]
fn issue4535_child_inherits_capture_scoped_3_to_stdout() {
    let out = run_rubash("echo \"[$( { \"__RUBASH__\" -c 'echo c >&3'; } 3>&1 )]\"");
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "[c]\n");
    assert!(String::from_utf8_lossy(&out.stderr).is_empty());
}

#[test]
fn issue4535_child_inherits_direct_3_to_stdout_and_outer_capture_escape() {
    let out = run_rubash(
        "echo \"[$( \"__RUBASH__\" -c 'echo d >&3' 3>&1 )]\"\n\
         exec 3>&1\n\
         echo \"[$( \"__RUBASH__\" -c 'echo out >&3; echo in' )]\"\n",
    );
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "[d]\nout\n[in]\n");
    assert!(String::from_utf8_lossy(&out.stderr).is_empty());
}
