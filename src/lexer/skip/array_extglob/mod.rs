use super::brace_scan::{
    skip_arith_substitution_corrected, skip_backtick_corrected, skip_braced_unit_scan,
    skip_parenthesized_unit_corrected, BracedUnitScan,
};

mod comsub_eof;
mod dparen_and_spans;

pub use comsub_eof::{unclosed_comsub_eof_shape, unclosed_funsub_body_start, UnclosedComsubShape};
pub(crate) use dparen_and_spans::{
    arraysub_span_len, arraysub_span_len_str, dollar_double_paren_is_arithmetic,
    dollar_word_group_len, dparen_arith_group_never_closes, dparen_arith_group_open_at_end,
    dparen_subshell_reparse_compound_eof, extglob_pattern_group_len, skip_extglob_group_chars,
};
use dparen_and_spans::{is_command_position_boundary, paren_group_close, shopt_line_sets_extglob};

/// Return `true` if every top-level `$(...)` command substitution in `input`
/// is balanced, using the corrected case-depth tracker.  This is a secondary
/// check used to override false positives from `has_unclosed_command_substitution`
/// (continuation.rs) without editing that captain-exclusive file.
pub(crate) fn command_substitutions_balanced(input: &str) -> bool {
    let chars: Vec<char> = input.chars().collect();
    let mut index = 0usize;
    let mut single = false;
    let mut double = false;
    let mut ansi_single = false;
    let mut escaped = false;
    let mut comment_start = true;
    let mut in_comment = false;

    while index < chars.len() {
        let ch = chars[index];
        if in_comment {
            if ch == '\n' {
                in_comment = false;
                comment_start = true;
            }
            index += 1;
            continue;
        }
        if escaped {
            escaped = false;
            comment_start = false;
            index += 1;
            continue;
        }
        if ch == '\n' && !single && !double && !ansi_single {
            comment_start = true;
            index += 1;
            continue;
        }
        if ch == '#' && !single && !double && !ansi_single && comment_start {
            in_comment = true;
            index += 1;
            continue;
        }
        if ch.is_whitespace() && !single && !double && !ansi_single {
            comment_start = true;
            index += 1;
            continue;
        }
        if ansi_single {
            if ch == '\\' {
                escaped = true;
            } else if ch == '\'' {
                ansi_single = false;
            }
            comment_start = false;
            index += 1;
            continue;
        }
        if ch == '\\' && !single {
            escaped = true;
            comment_start = false;
            index += 1;
            continue;
        }
        if ch == '$' && !single && !double && chars.get(index + 1) == Some(&'$') {
            comment_start = false;
            index += 2;
            continue;
        }
        if ch == '$' && !single && !double && chars.get(index + 1) == Some(&'\'') {
            ansi_single = true;
            comment_start = false;
            index += 2;
            continue;
        }
        if ch == '\'' && !double && !ansi_single {
            single = !single;
            comment_start = false;
            index += 1;
            continue;
        }
        if ch == '"' && !single && !ansi_single {
            double = !double;
            comment_start = false;
            index += 1;
            continue;
        }
        if single {
            index += 1;
            continue;
        }
        // Skip ${...} parameter expansion so a `$(` inside it is not mistaken
        // for a top-level command substitution.
        if ch == '$' && chars.get(index + 1) == Some(&'{') && !double {
            // rubash#281 (perf4 shape; same fix the captain landed in
            // continuation.rs): the String copy re-collected the ENTIRE
            // remaining input per `${` — O(tail^2) per call. The zero-copy
            // chars API (scan_braced_parameter_body_chars, rubash#185)
            // requires the `${` opener at slice[0], so the slice INCLUDES
            // it; `scan.end` is the CHAR count of the body past the `}`.
            let body = &chars[index..];
            let context = crate::lexer::dolbrace::BraceContext {
                outer_double_quote: double,
                posix: false,
                replacement_context: false,
                initial_state: crate::lexer::dolbrace::DolbraceState::Param,
            };
            if let Some(scan) =
                crate::lexer::dolbrace::scan_braced_parameter_body_chars(body, context)
            {
                index += 2 + scan.end;
                comment_start = false;
                continue;
            }
            // Unterminated ${...}: fall through; the input is unclosed.
            return false;
        }
        // Skip backtick command substitution.
        if ch == '`' && !double {
            if let Some(end) = skip_backtick_corrected(&chars, index) {
                index = end;
                comment_start = false;
                continue;
            }
            return false;
        }
        if ch == '$' && !single && chars.get(index + 1) == Some(&'(') {
            // GNU parse.y:4463-4470 (parse_comsub) + parse.y:4970
            // (parse_arith_cmd): a `$((` whose second `(`'s group closes
            // right before a `)` is ONE arithmetic unit (P_ARITH matched
            // pair) — the unit skip must classify it BEFORE the generic
            // command-substitution unit scan. That scan enters the body as
            // command text, where its heredoc arm (skip_heredoc_in_chars_
            // with_closure) reads a shift `<<` as a here-document start
            // and swallows the closing `))`, so a nested arithmetic
            // expansion read as unbalanced here (rubash#2930). The gate's
            // text must start at the `((` opener (its documented
            // contract); a subshell-or-list verdict falls through to the
            // generic scan unchanged.
            if chars.get(index + 2) == Some(&'(')
                && super::dollar_double_paren_is_arithmetic(
                    &chars[index + 1..].iter().collect::<String>(),
                )
            {
                if let Some(end) = skip_arith_substitution_corrected(&chars, index + 3) {
                    index = end;
                    comment_start = false;
                    continue;
                }
            }
            if let Some(end) = skip_parenthesized_unit_corrected(&chars, index + 1) {
                index = end;
                comment_start = false;
                continue;
            }
            // Check for $((...)) arithmetic.
            if chars.get(index + 2) == Some(&'(') {
                if let Some(end) = skip_arith_substitution_corrected(&chars, index + 3) {
                    index = end;
                    comment_start = false;
                    continue;
                }
            }
            // Genuinely unbalanced command substitution.
            return false;
        }
        // perf19: top-level heredoc — the body is raw text (GNU
        // make_cmd.c:512 make_here_document reads it line by line with no
        // paren state; parse.y:3120 gather_here_documents, parse.y:3557
        // read_token stream past the terminator), so the body's parens
        // never feed this balance scan. Same arm as the parked balanced
        // scan.
        if !single
            && !double
            && !ansi_single
            && ch == '<'
            && chars.get(index + 1) == Some(&'<')
            && chars.get(index + 2) != Some(&'<')
        {
            if let Some((next, _terminator_found)) =
                crate::lexer::heredoc_scan::skip_heredoc_top_level(&chars, index)
            {
                index = next;
                comment_start = true;
                continue;
            }
        }
        // `<<<` here-string (parse.y:3690-3706): one operator, consumed
        // atomically so its second `<` is never a `<<` opener.
        if !single
            && !double
            && !ansi_single
            && ch == '<'
            && chars.get(index + 1) == Some(&'<')
            && chars.get(index + 2) == Some(&'<')
        {
            index += 3;
            continue;
        }
        if !single && !double && !ansi_single {
            comment_start = false;
        }
        index += 1;
    }
    true
}

/// GNU parse.y:5635-5643 read_token_word: an unquoted `[` opens an array
/// subscript — `parse_matched_pair (cd, '[', ']', ..., P_ARRAYSUB)` — when
/// the word so far is a pure identifier at a command position
/// (assignment_acceptable), or at element start inside a compound
/// assignment (`name=(`, PST_COMPASSIGN). parse_matched_pair
/// (parse.y:3906-3912) then reads across lines until the matching `]`;
/// EOF reports `unexpected EOF while looking for matching `]'' at the line
/// the `[` opened (rubash#221: `foo=([)` was silently accepted). GNU exits
/// 1 when the subscript opened inside a compound array assignment
/// (parse_compound_assignment EOF family, like `foo=(]`) and 2 for a
/// command word (`a[b`). `echo a[b` stays literal — `a` is an argument,
/// not a command-position identifier; `x=a[b` has no identifier prefix
/// (`a` after `=` fails token_is_ident) and stays an assignment value.
pub fn unclosed_array_subscript_line(input: &str) -> Option<(usize, bool)> {
    unclosed_array_subscript_walk(input, false, crate::lexer::parse_extended_glob())
        .map(|(line, _closer, _construct_line, compassign)| (line, compassign))
}

/// The subscript-EOF diagnostic router (rubash#390 q2): GNU
/// parse_matched_pair recurses on an unescaped `'`/`"` (and `$'`) inside a
/// `P_ARRAYSUB` scan (parse.y:4040-4051, `$'` arm at 4046-4047), and the
/// recursion's own EOF report names the QUOTE as the closer at the line the
/// quote opened (start_lineno, parse.y:3901-3912) — `a["x]=15` reports
/// `"'`, not `]' (WSL GNU 5.3.0 probes: `a[\n"x` → line 2 `"`,
/// `a[$'x]` → line 1 `'`). Exit status follows the same context rule as
/// the `]' shape (parse_compound_assignment EOF family → 1, command word
/// → 2). Returns (report_line, closer, construct_line, inside_compassign):
/// `construct_line` is where the `[` scan itself opened — the COMPLETE
/// commands GNU already ran stop there, so the diagnostic driver's prefix
/// cut must use it, not the (possibly later) report line. Same walk as
/// `unclosed_array_subscript_line` with the quote-open bookkeeping
/// surfaced.
pub fn unclosed_array_subscript_eof(input: &str) -> Option<(usize, char, usize, bool)> {
    unclosed_array_subscript_walk(input, true, crate::lexer::parse_extended_glob())
}

/// rubash#3229: the subscript-EOF router with the walk's
/// `extended_glob` mirror seeded from the reader's EXECUTED gate
/// state. In a grouped (multi-line) run the `shopt -s extglob` line
/// is an earlier, already-executed group, so the group text alone
/// never shows the gate live and the walk's own shopt mirror stays
/// dark — an extglob group inside the text is then misread as a
/// subscript hunt (the `echo @(a[b` cell reported `]'` instead of
/// the group's `)'` EOF).
pub fn unclosed_array_subscript_eof_seeded(
    input: &str,
    extglob_seed: bool,
) -> Option<(usize, char, usize, bool)> {
    unclosed_array_subscript_walk(input, true, extglob_seed)
}

/// Whether the word accumulated so far could open an array subscript
/// at a `[`: GNU parse.y:5635-5643 admits the P_ARRAYSUB scan only
/// for a pure identifier at a command position
/// (assignment_acceptable).
pub(super) fn word_at_command_position(command_position: bool, word: &str) -> bool {
    command_position && is_pure_identifier(word)
}

/// Whether the word accumulated so far ends with a PATTERN_CHAR
/// (`@*+?!`, syntax.h:90-92) — the only shape whose following `(`
/// read_token_word hands to the extglob matched pair
/// (parse.y:5466-5489).
pub(super) fn word_ends_extglob_operator(word: &str) -> bool {
    matches!(word.chars().last(), Some('@' | '*' | '+' | '?' | '!'))
}

/// Whether the word accumulated so far is a compound-assignment
/// opener: `name=` or `name[subscript]=` (the subscript span is word
/// data by the time the `(` arrives). The `(` that follows opens a
/// PST_COMPASSIGN list (parse.y:5653-5658).
pub(super) fn word_is_assignment_list_opener(word: &str) -> bool {
    let Some(name) = word.strip_suffix('=') else {
        return false;
    };
    let base = match name.strip_suffix(']') {
        Some(rest) => match rest.rfind('[') {
            Some(open) => &rest[..open],
            None => return false,
        },
        None => name,
    };
    is_pure_identifier(base)
}

/// rubash#3229: the unclosed-extglob-group EOF oracle — the line the
/// group opened on, when GNU read_token_word's matched-pair scan
/// owns the diagnostic. GNU parse.y:5466-5489: while
/// `extended_glob` is live, a PATTERN_CHAR (syntax.h:90-92)
/// immediately followed by `(` hands the whole group to
/// parse_matched_pair; EOF inside it reports `unexpected EOF while
/// looking for matching `)'' at the line the group opened
/// (parse.y:3901-3912, start_lineno) and exits 2. rubash's word
/// tokenizer folds a group into the word instead of failing, so no
/// other read-time scan can see this EOF: the close-char scan opens
/// no frame for a word-internal `(`, and the group text of a grouped
/// run may not even contain the `shopt` line that armed the gate.
///
/// The walk mirrors read_token_word over the whole input — quotes,
/// `$(...)`/`${...}`/backtick/`$[...]` units and heredoc bodies are
/// consumed whole, `[...]` subscript spans are data
/// (`arraysub_span_len`), balanced groups are consumed by
/// `skip_extglob_group_chars` — and returns the open line of the
/// first group whose pair never closes. The gate state starts from
/// `extglob_seed` (the caller's executed state, for grouped runs
/// whose `shopt` line is an earlier group) and follows bare `shopt`
/// commands inside the text through the `shopt_line_sets_extglob`
/// mirror, refreshed at command boundaries the way GNU's
/// incremental reader executes them.
///
/// Ownership boundaries — an earlier diagnostic family keeps its
/// verdict, so the walk does not claim:
/// - inside `[[ ... ]]`: pattern words there are the conditional
///   parser's (PST_EXTPAT), including their EOF shapes;
/// - inside a compound assignment: the close-char family's
///   array-list verdict owns the unclosed tail;
/// - when an unclosed quote, substitution or subscript is met
///   first: that construct's own EOF family reports it.
pub fn unclosed_extglob_group_line(input: &str, extglob_seed: bool) -> Option<usize> {
    // Fast reject before collecting chars: a group opens only at a glued
    // PATTERN_CHAR + `(` pair.
    let glued = |pair: &[u8]| pair[1] == b'(' && b"@*+?!".contains(&pair[0]);
    if !input.as_bytes().windows(2).any(glued) {
        return None;
    }
    let chars: Vec<char> = input.chars().collect();
    ExtglobScan::new(extglob_seed).advance(&chars)
}

/// The locals of the [`unclosed_extglob_group_line`] walk.
#[derive(Clone)]
struct ExtglobWalk {
    index: usize,
    single: bool,
    double: bool,
    ansi_single: bool,
    escaped: bool,
    in_comment: bool,
    /// Command-position tracking (parse.y:5899 assignment_acceptable),
    /// the same model as the subscript walk below.
    command_position: bool,
    word: String,
    /// Compound-assignment `name=( ... )` depth (PST_COMPASSIGN); at
    /// element start a `[` opens a subscript with no identifier
    /// prefix needed.
    compassign_depth: usize,
    element_start: bool,
    in_cond: bool,
    line: usize,
    extglob: bool,
    line_start: usize,
    seg_start: usize,
}

/// The walk over a buffer that only grows by appends. Each call answers for
/// the whole buffer but reads on from the last line end that no later text
/// can change the reading of.
#[derive(Clone)]
pub(crate) struct ExtglobScan {
    checkpoint: ExtglobWalk,
    open_brace: Option<BracedUnitScan>,
    /// Chars already searched for a glued PATTERN_CHAR + `(`.
    searched: usize,
    pair_seen: bool,
}

impl ExtglobScan {
    pub(crate) fn new(extglob_seed: bool) -> Self {
        Self {
            checkpoint: ExtglobWalk {
                index: 0,
                single: false,
                double: false,
                ansi_single: false,
                escaped: false,
                in_comment: false,
                command_position: true,
                word: String::new(),
                compassign_depth: 0,
                element_start: false,
                in_cond: false,
                line: 1,
                extglob: extglob_seed,
                line_start: 0,
                seg_start: 0,
            },
            open_brace: None,
            searched: 0,
            pair_seen: false,
        }
    }

    pub(crate) fn advance(&mut self, chars: &[char]) -> Option<usize> {
        if !self.pair_seen {
            self.pair_seen = chars[self.searched.saturating_sub(1)..]
                .windows(2)
                .any(|p| p[1] == '(' && matches!(p[0], '@' | '*' | '+' | '?' | '!'));
            self.searched = chars.len();
            if !self.pair_seen {
                return None;
            }
        }
        if let Some(mut body) = self.open_brace.take() {
            if !body.advance(chars) {
                self.open_brace = Some(body);
                return None;
            }
            self.checkpoint.line += body.newlines;
            self.checkpoint.index = body.pos;
            self.checkpoint.word.clear();
        }
        let mut w = self.checkpoint.clone();
        let mut clean = true;
        while w.index < chars.len() {
            let ch = chars[w.index];
            if w.in_comment {
                if ch != '\n' {
                    w.index += 1;
                    continue;
                }
                w.in_comment = false;
            }
            if w.escaped {
                w.escaped = false;
                // A quoted newline is a line continuation: the physical
                // line still advances, so a group opened after it is
                // attributed to its own line.
                if ch == '\n' {
                    w.line += 1;
                    w.line_start = w.index + 1;
                    w.seg_start = w.index + 1;
                }
                w.index += 1;
                continue;
            }
            if w.ansi_single {
                if ch == '\\' {
                    w.escaped = true;
                } else if ch == '\'' {
                    w.ansi_single = false;
                } else if ch == '\n' {
                    w.line += 1;
                }
                w.index += 1;
                continue;
            }
            if w.single {
                if ch == '\'' {
                    w.single = false;
                } else if ch == '\n' {
                    w.line += 1;
                }
                w.index += 1;
                continue;
            }
            if w.double {
                // Inside double quotes `$(...)`, `${...}` and `` `...` ``
                // stay grouping constructs with fresh quote state (the
                // subscript walk's double-quote arm, parse.y:4044-4051);
                // skip balanced units, anything else is literal handling.
                if ch == '$' && chars.get(w.index + 1) == Some(&'(') {
                    if let Some(end) = skip_parenthesized_unit_corrected(chars, w.index + 1) {
                        w.line += chars[w.index..end].iter().filter(|c| **c == '\n').count();
                        w.index = end;
                        continue;
                    }
                    clean = false;
                } else if ch == '$' && chars.get(w.index + 1) == Some(&'{') {
                    let (end, newlines, closed) = skip_braced_unit_scan(chars, w.index + 1);
                    if closed {
                        w.line += newlines;
                        w.index = end;
                        continue;
                    }
                    clean = false;
                } else if ch == '`' {
                    if let Some(end) = skip_backtick_corrected(chars, w.index) {
                        w.line += chars[w.index..end].iter().filter(|c| **c == '\n').count();
                        w.index = end;
                        continue;
                    }
                    clean = false;
                }
                if ch == '\\' {
                    w.escaped = true;
                } else if ch == '"' {
                    w.double = false;
                } else if ch == '\n' {
                    w.line += 1;
                }
                w.index += 1;
                continue;
            }
            // Top-level heredoc: the body is raw text (make_cmd.c:512),
            // so its parens never feed this scan (the subscript walk's
            // heredoc arm).
            if ch == '<'
                && chars.get(w.index + 1) == Some(&'<')
                && chars.get(w.index + 2) != Some(&'<')
            {
                if let Some((next, terminator_found)) =
                    crate::lexer::heredoc_scan::skip_heredoc_top_level(chars, w.index)
                {
                    clean &= terminator_found;
                    w.line += chars[w.index..next].iter().filter(|c| **c == '\n').count();
                    w.command_position = true;
                    w.word.clear();
                    w.element_start = false;
                    w.line_start = next;
                    w.seg_start = next;
                    w.index = next;
                    continue;
                }
            }
            // `<<<` here-string (parse.y:3690-3706): one operator.
            if ch == '<'
                && chars.get(w.index + 1) == Some(&'<')
                && chars.get(w.index + 2) == Some(&'<')
            {
                w.index += 3;
                continue;
            }
            // A standalone `[[` word at a command position opens a
            // conditional command: pattern words inside are the
            // conditional parser's, so the walk only tracks the region
            // (a token-start `]]` ends it; a glued `]]` is word text,
            // exactly as GNU reads it).
            if ch == '['
                && !w.in_cond
                && w.word.is_empty()
                && w.command_position
                && chars.get(w.index + 1) == Some(&'[')
                && chars
                    .get(w.index + 2)
                    .is_none_or(|c| matches!(c, ' ' | '\t' | '\n' | ';' | '&' | '|'))
            {
                w.in_cond = true;
                w.command_position = false;
                w.index += 2;
                continue;
            }
            if ch == ']' && w.in_cond && w.word.is_empty() && chars.get(w.index + 1) == Some(&']') {
                w.in_cond = false;
                w.command_position = false;
                w.index += 2;
                continue;
            }
            // GNU parse.y:5466-5489 (read_token_word): while
            // `extended_glob` is live, a PATTERN_CHAR immediately
            // followed by `(` hands the whole balanced group to
            // parse_matched_pair. A balanced group is word data; an
            // unclosed one is the matched-pair EOF at the group's own
            // line — unless an outer family owns the tail (compound
            // assignment, above).
            if ch == '(' && w.extglob && !w.in_cond && word_ends_extglob_operator(&w.word) {
                match skip_extglob_group_chars(chars, w.index) {
                    Some(end) => {
                        w.line += chars[w.index..end].iter().filter(|c| **c == '\n').count();
                        w.index = end;
                        // The group is consumed: the word continues after
                        // it, and a following `(` needs its own operator.
                        w.word.push(')');
                        w.element_start = false;
                        continue;
                    }
                    None => {
                        if w.compassign_depth == 0 {
                            return Some(w.line);
                        }
                        return None;
                    }
                }
            }
            match ch {
                '\\' => {
                    w.escaped = true;
                    w.word.clear();
                    w.index += 1;
                    continue;
                }
                '#' if w.word.is_empty() => {
                    w.in_comment = true;
                    w.index += 1;
                    continue;
                }
                '\'' => {
                    w.single = true;
                    w.word.clear();
                    w.index += 1;
                    continue;
                }
                '"' => {
                    w.double = true;
                    w.word.clear();
                    w.index += 1;
                    continue;
                }
                '$' if chars.get(w.index + 1) == Some(&'$') => {
                    w.index += 2;
                    continue;
                }
                '$' if chars.get(w.index + 1) == Some(&'\'') => {
                    w.ansi_single = true;
                    w.word.clear();
                    w.index += 2;
                    continue;
                }
                '$' if chars.get(w.index + 1) == Some(&'{') => {
                    // parse_matched_pair ('{', '}') consumes the body at
                    // the word level; an unclosed body is the close-char
                    // family's `}' EOF, not this walk's claim.
                    let mut body = BracedUnitScan::new(w.index + 1);
                    if !body.advance(chars) {
                        if clean {
                            self.checkpoint = w;
                            self.open_brace = Some(body);
                        }
                        return None;
                    }
                    w.line += body.newlines;
                    w.index = body.pos;
                    w.word.clear();
                    continue;
                }
                '$' if chars.get(w.index + 1) == Some(&'[') => {
                    // The `$[...]` legacy-arithmetic body is a grouping
                    // scan of its own (parse.y:5527); its EOF belongs to
                    // the dollar-bracket family.
                    {
                        let end = dollar_word_group_len(chars, w.index + 1, '[', ']')?;
                        w.line += chars[w.index..end].iter().filter(|c| **c == '\n').count();
                        w.index = end;
                        w.word.clear();
                        continue;
                    }
                }
                '$' if chars.get(w.index + 1) == Some(&'(') => {
                    // Command-substitution body: skip the balanced unit.
                    // An unclosed one falls through as word text so a
                    // group inside the body still meets the arm above —
                    // the body's own word read owns that EOF.
                    if let Some(end) = skip_parenthesized_unit_corrected(chars, w.index + 1) {
                        w.line += chars[w.index..end].iter().filter(|c| **c == '\n').count();
                        w.index = end;
                        w.word.clear();
                        continue;
                    }
                    clean = false;
                }
                '`' => {
                    // Old-style substitution: skip the balanced unit; an
                    // unclosed one is the backquote family's own EOF.
                    {
                        let end = skip_backtick_corrected(chars, w.index)?;
                        w.line += chars[w.index..end].iter().filter(|c| **c == '\n').count();
                        w.index = end;
                        w.word.clear();
                        continue;
                    }
                }
                '\n' => {
                    w.line += 1;
                    w.command_position = true;
                    w.word.clear();
                    w.element_start = false;
                    w.extglob = shopt_line_sets_extglob(&chars[w.line_start..w.index], w.extglob);
                    w.line_start = w.index + 1;
                    w.seg_start = w.index + 1;
                    w.index += 1;
                    if clean {
                        self.checkpoint.clone_from(&w);
                    }
                    continue;
                }
                ';' | '&' | '|' => {
                    // A completed command at the boundary: GNU executes
                    // it before reading the next, so a `shopt` flip in
                    // the segment just ended applies from here on.
                    w.extglob = shopt_line_sets_extglob(&chars[w.seg_start..w.index], w.extglob);
                    w.seg_start = w.index + 1;
                    w.command_position = true;
                    w.word.clear();
                    w.element_start = false;
                    w.index += 1;
                    continue;
                }
                '<' | '>' => {
                    w.word.clear();
                    w.index += 1;
                    continue;
                }
                '{' | '}' => {
                    w.command_position = true;
                    w.word.clear();
                    w.element_start = false;
                    w.index += 1;
                    continue;
                }
                '[' if (word_at_command_position(w.command_position, &w.word)
                    || (w.compassign_depth > 0 && w.element_start && w.word.is_empty()))
                    && !w.in_cond =>
                {
                    // parse_matched_pair ('[', ']'): the span is word
                    // data (parse.y:5635-5651). An unclosed span is the
                    // subscript family's own EOF — do not claim.
                    {
                        let len = arraysub_span_len(&chars[w.index..])?;
                        w.line += chars[w.index..w.index + len]
                            .iter()
                            .filter(|c| **c == '\n')
                            .count();
                        w.index += len;
                        w.word.clear();
                        w.element_start = false;
                        w.command_position = false;
                        continue;
                    }
                }
                '(' => {
                    // `name=(` opens a compound-assignment list; any
                    // other `(` is a subshell/grouping whose body starts
                    // a fresh command position.
                    if word_is_assignment_list_opener(&w.word) {
                        w.compassign_depth += 1;
                        w.element_start = true;
                    } else if w.compassign_depth > 0 {
                        w.compassign_depth += 1;
                    } else {
                        w.command_position = true;
                    }
                    w.word.clear();
                    w.index += 1;
                    continue;
                }
                ')' => {
                    if w.compassign_depth > 0 {
                        w.compassign_depth -= 1;
                    } else {
                        w.command_position = true;
                    }
                    w.element_start = false;
                    w.word.clear();
                    w.index += 1;
                    continue;
                }
                _ => {}
            }
            if ch.is_whitespace() {
                // `if`, `then`, `while`, ... keep the next word in
                // command position — but only when they themselves stood
                // at command position; a command word like `echo` ends
                // it (the subscript walk's whitespace rule).
                if !w.word.is_empty() {
                    w.command_position =
                        w.command_position && is_command_position_boundary(&w.word);
                }
                w.word.clear();
                if w.compassign_depth > 0 {
                    w.element_start = true;
                }
                w.index += 1;
                continue;
            }
            w.word.push(ch);
            w.index += 1;
        }
        None
    }
}

pub(super) fn unclosed_array_subscript_walk(
    input: &str,
    quote_aware: bool,
    extglob_seed: bool,
) -> Option<(usize, char, usize, bool)> {
    let chars: Vec<char> = input.chars().collect();
    let mut index = 0usize;
    let mut single = false;
    let mut double = false;
    let mut ansi_single = false;
    let mut escaped = false;
    let mut in_comment = false;
    // Command-position tracking (parse.y:5899 assignment_acceptable): true
    // at input start, after a separator/operator or `('/`{', and after the
    // reserved words that may be followed by a command.
    let mut command_position = true;
    let mut word = String::new();
    // Compound-assignment `name=( ... )` depth (PST_COMPASSIGN); at element
    // start (right after `(` or whitespace inside the list) a `[` opens a
    // subscript with no identifier prefix needed.
    let mut compassign_depth = 0usize;
    let mut element_start = false;
    let mut line = 1usize;
    // Runtime `extended_glob` mirror (rubash#317). GNU parses scripts
    // incrementally — each command is executed before the next line is
    // read — so a bare top-level `shopt -s extglob` has already run by the
    // time a later `+(a|b[)*` word is parsed (parse.y:5466 gates the group
    // consumption on the live `extended_glob`). Track those commands so
    // extglob pattern groups are consumed as word units, exactly like
    // read_token_word does.
    // Seeding policy (rubash#2680 + rubash#3229, merged): the caller
    // supplies the gate in effect when the walk's unit STARTED. The
    // unseeded entry points pass the live parse gate
    // (`crate::lexer::parse_extended_glob()`): a `shopt` executed by an
    // earlier reader unit is not textually present in this unit, and
    // seeding `false` made the walk claim a `[` inside a live extglob
    // group as a subscript, pre-empting the close-char route's `)'
    // verdict for the unclosed group (rubash#2680; gathered groups pin
    // the gate to their entry value for the unit's re-lex,
    // rubash#3205, so the live gate IS the entry gate there). The
    // seeded entry point passes the reader's EXECUTED gate state
    // instead (rubash#3229): in a grouped run the executed `shopt`
    // lives in an earlier, already-executed group, so neither this
    // unit's text nor the parse-time gate can show it live. Textual
    // `shopt` lines inside the unit keep flipping the mirror per line
    // below.
    let mut extglob = extglob_seed;
    let mut line_start = 0usize;

    while index < chars.len() {
        let ch = chars[index];
        if in_comment {
            if ch == '\n' {
                in_comment = false;
                line += 1;
                command_position = true;
                word.clear();
                // rubash#3904 (A13): a newline inside a compound
                // assignment ends the current element -- the next `[`
                // with an empty word is an element start (token_index
                // == 0 && PST_COMPASSIGN, parse.y:5638), exactly like
                // after a space (`v=(a\n[1` reports `]` at line 2).
                element_start = compassign_depth > 0;
                extglob = shopt_line_sets_extglob(&chars[line_start..index], extglob);
                line_start = index + 1;
            }
            index += 1;
            continue;
        }
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        if ansi_single {
            if ch == '\\' {
                escaped = true;
            } else if ch == '\'' {
                ansi_single = false;
            }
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
        if double {
            // GNU parse.y:3877 parse_matched_pair quote recursion
            // (parse.y:4044-4051) + parse_dollar_word (parse.y:4158-4168):
            // inside double quotes `$(...)`, `${...}` and `` `...` `` stay
            // grouping constructs scanned by recursive matched-pair calls
            // with FRESH quote state — an inner `"` never closes the outer
            // `"` (issue #1335 Cylon.sh `x="$(printf "a[")"` died as a
            // phantom `]`-EOF: the inner quote flipped this flag, `a`
            // became a command-position identifier word, and `[` opened a
            // subscript hunt). Skip them as balanced units; anything else
            // keeps the literal handling below. Unclosed units fall through
            // to it, exactly like the top-level `$()` arm does.
            if ch == '$' && chars.get(index + 1) == Some(&'(') {
                if let Some(end) = skip_parenthesized_unit_corrected(&chars, index + 1) {
                    line += chars[index..end].iter().filter(|c| **c == '\n').count();
                    index = end;
                    continue;
                }
            } else if ch == '$' && chars.get(index + 1) == Some(&'{') {
                let (end, newlines, closed) = skip_braced_unit_scan(&chars, index + 1);
                if closed {
                    line += newlines;
                    index = end;
                    continue;
                }
            } else if ch == '`' {
                if let Some(end) = skip_backtick_corrected(&chars, index) {
                    line += chars[index..end].iter().filter(|c| **c == '\n').count();
                    index = end;
                    continue;
                }
            }
            if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                double = false;
            }
            index += 1;
            continue;
        }
        // perf19: top-level heredoc — the body is raw text (GNU
        // make_cmd.c:512 make_here_document reads it line by line with no
        // subscript state; parse.y:3120 gather_here_documents,
        // parse.y:3557 read_token stream past the terminator), so the
        // body's `[`/`]`/parens never feed this scan. Same arm as the
        // parked subscript scan; the jumped newlines still advance the
        // diagnostic line counter.
        if ch == '<' && chars.get(index + 1) == Some(&'<') && chars.get(index + 2) != Some(&'<') {
            if let Some((next, _terminator_found)) =
                crate::lexer::heredoc_scan::skip_heredoc_top_level(&chars, index)
            {
                let jumped = chars[index..next].iter().filter(|c| **c == '\n').count();
                line += jumped;
                command_position = true;
                word.clear();
                element_start = false;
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
                escaped = true;
                word.clear();
                index += 1;
                continue;
            }
            '#' if word.is_empty() => {
                in_comment = true;
                index += 1;
                continue;
            }
            '\'' => {
                single = true;
                word.clear();
                index += 1;
                continue;
            }
            '"' => {
                double = true;
                word.clear();
                index += 1;
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'$') => {
                index += 2;
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'\'') => {
                ansi_single = true;
                word.clear();
                index += 2;
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'{') => {
                // GNU parse.y:3877 read_token_word: the `${` construct's body
                // is consumed by parse_matched_pair ('{', '}') at the word
                // level — a `[` inside is parameter-body text and never opens
                // the P_ARRAYSUB subscript hunt (parse.y:5635 runs only for a
                // bare-word subscript). The `{` arm below used to reset the
                // command position mid-word, so `echo ${x[}` opened a
                // subscript hunt at `x[` and died at PARSE time with
                // `unexpected EOF while looking for matching `]'' where GNU
                // parses the word fine and defers the malformed body to the
                // expansion, which reports `${x[}: bad substitution`
                // (rubash#532). An UNCLOSED `${` falls out of the skip with
                // the subscript hunt untouched: the generic close-char scan
                // then owns the `}` EOF, exactly like `echo ${x`.
                // The unit scan is skip_braced_unit_scan (shared with the
                // double-quote arm above); an unclosed body scans to the
                // buffer end here, preserving the old fall-through.
                let (end, newlines, _) = skip_braced_unit_scan(&chars, index + 1);
                line += newlines;
                index = end;
                word.clear();
                continue;
            }
            _ => {}
        }
        if ch.is_whitespace() {
            if ch == '\n' {
                line += 1;
                command_position = true;
                word.clear();
                // rubash#3904 (A13): same element-start rule as the
                // comment-newline arm above -- a newline inside a
                // compound assignment ends the current element.
                element_start = compassign_depth > 0;
                extglob = shopt_line_sets_extglob(&chars[line_start..index], extglob);
                line_start = index + 1;
            } else {
                // `if`, `then`, `while`, ... keep the next word in command
                // position — but only when they themselves stood at command
                // position (`echo if a[b` keeps `a` an argument); a command
                // word like `echo` ends it. Whitespace directly after a
                // delimiter (`; `) keeps the delimiter's decision.
                if !word.is_empty() {
                    command_position = command_position && is_command_position_boundary(&word);
                }
                word.clear();
                if compassign_depth > 0 {
                    element_start = true;
                }
            }
            index += 1;
            continue;
        }
        // GNU parse.y:5464-5490 (read_token_word): while `extended_glob`
        // is live, a PATTERN_CHAR (`@*+?!`, syntax.h:90) immediately
        // followed by `(` hands the whole balanced group to
        // parse_matched_pair and appends it to the token verbatim — the
        // body's `[`, `|`, `(`, `)` never participate in token-level
        // decisions. Mirror that here so `echo +(a|b[)*` (rubash#317) is
        // not misread as a top-level `|` + `b[` subscript hunt. An
        // unbalanced group is a `)`-shaped EOF error owned by the generic
        // close-char scan, not a `]` error — bail out to it.
        if extglob
            && matches!(ch, '@' | '*' | '+' | '?' | '!')
            && chars.get(index + 1) == Some(&'(')
        {
            {
                let end = skip_extglob_group_chars(&chars, index + 1)?;
                word.push(ch);
                word.push('(');
                index = end;
                continue;
            }
        }
        // `[` opens a subscript when the word prefix is a pure shell
        // identifier at command position (parse.y:5637), or we are at
        // element start inside a compound assignment (parse.y:5638,
        // token_index == 0 && PST_COMPASSIGN).
        // rubash#3904 (A13): the command-position disjunct never fires
        // inside a compound assignment. parse_compound_assignment's token
        // loop (parse.y:7104-7169) reads each element with read_token, so
        // last_read_token at a `[` is the previous element WORD, never
        // assignment_acceptable (parse.y:3163) -- a `[` after a non-empty
        // word fragment (`v=(a[1`) is literal word text, and EOF falls
        // through to the loop's own `)' report (parse.y:7151-7152). The
        // walk's command_position stays true from input start through
        // the `name=(` opener, so without this gate `a[` looked like a
        // command-position identifier and opened a phantom `]` hunt.
        if ch == '['
            && ((command_position && is_pure_identifier(&word) && compassign_depth == 0)
                || (compassign_depth > 0 && element_start && word.is_empty()))
        {
            // parse_matched_pair ('[', ']'): quote/escape aware, nested
            // `[ ... ]` pairs nest, newlines are consumed by the scan.
            let mut depth = 1usize;
            let mut scan = index + 1;
            let mut scan_line = line;
            let mut q_single = false;
            let mut q_double = false;
            let mut q_ansi = false;
            let mut q_escaped = false;
            let mut quote_line = line;
            while scan < chars.len() {
                let c = chars[scan];
                if c == '\n' {
                    scan_line += 1;
                }
                if q_escaped {
                    q_escaped = false;
                    scan += 1;
                    continue;
                }
                if q_single || q_ansi {
                    // parse.y:3990-3995: inside a `'`-pair a backslash is
                    // literal data; only the closing `'` ends the recursion
                    // (P_ALLOWESC handles `\'` inside `$'...')`.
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
                    '\'' => {
                        q_single = true;
                        quote_line = scan_line;
                    }
                    '"' => {
                        q_double = true;
                        quote_line = scan_line;
                    }
                    '$' if chars.get(scan + 1) == Some(&'$') => {
                        scan += 1;
                    }
                    '$' if chars.get(scan + 1) == Some(&'\'') => {
                        q_ansi = true;
                        quote_line = scan_line;
                        scan += 1;
                    }
                    // parse.y:4140-4141: inside the P_ARRAYSUB matched pair a
                    // `$(`/`${` after `$` (LEX_WASDOL) takes the
                    // parse_dollar_word route — the inner construct has its
                    // own scan, so a `]` inside it never closes the
                    // subscript, and an EOF inside it produces the INNER
                    // construct's diagnostic (`v[a=$(x` reports `)' at the
                    // EOF line, not `]' at the `[` line; `v[a=$(x])z` keeps
                    // its `]' because the comsub is balanced). A closed unit
                    // is skipped atomically; an unclosed one defers the
                    // verdict to the generic close-char scan which names the
                    // innermost pending construct.
                    '$' if chars.get(scan + 1) == Some(&'(') => {
                        let end = skip_parenthesized_unit_corrected(&chars, scan + 1)?;
                        scan_line += chars[scan..end].iter().filter(|c| **c == '\n').count();
                        scan = end;
                        continue;
                    }
                    '$' if chars.get(scan + 1) == Some(&'{') => {
                        let (end, newlines, closed) = skip_braced_unit_scan(&chars, scan + 1);
                        if closed {
                            scan_line += newlines;
                            scan = end;
                            continue;
                        }
                        return None;
                    }
                    '`' => {
                        let end = skip_backtick_corrected(&chars, scan)?;
                        scan_line += chars[scan..end].iter().filter(|c| **c == '\n').count();
                        scan = end;
                        continue;
                    }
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
                // EOF inside the subscript: report at the `[` line
                // (parse.y:3906 start_lineno), with the compound-assignment
                // context deciding the exit status (1 inside `name=(`).
                if quote_aware && (q_single || q_double || q_ansi) {
                    // parse.y:4040-4051: the unterminated quote's own
                    // parse_matched_pair recursion hit EOF first — its
                    // closer (the quote char) and its start_lineno (the
                    // quote's open line) own the report. The prefix cut
                    // still uses the `[` line: no complete command exists
                    // after the construct opened.
                    return Some((
                        quote_line,
                        if q_double { '"' } else { '\'' },
                        line,
                        compassign_depth > 0,
                    ));
                }
                return Some((line, ']', line, compassign_depth > 0));
            }
            index = scan + 1;
            word.clear();
            element_start = false;
            command_position = false;
            continue;
        }
        if ch == '(' {
            // GNU read_token hands a `((` at a command position (empty word)
            // to parse_dparen (parse.y:3726-3733) -> parse_arith_cmd, whose
            // P_ARITH matched-pair scan consumes the balanced body as ONE
            // arithmetic token when the next character is `)` (parse.y:4976)
            // — a `[` inside that body is plain arith data (no P_ARRAYSUB
            // scan ever runs there), so the subscript walk must not look
            // inside (`((a[b))` parses and the EVALUATOR reports
            // `a[b' with status 1, rubash#390 q1 probes k1/k2). A `((`
            // whose group is not followed by `)` is the nested-subshell
            // reinterpretation: fall through to the ordinary `(' handling
            // (its pushed body re-lexes to the same text shape).
            if word.is_empty() && command_position && chars.get(index + 1) == Some(&'(') {
                if let Some(close) = paren_group_close(&chars, index + 2) {
                    if chars.get(close + 1) == Some(&')') {
                        index = close + 2;
                        word.clear();
                        element_start = false;
                        command_position = false;
                        continue;
                    }
                }
            }
            // A `(` directly after a word-final PATTERN_CHAR (`@*+?!`,
            // syntax.h:90-92) is an extglob group opener, never a
            // subshell boundary: GNU read_token_word hands the whole
            // balanced group to parse_matched_pair whenever
            // extended_glob is live (parse.y:5466-5489), and with
            // extglob off the `(` is a syntax-error token — in neither
            // case does the text after it start a command position
            // whose identifier could open a P_ARRAYSUB hunt. The
            // extglob arm above only fires while this walk's
            // text-derived mirror is on; a `shopt -s extglob` that
            // already executed in an earlier source group is invisible
            // to it (scripts run group-by-group), so without the same
            // consumption here `@(a[b)` misreports a `]` EOF
            // (rubash#3208). Consume the balanced group exactly like
            // the extglob arm — the body's `[`/`|`/`(` never feed
            // token-level decisions; an unbalanced group is a
            // `)`-shaped EOF owned by the generic close-char scan, so
            // bail out to it. Exception: a word that is exactly `!` at
            // command position is the negation keyword — its `(` really
            // is a subshell opener, and a genuinely unclosed subscript
            // inside (`!(a[1)`) still reports `]`.
            if matches!(word.chars().last(), Some('@' | '*' | '+' | '?' | '!'))
                && !(word == "!" && command_position)
            {
                {
                    let end = skip_extglob_group_chars(&chars, index)?;
                    word.push('(');
                    index = end;
                    continue;
                }
            }
            // `name=(` opens a compound-assignment list; any other `(` is a
            // subshell/grouping whose body starts a fresh command position.
            if word.ends_with('=') {
                compassign_depth += 1;
                element_start = true;
            } else {
                command_position = true;
            }
            word.clear();
            index += 1;
            continue;
        }
        if ch == ')' {
            compassign_depth = compassign_depth.saturating_sub(1);
            element_start = false;
            command_position = true;
            word.clear();
            index += 1;
            continue;
        }
        // LEX_WASDOL note (parse.y:4126, #551 C3): a `{` whose word prefix
        // ends in `$` is the `${` opener — but that shape never reaches this
        // point: the `'$'` arm in the match above consumes `${...}`
        // atomically (an unterminated body scans to the buffer end), and
        // every path that skips the match clears `word`. A bare `{` here is
        // word/delimiter text. (The former arm was born dead in 2183fc9c and
        // also violated the chars-API contract — `scan_braced_parameter_*`
        // requires `${` at slice[0..2], never a bare `{`.)
        if matches!(ch, ';' | '&' | '|' | '{' | '}') {
            command_position = true;
            word.clear();
            element_start = false;
            index += 1;
            continue;
        }
        if ch == '`' {
            let mut scan = index + 1;
            while scan < chars.len() && chars[scan] != '`' {
                if chars[scan] == '\\' {
                    scan += 1;
                }
                scan += 1;
            }
            index = (scan + 1).min(chars.len());
            word.clear();
            continue;
        }
        if ch == '$' && chars.get(index + 1) == Some(&'(') {
            // Command-substitution body: its internals own their scans in
            // the recursive parse; skip the balanced unit.
            if let Some(end) = skip_parenthesized_unit_corrected(&chars, index + 1) {
                index = end;
                word.clear();
                continue;
            }
        }
        word.push(ch);
        index += 1;
    }
    None
}

pub(super) fn is_pure_identifier(word: &str) -> bool {
    !word.is_empty()
        && word
            .chars()
            .all(|ch| ch == '_' || ch.is_ascii_alphanumeric())
}
