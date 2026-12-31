//! Selected Bash 5.4-devel observations from the T73 ledger.

fn check(script: &str, restricted: bool, stdout: &[u8], stderr: &[u8], status: i32) {
    let mut cmd = crate::rubash_command();
    cmd.env_remove("BASH_ENV")
        .env_remove("BASHOPTS")
        .env_remove("SHELLOPTS")
        .env_remove("BASH_COMPAT")
        .env("LC_ALL", "C")
        .args(["--noprofile", "--norc"]);
    if restricted {
        cmd.arg("-r");
    }
    let output = cmd.args(["-c", script, "p"]).output().expect("run rubash");
    assert_eq!(output.stdout, stdout, "{script}");
    assert_eq!(output.stderr, stderr, "{script}");
    assert_eq!(output.status.code(), Some(status), "{script}");
}

#[test]
fn quoted_compat42_replacement_preserves_backslash_before_ampersand() {
    check(
        r#"BASH_COMPAT=42; s="<"; echo "${s//</\&lt;}""#,
        false,
        b"\\&lt;\n",
        b"",
        0,
    );
}

#[test]
fn quoted_compat42_list_replacements_keep_the_escape_per_element() {
    check(
        r#"BASH_COMPAT=42; s=(x y); set -- x y
t=("${s[@]/x/\&}" "${@/x/\&}"); echo "${s[@]/x/\&}" "${@/x/\&}" "${t[@]}""#,
        false,
        b"\\& y \\& y \\& y \\& y\n",
        b"",
        0,
    );
}

#[test]
fn replacement_quoting_does_not_change_unquoted_or_modern_expansions() {
    check(
        r#"s=x; BASH_COMPAT=42; echo ${s/x/\&} "${s/x/&}"; BASH_COMPAT=43; echo "${s/x/\&}""#,
        false,
        b"& x\n&\n",
        b"",
        0,
    );
}

#[test]
fn hyphen_before_a_posix_class_is_literal() {
    check("[[ - == [a-[:digit:]] ]]", false, b"", b"", 0);
    check(
        r#"[[ a == [a-[:digit:]] && 2 == [a-[:digit:]] && q != [a-[:digit:]] ]] &&
           [[ - == [\a-[:digit:]] && - != [!a-[:digit:]] && q == [!a-[:digit:]] ]]"#,
        false,
        b"",
        b"",
        0,
    );
}

#[test]
fn bracket_ranges_still_accept_literal_and_escaped_endpoints() {
    check(
        r#"[[ c == [a-z] && c == [\a-\z] && - != [a-z] && - == [[:digit:]-a] ]]"#,
        false,
        b"",
        b"",
        0,
    );
}
