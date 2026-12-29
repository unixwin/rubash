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

#[test]
fn quoted_declaration_has_an_array_when_index_evaluation_fails() {
    // Like array19.sub, use a script stream. GNU -c abandons the
    // entire command string on an arithmetic error.
    use std::io::Write;
    use std::process::Stdio;
    let mut child = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .env_remove("BASH_ENV")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(
            br#"value='[$(echo total 0)]=1'
declare -a var="($value)"
declare -p var
declare -a other=([1+]=x)
declare -p other
"#,
        )
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(output.stdout, b"declare -a var=()\ndeclare -a other\n");
    assert!(String::from_utf8_lossy(&output.stderr).contains("total 0: arithmetic syntax error"));
}

#[test]
fn once_still_expands_raw_assignment_indices() {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .env_remove("BASH_ENV")
        .args([
            "-c",
            r#"shopt -s array_expand_once
declare -a a
k='2+1'
a[$k]=yes
declare -p a
k='1+'
a[$k]=error"#,
        ])
        .output()
        .unwrap();
    assert_eq!(output.stdout, b"declare -a a=([3]=\"yes\")\n");
    assert!(String::from_utf8_lossy(&output.stderr).contains("1+: arithmetic syntax error"));
}

#[test]
fn quoted_list_globs_stay_literal_with_unquoted_affixes() {
    check_declaration(
        r#"shopt -s nullglob
           d=("*" "" "?")
           declare -a f='(pre"${d[@]}"post Cargo.tom?)'
           declare -p f"#,
        "declare -a f=([0]=\"pre*\" [1]=\"\" [2]=\"?post\" [3]=\"Cargo.toml\")\n",
    );
}
