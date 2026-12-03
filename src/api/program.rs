//! The parsed-program route of the Session API (rubash#2376): parse
//! once, inspect, run — with the run's verdict reported through the
//! contract's one error channel.
//!
//! Before this module, the only way for a host to execute a unit it
//! had parsed itself was the tier-C seam: build the internal `Ast`,
//! call `executor_mut().execute_ast(&ast)`, and match the engine's
//! `ExecuteError` variants by hand (`ExitCode`, `SigintUnwind`,
//! `FatalFunctionError`, ...). That made two error channels — the
//! contract's [`RunOutcome`](super::RunOutcome) for source text, the
//! engine's private variants for parsed units — and every host that
//! took the second one re-derived the reader's verdicts (exit jump
//! vs signal DISCARD vs parse abort) the engine's drivers already
//! compute.
//!
//! [`Program`] closes that: [`Session::parse_program`] produces one,
//! [`Session::run_program`] executes it and settles the result with
//! the source driver's own unit catch (`script_driver::
//! settle_unit_result`), so the outcome is the same
//! [`RunOutcome`](super::RunOutcome) value a [`Session::run`] of the
//! same text reports — flow, classification and diagnostics — and no
//! `ExecuteError` crosses the boundary.
//!
//! Tiering. A program's read face is tier B, the same owned syntax
//! view [`Session::parse`] produces ([`Program::syntax`]); the
//! internal `Ast` stays outside tier A (design Q4). The transform
//! route — a host that rewrites the tree between parse and run — is
//! served by the explicitly tier-C accessors ([`Program::from_ast`],
//! [`Program::ast`], [`Program::ast_mut`], [`Program::into_ast`]):
//! the tree's shape carries no stability promise, but the run of a
//! transformed tree no longer needs the executor seam, so the
//! error channel is unified even for that route.
//!
//! [`Session::parse`]: super::Session::parse
//! [`Session::parse_program`]: super::Session::parse_program
//! [`Session::run_program`]: super::Session::run_program
//! [`Session::run`]: super::Session::run

use super::syntax::SyntaxView;
use crate::parser::Ast;

/// One parsed unit, ready to run on a session (rubash#2376).
///
/// Produced by [`Session::parse_program`](super::Session::parse_program)
/// (a syntax error fails the parse, exactly as
/// [`Session::parse`](super::Session::parse) fails it) or, on the
/// tier-C transform route, by [`Program::from_ast`]. Running it is
/// [`Session::run_program`](super::Session::run_program). A program
/// is plain owned data: it holds no session state, so it can be
/// kept, cloned, and run more than once — each run executes the tree
/// against the session's state at that moment, exactly as a second
/// `eval` of the same text would.
#[derive(Debug, Clone)]
pub struct Program {
    ast: Ast,
    source_name: Option<String>,
    text: Option<String>,
}

impl Program {
    pub(crate) fn parsed(ast: Ast, source_name: Option<&str>, text: &str) -> Program {
        Program {
            ast,
            source_name: source_name.map(str::to_string),
            text: Some(text.to_string()),
        }
    }

    /// The owned syntax view of the program (tier B; design Q4): the
    /// same view [`Session::parse`](super::Session::parse) returns
    /// for the same text, rendered from this program's tree at the
    /// moment of the call — after a tier-C transform it describes the
    /// transformed tree.
    pub fn syntax(&self) -> SyntaxView {
        SyntaxView::from_ast(self.source_name.as_deref().unwrap_or(""), &self.ast)
    }

    /// The source name the program was parsed under, if any: the
    /// identity a run reports on its diagnostics unless the run's
    /// own [`RunOptions::source_name`](super::RunOptions) overrides
    /// it.
    pub fn source_name(&self) -> Option<&str> {
        self.source_name.as_deref()
    }

    /// The source text the program was parsed from, when it came
    /// from [`Session::parse_program`](super::Session::parse_program)
    /// (`None` for a [`Program::from_ast`] tree, which has no text).
    /// It is the text the session's event observer sees for a run of
    /// this program.
    pub fn source_text(&self) -> Option<&str> {
        self.text.as_deref()
    }

    /// **Tier C.** Wrap a tree the host built or transformed itself.
    /// The tree is executed as given — parse-error nodes included,
    /// which report and abort their unit when reached, as the
    /// reader's would. Outside the tier-A stability promise: the
    /// `Ast` shape may change between minor versions (it is the
    /// recorded remainder of the consumption audit's §3.2
    /// parse→transform→execute gap, the same class as
    /// [`Session::executor`](super::Session::executor)).
    pub fn from_ast(ast: Ast) -> Program {
        Program {
            ast,
            source_name: None,
            text: None,
        }
    }

    /// **Tier C.** The program's tree, read-only (see
    /// [`Program::from_ast`] for the tier's terms).
    pub fn ast(&self) -> &Ast {
        &self.ast
    }

    /// **Tier C.** The program's tree, for a host transform between
    /// parse and run (see [`Program::from_ast`] for the tier's terms).
    /// The program's source text, when it has one, is unchanged by a
    /// transform: it stays the text the unit was parsed from.
    pub fn ast_mut(&mut self) -> &mut Ast {
        &mut self.ast
    }

    /// **Tier C.** Take the tree out of the program (see
    /// [`Program::from_ast`] for the tier's terms).
    pub fn into_ast(self) -> Ast {
        self.ast
    }
}
