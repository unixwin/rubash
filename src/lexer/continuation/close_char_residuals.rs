use super::super::heredoc_scan::skip_heredoc_top_level;
use super::residuals::{
    skip_arith_substitution_corrected_chars, skip_backtick_corrected_chars,
    skip_parenthesized_unit_corrected_ex,
};
use super::{nested_compassign_opener, squote_is_literal_in_posix_braced_dquote, UnclosedDelim};

/// Every scan local of the corrected command-substitution balance checker
/// (`skip::command_substitutions_balanced`, the oracle), checkpointable
/// across appended group lines (perf9, #292B family).
///
/// GNU anchor: parse.y:3557 read_token — a streaming reader; the oracle's
/// char-machine is a left-to-right DFA over the same bytes, so its locals
/// are resumable in isolation. The non-local decisions are the atomic
/// forward skips (`${` span, backtick unit, `$(...` unit + `$((...))`
/// arithmetic fallback) whose failure makes the oracle return `false`
/// immediately: a failure on a shorter prefix may succeed on a longer one,
/// so the machine parks at the failing opener and the next line re-derives
/// (the `failed` flag carries the oracle's committed `false` answer for the
/// current prefix).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BalancedResidualState {
    pub(crate) single: bool,
    pub(crate) double: bool,
    pub(crate) ansi_single: bool,
    pub(crate) escaped: bool,
    pub(crate) comment_start: bool,
    pub(crate) in_comment: bool,
    /// The oracle returned `false` at a failing skip on the current prefix.
    pub(crate) failed: bool,
}

impl Default for BalancedResidualState {
    fn default() -> Self {
        // The oracle's initial locals: only comment_start starts set.
        Self {
            single: false,
            double: false,
            ansi_single: false,
            escaped: false,
            comment_start: true,
            in_comment: false,
            failed: false,
        }
    }
}

impl BalancedResidualState {
    /// The oracle's answer for the current prefix:
    /// `!command_substitutions_balanced(input)`.
    pub(crate) fn is_unbalanced(&self) -> bool {
        self.failed
    }
}

/// A re-derivation point returned by [`balanced_residuals_advance`] (same
/// contract as [`ComsubResidualPark`]).
pub(crate) struct BalancedResidualPark {
    /// Char index where the undecided decision starts.
    pub(crate) pos: usize,
    /// Scan state at `pos`, before the undecided arm mutated anything.
    pub(crate) snapshot: BalancedResidualState,
}

/// Advance the corrected-balance scan over `chars[from..]` starting from
/// `state` (restored from a checkpoint or `Default`), leaving `state` as
/// the committed end state for this prefix, and return the FIRST undecided
/// position, if any.
///
/// Equivalence contract: a full advance (`from == 0`, `Default`) answers
/// exactly `!skip::command_substitutions_balanced(chars)` — `failed` is set
/// iff the oracle returned `false`; resuming at a park re-derives every
/// buffer-length-dependent decision, so each prefix's committed answer
/// equals the oracle's answer for that prefix. Parks:
/// (B1) a `${` span scan that did not close on this buffer (the oracle
/// returns false; a longer buffer may close it and jump its body quotes);
/// (B2) a backtick unit that did not close (same shape);
/// (B3) a `$(` whose corrected unit skip failed and whose `$((` arithmetic
/// fallback also failed (the oracle returns false);
/// (B4) a `$` at the buffer tail — the `$'`/`${`/`$(` two-character
/// lookahead is not visible;
/// (B5) a `$(` unit that closed through an `esac)` case-pattern lookahead
/// (or nested-unit closure) that ran off the buffer end undecided — the
/// jump is committed but the closure point can move, so the park re-derives
/// (commit + park, the scan continues, exactly like comsub's P2).
pub(crate) fn balanced_residuals_advance(
    chars: &[char],
    from: usize,
    state: &mut BalancedResidualState,
) -> Option<BalancedResidualPark> {
    let mut index = from.min(chars.len());
    let mut park: Option<BalancedResidualPark> = None;

    while index < chars.len() {
        let ch = chars[index];
        if state.in_comment {
            if ch == '\n' {
                state.in_comment = false;
                state.comment_start = true;
            }
            index += 1;
            continue;
        }
        if state.escaped {
            state.escaped = false;
            state.comment_start = false;
            index += 1;
            continue;
        }
        if ch == '\n' && !state.single && !state.double && !state.ansi_single {
            state.comment_start = true;
            index += 1;
            continue;
        }
        if ch == '#' && !state.single && !state.double && !state.ansi_single && state.comment_start
        {
            state.in_comment = true;
            index += 1;
            continue;
        }
        if ch.is_whitespace() && !state.single && !state.double && !state.ansi_single {
            state.comment_start = true;
            index += 1;
            continue;
        }
        if state.ansi_single {
            if ch == '\\' {
                state.escaped = true;
            } else if ch == '\'' {
                state.ansi_single = false;
            }
            state.comment_start = false;
            index += 1;
            continue;
        }
        if ch == '\\' && !state.single {
            state.escaped = true;
            state.comment_start = false;
            index += 1;
            continue;
        }
        // B4: a `$` at the buffer tail — the `$'`/`${`/`$(` lookahead is
        // undecided. Commit the fall-through (below) and park at the `$`.
        if ch == '$' && chars.get(index + 1).is_none() && park.is_none() {
            park = Some(BalancedResidualPark {
                pos: index,
                snapshot: state.clone(),
            });
        }
        if ch == '$' && !state.single && !state.double && chars.get(index + 1) == Some(&'$') {
            index += 2;
            continue;
        }
        if ch == '$' && !state.single && !state.double && chars.get(index + 1) == Some(&'\'') {
            state.ansi_single = true;
            state.comment_start = false;
            index += 2;
            continue;
        }
        if ch == '\'' && !state.double && !state.ansi_single {
            state.single = !state.single;
            state.comment_start = false;
            index += 1;
            continue;
        }
        if ch == '"' && !state.single && !state.ansi_single {
            state.double = !state.double;
            state.comment_start = false;
            index += 1;
            continue;
        }
        if state.single {
            index += 1;
            continue;
        }
        // Skip ${...} parameter expansion so a `$(` inside it is not mistaken
        // for a top-level command substitution.
        if ch == '$' && chars.get(index + 1) == Some(&'{') && !state.double {
            let body = &chars[index..];
            let context = crate::lexer::dolbrace::BraceContext {
                outer_double_quote: state.double,
                posix: false,
                replacement_context: false,
                initial_state: crate::lexer::dolbrace::DolbraceState::Param,
            };
            if let Some(scan) =
                crate::lexer::dolbrace::scan_braced_parameter_body_chars(body, context)
            {
                index += 2 + scan.end;
                state.comment_start = false;
                continue;
            }
            // B1: unterminated ${...}: the oracle returns false; park so a
            // longer buffer re-derives the span decision. A park recorded
            // earlier in this pass (B5) is the re-derivation point — the
            // resume re-runs everything after it, this failing arm included.
            state.failed = true;
            return Some(park.take().unwrap_or(BalancedResidualPark {
                pos: index,
                snapshot: BalancedResidualState {
                    failed: false,
                    ..state.clone()
                },
            }));
        }
        // Skip backtick command substitution.
        if ch == '`' && !state.double {
            if let Some(end) = skip_backtick_corrected_chars(chars, index) {
                index = end;
                state.comment_start = false;
                continue;
            }
            // B2: the backtick unit did not close on this buffer (a park
            // recorded earlier in this pass stays the resume point).
            state.failed = true;
            return Some(park.take().unwrap_or(BalancedResidualPark {
                pos: index,
                snapshot: BalancedResidualState {
                    failed: false,
                    ..state.clone()
                },
            }));
        }
        if ch == '$' && !state.single && chars.get(index + 1) == Some(&'(') {
            if let Some((end, decided)) = skip_parenthesized_unit_corrected_ex(chars, index + 1) {
                // B5: closed undecidedly — commit the jump, park for the
                // re-derivation (first park wins).
                if !decided && park.is_none() {
                    park = Some(BalancedResidualPark {
                        pos: index,
                        snapshot: state.clone(),
                    });
                }
                index = end;
                state.comment_start = false;
                continue;
            }
            // Check for $((...)) arithmetic.
            if chars.get(index + 2) == Some(&'(') {
                if let Some(end) = skip_arith_substitution_corrected_chars(chars, index + 3) {
                    index = end;
                    state.comment_start = false;
                    continue;
                }
            }
            // B3: genuinely unbalanced command substitution (a park
            // recorded earlier in this pass stays the resume point).
            state.failed = true;
            return Some(park.take().unwrap_or(BalancedResidualPark {
                pos: index,
                snapshot: BalancedResidualState {
                    failed: false,
                    ..state.clone()
                },
            }));
        }
        // perf19: TOP-LEVEL heredoc — the body is raw text (GNU
        // make_cmd.c:512 make_here_document reads it through
        // read_secondary_line with no paren state; parse.y:3120
        // gather_here_documents, parse.y:3557 read_token stream past the
        // terminator). A balance scan that counts body parens
        // mis-derives (perf19: configure's `<<_ACEOF` C commentary held
        // the gate's `!balanced` half wrong for the rest of the file).
        // Park while the terminator has not arrived (perf17 prefix-stable
        // rule); empty delimiter keeps the fall-through.
        if !state.single
            && !state.double
            && !state.ansi_single
            && ch == '<'
            && chars.get(index + 1) == Some(&'<')
            && chars.get(index + 2) != Some(&'<')
        {
            if let Some((next, terminator_found)) = skip_heredoc_top_level(chars, index) {
                if !terminator_found && park.is_none() {
                    park = Some(BalancedResidualPark {
                        pos: index,
                        snapshot: state.clone(),
                    });
                }
                state.comment_start = true;
                index = next;
                continue;
            }
        }
        // `<<<` here-string (parse.y:3690-3706): one operator, consumed
        // atomically so its second `<` is never a `<<` opener.
        if !state.single
            && !state.double
            && !state.ansi_single
            && ch == '<'
            && chars.get(index + 1) == Some(&'<')
            && chars.get(index + 2) == Some(&'<')
        {
            index += 3;
            continue;
        }
        if !state.single && !state.double && !state.ansi_single {
            state.comment_start = false;
        }
        index += 1;
    }
    park
}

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
                        match super::super::skip::skip_parenthesized_unit_corrected(chars, scan + 1)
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
                            super::super::skip::skip_braced_unit_scan(chars, scan + 1);
                        if closed {
                            scan = end;
                            continue;
                        }
                        return Some(park.take().unwrap_or(SubscriptResidualPark {
                            pos: index,
                            snapshot,
                        }));
                    }
                    '`' => match super::super::skip::skip_backtick_corrected(chars, scan) {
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
            match super::super::skip::skip_extglob_group_chars(chars, index) {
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

/// Every scan local of the matched-pair close-char checker
/// (`unclosed_input_close_char_posix` above, the oracle), checkpointable
/// across appended group lines (perf9, #292B family).
///
/// GNU anchor: parse.y:3557 read_token — a streaming reader whose
/// matched-pair state (parse.y:3877 parse_matched_pair, quotes at
/// parse.y:5305 read_token_word) advances character by character and never
/// re-scans consumed text. The oracle's delimiter stack, line counter,
/// comment/command-position/word trackers are position-local state; the
/// non-local decisions are the buffer-tail two-character lookaheads of the
/// `$` dispatcher and the top-level backslash escape, each of which parks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CloseCharResidualState {
    pub(crate) stack: Vec<UnclosedDelim>,
    pub(crate) line: usize,
    pub(crate) comment_start: bool,
    /// A bare `(` only opens a subshell/array-list at command position or
    /// after `=` in an assignment word (the oracle's at_command tracker).
    pub(crate) at_command: bool,
    pub(crate) cur_word: String,
    /// perf19 case-pattern tracking (parse.y:1037 case_command grammar): a
    /// `)` inside an open case clause is a PATTERN terminator, never the
    /// closer of an enclosing subshell/`$(...`/backquote — see
    /// `close_char_operator_context` below.
    pub(crate) word: String,
    pub(crate) case_depth: usize,
    pub(crate) word_boundary: bool,
    pub(crate) current_word_boundary: bool,
    /// The staged machine's `case SUBJECT in` progress (0 none, 1 after
    /// `case`, 2 subject done, 3 after `in`) — see
    /// update_command_substitution_case_depth_staged_chars.
    pub(crate) case_in_stage: u8,
    /// rubash#380: the pattern-list region bit (parse.y:29 PST_CASEPAT) —
    /// reserved words inside a pattern list are word data. Checkpointed
    /// alongside case_in_stage so a resumed scan matches the oracle.
    pub(crate) case_pattern_region: bool,
    /// rubash#2784: pattern-content witness — checkpointed alongside
    /// case_in_stage so a resumed scan matches the oracle.
    pub(crate) case_pattern_seen: bool,
    /// rubash#2789: pattern-content bookkeeping for the in-field
    /// unclosed-case reclassification at the pop arm — the mirror of
    /// the parser arm's four locals in `dollar_command_substitution`
    /// (same names, same meaning), checkpointed alongside
    /// case_in_stage so a resumed scan matches the oracle.
    pub(crate) case_pattern_content: bool,
    pub(crate) case_pattern_paren_depth: usize,
    pub(crate) case_pattern_opener_available: bool,
    pub(crate) case_pattern_region_seen: bool,
    /// rubash#4132: quote state local to an open backquote body — the
    /// checkpointed mirror of the one-shot scan's backquote_single /
    /// backquote_double locals (a backquote body can span lines, so the
    /// flags must survive a checkpoint). See the one-shot scan.
    pub(crate) backquote_single: bool,
    pub(crate) backquote_double: bool,
    /// Word-level state for funsub-flagged delimiters, parallel to their
    /// stack order — the mirror of the one-shot scan's `funsub_words`
    /// (parse.y:5899 reserved_word_acceptable is token-level; rubash#4017).
    pub(crate) funsub_words: Vec<crate::lexer::classification::FunsubWordTracker>,
}

impl Default for CloseCharResidualState {
    fn default() -> Self {
        // The oracle's initial locals.
        Self {
            stack: Vec::new(),
            line: 1,
            comment_start: true,
            at_command: true,
            cur_word: String::new(),
            word: String::new(),
            case_depth: 0,
            word_boundary: true,
            current_word_boundary: true,
            case_in_stage: 0,
            case_pattern_region: false,
            case_pattern_seen: false,
            case_pattern_content: false,
            case_pattern_paren_depth: 0,
            case_pattern_opener_available: true,
            case_pattern_region_seen: false,
            backquote_single: false,
            backquote_double: false,
            funsub_words: Vec::new(),
        }
    }
}

impl CloseCharResidualState {
    /// The oracle's answer for the current prefix:
    /// `unclosed_input_close_char_posix(input, _).is_some()` — some
    /// matched-pair construct is still pending. (The diagnostic payload —
    /// close char, open line, report_open/command/array_list — is only
    /// consumed at final-EOF diagnostics, which full-scan the oracle.)
    pub(crate) fn is_open(&self) -> bool {
        !self.stack.is_empty()
    }
}

/// A re-derivation point returned by [`close_char_residuals_advance`]
/// (same contract as [`ComsubResidualPark`]).
pub(crate) struct CloseCharResidualPark {
    /// Char index where the undecided decision starts.
    pub(crate) pos: usize,
    /// Scan state at `pos`, before the undecided arm mutated anything.
    pub(crate) snapshot: CloseCharResidualState,
}

/// Advance the close-char scan over `chars[from..]` starting from `state`
/// (restored from a checkpoint or `Default`), leaving `state` as the
/// committed end state for this prefix, and return the FIRST undecided
/// position, if any. The arms are `unclosed_input_close_char_posix`'s
/// arms, unchanged.
///
/// Parks (all commit + park + continue — the oracle never stops early):
/// (K1) a `${` at the buffer tail — the FUNSUB_CHAR lookahead
/// (parser.h:85) is not visible, so the funsub/report_open split of the
/// pushed delimiter is undecided; the oracle commits the parameter-brace
/// push (funsub=false) for this prefix.
/// (K2) a `$(` at the buffer tail — the `$((` arithmetic lookahead decides
/// report_open and the second (inner-paren) push; the oracle commits the
/// plain `$(` push.
/// (K3) a `$` at the buffer tail — the `$'` ANSI-C arm (guarded by the
/// stack top) is undecided; the oracle commits the inert fall-through.
/// (K4) a top-level `\` at the buffer tail — the escaped-character pair
/// (which feeds cur_word and the array-list `name=(` decision) is
/// undecided; the oracle commits the lone backslash as plain text.
/// Every other decision is position-local or backward-looking
/// (`chars[i-1] == '('`); comment consumption and matched-pair closes are
/// forward-monotone. The loop-head effects at a parked `$`/`\` are pure
/// idempotent assignments (line counting only runs at '\n', which never
/// parks), so resume-at-park reproduces the full scan bit for bit.
#[allow(clippy::too_many_lines)]
/// perf19: is a `<<` heredoc operator / `case` keyword live shell syntax in
/// this scanner context? GNU's reader only lexes operators and keywords
/// where the grammar expects command text: the top level, inside
/// `$(...)`, inside backquotes, inside `${ cmd; }` funsubs, and inside
/// command-position subshells. It does NOT inside quotes (`'...'`,
/// `"..."`, `$'...'` — `<<` and `case` are word data), inside `${param}`
/// expansions, inside array-assignment lists (`x=(`), or inside
/// arithmetic (`$((1<<2))` / `((x<<1))` — `<<` is the shift operator;
/// those tops carry `report_open && !command`, exactly the
/// parse_matched_pair arithmetic pushes).
pub(super) fn close_char_operator_context(top: Option<UnclosedDelim>) -> bool {
    match top {
        None => true,
        Some(d) => match d.close {
            '\'' | '"' => false,
            '`' => true,
            ')' => !d.report_open || d.command,
            '}' => d.funsub,
            _ => false,
        },
    }
}

pub(crate) fn close_char_residuals_advance(
    chars: &[char],
    from: usize,
    state: &mut CloseCharResidualState,
    posix: bool,
) -> Option<CloseCharResidualPark> {
    let mut i = from.min(chars.len());
    let mut park: Option<CloseCharResidualPark> = None;

    while i < chars.len() {
        let ch = chars[i];
        let top = state.stack.last().copied();
        if ch == '\n' {
            state.line += 1;
        }
        // perf19: case-pattern tracking. GNU's grammar (parse.y:1037
        // case_command: CASE WORD newline_list IN case_clause ESAC)
        // consumes a pattern's `)` as a case token — the subshell/
        // `$(`/backquote closer only arrives at command position after
        // the clause's `esac`. The comsub residual scanner already ports
        // this word machine (`update_command_substitution_case_depth`,
        // the special_case_tokens rules of parse.y:3369-3386); the
        // close-char scan needs the same tracking so a case-pattern `)`
        // does not pop an enclosing `)` delimiter. The feed runs at the
        // loop top so a word completing AT the `)` (`esac)`) is folded
        // before the pop check below reads `case_depth`. Comment bodies
        // are consumed by the arms below after their `#` separator was
        // fed (harmless); quote content is cleared by the helper via the
        // single/double flags derived from the delimiter stack.
        // rubash#2789: pre-update snapshot for the pop arm's
        // reclassification predicate (mirror of the oracle's
        // snapshot in unclosed_input_close_char_posix; a per-round
        // local, NOT checkpointed — the four bookkeeping fields on
        // the state are the checkpointed part).
        let region_before = state.case_pattern_region;
        let content_before = state.case_pattern_content;
        let stage_before = state.case_in_stage;
        let word_before = state.word.clone();
        // Would the comment arms below consume this `#`? Comment
        // text is never pattern content.
        let comment_consumes = ch == '#'
            && state.comment_start
            && match top {
                None => true,
                Some(d) => {
                    (d.close == ')' || d.funsub)
                        && !(d.close == ')' && d.report_open && !d.array_list)
                }
            };
        // rubash#2789 bookkeeping advance (mirror of the oracle's
        // advance): track whether the armed pattern region has
        // seen pattern content yet, gated like the case-depth
        // update below.
        if state.case_depth > 0
            && region_before
            && close_char_operator_context(top)
            && !comment_consumes
        {
            match ch {
                '(' => {
                    if state.case_pattern_paren_depth == 0
                        && !state.case_pattern_content
                        && state.case_pattern_opener_available
                    {
                        state.case_pattern_opener_available = false;
                    } else {
                        state.case_pattern_paren_depth += 1;
                        state.case_pattern_content = true;
                    }
                }
                '|' if state.case_pattern_paren_depth == 0 => {
                    state.case_pattern_content = false;
                    state.case_pattern_opener_available = true;
                }
                ')' if state.case_pattern_paren_depth > 0 => {
                    state.case_pattern_paren_depth -= 1;
                }
                '&' => {
                    if chars.get(i.wrapping_sub(1)) != Some(&';') {
                        state.case_pattern_content = true;
                    }
                }
                ';' => {}
                c if c.is_whitespace() => {}
                _ => state.case_pattern_content = true,
            }
        }
        if close_char_operator_context(top) {
            update_command_substitution_case_depth_staged_chars(
                chars,
                i,
                ch,
                &mut state.word,
                &mut state.case_depth,
                &mut state.word_boundary,
                &mut state.current_word_boundary,
                &mut state.case_in_stage,
                &mut state.case_pattern_region,
            );
        } else if top.is_some_and(|d| d.close == '\'' || d.close == '"') {
            // Inside a quote span the word machine clears (the skip.rs
            // variant's `single || double` branch): `es'ac` must never
            // assemble into `esac` (GNU marks quote-bearing words
            // W_QUOTED, never keywords).
            state.word.clear();
            state.word_boundary = false;
        }
        // rubash#2789: a freshly armed pattern region starts with
        // empty pattern bookkeeping; a disarmed region re-arms the
        // reset (mirror of the oracle's region_seen tracking).
        if state.case_pattern_region {
            if !state.case_pattern_region_seen {
                state.case_pattern_content = false;
                state.case_pattern_paren_depth = 0;
                state.case_pattern_opener_available = true;
                state.case_pattern_region_seen = true;
            }
        } else {
            state.case_pattern_region_seen = false;
        }
        // rubash#2784 pattern-content witness advance (mirror of the
        // oracle's advance in unclosed_input_close_char_posix).
        if state.case_depth == 0
            || (ch == ';'
                && chars
                    .get(i + 1)
                    .is_some_and(|next| *next == ';' || *next == '&')
                && state.case_pattern_region)
        {
            state.case_pattern_seen = false;
        } else if state.case_in_stage == 3
            && state.case_pattern_region
            && (!state.word.is_empty() || (!ch.is_whitespace() && ch != ')'))
        {
            state.case_pattern_seen = true;
        }
        // perf19: heredoc body opacity. GNU make_cmd.c:512
        // `make_here_document` (driven by parse.y:3120
        // gather_here_documents) reads the body as raw lines through
        // `read_secondary_line` — the matched-pair scanner state
        // (parse.y:3877 parse_matched_pair under parse.y:3557 read_token)
        // never processes a body character, and the reader continues past
        // the terminator line. The arm fires only in contexts where a
        // redirection operator is live syntax (`close_char_operator_context`).
        // Park while the terminator has not arrived (perf17 prefix-stable
        // rule); empty delimiter keeps the fall-through. The jumped span's
        // newlines advance the line counter the diagnostic `open_line`
        // reports.
        if ch == '<'
            && chars.get(i + 1) == Some(&'<')
            && chars.get(i + 2) != Some(&'<')
            && close_char_operator_context(top)
            && !(top.is_some_and(|d| d.close == '`')
                && (state.backquote_single || state.backquote_double))
        {
            if let Some((next, terminator_found)) = skip_heredoc_top_level(chars, i) {
                if !terminator_found && park.is_none() {
                    park = Some(CloseCharResidualPark {
                        pos: i,
                        snapshot: state.clone(),
                    });
                }
                state.line += chars[i..next].iter().filter(|c| **c == '\n').count();
                state.comment_start = true;
                state.cur_word.clear();
                state.word.clear();
                state.word_boundary = true;
                if let Some(d) = state.stack.last_mut() {
                    if d.funsub {
                        if let Some(w) = state.funsub_words.last_mut() {
                            w.finish_into(&mut d.term_ready);
                        }
                        d.term_ready = true;
                    }
                } else {
                    state.at_command = true;
                }
                i = next;
                continue;
            }
        }
        // `<<<` here-string (parse.y:3690-3706): one operator, consumed
        // atomically so its second `<` is never a `<<` opener (the
        // operator boundary after it matches a single `<`'s).
        if ch == '<'
            && chars.get(i + 1) == Some(&'<')
            && chars.get(i + 2) == Some(&'<')
            && close_char_operator_context(top)
        {
            if let Some(d) = state.stack.last_mut() {
                if d.funsub {
                    if let Some(w) = state.funsub_words.last_mut() {
                        w.finish_into(&mut d.term_ready);
                    }
                    d.term_ready = false;
                }
            }
            state.comment_start = true;
            state.cur_word.clear();
            i += 3;
            continue;
        }
        if let Some(d) = top {
            if d.escapes && ch == '\\' {
                // An escaped character is word text everywhere; an
                // escaped newline still advances the physical line
                // counter (mirror of the one-shot scan's arm).
                state.comment_start = false;
                // Mirror of the one-shot scan's escape arm: the pair is
                // consumed whole below, so a funsub top's word tracker
                // never sees it — poison it here (parse.y:3170's quoted
                // gate) or `\;' would leave the word clean.
                if d.funsub {
                    if let Some(w) = state.funsub_words.last_mut() {
                        w.poison(d.term_ready);
                    }
                    if let Some(top_d) = state.stack.last_mut() {
                        top_d.term_ready = false;
                    }
                }
                if chars.get(i + 1) == Some(&'\n') {
                    state.line += 1;
                }
                i += 2;
                continue;
            }
            // perf19: a `)` while a case clause is open is a PATTERN
            // terminator (parse.y:1037), not this delimiter's closer —
            // unless the case preamble is unfinished (rubash#2784).
            let case_preamble_unfinished = matches!(state.case_in_stage, 1 | 2)
                || (state.case_in_stage == 3 && !state.case_pattern_seen);
            // rubash#2789: the reclassification predicate, judged by
            // the pre-update snapshot (mirror of the oracle's
            // predicate): the `)` cannot be a case token, so it
            // closes this delimiter for the body parser instead of
            // being held as case syntax to EOF.
            let case_body_close = (region_before && !content_before)
                || (word_before == "in" && stage_before == 2)
                || (state.case_in_stage == 2 && !region_before && !word_before.is_empty());
            // Mirror of the one-shot scan's funsub close gate:
            // term_ready OR the FUNCTION/COPROC-name fallback
            // (parse.y:5940-5943).
            let funsub_close_ready = !d.funsub
                || d.term_ready
                || state
                    .funsub_words
                    .last()
                    .is_some_and(|w| w.name_ctx_fallback());
            if ch == d.close
                && funsub_close_ready
                && (d.pattern_paren
                    || !(d.close == ')'
                        && state.case_depth > d.case_depth_at_push
                        && !case_preamble_unfinished
                        && !case_body_close))
            {
                let popped_funsub = d.funsub;
                let popped_command = d.command;
                state.stack.pop();
                if d.close == '`' {
                    // rubash#4132: the body-local quote flags die with
                    // the backquote frame (mirror of the one-shot scan).
                    state.backquote_single = false;
                    state.backquote_double = false;
                }
                if popped_funsub {
                    state.funsub_words.pop();
                }
                // A closed subshell or brace group is a complete command:
                // an enclosing function substitution's `}' may now close.
                // Any other closed unit (quote, `$(`/`${`, backquote) is
                // word material: it makes an in-progress funsub word
                // unclean so it can never read as a reserved word
                // (parse.y:3170 CHECK_FOR_RESERVED_WORD's quoted gate) —
                // mirror of the one-shot scan's pop arm.
                if let Some(parent) = state.stack.last_mut() {
                    if parent.funsub {
                        if !popped_command {
                            if let Some(w) = state.funsub_words.last_mut() {
                                w.poison_active();
                            }
                        } else {
                            parent.term_ready = true;
                        }
                    }
                }
                // `)` is a shell separator: a following `#` starts a
                // comment (`x=$(a)#c`). Quote/`}` closes stay mid-word.
                state.comment_start = d.close == ')';
                // Completed quote span is word material for the at_command
                // tracker (rubash#322) — keeps the incremental residual
                // consistent with the one-shot scan above.
                if d.close == '"' || d.close == '\'' {
                    state.cur_word.push('"');
                }
                i += 1;
                continue;
            }
            if d.close == '\'' {
                // Literal context: nothing else is special inside '...'.
                i += 1;
                continue;
            }
            // Inside `$(...)` / `( ... )` / `${ cmds; }` (report_open false —
            // the `$((` inner paren reports open and is arithmetic text
            // where `#` is the base operator, never a comment) a `#` at a
            // token boundary comments through end of line, so the `)` in
            // `$(# c )` cannot close the substitution (comsub-posix). An
            // array list (`name=(`, also report_open — parse_matched_pair's
            // start_lineno report) is element text where `#` IS a comment:
            // a `)` inside the comment must not close the list (probe
            // 2026-09-27: `declare -a x=(\n 1 # c )` at EOF → GNU reports
            // "unexpected EOF while looking for matching `)'" + exit 1).
            if d.close == ')' || d.funsub {
                if !(d.close == ')' && d.report_open && !d.array_list)
                    && ch == '#'
                    && state.comment_start
                {
                    while i < chars.len() && chars[i] != '\n' {
                        i += 1;
                    }
                    continue;
                }
                state.comment_start =
                    ch.is_whitespace() || matches!(ch, ';' | '&' | '|' | '(' | ')' | '<' | '>');
            }
            if d.funsub {
                // Track command-terminator state: `${ cmd }' without a
                // separator before `}' never terminates (parse_comsub).
                // parse.y:5899 reserved_word_acceptable is token-level:
                // compound-command keywords and closers (`fi`, `done`,
                // `esac`, `]]`, a bare `)`, `(`/`{`) leave command
                // position ready for `}' exactly like `;' does — the
                // word tracker recovers the last token's class (mirror
                // of the one-shot scan's arm; rubash#4017).
                if let Some(d) = state.stack.last_mut() {
                    if let Some(w) = state.funsub_words.last_mut() {
                        match ch {
                            ';' | '&' | '|' | '\n' => {
                                w.finish_into(&mut d.term_ready);
                                w.note_hard_token();
                                d.term_ready = true;
                            }
                            c if c.is_whitespace() => w.finish_into(&mut d.term_ready),
                            // `(`/`)` are in reserved_word_acceptable
                            // (parse.y:5907-5920); `{` is handled by its own
                            // arm below (whole-token + open-context gate).
                            '(' | ')' => {
                                w.finish_into(&mut d.term_ready);
                                w.note_hard_token();
                                d.term_ready = true;
                            }
                            // A lone `{` opens a brace group at command
                            // position, at the FUNCTION/COPROC-name fallback
                            // position, or under PST_ALLOWOPNBRC after
                            // `function` (parse.y:3444-3451 `{'.tokstr ==
                            // "{"' whole-token gate + parse.y:5940-5943);
                            // `{x`-glued or mid-word `{` stays word text.
                            '{' if !w.word_active()
                                && (d.term_ready || w.brace_open_ctx())
                                && crate::lexer::classification::brace_token_boundary_next(
                                    chars.get(i + 1).copied(),
                                ) =>
                            {
                                w.finish_into(&mut d.term_ready);
                                w.note_brace_open();
                                d.term_ready = true;
                            }
                            // A `}' that reached here did not close
                            // (term_ready was false and no name fallback):
                            // it is word text.
                            '}' => w.push('}', d.term_ready),
                            // Redirect operators are not in
                            // reserved_word_acceptable: the word after them
                            // is the redirect target.
                            '<' | '>' => {
                                w.finish_into(&mut d.term_ready);
                                w.note_hard_token();
                                d.term_ready = false;
                            }
                            // Quote/expansion openers are word material.
                            '\'' | '"' | '`' | '$' | '\\' => {
                                w.poison(d.term_ready);
                                d.term_ready = false;
                            }
                            _ => {
                                w.push(ch, d.term_ready);
                                d.term_ready = false;
                            }
                        }
                    } else {
                        match ch {
                            ';' | '&' | '|' | '\n' => d.term_ready = true,
                            c if !c.is_whitespace() => d.term_ready = false,
                            _ => {}
                        }
                    }
                }
            }
        } else {
            // Top-level `\` quotes the next character as literal word text
            // (parse.y read_token_word): an escaped `(` in `\<...` must not
            // open a paren delimiter. `\<newline>` is a continuation that
            // joins the word across lines.
            if ch == '\\' && i + 1 < chars.len() {
                if chars[i + 1] == '\n' {
                    state.line += 1;
                } else if chars[i + 1] != '=' {
                    state.cur_word.push(chars[i + 1]);
                }
                state.comment_start = false;
                i += 2;
                continue;
            }
            // K4: a top-level `\` at the buffer tail — the pair is
            // undecided; the oracle commits the plain-text fall-through.
            if ch == '\\' && i + 1 >= chars.len() && park.is_none() {
                park = Some(CloseCharResidualPark {
                    pos: i,
                    snapshot: state.clone(),
                });
            }
            // Top-level comment: a word-initial '#' consumes to EOL
            // (parse.y read_token -> parse_comment).
            if ch == '#' && state.comment_start {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
                continue;
            }
            state.comment_start = ch.is_whitespace()
                || matches!(ch, ';' | '&' | '|' | '(' | ')' | '{' | '}' | '<' | '>');
            match ch {
                // `(` is excluded: the push arm below gates on the state
                // BEFORE it — a mid-command `(` must not mark itself as
                // command position. `)` likewise: a stray `)` is a parse
                // error left to the parser, but after it a command follows.
                '\n' | ';' | '&' | '|' | ')' | '{' | '}' => {
                    state.at_command = true;
                    state.cur_word.clear();
                }
                '<' | '>' => {
                    // Redirect operator: a filename word follows, so `>(` is
                    // not command position.
                    state.cur_word.clear();
                    // rubash#564 (K5 park): a `<`/`>` at the buffer tail —
                    // the `(` introducer lookahead is undecided; the oracle
                    // commits the plain-operator fall-through. With `(`
                    // visible the pair is the process-substitution
                    // introducer (parse.y:3776-3796 + 5494-5524): push the
                    // body's `)` pair and consume the `(` — the same arm the
                    // one-shot oracle carries above.
                    if chars.get(i + 1).is_none() {
                        if park.is_none() {
                            park = Some(CloseCharResidualPark {
                                pos: i,
                                snapshot: state.clone(),
                            });
                        }
                    } else if chars.get(i + 1) == Some(&'(') {
                        state.stack.push(UnclosedDelim {
                            close: ')',
                            open_line: state.line,
                            escapes: true,
                            report_open: false,
                            funsub: false,
                            command: false,
                            term_ready: false,
                            case_depth_at_push: state.case_depth,
                            array_list: false,
                            pattern_paren: false,
                            // Not a P_ARITH body: parse_comsub P_COMMAND
                            // mode reads the body (parse.y:5515 -> :5523
                            // via the shellexp arm parse.y:5494), so a
                            // `${` inside nests as ordinary command text
                            // — the `arith` parameter-brace suppression
                            // (rubash#533) stays off. Mirror of the
                            // one-shot oracle's push above.
                            arith: false,
                        });
                        state.comment_start = true;
                        i += 1;
                    }
                }
                c if c.is_whitespace() => {
                    if !state.cur_word.is_empty() {
                        state.at_command = matches!(
                            state.cur_word.as_str(),
                            "if" | "then"
                                | "else"
                                | "elif"
                                | "while"
                                | "until"
                                | "do"
                                | "in"
                                | "!"
                                | "time"
                                | "coproc"
                                | "case"
                        );
                        state.cur_word.clear();
                    }
                }
                c if c.is_alphanumeric()
                    || c == '_'
                    || (c == '=' && !state.cur_word.is_empty()) =>
                {
                    state.cur_word.push(c)
                }
                // parse.y read_token's last_read_token==WORD rule: every other
                // word character makes the token a WORD, so a `(` right after
                // it is the function-definition `(' — never a subshell
                // continuation. `(` itself stays excluded (the push arm gates
                // on the state BEFORE it). Mirror of the one-shot scan's arm
                // (#551 C4).
                _ if ch != '(' => state.cur_word.push(ch),
                _ => {}
            }
        }
        let in_double = top.is_some_and(|d| d.close == '"');
        // rubash#1184 f6, layer 1 — mirror of the gate in
        // unclosed_input_close_char_posix above: while a backquote
        // holds the stack top, every push arm below is gated (the
        // scrutinee is shadowed with the inert `_` sentinel), because
        // GNU delimits the body atomically (parse.y:4039-4042,
        // 4159). The gate is a position-local, backward-looking
        // decision (it reads only the stack top), so it is orthogonal
        // to the K1–K4 park discipline: a `$` or `\` inside a pending
        // backquote body needs no park, since its dispatch cannot
        // depend on the following character while the gate holds, and
        // a resumed scan re-derives the same state byte for byte.
        // rubash#4132: advance the checkpointed backquote-body quote
        // flags (mirror of the one-shot scan's flag advance above).
        if top.is_some_and(|d| d.close == '`') {
            match ch {
                '\'' if !state.backquote_double => state.backquote_single = !state.backquote_single,
                '"' if !state.backquote_single => state.backquote_double = !state.backquote_double,
                _ => {}
            }
        }
        let ch = if top.is_some_and(|d| d.close == '`') {
            '\0'
        } else {
            ch
        };
        match ch {
            '\'' if !in_double => {
                // POSIX + Interp 221: `'` inside `"${...}"` is literal.
                if posix && squote_is_literal_in_posix_braced_dquote(&state.stack) {
                    state.comment_start = false;
                    i += 1;
                    continue;
                }
                // parse_matched_pair reports start_lineno for quotes.
                state.stack.push(UnclosedDelim {
                    close: '\'',
                    open_line: state.line,
                    escapes: false,
                    report_open: true,
                    funsub: false,
                    command: false,
                    term_ready: false,
                    case_depth_at_push: 0,
                    array_list: false,
                    pattern_paren: false,
                    arith: false,
                });
            }
            '"' => {
                state.stack.push(UnclosedDelim {
                    close: '"',
                    open_line: state.line,
                    escapes: true,
                    report_open: true,
                    funsub: false,
                    command: false,
                    term_ready: false,
                    case_depth_at_push: 0,
                    array_list: false,
                    pattern_paren: false,
                    arith: false,
                });
            }
            '`' => {
                // rubash#4132: a fresh backquote body starts unquoted.
                state.backquote_single = false;
                state.backquote_double = false;
                state.stack.push(UnclosedDelim {
                    close: '`',
                    open_line: state.line,
                    escapes: true,
                    report_open: true,
                    funsub: false,
                    command: false,
                    term_ready: false,
                    case_depth_at_push: 0,
                    array_list: false,
                    pattern_paren: false,
                    arith: false,
                });
            }
            '$' => {
                match chars.get(i + 1) {
                    // K3: a `$` at the buffer tail — the arm dispatch is
                    // undecided; the oracle commits the inert fall-through.
                    None if park.is_none() => {
                        park = Some(CloseCharResidualPark {
                            pos: i,
                            snapshot: state.clone(),
                        });
                    }
                    Some('{') => {
                        // parse.y:5506: `${' followed by a FUNSUB_CHAR is a
                        // function substitution parsed as commands; a
                        // parameter expansion takes parse_matched_pair
                        // (yyerror path: EOF line either way).
                        // FUNSUB_CHAR is parser.h:85 (`#else' arm): blank,
                        // newline or `|' only — NOT `(' (that spelling is
                        // the `#if 0' dead arm at parser.h:83), so `${(M)x}'
                        // is a parameter brace whose first unquoted `}'
                        // closes (P_FIRSTCLOSE).
                        let funsub = chars
                            .get(i + 2)
                            .is_some_and(|c| matches!(c, ' ' | '\t' | '\n' | '|'));
                        if !funsub && top.is_some_and(|d| d.arith) {
                            // P_ARITH body (parse.y parse_matched_pair): the
                            // brace pair is literal text here, so it neither
                            // opens a delimiter nor parks the scan
                            // (rubash#533).
                            i += 2;
                            continue;
                        }
                        //
                        // K1: `${` at the buffer tail — the FUNSUB_CHAR
                        // lookahead is undecided; the oracle commits
                        // funsub=false (parameter brace, report_open).
                        if chars.get(i + 2).is_none() && park.is_none() {
                            park = Some(CloseCharResidualPark {
                                pos: i,
                                snapshot: state.clone(),
                            });
                        }
                        let funsub = chars
                            .get(i + 2)
                            .is_some_and(|c| matches!(c, ' ' | '\t' | '\n' | '|'));
                        // parse.y:4126-4136 parse_matched_pair P_ARITH: inside
                        // `$(( ))` a non-funsub `${` is ordinary arithmetic
                        // text — no pair pushed, EOF names the arith `)'
                        // (#551 C3). Mirror of the one-shot scan's arm: skip
                        // ONLY the non-funsub in-arith push; a funsub
                        // recurses even there.
                        // The `arith` mark covers every P_ARITH body push:
                        // the `$((` inner pair, the `$[ ]` legacy form and
                        // the adjacent-`((` dparen inner paren (#551 C3 +
                        // rubash#533/540 family).
                        let in_arith_pair = top.is_some_and(|d| d.arith);
                        if !(in_arith_pair && !funsub) {
                            state.stack.push(UnclosedDelim {
                                close: '}',
                                open_line: state.line,
                                escapes: true,
                                // `${param` is a parse_matched_pair: EOF names
                                // the `${` line. The `${ ' funsub variant is a
                                // command context and reports the EOF line.
                                report_open: !funsub,
                                funsub,
                                command: false,
                                // The body opens at command position
                                // (parse.y:1115 funsub -> compound_list):
                                // `}' is recognizable from the first token,
                                // which is also what makes a leading
                                // reserved word (`[[`, `if`, `!`) classify.
                                term_ready: funsub,
                                case_depth_at_push: 0,
                                array_list: false,
                                pattern_paren: false,
                                arith: false,
                            });
                            if funsub {
                                state.funsub_words.push(
                                    crate::lexer::classification::FunsubWordTracker::default(),
                                );
                            }
                        }
                        if funsub {
                            state.comment_start = true;
                            // P380FIX (captain diff): mirror the one-shot
                            // scan — the funsub body's first word is at
                            // command position (parse.y:5506). rubash#380.
                            state.word_boundary = true;
                        }
                        i += 1;
                    }
                    Some('(') => {
                        // $( EOF takes the yyerror path: line_number at EOF.
                        // `$((` is a single arithmetic construct parsed by
                        // parse_matched_pair instead: EOF names the `$(`
                        // line even when only the inner `)` was closed.
                        //
                        // K2: `$(` at the buffer tail — the `$((` lookahead
                        // is undecided; the oracle commits the plain `$(`
                        // push (report_open=false, no inner-paren push).
                        if chars.get(i + 2).is_none() && park.is_none() {
                            park = Some(CloseCharResidualPark {
                                pos: i,
                                snapshot: state.clone(),
                            });
                        }
                        state.stack.push(UnclosedDelim {
                            close: ')',
                            open_line: state.line,
                            escapes: true,
                            report_open: chars.get(i + 2) == Some(&'('),
                            funsub: false,
                            command: false,
                            term_ready: false,
                            case_depth_at_push: state.case_depth,
                            array_list: false,
                            pattern_paren: false,
                            arith: false,
                        });
                        // A fresh substitution body starts at a token
                        // boundary: `$(#c` is a comment.
                        state.comment_start = true;
                        // P380FIX (captain diff): mirror the one-shot scan —
                        // the comsub body's first word is at command position
                        // (subst.c:7143 -> parse_and_execute), so the case
                        // word machine must see a word boundary here.
                        // rubash#380.
                        if chars.get(i + 2) != Some(&'(') {
                            state.word_boundary = true;
                        }
                        if chars.get(i + 2) == Some(&'(') {
                            // $(( ... )) arithmetic nests a second ')' and is
                            // parsed by parse_matched_pair: start_lineno.
                            // The body is P_ARITH text: a `$`-`{` inside is
                            // literal (rubash#533).
                            state.stack.push(UnclosedDelim {
                                close: ')',
                                open_line: state.line,
                                escapes: true,
                                report_open: true,
                                funsub: false,
                                command: false,
                                term_ready: false,
                                case_depth_at_push: state.case_depth,
                                array_list: false,
                                pattern_paren: false,
                                arith: true,
                            });
                            i += 1;
                        }
                        i += 1;
                    }
                    Some('[') => {
                        // `$[ ]` is the legacy arithmetic form: read_token_word
                        // reads it through parse_matched_pair (P_ARITH,
                        // start_lineno), and its body takes the same
                        // literal-`$`-`{` rule as `$(( ` (rubash#533). The
                        // push is decided as soon as the `[` is visible.
                        // Inside a dparen envelope (`$(( `/`(( ` — the
                        // adjacent inner paren pushed with arith+`)') the
                        // envelope's own parse_matched_pair(`(',`)') scan
                        // consumes the text before any inner `$[` scan could
                        // report (parse.y:4970 -> 3908-3915), so the `$[` is
                        // opaque arith text here and the group's `)' verdict
                        // stands (rubash#543 a1/a3, WSL GNU probes). The bare
                        // `echo $[1+2` hunt keeps its `]'.
                        if !top.is_some_and(|d| d.arith && d.close == ')') {
                            state.stack.push(UnclosedDelim {
                                close: ']',
                                open_line: state.line,
                                escapes: true,
                                report_open: true,
                                funsub: false,
                                command: false,
                                term_ready: false,
                                case_depth_at_push: state.case_depth,
                                array_list: false,
                                pattern_paren: false,
                                arith: true,
                            });
                        }
                        i += 1;
                    }
                    Some('$') => {
                        // rubash#4634: consume `$$` as a 2-char special
                        // parameter so the second `$` never pairs with `'...'`
                        // to open an escape-aware ANSI-C quote (`$$'a\'`).
                        i += 1;
                    }
                    Some('\'')
                        if top
                            .is_none_or(|d| d.close == '}' || d.close == ')' || d.close == '`') =>
                    {
                        // ANSI-C $'...': single-quote close, escapes live.
                        // parse.y:4062-4068 parse_matched_pair: inside a
                        // grouping construct ($(...), ${...}, subshell,
                        // backtick) a `$'` opens a nested P_ALLOWESC unit —
                        // its \' escapes stay inside and the enclosing
                        // construct's quote state never sees them
                        // (rubash#222/t0286: `${foo/$a/$''}` must not read
                        // as an unclosed `'`). Double quotes stay excluded:
                        // `"` is not in the guard set.
                        state.stack.push(UnclosedDelim {
                            close: '\'',
                            open_line: state.line,
                            escapes: true,
                            report_open: true,
                            funsub: false,
                            command: false,
                            term_ready: false,
                            case_depth_at_push: 0,
                            array_list: false,
                            pattern_paren: false,
                            arith: false,
                        });
                        i += 1;
                    }
                    _ => {}
                }
            }
            '(' if top.is_none()
                && super::super::parse_extended_glob()
                && matches!(
                    state.cur_word.chars().last(),
                    Some('@' | '*' | '+' | '?' | '!')
                )
                && !(state.cur_word == "!" && state.at_command) =>
            {
                // rubash#2680: mirror of the one-shot scan's extglob arm
                // in unclosed_input_close_char_posix — a word-final
                // PATTERN_CHAR's `(` under live extended_glob is a
                // parse_matched_pair group (parse.y:5466-5489); closed
                // it is word text, unclosed it is a pending `)` whose
                // opener line the driver suppresses whole
                // (parse.y:3901-3912).
                match super::super::skip::skip_extglob_group_chars(chars, i) {
                    Some(end) => {
                        state.line += chars[i..end].iter().filter(|c| **c == '\n').count();
                        i = end - 1;
                    }
                    None => {
                        state.stack.push(UnclosedDelim {
                            close: ')',
                            open_line: state.line,
                            escapes: true,
                            report_open: true,
                            funsub: false,
                            command: false,
                            term_ready: false,
                            case_depth_at_push: state.case_depth,
                            array_list: false,
                            pattern_paren: false,
                            arith: false,
                        });
                    }
                }
            }
            '(' if top.is_none() => {
                // Command-position `(` opens a subshell; `name=(` in an
                // assignment word opens an array list (`declare -a ddd=(aaa`
                // continues on the next line). A `(` elsewhere is a parse
                // error for the parser, not a pending delimiter.
                // The pending word is an assignment only when it ends in
                // `=` (`name=`, `name+=`); any other command-position word
                // (`!`, a bare command name) opens a subshell grouping, not
                // an array list. The old `!is_subshell` reading classified
                // `!(` (extglob/negation) as an array list, so the EOF
                // status split read a false-positive `array_list` bit
                // (rubash#3903: issue3229 case-position extglob flipped
                // 2 -> 1).
                let is_assignment = state.cur_word.len() > 1 && state.cur_word.ends_with('=');
                if state.at_command || is_assignment {
                    let is_subshell = !is_assignment;
                    let is_array_list = is_assignment;
                    state.stack.push(UnclosedDelim {
                        close: ')',
                        open_line: state.line,
                        escapes: true,
                        // Array lists take parse_matched_pair's start_lineno
                        // report (`ddd=(aaa` EOF names the `(` line); a
                        // command-position subshell reports the EOF line.
                        report_open: !is_subshell,
                        funsub: false,
                        // GNU yyerror "from `(' command" applies only to a
                        // command-position subshell; `name=(...` is an
                        // array-list matched pair ("matching `)'"). The
                        // `at_command` flag is only refreshed at word
                        // boundaries, so a pending `name=` word means this
                        // `(` is array text, not a subshell.
                        command: is_subshell,
                        term_ready: false,
                        case_depth_at_push: state.case_depth,
                        array_list: is_array_list,
                        pattern_paren: false,
                        arith: false,
                    });
                }
                state.comment_start = true;
                state.at_command = true;
                state.cur_word.clear();
            }
            '(' if top.is_some_and(|d| d.close == ')' || (d.close == '}' && d.funsub)) => {
                // Subshell nested inside `$(...)`/`( ... )`/`${ ...; }`:
                // the body is command context where `(` is legal. An
                // immediately adjacent `(` (`((x`) is the arithmetic
                // construct's inner paren — a matched pair, not a command.
                //
                // A word-attached `<(`/`>(` opens parse_comsub for its body:
                // EOF inside it takes the yyerror route — "matching `)'" at
                // the EOF line. Mirror of the one-shot scan's arm (#551 C6).
                let procsub = i > 0 && matches!(chars[i - 1], '<' | '>');
                // rubash#2404: mirror of the one-shot scan's arith-group
                // rule — a bare `(` inside a P_ARITH body is a grouping
                // paren of the same arithmetic matched pair
                // (parse.y:3877 parse_matched_pair counts it; the pair's
                // start_lineno, parse.y:3908-3915, is the report line),
                // never a command subshell.
                let arith_group = !procsub && top.is_some_and(|d| d.arith);
                // rubash#3905: mirror of the one-shot scan's compassign
                // rule — a `name=(` in command position inside the body
                // is a compound assignment (parse.y:5653), pushed as an
                // array_list frame like the top-level arm's.
                let compassign = !arith_group
                    && !procsub
                    && !top.is_some_and(|d| d.array_list)
                    && !(state.case_depth > 0 && state.case_pattern_region)
                    && nested_compassign_opener(chars, i);
                state.stack.push(UnclosedDelim {
                    close: ')',
                    open_line: if arith_group {
                        top.map_or(state.line, |d| d.open_line)
                    } else {
                        state.line
                    },
                    escapes: true,
                    // `((x` arithmetic takes parse_matched_pair's
                    // start_lineno report like `$((` does; a real nested
                    // subshell reports the EOF line (yyerror).
                    report_open: compassign
                        || arith_group
                        || (!procsub && i > 0 && chars[i - 1] == '('),
                    funsub: false,
                    command: !compassign
                        && !arith_group
                        && !procsub
                        && !(i > 0 && chars[i - 1] == '('),
                    term_ready: false,
                    case_depth_at_push: state.case_depth,
                    array_list: compassign,
                    pattern_paren: state.case_depth > 0 && state.case_pattern_region,
                    arith: arith_group || (!procsub && i > 0 && chars[i - 1] == '('),
                });
                state.comment_start = true;
            }
            '{' if top.is_some_and(|d| {
                d.close == '}'
                    && d.funsub
                    && d.term_ready
                    && crate::lexer::classification::brace_token_boundary_next(
                        chars.get(i + 1).copied(),
                    )
            }) =>
            {
                // `{ cmd; }' group inside a function substitution: `}' only
                // closes after a command terminator, same rule. A command
                // follows the opening brace, so the group opens at command
                // position like the funsub body itself. The term_ready +
                // whole-token gates mirror the tracker arm above: `{x`
                // glued text and mid-word `{` are word characters, never
                // group openers (parse.y:3444-3451).
                state.stack.push(UnclosedDelim {
                    close: '}',
                    open_line: state.line,
                    escapes: true,
                    report_open: false,
                    funsub: true,
                    command: true,
                    term_ready: true,
                    case_depth_at_push: 0,
                    array_list: false,
                    pattern_paren: false,
                    arith: false,
                });
                state
                    .funsub_words
                    .push(crate::lexer::classification::FunsubWordTracker::default());
            }
            _ => {}
        }
        i += 1;
    }
    park
}

/// Mirror of skip.rs `is_pure_identifier` (verbatim; private there).
fn skip_word_is_pure_identifier(word: &str) -> bool {
    !word.is_empty()
        && word
            .chars()
            .all(|ch| ch == '_' || ch.is_ascii_alphanumeric())
}

/// Mirror of skip.rs `is_command_position_boundary` (verbatim; private
/// there).
fn skip_word_is_command_position_boundary(word: &str) -> bool {
    matches!(
        word,
        "if" | "then"
            | "elif"
            | "else"
            | "fi"
            | "while"
            | "until"
            | "do"
            | "done"
            | "esac"
            | "!"
            | "time"
            | "coproc"
            | "{"
            | "}"
    )
}

// wide flat parameter list mirrors the upstream bash call shape
#[allow(clippy::too_many_arguments)]
pub(super) fn update_command_substitution_case_depth(
    chars: &[char],
    index: usize,
    ch: char,
    word: &mut String,
    case_depth: &mut usize,
    word_boundary: &mut bool,
    current_word_boundary: &mut bool,
    case_pattern_region: &mut bool,
) {
    let mut undecided = false;
    update_command_substitution_case_depth_ex(
        chars,
        index,
        ch,
        word,
        case_depth,
        word_boundary,
        current_word_boundary,
        &mut undecided,
        case_pattern_region,
    );
}

/// rubash#292 plan B variant: additionally reports (through `undecided`)
/// whether the `esac` case-pattern lookahead consulted text past the end
/// of `chars` without concluding. The decision itself is still committed
/// exactly as the full-buffer scan commits it; only the caller's
/// checkpoint cares about the flag.
/// perf19: the STAGED case machine (skip.rs's
/// `update_command_substitution_case_depth`, GNU special_case_tokens
/// parse.y:3369-3386 + the parse.y:3433-3441 empty-case `esac`), over a
/// chars slice like the unstaged wrapper above. The close-char scan uses
/// THIS variant: its subshell/`$(`/backquote contexts see bare command
/// text where `case SUBJECT in esac` appears with plain-whitespace word
/// boundaries — the unstaged machine loses the reserved-word boundary
/// after the subject word and never counts the empty case's `esac`
/// (perf19: `( case x in esac )` held the subshell open to EOF).
// wide flat parameter list mirrors the upstream bash call shape
#[allow(clippy::too_many_arguments)]
pub(super) fn update_command_substitution_case_depth_staged_chars(
    chars: &[char],
    index: usize,
    ch: char,
    word: &mut String,
    case_depth: &mut usize,
    word_boundary: &mut bool,
    current_word_boundary: &mut bool,
    case_in_stage: &mut u8,
    case_pattern_region: &mut bool,
) {
    if ch == '_' || ch.is_ascii_alphanumeric() {
        if word.is_empty() {
            *current_word_boundary = *word_boundary;
        }
        word.push(ch);
        return;
    }

    if word.is_empty() {
        if *case_depth > 0 {
            if ch == ')' && *case_pattern_region {
                // parse.y:3787-3788: `)` closes the pattern list; the
                // clause body begins and reserved words live again.
                *case_pattern_region = false;
            } else if ch == ';'
                && chars
                    .get(index + 1)
                    .is_some_and(|next| *next == ';' || *next == '&')
            {
                // parse.y:3710/3759: `;;`, `;&`, `;;&` end the clause body —
                // the next pattern list begins.
                *case_pattern_region = true;
            }
            if *case_pattern_region && *case_in_stage == 3 && matches!(ch, '(' | '|') {
                // A `(` pattern-list opener or `|` separator ends the
                // directly-after-`in` window in which a bare `esac` closes
                // an empty case (parse.y:3433-3441 needs last_read_token ==
                // IN), so `(esac)` stays pattern text.
                *case_in_stage = 4;
            }
        }
        if command_substitution_separator_allows_reserved_word(ch) {
            *word_boundary = true;
        } else if !ch.is_whitespace() {
            *word_boundary = false;
        }
        return;
    }

    let completing_after_case = *case_in_stage == 1;
    if completing_after_case {
        *case_in_stage = 2;
    }

    // parse.y:3177: inside PST_CASEPAT only ESAC may still be the keyword.
    let in_pattern_region = *case_pattern_region;
    let reserved_word_allows_next = match word.as_str() {
        "case" if *current_word_boundary && !in_pattern_region => {
            *case_depth += 1;
            *case_in_stage = 1;
            *case_pattern_region = false;
            false
        }
        "in" if *case_in_stage == 2 => {
            // GNU special_case_tokens rule 6: `in' after the case subject
            // is the IN token even off a reserved-word boundary.
            *case_in_stage = 3;
            // parse.y:3379/3396: the IN of a case arms the pattern region.
            *case_pattern_region = true;
            true
        }
        "esac" if *case_in_stage == 3 => {
            // GNU parse.y:3433-3441: `esac' directly after IN is ESAC —
            // the empty case `case WORD in esac' — unconditionally.
            *case_depth = case_depth.saturating_sub(1);
            *case_in_stage = 0;
            *case_pattern_region = false;
            true
        }
        "esac" if *current_word_boundary => {
            // P380FIX (captain diff): parse.y:3177-3186
            // CHECK_FOR_RESERVED_WORD — `esac' stays WORD data ONLY when
            // the previous token is `|' (Posix rule 4) or the pattern-list
            // `(' (phantom rule 4), both meaningful inside PST_CASEPAT;
            // every other boundary `esac' — after `;;', at a clause-body
            // start, after `in' — is the ESAC keyword. The previous
            // token is witnessed by scanning back over whitespace from
            // the word start (the old `)`-then-evidence FORWARD lookahead
            // misjudged `;; esac)` and `x) esac)` whenever a construct
            // OUTSIDE the case supplied the evidence, rubash#380).
            let word_start = index.saturating_sub(word.chars().count());
            let mut back = word_start;
            while back > 0 && chars[back - 1].is_whitespace() {
                back -= 1;
            }
            if back > 0 && matches!(chars[back - 1], '|' | '(') {
                // `esac` heads a pattern list (esac|pat) / sits in pattern
                // position ((esac)): pattern text, not the keyword.
                *case_in_stage = 0;
                false
            } else {
                *case_depth = case_depth.saturating_sub(1);
                *case_in_stage = 0;
                *case_pattern_region = false;
                true
            }
        }
        "for" | "select" | "while" | "until" | "then" | "do" | "else" | "elif" | "in" | "fi"
        | "done"
            if *current_word_boundary && !in_pattern_region =>
        {
            *case_in_stage = 0;
            true
        }
        _ => {
            if !completing_after_case && *case_in_stage != 2 {
                *case_in_stage = 0;
            }
            false
        }
    };
    if *case_depth > 0 {
        if ch == ')' && *case_pattern_region {
            *case_pattern_region = false;
        } else if ch == ';'
            && chars
                .get(index + 1)
                .is_some_and(|next| *next == ';' || *next == '&')
        {
            *case_pattern_region = true;
        }
    }
    word.clear();
    *word_boundary =
        reserved_word_allows_next || command_substitution_separator_allows_reserved_word(ch);
}

// wide flat parameter list mirrors the upstream bash call shape
#[allow(clippy::too_many_arguments)]
pub(super) fn update_command_substitution_case_depth_ex(
    chars: &[char],
    index: usize,
    ch: char,
    word: &mut String,
    case_depth: &mut usize,
    word_boundary: &mut bool,
    current_word_boundary: &mut bool,
    _undecided: &mut bool,
    case_pattern_region: &mut bool,
) {
    if ch == '_' || ch.is_ascii_alphanumeric() {
        if word.is_empty() {
            *current_word_boundary = *word_boundary;
        }
        word.push(ch);
        return;
    }

    if word.is_empty() {
        if *case_depth > 0 {
            if ch == ')' && *case_pattern_region {
                // parse.y:3787-3788: `)` closes the pattern list.
                *case_pattern_region = false;
            } else if ch == ';'
                && chars
                    .get(index + 1)
                    .is_some_and(|next| *next == ';' || *next == '&')
            {
                // parse.y:3710/3759: `;;`, `;&`, `;;&` start the next
                // pattern list.
                *case_pattern_region = true;
            }
        }
        if command_substitution_separator_allows_reserved_word(ch) {
            *word_boundary = true;
        } else if !ch.is_whitespace() {
            *word_boundary = false;
        }
        return;
    }

    let in_pattern_region = *case_pattern_region;
    let reserved_word_allows_next = match word.as_str() {
        "case" if *current_word_boundary && !in_pattern_region => {
            *case_depth += 1;
            *case_pattern_region = false;
            false
        }
        "esac" if *current_word_boundary => {
            // P380FIX (captain diff): parse.y:3177-3186 — `esac' is
            // pattern text ONLY after a `|' or pattern-list `(' token
            // (backward previous-token test, whitespace-skipped); every
            // other boundary `esac' is the ESAC keyword. rubash#380.
            let word_start = index.saturating_sub(word.chars().count());
            let mut back = word_start;
            while back > 0 && chars[back - 1].is_whitespace() {
                back -= 1;
            }
            if back > 0 && matches!(chars[back - 1], '|' | '(') {
                false
            } else {
                *case_depth = case_depth.saturating_sub(1);
                *case_pattern_region = false;
                true
            }
        }
        "for" | "select" | "while" | "until" | "then" | "do" | "else" | "elif" | "in" | "fi"
        | "done"
            if *current_word_boundary && !in_pattern_region =>
        {
            true
        }
        _ => false,
    };
    if *case_depth > 0 {
        if ch == ')' && *case_pattern_region {
            *case_pattern_region = false;
        } else if ch == ';'
            && chars
                .get(index + 1)
                .is_some_and(|next| *next == ';' || *next == '&')
        {
            *case_pattern_region = true;
        }
    }
    word.clear();
    *word_boundary =
        reserved_word_allows_next || command_substitution_separator_allows_reserved_word(ch);
}

pub(super) fn command_substitution_separator_allows_reserved_word(ch: char) -> bool {
    matches!(ch, ';' | '&' | '|' | '(' | ')' | '\n')
}
