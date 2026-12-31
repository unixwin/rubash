//! GNU Bash 5.3.20 redir.c:135 redirection_error names the failed target once.
#![cfg(unix)]

use std::process::Command;

fn assert_redirect_failure(script: &str, stderr: &str) {
    let out = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", script, "sh"])
        .env("LC_ALL", "C")
        .env_remove("BASH_ENV")
        .output()
        .expect("run rubash");
    assert_eq!(out.status.code(), Some(1), "{script}");
    assert!(out.stdout.is_empty(), "{script}: {:?}", out.stdout);
    assert_eq!(String::from_utf8(out.stderr).unwrap(), stderr, "{script}");
}

#[test]
fn compound_append_to_a_directory_names_it_once() {
    for script in [
        "{ echo skipped; } >>.",
        "for i in 1; do :; done >>.",
        "if :; then :; fi >>.",
        "{ :; } &>>.",
        "f() { :; }; f >>.",
        "{ :; } 7>>.",
    ] {
        assert_redirect_failure(script, "sh: line 1: .: Is a directory\n");
    }
}

#[test]
fn compound_append_names_the_entire_failed_path() {
    assert_redirect_failure(
        "{ :; } >>/dev/null/file",
        "sh: line 1: /dev/null/file: Not a directory\n",
    );
}

#[test]
fn unknown_service_keeps_the_lookup_error_and_one_target() {
    for script in [
        "exec {fd}>>/dev/udp/127.0.0.1/notaport",
        "{ :; } &>>/dev/udp/127.0.0.1/notaport",
    ] {
        assert_redirect_failure(
            script,
            "sh: line 1: notaport: Servname not supported for ai_socktype\n\
             sh: line 1: /dev/udp/127.0.0.1/notaport: Invalid argument\n",
        );
    }
}

// Loopback port zero reaches connect() after successful service lookup on Linux.
#[cfg(target_os = "linux")]
#[test]
fn refused_connection_keeps_the_connect_error_and_one_target() {
    for script in [
        "exec 3>>/dev/tcp/127.0.0.1/0",
        "exec 3>/dev/tcp/127.0.0.1/0",
        "exec {fd}>>/dev/tcp/127.0.0.1/0",
        "{ :; } >&/dev/tcp/127.0.0.1/0",
        "{ :; } >>/dev/tcp/127.0.0.1/0",
    ] {
        assert_redirect_failure(
            script,
            "sh: connect: Connection refused\n\
             sh: line 1: /dev/tcp/127.0.0.1/0: Connection refused\n",
        );
    }
}
