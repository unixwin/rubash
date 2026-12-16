//! rubash#4440 — exported-function import: a child shell failed to
//! re-parse the serialized body of a function whose body contains a
//! command substitution holding a `case` whose SUBJECT is built from
//! an operator expansion or adjacent expansions
//! (`${_Msh_mTo_d+d}${_Msh_mTo_F+F}` in modernish's `mktemp`):
//!
//! ```text
//! rubash: mktemp: line 134: syntax error near unexpected token `;;'
//! rubash: error importing function definition for `mktemp'
//! ```
//!
//! The command-substitution extent scan (lexer skip machine and the
//! parser's word scan) meets the subject as several word fragments:
//! the first rides `completing_after_case` into stage 2 (awaiting
//! `in`), and the remaining fragments reset the stage, so `in` never
//! armed the pattern region and the first pattern `)` closed the
//! substitution early, stranding the clause's `;;` outside it.
//! GNU bash 5.3.20 imports such functions silently; expectations
//! below were verified against it.

#![cfg(unix)]

use std::path::PathBuf;
use std::process::Command;

fn tempdir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rubash4440-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create tempdir");
    dir
}

fn run_parent(parent_src: &str) -> (String, String, Option<i32>) {
    let dir = tempdir("parent");
    std::fs::write(dir.join("parent.sh"), parent_src).expect("write parent");
    let exe = env!("CARGO_BIN_EXE_rubash");
    let output = Command::new(exe)
        .current_dir(&dir)
        .arg("parent.sh")
        .env("SELF", exe)
        .output()
        .expect("run rubash");
    let result = (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
        output.status.code(),
    );
    let _ = std::fs::remove_dir_all(&dir);
    result
}

/// The modernish shape: assignment-prefix + comsub + case with an
/// operator-expansion subject, defined in a script file, exported,
/// imported and executed by a child shell.
#[test]
fn child_imports_function_with_comsub_case_operator_subject() {
    let (stdout, stderr, code) = run_parent(
        "f() {\n\
         \tREPLY=\n\
         \tREPLY=$REPLY$(\n\
         \t\tIFS=''\n\
         \t\tcase ${1+d}${2+F} in\n\
         \t\t( dF )\techo BOTH ;;\n\
         \t\t( d )\techo DONLY ;;\n\
         \t\t( * )\techo OTHER ;;\n\
         \t\tesac\n\
         \t)\n\
         \techo \"[$REPLY]\"\n\
         }\n\
         export -f f\n\
         \"$SELF\" -c 'f x; f x y'\n",
    );
    assert_eq!(stderr, "", "stderr: {stderr}");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "[DONLY]\n[BOTH]\n");
}

/// Adjacent plain expansions as the case subject inside a comsub.
#[test]
fn child_imports_function_with_comsub_case_adjacent_subject() {
    let (stdout, stderr, code) = run_parent(
        "g() {\n\
         \tx=$(case ${1}${2} in\n\
         \t( ab )\techo AB ;;\n\
         \t( * )\techo OTHER ;;\n\
         \tesac)\n\
         \techo \"<$x>\"\n\
         }\n\
         export -f g\n\
         \"$SELF\" -c 'g a b; g a c'\n",
    );
    assert_eq!(stderr, "", "stderr: {stderr}");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "<AB>\n<OTHER>\n");
}

/// rubash#4449 (CodeRabbit Major pair on the #4440 fix): a process
/// substitution in the case SUBJECT inside a command substitution.
/// The procsub's `(` opens a body paren while the preamble stage is
/// held at 2; its `)` belongs to that pending opener, not to the
/// substitution — the extent scanners (lexer skip machine and the
/// parser's extractor) must not let the stage-1|2 close disjunct fire
/// while a body paren is pending. GNU bash 5.3.20 runs every form
/// below to `ok`.
#[test]
fn comsub_case_subject_with_input_procsub() {
    let (stdout, stderr, code) = run_parent(
        "v=$(case a-b<(printf x) in (*) echo ok;; *) echo no;; esac)\n\
         echo \"A=$v\"\n",
    );
    assert_eq!(stderr, "", "stderr: {stderr}");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "A=ok\n");
}

/// Output process substitution as part of the case subject.
#[test]
fn comsub_case_subject_with_output_procsub() {
    let (stdout, stderr, code) = run_parent(
        "v=$(case a-b>(cat >/dev/null) in (*) echo ok;; *) echo no;; esac)\n\
         echo \"C=$v\"\n",
    );
    assert_eq!(stderr, "", "stderr: {stderr}");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "C=ok\n");
}

/// The procsub body itself contains a nested command substitution;
/// the inner `)`s must not disturb the subject scan either.
#[test]
fn comsub_case_subject_procsub_with_nested_comsub() {
    let (stdout, stderr, code) = run_parent(
        "v=$(case a<(echo $(printf y)) in (*) echo ok;; *) echo no;; esac)\n\
         echo \"D=$v\"\n",
    );
    assert_eq!(stderr, "", "stderr: {stderr}");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "D=ok\n");
}

/// The same shape inside a function body defined and called in one
/// shell (the body-extent re-scan path). The env-import variant is
/// deliberately not pinned: the export serializer rewrites `( * )`
/// to a bare `*)` on the subject line, and that layout trips a
/// separate defect that reproduces identically on master (bare
/// first pattern after a procsub-bearing subject is misjudged as an
/// unclosed substitution) — independent of the two Major sites.
#[test]
fn function_body_with_comsub_case_procsub_subject() {
    let (stdout, stderr, code) = run_parent(
        "f() {\n\
         \tx=$(case a-b<(printf z) in\n\
         \t( * )\techo ok ;;\n\
         \t* )\techo no ;;\n\
         \tesac)\n\
         \techo \"<$x>\"\n\
         }\n\
         f\n",
    );
    assert_eq!(stderr, "", "stderr: {stderr}");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "<ok>\n");
}

/// rubash#4464: bare `*)` first clause after a procsub-bearing case subject
/// inside a command substitution (including exported-function re-import, where
/// the serializer rewrites `( * )` to bare `*)`).
#[test]
fn comsub_case_procsub_subject_with_bare_first_pattern() {
    let (stdout, stderr, code) = run_parent(
        "x=$(case a-b<(printf z) in *) echo ok ;; *) echo no ;; esac)\n\
         echo \"<$x>\"\n",
    );
    assert_eq!(stderr, "", "stderr: {stderr}");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "<ok>\n");
}

#[test]
fn exported_function_comsub_case_procsub_subject_bare_pattern() {
    let (stdout, stderr, code) = run_parent(
        "f() {\n\
         \tx=$(case a-b<(printf z) in\n\
         \t( * )\techo ok ;;\n\
         \t* )\techo no ;;\n\
         \tesac)\n\
         \techo \"<$x>\"\n\
         }\n\
         export -f f\n\
         \"$SELF\" -c 'f'\n",
    );
    assert_eq!(stderr, "", "stderr: {stderr}");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "<ok>\n");
}

// --- rubash#4440 follow-up: the eval'd-definition route -------------
//
// GNU validates a `$(` body during the eval string's own yyparse
// (parse.y:4519 arms shell_eof_token, parse.y:4549-4555 the body's
// yyparse verdict, parse.y:4588-4596 jumps FORCE_EOF), so a token
// error inside a CLOSED substitution body in an eval'd definition
// kills the shell with status 1 before anything executes. Rubash's
// parse recorded the error as a marker node inside the body and ran
// the unit: the definition was accepted with the marker riding as a
// literal assignment, `export -f` serialized that text verbatim, and
// every child shell failed the import re-parse. GNU 5.3.20
// expectations below; the diagnostic keeps the repo-wide
// caller-continued eval line convention (rubash#3605) and the 5.3
// "while looking for matching" suffix (rubash#3405).

/// A closed-comsub body token error inside an eval'd definition is
/// refused: the diagnostic prints, the shell exits 1, and nothing
/// after the eval runs (`type f` finds nothing).
#[test]
fn eval_refuses_definition_with_comsub_body_parse_error() {
    let (stdout, stderr, code) = run_parent(
        "eval 'f () { X=$(case $2 in b) [[ a == a ]] xyz echo yes || echo no;; esac); }'\n\
         type f\n\
         echo unreached\n",
    );
    assert_eq!(code, Some(1), "stderr: {stderr}");
    assert_eq!(stdout, "", "stdout: {stdout}");
    assert!(
        stderr.contains(
            "eval: line 1: syntax error near unexpected token `xyz' while looking for matching `)'"
        ),
        "stderr: {stderr}"
    );
    assert!(
        stderr
            .contains("`f () { X=$(case $2 in b) [[ a == a ]] xyz echo yes || echo no;; esac); }'"),
        "stderr: {stderr}"
    );
}

/// The #4440 end-to-end: the same poisoned definition followed by
/// `export -f` and a child invocation. The eval aborts the script
/// before the export can materialize a body the child cannot parse;
/// GNU behaves the same (verified: exit 1, no output, nothing after
/// the eval).
#[test]
fn eval_poisoned_export_never_reaches_child() {
    let (stdout, stderr, code) = run_parent(
        "eval 'f () { X=$(case $2 in b) [[ a == a ]] xyz echo yes;; esac); }'\n\
         export -f f\n\
         \"$SELF\" -c 'f b'\n",
    );
    assert_eq!(code, Some(1), "stderr: {stderr}");
    assert_eq!(stdout, "", "stdout: {stdout}");
    assert!(
        stderr.contains("syntax error near unexpected token `xyz'"),
        "stderr: {stderr}"
    );
}

/// A multi-line eval string takes the grouped route; the body error
/// on the string's second line still refuses the definition and
/// kills the shell before the trailing line runs. The offending-line
/// echo names the eval string's own physical line.
#[test]
fn eval_grouped_route_refuses_definition_with_comsub_body_error() {
    let (stdout, stderr, code) = run_parent(
        "eval 'f () {\n\
         \t  X=$(case $2 in b) [[ a == a ]] xyz echo yes;; esac)\n\
         }'\n\
         echo after\n",
    );
    assert_eq!(code, Some(1), "stderr: {stderr}");
    assert_eq!(stdout, "", "stdout: {stdout}");
    assert!(
        stderr.contains("syntax error near unexpected token `xyz'"),
        "stderr: {stderr}"
    );
    assert!(
        stderr.contains("X=$(case $2 in b) [[ a == a ]] xyz echo yes;; esac)'"),
        "stderr: {stderr}"
    );
}

/// Control: a VALID comsub inside an eval'd definition still defines,
/// exports, and the child shell imports and runs it — the screen must
/// only refuse bodies whose parse actually failed.
#[test]
fn eval_valid_comsub_function_exports_and_imports() {
    let (stdout, stderr, code) = run_parent(
        "eval 'f () { X=$(case $2 in b) echo bb;; *) echo other;; esac); echo \"[$X]\"; }'\n\
         export -f f\n\
         \"$SELF\" -c 'f x b; f x c'\n",
    );
    assert_eq!(stderr, "", "stderr: {stderr}");
    assert_eq!(code, Some(0));
    assert_eq!(stdout, "[bb]\n[other]\n");
}
