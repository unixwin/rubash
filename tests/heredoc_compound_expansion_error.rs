//! Expansion errors in a here-document or here-string attached to a compound
//! command happen in the main shell (GNU redir.c heredoc_expand under
//! execute_cmd.c execute_command_internal do_redirections), and a function
//! definition does not expand them. Expected results are GNU bash 5.3.20's.

use std::process::Command;

fn check(tag: &str, script: &str, status: i32, stdout: &str, stderr: &str) {
    let dir = std::env::temp_dir().join(format!("rubash-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    std::fs::write(dir.join("s.sh"), script).expect("write script");
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .current_dir(&dir)
        .env("HOME", "/home/x")
        .arg("s.sh")
        .output()
        .expect("run rubash");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(String::from_utf8_lossy(&output.stdout), stdout, "{script}");
    assert_eq!(String::from_utf8_lossy(&output.stderr), stderr, "{script}");
    assert_eq!(output.status.code(), Some(status), "{script}");
}

#[test]
fn g_nounset() {
    check(
        "g_nounset",
        r##"set -u; { cat; } <<<$u; echo rc=$?
"##,
        1,
        r##""##,
        r##"s.sh: line 1: u: unbound variable
"##,
    );
}

#[test]
fn g_nounset_hd() {
    check(
        "g_nounset_hd",
        r##"set -u; { cat; } <<E
$u
E
echo rc=$?
"##,
        1,
        r##""##,
        r##"s.sh: line 3: u: unbound variable
"##,
    );
}

#[test]
fn g_arith() {
    check(
        "g_arith",
        r##"{ cat; } <<<$((1/0)); echo rc=$?
echo next
"##,
        0,
        r##"next
"##,
        r##"s.sh: line 1: 1/0: division by 0 (error token is "0")
"##,
    );
}

#[test]
fn g_badsub() {
    check(
        "g_badsub",
        r##"{ cat; } <<<${u!!}; echo rc=$?
echo next
"##,
        0,
        r##"next
"##,
        r##"s.sh: line 1: ${u!!}: bad substitution
"##,
    );
}

#[test]
fn g_subshell_ok() {
    check(
        "g_subshell_ok",
        r##"( { cat; } <<<${u?m} ); echo rc=$?
"##,
        0,
        r##"rc=1
"##,
        r##"s.sh: line 1: u: m
"##,
    );
}

#[test]
fn g_func_call() {
    check(
        "g_func_call",
        r##"f() { cat; }; f <<<${u?m}; echo rc=$?
"##,
        1,
        r##""##,
        r##"s.sh: line 1: u: m
"##,
    );
}

#[test]
fn g_fundef() {
    check(
        "g_fundef",
        r##"f() { cat; } <<<${u?m}; echo defined; f; echo rc=$?
"##,
        1,
        r##"defined
"##,
        r##"s.sh: line 1: u: m
"##,
    );
}

#[test]
fn g_fundef_hd() {
    check(
        "g_fundef_hd",
        r##"f() { cat; } <<E
$(echo exp >&2)
E
echo defined; f; f
"##,
        0,
        r##"defined


"##,
        r##"exp
exp
"##,
    );
}

#[test]
fn g_while_hd() {
    check(
        "g_while_hd",
        r##"while read x; do echo $x; done <<E
${u?m}
E
echo rc=$?
"##,
        1,
        r##""##,
        r##"s.sh: line 3: u: m
"##,
    );
}

#[test]
fn g_for_until() {
    check(
        "g_for_until",
        r##"for i in 1; do cat; done <<<${u?m}; echo rc=$?
"##,
        1,
        r##""##,
        r##"s.sh: line 1: u: m
"##,
    );
}

#[test]
fn g_case() {
    check(
        "g_case",
        r##"case x in x) cat;; esac <<<${u?m}; echo rc=$?
"##,
        1,
        r##""##,
        r##"s.sh: line 1: u: m
"##,
    );
}

#[test]
fn g_arithfor() {
    check(
        "g_arithfor",
        r##"for ((i=0;i<1;i++)); do cat; done <<<${u?m}; echo rc=$?
"##,
        1,
        r##""##,
        r##"s.sh: line 1: u: m
"##,
    );
}

#[test]
fn g_multiline_hs() {
    check(
        "g_multiline_hs",
        r##"echo a
{
cat
cat
} <<<${u?m}
echo rc=$?
"##,
        1,
        r##"a
"##,
        r##"s.sh: line 5: u: m
"##,
    );
}

#[test]
fn g_multiline_hd() {
    check(
        "g_multiline_hd",
        r##"echo a
while read x
do
  echo $x
done <<E
1
${u?m}
E
echo rc=$?
"##,
        1,
        r##"a
"##,
        r##"s.sh: line 8: u: m
"##,
    );
}

#[test]
fn g_fundef_multiline() {
    check(
        "g_fundef_multiline",
        r##"f()
{
  cat
} <<E
${u?m}
E
echo defined
f
echo rc=$?
"##,
        1,
        r##"defined
"##,
        r##"s.sh: line 2: u: m
"##,
    );
}

#[test]
fn g_fundef_hs_multiline() {
    check(
        "g_fundef_hs_multiline",
        r##"f()
{
  cat
} <<<${u?m}
echo defined

f
echo rc=$?
"##,
        1,
        r##"defined
"##,
        r##"s.sh: line 2: u: m
"##,
    );
}

#[test]
fn g_if_multiline() {
    check(
        "g_if_multiline",
        r##"if true
then cat
fi <<<${u?m}
echo rc=$?
"##,
        1,
        r##""##,
        r##"s.sh: line 3: u: m
"##,
    );
}

#[test]
fn g_fundef_uses_callee_positional_params() {
    check(
        "g_fundef_uses_callee_positional_params",
        r##"set -- seed
f() { :; } <<<${1?missing}
set --
f ok
echo after:$?
"##,
        0,
        r##"after:0
"##,
        r##""##,
    );
}

#[test]
fn g_fundef_missing_callee_positional_param_aborts() {
    check(
        "g_fundef_missing_callee_positional_param_aborts",
        r##"set -- seed
f() { :; } <<<${1?missing}
set --
f
echo after:$?
"##,
        1,
        r##""##,
        r##"s.sh: line 2: 1: missing
"##,
    );
}

#[test]
fn g_fundef_error_honors_call_site_stderr_redirect() {
    check(
        "g_fundef_error_honors_call_site_stderr_redirect",
        r##"u=seed
f() { :; } <<<${u?m}
unset u
f 2>/dev/null
echo after:$?
"##,
        1,
        r##""##,
        r##""##,
    );
}
