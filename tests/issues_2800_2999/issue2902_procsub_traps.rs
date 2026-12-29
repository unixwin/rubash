// GNU subst.c:6426 process_substitute and trap.c:1433
// reset_or_restore_signal_handlers. A temporary change inside a subshell
// must not expose the restored parent action to a later producer.
use std::process::Command;

#[test]
fn restored_parent_trap_stays_out_of_process_substitution() {
    let probe = r#"
trap 'echo parent' PIPE
( trap '' PIPE )
exec 8< <(trap -p PIPE; echo ready)
cat <&8
trap -p PIPE
trap '' PIPE
exec 8< <(trap -p PIPE; echo done)
cat <&8
"#;
    let out = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", probe])
        .env_remove("BASH_ENV")
        .output()
        .unwrap();
    assert!(out.status.success(), "{:?}", out.stderr);
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        "ready\ntrap -- 'echo parent' SIGPIPE\ntrap -- '' SIGPIPE\ndone\n"
    );
}

#[test]
fn command_prefix_does_not_reopen_noclobber_redirect() {
    let dir = std::env::temp_dir().join(format!("rubash-command-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let probe = r#"
set -C
command : > first && echo created
command -p command true > second && echo nested
command : > first 2>/dev/null || echo refused
command > third && echo empty
"#;
    let out = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .current_dir(&dir)
        .args(["-c", probe])
        .env_remove("BASH_ENV")
        .output()
        .unwrap();
    let created = ["first", "second", "third"].map(|name| dir.join(name).is_file());
    std::fs::remove_dir_all(dir).unwrap();
    assert_eq!(created, [true; 3]);
    assert_eq!(
        String::from_utf8(out.stdout).unwrap(),
        "created\nnested\nrefused\nempty\n"
    );
}

// execute_cmd.c:2620 execute_pipeline starts the writer before the reader.
// Use a finite writer so a regression cannot exhaust the test machine.
#[test]
fn function_pipeline_stops_writer_when_reader_returns() {
    let probe = r#"
producer() ( exec awk 'BEGIN {for(i=0;i<200000;i++)print "one";print "reached EOF" > "/dev/stderr"}' )
take() { read -r a; echo "$a"; }
x=$(producer | take; echo "${PIPESTATUS[*]}")
echo "$x"
"#;
    let out = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", probe])
        .env_remove("BASH_ENV")
        .output()
        .unwrap();
    assert!(out.status.success(), "{:?}", out.stderr);
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "one\n141 0\n");
    assert!(out.stderr.is_empty(), "{:?}", out.stderr);
}

#[test]
fn function_pipeline_keeps_writer_definition_redirects() {
    let probe = r#"
f() ( echo side >&5; echo stream ) 5>&2
g() { read -r v; echo "$v"; }
x=$(f | g)
echo "$x"
"#;
    let out = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", probe])
        .env_remove("BASH_ENV")
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(out.stdout, b"stream\n");
    assert_eq!(out.stderr, b"side\n");
}

#[test]
fn quoted_writer_argument_preserves_fields_and_early_pipe_close() {
    let probe = r#"
produce() ( exec awk -v word="$1" 'BEGIN {for(i=0;i<200000;i++)print word;print "reached EOF" > "/dev/stderr"}' )
take() { read -r a; echo "$a"; }
v=two
x=$(produce "one ${v}" | take; echo "${PIPESTATUS[*]}")
echo "$x"
"#;
    let out = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", probe])
        .env_remove("BASH_ENV")
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(out.stdout, b"one two\n141 0\n");
    assert!(out.stderr.is_empty(), "{:?}", out.stderr);
}
