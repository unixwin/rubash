//! Issue rubash#2905 rework regression: `glob_unescape_word`
//! was applied to every compgen generator, so a wordlist word
//! was unescaped a second time before matching:
//! `compgen -W 'abc ax' -- 'a\\b'` printed `abc` (dequote had
//! produced `a\b`; the extra pass rewrote it to `ab`). GNU
//! matches the dequoted word literally for -W; only the -f
//! generator takes the unescape pass (the bash-completion
//! filedir shape from the original #2905 fix). Both halves
//! are pinned here.

use std::process::Command;

fn rubash(script: &str, cwd: Option<&std::path::Path>) -> (String, Option<i32>) {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rubash"));
    cmd.arg("-c").arg(script).env("LC_ALL", "C");
    if let Some(dir) = cwd {
        cmd.current_dir(dir);
    }
    let output = cmd.output().expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        output.status.code(),
    )
}

#[test]
fn issue2905_compgen_wordlist_word_not_unescaped() {
    // argv word is a\\b (a, backslash, backslash, b): dequote
    // leaves a\b, which no wordlist candidate starts with, so
    // GNU prints nothing and returns 1.
    let (stdout, code) = rubash("compgen -W 'abc ax' -- 'a\\\\b'; echo rc=$?", None);
    assert_eq!(stdout, "rc=1\n");
    assert_eq!(code, Some(0));
}

#[test]
fn issue2905_compgen_file_word_still_unescaped() {
    // The -f path keeps the #2905 fix: the backslash-quoted
    // space in the word reaches the directory named `a b`, and
    // its child completes with the full display path.
    let dir = std::env::temp_dir().join(format!("rubash2905-compgen-f-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("a b")).unwrap();
    std::fs::write(dir.join("a b").join("i"), "x").unwrap();
    let (stdout, code) = rubash("compgen -f -- 'a\\ b/'; echo rc=$?", Some(&dir));
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(stdout, "a b/i\nrc=0\n");
    assert_eq!(code, Some(0));
}

#[test]
fn issue2905_compgen_filters_empty_alternatives_before_wrapping() {
    let (stdout, code) = rubash(
        r#"shopt -s extglob
compgen -P user@ -S : -W "'' box !skip" -X '@(\!*|)'
compgen -P test: -W "'' x y xy z" -X '@(|x)y'
compgen -P test: -W "'' x y xy z" -X '+(x|)'"#,
        None,
    );
    assert_eq!(code, Some(0));
    assert_eq!(
        stdout,
        "user@box:\ntest:\ntest:x\ntest:z\ntest:y\ntest:xy\ntest:z\n"
    );
}

#[test]
fn issue2905_compgen_command_preserves_escaped_newline_inside_match() {
    let (stdout, code) = rubash(
        r#"suggest() { printf 'line\\\ntwo\n\nlong\n'; }
compgen -V reply -C suggest -- l 2>/dev/null
printf 'match=<%s>\n' "${reply[@]}""#,
        None,
    );
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "match=<line\\\ntwo>\nmatch=<long>\n");
}
