//! rubash#4483 — `shopt -s nocasematch` in `[[ == ]]` and `case` must fold
//! non-ASCII Unicode characters in UTF-8 locales (matching `${^^}`/`${,,}`),
//! while staying ASCII-only under byte locales (`LC_ALL=C`).

use std::process::Command;

#[test]
fn issue4483_nocasematch_folds_unicode_in_utf8_locale() {
    let script = concat!(
        "shopt -s nocasematch; ",
        "[[ ÄBC == äbc ]] && echo EQ:YES || echo EQ:NO; ",
        "[[ ÄBC == ä* ]] && echo GLOB:YES || echo GLOB:NO; ",
        "case Äpfel in äpfel) echo CASE:YES;; *) echo CASE:NO;; esac",
    );
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .env("LC_ALL", "en_US.UTF-8")
        .args(["-c", script])
        .output()
        .expect("run rubash in UTF-8 locale");

    assert!(
        output.status.success(),
        "rubash failed: stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(stdout, "EQ:YES\nGLOB:YES\nCASE:YES\n");
}

#[test]
fn issue4483_nocasematch_stays_ascii_only_in_c_locale() {
    let script = concat!(
        "shopt -s nocasematch; ",
        "[[ ÄBC == äbc ]] && echo EQ:YES || echo EQ:NO; ",
        "case Äpfel in äpfel) echo CASE:YES;; *) echo CASE:NO;; esac",
    );
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .env("LC_ALL", "C")
        .args(["-c", script])
        .output()
        .expect("run rubash in C locale");

    assert!(
        output.status.success(),
        "rubash failed: stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(stdout, "EQ:NO\nCASE:NO\n");
}
