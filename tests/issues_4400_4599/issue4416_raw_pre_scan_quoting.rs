//! rubash#4416 — the isolated nounset pre-scan must adjudicate the
//! COOKED word, never its raw source spelling.
//!
//! GNU marks a backslash-escaped character as quoted at read time
//! (parse.y read_token_word, got_escaped_character 5694-5706) and
//! expand_word_internal consumes the escape pair atomically
//! (subst.c:11614-11661), so `\$name` never enters parameter expansion;
//! single-quoted spans are literal data (subst.c:11882-11886). Case
//! (execute_cmd.c:3695 expand_word_leave_quoted), `for` (expand_words)
//! and here-strings (redir.c) all expand the PARSED word.
//!
//! The four raw-fed pre-scan sites (case subject, case pattern,
//! `for` list, here-string) scanned the source spelling instead, so an
//! escaped or single-quoted `$name` was adjudicated as a live
//! reference: under `set -u` a false `name: unbound variable` FATAL
//! (the modernish shellquote.t:92 death), and without nounset the
//! protected text could expand.
//!
//! The even-backslash cells are the parity lock: `\\$name` is a quoted
//! literal `\` followed by a LIVE `$name`, which must still expand (and
//! still report under `set -u`). The double-quoted cells lock that a
//! genuinely live reference keeps its diagnostic. Expectations verified
//! against GNU bash 5.3.9 and GNU bash 5.3.20 (script files).

use std::path::PathBuf;
use std::process::{Command, Stdio};

struct Run {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

fn run_script(tag: &str, body: &str) -> Run {
    let dir: PathBuf =
        std::env::temp_dir().join(format!("rubash-4416-{}-{}", std::process::id(), tag));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let script = dir.join("probe.sh");
    std::fs::write(&script, body).expect("write script");
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg(&script)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .expect("run rubash");
    let _ = std::fs::remove_dir_all(&dir);
    Run {
        code: output.status.code(),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

fn assert_clean(run: &Run, expected_stdout: &str, what: &str) {
    assert_eq!(
        run.code,
        Some(0),
        "{what}: must exit 0; stderr: {}",
        run.stderr
    );
    assert_eq!(run.stdout, expected_stdout, "{what}: stdout");
    assert_eq!(run.stderr, "", "{what}: a protected `$` must not diagnose");
}

fn assert_nounset_fatal(run: &Run, name: &str, what: &str) {
    assert_eq!(
        run.code,
        Some(1),
        "{what}: unbound `{name}` is a FORCE_EOF fatal; stdout: {}",
        run.stdout
    );
    assert!(
        run.stderr.contains(&format!("{name}: unbound variable")),
        "{what}: expected `{name}: unbound variable`; stderr: {}",
        run.stderr
    );
}

#[test]
fn case_pattern_escaped_dollar_matches_literally() {
    // GNU: `\$bar` in a pattern is a literal `$bar` — it matches the
    // subject `{$bar}` and expands nothing.
    let run = run_script(
        "pat-lit",
        "set -u\ncase '{$bar}' in ( {\\$bar} ) echo literal ;; ( * ) echo other ;; esac\n",
    );
    assert_clean(&run, "literal\n", "case pattern `{\\$bar}`");
}

#[test]
fn case_pattern_escaped_dollar_does_not_fire_nounset() {
    // The modernish shellquote.t:92 shape: the arm is never reached for
    // an unrelated subject, and the escaped `$` must not become a live
    // unbound reference.
    let run = run_script(
        "pat-nounset",
        "set -u\ncase x in ( {\\$bar} ) echo m ;; ( * ) echo n ;; esac\necho done\n",
    );
    assert_clean(&run, "n\ndone\n", "case pattern escaped `$` under set -u");
}

#[test]
fn case_subject_single_quoted_dollar_is_literal() {
    // `case '$x'` expands nothing (subst.c:11882-11886): the subject is
    // the literal text `$x`, so the empty pattern never matches.
    let run = run_script(
        "sub-sq",
        "set -u\ncase '$x' in ( '' ) echo sq ;; esac\necho done\n",
    );
    assert_clean(&run, "done\n", "single-quoted case subject");
}

#[test]
fn case_subject_escaped_dollar_is_literal() {
    let run = run_script("sub-esc", "set -u\ncase \\$y in ( '$y' ) echo lt ;; esac\n");
    assert_clean(&run, "lt\n", "escaped case subject");
}

#[test]
fn for_list_escaped_and_quoted_dollars_are_literal() {
    // GNU: `for x in \$y '$z'` iterates over the literal words `$y`,
    // `$z` under set -u with no diagnostic.
    let run = run_script(
        "for-lit",
        "set -u\nfor x in \\$y '$z'; do echo \"[$x]\"; done\n",
    );
    assert_clean(&run, "[$y]\n[$z]\n", "for list quoted/escaped `$`");
}

#[test]
fn here_string_escaped_dollar_is_literal() {
    // GNU: the here-string word `\$y` is the literal text `$y`.
    let run = run_script("hs-esc", "set -u\ncat <<< \\$y\n");
    assert_clean(&run, "$y\n", "here-string escaped `$`");
}

#[test]
fn even_backslash_case_pattern_dollar_stays_live() {
    // Parity lock: `\\$bar` is a quoted literal `\` plus a LIVE `$bar`
    // and must still report under set -u.
    let run = run_script(
        "pat-even",
        "set -u\ncase x in ( \\\\$bar ) echo m ;; ( * ) echo n ;; esac\necho done\n",
    );
    assert_nounset_fatal(&run, "bar", "even-backslash case pattern");
}

#[test]
fn even_backslash_for_list_dollar_stays_live() {
    let run = run_script(
        "for-even",
        "set -u\nfor x in \\\\$bar; do :; done\necho done\n",
    );
    assert_nounset_fatal(&run, "bar", "even-backslash for list");
}

#[test]
fn double_quoted_case_subject_dollar_stays_live() {
    let run = run_script(
        "sub-dq",
        "set -u\ncase \"$bar\" in ( * ) echo m ;; esac\necho done\n",
    );
    assert_nounset_fatal(&run, "bar", "double-quoted case subject");
}

#[test]
fn double_quoted_here_string_dollar_still_reports() {
    // GNU reports the unbound reference in a double-quoted here-string
    // and abandons the command, but the script continues (status 0).
    let run = run_script("hs-dq", "set -u\ncat <<< \"$bar\" >/dev/null\necho done\n");
    assert_eq!(
        run.code,
        Some(0),
        "here-string diagnostic is non-fatal; stderr: {}",
        run.stderr
    );
    assert_eq!(run.stdout, "done\n");
    assert!(
        run.stderr.contains("bar: unbound variable"),
        "stderr: {}",
        run.stderr
    );
}
