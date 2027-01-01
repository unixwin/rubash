//! Pathname expansion must treat backslashes from quoted expansions and
//! tilde prefixes as literal characters rather than glob escapes, matching
//! GNU bash's `quote_string` (subst.c:4773; rubash#5586).
#![cfg(unix)]

use std::process::Command;

fn run_in_dir(
    dir: &std::path::Path,
    script: &str,
    home: Option<&std::path::Path>,
) -> (Option<i32>, String, String) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rubash"));
    cmd.current_dir(dir)
        .env_remove("BASH_ENV")
        .env_remove("ENV")
        .args(["-c", script]);
    if let Some(h) = home {
        cmd.env("HOME", h);
    }
    let out = cmd.output().expect("run rubash");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

fn setup_backslash_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("rubash-5586-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let sub = dir.join(r"sub\d2");
    std::fs::create_dir_all(&sub).expect("create sub\\d2");
    std::fs::write(sub.join("a.cs"), "from-a\n").expect("write a.cs");
    std::fs::write(sub.join("b.cs"), "from-b\n").expect("write b.cs");
    dir
}

#[test]
fn command_word_quoted_var_backslash_globs() {
    let dir = setup_backslash_dir("cmd");
    let got = run_in_dir(
        &dir,
        r#"v='sub\d2/'; printf '<%s>\n' "$v"*.cs; shopt -s nullglob; set -- "$v"*.cs; echo "$#""#,
        None,
    );
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        got,
        (
            Some(0),
            "<sub\\d2/a.cs>\n<sub\\d2/b.cs>\n2\n".into(),
            String::new(),
        )
    );
}

#[test]
fn for_list_quoted_var_backslash_globs() {
    let dir = setup_backslash_dir("for");
    let got = run_in_dir(
        &dir,
        r#"v='sub\d2/'; for f in "$v"*.cs; do printf '<%s>\n' "$f"; done"#,
        None,
    );
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        got,
        (
            Some(0),
            "<sub\\d2/a.cs>\n<sub\\d2/b.cs>\n".into(),
            String::new(),
        )
    );
}

#[test]
fn array_element_quoted_var_backslash_globs() {
    let dir = setup_backslash_dir("arr");
    let got = run_in_dir(
        &dir,
        r#"v='sub\d2/'; arr=("$v"*.cs); printf '<%s>\n' "${arr[@]}""#,
        None,
    );
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        got,
        (
            Some(0),
            "<sub\\d2/a.cs>\n<sub\\d2/b.cs>\n".into(),
            String::new(),
        )
    );
}

#[test]
fn quoted_comsub_backslash_globs() {
    let dir = setup_backslash_dir("comsub");
    let got = run_in_dir(
        &dir,
        r#"v='sub\d2/'; printf '<%s>\n' "$(printf '%s' "$v")"*.cs"#,
        None,
    );
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        got,
        (
            Some(0),
            "<sub\\d2/a.cs>\n<sub\\d2/b.cs>\n".into(),
            String::new(),
        )
    );
}

#[test]
fn tilde_prefix_backslash_globs() {
    let dir = setup_backslash_dir("tilde");
    let home = dir.join(r"sub\d2");
    let got = run_in_dir(&dir, r#"printf '<%s>\n' ~/*.cs"#, Some(&home));
    let expected = format!(
        "<{}/a.cs>\n<{}/b.cs>\n",
        home.to_string_lossy(),
        home.to_string_lossy()
    );
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(got, (Some(0), expected, String::new()));
}

#[test]
fn redirect_target_quoted_var_backslash_globs() {
    let dir = setup_backslash_dir("redir");
    let got = run_in_dir(&dir, r#"v='sub\d2/'; cat < "$v"a*.cs"#, None);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(got, (Some(0), "from-a\n".into(), String::new()));
}

#[test]
fn empty_quoted_prefix_beside_glob_matches_without_marker_leak() {
    let dir = setup_backslash_dir("empty-prefix");
    let sub = dir.join(r"sub\d2");
    let got = run_in_dir(
        &sub,
        r#"p=''; printf 'cmd:<%s>\n' "$p"*.cs; for f in "$p"*.cs; do printf 'for:<%s>\n' "$f"; done; for f in "$p"*.nomatch; do printf 'nomatch:<%s>\n' "$f"; done; for f in "$p"; do printf 'empty:<%s>\n' "$f"; done; cat < "$p"a*.cs"#,
        None,
    );
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        got,
        (
            Some(0),
            "cmd:<a.cs>\ncmd:<b.cs>\nfor:<a.cs>\nfor:<b.cs>\nnomatch:<*.nomatch>\nempty:<>\nfrom-a\n".into(),
            String::new(),
        )
    );
}
