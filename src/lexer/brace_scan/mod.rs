use super::dolbrace::{scan_braced_parameter_body_chars, BraceContext, DolbraceState};
use super::skip::dollar_word_group_len;
use super::token::{Token, TokenKind};

mod depth_and_skip;

#[cfg(test)]
pub(in crate::lexer) use depth_and_skip::unquoted_brace_group_depth;

/// Whether the just-tokenized logical line still awaits a `}' from a later
/// line. GNU parse.y has no logical lines: read_token reads a `{` group
/// across newlines, and only the RESERVED-WORD `{` (CHECK_FOR_RESERVED_WORD,
/// parse.y:3168-3175, gated by reserved_word_acceptable at parse.y:5899 and
/// suppressed in case patterns by PST_CASEPAT, parser.h:29) opens a group at
/// all. The Lexer encodes exactly that: an unclosed group fold emits a
/// standalone `Keyword "{"` token, while pattern/word-text braces come out as
/// Word/BraceExpand and never join. Text-level `contains("... {")` admission
/// here used to count `case x in {)`'s pattern brace as a group opener and
/// swallow the rest of the file into one logical line (rubash#117 family).
///
/// The join admission mirrors that pre-token-signal text check exactly — a
/// group `{` at the start of the line or right after `;' / `&&' / `||' — but
/// computed from tokens. A `{' after `)' (the `name() {' function-body shape)
/// stays OUT: the parser pairs it with a later `}' (matching_brace_group_end)
/// and that path keeps per-line LINENO attribution for the definition (the
/// dbg-support DEBUG-trap linenos regressed when this brace joined).
pub(super) fn tokens_open_unclosed_brace_group(line_tokens: &[Token]) -> bool {
    line_tokens.iter().enumerate().any(|(index, token)| {
        if token.kind != TokenKind::Keyword || token.value != "{" {
            return false;
        }
        match index {
            0 => true,
            _ => matches!(
                line_tokens[index - 1].kind,
                TokenKind::Semicolon | TokenKind::And | TokenKind::Or
            ),
        }
    })
}

#[cfg(test)]
pub(super) fn has_unclosed_brace_group(input: &str) -> bool {
    let trimmed = input.trim_start();
    let has_group = trimmed.starts_with('{')
        || input.contains("&& {")
        || input.contains("|| {")
        || input.contains("; {");

    (has_group && unquoted_brace_group_depth(input) > 0) || has_unclosed_parameter_expansion(input)
}

/// Checkpointable state of the `has_unclosed_parameter_expansion` scan.
/// Every field is finite-local scanner state, so a snapshot taken at a char
/// offset plus the chars from that offset on reproduce the remainder of a
/// fresh whole-buffer scan bit for bit — the same append-only contract as
/// the comsub/quotes/compound residual checkpoints (rubash#292, perf8).
/// GNU anchor: parse.y:3557 read_token streams the input once; the
/// per-appended-line whole-buffer rescans this state replaces were this
/// port's substitute for that model.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct ParamScanState {
    single: bool,
    double: bool,
    ansi_single: bool,
    escaped: bool,
    comment_start: bool,
    in_comment: bool,
    /// Textual approximation of GNU's command-position test: true at scan
    /// start and after `\n` `;` `&` `|`, false after any other non-blank
    /// character. Gates only the `((` arithmetic-unit arm below.
    command_position: bool,
}

impl Default for ParamScanState {
    fn default() -> Self {
        Self {
            single: false,
            double: false,
            ansi_single: false,
            escaped: false,
            // The fresh scan starts word-initial: a '#' there opens a
            // comment (parse_comment), so comment state begins armed.
            comment_start: true,
            in_comment: false,
            command_position: true,
        }
    }
}

/// Advance the parameter-expansion scan over `chars[resume..]` from
/// `state`, returning the char index of a `${` whose body scan is still
/// undecided (the park — the fresh scan would return `true` there; a
/// longer buffer may let the body close, so the answer must be re-derived
/// from exactly this position) or `None` when the scan consumed the whole
/// slice without an unterminated `${` (the fresh scan's `false`).
pub(crate) fn param_residuals_advance(
    chars: &[char],
    resume: usize,
    state: &mut ParamScanState,
) -> Option<usize> {
    let mut index = resume;
    // GNU parse.y consumes a shell comment in the lexer (read_token hands a
    // word-initial '#' to parse_comment) before any expansion scanning, so a
    // dollar-brace opener inside a comment never starts a parameter
    // expansion. Track just enough quote state to keep quoted '#' literal.
    let ParamScanState {
        single,
        double,
        ansi_single,
        escaped,
        comment_start,
        in_comment,
        command_position,
    } = state;
    while index < chars.len() {
        let ch = chars[index];
        if *in_comment {
            if ch == '\n' {
                *in_comment = false;
                *comment_start = true;
                *command_position = true;
            }
            index += 1;
            continue;
        }
        if *escaped {
            *escaped = false;
            *comment_start = false;
            index += 1;
            continue;
        }
        if ch == '\n' && !*single && !*double && !*ansi_single {
            *comment_start = true;
            *command_position = true;
            index += 1;
            continue;
        }
        if matches!(ch, ';' | '&' | '|') && !*single && !*double && !*ansi_single {
            *comment_start = true;
            *command_position = true;
            index += 1;
            continue;
        }
        if ch == '#' && !*single && !*double && !*ansi_single && *comment_start {
            *in_comment = true;
            index += 1;
            continue;
        }
        if ch.is_whitespace() && !*single && !*double && !*ansi_single {
            *comment_start = true;
            index += 1;
            continue;
        }
        if *ansi_single {
            if ch == '\\' {
                *escaped = true;
            } else if ch == '\'' {
                *ansi_single = false;
            }
            *comment_start = false;
            index += 1;
            continue;
        }
        if ch == '\\' && !*single {
            *escaped = true;
            *comment_start = false;
            *command_position = false;
            index += 1;
            continue;
        }
        if ch == '\'' && !*double {
            *single = !*single;
            *comment_start = false;
            *command_position = false;
            index += 1;
            continue;
        }
        if ch == '"' && !*single {
            *double = !*double;
            *comment_start = false;
            *command_position = false;
            index += 1;
            continue;
        }
        if ch == '$' && !*single && !*double && chars.get(index + 1) == Some(&'$') {
            index += 2;
            continue;
        }
        if ch == '$' && !*single && !*double && chars.get(index + 1) == Some(&'\'') {
            *ansi_single = true;
            *comment_start = false;
            *command_position = false;
            index += 2;
            continue;
        }
        if chars[index] == '$' && !*single && chars.get(index + 1) == Some(&'{') {
            // GNU parse.y:5305 read_token_word(): text inside single quotes
            // is literal until the closing `'` — `${` there never opens a
            // parameter expansion, so an unclosed-looking `${` in a quoted
            // word must not keep the logical line open (rubash#190:
            // `echo 'x=${bad' joined every later line into line 1, so a
            // later expansion failure's same-line skip discarded the whole
            // script tail). Inside double quotes `${` still expands and
            // still continues, matching the test below.
            //
            // rubash#281: the zero-copy char-slice API
            // (scan_braced_parameter_body_chars, rubash#185) replaces the
            // per-`${` String copy of the ENTIRE remaining buffer — nvm.sh
            // carries 1644 `${` occurrences, so the copy made this scan
            // O(buffer^2) per call (the same shape as the continuation.rs
            // `${` arm). The slice INCLUDES the `${` opener (the scanner
            // requires it at position 0) and `scan.end` is the CHAR count
            // of the body past the closing `}`.
            //
            // Checkpoint (perf15): an undecided body scan PARKS here and is
            // re-derived on the next appended text; the fresh scan returns
            // `true` at this position, so park = answer true.
            let body = &chars[index..];
            let context = BraceContext {
                outer_double_quote: false,
                posix: false,
                replacement_context: false,
                initial_state: DolbraceState::Param,
            };
            let Some(scan) = scan_braced_parameter_body_chars(body, context) else {
                return Some(index);
            };
            index += 2 + scan.end;
            *comment_start = false;
            *command_position = false;
            continue;
        }
        // Arithmetic bodies do not nest `${` (outside the `${|` funsub
        // form): GNU's P_ARITH matched-pair scan treats a `$`-`{` inside
        // `$(( ))`, `$[ ]` and a command-position `(( ))` as literal text,
        // so the unit's own closer (`))` / `]`) ends it and an
        // unterminated `${` inside cannot swallow that closer. Skip the
        // whole closed unit here (its scan counts quotes and nested pairs,
        // never `${`), so a `${` inside an arithmetic body neither parks
        // this gate nor turns the line permanently incomplete; the closed
        // unit leaves expansion-stage handling to own the resulting
        // bad-substitution. An OPEN unit is left to the dparen/quote
        // gates: step past the opener so this scan cannot park on the
        // interior `${` (the construct is incomplete either way, and the
        // dedicated routers name GNU's closer — `)` / `]` — at EOF).
        if !*single && !*double && !*ansi_single {
            let unit = if ch == '$' {
                match chars.get(index + 1) {
                    Some('(') if chars.get(index + 2) == Some(&'(') => Some((index + 1, '(', ')')),
                    Some('[') => Some((index + 1, '[', ']')),
                    _ => None,
                }
            } else if ch == '(' && *command_position && chars.get(index + 1) == Some(&'(') {
                Some((index, '(', ')'))
            } else {
                None
            };
            if let Some((open, open_ch, close_ch)) = unit {
                match dollar_word_group_len(chars, open, open_ch, close_ch) {
                    Some(end) => {
                        index = end;
                        *command_position = false;
                        *comment_start = false;
                        continue;
                    }
                    None => {
                        index = open + 2;
                        *command_position = false;
                        *comment_start = false;
                        continue;
                    }
                }
            }
        }
        *comment_start = false;
        *command_position = false;
        index += 1;
    }
    None
}

#[cfg(test)]
pub(super) fn has_unclosed_parameter_expansion(input: &str) -> bool {
    let chars = input.chars().collect::<Vec<_>>();
    let mut state = ParamScanState::default();
    param_residuals_advance(&chars, 0, &mut state).is_some()
}
pub(super) fn opens_function_body_after_previous_signature(input: &str, output: &[Token]) -> bool {
    if input.trim() != "{" {
        return false;
    }

    output
        .iter()
        .rev()
        .find(|token| token.kind != TokenKind::Semicolon)
        .is_some_and(|token| token.kind == TokenKind::Keyword && token.value == ")")
}
