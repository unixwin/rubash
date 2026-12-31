//! Selected GNU Bash 5.4-devel diagnostics and reusable output (T73 B42–B47).
use std::process::Command;

fn check(script: &str, stdout: &str, stderr: &str, status: i32) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["--noprofile", "--norc", "-c", script, "p"])
        .env_remove("BASH_ENV")
        .env("LC_ALL", "C")
        .env("TERM", "dumb")
        .output()
        .expect("run rubash");
    assert_eq!(output.stdout, stdout.as_bytes(), "stdout for {script}");
    assert_eq!(output.stderr, stderr.as_bytes(), "stderr for {script}");
    assert_eq!(output.status.code(), Some(status), "status for {script}");
}

#[test]
fn break_lists_select_outside_a_loop() {
    check(
        "break",
        "",
        "p: line 1: break: only meaningful in a `for', `while', `until', or `select' loop\n",
        0,
    );
    check("set -o posix; break", "", "", 0);
    check(
        "continue",
        "",
        "p: line 1: continue: only meaningful in a `for', `while', or `until' loop\n",
        0,
    );
}

#[test]
fn select_eof_newline_follows_the_menu() {
    check("select x in a; do :; done </dev/null", "", "1) a\n#? \n", 1);
}

#[test]
fn multiline_type_and_redirect_errors() {
    check(
        r"type $'a\nb'; : < $'a\nb'",
        "",
        "p: line 1: type: $'a\\nb': not found\np: line 1: $'a\\nb': No such file or directory\n",
        1,
    );
    check(
        r"{ :; } 2>&1 < $'a\nb/missing'",
        "p: line 1: $'a\\nb/missing': No such file or directory\n",
        "",
        1,
    );
    check(
        r": 2>&1 > $'a\nb/missing'",
        "p: line 1: $'a\\nb/missing': No such file or directory\n",
        "",
        1,
    );
}

#[test]
fn hash_quotes_only_nonprinting_targets() {
    check(r"hash -p $'a\nb' z; hash -t z", "$'a\\nb'\n", "", 0);
    check(
        r"hash -p $'a\tb' z; hash -p 'a b' y; hash -t z y",
        "z\t$'a\\tb'\ny\ta b\n",
        "",
        0,
    );
}

#[test]
fn reusable_alias_and_trap_listings_escape_newlines() {
    check(
        r"shopt -s expand_aliases; alias a=$'x\ny'; alias a; command -v a
trap $'x\ny' USR1; trap -p USR1",
        "alias a=$'x\\ny'\nalias a=$'x\\ny'\ntrap -- $'x\\ny' SIGUSR1\n",
        "",
        0,
    );
    check(r"trap $'x\ny' USR1; trap -P USR1", "x\ny\n", "", 0);
}

#[test]
fn complete_replays_a_multiline_word_list_for_an_option_like_name() {
    let spec = "complete -W $'a\\nb' -- -x\n";
    check(r"complete -W $'a\nb' -- -x; complete -p -- -x", spec, "", 0);
    check(&format!("{spec}complete -p -- -x"), spec, "", 0);
    for name in ["-D", "-E", "-I"] {
        for separator in ["", "-- "] {
            let spec = format!("complete -W 'a b' {separator}{name}");
            check(
                &format!("{spec}; complete -p {separator}{name}; complete -p"),
                &format!("{spec}\n{spec}\n"),
                "",
                0,
            );
        }
    }
}
