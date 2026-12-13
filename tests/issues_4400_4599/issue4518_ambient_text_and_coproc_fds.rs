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
