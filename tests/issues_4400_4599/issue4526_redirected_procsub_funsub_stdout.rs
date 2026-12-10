//! rubash#4526: `mapfile < <(...)` and `${ cmd; }` must capture their body's
//! stdout even when an enclosing group, function, or shell redirects fd 1 to
//! a file, without leaking body output into the outer redirect target.

use std::fs;
use std::process::{Command, Stdio};

fn run_rubash_with_dir(script: &str, dir: &str) -> (String, String, Option<i32>) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", script, "rubash", dir])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

#[test]
fn issue4526_mapfile_procsub_and_funsub_capture_under_outer_stdout_redirect() {
    let dir = std::env::temp_dir().join(format!("rubash_issue4526_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    let dir_str = dir.to_string_lossy().into_owned();

    let (stdout, stderr, code) = run_rubash_with_dir(
        r#"{ mapfile -t x < <(echo a; echo b); echo "n=${#x[@]}:${x[0]}:${x[1]}"; } > "$1/o1"
echo "1:[$(cat "$1/o1")]"
f() { readarray -t x < <(echo a; echo b); echo "n=${#x[@]}:${x[0]}:${x[1]}"; }
f > "$1/o2"
echo "2:[$(cat "$1/o2")]"
{ x=${ echo fun; }; echo "x=$x"; } > "$1/o3"
echo "3:[$(cat "$1/o3")]"
{ y=${| echo side; REPLY=val; }; echo "y=$y"; } > "$1/o4"
echo "4:[$(cat "$1/o4")]"
exec 3>"$1/o5"
{ z=${ echo hi; exec 3>&-; }; echo "after:$z"; } 1>&3
echo "5:[$(cat "$1/o5")]"
"#,
        &dir_str,
    );

    let _ = fs::remove_dir_all(&dir);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(
        stdout,
        "1:[n=2:a:b]\n2:[n=2:a:b]\n3:[x=fun]\n4:[side\ny=val]\n5:[after:hi]\n"
    );
}
