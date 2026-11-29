//! rubash#4200: compound array elements that mix quote families.
//!
//! The title shape (`f=('a'"b"'c')` was a syntax error on master b84ed480)
//! is fixed on current master (verified against GNU bash 5.3.20 by the
//! captain's re-check after #4201 and by this lane's probe rounds): every
//! mixed-quote element form below is byte-identical to GNU bash 5.3.20
//! (cloud oracle, script files, stdout/stderr/rc).
//!
//! One residual face remained and is fixed with these pins: in a PLAIN
//! (unsubscripted, non-declare) compound assignment, an element that
//! concatenates a $'...' segment with another quoted segment had the
//! ANSI-C-decoded blank bytes (\t, \n) replaced by spaces —
//! `f=('a'$'x\ty')` stored `ax y` where GNU stores `ax<TAB>y`. Root cause:
//! split_requoted_hoisted_compound_word had no arm for the U+E401
//! ANSI_C_IFS_GUARD pair, so the guarded byte fell to the bare-IFS field
//! split and the pieces were re-joined with a space. GNU parse.y:5564-5571
//! hands the decoded span back wrapped by sh_single_quote — decoded bytes
//! are quoted data and never field-split.

use std::process::Command;

fn run_script(script: &str) -> (String, String, Option<i32>) {
    let dir = std::env::temp_dir().join(format!(
        "rubash-issue4200-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).expect("scratch dir");
    std::fs::write(dir.join("case.sh"), script).expect("write case.sh");
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("case.sh")
        .current_dir(&dir)
        .output()
        .expect("run rubash");
    let _ = std::fs::remove_dir_all(&dir);
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

fn assert_script(script: &str, expected_stdout: &str) {
    let (stdout, stderr, code) = run_script(script);
    assert_eq!(stdout, expected_stdout, "script: {script}");
    assert!(stderr.is_empty(), "stderr not empty: {stderr}");
    assert_eq!(code, Some(0), "script: {script}");
}

#[test]
fn sq_dq_sq_element_is_one_word() {
    assert_script("f=('a'\"b\"'c')\nprintf '<%s>\\n' \"${f[0]}\"\n", "<abc>\n");
}

#[test]
fn dq_sq_dq_element_is_one_word() {
    assert_script(
        "f=(\"a\"'b'\"c\")\nprintf '<%s>\\n' \"${f[0]}\"\n",
        "<abc>\n",
    );
}

#[test]
fn mixed_multi_element_and_subscript_forms() {
    assert_script(
        "f=('a'\"b\"'c' 'd'\"e\" 'f')\nprintf '<%s:%s:%s>\\n' \"${f[0]}\" \"${f[1]}\" \"${f[2]}\"\n",
        "<abc:de:f>\n",
    );
    assert_script(
        "f=([0]='a'\"b\"'c' [2]=\"x\"'y')\nprintf '<%s|%s>\\n' \"${f[0]}\" \"${f[2]}\"\n",
        "<abc|xy>\n",
    );
}

#[test]
fn unclosed_quote_at_eof_reports_like_gnu() {
    let (stdout, stderr, code) = run_script("f=('a'\"b\"'c)\n");
    assert!(stdout.is_empty(), "stdout not empty: {stdout}");
    assert_eq!(
        stderr,
        "case.sh: line 1: unexpected EOF while looking for matching `''\n"
    );
    assert_eq!(code, Some(1));
}

#[test]
fn ansic_tab_after_single_quoted_segment_keeps_tab() {
    assert_script(
        "f=('a'$'x\\ty')\nprintf '<%s>\\n' \"${f[0]}\"\n",
        "<ax\ty>\n",
    );
}

#[test]
fn ansic_tab_before_double_quoted_segment_keeps_tab() {
    assert_script(
        "f=($'x\\ty'\"z\")\nprintf '<%s>\\n' \"${f[0]}\"\n",
        "<x\tyz>\n",
    );
}

#[test]
fn ansic_newline_in_mixed_element_keeps_newline() {
    assert_script(
        "f=($'a\\nb'\"c\")\nprintf '<%s>\\n' \"${f[0]}\"\n",
        "<a\nbc>\n",
    );
}

#[test]
fn ansic_two_tabs_keep_both() {
    assert_script(
        "f=($'a\\t\\tb'\"c\")\nprintf '<%s>\\n' \"${f[0]}\"\n",
        "<a\t\tbc>\n",
    );
}

#[test]
fn ansic_segment_between_other_segments_keeps_tab() {
    assert_script(
        "f=('a'$'x\\ty'$'z')\nprintf '<%s>\\n' \"${f[0]}\"\n",
        "<ax\tyz>\n",
    );
    assert_script(
        "f=($'x\\ty''a')\nprintf '<%s>\\n' \"${f[0]}\"\n",
        "<x\tya>\n",
    );
}

#[test]
fn ansic_mixed_append_keeps_tab() {
    assert_script(
        "f=('q')\nf+=('a'$'x\\ty')\nprintf '<%s|%s>\\n' \"${f[0]}\" \"${f[1]}\"\n",
        "<q|ax\ty>\n",
    );
}

#[test]
fn ansic_whole_element_and_two_element_controls() {
    assert_script("f=($'x\\ty')\nprintf '<%s>\\n' \"${f[0]}\"\n", "<x\ty>\n");
    assert_script(
        "f=($'x\\ty' 'z')\nprintf '<%s|%s>\\n' \"${f[0]}\" \"${f[1]}\"\n",
        "<x\ty|z>\n",
    );
}

#[test]
fn ansic_mixed_under_tab_ifs_stays_one_element() {
    assert_script(
        "IFS=$'\\t'\nf=('a'$'x\\ty')\nprintf '<%s>\\n' \"${f[0]}\"\nprintf 'n=%s\\n' \"${#f[@]}\"\n",
        "<ax\ty>\nn=1\n",
    );
}

#[test]
fn ansic_mixed_declare_and_subscript_controls() {
    assert_script(
        "declare -a f=('a'$'x\\ty')\nprintf '<%s>\\n' \"${f[0]}\"\n",
        "<ax\ty>\n",
    );
    assert_script(
        "f=([0]='a'$'x\\ty')\nprintf '<%s>\\n' \"${f[0]}\"\n",
        "<ax\ty>\n",
    );
}

#[test]
fn quoted_param_and_comsub_tabs_unaffected() {
    assert_script(
        "v=$'x\\ty'\nf=('a'\"$v\")\nprintf '<%s>\\n' \"${f[0]}\"\n",
        "<ax\ty>\n",
    );
    // Unquoted comsub output still field-splits (GNU-verified): the tab
    // separates two elements, exactly as on GNU bash 5.3.20.
    assert_script(
        "f=('a'$(printf 'x\\ty'))\nprintf '<%s|%s>\\n' \"${f[0]}\" \"${f[1]}\"\n",
        "<ax|y>\n",
    );
}
