//! The platform rewrite route takes a tier-B parser AST. Keep it separate
//! from the API-only host consumer, whose parse result is a syntax view.

use rubash::api::{AstRunOutcome, Session};
use rubash::lexer::tokenize;
use rubash::parser::parse;

fn parse_line(source: &str) -> rubash::parser::Ast {
    parse(&tokenize(source))
}

#[test]
fn execute_ast_carries_completed_and_exit_classes() {
    let mut session = Session::builder().build().expect("session builds");

    // Completed: the walk settles the engine's own $?.
    assert_eq!(
        session.execute_ast(&parse_line("printf ''")),
        AstRunOutcome::Completed
    );
    assert_eq!(session.last_status(), 0);

    // A plain failing command is a Completed walk with a
    // nonzero status (the same shape a driver route reports):
    // ExitCode is the UNWIND class, not the status channel.
    assert_eq!(
        session.execute_ast(&parse_line("false")),
        AstRunOutcome::Completed
    );
    assert_eq!(session.last_status(), 1);

    // `exit N` unwinds the walk as ExitCode(N).
    assert_eq!(
        session.execute_ast(&parse_line("exit 5")),
        AstRunOutcome::ExitCode(5)
    );

    // A bare top-level `return` is GNU's usage error (return.def:
    // can only `return' from a function or sourced script) — the
    // walk completes at the builtin's status 2. The
    // [`AstRunOutcome::Return`] variant stays in the contract for
    // the nested contexts (a sourced unit's own return-catch)
    // that re-raise the unwind to their driver.
    assert_eq!(
        session.execute_ast(&parse_line("return 4")),
        AstRunOutcome::Completed
    );
    assert_eq!(session.last_status(), 2);

    // A fatal word-expansion error (the `${var:?}` class,
    // subst.c:10416-10418) ends the run: GNU's non-interactive
    // shell exits on it, so the top-level walk classifies the
    // unwind as ExitCode(1) and "after" never runs. The
    // [`AstRunOutcome::ExpansionFailure`] variant stays in the
    // contract for the nested contexts (the eval/source bodies'
    // DISCARD re-jump, evalstring.c:427-450) that re-raise the
    // expansion class to their caller.
    assert_eq!(
        session.execute_ast(&parse_line("echo ${unset_var_xyz:?boom}")),
        AstRunOutcome::ExitCode(1)
    );
    assert_eq!(
        session.last_status(),
        1,
        "the fatal expansion settles the engine's $?"
    );
}

#[test]
fn execute_ast_reports_command_not_found_as_127_at_top_level() {
    let mut session = Session::builder().build().expect("session builds");
    // The walker's top-level arm renders the diagnostic itself
    // (GNU: the shell prints `name: cmd: command not found`) and
    // keeps going at 127; the walk classifies Completed. The
    // [`AstRunOutcome::CommandNotFound`] variant stays in the
    // contract for the nested contexts that re-raise the error
    // to their caller.
    assert_eq!(
        session.execute_ast(&parse_line("definitely_not_a_command_xyz")),
        AstRunOutcome::Completed
    );
    assert_eq!(session.last_status(), 127);
}
