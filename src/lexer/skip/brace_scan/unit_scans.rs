use super::*;

/// Scan a `$((...))` arithmetic substitution starting just after `$((`
/// (i.e. at `start`), returning the index past the closing `))` or `None`.
pub(crate) fn skip_arith_substitution_corrected(chars: &[char], mut index: usize) -> Option<usize> {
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

/// Scan a backtick command substitution starting at the opening backtick,
/// returning the index past the closing backtick or `None`.
pub(crate) fn skip_backtick_corrected(chars: &[char], mut index: usize) -> Option<usize> {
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

/// Balanced `${...}` unit scan starting at the opening `{` (the character
/// right after `$`). Returns `(end, newlines, closed)`: the index past the
/// matching `}` (the buffer end when unclosed), the newline count inside the
/// scanned span, and whether the unit closed. Quote/escape/nesting handling
/// is the walk's top-level `${` arm below (GNU parse.y:3877
/// parse_matched_pair ('{', '}', P_FIRSTCLOSE|P_DOLBRACE)).
pub fn skip_braced_unit_scan(chars: &[char], open: usize) -> (usize, usize, bool) {
    let mut scan = BracedUnitScan::new(open);
    let closed = scan.advance(chars);
    let end = if closed { scan.pos } else { chars.len() };
    (end, scan.newlines, closed)
}

/// [`skip_braced_unit_scan`] as a state machine that can be resumed when the
/// buffer grows by appends: GNU reads the body once (parse.y:3877), so an
/// open `${` must not be re-read from its start after every added line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct BracedUnitScan {
    /// Next unread char; past the closing `}` once closed.
    pub(crate) pos: usize,
    pub(crate) newlines: usize,
    depth: usize,
    single: bool,
    double: bool,
    ansi: bool,
    escaped: bool,
}

impl BracedUnitScan {
    pub(crate) fn new(open: usize) -> Self {
        Self {
            pos: open + 1,
            newlines: 0,
            depth: 1,
            single: false,
            double: false,
            ansi: false,
            escaped: false,
        }
    }

    /// Read on to the closing `}` (true) or the buffer end (false). A `$`
    /// that ends the buffer stays unread: its meaning depends on the next
    /// char.
    pub(crate) fn advance(&mut self, chars: &[char]) -> bool {
        while self.pos < chars.len() {
            let c = chars[self.pos];
            let plain = !(self.escaped || self.ansi || self.single || self.double);
            if plain && c == '$' && self.pos + 1 == chars.len() {
                return false;
            }
            if c == '\n' {
                self.newlines += 1;
            }
            self.pos += 1;
            if self.escaped {
                self.escaped = false;
            } else if self.ansi {
                if c == '\\' {
                    self.escaped = true;
                } else if c == '\'' {
                    self.ansi = false;
                }
            } else if self.single {
                if c == '\'' {
                    self.single = false;
                }
            } else if self.double {
                if c == '\\' {
                    self.escaped = true;
                } else if c == '"' {
                    self.double = false;
                }
            } else {
                match c {
                    '\\' => self.escaped = true,
                    '\'' => self.single = true,
                    '"' => self.double = true,
                    '$' if chars.get(self.pos) == Some(&'$') => self.pos += 1,
                    '$' if chars.get(self.pos) == Some(&'\'') => {
                        self.ansi = true;
                        self.pos += 1;
                    }
                    '{' => self.depth += 1,
                    '}' => {
                        self.depth -= 1;
                        if self.depth == 0 {
                            return true;
                        }
                    }
                    _ => {}
                }
            }
        }
        false
    }
}

/// Standalone corrected `skip_parenthesized_unit`: given the char slice and
/// the index of the opening `(` (the one right after `$`), return the index
/// past the matching `)` or `None` if unbalanced.  Uses the corrected
/// `update_command_substitution_case_depth` / `case_pattern_starts_with_esac_rest`.
pub(crate) fn skip_parenthesized_unit_corrected(chars: &[char], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut index = open;
    let mut single = false;
    let mut double = false;
    let mut case_depth = 0usize;
    let mut word = String::new();
    let mut word_boundary = true;
    let mut current_word_boundary = true;
    let mut parameter_depth = 0usize;
    // `case WORD in' chain tracker (GNU special_case_tokens,
    // parse.y:3369-3386 + 3433-3441) — see
    // update_command_substitution_case_depth.
    let mut case_in_stage = 0u8;
    let mut case_pattern_region = false;
    // rubash#2784: has any pattern content been seen since the current
    // pattern list was armed (`in`, or a `;;`-family re-arm)? GNU
    // parse_comsub (parse.y:4451) PARSES the body, so a `)` that
    // arrives while the case preamble is unfinished (no `in` yet, or
    // `in` with no pattern read) is rejected BY THE BODY PARSER at
    // that paren — the extractor must therefore treat it as the
    // substitution's closer and hand the body over, not swallow it
    // as case syntax and run to EOF.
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
    // rubash#3306: paren depth opened inside a case context while the
    // pattern region is disarmed (clause body or `case … in`
    // preamble) — GNU's `)` is the substitution's shell_eof_token
    // only at body paren depth zero (parse.y:4519-4521).
    let mut case_body_paren_depth = 0usize;
    // rubash#3306: a `;;`/`;&`/`;;&` seen while the pattern region
    // is armed is fatal in GNU's grammar — the clause terminator
    // is only legal after a clause BODY. Once seen the case can
    // never complete, so the next top-level `)` closes the
    // substitution for the body parser's verdict.
    let mut case_clause_terminator_in_pattern = false;
    // rubash#380: previous significant unquoted char fed to the case
    // word machine (the `esac` previous-token witness,
    // parse.y:3181/3183).
    let mut prev_sig: Option<char> = None;
    // GNU read_token (parse.y:3630-3643): `#` introduces a comment only at
    // a token boundary — after whitespace, a separator (`;&|()<>`), or at
    // the start. `word.is_empty()` alone is wrong: `$`, quotes and
    // other non-alphanumeric word characters never reach `word`, so
    // `$(echo $#)` and `$(echo 'a'#b)` would misread `#` as a comment.
    let mut token_boundary = true;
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
        // BEFORE the `<<` heredoc arm: otherwise the second `<` of `<<<`
        // reads as `<<` and the heredoc delimiter scan swallows the
        // here-string word and the closing `)` to EOF, misreporting the
        // substitution as unbalanced (rubash#168).
        if ch == '<' && chars.get(index + 1) == Some(&'<') && chars.get(index + 2) == Some(&'<') {
            index += 3;
            token_boundary = true;
            continue;
        }
        if ch == '<' && chars.get(index + 1) == Some(&'<') && chars.get(index + 2) != Some(&'<') {
            let (next, _closes) =
                crate::lexer::heredoc_scan::skip_heredoc_in_chars_with_closure(chars, index);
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
        // The machine's only lookahead need is the char right after a `;`
        // (is this `;;`/`;&`, the pattern-list re-arm of parse.y:3710/3759)
        // — one indexed get, never a suffix materialization (the per-char
        // collect this replaces was O(span^2), rubash#241; the esac arm
        // has used the backward prev_sig witness since rubash#380).
        let next = chars.get(index + 1).copied();
        // rubash#3307: pre-update snapshots for the close arm's
        // reclassification predicate (mirror of the gate's snapshot idiom
        // in unclosed_input_close_char_posix).
        let region_before = case_pattern_region;
        let content_before = case_pattern_content;
        let opener_depth_before = case_pattern_opener_depth;
        update_command_substitution_case_depth(
            ch,
            false,
            false,
            &mut word,
            &mut case_depth,
            &mut word_boundary,
            &mut current_word_boundary,
            next,
            &mut case_in_stage,
            &mut case_pattern_region,
            prev_sig,
        );
        if esac_prev_token_char(ch) {
            // The opening `(` at `index == open` belongs to the construct,
            // not the body — GNU's last_read_token inside the body never
            // sees it (skip_cmd_subst enters past `$(` and cannot).
            if index > open {
                prev_sig = Some(ch);
            }
        }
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
                ';' => {
                    // rubash#3306: `;;`/`;&`/`;;&` while the pattern
                    // region is armed is a clause terminator in
                    // pattern position — fatal in GNU's grammar.
                    if case_pattern_paren_depth == 0 && matches!(next, Some(';') | Some('&')) {
                        case_clause_terminator_in_pattern = true;
                    }
                }
                ch if ch.is_whitespace() => {}
                _ => case_pattern_content = true,
            }
        }
        // rubash#2784 pattern-content witness (see the declaration):
        // a `;;`-family re-arm starts a fresh list; any other
        // non-whitespace char (or an in-progress pattern word) while
        // the region is armed is pattern content.
        if case_depth == 0
            || (ch == ';' && matches!(next, Some(';') | Some('&')) && case_pattern_region)
        {
            case_pattern_seen = false;
        } else if case_in_stage == 3
            && case_pattern_region
            && (!word.is_empty() || (!ch.is_whitespace() && ch != ')'))
        {
            case_pattern_seen = true;
        }
        match ch {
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
                if let Some(end) = skip_backtick_corrected(chars, index) {
                    index = end;
                    token_boundary = false;
                    continue;
                }
            }
            '$' if chars.get(index + 1) == Some(&'{')
                && chars
                    .get(index + 2)
                    .copied()
                    .is_some_and(crate::lexer::is_funsub_char) =>
            {
                // GNU read_token_word (parse.y:5506-5509 -> parse_comsub):
                // consume nested `${ ... }' funsubs atomically so their
                // inner `case`/`in`/`)`/`;;`/`esac` never touch the outer
                // `$(...)` case tracker.
                if let Some(end) = crate::lexer::alias_stream::skip_funsub_body(chars, index + 1) {
                    word.push('\u{1}');
                    index = end;
                    token_boundary = false;
                    continue;
                }
                return None;
            }
            '$' if chars.get(index + 1) == Some(&'$') => {
                index += 2;
                token_boundary = false;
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
                    // GNU parse.y:4463-4470 (parse_comsub peeks `$((` and
                    // hands the WHOLE construct to the P_ARITH matched-pair
                    // scan when parse_arith_cmd's verdict (parse.y:4970)
                    // says arithmetic): a classified-arithmetic unit is
                    // consumed by the arithmetic span scan only. The
                    // unclassified unit scan below falls back to THIS scan
                    // when the unit scan declines, and a `$((` re-entering
                    // here as command text lets the unit scan's heredoc arm
                    // read a shift `<<` as a here-document start and
                    // swallow the closing `))` (rubash#2930).
                    if super::dollar_double_paren_is_arithmetic(
                        &chars[index + 1..].iter().collect::<String>(),
                    ) {
                        if let Some(end) = skip_arith_substitution_corrected(chars, index + 3) {
                            index = end;
                            token_boundary = false;
                            continue;
                        }
                    } else if let Some(end) = skip_parenthesized_unit_corrected(chars, index + 1) {
                        index = end;
                        token_boundary = false;
                        continue;
                    }
                } else if let Some(end) = skip_parenthesized_unit_corrected(chars, index + 1) {
                    index = end;
                    token_boundary = false;
                    continue;
                }
            }
            '(' if case_depth == 0 => depth += 1,
            // rubash#2784: a `)` while a case preamble is unfinished
            // (subject/`in` still pending, or `in` read but no pattern
            // seen) is NOT case syntax — it closes this substitution
            // and the body parser rejects the body at it, exactly like
            // GNU parse_comsub (parse.y:4451).
            // rubash#3307: or while the armed pattern region has no
            // content yet (the gate's reclassification predicate); a
            // pending opener owns the `)` instead.
            // rubash#3306: or at body paren depth zero with the
            // pattern region disarmed (a clause body or the
            // `case … in` preamble — GNU's shell_eof_token,
            // parse.y:4519-4521), or inside a case already doomed
            // by a pattern-position clause terminator.
            ')' if (case_depth == 0
                || (matches!(case_in_stage, 1 | 2) && case_body_paren_depth == 0)
                || (case_in_stage == 3 && !case_pattern_seen)
                || (region_before && !content_before)
                || (case_depth > 0
                    && case_body_paren_depth == 0
                    && (!region_before || case_clause_terminator_in_pattern)))
                && opener_depth_before == 0 =>
            {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(index + 1);
                }
            }
            '(' if case_depth > 0 && !region_before => {
                case_body_paren_depth += 1;
            }
            ')' if case_depth > 0 && !region_before => {
                case_body_paren_depth = case_body_paren_depth.saturating_sub(1);
            }
            _ => {}
        }
        token_boundary =
            ch.is_whitespace() || matches!(ch, ';' | '&' | '|' | '(' | ')' | '<' | '>');
        index += 1;
    }
    None
}
