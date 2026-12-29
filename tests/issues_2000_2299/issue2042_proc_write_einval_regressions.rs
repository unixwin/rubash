//! rubash#2042 item ①: a 0644-class synthetic /proc content entry
//! (`/proc/self/status`) opens for write on GNU procfs and every
//! write fails EINVAL — `echo: write error: Invalid argument`
//! (builtins/common.c:320-334 sh_chkwrite renders it in the
//! builtin's name, status 1; measured on the WSL GNU 5.3 oracle).
//! On Linux kernels where `/proc/self/status` is mode 0444, `open(..., O_WRONLY)`
//! fails with `EACCES` (`Permission denied`) at redirect time instead of
//! reaching `write()`; we detect the host kernel behavior so the pin stays
//! accurate on both 0644/Windows and 0444 Linux runners.
//!
//! In the EACCES branches the failed redirect's status and the script's
//! final status are asserted separately: a failed `exec` redirect leaves
//! the command at status 1, but the (non-POSIX) shell continues, so the
//! script's final status is its last command's — 0 (CodeRabbit Major on
//! #4409). The last test below pins the same split with a redirect
//! target whose `open()` fails on every host, so the semantics stay
//! covered even on runners whose /proc takes the EINVAL branch.

use std::process::Command;

fn run(script: &str) -> (String, String, i32) {
    let out = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .output()
        .expect("spawn rubash");
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        out.status.code().unwrap_or(-1),
    )
}

const ENTRY: &str = "/proc/self/status";

/// Match the redirect's open flags. On a read-only procfs, O_TRUNC
/// can fail with EROFS before the kernel checks write permission.
fn proc_open_error(truncate: bool) -> Option<&'static str> {
    #[cfg(unix)]
    {
        let err = std::fs::OpenOptions::new()
            .write(true)
            .truncate(truncate)
            .open(ENTRY)
            .err()?;
        match err.kind() {
            std::io::ErrorKind::PermissionDenied => Some("Permission denied"),
            std::io::ErrorKind::ReadOnlyFilesystem => Some("Read-only file system"),
            _ => None,
        }
    }
    #[cfg(not(unix))]
    {
        let _ = truncate;
        None
    }
}

#[test]
fn issue2042_direct_write_fails_einval_in_the_builtins_name() {
    for op in [">", ">>"] {
        let script = format!("echo hi {op} {ENTRY}");
        let (stdout, stderr, code) = run(&script);
        assert_eq!(code, 1, "script: {script} stderr: {stderr}");
        if let Some(expected) = proc_open_error(op == ">") {
            assert!(
                stderr.contains(expected),
                "script: {script} stderr: {stderr}"
            );
        } else {
            assert!(
                stderr.contains("echo: write error: Invalid argument"),
                "script: {script} stderr: {stderr}"
            );
        }
        assert_eq!(stdout, "");
    }
    let (stdout, stderr, code) = run(&format!("echo hi > {ENTRY}; echo rc=$?"));
    assert_eq!(code, 0, "stderr: {stderr}");
    assert_eq!(stdout.trim(), "rc=1", "stdout: {stdout} stderr: {stderr}");
}

#[test]
fn issue2042_bound_fd_write_fails_einval_read_serves_snapshot() {
    let (stdout, stderr, code) = run(&format!(
        "exec 3<>{ENTRY}; head -1 <&3 > /dev/null; echo hi >&3; echo wrc=$?; head -1 <&3 | cut -c1-4"
    ));
    if let Some(expected) = proc_open_error(false) {
        assert_eq!(code, 0, "stderr: {stderr}");
        assert!(stderr.contains(expected), "stderr: {stderr}");
        assert!(
            stdout.contains("wrc=1"),
            "stdout: {stdout} stderr: {stderr}"
        );
        return;
    }
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(
        stderr.contains("echo: write error: Invalid argument"),
        "stderr: {stderr}"
    );
    assert!(stdout.contains("wrc=1"), "stdout: {stdout}");
}

#[test]
fn issue2042_exec_output_bind_fails_einval_no_phantom_file() {
    let (stdout, stderr, code) = run(&format!(
        "cd \"$TMPDIR\"; cd - > /dev/null 2>&1; exec 3>{ENTRY}; echo x >&3; echo wrc=$?; test ! -e proc/self/status && echo nophantom"
    ));
    if let Some(expected) = proc_open_error(true) {
        assert_eq!(code, 0, "stderr: {stderr}");
        assert!(stderr.contains(expected), "stderr: {stderr}");
        assert!(
            stdout.contains("wrc=1"),
            "stdout: {stdout} stderr: {stderr}"
        );
        return;
    }
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(
        stdout.contains("wrc=1"),
        "stdout: {stdout} stderr: {stderr}"
    );
    assert!(stdout.contains("nophantom"), "stdout: {stdout}");
}

#[test]
fn issue2042_dup_of_the_binding_keeps_the_class() {
    let (stdout, stderr, code) = run(&format!(
        "exec 3>{ENTRY}; exec 4>&3; echo hi >&4; echo wrc=$?"
    ));
    if let Some(expected) = proc_open_error(true) {
        assert_eq!(code, 0, "stderr: {stderr}");
        assert!(stderr.contains(expected), "stderr: {stderr}");
        assert!(
            stdout.contains("wrc=1"),
            "stdout: {stdout} stderr: {stderr}"
        );
        return;
    }
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(
        stderr.contains("echo: write error: Invalid argument"),
        "stderr: {stderr}"
    );
    assert!(stdout.contains("wrc=1"), "stdout: {stdout}");
}

#[test]
fn issue2042_exec_redirect_failure_splits_status_host_independently() {
    // Host-independent injection of the EACCES-branch semantics: the
    // /proc cases only take that branch on 0444 kernels, so pin the
    // split — failed redirect reports 1, the shell continues, the
    // script's final status is the last command's — against a target
    // whose open() fails for every user on every host: a directory
    // cannot be opened for writing (EISDIR).
    let dir = std::env::temp_dir().join(format!("rubash-2042-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    let target = dir.to_string_lossy().replace('\\', "/");
    let (stdout, stderr, code) = run(&format!(
        "exec 3>{target}; echo rc=$?; echo hi >&3; echo wrc=$?"
    ));
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(code, 0, "stderr: {stderr}");
    assert!(
        stdout.contains("rc=1"),
        "the failed redirect itself reports status 1, stdout: {stdout} stderr: {stderr}"
    );
    assert!(
        stdout.contains("wrc=1"),
        "the unbound fd stays unbound, stdout: {stdout} stderr: {stderr}"
    );
    #[cfg(unix)]
    assert!(stderr.contains("Is a directory"), "stderr: {stderr}");
    #[cfg(not(unix))]
    assert!(!stderr.is_empty(), "stderr: {stderr}");
}
