use super::*;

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

/// Rotate the `)`-that-closed-on-the-header-line segment of a command
/// substitution's heredoc past the gathered body, mirroring GNU
/// print_comsub's reprint order. Returns None when the input carries no such
/// pattern.
/// rubash#2025: end-of-input completion for the header-close shape the
/// per-line gates cannot decide. `$(cat <<EOF file)` with no delimiter
/// line anywhere after it leaves the substitution open forever — the gate
/// scanners keep the logical line joining (that is how a TERMINATED
/// header-close gathers its body lines, rubash#1982) and at EOF the
/// driver reports `unexpected EOF while looking for matching ')'`.
/// GNU's reader closes the substitution at the header `)` instead
/// (parse.y:4513/4519 parse_comsub sets PST_EOFTOKEN and
/// `shell_eof_token = close`), then gather_here_documents
/// (parse.y:4563-4567) reads the pending body from the following lines —
/// to end of input here, warning per make_cmd.c:627 — and print_comsub
/// (parse.y:4655, print_cmd.c:164) reprints the command with that body
/// inside the closing `)`.
///
/// This rebuilds that reprint against the accumulated logical line: the
/// header command text, the gathered body lines, a synthesized delimiter
/// line (GNU's gather consumed the body to EOF; the delimiter line gives
/// every downstream text consumer the same body without re-modeling
/// gather-to-EOF), the closing `)` on its own line, and the header line's
/// tail after the `)` (an outer quote's closing `"`) moved to the very
/// end — the consumption order GNU's reader produces. Two IFS_GLUE marks
/// after the `$(` carry the evidence to the expansion-side warning site:
/// one mark is the rubash#1982 header-close record (`command
/// substitution: 1 unterminated here-document`), and the second says the
/// gather ran to end of input (`here-document at line N delimited by
/// end-of-file`, make_cmd.c:627) — a REAL delimiter line would be
/// indistinguishable after the synthesis.
///
/// rubash#2026: the scan also recognizes a `$(` INSIDE a double-quoted
/// word (GNU parse.y:4172-4174 parse_matched_pair dispatches
/// `$(...)` to parse_comsub with `~P_DQUOTE` - the nested parse starts
/// with the outer quote state cleared). The completion then reaches the
/// quoted faces the per-line quotes gate cannot close (its atomic unit
/// skip consumes the outer quote's closing `"`, which sits after the
/// header `)` on line 1, so the gate keeps joining lines to EOF). For a
/// quoted opener the header-line tail after the `)` must contain the
/// closing quote - otherwise the word is genuinely unterminated and the
/// quote machinery's report must stand. A TERMINATED quoted shape
/// (delimiter line present) rebuilds without the synthesized delimiter
/// and carries ONE mark, exactly like the unquoted rotation's record.
///
/// Refusal cases keep today's behavior: no header-line `)`, an open
/// substitution introducer on the header line (perf19's refusal shape),
/// a second `<<` candidate, single quotes still open at EOF, a quoted
/// opener whose closing quote is missing from the header-line tail,
/// nested substitutions opened after the candidate, or a candidate
/// deeper than the outermost substitution. A false refusal only keeps
/// the current unclosed-EOF report; a false completion would rewrite a
/// line GNU errors on, so every ambiguity declines.
pub(super) fn complete_comsub_heredoc_header_close(input: &str) -> Option<String> {
    if !input.contains("$(") || !input.contains("<<") {
        return None;
    }
    let chars: Vec<char> = input.chars().collect();
    let mut index = 0usize;
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    let mut depth = 0usize;
    // The `$` index plus the double-quote state at entry for each
    // currently open construct. The candidate records the substitution
    // that OWNS the heredoc (the rebuild splices its marks right after
    // that opener); the saved flag is restored when the construct closes
    // and decides the tail-quote requirement for quoted openers
    // (parse.y:4174 `~P_DQUOTE`: the nested parse starts with the outer
    // double-quote state cleared).
    let mut openers: Vec<(usize, bool)> = Vec::new();
    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    let mut candidate: Option<(usize, usize, usize, usize, String, bool, bool, bool)> = None;
    while index < chars.len() {
        let ch = chars[index];
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        if single {
            if ch == '\'' {
                single = false;
            }
            index += 1;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            index += 1;
            continue;
        }
        match ch {
            '\'' if !double => {
                single = true;
                index += 1;
            }
            '"' if !single => {
                double = !double;
                index += 1;
            }
            '$' if !single
                && chars.get(index + 1) == Some(&'(')
                && chars.get(index + 2) != Some(&'(') =>
            {
                // A `$(` is live inside double quotes (parse.y:4172-4174),
                // and the nested parse owns its quote state: clear the
                // outer double flag for the body, restore it on close.
                depth += 1;
                openers.push((index, double));
                double = false;
                index += 2;
            }
            '(' if depth > 0 && !double => {
                depth += 1;
                openers.push((usize::MAX, double));
                index += 1;
            }
            ')' if depth > 0 && !double => {
                depth = depth.saturating_sub(1);
                if let Some((_, saved_double)) = openers.pop() {
                    double = saved_double;
                }
                index += 1;
            }
            '<' if depth > 0
                && !double
                && chars.get(index + 1) == Some(&'<')
                && chars.get(index + 2) != Some(&'<') =>
            {
                let facts = heredoc_scan::scan_heredoc_header_facts(&chars, index).ok()?;
                if facts.header_close_paren.is_some() && !facts.substitution_on_header && depth == 1
                {
                    if candidate.is_some() {
                        // A second header-close candidate: ambiguous shape.
                        return None;
                    }
                    // The terminator must not already be present: the
                    // terminated shapes are the rotation's (rubash#1982)
                    // and completing them would duplicate the body.
                    let delimiter = facts.delimiter.clone();
                    let mut line_start = facts.body_start;
                    let terminated = loop {
                        if line_start >= chars.len() {
                            break false;
                        }
                        let mut line_end = line_start;
                        while line_end < chars.len() && chars[line_end] != '\n' {
                            line_end += 1;
                        }
                        let line: String = chars[line_start..line_end].iter().collect();
                        let comparable = if facts.strip_tabs {
                            line.trim_start_matches('\t')
                        } else {
                            line.as_str()
                        };
                        if comparable == delimiter
                            || (comparable.starts_with(delimiter.as_str())
                                && comparable[delimiter.len()..].contains(')'))
                        {
                            break true;
                        }
                        if line_end >= chars.len() {
                            break false;
                        }
                        line_start = line_end + 1;
                    };
                    let &(opener, saved_double) = openers.last()?;
                    if opener == usize::MAX {
                        // The innermost opener is a plain `(` group, not a
                        // `$(`: the header `)` would close the group, not a
                        // substitution this completion models.
                        return None;
                    }
                    // the is_some check at the branch head guarantees Some here
                    #[allow(clippy::unnecessary_unwrap)]
                    let paren = facts.header_close_paren.unwrap();
                    if saved_double {
                        // The word is double-quoted around the substitution:
                        // the closing quote must sit in the header-line tail
                        // after the `)`. Without it the word is genuinely
                        // unterminated and the quote machinery's EOF report
                        // is the correct outcome.
                        let tail: String = chars[paren + 1..facts.header_end].iter().collect();
                        if !tail.contains('"') {
                            return None;
                        }
                    }
                    candidate = Some((
                        opener,
                        paren,
                        facts.header_end,
                        depth,
                        facts.delimiter,
                        facts.strip_tabs,
                        saved_double,
                        terminated,
                    ));
                }
                // Resume past the header line either way: its `)` and tail
                // belong to the candidate's accounting, not to a second
                // scan.
                index = facts.body_start.max(index + 1);
            }
            _ => index += 1,
        }
    }
    let (
        opener,
        paren,
        header_end,
        depth_at_candidate,
        delimiter,
        _strip_tabs,
        _quoted,
        terminated,
    ) = candidate?;
    // The candidate must still be what keeps the line open: nothing may
    // have opened (nested substitution, quote) after it, and the
    // substitution itself must never have closed. The double flag rides
    // the opener stack (parse.y:4174 ~P_DQUOTE), so an outer word still
    // open at EOF would surface as `double == true` here only through a
    // non-`$(` route the tail-quote rule already declined.
    if depth != depth_at_candidate || single || double {
        return None;
    }
    let glue = crate::executor::markers::IFS_GLUE;
    let mut out: String = chars[..opener + 2].iter().collect();
    out.push(glue);
    if !terminated {
        // The second mark records the eof gather (make_cmd.c:627); a real
        // delimiter line keeps the single rubash#1982 header-close record.
        out.push(glue);
    }
    out.extend(chars[opener + 2..paren].iter());
    // The gathered body: every physical line after the header line ran
    // into the gather (to end of input, or through the terminator line).
    out.extend(chars[header_end..].iter());
    if !terminated {
        // The synthesized delimiter line: GNU's gather consumed the body
        // to EOF, and the delimiter line gives every downstream text
        // consumer that same body without re-modeling gather-to-EOF.
        out.push('\n');
        out.push_str(&delimiter);
    }
    // The closing `)` on its own line (print_comsub's reprint order).
    out.push('\n');
    out.push(')');
    // The header line's tail after the `)` — an outer word's closing
    // quote and any other literal bytes — resumes the outer word, which
    // is where GNU's reader picks up after the gather.
    out.extend(chars[paren + 1..header_end].iter());
    Some(out)
}

pub(super) fn relocate_comsub_heredoc_paren(input: &str) -> Option<String> {
    if !input.contains("$(") || !input.contains("<<") {
        return None;
    }
    let chars: Vec<char> = input.chars().collect();
    let mut index = 0usize;
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    let mut depth = 0usize;
    // rubash#1982: the `$` index of each currently open `$(`, so the
    // header-close marker can be spliced next to the substitution
    // that owns the heredoc (see the closure arm).
    let mut openers: Vec<Option<usize>> = Vec::new();
    while index < chars.len() {
        let ch = chars[index];
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        if single {
            if ch == '\'' {
                single = false;
            }
            index += 1;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            index += 1;
            continue;
        }
        match ch {
            '\'' if !double => {
                single = true;
                index += 1;
            }
            '"' if !single => {
                double = !double;
                index += 1;
            }
            '$' if !double
                && chars.get(index + 1) == Some(&'(')
                && chars.get(index + 2) != Some(&'(') =>
            {
                depth += 1;
                openers.push(Some(index));
                index += 2;
            }
            '(' if depth > 0 && !double => {
                depth += 1;
                openers.push(None);
                index += 1;
            }
            ')' if depth > 0 && !double => {
                depth = depth.saturating_sub(1);
                openers.pop();
                index += 1;
            }
            '<' if depth > 0
                && !double
                && chars.get(index + 1) == Some(&'<')
                && chars.get(index + 2) != Some(&'<') =>
            {
                let (next, closure) =
                    heredoc_scan::skip_heredoc_in_chars_with_closure(&chars, index);
                if let Some((paren, header_end)) = closure {
                    // `)` + its header-line tail move past the gathered body:
                    // `$(cat <<EOF)\nbody\nEOF` reads as GNU's reprint
                    // `$(cat <<EOF\nbody\nEOF)`.
                    // rubash#1982: GNU warns for this shape at parse time
                    // (parse.y:4563-4567 "command substitution: 1
                    // unterminated here-document"), but the reprint erases
                    // the very fact it reports — after rotation the source
                    // is indistinguishable from a `)` on its own line.
                    // Splice an IFS_GLUE marker (the same carrier the
                    // delimiter-line insert uses; boundary strips drop
                    // it) immediately after the owning `$(`, so the
                    // extracted source carries the fact on its first
                    // line and the expansion-side warning site can tell
                    // the two apart. The marker must not touch the
                    // delimiter word: the feeder's header re-scan would
                    // read it as part of the delimiter.
                    let owner_end = openers
                        .iter()
                        .rev()
                        .find_map(|opener| *opener)
                        .map(|opener| opener + 2)
                        .filter(|end| *end <= paren);
                    let mut out: String = match owner_end {
                        Some(end) => {
                            let mut out: String = chars[..end].iter().collect();
                            out.push(crate::executor::markers::IFS_GLUE);
                            out.extend(chars[end..paren].iter());
                            out
                        }
                        None => chars[..paren].iter().collect(),
                    };
                    out.extend(chars[header_end..next].iter());
                    out.extend(chars[paren..header_end].iter());
                    out.extend(chars[next..].iter());
                    return Some(out);
                }
                index = next.max(index + 1);
            }
            _ => index += 1,
        }
    }
    None
}
