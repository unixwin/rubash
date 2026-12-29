//! Regression pins for rubash#4518:
//! - Ambient here-string / heredoc `FdReadEndpoint::Text(_)` bindings on fd >= 3
//!   (via `exec 4<<< ...`, `exec 4<<E`, `{ ...; } 4<<< ...`, `f 4<<< ...`,
//!   `exec {v}<<< ...`) must be inherited by `<(...)`, `>(...)`, `&` jobs, and
//!   `coproc` children.
//! - `coproc` children (compound `{ ...; }` and simple `coproc cmd <&4`) must
//!   inherit ambient fds >= 3 (both text endpoints and real files), and
//!   `coproc cmd <&4` must rebind fd 0 from fd 4 instead of hanging on the
//!   coproc pipe.

use std::process::{Command, Stdio};

fn run_rubash(script: &str) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .stdin(Stdio::null())
        .output()
        .expect("run rubash")
}

#[test]
fn issue4518_here_string_fd4_in_input_procsub() {
    let out = run_rubash("exec 4<<< four\ncat <(cat <&4)");
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "four\n");
    assert!(String::from_utf8_lossy(&out.stderr).is_empty());
}

#[test]
fn issue4518_here_string_fd4_in_background_job() {
    let out = run_rubash("exec 4<<< four\ncat <&4 & wait");
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "four\n");
    assert!(String::from_utf8_lossy(&out.stderr).is_empty());
}

#[test]
fn issue4518_here_string_fd4_in_output_procsub() {
    let out = run_rubash("exec 4<<< four\necho z > >(cat; cat <&4)\nwait $!");
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "z\nfour\n");
    assert!(String::from_utf8_lossy(&out.stderr).is_empty());
}

#[test]
fn issue4518_here_string_fd4_in_coproc_compound_and_simple() {
    let out = run_rubash("exec 4<<< four\ncoproc { cat <&4; }\ncat <&${COPROC[0]}");
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "four\n");
    assert!(String::from_utf8_lossy(&out.stderr).is_empty());

    let out_simple = run_rubash("exec 4<<< four\ncoproc cat <&4\ncat <&${COPROC[0]}");
    assert!(
        out_simple.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out_simple.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out_simple.stdout), "four\n");
    assert!(String::from_utf8_lossy(&out_simple.stderr).is_empty());
}

#[test]
fn issue4518_real_file_fd4_in_coproc_compound_and_simple() {
    let tmp = std::env::temp_dir().join(format!("rubash-issue4518-{}.txt", std::process::id()));
    std::fs::write(&tmp, "filefour\n").expect("write temp file");
    let path = tmp.to_string_lossy().replace('\\', "/");

    let out = run_rubash(&format!(
        "exec 4<'{path}'\ncoproc {{ cat <&4; }}\ncat <&${{COPROC[0]}}"
    ));
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "filefour\n");
    assert!(String::from_utf8_lossy(&out.stderr).is_empty());

    let out_simple = run_rubash(&format!(
        "exec 4<'{path}'\ncoproc cat <&4\ncat <&${{COPROC[0]}}"
    ));
    assert!(
        out_simple.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out_simple.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out_simple.stdout), "filefour\n");
    assert!(String::from_utf8_lossy(&out_simple.stderr).is_empty());

    let _ = std::fs::remove_file(&tmp);
}

#[test]
fn issue4518_heredoc_group_function_and_dynamic_fd_variants() {
    let out = run_rubash(
        "exec 4<<E\nheredoc_body\nE\ncat <(cat <&4)\n\
         { cat <(cat <&4); } 4<<< group_body\n\
         f() { cat <(cat <&4); }\nf 4<<< fn_body\n\
         exec {v}<<< dyn_body\ncat <(cat <&$v)",
    );
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "heredoc_body\ngroup_body\nfn_body\ndyn_body\n"
    );
    assert!(String::from_utf8_lossy(&out.stderr).is_empty());
}

// ---- rubash#4598 rework probes (fail-first against the merged #4598 head) ----

#[test]
fn issue4598_coproc_dup_before_here_string_body_wins() {
    // GNU redir.c do_redirections applies redirects left-to-right:
    // in `coproc cat <&4 <<< last` the here-string is the LAST fd-0
    // redirect, so the child reads "last", not fd 4's body.
    let out = run_rubash("exec 4<<< four\ncoproc cat <&4 <<< last\ncat <&${COPROC[0]}");
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "last\n");
    assert!(String::from_utf8_lossy(&out.stderr).is_empty());
}

#[test]
fn issue4598_coproc_here_string_before_dup_dup_wins() {
    // Control (already correct, must stay correct): the dup is the
    // last fd-0 redirect, so fd 4's body wins over the here-string.
    let out = run_rubash("exec 4<<< four\ncoproc cat <<< first <&4\ncat <&${COPROC[0]}");
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "four\n");
    assert!(String::from_utf8_lossy(&out.stderr).is_empty());
}

#[test]
fn issue4598_coproc_dup_before_heredoc_body_wins() {
    // Same order rule for a heredoc body after the dup.
    let out =
        run_rubash("exec 4<<< four\ncoproc cat <&4 <<EOT\nheredoc_body\nEOT\ncat <&${COPROC[0]}");
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "heredoc_body\n");
    assert!(String::from_utf8_lossy(&out.stderr).is_empty());
}

#[test]
fn issue4598_double_procsub_delivery_consumes_stream() {
    // GNU: both procsub children fork from the one here-string
    // description and share its offset — the stream is delivered
    // once across both, never twice.
    let out = run_rubash("exec 4<<< four\ncat <(cat <&4)\ncat <(cat <&4)");
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "four\n");
    assert!(String::from_utf8_lossy(&out.stderr).is_empty());
}

#[test]
fn issue4598_double_background_delivery_consumes_stream() {
    // GNU: a background fork shares the here-string description's
    // offset, so the second job sees EOF.
    let out = run_rubash("exec 4<<< four\ncat <&4 & wait\ncat <&4 & wait");
    assert!(
        out.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "four\n");
    assert!(String::from_utf8_lossy(&out.stderr).is_empty());
}

#[test]
fn issue4598_non_ascii_bytes_survive_materialize() {
    // The here-string body carries a raw 0xe9 byte (via a command
    // substitution capture). In-shell reads hand it back raw; a
    // materialized carrier (procsub child, background job) must
    // carry the same raw bytes, not the shell-text marker encoding.
    let in_shell = run_rubash("exec 4<<< \"$(printf 'caf\\xe9')\"\ncat <&4");
    assert_eq!(in_shell.stdout.as_slice(), b"caf\xe9\n");

    let procsub = run_rubash("exec 4<<< \"$(printf 'caf\\xe9')\"\ncat <(cat <&4)");
    assert!(
        procsub.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&procsub.stderr)
    );
    assert_eq!(procsub.stdout.as_slice(), b"caf\xe9\n");

    let background = run_rubash("exec 4<<< \"$(printf 'caf\\xe9')\"\ncat <&4 & wait");
    assert!(
        background.status.success(),
        "stderr={}",
        String::from_utf8_lossy(&background.stderr)
    );
    assert_eq!(background.stdout.as_slice(), b"caf\xe9\n");
}

#[test]
fn issue4598_background_delivery_does_not_alias_text_fds() {
    // rubash#4598 ABA: two ambient text fds delivered by one
    // background spawn must each carry their own body. The
    // pre-fix keying reused a freed Rc address intermittently
    // (2 of 3 exploratory runs lost a stream), so the shape is
    // repeated — every run must be exact.
    for run in 0..8 {
        let out = run_rubash(
            "exec 4<<< a4; exec 5<<< b5; exec 6<<< c6; exec 7<<< d7; exec 8<<< e8; exec 9<<< f9\n\
             { cat <&4; cat <&5; cat <&6; cat <&7; cat <&8; cat <&9; } & wait",
        );
        assert!(
            out.status.success(),
            "run {run} stderr={}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            "a4\nb5\nc6\nd7\ne8\nf9\n",
            "run {run}"
        );
    }
}

#[test]
fn issue4598_coproc_write_only_dup_source_still_starts() {
    // GNU: dup2 of a write-only fd onto fd 0 succeeds at coproc
    // setup; the child starts and its reads fail in the child.
    // The shell itself must not reject the redirect with its own
    // "Bad file descriptor" diagnostic / Declined disposition.
    let tmp =
        std::env::temp_dir().join(format!("rubash-issue4598-wonly-{}.txt", std::process::id()));
    let path = tmp.to_string_lossy().replace('\\', "/");
    let out = run_rubash(&format!(
        "coproc cat 4>'{path}' <&4\necho rc=$? pid=${{COPROC_PID}}\ncat <&${{COPROC[0]}}\necho done"
    ));
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "stderr={stderr}");
    assert!(stdout.contains("rc=0"), "stdout={stdout}");
    assert!(
        stdout.contains("pid=") && !stdout.contains("pid=\n"),
        "stdout={stdout}"
    );
    assert!(stdout.contains("done"), "stdout={stdout}");
    assert!(
        !stderr.contains(": 4: Bad file descriptor"),
        "shell rejected the write-only dup itself: stderr={stderr}"
    );
    let _ = std::fs::remove_file(&tmp);
}
