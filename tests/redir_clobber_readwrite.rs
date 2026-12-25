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

// redir.c:237 do_redirections applies the list left to right, so the
// last binding of fd 1 or fd 2 wins, whatever runs the command.
#[test]
fn later_output_redirect_replaces_readwrite_on_the_same_fd() {
    let script = r#"
t(){ echo "$1: new=$(cat new) a=$(cat a)"; rm -f new a; }
: | command echo co 1<>new >a; t command
: | builtin echo co 1<>new &>a; t builtin
: | eval 'echo co' 1<>new >&a; t eval
: | type echo 1<>new &>>a; t type
: | command echo co 1<>new >a 2>&1; t dup
command echo co 1<>new >a | cat; t first
: | command type nosuch 2<>new 2>a; rm -f a new
: | command echo co >a 1<>new; t reversed
{ echo co; } >a 1<>new; t group
( echo co ) >a 1<>new; t subshell
for i in 1; do echo co; done >a 1<>new; t loop
f(){ echo co; }; f >a 1<>new; t function
eval 'echo co' >a 1<>new; t plain_eval
{ echo co; } >a 2>&1 1<>new; t group_dup
( exec /bin/echo co >a 1<>new ); t exec_reversed
( exec /bin/echo co 1<>new >a ); t exec_later
: | command echo co >&- 1<>new; rm -f a; : >a; t closed_stage
: | command echo co >&- >new; : >a; t closed_plain
{ echo co; } >&- 1<>new; : >a; t closed_group
"#;
    let (stdout, stderr) = run("order", script);
    assert_eq!(
        stdout,
        "command: new= a=co\nbuiltin: new= a=co\neval: new= a=co\n\
         type: new= a=echo is a shell builtin\ndup: new= a=co\nfirst: new= a=co\n\
         reversed: new=co a=\ngroup: new=co a=\nsubshell: new=co a=\n\
         loop: new=co a=\nfunction: new=co a=\nplain_eval: new=co a=\n\
         group_dup: new=co a=\n\
         exec_reversed: new=co a=\nexec_later: new= a=co\n\
         closed_stage: new=co a=\nclosed_plain: new=co a=\nclosed_group: new=co a=\n"
    );
    assert_eq!(stderr, "");
}

// redir.c:237 do_redirections stops at the first entry that fails: a
// later target is neither created nor truncated, and a failing pipeline
// element does not take the others down (execute_cmd.c:2620 execute_pipeline).
#[test]
fn a_failed_redirect_leaves_later_targets_of_a_compound_alone() {
    let script = r#"
set -C; echo old >a
t(){ echo "$1 $2 a=$(cat a)"; [ -e b ] && echo "$1 made b"; rm -f a b; echo old >a; }
{ echo x; } >a 1>|a; t group $?
{ echo x; } >a >|a; t group_plain $?
{ echo x >&2; } 2>a 2>|a; t group_err $?
( echo x ) >a 1>|a; t subshell $?
for i in 1; do echo x; done >a 1>|a; t for $?
case x in x) echo x;; esac >a 1>|a; t case $?
{ echo x; } >nodir/x >b; t missing $?
{ echo x; } >nodir/x >b 2>b; t other_fd $?
{ echo x; } >a 1>|a | cat; t stage $?
{ echo x; } 3>nodir/x | echo next; t stage_numbered $?
{ echo x; } >|b >a 2>|a; [ -e b ] && echo earlier made; rm -f b; t order 1
{ echo x; } {v}<>f >a 1>|a; t after_input $?
{ echo x; } >&7 >|a; t bad_dup $?
( echo x ) >&7 2>|a 2>/dev/null; t bad_dup_first $?
{ echo x; } 1<>nodir/x 2>|a; t readwrite $?
( echo x ) >>a &>a | cat; t stage_subshell $?
{ echo x; } 2>|b >a >|a; grep -c cannot b; rm b; t reported_to_err $?
"#;
    let (stdout, stderr) = run("failed_first", script);
    assert_eq!(
        stdout,
        "group 1 a=old\ngroup_plain 1 a=old\ngroup_err 1 a=old\nsubshell 1 a=old\n\
         for 1 a=old\ncase 1 a=old\nmissing 1 a=old\nother_fd 1 a=old\nstage 0 a=old\n\
         next\nstage_numbered 0 a=old\nearlier made\norder 1 a=old\nafter_input 1 a=old\nbad_dup 1 a=old\nbad_dup_first 1 a=old\nreadwrite 1 a=old\nstage_subshell 0 a=old\n1\nreported_to_err 0 a=old\n"
    );
    assert_eq!(
        stderr.matches("a: cannot overwrite existing file").count(),
        10
    );
}
