use std::process::Command;

#[test]
fn command_quotes_are_removed_before_index_evaluation() {
    let result = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .env_remove("BASH_ENV")
        .args([
            "-c",
            r#"
            for opt in -s -u; do
                shopt "$opt" array_expand_once
                a=()
                (( a[\"\"]=20 ))
                (( a[\"2+1\"]=30 ))
                declare -p a
                (( a[\" \"]=21 ))
                declare -p a
                (( a[\" \"]+=2 ))
                (( a[\" \"]++ ))
                declare -p a
            done
        "#,
        ])
        .output()
        .unwrap();
    assert!(result.status.success());
    assert_eq!(String::from_utf8_lossy(&result.stderr), "");
    assert_eq!(
        String::from_utf8_lossy(&result.stdout),
        "declare -a a=([0]=\"20\" [3]=\"30\")\ndeclare -a a=([0]=\"21\" [3]=\"30\")\ndeclare -a a=([0]=\"24\" [3]=\"30\")\n".repeat(2)
    );
}

#[test]
fn invalid_index_is_reported_before_readonly() {
    let result = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .env_remove("BASH_ENV")
        .args(["-c", "declare -r c[100]\nc[-2]=4\nc[0]=4"])
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&result.stderr);
    assert!(err.contains("c[-2]: bad array subscript"), "{err}");
    assert!(err.ends_with("c: readonly variable\n"), "{err}");
}

#[test]
fn array_assignment_expands_to_the_transformed_element() {
    let out = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .env_remove("BASH_ENV")
        .args([
            "-c",
            r#"
            declare -ai a
            echo ${a[42]=4+3}
            declare -Au A
            echo ${A[$(echo Darwin)]=foo}
            printf '<%s>\n' "${A[second]:=foo bar}"
        "#,
        ])
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout), "7\nFOO\n<FOO BAR>\n");
}

#[test]
fn conditional_variable_test_dequotes_array_keys() {
    let out = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .env_remove("BASH_ENV")
        .args([
            "-c",
            r#"
            declare -A a
            for k in 'a]' 'a[' 'a*' 'a?' '7<(4+2)'; do
                a[$k]=1
                [[ -v a["$k"] ]] || exit 1
                [[ ! -v a["$k-missing"] ]] || exit 2
            done
        "#,
        ])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
}
