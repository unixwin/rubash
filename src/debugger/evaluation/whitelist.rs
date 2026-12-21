use super::*;

/// Classify one word's text: every expansion span in
/// expansion-active territory must be a read-only form.
pub(super) fn check_word_text(text: &str) -> Result<(), WhitelistRejection> {
    let chars: Vec<char> = text.chars().collect();
    check_word_chars(&chars, text)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QuoteState {
    Unquoted,
    Single,
    Double,
}

/// Walk one word (or one operand fragment of one) in
/// expansion-active territory. `whole` is the text diagnostics
/// name when the offending form is the word itself (a glob).
fn check_word_chars(chars: &[char], whole: &str) -> Result<(), WhitelistRejection> {
    let mut state = QuoteState::Unquoted;
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        match state {
            QuoteState::Single => {
                if ch == '\'' {
                    state = QuoteState::Unquoted;
                }
                i += 1;
            }
            QuoteState::Unquoted | QuoteState::Double => match ch {
                // An escape quotes its character in both states
                // (in double quotes it only escapes $, `, ", \,
                // newline — skipping the next character is exact
                // for those and inert for the rest).
                '\\' => i += 2,
                '\'' if state == QuoteState::Unquoted => {
                    state = QuoteState::Single;
                    i += 1;
                }
                '"' => {
                    state = if state == QuoteState::Double {
                        QuoteState::Unquoted
                    } else {
                        QuoteState::Double
                    };
                    i += 1;
                }
                '$' => {
                    i = check_dollar(chars, i, whole)?;
                }
                '`' => {
                    let end = crate::parser::pathname_pattern::skip_nested_expansion(chars, i)
                        .unwrap_or(chars.len());
                    return Err(WhitelistRejection::new(
                        RejectionKind::BacktickSubstitution,
                        chars[i..end].iter().collect::<String>(),
                    ));
                }
                '<' | '>' if state == QuoteState::Unquoted && chars.get(i + 1) == Some(&'(') => {
                    let end = span_end(chars, i + 1);
                    return Err(WhitelistRejection::new(
                        RejectionKind::ProcessSubstitution,
                        chars[i..end].iter().collect::<String>(),
                    ));
                }
                '*' | '?' | '[' if state == QuoteState::Unquoted => {
                    return Err(WhitelistRejection::new(
                        RejectionKind::PathnamePattern,
                        whole,
                    ));
                }
                // Extglob groups are pathname patterns too (the
                // parser's own extglob record is checked at the
                // command level as well; this arm keeps operand
                // fragments, which have no AST, covered).
                '@' | '+' if state == QuoteState::Unquoted && chars.get(i + 1) == Some(&'(') => {
                    return Err(WhitelistRejection::new(
                        RejectionKind::PathnamePattern,
                        whole,
                    ));
                }
                '{' if state == QuoteState::Unquoted => {
                    if let Some(end) = matched_span_end(chars, i, '{', '}') {
                        if brace_body_expands(&chars[i + 1..end - 1]) {
                            return Err(WhitelistRejection::new(
                                RejectionKind::BraceExpansion,
                                chars[i..end].iter().collect::<String>(),
                            ));
                        }
                    }
                    i += 1;
                }
                _ => i += 1,
            },
        }
    }
    Ok(())
}

/// Classify the `$` construct at `chars[i]`; returns the index
/// just past it.
fn check_dollar(chars: &[char], i: usize, _whole: &str) -> Result<usize, WhitelistRejection> {
    match chars.get(i + 1) {
        None => Ok(i + 1),
        Some('(') => {
            let end = crate::parser::pathname_pattern::skip_nested_expansion(chars, i)
                .unwrap_or(chars.len());
            if chars.get(i + 2) == Some(&'(') {
                // Arithmetic expansion: classify the body.
                let body_end = if end >= i + 5 && chars[end - 1] == ')' && chars[end - 2] == ')' {
                    end - 2
                } else {
                    end
                };
                let form: String = chars[i..end].iter().collect();
                if i + 3 <= body_end {
                    check_arithmetic_body(&chars[i + 3..body_end], &form)?;
                }
                Ok(end)
            } else {
                Err(WhitelistRejection::new(
                    RejectionKind::CommandSubstitution,
                    chars[i..end].iter().collect::<String>(),
                ))
            }
        }
        Some('{') => {
            let end = crate::parser::pathname_pattern::skip_nested_expansion(chars, i)
                .unwrap_or(chars.len());
            let form: String = chars[i..end].iter().collect();
            let body = if end >= i + 3 && chars[end - 1] == '}' {
                &chars[i + 2..end - 1]
            } else {
                &chars[i + 2..end]
            };
            // The nofork command substitutions (parse.y FUNSUB):
            // `${ cmd; }` and `${| cmd; }` execute.
            if matches!(body.first(), Some('|') | Some(' ') | Some('\t')) {
                return Err(WhitelistRejection::new(
                    RejectionKind::CommandSubstitution,
                    form,
                ));
            }
            classify_braced_body(body, &form)?;
            Ok(end)
        }
        Some('\'') => {
            // $'...': ANSI-C quoting — inert literal text.
            let mut j = i + 2;
            while j < chars.len() {
                match chars[j] {
                    '\\' => j += 2,
                    '\'' => return Ok(j + 1),
                    _ => j += 1,
                }
            }
            Ok(chars.len())
        }
        // $"...": locale string — the quote toggles the walk's
        // Double state on the next iteration, expansions inside
        // stay expansion-active.
        Some('"') => Ok(i + 1),
        Some('`') => {
            // The backquote opens on the next iteration and is
            // rejected there.
            Ok(i + 1)
        }
        Some(c) if is_name_start(*c) => {
            let mut j = i + 1;
            while j < chars.len() && is_name_char(chars[j]) {
                j += 1;
            }
            Ok(j)
        }
        Some(c) if c.is_ascii_digit() => {
            let mut j = i + 1;
            while j < chars.len() && chars[j].is_ascii_digit() {
                j += 1;
            }
            Ok(j)
        }
        Some(c) if is_special_parameter(*c) => Ok(i + 2),
        _ => Ok(i + 1),
    }
}

/// Classify one `${...}` body: name (with length marker and
/// indirection), optional subscript, and the operator class.
fn classify_braced_body(body: &[char], form: &str) -> Result<(), WhitelistRejection> {
    let mut rest = body;
    // Length form: ${#name}, ${#name[sub]}, ${#@}...
    if rest.len() > 1 && rest[0] == '#' && starts_name(&rest[1..]) {
        rest = &rest[1..];
    }
    // Indirection: ${!name}, ${!name[@]}; the name-list forms
    // ${!prefix*} / ${!prefix@} end at the marker below.
    if rest.len() > 1 && rest[0] == '!' {
        rest = &rest[1..];
    }
    if rest.is_empty() {
        return Ok(());
    }
    // The name.
    let first = rest[0];
    let name_end = if first.is_ascii_digit() {
        let mut j = 0;
        while j < rest.len() && rest[j].is_ascii_digit() {
            j += 1;
        }
        j
    } else if is_name_start(first) {
        let mut j = 0;
        while j < rest.len() && is_name_char(rest[j]) {
            j += 1;
        }
        j
    } else if is_special_parameter(first) {
        1
    } else {
        // No name the grammar admits: scan the whole body for
        // the writing operators at face value (a malformed form
        // cannot smuggle a write past the scan), and let the
        // expansion itself report the bad substitution.
        return scan_body_operators(rest, form);
    };
    rest = &rest[name_end..];
    // Optional subscript: its text is arithmetic context (plus
    // expansion spans of its own).
    if rest.first() == Some(&'[') {
        let end = matched_span_end(rest, 0, '[', ']').unwrap_or(rest.len());
        let inner = if end >= 2 && rest[end - 1] == ']' {
            &rest[1..end - 1]
        } else {
            &rest[1..end]
        };
        if inner != ['@'] && inner != ['*'] {
            check_arithmetic_body(inner, form)?;
        }
        rest = &rest[end..];
    }
    if rest.is_empty() {
        return Ok(());
    }
    // The operator class (subst.c's parameter_brace_expand arms).
    match rest[0] {
        ':' if rest.len() >= 2 => match rest[1] {
            '-' | '+' => check_word_chars(&rest[2..], form),
            '=' => Err(WhitelistRejection::new(
                RejectionKind::AssignmentExpansion,
                form,
            )),
            '?' => Err(WhitelistRejection::new(RejectionKind::ErrorExpansion, form)),
            // Substring: the offset/length text is arithmetic.
            _ => check_arithmetic_body(&rest[1..], form),
        },
        '-' | '+' => check_word_chars(&rest[1..], form),
        '=' => Err(WhitelistRejection::new(
            RejectionKind::AssignmentExpansion,
            form,
        )),
        '?' => Err(WhitelistRejection::new(RejectionKind::ErrorExpansion, form)),
        '#' | '%' => {
            let op_len = if rest.get(1) == Some(&rest[0]) { 2 } else { 1 };
            check_word_chars(&rest[op_len..], form)
        }
        '/' => check_word_chars(&rest[1..], form),
        '^' | ',' | '~' => {
            let op_len = if rest.get(1) == Some(&rest[0]) { 2 } else { 1 };
            let operand = &rest[op_len..];
            if operand.is_empty() {
                Ok(())
            } else {
                check_word_chars(operand, form)
            }
        }
        // `@` transforms are pure string operations. Anything
        // else names no form with power; the expansion itself
        // owns reporting a bad substitution.
        _ => Ok(()),
    }
}

/// The operator scan for a `${...}` body with no admissible
/// name: only the writing operators can hide there.
fn scan_body_operators(body: &[char], form: &str) -> Result<(), WhitelistRejection> {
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
fn check_arithmetic_body(chars: &[char], form: &str) -> Result<(), WhitelistRejection> {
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
fn matched_span_end(chars: &[char], start: usize, open: char, close: char) -> Option<usize> {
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
fn span_end(chars: &[char], start: usize) -> usize {
    matched_span_end(chars, start, '(', ')').unwrap_or(chars.len())
}

/// Whether a `{...}` body is a brace expansion (a top-level
/// comma list or a `..` range), as opposed to a literal brace
/// the shell leaves alone.
fn brace_body_expands(body: &[char]) -> bool {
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

fn is_name_start(ch: char) -> bool {
    ch == '_' || ch.is_ascii_alphabetic()
}

fn is_name_char(ch: char) -> bool {
    ch == '_' || ch.is_ascii_alphanumeric()
}

/// The one-character special parameters (`$@ $* $# $? $- $$ $!
/// $0`), whose braced forms are plain reads.
fn is_special_parameter(ch: char) -> bool {
    matches!(ch, '@' | '*' | '#' | '?' | '-' | '$' | '!' | '0')
}

/// Whether `rest` begins with something a parameter name can
/// begin with (for the `${#...}` length strip: `${#}` itself is
/// the count read and is handled by the name parse).
fn starts_name(rest: &[char]) -> bool {
    match rest.first() {
        Some(c) => is_name_start(*c) || c.is_ascii_digit() || is_special_parameter(*c),
        None => false,
    }
}
