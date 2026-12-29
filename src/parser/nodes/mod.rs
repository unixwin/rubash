mod command;
mod kind_view;
mod words;

pub use command::*;
#[allow(unused_imports)]
pub(crate) use kind_view::CommandKind;
pub use words::*;
use words::{case_pattern_has_extglob, case_pattern_has_glob, case_pattern_operators};

use crate::lexer::TokenKind;

/// Typed carrier for stdin body that may be pre-expanded.
/// Replaces the in-band PREEXPANDED_STDIN_BODY (\u{5}) sentinel with a
/// structured enum field, eliminating M-class collision risk from user 0x05
/// bytes at heredoc body start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StdinBody {
    /// Body was already expanded once; return verbatim.
    Preexpanded(String),
    /// Body needs expansion (default case).
    NeedsExpansion(String),
}

impl std::fmt::Display for StdinBody {
    /// Renders the string content for storage in the legacy body field.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StdinBody::Preexpanded(s) => f.write_str(s),
            StdinBody::NeedsExpansion(s) => f.write_str(s),
        }
    }
}

/// Represents a redirect specification
#[derive(Debug, Clone, PartialEq)]
pub struct Redirect {
    pub fd: Option<u32>,
    pub fd_var: Option<String>,
    pub operator: String,
    pub operator_metadata: Box<WordMetadata>,
    pub kind: RedirectKind,
    pub target: String,
    pub target_metadata: Box<WordMetadata>,
    /// rubash#4197: the PHYSICAL (line, column) where this redirect's
    /// target word token started, when the parser read the word from
    /// source. The executor uses it as the element identity/header-line
    /// anchor for a command substitution inside the redirect word — the
    /// redirect counterpart of CommandNode::word_start_lines. Synthetic
    /// redirects carry None and keep the pre-existing fallback.
    pub target_start_position: Option<(usize, usize)>,
    pub append: bool,
    pub clobber: bool,
    /// rubash#4660: when this Redirect is a synthesized fd-2 mirror of an fd-1
    /// redirect (`> word 2>&1`, `>> word 2>&1`, `&> word`, `&>> word`), stores
    /// the source redirect's `(kind, operator, fd)` so `redirect_target_memo_key`
    /// hits the same memo entry and expands the redirect word only once.
    pub(crate) memo_source: Option<(RedirectKind, String, Option<u32>)>,
}

impl Redirect {
    /// Input-side kinds (GNU redir.c r_input_direction /
    /// r_duplicating_input / r_close_this-on-read family): they occupy a
    /// read descriptor slot, not an output one.
    pub fn is_input_side(&self) -> bool {
        matches!(
            self.kind,
            RedirectKind::Input
                | RedirectKind::ReadWrite
                | RedirectKind::DuplicateInput
                | RedirectKind::CloseInput
                | RedirectKind::HereDoc
                | RedirectKind::HereString
        )
    }

    /// Output-side kinds (r_output_direction / r_appending_to /
    /// r_duplicating_output / r_err_and_out family).
    pub fn is_output_side(&self) -> bool {
        !self.is_input_side() && !matches!(self.kind, RedirectKind::Unknown)
    }

    /// Whether the command's output can land here: every output-side
    /// kind, plus `1<>f` / `2<>f` (command.h OUTPUT_REDIRECT lists
    /// r_input_output).
    pub fn writes_output(&self) -> bool {
        self.is_output_side()
            || (self.kind == RedirectKind::ReadWrite && matches!(self.fd, Some(1 | 2)))
    }

    /// The stdio mirror fields (`redirect_in`/`redirect_out`/`append`/
    /// `redirect_err`/`redirect_err_append`) only carry descriptors 0-2;
    /// a numbered fd outside that set or a `{var}` dynamic fd lives solely
    /// in the ordered `redirects` list. Probes that ask "does this command
    /// have redirects" must scan the list or they miss these.
    pub fn is_list_only_redirect(&self) -> bool {
        self.fd.is_some_and(|fd| fd > 2) || self.fd_var.is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RedirectKind {
    Input,
    Output,
    Append,
    ReadWrite,
    DuplicateInput,
    DuplicateOutput,
    CloseInput,
    CloseOutput,
    ClobberOutput,
    CombinedOutput,
    CombinedAppend,
    HereString,
    HereDoc,
    Unknown,
}

impl RedirectKind {
    /// The variant name exactly as `{:?}` renders it. Hot key builders
    /// (the redirect-target memo keys) use this instead of running the
    /// `core::fmt` machinery for every lookup; `debug_name_matches_debug`
    /// pins the two spellings together.
    pub(crate) const fn debug_name(&self) -> &'static str {
        match self {
            RedirectKind::Input => "Input",
            RedirectKind::Output => "Output",
            RedirectKind::Append => "Append",
            RedirectKind::ReadWrite => "ReadWrite",
            RedirectKind::DuplicateInput => "DuplicateInput",
            RedirectKind::DuplicateOutput => "DuplicateOutput",
            RedirectKind::CloseInput => "CloseInput",
            RedirectKind::CloseOutput => "CloseOutput",
            RedirectKind::ClobberOutput => "ClobberOutput",
            RedirectKind::CombinedOutput => "CombinedOutput",
            RedirectKind::CombinedAppend => "CombinedAppend",
            RedirectKind::HereString => "HereString",
            RedirectKind::HereDoc => "HereDoc",
            RedirectKind::Unknown => "Unknown",
        }
    }
}

/// Represents a here-document redirection.
#[derive(Debug, Clone, PartialEq)]
pub struct HereDocRedirect {
    pub fd: Option<u32>,
    pub fd_var: Option<String>,
    pub operator: String,
    pub operator_metadata: Box<WordMetadata>,
    pub delimiter: String,
    pub delimiter_metadata: Box<WordMetadata>,
    pub strip_tabs: bool,
    pub quoted_delimiter: bool,
    pub here_string: bool,
    pub body: Option<String>,
    /// Typed carrier for body preexpanded state (replaces PREEXPANDED_STDIN_BODY
    /// sentinel). Commands share the heredoc body between `heredoc` and
    /// `heredoc_redirects`; both need the typed carrier to avoid the in-band
    /// sentinel.
    pub body_carrier: Option<StdinBody>,
    /// rubash#4197: for a here-string redirect, the PHYSICAL (line, column)
    /// where its word token started. This mirrors Redirect::target_start_position
    /// for the fd-prefixed representation, whose expansion walks this struct
    /// rather than the ordered Redirect entry. Ordinary heredocs and synthetic
    /// rows carry None.
    pub target_start_position: Option<(usize, usize)>,
    /// Physical line where this heredoc's body scan began — the `line_number`
    /// GNU passes to make_here_document from gather_here_documents
    /// (parse.y:3130): the line on which the logical command line ended, plus
    /// body lines already consumed by earlier heredocs of the same command.
    pub gather_line: Option<usize>,
}

/// Represents a narrow `for` compound command.
#[derive(Debug, Clone)]
pub struct ForCommand {
    pub keyword: String,
    pub keyword_metadata: Box<WordMetadata>,
    pub variable: String,
    pub variable_metadata: Box<WordMetadata>,
    pub in_keyword: Option<String>,
    pub in_keyword_metadata: Option<Box<WordMetadata>>,
    pub words: Vec<String>,
    pub word_metadata: Vec<WordMetadata>,
    pub default_positional: bool,
    pub list_terminator: Option<String>,
    pub list_terminator_metadata: Option<Box<WordMetadata>>,
    pub arithmetic: Option<ArithmeticForCommand>,
    pub body_kind: CommandBodyKind,
    pub body_open_delimiter: Option<String>,
    pub body_open_delimiter_metadata: Option<Box<WordMetadata>>,
    pub body_close_delimiter: Option<String>,
    pub body_close_delimiter_metadata: Option<Box<WordMetadata>>,
    pub do_keyword: Option<String>,
    pub do_keyword_metadata: Option<Box<WordMetadata>>,
    pub end_keyword: Option<String>,
    pub end_keyword_metadata: Option<Box<WordMetadata>>,
    pub body: Vec<CommandNode>,
}

/// Represents a `(( expression ))` arithmetic command.
#[derive(Debug, Clone)]
pub struct ArithmeticCommand {
    pub open_delimiter: String,
    pub open_delimiter_metadata: Box<WordMetadata>,
    pub expression: String,
    /// Verbatim source text between the delimiters, recovered from token
    /// leading whitespace plus raw token text. GNU bash captures this raw
    /// slice in parse.y::parse_arith_cmd (via parse_matched_pair) and both
    /// echoes it in arithmetic diagnostics and derives the error token from
    /// it, so trailing blanks before `))` survive into messages.
    pub raw_expression: Option<String>,
    pub close_delimiter: String,
    pub close_delimiter_metadata: Box<WordMetadata>,
    pub operators: Vec<ArithmeticOperator>,
    pub variables: Vec<String>,
    pub has_assignment: bool,
    pub has_comparison: bool,
    pub has_logical: bool,
    pub has_update: bool,
}

/// Structured metadata for an arithmetic expression position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArithmeticExpressionMetadata {
    pub expression: String,
    pub operators: Vec<ArithmeticOperator>,
    pub variables: Vec<String>,
    pub has_assignment: bool,
    pub has_comparison: bool,
    pub has_logical: bool,
    pub has_update: bool,
}

impl ArithmeticExpressionMetadata {
    pub fn new(expression: String) -> Self {
        let operators = super::arithmetic_operators(&expression);
        Self {
            variables: super::arithmetic_variables(&expression),
            has_assignment: operators
                .iter()
                .any(|operator| super::is_arithmetic_assignment_operator(&operator.text)),
            has_comparison: operators
                .iter()
                .any(|operator| super::is_arithmetic_comparison_operator(&operator.text)),
            has_logical: operators
                .iter()
                .any(|operator| matches!(operator.text.as_str(), "&&" | "||" | "!")),
            has_update: operators
                .iter()
                .any(|operator| matches!(operator.text.as_str(), "++" | "--")),
            operators,
            expression,
        }
    }
}

/// Represents a narrow `for (( init; test; update ))` compound command.
#[derive(Debug, Clone)]
pub struct ArithmeticForCommand {
    pub open_delimiter: String,
    pub open_delimiter_metadata: Box<WordMetadata>,
    pub init: String,
    pub init_metadata: ArithmeticExpressionMetadata,
    pub separators: Vec<String>,
    pub separator_metadata: Vec<WordMetadata>,
    pub test: String,
    pub test_metadata: ArithmeticExpressionMetadata,
    pub update: String,
    pub update_metadata: ArithmeticExpressionMetadata,
    pub close_delimiter: String,
    pub close_delimiter_metadata: Box<WordMetadata>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArithmeticOperator {
    pub text: String,
    pub index: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandBodyKind {
    DoDone,
    BraceGroup,
}

/// Represents an `if condition; then ... [elif ...] [else ...] fi` command.
#[derive(Debug, Clone)]
pub struct IfCommand {
    pub keyword: String,
    pub keyword_metadata: Box<WordMetadata>,
    pub condition: Vec<CommandNode>,
    pub condition_terminator: Option<String>,
    pub condition_terminator_metadata: Option<Box<WordMetadata>>,
    pub then_keyword: String,
    pub then_keyword_metadata: Box<WordMetadata>,
    pub then_body: Vec<CommandNode>,
    pub elif_branches: Vec<ElifBranch>,
    pub else_keyword: Option<String>,
    pub else_keyword_metadata: Option<Box<WordMetadata>>,
    pub else_body: Option<Vec<CommandNode>>,
    pub end_keyword: String,
    pub end_keyword_metadata: Box<WordMetadata>,
}

#[derive(Debug, Clone)]
pub struct ElifBranch {
    pub keyword: String,
    pub keyword_metadata: Box<WordMetadata>,
    pub condition: Vec<CommandNode>,
    pub condition_terminator: Option<String>,
    pub condition_terminator_metadata: Option<Box<WordMetadata>>,
    pub then_keyword: String,
    pub then_keyword_metadata: Box<WordMetadata>,
    pub body: Vec<CommandNode>,
}

/// Represents `while condition; do body; done` or `until condition; do body; done`.
#[derive(Debug, Clone)]
pub struct LoopCommand {
    pub keyword: String,
    pub keyword_metadata: Box<WordMetadata>,
    pub condition: Vec<CommandNode>,
    pub condition_terminator: Option<String>,
    pub condition_terminator_metadata: Option<Box<WordMetadata>>,
    pub do_keyword: String,
    pub do_keyword_metadata: Box<WordMetadata>,
    pub body_open_delimiter: String,
    pub body_open_delimiter_metadata: Box<WordMetadata>,
    pub body_close_delimiter: String,
    pub body_close_delimiter_metadata: Box<WordMetadata>,
    pub body: Vec<CommandNode>,
    pub end_keyword: String,
    pub end_keyword_metadata: Box<WordMetadata>,
    pub kind: LoopKind,
    pub until: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopKind {
    While,
    Until,
}

/// Represents a `[[ expression ]]` conditional command.
#[derive(Debug, Clone)]
pub struct ConditionalCommand {
    pub open_delimiter: String,
    pub open_delimiter_metadata: Box<WordMetadata>,
    pub args: Vec<String>,
    pub arg_metadata: Vec<WordMetadata>,
    pub close_delimiter: String,
    pub close_delimiter_metadata: Box<WordMetadata>,
    pub expression: ConditionalExpression,
    /// GNU `Cond->line` (execute_cmd.c:419-420 `executing_line_number`):
    /// the `]]` token's `logical_line` in the reader's numbering, used by
    /// redirect-open errors on `[[ ... ]]` without clobbering
    /// `CommandNode::end_line` (the parse-end ambient line for trailing
    /// process substitutions, rubash#4092).
    pub line: Option<usize>,
}

/// Represents the parsed expression inside `[[ ... ]]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConditionalExpression {
    pub kind: ConditionalExpressionKind,
    pub open_delimiter: Option<String>,
    pub open_delimiter_metadata: Option<Box<WordMetadata>>,
    pub operator: Option<String>,
    pub operands: Vec<String>,
    pub pattern_operand: Option<ConditionalPatternOperand>,
    pub children: Vec<ConditionalExpression>,
    pub close_delimiter: Option<String>,
    pub close_delimiter_metadata: Option<Box<WordMetadata>>,
}

/// Represents a pattern-like right-hand operand in `[[ lhs == pat ]]` or
/// `[[ lhs =~ regex ]]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConditionalPatternOperand {
    pub text: String,
    pub kind: ConditionalPatternKind,
    pub operators: Vec<String>,
    pub extglob_patterns: Vec<ExtglobPattern>,
    // The brace / parameter / arithmetic operand records are removed
    // (redundancy R4): empty on every instance, zero readers in
    // either repo — the executor re-derives them from the text.
    pub has_glob: bool,
    pub has_extglob: bool,
}

impl ConditionalPatternOperand {
    pub fn new(text: String, kind: ConditionalPatternKind) -> Self {
        Self::new_with_raw(text.clone(), text, kind)
    }

    pub fn new_with_raw(text: String, raw_text: String, kind: ConditionalPatternKind) -> Self {
        let operators = if kind == ConditionalPatternKind::Glob {
            case_pattern_operators(&raw_text)
        } else {
            Vec::new()
        };
        let extglob_patterns = if kind == ConditionalPatternKind::Glob {
            super::extglob_patterns_in_word_with_raw(&text, &raw_text)
        } else {
            Vec::new()
        };
        Self {
            has_glob: case_pattern_has_glob(&operators),
            has_extglob: case_pattern_has_extglob(&operators),
            extglob_patterns,
            text,
            kind,
            operators,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConditionalPatternKind {
    Glob,
    Regex,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConditionalExpressionKind {
    Empty,
    Word,
    Unary,
    Binary,
    Logical,
    Negation,
    Group,
    Unknown,
}

/// Represents a `( compound_list )` subshell command.
#[derive(Debug, Clone)]
pub struct SubshellCommand {
    pub open_delimiter: String,
    pub open_delimiter_metadata: Box<WordMetadata>,
    pub close_delimiter: String,
    pub close_delimiter_metadata: Box<WordMetadata>,
    pub body: Vec<CommandNode>,
}

/// Represents a `{ compound_list; }` brace group command.
#[derive(Debug, Clone)]
pub struct BraceGroupCommand {
    pub open_delimiter: String,
    pub open_delimiter_metadata: Box<WordMetadata>,
    pub close_delimiter: String,
    pub close_delimiter_metadata: Box<WordMetadata>,
    pub body: Vec<CommandNode>,
}

/// Represents a `command | command` pipeline.
#[derive(Debug, Clone)]
pub struct PipelineCommand {
    pub stages: Vec<CommandNode>,
    pub operators: Vec<String>,
    pub operator_metadata: Vec<WordMetadata>,
}

/// Represents commands connected by `&&` and `||`.
#[derive(Debug, Clone)]
pub struct AndOrListCommand {
    pub commands: Vec<CommandNode>,
    pub connectors: Vec<bool>,
    pub operators: Vec<String>,
    pub operator_metadata: Vec<WordMetadata>,
}

/// Represents `time [-p] [!] command`.
#[derive(Debug, Clone)]
pub struct TimeCommand {
    pub keyword: String,
    pub keyword_metadata: Box<WordMetadata>,
    pub prefix_words: Vec<String>,
    pub prefix_word_metadata: Vec<WordMetadata>,
    pub command: Box<CommandNode>,
    pub posix_format: bool,
    pub inverted: bool,
    /// rubash#1520: the parse-time-frozen #1218 verdict — true when the
    /// `time` head was NOT the reserved word for this node (POSIX mode
    /// in effect for the reader unit and a dash word followed, GNU
    /// parse.y:3286 `time_command_acceptable`). Parser folds only build
    /// a TimeCommand from a recorded keyword head, so they set false;
    /// the executor-side alias reparse, whose parse moment is the
    /// execution moment, records the then-live verdict instead. The
    /// executor must never re-derive this from the live mode: a `set`
    /// earlier in the same unit may have flipped it after parsing.
    pub keyword_was_plain_word: bool,
}

/// Represents `command &`.
#[derive(Debug, Clone)]
pub struct BackgroundCommand {
    pub operator: String,
    pub operator_metadata: Box<WordMetadata>,
    pub command: Box<CommandNode>,
}

/// Represents `! command`.
#[derive(Debug, Clone)]
pub struct InvertedCommand {
    pub operator: String,
    pub operator_metadata: Box<WordMetadata>,
    pub command: Box<CommandNode>,
}

/// Represents a parsed `name=(...)` or `name+=(...)` compound assignment word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompoundAssignment {
    pub name: String,
    pub name_metadata: Box<WordMetadata>,
    pub value: String,
    pub operator: String,
    pub operator_metadata: Box<WordMetadata>,
    pub append: bool,
    pub open_delimiter: String,
    pub open_delimiter_metadata: Box<WordMetadata>,
    pub close_delimiter: String,
    pub close_delimiter_metadata: Box<WordMetadata>,
    pub word_index: Option<usize>,
    pub elements: Vec<CompoundAssignmentElement>,
}

/// Represents one element inside a `name=(...)` compound assignment.
///
/// The per-element expansion/quote record vectors are gone
/// (redundancy R4): the brace/parameter/arithmetic/tilde records were
/// empty on every instance and the extglob/pathname/word-quote scans
/// were written per element with zero readers in either repo — the
/// executor re-derives everything from the element text, as it does
/// for words (see WordMetadata::new).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompoundAssignmentElement {
    pub subscript: Option<String>,
    pub value: String,
    pub operator: Option<String>,
    pub append: bool,
    pub element_index: usize,
}

/// Represents a parsed `name[subscript]=value` or `name[subscript]+=value` word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArrayElementAssignment {
    pub name: String,
    pub name_metadata: Box<WordMetadata>,
    pub open_delimiter: String,
    pub open_delimiter_metadata: Box<WordMetadata>,
    pub subscript: String,
    pub subscript_metadata: Box<WordMetadata>,
    pub close_delimiter: String,
    pub close_delimiter_metadata: Box<WordMetadata>,
    pub value: String,
    /// The value exactly as written (before quote removal), so the executor
    /// can expand the assignment RHS independently of the subscript --
    /// general.c:480 splits the SYNTACTIC word, and the subscript may expand
    /// to a `]` or an `=` that would misplace the `=` in the expanded word.
    pub raw_value: String,
    pub operator: String,
    pub operator_metadata: Box<WordMetadata>,
    pub append: bool,
    pub word_index: Option<usize>,
    // The always-empty expansion record vectors and the per-element
    // extglob/pathname scans are removed (redundancy R4, zero readers
    // in either repo). word_quotes STAYS: it is written by a real scan
    // and read by the executor's compound-list shape check
    // (array_assignment_exec) — a live record, not a dead one.
    pub word_quotes: Vec<WordQuote>,
}

#[cfg(test)]
mod redirect_kind_debug_name_tests {
    use super::RedirectKind;

    #[test]
    fn debug_name_matches_debug() {
        for kind in [
            RedirectKind::Input,
            RedirectKind::Output,
            RedirectKind::Append,
            RedirectKind::ReadWrite,
            RedirectKind::DuplicateInput,
            RedirectKind::DuplicateOutput,
            RedirectKind::CloseInput,
            RedirectKind::CloseOutput,
            RedirectKind::ClobberOutput,
            RedirectKind::CombinedOutput,
            RedirectKind::CombinedAppend,
            RedirectKind::HereString,
            RedirectKind::HereDoc,
            RedirectKind::Unknown,
        ] {
            assert_eq!(kind.debug_name(), format!("{kind:?}"));
        }
    }
}
