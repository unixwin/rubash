//! Balanced command-substitution residual DFA state and advancement.

use super::*;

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
