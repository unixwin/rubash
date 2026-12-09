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
