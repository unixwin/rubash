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
fn declare_local_unset_nameref_conversion_warns_and_clears_the_attribute() {
    for (builtin, flag) in [("local", "A"), ("declare", "A"), ("typeset", "a")] {
        let script = format!(
            "f(){{ local -n a; {builtin} -{flag} a; echo $?; declare -p a; declare -n; }}; f"
        );
        let output = crate::rubash_command()
            .args(["-c", &script, "case.sh"])
            .output()
            .expect("run local nameref conversion");
        assert!(output.status.success());
        assert_eq!(output.stdout, format!("0\ndeclare -{flag} a\n").as_bytes());
        assert_eq!(
            output.stderr,
            b"case.sh: line 1: warning: a: removing nameref attribute\n"
        );
    }
}

#[test]
fn declare_pn_lists_only_converted_local_assocs_and_live_namerefs() {
    // C163 requires -pn to retain the converted binding in the listing
    // even though devel fbf370326d filters it out after clearing -n.
    let script = r#"inner(){ local -A a; declare -pn; }
f(){
    local -n a
    local -A a
    local -A other
    declare -pn
    local -n r=t
    inner
    declare -np
    unset a
    local -A a
    declare -pn
}
f
declare -pn"#;
    let output = crate::rubash_command()
        .args(["-c", script, "case.sh"])
        .output()
        .expect("run filtered declaration listing");
    assert!(output.status.success());
    assert_eq!(
        output.stdout,
        b"declare -A a\ndeclare -n r=\"t\"\ndeclare -A a\ndeclare -n r=\"t\"\ndeclare -n r=\"t\"\n"
    );
    assert_eq!(
        output.stderr,
        b"case.sh: line 4: warning: a: removing nameref attribute\n"
    );
}

#[test]
fn declare_global_and_resolved_nameref_conversions_stay_silent() {
    let script = r#"declare -n a; declare -A a; declare -p a; declare -pn
f(){
    declare -gn g; declare -gA g; declare -p g
    local -n r=t; local -A r; declare -p r t
}
f"#;
    let output = crate::rubash_command()
        .args(["-c", script])
        .output()
        .expect("run global and resolved nameref controls");
    assert!(output.status.success());
    assert_eq!(
        output.stdout,
        b"declare -A a\ndeclare -A g\ndeclare -n r=\"t\"\ndeclare -A t\n"
    );
    assert!(output.stderr.is_empty());
}
