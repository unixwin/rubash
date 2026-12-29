//! mapfile/readarray drain forms fed by an fd-0 process-substitution
//! redirect (`mapfile -t arr < <(...)`): the substitution body is
//! materialized collected (in-process) for these forms instead of
//! spawning a producer shell, because their serve through the text
//! channel slurps the stream to EOF by construction. The bounded
//! forms (`-n`, `-C`) can prefill a pipe for small literal producers
//! and otherwise keep the streamed producer.
//! These pins lock the GNU-visible behavior of both families.
//!
//! GNU bash 5.3.20 oracle behavior (script-file probes, 2026-12-02):
//! every expectation below was reproduced byte-for-byte against the
//! oracle and against the pre-change build — the materialization
//! change is not observable in any of these outputs, only in time
//! (the family's flat ~4.3 ms/op producer-startup toll is gone for
//! the drain forms; see the captain lane dossier).

use std::process::Command;

fn rubash(script: &str) -> (String, String, Option<i32>) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

#[test]
fn mapfile_drain_form_reads_whole_procsub() {
    let (stdout, _, code) =
        rubash("mapfile -t arr < <(printf 'a\\nb\\nc\\n'); echo \"n=${#arr[@]} v=${arr[*]}\"");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "n=3 v=a b c\n");
}

#[test]
fn readarray_drain_form_reads_whole_procsub() {
    let (stdout, _, code) =
        rubash("readarray -t arr < <(printf 'a\\nb\\n'); echo \"n=${#arr[@]} v=${arr[*]}\"");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "n=2 v=a b\n");
}

#[test]
fn mapfile_drain_form_default_array() {
    let (stdout, _, code) =
        rubash("mapfile -t < <(printf 'a\\nb\\n'); echo \"n=${#MAPFILE[@]} v=${MAPFILE[*]}\"");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "n=2 v=a b\n");
}

#[test]
fn mapfile_drain_form_option_shapes() {
    // -O origin, -s skip, -d delimiter, no -t (newlines kept).
    let (stdout, _, code) = rubash(
        "arr=(pre); mapfile -t -O 1 arr < <(printf 'a\\nb\\n'); echo \"n=${#arr[@]} v=${arr[*]}\"",
    );
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "n=3 v=pre a b\n");
    let (stdout, _, code) =
        rubash("mapfile -t -s 1 arr < <(printf 'a\\nb\\nc\\n'); echo \"n=${#arr[@]} v=${arr[*]}\"");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "n=2 v=b c\n");
    let (stdout, _, code) =
        rubash("mapfile -t -d x arr < <(printf 'axbxcx'); echo \"n=${#arr[@]} v=${arr[*]}\"");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "n=3 v=a b c\n");
    let (stdout, _, code) =
        rubash("mapfile arr < <(printf 'a\\nb\\n'); printf '<%s>' \"${arr[@]}\"; echo");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "<a\n><b\n>\n");
}

#[test]
fn mapfile_drain_form_unlimited_n0_and_u0() {
    // GNU mapfile.def: `-n 0` reads every line; `-u 0` names fd 0
    // itself — both are drain forms.
    let (stdout, _, code) =
        rubash("mapfile -t -n 0 arr < <(printf 'a\\nb\\n'); echo \"n=${#arr[@]} v=${arr[*]}\"");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "n=2 v=a b\n");
    let (stdout, _, code) =
        rubash("mapfile -t -u 0 arr < <(printf 'a\\nb\\n'); echo \"n=${#arr[@]} v=${arr[*]}\"");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "n=2 v=a b\n");
}

#[test]
fn mapfile_drain_form_builtin_prefix() {
    let (stdout, _, code) =
        rubash("builtin mapfile -t arr < <(printf 'a\\n'); echo \"n=${#arr[@]} v=${arr[*]}\"");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "n=1 v=a\n");
}

#[test]
fn mapfile_drain_form_registers_body_status_for_bang() {
    // The collected body still records its exit status under $!,
    // like the streamed producer (and GNU): `wait $!` reports it,
    // while mapfile's own status stays 0.
    let (stdout, _, code) =
        rubash("mapfile -t arr < <(exit 7); echo \"rc=$?\"; wait $!; echo \"wait_rc=$?\"");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "rc=0\nwait_rc=7\n");
}

#[test]
fn mapfile_drain_form_large_output() {
    let (stdout, _, code) =
        rubash("mapfile -t arr < <(seq 1 5000); echo \"n=${#arr[@]} last=${arr[4999]}\"");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "n=5000 last=5000\n");
}

#[test]
fn mapfile_bounded_forms_preserve_records_and_callbacks() {
    // The caller sees the same records and callback indexes on a prefilled pipe.
    let (stdout, _, code) = rubash(
        "mapfile -t -n 2 arr < <(printf 'a\\nb\\nc\\nd\\n'); echo \"n=${#arr[@]} v=${arr[*]}\"",
    );
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "n=2 v=a b\n");
    let (stdout, _, code) = rubash(
        "cb() { echo \"cb:$1:$2\"; }; mapfile -t -C cb -c 2 arr < <(printf 'l1\\nl2\\nl3\\nl4\\nl5\\n'); echo \"n=${#arr[@]}\"",
    );
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "cb:1:l2\ncb:3:l4\nn=5\n");
}

#[test]
#[cfg(target_os = "linux")]
fn bounded_mapfile_preserves_producer_identity_and_wait_status() {
    // GNU subst.c:6362 process_substitute and jobs.c:3064 wait_for.
    // No extra fds to pin. The producer must still be its own shell,
    // with the real pid in $! and its status available after the read.
    let (stdout, stderr, code) = rubash(
        r#"n=BASHPID
x=parent
mapfile -t -n 1 a < <(x=child; printf '%s %s %s\n' "${!n}" "$x" "$BASH_SUBSHELL"; exit 17)
p=$!
[[ ${a[0]} == "$p child 1" && $p != "$BASHPID" ]] && echo real
wait "$p"; echo "$? $x"
kill -0 "$p" 2>/dev/null; echo "$?""#,
    );
    assert_eq!(code, Some(0), "{stderr}");
    assert_eq!(stdout, "real\n17 parent\n1\n");
    assert_eq!(stderr, "");
}

#[test]
fn mapfile_function_shadow_bypasses_drain_form() {
    // A function named mapfile runs instead of the builtin; the
    // redirect still materializes (streamed) and the function sees
    // it as its fd 0.
    let (stdout, _, code) =
        rubash("mapfile() { read x; echo \"shadow:$x\"; }; mapfile -t arr < <(printf 'a\\nb\\n')");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "shadow:a\n");
}
