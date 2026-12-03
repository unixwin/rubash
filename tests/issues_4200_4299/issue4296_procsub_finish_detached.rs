//! Issue rubash#4296: the shell-exit sweep (FinishPass duties calling
//! `close_all_persistent_output_process_substitutions`) used to run each
//! deferred persistent output procsub body synchronously on the exiting
//! thread, so a script ending right after `exec > >(sleep 30)` froze for
//! the body's whole lifetime (31.2s measured unpatched). GNU bash forks
//! the reader at substitution time, so its exit never waits for the body
//! (~2ms for the same shape). The exit sweep now hands the body to a
//! detached re-exec of the shell binary and returns at once; mid-session
//! closes keep the exact synchronous delivery, so the #1336/#652 stream
//! still lands in full.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rubash-issue4296-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

struct Run {
    code: Option<i32>,
    elapsed: Duration,
    stdout: String,
}

/// Run `script` as a script file in `dir` and time the shell process
/// itself. Stdout/stderr go to files, never pipes: a detached procsub
/// body inherits the shell's stdio, and a pipe would not see EOF until
/// that body exits, faking the very hang this pin measures.
fn run_script(dir: &Path, script: &str) -> Run {
    std::fs::write(dir.join("case.sh"), script).expect("write case.sh");
    let stdout_file = std::fs::File::create(dir.join("stdout.txt")).expect("create stdout file");
    let stderr_file = std::fs::File::create(dir.join("stderr.txt")).expect("create stderr file");
    let start = Instant::now();
    let mut child = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("case.sh")
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::from(stdout_file))
        .stderr(Stdio::from(stderr_file))
        .spawn()
        .expect("spawn rubash");
    let status = child.wait().expect("wait for rubash");
    Run {
        code: status.code(),
        elapsed: start.elapsed(),
        stdout: std::fs::read_to_string(dir.join("stdout.txt")).unwrap_or_default(),
    }
}

#[test]
fn issue4296_exit_does_not_wait_for_procsub_body() {
    let dir = scratch("bounded");
    let run = run_script(&dir, "exec > >(sleep 20)\n");
    assert_eq!(run.code, Some(0));
    // Unpatched, the exit waits out the whole body: 11.97s measured for
    // a `sleep 10` body (31.2s for `sleep 30`). With the fix the shell
    // exits as soon as the body is handed off: 0.01s idle, ~1s under
    // load, one 5.6s outlier on a contended machine. The 10s bound sits
    // halfway to the unpatched floor (~22s at this body length) and
    // well above every fixed-side observation.
    assert!(
        run.elapsed < Duration::from_secs(10),
        "exit took {:?}; it must not wait for the procsub body",
        run.elapsed
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue4296_exit_still_delivers_procsub_stream() {
    let dir = scratch("deliver");
    let run = run_script(
        &dir,
        "exec > >(cat > log.txt)\necho alpha\necho beta\necho gamma\n",
    );
    assert_eq!(run.code, Some(0));
    // The detached body may finish just after the shell exits (#652: the
    // stream must not be lost), so poll briefly for the complete log.
    let log = dir.join("log.txt");
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut content = String::new();
    while Instant::now() < deadline {
        content = std::fs::read_to_string(&log).unwrap_or_default();
        if content == "alpha\nbeta\ngamma\n" {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(content, "alpha\nbeta\ngamma\n");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue4296_mid_session_close_still_synchronous() {
    let dir = scratch("sync");
    let run = run_script(
        &dir,
        "exec 3> >(cat > log3.txt)\necho hello >&3\nexec 3>&-\necho closed\n",
    );
    assert_eq!(run.code, Some(0));
    assert_eq!(run.stdout, "closed\n");
    // No polling: a mid-session close delivers synchronously, so the log
    // is already complete the moment the shell process is gone.
    let content = std::fs::read_to_string(dir.join("log3.txt")).expect("read log3");
    assert_eq!(content, "hello\n");
    let _ = std::fs::remove_dir_all(&dir);
}
