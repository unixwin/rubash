//! rubash#4893: `read -t` in the last segment of a pipeline (`{ ... }` or
//! `( ... )`) must keep its variable assignment isolated to the pipeline
//! subshell (unless `shopt -s lastpipe` is enabled) and must not drop output
//! or stderr redirections on subsequent commands in that segment.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

struct TestTempDir(PathBuf);

impl TestTempDir {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("{prefix}_{}_{}", std::process::id(), id));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create test tempdir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestTempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run_rubash(dir: &Path, script: &str) -> (String, String, Option<i32>) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .current_dir(dir)
        .env_remove("BASH_ENV")
        .env("LC_ALL", "C")
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

#[test]
fn issue4893_read_t_pipeline_subshell_does_not_leak_var_or_drop_redirects() {
    let dir = TestTempDir::new("rubash_4893_main");
    let (stdout, stderr, code) = run_rubash(
        dir.path(),
        r#"
echo y | { read -t 1 v; echo hi >/dev/null; }
printf 'exact=%s\n' "${v-unset}"

echo y | { read -t 1 v; printf 'in=%s\n' "$v"; }
printf 'noredir=%s\n' "${v-unset}"

echo y | ( read -t 1 v; echo hi >/dev/null; )
printf 'subshell=%s\n' "${v-unset}"

echo y | { read -t 1 v; printf '%s\n' "$v" > out.txt; }
printf 'file=%s:%s\n' "${v-unset}" "$(cat out.txt 2>/dev/null)"

echo y | { read -t 1 v; printf '%s\n' "$v" >&2; } 2>err.txt
printf 'stderr=%s:%s\n' "${v-unset}" "$(cat err.txt 2>/dev/null)"
"#,
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(
        stdout,
        concat!(
            "exact=unset\n",
            "in=y\n",
            "noredir=unset\n",
            "subshell=unset\n",
            "file=unset:y\n",
            "stderr=unset:y\n",
        )
    );
}

#[test]
fn issue4893_read_t_preserves_parent_var_and_honors_lastpipe_and_timeout() {
    let dir = TestTempDir::new("rubash_4893_edge");
    let (stdout, stderr, code) = run_rubash(
        dir.path(),
        r#"
v=orig
echo y | { read -t 1 v; printf 'inner=%s\n' "$v"; }
printf 'preserved=%s\n' "$v"

(sleep 0.35; echo y) | { read -t 0.05 w; rc=$?; echo dropped >/dev/null; printf 'timeout_rc=%d\n' "$rc"; }
printf 'after_timeout=%s\n' "${w-unset}"

shopt -s lastpipe
echo y | { read -t 1 lp; echo hi >/dev/null; }
printf 'lastpipe=%s\n' "${lp-unset}"
"#,
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(
        stdout,
        concat!(
            "inner=y\n",
            "preserved=orig\n",
            "timeout_rc=142\n",
            "after_timeout=unset\n",
            "lastpipe=y\n",
        )
    );
}

#[test]
fn issue4893_read_t_preflights_followups_without_double_side_effects() {
    let dir = TestTempDir::new("rubash_4893_preflight");
    let (stdout, stderr, code) = run_rubash(
        dir.path(),
        r#"
echo y | { read -t 1 v; echo "$(echo hit >>calls)"; echo done >out; }
printf 'v=%s
' "${v-unset}"
printf 'calls=%s
' "$(wc -l < calls | tr -d ' ')"
printf 'out=%s
' "$(cat out 2>/dev/null)"
"#,
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(stdout, "\nv=unset\ncalls=1\nout=done\n");
}

#[test]
fn issue4893_read_t_pipeline_subshell_does_not_leak_nameref_target() {
    let dir = TestTempDir::new("rubash_4893_nameref");
    let (stdout, stderr, code) = run_rubash(
        dir.path(),
        r#"
target=orig
declare -n ref=target
echo y | { read -t 1 ref; printf 'in=%s
' "$ref"; }
printf 'target=%s
' "$target"
printf 'ref=%s
' "$ref"
"#,
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(stdout, "in=y\ntarget=orig\nref=orig\n");
}
