//! `exec 4>&${C[1]}` makes fd 4 an ordinary descriptor. GNU closes only the
//! coproc's own two descriptors in a forked child (execute_cmd.c:2215
//! coproc_closeall), so `( )` and `&` children keep the copy. They used to
//! lose it with `4: Bad file descriptor`.
#![cfg(unix)]

use std::process::{Command, Stdio};

fn check(script: &str, expected: &str) {
    let out = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", script])
        .stdin(Stdio::null())
        .output()
        .expect("run rubash");
    assert_eq!(String::from_utf8_lossy(&out.stderr), "", "{script}");
    assert_eq!(String::from_utf8_lossy(&out.stdout), expected, "{script}");
}

#[test]
fn background_command_writes_to_the_copy() {
    check(
        "coproc C { cat; }; p=$!; exec 4>&${C[1]}; echo hi >&4 & wait $!; \
         read -r -t 5 x <&${C[0]}; echo \"[$x]\"; kill $p",
        "[hi]\n",
    );
}

#[test]
fn subshell_writes_to_the_copy() {
    check(
        "coproc C { cat; }; p=$!; exec 4>&${C[1]}; (echo hi >&4); \
         read -r -t 5 x <&${C[0]}; echo \"[$x]\"; kill $p",
        "[hi]\n",
    );
}

#[test]
fn subshell_still_loses_the_coproc_descriptor_itself() {
    check(
        "coproc C { cat; }; p=$!; (echo hi >&${C[1]}) 2>/dev/null || echo refused; kill $p",
        "refused\n",
    );
}
