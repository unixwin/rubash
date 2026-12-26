use super::super::heredoc_scan;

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
pub(in crate::lexer) fn complete_comsub_heredoc_header_close(input: &str) -> Option<String> {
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

pub(in crate::lexer) fn relocate_comsub_heredoc_paren(input: &str) -> Option<String> {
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
