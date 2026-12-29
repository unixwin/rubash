//! `[[ =~ ]]`: an empty branch of an ERE alternation must not hide a
//! non-empty branch that matches at the same place.
//!
//! GNU bash 5.3.20 lib/sh/shmatch.c sh_regmatch runs glibc regexec, which
//! returns the leftmost-longest match. Expected bytes come from GNU bash
//! 5.3.20 running the same file.

use std::process::Command;

#[test]
fn empty_alternation_branch_yields_the_longer_match() {
    let script = r#"t() { re=$1; [[ $2 =~ $re ]]; printf '%s:' $?; printf '<%s>' "${BASH_REMATCH[@]}"; echo; }
t 'a||b' b
t '||b' b
t '|b' b
t 'a|' a
t 'a||b|c' c
t '(a||b)' b
t '(|b)' b
t 'x(a||b)y' xby
t '^(a||b)$' b
t 'ab||cd' cd
t 'a||b' cd
t '[|]||b' b
t '\||b' b
t '||' b
"#;
    let dir = std::env::temp_dir().join(format!("rubash_cond_empty_alt_{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("create probe dir");
    std::fs::write(dir.join("s.sh"), script).expect("write probe");
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("./s.sh")
        .current_dir(&dir)
        .env("LC_ALL", "C")
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run rubash");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "0:<b>\n0:<b>\n0:<b>\n0:<a>\n0:<c>\n0:<b><b>\n0:<b><b>\n0:<xby><b>\n\
         0:<b><b>\n0:<cd>\n0:<>\n0:<b>\n0:<b>\n0:<>\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    assert_eq!(output.status.code(), Some(0));
}
