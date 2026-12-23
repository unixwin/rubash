//! Command-substitution residual scanner and corrected unit skippers.

use super::*;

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

mod scanners;
pub(in crate::lexer::continuation) use scanners::{
    skip_arith_substitution_corrected_chars, skip_backtick_corrected_chars,
    skip_parenthesized_unit_corrected_ex,
};
use scanners::{skip_arithmetic_substitution, skip_backtick_substitution};
