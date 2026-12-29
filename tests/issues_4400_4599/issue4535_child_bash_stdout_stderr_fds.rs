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

fn run_rubash_in_dir(dir: &std::path::Path, script: &str) -> std::process::Output {
    let bin = env!("CARGO_BIN_EXE_rubash");
    let bin_escaped = bin.replace('\\', "/");
    let full = script.replace("__RUBASH__", &bin_escaped);
    Command::new(bin)
        .arg("-c")
        .arg(full)
        .current_dir(dir)
        .stdin(Stdio::null())
        .output()
        .expect("run rubash")
}

fn fresh_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("rubash-issue4535-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

/// rubash#4599 rework item 1: a numbered dup whose source is a stdio
/// slot bound EARLIER IN THE SAME redirect list must copy that
/// binding — `>bound.txt 3>&1` makes fd 3 a dup of the file, not of
/// the process stdout (GNU redir.c:237: one ordered walk). The
/// pre-fix Windows stamp in deliver_numbered_dup resolved fd 1
/// through `FdWriteEndpoint::Stdout::standard_backing()` (the process
/// stdout) because the walk never records stdio-slot bindings, so
/// the child's `>&3` writes escaped the file onto the real stdout.
#[test]
fn issue4535_child_dup_of_fd1_bound_to_file_earlier_in_same_list() {
    let dir = fresh_dir("fd1bind");
    let out = run_rubash_in_dir(&dir, "\"__RUBASH__\" -c 'echo filed >&3' >bound.txt 3>&1\n");
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "",
        "fd 3 must copy fd 1's in-list file binding, not the process stdout"
    );
    let filed = std::fs::read_to_string(dir.join("bound.txt")).expect("bound.txt contents");
    assert_eq!(filed, "filed\n");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Mirror of the fd-1 pin for the stderr slot: `2>bound.txt 3>&2`.
#[test]
fn issue4535_child_dup_of_fd2_bound_to_file_earlier_in_same_list() {
    let dir = fresh_dir("fd2bind");
    let out = run_rubash_in_dir(
        &dir,
        "\"__RUBASH__\" -c 'echo erred >&3' 2>bound.txt 3>&2\n",
    );
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "",
        "fd 3 must copy fd 2's in-list file binding, not the process stderr"
    );
    let filed = std::fs::read_to_string(dir.join("bound.txt")).expect("bound.txt contents");
    assert_eq!(filed, "erred\n");
    let _ = std::fs::remove_dir_all(&dir);
}

fn run_rubash_deadline(
    script: &str,
    deadline: std::time::Duration,
) -> Option<std::process::Output> {
    let bin = env!("CARGO_BIN_EXE_rubash");
    let bin_escaped = bin.replace('\\', "/");
    let full = script.replace("__RUBASH__", &bin_escaped);
    let mut child = Command::new(bin)
        .arg("-c")
        .arg(full)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn rubash");
    let started = std::time::Instant::now();
    loop {
        if child.try_wait().expect("try_wait").is_some() {
            return Some(child.wait_with_output().expect("collect output"));
        }
        if started.elapsed() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}

/// rubash#4599 rework item 2: capture-pipe large-output deadlock
/// probe. A foreground child writes ~20000 lines through a
/// capture-bound fd 3 (`{ ... >&3; } 3>&1` inside `$(...)`). The
/// capture pipe's write end is the BG_CAPTURE pipe
/// (capture_bound_stdout_write_end), whose read end is drained only
/// at capture write points, when a registered background writer is
/// retired, or when the capture scope ends — a foreground child's
/// wait drains nothing, so output past the pipe's kernel buffer
/// would wedge the child against the parent's wait. The probe
/// carries its own 30s deadline so a wedge fails fast instead of
/// hanging the suite; on a healthy build it asserts the captured
/// length byte-for-byte.
#[test]
fn issue4535_capture_bound_fd3_large_output_completes() {
    const LINES: usize = 20_000;
    let script = format!(
        "x=$( {{ \"__RUBASH__\" -c 'i=0; while [ $i -lt {LINES} ]; do echo \"line$i\"; i=$((i+1)); done' >&3; }} 3>&1 )\nprintf 'len=%s\\n' \"${{#x}}\"\n"
    );
    let out = run_rubash_deadline(&script, std::time::Duration::from_secs(30))
        .expect("capture-bound fd 3 large output did not finish within 30s (deadlock)");
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    // $() strips trailing newlines: the capture holds every line's
    // bytes minus the final newline.
    let expected: usize = (0..LINES)
        .map(|i| format!("line{i}\n").len())
        .sum::<usize>()
        - 1;
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!("len={expected}\n")
    );
}

/// rubash#4599 rework item 2, background-writer variant: the
/// foreground probe above can ride the live capture stream, so this
/// variant forces the BG_CAPTURE pipe itself — a BACKGROUND child
/// whose stdout is a capture-bound fd 3 (`exec 3>&1` inside `$(...)`,
/// then `... >&3 &`), with the shell parked in `wait`. The BG pipe
/// is drained only at capture write points, when a registered
/// writer is retired (reaped), or at scope end; a writer blocked on
/// a full pipe is never reaped, so without a concurrent drain this
/// shape wedges: child blocked in write, parent blocked in wait.
/// Same 30s deadline discipline as the foreground probe.
#[test]
fn issue4535_capture_bound_fd3_background_large_output_completes() {
    const LINES: usize = 20_000;
    let script = format!(
        "x=$( exec 3>&1; \"__RUBASH__\" -c 'i=0; while [ $i -lt {LINES} ]; do echo \"line$i\"; i=$((i+1)); done' >&3 & wait )\nprintf 'len=%s\\n' \"${{#x}}\"\n"
    );
    let out = run_rubash_deadline(&script, std::time::Duration::from_secs(30))
        .expect("capture-bound fd 3 background large output did not finish within 30s (deadlock)");
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let expected: usize = (0..LINES)
        .map(|i| format!("line{i}\n").len())
        .sum::<usize>()
        - 1;
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!("len={expected}\n")
    );
}

/// rubash#4719: interleaved writes through fd 1 and an in-list dup `3>&1`
/// targeting the same file (`>out.txt 3>&1`) must share one kernel file
/// description and file offset, preserving exact write order (`one\ntwo\nthree\n`).
#[test]
fn issue4719_child_interleaved_fd1_and_fd3_dup_share_file_offset() {
    let dir = fresh_dir("fd1sharedoffset");
    let out = run_rubash_in_dir(
        &dir,
        "\"__RUBASH__\" -c 'echo one; echo two >&3; echo three' >out.txt 3>&1\n",
    );
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "");
    let filed = std::fs::read_to_string(dir.join("out.txt")).expect("out.txt contents");
    assert_eq!(filed, "one\ntwo\nthree\n");
    let _ = std::fs::remove_dir_all(&dir);
}

/// rubash#4719: stderr twin — interleaved writes through fd 2 and `3>&2`
/// (`2>out.txt 3>&2`) must share the same kernel file offset.
#[test]
fn issue4719_child_interleaved_fd2_and_fd3_dup_share_file_offset() {
    let dir = fresh_dir("fd2sharedoffset");
    let out = run_rubash_in_dir(
        &dir,
        "\"__RUBASH__\" -c 'echo one >&2; echo two >&3; echo three >&2' 2>out.txt 3>&2\n",
    );
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
    let filed = std::fs::read_to_string(dir.join("out.txt")).expect("out.txt contents");
    assert_eq!(filed, "one\ntwo\nthree\n");
    let _ = std::fs::remove_dir_all(&dir);
}

/// The reported #4719 command is a brace group. Its builtins use the
/// current shell's redirected descriptors, with no child shell involved.
#[test]
fn issue4719_brace_group_interleaved_fd1_and_fd3_share_file_offset() {
    let dir = fresh_dir("groupfd1sharedoffset");
    let out = run_rubash_in_dir(
        &dir,
        "{ echo one; echo two >&3; echo three; } >out.txt 3>&1\n",
    );
    let bytes = std::fs::read(dir.join("out.txt"));
    let _ = std::fs::remove_dir_all(&dir);
    assert!(out.status.success(), "{out:?}");
    assert!(out.stdout.is_empty(), "{out:?}");
    assert!(out.stderr.is_empty(), "{out:?}");
    assert_eq!(bytes.expect("out.txt contents"), b"one\ntwo\nthree\n");
}
