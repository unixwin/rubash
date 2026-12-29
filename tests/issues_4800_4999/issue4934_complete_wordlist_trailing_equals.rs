use rubash::api::{RunOptions, Session};

fn run_ok(session: &mut Session, source: &str) {
    let outcome = session
        .run(source, &RunOptions::new())
        .expect("session.run succeeds");
    assert_eq!(outcome.status, 0, "run of {source:?}");
}

fn complete_texts(session: &mut Session, line: &str) -> Vec<String> {
    let mut texts: Vec<String> = session
        .complete(line, line.len())
        .into_iter()
        .map(|candidate| candidate.text)
        .collect();
    texts.sort();
    texts
}

/// Refs #4934: static `complete -W '...'` must match against readline's empty
/// post-word-break text after a trailing unquoted `=` (and other
/// `COMP_WORDBREAKS` delimiters) rather than filtering candidates against `"="`.
#[test]
fn issue4934_static_wordlist_returns_candidates_after_trailing_equals() {
    let mut session = Session::builder().build().expect("session builds");
    run_ok(&mut session, "complete -W 'foo bar' mycmd");

    assert_eq!(
        complete_texts(&mut session, "mycmd --opt="),
        vec!["bar".to_string(), "foo".to_string()],
        "trailing unquoted `=` must yield all matching -W candidates"
    );
    assert_eq!(
        complete_texts(&mut session, "mycmd --opt=f"),
        vec!["foo".to_string()],
        "prefix after `=` still filters -W candidates"
    );
    assert_eq!(
        complete_texts(&mut session, "mycmd --opt=="),
        vec!["bar".to_string(), "foo".to_string()],
        "trailing `==` word-break run still yields -W candidates"
    );
    assert_eq!(
        complete_texts(&mut session, "mycmd host:"),
        vec!["bar".to_string(), "foo".to_string()],
        "trailing `:` word-break char behaves like `=`"
    );
}

/// Refs #4934: preserve GNU bash's `=value` candidate behavior (which inserts
/// after `=` to yield `--opt==value`), quoted `=` word content, and custom
/// `COMP_WORDBREAKS` without `=`.
#[test]
fn issue4934_static_wordlist_preserves_equals_value_quotes_and_custom_wordbreaks() {
    // `=value` exact form: candidate stays `=value` (GNU inserts after `=`).
    let mut session = Session::builder().build().expect("session builds");
    run_ok(&mut session, "complete -W '=value' mycmd");
    assert_eq!(
        complete_texts(&mut session, "mycmd --opt="),
        vec!["=value".to_string()],
        "`=value` candidate must survive after trailing `=`"
    );

    // Quoted `=` is word content, not a word break.
    let mut quoted = Session::builder().build().expect("session builds");
    run_ok(&mut quoted, "complete -W '=val foo' mycmd");
    assert_eq!(
        complete_texts(&mut quoted, "mycmd '='"),
        vec!["=val".to_string()],
        "quoted `'='` must filter by `=` rather than acting as a word break"
    );

    // Removing `=` from COMP_WORDBREAKS makes `--opt=` part of the current word.
    let mut custom = Session::builder()
        .env("COMP_WORDBREAKS", " ")
        .build()
        .expect("session builds");
    run_ok(&mut custom, "complete -W '--opt=foo --opt=bar foo' mycmd");
    assert_eq!(
        complete_texts(&mut custom, "mycmd --opt="),
        vec!["--opt=bar".to_string(), "--opt=foo".to_string()],
        "without `=` in COMP_WORDBREAKS, `--opt=` filters as a full prefix"
    );
}
