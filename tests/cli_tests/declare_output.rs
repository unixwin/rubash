#[test]
fn plain_declare_lists_name_value_pairs() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg("declare")
        .output()
        .expect("run plain declare probe");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success());
    assert!(stdout.contains("BASH_ALIASES=()"));
    assert!(stdout.contains("BASH="));
    assert!(!stdout.contains("declare -A BASH_ALIASES"));
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn declare_double_dash_output_is_reparseable() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r###"declare -- s=x; out=$(declare -p s); unset s; eval "$out"; declare -p s; printf '<%s>\n' "$s""###)
        .output()
        .expect("run declare double-dash reparse probe");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "declare -- s=\"x\"\n<x>\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn read_array_preserves_assignment_fields_from_declare_output() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r###"printf '%s\n' 'declare -x NAME="value with spaces"' | while read -a words; do printf '<%s><%s><%s>\n' "${words[0]}" "${words[1]}" "${words[2]%%=*}"; done"###)
        .output()
        .expect("run read array assignment field probe");

    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "<declare><-x><NAME>\n"
    );
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

#[test]
fn declare_print_multiline_assoc_values_as_single_read_record() {
    let output = crate::rubash_command()
        .arg("-c")
        .arg(r###"declare -A h; h[k]="before
declare -ir p=1
after"; typeset -p h | while read -a words; do var_name=${words[2]%%=*}; [[ $var_name == p ]] && echo BAD:p; [[ $var_name == h ]] && echo OK:h; done"###)
        .output()
        .expect("run multiline declare read record probe");

    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), "OK:h\n");
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
}

fn check_tempenv_declaration(script: &str, expected: &str) {
    let output = crate::rubash_command()
        .env_remove("x")
        .env_remove("y")
        .env_remove("a")
        .env_remove("other")
        .arg("-c")
        .arg(script)
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stderr), "");
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(String::from_utf8(output.stdout).unwrap(), expected);
}

// Bash devel fbf370326d, builtins/declare.def:657-703 and tests/varenv23.sub.
// The prefix supplies the reference's target even when x has no caller cell.
#[test]
fn local_nameref_from_tempenv_is_visible_and_writes_through() {
    check_tempenv_declaration(
        r#"f() {
            x=y local -n x
            local -p x
            declare -p x
            echo "<$x>"
            y=V
            echo "$x"
            x=W
        }
        f
        echo "${x-unset}:$y""#,
        "declare -nx x=\"y\"\ndeclare -nx x=\"y\"\n<>\nV\nunset:W\n",
    );
}

#[test]
fn local_nameref_from_tempenv_shadows_and_restores_outer_binding() {
    // An unrelated new prefix triggers list snapshots even when x exists.
    check_tempenv_declaration(
        r#"x=old
        y=V
        f() {
            other=temp x=y local -n x
            local -p x
            echo "$x:${other-unset}"
        }
        f
        declare -p x"#,
        "declare -nx x=\"y\"\nV:unset\ndeclare -- x=\"old\"\n",
    );
}

#[test]
fn local_nameref_from_tempenv_preserves_sibling_attributes() {
    check_tempenv_declaration(
        r#"y=V
        b=B
        f() {
            x=y local -n x a=b
            local -p x a
            echo "$x:$a"
        }
        f"#,
        "declare -nx x=\"y\"\ndeclare -n a=\"b\"\nV:B\n",
    );
}

#[test]
fn local_nameref_from_tempenv_respects_explicit_export_removal() {
    check_tempenv_declaration(
        r#"f() { x=y local -n +x x; local -p x; }; f"#,
        "declare -n x=\"y\"\n",
    );
}
