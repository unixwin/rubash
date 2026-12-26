/// A heredoc opened inside an unclosed command substitution, tracked while
/// the tokenizer accumulates physical lines.
#[derive(Clone)]
pub(crate) struct ComsubHeredocHeader {
    pub(crate) delimiter: String,
    pub(crate) strip_tabs: bool,
}

/// Scan accumulated text for `<<` heredoc headers (skipping quoted text and
/// `$(( ))` arithmetic regions) so the comsub heredoc state machine can keep
/// their body lines verbatim. Returns the headers found plus the consumed
/// byte offset: an incomplete delimiter (one whose raw spelling ends with an
/// unquoted backslash, completed by the next physical line) leaves the scan
/// point at its `<<` so it is re-read after the join.
///
/// Quote state follows the matched-pair discipline of
/// `complete_comsub_heredoc_header_close` (GNU parse.y:4172-4174: a `$(`
/// dispatches to parse_comsub with ~P_DQUOTE, so the nested parse starts
/// with the enclosing double-quote state cleared): a `$(` saves the
/// current `double` flag on `quote_stack` and clears it, the matching
/// `)` restores it (rubash#4128). Without the stack, a `'` inside
/// `"$(...)"` could never open a single-quoted string and a `<<` inside
/// either kind of quoted string inside the substitution was registered
/// as a real heredoc header.
pub(crate) fn scan_line_for_comsub_heredoc_headers(
    line: &str,
) -> (Vec<ComsubHeredocHeader>, usize) {
    let bytes = line.as_bytes();
    let mut headers = Vec::new();
    let mut consumed = 0usize;
    let mut index = 0usize;
    let mut single = false;
    let mut double = false;
    let mut quote_stack: Vec<bool> = Vec::new();
    // `index` always sits on a char boundary: ASCII tokens step one byte and
    // every other char steps by its UTF-8 length. Widening bytes with
    // `bytes[i] as char` let continuation bytes 0x85/0xa0 (inside e.g.
    // U+60A0 悠 or the U+E0A0 powerline glyph) match is_whitespace and made
    // delimiter slices land mid-char (panic, same class as niubash#92).
    while index < bytes.len() {
        let ch = line[index..].chars().next().expect("index is a boundary");
        match ch {
            '\'' if !double => {
                single = !single;
                index += 1;
            }
            '"' if !single => {
                double = !double;
                index += 1;
            }
            '\\' if !single => {
                index += 1 + char_len_at(line, index + 1);
            }
            '$' if !single
                && bytes.get(index + 1) == Some(&b'(')
                && bytes.get(index + 2) == Some(&b'(') =>
            {
                // Arithmetic region: `<<` there is a shift, not a heredoc.
                index += 2;
                let mut depth = 2usize;
                while index < bytes.len() && depth > 0 {
                    match bytes[index] {
                        b'(' => depth += 1,
                        b')' => depth -= 1,
                        _ => {}
                    }
                    index += 1;
                }
            }
            '$' if !single
                && bytes.get(index + 1) == Some(&b'(')
                && bytes.get(index + 2) != Some(&b'(') =>
            {
                // Command substitution: the nested parse owns its quote
                // state (see the function doc) — save the enclosing
                // double-quote flag and start cleared.
                quote_stack.push(double);
                double = false;
                index += 2;
            }
            '(' if !single && !double && !quote_stack.is_empty() => {
                // A plain group inside the substitution pairs with its
                // `)` the same way (the model in
                // complete_comsub_heredoc_header_close pushes it too),
                // so the `)` that closes the group is not mistaken for
                // the substitution's own closer.
                quote_stack.push(double);
                index += 1;
            }
            ')' if !single && !double && !quote_stack.is_empty() => {
                double = quote_stack.pop().unwrap_or(double);
                index += 1;
            }
            '<' if !single
                && !double
                && bytes.get(index + 1) == Some(&b'<')
                && bytes.get(index + 2) == Some(&b'<') =>
            {
                // `<<<` is the here-string operator, a single token:
                // skip all three bytes. Stepping over only the first
                // `<` lets the remaining `<<` be misread as a heredoc
                // header whose delimiter is the here-string word,
                // which queues a bogus header ahead of the real one
                // and costs the real heredoc its delimiter-line mark
                // (and its end-of-file warning) — rubash#4193.
                index += 3;
            }
            '<' if !single
                && !double
                && bytes.get(index + 1) == Some(&b'<')
                && bytes.get(index + 2) != Some(&b'<') =>
            {
                index += 2;
                let strip_tabs = bytes.get(index) == Some(&b'-');
                if strip_tabs {
                    index += 1;
                }
                while matches!(bytes.get(index), Some(b' ') | Some(b'\t')) {
                    index += 1;
                }
                let start = index;
                // GNU read_token_word: quoting inside the delimiter word
                // makes metacharacters literal — `<< ')'` names `)` as the
                // delimiter, so a quoted `)` (or `;`, `|`, `&`) is delimiter
                // text, not the substitution closer (comsub-posix.tests).
                let mut delimiter_single = false;
                let mut delimiter_double = false;
                while index < bytes.len() {
                    let current = line[index..].chars().next().expect("index is a boundary");
                    match current {
                        '\'' if !delimiter_double => delimiter_single = !delimiter_single,
                        '"' if !delimiter_single => delimiter_double = !delimiter_double,
                        _ if !delimiter_single
                            && !delimiter_double
                            && (current.is_whitespace()
                                || matches!(current, ';' | '|' | '&' | ')')) =>
                        {
                            break;
                        }
                        '\\' if !delimiter_single
                            && !delimiter_double
                            && index + 1 < bytes.len() =>
                        {
                            index += 1 + char_len_at(line, index + 1);
                            continue;
                        }
                        _ => {}
                    }
                    index += current.len_utf8();
                }
                let raw = &line[start..index.min(line.len())];
                let value: String = raw
                    .chars()
                    .filter(|current| !matches!(current, '\'' | '"' | '\\'))
                    .collect();
                let value = if strip_tabs {
                    value.trim_start_matches('\t').to_string()
                } else {
                    value
                };
                if index >= bytes.len() && raw.ends_with('\\') && !raw.ends_with("\\\\") {
                    // The delimiter continues on the next physical line
                    // (`<<\EOT\` + `4`): resume this scan after the join.
                    return (headers, consumed);
                }
                if !value.is_empty() {
                    headers.push(ComsubHeredocHeader {
                        delimiter: value,
                        strip_tabs,
                    });
                }
                consumed = index;
            }
            _ => {
                index += ch.len_utf8();
                consumed = index;
            }
        }
    }
    (headers, consumed)
}

/// UTF-8 length of the char starting at `index`; 1 when `index` is out of
/// range (trailing escape at end of line), matching the old `+= 2` step.
fn char_len_at(line: &str, index: usize) -> usize {
    line.get(index..)
        .and_then(|rest| rest.chars().next())
        .map_or(1, char::len_utf8)
}

#[path = "comsub_heredoc_close.rs"]
mod comsub_heredoc_close;
pub(super) use comsub_heredoc_close::{
    complete_comsub_heredoc_header_close, relocate_comsub_heredoc_paren,
};
