//! rubash#4688: indirect pattern substitution with a positional or special
//! holder (`${!1//pat/repl}`, `${!#//pat/repl}`, `${!?/pat/repl}`) must expand
//! `pat` and `repl` exactly once rather than re-formatting
//! `{target}{rep}{expanded_pat}/{expanded_repl}` back into
//! `expand_braced_replacement_parameter`. Double expansion stripped backslashes
//! before quotes (`\'` -> `'`) and then rejected the literal quote on the second
//! pass with `unexpected EOF while looking for matching `''`, breaking
//! bash-completion's `_comp_cmd_umount__linux_fstab_unescape`
//! (`eval "$1='${!1//\'/\\047}'"`).

use std::process::{Command, Output};

fn run_script(script: &str) -> Output {
    Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", script])
        .output()
        .expect("rubash binary runs")
}

#[test]
fn umount_fstab_unescape_eval_with_escaped_quote_pattern() {
    let script = r#"
_comp_cmd_umount__linux_fstab_unescape() {
    eval "$1='${!1//\'/\\047}'"
    eval "$1='${!1/%\\/\\\\}'"
    eval "$1=$'${!1}'"
}
var=one\'two\\040three\\
_comp_cmd_umount__linux_fstab_unescape var
printf '<%s>\n' "$var"

x="/mnt/nice\040test\055path"
_comp_cmd_umount__linux_fstab_unescape x
printf '<%s>\n' "$x"

f() {
    eval "$1='${!1//\'/\\047}'"
}
y="a'b'c"
f y
printf '<%s>\n' "$y"
"#;
    let out = run_script(script);
    assert!(
        out.status.success(),
        "status={:?} stdout={:?} stderr={:?}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "<one'two three\\>\n</mnt/nice test-path>\n<a\\047b\\047c>\n"
    );
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
}

#[test]
fn indirect_positional_and_special_patsub_quotes_slashes_and_single_expand() {
    let script = r#"
x="a'b"; set -- x; printf 'sq=<%s>\n' "${!1//\'/X}"
x='a"b'; set -- x; printf 'dq=<%s>\n' "${!1//\"/X}"
x='a/b/c'; set -- x; printf 'sl=<%s>\n' "${!1//\//-}"
x='a/b/c'; p='/'; set -- x; printf 'vsl=<%s>\n' "${!1//$p/-}"
x='abc'; set -- x; printf 'amp=<%s>\n' "${!1//b/\&}"

# Single-expansion pins for both pattern and replacement.
x='a'; k=0; set -- x; out="${!1//a/$((++k))}"; printf 'repl_once=<%s:%s>\n' "$out" "$k"
x='1'; k=0; set -- x; out="${!1//$((++k))/Z}"; printf 'pat_once=<%s:%s>\n' "$out" "$k"

# Array-element, positional, and `$#` indirect targets.
arr=("a'1" "b'2"); set -- 'arr[1]'; printf 'arr_elem=<%s>\n' "${!1//\'/X}"
set -- 2 "a'b"; printf 'pos_tgt=<%s>\n' "${!1//\'/X}"
set -- "a'b"; printf 'hash_tgt=<%s>\n' "${!#//\'/X}"

# Unset indirect target remains silent (pattern/replacement not expanded).
unset UNSET_VAR; k=0; set -- UNSET_VAR; out="${!1//a/$((++k))}"; printf 'unset=<%s:%s>\n' "$out" "$k"
"#;
    let out = run_script(script);
    assert!(
        out.status.success(),
        "status={:?} stdout={:?} stderr={:?}",
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        concat!(
            "sq=<aXb>\n",
            "dq=<aXb>\n",
            "sl=<a-b-c>\n",
            "vsl=<a-b-c>\n",
            "amp=<a&c>\n",
            "repl_once=<1:1>\n",
            "pat_once=<Z:1>\n",
            "arr_elem=<bX2>\n",
            "pos_tgt=<aXb>\n",
            "hash_tgt=<aXb>\n",
            "unset=<:0>\n",
        )
    );
    assert_eq!(String::from_utf8_lossy(&out.stderr), "");
}

#[test]
fn genuine_unclosed_quote_in_indirect_patsub_still_errors() {
    let out = run_script(r#"x="a'b"; set -- x; printf '<%s>\n' "${!1//'/X}""#);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "");
    assert!(
        String::from_utf8_lossy(&out.stderr)
            .contains("unexpected EOF while looking for matching `''"),
        "stderr={:?}",
        String::from_utf8_lossy(&out.stderr)
    );
}
