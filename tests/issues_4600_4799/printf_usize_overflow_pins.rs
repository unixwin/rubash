//! printf width/precision digit runs too long even for usize.
//!
//! GNU decodeint (printf.def) multiplies with ckd_mul and fails the
//! moment the value leaves `int`, so a run past usize is the same
//! overflow as one past i32: `%99999999999999999999999s` reports
//! "Value too large for defined data type" with status 1, and printstr's
//! `%b` width reports ERANGE and keeps going. Expectations recorded from
//! bash 5.3.20 (third_party/bash pin 9c465866, LC_ALL=C.UTF-8).

use std::process::Command;

fn run_script(tag: &str, script: &str) -> (String, String, Option<i32>) {
    let dir = std::env::temp_dir().join(format!(
        "rubash-printf-usize-overflow-{tag}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create tempdir");
    let case = dir.join("case.sh");
    std::fs::write(&case, script).expect("write fixture");
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .current_dir(&dir)
        .env("LC_ALL", "C.UTF-8")
        .arg(&case)
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run rubash");
    let _ = std::fs::remove_dir_all(&dir);
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

#[test]
fn printf_digit_runs_past_usize_overflow_like_gnu() {
    let (stdout, stderr, _) = run_script(
        "overflow",
        "printf '%99999999999999999999999s|\\n' a; echo rc=$?\n\
         printf '%.99999999999999999999999s|\\n' abc; echo rc=$?\n\
         printf '%99999999999999999999999b|\\n' a; echo rc=$?\n",
    );
    assert_eq!(stdout, "rc=1\nrc=1\na|\nrc=1\n");
    assert_eq!(
        stderr
            .matches("Value too large for defined data type")
            .count(),
        2
    );
    assert!(stderr.contains("printf: 99999999999999999999999: Numerical result out of range"));
}
