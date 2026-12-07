//! Regression pins for rubash#3009 — `printf -v` locale warnings.
//! Compares `rubash` directly against the host `bash` oracle so host
//! libc `setlocale` errno suffix behavior never causes false failures.
#![cfg(unix)]

use std::path::PathBuf;
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_rubash");

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rubash-3009-{tag}-{}", std::process::id()));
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
fn issue3009_printf_v_lc_all_warns_like_gnu() {
    assert_matches_gnu(
        "printf-v-lc-all",
        "printf -v LC_ALL bogus_LOCALE\necho \"after:[$LC_ALL]\"\n",
        "after:[bogus_LOCALE]\n",
        &["line 1: warning: setlocale: LC_ALL: cannot change locale (bogus_LOCALE)"],
    );
}

#[test]
fn issue3009_printf_v_category_warns_with_its_own_name() {
    assert_matches_gnu(
        "printf-v-category",
        "printf -v LC_CTYPE bogus_CTYPE_LOCALE\necho after\n",
        "after\n",
        &["line 1: warning: setlocale: LC_CTYPE: cannot change locale (bogus_CTYPE_LOCALE)"],
    );
}

#[test]
fn issue3009_printf_v_repeat_bind_matches_gnu() {
    assert_matches_gnu(
        "printf-v-repeat",
        "printf -v LC_ALL bogus_LOCALE\nprintf -v LC_ALL bogus_LOCALE\necho after\n",
        "after\n",
        &[
            "line 1: warning: setlocale: LC_ALL: cannot change locale (bogus_LOCALE)",
            "line 2: warning: setlocale: LC_ALL: cannot change locale (bogus_LOCALE)",
        ],
    );
}

#[test]
fn issue3009_printf_v_lang_is_silent_but_feeds_category_precedence() {
    assert_matches_gnu(
        "printf-v-lang",
        "printf -v LANG bogus_LANG_LOCALE\nprintf -v LC_CTYPE ''\necho after\n",
        "after\n",
        &["line 2: warning: setlocale: LC_CTYPE: cannot change locale (bogus_LANG_LOCALE)"],
    );
}

#[test]
fn issue3009_printf_v_silent_faces_stay_silent() {
    let (_path, stdout, stderr, code) = run_script(
        "printf-v-silent",
        "printf -v LC_ALL C\n\
         declare -n r=LC_ALL\n\
         printf -v r bogus_LOCALE\n\
         printf 'abc%n' LC_TIME >/dev/null\n\
         echo \"after:[$LC_ALL]\"\n",
    );
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "after:[bogus_LOCALE]\n");
    assert_eq!(stderr, "", "no setlocale warning in the silent faces");
}

#[test]
fn issue3009_printf_v_array_element_bind_is_silent() {
    let (_path, stdout, stderr, code) = run_script(
        "printf-v-element",
        "printf -v 'LC_ALL[0]' bogus_LOCALE\necho after\n",
    );
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "after\n");
    assert_eq!(stderr, "", "array-element bind must not warn");
}

#[test]
fn issue3009_printf_v_after_plain_bind_still_warns() {
    assert_matches_gnu(
        "mixed-channels",
        "LC_ALL=bogus_LOCALE\nprintf -v LC_ALL bogus_LOCALE\necho after\n",
        "after\n",
        &[
            "line 1: warning: setlocale: LC_ALL: cannot change locale (bogus_LOCALE)",
            "line 2: warning: setlocale: LC_ALL: cannot change locale (bogus_LOCALE)",
        ],
    );
}

#[test]
fn issue3009_control_channels_warn_in_the_same_shape() {
    assert_matches_gnu(
        "controls",
        "LC_ALL=bogus_LOCALE\ndeclare LC_NUMERIC=bogus_NUMERIC_LOCALE\necho after\n",
        "after\n",
        &["line 1: warning: setlocale: LC_ALL: cannot change locale (bogus_LOCALE)"],
    );
}
