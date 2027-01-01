//! `declare -f` and `type` print the here-document bodies of a function
//! definition's own redirections (GNU print_cmd.c print_redirection_list).
//! Expected results are GNU bash 5.3.20's.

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
fn quoted_delim() {
    check(
        "quoted_delim",
        r##"f() { cat; } <<'E'
body $v
E
f; declare -f f
"##,
        0,
        r##"body $v
f () 
{ 
    cat
} <<'E'
body $v
E

"##,
        r##""##,
    );
}

#[test]
fn two_heredocs() {
    check(
        "two_heredocs",
        r##"f() { cat; cat <&3; } <<A 3<<B
a
A
b
B
declare -f f; f
"##,
        0,
        r##"f () 
{ 
    cat;
    cat 0<&3
} <<A 3<<B
a
A
b
B

a
b
"##,
        r##""##,
    );
}

#[test]
fn special_delim() {
    check(
        "special_delim",
        r##"f() { cat; } <<'E F'
a $x
E F
declare -f f; f
"##,
        0,
        r##"f () 
{ 
    cat
} <<'E F'
a $x
E F

a $x
"##,
        r##""##,
    );
}

#[test]
fn quote_in_delim() {
    check(
        "quote_in_delim",
        r##"f() { cat <&3; } 3<<-"E'x"
	a
	E'x
declare -f f; f
"##,
        0,
        r##"f () 
{ 
    cat 0<&3
} 3<<-'E'\''x'
a
E'x

a
"##,
        r##""##,
    );
}

#[test]
fn mixed() {
    check(
        "mixed",
        r##"f() { cat; } <<E >o1 2>&1
a
E
declare -f f; type f
"##,
        0,
        r##"f () 
{ 
    cat
} <<E > o1 2>&1
a
E

f is a function
f () 
{ 
    cat
} <<E > o1 2>&1
a
E

"##,
        r##""##,
    );
}

#[test]
fn subshell_body() {
    check(
        "subshell_body",
        r##"f() ( cat ) <<E
a
E
declare -f f; f
"##,
        0,
        r##"f () 
{ 
    ( cat ) <<E
a
E

}
a
"##,
        r##""##,
    );
}

#[test]
fn roundtrip() {
    check(
        "roundtrip",
        r##"f() { cat; } <<E
v=$v
E
eval "$(declare -f f)"; v=2; f
"##,
        0,
        r##"v=2
"##,
        r##""##,
    );
}

#[test]
fn nested() {
    check(
        "nested",
        r##"o() { f() { cat; } <<E
in
E
}
declare -f o; o; declare -f f; f
"##,
        0,
        r##"o () 
{ 
    function f () 
    { 
        cat
    } <<E
in
E

}
f () 
{ 
    cat
} <<E
in
E

in
"##,
        r##""##,
    );
}

#[test]
fn listing() {
    check(
        "listing",
        r##"unset -f $(compgen -A function)
f() { cat; } <<E
a
E
set | grep -A8 '^f ()'
"##,
        0,
        r##"f () 
{ 
    cat
} <<E
a
E

"##,
        r##""##,
    );
}

#[test]
fn backslash_delim() {
    check(
        "backslash_delim",
        r##"f() { cat; } <<\EOF
$HOME
EOF
declare -f f; f
"##,
        0,
        r##"f () 
{ 
    cat
} <<'EOF'
$HOME
EOF

$HOME
"##,
        r##""##,
    );
}

#[test]
fn inline_quote_delim() {
    check(
        "inline_quote_delim",
        r##"f() { cat <<"E'x"
a
E'x
}
declare -f f; f
"##,
        0,
        r##"f () 
{ 
    cat <<'E'\''x'
a
E'x

}
a
"##,
        r##""##,
    );
}

#[test]
fn background() {
    check(
        "background",
        r##"f() { cat <<A &
a
A
wait; }
declare -f f; f
"##,
        0,
        r##"f () 
{ 
    cat <<A &
a
A
  wait
}
a
"##,
        r##""##,
    );
}

#[test]
fn background_last() {
    check(
        "background_last",
        r##"f() { cat <<A &
a
A
}
declare -f f; f; wait
"##,
        0,
        r##"f () 
{ 
    cat <<A &
a
A
 
}
a
"##,
        r##""##,
    );
}

#[test]
fn background_compound() {
    check(
        "background_compound",
        r##"f() { { cat; } <<A &
a
A
while read x; do echo $x; done <<B &
b
B
wait; }
declare -f f
"##,
        0,
        r##"f () 
{ 
    { 
        cat
    } <<A &
a
A
  while read x;    do
        echo $x;
    done <<B &
b
B
  wait
}
"##,
        r##""##,
    );
}
