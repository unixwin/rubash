//! Regression tests for rubash#4654:
//! `mask_quoted_pattern_spans` sliced `Vec<char>` using the UTF-8 byte offset
//! returned by `matching_parameter_brace`, panicking (or over-consuming chars)
//! whenever a nested `${...}` inside a parameter pattern contained multi-byte
//! UTF-8 characters.

use std::process::Command;

fn run_rubash(script: &str) -> (i32, String, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .env_remove("BASH_ENV")
        .env_remove("ENV")
        .arg("-c")
        .arg(script)
        .output()
        .expect("spawn rubash");
    (
        output.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[test]
fn issue4654_unquoted_nested_brace_utf8_does_not_panic() {
    let (code, stdout, stderr) = run_rubash(r#"v=abc; echo "[${v%${u:-éé}}]"; echo after"#);
    assert_eq!(code, 0, "stderr={stderr:?}");
    assert_eq!(stdout, "[abc]\nafter\n");
    assert!(stderr.is_empty(), "stderr={stderr:?}");
}

#[test]
fn issue4654_unquoted_nested_brace_utf8_strips_matching_suffix_and_trailing_literal() {
    let (code, stdout, stderr) = run_rubash(
        r#"
v='fooéébar'
echo "[${v%${u:-éé}bar}]"
w='hello中文世界!'
echo "[${w%${u:-中文世界}!}]"
z='a😀b'
echo "[${z#${u:-a😀}}]"
"#,
    );
    assert_eq!(code, 0, "stderr={stderr:?}");
    assert_eq!(stdout, "[foo]\n[hello]\n[b]\n");
    assert!(stderr.is_empty(), "stderr={stderr:?}");
}

#[test]
fn issue4654_double_quoted_nested_brace_utf8_does_not_panic() {
    let (code, stdout, stderr) = run_rubash(
        r#"
v='abcéé'
echo "[${v%"${u:-éé}"}]"
v2='abcéé*'
echo "[${v2%"${u:-éé}"*}]"
v3='abc中文*'
echo "[${v3%"${u:-中文}*"}]"
echo after
"#,
    );
    assert_eq!(code, 0, "stderr={stderr:?}");
    assert_eq!(stdout, "[abc]\n[abc]\n[abc]\nafter\n");
    assert!(stderr.is_empty(), "stderr={stderr:?}");
}

#[test]
fn issue4654_patsub_nested_brace_utf8_does_not_panic() {
    let (code, stdout, stderr) = run_rubash(
        r#"
v='xééy'
echo "[${v/${u:-éé}/Z}]"
echo "[${v/"${u:-éé}"/W}]"
"#,
    );
    assert_eq!(code, 0, "stderr={stderr:?}");
    assert_eq!(stdout, "[xZy]\n[xWy]\n");
    assert!(stderr.is_empty(), "stderr={stderr:?}");
}
