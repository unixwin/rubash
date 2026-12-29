// Minimal GNU Bash 5.3.20 probes for the remaining modernish cases.
use std::process::Command;

fn check(script: &str, expected: &str) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", script])
        .env_remove("BASH_ENV")
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    assert_eq!(String::from_utf8_lossy(&output.stdout), expected);
}

#[test]
fn pattern_keeps_dc2_distinct_from_escaped_dollars() {
    check(
        r#"
p=$'\022'
x='$'
printf '%s:%s\n' "${x//$p/X}" "${p//$p/X}"
x='$'$'\022'
printf '%s\n' "${x//\$$p/ok}"
"#,
        "$:X\nok\n",
    );
}

#[test]
fn quoted_alternate_consumes_only_source_brace_escapes() {
    check(
        r#"
unset v
data='\}'
v="${v-ab\}cd\}ef\x$data}"
printf '%s\n' "$v"
"#,
        "ab}cd}ef\\x\\}\n",
    );
}

#[test]
fn null_ifs_keeps_prefix_at_names_separate() {
    check(
        r#"
IFS=
pfx_a=1 pfx_b=2
set -- ${!pfx_@}
printf '%s:%s:%s\n' "$#" "$1" "$2"
unset -v ${!pfx_@}
set -- ${!pfx_@}
echo "$#"
"#,
        "2:pfx_a:pfx_b\n0\n",
    );
}

#[cfg(unix)]
#[test]
fn heredoc_strips_only_logical_line_initial_tabs() {
    check(
        "v=$(cat <<-END\n\ta\\\n\tb\n\tc\\\n\tEND\n\tEND\n)\nprintf '%s\\n' \"$v\"",
        "a\tb\nc\tEND\n",
    );
}

#[cfg(unix)]
#[test]
fn compound_pipeline_does_not_repeat_alias_expansion() {
    check(
        r#"
shopt -s expand_aliases
alias let='let --'
( v=0; while let "(v+=1)<3"; do :; done; echo "$v" ) | cat
"#,
        "3\n",
    );
}

#[cfg(unix)]
#[test]
fn function_writer_inherits_field_splitting_state() {
    check(
        r#"
data='x y'
writer() { printf '<%s>\n' "$@"; }
reader() { cat; }
IFS=
writer $data | reader
unset IFS
writer $data | reader
"#,
        "<x y>\n<x>\n<y>\n",
    );
}
