//! A disowned child that exits must still be reaped (GNU jobs.c:4057
//! waitchld waits for any child; jobs.c:4170 only then looks for a job).
//! Expected output is GNU bash 5.3.20's.
#![cfg(unix)]

use std::process::Command;

fn stdout_of(script: &str) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .output()
        .expect("run rubash");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Polls like a script would, but gives up instead of hanging.
const GONE: &str = "gone(){ while kill -0 $1 2>/dev/null; do sleep 0.05; \
    [ $SECONDS -gt 8 ] && { echo stuck; return; }; done; echo gone; }\n";

#[test]
fn every_disown_form_leaves_no_zombie() {
    for script in [
        "sleep 0.1 & p=$!; disown $p; gone $p",
        "sleep 0.1 & p=$!; disown; gone $p",
        "sleep 0.1 & p=$!; disown %1; gone $p",
        "sleep 0.1 & p=$!; disown -a; gone $p",
        "sleep 0.1 & p=$!; disown -r; gone $p",
        "sleep 0.1 | sleep 0.1 & p=$!; disown $p; gone $p",
        "( sleep 0.1 & p=$!; disown $p; gone $p )",
    ] {
        assert_eq!(stdout_of(&format!("{GONE}{script}")), "gone\n", "{script}");
    }
}

#[test]
fn a_running_disowned_child_stays_alive_and_untouched() {
    let script =
        "sleep 20 & p=$!; disown $p; sleep 0.2; kill -0 $p; echo $?; jobs; kill $p; gone $p";
    assert_eq!(stdout_of(&format!("{GONE}{script}")), "0\ngone\n");
}

#[test]
fn a_disowned_child_still_fires_the_chld_trap() {
    let script = "trap 'echo CHLD; trap - CHLD' CHLD; sleep 0.1 & disown; \
        i=0; until [ -z \"$(trap -p CHLD)\" ] || [ $SECONDS -gt 8 ]; do i=$((i+1)); done; echo end";
    assert_eq!(stdout_of(script), "CHLD\nend\n");
}
