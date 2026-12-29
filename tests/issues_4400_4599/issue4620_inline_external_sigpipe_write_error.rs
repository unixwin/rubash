//! Issue rubash#4620 regression (companion to rubash#4445 / PR #4609):
//! inline emulated external producer arms (`cat`, `sed`, `grep`, `tr`, `head`)
//! writing past `DEAD_PIPE_CAPACITY` into a non-reading downstream stage
//! (`... | true`) must fold write errors under `trap '' PIPE` into
//! `{program}: write error: Broken pipe` (routed through the stage's own fd-2
//! binding) with status 1, while keeping silent 141 for default and caught
//! `SIGPIPE` dispositions.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

fn run_stdin(script: &str) -> (Option<i32>, String, String) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_remove("BASH_ENV")
        .env_remove("WINUXSH_ROOT")
        .spawn()
        .expect("spawn rubash");
    child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(script.as_bytes())
        .expect("write script to stdin");
    let output = child.wait_with_output().expect("wait for rubash");
    (
        output.status.code(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

fn shell_path(path: &Path) -> String {
    path.display().to_string().replace('\\', "/")
}

fn big_producer_prelude() -> String {
    let line = "abcdefghij".repeat(10); // 100 bytes
    format!("L='{line}'\ngen() {{ local i=0; while [ $((i += 1)) -le 900 ]; do printf '%s\\n' \"$L\"; done; }}\n")
}

#[test]
fn issue4620_ignored_sigpipe_folds_inline_grep_tr_head_write_errors() {
    let prelude = big_producer_prelude();
    let dir = std::env::temp_dir().join(format!("rubash-issue4620-ignored-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    let err_file = dir.join("grep_err.txt");
    let err_path = shell_path(&err_file);

    for (prog, stage) in [
        ("grep", "grep a"),
        ("tr", "tr a A"),
        ("head", "head -n 900"),
    ] {
        let script = format!(
            "{prelude}\
             trap '' PIPE\n\
             gen | {stage} | true\n\
             echo \"PS=${{PIPESTATUS[1]}}\"\n"
        );
        let (code, stdout, stderr) = run_stdin(&script);
        assert_eq!(code, Some(0), "{prog}: {stdout:?} {stderr:?}");
        assert_eq!(
            stdout.trim(),
            "PS=1",
            "{prog}: expected status 1 under trap '' PIPE, got {stdout:?} / {stderr:?}"
        );
        assert_eq!(
            stderr,
            format!("{prog}: write error: Broken pipe\n"),
            "{prog}: unexpected stderr"
        );
    }

    // Verify diagnostic routes through the stage's own fd-2 binding.
    let redir_script = format!(
        "{prelude}\
         trap '' PIPE\n\
         gen | grep a 2>'{err_path}' | true\n\
         echo \"PS=${{PIPESTATUS[1]}}\"\n"
    );
    let (code, stdout, stderr) = run_stdin(&redir_script);
    assert_eq!(code, Some(0));
    assert_eq!(stdout.trim(), "PS=1");
    assert_eq!(
        stderr, "",
        "stage 2> must capture the write-error diagnostic"
    );
    let captured = std::fs::read_to_string(&err_file).unwrap_or_default();
    assert_eq!(captured, "grep: write error: Broken pipe\n");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn issue4620_default_and_caught_sigpipe_stay_silent_141() {
    let prelude = big_producer_prelude();
    for (label, trap_line) in [("default", ""), ("caught", "trap 'echo CAUGHT >&2' PIPE")] {
        for (prog, stage) in [("grep", "grep a"), ("tr", "tr a A")] {
            let script = format!(
                "{prelude}\
                 {trap_line}\n\
                 gen | {stage} | true\n\
                 echo \"PS=${{PIPESTATUS[1]}}\"\n"
            );
            let (code, stdout, stderr) = run_stdin(&script);
            assert_eq!(code, Some(0), "{label}/{prog}: {stdout:?} {stderr:?}");
            assert_eq!(
                stdout.trim(),
                "PS=141",
                "{label}/{prog}: expected silent 141, got {stdout:?} / {stderr:?}"
            );
            assert_eq!(
                stderr, "",
                "{label}/{prog}: must remain silent without firing trap or write error"
            );
        }
    }
}

#[cfg(windows)]
#[test]
fn issue4620_windows_ignored_sigpipe_folds_inline_cat_and_sed() {
    let dir = std::env::temp_dir().join(format!("rubash-issue4620-win-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    let big = dir.join("big.txt");
    let line = format!("{}\n", "abcdefghij".repeat(10));
    std::fs::write(&big, line.repeat(1200)).expect("write big fixture");
    let big_path = shell_path(&big);
    let err_file = dir.join("cat_err.txt");
    let err_path = shell_path(&err_file);
    let prelude = big_producer_prelude();

    // 1. Inline cat with large file operand -> true
    let script = format!(
        "trap '' PIPE\n\
         cat '{big_path}' | true\n\
         echo \"PS=${{PIPESTATUS[0]}}\"\n"
    );
    let (code, stdout, stderr) = run_stdin(&script);
    assert_eq!(code, Some(0));
    assert_eq!(stdout.trim(), "PS=1");
    assert_eq!(stderr, "cat: write error: Broken pipe\n");

    // 2. Stage-scoped fd-2 routing on inline cat
    let redir_script = format!(
        "trap '' PIPE\n\
         cat '{big_path}' 2>'{err_path}' | true\n\
         echo \"PS=${{PIPESTATUS[0]}}\"\n"
    );
    let (code, stdout, stderr) = run_stdin(&redir_script);
    assert_eq!(code, Some(0));
    assert_eq!(stdout.trim(), "PS=1");
    assert_eq!(stderr, "");
    assert_eq!(
        std::fs::read_to_string(&err_file).unwrap_or_default(),
        "cat: write error: Broken pipe\n"
    );

    // 3. Inline cat stdin passthrough & inline sed (PATH='' ensures inline sed)
    let sed_cat_script = format!(
        "{prelude}\
         trap '' PIPE\n\
         gen | cat | true\n\
         echo \"CAT_PS=${{PIPESTATUS[1]}}\"\n\
         PATH=''\n\
         gen | sed 's/a/A/' | true\n\
         echo \"SED_PS=${{PIPESTATUS[1]}}\"\n"
    );
    let (code, stdout, stderr) = run_stdin(&sed_cat_script);
    assert_eq!(code, Some(0));
    assert!(stdout.contains("CAT_PS=1") && stdout.contains("SED_PS=1"));
    assert!(
        stderr.contains("cat: write error: Broken pipe\n")
            && stderr.contains("sed: write error: Broken pipe\n"),
        "unexpected stderr: {stderr:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

// The parent closes the read end after spawn. A fast cat can finish
// before that close if the entire file fits in an enlarged Linux pipe.
// Exceed the usual 1 MiB pipe-max-size so a write must see the close.
#[cfg(unix)]
fn write_external_fixture(path: &Path) {
    std::fs::write(path, b"abcdefghij\n".repeat(200_000)).expect("write big fixture");
}

#[cfg(unix)]
#[test]
fn issue4620_external_stage_stdin_redirect_ignored_sigpipe_write_errors() {
    let dir = std::env::temp_dir().join(format!(
        "rubash-issue4620-ext-ignored-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    let big = dir.join("big.txt");
    write_external_fixture(&big);
    let big_path = shell_path(&big);
    let err_file = dir.join("cat_err.txt");
    let err_path = shell_path(&err_file);

    for (prog, stage) in [
        ("cat", format!("cat < '{big_path}'")),
        ("tr", format!("tr a A < '{big_path}'")),
        ("tr", format!("tr -d z < '{big_path}'")),
    ] {
        let script = format!(
            "trap '' PIPE\n\
             {stage} | true\n\
             echo \"PS=${{PIPESTATUS[0]}}:${{PIPESTATUS[1]}}\"\n"
        );
        let (code, stdout, stderr) = run_stdin(&script);
        assert_eq!(code, Some(0), "{stage}: {stdout:?} {stderr:?}");
        assert_eq!(
            stdout.trim(),
            "PS=1:0",
            "{stage}: expected status 1:0 under trap '' PIPE, got {stdout:?} / {stderr:?}"
        );
        // GNU coreutils 9.x `cat` prints `cat: -: Broken pipe` on copy_file_range/stdin
        // EPIPE, while older GNU / BSD / rubash print `{prog}: write error: Broken pipe`.
        assert!(
            stderr.contains(&format!("{prog}:")) && stderr.contains("Broken pipe"),
            "{stage}: expected {prog} Broken pipe diagnostic, got {stderr:?}"
        );
    }

    // Verify diagnostic routes through the stage's own fd-2 binding (`2>err`).
    let redir_script = format!(
        "trap '' PIPE\n\
         cat < '{big_path}' 2>'{err_path}' | true\n\
         echo \"PS=${{PIPESTATUS[0]}}:${{PIPESTATUS[1]}}\"\n"
    );
    let (code, stdout, stderr) = run_stdin(&redir_script);
    assert_eq!(code, Some(0));
    assert_eq!(stdout.trim(), "PS=1:0");
    assert_eq!(stderr, "", "stage 2> must capture write-error diagnostic");
    let captured = std::fs::read_to_string(&err_file).unwrap_or_default();
    assert!(
        captured.contains("cat:") && captured.contains("Broken pipe"),
        "expected captured cat Broken pipe diagnostic, got {captured:?}"
    );

    // Merged `2>&1 | true` also closes the dead pipe cleanly without hanging or rewriting to 141.
    let merged_script = format!(
        "trap '' PIPE\n\
         cat < '{big_path}' 2>&1 | true\n\
         echo \"PS=${{PIPESTATUS[0]}}:${{PIPESTATUS[1]}}\"\n"
    );
    let (code, stdout, stderr) = run_stdin(&merged_script);
    assert_eq!(code, Some(0));
    assert_eq!(stdout.trim(), "PS=1:0");
    assert_eq!(stderr, "");

    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn issue4620_external_stage_stdin_redirect_default_and_caught_sigpipe_141() {
    let dir = std::env::temp_dir().join(format!(
        "rubash-issue4620-ext-default-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    let big = dir.join("big.txt");
    write_external_fixture(&big);
    let big_path = shell_path(&big);

    for (label, trap_line) in [("default", ""), ("caught", "trap 'echo CAUGHT >&2' PIPE")] {
        for stage in [
            format!("cat < '{big_path}'"),
            format!("tr a A < '{big_path}'"),
        ] {
            let script = format!(
                "{trap_line}\n\
                 {stage} | true\n\
                 echo \"PS=${{PIPESTATUS[0]}}:${{PIPESTATUS[1]}}\"\n"
            );
            let (code, stdout, stderr) = run_stdin(&script);
            assert_eq!(code, Some(0), "{label}/{stage}: {stdout:?} {stderr:?}");
            assert_eq!(
                stdout.trim(),
                "PS=141:0",
                "{label}/{stage}: expected silent 141:0, got {stdout:?} / {stderr:?}"
            );
            assert_eq!(
                stderr, "",
                "{label}/{stage}: must stay silent without firing trap or write error"
            );
        }
    }

    let _ = std::fs::remove_dir_all(&dir);
}
