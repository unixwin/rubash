//! Evaluation and write-back (debugger design 5.3/7.4/7.5/7.6;
//! PLAN row 8, WP-7).
//!
//! This module is the single owner of the debugger's evaluation
//! power rules — the same rules the section 5.5 capability face
//! and the section 6.3 diagnostic face speak in. No frontend and
//! no session-layer code builds a second rule set: a frontend
//! translates its input into an [`EvaluationRequest`], the
//! executor's consult-side machinery (in `executor::trap_exec`)
//! executes it through this module's classification, and the
//! [`EvaluationOutcome`] installed on the session is the only
//! result a frontend renders.
//!
//! The power rule (design 5.3/7.5):
//!
//! - **Explicit** evaluation — text the user actively typed at the
//!   debug console (`print`, `eval`) — is full power. A single
//!   expansion is expanded by the engine's own word expansion; a
//!   command list is executed by the engine's own execution, in
//!   the stopped frame, with the DEBUG path suppressed for its
//!   duration exactly as breakpoint conditions are (5.3).
//! - **Implicit** evaluation — hover, watch expressions, automatic
//!   display: anything the user did not just type — is strict.
//!   The text must be exactly one expansion, and that expansion
//!   must pass the whitelist in [`check_implicit`]. A rejected
//!   form is *skipped and marked*, never executed: the outcome
//!   carries the rejection as a section 6.3 diagnostic.
//!
//! Write-back (7.6) has no channel of its own here, by design:
//! an explicit evaluation whose text is an assignment *is* the
//! write-back, executed through the engine's real assignment
//! machinery, so attributes, array semantics, nameref resolution
//! and scope rules are the debuggee's own. Readonly and dynamic
//! names refuse exactly as the real path refuses them; the refusal
//! is the answer. Nothing in this module writes a variable.
//!
//! How the whitelist inspects (7.5: "parse with the engine's own
//! parser, inspect the AST, never regex"): the fragment is parsed
//! by the engine's parser and the command-level AST answers the
//! structural questions (one command, no connectors, no
//! assignments, no redirections, one word; process substitutions
//! and extglob patterns are parser records). Inside the one word,
//! this engine's parser deliberately keeps no expansion inventory
//! (the word records are zero-reader empties — see
//! `parser::assignment`); expansions are decomposed by the
//! expander at expansion time. The word walk below therefore
//! classifies expansion *spans* with the parser's own matched-pair
//! discipline (`parser::pathname_pattern::skip_nested_expansion`)
//! and the parser's own operator classification: parameter
//! operators by the subst.c operator classes the design lists,
//! arithmetic bodies by `parser::arithmetic_command`'s operator
//! scan — the same scan the `(( ))` command metadata is built
//! with, so the checker and the engine can never disagree about
//! what an assignment or update operator is.

use crate::parser::Ast;

mod types;
pub use types::{
    DiagnosticKind, EvaluationDiagnostic, EvaluationOutcome, EvaluationRequest, EvaluationResult,
    PowerMode, RejectionKind, WhitelistRejection,
};

/// Whether the parsed fragment is a compound or connected form
/// rather than one simple command.
fn is_compound_or_connected(cmd: &crate::parser::CommandNode) -> bool {
    cmd.pipe.is_some()
        || cmd.background
        || cmd.and_or.is_some()
        || cmd.inverted
        || cmd.subshell
        || cmd.subshell_end
        || cmd.pipeline_command.is_some()
        || cmd.and_or_list.is_some()
        || cmd.time_command.is_some()
        || cmd.background_command.is_some()
        || cmd.inverted_command.is_some()
        || cmd.for_command.is_some()
        || cmd.arithmetic_command.is_some()
        || cmd.if_command.is_some()
        || cmd.loop_command.is_some()
        || cmd.conditional_command.is_some()
        || cmd.subshell_command.is_some()
        || cmd.case_command.is_some()
        || cmd.select_command.is_some()
        || cmd.function_command.is_some()
        || cmd.brace_group.is_some()
        || cmd.coproc_command.is_some()
}

/// Whether the parsed fragment carries any redirection (a bare
/// redirection can create or truncate a file, so it is neither
/// an expansion nor a read).
fn has_redirection(cmd: &crate::parser::CommandNode) -> bool {
    !cmd.redirects.is_empty()
        || cmd.redirect_in.is_some()
        || cmd.redirect_out.is_some()
        || cmd.append.is_some()
        || cmd.redirect_err.is_some()
        || cmd.redirect_err_append.is_some()
        || cmd.heredoc.is_some()
        || !cmd.heredoc_redirects.is_empty()
        || cmd.here_string.is_some()
}

/// The structural shape both power rules share: exactly one
/// simple command of exactly one word, with no assignments and
/// no redirections. Returns the word (in the form the engine's
/// execution itself feeds to word expansion) when the fragment
/// has that shape.
///
/// This is a shape test only — it judges no power. The implicit
/// whitelist layers its classification on top of it; explicit
/// `print` routes through it to word expansion and everything
/// else to command execution.
pub fn single_expansion_word(ast: &Ast) -> Option<&str> {
    if ast.commands.len() != 1 {
        return None;
    }
    let cmd = &ast.commands[0];
    if !cmd.assignments.is_empty()
        || !cmd.compound_assignments.is_empty()
        || !cmd.array_element_assignments.is_empty()
        || has_redirection(cmd)
        || is_compound_or_connected(cmd)
        || cmd.words.len() != 1
    {
        return None;
    }
    cmd.words.first().map(String::as_str)
}

/// The raw source spelling of the fragment's single word (the
/// text the whitelist walks; the parsed `words` form carries the
/// lexer's in-band quote markers, the metadata `raw` is the text
/// as typed).
fn single_word_raw(ast: &Ast) -> Option<&str> {
    let cmd = ast.commands.first()?;
    match cmd.word_metadata.first() {
        Some(meta) if meta.word_index == 0 => Some(meta.raw.as_str()),
        _ => cmd.words.first().map(String::as_str),
    }
}

/// The implicit whitelist (design 7.5): the fragment must be one
/// expansion of a read-only form. On success, returns the word
/// to expand (the same string [`single_expansion_word`] yields).
/// On failure, the rejection names the first offending form —
/// the evaluation is skipped, never executed.
///
/// Allowed: plain and positional parameters, array subscripts,
/// `${!x}` indirection, casemod, `${x@Q}` and the other `@`
/// transforms, pattern and substring operations, assignment-free
/// arithmetic — including those forms nested inside an allowed
/// form's operand. Rejected: everything in [`RejectionKind`].
pub fn check_implicit<'a>(ast: &'a Ast, source_text: &str) -> Result<&'a str, WhitelistRejection> {
    if ast.commands.len() != 1 {
        return Err(WhitelistRejection::new(
            RejectionKind::NotOneExpansion,
            source_text.trim(),
        ));
    }
    let cmd = &ast.commands[0];
    if !cmd.assignments.is_empty()
        || !cmd.compound_assignments.is_empty()
        || !cmd.array_element_assignments.is_empty()
    {
        return Err(WhitelistRejection::new(
            RejectionKind::AssignmentForm,
            source_text.trim(),
        ));
    }
    if has_redirection(cmd) {
        return Err(WhitelistRejection::new(
            RejectionKind::RedirectForm,
            source_text.trim(),
        ));
    }
    if is_compound_or_connected(cmd) || cmd.words.len() != 1 {
        return Err(WhitelistRejection::new(
            RejectionKind::NotOneExpansion,
            source_text.trim(),
        ));
    }
    if let Some(subst) = cmd.process_substitutions.first() {
        return Err(WhitelistRejection::new(
            RejectionKind::ProcessSubstitution,
            format!("{}({})", subst.operator, subst.source),
        ));
    }
    if !cmd.extglob_patterns.is_empty() {
        return Err(WhitelistRejection::new(
            RejectionKind::PathnamePattern,
            source_text.trim(),
        ));
    }
    let raw = single_word_raw(ast).unwrap_or("");
    check_word_text(raw)?;
    Ok(single_expansion_word(ast).unwrap_or(""))
}

/// The parse-error marker the parser stamps on a failed
/// fragment (`__RUBASH_PARSE_ERROR__`, message as the value), as
/// a Parse diagnostic. Both power rules consult it before
/// anything executes: a fragment that did not parse is a failed
/// evaluation, never a command.
pub fn parse_failure(ast: &Ast) -> Option<EvaluationDiagnostic> {
    for cmd in &ast.commands {
        if let Some((_, message)) = cmd
            .assignments
            .iter()
            .find(|(name, _)| name == "__RUBASH_PARSE_ERROR__")
        {
            let mut diagnostic = EvaluationDiagnostic::new(DiagnosticKind::Parse, message.clone());
            diagnostic.line = cmd.line;
            return Some(diagnostic);
        }
    }
    None
}

mod whitelist;
use whitelist::check_word_text;
