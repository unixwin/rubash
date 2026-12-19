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

const DECLARATION_COMMAND_WORDS: [&str; 5] = ["declare", "typeset", "local", "export", "readonly"];

fn is_identifier_head(ch: char) -> bool {
    ch.is_ascii_alphabetic() || ch == '_'
}

fn is_identifier_char(ch: char) -> bool {
    ch.is_ascii_alphanumeric() || ch == '_'
}

fn valid_identifier(value: &str) -> bool {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) if is_identifier_head(first) => {}
        _ => return false,
    }
    chars.all(is_identifier_char)
}

/// `name=` / `name+=` / `name[subscript]=...` prefix (anything may follow `=`).
fn assignment_prefix_word(word: &str) -> bool {
    let Some(eq) = word.find('=') else {
        return false;
    };
    let head = &word[..eq];
    let head = head.strip_suffix('+').unwrap_or(head);
    let Some(open) = head.find('[') else {
        return valid_identifier(head);
    };
    head.ends_with(']') && valid_identifier(&head[..open])
}

/// True when the logical line ends inside an unclosed compound array
/// assignment: a `name=(` / `name+=(` word whose parentheses are still open
/// at end of line. GNU parse.y keeps reading physical lines until the
/// matching `)` closes the compound assignment word, so the line-oriented
/// collector must not finalize the logical line there (ISSUE #78: a
/// multi-line `plugins=(...)` rc assignment used to execute its elements as
/// commands).
///
/// GNU only continues for an assignment word in command position, in the
/// assignment-prefix region of a command (`x=1 a=(...`), or as an operand of
/// a declaration builtin (`declare -a b=(...`). Any other adjacent `name=(`
/// (`echo a=(b`) is an immediate syntax error in GNU, so it must NOT swallow
/// the following lines: the collector finalizes the logical line and the
/// parser reports the error.
#[cfg(test)]
pub(super) fn has_unclosed_compound_assignment(input: &str) -> bool {
    // rubash#292 plan-B shape (perf8): this is the full-buffer oracle; the
    // join gate (GroupScanFeeder::advance_compound_scan) drives
    // compound_residuals_advance incrementally over the same bytes.
    let chars = input.chars().collect::<Vec<_>>();
    let mut state = CompoundResidualState::default();
    let _ = compound_residuals_advance(&chars, 0, &mut state);
    state.is_open()
}

/// rubash#2309: the compound scan's state at a logical-line boundary —
/// `state` replayed through the newline that ends the line, exactly the
/// state the full-buffer scan reaches between the two lines. Every
/// other residual machine's state genuinely restarts per logical line
/// (an open quote/substitution holds its own line open, so a commit
/// implies it closed), but the case region (parse.y:3379/3396
/// PST_CASEPAT) spans logical lines without holding any gate open: the
/// feeder commits `case WORD in` as its own logical line, and the arm
/// line that follows must still be scanned inside the region or the
/// pattern `)` poisons the arm body's first word. The feeder's
/// checkpoint driver carries this boundary state into the next logical
/// line's checkpoint instead of resetting to `Default` whenever a case
/// is open; with no case open the replayed state equals the reset for
/// every field the next line can observe (a pending word is flushed by
/// the newline either way it is carried).
pub(in crate::lexer) fn compound_line_boundary_state(
    state: &CompoundResidualState,
) -> CompoundResidualState {
    let mut boundary = state.clone();
    let _ = compound_residuals_advance(&['\n'], 0, &mut boundary);
    boundary
}

/// Every scan local of the unclosed-compound-assignment checker,
/// checkpointable across physical lines (rubash#292 plan-B shape, perf8
/// lane).
///
/// GNU anchor: parse.y:3557 read_token streams tokens (the `name=(`
/// compound-assignment word keeps the reader open until its matching `)`,
/// parse.y read_token_word assignment handling / gather the array list);
/// this checker's char-machine is a left-to-right DFA over the same bytes,
/// so its locals are resumable in isolation. The non-position-local
/// decisions are the atomic forward skips (`${` span, `$(...)`/backtick
/// units) plus the two EARLY TERMINALS (`return false` on an unbalanced
/// `$(`/backtick unit): both overrode any accumulated `compound_depth`,
/// which [`CompoundResidualState::forced_closed`] records so the parked
/// answer stays exact.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CompoundResidualState {
    pub(crate) compound_depth: usize,
    pub(crate) single: bool,
    pub(crate) double: bool,
    pub(crate) ansi_single: bool,
    pub(crate) escaped: bool,
    pub(crate) in_comment: bool,
    pub(crate) comment_start: bool,
    pub(crate) word: String,
    pub(crate) word_pure: bool,
    pub(crate) seen_command_word: bool,
    pub(crate) declaration_context: bool,
    /// rubash#2309: case-region tracking (GNU's PST_CASEPAT model,
    /// parse.y:3379/3396 sets it at the case `in`, parse.y:3438 clears
    /// it at `esac`). `case_depth` counts open `case` commands;
    /// `case_stage` is the preamble progression (0 = none, 1 = saw
    /// `case`, 2 = subject completed, 3 = saw `in`); while
    /// `case_pattern_region` holds, the scan is between `in` (or an arm
    /// terminator) and the pattern list's closing `)`: pattern words
    /// are data (no assignment is acceptable there, parse.y:3163-3164)
    /// and the `)` ends the list instead of closing a command.
    pub(crate) case_depth: usize,
    pub(crate) case_stage: u8,
    pub(crate) case_pattern_region: bool,
    /// Pattern-internal parenthesis depth (extglob groups) while
    /// `case_pattern_region` holds: a `)` at depth > 0 is group text,
    /// one at depth 0 ends the pattern list.
    pub(crate) case_pattern_depth: usize,
    /// Whether the current pattern list has consumed any pattern
    /// content yet (a word segment, a group, or the list's own leading
    /// paren). Only a `(` read before any pattern content is the list's
    /// leading paren (parse.y:1227-1234: `'(' pattern ')'`); a `(` after
    /// content — including at the very start of a pattern that begins
    /// with an extglob operator word like `@` — nests
    /// `case_pattern_depth` instead, so `@(foo|bar))` keeps its first
    /// `)` as group text and its second as the list close.
    pub(crate) case_pattern_has_content: bool,
    /// Whether the next completed word starts where a reserved word is
    /// live (the staged case machine's `word_boundary`: set by
    /// separators and by keywords that admit a following keyword,
    /// cleared by plain-word completion and by expansion units).
    pub(crate) case_word_boundary: bool,
    /// An unbalanced `$(`/backtick unit forced the original loop's early
    /// `return false` — the terminal answer is false regardless of the
    /// accumulated `compound_depth` at that point.
    pub(crate) forced_closed: bool,
}

impl Default for CompoundResidualState {
    fn default() -> Self {
        // The original scan's initial locals: comment_start and word_pure
        // start set; everything else is empty/false.
        Self {
            compound_depth: 0,
            single: false,
            double: false,
            ansi_single: false,
            escaped: false,
            in_comment: false,
            comment_start: true,
            word: String::new(),
            word_pure: true,
            seen_command_word: false,
            declaration_context: false,
            case_depth: 0,
            case_stage: 0,
            case_pattern_region: false,
            case_pattern_depth: 0,
            case_pattern_has_content: false,
            case_word_boundary: true,
            forced_closed: false,
        }
    }
}

impl CompoundResidualState {
    /// The join gate's question: is a `name=(` compound assignment still
    /// open? `forced_closed` encodes the original scan's early `return
    /// false` (an unbalanced `$(`/backtick unit reports "no compound
    /// assignment" even at compound_depth > 0).
    pub(crate) fn is_open(&self) -> bool {
        !self.forced_closed && self.compound_depth > 0
    }
}

/// A re-derivation point returned by [`compound_residuals_advance`] (same
/// soundness rules as [`QuotesResidualPark`] / [`ComsubResidualPark`],
/// rubash#292).
pub(crate) struct CompoundResidualPark {
    /// Char index (absolute, into the buffer passed to the advance fn)
    /// where the undecided decision starts.
    pub(crate) pos: usize,
    /// Scan state at `pos`, before the undecided arm mutated anything.
    pub(crate) snapshot: CompoundResidualState,
}

/// Advance the compound-assignment scan over `chars[from..]` starting from
/// `state`, leaving `state` as the scan's end state, and return the FIRST
/// undecided position, if any. See [`quotes_residuals_advance`] for the
/// equivalence contract; the compound machine's parks are:
/// - a `${` span whose body scan did not close on this buffer (the
///   committed path steps past `${` and scans the body as ordinary text,
///   whose `(`/`)`/quote bytes a longer buffer would jump wholesale);
/// - a `$(` unit whose atomic skip failed (the original loop's early
///   `return false` — `forced_closed` — is committed for THIS prefix, and
///   the park re-derives the skip on the next line);
/// - a unit that closed through an off-the-end `esac)` lookahead;
/// - an unclosed backtick unit (early `return false`, same treatment).
///   niubash#1152: a word made only of quoted/escaped spans (`"$X"`,
///   `'x'`, `\x`, `$'x'`) never reaches `state.word` — the quote and
///   backslash arms only flip flags — but it is still one completed word
///   token (GNU read_token returns one word per token), and the case
///   tracker must hear about it exactly as it hears about a buffered
///   word: the tracker's impure branch fills the case subject slot and
///   ends the directly-after-`in` window. Without this, a purely-quoted
///   case subject never registers, `in` fills the subject slot itself,
///   the pattern region never arms, and the first arm body's multi-line
///   `name=(` misses `opens_compound` — the feeder then cuts the group
///   mid-array and the parser meets an orphaned `)`. Because the buffer
///   is empty, no bare keyword can be read out of the word, so quoted
///   `esac`/`case`/`in` text stays data, never a keyword. Returns the
///   tracker's esac verdict, always false for an unbuffered word.
fn case_region_after_unbuffered_word(
    state: &mut CompoundResidualState,
    end_ch: char,
    chars: &[char],
    end_index: usize,
) -> bool {
    if state.case_pattern_region {
        // A word segment inside the pattern list is pattern content,
        // mirroring the non-empty branch of case_region_after_word.
        state.case_pattern_has_content = true;
    }
    case_region_after_word(state, end_ch, chars, end_index)
}

pub(crate) fn compound_residuals_advance(
    chars: &[char],
    from: usize,
    state: &mut CompoundResidualState,
) -> Option<CompoundResidualPark> {
    let mut index = from.min(chars.len());
    let mut park: Option<CompoundResidualPark> = None;

    while index < chars.len() {
        let ch = chars[index];

        if state.in_comment {
            if ch == '\n' {
                state.in_comment = false;
                state.comment_start = true;
                if state.compound_depth == 0 {
                    state.seen_command_word = false;
                    state.declaration_context = false;
                    state.case_word_boundary = true;
                }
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
            if state.compound_depth == 0 {
                if !state.word.is_empty() {
                    case_region_after_word(state, ch, chars, index);
                    let mut seen_command_word = state.seen_command_word;
                    let mut declaration_context = state.declaration_context;
                    classify_top_level_word(
                        &state.word,
                        &mut seen_command_word,
                        &mut declaration_context,
                    );
                    state.seen_command_word = seen_command_word;
                    state.declaration_context = declaration_context;
                    state.word.clear();
                } else if !state.word_pure {
                    // niubash#1152: the completed word was made only of
                    // quoted/escaped spans — register it with the case
                    // tracker like a buffered word.
                    case_region_after_unbuffered_word(state, ch, chars, index);
                }
                // rubash#2309: a separator completes the current word
                // even when nothing reached the buffer — a word made
                // only of quoted/expansion spans (`"ab"`, `$(x)`) leaves
                // the buffer empty but `word_pure` false, and that
                // impurity belongs to the completed word, never to the
                // next one (GNU read_token returns one word per token;
                // the next word starts bare). Reset it here or the next
                // word's `name=(` gate misreads it as expansion text
                // (`echo "a b"; G=(` never opened).
                state.word_pure = true;
                state.seen_command_word = false;
                state.declaration_context = false;
                state.case_word_boundary = true;
            }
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
            if state.compound_depth == 0 {
                if !state.word.is_empty() {
                    case_region_after_word(state, ch, chars, index);
                    let mut seen_command_word = state.seen_command_word;
                    let mut declaration_context = state.declaration_context;
                    classify_top_level_word(
                        &state.word,
                        &mut seen_command_word,
                        &mut declaration_context,
                    );
                    state.seen_command_word = seen_command_word;
                    state.declaration_context = declaration_context;
                    state.word.clear();
                } else if !state.word_pure {
                    // niubash#1152: see the '\n' arm.
                    case_region_after_unbuffered_word(state, ch, chars, index);
                }
                // See the '\n' arm: a quoted/expansion-only word leaves
                // the buffer empty; its impurity must not leak into
                // the next word.
                state.word_pure = true;
            }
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
            state.word_pure = false;
            index += 1;
            continue;
        }

        if ch == '\\' && !state.single {
            state.escaped = true;
            state.comment_start = false;
            state.word_pure = false;
            index += 1;
            continue;
        }

        if ch == '$' && !state.single && chars.get(index + 1) == Some(&'$') {
            index += 2;
            continue;
        }
        if ch == '$' && !state.single && chars.get(index + 1) == Some(&'\'') {
            state.ansi_single = true;
            state.comment_start = false;
            state.word_pure = false;
            index += 2;
            continue;
        }

        // A `${...}` parameter expansion is opaque to parenthesis balancing.
        // perf8 park (rubash#292 discipline): a span that did not close on
        // THIS buffer is not decided — the committed path below steps past
        // `${` and scans the body as ordinary text (its `(`/`)` bytes
        // balancing parens, its quotes toggling), but a longer buffer closes
        // the span and jumps its whole body.
        if ch == '$' && !state.single && !state.double && chars.get(index + 1) == Some(&'{') {
            // rubash#281 (captain-applied perf3 proposal): zero-copy view;
            // slice includes the `${` opener per the chars API contract.
            let body = &chars[index..];
            let context = crate::lexer::dolbrace::BraceContext {
                outer_double_quote: false,
                posix: false,
                replacement_context: false,
                initial_state: crate::lexer::dolbrace::DolbraceState::Param,
            };
            if let Some(scan) =
                crate::lexer::dolbrace::scan_braced_parameter_body_chars(body, context)
            {
                if state.compound_depth == 0 {
                    // A completed expansion unit is a word token: it can
                    // be the case subject, and a following word is no
                    // longer at a reserved-word boundary.
                    if state.case_stage == 1 {
                        state.case_stage = 2;
                    }
                    state.case_word_boundary = false;
                }
                index += 2 + scan.end;
            } else {
                if park.is_none() {
                    park = Some(CompoundResidualPark {
                        pos: index,
                        snapshot: state.clone(),
                    });
                }
                index += 2;
            }
            state.comment_start = false;
            state.word_pure = false;
            continue;
        }

        // A `$(...)` / `$((...))` command substitution is opaque to
        // parenthesis balancing; an unbalanced one is reported by
        // has_unclosed_command_substitution instead — the original loop
        // returned false IMMEDIATELY there (`forced_closed`), and the park
        // re-derives the skip so a longer buffer that closes the unit
        // resumes the scan instead.
        if ch == '$' && !state.single && chars.get(index + 1) == Some(&'(') {
            if let Some((end, unit_decided)) = skip_parenthesized_unit_ex(chars, index + 1) {
                if !unit_decided && park.is_none() {
                    park = Some(CompoundResidualPark {
                        pos: index,
                        snapshot: state.clone(),
                    });
                }
                if state.compound_depth == 0 {
                    // A completed expansion unit is a word token: it can
                    // be the case subject, and a following word is no
                    // longer at a reserved-word boundary.
                    if state.case_stage == 1 {
                        state.case_stage = 2;
                    }
                    state.case_word_boundary = false;
                }
                index = end;
                state.comment_start = false;
                state.word_pure = false;
                continue;
            }
            if park.is_none() {
                park = Some(CompoundResidualPark {
                    pos: index,
                    snapshot: state.clone(),
                });
            }
            state.forced_closed = true;
            return park;
        }

        if ch == '`' && !state.single && !state.double {
            if let Some(end) = skip_backtick_unit(chars, index) {
                if state.compound_depth == 0 {
                    // A completed expansion unit is a word token: it can
                    // be the case subject, and a following word is no
                    // longer at a reserved-word boundary.
                    if state.case_stage == 1 {
                        state.case_stage = 2;
                    }
                    state.case_word_boundary = false;
                }
                index = end;
                state.comment_start = false;
                state.word_pure = false;
                continue;
            }
            if park.is_none() {
                park = Some(CompoundResidualPark {
                    pos: index,
                    snapshot: state.clone(),
                });
            }
            state.forced_closed = true;
            return park;
        }

        if ch == '\'' && !state.double {
            state.single = !state.single;
            state.comment_start = false;
            state.word_pure = false;
            index += 1;
            continue;
        }

        if ch == '"' && !state.single {
            state.double = !state.double;
            state.comment_start = false;
            state.word_pure = false;
            index += 1;
            continue;
        }

        if state.single || state.double {
            index += 1;
            continue;
        }

        if ch == '(' && state.compound_depth == 0 {
            // rubash#2309: inside a case pattern list a `(` is pattern
            // text — the pattern list's own leading paren or an extglob
            // group (parse.y:1227-1234 pattern_list: `'(' pattern ')'`).
            // It opens no assignment (no assignment word is acceptable
            // under PST_CASEPAT, parse.y:3163-3164) and no subshell list
            // context; it only nests the pattern's parenthesis depth,
            // whose matching `)` the `)` arm treats as group text until
            // the depth returns to 0.
            if state.case_pattern_region {
                if !state.word.is_empty() {
                    case_region_after_word(state, ch, chars, index);
                    let mut seen_command_word = state.seen_command_word;
                    let mut declaration_context = state.declaration_context;
                    classify_top_level_word(
                        &state.word,
                        &mut seen_command_word,
                        &mut declaration_context,
                    );
                    state.seen_command_word = seen_command_word;
                    state.declaration_context = declaration_context;
                    state.word.clear();
                    state.word_pure = true;
                } else if !state.word_pure {
                    // niubash#1152: a quoted pattern segment before an
                    // extglob `(` is pattern content too.
                    case_region_after_unbuffered_word(state, ch, chars, index);
                    state.word_pure = true;
                }
                // Only a `(` before any pattern content is the pattern
                // list's own leading paren (parse.y:1227-1234); its `)`
                // at group depth 0 closes the list. A `(` after content
                // — an extglob group, including one that starts the
                // pattern (`@(foo|bar))`) — nests the group depth, and
                // its `)` stays group text.
                if state.case_pattern_depth > 0 || state.case_pattern_has_content {
                    state.case_pattern_depth += 1;
                }
                state.case_pattern_has_content = true;
                state.comment_start = true;
                index += 1;
                continue;
            }
            let opens_compound = state.word_pure
                && state
                    .word
                    .strip_suffix('=')
                    .map(|head| {
                        let head = head.strip_suffix('+').unwrap_or(head);
                        valid_identifier(head)
                    })
                    .unwrap_or(false)
                && (!state.seen_command_word || state.declaration_context);
            if opens_compound {
                state.compound_depth = 1;
                state.word.clear();
                state.word_pure = true;
                // A `#` may start a comment right after the opening paren.
                state.comment_start = true;
                index += 1;
                continue;
            }
            // A subshell/grouping paren is not itself an assignment opener
            // (GNU reports `echo a=(b` immediately instead of continuing —
            // the `opens_compound` check above already failed on the
            // argument-position state), but the paren OPENS a list context:
            // the word after `(` is at command position again, where an
            // assignment word is acceptable (parse.y:3157-3164
            // command_token_position / assignment_acceptable over the
            // previous token; the subshell grammar reads a compound_list).
            // rubash#2274: leaving `seen_command_word` set here made
            // `( A=(\n...` read as closed, exactly like the `f() { A=(`
            // shape whose `{` the classifier now resets.
            if !state.word.is_empty() {
                case_region_after_word(state, ch, chars, index);
                let mut seen_command_word = state.seen_command_word;
                let mut declaration_context = state.declaration_context;
                classify_top_level_word(
                    &state.word,
                    &mut seen_command_word,
                    &mut declaration_context,
                );
                state.seen_command_word = seen_command_word;
                state.declaration_context = declaration_context;
                state.word.clear();
                state.word_pure = true;
            } else if !state.word_pure {
                // niubash#1152: see the pattern-region branch above.
                case_region_after_unbuffered_word(state, ch, chars, index);
                state.word_pure = true;
            }
            if state.case_pattern_region {
                // rubash#2309: the flushed word was the case `in`
                // (`case WORD in(`): this paren is the pattern list's
                // leading paren, not a subshell — the pattern region
                // owns the position model until the list's `)`, which
                // arrives at group depth 0 like every list close.
                state.case_pattern_has_content = true;
                state.comment_start = true;
                index += 1;
                continue;
            }
            state.seen_command_word = false;
            state.declaration_context = false;
            state.case_word_boundary = true;
            state.comment_start = true;
            index += 1;
            continue;
        }

        if ch == '(' && state.compound_depth > 0 {
            state.compound_depth += 1;
            state.comment_start = true;
            index += 1;
            continue;
        }

        if ch == ')' {
            if state.compound_depth > 0 {
                state.compound_depth -= 1;
                state.word.clear();
                state.word_pure = true;
            } else if state.case_pattern_region {
                // rubash#2309: in a case pattern list, the `)` that
                // returns the pattern depth to 0 ends the list and the
                // arm body begins — a compound_list at command position
                // (parse.y:1227 pattern_list: `pattern ')' compound_list`,
                // parse.y:1232 for the `'(' pattern ')'` form). The word
                // before it is pattern text, unless it is `esac`, which
                // closes the whole case instead (case_region_after_word
                // decides). Leaving `seen_command_word` set here — the
                // generic path below — made the body's first
                // `name=(` read as an argument-position paren, so a
                // multi-line array assignment opening an arm body never
                // opened at all.
                let esac_closed = if !state.word.is_empty() {
                    let esac_closed = case_region_after_word(state, ch, chars, index);
                    let mut seen_command_word = state.seen_command_word;
                    let mut declaration_context = state.declaration_context;
                    classify_top_level_word(
                        &state.word,
                        &mut seen_command_word,
                        &mut declaration_context,
                    );
                    state.seen_command_word = seen_command_word;
                    state.declaration_context = declaration_context;
                    state.word.clear();
                    state.word_pure = true;
                    esac_closed
                } else if !state.word_pure {
                    // niubash#1152: a quoted pattern segment (`"esac"`)
                    // is pattern data, never the keyword — the tracker
                    // call only advances the stage bookkeeping and
                    // always returns false for an unbuffered word.
                    let esac_closed = case_region_after_unbuffered_word(state, ch, chars, index);
                    state.word_pure = true;
                    esac_closed
                } else {
                    false
                };
                if esac_closed {
                    state.seen_command_word = true;
                } else if state.case_pattern_depth > 0 {
                    // An extglob group's close: group text — the
                    // pattern list goes on.
                    state.case_pattern_depth -= 1;
                    state.comment_start = true;
                    state.case_word_boundary = true;
                    index += 1;
                    continue;
                } else {
                    // The pattern list's close (its leading paren's
                    // match, or the bare-pattern form): the arm body
                    // begins at command position.
                    state.case_pattern_region = false;
                    state.case_pattern_has_content = false;
                    state.seen_command_word = false;
                    state.declaration_context = false;
                }
                state.case_word_boundary = true;
            } else {
                if !state.word.is_empty() {
                    case_region_after_word(state, ch, chars, index);
                    let mut seen_command_word = state.seen_command_word;
                    let mut declaration_context = state.declaration_context;
                    classify_top_level_word(
                        &state.word,
                        &mut seen_command_word,
                        &mut declaration_context,
                    );
                    state.seen_command_word = seen_command_word;
                    state.declaration_context = declaration_context;
                    state.word.clear();
                    state.word_pure = true;
                } else if !state.word_pure {
                    // niubash#1152: see the pattern-region branch above.
                    case_region_after_unbuffered_word(state, ch, chars, index);
                    state.word_pure = true;
                }
                state.seen_command_word = true;
                state.case_word_boundary = true;
            }
            state.comment_start = true;
            index += 1;
            continue;
        }

        if ch == ';' || ch == '|' || ch == '&' {
            if state.compound_depth == 0 {
                let word_was_empty = state.word.is_empty();
                if !word_was_empty {
                    case_region_after_word(state, ch, chars, index);
                    let mut seen_command_word = state.seen_command_word;
                    let mut declaration_context = state.declaration_context;
                    classify_top_level_word(
                        &state.word,
                        &mut seen_command_word,
                        &mut declaration_context,
                    );
                    state.seen_command_word = seen_command_word;
                    state.declaration_context = declaration_context;
                    state.word.clear();
                } else if !state.word_pure {
                    // niubash#1152: the separator completes a
                    // quoted/escaped-only word (`case "$X";` shapes and
                    // pattern alternation `"a"|...` alike).
                    case_region_after_unbuffered_word(state, ch, chars, index);
                }
                // A separator ends the simple command whether or not a
                // word was pending at it: when whitespace already flushed
                // the word (`true && A=(...`), the reset must still land,
                // or the next word never re-enters the assignment-prefix
                // region (parse.y:3157-3164 command_token_position;
                // rubash#2274). The purity reset lands unconditionally
                // for the same reason (rubash#2309): a quoted-only word
                // (`echo "a b"; A=(...`) leaves an empty buffer, and its
                // impurity is the completed word's, not the next one's.
                state.word_pure = true;
                state.seen_command_word = false;
                state.declaration_context = false;
                if word_was_empty {
                    state.case_word_boundary = true;
                }
                // rubash#2309: `;;`, `;&` and `;;&` end a case arm body
                // (parse.y:1237-1247 case_clause_sequence: SEMI_SEMI /
                // SEMI_AND / SEMI_SEMI_AND) — the next pattern list
                // begins, so the pattern region re-arms. The terminator
                // is a single token: only an immediately adjacent second
                // `;` (or the `&` of `;&`) counts, never one across a
                // newline or whitespace.
                if ch == ';'
                    && state.case_depth > 0
                    && chars
                        .get(index + 1)
                        .is_some_and(|next| *next == ';' || *next == '&')
                {
                    state.case_pattern_region = true;
                    state.case_pattern_depth = 0;
                    state.case_pattern_has_content = false;
                }
            }
            state.comment_start = true;
            index += 1;
            continue;
        }

        state.word.push(ch);
        state.comment_start = false;
        index += 1;
    }

    park
}

/// Reserved words that introduce a command list (or a single command):
/// the word AFTER one of them is at command position, where an
/// assignment word is acceptable again (parse.y:3157-3164
/// command_token_position / assignment_acceptable; the grammar reads a
/// compound_list after `{`/`then`/`do`/`else`, a condition list after
/// `if`/`elif`/`while`/`until`, and a pipeline after `!`/`time`).
/// rubash#2274: without this arm the classifier marked every such word
/// as a plain command word, so a same-line `name=(` after the opener
/// (`f() { A=(`, `then A=(`, `do A=(`) never re-entered the
/// assignment-prefix region and the compound scan read the still-open
/// array list as closed.
const COMMAND_LIST_OPENER_WORDS: [&str; 10] = [
    "{", "then", "do", "else", "if", "elif", "while", "until", "!", "time",
];

/// The non-whitespace character before a word that ends at
/// `end_index` (the word's own bytes are the `word.len()` chars right
/// before it; only called for pure words, whose bytes are contiguous).
/// Mirrors the staged case machine's backward previous-token evidence
/// (parse.y:3177-3186: in a pattern list, `esac` is word data only when
/// the previous token is `|` or the pattern-list `(`).
fn case_prev_non_ws_char(chars: &[char], end_index: usize, word: &str) -> Option<char> {
    let start = end_index.saturating_sub(word.chars().count());
    let mut back = start;
    while back > 0 && chars[back - 1].is_whitespace() {
        back -= 1;
    }
    if back > 0 {
        Some(chars[back - 1])
    } else {
        None
    }
}

/// rubash#2309: feed one completed top-level word (flushed at
/// `end_index` by the delimiter `end_ch`) to the case-region tracker.
/// The region model is GNU's (parse.y case_command, pattern_list and
/// case_clause_sequence, :1037/:1227/:1237): `case` opens a region
/// preamble, the subject word completes it, `in` arms the pattern
/// region (PST_CASEPAT, parse.y:3379/3396), the pattern list's `)`
/// leaves it (the `)` arm owns that transition), an arm terminator
/// (`;;`/`;&`/`;;&`, fed by the `;` arm) re-arms it, and `esac` closes
/// the innermost case (parse.y:3438). Inside the region a word is
/// pattern data: no keyword but `esac` is live there
/// (parse.y:3177 CHECK_FOR_RESERVED_WORD), and `esac` itself stays
/// data when the previous token is `|` or the pattern-list `(` —
/// while directly after `in` it is the ESAC token unconditionally
/// (the empty case, parse.y:3433-3441). Words inside a pattern's
/// extglob depth are group text throughout.
///
/// Returns true when the word was `esac` closing a case (the `)` arm
/// must not then treat its `)` as a pattern-list close).
fn case_region_after_word(
    state: &mut CompoundResidualState,
    end_ch: char,
    chars: &[char],
    end_index: usize,
) -> bool {
    let word = state.word.as_str();
    let boundary = state.case_word_boundary;
    let mut esac_closed = false;
    let mut allows_next = false;
    if state.case_pattern_region && !word.is_empty() {
        // A word segment inside the pattern list is pattern content:
        // a `(` after it nests an extglob group, never the list's own
        // leading paren.
        state.case_pattern_has_content = true;
    }
    if state.word_pure && state.case_pattern_depth == 0 {
        if word == "esac" && state.case_stage == 3 {
            // parse.y:3433-3441: `esac` directly after IN is ESAC —
            // the empty case `case WORD in esac` — unconditionally.
            state.case_depth = state.case_depth.saturating_sub(1);
            state.case_stage = 0;
            state.case_pattern_region = false;
            state.case_pattern_has_content = false;
            esac_closed = true;
            allows_next = true;
        } else if word == "esac"
            && state.case_depth > 0
            && boundary
            && !matches!(
                case_prev_non_ws_char(chars, end_index, word),
                Some('|' | '(')
            )
        {
            // parse.y:3177-3186: every other boundary `esac` is the
            // keyword (after a terminator, at an arm-body start, ...).
            state.case_depth = state.case_depth.saturating_sub(1);
            state.case_stage = 0;
            state.case_pattern_region = false;
            state.case_pattern_has_content = false;
            esac_closed = true;
            allows_next = true;
        } else if word == "case" && state.case_stage == 0 && !state.case_pattern_region && boundary
        {
            state.case_depth += 1;
            state.case_stage = 1;
            // GNU returns `false` for the CASE token here: the subject
            // word that follows is not at a reserved-word boundary.
        } else if word == "in" && state.case_stage == 2 {
            // parse.y:3379/3396: the IN of a case arms PST_CASEPAT.
            // Rule 6 of special_case_tokens: `in` after the subject is
            // the IN token even off a reserved-word boundary.
            state.case_stage = 3;
            state.case_pattern_region = true;
            state.case_pattern_depth = 0;
            state.case_pattern_has_content = false;
            allows_next = true;
        } else {
            // An ordinary word: it completes the subject slot when the
            // preamble is waiting for one, and it ends the
            // directly-after-`in` window once a pattern word has begun.
            if state.case_stage == 1 {
                state.case_stage = 2;
            } else if state.case_stage == 3 {
                state.case_stage = 0;
            }
            // A list-opener keyword read at a boundary admits a
            // following keyword (the staged machine's
            // reserved_word_allows_next); as an argument it does not.
            allows_next = boundary && COMMAND_LIST_OPENER_WORDS.contains(&word);
        }
    } else {
        // A word with expansions/quoting, or a pattern segment inside
        // an extglob group: never a bare keyword, but it still fills
        // the subject slot / ends the after-`in` window.
        if state.case_stage == 1 {
            state.case_stage = 2;
        } else if state.case_stage == 3 {
            state.case_stage = 0;
        }
    }
    state.case_word_boundary = allows_next || matches!(end_ch, ';' | '|' | '&' | '(' | ')' | '\n');
    esac_closed
}

fn classify_top_level_word(
    word: &str,
    seen_command_word: &mut bool,
    declaration_context: &mut bool,
) {
    if COMMAND_LIST_OPENER_WORDS.contains(&word) {
        *seen_command_word = false;
        *declaration_context = false;
        return;
    }
    if !*seen_command_word && DECLARATION_COMMAND_WORDS.contains(&word) {
        *declaration_context = true;
        return;
    }
    if assignment_prefix_word(word) {
        // Assignment words keep the command inside its prefix region.
        return;
    }
    if *declaration_context && (word.starts_with('-') || word.starts_with('+')) {
        // Declaration builtin flags (`declare -a`).
        return;
    }
    *seen_command_word = true;
}

/// rubash#292 plan B balanced `(` ... `)` skipper: the `Some`
/// payload additionally reports whether the closure decision is *decided*
/// by the current buffer. The unit's internal `esac)` case-pattern
/// lookahead (`case_pattern_starts_with_esac_chars_ex`) scans PAST the
/// unit's closing `)` looking for `;;` / `esac` / `)` evidence; when that
/// scan runs off the end of the buffer undecided, future text can flip the
/// internal case depth and move (or undo) this closure point, so the
/// caller must park at the `$(` instead of trusting the jump. Every other
/// internal decision is prefix-monotone (a forward scan that already
/// closed keeps its closure point on longer buffers).
fn skip_parenthesized_unit_ex(chars: &[char], open: usize) -> Option<(usize, bool)> {
    let mut depth = 0usize;
    let mut index = open;
    let mut single = false;
    let mut double = false;
    // A case pattern list owns its closing `)` (parse.y `case_item`), so the
    // pattern `)` must not balance the command-substitution parenthesis. Track
    // case depth the same way `has_unclosed_command_substitution` does; without
    // it `$(case a in a) echo x\nesac)` looks balanced at the pattern `)` and
    // the logical line is finalized before `esac)`.
    let mut case_depth = 0usize;
    let mut word = String::new();
    let mut word_boundary = true;
    let mut current_word_boundary = true;
    let mut parameter_depth = 0usize;
    // rubash#380: pattern-list region bit (parse.y:29 PST_CASEPAT).
    let mut case_pattern_region = false;
    // GNU read_token (parse.y:3630-3643): `#` introduces a comment only at
    // a token boundary — after whitespace, a separator (`;&|()<>`), or at
    // the start. `word.is_empty()` alone is wrong: `$`, quotes and other
    // non-alphanumeric word characters never reach `word`, so `$(echo $#)`
    // and `$(echo 'a'#b)` would misread `#` as a comment.
    let mut token_boundary = true;
    let mut undecided = false;
    while index < chars.len() {
        let ch = chars[index];
        if single {
            if ch == '\'' {
                single = false;
            }
            index += 1;
            continue;
        }
        if double {
            // GNU skip_double_quoted (parse.y): inside double quotes a
            // backslash escapes the following character, so `\"` does not
            // close the quote and neither member of the pair can balance a
            // parenthesis. Consume both characters; a backslash before a
            // non-special char is harmless to skip since neither byte is
            // significant to this balancer.
            if ch == '\\' {
                index += 2;
                continue;
            }
            if ch == '"' {
                double = false;
            }
            index += 1;
            continue;
        }
        // A `<<<` here-string is ONE redirection operator (GNU read_token
        // builds the operator word from consecutive `<`s before dispatching
        // it, parse.y redirection handling), so the second `<` must not pair
        // with the third into a `<<` heredoc header — without this arm,
        // `$(grep -- x <<< "$v")` misreads `<<` mid-operator, the delimiter
        // scan swallows to end-of-input, and the atomic unit skip fails
        // every time (the outer machine's own `<<<` arms below consume the
        // three characters plainly). token_boundary mirrors the `<<` arm:
        // the operand after the operator begins a fresh token.
        if !single
            && !double
            && ch == '<'
            && chars.get(index + 1) == Some(&'<')
            && chars.get(index + 2) == Some(&'<')
        {
            token_boundary = true;
            index += 3;
            continue;
        }
        // Skip a here-document body so its ) and quote bytes stay opaque to
        // parenthesis balancing, mirroring how GNU make_here_document reads
        // the body from the input stream (parse.y gather_here_documents)
        // instead of feeding it back to the token scanner. Matches the heredoc
        // skip already present in has_unclosed_command_substitution below.
        if !single
            && !double
            && ch == '<'
            && chars.get(index + 1) == Some(&'<')
            && chars.get(index + 2) != Some(&'<')
        {
            let (next, closes) = skip_heredoc_in_chars_with_closure(chars, index);
            if closes.is_some() {
                return Some((next, !undecided));
            }
            index = next;
            // A heredoc terminator ends on its own line, so the next
            // character begins a fresh token.
            token_boundary = true;
            continue;
        }
        // `parameter_depth` keeps `${#x}` out of the comment rule.
        if ch == '#' && token_boundary && parameter_depth == 0 {
            while index + 1 < chars.len() && chars[index + 1] != '\n' {
                index += 1;
            }
            word.clear();
            word_boundary = true;
            current_word_boundary = true;
            token_boundary = true;
            index += 1;
            continue;
        }
        if ch == '$' && chars.get(index + 1) == Some(&'{') {
            parameter_depth += 1;
            token_boundary = false;
            index += 2;
            continue;
        }
        if ch == '}' && parameter_depth > 0 {
            parameter_depth -= 1;
            token_boundary = false;
            index += 1;
            continue;
        }
        // Quoted text is a literal word and cannot begin a reserved word.
        if !single && !double {
            update_command_substitution_case_depth_ex(
                chars,
                index,
                ch,
                &mut word,
                &mut case_depth,
                &mut word_boundary,
                &mut current_word_boundary,
                &mut undecided,
                &mut case_pattern_region,
            );
            // GNU read_token_word (parse.y:5377-5397): outside quotes a
            // backslash quotes the next character — it can never act as
            // a paren delimiter, so `$(echo \)` does not close the
            // substitution (comsub-posix.tests:42). The quoted character is
            // word text (a placeholder, since `c\ase` is not `case`), so a
            // following `#` stays mid-word (`\;#` in comsub1.sub); a quoted
            // newline is a line continuation, not word content.
            if ch == '\\' {
                if chars.get(index + 1).is_some_and(|next| *next != '\n') {
                    word.push('\u{1}');
                }
                token_boundary = false;
                index += 2;
                continue;
            }
        }
        match ch {
            // ANSI-C `$'...'` (parse.y:5476-5480 → parse_matched_pair
            // P_ALLOWESC): `\'` inside is an escaped quote, not the close —
            // a plain `'` toggle truncates `$(...$'a\')b'...)` at `')`.
            '$' if chars.get(index + 1) == Some(&'$') => {
                index += 2;
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'\'') => {
                index += 2;
                while index < chars.len() {
                    if chars[index] == '\\' {
                        index += 2;
                        continue;
                    }
                    if chars[index] == '\'' {
                        index += 1;
                        break;
                    }
                    index += 1;
                }
                token_boundary = false;
                continue;
            }
            '\'' => single = true,
            '"' => double = true,
            '(' if case_depth == 0 => depth += 1,
            ')' if case_depth == 0 => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some((index + 1, !undecided));
                }
            }
            _ => {}
        }
        token_boundary =
            ch.is_whitespace() || matches!(ch, ';' | '&' | '|' | '(' | ')' | '<' | '>');
        index += 1;
    }
    None
}

/// Skip a backtick command substitution starting at `open` (the index of the
/// opening backtick), returning the index just past the closing backtick.
/// Returns `None` if unbalanced.
fn skip_backtick_unit(chars: &[char], open: usize) -> Option<usize> {
    let mut index = open + 1;
    while index < chars.len() {
        if chars[index] == '\\' {
            index += 2;
            continue;
        }
        if chars[index] == '`' {
            return Some(index + 1);
        }
        index += 1;
    }
    None
}

/// Residual unclosed `$(` depth after scanning `input` — how many top-level
/// `)` tokens a multi-line substitution still needs. Used by the parser's
/// stray-`)` guard: a `)` token is a legitimate closer while this is > 0.
pub(crate) fn unclosed_command_substitution_depth(input: &str) -> usize {
    comsub_residuals(input).0
}

pub(crate) fn has_unclosed_command_substitution(input: &str) -> bool {
    let (depth, backtick, ansi_single, parameter_depth) = comsub_residuals(input);
    depth > 0 || backtick || ansi_single || parameter_depth > 0
}

fn comsub_residuals(input: &str) -> (usize, bool, bool, usize) {
    let chars = input.chars().collect::<Vec<_>>();
    let mut state = ComsubResidualState::default();
    let _ = comsub_residuals_advance(&chars, 0, &mut state);
    (
        state.depth,
        state.backtick,
        state.ansi_single,
        state.parameter_depth,
    )
}

/// Every scan local of the command-substitution residual checker below,
/// checkpointable across physical lines (rubash#292 plan B).
///
/// GNU reads a script once, token by token (`parse.y:3557 read_token`): the
/// reader state advances per token and never re-scans consumed text. This
/// checker's char-machine is a left-to-right DFA over exactly the same
/// bytes, so its locals are, in isolation, resumable: carrying them across
/// a physical-line boundary reproduces the full-buffer scan bit for bit.
/// The one thing that is NOT position-local is the set of atomic forward
/// skips (`skip_parenthesized_unit`, `skip_arithmetic_substitution`, the
/// heredoc skip, the `esac)` case-pattern lookahead): their outcome is a
/// function of text up to the END of the current buffer, so a decision
/// that failed (or ran off the end undecided) on a shorter prefix may
/// succeed on a longer one. [`comsub_residuals_advance`] reports those
/// positions as a [`ComsubResidualPark`] so the caller re-derives the
/// decision instead of committing the shorter prefix's answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ComsubResidualState {
    pub(crate) depth: usize,
    pub(crate) backtick: bool,
    pub(crate) single: bool,
    pub(crate) double: bool,
    pub(crate) ansi_single: bool,
    pub(crate) escaped: bool,
    pub(crate) comment_start: bool,
    pub(crate) in_comment: bool,
    pub(crate) case_depth: usize,
    pub(crate) parameter_depth: usize,
    pub(crate) parameter_single: bool,
    pub(crate) word: String,
    pub(crate) word_boundary: bool,
    pub(crate) current_word_boundary: bool,
    /// rubash#380: pattern-list region bit (parse.y:29 PST_CASEPAT).
    pub(crate) case_pattern_region: bool,
}

impl Default for ComsubResidualState {
    fn default() -> Self {
        // The original scan's initial locals: only the three boundary
        // flags start set.
        Self {
            depth: 0,
            backtick: false,
            single: false,
            double: false,
            ansi_single: false,
            escaped: false,
            comment_start: true,
            in_comment: false,
            case_depth: 0,
            parameter_depth: 0,
            parameter_single: false,
            word: String::new(),
            word_boundary: true,
            current_word_boundary: true,
            case_pattern_region: false,
        }
    }
}

impl ComsubResidualState {
    /// The join gate's question: does any substitution depth or flag still
    /// keep the logical line open?
    pub(crate) fn is_open(&self) -> bool {
        self.depth > 0 || self.backtick || self.ansi_single || self.parameter_depth > 0
    }
}

/// A re-derivation point returned by [`comsub_residuals_advance`]: the
/// scan's trajectory from `pos` onward depends on a forward decision the
/// current buffer leaves undecided, so a longer buffer may take a
/// different branch there (an atomic unit skip that failed, a unit that
/// closed through an `esac)` lookahead that ran off the end, or a
/// top-level-backtick heredoc whose terminator line has not arrived).
/// Resuming the scan at `pos` with `snapshot` re-runs that decision with
/// the longer buffer's text — exactly what the full scan of the longer
/// buffer does — which is what keeps the per-prefix answers identical to
/// the full-buffer scan this checkpoint replaces (same soundness rules as
/// `BraceScanResume`, rubash#176/#178/#241).
pub(crate) struct ComsubResidualPark {
    /// Char index (absolute, into the buffer passed to the advance fn)
    /// where the undecided decision starts.
    pub(crate) pos: usize,
    /// Scan state at `pos`, before the undecided arm mutated anything.
    pub(crate) snapshot: ComsubResidualState,
}

/// Advance the residual scan over `chars[from..]` starting from `state`
/// (restored from a previous checkpoint or `Default`), leaving `state` as
/// the scan's end state, and return the FIRST undecided position, if any.
///
/// Equivalence contract: scanning a buffer fully (`from == 0`, `Default`)
/// reproduces the old whole-buffer loop byte for byte (the arms below are
/// its arms, unchanged); resuming at a park re-derives every
/// buffer-length-dependent decision, so the end state after each prefix
/// equals the full scan of that prefix. Arms that only read
/// position-local state (quotes, `$'`, `${`, comments, escapes) need no
/// park: the char-machine is memoryless given position + state, and the
/// '\n' separators the join loop inserts guarantee no two-character
/// lookahead (`$(`, `${`, `$'`, `<<`) straddles a resume boundary except
/// after a backslash-continuation pop — which invalidates the checkpoint
/// instead (see the feeder).
pub(crate) fn comsub_residuals_advance(
    chars: &[char],
    from: usize,
    state: &mut ComsubResidualState,
) -> Option<ComsubResidualPark> {
    let mut index = from.min(chars.len());
    let mut park: Option<ComsubResidualPark> = None;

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
            // A backslash-quoted character is word text (placeholder: `c\ase`
            // is not `case`), so a following `#` stays mid-word (`\;#` in
            // comsub1.sub). A quoted newline is handled by the `\` arm.
            state.word.push('\u{1}');
            index += 1;
            continue;
        }
        if ch == '\n'
            && !state.single
            && !state.double
            && !state.ansi_single
            && !state.backtick
            && state.depth == 0
        {
            state.comment_start = true;
            index += 1;
            continue;
        }
        if ch == '#'
            && !state.single
            && !state.double
            && !state.ansi_single
            && !state.backtick
            && state.depth == 0
            && state.comment_start
        {
            state.in_comment = true;
            index += 1;
            continue;
        }
        if ch.is_whitespace()
            && !state.single
            && !state.double
            && !state.ansi_single
            && !state.backtick
            && state.depth == 0
        {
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
        // Inside the single-quoted region of a `${...}` word a
        // backslash is literal text (GNU dolbrace quote state), not
        // an escape: letting it set `escaped` ate the region's
        // closing quote in "${a-'$(\'}", left parameter_single set,
        // and the `}` gate below then refused to close the
        // expansion (rubash#3605, found in the #4442 rework).
        if ch == '\\' && !state.single && !state.parameter_single {
            state.escaped = true;
            state.comment_start = false;
            index += 1;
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
        if state.depth > 0 && ch == '`' && !state.single {
            index = skip_backtick_substitution(chars, index);
            state.comment_start = false;
            continue;
        }
        if ch == '\'' && state.parameter_depth > 0 && !state.ansi_single {
            state.parameter_single = !state.parameter_single;
            index += 1;
            continue;
        }
        if ch == '\'' && !state.double {
            state.single = !state.single;
            state.comment_start = false;
            index += 1;
            continue;
        }
        if ch == '"' && !state.single {
            state.double = !state.double;
            state.comment_start = false;
            index += 1;
            continue;
        }
        if state.single {
            index += 1;
            continue;
        }
        if ch == '`' && state.depth == 0 {
            state.backtick = !state.backtick;
            state.comment_start = false;
            index += 1;
            continue;
        }
        // P_ARITH units are opaque to the parameter machine: GNU's reader
        // consumes an arithmetic body through parse_matched_pair (P_ARITH),
        // where a `$`-`{` is literal text and never opens a parameter brace
        // (rubash#533). `$[` is the legacy arithmetic form; a `((` whose
        // inner group closes directly before `)` is parse_dparen's
        // arithmetic command, and one that never closes has the arithmetic
        // reading pending on the appended text (park + consume).
        if ch == '$'
            && !state.single
            && !state.double
            && !state.ansi_single
            && !state.parameter_single
            && chars.get(index + 1) == Some(&'[')
        {
            match dollar_word_group_len(chars, index + 1, '[', ']') {
                Some(end) => {
                    index = end;
                    state.comment_start = false;
                    continue;
                }
                None => {
                    // The unit's closure is undecided against this buffer;
                    // fall through to the inert char walk so this prefix's
                    // end state matches the fresh full scan of the same
                    // bytes, and let the park re-derive on the appended
                    // text.
                    if park.is_none() {
                        park = Some(ComsubResidualPark {
                            pos: index,
                            snapshot: state.clone(),
                        });
                    }
                }
            }
        }
        if ch == '('
            && !state.single
            && !state.double
            && !state.ansi_single
            && state.depth == 0
            && chars.get(index + 1) == Some(&'(')
        {
            match dollar_word_group_len(chars, index + 1, '(', ')') {
                Some(end) if chars.get(end) == Some(&')') => {
                    index = end + 1;
                    state.comment_start = false;
                    continue;
                }
                // A closed group followed by anything else is FINAL — the
                // nested-subshell reinterpretation: fall through, the
                // parens are inert at top level for this machine. A group
                // still open against this buffer is UNDECIDED (appended
                // text may close it as `))`): fall through inertly so this
                // prefix's end state matches the fresh full scan of the
                // same bytes, and let the park re-derive on the append.
                Some(_) => {}
                None => {
                    if park.is_none() {
                        park = Some(ComsubResidualPark {
                            pos: index,
                            snapshot: state.clone(),
                        });
                    }
                }
            }
        }
        if ch == '$'
            && chars.get(index + 1) == Some(&'{')
            && !state.single
            && !state.ansi_single
            && !state.parameter_single
        {
            state.parameter_depth += 1;
            // parse.y parse_matched_pair: inside `${...}` a `#` is parameter
            // operator text (the length operator in `${#x}`), never a
            // comment introducer — comment_start must clear here like every
            // other consumed non-space character, or `${#x}` is swallowed
            // to EOL and the `}` is never matched.
            state.comment_start = false;
            index += 2;
            continue;
        }
        // rubash#4442: a `}` inside the single-quoted region of a
        // parameter expansion is quoted text, never the expansion's
        // closer -- GNU parse_matched_pair scans `${...}` with its
        // own quote state, exactly like dolbrace above. The nested
        // expansion of the modernish idiom `${y//a/'${B}'}` carries
        // such a `}`: counting it closed the OUTER expansion early,
        // cleared parameter_single, and the region's closing `'`
        // then toggled the OUTER single-quote flag, so a following
        // `$(` was never registered and the logical line was cut
        // inside the substitution (unexpected EOF matching `)'`).
        if ch == '}' && state.parameter_depth > 0 && !state.parameter_single {
            state.parameter_depth = state.parameter_depth.saturating_sub(1);
            state.parameter_single = false;
            state.comment_start = false;
            index += 1;
            continue;
        }
        // A balanced command substitution owns its nested quote state even
        // inside an outer double-quoted word. Keep it atomic here as well as
        // in has_unclosed_quotes; an unbalanced unit falls through so this
        // checker still reports the missing closing delimiter.
        if ch == '$'
            && !state.single
            && chars.get(index + 1) == Some(&'(')
            && !state.parameter_single
        {
            if let Some((end, unit_decided)) = skip_parenthesized_unit_ex(chars, index + 1) {
                // rubash#292: the unit closed, but through an `esac)`
                // lookahead that ran off the end of the buffer undecided —
                // future text can move the closure point, so park at this
                // `$(` and re-derive on the next line.
                if !unit_decided && park.is_none() {
                    park = Some(ComsubResidualPark {
                        pos: index,
                        snapshot: state.clone(),
                    });
                }
                index = end;
                state.comment_start = false;
                continue;
            }
            // rubash#292: the atomic skip failed on THIS buffer; a longer
            // buffer may close the unit (with priority over the `$((`
            // arithmetic fallback below), so park before committing the
            // char-by-char fallback.
            if park.is_none() {
                park = Some(ComsubResidualPark {
                    pos: index,
                    snapshot: state.clone(),
                });
            }
            if chars.get(index + 2) == Some(&'(') {
                if let Some(end) = skip_arithmetic_substitution(chars, index + 3) {
                    index = end;
                    state.comment_start = false;
                    continue;
                }
                // POSIX permits command substitution when the text after
                // "$((" is not a valid arithmetic expression.
            }
            state.depth += 1;
            if state.depth == 1 {
                state.case_depth = 0;
                state.word.clear();
                state.word_boundary = true;
                state.current_word_boundary = true;
            }
            // The fast skip failed, so the body is scanned char-by-char
            // from here — and a substitution body begins at a token
            // boundary: `$(#c` is a comment.
            state.comment_start = true;
            index += 2;
            continue;
        }
        // GNU read_token_word (parse.y:3630-3643): `#` at a token boundary
        // begins a comment through end of line. `comment_start` tracks that
        // boundary; `word.is_empty()` alone is wrong because `$`, quotes and
        // other non-alphanumeric word characters never reach `word`
        // (`$(echo $#)`). `parameter_depth` keeps `${#x}` parameter text
        // out of the comment rule.
        if state.depth > 0
            && ch == '#'
            && !state.single
            && !state.double
            && !state.ansi_single
            && !state.backtick
            && state.parameter_depth == 0
            && state.comment_start
        {
            while index + 1 < chars.len() && chars[index + 1] != '\n' {
                index += 1;
            }
            state.word.clear();
            state.word_boundary = true;
            state.current_word_boundary = true;
            state.comment_start = true;
            index += 1;
            continue;
        }
        if state.depth > 0 && !state.ansi_single && !state.backtick {
            // The `esac)` lookahead inside is re-derived by the enclosing
            // park whenever it runs off the buffer end (depth > 0 requires
            // a parked `$(` fallback below it), so its undecided status is
            // deliberately ignored here.
            update_command_substitution_case_depth(
                chars,
                index,
                ch,
                &mut state.word,
                &mut state.case_depth,
                &mut state.word_boundary,
                &mut state.current_word_boundary,
                &mut state.case_pattern_region,
            );
        }
        if state.depth > 0
            && ch == '<'
            && chars.get(index + 1) == Some(&'<')
            && chars.get(index + 2) == Some(&'<')
        {
            index += 3;
            continue;
        }
        if state.depth > 0 && ch == '<' && chars.get(index + 1) == Some(&'<') {
            let (next, closes) = skip_heredoc_in_chars_with_closure(chars, index);
            if closes.is_some() {
                state.depth = state.depth.saturating_sub(1);
                if state.depth == 0 {
                    return park;
                }
            }
            index = next;
            continue;
        }
        if state.backtick
            && ch == '<'
            && chars.get(index + 1) == Some(&'<')
            && chars.get(index + 2) == Some(&'<')
        {
            index += 3;
            continue;
        }
        if state.backtick && !state.double && ch == '<' && chars.get(index + 1) == Some(&'<') {
            // rubash#4132: the `!state.double` gate is this machine's
            // share of the close-char fix — a `<<` inside a double-quoted
            // span of the backquote body is word data to the body's
            // re-lex (parse.y:5305 read_token_word), not a heredoc
            // header, and the skip below would consume the body's
            // closing quote and backquote as delimiter/body text. (The
            // single-quoted span needs no gate here: the `state.single`
            // inert arm above consumes its chars before this arm.)
            let (next, _closes, terminator_found) = skip_heredoc_in_chars_decided(chars, index);
            // rubash#292 + perf17: park ONLY while the terminator line has
            // not arrived. Once it has, the heredoc's resume index is
            // prefix-stable — the terminator search compares whole lines
            // only (the join loop appends complete '\n'-terminated lines),
            // so a longer buffer cannot move the first match — and the
            // committed jump past the body is exactly what the fresh scan
            // of every longer prefix does. GNU never re-reads a consumed
            // heredoc body either (make_cmd.c:512 make_here_document reads
            // each body line once through read_secondary_line, then the
            // reader continues past the terminator; parse.y:3120
            // gather_here_documents, parse.y:3557 read_token streams).
            //
            // Before perf17 this arm parked on `closes.is_none()` — which
            // is also true for every heredoc whose HEADER line carries no
            // `)` (i.e. every ordinary heredoc inside an open backtick)
            // even after its terminator arrived, so the park never cleared
            // and every later candidate line re-derived the whole
            // accumulated tail: GNU bash's own configure -n parked once at
            // the `<<_ACEOF` of `cat confdefs.h - <<_ACEOF >conftest.$ac_ext`
            // and re-walked 534 M chars over 2406 candidate lines
            // (perf11's #1 leftover, 95% of the gather).
            if !terminator_found && park.is_none() {
                park = Some(ComsubResidualPark {
                    pos: index,
                    snapshot: state.clone(),
                });
            }
            index = next;
            continue;
        }
        // perf19: TOP-LEVEL heredoc (`depth == 0`, no open backtick, outside
        // quotes and `${...}`): the body is raw text. GNU make_cmd.c:512
        // `make_here_document` (driven by parse.y:3120 gather_here_documents)
        // reads the body line by line through `read_secondary_line` without
        // any quoting state — the lexer (parse.y:5305 read_token_word, fed by
        // parse.y:3557 read_token) never sees a body character and continues
        // PAST the terminator line. A group-completeness scan that instead
        // applies quote/backtick rules across the body mis-derives: bash's
        // own configure parks an `as_fn_*` heredoc whose body contains
        // `can't` (an apostrophe in C commentary) and reports the whole
        // remaining script as one open construct (perf19: 19578 lines, one
        // group). Skip uses `skip_heredoc_top_level`: the PST_EOFTOKEN
        // pushback branches (make_cmd.c:602-611, parse.y:4513 parse_comsub
        // sets the flag only inside a command substitution) are disabled —
        // at top level only the exact delimiter line terminates. Park while
        // the terminator has not arrived (perf17's prefix-stable rule: whole
        // lines only); an empty delimiter returns None and keeps the
        // pre-existing fall-through.
        if state.depth == 0
            && !state.backtick
            && !state.double
            && state.parameter_depth == 0
            && ch == '<'
            && chars.get(index + 1) == Some(&'<')
            && chars.get(index + 2) != Some(&'<')
        {
            if let Some((next, terminator_found)) = skip_heredoc_top_level(chars, index) {
                if !terminator_found && park.is_none() {
                    park = Some(ComsubResidualPark {
                        pos: index,
                        snapshot: state.clone(),
                    });
                }
                // The jump lands just past the terminator line's '\n' — a
                // fresh line start, exactly the '\n' arm's comment_start.
                state.comment_start = true;
                index = next;
                continue;
            }
        }
        // `<<<` here-string (parse.y:3690-3706 read_token lexes the
        // three-character operator atomically): consume all three so the
        // second `<` is never re-read as a `<<` heredoc opener — the
        // same shape as the depth>0 arm above.
        if state.depth == 0
            && !state.backtick
            && !state.double
            && state.parameter_depth == 0
            && ch == '<'
            && chars.get(index + 1) == Some(&'<')
            && chars.get(index + 2) == Some(&'<')
        {
            index += 3;
            continue;
        }
        // GNU read_token_word (parse.y:5404-5418): inside double quotes a
        // `)` is literal text — it never balances a `$(` parenthesis. All
        // constructs that stay live inside `"..."` (`\x`, `$(`, `` ` ``,
        // `${`) were handled by the arms above; anything left is inert.
        if state.double {
            index += 1;
            continue;
        }
        if state.depth > 0 && state.case_depth == 0 && !state.ansi_single && ch == '(' {
            state.depth += 1;
        } else if state.depth > 0 && state.case_depth == 0 && !state.ansi_single && ch == ')' {
            state.depth -= 1;
        }
        if !state.single && !state.double && !state.ansi_single && !state.backtick {
            // GNU read_token: a token boundary follows whitespace and the
            // shell separators; every other live character continues or
            // begins a word, so a following `#` is mid-word text.
            state.comment_start =
                ch.is_whitespace() || matches!(ch, ';' | '&' | '|' | '(' | ')' | '<' | '>');
        }
        index += 1;
    }

    // parameter_depth covers both ${param...} (GNU reads past newlines in
    // parse_matched_pair looking for the closing `}`) and the nofork
    // command substitution `${ command; }` (parser.h:83 FUNSUB_CHAR,
    // parse.y:5407 PST_FUNSUBST close) — comsub2.tests splits
    // `echo ${ printf ...` + `}` across lines and must keep reading.
    park
}

fn skip_backtick_substitution(chars: &[char], mut index: usize) -> usize {
    index += 1;
    let mut escaped = false;
    while index < chars.len() {
        let ch = chars[index];
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            index += 1;
            continue;
        }
        if ch == '`' {
            return index + 1;
        }
        index += 1;
    }
    index
}

/// Skip a `$((...))` expansion while checking its own parenthesis and quote
/// state. Arithmetic `#` is an operator-context character, not a shell
/// comment introducer.
fn skip_arithmetic_substitution(chars: &[char], mut index: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut single = false;
    let mut double = false;
    let mut escaped = false;

    while index < chars.len() {
        let ch = chars[index];
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        if ch == '\\' && !single {
            escaped = true;
            index += 1;
            continue;
        }
        if ch == '\'' && !double {
            single = !single;
            index += 1;
            continue;
        }
        if ch == '"' && !single {
            double = !double;
            index += 1;
            continue;
        }
        if !single && !double {
            if ch == '(' {
                depth += 1;
            } else if ch == ')' && depth > 0 {
                depth -= 1;
            } else if ch == ')' && chars.get(index + 1) == Some(&')') {
                return Some(index + 2);
            }
        }
        index += 1;
    }
    None
}

// ---------------------------------------------------------------------------
// perf9 (#292B family, third wave): the candidate-line TEXT scanners of
// stdin_source_text_needs_more, parked per appended group line.
//
// GNU anchor: parse.y:3557 read_token — a streaming reader that advances
// token by token and never re-scans consumed text. The group reader
// (script_driver.rs read_next_source_group) instead re-ran the FULL text
// scan battery over the whole accumulated `pending` group at every
// candidate line: has_unclosed_quotes, has_unclosed_command_substitution &&
// !command_substitutions_balanced, unclosed_array_subscript_line,
// unclosed_input_close_char_posix, and the function-body delimiters — an
// O(group^2) amplifier measured at 3.56 G chars per arm for GNU bash's own
// configure (24 753 lines): full `-n` 22.7 s vs GNU 5.3.0's 37 ms. The
// quotes and comsub residual machines above (perf8) cover the first two
// predicates; the machines below cover the remaining text scanners.
//
// Same discipline as the #292 family: each advance fn's arms are the
// oracle's arms, unchanged; every forward decision whose outcome depends on
// text past the current buffer end (a `$(` unit skip, a `${` span scan, an
// `esac)` case-pattern lookahead, a buffer-tail `${`/`$(`/`$'`/`\` whose
// two-character lookahead is not fully visible) parks at its position, so
// the next appended line re-derives exactly the decision the full scan of
// the longer buffer would make. The oracles in skip.rs stay authoritative
// and untouched (their callers unchanged); equivalence is enforced by the
// per-prefix + fuzz tests at the bottom of this file.
// ---------------------------------------------------------------------------

/// Mirror of skip.rs `skip_backtick_corrected` (verbatim; private there).
/// Prefix-monotone: `Some(end)` stops at its own closing backtick.
pub(super) fn skip_backtick_corrected_chars(chars: &[char], mut index: usize) -> Option<usize> {
    index += 1;
    while index < chars.len() {
        if chars[index] == '\\' {
            index += 2;
            continue;
        }
        if chars[index] == '`' {
            return Some(index + 1);
        }
        index += 1;
    }
    None
}

/// Mirror of skip.rs `skip_arith_substitution_corrected` (verbatim; private
/// there). Prefix-monotone: the `))` close reads only two visible chars.
pub(super) fn skip_arith_substitution_corrected_chars(
    chars: &[char],
    mut index: usize,
) -> Option<usize> {
    let mut depth = 0usize;
    let mut single = false;
    let mut double = false;
    while index < chars.len() {
        let ch = chars[index];
        if single {
            if ch == '\'' {
                single = false;
            }
            index += 1;
            continue;
        }
        if double {
            if ch == '\\' {
                index += 2;
                continue;
            }
            if ch == '"' {
                double = false;
            }
            index += 1;
            continue;
        }
        match ch {
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '\\' => {
                index += 2;
                continue;
            }
            '(' => depth += 1,
            ')' if depth > 0 => depth -= 1,
            ')' if chars.get(index + 1) == Some(&')') => {
                return Some(index + 2);
            }
            _ => {}
        }
        index += 1;
    }
    None
}

/// Mirror of skip.rs `update_command_substitution_case_depth` (verbatim
/// arms) plus the `undecided` report: the `esac` arm's case-pattern
/// lookahead consulted text past the buffer end without concluding.
#[allow(clippy::too_many_arguments)]
fn update_command_substitution_case_depth_corrected_ex(
    ch: char,
    single: bool,
    double: bool,
    word: &mut String,
    case_depth: &mut usize,
    word_boundary: &mut bool,
    current_word_boundary: &mut bool,
    lookahead: (&[char], usize),
    case_in_stage: &mut u8,
    _undecided: &mut bool,
    case_pattern_region: &mut bool,
) {
    if single || double {
        word.clear();
        *word_boundary = false;
        return;
    }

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
                && lookahead
                    .0
                    .get(lookahead.1 + 1)
                    .is_some_and(|next| *next == ';' || *next == '&')
            {
                // parse.y:3710/3759: `;;`, `;&`, `;;&` start the next
                // pattern list.
                *case_pattern_region = true;
            }
            if *case_pattern_region && *case_in_stage == 3 && matches!(ch, '(' | '|') {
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

    // The word completing while `case' awaits its subject IS the subject
    // (stage 1 -> 2); specific arms below may then rewrite the stage.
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
            // GNU special_case_tokens rule 6 (parse.y:3369-3386): this `in'
            // follows the case subject, so it is the IN token even off a
            // reserved-word boundary (`in` after `case SUBJECT `).
            *case_in_stage = 3;
            // parse.y:3379/3396: the IN of a case arms the pattern region.
            *case_pattern_region = true;
            true
        }
        "esac" if *case_in_stage == 3 => {
            // GNU parse.y:3433-3441: `esac' directly after IN is ESAC —
            // the empty case `case WORD in esac'. Unconditional there, so
            // no case-pattern lookahead guard on this arm: the `)` right
            // after `esac` is a stray top-level token, exactly how GNU
            // reports `case x in esac) echo hi;; esac` (syntax error near
            // unexpected token `)', verified vs WSL GNU 5.3.0).
            *case_depth = case_depth.saturating_sub(1);
            *case_in_stage = 0;
            *case_pattern_region = false;
            true
        }
        "esac" if *current_word_boundary => {
            // P380FIX (captain diff): parse.y:3177-3186 — `esac' is
            // pattern text ONLY after a `|' or pattern-list `(' token
            // (backward previous-token test, whitespace-skipped); every
            // other boundary `esac' is the ESAC keyword. rubash#380.
            // The lazily-absent buffer (usize::MAX sentinel) reads as
            // "no pattern separator witnessed" → keyword, matching the
            // old forward fallback's answer for that shape.
            let word_start = lookahead.1.saturating_sub(word.chars().count());
            let mut back = word_start;
            while back > 0 && back <= lookahead.0.len() && lookahead.0[back - 1].is_whitespace() {
                back -= 1;
            }
            let prev_is_pattern_sep =
                back > 0 && back <= lookahead.0.len() && matches!(lookahead.0[back - 1], '|' | '(');
            if prev_is_pattern_sep {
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
            && lookahead
                .0
                .get(lookahead.1 + 1)
                .is_some_and(|next| *next == ';' || *next == '&')
        {
            *case_pattern_region = true;
        }
    }
    word.clear();
    *word_boundary =
        reserved_word_allows_next || command_substitution_separator_allows_reserved_word(ch);
}

/// Mirror of skip.rs `skip_parenthesized_unit_corrected` (the corrected
/// case-depth unit skipper; verbatim arms) reporting whether the closure is
/// *decided* by this buffer. A closure whose internal `esac)` case-pattern
/// lookahead (or a nested unit's closure) ran off the buffer end
/// undecided can move on a longer buffer, so checkpoint callers must park
/// at the `$(` instead of trusting the jump; every other internal decision
/// is prefix-monotone. skip.rs's original stays the authoritative oracle.
pub(super) fn skip_parenthesized_unit_corrected_ex(
    chars: &[char],
    open: usize,
) -> Option<(usize, bool)> {
    let mut depth = 0usize;
    let mut index = open;
    let mut single = false;
    let mut double = false;
    let mut case_depth = 0usize;
    let mut word = String::new();
    let mut word_boundary = true;
    let mut current_word_boundary = true;
    let mut parameter_depth = 0usize;
    // rubash#380: pattern-list region bit (parse.y:29 PST_CASEPAT).
    let mut case_pattern_region = false;
    // `case WORD in' chain tracker (GNU special_case_tokens,
    // parse.y:3369-3386 + 3433-3441) — see the corrected case-depth update.
    let mut case_in_stage = 0u8;
    // rubash#2784: pattern-content witness — mirror of the skip.rs
    // oracle's (see skip_parenthesized_unit_corrected): no pattern
    // seen since the current list was armed means a `)` closes this
    // unit for the body parser instead of reading as case syntax
    // (GNU parse_comsub, parse.y:4451).
    let mut case_pattern_seen = false;
    // rubash#3307: per-pattern content bookkeeping — mirror of the
    // gate/parser arm's locals in dollar_command_substitution
    // (#3303): whether the armed pattern region has seen pattern
    // content since the current list was armed (reset at `|` and at
    // a freshly armed region), the pattern-paren nesting depth, and
    // whether a pattern-list opener is still available.
    let mut case_pattern_content = false;
    let mut case_pattern_paren_depth = 0usize;
    let mut case_pattern_opener_available = true;
    let mut case_pattern_region_seen = false;
    // rubash#3307: opener parens still awaiting their closer. The unit
    // scan carries no delimiter stack, so a `(` that takes the opener
    // branch owns the next `)` the way the gate's pushed `(` delimiter
    // does (`(a|)` stays held, exactly as the gate leaves it). Unlike
    // the paren depth it is never reset by a `|` or by a region re-arm,
    // only consumed by a `)`.
    let mut case_pattern_opener_depth = 0usize;
    // GNU read_token (parse.y:3630-3643): `#` introduces a comment only at
    // a token boundary — after whitespace, a separator (`;&|()<>`), or at
    // the start. `word.is_empty()` alone is wrong: `$`, quotes and other
    // non-alphanumeric word characters never reach `word`, so `$(echo $#)`
    // and `$(echo 'a'#b)` would misread `#` as a comment.
    let mut token_boundary = true;
    let mut undecided = false;
    while index < chars.len() {
        let ch = chars[index];
        if single {
            if ch == '\'' {
                single = false;
            }
            index += 1;
            continue;
        }
        if double {
            if ch == '\\' {
                index += 2;
                continue;
            }
            if ch == '"' {
                double = false;
            }
            index += 1;
            continue;
        }
        // Skip heredoc body so its `)` chars stay opaque.
        // GNU parse.y read_token: `<<<` is the here-string redirection
        // operator (LESS_LESS_LESS) whose operand is the next ordinary
        // word — there is no body to skip, and the comsub's `)` after the
        // word still closes the substitution (`$(cat <<< hi)`). Check it
        // BEFORE the `<<` heredoc arm (rubash#168).
        if ch == '<' && chars.get(index + 1) == Some(&'<') && chars.get(index + 2) == Some(&'<') {
            index += 3;
            token_boundary = true;
            continue;
        }
        if ch == '<' && chars.get(index + 1) == Some(&'<') && chars.get(index + 2) != Some(&'<') {
            let (next, _closes) =
                super::super::heredoc_scan::skip_heredoc_in_chars_with_closure(chars, index);
            index = next;
            // A heredoc terminator ends on its own line, so the next
            // character begins a fresh token.
            token_boundary = true;
            continue;
        }
        // `parameter_depth` keeps `${#x}` text out of the comment rule.
        if ch == '#' && token_boundary && parameter_depth == 0 {
            while index + 1 < chars.len() && chars[index + 1] != '\n' {
                index += 1;
            }
            word.clear();
            word_boundary = true;
            current_word_boundary = true;
            token_boundary = true;
            index += 1;
            continue;
        }
        if ch == '$' && chars.get(index + 1) == Some(&'{') {
            parameter_depth += 1;
            token_boundary = false;
            index += 2;
            continue;
        }
        if ch == '}' && parameter_depth > 0 {
            parameter_depth -= 1;
            token_boundary = false;
            index += 1;
            continue;
        }
        // The suffix is consulted ONLY by the corrected case-depth update's
        // `esac` arm — and that scan returns (false, false) without reading
        // the suffix unless the terminating char is `)` or `|` (mirror of
        // the skip.rs materialization rule; see
        // case_pattern_starts_with_esac_rest_chars). The rubash#380
        // previous-token witness additionally needs the buffer at EVERY
        // `esac` completion (a `(&[], usize::MAX)` sentinel stays possible
        // for other shapes).
        let lookahead: (&[char], usize) = if word == "esac" || ch == ';' {
            (chars, index)
        } else {
            (&[], usize::MAX)
        };
        // rubash#3307: pre-update snapshots for the close arm's
        // reclassification predicate (mirror of the gate's snapshot idiom
        // in unclosed_input_close_char_posix).
        let region_before = case_pattern_region;
        let content_before = case_pattern_content;
        let opener_depth_before = case_pattern_opener_depth;
        update_command_substitution_case_depth_corrected_ex(
            ch,
            false,
            false,
            &mut word,
            &mut case_depth,
            &mut word_boundary,
            &mut current_word_boundary,
            lookahead,
            &mut case_in_stage,
            &mut undecided,
            &mut case_pattern_region,
        );
        // rubash#3307: per-pattern content bookkeeping (mirror of the
        // gate/parser arm's advance in dollar_command_substitution): a
        // freshly armed region starts empty; `|` starts a fresh pattern;
        // a pattern-list opener consumes the opener without setting
        // content; any other char in the region is pattern content. The
        // `)` arms consume a pending paren/opener instead of setting
        // content, so the close arm below judges by the snapshots above.
        if case_pattern_region {
            if !case_pattern_region_seen {
                case_pattern_content = false;
                case_pattern_paren_depth = 0;
                case_pattern_opener_available = true;
                case_pattern_region_seen = true;
            }
        } else {
            case_pattern_region_seen = false;
        }
        if case_depth > 0 && region_before {
            match ch {
                '(' => {
                    if case_pattern_paren_depth == 0
                        && !case_pattern_content
                        && case_pattern_opener_available
                    {
                        case_pattern_opener_available = false;
                        case_pattern_opener_depth += 1;
                    } else {
                        case_pattern_paren_depth += 1;
                        case_pattern_content = true;
                    }
                }
                '|' if case_pattern_paren_depth == 0 => {
                    case_pattern_content = false;
                    case_pattern_opener_available = true;
                }
                ')' if case_pattern_paren_depth > 0 => {
                    case_pattern_paren_depth -= 1;
                }
                ')' if case_pattern_opener_depth > 0 => {
                    case_pattern_opener_depth -= 1;
                }
                '&' => {
                    // `;&` is a clause terminator, not pattern content.
                    if chars.get(index.wrapping_sub(1)) != Some(&';') {
                        case_pattern_content = true;
                    }
                }
                ';' => {}
                ch if ch.is_whitespace() => {}
                _ => case_pattern_content = true,
            }
        }
        // rubash#2784 pattern-content witness (mirror of the oracle's
        // advance in skip.rs).
        if case_depth == 0
            || (ch == ';'
                && chars
                    .get(index + 1)
                    .is_some_and(|next| *next == ';' || *next == '&')
                && case_pattern_region)
        {
            case_pattern_seen = false;
        } else if case_in_stage == 3
            && case_pattern_region
            && (!word.is_empty() || (!ch.is_whitespace() && ch != ')'))
        {
            case_pattern_seen = true;
        }
        match ch {
            // ANSI-C `$'...'` (parse.y:5476-5480 → parse_matched_pair
            // P_ALLOWESC): `\'` inside is an escaped quote, not the close —
            // a plain `'` toggle truncates `$(...$'a\')b'...)` at `')`.
            '$' if chars.get(index + 1) == Some(&'$') => {
                index += 2;
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'\'') => {
                index += 2;
                while index < chars.len() {
                    match chars[index] {
                        '\\' => index += 1,
                        '\'' => break,
                        _ => {}
                    }
                    index += 1;
                }
            }
            '\'' => single = true,
            '"' => double = true,
            // GNU read_token_word (parse.y:5377-5397): outside quotes a
            // backslash quotes the next character — it can never act as a
            // paren delimiter, so `$(echo \)` does not close the
            // substitution (comsub-posix.tests:42). The quoted character is
            // word text (a placeholder, since `c\ase` is not `case`), so a
            // following `#` stays mid-word (`\;#` in comsub1.sub); a quoted
            // newline is a line continuation, not word content.
            '\\' => {
                if chars.get(index + 1).is_some_and(|next| *next != '\n') {
                    word.push('\u{1}');
                }
                token_boundary = false;
                index += 2;
                continue;
            }
            '`' => {
                if let Some(end) = skip_backtick_corrected_chars(chars, index) {
                    index = end;
                    token_boundary = false;
                    continue;
                }
            }
            '$' if chars.get(index + 1) == Some(&'$') => {
                index += 2;
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'\'') => {
                index += 2;
                while index < chars.len() {
                    if chars[index] == '\\' {
                        index += 2;
                        continue;
                    }
                    if chars[index] == '\'' {
                        index += 1;
                        break;
                    }
                    index += 1;
                }
                token_boundary = false;
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'(') => {
                if chars.get(index + 2) == Some(&'(') {
                    if let Some(end) = skip_arith_substitution_corrected_chars(chars, index + 3) {
                        index = end;
                        token_boundary = false;
                        continue;
                    }
                } else if let Some((end, inner_decided)) =
                    skip_parenthesized_unit_corrected_ex(chars, index + 1)
                {
                    // A nested unit that closed undecidedly can move on a
                    // longer buffer, which moves this unit's resume point:
                    // propagate the undecided signal so the caller parks.
                    if !inner_decided {
                        undecided = true;
                    }
                    index = end;
                    token_boundary = false;
                    continue;
                }
            }
            '(' if case_depth == 0 => depth += 1,
            // rubash#2784: a `)` while a case preamble is unfinished
            // closes this unit (mirror of the skip.rs oracle arm).
            // rubash#3307: or while the armed pattern region has no
            // content yet (the gate's reclassification predicate); a
            // pending opener owns the `)` instead.
            ')' if (case_depth == 0
                || matches!(case_in_stage, 1 | 2)
                || (case_in_stage == 3 && !case_pattern_seen)
                || (region_before && !content_before))
                && opener_depth_before == 0 =>
            {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some((index + 1, !undecided));
                }
            }
            _ => {}
        }
        token_boundary =
            ch.is_whitespace() || matches!(ch, ';' | '&' | '|' | '(' | ')' | '<' | '>');
        index += 1;
    }
    None
}
