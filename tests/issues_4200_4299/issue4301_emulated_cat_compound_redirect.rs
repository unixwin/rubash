//! rubash#4301 — an emulated `cat` inside a script executed with a compound
//! output redirect must write through the live fd-1 binding, not a fresh
//! open of the redirect target.
//!
//! The enclosing compound (`source inner.sh > out.txt`, or a parent niu
//! running `"$NIU" inner.sh > out.txt`) opens the target once, binds fd 1
//! to it, and splices the redirect into the body leaves as an injected
//! append (GROUP_REDIRECT_INJECTED_MARK). The builtin ordered walk already
//! skips such an injected redirect and writes through the shared fd-1
//! description (niubash#532), but the emulated cat re-opened the target —
//! the first `cat` wrote through a dup of the parked preopened handle at
//! offset 0 and later `cat`s through a fresh append-mode open at EOF —
//! while `echo` wrote through the bound handle at its own offset, so each
//! `echo` overwrote the preceding `cat` bytes: GNU writes 21 bytes,
//! rubash wrote 15 (`abc[done]\nabc[done2]\n` vs `[done]\n[done2]\n`).
//!
//! The fix routes an injected redirect already realized by the live fd-1
//! File binding through `write_default_stdout` in `write_cat_output` (and
//! returns `None` from `open_cat_output_sink` so chunked cats take the same
//! path). A genuine per-command `cat > f` / `cat >> f` is NOT injected, so
//! it keeps its fresh open (truncate / append) — the G11/G12 shapes below
//! pin that discriminator.
//!
//! Pin shape note: the harvest repro nests niu under niu, which rubash's
//! own binary cannot reproduce — `"$THIS_SH" inner.sh` spawns a real child
//! there (real_shell_children opt-in) and the real child is correct. The
//! `source` shape runs the same `execute_direct_shell_script` splice
//! in-process under rubash itself, so the census can pin it directly.
//! GNU expectations below were probed byte-for-byte against the pristine
//! bash 5.3.20 + coreutils 9.4 oracles.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

fn tempdir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rubash4301-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create tempdir");
    dir
}

fn run_sourced(inner: &str, dir: &Path) -> (Option<i32>, Vec<u8>) {
    std::fs::write(dir.join("inner.sh"), inner).expect("write inner.sh");
    let mut command = Command::new(env!("CARGO_BIN_EXE_rubash"));
    command
        .args(["-c", ". ./inner.sh > out.txt 2> err.txt"])
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_remove("BASH_ENV")
        .env_remove("ENV");
    let mut child = command.spawn().expect("spawn rubash");
    let outcome = crate::common::wait_bounded(&mut child, Duration::from_secs(10));
    assert!(
        !outcome.timed_out,
        "rubash timed out (pid {}); stdout={:?} stderr={:?}",
        outcome.pid,
        String::from_utf8_lossy(&outcome.stdout),
        String::from_utf8_lossy(&outcome.stderr)
    );
    (outcome.code, outcome.stderr)
}

fn read(dir: &Path, name: &str) -> Vec<u8> {
    std::fs::read(dir.join(name)).unwrap_or_else(|_| panic!("{name} missing"))
}

const INNER_FF1: &str = "printf 'abc' > s3\ncat s3\necho \"[done]\"\ncat s3\necho \"[done2]\"\n";

#[test]
fn sourced_script_cat_shares_compound_redirect_offset() {
    let dir = tempdir("ff1");
    let (code, stderr) = run_sourced(INNER_FF1, &dir);
    assert_eq!(
        code,
        Some(0),
        "stderr: {:?}",
        String::from_utf8_lossy(&stderr)
    );
    assert_eq!(
        read(&dir, "out.txt"),
        b"abc[done]\nabc[done2]\n",
        "GNU writes 21 bytes; unpatched rubash writes 15 ([done]\\n[done2]\\n)"
    );
    assert_eq!(read(&dir, "err.txt"), b"");
}

#[test]
fn sourced_script_cat_honors_exec_rebind() {
    let dir = tempdir("s7");
    let inner = "printf 'abc' > s3\nexec > f9\ncat s3\necho \"[done]\"\n";
    let (code, stderr) = run_sourced(inner, &dir);
    assert_eq!(
        code,
        Some(0),
        "stderr: {:?}",
        String::from_utf8_lossy(&stderr)
    );
    assert_eq!(
        read(&dir, "out.txt"),
        b"",
        "outer target stays empty after exec > f9"
    );
    assert_eq!(read(&dir, "f9"), b"abc[done]\n");
    assert_eq!(read(&dir, "err.txt"), b"");
}

#[test]
fn sourced_script_genuine_cat_redirect_still_truncates() {
    // Discriminator: a command's OWN `cat > same.txt` inside a script run
    // under `> same.txt` must truncate (GNU: same.txt holds only `abc`),
    // not route through the outer fd-1 binding (which would keep `first`).
    let dir = tempdir("g11");
    let inner = "echo first\nprintf 'abc' > s3\ncat s3 > same.txt\n";
    let mut command = Command::new(env!("CARGO_BIN_EXE_rubash"));
    command
        .args(["-c", ". ./inner.sh > same.txt 2> err.txt"])
        .current_dir(&dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_remove("BASH_ENV")
        .env_remove("ENV");
    std::fs::write(dir.join("inner.sh"), inner).expect("write inner.sh");
    let mut child = command.spawn().expect("spawn rubash");
    let outcome = crate::common::wait_bounded(&mut child, Duration::from_secs(10));
    assert!(!outcome.timed_out, "rubash timed out");
    assert_eq!(outcome.code, Some(0));
    assert_eq!(read(&dir, "same.txt"), b"abc");
    assert_eq!(read(&dir, "err.txt"), b"");
}

#[test]
fn sourced_script_large_cat_shares_offset() {
    // Chunked/streaming cat path (open_cat_output_sink): 100_000 bytes must
    // survive intact ahead of the echo, not be overwritten at offset 0.
    let dir = tempdir("big");
    std::fs::write(dir.join("big"), "x".repeat(100_000)).expect("write big");
    let (code, stderr) = run_sourced("cat big\necho \"[done]\"\n", &dir);
    assert_eq!(
        code,
        Some(0),
        "stderr: {:?}",
        String::from_utf8_lossy(&stderr)
    );
    let out = read(&dir, "out.txt");
    assert_eq!(out.len(), 100_007, "GNU writes 100000 x + [done]\\n");
    assert_eq!(&out[..7], b"xxxxxxx");
    assert_eq!(&out[100_000..], b"[done]\n");
    assert_eq!(read(&dir, "err.txt"), b"");
}
