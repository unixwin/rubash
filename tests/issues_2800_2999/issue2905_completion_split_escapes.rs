//! Issue rubash#2905 regression: the completion word split
//! ignored backslash escapes and quoted spans.
//!
//! `tokenize_completion_region` split the command segment purely
//! on whitespace and COMP_WORDBREAKS runs, so an escaped space
//! still separated: `f a\ b/` tokenized as [f, a\, b/], giving
//! COMP_WORDS=[f a\ b/] with COMP_CWORD=2 and a current word of
//! `b/`. bash-completion's `_comp_get_words` then computed
//! cur=`b/`, `_comp_compgen_filedir` found no such directory, and
//! every completion over an escaped or quoted word came back
//! empty — a top cluster in the bash-completion suite rerun
//! (514 pass / 1207 fail on master).
//!
//! GNU ownership: subst.c split_at_delims (via pcomplete.c
//! command_line_to_word_list) builds the word list with quoting
//! honored — an escaped or quoted wordbreak character does not
//! end the word, and the quote characters stay in the word text.
//! Oracle: GNU bash 5.3.20 on a real pty, `complete -F` echoing
//! COMP_WORDS/COMP_CWORD (interactive probes, 2026-12-09):
//! - `f a\ b/` -> WORDS=[f, a\ b/], CWORD=1, cur text `a\ b/`
//! - `f "a b` -> WORDS=[f, "a b], CWORD=1
//!
//! The pre-#2905 shapes pinned by rubash#2578 must keep holding
//! (`foo a=b` -> [foo a = b]).

use rubash::executor::Executor;
use rubash::lexer::tokenize;
use rubash::parser::parse;

fn run_script(executor: &mut Executor, script: &str) {
    let tokens = tokenize(script);
    let ast = parse(&tokens);
    let result = executor.execute_ast(&ast);
    assert!(result.is_ok(), "script failed: {script:?} -> {result:?}");
}

fn probe_words(line: &str, cursor: usize) -> String {
    let mut executor = Executor::new();
    run_script(
        &mut executor,
        r#"_p() { COMPREPLY=("${COMP_WORDS[*]}|${COMP_CWORD}|${COMP_WORDS[COMP_CWORD]}"); }
           complete -F _p f"#,
    );
    executor.complete_line(line, cursor).join("\n")
}

#[test]
fn issue_2905_escaped_space_stays_in_word() {
    // GNU: [f, a\ b/], CWORD=1, current word is the whole token.
    assert_eq!(probe_words("f a\\ b/", 7), "f a\\ b/|1|a\\ b/");
}

#[test]
fn issue_2905_escaped_space_word_with_tail() {
    // Words after the cursor are present (rubash#2726) and the
    // escaped word is still one word.
    assert_eq!(probe_words("f a\\ b/ rest", 7), "f a\\ b/ rest|1|a\\ b/");
}

#[test]
fn issue_2905_unterminated_double_quote_groups() {
    // GNU: the quoted span is one word, quote character retained.
    assert_eq!(probe_words("f \"a b", 6), "f \"a b|1|\"a b");
}

#[test]
fn issue_2905_single_quoted_span_groups() {
    assert_eq!(probe_words("f 'a b' x", 7), "f 'a b' x|1|'a b'");
}

#[test]
fn issue_2905_wordbreak_split_unchanged() {
    // The rubash#2578 pinned shape: `=` still splits.
    let mut executor = Executor::new();
    run_script(
        &mut executor,
        r#"_p() { COMPREPLY=("${COMP_WORDS[*]}|${COMP_CWORD}"); }
           complete -F _p foo"#,
    );
    assert_eq!(
        executor.complete_line("foo a=b", 7).join("\n"),
        "foo a = b|3"
    );
}
