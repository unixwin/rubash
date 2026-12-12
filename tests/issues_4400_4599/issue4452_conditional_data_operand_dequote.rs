//! rubash#4452 (follow-up to the #4444 glob fix) — CTLESC glob-protection
//! marks must not leak into the `[[ ]]` operands that consume a value as
//! DATA.
//!
//! The quoted list assembler (protect_quoted_field_chars) CTLESC-marks
//! quoted list elements so a glob-active sibling segment cannot
//! pathname-expand them. A `for` loop over `"${arr[@]}"` stores those
//! marked elements in the loop variable, and every downstream consumer
//! must dequote the marks the way command argv materialization does.
//! The pattern layer (`==`, `case`) interprets the marks itself and was
//! always correct, but the DATA paths of `[[ ]]` used the marked bytes
//! verbatim:
//!
//!   - file tests (`-e`, `-x`, `-ef`, ...) stat'd a path still carrying
//!     the sentinels and answered ENOENT for existing files — this
//!     silently disabled bash-completion's service-registration loop
//!     (`[[ -x $svc ]] && complete ...`), the issue2900 chain red;
//!   - numeric tests fed the sentinel to the arithmetic evaluator
//!     (`\x11-5: arithmetic syntax error`);
//!   - `<`/`>` compared the raw bytes, and CTLESC (0x11) sorts below
//!     every real character, so a marked spelling ordered below its own
//!     clean text;
//!   - `=~` handed the sentinel to the regex engine on both sides.
//!
//! Every expectation below is the GNU bash 5.3.20 result for the same
//! script. Fail-first: on the pre-fix head the transcript diverges at
//! the first loop iteration (x=no / e=no / ef=no / re=no for an
//! existing executable, an arithmetic diagnostic on stderr, lt=yes).

// Unix-only: the fixture's `[[ -x ... ]]` expectations rest on the POSIX
// executable bit (chmod 0755 vs 0644), which has no Windows equivalent,
// so the whole pin is gated to Unix. The DATA-operand dequoting it pins
// is platform-independent library behavior; only this scenario's
// file-test setup is POSIX-specific.
#![cfg(unix)]

use std::process::Command;

fn run(script: &str) -> (String, String, Option<i32>) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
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
fn conditional_data_operands_dequote_protection_marks() {
    use std::os::unix::fs::PermissionsExt;
    // The fixture path itself must contain mark-set characters (`-`):
    // without one, protect_glob_chars adds no marks and the leak is
    // invisible.
    let dir = std::env::temp_dir().join(format!("rubash-issue4452-pin-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create fixture dir");
    for (name, mode) in [("svc-one", 0o755), ("svc-two", 0o644)] {
        let file = dir.join(name);
        std::fs::write(&file, b"#!/bin/sh\n").expect("write fixture service");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode))
            .expect("chmod fixture service");
    }
    let d = dir.to_string_lossy().into_owned();
    let script = format!(
        "D='{d}'\n\
         svcs=(\"$D\"/*)\n\
         for svc in \"${{svcs[@]}}\"; do\n\
         \x20 n=${{svc##*/}}\n\
         \x20 [[ -x $svc ]] && echo \"$n x=yes\" || echo \"$n x=no\"\n\
         \x20 [[ -e $svc ]] && echo \"$n e=yes\" || echo \"$n e=no\"\n\
         \x20 [[ $svc -ef $svc ]] && echo \"$n ef=yes\" || echo \"$n ef=no\"\n\
         \x20 [[ $svc =~ ^$D/ ]] && echo \"$n re=yes\" || echo \"$n re=no\"\n\
         done\n\
         nums=(\"-5\" \"3\")\n\
         for n in \"${{nums[@]}}\"; do\n\
         \x20 [[ $n -eq -5 ]] && echo \"num$n eq=yes\" || echo \"num$n eq=no\"\n\
         done\n\
         c='a-b'\n\
         words=(\"a-b\")\n\
         for w in \"${{words[@]}}\"; do\n\
         \x20 [[ $w < $c ]] && echo \"lt=yes\" || echo \"lt=no\"\n\
         \x20 [[ $c < $w ]] && echo \"clt=yes\" || echo \"clt=no\"\n\
         \x20 [[ $w == 'a-b' ]] && echo \"weq=yes\" || echo \"weq=no\"\n\
         done\n\
         pats=(\"a-c\")\n\
         for pat in \"${{pats[@]}}\"; do\n\
         \x20 [[ a-c =~ $pat ]] && echo \"prhs=yes\" || echo \"prhs=no\"\n\
         done\n"
    );
    let (stdout, stderr, code) = run(&script);
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(stderr, "", "stderr: {stderr:?}");
    assert_eq!(code, Some(0));
    assert_eq!(
        stdout,
        "svc-one x=yes\n\
         svc-one e=yes\n\
         svc-one ef=yes\n\
         svc-one re=yes\n\
         svc-two x=no\n\
         svc-two e=yes\n\
         svc-two ef=yes\n\
         svc-two re=yes\n\
         num-5 eq=yes\n\
         num3 eq=no\n\
         lt=no\n\
         clt=no\n\
         weq=yes\n\
         prhs=yes\n",
        "script: {script}"
    );
}
