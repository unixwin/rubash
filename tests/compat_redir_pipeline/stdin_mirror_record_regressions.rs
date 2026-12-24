//! Record boundaries of `read` over the buffered stdin mirror (here-document,
//! here-string, pipe and function stdin). Each expectation is the observed
//! stdout of GNU Bash 5.3.20 for the same script (GNU builtins/read.def
//! read_builtin consumes one record from the shared descriptor per call).
use std::process::{Command, Stdio};

fn assert_script(locale: &str, script: &str, expected: &[u8]) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .args(["-c", script])
        .env("LC_ALL", locale)
        .stdin(Stdio::null())
        .output()
        .expect("run rubash");
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(expected)
    );
    assert_eq!(output.stdout, expected);
}

#[test]
fn backslash_continuation_and_escapes_without_r() {
    assert_script(
        "C.UTF-8",
        r##"s=$'a\\\nb c\\\\\nd\\,e\\ f\ng\\'
{ while read v; do printf "<%q> %s\n" "$v" $?; done; printf 'end <%q>\n' "$v"; } <<E
$s
E
"##,
        b"<ab\\ c\\\\> 0\n<d\\,e\\ f> 0\nend <g>\n",
    );
}

#[test]
fn escaped_ascii_delimiter() {
    assert_script(
        "C.UTF-8",
        r##"s='a\,b,c\
d,tail'
{ while read -d , v; do printf "<%q> %s\n" "$v" $?; done; printf 'end <%q>\n' "$v"; } <<<"$s"
"##,
        b"<a\\,b> 0\n<cd> 0\nend <tail>\n",
    );
}

#[test]
fn nul_delimiter_and_missing_final_delimiter() {
    assert_script(
        "C.UTF-8",
        r##"printf 'one\0two\nlines\0last' | { while IFS= read -r -d '' v; do printf "<%q> %s\n" "$v" $?; done; printf 'end <%q>\n' "$v"; }
"##,
        b"<one> 0\n<$'two\\nlines'> 0\nend <last>\n",
    );
}

#[test]
fn missing_final_newline_on_function_stdin() {
    assert_script(
        "C.UTF-8",
        r##"f() { while read -r v; do printf "<%q> %s\n" "$v" $?; done; printf 'end <%q>\n' "$v"; }
printf 'one\ntwo' | f
"##,
        b"<one> 0\nend <two>\n",
    );
}

#[test]
fn multibyte_delimiter() {
    assert_script(
        "C.UTF-8",
        r##"{ while IFS= read -r -d é v; do printf "<%q> %s\n" "$v" $?; done; printf 'end <%q>\n' "$v"; } <<<'abécdèéfg'
"##,
        b"<ab> 0\n<$'\\251cd'> 0\n<$'\\250'> 0\nend <$'\\251fg\\n'>\n",
    );
}

#[test]
fn multibyte_character_budgets() {
    assert_script(
        "C.UTF-8",
        r##"s=$'h\303\251llo w\303\266rld\n\303\251x'
{ while IFS= read -r -n3 v; do printf "<%q> %s\n" "$v" $?; done; } <<<"$s"
{ while IFS= read -r -N4 v; do printf "<%q> %s\n" "$v" $?; done; printf 'end <%q>\n' "$v"; } <<<"$s"
"##,
        b"<h\xc3\xa9l> 0\n<lo\\ > 0\n<w\xc3\xb6r> 0\n<ld> 0\n<\xc3\xa9x> 0\n<h\xc3\xa9ll> 0\n<o\\ w\xc3\xb6> 0\n<$'rld\\n'> 0\nend <$'\xc3\xa9x\\n'>\n",
    );
}

#[test]
fn byte_locale_budgets_count_bytes() {
    assert_script(
        "C",
        r##"s=$'abc\nh\303\251llo'
{ while IFS= read -r -n2 v; do printf "<%q> %s\n" "$v" $?; done; } <<<"$s"
"##,
        b"<ab> 0\n<c> 0\n<$'h\\303'> 0\n<$'\\251l'> 0\n<lo> 0\n<''> 0\n",
    );
}

#[test]
fn raw_bytes_after_and_inside_the_budget_window() {
    assert_script(
        "C.UTF-8",
        r##"s=$'abcd\nefg\377h\nz\303\251\377'
{ while IFS= read -r -n2 v; do printf "<%q> %s\n" "$v" $?; done; } <<<"$s"
s=$'abcd\nefg\377h\nz\303\251\n'
{ while IFS= read -r -n5 v; do printf "<%q> %s\n" "$v" $?; done; } <<E
$s
E
"##,
        b"<ab> 0\n<cd> 0\n<''> 0\n<ef> 0\n<$'g\\377'> 0\n<h> 0\n<z\xc3\xa9> 0\n<$'\\377'> 0\n<abcd> 0\n<$'efg\\377h'> 0\n<''> 0\n<z\xc3\xa9> 0\n<''> 0\n",
    );
}

#[test]
fn budget_with_escapes_and_control_bytes() {
    assert_script(
        "C.UTF-8",
        r##"s=$'a\\bc\\\nde\001f\033g\021h'
{ while IFS= read -n3 v; do printf "<%q> %s\n" "$v" $?; done; } <<<"$s"
"##,
        b"<abc> 0\n<$'de\\001'> 0\n<$'f\\Eg'> 0\n<$'\\021h'> 0\n",
    );
}

#[test]
fn partial_reads_leave_the_remainder_for_cat() {
    assert_script(
        "C.UTF-8",
        r##"{ read -r a; read -n3 b; read -d , c; printf '[%s][%s][%s]\n' "$a" "$b" "$c"; cat; } <<E
first line
second,third
fourth
E
"##,
        b"[first line][sec][ond]\nthird\nfourth\n",
    );
}

#[test]
fn function_calls_share_the_stream_cursor() {
    assert_script(
        "C.UTF-8",
        r##"f() { read -r q; echo "f $q"; }
g() { echo "g $1"; }
while read -r l; do echo "$l"; f; g "$l"; done <<E
l1
l2
l3
l4
l5
E
{ f; f; cat; } <<<$'a\nb\nc\nd'
"##,
        b"l1\nf l2\ng l1\nl3\nf l4\ng l3\nl5\nf \ng l5\nf a\nf b\nc\nd\n",
    );
}

#[test]
fn substitutions_and_nested_redirects_in_the_loop_body() {
    assert_script(
        "C.UTF-8",
        r##"while read -r l; do
  v=$(echo x); w=$(read -r m; echo "$m")
  read -r h <<<"here $l"
  { read -r z; } <<<zz
  echo "$l:$v:$w:$h:$z"
done <<E
l1
l2
l3
l4
l5
l6
E
"##,
        b"l1:x:l2:here l1:zz\nl3:x:l4:here l3:zz\nl5:x:l6:here l5:zz\n",
    );
}

#[test]
fn fd0_herestring_eof_does_not_fall_through_to_pipeline_stdin() {
    assert_script(
        "C.UTF-8",
        r##"echo "FROM_PIPE" | { read a; read b; echo "a=$a b=$b rc=$?"; } 0<<<"FROM_HERESTR"
"##,
        b"a=FROM_HERESTR b= rc=1\n",
    );
}

#[test]
fn fd0_heredoc_eof_does_not_fall_through_to_pipeline_stdin() {
    assert_script(
        "C.UTF-8",
        r##"echo "FROM_PIPE" | { read a; read b; echo "a=$a b=$b rc=$?"; } 0<<EOF
FROM_HDOC
EOF
"##,
        b"a=FROM_HDOC b= rc=1\n",
    );
}

#[test]
fn fd0_herestring_eof_preserves_enclosing_pipeline_stdin() {
    assert_script(
        "C.UTF-8",
        r##"printf "P1\nP2\n" | {
  { read a; read b; echo "inner=$a|$b|$?"; } 0<<<"H1"
  read c
  echo "outer=$c|$?"
}
"##,
        b"inner=H1||1\nouter=P1|0\n",
    );
}

#[cfg(unix)]
#[test]
fn fd0_procsub_eof_does_not_fall_through_to_pipeline_stdin() {
    assert_script(
        "C.UTF-8",
        r##"echo "FROM_PIPE" | { read a; read b; echo "a=$a b=$b rc=$?"; } 0< <(printf "FROM_PROCSUB\n")
"##,
        b"a=FROM_PROCSUB b= rc=1\n",
    );
}
