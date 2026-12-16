//! rubash#2666 -> #4683 item 1 — escaped-literal keep-word dequote.
//!
//! GNU law: every word leaving pathname expansion is dequoted.
//! `glob_expand_word_list` (subst.c:12602) hands a word with an unquoted
//! pattern character to the glob engine and, when nothing matches, keeps
//! `dequote_string` of the word (subst.c:12647); a pattern-free word goes
//! straight to `dequote_string` (subst.c:12685, subst.c:4807). A parse-time
//! `\x` is CTLESC-quoted by the parser (parse.y:5694-5706), so it reaches
//! either arm as ONE data character and the keep-word never shows the
//! backslash. This is the glob5.sub `recho ./t\mp/` keep-word face (upstream
//! glob5.sub:63, `run-glob-test` probe lane PR #4669).
//!
//! Rubash's cooked word keeps a parse-time `\X` pair verbatim (the CTLESC
//! port protects only IFS-special and glob bytes) and the glob engine folds
//! the pair only when it MATCHES; the NoMatch / suppressed arms used to push
//! the raw pair, so argv / for-list / pipeline-element keep-words leaked the
//! backslash: `printf '%s\n' ./t\mp/` printed `./t\mp/` where GNU prints
//! `./tmp/`, and `cat ./t\mp/x` could not open `./tmp/x`.
//!
//! The keep-word is now derived from the word's source text (glob.rs
//! `source_literal_keep_word`), under the same literal-only whitelist
//! `source_literal_glob_pattern` uses (rubash#4126): quote characters never
//! enter a token value, so `raw` is the quoting oracle; a word carrying an
//! expansion introducer is not admitted and keeps its cooked text.
//!
//! Expectations are GNU bash 5.3.20 (vendored tree, `9c465866`) output for
//! these script bodies run as files.

use std::path::{Path, PathBuf};
use std::process::Command;

fn tempdir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rubash2666kw-{tag}-{}", std::process::id()));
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

/// glob5.sub:63 face — a script-literal escaped-nonmetachar path with no
/// unquoted glob byte dequotes even though no expansion runs (subst.c:12685).
#[test]
fn issue2666_escaped_literal_path_dequotes() {
    let dir = tempdir("path");
    let body = "\
mkdir -p tmp/sub
printf '[%s]\\n' ./t\\mp/
printf '[%s]\\n' ./t\\mp/sub/*
";
    let stdout = run_script(&dir, "s.sh", body);
    assert_eq!(
        stdout, "[./tmp/]\n[./tmp/sub/*]\n",
        "escaped-literal keep-word dequotes (stdout: {stdout:?})"
    );
}

/// glob5.sub match face — an escaped literal that MATCHES still expands
/// (this worked before; pin it so the keep-word fix cannot regress it).
#[test]
fn issue2666_escaped_literal_with_wildcard_still_matches() {
    let dir = tempdir("match");
    let body = "\
mkdir -p tmp/sub
printf '[%s]\\n' ./t\\mp/s*
";
    let stdout = run_script(&dir, "s.sh", body);
    assert_eq!(
        stdout, "[./tmp/sub]\n",
        "glob match face (stdout: {stdout:?})"
    );
}

/// A parse-time escape in a function-argument word dequotes (argv
/// materialization law; GNU `recho \x` prints `x`).
#[test]
fn issue2666_escaped_function_argument_dequotes() {
    let dir = tempdir("arg");
    let body = "\
recho() { printf '<%s>\\n' \"$@\"; }
recho \\x
";
    let stdout = run_script(&dir, "s.sh", body);
    assert_eq!(
        stdout, "<x>\n",
        "argv keep-word dequotes (stdout: {stdout:?})"
    );
}

/// A parse-time escape in a for-list word dequotes (GNU binds `xy`).
#[test]
fn issue2666_escaped_for_list_word_dequotes() {
    let dir = tempdir("forlist");
    let body = "\
for w in x\\y; do echo \"[$w]\"; done
";
    let stdout = run_script(&dir, "s.sh", body);
    assert_eq!(
        stdout, "[xy]\n",
        "for-list keep-word dequotes (stdout: {stdout:?})"
    );
}

/// A pipeline element's argument words take the same dequote (execute_cmd.c
/// execute_simple_command -> expand_words in the forked element): GNU prints
/// `<x>` whether the next element follows the `|` on the same line or on the
/// next one.
#[test]
fn issue2666_escaped_pipeline_element_argument_dequotes() {
    let dir = tempdir("pipe");
    let body = "\
arg() { printf '<%s>\\n' \"$@\"; }
arg \\x | cat
arg \\x |
cat
printf '<%s>\\n' \\x | cat
";
    let stdout = run_script(&dir, "s.sh", body);
    assert_eq!(
        stdout, "<x>\n<x>\n<x>\n",
        "pipeline-element keep-word dequotes (stdout: {stdout:?})"
    );
}

/// A command-substitution body's argument words dequote the same way: GNU
/// runs `echo \x` inside `$( )` with the ordinary argv law and prints `[x]`.
#[test]
fn issue2666_comsub_body_argument_dequotes() {
    let dir = tempdir("comsub");
    let body = "\
echo \"[$(echo \\x)]\"
echo \"[$(echo hi)]\"
";
    let stdout = run_script(&dir, "s.sh", body);
    assert_eq!(
        stdout, "[x]\n[hi]\n",
        "comsub-body keep-word dequotes (stdout: {stdout:?})"
    );
}

/// Regression guard — a backslash that arrives as VARIABLE DATA is word
/// text, never quoting: `$b` with `b='./t\mp/'` keeps the backslash
/// verbatim on both shells (glob5.sub:52 `recho $D1/` law).
#[test]
fn issue2666_variable_sourced_backslash_stays_literal() {
    let dir = tempdir("vardata");
    let body = "\
b='./t\\mp/'
printf '[%s]\\n' $b
";
    let stdout = run_script(&dir, "s.sh", body);
    assert_eq!(
        stdout, "[./t\\mp/]\n",
        "data backslash must not dequote (stdout: {stdout:?})"
    );
}

/// Regression guard — inside double quotes a backslash before a
/// non-special byte is data (bash manual 3.5.3): `"[\\x]"` stays `[\x]`.
#[test]
fn issue2666_double_quoted_backslash_stays_literal() {
    let dir = tempdir("dq");
    let body = "\
echo \"[\\x]\"
echo \"[a\\\\mb]\"
";
    let stdout = run_script(&dir, "s.sh", body);
    assert_eq!(
        stdout, "[\\x]\n[a\\mb]\n",
        "double-quoted backslash data (stdout: {stdout:?})"
    );
}

/// The keep-word is the dequoted word under every glob option state: the
/// pattern-free word is never a pattern, so nullglob does not remove it,
/// failglob does not reject it, and `set -f` (noglob) takes the
/// `dequote_list` arm of expand_word_list_internal (subst.c:13262-13267).
/// GNU: `<x>` (nullglob, pattern-free) then `<>` (the nullglob `\x*` is a
/// real pattern with no match and is removed, so printf prints its format
/// once with an empty argument), then `<x>` (failglob), then `<x>` and
/// `<./tmp/>` (noglob: one line per argument).
#[test]
fn issue2666_keep_word_dequotes_under_glob_option_states() {
    let dir = tempdir("shopt");
    let body = "\
mkdir -p tmp/sub
shopt -s nullglob
printf '<%s>\\n' \\x
printf '<%s>\\n' \\x*
shopt -u nullglob
shopt -s failglob
printf '<%s>\\n' \\x
shopt -u failglob
set -f
printf '<%s>\\n' \\x ./t\\mp/
set +f
";
    let stdout = run_script(&dir, "s.sh", body);
    assert_eq!(
        stdout, "<x>\n<>\n<x>\n<x>\n<./tmp/>\n",
        "option-state keep-word dequotes (stdout: {stdout:?})"
    );
}
