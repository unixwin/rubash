//! Reading a file into a variable without the extra work around the
//! open: `$(< file)` neither stats the operand before opening it nor
//! reads the process limits at the fork boundary (the `ulimit` builtin
//! journals what it overwrites instead), and `read v < file` does not
//! probe the input a second time. These pin what those shortcuts must
//! keep.
//!
//! GNU: subst.c command_substitute -> optimize_cat_file ->
//! builtins/evalstring.c open_redir_file (a plain open(2), the read
//! reports what follows); redir.c do_redirections opens each
//! redirection once; a `ulimit` inside a fork boundary dies with the
//! child. Expectations are the stdout and exit status of bash 5.3.20
//! script files.

#![cfg(target_os = "linux")]

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn check(script: &str, expected: &str) {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir: PathBuf =
        std::env::temp_dir().join(format!("rubash-comsubfile-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    std::fs::write(dir.join("probe.sh"), script).expect("write script");
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("probe.sh")
        .current_dir(&dir)
        .env("LC_ALL", "C.UTF-8")
        .env("TMPDIR", &dir)
        .stdin(Stdio::null())
        .output()
        .expect("run rubash");
    let _ = std::process::Command::new("chmod")
        .args(["-R", "u+rwx"])
        .arg(&dir)
        .status();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        expected,
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn comsub_file_operand_kinds() {
    check(
        r#"printf 'hello\n\n' > f; mkdir d; ln -s f lnk; ln -s gone dangling
for t in f lnk d d/ nosuch f/ dangling /dev/null; do v=$(<"$t"); printf '%s %s <%s>\n' "$t" "$?" "$v"; done
"#,
        "f 0 <hello>\nlnk 0 <hello>\nd 0 <>\nd/ 0 <>\nnosuch 1 <>\nf/ 1 <>\ndangling 1 <>\n/dev/null 0 <>\n",
    );
}

#[test]
fn comsub_unreadable_directory_reports_the_open_failure() {
    // Root opens a mode-000 directory, so both shells print the same
    // there; the message is only pinned for an ordinary user.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    check(
        r#"mkdir -m 000 nd
v=$(<nd) 2>/dev/null; echo "$? <$v>"
{ v=$(<nd); } 2>err; echo "$?"; sed 's/.*line [0-9]*: //' err
"#,
        "1 <>\n1\nnd: Permission denied\n",
    );
}

#[test]
fn ulimit_dies_with_each_fork_boundary() {
    check(
        r#"ulimit -Sn 500
( ulimit -Sn 100; ( ulimit -Sn 60; ulimit -n ); ulimit -n ); ulimit -n
v=$(ulimit -Sn 90; ulimit -Sn 80; ulimit -n); echo "$v $(ulimit -n)"
( ulimit -c 0; ulimit -Sn 70; ulimit -c; ulimit -n ); ulimit -n
ulimit -Sn 400; v=$(ulimit -Sn 50; ulimit -n); echo "$v $(ulimit -n)"
{ ulimit -Sn 40; ulimit -n; } | cat; ulimit -n
for i in 1 2; do ( ulimit -Sn 30; ulimit -n ); ulimit -Sn 300; ulimit -n; done
( ulimit -Sn 20; exit 3 ); echo "$? $(ulimit -n)"
"#,
        "60\n100\n500\n80 500\n0\n70\n500\n50 400\n40\n400\n30\n300\n30\n300\n3 300\n",
    );
}

#[test]
fn read_from_a_redirected_file_keeps_redirect_failures() {
    check(
        r#"printf 'one two\n' > f
read a b < f; echo "$? $a/$b"
read v < nosuch 2>/dev/null; echo "$? <${v-unset}>"
read v < f 3< nosuch 2>/dev/null; echo "$? <${v-unset}>"
read v < f < f; echo "$? $v"
read v > out < f; echo "$? $v"; wc -c < out
exec 3<f; read v <&3; echo "$? $v"
read v < <(echo sub); echo "$? $v"
"#,
        "0 one/two\n1 <unset>\n1 <unset>\n0 one two\n0 one two\n0\n0 one two\n0 sub\n",
    );
}
