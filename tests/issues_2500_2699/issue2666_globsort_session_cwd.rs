//! rubash#2666 — GLOBSORT time sorts stat the wrong cwd after `cd`.
//!
//! GNU law (glob11.sub): GLOBSORT='+mtime' orders oldest-first and
//! GLOBSORT='-mtime' newest-first. rubash's stat-key pass resolved the
//! relative match names against the PROCESS cwd instead of the session
//! cwd (path.rs anchor_at_session_cwd is the rule every other in-process
//! file operand uses, rubash#3090), so after a `cd` every stat failed,
//! all keys collapsed to the null stat, and the reversed-name tiebreak
//! surfaced as an inverted `GLOBSORT=-mtime` order.
//!
//! Expectation verified against vendored GNU bash 5.3.20 (glob11.sub
//! shape; 0.6 s creation gaps keep the mtimes distinct on NTFS).

use std::path::{Path, PathBuf};
use std::process::Command;

fn tempdir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rubash2666gs-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create tempdir");
    dir
}

fn run_script(dir: &Path, name: &str, body: &str) -> String {
    let script = dir.join(name);
    std::fs::write(&script, body).expect("write script");
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg(name)
        .current_dir(dir)
        .output()
        .expect("run rubash");
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn issue2666_globsort_mtime_uses_session_cwd_after_cd() {
    let dir = tempdir("mtime");
    let body = "\
cd inner
rm -f m*
echo 123 > mksyntax
sleep 0.6
echo 456 > make_cmd.o
GLOBSORT='-mtime'
echo m*
GLOBSORT='+mtime'
echo m*
GLOBSORT=
echo m*
";
    std::fs::create_dir_all(dir.join("inner")).expect("mkdir inner");
    let stdout = run_script(&dir, "s.sh", body);
    assert_eq!(
        stdout, "make_cmd.o mksyntax\nmksyntax make_cmd.o\nmake_cmd.o mksyntax\n",
        "GLOBSORT orders after cd (stdout: {stdout:?})"
    );
}

#[test]
fn issue2666_globsort_mtime_without_cd_unchanged() {
    // Guard: the no-cd shape the pre-fix code already got right.
    let dir = tempdir("mtime-nocd");
    let body = "\
rm -f m*
echo 123 > mksyntax
sleep 0.6
echo 456 > make_cmd.o
GLOBSORT='-mtime'
echo m*
GLOBSORT='+mtime'
echo m*
";
    let stdout = run_script(&dir, "s.sh", body);
    assert_eq!(
        stdout, "make_cmd.o mksyntax\nmksyntax make_cmd.o\n",
        "GLOBSORT orders without cd (stdout: {stdout:?})"
    );
}

// glob8.sub needs a filesystem where backslash is a filename character.
#[cfg(unix)]
#[test]
fn issue2666_backslash_before_quoted_glob_operator() {
    let dir = tempdir("quote");
    for name in [r"a*b", r"a\*b", r"a\xb", r"a\xyb"] {
        std::fs::write(dir.join(name), "").unwrap();
    }
    let stdout = run_script(
        &dir,
        "s.sh",
        r#"
LC_ALL=C
var='a\'
printf '<%s>\n' $var\*b*
printf '<%s>\n' $var\?b*
printf '<%s>\n' $var\*z*
"#,
    );
    std::fs::remove_dir_all(dir).unwrap();
    assert_eq!(
        stdout,
        r"<a\*b>
<a\xb>
<a\xyb>
<a\*b>
<a\xb>
<a\*z*>
"
    );
}

// GNU subst.c:9050 parameter_brace_substring and :3030
// string_list_pos_params. Only the unquoted assignment star join leaves
// raw CTLNUL / CTLESC bytes exposed to the final dequote.
#[test]
fn issue2666_star_slice_assignment_dequotes_control_bytes_once() {
    let dir = tempdir("star-control");
    let output = run_script(
        &dir,
        "slice.sh",
        r#"
IFS=
set -- $'a\177b' $'c\001\177d'
a=("$@")
declare -A map=([key]=$'a\177b')
p=${*:1} x=${a[*]:0} m=${map[*]:0}
printf '<%s>\n' "$p" "$x" "$m"
set -- $'\177'
unset var
count() { echo "$#"; }
count ${var=${*:1}}
echo "${#var}"
quoted="${*:1}" at=${@:1} plain=$*
echo "${#quoted} ${#at} ${#plain}"
"#,
    );
    std::fs::remove_dir_all(dir).unwrap();
    assert_eq!(output, "<abc\x7fd>\n<abc\x7fd>\n<ab>\n0\n0\n1 1 1\n");
}
