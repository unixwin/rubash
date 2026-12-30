//! A persistent dup (`exec 6>&5`) creates a kernel descriptor of its own.
//! GNU dup2's the source onto the number (redir.c:1193) and `exec 6>&-`
//! closes that number (redir.c:1267 close_buffered_fd), so the last close
//! is what gives a pipe's reader its end of file. The placed descriptor
//! used to survive the close, and the reader waited forever.
#![cfg(unix)]

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Run `script` in its own scratch directory; `None` means it hung.
fn run(tag: &str, script: &str) -> Option<String> {
    let dir = std::env::temp_dir().join(format!("rubash-dup-close-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    let out = dir.join("stdout");
    let mut child = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .current_dir(&dir)
        .args(["-c", script])
        .stdin(Stdio::null())
        .stdout(std::fs::File::create(&out).expect("create stdout file"))
        .spawn()
        .expect("run rubash");
    let deadline = Instant::now() + Duration::from_secs(10);
    let finished = loop {
        if child.try_wait().expect("wait for rubash").is_some() {
            break true;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            break false;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let text = std::fs::read_to_string(&out).expect("read stdout file");
    let _ = std::fs::remove_dir_all(&dir);
    finished.then_some(text)
}

#[test]
fn closing_a_dup_of_a_coproc_writer_ends_the_coproc() {
    let script = "coproc C { cat; }; exec 3>&${C[1]}; exec {C[1]}>&-; exec 3>&-; wait; echo end";
    assert_eq!(run("coproc", script).as_deref(), Some("end\n"));
}

#[test]
fn closing_a_dup_of_a_fifo_writer_ends_the_reader() {
    let script = "mkfifo ff; cat ff & exec 5>ff; exec 6>&5; echo a >&6; \
                  exec 5>&-; echo b >&6; exec 6>&-; wait; echo end";
    assert_eq!(run("fifo", script).as_deref(), Some("a\nb\nend\n"));
}

/// Checks what 6 names, not that 6 is free: rubash may reuse the number.
#[cfg(target_os = "linux")]
#[test]
fn closing_a_dup_closes_its_kernel_descriptor() {
    let script = "exec 5>o; exec 6>&5; readlink /proc/$$/fd/6 | grep -c '/o$'; \
                  exec 6>&-; readlink /proc/$$/fd/6 | grep -c '/o$'; echo still >&5; cat o";
    assert_eq!(run("proc", script).as_deref(), Some("1\n0\nstill\n"));
}
