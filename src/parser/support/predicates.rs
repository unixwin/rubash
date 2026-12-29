//! Command-shape, function-name, and empty-compound-body predicates.

use super::*;

/// GNU parse.y:1054 `function_def: WORD '(' ')' newline_list function_body'.
/// The LALR parser shifts a `(' that arrives after EXACTLY ONE WORD at
/// command position as a function-head candidate: a pending `!' inversion
/// still allows the shift (GNU `! +(a|b)' errors at `a'), while anything
/// that already committed the parse to `simple_command' — a second word, an
/// assignment prefix (`x=1 y=2 +(a|b)' errors at `('), or a redirection
/// prefix (`>f (a)' errors at `(') — does not. Word-DERIVED records
/// (expansions, quotes, extglob patterns) ride on the single word and never
/// disqualify it; `__RUBASH_*' marker pairs share the assignments list with
/// real assignments and are likewise ignored. The structural fields are
/// exactly what `command_is_empty` checks once the word itself is stripped.
pub(in crate::parser) fn lone_word_function_head_candidate(cmd: &CommandNode) -> bool {
    if cmd.words.len() != 1 {
        return false;
    }
    let mut bare = cmd.clone();
    bare.inverted = false;
    bare.words.clear();
    bare.word_kinds.clear();
    bare.assignments
        .retain(|(name, _)| !name.starts_with("__RUBASH_"));
    bare.process_substitutions.clear();
    bare.extglob_patterns.clear();
    bare.pathname_patterns.clear();
    command_is_empty(&bare)
}

pub(in crate::parser) fn command_is_empty(cmd: &CommandNode) -> bool {
    cmd.words.is_empty()
        && cmd.assignments.is_empty()
        && cmd.compound_assignments.is_empty()
        && cmd.array_element_assignments.is_empty()
        && cmd.process_substitutions.is_empty()
        && cmd.extglob_patterns.is_empty()
        && cmd.pathname_patterns.is_empty()
        && cmd.heredoc.is_none()
        && cmd.heredoc_delimiter.is_none()
        && cmd.heredoc_redirects.is_empty()
        && cmd.here_string.is_none()
        && cmd.redirect_in.is_none()
        && cmd.redirect_out.is_none()
        && cmd.append.is_none()
        && cmd.redirect_err.is_none()
        && cmd.redirect_err_append.is_none()
        && cmd.redirects.is_empty()
        && cmd.pipe.is_none()
        && !cmd.background
        && cmd.and_or.is_none()
        && !cmd.inverted
        && cmd.pipeline_command.is_none()
        && cmd.and_or_list.is_none()
        && cmd.time_command.is_none()
        && cmd.background_command.is_none()
        && cmd.inverted_command.is_none()
        && cmd.for_command.is_none()
        && cmd.arithmetic_command.is_none()
        && cmd.if_command.is_none()
        && cmd.loop_command.is_none()
        && cmd.conditional_command.is_none()
        && cmd.subshell_command.is_none()
        && cmd.case_command.is_none()
        && cmd.select_command.is_none()
        && cmd.function_command.is_none()
        && cmd.brace_group.is_none()
        && cmd.coproc_command.is_none()
}

pub(in crate::parser) fn command_is_open_conditional(cmd: &CommandNode) -> bool {
    (cmd.words.first().map(String::as_str) == Some("[[")
        || (matches!(cmd.words.first().map(String::as_str), Some("if" | "elif"))
            && cmd.words.get(1).map(String::as_str) == Some("[[")))
        && !cmd.words.iter().any(|word| word == "]]")
}

pub(in crate::parser) fn command_accepts_embedded_arithmetic_command(cmd: &CommandNode) -> bool {
    matches!(
        cmd.words.first().map(String::as_str),
        Some("if" | "elif" | "while" | "until" | "do" | "then" | "else")
    ) && cmd.words.len() == 1
}

/// GNU parse.y:1054-1061 function_def: `WORD '(' ')' newline_list
/// function_body` — the grammar accepts ANY word as the candidate name; `{`
/// and `}` are ordinary word characters (syntax.h:29-30), so
/// `ble/x:{s}/d` and `{x}' parse as function definitions (rubash#244).
/// Character rejection happens only at definition time
/// (execute_cmd.c:6289 execute_intern_function -> general.c:445
/// valid_function_word), which the executor models separately
/// (executor/function_calls.rs define_function). What remains here is only
/// what can never be an unquoted word's text: real shell break characters
/// and operator bytes (these only reach a word value inside `$(...)` /
/// `${...}` spans — the `$' family, owned by the executor's W_HASDOLLAR
/// check).
pub(in crate::parser) fn is_function_name(name: &str) -> bool {
    if name.is_empty() || name.contains('=') {
        return false;
    }

    !mask_expansion_spans(name)
        .chars()
        .any(|ch| ch.is_whitespace() || matches!(ch, '(' | ')' | ';' | '&' | '|'))
}

/// Mask the `$' family (command/parameter/arithmetic substitution) and
/// backquote spans in a word VALUE before structural admission checks.
/// GNU's lexer folds an unquoted `$( ... )' into the current WORD while
/// scanning (parse.y:5513-5532 `$(' branch -> parse_comsub), so the bytes
/// inside the span are the substitution's text, not word structure: the
/// word `f$()g' is one WORD whose dequoted value happens to contain `('
/// and `)' (rubash#462). What the span expands to is the executor's
/// business (valid_function_word / W_HASDOLLAR at definition time); the
/// parser only checks the word's own structure around the spans.
pub(in crate::parser) fn mask_expansion_spans(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let chars: Vec<char> = name.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '$' if i + 1 < chars.len() && chars[i + 1] == '(' => {
                let mut depth = 0usize;
                i += 1;
                while i < chars.len() {
                    if chars[i] == '(' {
                        depth += 1;
                    } else if chars[i] == ')' {
                        depth -= 1;
                        if depth == 0 {
                            i += 1;
                            break;
                        }
                    }
                    i += 1;
                }
            }
            '$' if i + 1 < chars.len() && chars[i + 1] == '{' => {
                let mut depth = 0usize;
                i += 1;
                while i < chars.len() {
                    if chars[i] == '{' {
                        depth += 1;
                    } else if chars[i] == '}' {
                        depth -= 1;
                        if depth == 0 {
                            i += 1;
                            break;
                        }
                    }
                    i += 1;
                }
            }
            '$' if i + 1 < chars.len() && chars[i + 1] == '[' => {
                while i < chars.len() && chars[i] != ']' {
                    i += 1;
                }
                i += 1;
            }
            '`' => {
                i += 1;
                while i < chars.len() && chars[i] != '`' {
                    i += 1;
                }
                i += 1;
            }
            ch => {
                out.push(ch);
                i += 1;
            }
        }
    }
    out
}

/// Same grammar class for the `function name { ... }' keyword form
/// (parse.y:1056-1061): any WORD, with `{`/`}` legal name characters
/// (rubash#244). See is_function_name for the executor-level split.
pub(in crate::parser) fn is_function_keyword_name(name: &str) -> bool {
    !name.is_empty()
        && !mask_expansion_spans(name)
            .chars()
            .any(|ch| ch.is_whitespace() || matches!(ch, '(' | ')' | ';' | '&' | '|'))
}

/// GNU parse.y:1097 `subshell: '(' compound_list ')'` and the
/// `DO compound_list DONE` loop/select rules (parse.y:867-872, 893-993):
/// compound_list is `newline_list list0` (parse.y:1252-1279) — newlines may
/// precede the command list, but the list itself must contain a command.
/// When the body slice between the delimiters holds nothing that can start
/// a command, the yacc lookahead at the failure point is the reported
/// token: `( )` => near `)', `( ; )` => near `;',
/// `while false; do ; done` => near `;', `while false; do done` => near
/// `done' (rubash#221). A case arm before `;;` is NOT this rule (an arm
/// body may be empty) and stays accepted.
pub(in crate::parser) fn empty_compound_body_error_node(
    tokens: &[Token],
    body_start: usize,
    close_index: usize,
) -> Option<CommandNode> {
    let close = close_index.min(tokens.len());
    let mut index = body_start.min(close);
    while index < close {
        let token = &tokens[index];
        if token.kind == TokenKind::Semicolon && token.line_break {
            // newline_list: a physical newline before the list is fine.
            index += 1;
            continue;
        }
        // The first non-newline token decides: only tokens that can never
        // begin list0's list1 leave the body empty.
        let cannot_start_command = match token.kind {
            TokenKind::Semicolon
            | TokenKind::Background
            | TokenKind::Pipe
            | TokenKind::PipeErr
            | TokenKind::And
            | TokenKind::Or => true,
            TokenKind::Word => matches!(token.value.as_str(), ";;" | ";&" | ";;&"),
            TokenKind::Keyword => {
                matches!(token.value.as_str(), "done" | "fi" | "esac" | "}" | ")")
            }
            _ => false,
        };
        if cannot_start_command {
            return Some(crate::parser::parse_loop::mismatched_closer_node(
                tokens, index, None, 0,
            ));
        }
        return None;
    }
    // Only newlines (or nothing): the closer itself is the lookahead.
    Some(crate::parser::parse_loop::mismatched_closer_node(
        tokens, close, None, 0,
    ))
}

/// GNU's function_def grammar accepts any single WORD as a candidate function
/// name; a word whose raw text differs from its dequoted value was quoted or
/// escaped (W_QUOTED), which the executor later rejects via err_invalidid.
/// The parser must still parse `'a b c' () { ...; }' as a function definition
/// so the executor can report the name error (parse.y: function_def).
pub(in crate::parser) fn is_quoted_function_name(name: &str, name_raw: &str) -> bool {
    !name_raw.is_empty() && name_raw != name
}
