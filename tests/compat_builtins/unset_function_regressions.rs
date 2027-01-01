// GNU variables.c:3959 makunbound keeps an unset local invisible until
// return. It still wins over a function in builtins/set.def:827 unset_builtin.
use std::process::Command;

fn assert_unset(script: &str, stdout: &[u8]) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", script])
        .env_remove("BASH_ENV")
        .env_remove("dual")
        .output()
        .expect("run rubash");
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert_eq!(output.stdout, stdout);
    assert!(output.stderr.is_empty(), "{output:?}");
}

#[test]
fn f43_repeated_unset_preserves_function_and_outer_scalar() {
    assert_unset(
        r#"dual() { :; }
f() { local dual=v; unset dual; unset dual; declare -F dual; echo "${dual-missing}"; }
dual=root; f; echo "$dual"; declare -F dual
"#,
        b"dual\nmissing\nroot\ndual\n",
    );
}

#[test]
fn f67_repeated_unset_preserves_function_without_outer_variable() {
    assert_unset(
        r#"dual() { :; }
f() { local dual=v; unset dual; unset dual; declare -F dual; }
f; echo "$?"; declare -F dual
"#,
        b"dual\n0\ndual\n",
    );
}
