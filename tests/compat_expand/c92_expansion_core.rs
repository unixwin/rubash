//! C92, GNU Bash devel fbf370326d. Keep the other expansion rules at 5.3.20.
use std::process::Command;

fn check(script: &str, stdout: &str) {
    let result = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["--noprofile", "--norc", "-c", script, "p"])
        .env_clear()
        .env("LC_ALL", "C")
        .env("PATH", "/usr/bin:/bin")
        .env("TERM", "dumb")
        .env("TZ", "UTC")
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(0), "{result:?}");
    assert!(result.stderr.is_empty(), "{result:?}");
    assert_eq!(result.stdout, stdout.as_bytes(), "{script}");
}

#[test]
fn bare_pair_list_obeys_kvpair_split() {
    check("shopt -q kvpair_split", "");
    check(
        r#"declare -A a; v='k v'; a=($v); echo "${!a[@]}=${a[k]}"
shopt -u kvpair_split 2>/dev/null; a=($v); echo "${!a[@]}=${a[k]}""#,
        "k=v\nk v=\n",
    );
    check(
        r#"declare -A a; IFS=:; v='a:one:b:two:last'
shopt -u kvpair_split; shopt -s nullglob; shopt -p kvpair_split
shopt -s kvpair_split; a=($v); echo "${a[a]}|${a[b]}|${a[last]-missing}"
a=([key]=$v); echo "${a[key]}"
a=("$v" literal); echo "${a[$v]}""#,
        "shopt -u kvpair_split\none|two|\na:one:b:two:last\nliteral\n",
    );
}

#[test]
fn derived_at_values_join_with_spaces_in_scalar_assignments() {
    check(
        r#"set -- aa bb; IFS=:; x=${@#?}; y="${@:1}"; z=${@@U}; echo "$x|$y|$z""#,
        "a b|aa bb|AA BB\n",
    );
    check(
        r#"set -- aa bb; IFS=:; x=${*#?}; y="${*:1}"; z=${*@U}; echo "$x|$y|$z""#,
        "a:b|aa:bb|AA:BB\n",
    );
}

#[test]
fn unquoted_lists_split_at_a_trailing_nonblank_separator() {
    check(r#"set -- b+ c; IFS=+; printf "<%s>" $* $@"#, "<b><c><b><c>");
    check(
        r#"v=(a+ b); IFS=+; printf '<%s>' ${v[@]} ${v[*]}"#,
        "<a><b><a><b>",
    );
    check(
        r#"set -- a:: b: c; IFS=:; printf '<%s>' $@ "$@" "$*""#,
        "<a><><b><c><a::><b:><c><a:::b::c>",
    );
}

#[test]
fn quoted_default_respects_parameter_name_boundaries_until_compat_53() {
    check(
        r#"x=A; xy=B; echo "${u:-"$x"y}"; BASH_COMPAT=53; echo "${u:-"$x"y}""#,
        "Ay\nB\n",
    );
    check(
        r#"x=A; xy=B; BASH_COMPAT=5.3; echo "${u:-"$x"y}"
unset BASH_COMPAT; echo "pre${u:-"$x"y}post" "${u:-$x"y"}" "${u:-"$xy"}""#,
        "B\npreAypost Ay B\n",
    );
}
