//! rubash#4332: the foreground external-command wait polled
//! `try_wait` in 10 ms slices with `std::thread::sleep`, which
//! guarantees AT LEAST the requested duration — its nanosleep loop
//! resumes the remainder after EINTR, so a SIGCHLD landing ~1 ms
//! into a slice still cost the whole 10 ms quantum before the child
//! was reaped. Every foreground external command paid up to ~10 ms
//! of dead time after it had already exited (measured: spawn
//! 11.9 ms/op vs GNU's blocking-wait 0.7-0.9 ms/op; sequential
//! `sleep 0.05` overshot ~+11 ms per child). The single-child
//! foreground waits now block in `fd::waitpid_blocking`, a raw
//! waitpid: the kernel wakes it at the child's exit, and a
//! handled delivery interrupts it (handlers are installed
//! without SA_RESTART), so the mailbox observe that the slices
//! existed for still runs mid-wait — at delivery time, not
//! slice time. (A sleep-based slice can never be woken by the
//! child's exit: SIGCHLD is deliberately unregistered.)
//!
//! The load-bearing pin is the sequential short-sleep loop,
//! judged RELATIVE to the same loop under the system shell (a
//! blocking-wait control): the host's own /bin/sleep overshoot
//! varies by platform (macOS adds ~10 ms per child by itself),
//! but the pre-fix tax is a further ~9-11 ms per child on top of
//! whatever the control pays. At 300 x sleep 0.01 the measured
//! pre-fix wall is ~1.8-2.1x the control's on Linux and macOS.
//! A healthy build's ratio is NOT ~1.0, though: what remains
//! after the quantum is the shell's per-iteration CPU (spawn,
//! dispatch, bookkeeping — several ms in a debug build), which
//! the C control barely pays, and on a loaded shared runner
//! that CPU demand is exactly what contention taxes (a blocked
//! waiter does not compete; a runnable one does). Measured
//! healthy ratios: ~1.30 on an idle Linux host, ~1.47 on the
//! loaded CI census runner; measured pre-fix ratios: ~2.1 idle,
//! ~1.9+ loaded. The 1.6 budget sits between the two envelopes
//! with margin on both sides (round 2 recalibration: the
//! original 1.35 was calibrated on an idle fast host and failed
//! a healthy build in CI at 1.47, while the quantum it guards
//! against is a ~+0.75-1.0 ratio effect on every host).
#![cfg(unix)]

use std::io::Write;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Run `script` as a script file under `bin` and return (stdout,
/// exit code, elapsed); None when the hard bound is exceeded (the
/// child is killed first). Stdout goes to a temp file so the poll
/// loop never has to drain a pipe.
fn run_bounded_with(
    bin: &str,
    script: &str,
    bound: Duration,
) -> Option<(String, Option<i32>, Duration)> {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let serial = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let stem = format!("rubash-issue4332-{}-{}", std::process::id(), serial);
    let path = std::env::temp_dir().join(format!("{stem}.sh"));
    let out_path = std::env::temp_dir().join(format!("{stem}.out"));
    {
        let mut file = std::fs::File::create(&path).expect("create probe script");
        file.write_all(script.as_bytes())
            .expect("write probe script");
    }
    let stdout_file = std::fs::File::create(&out_path).expect("create probe stdout");
    let mut child = Command::new(bin)
        .arg(&path)
        .stdout(Stdio::from(stdout_file))
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn rubash");
    let start = Instant::now();
    let status = loop {
        match child.try_wait().expect("poll rubash") {
            Some(status) => break Some(status),
            None => {
                if start.elapsed() > bound {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    };
    let elapsed = start.elapsed();
    let result = status.map(|status| {
        let stdout = std::fs::read_to_string(&out_path).unwrap_or_default();
        (stdout, status.code(), elapsed)
    });
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(&out_path);
    result
}

fn run_bounded(script: &str, bound: Duration) -> Option<(String, Option<i32>, Duration)> {
    run_bounded_with(env!("CARGO_BIN_EXE_rubash"), script, bound)
}

#[test]
fn sequential_short_sleeps_pay_no_wait_quantum() {
    // Relative bound, not absolute: the host's own /bin/sleep
    // overshoot varies by platform (macOS adds ~10 ms per child
    // all by itself), so the same loop runs under the system
    // shell — a blocking-wait control — and rubash must track
    // it. 300 iterations at 0.01 s: the pre-fix tax (~9-11 ms
    // per child) roughly doubles the loop's wall versus the
    // control on both Linux and macOS; post-fix the wall is the
    // control's plus this shell's own per-iteration CPU, which
    // the 1.6 budget (see the module doc) absorbs on both idle
    // and loaded hosts while the quantum stays far outside it.
    let script = "i=0\n\
                  while [ $i -lt 300 ]; do /bin/sleep 0.01; i=$((i+1)); done\n\
                  echo done\n";
    let (c_stdout, c_code, c_elapsed) =
        run_bounded_with("/bin/bash", script, Duration::from_secs(60))
            .expect("control loop exceeded the 60 s hard bound");
    assert_eq!(c_code, Some(0));
    assert_eq!(c_stdout, "done\n");
    let (stdout, code, elapsed) = run_bounded(script, Duration::from_secs(60))
        .expect("sequential short sleeps exceeded the 60 s hard bound");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "done\n");
    let budget = c_elapsed.mul_f64(1.6) + Duration::from_millis(250);
    assert!(
        elapsed <= budget,
        "300 x sleep 0.01 took {elapsed:?} vs the blocking-wait \
         control's {c_elapsed:?} (budget {budget:?}): the excess \
         is the #4332 wait quantum (~9-11 ms per child pre-fix)"
    );
}

#[test]
fn spawn_loop_pays_no_wait_quantum() {
    let script = "i=0\n\
                  while [ $i -lt 300 ]; do /bin/true; i=$((i+1)); done\n\
                  echo done\n";
    let (stdout, code, elapsed) = run_bounded(script, Duration::from_secs(20))
        .expect("spawn loop exceeded the 20 s hard bound");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "done\n");
    assert!(
        elapsed < Duration::from_secs(2),
        "300 x /bin/true took {elapsed:?}: pre-fix this loop paid \
         ~11.9 ms per spawn (the #4332 wait quantum)"
    );
}

#[test]
fn wait_paths_report_child_statuses() {
    // The waits' verdicts must survive the wait restructure:
    // foreground exit codes, background + wait (success and
    // failure), pipeline tail, and a command-substitution child.
    // /bin/sleep shapes only: /bin/true and /bin/false do not
    // exist on macOS, and `sleep notanumber` exits 1 on both
    // GNU and macOS sleep.
    let script = "/bin/sleep 0; echo a=$?\n\
                  /bin/sleep notanumber; echo b=$?\n\
                  /bin/sleep 0.05 & p=$!; wait $p; echo c=$?\n\
                  /bin/sleep notanumber & p=$!; wait $p; echo d=$?\n\
                  /bin/sleep notanumber | /bin/sleep 0; echo e=$?\n\
                  x=$(/bin/sleep 0); echo f=$?\n";
    let (stdout, code, _) = run_bounded(script, Duration::from_secs(20))
        .expect("status battery exceeded the 20 s hard bound");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "a=0\nb=1\nc=0\nd=1\ne=0\nf=0\n");
}
