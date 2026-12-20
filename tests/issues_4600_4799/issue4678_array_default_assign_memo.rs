//! rubash#4678: whole-word double-quoted `${a[i]= word}` / `${A[k]= word}`
//! default-assignment expansions must reuse the pre-scan's memoized alternate
//! value (mirroring `:=` under GNU `parameter_brace_expand_rhs`), rather than
//! hitting a stale `None` in `AEPV_MEMO` and re-evaluating the alternate word
//! with unstripped inner quotes or duplicated side effects.

use std::process::Command;

fn run_script(script: &str) -> (String, String, Option<i32>) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .env("LC_ALL", "C")
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

#[test]
fn quoted_array_element_default_assign_strips_inner_double_quotes() {
    let script = r#"
set -- "a b" "c d"
unset a
printf "<%s> a0=<%s>\n" "${a[0]="foo"}" "${a[0]}"
unset a
printf "<%s> a0=<%s>\n" "${a[0]= "foo" }" "${a[0]}"
unset a
printf "<%s> a0=<%s>\n" "${a[0]= "$@" }" "${a[0]}"
declare -A A
printf "<%s> Ak=<%s>\n" "${A[k]="foo"}" "${A[k]}"
unset A
declare -A A
printf "<%s> Ak=<%s>\n" "${A[k]= "$@" }" "${A[k]}"
unset a
printf "<%s> a0=<%s>\n" "${a[0]= 'foo' }" "${a[0]}"
"#;
    let (stdout, stderr, code) = run_script(script);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(
        stdout,
        "<foo> a0=<foo>\n\
         < foo > a0=< foo >\n\
         < a b c d > a0=< a b c d >\n\
         <foo> Ak=<foo>\n\
         < a b c d > Ak=< a b c d >\n\
         < 'foo' > a0=< 'foo' >\n"
    );
}

#[test]
fn quoted_array_element_default_assign_evaluates_comsub_once() {
    let script = r#"
unset a
printf "<%s>\n" "${a[0]=$(echo IDX >&2; echo ok)}"
declare -A A
printf "<%s>\n" "${A[k]=$(echo ASSOC >&2; echo ok)}"
unset a
printf "<%s>\n" "${a[0]=$(echo EMPTY >&2)}"
a=("")
printf "<%s>\n" "${a[0]=$(echo SKIP >&2; echo fallback)}"
"#;
    let (stdout, stderr, code) = run_script(script);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "<ok>\n<ok>\n<>\n<>\n");
    assert_eq!(stderr, "IDX\nASSOC\nEMPTY\n");
}
