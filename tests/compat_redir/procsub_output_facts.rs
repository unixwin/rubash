//! GNU bash 5.3.20: subst.c:6362 process_substitute supplies a pipe to
//! redir.c:790 do_redirection_internal, including for a function call.
#![cfg(unix)]

use std::process::Command;

fn check(script: &str, expected: &[u8]) {
    let dir = std::env::temp_dir().join(format!(
        "rubash-procsub-output-{}-{}",
        std::process::id(),
        std::thread::current().name().unwrap()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .current_dir(&dir)
        .args(["-c", script])
        .output()
        .expect("run rubash");
    std::fs::remove_dir_all(dir).unwrap();
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(out.stderr.is_empty(), "{out:?}");
    assert_eq!(out.stdout, expected);
}

#[test]
fn function_call_stdout_and_fd_alias_are_pipes() {
    check(
        r#"f() {
            [ -p /dev/stdout ] && echo pipe || echo notpipe
            test -p /dev/fd/1 && echo pipe || echo notpipe
            [[ -f /dev/stdout ]] && echo file || echo notfile
        }
        f > >(cat)"#,
        b"pipe\npipe\nnotfile\n",
    );
}

#[test]
fn builtin_sees_own_procsub_redirect() {
    check(
        "[ -p /dev/stdout ] > >(cat) && echo pipe || echo notpipe",
        b"pipe\n",
    );
}

#[test]
fn external_sees_pipe_and_delivers_payload() {
    check(
        "/bin/sh -c 'test -p /dev/stdout && echo pipe || echo notpipe' > >(cat)",
        b"pipe\n",
    );
}

#[test]
fn function_call_pipe_yields_to_inner_file_and_is_restored() {
    check(
        r#"f() {
            [ -p /dev/stdout ] > "$1" && echo wrong
            [ -p /dev/stdout ] && echo pipe || echo notpipe
        }
        f regular > >(cat)"#,
        b"pipe\n",
    );
}

#[test]
fn nested_function_inherits_numbered_procsub_pipe() {
    check(
        r#"inner() { [ -p /dev/fd/3 ] && echo pipe || echo notpipe; }
        outer() { inner; }
        outer 3> >(cat)"#,
        b"pipe\n",
    );
}

#[test]
fn external_merged_streams_share_one_pipe() {
    check(
        r#"/bin/sh -c 'test -p /dev/stdout && echo out
            test -p /dev/stderr && echo err >&2
            echo end' > >(cat) 2>&1"#,
        b"out\nerr\nend\n",
    );
}

#[test]
fn quoted_procsub_filename_is_a_regular_file() {
    check(
        r#"f() { [ -p /dev/stdout ] && echo pipe || echo notpipe; }
        f > '>(cat)'
        cat '>(cat)'"#,
        b"notpipe\n",
    );
}

#[test]
fn relative_tmpdir_preserves_pipe_identity() {
    check(
        "TMPDIR=.; f() { [ -p /dev/stdout ] && echo pipe || echo notpipe; }; f > >(cat)",
        b"pipe\n",
    );
}
