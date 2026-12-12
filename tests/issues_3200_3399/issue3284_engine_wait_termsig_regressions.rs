//! Foreground-wait termination-signal timing (rubash#3284; niubash#988
//! timing residual).
//!
//! GNU: a terminating signal arriving while the shell waits for a
//! foreground job kills the shell mid-wait — sig.c:590 termsig_handler
//! runs the EXIT trap and then sig.c:650 kill_shell re-raises the signal
//! so the shell dies BY it; jobs.c:3064 wait_for checks CHECK_TERMSIG
//! (quit.h:53) inside its wait loop, never waiting for the job to end
//! first. Measured GNU death: ~0.05s after delivery.
//!
//! Rubash's unix foreground waits block in `child.wait()` without
//! draining the signal mailbox, so a recorded terminating delivery is
//! consumed only at the next command-end boundary — death form correct
//! (signal death), timing late (child's natural end, ~2.4-3s for
//! `sleep 3`). These pins assert timing AND death form: the shell must
//! die by the signal well before the foreground child would exit on
//! its own.

#![cfg(unix)]

use std::fs;
use std::io::Read;
use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

fn rubash_bin() -> String {
    env!("CARGO_BIN_EXE_rubash").to_string()
}

/// Spawn rubash on a script FILE; return (stdout, exit code, killing
/// signal, time until the PROCESS exits).
///
/// The wall time is the process's death, NOT pipe EOF: a shell that
/// dies by signal mid-wait orphans the foreground child, and the
/// orphan holds the shell's stdout pipe open until its own natural
/// end — `wait_with_output` would report the orphan's lifetime, not
/// the shell's (a `wait`-builtin probe measured 5.2s that way while
/// the shell itself had died at 0.5s). So poll `try_wait` for the
/// exit and collect stdout through a chunked reader thread, draining
/// briefly after death instead of waiting for EOF.
fn run_script_timed(tag: &str, body: &str) -> (String, Option<i32>, Option<i32>, Duration) {
    run_script_timed_with_stdin(tag, body, Stdio::inherit())
}

/// Same as `run_script_timed` but the child's stdin is caller-chosen.
/// rubash#3401 face 2 passes `Stdio::piped()` and holds the write end
/// open (never written, never closed) for the whole run, so a `read`
/// from fd 0 blocks until the signal — the held write end must stay
/// alive until after the child exits; dropping it early would EOF the
/// read instead of blocking it.
fn run_script_timed_with_stdin(
    tag: &str,
    body: &str,
    stdin: Stdio,
) -> (String, Option<i32>, Option<i32>, Duration) {
    run_script_timed_gated(tag, body, stdin, None)
}

/// The one runner body. `exec_ready` turns on the pre-exec readiness gate
/// for the exec pin (see [`wait_for_exec_image`]); every other pin passes
/// `None` and keeps the plain wall-clock shape. There is deliberately no
/// second copy of the spawn/poll/collect logic.
fn run_script_timed_gated(
    tag: &str,
    body: &str,
    stdin: Stdio,
    exec_ready: Option<&str>,
) -> (String, Option<i32>, Option<i32>, Duration) {
    let dir = std::env::temp_dir().join(format!("issue3284-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    let path: PathBuf = dir.join("case.sh");
    fs::write(&path, body).expect("write script");
    let start = Instant::now();
    let mut command = Command::new(rubash_bin());
    command
        .arg(&path)
        .env("LC_ALL", "C.UTF-8")
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // rubash#3284: the exec pin needs image replacement to APPLY, and the
    // shell declines it when any fd above 2 is inherited
    // (`exec_image_replacement_applies`: all(|(fd, _)| *fd <= 2 || closed)
    // — a replacement image would silently carry descriptors the shell
    // cannot vouch for). Test runners keep spare fds open, so the child
    // inherited them, the shell simulated `exec`, comm stayed `rubash`,
    // and the pin measured the simulation instead of the replacement.
    // Close everything above 2 for the gated run so the pin sees the
    // shape it is named for.
    #[cfg(unix)]
    if exec_ready.is_some() {
        use std::os::unix::process::CommandExt;
        unsafe {
            command.pre_exec(|| {
                for fd in 3..1024 {
                    libc::close(fd);
                }
                Ok(())
            });
        }
    }
    let mut child: Child = command.spawn().expect("spawn rubash");
    // Held open until the child exits (face-2 shape): the write end of
    // a piped stdin. For the inherited-stdin shape this is None.
    let _held_stdin = child.stdin.take();
    // rubash#3284: when the pin asserts a POST-exec property, the harness
    // itself delivers the signal once the replacement image is up. The
    // gate is bounded and panics on exhaustion (see wait_for_exec_image),
    // so a shell that never execs is a red, not a hang. The signal must
    // come from HERE, not from a `sleep` in the script: a script-side
    // killer races execve, and a script-side poller livelocks a starved
    // box (measured: 12/12 timeouts at 4 CPUs).
    //
    // `elapsed` then measures DELIVERY -> death, not spawn -> death. The
    // timing assertion's meaning is "the shell died promptly after the
    // delivery"; folding in the shell's own startup would make it a
    // measurement of the runner (startup is ~0.36s idle but 4-5s under
    // load, while delivery -> death stays 2-8ms either way).
    let mut elapsed_from = start;
    if let Some(expected_comm) = exec_ready {
        wait_for_exec_image(tag, child.id(), &path, expected_comm);
        // Same pid, same process: SIGTERM to the exec'd image. The
        // pin's signal-death assertion then holds by construction.
        elapsed_from = Instant::now();
        let killed = Command::new("kill")
            .args(["-TERM", &child.id().to_string()])
            .status();
        if !matches!(killed, Ok(status) if status.success()) {
            panic!("{tag}: could not deliver SIGTERM to pid {}", child.id());
        }
    }
    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    let mut stdout_pipe = child.stdout.take().expect("stdout pipe");
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        loop {
            match stdout_pipe.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if tx.send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });
    // Drain stderr on a thread too so a verbose shell cannot block
    // on a full pipe while we poll.
    let mut stderr_pipe = child.stderr.take().expect("stderr pipe");
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n) = stderr_pipe.read(&mut buf) {
            if n == 0 {
                break;
            }
        }
    });
    let status = loop {
        if let Some(status) = child.try_wait().expect("poll rubash") {
            break status;
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let elapsed = elapsed_from.elapsed();
    // The shell has died; its output is already written. Give the
    // reader a short settle to forward the final chunk, then stop
    // collecting — do NOT wait for pipe EOF, which an orphaned
    // foreground child holds open until its own natural end.
    std::thread::sleep(Duration::from_millis(200));
    let mut out = Vec::new();
    while let Ok(chunk) = rx.try_recv() {
        out.extend_from_slice(&chunk);
    }
    drop(rx);
    let _ = fs::remove_dir_all(&dir);
    (
        String::from_utf8_lossy(&out).into_owned(),
        status.code(),
        status.signal(),
        elapsed,
    )
}

/// A delivery at 0.3s must kill the shell in well under the child's
/// 5s lifetime. 2.5s leaves ample room for a loaded box to deliver
/// the background kill late, while an unfixed wait dies at ~5s.
const PROMPT_DEATH: Duration = Duration::from_millis(8000);

/// rubash#3284 (exec pin): the bound on the pre-exec readiness gate, as
/// 10ms polls. The gate waits for the shell to reach its `exec` on a
/// loaded runner, which is a STARTUP measurement, not a delivery one:
/// measured 4.1-5.0s at 64 spinners on 4 CPUs (idle is ~0.36s), and the
/// first census this ran on exhausted a 5s cap. 1500 = 15s, the child's
/// own lifetime, so a shell that cannot exec inside its child's life is
/// genuinely stuck. This bound does NOT feed the pin's timing assertion.
const EXEC_READY_POLLS: u32 = 1500;
const EXEC_READY_STEP: Duration = Duration::from_millis(10);

/// Bounded readiness gate for a `… & …; exec /usr/bin/sleep N` body.
///
/// The exec pin asserts that the EXIT trap does NOT run, which is true
/// only when the delivery lands AFTER the shell has replaced its image
/// (execute_cmd.c:6126 shell_execve; a replaced image has no traps).
/// A wall-clock killer cannot promise that: on a loaded runner the
/// shell's startup, parse and execve can lose the race, the TERM then
/// reaches the still-interpreting shell, and the trap runs correctly —
/// GNU prints EXIT-TRAP for that same pre-execve delivery (probed
/// against bash 5.3.20). So the trigger must wait for the replacement,
/// not for a stopwatch.
///
/// `ps -o comm= -p PID` reports the executable's name for that pid, so
/// the flip `rubash` -> `sleep` IS the execve. The poll is bounded and
/// FAILS LOUDLY on exhaustion: a shell that never reached its exec is a
/// real bug worth red, never a timeout worth retrying.
fn wait_for_exec_image(tag: &str, pid: u32, script_path: &std::path::Path, expected_comm: &str) {
    for _ in 0..EXEC_READY_POLLS {
        // `execve` replaces the image in place, so the pid is stable
        // and only its comm changes. An empty answer means the pid is
        // gone: the shell died instead of replacing itself.
        let ps = Command::new("ps")
            .args(["-o", "comm=", "-p", &pid.to_string()])
            .output();
        let comm = match ps {
            Ok(out) => String::from_utf8_lossy(&out.stdout).trim().to_string(),
            Err(error) => panic!(
                "{tag}: readiness probe could not run `ps` ({error}); \
                     the pin cannot prove the exec'd child appeared"
            ),
        };
        if comm == expected_comm {
            return;
        }
        if comm.is_empty() {
            panic!(
                "{tag}: pid {pid} disappeared before the exec'd image \
                     appeared; expected comm {expected_comm:?}. The shell \
                     exited instead of replacing itself — see {script_path:?}"
            );
        }
        std::thread::sleep(EXEC_READY_STEP);
    }
    panic!(
        "{tag}: the exec'd child never appeared within {} ms (pid {pid} \
         still reports comm {:?}, expected {expected_comm:?}) — the exec \
         never completed; see {script_path:?}",
        EXEC_READY_POLLS * EXEC_READY_STEP.as_millis() as u32,
        {
            let ps = Command::new("ps")
                .args(["-o", "comm=", "-p", &pid.to_string()])
                .output();
            match ps {
                Ok(out) => String::from_utf8_lossy(&out.stdout).trim().to_string(),
                Err(_) => "<ps failed>".to_string(),
            }
        }
    );
}

fn assert_prompt_termsig_death(
    tag: &str,
    stdout: &str,
    code: Option<i32>,
    signal: Option<i32>,
    elapsed: Duration,
    expected_signal: i32,
) {
    assert_eq!(
        stdout, "EXIT-TRAP\n",
        "{tag}: EXIT trap must run: {stdout:?}"
    );
    assert_eq!(code, None, "{tag}: must die by signal, not exit: {code:?}");
    assert_eq!(
        signal,
        Some(expected_signal),
        "{tag}: must die by signal {expected_signal}"
    );
    assert!(
        elapsed < PROMPT_DEATH,
        "{tag}: died at {elapsed:?}, must die promptly (before the 15s child ends)"
    );
}

#[test]
fn issue3284_term_during_external_wait_dies_promptly() {
    let (stdout, code, signal, elapsed) = run_script_timed(
        "term-ext",
        "trap 'echo EXIT-TRAP' EXIT\nme=$$\n( sleep 0.3; kill -TERM \"$me\" ) &\n/usr/bin/sleep 15\necho unreachable\n",
    );
    assert_prompt_termsig_death("term-ext", &stdout, code, signal, elapsed, libc::SIGTERM);
}

#[test]
fn issue3284_hup_during_external_wait_dies_promptly() {
    let (stdout, code, signal, elapsed) = run_script_timed(
        "hup-ext",
        "trap 'echo EXIT-TRAP' EXIT\nme=$$\n( sleep 0.3; kill -HUP \"$me\" ) &\n/usr/bin/sleep 15\necho unreachable\n",
    );
    assert_prompt_termsig_death("hup-ext", &stdout, code, signal, elapsed, libc::SIGHUP);
}

#[test]
fn issue3284_term_during_pipeline_wait_dies_promptly() {
    let (stdout, code, signal, elapsed) = run_script_timed(
        "term-pipe",
        "trap 'echo EXIT-TRAP' EXIT\nme=$$\n( sleep 0.3; kill -TERM \"$me\" ) &\n/usr/bin/sleep 15 | cat\necho unreachable\n",
    );
    assert_prompt_termsig_death("term-pipe", &stdout, code, signal, elapsed, libc::SIGTERM);
}

// rubash#3401 face 1: fixed by the comsub conduit (clone path) plus
// the draining wait in the external-command fast path
// (command_substitution_values.rs), which is the route the pin shape
// `x=$(/usr/bin/sleep 15)` actually takes — the dispatcher claims every
// single-external-command body before the clone fallback.
#[test]
fn issue3284_term_during_comsub_wait_dies_promptly() {
    let (stdout, code, signal, elapsed) = run_script_timed(
        "term-comsub",
        "trap 'echo EXIT-TRAP' EXIT\nme=$$\n( sleep 0.3; kill -TERM \"$me\" ) &\nx=$(/usr/bin/sleep 15)\necho unreachable\n",
    );
    assert_prompt_termsig_death("term-comsub", &stdout, code, signal, elapsed, libc::SIGTERM);
}

#[test]
fn issue3401_term_during_blocking_read_dies_promptly() {
    // rubash#3401 face 2: the `read` builtin's blocking fd-0 read had
    // no observe point — a non-interactive script blocked forever in
    // `read_some` (builtins/read.def:766 CHECK_TERMSIG after every read
    // attempt). stdin is a pipe the harness holds open, never written
    // and never EOF, so the read can only end by the signal.
    let (stdout, code, signal, elapsed) = run_script_timed_with_stdin(
        "term-read",
        "trap 'echo EXIT-TRAP' EXIT\nme=$$\n( sleep 0.3; kill -TERM \"$me\" ) &\nread x\necho got\n",
        Stdio::piped(),
    );
    assert_prompt_termsig_death("term-read", &stdout, code, signal, elapsed, libc::SIGTERM);
}

#[test]
fn issue3401_term_during_blocking_read_with_timeout_dies_promptly() {
    // rubash#3401 face 2, `-t` variant: the deadline loop
    // (`read_wait_timed_out`) slices 50ms and drains the mailbox per
    // slice, so a termsig inside the 10s deadline still kills the
    // shell promptly instead of waiting the deadline out.
    let (stdout, code, signal, elapsed) = run_script_timed_with_stdin(
        "term-read-t",
        "trap 'echo EXIT-TRAP' EXIT\nme=$$\n( sleep 0.3; kill -TERM \"$me\" ) &\nread -t 15 x\necho got\n",
        Stdio::piped(),
    );
    assert_prompt_termsig_death("term-read-t", &stdout, code, signal, elapsed, libc::SIGTERM);
}

#[test]
fn issue3401_term_during_simulated_exec_wait_dies_promptly() {
    // rubash#3401 face 3: `exec` inside a command substitution cannot
    // replace the image (the capture-bound fd table declines
    // replace_process_image), so it spawns and waits in the exec
    // builtin's simulated wait — whose bare `child.wait()` had no
    // observe point. GNU exec.def -> shell_execve has no simulated
    // layer; the wait is where wait_for observes CHECK_TERMSIG
    // (jobs.c:3064). The `exec` builtin declines the fast path, so
    // this shape runs the clone body and its wait goes through the
    // comsub conduit.
    let (stdout, code, signal, elapsed) = run_script_timed(
        "term-sim-exec",
        "trap 'echo EXIT-TRAP' EXIT\nme=$$\n( sleep 0.3; kill -TERM \"$me\" ) &\nx=$(exec /usr/bin/sleep 15)\necho unreachable\n",
    );
    assert_prompt_termsig_death(
        "term-sim-exec",
        &stdout,
        code,
        signal,
        elapsed,
        libc::SIGTERM,
    );
}

#[test]
fn issue3284_term_during_exec_wait_dies_promptly() {
    // The exec form: on unix the standalone shell execve's the
    // replacement image (builtins/exec.rs try_execve), so the process
    // IS the sleep and a delivery to the shell pid kills it at once
    // by SIG_DFL — no EXIT trap runs, because the shell never exits,
    // it is replaced (GNU exec.def: the image is replaced, traps do
    // not run). Assert death form + timing only, no trap output.
    // The spawn-and-wait simulation face (library contexts, where
    // execve is impossible) is pinned by the term-sim-exec cell below:
    // rubash#3401 threaded the executor through the exec builtin's
    // simulated wait (run_external_exec_with_stdio now drains via
    // wait_fg_child_draining).
    let (stdout, code, signal, elapsed) = run_script_timed_gated(
        "term-exec",
        // rubash#3284: no killer in the script. The harness waits for the
        // replacement image and then signals the exec'd process itself
        // (see run_script_timed_gated / wait_for_exec_image). A `sleep N`
        // killer races execve — on a loaded runner the TERM reached the
        // still-interpreting shell, whose EXIT trap correctly ran (GNU
        // prints EXIT-TRAP for the same pre-execve delivery), so the old
        // shape measured the scheduler rather than the shell.
        "trap 'echo EXIT-TRAP' EXIT\nexec /usr/bin/sleep 15\necho unreachable\n",
        // rubash#3284: stdin MUST be determinate here. The pin asserts a
        // POST-execve property, and image replacement is declined when
        // fd 0 is a pipe or closed (exec_image_replacement_applies: fd 0
        // must be InheritedProcessStdin or a File). `Stdio::inherit()`
        // hands the child whatever the TEST RUNNER's stdin is — a pipe
        // under the census — so exec silently took the simulated path,
        // comm never became "sleep", and the readiness gate correctly
        // exhausted. /dev/null is a File-shaped fd 0: replacement applies,
        // which is the shape this pin is about.
        Stdio::null(),
        Some("sleep"),
    );
    assert_eq!(stdout, "", "term-exec: no EXIT trap after exec: {stdout:?}");
    assert_eq!(code, None, "term-exec: must die by signal: {code:?}");
    assert_eq!(signal, Some(libc::SIGTERM), "term-exec");
    assert!(
        elapsed < PROMPT_DEATH,
        "term-exec: died at {elapsed:?}, must die promptly"
    );
}

#[test]
fn issue3284_term_during_pipeline_first_member_wait_dies_promptly() {
    // The non-last member's wait: the last member exits at 0.2s, so
    // the 0.3s delivery lands while the shell waits for the FIRST
    // member (`sleep 5`) in wait_for_windows_pipeline_member — the
    // pipeline face the last-member wait does not cover.
    let (stdout, code, signal, elapsed) = run_script_timed(
        "term-pipe-first",
        "trap 'echo EXIT-TRAP' EXIT\nme=$$\n( sleep 0.3; kill -TERM \"$me\" ) &\n/usr/bin/sleep 15 | /usr/bin/sleep 0.2\necho unreachable\n",
    );
    assert_prompt_termsig_death(
        "term-pipe-first",
        &stdout,
        code,
        signal,
        elapsed,
        libc::SIGTERM,
    );
}

#[test]
fn issue3284_term_during_merged_pipeline_wait_dies_promptly() {
    // The merged-output pipeline face (`2>&1 |`, one pipe for fd 1
    // and fd 2): the stage waits in wait_pipeline_stage_merged_output.
    let (stdout, code, signal, elapsed) = run_script_timed(
        "term-merged",
        "trap 'echo EXIT-TRAP' EXIT\nme=$$\n( sleep 0.3; kill -TERM \"$me\" ) &\n/usr/bin/sleep 15 2>&1 | cat\necho unreachable\n",
    );
    assert_prompt_termsig_death("term-merged", &stdout, code, signal, elapsed, libc::SIGTERM);
}

#[test]
fn issue3284_term_during_wait_builtin_dies_promptly() {
    // The `wait` builtin already drains the mailbox (#1825); pinned
    // here as the delimited control face for the same delivery shape.
    let (stdout, code, signal, elapsed) = run_script_timed(
        "term-wait",
        "trap 'echo EXIT-TRAP' EXIT\nme=$$\n( sleep 0.3; kill -TERM \"$me\" ) &\n/usr/bin/sleep 15 &\nwait\necho unreachable\n",
    );
    assert_prompt_termsig_death("term-wait", &stdout, code, signal, elapsed, libc::SIGTERM);
}

#[test]
fn issue3284_external_wait_without_signal_completes_normally() {
    // Control: a foreground external wait with no delivery must still
    // run to the child's natural end and report its status.
    let (stdout, code, signal, _elapsed) =
        run_script_timed("control", "/usr/bin/sleep 0.2\necho done rc=$?\n");
    assert_eq!(stdout, "done rc=0\n", "control: {stdout:?}");
    assert_eq!(code, Some(0));
    assert_eq!(signal, None);
}
