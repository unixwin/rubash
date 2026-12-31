/// The `$[`-hunt EOF verdict: the closer named in the diagnostic, the line it
/// reports (parse_matched_pair's start_lineno — the opener of the innermost
/// failed scan), and the line the OUTER construct opened on (the prefix of
/// complete commands GNU executes before dying stops there).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DollarBracketEof {
    pub closer: char,
    pub report_line: usize,
    pub construct_line: usize,
}

/// Outcome of a nested context scan (dquote span / `${` body / `$( ` body /
/// bracket hunt). `Report` propagates verbatim — the innermost failed scan
/// wins. `Defer` means THIS context hit EOF with nothing of ours open: an
/// existing rubash diagnostic family (quotes / comsub / close-char / dparen)
/// already reports the GNU-matching verdict for that shape, so the caller
/// must answer None.
#[derive(Clone, Copy, Debug)]
enum DbScan {
    /// The context closed on its own delimiter; scanning continues after it.
    Closed,
    /// The context ran off the input with none of our constructs open.
    Defer,
    /// An innermost `$[`-family scan failed: report it.
    Report(DollarBracketEof),
}

/// A `$[` hunt opened at `hunt_line` (parse_matched_pair '[', ']' P_ARITH,
/// parse.y:5527 → 3901-3912). `i` sits just past the `$[`. Every `[`
/// increments and every `]` decrements (parse.y:3974-3980: `ch == close`
/// decrements, `ch == open` increments — the generic counting is not
/// LEX_WASDOL-gated, which is why `echo $[a[1` reports `]'`); quotes and
/// backticks recurse as units (parse.y:4040-4051) and report THEMSELVES at
/// their own line when they hit EOF (a5 probe: `echo $[\n'q` -> `'` line 2);
/// `$(`/`${` recurse via parse_dollar_word (parse.y:4166) — an unclosed one
/// inside the hunt is the innermost failed scan and defers to its own
/// rubash family (GNU names `)`/`}' there).
fn db_scan_bracket_hunt(
    chars: &[char],
    mut i: usize,
    mut line: usize,
    hunt_line: usize,
    root_line: usize,
) -> (DbScan, usize, usize) {
    let mut depth = 1usize;
    let mut escaped = false;
    while i < chars.len() {
        let ch = chars[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            i += 1;
            continue;
        }
        if ch == '\n' {
            line += 1;
            i += 1;
            continue;
        }
        match ch {
            '\'' => {
                // Quote recursion (parse.y:4040-4051): its own EOF names the
                // quote at its start_lineno (a5: line 2 `'').
                let (event, next, next_line) = db_scan_quote_unit(chars, i, line, '\'', false);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    DbScan::Defer => return (DbScan::Defer, i, line),
                    DbScan::Report(mut report) => {
                        // The prefix cut stops at the chain's ROOT construct
                        // line, not the quote's own line (a5: `echo $[\n'q`
                        // runs no prefix and reports `'` at line 2 only).
                        report.construct_line = root_line;
                        return (DbScan::Report(report), i, line);
                    }
                }
            }
            '"' => {
                let (event, next, next_line) = db_scan_quote_unit(chars, i, line, '"', false);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    DbScan::Defer => return (DbScan::Defer, i, line),
                    DbScan::Report(mut report) => {
                        report.construct_line = root_line;
                        return (DbScan::Report(report), i, line);
                    }
                }
            }
            '`' => {
                let (event, next, next_line) = db_scan_quote_unit(chars, i, line, '`', false);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    DbScan::Defer => return (DbScan::Defer, i, line),
                    DbScan::Report(mut report) => {
                        report.construct_line = root_line;
                        return (DbScan::Report(report), i, line);
                    }
                }
            }
            '$' if chars.get(i + 1) == Some(&'(') => {
                // parse_dollar_word (parse.y:4173): `$(` recurses as a real
                // command substitution. If IT uncloses with no inner hunt of
                // ours open, the comsub family owns the verdict (GNU names
                // `)' there) — Defer.
                let (event, next, next_line) = db_scan_comsub_body(chars, i + 2, line, root_line);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    DbScan::Defer => return (DbScan::Defer, i, line),
                    DbScan::Report(report) => return (DbScan::Report(report), i, line),
                }
            }
            '$' if chars.get(i + 1) == Some(&'{') => {
                // parse_dollar_word (parse.y:4177-4184): `${` recurses (the
                // FUNSUB peek is irrelevant for EOF verdicts here — both
                // spellings keep a `}'-terminated body).
                let (event, next, next_line) = db_scan_dolbrace_body(chars, i + 2, line, root_line);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    DbScan::Defer => return (DbScan::Defer, i, line),
                    DbScan::Report(report) => return (DbScan::Report(report), i, line),
                }
            }
            '$' if chars.get(i + 1) == Some(&'[') => {
                // parse.y:4185-4186: a nested `$[` recurses as its own
                // matched pair; its verdict propagates (innermost wins).
                let (event, next, next_line) =
                    db_scan_bracket_hunt(chars, i + 2, line, line, root_line);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    DbScan::Defer => return (DbScan::Defer, i, line),
                    DbScan::Report(report) => return (DbScan::Report(report), i, line),
                }
            }
            '[' => {
                depth += 1;
                i += 1;
            }
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return (DbScan::Closed, i + 1, line);
                }
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }
    (
        DbScan::Report(DollarBracketEof {
            closer: ']',
            report_line: hunt_line,
            construct_line: root_line,
        }),
        i,
        line,
    )
}

/// A quote/backtick unit inside a grouping scan: runs to the matching
/// delimiter (escapes honored; backslash-newline is a continuation,
/// parse.y:3946). EOF names the unit itself at its open line (parse.y:4047
/// recursion + 3901-3912 start_lineno report).
///
/// `ansi_c` marks the `$'...'` spelling (parse.y:3992 LEX_PASSNEXT via
/// P_ALLOWESC): a backslash escapes the next byte inside it. The plain
/// `'...'` spelling keeps the no-P_ALLOWESC rule — a backslash is LITERAL
/// data and only the closing `'` ends the unit (bash_completion:275-277
/// `${_word%'\'}'`, wt56-bash-completion-syntax, run 38404767765: the
/// escape-anywhere rule ate the closing quote and reported the unit unclosed
/// to EOF, aborting every source of the library). Treating the ANSI-C
/// spelling as plain instead made scop/bash-completion's nquote2.sh shapes
/// (`t "${v/$'\''/$'\''}"`, bash tests nquote2.sub:20-23) report phantom
/// `unexpected EOF while looking for matching `'' at every `${v/$'\''/...}`
/// substitution (GNU prints `'  |  '` there; WSL bash 5.3.0, 2026-10-13).
fn db_scan_quote_unit(
    chars: &[char],
    open: usize,
    mut line: usize,
    quote: char,
    ansi_c: bool,
) -> (DbScan, usize, usize) {
    let mut i = open + 1;
    let mut escaped = false;
    while i < chars.len() {
        let ch = chars[i];
        if escaped {
            escaped = false;
            if ch == '\n' {
                // parse.y:3946-3951: an escaped newline vanishes but was
                // still a physical line.
                line += 1;
            }
            i += 1;
            continue;
        }
        // parse_matched_pair (parse.y:3877): a backslash escapes the next
        // byte in every span EXCEPT the plain single-quoted one.
        if ch == '\\' && (quote != '\'' || ansi_c) {
            escaped = true;
            i += 1;
            continue;
        }
        if ch == '\n' {
            line += 1;
            i += 1;
            continue;
        }
        if ch == quote {
            return (DbScan::Closed, i + 1, line);
        }
        i += 1;
    }
    (
        DbScan::Report(DollarBracketEof {
            closer: quote,
            report_line: line_of_char(chars, open),
            construct_line: line_of_char(chars, open),
        }),
        i,
        line,
    )
}

/// A `${` body scan (P_FIRSTCLOSE|P_DOLBRACE): runs to the matching `}`.
/// A `$[` hunt opened inside (parse.y:4131 LEX_WASDOL arm) OWNS the EOF even
/// past the body's `}` is gone — `echo ${x[$[1}` reports `]'` (H probe), and
/// so does `echo ${x:$[1` where the `}` never came. With no hunt open, an
/// unclosed body defers to the close-char family (`echo ${x` -> `}'`).
///
/// The body ends at the FIRST unquoted `}` (P_FIRSTCLOSE): a bare `{` in the
/// pattern/operator text is WORD DATA, never a nesting opener — only a
/// nested `${` recurses (arm below). GNU bash 5.3.0 anchors (WSL, 2026-10-13):
/// `z='a{}c'; echo ${z%{}}` prints `a{}c}` — the pattern `{` did not nest, so
/// the expansion ended at the first `}` and the second survived as literal;
/// `z='x{a{bQ'; echo ${z%{a{b}}` prints `x{a{bQ}` likewise. Counting a bare
/// `{` as depth read scop/bash-completion's `option2=${option2%%[<{().[]*}`
/// (bash_completion:1755, inside `[<{().[]`) as an open nest, the scan walked
/// past its `}` through the rest of the library and the phantom-open body let
/// a much later quote report `unexpected EOF while looking for matching
/// `''` attributed to the `${` line (wt56-bash-completion-syntax layer 3).
fn db_scan_dolbrace_body(
    chars: &[char],
    mut i: usize,
    mut line: usize,
    root_line: usize,
) -> (DbScan, usize, usize) {
    // A funsub introducer after `${` (parse.y:5506) opens
    // a command list, not a P_FIRSTCLOSE parameter
    // body — `#` comments and heredoc bodies inside are opaque and the
    // `}` closes only in command position (parse.y:3631 shell_getc,
    // make_cmd.c:512, parse.y:5400-5416). Without this arm a `'` in a
    // comment (`# don't`) or a `}` inside a heredoc body owned the EOF
    // verdict (rubash#3823 f1/h2/h3).
    if chars
        .get(i)
        .copied()
        .is_some_and(crate::lexer::is_funsub_char)
    {
        return db_scan_funsub_body(chars, i, line, root_line);
    }
    let mut escaped = false;
    while i < chars.len() {
        let ch = chars[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            i += 1;
            continue;
        }
        if ch == '\n' {
            line += 1;
            i += 1;
            continue;
        }
        match ch {
            '\'' | '"' | '`' => {
                let quote = ch;
                let (event, next, next_line) = db_scan_quote_unit(chars, i, line, quote, false);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    DbScan::Defer => return (DbScan::Defer, i, line),
                    DbScan::Report(mut report) => {
                        report.construct_line = root_line;
                        return (DbScan::Report(report), i, line);
                    }
                }
            }
            '$' if chars.get(i + 1) == Some(&'[') => {
                // The hunt owns everything from here (H probe).
                let (event, next, next_line) =
                    db_scan_bracket_hunt(chars, i + 2, line, line, root_line);
                return match event {
                    DbScan::Closed => (DbScan::Closed, next, next_line),
                    DbScan::Defer => (DbScan::Defer, i, line),
                    DbScan::Report(report) => (DbScan::Report(report), i, line),
                };
            }
            '$' if chars.get(i + 1) == Some(&'(') => {
                let (event, next, next_line) = db_scan_comsub_body(chars, i + 2, line, root_line);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    DbScan::Defer => return (DbScan::Defer, i, line),
                    DbScan::Report(report) => return (DbScan::Report(report), i, line),
                }
            }
            '$' if chars.get(i + 1) == Some(&'{') => {
                let (event, next, next_line) = db_scan_dolbrace_body(chars, i + 2, line, root_line);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    DbScan::Defer => return (DbScan::Defer, i, line),
                    DbScan::Report(report) => return (DbScan::Report(report), i, line),
                }
            }
            '$' if chars.get(i + 1) == Some(&'$') => {
                i += 2;
                continue;
            }
            '$' if chars.get(i + 1) == Some(&'\'') => {
                // $'...' ANSI-C unit inside the body: quote semantics.
                let (event, next, next_line) = db_scan_quote_unit(chars, i + 1, line, '\'', true);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    DbScan::Defer => return (DbScan::Defer, i, line),
                    DbScan::Report(report) => return (DbScan::Report(report), i, line),
                }
            }
            '}' => {
                // P_FIRSTCLOSE: the first unquoted `}` closes the body.
                return (DbScan::Closed, i + 1, line);
            }
            _ => {
                i += 1;
            }
        }
    }
    (DbScan::Defer, i, line)
}

mod comsub_and_quotes;
mod subshells_and_quotes;
use comsub_and_quotes::{db_scan_comsub_body, db_scan_dquote_span, db_skip_dparen_span};
use subshells_and_quotes::db_scan_funsub_body;

/// Line (1-based) of the char at `index` — only used for construct-line
/// bookkeeping of openers this scan saw (cheap; error path only).
fn line_of_char(chars: &[char], index: usize) -> usize {
    chars[..index.min(chars.len())]
        .iter()
        .filter(|c| **c == '\n')
        .count()
        + 1
}

/// The rubash#543 detector: find the first unterminated `$[` construct and
/// return its GNU EOF verdict. Returns None whenever an existing diagnostic
/// family owns the input (unclosed quote at top level, unclosed comsub or
/// `${` with no `$[` hunt inside, unclosed `$((`/`((`, heredoc-introduced
/// inputs keep their raw-text bodies).
pub fn unclosed_dollar_bracket_eof(input: &str) -> Option<DollarBracketEof> {
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0usize;
    let mut line = 1usize;
    let mut escaped = false;
    let mut comment_start = true;
    while i < chars.len() {
        let ch = chars[i];
        if escaped {
            escaped = false;
            comment_start = false;
            i += 1;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            i += 1;
            continue;
        }
        if ch == '\n' {
            line += 1;
            comment_start = true;
            i += 1;
            continue;
        }
        if ch == '#' && comment_start {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        comment_start = ch.is_whitespace() || matches!(ch, ';' | '&' | '|' | '(' | ')' | '<' | '>');
        // Heredoc bodies are raw text (make_cmd.c:512) — a `$[` inside never
        // opens a hunt (a8).
        if ch == '<' && chars.get(i + 1) == Some(&'<') && chars.get(i + 2) != Some(&'<') {
            if let Some((next, _found)) =
                crate::lexer::heredoc_scan::skip_heredoc_top_level(&chars, i)
            {
                line += chars[i..next].iter().filter(|c| **c == '\n').count();
                i = next;
                comment_start = true;
                continue;
            }
        }
        if ch == '<' && chars.get(i + 1) == Some(&'<') && chars.get(i + 2) == Some(&'<') {
            i += 3;
            comment_start = false;
            continue;
        }
        // `[[ ...]]` conditional bodies and `(( ...))` arithmetic commands
        // have their own rubash diagnostic families; a `$[` there either
        // stays literal-data to this detector or defers to those families
        // (a1/a3: `$(( $[1` / `(( x = $[1` name `)' from the dparen family).
        if ch == '[' && chars.get(i + 1) == Some(&'[') {
            let mut scan = i + 2;
            while scan + 1 < chars.len() {
                if chars[scan] == ']' && chars[scan + 1] == ']' {
                    break;
                }
                if chars[scan] == '\n' {
                    line += 1;
                }
                scan += 1;
            }
            i = (scan + 2).min(chars.len());
            comment_start = false;
            continue;
        }
        if ch == '(' && chars.get(i + 1) == Some(&'(') {
            return None;
        }
        match ch {
            '\'' => {
                let (event, next, next_line) = db_scan_quote_unit(&chars, i, line, '\'', false);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    // An unclosed top-level quote owns the input (quote
                    // family); a Report from a bare quote unit cannot happen
                    // (db_scan_quote_unit reports exactly when unclosed).
                    _ => return None,
                }
            }
            '"' => {
                let (event, next, next_line) = db_scan_dquote_span(&chars, i, line);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    // A `$[` hunt inside the span owns its EOF verdict
                    // (rubash#2227: the hunt is delegated, not bounded by
                    // the span — w1's `"'`, q6's `]'` and the face-2 line
                    // attribution all come from the hunt itself now).
                    DbScan::Report(report) => return Some(report),
                    _ => return None,
                }
            }
            '`' => {
                let (event, next, next_line) = db_scan_quote_unit(&chars, i, line, '`', false);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    _ => return None,
                }
            }
            '$' if chars.get(i + 1) == Some(&'$') => {
                i += 2;
                continue;
            }
            '$' if chars.get(i + 1) == Some(&'\'') => {
                let (event, next, next_line) = db_scan_quote_unit(&chars, i + 1, line, '\'', true);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    _ => return None,
                }
            }
            '$' if chars.get(i + 1) == Some(&'(') => {
                if chars.get(i + 2) == Some(&'(') {
                    // `$((` arithmetic command: the dparen family owns its
                    // EOF (`)' — a1); opaque here.
                    return None;
                }
                let (event, next, next_line) = db_scan_comsub_body(&chars, i + 2, line, line);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    // An inner `$[` hunt owns the EOF even inside a comsub
                    // whose `)` never came (t4 probe) or that already closed;
                    // a Defer (comsub itself unclosed, no hunt) leaves the
                    // verdict to the comsub family.
                    DbScan::Report(report) => return Some(report),
                    _ => return None,
                }
            }
            '$' if chars.get(i + 1) == Some(&'{') => {
                let (event, next, next_line) = db_scan_dolbrace_body(&chars, i + 2, line, line);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    // The hunt owns the EOF past a missing `}` too
                    // (`echo ${x:$[1`); without a hunt the close-char
                    // family's `}' verdict stands.
                    DbScan::Report(report) => return Some(report),
                    _ => return None,
                }
            }
            '$' if chars.get(i + 1) == Some(&'[') => {
                let (event, next, next_line) =
                    db_scan_bracket_hunt(&chars, i + 2, line, line, line);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    // The hunt's own EOF is Report{']', hunt_line}; a quote/
                    // backtick recursion inside reports ITSELF (a5/q11).
                    DbScan::Report(report) => return Some(report),
                    _ => return None,
                }
            }
            _ => {
                i += 1;
            }
        }
    }
    None
}
