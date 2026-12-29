//! The bash-completion _comp_get_words helper forwards a literal star via
//! an unquoted guard with a quoted array on the right. The receiving
//! function must see exactly one argument per element, even next to files.
use std::process::Command;

#[test]
fn issue4689_quoted_guard_preserves_glob_characters_in_argv() {
    let dir = std::env::temp_dir().join(format!("rubash-4689-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    for file in ["a.txt", "b.txt"] {
        std::fs::write(dir.join(file), b"").unwrap();
    }
    let out = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .current_dir(&dir)
        .env("LC_ALL", "C")
        .env_remove("BASH_ENV")
        .env_remove("GLOBIGNORE")
        .args([
            "--norc",
            "-c",
            r#"set -u
show() { printf '<%s>' "$@"; echo; }
words=(a \*)
show ${words[@]+"${words[@]}"}
words=('?' '[ab].txt' 'x y' '')
show ${words+"${words[@]}"}
words=('*.txt')
show ${words[@]+${words[@]}}
"#,
        ])
        .output()
        .unwrap();
    for file in ["a.txt", "b.txt"] {
        std::fs::remove_file(dir.join(file)).unwrap();
    }
    std::fs::remove_dir(&dir).unwrap();
    assert!(out.status.success());
    assert!(out.stderr.is_empty());
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        "<a><*>\n<?><[ab].txt><x y><>\n<a.txt><b.txt>\n"
    );
}
