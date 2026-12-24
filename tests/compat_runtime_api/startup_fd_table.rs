//! The descriptor table must already cover the high-fd band when the shell
//! thread starts. Growing it later, with the table shared between threads,
//! blocks in the kernel's `synchronize_rcu` for 13-50 ms.
#![cfg(target_os = "linux")]

use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};

/// Run `script` in a `rubash` forked from `sh`, after a line with the table
/// size such a fork starts from. A descriptor table never shrinks, so closing
/// high descriptors in this process's own child would leave a large table
/// behind; the kernel sizes a forked copy by the descriptors still open, and
/// the inherited ones are gone once `sh` has started.
fn rubash_with_small_table(script: &str) -> std::process::Output {
    let mut cmd = Command::new("/bin/sh");
    cmd.args([
        "-c",
        "grep FDSize /proc/self/status; \"$0\" -c \"$1\"; exit $?",
    ])
    .args([env!("CARGO_BIN_EXE_rubash"), script])
    .stdin(Stdio::from(std::fs::File::open("/dev/null").unwrap()));
    unsafe {
        cmd.pre_exec(|| {
            let max_fd = libc::sysconf(libc::_SC_OPEN_MAX);
            let limit = if max_fd > 3 {
                (max_fd as libc::c_int).min(4096)
            } else {
                1024
            };
            for fd in 3..limit {
                let flags = libc::fcntl(fd, libc::F_GETFD);
                if flags >= 0 && (flags & libc::FD_CLOEXEC) == 0 {
                    let _ = libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC);
                }
            }
            // Slot 255 needs a limit of 256; raise a lower soft limit.
            let mut limits = std::mem::zeroed::<libc::rlimit>();
            if libc::getrlimit(libc::RLIMIT_NOFILE, &mut limits) == 0 && limits.rlim_cur < 256 {
                limits.rlim_cur = limits.rlim_max.min(256);
                libc::setrlimit(libc::RLIMIT_NOFILE, &limits);
            }
            Ok(())
        });
    }
    cmd.output().unwrap()
}

#[test]
fn fd_table_is_grown_before_the_shell_thread_starts() {
    let mut limits = unsafe { std::mem::zeroed::<libc::rlimit>() };
    unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limits) };
    if limits.rlim_max < 256 {
        eprintln!("skipped: the hard descriptor limit forbids slot 255");
        return;
    }
    // Builtins only, and a read-only stdin: nothing here moves a descriptor
    // high, so the size seen is the one startup left behind.
    let script =
        "while read -r k v; do case $k in FDSize:) echo \"$v\";; esac; done < /proc/$$/status";
    let output = rubash_with_small_table(script);
    let text = String::from_utf8_lossy(&output.stdout);
    let sizes: Vec<u32> = text
        .lines()
        .map(|line| line.trim_start_matches("FDSize:").trim().parse().unwrap())
        .collect();
    let [before, after] = sizes[..] else {
        panic!("expected two sizes: {text}");
    };
    if before >= 256 {
        eprintln!("skipped: a fresh child already has {before} slots");
        return;
    }
    assert!(
        after >= 256,
        "FDSize {after}: the first high dup2 will stall"
    );
}

#[test]
fn growing_the_fd_table_leaves_no_descriptor_behind() {
    let output = rubash_with_small_table("for f in /proc/$$/fd/*; do echo \"${f##*/}\"; done");
    let fds = String::from_utf8_lossy(&output.stdout);
    assert!(fds.lines().any(|fd| fd == "0"), "no listing: {fds}");
    assert!(!fds.lines().any(|fd| fd == "255"), "leaked fd 255: {fds}");
}
