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

fn assert_listing(locale: &str, script: &str, expected: &str) {
    let output = crate::rubash_command()
        .env("LC_ALL", locale)
        .args(["-c", script])
        .output()
        .expect("run declaration listing");
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    assert_eq!(output.stdout, expected.as_bytes(), "{locale}");
}

/// Bash 5.3.20, setattr.def:528 and strtrans.c:270,328. U+0378 is
/// well-formed UTF-8 but fails iswprint. A newline forces the second
/// value through ansic_quote regardless of the initial quoting decision.
#[test]
fn declare_unassigned_utf8_uses_octal_bytes() {
    let script = r"x=$'\315\270'
y=$'\316\261\315\271\n'
z=$'\364\217\277\277'
declare -p x y
typeset -p z";
    for (locale, alpha) in [("C.utf8", "α"), ("C", r"\316\261")] {
        let expected = format!(
            r"declare -- x=$'\315\270'
declare -- y=$'{alpha}\315\271\n'
declare -- z=$'\364\217\277\277'
"
        );
        assert_listing(locale, script, &expected);
    }
}

#[test]
fn declare_unassigned_array_keys_and_values() {
    assert_listing(
        "C.utf8",
        r"a=($'\315\270' $'\315\271')
declare -A m=([$'\315\270']=$'\355\237\277')
declare -p a m",
        r"declare -a a=([0]=$'\315\270' [1]=$'\315\271')
declare -A m=([$'\315\270']=$'\355\237\277' )
",
    );
}

#[test]
fn declare_octal_private_use_character_stays_literal() {
    // U+E123 is printable data, even though the internal pattern byte
    // for '#' has the same code point. An invalid byte forces ANSI-C quoting.
    assert_listing(
        "C.utf8",
        r"x=$'\356\204\243'; y=$'\356\204\243\377'; declare -p x y",
        "declare -- x=\"\u{e123}\"\ndeclare -- y=$'\u{e123}\\377'\n",
    );
}
