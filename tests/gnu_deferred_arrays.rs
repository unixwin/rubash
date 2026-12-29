use std::process::Command;

fn check_declaration(script: &str, expected: &str) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .env_remove("BASH_ENV")
        .args(["-c", script])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    assert_eq!(String::from_utf8_lossy(&output.stdout), expected);
}

#[test]
fn quoted_compound_preserves_empty_and_multifield_elements() {
    check_declaration(
        r#"d=([1]="" [3]="two words" [9]="*")
           declare -a f='("${d[@]}")'
           declare -p f"#,
        "declare -a f=([0]=\"\" [1]=\"two words\" [2]=\"*\")\n",
    );
}

#[test]
fn deferred_list_preserves_affixes_and_explicit_index_rhs() {
    check_declaration(
        r#"d=(one two)
           v="a b"
           declare -a f='(pre"${d[@]}"post [5]=$v)'
           declare -p f"#,
        "declare -a f=([0]=\"preone\" [1]=\"twopost\" [5]=\"a b\")\n",
    );
}
