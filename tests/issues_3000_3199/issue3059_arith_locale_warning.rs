//! Regression pins for rubash#3059 — arithmetic-assignment locale warnings.
//! Compares `rubash` directly against the host `bash` oracle so host
//! libc `setlocale` errno suffix behavior never causes false failures.
#![cfg(unix)]

use std::path::PathBuf;
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_rubash");

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rubash-3059-{tag}-{}", std::process::id()));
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
fn issue3059_arith_assign_warns_like_gnu() {
    assert_matches_gnu(
        "assign",
        "((LC_ALL = 5))\necho \"v=$LC_ALL\"\n",
        "v=5\n",
        &["line 1: warning: setlocale: LC_ALL: cannot change locale (5)"],
    );
}

#[test]
fn issue3059_arith_compound_and_inc_warn_like_gnu() {
    assert_matches_gnu(
        "compound",
        "((LC_ALL = 5))\necho \"a=$LC_ALL\"\n((LC_ALL += 1))\necho \"b=$LC_ALL\"\n((LC_ALL++))\necho \"c=$LC_ALL\"\n",
        "a=5\nb=6\nc=7\n",
        &[
            "line 1: warning: setlocale: LC_ALL: cannot change locale (5)",
            "line 3: warning: setlocale: LC_ALL: cannot change locale (6)",
            "line 5: warning: setlocale: LC_ALL: cannot change locale (7)",
        ],
    );
}

#[test]
fn issue3059_rebind_suffix_rule_is_per_value() {
    assert_matches_gnu(
        "rebind",
        "((LC_ALL = 5, LC_ALL = 6))\necho \"a=$LC_ALL\"\n((LC_ALL = 6))\necho \"b=$LC_ALL\"\n",
        "a=6\nb=6\n",
        &[
            "line 1: warning: setlocale: LC_ALL: cannot change locale (5)",
            "line 1: warning: setlocale: LC_ALL: cannot change locale (6)",
            "line 3: warning: setlocale: LC_ALL: cannot change locale (6)",
        ],
    );
}

#[test]
fn issue3059_category_and_let_shapes_warn_like_gnu() {
    assert_matches_gnu(
        "category",
        "((LC_CTYPE = 5))\necho \"a=$LC_CTYPE\"\nlet LC_ALL=5\necho \"b=$LC_ALL\"\n",
        "a=5\nb=5\n",
        &[
            "line 1: warning: setlocale: LC_CTYPE: cannot change locale (5)",
            "line 3: warning: setlocale: LC_ALL: cannot change locale (5)",
        ],
    );
}

#[test]
fn issue3059_for_loop_binds_warn_per_bind() {
    assert_matches_gnu(
        "forloop",
        "for ((LC_ALL=5; LC_ALL<7; LC_ALL++)); do echo iter; done\necho \"v=$LC_ALL\"\n",
        "iter\niter\nv=7\n",
        &[
            "line 1: warning: setlocale: LC_ALL: cannot change locale (5)",
            "line 1: warning: setlocale: LC_ALL: cannot change locale (6)",
            "line 1: warning: setlocale: LC_ALL: cannot change locale (7)",
        ],
    );

    assert_matches_gnu(
        "forloopfast",
        "for ((LC_ALL=5; LC_ALL<6; LC_ALL++)); do :; done\necho \"v=$LC_ALL\"\n",
        "v=6\n",
        &[
            "line 1: warning: setlocale: LC_ALL: cannot change locale (5)",
            "line 1: warning: setlocale: LC_ALL: cannot change locale (6)",
        ],
    );
}

#[test]
fn issue3059_silent_shapes_stay_silent() {
    let (_path, stdout, stderr, code) = run_script(
        "silent",
        "((LANG = 5))\n\
         ((x = 5))\n\
         ((x += 2))\n\
         ((x++))\n\
         declare -a LC_ALL\n\
         ((LC_ALL[0] = 5))\n\
         declare -n r=LC_CTYPE\n\
         ((r = 5))\n\
         ((0 && (LC_ALL = 9)))\n\
         echo \"lang=$LANG x=$x lc=${LC_ALL} ct=$LC_CTYPE a0=${LC_ALL[0]}\"\n",
    );
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "lang=5 x=8 lc=5 ct=5 a0=5\n");
    assert_eq!(stderr, "", "no setlocale warning in the silent shapes");
}

#[test]
fn issue3059_array_marked_name_scalar_bind_warns_with_element_value() {
    assert_matches_gnu(
        "arrayname",
        "declare -a LC_ALL\n((LC_ALL = 5))\necho \"v=${LC_ALL[0]}\"\n",
        "v=5\n",
        &["line 2: warning: setlocale: LC_ALL: cannot change locale (5)"],
    );
}

#[test]
fn issue3059_noeval_skips_but_taken_branch_binds() {
    assert_matches_gnu(
        "noeval",
        "((0 && (LC_ALL = 5)))\necho \"a=${LC_ALL-unset}\"\n((1 ? (LC_ALL = 7) : 0))\necho \"b=$LC_ALL\"\n",
        "a=unset\nb=7\n",
        &["line 3: warning: setlocale: LC_ALL: cannot change locale (7)"],
    );
}
