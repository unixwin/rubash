//! An unterminated `${` in an unquoted here-document body is a bad
//! substitution with status 1 (subst.c param_expand), not the status 2
//! parse error of a command word.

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
fn h11_name() {
    check(
        "h11_name",
        r##"x=1
cat <<E
first
${x
E
echo rc=$?
echo next
"##,
        0,
        r##"rc=1
next
"##,
        r##"s.sh: line 2: first
${x
: bad substitution
"##,
    );
}

#[test]
fn h11_name_mid() {
    check(
        "h11_name_mid",
        r##"x=1
cat <<E
first
a ${x b
E
echo rc=$?
echo next
"##,
        0,
        r##"rc=1
next
"##,
        r##"s.sh: line 2: first
a ${x b
: bad substitution
"##,
    );
}

#[test]
fn h11_length() {
    check(
        "h11_length",
        r##"x=1
cat <<E
first
${#x
E
echo rc=$?
echo next
"##,
        0,
        r##"rc=1
next
"##,
        r##"s.sh: line 2: first
${#x
: bad substitution
"##,
    );
}

#[test]
fn h11_subscript() {
    check(
        "h11_subscript",
        r##"x=1
cat <<E
first
${x[1
E
echo rc=$?
echo next
"##,
        0,
        r##"rc=1
next
"##,
        r##"s.sh: line 2: first
${x[1
: bad substitution
"##,
    );
}

#[test]
fn h11_indirect() {
    check(
        "h11_indirect",
        r##"x=1
cat <<E
first
${!x
E
echo rc=$?
echo next
"##,
        0,
        r##"rc=1
next
"##,
        r##"s.sh: line 2: first
${!x
: bad substitution
"##,
    );
}

#[test]
fn h11_special() {
    check(
        "h11_special",
        r##"x=1
cat <<E
first
${?
E
echo rc=$?
echo next
"##,
        0,
        r##"rc=1
next
"##,
        r##"s.sh: line 2: first
${?
: bad substitution
"##,
    );
}

#[test]
fn h11_space() {
    check(
        "h11_space",
        r##"x=1
cat <<E
first
${x y:-z
E
echo rc=$?
echo next
"##,
        0,
        r##"rc=1
next
"##,
        r##"s.sh: line 2: first
${x y:-z
: bad substitution
"##,
    );
}

#[test]
fn h11_second() {
    check(
        "h11_second",
        r##"x=1
cat <<E
first
${x}${y
E
echo rc=$?
echo next
"##,
        0,
        r##"rc=1
next
"##,
        r##"s.sh: line 2: first
${x}${y
: bad substitution
"##,
    );
}

#[test]
fn h11_two_lines() {
    check(
        "h11_two_lines",
        r##"x=1
cat <<E
first
p ${x
q
E
echo rc=$?
echo next
"##,
        0,
        r##"rc=1
next
"##,
        r##"s.sh: line 2: first
p ${x
q
: bad substitution
"##,
    );
}

#[test]
fn h11_default() {
    check(
        "h11_default",
        r##"x=1
cat <<E
first
${x:-y
E
echo rc=$?
echo next
"##,
        0,
        r##"rc=1
next
"##,
        r##"s.sh: line 2: bad substitution: no closing `}' in first
${x:-y

"##,
    );
}

#[test]
fn h11_prefix() {
    check(
        "h11_prefix",
        r##"x=1
cat <<E
first
${x#y
E
echo rc=$?
echo next
"##,
        0,
        r##"rc=1
next
"##,
        r##"s.sh: line 2: bad substitution: no closing `}' in first
${x#y

"##,
    );
}

#[test]
fn h11_replace() {
    check(
        "h11_replace",
        r##"x=1
cat <<E
first
${x/a
E
echo rc=$?
echo next
"##,
        0,
        r##"rc=1
next
"##,
        r##"s.sh: line 2: bad substitution: no closing `}' in first
${x/a

"##,
    );
}

#[test]
fn h11_transform() {
    check(
        "h11_transform",
        r##"x=1
cat <<E
first
${x@Q
E
echo rc=$?
echo next
"##,
        0,
        r##"rc=1
next
"##,
        r##"s.sh: line 2: bad substitution: no closing `}' in first
${x@Q

"##,
    );
}

#[test]
fn h11_positional() {
    check(
        "h11_positional",
        r##"x=1
cat <<E
first
${1:-a
E
echo rc=$?
echo next
"##,
        0,
        r##"rc=1
next
"##,
        r##"s.sh: line 2: bad substitution: no closing `}' in first
${1:-a

"##,
    );
}

#[test]
fn h11_array() {
    check(
        "h11_array",
        r##"x=1
cat <<E
first
${x[@]:-a
E
echo rc=$?
echo next
"##,
        0,
        r##"rc=1
next
"##,
        r##"s.sh: line 2: bad substitution: no closing `}' in first
${x[@]:-a

"##,
    );
}

#[test]
fn h11_nested() {
    check(
        "h11_nested",
        r##"x=1
cat <<E
first
${x:-${y}
E
echo rc=$?
echo next
"##,
        0,
        r##"rc=1
next
"##,
        r##"s.sh: line 2: bad substitution: no closing `}' in first
${x:-${y}

"##,
    );
}

#[test]
fn h11_quoted_brace() {
    check(
        "h11_quoted_brace",
        r##"x=1
cat <<E
first
${x:-"}"
E
echo rc=$?
echo next
"##,
        0,
        r##"rc=1
next
"##,
        r##"s.sh: line 2: bad substitution: no closing `}' in first
${x:-"}"

"##,
    );
}

#[test]
fn h11_escaped() {
    check(
        "h11_escaped",
        r##"x=1
cat <<E
first
\${x
E
echo rc=$?
echo next
"##,
        0,
        r##"first
${x
rc=0
next
"##,
        r##""##,
    );
}

#[test]
fn h11_builtin() {
    check(
        "h11_builtin",
        r##"read v <<E
${x
E
echo rc=$? [$v]
"##,
        0,
        r##"rc=1 []
"##,
        r##"s.sh: line 1: ${x
: bad substitution
"##,
    );
}

#[test]
fn h11_tabs() {
    check(
        "h11_tabs",
        r##"cat <<-E
	${x
	E
echo rc=$?
"##,
        0,
        r##"rc=1
"##,
        r##"s.sh: line 1: ${x
: bad substitution
"##,
    );
}
