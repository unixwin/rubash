//! The stored body of one shell function.
//!
//! GNU forks a background / process-substitution child and the function
//! table crosses in memory. A respawned `rubash -c` child has to be told, so
//! two costs used to grow with the table on every spawn: the parent printed
//! every body back to source text, and the child parsed every text again.
//! Both are paid at most once per definition here: the parent keeps the
//! printed text next to the body (a redefinition makes a new body, so the
//! cache cannot go stale), and the child keeps the text and parses it when
//! the body is first looked at.

use crate::parser::{Ast, CommandNode};
use std::cell::{OnceCell, RefCell};

/// Printed text plus the parse gate it was printed under: the comsub
/// reprint inside the printer reads the live `extglob` gate.
type Printed<T> = RefCell<Option<(bool, T)>>;

pub(crate) struct FunctionAst {
    parsed: OnceCell<Ast>,
    /// A transferred definition not parsed yet.
    pending: Option<PendingDefinition>,
    export: Printed<String>,
    /// `name() { ...; }; ` and whether the print ended on a here-document.
    prelude: Printed<(String, bool)>,
    spans: OnceCell<String>,
    /// Whether the printed definition / exportstr parses back.
    prelude_reparses: Printed<bool>,
    export_reparses: Printed<bool>,
    /// The last environment carrier compared against this body.
    carrier: Printed<(String, bool)>,
}

struct PendingDefinition {
    name: String,
    /// The definition text: `name() { ... }` or `name () { ... }`.
    text: String,
    spans: String,
}

impl FunctionAst {
    pub(crate) fn new(commands: Vec<CommandNode>) -> Self {
        let body = Self::with(None);
        let _ = body.parsed.set(Ast { commands });
        body
    }

    /// A definition received from the parent shell, parsed on first use.
    pub(crate) fn deferred(name: String, text: String, spans: String) -> Self {
        let body = Self::with(Some(PendingDefinition {
            name,
            text,
            spans: spans.clone(),
        }));
        let _ = body.spans.set(spans);
        body
    }

    fn with(pending: Option<PendingDefinition>) -> Self {
        Self {
            parsed: OnceCell::new(),
            pending,
            export: RefCell::new(None),
            prelude: RefCell::new(None),
            spans: OnceCell::new(),
            prelude_reparses: RefCell::new(None),
            export_reparses: RefCell::new(None),
            carrier: RefCell::new(None),
        }
    }

    pub(crate) fn seed_export_text(&self, value: String) {
        *self.export.borrow_mut() = Some((gate(), value));
        *self.export_reparses.borrow_mut() = Some((gate(), true));
    }

    pub(crate) fn seed_prelude_text(&self, chunk: String, heredoc: bool) {
        *self.prelude.borrow_mut() = Some((gate(), (chunk, heredoc)));
        *self.prelude_reparses.borrow_mut() = Some((gate(), true));
    }

    /// The exportstr value of a definition that carries no redirections.
    fn export_text(&self) -> String {
        cached(&self.export, || {
            crate::executor::function_env::exported_function_env_value(
                &self.commands,
                &Default::default(),
            )
        })
    }

    pub(crate) fn prelude_text(
        &self,
        render: impl FnOnce(&Ast) -> (String, bool),
    ) -> (String, bool) {
        cached(&self.prelude, || render(self))
    }

    pub(crate) fn line_spans(&self, render: impl FnOnce(&Ast) -> String) -> &str {
        self.spans.get_or_init(|| render(self))
    }

    /// Whether the prelude definition reads back as the definition of
    /// `name`, judged once per definition under the live parse gate, which
    /// is the one the child's `-c` source would be read under.
    pub(crate) fn prelude_reparses(&self, name: &str, definition: &str) -> bool {
        cached(&self.prelude_reparses, || {
            parse_definition(definition, name, gate()).is_some()
        })
    }

    /// The same for the exportstr, read as the startup import reads it
    /// (with the gate open).
    pub(crate) fn export_reparses(&self, name: &str, value: &str) -> bool {
        cached(&self.export_reparses, || {
            parse_definition(&format!("{name} {value}"), name, true).is_some()
        })
    }

    /// Memoized answer to "does this environment carrier hold this body".
    pub(crate) fn carrier_matches(&self, value: &str, compare: impl FnOnce(&Ast) -> bool) -> bool {
        // The carrier this shell (or its parent) printed for this very body.
        if let Some((seen_gate, printed)) = self.export.borrow().as_ref() {
            if *seen_gate == gate() && printed == value {
                return true;
            }
        }
        if let Some((seen_gate, (seen, matches))) = self.carrier.borrow().as_ref() {
            if *seen_gate == gate() && seen == value {
                return *matches;
            }
        }
        let matches = compare(self);
        *self.carrier.borrow_mut() = Some((gate(), (value.to_string(), matches)));
        matches
    }

    fn parse_pending(&self) -> Ast {
        let empty = Ast {
            commands: Vec::new(),
        };
        let Some(pending) = self.pending.as_ref() else {
            return empty;
        };
        // The parent checked that this text parses (fork_functions), so the
        // failure arm is not expected to run.
        let Some(mut commands) = parse_definition(&pending.text, &pending.name, true) else {
            eprintln!(
                "rubash: error importing function definition for `{}'",
                pending.name
            );
            return empty;
        };
        if let Some(spans) = crate::executor::compound_exec::parse_line_spans(&pending.spans) {
            crate::parser::apply_command_line_spans(&mut commands, &spans);
        }
        Ast { commands }
    }

    /// An already parsed body with no commands prints as `() { :; }`.
    fn is_known_empty(&self) -> bool {
        self.parsed.get().is_some_and(|ast| ast.commands.is_empty())
    }
}

/// The body of `text` when it is one clean definition of `name`.
fn parse_definition(text: &str, name: &str, extglob: bool) -> Option<Vec<CommandNode>> {
    let saved_gate = gate();
    crate::lexer::set_parse_extended_glob(extglob);
    let tokens = crate::lexer::tokenize(text);
    let ast = crate::parser::parse(&tokens);
    crate::lexer::set_parse_extended_glob(saved_gate);
    let [command] = ast.commands.as_slice() else {
        return None;
    };
    if command.has_parse_error_marker() {
        return None;
    }
    command
        .function_command
        .as_ref()
        .filter(|function| function.name == name)
        .map(|function| function.body.clone())
}

fn gate() -> bool {
    crate::lexer::parse_extended_glob()
}

fn cached<T: Clone>(slot: &Printed<T>, make: impl FnOnce() -> T) -> T {
    if let Some((seen_gate, value)) = slot.borrow().as_ref() {
        if *seen_gate == gate() {
            return value.clone();
        }
    }
    let value = make();
    *slot.borrow_mut() = Some((gate(), value.clone()));
    value
}

impl std::ops::Deref for FunctionAst {
    type Target = Ast;

    fn deref(&self) -> &Ast {
        self.parsed.get_or_init(|| self.parse_pending())
    }
}

impl std::fmt::Debug for FunctionAst {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        (**self).fmt(f)
    }
}

/// The exportstr of `body`, reusing the cached print when the definition
/// carries no redirections.
pub(crate) fn function_export_value(
    body: &FunctionAst,
    def_redirects: &crate::parser::ast_print::DefRedirects,
) -> String {
    if def_redirects.is_empty() && !body.is_known_empty() {
        body.export_text()
    } else {
        crate::executor::function_env::exported_function_env_value(&body.commands, def_redirects)
    }
}
