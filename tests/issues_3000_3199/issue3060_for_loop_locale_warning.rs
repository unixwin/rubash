//! Regression pins for rubash#3060 — `for` loop variable locale warnings.
//! Compares `rubash` directly against the host `bash` oracle so host
//! libc `setlocale` errno suffix behavior never causes false failures.
#![cfg(unix)]

use std::path::PathBuf;
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_rubash");

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rubash-3060-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch dir");
    dir
}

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

fn gnu_bash() -> Option<String> {
    for candidate in ["/bin/bash", "/usr/bin/bash", "bash"] {
        if let Ok(out) = Command::new(candidate).arg("--version").output() {
            if out.status.success() {
                return Some(candidate.to_string());
            }
        }
    }
    None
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

fn run_script(tag: &str, body: &str) -> (String, String, String, Option<i32>) {
    run_script_with(BIN, tag, body)
}

fn assert_matches_gnu(tag: &str, body: &str, expected_stdout: &str, fallback_needles: &[&str]) {
    let (path, stdout, stderr, code) = run_script_with(BIN, tag, body);
    assert_eq!(code, Some(0));
    assert_eq!(stdout, expected_stdout);
    if let Some(bash) = gnu_bash() {
        let gnu_tag = format!("{tag}-gnu");
        let (b_path, b_stdout, b_stderr, b_code) = run_script_with(&bash, &gnu_tag, body);
        assert_eq!(code, b_code);
        assert_eq!(stdout, b_stdout);
        assert_eq!(stderr, b_stderr.replace(&b_path, &path));
    } else {
        for needle in fallback_needles {
            assert!(
                stderr.contains(needle),
                "expected {needle:?} in stderr: {stderr}"
            );
        }
    }
}

#[test]
fn issue3060_for_loop_lc_all_warns_once() {
    assert_matches_gnu(
        "single",
        "for LC_ALL in bogus_FOR_LOCALE; do :; done\necho done\n",
        "done\n",
        &["line 1: warning: setlocale: LC_ALL: cannot change locale (bogus_FOR_LOCALE)"],
    );
}

#[test]
fn issue3060_for_loop_echo_body_warns_once() {
    assert_matches_gnu(
        "echo-body",
        "for LC_ALL in bogus_FOR_LOCALE; do echo done; done\n",
        "done\n",
        &["line 1: warning: setlocale: LC_ALL: cannot change locale (bogus_FOR_LOCALE)"],
    );
}

#[test]
fn issue3060_for_loop_two_iterations_warn_twice() {
    assert_matches_gnu(
        "two-iter",
        "for LC_ALL in bogus_FOR_LOCALE bogus_FOR_LOCALE; do :; done\necho done\n",
        "done\n",
        &["line 1: warning: setlocale: LC_ALL: cannot change locale (bogus_FOR_LOCALE)"],
    );
}

#[test]
fn issue3060_for_loop_positional_params_warns_once() {
    assert_matches_gnu(
        "posparams",
        "set -- bogus_FOR_LOCALE\nfor LC_ALL; do echo \"[$LC_ALL]\"; done\n",
        "[bogus_FOR_LOCALE]\n",
        &["line 2: warning: setlocale: LC_ALL: cannot change locale (bogus_FOR_LOCALE)"],
    );
}

#[test]
fn issue3060_function_local_loop_variable_warns_once() {
    assert_matches_gnu(
        "funclocal",
        "f() { local LC_ALL; for LC_ALL in bogus_FOR_LOCALE; do :; done; }\nf\necho done\n",
        "done\n",
        &["line 1: warning: setlocale: LC_ALL: cannot change locale (bogus_FOR_LOCALE)"],
    );
}

#[test]
fn issue3060_nested_loop_warns_once() {
    assert_matches_gnu(
        "nested",
        "for LC_ALL in bogus_FOR_LOCALE; do for x in a b; do :; done; done\necho done\n",
        "done\n",
        &["line 1: warning: setlocale: LC_ALL: cannot change locale (bogus_FOR_LOCALE)"],
    );
}

#[test]
fn issue3060_category_loop_variable_warns_once_with_its_own_name() {
    assert_matches_gnu(
        "category",
        "for LC_CTYPE in bogus_CTYPE_LOCALE; do :; done\necho done\n",
        "done\n",
        &["line 1: warning: setlocale: LC_CTYPE: cannot change locale (bogus_CTYPE_LOCALE)"],
    );
}

#[test]
fn issue3060_silent_loop_cases_stay_silent() {
    let (_path, stdout, stderr, code) = run_script(
        "silent",
        "for x in bogus_FOR_LOCALE; do :; done\nfor LANG in bogus_LANG_LOCALE; do :; done\necho done\n",
    );
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "done\n");
    assert_eq!(stderr, "", "no setlocale warning in the silent cases");
}

#[test]
fn issue3060_nameref_loop_variable_retargets_silently() {
    let (_path, stdout, stderr, code) = run_script(
        "nameref",
        "declare -n ref=LC_ALL\nfor ref in bogus_FOR_LOCALE; do :; done\necho \"[$LC_ALL]\"\n",
    );
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "[]\n");
    assert_eq!(stderr, "", "nameref retarget must not warn");
}
