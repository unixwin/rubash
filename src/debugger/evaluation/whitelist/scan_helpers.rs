use super::{check_dollar, QuoteState, RejectionKind, WhitelistRejection};

/// The operator scan for a `${...}` body with no admissible
/// name: only the writing operators can hide there.
pub(super) fn scan_body_operators(body: &[char], form: &str) -> Result<(), WhitelistRejection> {
    let mut i = 0;
    while i < body.len() {
        if body[i] == ':' && matches!(body.get(i + 1), Some('=') | Some('?')) {
            return Err(WhitelistRejection::new(
                if body[i + 1] == '=' {
                    RejectionKind::AssignmentExpansion
                } else {
                    RejectionKind::ErrorExpansion
                },
                form,
            ));
        }
        if body[i] == '=' || body[i] == '?' {
            // A leading or bare operator with no name in front
            // of it is bad-substitution territory — unless the
            // `=` is the whole body after a name we failed to
            // read, which the caller already handled. Stay
            // conservative only for the unmistakable forms.
            if i == 0 {
                return Err(WhitelistRejection::new(
                    if body[i] == '=' {
                        RejectionKind::AssignmentExpansion
                    } else {
                        RejectionKind::ErrorExpansion
                    },
                    form,
                ));
            }
        }
        i += 1;
    }
    Ok(())
}

/// Classify one arithmetic body (a `$((...))` body, a
/// subscript, or substring offset text): expansion spans inside
/// it classify recursively by the word rules, and the operator
/// inventory — taken with the parser's own arithmetic operator
/// scan over the text with expansion spans and quoted string
/// literals blanked (their contents are data, never operators:
/// `arr["a=b"]` reads a key, it does not assign) — must contain
/// no assignment and no update operator.
pub(super) fn check_arithmetic_body(chars: &[char], form: &str) -> Result<(), WhitelistRejection> {
    let mut blanked: Vec<char> = chars.to_vec();
    let mut state = QuoteState::Unquoted;
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        match state {
            QuoteState::Single => {
                blanked[i] = ' ';
                if ch == '\'' {
                    state = QuoteState::Unquoted;
                }
                i += 1;
            }
            QuoteState::Unquoted | QuoteState::Double => match ch {
                '\\' => i += 2,
                '\'' if state == QuoteState::Unquoted => {
                    blanked[i] = ' ';
                    state = QuoteState::Single;
                    i += 1;
                }
                '"' => {
                    blanked[i] = ' ';
                    state = if state == QuoteState::Double {
                        QuoteState::Unquoted
                    } else {
                        QuoteState::Double
                    };
                    i += 1;
                }
                '$' => {
                    let next = check_dollar(chars, i, form)?;
                    for slot in blanked.iter_mut().take(next).skip(i) {
                        *slot = ' ';
                    }
                    i = next;
                }
                '`' => {
                    let end = crate::parser::pathname_pattern::skip_nested_expansion(chars, i)
                        .unwrap_or(chars.len());
                    return Err(WhitelistRejection::new(
                        RejectionKind::BacktickSubstitution,
                        chars[i..end].iter().collect::<String>(),
                    ));
                }
                _ if state == QuoteState::Double => {
                    blanked[i] = ' ';
                    i += 1;
                }
                _ => i += 1,
            },
        }
    }
    let text: String = blanked.iter().collect();
    for operator in crate::parser::arithmetic_command::arithmetic_operators(&text) {
        if crate::parser::arithmetic_command::is_arithmetic_assignment_operator(&operator.text) {
            return Err(WhitelistRejection::new(
                RejectionKind::ArithmeticAssignment,
                form,
            ));
        }
        if operator.text == "++" || operator.text == "--" {
            return Err(WhitelistRejection::new(
                RejectionKind::ArithmeticUpdate,
                form,
            ));
        }
    }
    Ok(())
}

/// The end index (just past the closer) of a bracketed span
/// opening at `chars[start]`, with nesting, quoting, and nested
/// expansion spans skipped the parser's own way.
pub(super) fn matched_span_end(
    chars: &[char],
    start: usize,
    open: char,
    close: char,
) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = start;
    while i < chars.len() {
        if let Some(next) = crate::parser::pathname_pattern::skip_nested_expansion(chars, i) {
            i = next;
            continue;
        }
        match chars[i] {
            '\\' => i += 2,
            '\'' => {
                i += 1;
                while i < chars.len() && chars[i] != '\'' {
                    i += 1;
                }
                i += 1;
            }
            '"' => {
                i += 1;
                while i < chars.len() && chars[i] != '"' {
                    if chars[i] == '\\' {
                        i += 1;
                    }
                    i += 1;
                }
                i += 1;
            }
            c if c == open => {
                depth += 1;
                i += 1;
            }
            c if c == close => {
                depth -= 1;
                i += 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => i += 1,
        }
    }
    None
}

/// The end index just past a `)` span opening at `chars[start]`
/// (a process substitution's body).
pub(super) fn span_end(chars: &[char], start: usize) -> usize {
    matched_span_end(chars, start, '(', ')').unwrap_or(chars.len())
}

/// Whether a `{...}` body is a brace expansion (a top-level
/// comma list or a `..` range), as opposed to a literal brace
/// the shell leaves alone.
pub(super) fn brace_body_expands(body: &[char]) -> bool {
    let mut depth = 0usize;
    let mut i = 0;
    while i < body.len() {
        if let Some(next) = crate::parser::pathname_pattern::skip_nested_expansion(body, i) {
            i = next;
            continue;
        }
        match body[i] {
            '\\' => i += 2,
            '{' => {
                depth += 1;
                i += 1;
            }
            '}' => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            ',' if depth == 0 => return true,
            '.' if depth == 0 && body.get(i + 1) == Some(&'.') => return true,
            _ => i += 1,
        }
    }
    false
}

pub(super) fn is_name_start(ch: char) -> bool {
    ch == '_' || ch.is_ascii_alphabetic()
}

pub(super) fn is_name_char(ch: char) -> bool {
    ch == '_' || ch.is_ascii_alphanumeric()
}

/// The one-character special parameters (`$@ $* $# $? $- $$ $!
/// $0`), whose braced forms are plain reads.
pub(super) fn is_special_parameter(ch: char) -> bool {
    matches!(ch, '@' | '*' | '#' | '?' | '-' | '$' | '!' | '0')
}

/// Whether `rest` begins with something a parameter name can
/// begin with (for the `${#...}` length strip: `${#}` itself is
/// the count read and is handled by the name parse).
pub(super) fn starts_name(rest: &[char]) -> bool {
    match rest.first() {
        Some(c) => is_name_start(*c) || c.is_ascii_digit() || is_special_parameter(*c),
        None => false,
    }
}
