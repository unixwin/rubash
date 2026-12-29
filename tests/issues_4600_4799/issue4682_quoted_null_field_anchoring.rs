//! rubash#4682 & rubash#4891:
//! - Quoted-null field anchoring (`exp4.sub`): a quoted-null (`""`, `''`, `$''`,
//!   or an empty quoted expansion like `"$e"`) immediately adjacent to an unquoted
//!   expansion whose result starts or ends with IFS separators must anchor its own
//!   empty field instead of vanishing.
//! - Real `C.UTF-8` `IFS=$'\uE002'` collision tests (non-vacuous: asserts the
//!   decoded 3-byte UTF-8 U+E002 character in `$IFS`, never the 6-byte ASCII
//!   literal `\uE002` produced under `LC_ALL=C`).
//! - rubash#4891: non-interactive POSIX mode suppresses field splitting on
//!   redirection targets (`''$v`, `""$v`, `$v`, `' '$v` with `v=' '` on an
//!   existing file named `' '`), and unset `IFS` protects quoted default-IFS
//!   whitespace in redirect targets (`' '$e`, `' '$(printf '')`).

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

struct TestTempDir(PathBuf);

impl TestTempDir {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("{prefix}_{}_{}", std::process::id(), id));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create test tempdir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestTempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run_rubash(script: &str) -> (String, Option<i32>) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .env_remove("BASH_ENV")
        .env("LC_ALL", "C")
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        output.status.code(),
    )
}

fn run_rubash_utf8(script: &str) -> (String, Option<i32>) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .env_remove("BASH_ENV")
        .env("LC_ALL", "C.UTF-8")
        .output()
        .expect("run rubash utf8");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        output.status.code(),
    )
}

fn run_rubash_in_dir(dir: &Path, script: &str) -> (String, String, Option<i32>) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .current_dir(dir)
        .env_remove("BASH_ENV")
        .env("LC_ALL", "C")
        .output()
        .expect("run rubash in dir");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

/// All 24 assertions below are verified 1:1 against GNU bash (`bash -c` under
/// `LC_ALL=C`, matching GNU bash 5.2/5.3 `exp4.sub` quoted-null field anchoring).
#[test]
fn issue4682_quoted_null_anchors_empty_field_before_unquoted_expansion() {
    let script = r#"
recho() {
  local s="" a
  for a in "$@"; do s="${s}<${a}>"; done
  printf "%s\n" "$s"
}
f=" val" e="" g=" x  y " h=""
printf "1:%s\n" "$(recho "$e"$f)"
printf "2:%s\n" "$(recho ""$g)"
printf "3:%s\n" "$(recho ''$g)"
printf "4:%s\n" "$(recho "$h"$g)"
printf "5:%s\n" "$(recho ""x)"
printf "6:%s\n" "$(recho "P"$g)"
printf "7:%s\n" "$(recho ""  x)"
printf "8:[%s]\n" "$(echo "$e"$f)"
printf "9:[%s]\n" "$(echo $e$f)"
printf "10:[%s]\n" "$(echo "$e""$f")"
printf "11:%s\n" "$(recho $g"")"
printf "12:%s\n" "$(recho $f"")"
printf "13:%s\n" "$(recho ""$e"")"
printf "14:%s\n" "$(recho "$e""$h"$f)"
printf "15:%s\n" "$(recho a""$f)"
printf "16:%s\n" "$(recho $g"$e")"
printf "17:%s\n" "$(recho ""$g"")"
printf "18:%s\n" "$(recho "$e"$g"$h")"
printf "19:%s\n" "$(recho $''$g)"
printf "20:%s\n" "$(IFS=""; recho "$e"$f)"
printf "21:%s\n" "$(IFS=:; k=":val"; recho "$e"$k)"
printf "22:%s\n" "$(IFS=:; k=":val"; recho ""$k)"
printf "23:"; for x in "$e"$f; do printf "<%s>" "$x"; done; printf "\n"
printf "24:"; for x in ""$g""; do printf "<%s>" "$x"; done; printf "\n"
"#;
    let (stdout, code) = run_rubash(script);
    assert_eq!(code, Some(0));
    assert_eq!(
        stdout,
        concat!(
            "1:<><val>\n",
            "2:<><x><y>\n",
            "3:<><x><y>\n",
            "4:<><x><y>\n",
            "5:<x>\n",
            "6:<P><x><y>\n",
            "7:<><x>\n",
            "8:[ val]\n",
            "9:[val]\n",
            "10:[ val]\n",
            "11:<x><y><>\n",
            "12:<val>\n",
            "13:<>\n",
            "14:<><val>\n",
            "15:<a><val>\n",
            "16:<x><y><>\n",
            "17:<><x><y><>\n",
            "18:<><x><y><>\n",
            "19:<><x><y>\n",
            "20:< val>\n",
            "21:<><val>\n",
            "22:<><val>\n",
            "23:<><val>\n",
            "24:<><x><y><>\n",
        )
    );
}

#[test]
fn issue4682_for_list_preserves_ansi_c_ifs_guard_with_quoted_null() {
    let (stdout, code) =
        run_rubash(r#"v=' z'; for x in ""$'a b'$v; do printf '<%s>\n' "$x"; done"#);
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "<a b>\n<z>\n");
}

#[test]
fn issue4682_ifs_containing_quoted_null_codepoint_does_not_split_anchor() {
    // Runs under real `LC_ALL=C.UTF-8` and asserts that `$'\uE002'` decoded to
    // the 3-byte UTF-8 codepoint U+E002 (EE 80 82), never the 6-byte ASCII
    // literal `\uE002` produced under `LC_ALL=C`.
    let (stdout, code) = run_rubash_utf8(
        r#"
IFS=$'\uE002'
v=b
set -- a""$v
printf 'ifs=<%s>:%d:%s\n' "$IFS" "$#" "$1"
"#,
    );
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "ifs=<\u{E002}>:1:ab\n");
}

#[test]
fn mutable_word_expansion_and_ue002_ifs_preserve_quoted_null_anchors() {
    // Runs under real `LC_ALL=C.UTF-8` so `IFS=$'\uE002'` genuinely carries the
    // 3-byte UTF-8 codepoint U+E002 and exercises the U+E002 IFS collision guard.
    let (out, code) = run_rubash_utf8(
        r#"
e=
f=' a'
set -- "$e"$f$((0))
printf 'arith:%d:' "$#"
printf '<%s>' "$@"
printf '\n'

set -- ""$(printf ' a')
printf 'comsub:%d:' "$#"
printf '<%s>' "$@"
printf '\n'

IFS=$'\uE002'
v=b
set -- a""$v
printf 'ifs_e002=<%s>:%d:<%s>\n' "$IFS" "$#" "$1"

IFS=:
v=b
set -- a""$v
printf 'ifs_colon:%d:<%s>\n' "$#" "$1"
v=:b
set -- a""$v
printf 'ifs_colon_split:%d:' "$#"
printf '<%s>' "$@"
printf '\n'
"#,
    );
    assert_eq!(code, Some(0));
    assert_eq!(
        out,
        "arith:2:<><a0>\ncomsub:2:<><a>\nifs_e002=<\u{E002}>:1:<ab>\nifs_colon:1:<ab>\nifs_colon_split:2:<a><b>\n"
    );
}

#[cfg(unix)]
#[test]
fn issue4891_posix_redirect_target_space_existing_file_preserves_operand() {
    let dir = TestTempDir::new("rubash_4891");
    let (stdout, stderr, code) = run_rubash_in_dir(
        dir.path(),
        r#"
set -o posix
touch ' '

v=' '
echo from_squote > ''$v
printf 'squote_rc=%d:%s\n' "$?" "$(cat ' ')"

echo from_dquote > ""$v
printf 'dquote_rc=%d:%s\n' "$?" "$(cat ' ')"

echo from_unquoted > $v
printf 'unquoted_rc=%d:%s\n' "$?" "$(cat ' ')"

echo from_two_spaces > ' '$v
printf 'two_spaces_rc=%d:one=<%s>:two=<%s>\n' "$?" "$(cat ' ')" "$(cat '  ')"
"#,
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(
        stdout,
        concat!(
            "squote_rc=0:from_squote\n",
            "dquote_rc=0:from_dquote\n",
            "unquoted_rc=0:from_unquoted\n",
            "two_spaces_rc=0:one=<from_unquoted>:two=<from_two_spaces>\n",
        )
    );
}

#[cfg(unix)]
#[test]
fn issue4891_nonposix_and_unset_ifs_redirect_target_space_match_gnu() {
    let dir = TestTempDir::new("rubash_4891");
    let (stdout, stderr, code) = run_rubash_in_dir(
        dir.path(),
        r#"
touch ' '
v=' '
echo hi > ''$v
printf 'nonposix_qnull_space_rc=%d\n' "$?"

unset IFS
e=
echo unset_var > ' '$e
printf 'unset_ifs_var_rc=%d:%s\n' "$?" "$(cat ' ')"

echo unset_comsub > ' '$(printf '')
printf 'unset_ifs_comsub_rc=%d:%s\n' "$?" "$(cat ' ')"

printf 'in_rc=%d:%s\n' "$(cat < ' '$e >/dev/null; echo $?)" "$(cat < ' '$e)"
"#,
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert!(
        stderr.contains(": No such file or directory"),
        "expected empty-target ENOENT diagnostic for non-POSIX ''$v, got: {stderr}"
    );
    assert_eq!(
        stdout,
        concat!(
            "nonposix_qnull_space_rc=1\n",
            "unset_ifs_var_rc=0:unset_var\n",
            "unset_ifs_comsub_rc=0:unset_comsub\n",
            "in_rc=0:unset_comsub\n",
        )
    );
}

#[test]
fn issue4891_cross_platform_posix_and_unset_ifs_redirect_targets() {
    let dir = TestTempDir::new("rubash_4891");
    let (stdout, stderr, code) = run_rubash_in_dir(
        dir.path(),
        r#"
set -o posix
f='two words'
echo posix_qnull > ''$f
printf 'posix_qnull_rc=%d:%s\n' "$?" "$(cat 'two words')"

echo posix_unquoted > $f
printf 'posix_unquoted_rc=%d:%s\n' "$?" "$(cat 'two words')"

set +o posix
unset IFS
e=
echo unset_ifs > 'two words'$e
printf 'unset_ifs_rc=%d:%s\n' "$?" "$(cat 'two words')"
"#,
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(
        stdout,
        concat!(
            "posix_qnull_rc=0:posix_qnull\n",
            "posix_unquoted_rc=0:posix_unquoted\n",
            "unset_ifs_rc=0:unset_ifs\n",
        )
    );
}
