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

/// Runs `script` (which prints the pid of its disowned job and then blocks
/// for six seconds) and reports whether the job leaves the process table,
/// with no zombie child left beside it, while the shell is still blocked.
#[cfg(target_os = "linux")]
fn is_reaped_while_blocked(script: &str) -> bool {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let mut shell = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .expect("run rubash");
    let mut line = String::new();
    BufReader::new(shell.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let job: u32 = line.trim().parse().expect("a pid");
    // /proc/PID/stat: pid (comm) state ppid ...
    let zombie_child = |stat: String| {
        let mut fields = stat.rsplit(") ").next().unwrap_or("").split(' ');
        fields.next() == Some("Z") && fields.next() == Some(&shell.id().to_string())
    };
    let start = Instant::now();
    let mut reaped = false;
    while !reaped && start.elapsed() < Duration::from_secs(4) {
        std::thread::sleep(Duration::from_millis(50));
        reaped = !std::path::Path::new(&format!("/proc/{job}")).exists()
            && !std::fs::read_dir("/proc")
                .unwrap()
                .flatten()
                .filter_map(|entry| std::fs::read_to_string(entry.path().join("stat")).ok())
                .any(zombie_child);
    }
    let _ = shell.kill();
    let _ = shell.wait();
    reaped
}

/// GNU reaps from its SIGCHLD handler (jobs.c:4035), not between commands.
#[cfg(target_os = "linux")]
#[test]
fn a_disowned_child_is_reaped_while_the_shell_is_blocked() {
    std::thread::scope(|scope| {
        for job in ["sleep 0.2 &", "sleep 0.1 | sleep 0.2 &"] {
            for disown in ["disown", "disown -a", "disown %1"] {
                for blocker in [
                    "sleep 6; :",
                    "sleep 6 & wait; :",
                    "( sleep 6; : ); :",
                    "x=$(sleep 6); :",
                    "sleep 6 | cat; :",
                ] {
                    let script = format!("{job} {disown}; echo $!; {blocker}");
                    scope.spawn(move || assert!(is_reaped_while_blocked(&script), "{script}"));
                }
            }
        }
    });
}
