//! rubash#4391 — `read -N` from the shell's own inherited stdin stores
//! valid UTF-8 as per-byte raw markers in a single-byte locale.
//!
//! In a single-byte locale the byte transports serve one `RawByte`
//! marker per high byte (rubash#3334). The `-n` path re-encodes the
//! record through the IFS-split byte domain (`bytes_to_shell_text`), so
//! a valid UTF-8 sequence re-forms its character; the `-N` exact bind
//! (`assign_read_exact_names`) skipped that normalization, so each
//! marker reached the argv boundary as its own Latin-1 code point:
//! input bytes `e5 b7 b2` (U+5DF2) arrived at external commands as
//! `c3 a5 c2 b7 c2 b2`. GNU Bash 5.3.20 is byte-transparent in every
//! form below (oracle-verified on the pristine 5.3.20 build).
//!
//! The value is observed through an external command (`env printf`)
//! precisely because the mojibake materializes only at the argv
//! boundary — the builtin `printf` round-trips both storage forms to
//! the same bytes. The piped-stdin `-c` shape is the inherited-stdin
//! serve path (read_inherited_process_stdin), the issue's trigger.

use std::io::Write;
use std::process::{Command, Stdio};

/// The issue's input: U+5DF2 as raw UTF-8 bytes, no trailing newline.
const YI_BYTES: &[u8] = b"\xe5\xb7\xb2";

fn run_form(form: &str, locale: &str) -> String {
    let script = format!(
        "LC_ALL={locale} IFS= read {form} v; env printf %s \"$v\" | od -An -tx1 | tr -d ' \\n'; echo"
    );
    let mut child = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn rubash");
    child
        .stdin
        .as_mut()
        .expect("piped stdin")
        .write_all(YI_BYTES)
        .expect("write stdin");
    drop(child.stdin.take());
    let output = child.wait_with_output().expect("wait rubash");
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    assert_eq!(stderr, "", "stderr: {stderr:?}");
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

#[test]
fn read_exact_n3_coalesces_utf8_in_c_locale() {
    assert_eq!(run_form("-r -N 3", "C"), "e5b7b2");
}

#[test]
fn read_exact_n5_coalesces_utf8_in_c_locale() {
    assert_eq!(run_form("-r -N 5", "C"), "e5b7b2");
}

#[test]
fn read_exact_n3_without_raw_coalesces_utf8_in_c_locale() {
    assert_eq!(run_form("-N 3", "C"), "e5b7b2");
}

/// Guard: the `-n` split path already coalesced before the fix and
/// must not change.
#[test]
fn read_n3_unchanged_in_c_locale() {
    assert_eq!(run_form("-r -n 3", "C"), "e5b7b2");
}

/// Guard: a UTF-8 locale was never affected and must not change.
#[test]
fn read_exact_n3_unchanged_in_utf8_locale() {
    assert_eq!(run_form("-r -N 3", "C.UTF-8"), "e5b7b2");
}
