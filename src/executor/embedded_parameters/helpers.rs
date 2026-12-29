use crate::executor::embedded_mutations::mark_expansion_whitespace;
use crate::executor::markers::DATA_DOLLAR;
use crate::executor::Executor;

/// rubash#2216 expansion-result protection for the plain walk (the
/// `expand_word` entry): a result's backslashes ride as
/// ASSIGN_EXPANSION_BACKSLASH — the same registry carrier the #218
/// assignment-RHS port uses — so `expand_word`'s trailing unescape
/// pass cannot read them as source escape syntax. Mirrors the mut
/// walker's protect_rhs_value (embedded_mutations.rs, rubash#2210);
/// GNU's invariant is subst.c:4773 quote_string (CTLESC-prefix every
/// character of a merged result) with subst.c:4807 dequote_string
/// stripping only the protection bytes.
pub(super) fn protect_result_backslashes(value: &str, protect: bool) -> std::borrow::Cow<'_, str> {
    if protect && value.contains('\\') {
        std::borrow::Cow::Owned(value.replace(
            '\\',
            crate::executor::markers::ASSIGN_EXPANSION_BACKSLASH_STR,
        ))
    } else {
        std::borrow::Cow::Borrowed(value)
    }
}

/// Expansion-result protection for the preserve-quotes compound walker.
/// GNU subst.c:11862 `add_quoted_string:` -> `quote_string`
/// (subst.c:4773) CTLESC-protects every parameter/command-substitution
/// result merged into a word, so no later pass — the declaration builtin's
/// operand re-lex (`expand_compound_assignment_rhs`), the storage
/// tokenizer's quote removal — can read expansion bytes as source-word
/// escape/expansion syntax. This is the non-mut walker's port: data
/// backslashes ride as ASSIGN_EXPANSION_BACKSLASH (the same registry
/// carrier the #218 assignment-RHS walker uses), `$`/backtick data as the
/// hoisted-span content carriers E30A/E30B, and quote data as
/// E30E/E30F; command-substitution payload carriers (\x15/\x1f/\x1a/
/// \x18/\x17) normalize to the same family. Every consumer boundary
/// (compound_element_expansion_text wrap sites,
/// dequote_compound_element_rhs, unquote_storage_value,
/// expand_compound_assignment_rhs) decodes them after its final unescape.
pub(super) fn push_preserved_expansion_output(output: &mut String, value: &str, in_double: bool) {
    let tagged = value
        .replace(
            '\\',
            crate::executor::markers::ASSIGN_EXPANSION_BACKSLASH_STR,
        )
        .replace('$', crate::executor::markers::ASSIGN_SQ_DOLLAR_STR)
        .replace('`', crate::executor::markers::ASSIGN_SQ_BACKTICK_STR)
        .replace('"', crate::executor::markers::ASSIGN_EXPANSION_DQUOTE_STR)
        .replace('\'', crate::executor::markers::ASSIGN_EXPANSION_SQUOTE_STR)
        .replace(
            crate::executor::markers::PROTECTED_BACKSLASH_STR,
            crate::executor::markers::ASSIGN_EXPANSION_BACKSLASH_STR,
        )
        .replace(DATA_DOLLAR, crate::executor::markers::ASSIGN_SQ_DOLLAR_STR)
        .replace(
            crate::executor::markers::DATA_BACKTICK_STR,
            crate::executor::markers::ASSIGN_SQ_BACKTICK_STR,
        )
        .replace(
            crate::executor::markers::DATA_DQUOTE,
            crate::executor::markers::ASSIGN_EXPANSION_DQUOTE_STR,
        )
        .replace(
            crate::executor::markers::DATA_SQUOTE,
            crate::executor::markers::ASSIGN_EXPANSION_SQUOTE_STR,
        );
    if in_double {
        // Inside a `"` span the result never field-splits, so only the
        // syntax protection applies (mark_expansion_whitespace is the
        // !in_double split-boundary tag).
        output.push_str(&tagged);
    } else {
        output.push_str(&mark_expansion_whitespace(&tagged, true));
    }
}

impl Executor {
    pub(in crate::executor) fn expand_embedded_parameters_preserving_escaped_single_quotes(
        &self,
        word: &str,
    ) -> String {
        const PROTECTED_ESCAPED_SINGLE_QUOTE: char =
            crate::executor::markers::PROTECTED_ESCAPED_SQUOTE;
        const PROTECTED_LITERAL_BACKSLASH: char =
            crate::executor::markers::PROTECTED_LITERAL_BACKSLASH;
        const PROTECTED_LITERAL_DOLLAR: char = crate::executor::markers::PROTECTED_LITERAL_DOLLAR;
        let mut escaped_dollar_protected = String::with_capacity(word.len());
        let chars: Vec<char> = word.chars().collect();
        let mut idx = 0usize;
        while idx < chars.len() {
            let ch = chars[idx];
            // rubash#4653: `\$` inside a nested `$(...)`, `${...}`, or `` `...` ``
            // belongs to that inner substitution's own quoting context and must
            // not be rewritten by the outer pattern-level backslash pass.
            if ch == '$' && chars.get(idx + 1) == Some(&'(') {
                if let Some(end) = crate::lexer::skip_parenthesized_unit_corrected(&chars, idx + 1)
                {
                    escaped_dollar_protected.extend(chars[idx..end].iter());
                    idx = end;
                    continue;
                }
            }
            if ch == '$' && chars.get(idx + 1) == Some(&'{') {
                let after: String = chars[idx + 2..].iter().collect();
                if let Some(end_chars) =
                    crate::executor::parameter_ops::matching_parameter_brace(&after)
                        .and_then(|end| after.get(..end))
                        .map(|prefix| prefix.chars().count())
                {
                    escaped_dollar_protected.extend(chars[idx..idx + 2 + end_chars + 1].iter());
                    idx += 2 + end_chars + 1;
                    continue;
                }
            }
            if ch == '`' {
                escaped_dollar_protected.push(ch);
                idx += 1;
                while idx < chars.len() {
                    let bt = chars[idx];
                    escaped_dollar_protected.push(bt);
                    idx += 1;
                    if bt == '\\' && idx < chars.len() {
                        escaped_dollar_protected.push(chars[idx]);
                        idx += 1;
                        continue;
                    }
                    if bt == '`' {
                        break;
                    }
                }
                continue;
            }
            if ch == '\\' {
                let mut slash_count = 1usize;
                idx += 1;
                while idx < chars.len() && chars[idx] == '\\' {
                    idx += 1;
                    slash_count += 1;
                }
                if chars.get(idx) == Some(&'$') {
                    if matches!(slash_count % 4, 1 | 2) {
                        idx += 1;
                        // subst.c:5683 getpattern keeps expansion data
                        // distinct from source quoting. A variable can supply
                        // a literal DC2, but never a NUL-prefixed marker.
                        escaped_dollar_protected.push('\0');
                        escaped_dollar_protected.push(PROTECTED_LITERAL_DOLLAR);
                    } else {
                        // Three or four source slashes leave one quoting
                        // slash before an expanding dollar after shell quote
                        // removal; larger groups repeat this pattern.
                        for _ in 0..(slash_count / 4).max(1) {
                            escaped_dollar_protected.push('\\');
                        }
                    }
                } else {
                    for _ in 0..slash_count {
                        escaped_dollar_protected.push('\\');
                    }
                }
            } else {
                escaped_dollar_protected.push(ch);
                idx += 1;
            }
        }
        let protected = escaped_dollar_protected
            .replace(
                crate::executor::markers::DATA_SQUOTE,
                crate::executor::markers::PROTECTED_ESCAPED_SQUOTE_STR,
            )
            .replace(
                crate::executor::markers::DATA_BACKSLASH,
                &PROTECTED_LITERAL_BACKSLASH.to_string(),
            );
        self.expand_embedded_parameters(&protected)
            .replace(
                PROTECTED_ESCAPED_SINGLE_QUOTE,
                crate::executor::markers::DATA_SQUOTE_STR,
            )
            .replace(
                PROTECTED_LITERAL_BACKSLASH,
                crate::executor::markers::DATA_BACKSLASH_STR,
            )
            .replace(&format!("\0{PROTECTED_LITERAL_DOLLAR}"), "$")
            // Decode protected backslash from command substitution output.
            // protect_command_substitution_output converts `\` to `\x15`;
            // expand_embedded_parameters_inner does not decode it, so it
            // survives expansion.  In a pattern context the `\x15` must be
            // restored to `\` so the pattern matcher sees a literal
            // backslash (comsub2.sub: `${qpath//"`printf '%s' \\`"/}`).
            .replace(crate::executor::markers::PROTECTED_BACKSLASH, "\\")
    }
}

pub(super) fn decode_backtick_substitution_source(source: &str) -> String {
    source
        .replace(crate::executor::markers::DATA_BACKTICK, "`")
        .replace(
            [
                crate::executor::markers::CTLESC,
                crate::lexer::PARAM_NAME_END_MARKER,
            ],
            "",
        )
        .replace(DATA_DOLLAR, "$")
        .replace(crate::executor::markers::PROTECTED_BACKSLASH, "\\")
}

pub(super) fn push_backtick_escaped_source_char(
    source: &mut String,
    ch: char,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) {
    match ch {
        '$' | '`' | '\\' => source.push(ch),
        '\n' => {}
        '\r' if chars.peek().copied() == Some('\n') => {
            chars.next();
        }
        _ => {
            source.push('\\');
            source.push(ch);
        }
    }
}

pub(super) fn update_command_substitution_case_depth(
    ch: char,
    single: bool,
    double: bool,
    word: &mut String,
    case_depth: &mut usize,
) {
    if single || double {
        word.clear();
        return;
    }

    // rubash#4442: `$`, `{` and `}` are word-internal punctuation:
    // a case subject such as `${A}${B}` or `$x$y` is ONE word in
    // GNU grammar, however many expansion segments it contains.
    // Feeding these chars through the completion path below
    // completes one "word" per segment, and the second completion
    // (stage already 2) zeroes the stage before `in` arrives --
    // `in` is then never recognized, the pattern region never
    // arms, and the pattern's `)` is misread as the end of the
    // command substitution, leaving the clause's `;;` outside it
    // (syntax error near unexpected token `;;').
    if matches!(ch, '$' | '{' | '}') {
        word.push('\u{1}');
        return;
    }

    if ch == '_' || ch.is_ascii_alphanumeric() {
        word.push(ch);
        return;
    }

    match word.as_str() {
        "case" => *case_depth += 1,
        "esac" => *case_depth = case_depth.saturating_sub(1),
        _ => {}
    }
    word.clear();
}
