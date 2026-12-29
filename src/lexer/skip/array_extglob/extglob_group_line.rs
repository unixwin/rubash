//! Unclosed extglob group line scanner (`unclosed_extglob_group_line`).

use super::*;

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
