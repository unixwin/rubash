//! rubash#4682: quoted-null field anchoring (`exp4.sub`) — a quoted-null
//! (`""`, `''`, `$''`, or an empty quoted expansion like `"$e"`) immediately
//! adjacent to an unquoted expansion whose result starts or ends with IFS
//! separators must anchor its own empty field instead of vanishing.

use std::process::Command;

fn run_rubash(script: &str) -> (String, Option<i32>) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .env("LC_ALL", "C")
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        output.status.code(),
    )
}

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
    let (stdout, code) =
        run_rubash(r#"IFS=$'\uE002'; v=b; set -- a""$v; printf '%d:%s\n' "$#" "$1""#);
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "1:ab\n");
}

#[test]
fn mutable_word_expansion_and_ue002_ifs_preserve_quoted_null_anchors() {
    let (out, code) = run_rubash(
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
printf 'ifs_e002:%d:<%s>\n' "$#" "$1"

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
        "arith:2:<><a0>\ncomsub:2:<><a>\nifs_e002:1:<ab>\nifs_colon:1:<ab>\nifs_colon_split:2:<a><b>\n"
    );
}
