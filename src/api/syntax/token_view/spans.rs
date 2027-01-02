use super::*;

/// Whether `token` is the lexer's folded form of a complete
/// brace group: `{ ...; }` reaches the projection as ONE
/// `Keyword` token whose raw text is the whole group (a function
/// definition's body folds the same way). The fold is the lexer's
/// own completeness judgment, and it is what makes the descent in
/// `push_brace_group_spans` sound: a group whose interior declares
/// a here-doc is never folded (the body is gathered from the
/// surrounding stream — inside the group or after it — never from
/// inside a fold), so a folded interior is self-contained text the
/// projection may re-tokenize on its own, and no span it emits can
/// claim text outside the group.
pub(super) fn is_folded_brace_group(token: &Token, raw_text: &str) -> bool {
    token.kind == TokenKind::Keyword
        && token.structural_keyword()
        && raw_text.len() > 1
        && raw_text.starts_with('{')
        && raw_text.ends_with('}')
}

/// Emit the spans of one folded brace group: the `{` span
/// (carrying the folded token's own folded position and role),
/// the interior projected recursively over the interior slice —
/// a command list in its own right, folded from a fresh command
/// position, nested groups descending again — and the `}` span.
/// Every emitted span stays an honest slice of the input: the
/// interior projection's spans are slices of the interior text,
/// shifted by the interior's offset in the whole.
pub(super) fn push_brace_group_spans(
    text: &str,
    start: usize,
    end: usize,
    posix: bool,
    command_position: bool,
    role: TokenRole,
    spans: &mut Vec<TokenSpan>,
) {
    let kind = TokenKindView::Keyword;
    let open = &text[start..start + 1];
    spans.push(TokenSpan {
        start,
        end: start + 1,
        kind,
        text: open.to_string(),
        value: span_value(kind, open),
        command_position,
        role,
        case_pattern_close: false,
    });
    let interior_base = start + 1;
    let interior = TokenView::project(&text[interior_base..end - 1], posix);
    for mut span in interior.tokens {
        span.start += interior_base;
        span.end += interior_base;
        spans.push(span);
    }
    let close = &text[end - 1..end];
    spans.push(TokenSpan {
        start: end - 1,
        end,
        kind,
        text: close.to_string(),
        value: span_value(kind, close),
        command_position: false,
        role: TokenRole::Reserved,
        case_pattern_close: false,
    });
}

/// Map one lexer kind onto its public projection. `Eof` never
/// reaches here (the projection skips it); it maps to `Word` only
/// to keep the match exhaustive.
pub(super) fn token_kind_view(kind: &TokenKind) -> TokenKindView {
    match kind {
        TokenKind::Word => TokenKindView::Word,
        TokenKind::Keyword => TokenKindView::Keyword,
        TokenKind::Assignment => TokenKindView::Assignment,
        TokenKind::Variable => TokenKindView::Variable,
        TokenKind::CommandSubst => TokenKindView::CommandSubst,
        TokenKind::BraceExpand => TokenKindView::BraceExpand,
        TokenKind::Pipe => TokenKindView::Pipe,
        TokenKind::PipeErr => TokenKindView::PipeErr,
        TokenKind::Semicolon => TokenKindView::Semicolon,
        TokenKind::Background => TokenKindView::Background,
        TokenKind::And => TokenKindView::And,
        TokenKind::Or => TokenKindView::Or,
        TokenKind::RedirectOut => TokenKindView::RedirectOut,
        TokenKind::RedirectIn => TokenKindView::RedirectIn,
        TokenKind::Append => TokenKindView::Append,
        TokenKind::RedirectErr => TokenKindView::RedirectErr,
        TokenKind::RedirectErrAppend => TokenKindView::RedirectErrAppend,
        TokenKind::HereDoc => TokenKindView::HereDoc,
        TokenKind::HereString => TokenKindView::HereString,
        TokenKind::HereDocBody => TokenKindView::HereDocBody,
        TokenKind::Eof => TokenKindView::Word,
    }
}

/// Byte offset of the start of 1-based `line` in `text`, from the
/// precomputed line-start table; the end of the text when the
/// line is past the last one.
pub(super) fn line_start(line_starts: &[usize], line: usize, text_len: usize) -> usize {
    line.checked_sub(1)
        .and_then(|index| line_starts.get(index).copied())
        .unwrap_or(text_len)
}

/// The byte offset of every line start in `text`.
pub(super) fn line_start_offsets(text: &str) -> Vec<usize> {
    let mut starts = vec![0];
    for (index, byte) in text.bytes().enumerate() {
        if byte == b'\n' {
            starts.push(index + 1);
        }
    }
    starts
}

/// Place one token over the input: the `(start, end)` byte span
/// its raw text occupies, in stream order (never before
/// `placed_end`). See [`TokenView`] for the two stamp-defying
/// shapes (line-break separators, here-doc bodies).
pub(super) fn place_token(
    text: &str,
    token: &Token,
    line_starts: &[usize],
    placed_end: usize,
    heredoc_cursor: &mut usize,
) -> (usize, usize) {
    if token.kind == TokenKind::HereDocBody {
        // The body's first line follows the line the gather
        // started on; a later body on the same operator line
        // starts after the previous body's delimiter line.
        let after_operator_line = line_start(line_starts, token.position + 1, text.len());
        let start = after_operator_line.max(*heredoc_cursor);
        let end = if token.is_unterminated_heredoc_body() {
            text.len()
        } else if let Some(delimiter_line) = token.heredoc_end_line {
            line_start(line_starts, delimiter_line, text.len())
        } else {
            text.len()
        };
        *heredoc_cursor = match token.heredoc_end_line {
            Some(delimiter_line) => line_start(line_starts, delimiter_line + 1, text.len()),
            None => text.len(),
        };
        return (start, end.max(start));
    }
    if token.line_break && token.kind == TokenKind::Semicolon {
        // The line-break separator: its stamps are meaningless
        // (line 1, column 1); it stands for the next newline byte
        // at or after the previous span.
        return match text[placed_end..].find('\n') {
            Some(offset) => (placed_end + offset, placed_end + offset + 1),
            None => (placed_end, placed_end),
        };
    }
    // The common case: the column is a byte offset within the
    // token's logical line, whose start the table gives.
    let candidate = line_start(line_starts, token.logical_line, text.len()) + token.column;
    if candidate >= placed_end
        && text.get(candidate..candidate + token.raw.len()) == Some(token.raw.as_str())
    {
        return (candidate, candidate + token.raw.len());
    }
    // Anything the stamps cannot address (defensive; not observed
    // for sound token streams): anchor on the raw text itself,
    // forward from the previous span.
    if let Some(offset) = text[placed_end..].find(token.raw.as_str()) {
        let start = placed_end + offset;
        return (start, start + token.raw.len());
    }
    let start = candidate.max(placed_end).min(text.len());
    (start, (start + token.raw.len()).min(text.len()))
}

/// Synthesize comment spans for the `#` comments in the gap
/// `text[from..to]` between two placed tokens (or a text edge).
/// Gap text holds only whitespace, backslash-newline continuations
/// and comments, so a `#` at a word-start position in the gap —
/// after whitespace, a newline, a continuation, or the gap start —
/// always opens a comment, which runs to the next newline.
pub(super) fn push_comment_spans(text: &str, from: usize, to: usize, spans: &mut Vec<TokenSpan>) {
    if from >= to {
        return;
    }
    let bytes = text.as_bytes();
    let mut index = from;
    let mut word_start = true;
    while index < to {
        match bytes[index] {
            b'#' if word_start => {
                let mut end = index;
                while end < to && bytes[end] != b'\n' {
                    end += 1;
                }
                let raw = &text[index..end];
                spans.push(TokenSpan {
                    start: index,
                    end,
                    kind: TokenKindView::Comment,
                    text: raw.to_string(),
                    value: raw.to_string(),
                    command_position: false,
                    role: TokenRole::Plain,
                    case_pattern_close: false,
                });
                index = end;
                word_start = false;
            }
            b'\n' | b' ' | b'\t' | b'\r' => {
                word_start = true;
                index += 1;
            }
            b'\\' => {
                // A continuation glues lines; a `#` after it keeps
                // the word position it had before it.
                index += 1;
            }
            _ => {
                word_start = false;
                index += 1;
            }
        }
    }
}

/// The span value for one span: quote removal over the raw slice
/// for word-shaped kinds, the raw text itself otherwise.
pub(super) fn span_value(kind: TokenKindView, raw_text: &str) -> String {
    if kind.is_word_shaped() {
        dequote_word(raw_text)
    } else {
        raw_text.to_string()
    }
}

/// Quote removal over one word, in the shape the host's editor
/// consumers are built on: quotes group and vanish, a backslash
/// quotes the next character literally everywhere except inside
/// single quotes (inside double quotes it likewise yields the
/// next character verbatim — the host-shaped rule, which differs
/// from GNU's execution dequote only for `\` before a non-special
/// character inside double quotes, where GNU keeps the backslash).
/// This is the same state machine as the engine's completion
/// dequote (`builtins::complete::dequote_completion_word`,
/// rubash#1087, itself over GNU's completion word handling —
/// `subst.c:4807 dequote_string()` is the execution-side owner),
/// ported here because that one is private to its builtin.
/// A trailing lone backslash survives, as does an unterminated
/// quote's content.
/// True when `ch` is a Windows path-segment character that keeps a
/// preceding unquoted backslash literal under the rubash#2919 contract
/// (matching `lexer::quotes`: ASCII alphanumeric, `.`, or `_`).
#[inline]
fn is_windows_path_segment_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_')
}

/// True when `s` is an assignment prefix (`name=` or `name+=`), so a
/// leading `\\` immediately after it counts as a UNC word start under
/// rubash#2919.
#[inline]
fn is_assignment_prefix(s: &str) -> bool {
    let b = s.as_bytes();
    let Some(eq) = b.iter().position(|&c| c == b'=') else {
        return false;
    };
    if eq != b.len() - 1 {
        return false;
    }
    let mut name = &b[..eq];
    if name.last() == Some(&b'+') {
        name = &name[..name.len() - 1];
    }
    !name.is_empty()
        && (name[0] == b'_' || name[0].is_ascii_alphabetic())
        && name.iter().all(|&c| c.is_ascii_alphanumeric() || c == b'_')
}

pub(super) fn dequote_word(word: &str) -> String {
    let mut out = String::with_capacity(word.len());
    let mut chars = word.char_indices();
    let mut quote: Option<char> = None;
    while let Some((idx, ch)) = chars.next() {
        match quote {
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                } else {
                    out.push(ch);
                }
            }
            Some('"') => {
                if ch == '"' {
                    quote = None;
                } else if ch == '\\' {
                    match chars.next() {
                        Some((_, next)) => out.push(next),
                        None => out.push('\\'),
                    }
                } else {
                    out.push(ch);
                }
            }
            _ => match ch {
                '\'' | '"' => quote = Some(ch),
                '\\' => match chars.next() {
                    // rubash#4763 / rubash#2919: keep unquoted Windows path
                    // separators and leading UNC `\\` intact in token values
                    // so host/engine path completers see the separators.
                    Some((_, '\\')) => {
                        let unc_leading = (idx == 0 || is_assignment_prefix(&word[..idx]))
                            && chars
                                .clone()
                                .next()
                                .is_some_and(|(_, after)| is_windows_path_segment_char(after));
                        out.push('\\');
                        if unc_leading {
                            out.push('\\');
                        }
                    }
                    Some((_, next)) if is_windows_path_segment_char(next) => {
                        out.push('\\');
                        out.push(next);
                    }
                    Some((_, next)) => out.push(next),
                    None => out.push('\\'),
                },
                _ => out.push(ch),
            },
        }
    }
    out
}
