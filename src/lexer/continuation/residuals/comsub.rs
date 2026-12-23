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
pub(in crate::lexer::continuation) fn skip_backtick_corrected_chars(
    chars: &[char],
    mut index: usize,
) -> Option<usize> {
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
pub(in crate::lexer::continuation) fn skip_arith_substitution_corrected_chars(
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
pub(in crate::lexer::continuation) fn skip_parenthesized_unit_corrected_ex(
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
                super::super::super::heredoc_scan::skip_heredoc_in_chars_with_closure(chars, index);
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
