use std::process::{Command, Stdio};
use std::time::Duration;

#[test]
fn issue2245_general_substitution_isolates_nested_writes() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/issue2245-isolation.sh"
        ))
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("LC_ALL", "C")
        .env("_", "seed")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let result = crate::common::wait_bounded(&mut child, Duration::from_secs(10));
    assert!(!result.timed_out);
    assert_eq!(result.code, Some(0));
    assert_eq!(result.stderr, b"");
    // GNU Bash 5.3.20, subst.c:7143 command_substitute.
    assert_eq!(
        result.stdout,
        br#"child changed new unset value locked 7 inner grandchild
replaced
alias demo='echo new'
declare -x v="child"
parent three old present unset unset unset one two
original
alias demo='echo old'
declare -- v="parent"
state-ok
fd-ok
inner 3 local 2
parent 2
"#
    );
}
