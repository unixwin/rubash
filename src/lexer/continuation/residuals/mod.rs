mod compound;
mod comsub;

pub(in crate::lexer) use compound::compound_line_boundary_state;
#[cfg(test)]
pub(super) use compound::has_unclosed_compound_assignment;
pub(crate) use compound::{compound_residuals_advance, CompoundResidualState};
use compound::{skip_backtick_unit, skip_parenthesized_unit_ex};
pub(crate) use comsub::{
    comsub_residuals_advance, has_unclosed_command_substitution,
    unclosed_command_substitution_depth, ComsubResidualState,
};
pub(super) use comsub::{
    skip_arith_substitution_corrected_chars, skip_backtick_corrected_chars,
    skip_parenthesized_unit_corrected_ex,
};

use super::super::heredoc_scan::{
    skip_heredoc_in_chars_decided, skip_heredoc_in_chars_with_closure, skip_heredoc_top_level,
};
use super::super::skip::dollar_word_group_len;
use super::close_char_residuals::{
    command_substitution_separator_allows_reserved_word, update_command_substitution_case_depth,
    update_command_substitution_case_depth_ex,
};

/// Every scan local of the unclosed-quote checker above, checkpointable
/// across physical lines (rubash#292 plan-B shape, perf8 lane).
///
/// GNU anchor: parse.y:3557 read_token — a streaming reader whose quote
/// state (parse.y:5305 read_token_word) advances character by character and
/// never re-scans consumed text. The full-buffer loop above is this port's
/// substitute for that streaming model; its locals are a left-to-right DFA
/// over the same bytes, so in isolation they are resumable: carrying them
/// across a physical-line boundary reproduces the full-buffer scan bit for
/// bit. The one thing that is NOT position-local is the set of atomic
/// forward skips (`${` span scan, `$(...)`/backtick unit skips): their
/// outcome is a function of text up to the END of the current buffer, so a
/// skip that failed on a shorter prefix may succeed on a longer one.
/// [`quotes_residuals_advance`] reports those positions as a
/// [`QuotesResidualPark`] so the caller re-derives the decision instead of
/// committing the shorter prefix's answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct QuotesResidualState {
    pub(crate) single: bool,
    pub(crate) double: bool,
    pub(crate) ansi_single: bool,
    pub(crate) escaped: bool,
    pub(crate) comment_start: bool,
    pub(crate) in_comment: bool,
}

impl Default for QuotesResidualState {
    fn default() -> Self {
        // The original scan's initial locals: only comment_start starts set.
        Self {
            single: false,
            double: false,
            ansi_single: false,
            escaped: false,
            comment_start: true,
            in_comment: false,
        }
    }
}

impl QuotesResidualState {
    /// The join gate's question: does any quote flag still keep the logical
    /// line open?
    pub(crate) fn is_open(&self) -> bool {
        self.single || self.double || self.ansi_single
    }
}

/// A re-derivation point returned by [`quotes_residuals_advance`]: the
/// scan's trajectory from `pos` onward depends on a forward decision the
/// current buffer leaves undecided (a `${` span, `$(` unit or backtick unit
/// whose atomic skip failed, or a unit that closed through an `esac)`
/// lookahead that ran off the end), so a longer buffer may take a different
/// branch there. Resuming at `pos` with `snapshot` re-runs that decision
/// with the longer buffer's text — exactly what the full scan of the longer
/// buffer does (same soundness rules as [`ComsubResidualPark`], rubash#292).
pub(crate) struct QuotesResidualPark {
    /// Char index (absolute, into the buffer passed to the advance fn)
    /// where the undecided decision starts.
    pub(crate) pos: usize,
    /// Scan state at `pos`, before the undecided arm mutated anything.
    pub(crate) snapshot: QuotesResidualState,
}

/// Advance the unclosed-quote scan over `chars[from..]` starting from
/// `state` (restored from a previous checkpoint or `Default`), leaving
/// `state` as the scan's end state, and return the FIRST undecided
/// position, if any.
///
/// Equivalence contract (same discipline as `comsub_residuals_advance`):
/// scanning a buffer fully (`from == 0`, `Default`) reproduces the old
/// whole-buffer loop byte for byte (the arms below are its arms,
/// unchanged); resuming at a park re-derives every buffer-length-dependent
/// decision, so the end state after each prefix equals the full scan of
/// that prefix. Arms that only read position-local state (quote toggles,
/// `$'`, comments, escapes) need no park: the machine is memoryless given
/// position + state, and the '\n' separators the join loop inserts
/// guarantee no two-character lookahead (`$(`, `${`, `$'`) straddles a
/// resume boundary except after a backslash-continuation pop — which
/// invalidates the checkpoint instead (see the feeder).
pub(crate) fn quotes_residuals_advance(
    chars: &[char],
    from: usize,
    state: &mut QuotesResidualState,
) -> Option<QuotesResidualPark> {
    let mut index = from.min(chars.len());
    let mut park: Option<QuotesResidualPark> = None;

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

        // GNU parse.y:5546-5558 read_token_word → parse_matched_pair
        // (parse.y:3877) with P_ALLOWESC: inside `$'...'` a `\` escapes the
        // next byte (parse.y:3992 sets LEX_PASSNEXT, so `\'` never closes)
        // and the closing `'` is the ONLY other special character — the
        // nesting arms (parse.y:4052 shellquote → backtick/`$(`/quote
        // recursion) run only when `open != close`, so a backtick or `$(` in
        // an ANSI-C body is string data. Without this arm the backtick-skip
        // below fired mid-`$'...'` and consumed through the span's closing
        // quote into a following comment's backtick, leaving a dangling
        // ansi_single that held the line open to EOF (rubash#215:
        // `w=$'a\'b`c' # bug `>` reported "unexpected end of file").
        // Same arm shape as compound_residuals_advance below and
        // comsub_residuals_advance further down.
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

        if ch == '\\' && (!state.single || state.ansi_single) {
            state.escaped = true;
            state.comment_start = false;
            index += 1;
            continue;
        }

        // Skip a parameter expansion `${...}` as a self-contained unit so that
        // quotes inside its word/operator body do not affect outer state.
        // Inside double quotes the unit must still be skipped: the quote
        // toggles below are dolbrace-style (`'` only when !double, `"` only
        // when !single), so body quotes of `"${IFS+"'"x ~ x'}"` would
        // otherwise leak a dangling double-quote state and report the line
        // as unclosed (posixexp2 case 28). The span scan is mode-dependent —
        // POSIX honors the Interp 221 big hammer (`'` literal, first `}`
        // closes), non-POSIX honors quotes — so try POSIX first and fall back
        // to the non-POSIX scan; if neither closes, the line is unclosed.
        //
        // rubash#281 (captain-applied perf3 proposal): zero-copy body
        // view via the rubash#185 chars API — the String copy
        // re-collected the ENTIRE remaining input per `${` (nvm.sh: 1644
        // occurrences -> O(n^2); prescan 4540ms -> 27ms). The slice
        // INCLUDES the `${` opener: scan_braced_parameter_body_chars
        // requires it at position 0 — slicing from index+2 would report
        // every span unclosed.
        //
        // perf8 park (rubash#292 discipline): a span that did not close on
        // THIS buffer is not decided — a longer buffer may close it and
        // jump past body quotes that the committed fall-through below let
        // toggle the outer state. A successful close IS decided (the span
        // scanner is a forward scan that stops at its own `}`; it never
        // reads past the close it found, so a longer buffer takes the same
        // trajectory).
        if ch == '$' && !state.single && chars.get(index + 1) == Some(&'{') {
            let body = &chars[index..];
            if !state.double {
                let context = crate::lexer::dolbrace::BraceContext {
                    outer_double_quote: false,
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
                // Unterminated/odd expansion: fall through and let the caller
                // treat the input as having unclosed syntax — but park first
                // so a longer buffer re-derives the span decision.
                if park.is_none() {
                    park = Some(QuotesResidualPark {
                        pos: index,
                        snapshot: state.clone(),
                    });
                }
            } else {
                let mut closed = false;
                for posix_mode in [true, false] {
                    let context = crate::lexer::dolbrace::BraceContext {
                        outer_double_quote: true,
                        posix: posix_mode,
                        replacement_context: false,
                        initial_state: crate::lexer::dolbrace::DolbraceState::Param,
                    };
                    if let Some(scan) =
                        crate::lexer::dolbrace::scan_braced_parameter_body_chars(body, context)
                    {
                        index += 2 + scan.end;
                        state.comment_start = false;
                        closed = true;
                        break;
                    }
                }
                if closed {
                    continue;
                }
                // Neither scan closes the span: park (the trailing quote
                // toggles leave the state as-is and the caller reports
                // unclosed input, matching the lexer's own fallback swallow)
                // — a longer buffer may still close the span.
                if park.is_none() {
                    park = Some(QuotesResidualPark {
                        pos: index,
                        snapshot: state.clone(),
                    });
                }
            }
        }

        // Skip a command substitution `$(...)` (and `$((...))` arithmetic) as a
        // self-contained unit.
        // A balanced command substitution owns its nested quote state, even
        // when the substitution itself appears inside an outer double quote.
        //
        // perf8 parks (rubash#292 discipline): (P1) the atomic skip failed on
        // THIS buffer — the committed fall-through consumes `$` and `(` as
        // ordinary text, but a longer buffer may close the unit atomically
        // and jump its whole body (whose quote bytes then never toggle the
        // outer state); (P2) the unit closed through an `esac)` case-pattern
        // lookahead that ran off the buffer end undecided — future text can
        // flip the internal case depth and move (or undo) the closure point.
        // Every other internal decision of the skip is prefix-monotone.
        if ch == '$' && !state.single && chars.get(index + 1) == Some(&'(') {
            if let Some((end, unit_decided)) = skip_parenthesized_unit_ex(chars, index + 1) {
                if !unit_decided && park.is_none() {
                    park = Some(QuotesResidualPark {
                        pos: index,
                        snapshot: state.clone(),
                    });
                }
                index = end;
                state.comment_start = false;
                continue;
            }
            if park.is_none() {
                park = Some(QuotesResidualPark {
                    pos: index,
                    snapshot: state.clone(),
                });
            }
        }

        // Skip a backtick command substitution as a self-contained unit.
        // perf8 park: an unclosed backtick unit is not decided — the
        // committed fall-through lets the body's `"`/`'` bytes toggle the
        // outer quote state, but a longer buffer closes the unit and jumps
        // its body wholesale.
        // rubash#3435: a backquote group is active inside double quotes
        // too (GNU parse.y:3877 parse_matched_pair's dquote branch
        // recurses into backquotes; the `$(` arm above already skips its
        // unit inside double quotes). With the `!double` gate an
        // unbalanced `"` inside `` `...` `` toggled the outer state and
        // the whole input was misread as an unclosed quote.
        if ch == '`' && !state.single {
            if let Some(end) = skip_backtick_unit(chars, index) {
                index = end;
                state.comment_start = false;
                continue;
            }
            if park.is_none() {
                park = Some(QuotesResidualPark {
                    pos: index,
                    snapshot: state.clone(),
                });
            }
        }

        // perf19: TOP-LEVEL heredoc — the body is raw text. GNU
        // make_cmd.c:512 `make_here_document` (driven by parse.y:3120
        // gather_here_documents) reads the body through
        // `read_secondary_line` with NO quoting state; the lexer
        // (parse.y:5305 read_token_word) never processes a body character
        // and the reader continues past the terminator line
        // (parse.y:3557 read_token). A quote scan that toggles `'`/`"`
        // inside the body mis-derives the rest of the group (perf19: an
        // apostrophe in configure's `<<_ACEOF` C commentary held
        // `single` open across 19578 lines). Park while the terminator
        // has not arrived (perf17 prefix-stable rule); empty delimiter
        // keeps the fall-through.
        if !state.single
            && !state.double
            && !state.ansi_single
            && ch == '<'
            && chars.get(index + 1) == Some(&'<')
            && chars.get(index + 2) != Some(&'<')
        {
            if let Some((next, terminator_found)) = skip_heredoc_top_level(chars, index) {
                if !terminator_found && park.is_none() {
                    park = Some(QuotesResidualPark {
                        pos: index,
                        snapshot: state.clone(),
                    });
                }
                state.comment_start = true;
                index = next;
                continue;
            }
        }
        // `<<<` here-string (parse.y:3690-3706): one three-character
        // operator — consume it atomically so its second `<` is never
        // re-read as a `<<` heredoc opener.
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

        match ch {
            '\'' if state.ansi_single => {
                state.ansi_single = false;
                state.comment_start = false;
            }
            '\'' if !state.double && !state.ansi_single => {
                state.single = !state.single;
                state.comment_start = false;
            }
            '"' if !state.single && !state.ansi_single => {
                state.double = !state.double;
                state.comment_start = false;
            }
            _ => {
                if !state.single && !state.double && !state.ansi_single {
                    state.comment_start = false;
                }
            }
        }
        index += 1;
    }

    park
}
