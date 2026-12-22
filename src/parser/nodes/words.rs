use super::*;

/// Represents a parsed `<(...)` or `>(...)` process substitution.
#[derive(Debug, Clone)]
pub struct ProcessSubstitution {
    pub target: String,
    pub open_delimiter: String,
    pub open_delimiter_metadata: Box<WordMetadata>,
    pub operator: String,
    pub operator_metadata: Box<WordMetadata>,
    pub source: String,
    pub close_delimiter: String,
    pub close_delimiter_metadata: Box<WordMetadata>,
    pub commands: Vec<CommandNode>,
    pub output: bool,
    pub word_index: Option<usize>,
    pub redirect_fd: Option<u32>,
}

impl PartialEq for ProcessSubstitution {
    fn eq(&self, other: &Self) -> bool {
        self.target == other.target
            && self.open_delimiter == other.open_delimiter
            && self.operator == other.operator
            && self.operator_metadata == other.operator_metadata
            && self.source == other.source
            && self.close_delimiter == other.close_delimiter
            && self.output == other.output
            && self.word_index == other.word_index
            && self.redirect_fd == other.redirect_fd
    }
}

impl Eq for ProcessSubstitution {}

/// Represents a parsed `$()` or backtick command substitution inside a word.
#[derive(Debug, Clone)]
pub struct CommandSubstitutionNode {
    pub text: String,
    pub open_delimiter: String,
    pub open_delimiter_metadata: Box<WordMetadata>,
    pub operator: String,
    pub operator_metadata: Box<WordMetadata>,
    pub source: String,
    pub close_delimiter: String,
    pub close_delimiter_metadata: Box<WordMetadata>,
    pub commands: Vec<CommandNode>,
    pub backtick: bool,
    pub current_shell: bool,
    pub pipe_output: bool,
    pub word_index: Option<usize>,
    pub assignment_name: Option<String>,
}

impl PartialEq for CommandSubstitutionNode {
    fn eq(&self, other: &Self) -> bool {
        self.text == other.text
            && self.open_delimiter == other.open_delimiter
            && self.operator == other.operator
            && self.operator_metadata == other.operator_metadata
            && self.source == other.source
            && self.close_delimiter == other.close_delimiter
            && self.backtick == other.backtick
            && self.current_shell == other.current_shell
            && self.pipe_output == other.pipe_output
            && self.word_index == other.word_index
            && self.assignment_name == other.assignment_name
    }
}

impl Eq for CommandSubstitutionNode {}

/// Represents a parsed `$(( expression ))` arithmetic expansion inside a word.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArithmeticExpansion {
    pub text: String,
    pub open_delimiter: String,
    pub open_delimiter_metadata: Box<WordMetadata>,
    pub expression: String,
    pub close_delimiter: String,
    pub close_delimiter_metadata: Box<WordMetadata>,
    pub operators: Vec<ArithmeticOperator>,
    pub variables: Vec<String>,
    pub has_assignment: bool,
    pub has_comparison: bool,
    pub has_logical: bool,
    pub has_update: bool,
    pub word_index: Option<usize>,
    pub assignment_name: Option<String>,
}

/// Represents a parsed `$name`, `$?`, or `${...}` parameter expansion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParameterExpansion {
    pub text: String,
    pub open_delimiter: String,
    pub open_delimiter_metadata: Box<WordMetadata>,
    pub parameter: String,
    pub close_delimiter: String,
    pub close_delimiter_metadata: Box<WordMetadata>,
    pub name: String,
    pub operator: Option<String>,
    pub operator_prefix: bool,
    pub word: Option<String>,
    pub braced: bool,
    pub word_index: Option<usize>,
    pub assignment_name: Option<String>,
}

/// Represents a parsed brace expansion such as `{a,b}` or `{1..3}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BraceExpansion {
    pub text: String,
    pub open_delimiter: String,
    pub open_delimiter_metadata: Box<WordMetadata>,
    pub body: String,
    pub close_delimiter: String,
    pub close_delimiter_metadata: Box<WordMetadata>,
    pub operators: Vec<String>,
    pub operator_metadata: Vec<WordMetadata>,
    pub range: bool,
    pub word_index: Option<usize>,
    pub assignment_name: Option<String>,
}

/// Represents a parsed extglob pattern such as `@(a|b)` or `!(tmp)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtglobPattern {
    pub text: String,
    pub open_delimiter: String,
    pub open_delimiter_metadata: Box<WordMetadata>,
    pub operator: char,
    pub operator_metadata: Box<WordMetadata>,
    pub pattern: String,
    pub close_delimiter: String,
    pub close_delimiter_metadata: Box<WordMetadata>,
    pub operators: Vec<String>,
    pub alternative_operator_metadata: Vec<WordMetadata>,
    pub alternatives: Vec<String>,
    pub word_index: Option<usize>,
    pub assignment_name: Option<String>,
    /// rubash#3224: whether the lexer pass that produced this pattern's
    /// word consumed the group as pattern text — i.e. the extglob gate
    /// was OPEN at read time (GNU parse.y:5466 `read_token_word`
    /// consults the read-time `extended_glob`). Stamped by the parser's
    /// word intakes from `Token::extglob_gate`; `false` when the
    /// producing pass is unknown, which keeps the executor's gate-off
    /// diagnostic armed for such patterns. A pattern read under the
    /// open gate is a legally formed word: at execution its operators
    /// simply go inert under a live-off gate (pathexp.h
    /// `FNMATCH_EXTFLAG` is evaluated with the live global), so it
    /// must never be vetoed by the execution-time state.
    pub read_gate_on: bool,
}

/// Represents a parsed tilde prefix such as `~`, `~/x`, `~+`, or `~user`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TildeExpansion {
    pub text: String,
    pub open_delimiter: String,
    pub open_delimiter_metadata: Box<WordMetadata>,
    pub prefix: String,
    pub close_delimiter: String,
    pub close_delimiter_metadata: Box<WordMetadata>,
    pub suffix: String,
    pub after_colon: bool,
    pub word_index: Option<usize>,
    pub assignment_name: Option<String>,
}

/// Represents a parsed pathname expansion pattern such as `*.rs` or `src/[ab]?`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathnamePattern {
    pub text: String,
    pub operators: Vec<String>,
    pub operator_metadata: Vec<WordMetadata>,
    pub has_star: bool,
    pub has_question: bool,
    pub has_bracket: bool,
    pub globstar: bool,
    pub word_index: Option<usize>,
    pub assignment_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuoteKind {
    Single,
    Double,
    AnsiC,
    Locale,
    /// A top-level `\x` escape quoting its character (GNU CTLESC). Nested
    /// `$(...)`/`${...}`/`` `...` `` bodies have their own quote state, so
    /// escapes inside them are never recorded here.
    Backslash,
}

/// Represents a quoted segment in a shell word before quote removal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WordQuote {
    pub text: String,
    pub open_delimiter: String,
    pub open_delimiter_metadata: Box<WordMetadata>,
    pub body: String,
    pub kind: QuoteKind,
    pub close_delimiter: String,
    pub close_delimiter_metadata: Box<WordMetadata>,
    pub word_index: Option<usize>,
    pub assignment_name: Option<String>,
}

/// Structured metadata for words stored outside a simple command word list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WordMetadata {
    pub word_index: usize,
    pub value: String,
    pub raw: String,
    // brace / command-substitution / parameter / arithmetic / tilde
    // expansion records used to be stored here; wt44/parse4 stopped
    // every scan that fed them (the executor re-derives all of them
    // from the word text at consumption time), so the vectors were
    // empty on every instance — their storage is removed (perf F4
    // node diet). Only the two record kinds with live consumers
    // remain, plus word_quotes below. The per-word extglob record
    // went the same way (redundancy R4): no production reader in
    // either repo — the live store is the CommandNode aggregate,
    // which push_command_word fills from WordScans directly.
    // The word-quote record followed in the 1.5.0 migration: it
    // was always empty (the executor re-derives quoting from the
    // raw word at consumption time) and its last reader —
    // niubash-runtime's drive-letter admission — dropped the
    // read, so the storage is removed like the kinds above.
    // (ArrayElementAssignment::word_quotes is a different, live
    // field and stays.)
    pub process_substitutions: Vec<ProcessSubstitution>,
    pub pathname_patterns: Vec<PathnamePattern>,
    /// The locale name under which this word's dollar-quoted backslash-u /
    /// backslash-U escapes were decoded at lex time - Some only for words
    /// whose raw carries such an escape (the one lex product whose value is
    /// locale-dependent, lib/sh/strtrans.c ansicstr). The rubash#353
    /// re-derivation compares it with the word's source line's read-time
    /// locale.
    pub lex_locale: Option<String>,
}

impl WordMetadata {
    pub fn literal(word_index: usize, value: String, raw: String) -> Self {
        Self {
            word_index,
            value,
            raw,
            process_substitutions: Vec::new(),
            pathname_patterns: Vec::new(),
            lex_locale: None,
        }
    }

    pub fn new(word_index: usize, value: String, raw: String) -> Self {
        let process_substitutions =
            super::super::process_substitutions_in_word_with_raw(&value, &raw)
                .into_iter()
                .map(|mut substitution| {
                    substitution.word_index = Some(word_index);
                    substitution
                })
                .collect();

        Self {
            word_index,
            // wt44/parse4: parameter / arithmetic / brace / tilde expansion
            // records and command-substitution records
            // stay empty — GNU runs no per-word expansion analyses at parse
            // time (parse.y:5305 read_token_word builds the word once;
            // subst.c analyzes at execution); this port's executor
            // re-derives all of them from the word text at their
            // consumption points (comsub execution parses the body itself,
            // pretty-print rendering re-scans the word, the conditional
            // `=~` check re-scans the raw).
            process_substitutions,
            pathname_patterns: super::super::pathname_patterns_in_word(&value, &raw),
            lex_locale: if crate::lexer::raw_has_ansi_u_escape(&raw) {
                Some(crate::locale::locale_name())
            } else {
                None
            },
            value,
            raw,
        }
    }

    /// Build metadata from scans the CALLER already ran. GNU parse.y
    /// read_token_word (parse.y:5305) assembles a word in ONE pass and
    /// make_cmd.c make_simple_command stores the WORD_DESC once — the
    /// parser must not re-run the per-word expansion scans that the
    /// word intake already performed (the duplicated scans also
    /// re-parsed every `$(...)` body a second time). The tagging applied
    /// here is exactly `WordMetadata::new`'s: command and process
    /// substitutions carry `word_index`; every other kind stays untagged,
    /// byte-identical to `new`'s output for the same word.
    pub fn from_scans(
        word_index: usize,
        value: String,
        raw: String,
        process_substitutions: Vec<ProcessSubstitution>,
        pathname_patterns: Vec<PathnamePattern>,
    ) -> Self {
        let process_substitutions = process_substitutions
            .into_iter()
            .map(|mut substitution| {
                substitution.word_index = Some(word_index);
                substitution
            })
            .collect();
        Self {
            word_index,
            // See `new` for why the non-live kinds stay empty (wt44/parse4).
            process_substitutions,
            pathname_patterns,
            lex_locale: if crate::lexer::raw_has_ansi_u_escape(&raw) {
                Some(crate::locale::locale_name())
            } else {
                None
            },
            value,
            raw,
        }
    }
}

/// Represents a narrow `case` compound command.
#[derive(Debug, Clone)]
pub struct CaseCommand {
    pub keyword: String,
    pub keyword_metadata: Box<WordMetadata>,
    pub word: String,
    pub word_metadata: WordMetadata,
    pub in_keyword: String,
    pub in_keyword_metadata: Box<WordMetadata>,
    pub clauses: Vec<CaseClause>,
    pub end_keyword: String,
    pub end_keyword_metadata: Box<WordMetadata>,
}

#[derive(Debug, Clone)]
pub struct CaseClause {
    pub pattern_open_delimiter: Option<String>,
    pub pattern_open_delimiter_metadata: Option<Box<WordMetadata>>,
    pub patterns: Vec<String>,
    pub pattern_separators: Vec<String>,
    pub pattern_separator_metadata: Vec<WordMetadata>,
    pub pattern_close_delimiter: String,
    pub pattern_close_delimiter_metadata: Box<WordMetadata>,
    pub pattern_nodes: Vec<CasePattern>,
    pub body: Vec<CommandNode>,
    pub terminator: CaseTerminator,
    pub terminator_text: Option<String>,
    pub terminator_metadata: Option<Box<WordMetadata>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CasePattern {
    pub text: String,
    pub raw_text: String,
    pub operators: Vec<String>,
    pub operator_metadata: Vec<WordMetadata>,
    pub extglob_patterns: Vec<ExtglobPattern>,
    // The brace / parameter / arithmetic records are removed
    // (redundancy R4): empty on every instance, zero readers in
    // either repo.
    pub clause_index: usize,
    pub pattern_index: usize,
    pub has_glob: bool,
    pub has_extglob: bool,
    pub negated_extglob: bool,
}

impl CasePattern {
    pub fn new(text: String, clause_index: usize, pattern_index: usize) -> Self {
        Self::new_with_raw(text.clone(), text, clause_index, pattern_index)
    }

    pub fn new_with_raw(
        text: String,
        raw_text: String,
        clause_index: usize,
        pattern_index: usize,
    ) -> Self {
        let operators = case_pattern_operators(&raw_text);
        let operator_metadata = operators
            .iter()
            .map(|operator| WordMetadata::literal(0, operator.to_string(), operator.to_string()))
            .collect();
        Self {
            has_glob: case_pattern_has_glob(&operators),
            has_extglob: case_pattern_has_extglob(&operators),
            negated_extglob: operators.iter().any(|operator| operator == "!("),
            operators,
            operator_metadata,
            extglob_patterns: super::super::extglob_patterns_in_word_with_raw(&text, &raw_text),
            raw_text,
            text,
            clause_index,
            pattern_index,
        }
    }
}

pub(super) fn case_pattern_has_glob(operators: &[String]) -> bool {
    operators
        .iter()
        .any(|operator| operator == "*" || operator == "?" || operator.starts_with('['))
}

pub(super) fn case_pattern_has_extglob(operators: &[String]) -> bool {
    operators
        .iter()
        .any(|operator| matches!(operator.as_str(), "@(" | "*(" | "+(" | "?(" | "!("))
}

pub(super) fn case_pattern_operators(raw_pattern: &str) -> Vec<String> {
    let chars = raw_pattern.chars().collect::<Vec<_>>();
    let mut operators = Vec::new();
    let mut index = 0usize;
    while index < chars.len() {
        if chars[index] == '$' && chars.get(index + 1) == Some(&'\'') {
            if let Some(next_index) = skip_case_pattern_quoted(&chars, index + 2, '\'') {
                index = next_index;
                continue;
            }
        }

        if chars[index] == '$' && chars.get(index + 1) == Some(&'"') {
            if let Some(next_index) = skip_case_pattern_quoted(&chars, index + 2, '"') {
                index = next_index;
                continue;
            }
        }

        if chars[index] == '\'' {
            if let Some(next_index) = skip_case_pattern_quoted(&chars, index + 1, '\'') {
                index = next_index;
                continue;
            }
        }

        if chars[index] == '"' {
            if let Some(next_index) = skip_case_pattern_quoted(&chars, index + 1, '"') {
                index = next_index;
                continue;
            }
        }

        match chars[index] {
            '@' | '!' | '+' | '?' | '*' if chars.get(index + 1) == Some(&'(') => {
                operators.push(chars[index..=index + 1].iter().collect());
                index += 2;
                continue;
            }
            '*' if chars.get(index + 1) == Some(&'*') => {
                operators.push("**".to_string());
                index += 2;
                continue;
            }
            '*' => operators.push("*".to_string()),
            '?' => operators.push("?".to_string()),
            '[' => {
                let mut end = index + 1;
                while end < chars.len() && chars[end] != ']' {
                    if chars[end] == '\\' {
                        end += 1;
                    }
                    end += 1;
                }
                if end < chars.len() {
                    operators.push(chars[index..=end].iter().collect());
                    index = end + 1;
                    continue;
                }
            }
            '|' => operators.push("|".to_string()),
            '\\' => {
                index += 2;
                continue;
            }
            _ => {}
        }
        index += 1;
    }
    operators
}

fn skip_case_pattern_quoted(chars: &[char], start: usize, delimiter: char) -> Option<usize> {
    let mut index = start;
    let mut escaped = false;
    while index < chars.len() {
        let ch = chars[index];
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        if delimiter == '"' && ch == '\\' {
            escaped = true;
            index += 1;
            continue;
        }
        if ch == delimiter {
            return Some(index + 1);
        }
        index += 1;
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaseTerminator {
    Break,
    FallThrough,
    TestNext,
}

/// Represents a `select name [in words ...]; do ...; done` compound command.
#[derive(Debug, Clone)]
pub struct SelectCommand {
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

/// Represents a narrow `name() { ...; }` shell function definition.
#[derive(Debug, Clone)]
pub struct FunctionCommand {
    pub name: String,
    pub name_metadata: WordMetadata,
    pub body: Vec<CommandNode>,
    pub keyword: bool,
    pub keyword_text: Option<String>,
    pub keyword_metadata: Option<Box<WordMetadata>>,
    pub has_parentheses: bool,
    pub open_paren: Option<String>,
    pub open_paren_metadata: Option<Box<WordMetadata>>,
    pub close_paren: Option<String>,
    pub close_paren_metadata: Option<Box<WordMetadata>>,
    pub body_kind: FunctionBodyKind,
    pub body_open_delimiter: Option<String>,
    pub body_open_delimiter_metadata: Option<Box<WordMetadata>>,
    pub body_close_delimiter: Option<String>,
    pub body_close_delimiter_metadata: Option<Box<WordMetadata>>,
    pub body_start: Option<usize>,
    pub body_end: Option<usize>,
    /// Line of the token that closes the function body (the `}` of a brace
    /// group, or the `)` of a parenthesized body). GNU reports function-name
    /// validation errors at this "last parsed line" (execute_cmd.c
    /// execute_intern_function via line_number), so the executor uses it for
    /// err_invalidid / special-builtin diagnostics.
    pub body_end_line: Option<usize>,
    /// Line of the token that opens the function body (the `{` of a brace
    /// group, the `(` of a parenthesized body). GNU execute_cmd.c:5351 sets
    /// line_number = function_line_number = tc->line (the body command's
    /// line) before the function-entry DEBUG fire, so a functraced function
    /// reports the body-open line (trap.tests: "func2[43] debug").
    pub body_open_line: Option<usize>,
    /// The verbatim brace-group body text plus its absolute starting line,
    /// kept ONLY when the alias-blind body parse produced a parse-error
    /// node. GNU expands aliases in the reader (parse.y:3249
    /// alias_expand_token) — an alias supplying a compound opener
    /// (`alias forever='while :;'`) parses structurally, which a token-level
    /// body parse cannot see. The executor retries this source through the
    /// alias stream at definition time before the diagnostic stands.
    pub unparsed_body_source: Option<(String, usize)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FunctionBodyKind {
    BraceGroup,
    Subshell,
    CommandSequence,
    CompoundCommand,
}

/// Represents `coproc [NAME] command [args...]` or `coproc [NAME] { body; }`
#[derive(Debug, Clone)]
pub struct CoprocCommand {
    pub keyword: String,
    pub keyword_metadata: Box<WordMetadata>,
    /// Optional name (defaults to COPROC)
    pub name: Option<String>,
    pub name_metadata: Option<Box<WordMetadata>>,
    /// The command words (for simple commands)
    pub words: Vec<String>,
    pub word_metadata: Vec<WordMetadata>,
    pub body_kind: CoprocBodyKind,
    pub body_open_delimiter: Option<String>,
    pub body_open_delimiter_metadata: Option<Box<WordMetadata>>,
    pub body_close_delimiter: Option<String>,
    pub body_close_delimiter_metadata: Option<Box<WordMetadata>>,
    /// Brace group body (for compound commands)
    pub body: Option<Vec<CommandNode>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoprocBodyKind {
    SimpleCommand,
    BraceGroup,
    Subshell,
    CommandSequence,
    CompoundCommand,
}
