//! rubash#4640 — in-process `cat` dropped its file operands whenever
//! stdin was a here-document and stdout was redirected to a file: the
//! heredoc arm served the body alone, exit 0, silent data loss. That is
//! the exact autoconf configure shape (`cat confdefs.h - <<_ACEOF
//! >conftest.$ac_ext`), so every compile check ran without its
//! `#define`s.
//!
//! GNU anchors (`third_party/bash` @ 9c465866 + coreutils cat.c):
//! - `redir.c:423` `here_document_to_fd()` binds the heredoc body to
//!   fd 0 like any other input — it does not displace cat's operands.
//! - `redir.c:237` `do_redirections()` opens the command's own `>`
//!   target; neither redirect changes cat.c's operand loop, which reads
//!   operands in argv order and serves `-' from fd 0 at its position.
//! - coreutils cat.c reads stdin through one shared offset: a second
//!   `-' operand stands at EOF and serves nothing, while a read
//!   FAILURE (closed fd 0, EISDIR) is per-operand.
//!
//! Expectations verified byte-for-byte against the GNU oracle (22-case
//! matrix probe, byte-identical runs before/after the fix).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

fn tempdir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rubash4640-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create tempdir");
    dir
}

fn run_script(dir: &Path, name: &str, script: &str) -> (Option<i32>, Vec<u8>, Vec<u8>) {
    std::fs::write(dir.join(name), script).expect("write script");
    let mut command = Command::new(env!("CARGO_BIN_EXE_rubash"));
    command
        .arg(format!("./{name}"))
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_remove("BASH_ENV")
        .env_remove("ENV");
    let mut child = command.spawn().expect("spawn rubash");
    let outcome = crate::common::wait_bounded(&mut child, Duration::from_secs(20));
    assert!(
        !outcome.timed_out,
        "rubash timed out (pid {}); stdout={:?} stderr={:?}",
        outcome.pid,
        String::from_utf8_lossy(&outcome.stdout),
        String::from_utf8_lossy(&outcome.stderr)
    );
    (outcome.code, outcome.stdout, outcome.stderr)
}

fn read(dir: &Path, name: &str) -> Vec<u8> {
    std::fs::read(dir.join(name)).unwrap_or_else(|_| panic!("{name} missing"))
}

/// Script prologue laying down the shared fixture files.
const FIXTURE: &str = "printf 'DEFS\\n' > defs.h\n\
                       printf 'AAA\\n' > a.h\n\
                       printf 'BBB\\n' > b.h\n\
                       printf 'IN\\n' > in.txt\n";

#[test]
fn issue4640_operand_and_dash_served_before_heredoc_into_file() {
    let dir = tempdir("repro");
    let (code, stdout, stderr) = run_script(
        &dir,
        "s.sh",
        &format!("{FIXTURE}cat defs.h - <<E > out\nSTDIN\nE\nrc=$?\necho \"rc=$rc\"\n"),
    );
    assert_eq!(
        code,
        Some(0),
        "stderr: {:?}",
        String::from_utf8_lossy(&stderr)
    );
    assert_eq!(stdout, b"rc=0\n");
    assert_eq!(stderr, b"");
    // GNU order: operand file, then the heredoc body at the `-' position.
    assert_eq!(read(&dir, "out"), b"DEFS\nSTDIN\n");
}

#[test]
fn issue4640_redirect_before_heredoc_same_result() {
    let dir = tempdir("order");
    let (code, _, stderr) = run_script(
        &dir,
        "s.sh",
        &format!("{FIXTURE}cat defs.h - > out <<E\nSTDIN\nE\n"),
    );
    assert_eq!(
        code,
        Some(0),
        "stderr: {:?}",
        String::from_utf8_lossy(&stderr)
    );
    assert_eq!(stderr, b"");
    assert_eq!(read(&dir, "out"), b"DEFS\nSTDIN\n");
}

#[test]
fn issue4640_quoted_delimiter_operands_kept() {
    let dir = tempdir("quoted");
    let (_, _, stderr) = run_script(
        &dir,
        "s.sh",
        &format!("{FIXTURE}cat defs.h - <<'E' > out\nSTDIN\nE\n"),
    );
    assert_eq!(stderr, b"");
    assert_eq!(read(&dir, "out"), b"DEFS\nSTDIN\n");
}

#[test]
fn issue4640_multiple_operands_dash_in_middle() {
    let dir = tempdir("multi");
    let (_, _, stderr) = run_script(
        &dir,
        "s.sh",
        &format!("{FIXTURE}cat a.h - b.h <<E > out\nSTDIN\nE\n"),
    );
    assert_eq!(stderr, b"");
    assert_eq!(read(&dir, "out"), b"AAA\nSTDIN\nBBB\n");
}

#[test]
fn issue4640_operand_only_heredoc_not_read() {
    // No `-' operand: the heredoc body must NOT appear (GNU never reads
    // fd 0 without a `-' operand).
    let dir = tempdir("oponly");
    let (_, _, stderr) = run_script(
        &dir,
        "s.sh",
        &format!("{FIXTURE}cat a.h b.h <<E > out\nSTDIN\nE\n"),
    );
    assert_eq!(stderr, b"");
    assert_eq!(read(&dir, "out"), b"AAA\nBBB\n");
}

#[test]
fn issue4640_append_target_operands_kept() {
    let dir = tempdir("append");
    let (_, _, stderr) = run_script(
        &dir,
        "s.sh",
        &format!("{FIXTURE}cat defs.h - <<E >> out\nSTDIN\nE\n"),
    );
    assert_eq!(stderr, b"");
    assert_eq!(read(&dir, "out"), b"DEFS\nSTDIN\n");
}

#[test]
fn issue4640_stdin_only_faces_unchanged() {
    // `cat <<E > out` and `cat - <<E > out` keep the pre-#4640 shape.
    let dir = tempdir("stdinonly");
    let (_, _, stderr) = run_script(
        &dir,
        "s.sh",
        "cat <<E > out1\nSTDIN\nE\ncat - <<E > out2\nSTDIN\nE\n",
    );
    assert_eq!(stderr, b"");
    assert_eq!(read(&dir, "out1"), b"STDIN\n");
    assert_eq!(read(&dir, "out2"), b"STDIN\n");
}

#[test]
fn issue4640_no_redirect_operand_dash_order_unchanged() {
    let dir = tempdir("stdout");
    let (_, stdout, _) = run_script(
        &dir,
        "s.sh",
        &format!("{FIXTURE}cat defs.h - <<E\nSTDIN\nE\n"),
    );
    assert_eq!(stdout, b"DEFS\nSTDIN\n");
}

#[test]
fn issue4640_dash_read_once_shared_offset() {
    // coreutils cat.c: stdin is one shared offset — the second `-'
    // stands at EOF. Pre-fix the operand loop re-served an in-memory
    // source once per `-' (heredoc body printed twice).
    let dir = tempdir("dashonce");
    let (_, _, stderr) = run_script(
        &dir,
        "s.sh",
        &format!(
            "{FIXTURE}cat - - <<E > out\nSTDIN\nE\ncat - - < in.txt > out2\ncat a.h - b.h - <<E > out3\nSTDIN\nE\n"
        ),
    );
    assert_eq!(stderr, b"");
    assert_eq!(read(&dir, "out"), b"STDIN\n");
    assert_eq!(read(&dir, "out2"), b"IN\n");
    assert_eq!(read(&dir, "out3"), b"AAA\nSTDIN\nBBB\n");
}

#[test]
fn issue4640_missing_operand_reports_and_keeps_dash() {
    // GNU cat.c: operand failure prints the diagnostic, sets exit 1,
    // and the loop continues — the `-' still serves the heredoc.
    let dir = tempdir("missing");
    let (_, stdout, stderr) = run_script(
        &dir,
        "s.sh",
        &format!("{FIXTURE}cat missing.h - <<E > out\nSTDIN\nE\nrc=$?\necho \"rc=$rc\"\n"),
    );
    assert_eq!(stdout, b"rc=1\n");
    assert_eq!(stderr, b"cat: missing.h: No such file or directory\n");
    assert_eq!(read(&dir, "out"), b"STDIN\n");
}

#[test]
fn issue4640_here_string_and_pipe_controls_unchanged() {
    let dir = tempdir("controls");
    let (_, _, stderr) = run_script(
        &dir,
        "s.sh",
        &format!(
            "{FIXTURE}cat defs.h - <<<STDIN > out1\necho STDIN | cat defs.h - > out2\ncat defs.h - < in.txt > out3\n"
        ),
    );
    assert_eq!(stderr, b"");
    assert_eq!(read(&dir, "out1"), b"DEFS\nSTDIN\n");
    assert_eq!(read(&dir, "out2"), b"DEFS\nSTDIN\n");
    assert_eq!(read(&dir, "out3"), b"DEFS\nIN\n");
}

#[test]
fn issue4640_usr_bin_cat_spelling_operands_kept() {
    let dir = tempdir("usrbin");
    let (_, _, stderr) = run_script(
        &dir,
        "s.sh",
        &format!("{FIXTURE}/usr/bin/cat defs.h - <<E > out\nSTDIN\nE\n"),
    );
    assert_eq!(stderr, b"");
    assert_eq!(read(&dir, "out"), b"DEFS\nSTDIN\n");
}

#[test]
fn issue4640_formatting_option_operands_kept() {
    let dir = tempdir("dashA");
    let (_, _, stderr) = run_script(
        &dir,
        "s.sh",
        &format!("{FIXTURE}cat -A defs.h - <<E > out\nSTDIN\nE\n"),
    );
    assert_eq!(stderr, b"");
    assert_eq!(read(&dir, "out"), b"DEFS$\nSTDIN$\n");
}

#[test]
fn issue4640_piped_stage_operands_kept() {
    let dir = tempdir("pipe");
    let (_, stdout, _) = run_script(
        &dir,
        "s.sh",
        &format!("{FIXTURE}cat a.h - <<E | tr a-z A-Z\nstdin\nE\n"),
    );
    assert_eq!(stdout, b"AAA\nSTDIN\n");
}

#[test]
fn issue4640_autoconf_conftest_shape() {
    // The literal autoconf body that motivated the issue: the generated
    // conftest must carry the #defines AND the program text, or every
    // configure check silently compiles without its defines.
    let dir = tempdir("autoconf");
    let (_, stdout, stderr) = run_script(
        &dir,
        "s.sh",
        "printf '#define A 1\\n' > confdefs.h\n\
         cat confdefs.h - <<_ACEOF >conftest.ac\nint main() { return 0; }\n_ACEOF\nrc=$?\necho \"rc=$rc\"\ncat conftest.ac\n",
    );
    assert_eq!(stderr, b"", "unexpected stderr");
    assert_eq!(stdout, b"rc=0\n#define A 1\nint main() { return 0; }\n");
}

#[test]
fn issue4640_noclobber_operands_kept() {
    // `set -C`: a fresh target is created and served normally (the
    // #4138 parked-open adoption) — operands must not regress there.
    let dir = tempdir("noclobber");
    let (code, stdout, stderr) = run_script(
        &dir,
        "s.sh",
        &format!("{FIXTURE}set -C\ncat defs.h - <<E > out\nSTDIN\nE\nrc=$?\necho \"rc=$rc\"\n"),
    );
    assert_eq!(code, Some(0));
    assert_eq!(stdout, b"rc=0\n");
    assert_eq!(stderr, b"");
    assert_eq!(read(&dir, "out"), b"DEFS\nSTDIN\n");
}
