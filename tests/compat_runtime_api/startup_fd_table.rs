//! The descriptor table must already cover the high-fd band when the shell
//! thread starts. Growing it later, with the table shared between threads,
//! blocks in the kernel's `synchronize_rcu` for 13-50 ms.
#![cfg(target_os = "linux")]

use std::process::{Command, Stdio};

#[test]
fn fd_table_is_grown_before_the_shell_thread_starts() {
    // Builtins only, and a read-only stdin: nothing here moves a descriptor
    // high, so the size seen is the one startup left behind.
    let script =
        "while read -r k v; do case $k in FDSize:) echo \"$v\";; esac; done < /proc/$$/status";
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", script])
        .stdin(Stdio::from(std::fs::File::open("/dev/null").unwrap()))
        .output()
        .unwrap();
    let size: u32 = String::from_utf8_lossy(&output.stdout)
        .trim()
        .parse()
        .unwrap();
    assert!(size >= 256, "FDSize {size}: the first high dup2 will stall");
}

#[test]
fn growing_the_fd_table_leaves_no_descriptor_behind() {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", "for f in /proc/$$/fd/*; do echo \"${f##*/}\"; done"])
        .stdin(Stdio::from(std::fs::File::open("/dev/null").unwrap()))
        .output()
        .unwrap();
    let fds = String::from_utf8_lossy(&output.stdout);
    assert!(!fds.lines().any(|fd| fd == "255"), "leaked fd 255: {fds}");
}
