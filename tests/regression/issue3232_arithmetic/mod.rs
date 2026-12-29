//! Refs #3232. GNU Bash 5.3.20 (third_party/bash @ 9c465866) on Linux.
//! Replay from this directory with the same bare filename, for example
//! `env -i LC_ALL=C PATH=/usr/bin:/bin ../../../third_party/bash/bash values.sh let`.
//! Keep the raw bytes, including each NUL and the full diagnostic prefix.

use super::{assert_bytes_eq, manifest_dir, run_rubash_in, Duration};

fn check(args: &[&str], stdout: &[u8], stderr: &[u8], code: i32) {
    let dir = manifest_dir().join("tests/regression/issue3232_arithmetic");
    let out = run_rubash_in(&dir, args, Duration::from_secs(10));
    let name = args.join(" ");
    assert!(!out.timed_out, "{name} timed out");
    assert_eq!(out.code, Some(code), "{name} exit status");
    assert_bytes_eq(&out.stderr, stderr, "stderr", &name);
    assert_bytes_eq(&out.stdout, stdout, "stdout", &name);
}

// Each evaluation of the stored n++ expression increments n once.
// Only (( )) and let return failure for a valid zero result (execute_cmd.c:3893
// execute_arith_command, builtins/let.def:83 let_builtin).
const ASSIGNMENT: &[u8] = b"rc=0 v=-1 n=1\0rc=0 v=1 n=3\0rc=0 v=0 n=2\0";
const CONDITION: &[u8] = b"rc=0 v=-1 n=1\0rc=0 v=1 n=3\0rc=1 v=0 n=2\0";

#[test]
fn expansion_assignment() {
    check(&["values.sh", "expand"], ASSIGNMENT, b"", 0);
}

#[test]
fn arithmetic_command() {
    check(&["values.sh", "command"], CONDITION, b"", 1);
}

#[test]
fn let_uses_the_last_operand() {
    check(&["values.sh", "let"], CONDITION, b"", 1);
}

#[test]
fn integer_declaration_without_side_effects() {
    check(
        &["values.sh", "declare-read"],
        b"rc=0 v=-1 n=0\0rc=0 v=1 n=2\0rc=0 v=0 n=1\0",
        b"",
        0,
    );
}

// On 83db5d858 only stdout differs. The stored step produces the right
// values but n stays at 0, 2, 1, exactly as in the read-only control.
#[test]
#[ignore = "known difference: declare -i drops n++ in a stored expression"]
fn integer_declaration_with_postincrement() {
    check(&["values.sh", "declare"], ASSIGNMENT, b"", 0);
}

// variables.c:2905 make_variable_value reads the old integer before
// evaluating the RHS. After declare +i the same += operator concatenates.
#[test]
fn integer_append_reads_before_rhs_write() {
    check(&["append.sh"], b"0:8\n0:81+1\n", b"", 0);
}

// expr.c:1552 strlong rejects the digit after n++ has run. The marker
// on the same line distinguishes discarding the list from returning 1.
#[test]
fn expansion_error_discards_line() {
    check(
        &["expand-error.sh"],
        b"1:9:1\n",
        b"expand-error.sh: line 2: n++, 2#2: value too great for base (error token is \"2#2\")\n",
        0,
    );
}

#[test]
fn command_error_returns_failure() {
    check(
        &["command-error.sh"],
        b"tail:1\n9:1\n",
        b"command-error.sh: line 2: ((: v = (n++, 2#2: value too great for base (error token is \"2#2\")\n",
        0,
    );
}

#[test]
fn let_error_skips_remaining_operands() {
    check(
        &["let-error.sh"],
        b"tail:1\n9:1\n",
        b"let-error.sh: line 2: let: v = 2#2: value too great for base (error token is \"2#2\")\n",
        0,
    );
}

// On 83db5d858 stdout is b"1:9:0:0\n". The diagnostic and exit code match.
#[test]
#[ignore = "known difference: declare -i drops n++ before a bad digit"]
fn declaration_error_discards_line_and_later_binding() {
    check(
        &["declare-error.sh"],
        b"1:9:1:0\n",
        b"declare-error.sh: line 2: declare: n++, 2#2: value too great for base (error token is \"2#2\")\n",
        0,
    );
}
