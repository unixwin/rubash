//! rubash#4443 — modernish `LOOP find` / `--glob rm` failure cluster.
//!
//! Mechanism 1 (FIXED by this change): a numbered self-dup redirection
//! (`8>&8`) delivered NOTHING to the child when fd 8's binding was itself
//! a dup — i.e. the fd table held a symbolic standard-stream endpoint
//! (`FdWriteEndpoint::Stdout`/`Stderr` from `exec 8>&1` / `exec 8>&2`,
//! `FdReadEndpoint::InheritedProcessStdin` from `exec 8<&0`).
//! `Executor::deliver_numbered_dup` resolved only `File`/`Coproc`
//! endpoints and its stdio step only covered sources `<= 2`, so the
//! slot stayed unbound (or kept a stale endpoint the entry also
//! carried). This is exactly the modernish LOOP find generator's
//! shape: the generator rebinds its fd 8 onto stdout
//! (`exec 0<&8 8>&1 1>&2`) and spawns `find ... 8>&8`; find's `-exec`
//! children then write iteration lines to fd 8. With the slot unbound
//! or stale, LOOP find found nothing. Standalone repro (measured
//! against GNU bash 5.3.20, which delivers the fd in every case):
//!
//! ```sh
//! exec 8>&2; rubash -c 'echo x >&8' 8>&8   # child: 8: Bad file descriptor
//! exec 8</etc/hosts; exec 8>&1; rubash -c 'echo x >&8' 8>&8
//! ```
//!
//! Mechanism 2 (proven, NOT fixed here — pinned `#[ignore]`d below):
//! a `while` loop containing a `case`, followed by `if ! cmd`, inside
//! a function whose call carries a redirection, mis-evaluates the
//! `!` (the branch is taken even when `cmd` succeeds). This breaks
//! modernish's `chdir` (`if ! CDPATH='' command cd -P -- "$1"`) as
//! called by the LOOP/LOCAL generator with `2>/dev/null`, making
//! `--glob` with `--base` exit 98 and report zero items
//! (loop_cond.t 017 / local.t 011). Minimal repro in the ignored
//! test `issue4443_mechanism2_loop_case_if_not_redirected_call`.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn scratch(tag: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!(
        "rubash-4443-{}-{tag}-{n}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    dir
}

fn rubash() -> &'static str {
    env!("CARGO_BIN_EXE_rubash")
}

fn run_c(script: &str) -> (String, String, Option<i32>) {
    let output = Command::new(rubash())
        .args(["-c", script])
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

fn run_c_stdin(script: &str, stdin_bytes: &[u8]) -> (String, String, Option<i32>) {
    let mut child = Command::new(rubash())
        .args(["-c", script])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn rubash");
    child
        .stdin
        .as_mut()
        .expect("stdin pipe")
        .write_all(stdin_bytes)
        .expect("write stdin");
    let output = child.wait_with_output().expect("wait rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

/// `exec 8>&2` binds fd 8 to the symbolic Stderr endpoint; a child's
/// `8>&8` must deliver a working dup of stderr.
#[test]
fn issue4443_self_dup_of_stderr_dup_binding() {
    let script = format!(
        "exec 8>&2; \"{}\" -c 'echo marker-4443-a >&8' 8>&8",
        rubash()
    );
    let (_out, err, rc) = run_c(&script);
    assert_eq!(rc, Some(0), "stderr: {err}");
    assert!(
        err.contains("marker-4443-a"),
        "child fd 8 must write to stderr; stderr: {err}"
    );
}

/// Same for the symbolic Stdout endpoint (`exec 8>&1`).
#[test]
fn issue4443_self_dup_of_stdout_dup_binding() {
    let script = format!(
        "exec 8>&1; \"{}\" -c 'echo marker-4443-b >&8' 8>&8",
        rubash()
    );
    let (out, err, rc) = run_c(&script);
    assert_eq!(rc, Some(0), "stderr: {err}");
    assert!(
        out.contains("marker-4443-b"),
        "child fd 8 must write to stdout; stdout: {out}"
    );
}

/// Read side: `exec 8<&0` binds the symbolic InheritedProcessStdin
/// endpoint; `8<&8` must deliver a readable dup of stdin.
#[test]
fn issue4443_self_dup_of_stdin_dup_binding() {
    let script = format!(
        "exec 8<&0; \"{}\" -c 'cat <&8' 8<&8",
        rubash()
    );
    let (out, err, rc) = run_c_stdin(&script, b"marker-4443-c\n");
    assert_eq!(rc, Some(0), "stderr: {err}");
    assert!(
        out.contains("marker-4443-c"),
        "child fd 8 must read stdin; stdout: {out}"
    );
}

/// The gap was in resolving the SOURCE, so a dup onto a different
/// slot (`9>&8`) from a symbolic binding was equally broken.
#[test]
fn issue4443_dup_to_other_slot_from_symbolic_binding() {
    let script = format!(
        "exec 8>&2; \"{}\" -c 'echo marker-4443-d >&9' 9>&8",
        rubash()
    );
    let (_out, err, rc) = run_c(&script);
    assert_eq!(rc, Some(0), "stderr: {err}");
    assert!(
        err.contains("marker-4443-d"),
        "child fd 9 must write to stderr; stderr: {err}"
    );
}

/// The modernish generator's exact rebind sequence: fd 8 first bound
/// to a file, then rebound onto stdout (`exec 8>&1`); the later
/// `8>&8` must deliver the CURRENT (stdout) binding, not the stale
/// file one and not nothing.
#[test]
fn issue4443_self_dup_after_rebind_file_to_stdout() {
    let dir = scratch("rebind");
    let input = dir.join("input.txt");
    std::fs::write(&input, "input-bytes\n").expect("write input");
    let script = format!(
        "exec 8<\"{}\"; exec 8>&1; \"{}\" -c 'echo marker-4443-e >&8' 8>&8",
        input.display(),
        rubash()
    );
    let (out, err, rc) = run_c(&script);
    assert_eq!(rc, Some(0), "stderr: {err}");
    assert!(
        out.contains("marker-4443-e"),
        "child fd 8 must be the rebound stdout; stdout: {out}"
    );
}

/// Control: a File-endpoint binding self-dupped fine before the fix
/// and must keep working.
#[test]
fn issue4443_self_dup_of_file_binding_control() {
    let dir = scratch("filectl");
    let target = dir.join("out.txt");
    let script = format!(
        "exec 8>\"{}\"; \"{}\" -c 'echo marker-4443-f >&8' 8>&8",
        target.display(),
        rubash()
    );
    let (_out, err, rc) = run_c(&script);
    assert_eq!(rc, Some(0), "stderr: {err}");
    let bytes = std::fs::read_to_string(&target).expect("read target");
    assert!(
        bytes.contains("marker-4443-f"),
        "file must receive the child's fd-8 write; got: {bytes}"
    );
}

/// Mechanism 2 (see module docs): `while`+`case` then `if ! cmd`
/// inside a function called with a redirection mis-evaluates the
/// negation. Proven against GNU bash 5.3.20 (prints RC=0); unfixed —
/// un-ignore once the executor defect is fixed. This is the defect
/// behind modernish loop_cond.t 017 / local.t 011 (`--glob rm`):
/// the generator's `chdir -f -- "$base" 2>/dev/null || ... E=98`
/// fires even though the `cd` succeeded.
#[test]
#[ignore = "rubash#4443 mechanism 2: loop+case then `if !` mis-evaluates under a redirected function call"]
fn issue4443_mechanism2_loop_case_if_not_redirected_call() {
    let script = r#"
chdir() {
	while case ${1-} in
		( -f )	F= ;;
		( -- )	shift; break ;;
		( * )	break ;;
		esac
	do
		shift
	done
	if ! cd -P -- "$1"; then
		return 1
	fi
}
chdir -f -- /dev 2>/dev/null; echo "RC=$?"
"#;
    let (out, err, _rc) = run_c(script);
    assert!(
        out.contains("RC=0"),
        "cd succeeded so chdir must return 0; stdout: {out} stderr: {err}"
    );
}
