//! rubash#4640 — in-process `cat` must not drop its file operands when stdin is
//! a here-document and stdout is redirected to a file (the autoconf
//! `cat confdefs.h - <<_ACEOF >conftest.$ac_ext` pattern).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

fn tempdir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rubash4640-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create tempdir");
    dir
}

fn run_rubash(script: &str, cwd: &Path) -> (String, String, Option<i32>) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .current_dir(cwd)
        .env_remove("BASH_ENV")
        .env_remove("ENV")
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
fn issue4640_cat_heredoc_with_file_operands_and_output_redirect() {
    let dir = tempdir("matrix");
    let (stdout, stderr, code) = run_rubash(
        r#"printf 'DEFS\n' > defs.h

cat defs.h - <<E > out1
STDIN
E

cat defs.h - > out2 <<E
STDIN
E

cat defs.h - <<'E' > out3
STDIN
E

/usr/bin/cat defs.h - <<E > out4
STDIN
E

cat - defs.h <<E > out5
STDIN
E

cat defs.h <<E > out6
IGNORED
E

printf 'PRE\n' > out7
cat defs.h - <<E >> out7
STDIN
E

cat defs.h - - <<E > out8
STDIN
E

for f in out1 out2 out3 out4 out5 out6 out7 out8; do
  printf '==%s==\n' "$f"
  cat "$f"
done
"#,
        &dir,
    );
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(
        stdout,
        concat!(
            "==out1==\nDEFS\nSTDIN\n",
            "==out2==\nDEFS\nSTDIN\n",
            "==out3==\nDEFS\nSTDIN\n",
            "==out4==\nDEFS\nSTDIN\n",
            "==out5==\nSTDIN\nDEFS\n",
            "==out6==\nDEFS\n",
            "==out7==\nPRE\nDEFS\nSTDIN\n",
            "==out8==\nDEFS\nSTDIN\n",
        )
    );
}

#[test]
fn issue4640_cat_heredoc_file_operands_noclobber_and_single_expansion() {
    let dir = tempdir("noclobber");
    let (stdout, stderr, code) = run_rubash(
        r#"printf 'DEFS\n' > defs.h
n=0
cat defs.h - <<E > out_exp
VAL=$((++n))
E
printf 'n=%s\n' "$n"
cat out_exp

set -C
cat defs.h - <<E > fresh
STDIN
E
printf 'fresh_rc=%s\n' "$?"
cat fresh

cat defs.h - <<E > fresh
AGAIN
E
printf 'clobber_rc=%s\n' "$?"
"#,
        &dir,
    );
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert!(
        stderr.contains("cannot overwrite existing file"),
        "unexpected stderr: {stderr}"
    );
    assert_eq!(
        stdout,
        "n=0\nDEFS\nVAL=1\nfresh_rc=0\nDEFS\nSTDIN\nclobber_rc=1\n"
    );
}
