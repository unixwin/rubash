use super::brace_scan_cache::{BraceScanCache, BraceScanEntry, BraceScanResume};
use super::dolbrace::{scan_braced_parameter, BraceContext, DolbraceState};
use super::scanner::Lexer;

mod array_extglob;
mod brace_scan;
mod brace_skip;
mod braced_param;
mod dollar_bracket;

use brace_scan::{
    brace_close_acceptable_word, brace_close_followed_by_reserved_word,
    update_brace_group_case_depth, SkipBraceScan,
};

pub(crate) use array_extglob::ExtglobScan;
pub(crate) use array_extglob::{
    arraysub_span_len, arraysub_span_len_str, command_substitutions_balanced,
    dollar_double_paren_is_arithmetic, dollar_word_group_len, dparen_arith_group_never_closes,
    dparen_arith_group_open_at_end, dparen_subshell_reparse_compound_eof,
    extglob_pattern_group_len, skip_extglob_group_chars,
};
pub use array_extglob::{
    unclosed_array_subscript_eof, unclosed_array_subscript_eof_seeded,
    unclosed_array_subscript_line, unclosed_comsub_eof_shape, unclosed_extglob_group_line,
    unclosed_funsub_body_start, UnclosedComsubShape,
};
pub use brace_scan::skip_braced_unit_scan;
pub(crate) use brace_scan::BracedUnitScan;
pub(crate) use brace_scan::{
    esac_prev_token_char, skip_arith_substitution_corrected, skip_backtick_corrected,
    skip_parenthesized_unit_corrected, update_command_substitution_case_depth,
};
pub use dollar_bracket::{unclosed_dollar_bracket_eof, DollarBracketEof};

/// How a `{ ... }' brace-group scan ended (see `Lexer::skip_brace`).
pub(super) struct BraceScan {
    /// True when the matching `}' was consumed.
    pub(super) closed: bool,
    /// Byte offset of the first word-initial `#' comment that began at the
    /// group's top level, when the scan ran past one. Everything from that
    /// offset on is comment text, not group text.
    pub(super) comment_start: Option<usize>,
}

impl<'a> Lexer<'a> {
    pub(super) fn skip_cmd_subst(&mut self) {
        let mut depth = 1;
        let mut case_depth = 0usize;
        let mut word = String::new();
        let mut word_boundary = true;
        let mut current_word_boundary = true;
        // `case WORD in' chain tracker (GNU special_case_tokens,
        // parse.y:3369-3386 + 3433-3441) — see
        // update_command_substitution_case_depth.
        let mut case_in_stage = 0u8;
        let mut case_pattern_region = false;
        // rubash#2784: pattern-content witness — mirror of the skip.rs
        // oracle's (see skip_parenthesized_unit_corrected): no pattern
        // seen since the current list was armed means a `)` closes this
        // substitution for the body parser instead of reading as case
        // syntax (GNU parse_comsub, parse.y:4451).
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
        // rubash#3306: paren depth opened inside a case context while
        // the pattern region is disarmed (clause body or `case … in`
        // preamble) — GNU's `)` is the substitution's shell_eof_token
        // only at body paren depth zero (parse.y:4519-4521).
        let mut case_body_paren_depth = 0usize;
        // rubash#3306: a `;;`/`;&`/`;;&` seen while the pattern region
        // is armed is fatal in GNU's grammar — the clause terminator
        // is only legal after a clause BODY. Once seen the case can
        // never complete, so the next top-level `)` closes the
        // substitution for the body parser's verdict.
        let mut case_clause_terminator_in_pattern = false;
        // rubash#380: the last significant unquoted char fed to the case
        // word machine — the previous-token witness for the `esac`
        // pattern-text rule (parse.y:3181/3183).
        let mut prev_sig: Option<char> = None;
        // GNU read_token (parse.y:3630-3643): `#` introduces a comment only
        // at a token boundary — after whitespace, a separator (`;&|()<>`),
        // or at the start. `word.is_empty()` alone is wrong: `$`, quotes and
        // other non-alphanumeric word characters never reach `word`, so
        // `$(echo $#)` and `$(echo 'a'#b)` would misread `#` as a comment.
        let mut token_boundary = true;
        while let Some(c) = self.advance() {
            if c == '\\' {
                // GNU read_token_word: a backslash-quoted character is word
                // text (`\;#` keeps `#` mid-word — comsub1.sub). Only a
                // quoted newline is a line continuation, not word content.
                // Push a placeholder rather than the literal char: `c\ase`
                // is not the `case` reserved word.
                if let Some(next) = self.advance() {
                    if next != '\n' {
                        word.push('\u{1}');
                    }
                }
                token_boundary = false;
                continue;
            }
            if c == '#' && token_boundary {
                while self.peek().is_some_and(|ch| ch != '\n') {
                    self.advance();
                }
                word.clear();
                word_boundary = true;
                current_word_boundary = true;
                token_boundary = true;
                continue;
            }
            let next = self.peek();
            // rubash#3307: pre-update snapshots for the close arm's
            // reclassification predicate (mirror of the gate's snapshot idiom
            // in unclosed_input_close_char_posix).
            let region_before = case_pattern_region;
            let content_before = case_pattern_content;
            let opener_depth_before = case_pattern_opener_depth;
            update_command_substitution_case_depth(
                c,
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
            if esac_prev_token_char(c) {
                prev_sig = Some(c);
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
                match c {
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
                        if !self.input[..self.position - c.len_utf8()].ends_with(';') {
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
                    c if c.is_whitespace() => {}
                    _ => case_pattern_content = true,
                }
            }
            // rubash#2784 pattern-content witness advance (mirror of
            // the oracle's advance in skip_parenthesized_unit_corrected).
            if case_depth == 0
                || (c == ';' && matches!(next, Some(';') | Some('&')) && case_pattern_region)
            {
                case_pattern_seen = false;
            } else if case_in_stage == 3
                && case_pattern_region
                && (!word.is_empty() || (!c.is_whitespace() && c != ')'))
            {
                case_pattern_seen = true;
            }
            match c {
                '`' => {
                    self.skip_backtick();
                    token_boundary = false;
                    continue;
                }
                '(' if case_depth == 0 => depth += 1,
                // rubash#2784: a `)` while a case preamble is
                // unfinished closes this substitution (mirror of the
                // skip.rs oracle arm).
                // rubash#3307: or while the armed pattern region has
                // no content yet (the gate's reclassification
                // predicate); a pending opener owns the `)` instead.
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
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                '(' if case_depth > 0 && !region_before => {
                    case_body_paren_depth += 1;
                }
                ')' if case_depth > 0 && !region_before => {
                    case_body_paren_depth = case_body_paren_depth.saturating_sub(1);
                }
                '$' if self.peek() == Some('$') => {
                    self.advance();
                    word.push('$');
                    token_boundary = false;
                    continue;
                }
                '$' if self.peek() == Some('{') => {
                    // GNU read_token_word (parse.y:5494-5514): `${ ... }'
                    // (funsub via parse_comsub or parameter expansion via
                    // parse_matched_pair) is consumed as one opaque word unit,
                    // with its own parser state (parse.y:4511 clears
                    // PST_CASEPAT) — its inner `case`/`in`/`)`/`;;`/`esac`
                    // must never reach the outer `$(...)` case tracker.
                    self.advance();
                    self.skip_braced(false);
                    word.push('\u{1}');
                    token_boundary = false;
                    continue;
                }
                '$' if self.peek() == Some('\'') => {
                    self.advance();
                    self.skip_ansi_c_single();
                }
                '$' if self.peek() == Some('(') => {
                    // GNU parse.y:4464-4473 (parse_comsub) + parse_matched_pair
                    // (count=1 nesting, parse.y:3898): word-level `$((` is
                    // arithmetic only when the second `('s balanced group
                    // closes right before a `)' (parse_arith_cmd,
                    // parse.y:4970-4996). Otherwise it is a command
                    // substitution of a subshell-or-list (`$(( cmd ) || cmd)`,
                    // nvm.sh:1336) whose body ends at the GROUP match — a
                    // `))`-pair hunt here swallows the rest of the word.
                    // The gate's text must start at the `((` opener (its
                    // documented contract), so the verdict is taken BEFORE
                    // consuming the first `(` — `self.position` still
                    // indexes it here (the token-start site in scanner.rs
                    // passes `start + 1` for the same reason). Evaluating
                    // it on the text at the second `(` makes "arithmetic"
                    // unreachable, and the command-substitution scan's
                    // heredoc arm then misreads a shift `<<` in the body
                    // as a here-document start (rubash#2930).
                    if self.peek_after(1) == Some('(')
                        && dollar_double_paren_is_arithmetic(&self.input[self.position..])
                    {
                        self.advance();
                        self.advance();
                        self.skip_arith_paren();
                    } else {
                        self.advance();
                        self.skip_cmd_subst();
                    }
                }
                '\'' => {
                    self.skip_single();
                }
                '"' => {
                    self.skip_double();
                }
                '<' if self.peek() == Some('<') && self.peek_after(1) == Some('<') => {
                    self.advance();
                    self.advance();
                }
                '<' if self.peek() == Some('<') => {
                    if self.skip_heredoc_in_command_substitution() {
                        break;
                    }
                    // A heredoc terminator ends on its own line, so the next
                    // character begins a fresh token.
                    token_boundary = true;
                    continue;
                }
                _ => {}
            }
            token_boundary =
                c.is_whitespace() || matches!(c, ';' | '&' | '|' | '(' | ')' | '<' | '>');
        }
    }

    pub(super) fn skip_arith_paren(&mut self) {
        let mut depth = 0usize;
        let mut single = false;
        let mut double = false;
        let mut escaped = false;
        while let Some(c) = self.advance() {
            if escaped {
                escaped = false;
                continue;
            }
            if c == '\\' {
                escaped = true;
                continue;
            }
            match c {
                '\'' if !double => single = !single,
                '"' if !single => double = !double,
                '(' if !single && !double => depth += 1,
                ')' if !single && !double && depth > 0 => depth -= 1,
                ')' if !single && !double && self.peek() == Some(')') => {
                    self.advance();
                    break;
                }
                _ => {}
            }
        }
    }

    pub(super) fn skip_arith_bracket(&mut self) {
        let mut depth = 0usize;
        while let Some(c) = self.advance() {
            match c {
                '[' => depth += 1,
                ']' if depth > 0 => depth -= 1,
                ']' => break,
                '\'' => self.skip_single(),
                '"' => self.skip_double(),
                '\\' => {
                    self.advance();
                }
                _ => {}
            }
        }
    }

    pub(super) fn skip_heredoc_in_command_substitution(&mut self) -> bool {
        self.advance();
        let strip_tabs = if self.peek() == Some('-') {
            self.advance();
            true
        } else {
            false
        };
        while self.peek().is_some_and(|ch| matches!(ch, ' ' | '\t')) {
            self.advance();
        }
        let delimiter_start = self.position;
        // GNU read_token_word: quoting inside the delimiter word makes
        // metacharacters literal — `<< ')'` names `)` as the delimiter, so a
        // quoted `)` (or `;`, `|`, `&`) is delimiter text, not the
        // substitution closer (comsub-posix.tests).
        let mut delimiter_single = false;
        let mut delimiter_double = false;
        while let Some(next) = self.peek() {
            match next {
                '\'' if !delimiter_double => delimiter_single = !delimiter_single,
                '"' if !delimiter_single => delimiter_double = !delimiter_double,
                _ if !delimiter_single
                    && !delimiter_double
                    && (next.is_whitespace() || matches!(next, ';' | '|' | '&' | ')')) =>
                {
                    break;
                }
                // A backslash quotes the next delimiter byte (`<<\)` uses a
                // literal `)` delimiter); consume the escape pair as one
                // unit so the quoted `)` is not mistaken for the closer.
                '\\' if !delimiter_single && !delimiter_double && self.peek_after(1).is_some() => {
                    self.advance();
                }
                _ => {}
            }
            self.advance();
        }
        let mut delimiter =
            super::dequote_heredoc_delimiter(&self.input[delimiter_start..self.position]);
        if strip_tabs {
            delimiter = delimiter.trim_start_matches('\t').to_string();
        }
        if delimiter.is_empty() {
            return false;
        }
        let mut header_closes_command_substitution = false;
        while self.peek().is_some_and(|ch| ch != '\n') {
            if self.peek() == Some(')') {
                header_closes_command_substitution = true;
            }
            self.advance();
        }
        if self.peek() == Some('\n') {
            self.advance();
        }

        while !self.at_end() {
            let line_start = self.position;
            while self.peek().is_some_and(|ch| ch != '\n') {
                self.advance();
            }
            let line = &self.input[line_start..self.position];
            let comparable = if strip_tabs {
                line.trim_start_matches('\t')
            } else {
                line
            };
            if comparable
                .strip_suffix(')')
                .is_some_and(|value| value == delimiter)
            {
                let leading_tabs = if strip_tabs {
                    line.chars().take_while(|ch| *ch == '\t').count()
                } else {
                    0
                };
                self.position = line_start + leading_tabs + delimiter.len();
                break;
            }
            if comparable == delimiter {
                if self.peek() == Some('\n') {
                    self.advance();
                }
                break;
            }
            // GNU make_cmd.c:602-611 (PST_EOFTOKEN): a body line that starts
            // with the delimiter and carries `)` later on the line ends the
            // heredoc as if it hit EOF; the rest of the line is pushed back
            // into the parser input, where the `)` then closes the command
            // substitution (`foo=$(cat <<EOF / hi / EOF )`). Resume the span
            // scan at that first `)`.
            if comparable.starts_with(delimiter.as_str()) {
                if let Some(paren) = comparable[delimiter.len()..].find(')') {
                    self.position = line_start + delimiter.len() + paren;
                    break;
                }
            }
            if self.peek() == Some('\n') {
                self.advance();
            }
        }
        header_closes_command_substitution
    }

    pub(super) fn skip_backtick(&mut self) {
        while let Some(c) = self.advance() {
            if c == '`' {
                break;
            } else if c == '\\' {
                self.advance();
            }
        }
    }
    pub(super) fn skip_single(&mut self) {
        while let Some(c) = self.advance() {
            if c == '\'' {
                break;
            }
        }
    }
    pub(super) fn skip_ansi_c_single(&mut self) {
        while let Some(c) = self.advance() {
            if c == '\\' {
                self.advance();
            } else if c == '\'' {
                break;
            }
        }
    }
    pub(super) fn skip_double(&mut self) {
        while let Some(c) = self.advance() {
            if c == '"' {
                break;
            } else if c == '`' {
                self.skip_backtick();
            } else if c == '$' {
                match self.peek() {
                    Some('{') => {
                        self.advance();
                        self.skip_braced(true);
                    }
                    Some('(') => {
                        // Same verdict as skip_cmd_subst's `$((` arm (GNU
                        // parse.y:4464-4473 + parse_arith_cmd parse.y:4970-4996):
                        // no `))`-pair hunt unless the construct closes as
                        // arithmetic — `$(( cmd ) || cmd)` inside dquotes must
                        // not swallow the closing quote and the rest of the word.
                        // The verdict is taken before consuming the first `(`
                        // so the gate sees the text at the `((` opener
                        // (rubash#2930; see skip_cmd_subst's arm).
                        if self.peek_after(1) == Some('(')
                            && dollar_double_paren_is_arithmetic(&self.input[self.position..])
                        {
                            self.advance();
                            self.advance();
                            self.skip_arith_paren();
                        } else {
                            self.advance();
                            self.skip_cmd_subst();
                        }
                    }
                    _ => {}
                }
            } else if c == '\\' {
                self.advance();
            }
        }
    }
}
