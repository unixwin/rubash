//! GNU Bash 5.4-devel fbf370326d, Group D (T73 B11–B16).
use std::process::Command;

fn check(script: &str, stdout: &str, stderr: &str, status: i32) {
    let out = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["--noprofile", "--norc", "-c", script, "p"])
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("LC_ALL", "C")
        .env("TZ", "UTC")
        .env("TERM", "dumb")
        .output()
        .expect("run rubash");
    assert_eq!(out.stdout, stdout.as_bytes(), "{script}: {out:?}");
    assert_eq!(out.stderr, stderr.as_bytes(), "{script}: {out:?}");
    assert_eq!(out.status.code(), Some(status), "{script}");
}

#[test]
fn declare_rejects_integer_nameref() {
    check(
        "declare -ni n",
        "",
        "p: line 1: declare: cannot use -n with -i\n",
        2,
    );
    check(
        "declare -i -n ref; echo $?; declare -p ref",
        "2\n",
        "p: line 1: declare: cannot use -n with -i\np: line 1: declare: ref: not found\n",
        1,
    );
    check(
        "declare -ni ref=1/0",
        "",
        "p: line 1: declare: 1/0: division by 0 (error token is \"0\")\n",
        1,
    );
}

#[test]
fn integer_nameref_error_names_the_original_operand() {
    check(
        "declare -n a; declare -i a=x",
        "",
        "p: line 1: declare: x: expands to invalid variable name for name reference\n",
        1,
    );
    check(
        "declare -n ref=target; declare -i ref=1+2; declare -p ref target",
        "declare -n ref=\"target\"\ndeclare -i target=\"3\"\n",
        "",
        0,
    );
}

#[test]
fn local_assoc_warns_on_unset_nameref_conversion() {
    check(
        "f(){ local -n a; local -A a; declare -p a; }; f",
        "declare -A a\n",
        "p: line 1: warning: a: removing nameref attribute\n",
        0,
    );
    check(
        "declare -n a; declare -A a; declare -p a",
        "declare -A a\n",
        "",
        0,
    );
}

#[test]
fn local_nameref_survives_temporary_assignment_cleanup() {
    check(
        "f(){ x=y local -n x; local -p x; }; f",
        "declare -nx x=\"y\"\n",
        "",
        0,
    );
    check(
        "f(){ ref=target local -n ref; ref=ok; }; f; echo ${ref-unset} $target",
        "unset ok\n",
        "",
        0,
    );
}

#[test]
fn arith_empty_index_aborts_word_expansion() {
    check(
        "echo $((a[]))",
        "",
        "p: line 1: a[]: bad array subscript (error token is \"a[]\")\n",
        1,
    );
    check("echo $((a[ ]))", "0\n", "", 0);
    check(
        "echo $((a[$empty]))",
        "0\n",
        "p: line 1: a[]: bad array subscript\np: line 1: a[]: bad array subscript\n",
        0,
    );
}

#[test]
fn array_negative_read_warns_and_still_expands() {
    check(
        r#"a=(x); echo "${a[-2]}""#,
        "\n",
        "p: line 1: warning: a: bad array subscript\n",
        0,
    );
    check(r#"a=(x); echo "${a[-1]}""#, "x\n", "", 0);
    check(
        "a=(x); a[-2]=v",
        "",
        "p: line 1: a[-2]: bad array subscript\n",
        1,
    );
}
