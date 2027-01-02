//! `$!` after `<( )`: `wait` must find a producer that is still running, and
//! a `read` that stops at its delimiter must not wait for the producer.
//! Expected values come from GNU Bash 5.3.20.
#![cfg(unix)]

use std::process::Command;

/// A function body is what runs in a separate shell process.
const P: &str = "p() { echo a; sleep \"$2\"; exit \"$1\"; }\n";

fn run(body: &str) -> (String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", &format!("{P}{body}")])
        .env("LC_ALL", "C")
        .output()
        .unwrap();
    (
        String::from_utf8(out.stdout).unwrap(),
        String::from_utf8(out.stderr).unwrap(),
    )
}

fn check(body: &str, stdout: &str) {
    assert_eq!(run(body), (stdout.into(), String::new()), "script: {body}");
}

#[test]
fn external_input_redirect_preserves_the_shells_last_background_pid() {
    check(
        "/bin/true < <(sleep .1)\ntest -n \"$!\" && echo pid || echo none",
        "none\n",
    );
    check(
        "(sleep .1; exit 9) & old=$!\n\
         /bin/true 3< <(exit 5)\n\
         test \"$!\" = \"$old\" && echo same\n\
         wait $!; echo $?",
        "same\n9\n",
    );
}

#[test]
fn external_input_redirect_keeps_the_pid_from_word_expansion() {
    check(
        "/bin/true <(sleep .1; exit 7) < <(exit 5)\nwait $!; echo $?",
        "7\n",
    );
}

#[test]
fn builtin_output_substitution_remains_waitable_after_external_input_redirect() {
    check(
        ": > >(sleep .1; exit 7)\n/bin/true < <(exit 5)\nwait $!; echo $?",
        "7\n",
    );
    // Bare wait also needs the last process substitution to still be $!.
    check(
        ": > >(sleep .2; echo first)\n/bin/true < <(exit 5)\nwait; echo last",
        "first\nlast\n",
    );
}

#[test]
fn wait_n_finds_a_running_producer_by_pid() {
    check(
        "read x < <(p 9 0.2); wait -n $!; echo $?; wait $!; echo $?",
        "9\n9\n",
    );
    check(
        "read x < <(p 9 0.2); q=$!; wait -n -p v $q; echo $? $((v == q))",
        "9 1\n",
    );
}

#[test]
fn wait_n_without_operands_returns_producers_as_they_finish() {
    check(
        "read x < <(p 3 0.6); read x < <(p 4 0.1)\n\
         wait -n; echo $?; wait -n; echo $?; wait -n; echo $?",
        "4\n3\n127\n",
    );
}

#[test]
fn wait_with_several_operands_or_options_finds_running_producers() {
    check(
        "read x < <(p 3 0.2); a=$!; read x < <(p 4 0.2); b=$!\n\
         wait $a $b; echo $?; wait $b $a; echo $?",
        "4\n3\n",
    );
    check(
        "read x < <(p 9 0.2); q=$!; wait -p v $q; echo $? $((v == q))",
        "9 1\n",
    );
    check("read x < <(p 9 0.2); wait -f $!; echo $?", "9\n");
}

#[test]
fn a_running_producer_is_still_not_a_job() {
    let (stdout, stderr) = run("read x < <(p 9 0.1); jobs; disown $!; echo $?");
    assert_eq!(stdout, "1\n");
    assert!(stderr.ends_with(": no such job\n"), "{stderr}");
}

/// GNU reaps the producer from its SIGCHLD handler only, so a producer that
/// still has to exit normally answers `kill -0` (347 of 360 rounds measured).
/// One live answer in 20 rounds tolerates a slow machine.
#[test]
fn read_that_stops_at_its_delimiter_does_not_wait_for_the_producer() {
    let (stdout, stderr) = run("q() { echo a; }\n\
         for ((i = 0; i < 20; i++)); do\n\
         read x < <(q); kill -0 $! 2>/dev/null && echo alive\n\
         done");
    assert!(stdout.contains("alive"), "stderr: {stderr}");
}

#[test]
fn read_that_reaches_eof_sees_the_producer_gone() {
    check(
        "q() { echo a; }\n\
         for ((i = 0; i < 20; i++)); do\n\
         while read x; do :; done < <(q); kill -0 $! 2>/dev/null && echo alive\n\
         done",
        "",
    );
}

/// GNU forks before it expands the redirections of an external command
/// (execute_cmd.c:5771 execute_disk_command) and before it runs a pipeline
/// element (execute_cmd.c:2620 execute_pipeline). A substitution started
/// there is a child of that fork, so the shell has nothing to wait for.
#[test]
fn wait_n_ignores_the_substitutions_of_a_forked_child() {
    for started in [
        "/bin/true < <(sleep 0.5; exit 5)",
        "/bin/true > >(sleep 0.5; exit 5)",
        "/bin/true 3< <(sleep 0.5; exit 5)",
        "$t < <(sleep 0.5; exit 5)",
        "command /bin/true < <(sleep 0.5; exit 5)",
        "command -p true_missing 2>/dev/null < <(sleep 0.5; exit 5)",
        ": <(sleep 0.5; exit 5) | :",
        ": | : <(sleep 0.5; exit 5)",
        "/bin/true | /bin/true <(sleep 0.5; exit 5)",
    ] {
        check(
            &format!("t=/bin/true\n{started}\nwait -n; echo $?"),
            "127\n",
        );
    }
}

/// Words are expanded before that fork, and builtins, functions and groups
/// are redirected without one: these stay children of the shell.
#[test]
fn wait_n_still_finds_the_substitutions_of_the_shell_itself() {
    for started in [
        "/bin/true <(sleep 0.5; exit 5)",
        ": < <(sleep 0.5; exit 5)",
        ": > >(sleep 0.5; exit 5)",
        "f() { :; }; f < <(sleep 0.5; exit 5)",
        "{ :; } < <(sleep 0.5; exit 5)",
        "shopt -s lastpipe; : | : <(sleep 0.5; exit 5)",
    ] {
        check(&format!("{started}\nwait -n; echo $?"), "5\n");
    }
}
