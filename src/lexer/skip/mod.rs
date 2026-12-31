use super::brace_scan_cache::{BraceScanCache, BraceScanEntry, BraceScanResume};
use super::dolbrace::{scan_braced_parameter, BraceContext, DolbraceState};
use super::scanner::Lexer;

mod array_extglob;
mod brace_scan;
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
    pub(super) fn skip_braced(&mut self, outer_double_quote: bool) {
        let start = self.position.saturating_sub(2);
        // Bash 5.3 funsub: `${ command; }` / `${|command;}` bodies are
        // command lists parsed by the real parser (parse.y:4451 parse_comsub
        // -> yyparse with DOLBRACE): a `}` only ends the body when it is a
        // LONE WORD in command position — parse.y:3465-3468
        // special_case_tokens returns the `}' token only when
        // reserved_word_acceptable(last_read_token) holds (after `;', `&',
        // `|', a newline, or a closed command construct). A `}` inside a
        // word (`\"}\" in `${ echo \"}\"; }`, `a}b`, `x=}`) is word text, and
        // a `{` opens a brace group only in command position (parse.y:3460;
        // `${ echo {; }` runs `echo {`). Same term model as
        // continuation.rs's funsub delimiter.
        if self.input.get(start + 2..start + 3).is_some_and(|ch| {
            ch.chars()
                .next()
                .and_then(crate::lexer::FunsubKind::from_body_start)
                .is_some()
        }) {
            let mut depth = 1usize;
            let mut single = false;
            let mut double = false;
            let mut escaped = false;
            // Command position: true at body start and after a command
            // terminator (`;` `&` `|` newline) or a closed `{ }` group /
            // `( )` subshell.
            let mut term = true;
            let mut paren_depth = 0usize;
            // Shell_getc token-boundary state for `#` comment recognition
            // (parse.y:3631-3645): true at the body start and after a
            // blank, newline, or operator (`;` `&` `|` `(` `)` `<` `>`);
            // false inside a word. `term` above answers a different
            // question (is `}` a group closer here) — after `echo hi `
            // it is false while a `#` still comments — so the comment arm
            // needs its own state, kept in lockstep with skip_funsub_body's
            // `at_word_start` (#3813) and skip_cmd_subst's token_boundary.
            // Without it an apostrophe inside a comment (`# don't`) opened
            // a phantom single-quote that swallowed the rest of the input
            // (rubash#3823 f1).
            let mut token_boundary = true;
            // parse.y:5899 reserved_word_acceptable is a TOKEN-level
            // predicate: `term` alone sees only the last character class,
            // so a body ending in a compound command spelled by reserved
            // words (`... fi`, `... done`, `... esac`, `... ]]`) or a bare
            // `)` needs the word itself classified — the same tracker
            // extract_funsub_body_tail, skip_funsub_body,
            // db_scan_funsub_body and the continuation.rs funsub
            // delimiters carry (rubash#4017).
            let mut word = crate::lexer::classification::FunsubWordTracker::default();
            while let Some(c) = self.advance() {
                if escaped {
                    escaped = false;
                    token_boundary = false;
                    continue;
                }
                if c == '\\' && !single {
                    escaped = true;
                    // An escape makes the word quoted — never a reserved
                    // word (parse.y:3170 CHECK_FOR_RESERVED_WORD's
                    // `quoted` gate).
                    word.poison(term);
                    if !double {
                        term = false;
                    }
                    token_boundary = false;
                    continue;
                }
                if single {
                    if c == '\'' {
                        single = false;
                    }
                    continue;
                }
                if double {
                    if c == '"' {
                        double = false;
                    }
                    continue;
                }
                // parse.y:3631 shell_getc: `#` at a token start discards to
                // EOL; a quote character inside the comment is inert. The
                // newline itself is left for the next iteration (the
                // `;`/`&`/`|`/`\n` arm), which restores command position.
                if c == '#' && token_boundary {
                    while self.peek().is_some_and(|ch| ch != '\n') {
                        self.advance();
                    }
                    token_boundary = true;
                    continue;
                }
                match c {
                    '$' => {
                        // parse.y:5494 read_token_word (shellexp branch):
                        // `$' followed by `{', `(' or `'' is consumed as ONE
                        // unit at ANY word position — there is no
                        // command-position gate on it, unlike the bare `{'
                        // group opener below. A nested `${ ... }' inside a
                        // funsub body therefore never opens a bare brace
                        // group and its matching `}' never terminates the
                        // body; only a word BEGINNING with `}' does
                        // (parse.y:5400-5416). Without this arm,
                        // `${ echo X${ echo nested; }Y; }' ended the outer
                        // body at the inner funsub's `}' (341bf41b
                        // follow-up; the same rule now lives in the three
                        // sibling funsub scanners).
                        match self.peek() {
                            Some('{') => {
                                self.advance();
                                self.skip_braced(false);
                            }
                            Some('(') => {
                                // Same verdict as skip_cmd_subst's `$((` arm
                                // (GNU parse.y:4464-4473 + parse_arith_cmd
                                // parse.y:4970-4996): a `$(( cmd ) || cmd)`
                                // body is a command substitution, so the
                                // braced-word scan must not hunt a `))` pair.
                                // The verdict is taken before consuming the
                                // first `(` so the gate sees the text at the
                                // `((` opener (rubash#2930; see
                                // skip_cmd_subst's arm).
                                if self.peek_after(1) == Some('(')
                                    && dollar_double_paren_is_arithmetic(
                                        &self.input[self.position..],
                                    )
                                {
                                    self.advance();
                                    self.advance();
                                    self.skip_arith_paren();
                                } else {
                                    self.advance();
                                    self.skip_cmd_subst();
                                }
                            }
                            Some('\'') => {
                                // $'...' is one quoted unit (shellexp ->
                                // parse_matched_pair): opaque to `;' / `}'.
                                self.advance();
                                while let Some(qc) = self.advance() {
                                    if qc == '\\' {
                                        self.advance();
                                    } else if qc == '\'' {
                                        break;
                                    }
                                }
                            }
                            _ => {}
                        }
                        // The unit continues the current word
                        // (`X${...}Y', `$(x)y'); a terminator only a
                        // following `;'/`&'/newline can set. A `$` unit is
                        // expansion material: the word is quoted for
                        // reserved-word purposes (parse.y:3170).
                        word.poison(term);
                        term = false;
                        token_boundary = false;
                    }
                    '\'' => {
                        single = true;
                        word.poison(term);
                        term = false;
                        token_boundary = false;
                    }
                    '"' => {
                        double = true;
                        word.poison(term);
                        term = false;
                        token_boundary = false;
                    }
                    '(' => {
                        word.finish_into(&mut term);
                        word.note_hard_token();
                        paren_depth += 1;
                        term = false;
                        token_boundary = true;
                    }
                    ')' if paren_depth > 0 => {
                        word.finish_into(&mut term);
                        word.note_hard_token();
                        paren_depth -= 1;
                        // A closed outermost `( ... )` is a complete command.
                        term = paren_depth == 0;
                        token_boundary = true;
                    }
                    // A bare `)` (no open subshell) is a metacharacter, not
                    // word text: `)` itself is in reserved_word_acceptable
                    // (parse.y:5919), so a `}` after it is recognized.
                    ')' => {
                        word.finish_into(&mut term);
                        word.note_hard_token();
                        term = true;
                        token_boundary = true;
                    }
                    // A lone `{` opens a brace group at command position,
                    // at the FUNCTION/COPROC-name fallback position, or
                    // under PST_ALLOWOPNBRC after `function` (parse.y:
                    // 3444-3451 `{'.tokstr is the single-char "{"' whole-token gate +
                    // parse.y:5940-5943); `{x`-glued text stays word
                    // characters.
                    '{' if !word.word_active()
                        && (term || word.brace_open_ctx())
                        && paren_depth == 0
                        && crate::lexer::classification::brace_token_boundary_next(self.peek()) =>
                    {
                        word.note_brace_open();
                        word.finish_into(&mut term);
                        depth += 1;
                        // A command follows the opening brace.
                        term = true;
                        token_boundary = true;
                    }
                    '}' if (term || word.name_ctx_fallback()) && paren_depth == 0 => {
                        // parse.y:5407-5416 read_token_word: a word BEGINNING
                        // with `}` in an acceptable position (reserved_word_
                        // acceptable — including the FUNCTION/COPROC-name
                        // fallback, parse.y:5940-5943) terminates the
                        // substitution even when more characters follow
                        // (`${| REPLY=x; }-tail`). term==false covers the
                        // mid-word case (`a}b`, `\"}`) — those `}` are word
                        // text.
                        if depth > 1 {
                            // A closed `{ }` group is a complete command:
                            // the funsub's own `}` may follow without
                            // another separator (`${ { echo x; } }`).
                            word.note_hard_token();
                            depth -= 1;
                            term = true;
                            token_boundary = true;
                            continue;
                        }
                        return;
                    }
                    // `<<<` is a herestring, not a heredoc: consume all
                    // three `<` as the operator (same as skip_cmd_subst);
                    // the word after it starts fresh.
                    '<' if self.peek() == Some('<') && self.peek_after(1) == Some('<') => {
                        word.finish_into(&mut term);
                        word.note_hard_token();
                        self.advance();
                        self.advance();
                        token_boundary = true;
                        term = false;
                    }
                    // Heredoc bodies are raw lines (make_cmd.c:512): a `}`
                    // or a quote character inside the body must not move
                    // this scan (rubash#3823 h2/h3). The helper consumes
                    // the header, the body lines through the delimiter,
                    // and (for an exact delimiter line) its newline, so
                    // the next character begins a fresh token — and, at
                    // funsub level, a `}` there is the body's closer.
                    // `term` stays false inside a subshell (an inner
                    // group's `}` must not read as this funsub's closer),
                    // mirroring skip_funsub_body (#3813).
                    '<' if self.peek() == Some('<') => {
                        word.finish_into(&mut term);
                        word.note_hard_token();
                        let _header_closes = self.skip_heredoc_in_command_substitution();
                        token_boundary = true;
                        if paren_depth == 0 {
                            term = true;
                        }
                        continue;
                    }
                    // A redirection operator ends the previous word: the
                    // target word starts here, so a `#` there comments
                    // (parse.y:3631; `echo >#f` is a comment in GNU,
                    // #2033). `term` is untouched — a `}` right after `>`
                    // is the redirect's target word, not this body's
                    // closer.
                    '<' | '>' => {
                        word.finish_into(&mut term);
                        word.note_hard_token();
                        term = false;
                        token_boundary = true;
                    }
                    // A separator is a token boundary at any depth (`#`
                    // after `;` comments even inside `( ... )`), but it
                    // restores command position only at funsub level —
                    // `term` stays false inside a subshell (an inner
                    // group's `}` must not read as this funsub's closer),
                    // mirroring skip_funsub_body (#3813). The pending word
                    // is flushed first so its verdict cannot clobber the
                    // command position the separator restores.
                    ';' | '&' | '|' | '\n' if paren_depth == 0 => {
                        word.finish();
                        word.note_hard_token();
                        term = true;
                        token_boundary = true;
                    }
                    ';' | '&' | '|' | '\n' => {
                        word.finish();
                        word.note_hard_token();
                        term = false;
                        token_boundary = true;
                    }
                    ' ' | '\t' | '\r' => {
                        // Whitespace is not a token: the verdict a pending
                        // word earned (`fi` → FI, `x` → WORD) is what a
                        // following `}` sees (parse.y:5899 `term`
                        // semantics).
                        word.finish_into(&mut term);
                        token_boundary = true;
                    }
                    _ => {
                        word.push(c, term);
                        term = false;
                        token_boundary = false;
                    }
                }
            }
            return;
        }
        let context = BraceContext {
            outer_double_quote,
            // parse.y::parse_matched_pair keeps POSIX mode separate from the
            // surrounding quote state. The line tokenizer tracks runtime
            // `set -o posix` switches, mirroring GNU's lazy per-command parse.
            posix: self.posix,
            replacement_context: false,
            initial_state: DolbraceState::Param,
        };
        if let Some(scan) = scan_braced_parameter(&self.input[start..], context) {
            self.position = start + scan.end;
            return;
        }

        let mut depth = 1usize;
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
                '$' if !single && self.peek() == Some('{') => {
                    self.advance();
                    depth += 1;
                }
                '$' if !single && self.peek() == Some('(') => {
                    // Same verdict as skip_cmd_subst's `$((` arm (GNU
                    // parse.y:4464-4473 + parse_arith_cmd parse.y:4970-4996):
                    // non-arithmetic `$(( cmd ) || cmd)` must close at the
                    // balanced group, not swallow for a `))` pair.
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
                '$' if !single && self.peek() == Some('[') => {
                    self.advance();
                    self.skip_arith_bracket();
                }
                '}' if !single && !double => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        break;
                    }
                }
                _ => {}
            }
        }
    }
    /// Scans a `{ ... }' brace group starting at the opening brace.
    ///
    /// `closed` reports whether the matching `}' was consumed; an unterminated
    /// group ends at the end of the logical line instead. `comment_start`
    /// reports a word-initial `#' comment seen at the group's top level, so the
    /// caller can tell group text from comment text: a `#' comments out the
    /// rest of its physical line (parse.y read_token -> parse_comment), and
    /// without this the scanner sliced the comment into the brace token
    /// (`f() { # note' became `{ # note'), which the parser then rejected
    /// (niubash #120 follow-up).
    pub(super) fn skip_brace(&mut self) -> BraceScan {
        // rubash#176/#178: the `{` was just consumed, so its byte offset is
        // one before the scan position. GNU reads a script exactly once
        // (parse.y:3557 read_token carries the reader state forward); the
        // batch tokenizer instead re-scans the whole accumulated logical
        // line on every appended physical line, and this scan used to run
        // from each still-open `{` to end-of-input on every pass —
        // O(open_braces · buffer) per pass, near-cubic over a file. The
        // per-logical-line cache stores, per `{`, either the finished
        // result or a continuation of the scan state, valid while the line
        // only grows by appends (the line loop clears the cache on every
        // non-append mutation).
        let brace_offset = self.position - 1;
        let mut cache = self.brace_cache.take();
        let result = self.skip_brace_cached(brace_offset, cache.as_deref_mut());
        self.brace_cache = cache;
        result
    }

    fn skip_brace_cached(
        &mut self,
        brace_offset: usize,
        cache: Option<&mut BraceScanCache>,
    ) -> BraceScan {
        if let Some(entry) = cache
            .as_ref()
            .and_then(|cache| cache.lookup_brace(brace_offset))
        {
            match entry {
                BraceScanEntry::Closed { end, comment_start } => {
                    if *end <= self.input.len() {
                        self.position = *end;
                        return BraceScan {
                            closed: true,
                            comment_start: *comment_start,
                        };
                    }
                }
                BraceScanEntry::Unclosed(resume) => {
                    if resume.pos <= self.input.len() {
                        // The resume must restore BOTH halves of the snapshot
                        // (brace_scan_cache.rs soundness rule 3): the scan
                        // state via `SkipBraceScan::from_resume' AND the byte
                        // position via `resume.pos'. Restoring only the state
                        // re-scans the verified prefix from just past the `{'
                        // while KEEPING the snapshot depth — every `{' between
                        // the brace and the snapshot stop is counted once more
                        // per pass, the depth inflates monotonically, and the
                        // group can never reach depth 0 again (rubash#176
                        // follow-up: a depth-4 multi-line group made the
                        // parser reject earlier groups with `unexpected end of
                        // file from `{'' while GNU parses clean; matrix S2/S7
                        // shapes, depth >= 4).
                        let scan = SkipBraceScan::from_resume(resume.clone());
                        self.position = resume.pos;
                        return self.run_skip_brace(brace_offset, scan, cache);
                    }
                }
            }
        }
        self.run_skip_brace(brace_offset, SkipBraceScan::new(), cache)
    }

    fn run_skip_brace(
        &mut self,
        brace_offset: usize,
        mut scan: SkipBraceScan,
        mut cache: Option<&mut BraceScanCache>,
    ) -> BraceScan {
        // Set when the `esac)' case-pattern lookahead ran to end-of-input
        // undecided: its answer was computed against a truncated tail and a
        // longer input could change it, so the scan must not be resumed.
        let mut lookahead_truncated = false;
        loop {
            // Resumed inside an unterminated `#' comment: keep eating
            // comment text through the terminator, exactly as the comment
            // branch below does for in-scan comments.
            if scan.pending_comment {
                while self.peek().is_some_and(|ch| ch != '\n') {
                    self.advance();
                }
                if self.peek() == Some('\n') {
                    // The newline itself is processed by the normal path so
                    // the case-depth/word trackers see it, matching a fresh
                    // scan where the comment branch stops before the `\n'.
                    scan.pending_comment = false;
                }
            }
            let Some(c) = self.advance() else { break };
            if scan.escaped {
                scan.escaped = false;
                scan.comment_start = false;
                continue;
            }
            if scan.ansi_single {
                if c == '\\' {
                    scan.escaped = true;
                } else if c == '\'' {
                    scan.ansi_single = false;
                }
                scan.comment_start = false;
                continue;
            }
            // GNU parse.y:3465-3469 close-acceptability bookkeeping: a
            // standalone `}' (or nested `{' opener) is a token only where
            // reserved_word_acceptable (parse.y:5899) holds for the token
            // before it — after `;', `&', `|', `(', `)', a newline, or the
            // reserved words that may be followed by a command; after an
            // ordinary WORD it is word text. This tracker maintains the
            // lexical equivalent for the `{'/`}' arms below (rubash#222).
            if c == '\n' {
                if !scan.word_start {
                    scan.prev_accepts_close =
                        scan.word_plain && brace_close_acceptable_word(&scan.close_word);
                }
                // The newline token itself is in the acceptable set.
                scan.prev_accepts_close = true;
                scan.word_start = true;
                scan.word_plain = true;
                scan.word_name = true;
                scan.close_word.clear();
                // GNU function_def is FUNCTION WORD with no newline between;
                // a line break drops any pending `function' chain.
                scan.function_chain = 0;
                scan.coproc_chain = 0;
                scan.word_began_acceptable = true;
            } else if c.is_whitespace() {
                if !scan.word_start {
                    scan.prev_accepts_close =
                        scan.word_plain && brace_close_acceptable_word(&scan.close_word);
                    // A completed plain word advances the `function NAME'
                    // chain: `function' arms stage 1, the NAME word arms
                    // stage 2. Any other completed word (or a quoted one)
                    // resets it.
                    if scan.close_word == "function" && scan.word_plain {
                        scan.function_chain = 1;
                    } else if scan.function_chain == 1 && scan.word_name {
                        scan.function_chain = 2;
                    } else {
                        scan.function_chain = 0;
                    }
                    // The `coproc NAME' chain advances the same way,
                    // except stage 1 additionally requires the `coproc'
                    // word to have begun at a command position
                    // (word_began_acceptable): an argument-position
                    // `coproc' is data, not the COPROC token
                    // (rubash#1625).
                    if scan.close_word == "coproc" && scan.word_plain && scan.word_began_acceptable
                    {
                        scan.coproc_chain = 1;
                    } else if scan.coproc_chain == 1 && scan.word_plain {
                        scan.coproc_chain = 2;
                    } else {
                        scan.coproc_chain = 0;
                    }
                }
                scan.word_start = true;
                scan.word_plain = true;
                scan.word_name = true;
                scan.close_word.clear();
                // The next word begins at the position this completed
                // word leaves behind.
                scan.word_began_acceptable = scan.prev_accepts_close;
            } else if !matches!(c, '{' | '}') {
                // Word content and operators. `{'/`}' are classified by
                // the match arms below (they may be tokens or word text).
                if c == '_' || c == ']' || c.is_ascii_alphanumeric() {
                    scan.word_start = false;
                    scan.close_word.push(c);
                    // Word content after the NAME (`function i x') leaves
                    // the definition chain; stage 1 keeps waiting for it.
                    if scan.function_chain == 2 {
                        scan.function_chain = 0;
                    }
                    if scan.coproc_chain == 2 {
                        scan.coproc_chain = 0;
                    }
                } else {
                    match c {
                        ';' | '&' | '|' | '(' | ')' => {
                            scan.prev_accepts_close = true;
                            scan.word_start = true;
                            scan.word_plain = true;
                            scan.word_name = true;
                            scan.close_word.clear();
                            scan.function_chain = 0;
                            scan.coproc_chain = 0;
                            scan.word_began_acceptable = true;
                        }
                        // GNU parse.y:2378 alist `{"!", BANG}` +
                        // reserved_word_acceptable (parse.y:5913 BANG): a
                        // STANDALONE `!` at a command boundary is the
                        // pipeline-negation token, and the boundary stays
                        // open after it (`! { :; }` opens a nested group,
                        // rubash#940 R2). Everywhere else `!` is ordinary
                        // word text — `a ! b` arguments, glued `!{`/`!x`
                        // words — so the admission requires both the
                        // boundary state and a break-set (or end) next
                        // byte, mirroring the `{`/`}` standalone gates.
                        '!' if scan.word_start
                            && scan.prev_accepts_close
                            && self
                                .peek()
                                .is_none_or(|next| "()<>;&| \t\n\r".contains(next)) =>
                        {
                            scan.prev_accepts_close = true;
                            scan.word_start = true;
                            scan.word_plain = true;
                            scan.word_name = true;
                            scan.close_word.clear();
                            scan.function_chain = 0;
                            scan.coproc_chain = 0;
                            scan.word_began_acceptable = true;
                        }
                        // Quotes, substitutions, backslash and the rest of
                        // the word's own characters keep the word in
                        // progress; such a word is never a reserved word.
                        _ => {
                            scan.word_plain = false;
                            scan.word_start = false;
                            // Word content after a completed NAME
                            // (`function i x') leaves the definition
                            // chain, whatever the character class — the
                            // alphanumeric arm above does the same.
                            if scan.function_chain == 2 {
                                scan.function_chain = 0;
                            }
                            if scan.coproc_chain == 2 {
                                scan.coproc_chain = 0;
                            }
                            // Structure-changing bytes end the word's
                            // candidacy as a `function' NAME (see the
                            // `word_name' field note); ordinary word
                            // characters (`/', `:', `.', `-', ...) keep
                            // it — GNU reads them as part of the word.
                            if matches!(c, '\'' | '"' | '`' | '$' | '\\' | '<' | '>') {
                                scan.word_name = false;
                            }
                        }
                    }
                }
            }
            let rest = &self.input[self.position..];
            update_brace_group_case_depth(
                c,
                &mut scan.word,
                &mut scan.case_depth,
                &mut scan.word_boundary,
                &mut scan.current_word_boundary,
                rest,
                &mut lookahead_truncated,
            );
            if c == '\n' {
                if scan.depth == 1 {
                    scan.saw_top_level_whitespace = true;
                }
                scan.comment_start = true;
                continue;
            }
            if c.is_whitespace() {
                if scan.depth == 1 {
                    scan.saw_top_level_whitespace = true;
                }
                scan.comment_start = true;
                continue;
            }
            if c == '#' && scan.comment_start {
                if scan.comment_at.is_none() && scan.depth == 1 {
                    // `advance' already consumed the `#', which is one byte.
                    scan.comment_at = Some(self.position - 1);
                }
                while self.peek().is_some_and(|ch| ch != '\n') {
                    self.advance();
                }
                if self.peek().is_none() {
                    scan.pending_comment = true;
                }
                continue;
            }
            match c {
                '{' if scan.case_depth == 0 => {
                    scan.comment_start = false;
                    // GNU parse.y:3173 CHECK_FOR_RESERVED_WORD: `{` opens a
                    // group only as the STANDALONE reserved word at a
                    // reserved_word_acceptable position. `{a,b}` / `{xxx`
                    // are ordinary words — `{` is not in shell_break_chars
                    // (syntax.h:30) — and must not raise the depth
                    // (rubash#222).
                    let standalone_opener = scan.word_start
                        && (scan.prev_accepts_close
                            // parse.y:1056 `function WORD function_body': the
                            // body's `{' is read at command position, after a
                            // WORD — reserved_word_acceptable does not gate it
                            // (rubash#465).
                            || scan.function_chain == 2
                            // parse.y:1125-1175 `COPROC [WORD]
                            // shell_command': same shape for the coproc
                            // body's `{' after its NAME word (rubash#1625).
                            || scan.coproc_chain == 2)
                        && self
                            .peek()
                            .is_none_or(|next| "()<>;&| \t\n\r".contains(next));
                    if standalone_opener {
                        scan.depth += 1;
                        // The `{` token itself is in the acceptable set.
                        scan.prev_accepts_close = true;
                        scan.word_start = true;
                        scan.word_plain = true;
                        scan.word_name = true;
                        scan.function_chain = 0;
                        scan.coproc_chain = 0;
                        scan.word_began_acceptable = true;
                    } else {
                        scan.word_start = false;
                        scan.word_plain = false;
                    }
                }
                '}' if scan.case_depth == 0 => {
                    scan.comment_start = false;
                    // GNU parse.y:3465-3469: `}` closes the group only as
                    // the standalone reserved word after an
                    // acceptable token; after an ordinary WORD (or glued
                    // into one, `hi}`) it is word text — an argument
                    // (`{ foo } }; }': the first two `}` are foo's
                    // arguments; `{ f() { echo } ; }': the first `}` is
                    // echo's argument) (rubash#222). The reserved word is
                    // the EXACT one-character word: `}` is not in
                    // shell_break_chars (syntax.h:30), so read_token_word
                    // collects `}}'/`}x'/`}{' as ONE word and
                    // CHECK_FOR_RESERVED_WORD's STREQ (parse.y:3174-3175)
                    // never matches it — the mirror of the opener's
                    // standalone rule above. Without the peek test
                    // `f() { :; }}` closed the group at the first `}` of
                    // the glued pair and defined the function, where GNU
                    // reads `}}` as one word, never closes the group, and
                    // reports `syntax error: unexpected end of file from
                    // `{' command on line 1` at end of input (rubash#278).
                    let standalone_closer = scan.word_start
                        && scan.prev_accepts_close
                        && self
                            .peek()
                            .is_none_or(|next| "()<>;&| \t\n\r".contains(next));
                    if !standalone_closer {
                        scan.word_start = false;
                        scan.word_plain = false;
                        continue;
                    }
                    scan.depth -= 1;
                    // The `}' token itself is in the acceptable set
                    // (reserved_word_acceptable, parse.y:5910).
                    scan.prev_accepts_close = true;
                    scan.word_start = true;
                    scan.word_plain = true;
                    scan.word_name = true;
                    scan.word_began_acceptable = true;
                    if scan.depth == 0 {
                        match self.peek() {
                            // A close decided without consulting past the
                            // current end of input is stable under later
                            // appends and can be cached; a close at
                            // end-of-input is not (the appended bytes could
                            // be a compact-group terminator).
                            Some(_) => {
                                if !scan.saw_top_level_whitespace {
                                    self.record_brace_scan_closed(
                                        brace_offset,
                                        scan.comment_at,
                                        cache.as_deref_mut(),
                                    );
                                    return BraceScan {
                                        closed: true,
                                        comment_start: scan.comment_at,
                                    };
                                }
                            }
                            None => {
                                if !scan.saw_top_level_whitespace {
                                    return BraceScan {
                                        closed: true,
                                        comment_start: scan.comment_at,
                                    };
                                }
                            }
                        }
                        let (ends_group, decided_in_prefix) =
                            self.brace_close_can_end_compact_group();
                        if ends_group {
                            if decided_in_prefix {
                                self.record_brace_scan_closed(
                                    brace_offset,
                                    scan.comment_at,
                                    cache.as_deref_mut(),
                                );
                            }
                            return BraceScan {
                                closed: true,
                                comment_start: scan.comment_at,
                            };
                        }
                        scan.depth = 1;
                    }
                }
                '$' => {
                    scan.comment_start = false;
                    match self.peek() {
                        Some('{') => {
                            self.advance();
                            self.skip_braced(false);
                        }
                        Some('(') => {
                            // Same verdict as skip_cmd_subst's `$((` arm (GNU
                            // parse.y:4464-4473 + parse_arith_cmd
                            // parse.y:4970-4996): a `$(( cmd ) || cmd)` body
                            // closes at the balanced group, never a `))` hunt.
                            // The verdict is taken before consuming the
                            // first `(` so the gate sees the text at the
                            // `((` opener (rubash#2930; see
                            // skip_cmd_subst's arm).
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
                        Some('\'') => {
                            self.advance();
                            scan.ansi_single = true;
                        }
                        _ => {}
                    }
                }
                '`' => {
                    scan.comment_start = false;
                    self.skip_backtick();
                }
                '\'' => {
                    scan.comment_start = false;
                    self.skip_single();
                }
                '"' => {
                    scan.comment_start = false;
                    self.skip_double();
                }
                '\\' => {
                    scan.comment_start = false;
                    self.advance();
                }
                _ => {
                    scan.comment_start = false;
                }
            }
        }
        if !lookahead_truncated {
            if let Some(cache) = cache {
                cache.record_brace(
                    brace_offset,
                    BraceScanEntry::Unclosed(scan.clone().into_resume(self.position)),
                );
            }
        }
        BraceScan {
            closed: false,
            comment_start: scan.comment_at,
        }
    }

    fn record_brace_scan_closed(
        &self,
        brace_offset: usize,
        comment_start: Option<usize>,
        cache: Option<&mut BraceScanCache>,
    ) {
        if let Some(cache) = cache {
            cache.record_brace(
                brace_offset,
                BraceScanEntry::Closed {
                    end: self.position,
                    comment_start,
                },
            );
        }
    }

    fn brace_close_can_end_compact_group(&self) -> (bool, bool) {
        let rest = &self.input[self.position..];
        let mut saw_blank = false;
        for (index, ch) in rest.char_indices() {
            match ch {
                ' ' | '\t' | '\r' => {
                    saw_blank = true;
                    continue;
                }
                '\n' => return (true, true),
                // A word-initial `#' after the closing brace comments out the
                // rest of the physical line (parse.y read_token ->
                // parse_comment), so the `}' really does end the group:
                // `{ echo x; } # note' (niubash #120 follow-up). Without this
                // the group keeps scanning for a later `}' and swallows the
                // comment text into the brace token.
                '#' => return (true, true),
                ';' | '|' | '&' | '<' | '>' | ')' => return (true, true),
                _ if !saw_blank => return (true, true),
                _ if ch.is_ascii_digit() => {
                    // Decided in-prefix iff a redirection operator exists in
                    // the remaining text: without one the arm falls through
                    // to the reserved-word check, and a later append could
                    // add the `<'/`>' that flips which arm runs.
                    let redirect_ahead = rest[index..].chars().any(|c| matches!(c, '<' | '>'));
                    if redirect_ahead {
                        return (true, true);
                    }
                    let (ends, decided) = brace_close_followed_by_reserved_word(&rest[index..]);
                    return (ends, decided);
                }
                _ => {
                    let (ends, decided) = brace_close_followed_by_reserved_word(&rest[index..]);
                    return (ends, decided);
                }
            }
        }
        // Only blanks until the end of input: the answer today is `true',
        // but it was decided by end-of-input, not by a real character.
        (true, false)
    }
}
