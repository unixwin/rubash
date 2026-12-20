use std::process::Command;

fn run_script(script: &str) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .output()
        .expect("run rubash")
}

#[test]
fn issue4880_indirect_positional_transform_in_assignment_rhs() {
    let out = run_script(
        r#"
set -- "a b" c
ref='@'
x="${!ref@U}"; printf '<%s>\n' "$x"
x="${!ref@Q}"; printf '<%s>\n' "$x"
x=${!ref@U};   printf '<%s>\n' "$x"
x=${!ref@Q};   printf '<%s>\n' "$x"
IFS=:
x="${!ref@U}"; printf '<%s>\n' "$x"
x="${!ref@Q}"; printf '<%s>\n' "$x"
ref='*'
x="${!ref@U}"; printf '<%s>\n' "$x"
x="${!ref@Q}"; printf '<%s>\n' "$x"
x=${!ref@U};   printf '<%s>\n' "$x"
x=${!ref@Q};   printf '<%s>\n' "$x"
"#,
    );
    assert!(
        out.status.success(),
        "stderr={:?}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        concat!(
            "<A B C>\n",
            "<'a b' 'c'>\n",
            "<A B C>\n",
            "<'a b' 'c'>\n",
            "<A B C>\n",
            "<'a b' 'c'>\n",
            "<A B C>\n",
            "<'a b' 'c'>\n",
            "<A B C>\n",
            "<'a b' 'c'>\n",
        )
    );
}

#[test]
fn issue4880_indirect_array_transform_in_assignment_rhs() {
    let out = run_script(
        r#"
arr=("a b" c)
ref='arr[@]'
x="${!ref@U}"; printf '<%s>\n' "$x"
x="${!ref@Q}"; printf '<%s>\n' "$x"
IFS=:
x="${!ref@U}"; printf '<%s>\n' "$x"
x="${!ref@Q}"; printf '<%s>\n' "$x"
ref='arr[*]'
x="${!ref@U}"; printf '<%s>\n' "$x"
x="${!ref@Q}"; printf '<%s>\n' "$x"
"#,
    );
    assert!(
        out.status.success(),
        "stderr={:?}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        concat!(
            "<A B C>\n",
            "<'a b' 'c'>\n",
            "<A B:C>\n",
            "<'a b':'c'>\n",
            "<A B:C>\n",
            "<'a b':'c'>\n",
        )
    );
}
