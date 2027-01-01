//! GNU Bash 5.3.20 builtins/common.c:949 builtin_bind_variable dispatches
//! scalar names to variables.c:3225 bind_variable and explicit elements to
//! arrayfunc.c:334 assign_array_element. Only the former skips younger locals.

use std::process::Command;

fn check(script: &str, expected: &[u8]) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", script])
        .output()
        .expect("run rubash");
    assert_eq!(output.status.code(), Some(0), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    assert_eq!(output.stdout, expected, "{output:?}");
}

#[test]
fn caller_nameref_skips_callee_local() {
    check(
        r#"use() { local x=near; printf -v ref %s write; echo "$x/$ref"; }
wrap() { local -n ref=x; use; echo "$ref"; }
x=far; wrap"#,
        b"near/near\nwrite\n",
    );
}

#[test]
fn redirected_bind_updates_caller_local_only() {
    check(
        r#"use() { local x=near; printf -vref %s write 2>&1; echo "$x/$ref"; }
wrap() { local x=middle; local -n ref=x; use; echo "$ref"; }
x=far; wrap; echo "$x""#,
        b"near/near\nwrite\nfar\n",
    );
}

#[test]
fn chain_follows_each_defining_frame() {
    check(
        r#"use() { local x=near; local -n ref=link; printf -v ref %s write; echo "$x/$ref"; }
wrap() { local -n link=x; use; echo "$link"; }
x=far; wrap"#,
        b"near/near\nwrite\n",
    );
}

#[test]
fn shadowed_link_still_resolves_in_caller() {
    check(
        r#"use() { local x=near link=shadow; printf -v ref %s write; echo "$x/$ref/$link"; }
wrap() { local -n link=x; local -n ref=link; use; echo "$ref"; }
x=far; wrap"#,
        b"near/shadow/shadow\nwrite\n",
    );
}

#[test]
fn integer_target_evaluates_expression_in_callee() {
    check(
        r#"use() { local x=2; printf -v ref %s x+3; echo "$x/$ref"; }
wrap() { local -n ref=x; use; echo "$ref"; }
declare -i x=7; wrap"#,
        b"2/2\n5\n",
    );
}

#[test]
fn scalar_bind_preserves_outer_array_tail() {
    check(
        r#"use() { local x=near; printf -v ref %s write; echo "$x/$ref"; }
wrap() { local -n ref=x; use; echo "$ref"; }
x=(far tail); wrap; echo "${x[*]}""#,
        b"near/near\nwrite\nwrite tail\n",
    );
}

#[test]
fn explicit_index_binds_visible_array() {
    check(
        r#"use() { local -a x=(a near); local i=1; printf -v 'ref[i]' %s write; echo "${x[1]}/${ref[1]}"; }
wrap() { local -n ref=x; use; echo "${ref[1]}"; }
x=(a far); wrap"#,
        b"write/write\nfar\n",
    );
}

#[test]
fn explicit_key_binds_visible_associative_array() {
    check(
        r#"use() { local -A x=([k]=near); printf -v 'ref[k]' %s write; echo "${x[k]}/${ref[k]}"; }
wrap() { local -n ref=x; use; echo "${ref[k]}"; }
declare -A x=([k]=far); wrap"#,
        b"write/write\nfar\n",
    );
}

#[test]
fn readonly_element_reports_original_base() {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args([
            "-c",
            "declare -ar x=(ok); declare -n ref=x; printf -v 'ref[0]' %s write",
            "c126",
        ])
        .output()
        .expect("run rubash");
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    assert!(output.stdout.is_empty(), "{output:?}");
    assert_eq!(output.stderr, b"c126: line 1: ref: readonly variable\n");
}
