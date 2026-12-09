//! rubash#4419 — a quoted `"${@:off:len}"` / `"${arr[@]:off:len}"` slice
//! used as an element of a compound assignment in a declaration-builtin
//! operand (`local` / `declare` / `typeset`) collapsed into ONE joined
//! element whenever the offset/length arithmetic contained a `-`
//! (e.g. `${@:1:$#-1}`), where GNU expands element-wise.
//!
//! GNU's chain: the operand is an assignment word, and
//! expand_compound_array_assignment (arrayfunc.c:557) expands each
//! element word separately, so a quoted positional/array slice keeps
//! one element per selected parameter/member (subst.c:3025
//! string_list_pos_params). rubash's declaration-operand path
//! (expand_plain_assignment_word -> expand_unquoted_parameter_
//! compound_assignment) claimed the whole `(...)` value through
//! whole_word_parameter_compound_fields, whose single-value helper
//! tests the braced body for `-`/`=`/`?` word operators: the `-` of
//! the slice's length arithmetic (`$#-1`) was misread as the
//! `${name-word}` operator, so the body took the scalar operator
//! expansion — a single space-joined string stored as one quoted
//! element. Constant slices (`${@:1:2}`) and `$((...))` lengths carry
//! no bare `-` and escaped the misclassification, as did plain
//! `a=("${@:1:$#-1}")` assignments (the mut path claims slices
//! through its dedicated fan-out arm first). Bash 5.3.20 is the
//! oracle for every expectation below.

use std::process::Command;

fn rubash(script: &str) -> (String, String, Option<i32>) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .env("LC_ALL", "C.UTF-8")
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

fn expect(script: &str, want: &str) {
    let (stdout, stderr, code) = rubash(script);
    assert_eq!(stderr, "", "stderr: {stderr:?} script: {script}");
    assert_eq!(code, Some(0), "script: {script}");
    assert_eq!(stdout, want, "script: {script}");
}

/// The #4419 minimal repro: the length is `$#-1`, whose `-` is
/// arithmetic inside the slice, not a word operator.
#[test]
fn local_quoted_at_slice_with_dollar_minus_length_fans_out() {
    expect(
        r#"f() { local -a input=("${@:1:$#-1}"); printf 'n=%s\n' "${#input[@]}"; printf '<%s>\n' "${input[@]}"; }; f 12 34 56 ''"#,
        "n=3\n<12>\n<34>\n<56>\n",
    );
}

/// Same collapse through `declare` and `typeset`, including an
/// expression in the OFFSET slot (`$#-3`).
#[test]
fn declare_and_typeset_quoted_at_slice_with_expr_bounds_fan_out() {
    expect(
        r#"f() { declare -a a=("${@:1:$#-1}"); typeset -a b=("${@:$#-3:2}"); printf '%s %s\n' "${#a[@]}" "${#b[@]}"; printf '<%s>\n' "${a[@]}"; printf '<%s>\n' "${b[@]}"; }; f 12 34 56 ''"#,
        "3 2\n<12>\n<34>\n<56>\n<12>\n<34>\n",
    );
}

/// A named array's slice under `local`, length from a variable
/// (`n-2`): the fan-out must survive for `arr[@]` too.
#[test]
fn local_named_array_slice_with_variable_length_fans_out() {
    expect(
        r#"arr=(aa bb cc dd ee); n=${#arr[@]}; f() { local -a b=("${arr[@]:1:n-2}"); printf 'n=%s\n' "${#b[@]}"; printf '<%s>\n' "${b[@]}"; }; f"#,
        "n=3\n<bb>\n<cc>\n<dd>\n",
    );
}

/// A negative offset under `local` resolves against the virtual
/// list including $0 (subst.c pos_params), one element here.
#[test]
fn local_quoted_at_slice_negative_offset() {
    expect(
        r#"f() { local -a d=("${@: -2:1}"); printf 'n=%s <%s>\n' "${#d[@]}" "${d[0]}"; }; f 12 34 56 78"#,
        "n=1 <56>\n",
    );
}

/// Controls that already worked and must keep working: a constant
/// slice under `local`, an expression slice in a plain assignment,
/// and a scalar (non-list) slice under `local` staying one element.
#[test]
fn slice_controls_unchanged() {
    expect(
        r#"f() { local -a a=("${@:1:2}"); p=("${@:1:$#-1}"); printf '%s %s\n' "${#a[@]}" "${#p[@]}"; }; f 12 34 56 ''"#,
        "2 3\n",
    );
    expect(
        r#"v=abcdef; f() { local -a s=("${v:1:3}"); printf 'n=%s <%s>\n' "${#s[@]}" "${s[0]}"; }; f"#,
        "n=1 <bcd>\n",
    );
}
