//! help pattern scan: pass 1 of the topic scan used to run the full
//! shell pattern matcher (`shell_pattern_matches`) against EVERY topic
//! in the table for every pattern — including plain literal patterns
//! like `help echo`, where the matcher can only ever agree with the
//! equality test the scan already performs first. A sampling profile
//! of a `help echo` loop put ~25% of the whole profile (and ~100% of
//! the help subtree) inside that matcher scan. Pass 1 now skips the
//! matcher for literal patterns (no `*`, `?`, `[`, no backslash, no
//! extglob introducer), for which matcher and equality are the same
//! predicate by construction.
//!
//! These pins lock the scan's observable semantics — which topics a
//! pattern selects, in which order, with which exit status — across
//! the literal/glob/backslash/prefix boundary, so the fast path can
//! never silently change what a pattern matches. They pass before and
//! after the fix (the fix is cost-only); the perf evidence lives in
//! the lane dossier's before/after slopes. Expected values were
//! measured against GNU bash 5.3.20 and the pre-fix binary; the one
//! product-side delta is rubash's extra `env` help topic, which GNU
//! does not carry (env is a WinuxCmd external in this family).

use std::process::Command;

struct HelpOut {
    rc: i32,
    out: String,
    err: String,
}

fn help(script: &str) -> HelpOut {
    let p = Command::new(env!("CARGO_BIN_EXE_rubash"))
        .arg("-c")
        .arg(script)
        .output()
        .expect("spawn rubash");
    HelpOut {
        rc: p.status.code().unwrap_or(-1),
        out: String::from_utf8_lossy(&p.stdout).into_owned(),
        err: String::from_utf8_lossy(&p.stderr).into_owned(),
    }
}

/// Topic names selected by a `-s` run, in output order: synopsis lines
/// have the form `name: ...`.
fn selected(out: &str) -> Vec<String> {
    out.lines()
        .filter_map(|line| {
            let (name, _) = line.split_once(": ")?;
            if !name.is_empty()
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
            {
                Some(name.to_string())
            } else {
                None
            }
        })
        .collect()
}

fn names(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn literal_pattern_selects_exact_topic() {
    let r = help("help -s echo");
    assert_eq!(r.rc, 0);
    assert_eq!(selected(&r.out), names(&["echo"]));
}

#[test]
fn backslash_escaped_literal_still_matches_via_matcher() {
    // `ec\ho' is not a literal pattern (backslash), so it stays on the
    // matcher path, where the escape makes it select echo — GNU agrees.
    let r = help("help -s 'ec\\ho'");
    assert_eq!(r.rc, 0);
    assert_eq!(selected(&r.out), names(&["echo"]));
}

#[test]
fn backslash_escaped_star_matches_nothing() {
    // `ec\*' asks for a topic literally named `ec*': no match, rc 1.
    let r = help("help -s 'ec\\*'");
    assert_eq!(r.rc, 1);
    assert!(selected(&r.out).is_empty());
    assert!(r.err.contains("no help topics match `ec\\*'"), "{}", r.err);
}

#[test]
fn glob_patterns_still_match() {
    for pat in ["ec*", "[e]cho"] {
        let r = help(&format!("help -s '{pat}'"));
        assert_eq!(r.rc, 0, "{pat}");
        assert_eq!(selected(&r.out), names(&["echo"]), "{pat}");
        assert!(
            r.out.contains("Shell commands matching keyword"),
            "{pat}: {}",
            r.out
        );
    }
}

#[test]
fn unclosed_bracket_matches_nothing() {
    let r = help("help -s 'ec[ho'");
    assert_eq!(r.rc, 1);
    assert!(selected(&r.out).is_empty());
}

#[test]
fn prefix_fallback_still_applies() {
    // No exact/glob hit in pass 1, so pass 2's prefix scan selects echo.
    let r = help("help -s ech");
    assert_eq!(r.rc, 0);
    assert_eq!(selected(&r.out), names(&["echo"]));
}

#[test]
fn glob_star_prefix_set_in_table_order() {
    let r = help("help -s 'e*'");
    assert_eq!(r.rc, 0);
    assert_eq!(
        selected(&r.out),
        names(&["echo", "enable", "env", "eval", "exec", "exit", "export"])
    );
}

#[test]
fn star_and_empty_pattern_select_the_whole_table() {
    let star = help("help -s '*'");
    let empty = help("help -s ''");
    assert_eq!(star.rc, 0);
    assert_eq!(empty.rc, 0);
    assert_eq!(selected(&star.out), selected(&empty.out));
    assert_eq!(selected(&star.out).len(), 69);
}

#[test]
fn multiple_patterns_each_select() {
    let r = help("help -s echo printf");
    assert_eq!(r.rc, 0);
    assert_eq!(selected(&r.out), names(&["echo", "printf"]));
}

#[test]
fn literal_nonpatterns_match_nothing() {
    for pat in ["a|b", "echo ", "!(e)"] {
        let r = help(&format!("help -s '{pat}'"));
        assert_eq!(r.rc, 1, "{pat}");
        assert!(selected(&r.out).is_empty(), "{pat}");
    }
}

#[test]
fn desc_form_for_literal_pattern() {
    let r = help("help -d echo");
    assert_eq!(r.rc, 0);
    assert_eq!(r.out, "echo - Write arguments to the standard output.\n");
}
