//! rubash#3232 — a `read` served from the byte domain (a `-d`
//! delimiter or `-n`/`-N` budget that splits a character of the
//! FUNCTION_STDIN mirror) decodes only its own record and, when the
//! next record starts inside a character, rewrites the mirror at the
//! cursor instead of re-encoding the whole remainder each time.
//!
//! GNU bash keys `-d` on the first byte of its argument
//! (builtins/read.def read_builtin: `delim = (unsigned
//! char)*list_optarg`, compared with `(unsigned char)c == delim` before
//! read_mbchar), so `-d é` ends a record at every 0xC3 and the
//! character's second byte starts the next one. Expectations are the
//! byte-exact stdout and exit status of bash 5.3.20 script files.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

fn check(script: &str, locale: &str, expected: &[u8]) {
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let dir: PathBuf = std::env::temp_dir().join(format!("rubash-3232-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create scratch dir");
    let path = dir.join("probe.sh");
    std::fs::write(&path, script).expect("write script");
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg(path.to_str().expect("utf8 path"))
        .env("LC_ALL", locale)
        .env("TMPDIR", &dir)
        .stdin(Stdio::null())
        .output()
        .expect("run rubash");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(expected),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.status.code(), Some(0));
}

#[test]
fn every_record_split_over_a_pipe() {
    check(
        r#"printf 'ab\303\251cd\303\251\303\251ef\303\251g' | { while IFS= read -r -d é v; do printf '<%q>\n' "$v"; done; printf 'end rc=%s <%q>\n' "$?" "$v"; }
"#,
        "C.UTF-8",
        b"<ab>\n<$'\\251cd'>\n<$'\\251'>\n<$'\\251ef'>\nend rc=0 <$'\\251g'>\n",
    );
}

#[test]
fn every_record_split_over_a_herestring() {
    check(
        r#"s=$'ab\303\251cd\303\251\303\251ef'
while IFS= read -r -d é v; do printf '<%q>\n' "$v"; done <<<"$s"
printf 'end <%q>\n' "$v"
"#,
        "C.UTF-8",
        b"<ab>\n<$'\\251cd'>\n<$'\\251'>\nend <$'\\251ef\\n'>\n",
    );
}

#[test]
fn the_remainder_after_two_splits_reaches_an_external_command() {
    check(
        r#"{ IFS= read -r -d é a; IFS= read -r -d é b; printf '<%q> <%q>\n' "$a" "$b"; printf '<%q>\n' "$(cat)"; } <<E
xxé yyé zzé ww
E
"#,
        "C.UTF-8",
        b"<xx> <$'\\251 yy'>\n<$'\\251 zz\xc3\xa9 ww'>\n",
    );
}

#[test]
fn every_record_split_over_function_stdin() {
    check(
        r#"f(){ n=0; while IFS= read -r -d é v; do n=$((n+1)); printf '<%q>' "$v"; done; printf ' n=%s <%q>\n' "$n" "$v"; }
printf 'a\303\251b\303\251c\303\251d' | f
"#,
        "C.UTF-8",
        b"<a><$'\\251b'><$'\\251c'> n=3 <$'\\251d'>\n",
    );
}

#[test]
fn characters_sharing_the_first_byte_end_records_too() {
    check(
        r#"printf 'a\303\243b\303\250c' | while IFS= read -r -d é v || [[ $v ]]; do printf '<%q>\n' "$v"; done
"#,
        "C.UTF-8",
        b"<a>\n<$'\\243b'>\n<$'\\250c'>\n",
    );
}

#[test]
fn three_and_four_byte_delimiters_leave_their_tail_bytes() {
    check(
        r#"printf 'a\342\202\254b\342\202\254c' | { IFS= read -r -d € x; IFS= read -r -d € y; printf '<%q> <%q>\n' "$x" "$y"; printf '<%q>\n' "$(cat)"; }
printf 'a\360\235\204\236b\360\235\204\236c' | { IFS= read -r -d 𝄞 x; IFS= read -r -d 𝄞 y; printf '<%q> <%q>\n' "$x" "$y"; printf '<%q>\n' "$(cat)"; }
"#,
        "C.UTF-8",
        b"<a> <$'\\202\\254b'>\n<$'\\202\\254c'>\n<a> <$'\\235\\204\\236b'>\n<$'\\235\\204\\236c'>\n",
    );
}

#[test]
fn different_delimiters_share_one_cursor() {
    check(
        r#"printf 'a\303\251b\342\202\254c\303\251d\nrest\303\251\n' | { IFS= read -r -d é p; IFS= read -r -d € q; IFS= read -r -d é r; IFS= read -r s; printf '<%q> <%q> <%q> <%q>\n' "$p" "$q" "$r" "$s"; printf '<%q>\n' "$(cat)"; }
"#,
        "C.UTF-8",
        b"<a> <$'\\251b'> <$'\\202\\254c'> <$'\\251d'>\n<rest\xc3\xa9>\n",
    );
}

#[test]
fn byte_locale_budgets_split_characters() {
    check(
        r#"printf 'a\303\251\303\251b' | { while IFS= read -r -n 2 v; do printf '<%q>' "$v"; done; printf ' <%q>\n' "$v"; }
printf '\303\251\303\251' | { IFS= read -r -N 3 v; printf '<%q>\n' "$v"; printf '<%q>\n' "$(cat)"; }
"#,
        "C",
        b"<$'a\\303'><$'\\251\\303'><$'\\251b'> <''>\n<$'\\303\\251\\303'>\n<$'\\251'>\n",
    );
}

#[test]
fn raw_byte_delimiter_and_budget() {
    check(
        r#"printf 'ab\351cd\351\200ef' | { IFS= read -r -d $'\351' a; IFS= read -r -n 2 b; IFS= read -r -d $'\351' c; printf '<%q> <%q> <%q>\n' "$a" "$b" "$c"; printf '<%q>\n' "$(cat)"; }
"#,
        "C.UTF-8",
        b"<ab> <cd> <''>\n<$'\\200ef'>\n",
    );
}
