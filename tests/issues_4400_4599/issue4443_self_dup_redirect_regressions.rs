//! rubash#4443 — modernish `LOOP find` / `--glob rm` failure cluster.
//!
//! Mechanism 1 (FIXED): a numbered self-dup redirection (`8>&8`)
//! delivered NOTHING to the child when fd 8's binding was itself a dup
//! — i.e. the fd table held a symbolic standard-stream endpoint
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
//! The first fix (3b resolution via `standard_backing`) delivered the
//! dup through a pre_exec pin — a Unix-only transport. On Windows the
//! pin list stays empty (the `__RUBASH_FD_*` env channel is the only
//! cross-process delivery transport there), so the symbolic dups still
//! died with `8: Bad file descriptor` and the LOOP find rows of the
//! issue (loop_cond.t 020/021/022) stayed red on Windows builds. The
//! Windows half now stamps the captured backing handle through the
//! same env channel the File-endpoint branch (step 3) uses.
//!
//! Mechanism 2 (FIXED here): a `while` loop containing a `case`,
//! followed by `if ! cmd`, inside a function whose call carries a
//! redirection, mis-evaluated the `!` (the branch was taken even when
//! `cmd` succeeded). This broke modernish's `chdir`
//! (`if ! CDPATH='' command cd -P -- "$1"`) as called by the
//! LOOP/LOCAL generator with `2>/dev/null`, making `--glob` with
//! `--base` exit 98 and report zero items (loop_cond.t 017 /
//! local.t 011). Root cause: the loop-condition `case` clause's
//! `break` unwinds through the case's redirect bracket as Err, and
//! `with_command_input_redirects` noted EVERY such Err as a compound
//! redirect failure (rubash#2659's note was scoped to the wrapper's
//! result, not to the apply stage). The stale mark suppressed the
//! next `if !` flip, and inside a function call no per-command mark
//! hygiene runs (the ast_exec clear ticks only at reader depth), so
//! the negation evaluated the raw status. The note now fires only for
//! pre-body (apply-stage) failures. Minimal repro in
//! `issue4443_mechanism2_loop_case_if_not_redirected_call`; the
//! generator-side `--base` guard shape in
//! `issue4443_glob_base_chdir_guard_returns_iterations`.
//!
//! Mechanism 3 (no rubash defect left to fix; pinned below for the
//! differing semantic): modernish local.t 016 flags `QRK_LOCALINH
//! wrongly detected` when the shell's `local` deviates from the bash 4
//! initial-state semantic the suite expects: a `local` declared
//! WITHOUT assignment starts UNSET, shadowing any global of the same
//! name (dash-style value inheritance is the QRK_LOCALINH quirk and
//! must NOT be observed). Re-confirmed bash-style on current master
//! (the quirk is not observed); pinned in
//! `issue4443_local_without_assignment_starts_unset` and
//! `issue4443_qrk_localinh_cap_probe_not_detected`.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn scratch(tag: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir = std::env::temp_dir().join(format!("rubash-4443-{}-{tag}-{n}", std::process::id()));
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
    let script = format!("exec 8<&0; \"{}\" -c 'cat <&8' 8<&8", rubash());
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
/// inside a function called with a redirection mis-evaluated the
/// negation. Proven against GNU bash 5.3.20 (prints RC=0). This is
/// the defect behind modernish loop_cond.t 017 / local.t 011
/// (`--glob rm`): the generator's
/// `chdir -f -- "$base" 2>/dev/null || ... E=98` fired even though
/// the `cd` succeeded.
///
/// Root cause (fixed here): the loop-condition `case` clause's
/// `break` unwinds through the case's redirect bracket as Err, and
/// `with_command_input_redirects` noted EVERY such Err as a compound
/// redirect failure. The stale mark suppressed the next `if !` flip;
/// inside a function call no per-command mark hygiene runs (the
/// ast_exec clear ticks only at reader depth), so the negation read
/// the un-inverted status. The note now fires only for pre-body
/// (apply-stage) failures. The chdir target is a scratch directory:
/// the original `/dev` spelling is platform-ambiguous on native
/// Windows (no /dev for a non-MSYS process, so `cd` legitimately
/// fails there).
#[test]
fn issue4443_mechanism2_loop_case_if_not_redirected_call() {
    let dir = scratch("mechanism2");
    let target = dir.to_string_lossy().replace('\\', "/");
    let script = format!(
        r#"
chdir() {{
	while case ${{1-}} in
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
}}
chdir -f -- "{target}" 2>/dev/null; echo "RC=$?"
"#
    );
    let (out, err, _rc) = run_c(&script);
    assert!(
        out.contains("RC=0"),
        "cd succeeded so chdir must return 0; stdout: {out} stderr: {err}"
    );
}

/// The generator-side `--glob --base` guard this mechanism breaks:
/// modernish `var/loop` generators run `chdir -f -- "$base"
/// 2>/dev/null || { write '! _loop_E=98' >&8; exit; }` where `chdir`
/// is exactly the `while`+`case`+`if ! cd` function above. A
/// mis-evaluated `!` sent every `--base` loop down the E=98
/// "found nothing" path (loop_cond.t 017 / local.t 011). With the
/// negation honest, the guard must not fire and the loop body must
/// see the iterations (loop_cond.t 016's plain `--glob rm` shares
/// the generator path minus the chdir).
#[test]
fn issue4443_glob_base_chdir_guard_returns_iterations() {
    let dir = scratch("globbase");
    std::fs::write(dir.join("keep.txt"), "x\n").expect("write fixture");
    let base = dir.to_string_lossy().replace('\\', "/");
    let script = format!(
        r#"
chdir() {{
	while case ${{1-}} in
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
}}
if ! chdir -f -- "{base}" 2>/dev/null; then
	echo "! _loop_E=98"
	exit 98
fi
set -- *
echo "items=$#"
"#
    );
    let (out, err, rc) = run_c(&script);
    assert_eq!(rc, Some(0), "stderr: {err}");
    assert!(
        out.contains("items=1"),
        "the base dir guard must not fire; exactly one fixture file expected; stdout: {out} stderr: {err}"
    );
    assert!(
        !out.contains("_loop_E=98"),
        "E=98 guard must not fire; stdout: {out}"
    );
}

/// Scope 1 reduction (see module docs): the modernish
/// `var/loop.mm` `_Msh_loopgen` PROCSUBST arm driving a generator
/// that delivers iteration lines to the main shell over fd 8 —
/// `exec 8<&0; exec 8< <( exec 0<&8 8>&1 1>&2; gen )` with the
/// generator spawning its child with `8>&8` (the `_loopgen_find`
/// tail: `eval "find ... 8>&8"`). This is the end-to-end shape the
/// issue's LOOP find rows (loop_cond.t 020/021/022) hang on: the
/// procsub child rebinds fd 8 onto the pipe, the child of the
/// generator inherits it via the self-dup, writes iteration lines,
/// and the main shell reads them back through `read <&8`.
///
/// Note the -exec grandchild hop is pinned separately and only
/// indirectly: on Windows, MSYS `find` does not propagate fd >= 3
/// to `-exec` children (it fails identically under GNU bash), so
/// the direct-child shape here is the deepest Windows-portable pin.
#[test]
fn issue4443_loopgen_procsub_pipe_child_write_iterations() {
    let script = format!(
        r#"
gen() {{
	"{rubash}" -c 'echo LOOPOK >&8; echo ITER one >&8; echo ITER two >&8' 8>&8
}}
exec 8<&0
exec 8< <(
	exec 0<&8 8>&1 1>&2
	gen
)
IFS= read -r first <&8 || exit 97
case $first in
( LOOPOK )	;;
( * )	echo "unexpected first line: $first"; exit 1 ;;
esac
n=0
while IFS= read -r line <&8; do
	n=$((n + 1))
done
echo "iterations=$n"
"#,
        rubash = rubash().replace('\\', "/")
    );
    let (out, err, rc) = run_c(&script);
    assert_eq!(rc, Some(0), "stderr: {err}");
    assert!(
        out.contains("iterations=2"),
        "the generator's two iteration lines must reach the main shell over fd 8; stdout: {out} stderr: {err}"
    );
}

/// Scope 3 pin (see module docs): modernish local.t 016 'native
/// local vars: initial state'. A `local` declared WITHOUT assignment
/// starts UNSET, shadowing the global (bash 4, pdksh/mksh, yash);
/// value inheritance is the dash-style QRK_LOCALINH quirk the test
/// must not observe. At filing this printed the dash-style
/// `FOOSET,global` shape; pinned bash-style on current master.
#[test]
fn issue4443_local_without_assignment_starts_unset() {
    let script = r#"
foo=global
unset -v bar
fooFn() {
	local foo bar
	echo "state: ${foo+FOOSET},${foo-FOOUNSET},${bar+BARSET},${bar-BARUNSET}"
}
fooFn
"#;
    let (out, err, rc) = run_c(script);
    assert_eq!(rc, Some(0), "stderr: {err}");
    assert!(
        out.contains("state: ,FOOUNSET,,BARUNSET"),
        "local without assignment must start unset, shadowing the global (bash 4); stdout: {out} stderr: {err}"
    );
}

/// Scope 3 pin: the QRK_LOCALINH capability probe itself
/// (modernish `cap/QRK_LOCALINH.t`): with a global set, `local v`
/// must NOT read back the inherited global value
/// (`${v+s},${v-}` = `,`), so the quirk is not detected.
#[test]
fn issue4443_qrk_localinh_cap_probe_not_detected() {
    let script = r#"
_Msh_test=global
_Msh_testFn() {
	local _Msh_test
	case ${_Msh_test+s},${_Msh_test-} in
	( s,global )	echo "cap: LOCALINH-detected" ;;
	( s, )		echo "cap: LOCALSET" ;;
	( , )		echo "cap: not-detected" ;;
	( * )		echo "cap: internal error" ;;
	esac
}
_Msh_testFn
"#;
    let (out, err, rc) = run_c(script);
    assert_eq!(rc, Some(0), "stderr: {err}");
    assert!(
        out.contains("cap: not-detected"),
        "QRK_LOCALINH must not be observed; stdout: {out} stderr: {err}"
    );
    assert!(
        !out.contains("cap: LOCALINH-detected"),
        "dash-style inheritance must not be observed; stdout: {out}"
    );
}
