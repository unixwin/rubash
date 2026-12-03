use rubash::api::{ExecRequest, ShellSession};

fn run_script(script: &str) -> (Option<i32>, String, String) {
    let mut session = ShellSession::new();
    let response = session
        .eval(ExecRequest {
            script: script.to_string(),
            ..ExecRequest::default()
        })
        .expect("eval should succeed");
    (response.status, response.stdout, response.stderr)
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
