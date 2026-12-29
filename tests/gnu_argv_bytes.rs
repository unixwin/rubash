#![cfg(unix)]
use std::process::Command;

fn check_external_bytes(script: &str, expected: &[u8]) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .env_remove("BASH_ENV")
        .args(["-c", script])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(output.stderr.is_empty(), "{output:?}");
    assert_eq!(output.stdout, expected);
}

#[test]
fn external_argv_keeps_invalid_bytes_distinct_from_valid_utf8() {
    check_external_bytes(
        r#"/usr/bin/printf '%s|' $'\x{de}' $'\xc3\x9e' ''"#,
        b"\xde|\xc3\x9e||",
    );
}

#[test]
fn array_elements_reach_external_argv_as_bytes() {
    check_external_bytes(
        r#"a=($'\200' $'a\377b'); /usr/bin/printf '%s|' "${a[@]}""#,
        b"\x80|a\xffb|",
    );
}
