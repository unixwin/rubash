//! `$@` in an unquoted here-document joins the positional parameters with
//! spaces whatever IFS is (subst.c param_expand `@` sets quoted_dollar_at;
//! expand_word_internal splits there and string_list joins with a space).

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
fn h5_at() {
    check(
        "h5_at",
        r##"set -- 'a b' c
IFS=:
v=m:n
cat <<E
x:y $@ z
E
"##,
        0,
        r##"x:y a b c z
"##,
        r##""##,
    );
}

#[test]
fn h5_braced_at() {
    check(
        "h5_braced_at",
        r##"set -- 'a b' c
IFS=:
v=m:n
cat <<E
x:y ${@} z
E
"##,
        0,
        r##"x:y a b c z
"##,
        r##""##,
    );
}

#[test]
fn h5_star() {
    check(
        "h5_star",
        r##"set -- 'a b' c
IFS=:
v=m:n
cat <<E
x:y $*
E
"##,
        0,
        r##"x:y a b:c
"##,
        r##""##,
    );
}

#[test]
fn h5_colons() {
    check(
        "h5_colons",
        r##"set -- 'a b' c
IFS=:
v=m:n
cat <<E
:$@:
E
"##,
        0,
        r##":a b c:
"##,
        r##""##,
    );
}

#[test]
fn h5_quoted_at() {
    check(
        "h5_quoted_at",
        r##"set -- 'a b' c
IFS=:
v=m:n
cat <<E
"$@" '$@'
E
"##,
        0,
        r##""a b c" 'a b c'
"##,
        r##""##,
    );
}

#[test]
fn h5_quoted_braced_at() {
    check(
        "h5_quoted_braced_at",
        r##"set -- 'a b' c
IFS=:
v=m:n
cat <<E
"${@}"
E
"##,
        0,
        r##""a b c"
"##,
        r##""##,
    );
}

#[test]
fn h5_default_at() {
    check(
        "h5_default_at",
        r##"set -- 'a b' c
IFS=:
v=m:n
cat <<E
${u-$@}
E
"##,
        0,
        r##"a b c
"##,
        r##""##,
    );
}

#[test]
fn h5_alt_at() {
    check(
        "h5_alt_at",
        r##"set -- 'a b' c
IFS=:
v=m:n
cat <<E
${v+$@}
E
"##,
        0,
        r##"a b c
"##,
        r##""##,
    );
}

#[test]
fn h5_default_star() {
    check(
        "h5_default_star",
        r##"set -- 'a b' c
IFS=:
v=m:n
cat <<E
${u-$*}
E
"##,
        0,
        r##"a b:c
"##,
        r##""##,
    );
}

#[test]
fn h5_with_var() {
    check(
        "h5_with_var",
        r##"set -- 'a b' c
IFS=:
v=m:n
cat <<E
$@ $v
E
"##,
        0,
        r##"a b c m:n
"##,
        r##""##,
    );
}

#[test]
fn h5_comsub() {
    check(
        "h5_comsub",
        r##"set -- 'a b' c
IFS=:
v=m:n
cat <<E
$(echo p:q) $@
E
"##,
        0,
        r##"p:q a b c
"##,
        r##""##,
    );
}

#[test]
fn h5_comsub_at() {
    check(
        "h5_comsub_at",
        r##"set -- 'a b' c
IFS=:
v=m:n
cat <<E
$(echo "$@")
E
"##,
        0,
        r##"a b c
"##,
        r##""##,
    );
}

#[test]
fn h5_arith() {
    check(
        "h5_arith",
        r##"set -- 'a b' c
IFS=:
v=m:n
cat <<E
$((1+1)):$@
E
"##,
        0,
        r##"2:a b c
"##,
        r##""##,
    );
}

#[test]
fn h5_backslash() {
    check(
        "h5_backslash",
        r##"set -- 'a b' c
IFS=:
v=m:n
cat <<E
\$@ : $@
E
"##,
        0,
        r##"$@ : a b c
"##,
        r##""##,
    );
}

#[test]
fn h5_null_ifs() {
    check(
        "h5_null_ifs",
        r##"set -- a b
IFS=
cat <<E
$@|$*
E
"##,
        0,
        r##"a b|ab
"##,
        r##""##,
    );
}

#[test]
fn h5_unset_ifs() {
    check(
        "h5_unset_ifs",
        r##"set -- a b
unset IFS
cat <<E
$@|$*
E
"##,
        0,
        r##"a b|a b
"##,
        r##""##,
    );
}

#[test]
fn h5_herestring() {
    check(
        "h5_herestring",
        r##"set -- 'a b' c
IFS=:
v=m:n
cat <<<$@
cat <<<"$@"
cat <<<$*
"##,
        0,
        r##"a b c
a b c
a b:c
"##,
        r##""##,
    );
}

#[test]
fn h5_func() {
    check(
        "h5_func",
        r##"f(){ cat <<E
$@
E
}
IFS=,
f 1 2 3
"##,
        0,
        r##"1 2 3
"##,
        r##""##,
    );
}

#[test]
fn h5_compound() {
    check(
        "h5_compound",
        r##"set -- a b
IFS=:
while read -r l; do echo "$l"; done <<E
$@
E
{ cat; } <<E
$@
E
"##,
        0,
        r##"a b
a b
"##,
        r##""##,
    );
}

#[test]
fn h5_builtin_read() {
    check(
        "h5_builtin_read",
        r##"set -- a b
IFS=:
read -r x y <<E
$@
E
echo "[$x][$y]"
"##,
        0,
        r##"[a b][]
"##,
        r##""##,
    );
}

#[test]
fn h5_comsub_heredoc() {
    check(
        "h5_comsub_heredoc",
        r##"set -- a b
IFS=:
z=$(cat <<E
$@
E
)
echo "$z"
"##,
        0,
        r##"a b
"##,
        r##""##,
    );
}
