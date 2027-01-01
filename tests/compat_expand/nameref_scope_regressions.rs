//! GNU bash 5.3.20 variables.c:3225 bind_variable starts a write at the
//! local nameref's frame. Reads still start in the calling context.

use std::process::Command;

fn check(script: &str, expected: &str) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", script])
        .output()
        .expect("run rubash");
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    assert_eq!(output.stdout, expected.as_bytes(), "{output:?}");
}

#[test]
fn f06_caller_nameref_append_skips_callee_local() {
    check(
        r#"use() { local x=near; ref+=!; echo "$x/$ref"; }
wrap() { local -n ref=x; use; echo "$ref"; }
x=far; wrap"#,
        "near/near\nfar!\n",
    );
}

#[test]
fn f65_caller_nameref_assignment_skips_callee_local() {
    check(
        r#"use() { local x=near; ref=write; echo "$x/$ref"; }
wrap() { local -n ref=x; use; echo "$ref"; }
x=far; wrap"#,
        "near/near\nwrite\n",
    );
}

#[test]
fn caller_local_receives_append_but_rhs_reads_callee() {
    check(
        r#"use() { local x=near; ref+="$x"; echo "$x/$ref"; }
wrap() { local x=middle; local -n ref=x; use; echo "$ref"; }
x=far; wrap; echo "$x""#,
        "near/near\nmiddlenear\nfar\n",
    );
}

#[test]
fn nameref_chain_follows_each_defining_frame() {
    check(
        r#"use() { local x=near; local -n ref=link; ref+=!; echo "$x/$ref"; }
wrap() { local -n link=x; use; echo "$link"; }
x=far; wrap"#,
        "near/near\nfar!\n",
    );
}

#[test]
fn integer_append_uses_outer_attributes_and_inner_expression() {
    check(
        r#"use() { local x=2; ref+=x; echo "$x/$ref"; }
wrap() { local -n ref=x; use; echo "$ref"; }
declare -i x=7; wrap"#,
        "2/2\n9\n",
    );
}
