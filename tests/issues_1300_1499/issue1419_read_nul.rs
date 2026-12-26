//! Issue rubash#1419: bare read keeps embedded NUL bytes (GNU strips them).
//!
//! GNU read.def treats input as C string; NULs are stripped.
//!
//! Fix: src/executor/read_builtin.rs strips NULs from input line
//! (except when delimiter is NUL, where NUL terminates).

use std::process::Command;

fn rubash(script: &str) -> (String, String, Option<i32>) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

#[test]
fn read_strips_nul_bytes() {
    // Use printf to generate NUL via shell
    let (stdout, _, code) = rubash(r#"printf 'a\0b\n' | { read -r v; echo "len=${#v}"; }"#);
    assert_eq!(code, Some(0));
    assert!(stdout.contains("len=2"));
}

#[test]
fn raw_nul_records_on_a_shared_file_cross_chunk_boundaries() {
    // read.def:834,940,949: consume the delimiter, leave the next
    // record for the other descriptor, and assign an unterminated tail.
    let dir = std::env::temp_dir().join(format!("rubash-nul-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    for len in [0, 8191, 8192, 8193, 16384] {
        let mut input = vec![b'x'; len];
        input.extend_from_slice(b"\0\0next\0tail");
        std::fs::write(dir.join("records"), input).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
            .current_dir(&dir)
            .arg("-c")
            .arg(
                r#"exec 7< records
exec 8<&7
for fd in 7 8 7 8 7; do
    IFS= read -r -d '' -u "$fd" rec
    printf '%s<%s>\n' "$?" "$rec"
done"#,
            )
            .output()
            .unwrap();
        assert!(output.status.success());
        assert!(output.stderr.is_empty(), "{:?}", output.stderr);
        let expected = format!("0<{}>\n0<>\n0<next>\n1<tail>\n1<>\n", "x".repeat(len));
        assert_eq!(output.stdout, expected.as_bytes(), "record length {len}");
    }
    std::fs::remove_file(dir.join("records")).unwrap();
    std::fs::remove_dir(dir).unwrap();
}
