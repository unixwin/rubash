//! `compound <>file` opens the file O_RDWR on fd 0 (GNU redir.c:924
//! r_input_output), so the body can write through `>&0` at the offset its
//! reads left. The compound bind used to stage a read-only text copy and
//! the write failed with `0: Bad file descriptor`.

use std::process::{Command, Stdio};

fn check(tag: &str, script: &str, expected: &str) {
    let dir = std::env::temp_dir().join(format!("rubash-compound-rw-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    let out = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .current_dir(&dir)
        .args(["-c", script])
        .stdin(Stdio::null())
        .output()
        .expect("run rubash");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(String::from_utf8_lossy(&out.stderr), "", "{script}");
    assert_eq!(String::from_utf8_lossy(&out.stdout), expected, "{script}");
}

#[test]
fn group_writes_after_its_read() {
    check(
        "group",
        "echo abc >o; { read -r x; echo def >&0; } <>o; cat o",
        "abc\ndef\n",
    );
}

#[test]
fn subshell_writes_after_its_read() {
    check(
        "subshell",
        "echo abc >o; (read -r x; echo def >&0) <>o; cat o",
        "abc\ndef\n",
    );
}

#[test]
fn loop_and_if_write_to_fd_0() {
    check(
        "loop",
        "for i in 1 2; do echo $i >&0; done <>o; cat o; \
         if read -r x; then echo $x$x 1>&0; fi 0<>o; cat o",
        "1\n2\n1\n11\n",
    );
}

#[test]
fn plain_input_still_refuses_writes() {
    let script = "echo abc >o; { echo def >&0; } <o 2>/dev/null || echo refused; cat o";
    check("input", script, "refused\nabc\n");
}
