//! Regression pins for rubash#1692 — assigning an invalid locale name
//! produced no diagnostic, where GNU bash warns:
//!   bash: warning: setlocale: LC_ALL: cannot change locale (bogus_LOCALE)
//!
//! Whether `: <strerror(errno)>` is appended on the first warning, on every
//! warning, or omitted (e.g. startup vs. assignment, glibc 2.39 vs. newer
//! glibc vs. macOS) depends on the host libc's `setlocale` errno behavior.
//! Therefore each test compares `rubash` directly against the host `bash`
//! oracle running the exact same script/environment in a fresh process.
//!
//! The exact comparison is only valid against a bash from the repository's
//! 5.3 target series: bash 5.2 warns *twice* for the `export LC_ALL=...`
//! operand (once for the builtin, once for the assignment it performs)
//! where 5.3 — and rubash — warn once, so a 5.2 oracle false-fails the
//! exact comparison (CodeRabbit Major on #4407). `gnu_bash()` therefore
//! gates on the oracle's version; with no 5.3.x oracle each test uses its
//! structural fallback assertions instead.
#![cfg(unix)]

use std::path::PathBuf;
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_rubash");

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rubash-1692-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

/// Base command with the whole locale family removed from the
/// inherited environment so each case starts from a known state.
fn base(program: &str) -> Command {
    let mut cmd = Command::new(program);
    for var in [
        "LANG",
        "LC_ALL",
        "LC_COLLATE",
        "LC_CTYPE",
        "LC_MESSAGES",
        "LC_NUMERIC",
        "LC_TIME",
    ] {
        cmd.env_remove(var);
    }
    cmd.stdin(std::process::Stdio::null());
    cmd
}

/// Discover a runnable `bash`, regardless of version.
fn gnu_bash_any() -> Option<String> {
    for candidate in ["/bin/bash", "/usr/bin/bash", "bash"] {
        if let Ok(out) = Command::new(candidate).arg("--version").output() {
            if out.status.success() {
                return Some(candidate.to_string());
            }
        }
    }
    None
}

/// The oracle for the *exact* stderr comparisons: a bash from the 5.3
/// target series only (see the module docs). Any other version — 5.2,
/// 3.2, a future 5.4 — returns `None` here so the tests take their
/// structural fallback instead of false-failing on a warning-count or
/// wording difference that is the oracle's, not rubash's.
fn gnu_bash() -> Option<String> {
    let candidate = gnu_bash_any()?;
    let out = Command::new(&candidate).arg("--version").output().ok()?;
    if !out.status.success() {
        return None;
    }
    let banner = String::from_utf8_lossy(&out.stdout);
    // "GNU bash, version 5.3.0(1)-release (x86_64-pc-linux-gnu)"
    let version = banner.lines().next()?.split("version ").nth(1)?;
    if version.starts_with("5.3.") {
        Some(candidate)
    } else {
        None
    }
}

fn run_script_with(program: &str, tag: &str, body: &str) -> (String, String, String, Option<i32>) {
    let dir = scratch(tag);
    let script = dir.join("probe.sh");
    std::fs::write(&script, body).expect("write script");
    let output = base(program)
        .arg(&script)
        .current_dir(&dir)
        .output()
        .expect("run shell");
    let result = (
        script.to_string_lossy().into_owned(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    );
    let _ = std::fs::remove_dir_all(&dir);
    result
}

#[test]
fn issue1692_assignment_form_warns_like_gnu() {
    let body = "export LC_ALL=bogus_LOCALE\nLC_ALL=bogus_LOCALE\necho after\n";
    let (path, stdout, stderr, code) = run_script_with(BIN, "assign", body);
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "after\n", "stdout is unaffected by the warning");
    if let Some(bash) = gnu_bash() {
        let (b_path, b_stdout, b_stderr, b_code) = run_script_with(&bash, "assign-gnu", body);
        assert_eq!(code, b_code);
        assert_eq!(stdout, b_stdout);
        assert_eq!(stderr, b_stderr.replace(&b_path, &path));
    } else {
        assert!(stderr.contains(&format!(
            "{path}: line 1: warning: setlocale: LC_ALL: cannot change locale (bogus_LOCALE)"
        )));
        assert!(stderr.contains(&format!(
            "{path}: line 2: warning: setlocale: LC_ALL: cannot change locale (bogus_LOCALE)"
        )));
    }
}

#[test]
fn issue1692_category_assignment_warns_with_its_own_name() {
    let body = "LC_CTYPE=bogus_CTYPE_LOCALE\necho after\n";
    let (path, stdout, stderr, code) = run_script_with(BIN, "category", body);
    assert_eq!(code, Some(0));
    if let Some(bash) = gnu_bash() {
        let (b_path, b_stdout, b_stderr, b_code) = run_script_with(&bash, "category-gnu", body);
        assert_eq!(code, b_code);
        assert_eq!(stdout, b_stdout);
        assert_eq!(stderr, b_stderr.replace(&b_path, &path));
    } else {
        assert!(stderr.contains(&format!(
            "{path}: line 1: warning: setlocale: LC_CTYPE: cannot change locale (bogus_CTYPE_LOCALE)"
        )));
    }
}

#[test]
fn issue1692_silent_cases_stay_silent() {
    // LANG never warns; a category assignment under a non-empty LC_ALL
    // is not attempted; clearing LC_ALL is silent.
    let (_path, stdout, stderr, code) = run_script_with(
        BIN,
        "silent",
        "LANG=bogus_LANG_LOCALE\nLC_ALL=C\nLC_CTYPE=bogus_CTYPE_LOCALE\nLC_ALL=\necho after\n",
    );
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "after\n");
    assert_eq!(stderr, "", "no setlocale warning in the silent cases");
}

#[test]
fn issue1692_startup_environment_warns_for_lc_all_only() {
    let output = base(BIN)
        .env("LC_ALL", "bogus_LOCALE")
        .args(["-c", "echo hi"])
        .output()
        .expect("run rubash");
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "hi\n");
    let stderr = String::from_utf8_lossy(&output.stderr);
    if let Some(bash) = gnu_bash() {
        let b_out = base(&bash)
            .env("LC_ALL", "bogus_LOCALE")
            .args(["-c", "echo hi"])
            .output()
            .expect("run bash");
        let b_stderr = String::from_utf8_lossy(&b_out.stderr);
        let expected = b_stderr.replacen(&bash, BIN, 1);
        assert_eq!(stderr, expected);
    } else {
        assert!(stderr.starts_with(&format!(
            "{BIN}: warning: setlocale: LC_ALL: cannot change locale (bogus_LOCALE)"
        )));
    }

    for (var, value) in [
        ("LANG", "bogus_LANG_LOCALE"),
        ("LC_CTYPE", "bogus_CTYPE_LOCALE"),
    ] {
        let output = base(BIN)
            .env(var, value)
            .args(["-c", "echo hi"])
            .output()
            .expect("run rubash");
        assert_eq!(output.status.code(), Some(0));
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            "",
            "startup {var} must not warn (only LC_ALL does)"
        );
    }
}

#[test]
fn issue1692_temporary_env_warns_only_when_it_binds() {
    // External command: the temp assignment never binds in the shell —
    // silent. Builtin: it binds — warns.
    let body = "LC_ALL=bogus_LOCALE /usr/bin/true\necho \"ext:$?\"\nLC_ALL=bogus_LOCALE echo hi\n";
    let (path, stdout, stderr, code) = run_script_with(BIN, "tempenv", body);
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "ext:0\nhi\n");
    if let Some(bash) = gnu_bash() {
        let (b_path, b_stdout, b_stderr, b_code) = run_script_with(&bash, "tempenv-gnu", body);
        assert_eq!(code, b_code);
        assert_eq!(stdout, b_stdout);
        assert_eq!(stderr, b_stderr.replace(&b_path, &path));
    } else {
        // Exactly one warning, attributed to line 3 — the builtin's
        // temporary assignment, which binds. A bare `contains` would
        // also accept a second warning on line 1, i.e. a regression
        // that binds the external command's assignment in the parent
        // shell despite the silence requirement (CodeRabbit Minor on
        // #4407). The strerror suffix after the locale name may vary.
        let warnings: Vec<&str> = stderr
            .lines()
            .filter(|line| line.contains("warning: setlocale"))
            .collect();
        assert_eq!(
            warnings.len(),
            1,
            "exactly one setlocale warning expected, stderr: {stderr}"
        );
        assert!(
            warnings[0].contains(&format!(
                "{path}: line 3: warning: setlocale: LC_ALL: cannot change locale (bogus_LOCALE)"
            )),
            "the single warning must be the line-3 one, stderr: {stderr}"
        );
    }
}
