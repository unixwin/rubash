//! Array-subscript residual DFA state and advancement.

use super::case_depth::{skip_word_is_command_position_boundary, skip_word_is_pure_identifier};
use super::*;

/// Every scan local of the unclosed array-subscript checker
/// (`skip::unclosed_array_subscript_line`, the oracle), checkpointable
/// across appended group lines (perf9, #292B family).
///
/// GNU anchor: parse.y:5635-5643 read_token_word — an unquoted `[` at a
/// command-position identifier (or compound-assignment element start)
/// opens `parse_matched_pair ('[', ']', ..., P_ARRAYSUB)` (parse.y:3906),
/// a forward scan that reads across lines until the matching `]`; EOF
/// reports the `[` line (start_lineno). The oracle is this port's
/// whole-buffer substitute for that streaming read; its locals are a
/// left-to-right DFA over the same bytes, resumable in isolation. The
/// non-local decisions are the array-subscript matched pair itself (an
/// unclosed `[` makes the oracle RETURN its `Some((line, compassign))`
/// answer immediately), the `$(...` corrected unit skip, and the backtick
/// unit skip — each parks so the next line re-derives exactly what the
/// full scan of the longer buffer would decide.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SubscriptResidualState {
    pub(crate) single: bool,
    pub(crate) double: bool,
    pub(crate) ansi_single: bool,
    pub(crate) escaped: bool,
    pub(crate) in_comment: bool,
    /// Command-position tracking (parse.y:5899 assignment_acceptable): true
    /// at input start, after a separator/operator or `('/`{', and after the
    /// reserved words that may be followed by a command.
    pub(crate) command_position: bool,
    pub(crate) word: String,
    /// Compound-assignment `name=( ... )` depth (PST_COMPASSIGN); at element
    /// start (right after `(` or whitespace inside the list) a `[` opens a
    /// subscript with no identifier prefix needed.
    pub(crate) compassign_depth: usize,
    pub(crate) element_start: bool,
    pub(crate) line: usize,
    /// The oracle returned `Some((line, compassign))` on the current
    /// prefix: an unclosed `[` swallowed the rest of the buffer
    /// (parse.y:5635: the subscript owns everything ahead of any other
    /// construct).
    pub(crate) reported: Option<(usize, bool)>,
}

impl Default for SubscriptResidualState {
    fn default() -> Self {
        // The oracle's initial locals (skip.rs unclosed_array_subscript_line).
        Self {
            single: false,
            double: false,
            ansi_single: false,
            escaped: false,
            in_comment: false,
            command_position: true,
            word: String::new(),
            compassign_depth: 0,
            element_start: false,
            line: 1,
            reported: None,
        }
    }
}

impl SubscriptResidualState {
    /// The oracle's answer for the current prefix:
    /// `unclosed_array_subscript_line(input).is_some()`.
    pub(crate) fn is_open(&self) -> bool {
        self.reported.is_some()
    }
}

/// A re-derivation point returned by [`subscript_residuals_advance`]
/// (same contract as [`ComsubResidualPark`]).
pub(crate) struct SubscriptResidualPark {
    /// Char index where the undecided decision starts.
    pub(crate) pos: usize,
    /// Scan state at `pos`, before the undecided arm mutated anything.
    pub(crate) snapshot: SubscriptResidualState,
}

/// Advance the array-subscript scan over `chars[from..]` starting from
/// `state` (restored from a checkpoint or `Default`), leaving `state` as
/// the committed end state for this prefix, and return the FIRST undecided
/// position, if any.
///
/// Equivalence contract: a full advance (`from == 0`, `Default`) leaves
/// `reported == skip::unclosed_array_subscript_line(chars)` — payload
/// included ((line, compassign_depth > 0) at the reporting `[`). Parks:
/// (S1) an array subscript `[` whose quote-aware matched-pair scan ran off
/// the buffer end — the oracle RETURNS its `Some` answer there, and a
/// longer buffer may close the pair and continue past it, so the park (at
/// the `[`) re-derives; `reported` carries the committed answer. The
/// advance stops there exactly like the oracle.
/// (S2) a `$(` whose corrected unit skip failed on this buffer (the oracle
/// falls through and treats `$` as word text; a longer buffer may close
/// the unit and skip its whole body) or closed undecidedly (esac-lookahead
/// closure; commit + park, scan continues).
/// (S3) a backtick whose unit did not close on this buffer (the oracle
/// consumes to the buffer end; a longer buffer closes it and jumps).
/// (S4) a `$` at the buffer tail — the `$'`/`$(` two-character lookahead
/// is not visible (the oracle pushes `$` to the word; a longer buffer may
/// take either arm).
pub(crate) fn subscript_residuals_advance(
    chars: &[char],
    from: usize,
    state: &mut SubscriptResidualState,
) -> Option<SubscriptResidualPark> {
    let mut index = from.min(chars.len());
    let mut park: Option<SubscriptResidualPark> = None;

    while index < chars.len() {
        let ch = chars[index];
        if state.in_comment {
            if ch == '\n' {
                state.in_comment = false;
                state.line += 1;
                state.command_position = true;
                state.word.clear();
                state.element_start = state.compassign_depth > 0;
            }
            index += 1;
            continue;
        }
        if state.escaped {
            state.escaped = false;
            index += 1;
            continue;
        }
        if state.ansi_single {
            if ch == '\\' {
                state.escaped = true;
            } else if ch == '\'' {
                state.ansi_single = false;
            }
            index += 1;
            continue;
        }
        if state.single {
            if ch == '\'' {
                state.single = false;
            }
            index += 1;
            continue;
        }
        if state.double {
            if ch == '\\' {
                state.escaped = true;
            } else if ch == '"' {
                state.double = false;
            }
            index += 1;
            continue;
        }
        // S4: a `$` at the buffer tail — park before the guards commit the
        // word-text fall-through.
        if ch == '$' && chars.get(index + 1).is_none() && park.is_none() {
            park = Some(SubscriptResidualPark {
                pos: index,
                snapshot: state.clone(),
            });
        }
        // perf19: TOP-LEVEL heredoc — the body is raw text (GNU
        // make_cmd.c:512 make_here_document, parse.y:3120
        // gather_here_documents): no subscript can open inside it, and the
        // body's `[`/`]`/parens must not feed this scan (parse.y:3557
        // read_token never re-reads consumed text). The jumped span's
        // newlines still advance the diagnostic line counter. Park while
        // the terminator has not arrived (perf17 prefix-stable rule);
        // empty delimiter keeps the fall-through.
        if ch == '<' && chars.get(index + 1) == Some(&'<') && chars.get(index + 2) != Some(&'<') {
            if let Some((next, terminator_found)) = skip_heredoc_top_level(chars, index) {
                if !terminator_found && park.is_none() {
                    park = Some(SubscriptResidualPark {
                        pos: index,
                        snapshot: state.clone(),
                    });
                }
                state.line += chars[index..next].iter().filter(|c| **c == '\n').count();
                state.command_position = true;
                state.word.clear();
                state.element_start = false;
                index = next;
                continue;
            }
        }
        // `<<<` here-string (parse.y:3690-3706): one operator, consumed
        // atomically so its second `<` is never a `<<` opener.
        if ch == '<' && chars.get(index + 1) == Some(&'<') && chars.get(index + 2) == Some(&'<') {
            index += 3;
            continue;
        }
        match ch {
            '\\' => {
                state.escaped = true;
                state.word.clear();
                index += 1;
                continue;
            }
            '#' if state.word.is_empty() => {
                state.in_comment = true;
                index += 1;
                continue;
            }
            '\'' => {
                state.single = true;
                state.word.clear();
                index += 1;
                continue;
            }
            '"' => {
                state.double = true;
                state.word.clear();
                index += 1;
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'$') => {
                index += 2;
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'\'') => {
                state.ansi_single = true;
                state.word.clear();
                index += 2;
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'{') => {
                // Mirror of the skip.rs oracle's `${` arm (rubash#532): the
                // construct's body is word-level text (parse.y:3877
                // parse_matched_pair ('{', '}')) — a `[` inside never opens
                // the subscript hunt. An UNCLOSED body parks at the `${`
                // (a longer buffer may close it and reveal a later `[`);
                // the oracle consumed it to the buffer end and returned no
                // report, so the committed state matches that prefix.
                let mut depth = 1usize;
                let mut scan = index + 2;
                let mut scan_single = false;
                let mut scan_double = false;
                let mut scan_ansi = false;
                let mut scan_escaped = false;
                let mut closed = false;
                // The park snapshot must be the state AT the `${` (before
                // this arm's line-count mutations) — the re-derivation on a
                // longer buffer re-counts the body's newlines.
                let park_snapshot = park.is_none().then(|| state.clone());
                while scan < chars.len() {
                    let c = chars[scan];
                    if c == '\n' {
                        state.line += 1;
                    }
                    if scan_escaped {
                        scan_escaped = false;
                        scan += 1;
                        continue;
                    }
                    if scan_ansi {
                        if c == '\\' {
                            scan_escaped = true;
                        } else if c == '\'' {
                            scan_ansi = false;
                        }
                        scan += 1;
                        continue;
                    }
                    if scan_single {
                        if c == '\'' {
                            scan_single = false;
                        }
                        scan += 1;
                        continue;
                    }
                    if scan_double {
                        if c == '\\' {
                            scan_escaped = true;
                        } else if c == '"' {
                            scan_double = false;
                        }
                        scan += 1;
                        continue;
                    }
                    match c {
                        '\\' => scan_escaped = true,
                        '\'' => scan_single = true,
                        '"' => scan_double = true,
                        '$' if chars.get(scan + 1) == Some(&'$') => {
                            scan += 1;
                        }
                        '$' if chars.get(scan + 1) == Some(&'$') => {
                            scan += 1;
                        }
                        '$' if chars.get(scan + 1) == Some(&'\'') => {
                            scan_ansi = true;
                            scan += 1;
                        }
                        '{' => depth += 1,
                        '}' => {
                            depth -= 1;
                            if depth == 0 {
                                closed = true;
                                scan += 1;
                                break;
                            }
                        }
                        _ => {}
                    }
                    scan += 1;
                }
                if !closed {
                    if let Some(snapshot) = park_snapshot {
                        park = Some(SubscriptResidualPark {
                            pos: index,
                            snapshot,
                        });
                    }
                }
                index = scan;
                state.word.clear();
                continue;
            }
            _ => {}
        }
        if ch.is_whitespace() {
            if ch == '\n' {
                state.line += 1;
                state.command_position = true;
                state.word.clear();
                state.element_start = state.compassign_depth > 0;
            } else {
                // `if`, `then`, `while`, ... keep the next word in command
                // position — but only when they themselves stood at command
                // position (`echo if a[b` keeps `a` an argument); a command
                // word like `echo` ends it. Whitespace directly after a
                // delimiter (`; `) keeps the delimiter's decision.
                if !state.word.is_empty() {
                    state.command_position = state.command_position
                        && skip_word_is_command_position_boundary(&state.word);
                }
                state.word.clear();
                if state.compassign_depth > 0 {
                    state.element_start = true;
                }
            }
            index += 1;
            continue;
        }
        // LEX_WASDOL note (parse.y:4126, #551 C3): a `{` whose word prefix
        // ends in `$` is the `${` opener — but that shape never reaches this
        // point: the `'$'` arm above consumes `${...}` atomically (parking
        // on an unterminated body), and every path that skips the match
        // clears `state.word`. A bare `{` here is word/delimiter text.
        // `[` opens a subscript when the word prefix is a pure shell
        // identifier at command position (parse.y:5637), or we are at
        // element start inside a compound assignment (parse.y:5638,
        // token_index == 0 && PST_COMPASSIGN). The command-position arm
        // is gated to outside compound assignments: inside the list a
        // `[` after a non-empty word fragment (`v=(a[1`) is literal word
        // text (parse.y:3163 assignment_acceptable, :7104-7169), and EOF
        // falls through to the loop's own `)' report (:7151-7152).
        if ch == '['
            && ((state.command_position
                && skip_word_is_pure_identifier(&state.word)
                && state.compassign_depth == 0)
                || (state.compassign_depth > 0 && state.element_start && state.word.is_empty()))
        {
            let snapshot = state.clone();
            // parse_matched_pair ('[', ']'): quote/escape aware, nested
            // `[ ... ]` pairs nest, newlines are consumed by the scan.
            let mut depth = 1usize;
            let mut scan = index + 1;
            let mut q_single = false;
            let mut q_double = false;
            let mut q_ansi = false;
            let mut q_escaped = false;
            while scan < chars.len() {
                let c = chars[scan];
                if q_escaped {
                    q_escaped = false;
                    scan += 1;
                    continue;
                }
                if q_single || q_ansi {
                    if c == '\'' {
                        q_single = false;
                        q_ansi = false;
                    }
                    scan += 1;
                    continue;
                }
                if q_double {
                    if c == '\\' {
                        q_escaped = true;
                    } else if c == '"' {
                        q_double = false;
                    }
                    scan += 1;
                    continue;
                }
                match c {
                    '\\' => q_escaped = true,
                    '\'' => q_single = true,
                    '"' => q_double = true,
                    '$' if chars.get(scan + 1) == Some(&'$') => {
                        scan += 1;
                    }
                    '$' if chars.get(scan + 1) == Some(&'\'') => {
                        q_ansi = true;
                        scan += 1;
                    }
                    // parse.y:4140-4141 (mirror of the skip.rs oracle arm):
                    // inside the P_ARRAYSUB pair a `$(`/`${` takes the
                    // parse_dollar_word route — it is scanned as its own
                    // unit, so a `]` inside never closes the subscript and
                    // an EOF inside belongs to the INNER construct (the
                    // generic close-char path names it); only a balanced
                    // unit is skipped atomically.
                    '$' if chars.get(scan + 1) == Some(&'(') => {
                        match crate::lexer::skip::skip_parenthesized_unit_corrected(chars, scan + 1)
                        {
                            Some(end) => {
                                scan = end;
                                continue;
                            }
                            None => {
                                return Some(park.take().unwrap_or(SubscriptResidualPark {
                                    pos: index,
                                    snapshot,
                                }));
                            }
                        }
                    }
                    '$' if chars.get(scan + 1) == Some(&'{') => {
                        let (end, _nl, closed) =
                            crate::lexer::skip::skip_braced_unit_scan(chars, scan + 1);
                        if closed {
                            scan = end;
                            continue;
                        }
                        return Some(park.take().unwrap_or(SubscriptResidualPark {
                            pos: index,
                            snapshot,
                        }));
                    }
                    '`' => match crate::lexer::skip::skip_backtick_corrected(chars, scan) {
                        Some(end) => {
                            scan = end;
                            continue;
                        }
                        None => {
                            return Some(park.take().unwrap_or(SubscriptResidualPark {
                                pos: index,
                                snapshot,
                            }));
                        }
                    },
                    '[' => depth += 1,
                    ']' => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
                scan += 1;
            }
            if depth > 0 {
                // S1: EOF inside the subscript — report at the `[` line
                // (parse.y:3906 start_lineno), with the compound-assignment
                // context deciding the exit status (1 inside `name=(`).
                // The oracle returns here; `reported` carries the answer
                // and the park re-derives the pair on the next line.
                state.reported = Some((state.line, state.compassign_depth > 0));
                // A park recorded earlier in this pass (S2/S3/S4) stays the
                // resume point: the re-derivation re-runs this `[` too.
                return Some(park.take().unwrap_or(SubscriptResidualPark {
                    pos: index,
                    snapshot,
                }));
            }
            index = scan + 1;
            state.word.clear();
            state.element_start = false;
            state.command_position = false;
            continue;
        }
        // rubash#2647 (mirror of the skip.rs oracle arm, rubash#3208):
        // a `(` directly after a word-final PATTERN_CHAR (`@*+?!`,
        // syntax.h:92) is an extglob group opener, never a subshell
        // boundary: GNU read_token_word hands the whole balanced group
        // to parse_matched_pair whenever extended_glob is live
        // (parse.y:5466-5489), and with extglob off the `(` is a
        // syntax-error token — in neither case does the text after it
        // start a command position whose identifier could open a
        // P_ARRAYSUB hunt (parse.y:5635-5643). Consume the balanced
        // group exactly like the oracle — the body's `[`/`|`/`(` never
        // feed token-level decisions; an unbalanced group is a
        // `)`-shaped EOF owned by the generic close-char scan, so park
        // at the `(` and commit no report. Exception: a word that is
        // exactly `!` at command position is the negation keyword —
        // its `(` really is a subshell opener, and a genuinely
        // unclosed subscript inside (`!(a[1)`) still reports `]`.
        if ch == '('
            && matches!(state.word.chars().last(), Some('@' | '*' | '+' | '?' | '!'))
            && !(state.word == "!" && state.command_position)
        {
            match crate::lexer::skip::skip_extglob_group_chars(chars, index) {
                Some(end) => {
                    state.word.push('(');
                    index = end;
                    continue;
                }
                None => {
                    return Some(park.take().unwrap_or(SubscriptResidualPark {
                        pos: index,
                        snapshot: state.clone(),
                    }));
                }
            }
        }
        if ch == '(' {
            // `name=(` opens a compound-assignment list; any other `(` is a
            // subshell/grouping whose body starts a fresh command position.
            if state.word.ends_with('=') {
                state.compassign_depth += 1;
                state.element_start = true;
            } else {
                state.command_position = true;
            }
            state.word.clear();
            index += 1;
            continue;
        }
        if ch == ')' {
            state.compassign_depth = state.compassign_depth.saturating_sub(1);
            state.element_start = false;
            state.command_position = true;
            state.word.clear();
            index += 1;
            continue;
        }
        if matches!(ch, ';' | '&' | '|' | '{' | '}') {
            state.command_position = true;
            state.word.clear();
            state.element_start = false;
            index += 1;
            continue;
        }
        if ch == '`' {
            let snapshot = state.clone();
            let mut scan = index + 1;
            while scan < chars.len() && chars[scan] != '`' {
                if chars[scan] == '\\' {
                    scan += 1;
                }
                scan += 1;
            }
            // S3: the unit did not close on this buffer — commit the
            // consume-to-end, park at the backtick for the re-derivation.
            if scan >= chars.len() && park.is_none() {
                park = Some(SubscriptResidualPark {
                    pos: index,
                    snapshot,
                });
            }
            index = (scan + 1).min(chars.len());
            state.word.clear();
            continue;
        }
        if ch == '$' && chars.get(index + 1) == Some(&'(') {
            // Command-substitution body: its internals own their scans in
            // the recursive parse; skip the balanced unit.
            if let Some((end, decided)) = skip_parenthesized_unit_corrected_ex(chars, index + 1) {
                // S2u: closed undecidedly — commit the jump, park for the
                // re-derivation.
                if !decided && park.is_none() {
                    park = Some(SubscriptResidualPark {
                        pos: index,
                        snapshot: state.clone(),
                    });
                }
                index = end;
                state.word.clear();
                continue;
            }
            // S2f: the skip failed on this buffer — the oracle commits the
            // fall-through (`$` becomes word text); park at the `$`.
            if park.is_none() {
                park = Some(SubscriptResidualPark {
                    pos: index,
                    snapshot: state.clone(),
                });
            }
        }
        state.word.push(ch);
        index += 1;
    }
    park
}
