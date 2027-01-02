//! A pipeline that runs again must open its `>` targets again. The stage
//! routing walk parks the handle it opened in the pending preopened channel;
//! an external pipeline never passes through `execute_command`, so nothing
//! retired that handle. The next pipeline with the same target at the same
//! redirect position adopted it, skipped the truncating open, and appended
//! its output to the previous run's. The expansion memo for `>$f` had the same
//! gap, so a loop over file names wrote every round to the first name.
//!
//! GNU expands and opens every element's redirections in that element's own child
//! (execute_cmd.c:2620 execute_pipeline, redir.c:237 do_redirections,
//! redir.c:725 redir_open), so no open outlives the pipeline.
//!
//! Expectations measured against GNU bash 5.3.20.

#![cfg(unix)]

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Run `script` in a fresh directory holding a three-line `in`.
fn run(tag: &str, script: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = Scratch(std::env::temp_dir().join(format!(
        "rubash-pipe-retrunc-{tag}-{}-{nanos}",
        std::process::id()
    )));
    fs::create_dir_all(&dir.0).unwrap();
    fs::write(dir.0.join("in"), "line 1\nline 2\nline 3\n").unwrap();
    fs::write(dir.0.join("case.sh"), script).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("case.sh")
        .current_dir(&dir.0)
        .stdin(Stdio::null())
        .output()
        .expect("run shell");
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "",
        "stderr of {script}"
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn repeated_external_pipeline_truncates_its_target_every_time() {
    for rounds in 1..=6 {
        let script =
            format!("for ((i = 0; i < {rounds}; i++)); do cat in | cat >o; done\nwc -l <o\n");
        assert_eq!(run("loop", &script), "3\n", "{rounds} rounds");
    }
}

#[test]
fn consecutive_pipelines_with_one_target_keep_only_the_last_output() {
    assert_eq!(
        run(
            "seq",
            "cat in | tr a-z A-Z >o\ncat in | sort -r >o\ncat o\n"
        ),
        "line 3\nline 2\nline 1\n"
    );
    assert_eq!(
        run(
            "three",
            "cat in | cat | cat >o\ncat in | cat | cat >o\ncat o\n"
        ),
        "line 1\nline 2\nline 3\n"
    );
}

#[test]
fn shell_side_producers_truncate_the_final_target_too() {
    assert_eq!(
        run(
            "group",
            "{ echo a; echo b; } | cat >o\n{ echo a; echo b; } | cat >o\ncat o\n"
        ),
        "a\nb\n"
    );
    assert_eq!(
        run(
            "for",
            "for x in a b; do echo $x; done | sort >o\nfor x in a b; do echo $x; done | sort >o\ncat o\n"
        ),
        "a\nb\n"
    );
}

#[test]
fn stderr_target_is_truncated_every_time() {
    assert_eq!(
        run(
            "stderr",
            "for i in 1 2 3 4; do cat in | sh -c 'cat >/dev/null; echo e >&2' 2>e; done\ncat e\n"
        ),
        "e\n"
    );
}

#[test]
fn appending_and_combined_targets_keep_their_modes() {
    assert_eq!(
        run("append", "cat in | cat >>o\ncat in | cat >>o\nwc -l <o\n"),
        "6\n"
    );
    assert_eq!(
        run("both", "cat in | cat &>o\ncat in | cat &>o\nwc -l <o\n"),
        "3\n"
    );
}

#[test]
fn expanded_targets_are_expanded_for_each_pipeline() {
    assert_eq!(
        run(
            "names",
            "for f in a b a b; do cat in | cat >$f; done\nwc -l <a\nwc -l <b\n"
        ),
        "3\n3\n"
    );
    // The expansion runs once, in the element's child.
    assert_eq!(
        run(
            "once",
            "i=0\ncat in | cat >o$((++i))\ncat in | cat >o$((++i))\necho $i o*\n"
        ),
        "0 o1\n"
    );
}

/// `>o 2>&1` parks one handle for two descriptors; both must go with it.
#[test]
fn merged_stderr_target_is_truncated_every_time() {
    let writer = "cat in | sh -c 'cat; echo err >&2' >o 2>&1";
    let want = "line 1\nline 2\nline 3\nerr\n";
    for rounds in 1..=4 {
        let script = format!("for ((i = 0; i < {rounds}; i++)); do {writer}; done\ncat o\n");
        assert_eq!(run("merged-loop", &script), want, "{rounds} rounds");
    }
    assert_eq!(
        run("merged-seq", &format!("{writer}\n{writer}\ncat o\n")),
        want
    );
}

/// A truncating pipeline after an appending one starts the file over, and an
/// appending one after a truncating one keeps what is there.
#[test]
fn truncating_and_appending_pipelines_can_share_a_target() {
    for (tag, script, want) in [
        ("append-first", "cat in | cat >>o\ncat in | cat >o\n", "3\n"),
        (
            "alternating",
            "for i in 1 2; do cat in | cat >o; cat in | cat >>o; done\n",
            "6\n",
        ),
        (
            "runs-of-two",
            "for i in 1 2; do cat in | cat >o; cat in | cat >o; cat in | cat >>o; cat in | cat >>o; done\n",
            "9\n",
        ),
        (
            "one-element",
            "for i in 1 2; do cat in | cat >o >>o; done\n",
            "3\n",
        ),
        (
            "merged",
            "cat in | cat >>o 2>&1\ncat in | cat >o 2>&1\n",
            "3\n",
        ),
    ] {
        assert_eq!(run(tag, &format!("{script}wc -l <o\n")), want, "{script}");
    }
}
