/// Which power rule an evaluation runs under (design 5.3/7.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PowerMode {
    /// The user actively typed this text at the debug console:
    /// full power, side effects are the user's.
    Explicit,
    /// The frontend wants this value without the user having
    /// typed it (hover, watch, automatic display): whitelist
    /// only, rejections are skipped and marked.
    Implicit,
}

/// One evaluation the frontend asks the stopped session to run.
///
/// The stop loop returns this as its outcome; the executor runs
/// it and installs the [`EvaluationOutcome`] on the session, then
/// serves the same stop again — the stop loop never sees the
/// executor, and the executor never sees frontend input except
/// through this request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvaluationRequest {
    /// The power rule to evaluate under.
    pub mode: PowerMode,
    /// The text to evaluate: one expansion for `print`-shaped
    /// requests, an arbitrary command list for `eval`-shaped
    /// explicit requests.
    pub text: String,
    /// The frame the evaluation is addressed to, as an index into
    /// the stop's captured frame list (0 = innermost). Validated
    /// against the stop's snapshot; execution itself reads and
    /// writes the live frame context — the shell's scoping is
    /// dynamic, so the state a stopped frame's evaluation can
    /// touch is the live state's, which is exactly what the
    /// engine's own DEBUG-trap-time evaluation sees.
    pub frame: Option<usize>,
}

/// The diagnostic class of a failed or rejected evaluation
/// (design 6.3's diagnostic face).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum DiagnosticKind {
    /// The text did not parse.
    Parse,
    /// Execution of an explicit evaluation failed.
    Runtime,
    /// A builtin inside an explicit evaluation failed.
    Builtin,
    /// An expansion failed, or the implicit whitelist refused the
    /// form.
    Expansion,
}

/// A failure or rejection, in the section 6.3 shape: delivered as
/// text to the error sink and as values to API consumers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvaluationDiagnostic {
    /// What class of failure this is.
    pub kind: DiagnosticKind,
    /// The message, worded the way the engine words its own.
    pub message: String,
    /// The source the failing text came from, when known.
    pub source_name: Option<String>,
    /// The line within that source, when known.
    pub line: Option<usize>,
    /// The exit status the failure carries, when it has one.
    pub status: Option<i32>,
}

impl EvaluationDiagnostic {
    pub(super) fn new(kind: DiagnosticKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            source_name: None,
            line: None,
            status: None,
        }
    }
}

/// What an evaluation produced.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EvaluationResult {
    /// A single expansion was expanded; this is its rendered
    /// value (the `print` result).
    Value(String),
    /// A command list was executed; this is its exit status
    /// (the `eval` result).
    Status(i32),
    /// Implicit evaluation refused the form: nothing was
    /// executed, and the diagnostic is the mark the frontend
    /// shows in place of a value (design 7.5).
    Rejected(EvaluationDiagnostic),
    /// The evaluation was attempted and failed (parse error, or
    /// an explicit command list that errored).
    Failed(EvaluationDiagnostic),
}

/// The full record of one evaluation, installed on the session
/// for the frontend to render.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvaluationOutcome {
    /// The text that was evaluated, verbatim.
    pub text: String,
    /// The power rule it ran under.
    pub mode: PowerMode,
    /// What it produced.
    pub result: EvaluationResult,
}

/// The whitelist's rejection classes (design 7.5's list, plus the
/// structural classes a non-expansion carries). One class per
/// rejected form; the acceptance gate pins every class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RejectionKind {
    /// `$(...)` or the `${ ...; }` / `${| ...; }` nofork form.
    CommandSubstitution,
    /// Backquote substitution.
    BacktickSubstitution,
    /// `<(...)` / `>(...)`.
    ProcessSubstitution,
    /// `${x:=y}` / `${x=y}` — the expansion assigns.
    AssignmentExpansion,
    /// `${x:?y}` / `${x?y}` — the expansion can abort the shell.
    ErrorExpansion,
    /// `$((x = 1))` and the compound arithmetic assignments.
    ArithmeticAssignment,
    /// `$((x++))`, `$((x--))` and their prefix forms.
    ArithmeticUpdate,
    /// The text is an assignment statement, not an expansion.
    AssignmentForm,
    /// The text carries a redirection.
    RedirectForm,
    /// The text is not exactly one expansion (a command, a list,
    /// a compound form, several words).
    NotOneExpansion,
    /// A pathname pattern: its value depends on the filesystem,
    /// not on the stopped frame.
    PathnamePattern,
    /// A brace expansion: it yields several fields, not a value.
    BraceExpansion,
}

/// One whitelist rejection: the class and the offending source
/// fragment, so the frontend's mark can name what was skipped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WhitelistRejection {
    /// Which rejection class fired.
    pub kind: RejectionKind,
    /// The offending fragment's source text.
    pub form: String,
}

impl WhitelistRejection {
    pub(super) fn new(kind: RejectionKind, form: impl Into<String>) -> Self {
        Self {
            kind,
            form: form.into(),
        }
    }

    /// The human reason for the class, as the design states it.
    pub fn reason(&self) -> &'static str {
        match self.kind {
            RejectionKind::CommandSubstitution => "command substitution is not a read-only form",
            RejectionKind::BacktickSubstitution => "backquote substitution is not a read-only form",
            RejectionKind::ProcessSubstitution => "process substitution is not a read-only form",
            RejectionKind::AssignmentExpansion => {
                "the expansion assigns to the debuggee's variables"
            }
            RejectionKind::ErrorExpansion => "the expansion can abort the debuggee",
            RejectionKind::ArithmeticAssignment => {
                "the arithmetic assigns to the debuggee's variables"
            }
            RejectionKind::ArithmeticUpdate => "the arithmetic updates the debuggee's variables",
            RejectionKind::AssignmentForm => "an assignment is not an expansion",
            RejectionKind::RedirectForm => "a redirection is not an expansion",
            RejectionKind::NotOneExpansion => "implicit evaluation takes exactly one expansion",
            RejectionKind::PathnamePattern => {
                "pathname expansion depends on the filesystem, not the frame"
            }
            RejectionKind::BraceExpansion => "brace expansion yields more than one field",
        }
    }

    /// The rejection as a section 6.3 diagnostic — the mark an
    /// implicit evaluation leaves where a value would have been.
    pub fn diagnostic(&self) -> EvaluationDiagnostic {
        EvaluationDiagnostic::new(
            DiagnosticKind::Expansion,
            format!(
                "implicit evaluation skipped: {}: {}",
                self.form,
                self.reason()
            ),
        )
    }
}
