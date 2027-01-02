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

#[test]
fn declare_integer_unset_nameref_rejects_converted_target() {
    let output = crate::rubash_command()
        .env_remove("x")
        .args(["-c", "declare -n a; declare -i a=x"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(
        crate::cli_normalized_text(&output.stderr),
        "bash: line 1: declare: x: expands to invalid variable name for name reference\n"
    );
}

#[test]
fn declare_integer_unset_nameref_evaluates_once_and_removes_binding() {
    let output = crate::rubash_command()
        .args([
            "-c",
            r#"n=0; x='n+=1'; declare -n a; declare -i a=x && echo ok; echo "$n"; declare -p a"#,
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(output.stdout, b"1\n");
    assert_eq!(
        crate::cli_normalized_text(&output.stderr),
        concat!(
            "bash: line 1: declare: x: expands to invalid variable name for name reference\n",
            "bash: line 1: declare: a: not found\n",
        )
    );
}

#[test]
fn declare_integer_unset_nameref_reports_original_invalid_operand() {
    let output = crate::rubash_command()
        .args(["-c", "declare -n a; declare -i a=7*6"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(
        crate::cli_normalized_text(&output.stderr),
        "bash: line 1: declare: `7*6': not a valid identifier\n"
    );
}

#[test]
fn declare_integer_unset_nameref_keeps_operands_in_order() {
    // Both RHS values evaluate to zero. The second operand recreates a
    // normal integer after the first one's failed nameref bind.
    let output = crate::rubash_command()
        .env_remove("x")
        .args([
            "-c",
            "declare -n a; declare -i a=0 a=x; echo $?; declare -p a",
        ])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, b"1\ndeclare -i a=\"0\"\n");
    assert_eq!(
        crate::cli_normalized_text(&output.stderr),
        "bash: line 1: declare: `0': not a valid identifier\n"
    );
}
