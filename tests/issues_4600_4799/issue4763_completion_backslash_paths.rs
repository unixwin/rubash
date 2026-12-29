//! rubash#4763: backslash path words must retain their separators through
//! token-view dequote and compgen word dequote/unescape so host and engine
//! path completers receive intact Windows-style paths (consistent with the
//! rubash#2919 execution-side contract and rubash#2846 drive carve-out).

use std::path::PathBuf;
use std::process::Command;

use rubash::api::{RunOptions, Session};

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rubash-issue4763-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

fn run_rubash(script: &str, cwd: &std::path::Path) -> (String, Option<i32>) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .current_dir(cwd)
        .env_remove("PWD")
        .env("LC_ALL", "C")
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        output.status.code(),
    )
}

#[test]
fn issue4763_token_view_preserves_unquoted_backslash_path_separators() {
    let session = Session::builder().build().expect("session builds");
    let cases: Vec<(&str, &str)> = vec![
        (r"ls C:\Use", r"C:\Use"),
        (r"ls C:\Windows\Sys", r"C:\Windows\Sys"),
        (r"ls foo\bar", r"foo\bar"),
        (r"ls .\scr", r".\scr"),
        (r"ls ..\..\foo", r"..\..\foo"),
        (r"ls \\server\share\sub", r"\\server\share\sub"),
        (r"P=\\server\share", r"P=\\server\share"),
        // Non-path shell escapes and quoted words keep existing semantics.
        (r"ls a\ b", "a b"),
        (r"ls foo/bar", "foo/bar"),
        (r#"ls "a\nb""#, "anb"),
        (r"ls 'a\nb'", r"a\nb"),
        (r"ls 'it'\''s'", "it's"),
    ];
    for (line, expected_last) in cases {
        let view = session.token_view(line);
        let words: Vec<&str> = view
            .tokens
            .iter()
            .filter(|span| span.kind.is_word_shaped())
            .map(|span| span.value.as_str())
            .collect();
        assert_eq!(
            words.last().copied(),
            Some(expected_last),
            "token_view value mismatch for {line:?}: got {words:?}"
        );
    }
}

#[test]
fn issue4763_compgen_completes_backslash_paths() {
    let dir = temp_dir("compgen");
    std::fs::create_dir_all(dir.join("C:").join("Users")).unwrap();
    std::fs::create_dir_all(dir.join("C:").join("Windows").join("System32")).unwrap();
    std::fs::create_dir_all(dir.join("foo")).unwrap();
    std::fs::write(dir.join("foo").join("bar.txt"), "x").unwrap();
    std::fs::create_dir_all(dir.join("foo").join("sub")).unwrap();
    std::fs::write(dir.join("foo").join("sub").join("deep.txt"), "x").unwrap();
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    std::fs::create_dir_all(dir.join("a b")).unwrap();
    std::fs::write(dir.join("a b").join("item.txt"), "x").unwrap();

    let script = format!(
        "cd '{}'\n{}",
        dir.display(),
        r#"
printf '1:%s\n' "$(compgen -f -- 'C:\Use')"
printf '2:%s\n' "$(compgen -f -- 'C:\Windows\Sys')"
printf '3:%s\n' "$(compgen -f -- 'foo\bar')"
printf '4:%s\n' "$(compgen -f -- '.\scr')"
printf '5:%s\n' "$(compgen -d -- '.\scr')"
printf '6:%s\n' "$(compgen -f -- 'foo/bar')"
printf '7:%s\n' "$(compgen -f -- 'a\ b/')"
printf '8:%s\n' "$(compgen -f -- 'foo\sub\de')"
"#,
    );
    let (out, code) = run_rubash(&script, &dir);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(code, Some(0));
    assert_eq!(
        out,
        concat!(
            "1:C:\\Users\n",
            "2:C:\\Windows\\System32\n",
            "3:foo\\bar.txt\n",
            "4:.\\scripts\n",
            "5:.\\scripts\n",
            "6:foo/bar.txt\n",
            "7:a b/item.txt\n",
            "8:foo\\sub\\deep.txt\n",
        )
    );
}

#[test]
fn issue4763_complete_detailed_completes_backslash_paths() {
    let dir = temp_dir("detailed");
    std::fs::create_dir_all(dir.join("C:").join("Users")).unwrap();
    std::fs::create_dir_all(dir.join("C:").join("Windows").join("System32")).unwrap();
    std::fs::create_dir_all(dir.join("foo")).unwrap();
    std::fs::write(dir.join("foo").join("bar.txt"), "x").unwrap();
    std::fs::create_dir_all(dir.join("foo").join("sub")).unwrap();
    std::fs::write(dir.join("foo").join("sub").join("deep.txt"), "x").unwrap();
    std::fs::create_dir_all(dir.join("scripts")).unwrap();

    let mut session = Session::builder().build().expect("session builds");
    session
        .run(&format!("cd '{}'", dir.display()), &RunOptions::default())
        .expect("cd");

    let cases = [
        (r"mycmd C:\Use", vec![r"C:\Users"]),
        (r"mycmd C:\Windows\Sys", vec![r"C:\Windows\System32"]),
        (r"mycmd foo\bar", vec![r"foo\bar.txt"]),
        (r"mycmd .\scr", vec![r".\scripts"]),
        (r"mycmd foo/bar", vec![r"foo/bar.txt"]),
        (r"mycmd foo\sub\de", vec![r"foo\sub\deep.txt"]),
    ];
    for (line, expected) in cases {
        let outcome = session.complete_detailed(line, line.len());
        let texts: Vec<&str> = outcome
            .candidates
            .iter()
            .map(|candidate| candidate.text.as_str())
            .collect();
        assert_eq!(texts, expected, "complete_detailed mismatch for {line:?}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(target_os = "linux")]
#[test]
fn issue4763_tab_then_enter_preserves_the_completed_argument() {
    use std::io::Write;
    use std::process::Stdio;

    // On Linux, C: is just a fixture directory under the temporary cwd.
    let dir = temp_dir("tab-enter");
    for path in ["C:/Users", "C:/Windows/System32", "foo/sub", "scripts"] {
        std::fs::create_dir_all(dir.join(path)).unwrap();
    }
    std::fs::write(dir.join("foo/bar.txt"), "x").unwrap();
    std::fs::write(dir.join("foo/sub/deep.txt"), "x").unwrap();

    // Exercise the interactive cooked loop and subsequent parse. The
    // candidate alone cannot tell us what the command actually receives.
    let mut child = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["--noprofile", "--norc", "-i"])
        .current_dir(&dir)
        .env_clear()
        .env("HOME", &dir)
        .env("LC_ALL", "C")
        .env("TERM", "dumb")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let input = concat!(
        "showargs() { printf '%s:<%s>\\n' \"$#\" \"$1\"; }\n",
        "showargs C:\\Use\t\n",
        "showargs C:\\Windows\\Sys\t\n",
        "showargs foo\\bar\t\n",
        "showargs .\\scr\t\n",
        "showargs foo\\sub\\de\t\n",
        "showargs foo/bar\t\n",
        "showargs 'foo/bar\t\n",
        "showargs \"foo/bar\t\n",
        "exit 0\n",
    );
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        concat!(
            "1:<C:\\Users/>\n",
            "1:<C:\\Windows\\System32/>\n",
            "1:<foo\\bar.txt>\n",
            "1:<.\\scripts/>\n",
            "1:<foo\\sub\\deep.txt>\n",
            "1:<foo/bar.txt>\n",
            "1:<foo/bar.txt>\n",
            "1:<foo/bar.txt>\n",
        )
    );
}
