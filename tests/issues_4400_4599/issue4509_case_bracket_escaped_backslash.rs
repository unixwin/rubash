//! rubash#4509 — a case-pattern bracket expression that mixes a
//! backslash-quoted double quote (`\"`) with a `\\` member never
//! matched a backslash: the lexer's DATA_BACKSLASH carrier rode
//! through the pattern run expansion, whose tail restored it to ONE
//! `\`, and the pattern decode then read `\]` as a quoted member —
//! the class never closed, so `case $v in *[\"\$\`\\]*)` failed while
//! GNU matches.
//!
//! GNU's chain: `execute_cmd.c:3712` expand_word_leave_quoted then
//! `execute_cmd.c:3725` quote_string_for_globbing (QGLOB_CVTNULL|
//! QGLOB_CTLESC); the comment at 3733-3736 states the pattern takes no
//! quote removal and strmatch reads `\` as an escape. pathexp.c:212
//! re-emits a CTLESC-quoted character as `\`+char when glob_char_p
//! (pathexp.c:164-188, which includes `\`), so an escaped backslash
//! reaches the matcher as `\\` and a bracket expression stays open;
//! sm_loop.c:527 is the BRACKMATCH escape arm. Oracle: GNU Bash 5.3.20
//! in the CI lane (every expectation below is its output).

use std::process::Command;

fn rubash(script: &str) -> (String, String, Option<i32>) {
    let output = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .env("LC_ALL", "C.UTF-8")
        .output()
        .expect("run rubash");
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    )
}

fn expect(script: &str, want: &str) {
    let (stdout, stderr, code) = rubash(script);
    assert_eq!(stderr, "", "stderr: {stderr:?} script: {script}");
    assert_eq!(code, Some(0), "script: {script}");
    assert_eq!(stdout, want, "script: {script}");
}

/// The modernish shellquote dblQuote both-algos arm (`*[\"\$\`\\]*`)
/// against a word holding both a backslash and a quote.
#[test]
fn shellquote_both_algos_bracket_matches_backslash() {
    expect(
        r#"v='\'; v=$v"'"; case $v in *[\"\$\`\\]*) echo yes;; *) echo no;; esac"#,
        "yes\n",
    );
}

/// Bracket combinations around the same defect: `\"` plus one `\\`
/// member, in every position, must match a lone backslash word.
#[test]
fn bracket_mixing_quoted_quote_and_backslash_matches() {
    for arm in [
        r#"[\"\\]"#,
        r#"[\"a\\]"#,
        r#"[\"\\a]"#,
        r#"[a\"\\]"#,
        r#"[\\\"a]"#,
        r#"[\\]"#,
        r#"[a\\]"#,
    ] {
        expect(
            &format!("case '\\' in {arm}) echo yes;; *) echo no;; esac"),
            "yes\n",
        );
    }
}

/// No backslash in the word: the bracket must not over-match.
#[test]
fn bracket_mixing_quoted_quote_and_backslash_rejects_other_words() {
    expect(
        r#"case x in *[\"\$\`\\]*) echo yes;; *) echo no;; esac"#,
        "no\n",
    );
    expect(
        r#"case '"' in [\"\\]) echo yes;; *) echo no;; esac"#,
        "yes\n",
    );
    expect(
        r#"case "'" in [\"\\]) echo yes;; *) echo no;; esac"#,
        "no\n",
    );
}

/// Escaped backslash before `~` does not make the following run word-initial:
/// `\\~/x` must match literal `\~/x`, not `\$HOME/x`.
#[test]
fn escaped_backslash_before_tilde_does_not_tilde_expand() {
    expect(
        r#"HOME=/tmp/h; case '\/tmp/h/x' in \\~/x) echo yes;; *) echo no;; esac"#,
        "no
",
    );
    expect(
        r#"HOME=/tmp/h; case '\~/x' in \\~/x) echo yes;; *) echo no;; esac"#,
        "yes
",
    );
    expect(
        r#"HOME=/tmp/h; case '/tmp/h/x' in ~/x) echo yes;; *) echo no;; esac"#,
        "yes
",
    );
}

/// A tilde prefix followed directly by an escape pair (`~\\/x`, `~\"/x`) has a
/// quoted tilde-prefix and must remain literal; once `/` closes the prefix
/// (`~/\\x`), tilde expansion still applies.
#[test]
fn tilde_prefix_before_escape_pair_stays_literal() {
    expect(
        r#"HOME=/tmp/h; case '/tmp/h\/x' in ~\\/x) echo yes;; *) echo no;; esac"#,
        "no\n",
    );
    expect(
        r#"HOME=/tmp/h; case '~\/x' in ~\\/x) echo yes;; *) echo no;; esac"#,
        "yes\n",
    );
    expect(
        r#"HOME=/tmp/h; case '/tmp/h/\x' in ~/\\x) echo yes;; *) echo no;; esac"#,
        "yes\n",
    );
    expect(
        r#"HOME=/tmp/h; case '/tmp/h"/x' in ~\"/x) echo yes;; *) echo no;; esac"#,
        "no\n",
    );
    expect(
        r#"HOME=/tmp/h; case '~"/x' in ~\"/x) echo yes;; *) echo no;; esac"#,
        "yes\n",
    );
}
