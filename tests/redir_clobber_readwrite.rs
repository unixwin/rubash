//! `>|` with an explicit redirector, and `<>` on a command's stdout or
//! stderr. Expected output is GNU bash 5.3.20's.
//!
//! - `[n]>|` and `{v}>|` are r_output_force (parse.y:590-602), which
//!   CLOBBERING_REDIRECT (command.h:48) leaves out, so redir_open
//!   (redir.c:735) never applies noclobber to them.
//! - `[n]<>` is r_input_output (make_cmd.c:682, O_RDWR|O_CREAT), an
//!   OUTPUT_REDIRECT (command.h:51): with n = 1 or 2 the command writes
//!   the file from offset 0 without truncating it.

#![cfg(unix)]

use std::process::Command;

fn run(tag: &str, script: &str) -> (String, String) {
    let dir = std::env::temp_dir().join(format!(
        "rubash-redir-clobber-rw-{tag}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .current_dir(&dir)
        .args(["-c", script])
        .output()
        .expect("run rubash");
    let _ = std::fs::remove_dir_all(&dir);
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn force_redirect_with_a_redirector_overrides_noclobber() {
    let script = r#"
set -C
r(){ echo old >|a; }
s(){ echo "$1 $? $(cat a)"; }
r; exec 3>|a; echo n >&3; exec 3>&-; s exec
r; echo n 1>|a; s one
r; echo n 3>|a >&3; s builtin
r; /bin/echo n 3>|a >&3; s external
r; { echo n >&3; } 3>|a; s group
r; f(){ echo n >&3; }; f 3>|a; s function
r; exec {v}>|a; echo n >&$v; exec {v}>&-; s var
"#;
    let (stdout, stderr) = run("force", script);
    assert_eq!(
        stdout,
        "exec 0 n\none 0 n\nbuiltin 0 n\nexternal 0 n\ngroup 0 n\nfunction 0 n\nvar 0 n\n"
    );
    assert_eq!(stderr, "");
}

#[test]
fn plain_output_redirect_still_honours_noclobber() {
    let (stdout, stderr) = run("plain", "set -C; echo old >a; echo n 3>a; echo $?; cat a");
    assert_eq!(stdout, "1\nold\n");
    assert!(
        stderr.contains("a: cannot overwrite existing file"),
        "{stderr}"
    );
}

const PRELUDE: &str = r#"
r(){ printf 'abcdef\n' >f; }
s(){ echo "$1: $(tr '\n' '|' <f)"; }
"#;

#[test]
fn readwrite_on_stdout_writes_builtin_and_external_output() {
    let script = format!(
        r#"{PRELUDE}
r; echo hi 1<>f; s builtin
r; printf 'hi\n' 1<>f; s printf
r; /bin/echo hi 1<>f; s external
r; command echo hi 1<>f; s command
r; x=$(/bin/echo hi 1<>f); s comsub; echo "[$x]"
r; /bin/sh -c 'echo o; echo e >&2' 1<>f 2>&1; s merged
"#
    );
    let (stdout, stderr) = run("stdout", &script);
    assert_eq!(
        stdout,
        "builtin: hi|def|\nprintf: hi|def|\nexternal: hi|def|\ncommand: hi|def|\n\
         comsub: hi|def|\n[]\nmerged: o|e|ef|\n"
    );
    assert_eq!(stderr, "");
}

#[test]
fn readwrite_on_stderr_writes_builtin_and_external_diagnostics() {
    let script = format!(
        r#"{PRELUDE}
r; echo hi 2<>f >&2; s builtin
r; /bin/sh -c 'echo hi >&2' 2<>f; s external
"#
    );
    let (stdout, stderr) = run("stderr", &script);
    assert_eq!(stdout, "builtin: hi|def|\nexternal: hi|def|\n");
    assert_eq!(stderr, "");
}

#[test]
fn readwrite_on_stdout_applies_in_pipeline_stages() {
    let script = format!(
        r#"{PRELUDE}
r; echo hi 1<>f | cat; s first
r; /bin/echo hi 1<>f | cat; s external
r; echo hi | cat 1<>f; s last
r; {{ echo hi; }} 1<>f | cat; s group
"#
    );
    let (stdout, stderr) = run("pipeline", &script);
    assert_eq!(
        stdout,
        "first: hi|def|\nexternal: hi|def|\nlast: hi|def|\ngroup: hi|def|\n"
    );
    assert_eq!(stderr, "");
}

#[test]
fn readwrite_on_stdout_creates_a_new_file_and_accepts_dev_null() {
    let script = r#"
echo a 1<>n1; /bin/echo b 1<>n2; cat n1 n2
echo hi 1<>/dev/null; echo $?
/bin/echo hi 1<>/dev/null; echo $?
"#;
    let (stdout, stderr) = run("new", script);
    assert_eq!(stdout, "a\nb\n0\n0\n");
    assert_eq!(stderr, "");
}

// A `{v}>` entry or a dup of a file descriptor sends an external command
// past the stdio planner to the mirror-field branches.
#[test]
fn readwrite_on_stdout_survives_lists_the_stdio_planner_declines() {
    let script = format!(
        r#"{PRELUDE}
exec 4>/dev/null
r; /bin/echo hi 1<>f {{v}}>g; s var
r; /bin/echo hi 1<>f 2>&4; s dup
r; /bin/sh -c 'echo o; echo e >&2' 1<>f 2>&1 {{v}}>g; s merged
r; /bin/sh -c 'echo o; echo e >&2' 2<>f 1>&2 {{v}}>g; s merged2
r; /bin/echo hi 1<>f >g 2>&4; s overridden; cat g
"#
    );
    let (stdout, stderr) = run("declined", &script);
    assert_eq!(
        stdout,
        "var: hi|def|\ndup: hi|def|\nmerged: o|e|ef|\nmerged2: o|e|ef|\n\
         overridden: abcdef|\nhi\n"
    );
    assert_eq!(stderr, "");
}
