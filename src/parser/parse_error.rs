//! Typed parse-error payload parked on a [`CommandNode`](super::CommandNode)
//! (rubash#4209).
//!
//! GNU's reader never builds a COMMAND for input it cannot parse: yyparse
//! fails, `yyerror` runs `report_syntax_error` (parse.y:6833) and the
//! reader jumps back to top level. Rubash parses a whole reader unit up
//! front, so it *parks* each failure on a node of the AST and the executor
//! reports it in program order (`script_driver::apply_parse_error_unit_voiding`
//! drops the unit's other commands first, which is GNU's net effect).
//!
//! [`ParseError`] is that parked record. It replaces the string-keyed
//! pseudo-assignments (`PARSE_ERROR*`, `PARSE_SOURCE*` and the compound
//! assignment syntax key) that used to ride the node's real `assignments`
//! vector, their fields joined by a C0 separator and re-split by every
//! consumer. Each facet below keeps exactly the meaning its key had, so
//! the executor's dispatch order (`command_parse_diagnostics`), the trap
//! and command-substitution line rebases, and the script driver's
//! hard/EOF classification read the same facts — typed, not re-parsed —
//! and a node's assignment list now holds assignments only.
//!
//! A single-valued facet keeps its FIRST recording: the setters below are
//! no-ops once the facet is set. The string carrier appended duplicates,
//! but every reader took the first entry, so first-wins is the contract
//! the producers were already written against.

/// `syntax error near unexpected token `TOKEN'`, reported at `line`
/// (parse.y:6852-6865, the current-token arm of report_syntax_error).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NearToken {
    /// The token text exactly as the diagnostic names it.
    pub token: String,
    /// The physical line the offending token sits on.
    pub line: usize,
}

/// How a `[[ ... ]]` diagnostic ends after its cond_error messages
/// (parse.y:5013-5246 cond_term/cond_error, then report_syntax_error).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CondTail {
    /// `syntax error near `TOKEN'` at `line`, followed by the offending
    /// line echo (parse.y:6814 print_offending_line).
    Near { token: String, line: usize },
    /// `syntax error: unexpected end of file from `[[' command on line
    /// OPEN_LINE`, reported at `eof_line` (parse.y:6884-6901).
    Eof { open_line: usize, eof_line: usize },
    /// PST_NOERROR (parse.y:3914 + 6724-6726): parse_matched_pair already
    /// reported inside the word read, so the messages are the whole
    /// diagnostic — no tail, no echo.
    Bare { open_line: usize, eof_line: usize },
}

impl CondTail {
    /// The line the tail is reported at: the near token's line, or the
    /// end-of-input line for the EOF shapes.
    pub fn report_line(&self) -> usize {
        match self {
            CondTail::Near { line, .. } => *line,
            CondTail::Eof { eof_line, .. } | CondTail::Bare { eof_line, .. } => *eof_line,
        }
    }

    /// Mutable access to the line [`Self::report_line`] reads.
    pub fn report_line_mut(&mut self) -> &mut usize {
        match self {
            CondTail::Near { line, .. } => line,
            CondTail::Eof { eof_line, .. } | CondTail::Bare { eof_line, .. } => eof_line,
        }
    }

    /// Whether the conditional only ran out of input (the EOF shape): the
    /// body reached end of input rather than rejecting a token, so it is
    /// not a hard token error (rubash#4080).
    pub fn is_eof(&self) -> bool {
        matches!(self, CondTail::Eof { .. })
    }
}

/// A `[[ ... ]]` parse failure: each `(line, message)` is one
/// parser_error line printed before the [`CondTail`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CondDiagnostic {
    pub tail: CondTail,
    pub messages: Vec<(usize, String)>,
}

/// End of input inside an unclosed keyword compound: `syntax error:
/// unexpected end of file from `NAME' command on line OPEN_LINE`,
/// reported at `eof_line` (parse.y:6890-6901, the compoundcmd_lineno
/// stack top).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnclosedCompound {
    pub name: String,
    pub open_line: usize,
    pub eof_line: usize,
}

/// End of input inside an unclosed command-position `(`. The executor's
/// own report renders it like an [`UnclosedCompound`] named `(`; it stays
/// a distinct facet because the delegate renderers (command-substitution
/// bodies, pretty-print) only render the keyword form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnclosedSubshell {
    pub open_line: usize,
    pub eof_line: usize,
}

/// `here-document at line AT_LINE delimited by end-of-file (wanted
/// `DELIMITER')`, issued at `warn_line` while the failing region was
/// gathered (make_cmd.c:626) — so it prints before the syntax error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeredocEofWarning {
    pub delimiter: String,
    pub at_line: usize,
    pub warn_line: usize,
}

/// The parse failure parked on a command node; see the module docs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ParseError {
    /// A yyerror diagnostic body: `unexpected token `X'`, `unexpected
    /// end of file`, a matched-pair EOF message, a backticked near token,
    /// or a complete `syntax error: ...` message.
    pub message: Option<String>,
    /// A token rejected at its own position.
    pub near: Option<NearToken>,
    /// A `[[ ... ]]` classifier failure.
    pub cond: Option<CondDiagnostic>,
    /// Input ended where a command was expected (`x |`, `a &&`):
    /// `syntax error: unexpected end of file` at the line after the node.
    pub eof: bool,
    /// End of input inside an unclosed keyword compound.
    pub unclosed_compound: Option<UnclosedCompound>,
    /// End of input inside an unclosed command-position `(`.
    pub unclosed_subshell: Option<UnclosedSubshell>,
    /// A `name=(` compound assignment never closed (parse.y:7140-7152,
    /// parse_compound_assignment's clean-EOF arm): the bare message,
    /// EXECUTION_FAILURE, no source echo.
    pub unclosed_compound_assignment: Option<String>,
    /// A control operator inside an atomic `name=(...)` compound
    /// assignment word: `syntax error near` this message.
    pub compound_assignment_syntax: Option<String>,
    /// Here-documents still pending when the failing region hit EOF.
    pub heredoc_warnings: Vec<HeredocEofWarning>,
    /// The offending physical input line, verbatim, for the echo GNU's
    /// print_offending_line (parse.y:6814) prints.
    pub offending_line: Option<String>,
    /// The whole token span of an unclosed compound, kept for one
    /// reserved-word alias reparse (parse.y:3249 alias_expand_token can
    /// supply the missing closer) before the diagnostic stands.
    pub source_span: Option<String>,
}

/// Record `value` into an empty single-valued facet; a recorded facet
/// keeps its first value (see the module docs).
fn record_first<T>(slot: &mut Option<T>, value: impl FnOnce() -> T) {
    if slot.is_none() {
        *slot = Some(value());
    }
}

impl ParseError {
    pub fn set_message(&mut self, message: impl Into<String>) {
        record_first(&mut self.message, || message.into());
    }

    pub fn set_near(&mut self, token: impl Into<String>, line: usize) {
        record_first(&mut self.near, || NearToken {
            token: token.into(),
            line,
        });
    }

    pub fn set_cond(&mut self, cond: CondDiagnostic) {
        record_first(&mut self.cond, || cond);
    }

    pub fn set_eof(&mut self) {
        self.eof = true;
    }

    pub fn set_unclosed_compound(
        &mut self,
        name: impl Into<String>,
        open_line: usize,
        eof_line: usize,
    ) {
        record_first(&mut self.unclosed_compound, || UnclosedCompound {
            name: name.into(),
            open_line,
            eof_line,
        });
    }

    pub fn set_unclosed_subshell(&mut self, open_line: usize, eof_line: usize) {
        record_first(&mut self.unclosed_subshell, || UnclosedSubshell {
            open_line,
            eof_line,
        });
    }

    pub fn set_unclosed_compound_assignment(&mut self, message: impl Into<String>) {
        record_first(&mut self.unclosed_compound_assignment, || message.into());
    }

    pub fn set_compound_assignment_syntax(&mut self, message: impl Into<String>) {
        record_first(&mut self.compound_assignment_syntax, || message.into());
    }

    pub fn push_heredoc_warning(
        &mut self,
        delimiter: impl Into<String>,
        at_line: usize,
        warn_line: usize,
    ) {
        self.heredoc_warnings.push(HeredocEofWarning {
            delimiter: delimiter.into(),
            at_line,
            warn_line,
        });
    }

    pub fn set_offending_line(&mut self, line: impl Into<String>) {
        record_first(&mut self.offending_line, || line.into());
    }

    pub fn set_source_span(&mut self, span: impl Into<String>) {
        record_first(&mut self.source_span, || span.into());
    }

    /// Whether no facet at all is recorded (an error created by
    /// `CommandNode::parse_error_mut` and never written).
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }

    /// Whether any error facet is set — everything except the
    /// compound-assignment syntax facet and the two parked source texts.
    /// This is the set the subtree walkers (unit voiding, function-body
    /// rejection, compound propagation) treat as "this node failed".
    pub fn has_error(&self) -> bool {
        self.message.is_some()
            || self.near.is_some()
            || self.cond.is_some()
            || self.eof
            || self.unclosed_compound.is_some()
            || self.unclosed_subshell.is_some()
            || self.unclosed_compound_assignment.is_some()
            || !self.heredoc_warnings.is_empty()
    }

    /// The five primary diagnostic facets (message / near / conditional /
    /// EOF / compound-EOF): the set error-attribution consumers consult
    /// so an already-failed compound keeps its first report (rubash#2750).
    pub fn has_primary_diagnostic(&self) -> bool {
        self.message.is_some()
            || self.near.is_some()
            || self.cond.is_some()
            || self.eof
            || self.unclosed_compound.is_some()
    }

    /// The end-of-input facets: the parse failed only for want of more
    /// input, so an interactive reader keeps gathering.
    pub fn has_eof_shortfall(&self) -> bool {
        self.eof
            || self.unclosed_compound.is_some()
            || self.unclosed_subshell.is_some()
            || self.unclosed_compound_assignment.is_some()
    }

    /// Whether the message facet is a grammar-token rejection
    /// (`unexpected token `X'`), the hard-error message family.
    pub fn message_is_unexpected_token(&self) -> bool {
        self.message
            .as_deref()
            .is_some_and(|message| message.starts_with("unexpected token"))
    }

    /// Whether the message facet is the end-of-input shortfall
    /// (`unexpected end of file`), the incomplete-input message family.
    pub fn message_is_unexpected_eof(&self) -> bool {
        self.message
            .as_deref()
            .is_some_and(|message| message.starts_with("unexpected end of file"))
    }

    /// Whether the near facet blames `(` — the rubash#1093 closed-extglob
    /// gate candidate the executor may reparse away under a live gate.
    pub fn near_blames_open_paren(&self) -> bool {
        self.near.as_ref().is_some_and(|near| near.token == "(")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_valued_facets_keep_their_first_recording() {
        let mut error = ParseError::default();
        error.set_message("unexpected token `)'");
        error.set_message("unexpected end of file");
        error.set_near(")", 3);
        error.set_near(";", 4);
        error.set_offending_line("echo )");
        error.set_offending_line("ignored");
        assert_eq!(error.message.as_deref(), Some("unexpected token `)'"));
        assert_eq!(
            error.near,
            Some(NearToken {
                token: ")".to_string(),
                line: 3
            })
        );
        assert_eq!(error.offending_line.as_deref(), Some("echo )"));
    }

    #[test]
    fn source_texts_alone_are_not_an_error() {
        let mut error = ParseError::default();
        error.set_offending_line("x=(a;b)");
        error.set_source_span("if x");
        error.set_compound_assignment_syntax("unexpected token `;'");
        assert!(!error.has_error());
        assert!(!error.has_primary_diagnostic());
        error.push_heredoc_warning("EOF", 2, 3);
        assert!(error.has_error());
        assert!(!error.has_primary_diagnostic());
    }

    #[test]
    fn eof_shortfall_covers_every_end_of_input_facet() {
        for set in [
            (|e: &mut ParseError| e.set_eof()) as fn(&mut ParseError),
            |e| e.set_unclosed_compound("if", 1, 3),
            |e| e.set_unclosed_subshell(1, 3),
            |e| e.set_unclosed_compound_assignment("unexpected EOF"),
        ] {
            let mut error = ParseError::default();
            set(&mut error);
            assert!(error.has_eof_shortfall());
            assert!(error.has_error());
        }
        let mut near = ParseError::default();
        near.set_near("fi", 2);
        assert!(!near.has_eof_shortfall());
    }

    #[test]
    fn cond_tail_report_line_tracks_the_shape() {
        let mut tail = CondTail::Near {
            token: "c".to_string(),
            line: 4,
        };
        assert_eq!(tail.report_line(), 4);
        *tail.report_line_mut() += 2;
        assert_eq!(tail.report_line(), 6);
        let eof = CondTail::Eof {
            open_line: 1,
            eof_line: 9,
        };
        assert_eq!(eof.report_line(), 9);
        assert!(eof.is_eof());
        assert!(!CondTail::Bare {
            open_line: 1,
            eof_line: 2
        }
        .is_eof());
    }
}
