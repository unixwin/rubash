//! rubash#4586 — consecutive background jobs in a loop must expand their own
//! redirect targets fresh instead of reusing the first job's cached entry in
//! `redirect_target_memo`.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn tempdir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rubash4586-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create tempdir");
    dir
}

fn run_rubash(script: &str, cwd: &Path) -> (String, String, Option<i32>) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .current_dir(cwd)
        .args(["-c", script])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

#[test]
fn issue4586_background_jobs_in_loop_expand_redirect_target_each_iteration() {
    let dir = tempdir("loop");
    let (stdout, stderr, code) = run_rubash(
        r#"for a in p q; do echo "x$a" > "u-$a" & done
wait
for f in u-p u-q; do
  printf '%s:%s\n' "$f" "$(cat "$f")"
done
"#,
        &dir,
    );
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(stdout, "u-p:xp\nu-q:xq\n");
}

#[test]
fn issue4586_background_loop_group_append_and_stderr_redirects_expand_fresh() {
    let dir = tempdir("variants");
    let (stdout, stderr, code) = run_rubash(
        r#"for a in p q; do { echo "g$a"; } > "g-$a" & done
wait
for a in p q; do echo "a$a" >> "app-$a" & done
wait
for a in p q; do echo "e$a" 2> "err-$a" >&2 & done
wait
for f in g-p g-q app-p app-q err-p err-q; do
  printf '%s:%s\n' "$f" "$(cat "$f")"
done
"#,
        &dir,
    );
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(
        stdout,
        "g-p:gp\ng-q:gq\napp-p:ap\napp-q:aq\nerr-p:ep\nerr-q:eq\n"
    );
}
