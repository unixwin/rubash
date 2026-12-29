//! rubash#4913: under C.UTF-8, splitting on an E400-escaped multibyte PUA IFS
//! character (such as `$'\uE002'`, `$'\uE001'`, or `$'\uE400'`) treated the
//! 2-char transport escape pair (`LITERAL_CHAR_ESCAPE` + payload) as two
//! separate IFS delimiters, producing spurious empty fields (`<a><><b>` instead
//! of `<a><b>`) and falsely splitting unrelated E400-escaped PUA characters on
//! the shared `U+E400` introducer.

use std::process::Command;

fn run_utf8(script: &str) -> (String, String, Option<i32>) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .env_remove("BASH_ENV")
        .env("LC_ALL", "C.UTF-8")
        .arg("-c")
        .arg(script)
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

#[test]
fn issue4913_e400_escaped_pua_ifs_does_not_emit_extra_empty_fields() {
    let (stdout, stderr, code) = run_utf8(
        r#"
IFS=$'\uE002'; x=$'a\uE002b'; printf '<%s>' $x; echo
IFS=$'\uE002'; x=$'a\uE002\uE002b'; printf '<%s>' $x; echo
IFS=$'\uE001'; x=$'a\uE001b'; printf '<%s>' $x; echo
IFS=$'\uE400'; x=$'a\uE400b'; printf '<%s>' $x; echo
IFS=$'\uE002 '; x=$'a \uE002 b'; printf '<%s>' $x; echo
IFS=$'\uE002'; set -- a b; printf '<%s>' $@; echo
IFS=$'\uE002'; arr=(a b); printf '<%s>' ${arr[@]}; echo
"#,
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(
        stdout,
        "<a><b>\n<a><><b>\n<a><b>\n<a><b>\n<a><><><b>\n<a><b>\n<a><b>\n"
    );
}

#[test]
fn issue4913_e400_escaped_pua_ifs_does_not_split_unrelated_pua_char() {
    let (stdout, stderr, code) = run_utf8(
        r#"
IFS=$'\uE002'
x=$'a\uE001b'
set -- $x
printf 'argc=%d\n' "$#"
test "$1" = $'a\uE001b' && echo eq=yes || echo eq=no
"#,
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stdout, "argc=1\neq=yes\n");
}

#[test]
fn issue4913_whitespace_before_nonwhite_ifs_counts_payload_bytes() {
    let (stdout, stderr, code) = run_utf8(
        r#"
for c in : é $'\uE002' $'\U0001F600'; do
    IFS="$c "
    for x in " ${c}b" "a${c} b" "a  ${c} b"; do
        printf '<%s>' $x
        echo
    done
done
"#,
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(
        stdout,
        concat!(
            "<><b>\n<a><b>\n<a><b>\n",
            "<><b>\n<a><b>\n<a><><b>\n",
            "<><b>\n<a><b>\n<a><><><b>\n",
            "<><b>\n<a><b>\n<a><><><><b>\n"
        )
    );
}
