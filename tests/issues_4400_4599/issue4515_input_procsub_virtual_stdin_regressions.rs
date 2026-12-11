//! rubash#4515 regressions: `<(...)` producer must read an enclosing
//! here-string, heredoc, or pipeline stage payload on fd 0 instead of
//! falling through to the shell process's own stdin.

use std::io::Write as _;
use std::process::{Command, Stdio};

fn run_rubash_script(script: &str, stdin_bytes: Option<&[u8]>) -> (String, String, Option<i32>) {
    let dir = std::env::temp_dir().join(format!(
        "rubash-procsub4515-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    std::fs::write(dir.join("case.sh"), script).expect("write case.sh");
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_rubash"));
    cmd.arg("case.sh")
        .env("LC_ALL", "C.UTF-8")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .current_dir(&dir);
    if stdin_bytes.is_some() {
        cmd.stdin(Stdio::piped());
    } else {
        cmd.stdin(Stdio::null());
    }
    let mut child = cmd.spawn().expect("spawn rubash");
    if let Some(bytes) = stdin_bytes {
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(bytes).expect("write stdin");
        }
    }
    let output = child.wait_with_output().expect("wait rubash");
    let _ = std::fs::remove_dir_all(&dir);
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

const SCRIPT: &str = r#"echo "1:[$( { cat <(cat); } <<< here )]"
f() { cat <(cat); }
echo "2:[$( f <<< fn )]"
echo "3:[$( echo pipe | cat <(cat) )]"
echo "4:[$( ( cat <(cat) ) <<< sub )]"
{ cat <(cat); } <<X
doc
X
echo "5:[$( { read -r a; cat <(cat); } <<< $'line1
line2' )]"
echo "6:[$( { cat <(cat); read -r a; echo "after:$a"; } <<< $'line1
line2' )]"
echo "7:[$( echo OUTER_PIPE | { cat <(cat); } <<< here )]"
echo "empty:[$( { cat <(cat); } <<< "" )]"
echo "outer:[$(cat)]"
"#;

#[test]
fn issue4515_input_procsub_reads_enclosing_virtual_stdin_with_outer_pipe() {
    let (stdout, stderr, code) = run_rubash_script(SCRIPT, Some(b"OUTER\n"));
    let expected = "1:[here]
2:[fn]
3:[pipe]
4:[sub]
doc
5:[line2]
6:[line1
line2
after:]
7:[here]
empty:[]
outer:[OUTER]
";
    assert_eq!(stdout, expected, "stdout mismatch");
    assert_eq!(stderr, "", "stderr mismatch");
    assert_eq!(code, Some(0), "exit code mismatch");
}

#[test]
fn issue4515_input_procsub_reads_enclosing_virtual_stdin_with_null_stdin() {
    let (stdout, stderr, code) = run_rubash_script(SCRIPT, None);
    let expected = "1:[here]
2:[fn]
3:[pipe]
4:[sub]
doc
5:[line2]
6:[line1
line2
after:]
7:[here]
empty:[]
outer:[]
";
    assert_eq!(stdout, expected, "stdout mismatch");
    assert_eq!(stderr, "", "stderr mismatch");
    assert_eq!(code, Some(0), "exit code mismatch");
}
