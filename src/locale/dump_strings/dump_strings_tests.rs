// rubash#1977: the collector behind -D / --dump-strings /
// --dump-po-strings. Expectations measured against GNU bash
// 5.3.20 running the same inputs (the recognition matrix was
// first probed case-by-case for the niubash host implementation
// this code descends from; the ${...} and arithmetic classes are
// the widenings the GNU probes forced).
fn dumped(input: &str) -> Vec<(usize, String)> {
    let mut strings = Vec::new();
    super::collect_locale_strings(input, 1, &mut strings);
    strings
}

fn bodies(input: &str) -> Vec<String> {
    dumped(input).into_iter().map(|(_, body)| body).collect()
}

#[test]
fn recognition_matches_gnu_word_lexer() {
    assert_eq!(bodies("echo $\"plain\""), vec!["plain"]);
    assert_eq!(bodies("echo a$\"mid\"dle"), vec!["mid"]);
    assert_eq!(bodies("x=$\"assign.rhs\""), vec!["assign.rhs"]);
    assert_eq!(bodies("echo $\"one\" $\"two\""), vec!["one", "two"]);
    assert_eq!(bodies("echo $\"a\"$\"b\""), vec!["a", "b"]);
    assert!(bodies("# comment with $\"in.comment\" text").is_empty());
    assert!(bodies("echo '$\"single.quoted\" not locale'").is_empty());
    assert!(bodies("echo \"$\"dqp\" tail\"").is_empty());
    assert!(bodies("echo \"a$\"b\"c\"").is_empty());
    assert!(bodies("echo `echo $\"in.backtick\"`").is_empty());
    assert!(bodies("echo \\$\"escaped.dollar\"").is_empty());
    assert_eq!(
        bodies("cat <<EOF\nheredoc body with $\"in.heredoc\"\nEOF\necho $\"after\""),
        vec!["after"]
    );
}

#[test]
fn escapes_stay_raw_and_newlines_stay_in_the_body() {
    // locale.c locale_expand printf("\"%s\"\n", temp) with temp a
    // verbatim copy of the body.
    assert_eq!(
        bodies("echo $\"esc \\\"q1\\\" q2\""),
        vec!["esc \\\"q1\\\" q2"]
    );
    assert_eq!(
        bodies("echo $\"tail.backslash\\\\\""),
        vec!["tail.backslash\\\\"]
    );
    assert_eq!(bodies("echo $\"multi\nline\""), vec!["multi\nline"]);
}

#[test]
fn command_substitutions_are_relexed() {
    assert_eq!(bodies("echo $(echo $\"in.comsub\")"), vec!["in.comsub"]);
    assert_eq!(
        bodies("echo pre$(echo $\"midcomsub\")post"),
        vec!["midcomsub"]
    );
    assert_eq!(
        bodies("echo \"$(echo $\"quotedcomsub\")\""),
        vec!["quotedcomsub"]
    );
    assert_eq!(
        bodies("echo $(( $(echo $\"arithcomsub\") + 1 ))"),
        vec!["arithcomsub"]
    );
}

#[test]
fn dollar_brace_bodies_dump() {
    // GNU 5.3.20: expansion words inside ${...} are lexed as
    // words, so their locale strings dump.
    assert_eq!(
        bodies("echo ${x:-$\"brace.default\"}"),
        vec!["brace.default"]
    );
    assert_eq!(bodies("echo ${x-$\"brace.dash\"}"), vec!["brace.dash"]);
    assert_eq!(
        bodies("echo \"${x:-$\"quoted.default\"}\""),
        vec!["quoted.default"]
    );
    assert_eq!(bodies("echo ${x##$\"pattern\"}"), vec!["pattern"]);
    assert_eq!(bodies("echo ${arr[$\"subscript\"]}"), vec!["subscript"]);
    // The unit is still skipped as a span: text after it scans on.
    assert_eq!(bodies("echo ${x} $\"after\""), vec!["after"]);
}

#[test]
fn arithmetic_text_dumps() {
    // GNU 5.3.20: $((1 + $"a")), ((y = $"b")) and $[1 + $"c"]
    // all dump the bare locale string.
    assert_eq!(bodies("echo $((1 + $\"arith\"))"), vec!["arith"]);
    assert_eq!(bodies("echo $[1 + $\"oldstyle\"]"), vec!["oldstyle"]);
    // A ${...} default word inside arithmetic text is lexed as a
    // word too: the walk reaches its $"..." and dumps it.
    assert_eq!(
        bodies("echo $(( ${x:-$\"arith.brace\"} + 1 ))"),
        vec!["arith.brace"]
    );
}

#[test]
fn folded_compound_bodies_dump() {
    // The lexer folds an arithmetic command and a brace group
    // into single Keyword tokens; GNU lexes their bodies, so
    // their locale strings dump (oracle-probed shapes).
    assert_eq!(bodies("((y = $\"arithcmd\"))"), vec!["arithcmd"]);
    assert_eq!(bodies("{ echo $\"brace.group\"; }"), vec!["brace.group"]);
    assert_eq!(
        bodies("f() { echo $\"in.function\"; }"),
        vec!["in.function"]
    );
    assert_eq!(
        bodies("function g { echo $\"in.function.kw\"; }"),
        vec!["in.function.kw"]
    );
    // Bare keyword tokens carry no body: nothing dumps, and the
    // words after them still scan as their own tokens.
    assert_eq!(
        bodies("if true; then echo $\"if.body\"; fi"),
        vec!["if.body"]
    );
}

#[test]
fn po_render_matches_gnu_format() {
    let render = |input: &str| {
        let strings = dumped(input);
        super::render_locale_string_dump(&strings, true, "probe.sh")
    };
    assert_eq!(
        render("echo $\"plain\""),
        "#: probe.sh:1\nmsgid \"plain\"\nmsgstr \"\"\n"
    );
    assert_eq!(
        render("echo $\"esc \\\"q1\\\" q2\""),
        "#: probe.sh:1\nmsgid \"esc \\\\\\\"q1\\\\\\\" q2\"\nmsgstr \"\"\n"
    );
    assert_eq!(
        render("echo $\"multi\nline\""),
        "#: probe.sh:1\nmsgid \"\"\n\"multi\\n\"\n\"line\"\nmsgstr \"\"\n"
    );
    // One entry per string, anchored on its own line.
    assert_eq!(
        render("echo $\"one\" $\"two\"\necho $\"three\""),
        "#: probe.sh:1\nmsgid \"one\"\nmsgstr \"\"\n\
         #: probe.sh:1\nmsgid \"two\"\nmsgstr \"\"\n\
         #: probe.sh:2\nmsgid \"three\"\nmsgstr \"\"\n"
    );
    assert_eq!(
        render("echo $\"\""),
        "#: probe.sh:1\nmsgid \"\"\nmsgstr \"\"\n"
    );
}

#[test]
fn plain_render_is_the_verbatim_body_in_quotes() {
    let strings = dumped("echo $\"a\"\necho $\"b c\"");
    assert_eq!(
        super::render_locale_string_dump(&strings, false, "probe.sh"),
        "\"a\"\n\"b c\"\n"
    );
}
