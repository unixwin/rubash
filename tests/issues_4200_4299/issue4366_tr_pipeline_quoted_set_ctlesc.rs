//! rubash#4346: inside `"$( ... )"`, a single-quoted string containing `"`
//! followed by `?(` / `*(` / `+(` / `@(` / `!(` must not break the outer
//! double-quote scan or be rejected as an unquoted extglob pattern when
//! `shopt extglob` is off.

use std::process::{Command, Stdio};

fn run_script(script: &str) -> (i32, String, String) {
    let dir = std::env::temp_dir().join(format!(
        "rubash-4346-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    let file = dir.join("repro.sh");
    std::fs::write(&file, script).expect("write script");
    let out = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg(&file)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("run rubash");
    let _ = std::fs::remove_dir_all(&dir);
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).replace('\r', ""),
        String::from_utf8_lossy(&out.stderr).replace('\r', ""),
    )
}

#[test]
fn issue4366_quoted_tr_range_in_pipeline_strips_ctlesc() {
    let (status, stdout, stderr) = run_script(
        r#"
echo abc-def | tr "a-z" "A-Z"
echo HELLO | tr 'A-Z' 'a-z'
echo "a b c" | tr " " "-"
echo "a-b-c" | tr "-" "_"
echo "abc123" | tr "[:lower:]" "[:upper:]"
"#,
    );
    assert_eq!(status, Some(0), "stderr={stderr:?}");
    assert_eq!(stdout, "ABC-DEF\nhello\na-b-c\na_b_c\nABC123\n");
}

#[test]
fn issue4366_quoted_flags_in_inline_pipeline_slots_strip_ctlesc() {
    let (status, stdout, stderr) = run_script(
        r#"
printf 'one\ntwo\nthree\n' | head "-n" 2
printf 'one\ntwo\n' | wc "-l"
printf 'alpha\nbeta\n' | grep "-v" alpha
"#,
    );
    assert_eq!(status, Some(0), "stderr={stderr:?}");
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 4, "stdout={stdout:?}");
    assert_eq!(lines[0], "one");
    assert_eq!(lines[1], "two");
    assert_eq!(lines[2].trim(), "2");
    assert_eq!(lines[3], "beta");
}
