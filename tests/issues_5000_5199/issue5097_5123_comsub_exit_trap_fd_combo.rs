//! Combination pin for rubash PR #5097 (rubash#5094) together with PR #5123
//! (rubash#5122): both touch the tail of the in-place `$(f)` fast path.
//!
//! - #5123 brackets `exit_trap_ran` so consecutive `$(f1)` / `$(f2)` each run
//!   their own EXIT trap, and the caller's EXIT trap still runs at exit.
//! - #5097 restores `fd_table` only after the EXIT trap, so a descriptor the
//!   function body opened stays live while its trap runs, and an `exec`
//!   redirection inside the trap does not leak into the caller.
//!
//! One script exercises both at once: the caller holds fd 3 and an EXIT trap;
//! `$(f1)` opens fd 4 in its body, and its trap writes through fd 4 and then
//! re-points fd 3; `$(f2)`'s trap re-points fd 3 again. Expected output was
//! taken from GNU bash 5.3.20.

use std::process::Command;

fn run_rubash(script: &str, dir: &str) -> (String, String, Option<i32>) {
    let out = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .env_remove("BASH_ENV")
        .env("LC_ALL", "C")
        .env("RUBASH_PIN_DIR", dir)
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        out.status.code(),
    )
}

#[test]
fn issue5097_5123_consecutive_comsub_exit_traps_keep_fd_table_contract() {
    let dir = std::env::temp_dir().join(format!(
        "rubash-issue5097-5123-combo-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let dir_str = dir.to_string_lossy().replace('\\', "/");

    let script = r#"
set +e
d="$RUBASH_PIN_DIR"
trap 'echo outer' EXIT
exec 3>"$d/caller_orig"
f1() {
    exec 4>"$d/body1"
    trap 'echo t1-saw-body-fd >&4; exec 3>"$d/t1"; echo t1-fd3 >&3; echo trap1' EXIT
    echo body1
}
f2() {
    trap 'exec 3>"$d/t2"; echo t2-fd3 >&3; echo trap2' EXIT
    echo body2
}
a=$(f1)
b=$(f2)
printf 'a=[%s] b=[%s]\n' "$a" "$b"
echo caller-after >&3
if { echo x >&4; } 2>/dev/null; then echo fd4=OPEN; else echo fd4=CLOSED; fi
exec 3>&-
echo "orig:$(cat "$d/caller_orig")"
echo "body1:$(tr '\n' , < "$d/body1")"
echo "t1:$(cat "$d/t1")"
echo "t2:$(cat "$d/t2")"
"#;

    let (stdout, stderr, code) = run_rubash(script, &dir_str);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(code, Some(0), "stderr={stderr:?}");
    assert_eq!(
        stdout,
        "a=[body1\ntrap1] b=[body2\ntrap2]\n\
         fd4=CLOSED\n\
         orig:caller-after\n\
         body1:t1-saw-body-fd,\n\
         t1:t1-fd3\n\
         t2:t2-fd3\n\
         outer\n",
        "stderr={stderr:?}"
    );
}
