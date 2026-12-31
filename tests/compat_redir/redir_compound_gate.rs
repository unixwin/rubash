//! A compound command's redirect list is checked entry by entry before the
//! command runs (GNU execute_cmd.c:854-883, redir.c:237 do_redirections).
//! Expected output from GNU bash 5.3.20.
#![cfg(unix)]

use std::process::Command;

fn run(tag: &str, script: &str) -> (String, String, Vec<String>) {
    let dir = std::env::temp_dir().join(format!("rubash-cgate-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    std::fs::write(dir.join("s.sh"), script).expect("write script");
    let out = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .current_dir(&dir)
        .arg("s.sh")
        .output()
        .expect("run rubash");
    let mut files: Vec<String> = std::fs::read_dir(&dir)
        .expect("list scratch dir")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .into_string()
                .expect("name")
        })
        .filter(|name| name != "s.sh")
        .collect();
    files.sort();
    let _ = std::fs::remove_dir_all(&dir);
    (
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
        files,
    )
}

#[test]
fn unset_and_split_words_are_ambiguous() {
    let (out, err, files) = run(
        "word",
        "{ echo b; } >$u; echo $?\nsp='p q'\nfor i in 1; do echo b; done >$sp; echo $?\n",
    );
    assert_eq!(out, "1\n1\n");
    assert_eq!(
        err,
        "s.sh: line 1: $u: ambiguous redirect\ns.sh: line 3: $sp: ambiguous redirect\n"
    );
    assert_eq!(files, Vec::<String>::new());
}

#[test]
fn bad_dup_words_do_not_run_the_body() {
    let (out, err, files) = run(
        "dup",
        "{ echo b; } 3>&a; echo $?\nif :; then echo b; fi <&a; echo $?\n( echo b ) 2>&a; echo $?\n",
    );
    assert_eq!(out, "1\n1\n1\n");
    assert_eq!(
        err,
        "s.sh: line 1: a: ambiguous redirect\ns.sh: line 2: a: ambiguous redirect\n\
         s.sh: line 3: a: ambiguous redirect\n"
    );
    assert_eq!(files, Vec::<String>::new());
}

#[test]
fn a_failing_input_keeps_earlier_outputs_only() {
    let (out, err, files) = run(
        "order",
        "{ echo b; } <nofile >a; echo $?\n{ echo b; } >c <nofile 2>b; echo $?\n\
         { echo b; } >nodir/x <nofile; echo $?\n",
    );
    assert_eq!(out, "1\n1\n1\n");
    assert_eq!(
        err,
        "s.sh: line 1: nofile: No such file or directory\n\
         s.sh: line 2: nofile: No such file or directory\n\
         s.sh: line 3: nodir/x: No such file or directory\n"
    );
    assert_eq!(files, vec!["c".to_string()]);
}

#[test]
fn output_to_word_creates_no_ampersand_file() {
    let (out, _err, files) = run(
        "amp",
        "while false; do :; done >&1a; echo $?\n( echo b ) >&f; echo $?\n\
         { echo b; } 3>&1 1>&2- 2>&3-\n",
    );
    assert_eq!(out, "0\n0\n");
    assert_eq!(files, vec!["1a".to_string(), "f".to_string()]);
}

#[test]
fn errexit_takes_a_rejected_compound() {
    let (out, err, _) = run("sete", "set -e\nexec 9<&-; { echo b; } <&9-; echo after\n");
    assert_eq!(out, "");
    assert_eq!(
        err,
        "s.sh: redirection error: cannot duplicate fd: Bad file descriptor\n\
         s.sh: line 2: 9: Bad file descriptor\n"
    );
}

#[test]
fn earlier_output_creates_target_for_later_input() {
    let (out, err, files) = run(
        "out_then_in",
        "if true; then echo body; fi >fresh <fresh; echo $?; cat fresh
",
    );
    assert_eq!(out, "0\nbody\n");
    assert_eq!(err, "");
    assert_eq!(files, vec!["fresh".to_string()]);
}

#[test]
fn noclobber_checks_earlier_output_before_later_readwrite() {
    let (out, err, files) = run(
        "noclobber_rw",
        "set -C\nif true; then echo ok; fi >fresh <>fresh; echo $?; cat fresh\n",
    );
    assert_eq!(out, "0\nok\n");
    assert_eq!(err, "");
    assert_eq!(files, vec!["fresh".to_string()]);
}

#[test]
fn restrictive_umask_readwrite_opens_once_in_compound() {
    let (out, err, files) = run(
        "umask_rw",
        "umask 0777\nif true; then echo body; fi 3<>fresh; echo $?\n",
    );
    assert_eq!(out, "body\n0\n");
    assert_eq!(err, "");
    assert_eq!(files, vec!["fresh".to_string()]);
}

#[test]
fn failing_readwrite_stops_before_later_output_and_input() {
    let (out, err, files) = run(
        "rw_fail_preserves_valuable",
        "printf keep >valuable\nif :; then :; fi 1<>nodir/x >valuable <missing; echo $?; cat valuable; echo\n",
    );
    assert_eq!(out, "1\nkeep\n");
    assert!(
        err.contains("nodir/x"),
        "expected nodir/x diagnostic, got: {err:?}"
    );
    assert!(
        !err.contains("missing"),
        "later input must not be reported after earlier <> open fails, got: {err:?}"
    );
    assert_eq!(files, vec!["valuable".to_string()]);
}

#[test]
fn failing_readwrite_stops_before_later_output() {
    let (out, err, files) = run(
        "rw_fail_before_output",
        "printf keep >valuable\nif :; then :; fi 1<>nodir/x >valuable; echo $?; cat valuable; echo\n",
    );
    assert_eq!(out, "1\nkeep\n");
    assert!(
        err.contains("nodir/x"),
        "expected nodir/x diagnostic, got: {err:?}"
    );
    assert_eq!(files, vec!["valuable".to_string()]);
}
