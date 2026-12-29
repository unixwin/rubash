//! `read x < file` opens the file once. GNU opens each redirection once
//! (redir.c:237 do_redirections, :949 do_redirection_internal ->
//! redir_open); rubash's reject gate opened and closed the target and
//! `read` then opened it again.

#![cfg(target_os = "linux")]

use std::ffi::CString;
use std::path::PathBuf;
use std::process::{Command, Output};

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rubash-read-once-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

fn run_in(dir: &PathBuf, script: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .current_dir(dir)
        .env_remove("BASH_ENV")
        .env("LC_ALL", "C")
        .output()
        .expect("run rubash")
}

/// Runs `script` and counts the opens of `dir/data` through inotify.
fn opens_of_data(dir: &PathBuf, script: &str) -> (usize, Output) {
    let path = CString::new(dir.join("data").to_str().expect("utf-8 path")).expect("c path");
    // SAFETY: plain libc calls on a descriptor and a buffer owned here.
    let watch = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
    assert!(watch >= 0, "inotify_init1");
    // IN_CLOSE keeps consecutive opens from merging into one event.
    let mask = libc::IN_OPEN | libc::IN_CLOSE;
    assert!(unsafe { libc::inotify_add_watch(watch, path.as_ptr(), mask) } >= 0);
    let output = run_in(dir, script);
    let mut opens = 0;
    let mut buffer = [0u8; 4096];
    loop {
        let read = unsafe { libc::read(watch, buffer.as_mut_ptr().cast(), buffer.len()) };
        if read <= 0 {
            break;
        }
        let mut at = 0;
        while at < read as usize {
            let field =
                |from: usize| u32::from_ne_bytes(buffer[from..from + 4].try_into().expect("field"));
            opens += usize::from(field(at + 4) & libc::IN_OPEN != 0);
            at += std::mem::size_of::<libc::inotify_event>() + field(at + 12) as usize;
        }
    }
    unsafe { libc::close(watch) };
    (opens, output)
}

#[test]
fn read_opens_its_input_file_once() {
    let dir = scratch("count");
    std::fs::write(dir.join("data"), "one\ntwo\n").expect("write data");
    for script in [
        "read x < data; echo \"$x\"",
        "read -r x < data; echo \"$x\"",
        "read x 0< data; echo \"$x\"",
        "n=data; read x < \"$n\"; echo \"$x\"",
    ] {
        let (opens, output) = opens_of_data(&dir, script);
        assert_eq!(String::from_utf8_lossy(&output.stdout), "one\n", "{script}");
        assert_eq!(String::from_utf8_lossy(&output.stderr), "", "{script}");
        assert_eq!(opens, 1, "opens for {script}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Shell function printing how many of the shell's descriptors are `$1`.
const COUNT_FDS: &str = "count() { local n=0 f; for f in /proc/$$/fd/*; do \
     [ \"$f\" -ef \"$1\" ] && n=$((n+1)); done; echo \"$n\"; }\n";

/// The gate's open file goes unused when `read` fails first or reads
/// another descriptor; it must still close with that command. The very
/// next command lists the descriptors: a later one would close it anyway.
#[test]
fn unread_input_file_is_closed_with_the_command() {
    let dir = scratch("close");
    std::fs::write(dir.join("data"), "one\n").expect("write data");
    let output = run_in(
        &dir,
        "exec 9<<<nine\n\
         read 1bad < data; ls -l /proc/$$/fd | grep -c data\n\
         read -t 0 -u 9 < data; ls -l /proc/$$/fd | grep -c data\n\
         read -u 9 x < data; ls -l /proc/$$/fd | grep -c data\n\
         read y < data; echo \"$x $y\"; printf 'new\\n' > data; read y < data; echo \"$y\"\n",
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "0\n0\n0\nnine one\nnew\n"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// GNU undoes the redirection after the command (redir.c:1296
/// add_undo_redirect); no copy of the shell's own stdin may remain.
#[test]
fn read_leaves_one_descriptor_on_the_shells_stdin() {
    let dir = scratch("stdin");
    std::fs::write(dir.join("data"), "one\n").expect("write data");
    std::fs::write(dir.join("in"), "a\nb\n").expect("write in");
    let script = format!(
        "{COUNT_FDS}exec < in\ncount in; read x < data; count in; \
         read y < data; count in; read z; echo \"$x $y $z\"\n"
    );
    let output = run_in(&dir, &script);
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "1\n1\n1\none one a\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    let _ = std::fs::remove_dir_all(&dir);
}
