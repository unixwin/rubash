use super::dollar_command_substitution;

/// The extracted body of the `$(...)` at the start of `word`,
/// when the extractor finds one.
fn extract(word: &str) -> Option<String> {
    let chars: Vec<char> = word.chars().collect();
    dollar_command_substitution(&chars, 0).map(|(node, _)| node.source)
}

// The three trigger predicates of the in-field unclosed-case
// reclassification (GNU parse.y:4519-4521: `)` is the
// substitution's shell_eof_token when it cannot be a case token).

/// (a) Armed-but-empty pattern region: a clause terminator
/// re-arms the region with no pattern content yet; the `)` there
/// closes the substitution, truncating the body for the body
/// parser's grammar verdict (GNU: syntax error, -c 127).
#[test]
fn reclassifies_armed_empty_region_after_clause_terminator() {
    assert_eq!(
        extract("$(case x in a) echo;; )").as_deref(),
        Some("case x in a) echo;; ")
    );
}

/// (b) The `)` glued to the `in` word itself.
#[test]
fn reclassifies_paren_glued_to_in() {
    assert_eq!(extract("$(case x in)").as_deref(), Some("case x in"));
}

/// (c) The `)` glued to the case subject (no `in` seen yet).
#[test]
fn reclassifies_paren_glued_to_subject() {
    assert_eq!(extract("$(case x)").as_deref(), Some("case x"));
}

// Four non-trigger controls: the `)` belongs to the case, and
// the extractor must not truncate the body at the preamble.

/// Pattern content seen: the `)` closes the pattern list and
/// the body scan completes over the whole body.
#[test]
fn keeps_pattern_content_close() {
    assert_eq!(
        extract("$(case x in a) echo hi;; esac)").as_deref(),
        Some("case x in a) echo hi;; esac")
    );
}

/// A subshell clause body: the pattern `)` still belongs to
/// the case even though a command-position `(` follows it.
#[test]
fn keeps_subshell_body_shape() {
    assert_eq!(
        extract("$(case x in a) (echo ok);; esac)").as_deref(),
        Some("case x in a) (echo ok);; esac")
    );
}

/// Empty case: `esac` is the case's own close; the extractor
/// must never truncate at `in`. With the pattern region armed at
/// the `in` token (GNU special_case_tokens rule 6,
/// parse.y:3369-3386 — rubash#3756), `esac` is recognized as the
/// case close and the body scan completes over the whole span;
/// before that the unarmed region made this scan run off the end
/// and answer None (the tokeniser still owns the shape and the
/// executed result is identical: `echo $(case x in esac)`,
/// `x=$(case x in esac); echo $?` and the `v=… w=…` sibling form
/// are byte-identical to GNU 5.3.20).
#[test]
fn keeps_empty_case_esac_shape() {
    assert_eq!(
        extract("$(case x in esac)").as_deref(),
        Some("case x in esac")
    );
}

/// A parenthesised pattern list: its `)` is the case's, and
/// the body scan completes normally.
#[test]
fn keeps_nested_pattern_parens() {
    assert_eq!(
        extract("$(case x in (a) echo;; esac)").as_deref(),
        Some("case x in (a) echo;; esac")
    );
}

/// Space variant: `in` completes at the separating space, whose
/// completion destroys the stage/region state the glued
/// predicates judge by; the completion latch in the arm's
/// bookkeeping carries the fact to the `)` (GNU: syntax error,
/// -c 127). Pattern content after a spaced `in` clears the
/// latch again: the `)` after `a` is the pattern closer.
#[test]
fn reclassifies_space_variant_via_completion_latch() {
    assert_eq!(extract("$(case x in )").as_deref(), Some("case x in "));
    assert_eq!(extract("$(case x in a)"), None);
}

/// rubash#3605 run-comsub-posix: an unquoted nested `$(` inside a
/// case body is a complete word unit (GNU parse.y:4173 hands the
/// span to parse_comsub atomically), never fed char-by-char to the
/// case word machine — otherwise the inner `)` hits the glued-paren
/// close predicate (rubash#2789) and truncates the body at
/// `case $(ls`.
#[test]
fn keeps_comsub_case_subject() {
    // `esac` right after `in` stays the empty-case shape
    // (keeps_empty_case_esac_shape), comsub subject or not.
    assert_eq!(
        extract("$(case $(ls) in esac)").as_deref(),
        Some("case $(ls) in esac")
    );
    for w in [
        "$(case $(ls) in *) echo ok;; esac)",
        "$(case a$(ls)b in *) echo ok;; esac)",
        "$(case $((1)) in *) echo ok;; esac)",
        "$(case $(case q in q) echo qq;; esac) in qq) echo n;; esac)",
        "$(if $(echo true); then echo ok; fi)",
        "$(for i in $(echo a b); do echo x; done)",
    ] {
        let inner = &w[2..w.len() - 1];
        assert_eq!(extract(w).as_deref(), Some(inner), "input: {w}");
    }
}

/// rubash#4440: a case subject built from an operator expansion
/// or adjacent expansions is ONE word token that completes in
/// several fragments (`${a+b}`, `${a}${b}`, `x${a-b}`). The
/// first fragment's completion rides completing_after_case into
/// stage 2 (awaiting `in`); the remaining fragments must not
/// reset the stage, or `in` never arms the pattern region, the
/// first pattern `)` truncates the body at the subject, and the
/// stranded clause `;;` fails the re-parse when an exported
/// function carrying this shape (modernish's `mktemp`) is
/// imported by a child shell.
#[test]
fn keeps_comsub_case_subject_with_expansion_fragments() {
    for w in [
        "$(case ${a+b} in d) echo hi;; esac)",
        "$(case ${a-b} in d) echo hi;; esac)",
        "$(case ${a:+b} in *) echo ok;; esac)",
        "$(case ${a}${b} in d) echo hi;; esac)",
        "$(case ${a+b}${c+d} in d) echo hi;; esac)",
        "$(case x${a+b} in d) echo hi;; esac)",
        "$(case a-b<(printf z) in *) echo ok ;; *) echo no ;; esac)",
        "$(case a-b>(cat >/dev/null) in *) echo ok ;; *) echo no ;; esac)",
        "$(case a<(echo $(printf y)) in *) echo ok ;; *) echo no ;; esac)",
    ] {
        let inner = &w[2..w.len() - 1];
        assert_eq!(extract(w).as_deref(), Some(inner), "input: {w}");
    }
}
