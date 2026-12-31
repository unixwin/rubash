//! Regression tests for rubash#5592: `globstar` (`**`) must match after a
//! quoted or backslash-escaped literal prefix (`"my-dir"/**/f`, `my\-dir/**/f`)
//! and in multi-segment / absolute-path `globstar` forms (`"$PWD"/**/s/f`,
//! `"$PWD"/*/**/f`, including dotdir and symlink literal prefixes).

use std::process::Command;

fn rubash(script: &str) -> (String, String, i32) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code().unwrap_or(-1),
    )
}

#[test]
fn globstar_matches_after_quoted_and_escaped_dash_prefix() {
    let script = r#"d=$(mktemp -d)
cd "$d"
mkdir -p my-dir/s
touch my-dir/s/f
shopt -s globstar
echo "my-dir"/**/f
echo my\-dir/**/f
echo "my-dir"/**/s/f
echo my\-dir/**/s/f
rm -rf "$d""#;
    let expected = "my-dir/s/f\nmy-dir/s/f\nmy-dir/s/f\nmy-dir/s/f\n";
    assert_eq!(rubash(script), (expected.to_string(), String::new(), 0));
}

#[test]
fn multi_globstar_resolves_literal_prefix_directly_including_dotdir_and_symlink() {
    let script = r#"d=$(mktemp -d)
cd "$d"
mkdir -p real/s .hidden/s
touch real/s/f .hidden/s/f
shopt -s globstar
echo "$PWD"/**/s/f | sed "s|$d|<D>|g"
echo "$PWD"/*/**/f | sed "s|$d|<D>|g"
echo .hidden/**/s/f
ln -s "$d/real" "$d/link"
echo "$d/link"/**/s/f | sed "s|$d|<D>|g"
echo "$d/link"/*/**/f | sed "s|$d|<D>|g"
rm -rf "$d""#;
    let expected = "<D>/real/s/f\n<D>/real/s/f\n.hidden/s/f\n<D>/link/s/f\n<D>/link/s/f\n";
    assert_eq!(rubash(script), (expected.to_string(), String::new(), 0));
}
