use super::super::*;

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
            extglob_patterns: crate::parser::extglob_patterns_in_word_with_raw(&text, &raw_text),
            raw_text,
            text,
            clause_index,
            pattern_index,
        }
    }
}

pub(in crate::parser::nodes) fn case_pattern_has_glob(operators: &[String]) -> bool {
    operators
        .iter()
        .any(|operator| operator == "*" || operator == "?" || operator.starts_with('['))
}

pub(in crate::parser::nodes) fn case_pattern_has_extglob(operators: &[String]) -> bool {
    operators
        .iter()
        .any(|operator| matches!(operator.as_str(), "@(" | "*(" | "+(" | "?(" | "!("))
}

pub(in crate::parser::nodes) fn case_pattern_operators(raw_pattern: &str) -> Vec<String> {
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
