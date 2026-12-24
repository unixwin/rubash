//! The descriptor table must already cover the high-fd band when the shell
//! thread starts. Growing it later, with the table shared between threads,
//! blocks in the kernel's `synchronize_rcu` for 13-50 ms.
#![cfg(target_os = "linux")]

use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};

/// Spawn `rubash` with no inherited non-CLOEXEC descriptors above stderr.
///
/// Test harnesses such as `cargo nextest` may leave extra descriptors open
/// without `FD_CLOEXEC`; `rubash`'s startup `adopt_inherited_fds` legitimately
/// parks adopted copies at `255`, `254`, ... which would both mask whether
/// `presize_descriptor_table` grew `FDSize` and look like a leaked fd 255. Marking
/// inherited non-CLOEXEC fds `>= 3` as `FD_CLOEXEC` in `pre_exec` keeps Rust's
/// own CLOEXEC exec-error pipe intact while isolating the child to fds 0..=2.
fn rubash_clean_fds(script: &str) -> std::process::Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rubash"));
    cmd.args(["-c", script])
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
            Ok(())
        });
    }
    cmd.output().unwrap()
}

#[test]
fn fd_table_is_grown_before_the_shell_thread_starts() {
    // Builtins only, and a read-only stdin: nothing here moves a descriptor
    // high, so the size seen is the one startup left behind.
    let script =
        "while read -r k v; do case $k in FDSize:) echo \"$v\";; esac; done < /proc/$$/status";
    let output = rubash_clean_fds(script);
    let size: u32 = String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse()
        .unwrap();
    assert!(size >= 256, "FDSize {size}: the first high dup2 will stall");
}

#[test]
fn growing_the_fd_table_leaves_no_descriptor_behind() {
    let output = rubash_clean_fds("for f in /proc/$$/fd/*; do echo \"${f##*/}\"; done");
    let fds = String::from_utf8_lossy(&output.stdout);
    assert!(!fds.lines().any(|fd| fd == "255"), "leaked fd 255: {fds}");
}
