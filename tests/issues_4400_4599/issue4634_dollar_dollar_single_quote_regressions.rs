//! Issue rubash#4634: `$$'hi'` (including inside command substitutions and
//! under `set -u`) must expand as `$$` followed by single-quoted `'hi'`
//! (`<pid>hi`), matching GNU bash's `read_token_word` rule that consumes `$$`
//! as a single 2-char special parameter so the second `$` never pairs with a
//! following `'...'`, `"..."`, `(...)`, `{...}`, or `[...]`.
//!
//! Previously, rubash's lexer and quote-removal scanners advanced only 1 byte
//! on the first `$` of `$$`, allowing the second `$` to open `$'...'` ANSI-C
//! quoting (or `$"..."` locale quoting) and leave a stray leading `$` glued to
//! the decoded text (`$hi`), which expanded to empty or errored with
//! `hi: unbound variable` under `set -u`, blocking modernish `BUG_DOLRCSUB`.
//!
//! Expected outputs verified against GNU bash.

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
fn issue4634_dollar_dollar_single_quote_top_level_and_comsub_under_set_u() {
    let (stdout, stderr, code) = rubash(
        r#"
set -u
p=$$
top=$$'hi'
sub=$(echo $$'hi')
bt=`echo $$'hi'`
dq=$(echo "$$'hi'")
[ "$top" = "${p}hi" ] && echo "top=ok" || echo "top=DIFF:<$top> vs <${p}hi>"
[ "$sub" = "${p}hi" ] && echo "sub=ok" || echo "sub=DIFF:<$sub> vs <${p}hi>"
[ "$bt" = "${p}hi" ] && echo "bt=ok" || echo "bt=DIFF:<$bt> vs <${p}hi>"
[ "$dq" = "${p}'hi'" ] && echo "dq=ok" || echo "dq=DIFF:<$dq> vs <${p}'hi'>"
"#,
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(stdout, "top=ok\nsub=ok\nbt=ok\ndq=ok\n");
}

#[test]
fn issue4634_dollar_dollar_single_quote_is_plain_single_quote_not_ansi_c() {
    let (stdout, stderr, code) = rubash(
        r#"
set -u
p=$$
lit=$(echo $$'hi\tx')
bs=$(echo $$'a\')
empty=$(echo $$'')
dq=$(echo $$"hi")
[ "$lit" = "${p}hi\tx" ] && echo "lit=ok" || echo "lit=DIFF:<$lit>"
[ "$bs" = "${p}a\\" ] && echo "bs=ok" || echo "bs=DIFF:<$bs>"
[ "$empty" = "${p}" ] && echo "empty=ok" || echo "empty=DIFF:<$empty>"
[ "$dq" = "${p}hi" ] && echo "dq=ok" || echo "dq=DIFF:<$dq>"
"#,
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(stdout, "lit=ok\nbs=ok\nempty=ok\ndq=ok\n");
}

#[test]
fn issue4634_odd_and_even_dollar_runs_before_single_quote() {
    let (stdout, stderr, code) = rubash(
        r#"
set -u
p=$$
three=$(echo $$$'hi\tx')
four=$(echo $$$$'hi')
esc=$(echo \$$'a\tb')
prefixed=$(v=PRE; echo $v$$'hi')
default_val=$(unset u; printf '%s' ${u:-$$'hi'})
[ "$three" = "${p}$(printf 'hi\tx')" ] && echo "three=ok" || echo "three=DIFF:<$three>"
[ "$four" = "${p}${p}hi" ] && echo "four=ok" || echo "four=DIFF:<$four>"
[ "$esc" = "\$$(printf 'a\tb')" ] && echo "esc=ok" || echo "esc=DIFF:<$esc>"
[ "$prefixed" = "PRE${p}hi" ] && echo "prefixed=ok" || echo "prefixed=DIFF:<$prefixed>"
[ "$default_val" = "${p}hi" ] && echo "default=ok" || echo "default=DIFF:<$default_val>"
"#,
    );
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(
        stdout,
        "three=ok\nfour=ok\nesc=ok\nprefixed=ok\ndefault=ok\n"
    );
}
