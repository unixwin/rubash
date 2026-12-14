use super::brace_scan_cache::{BraceScanCache, BraceScanEntry, BraceScanResume};
use super::dolbrace::{scan_braced_parameter, BraceContext, DolbraceState};
use super::scanner::Lexer;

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
                        if self.input[..self.position - c.len_utf8()]
                            .chars()
                            .next_back()
                            != Some(';')
                        {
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
            if case_depth == 0 {
                case_pattern_seen = false;
            } else if c == ';' && matches!(next, Some(';') | Some('&')) && case_pattern_region {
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
        if self
            .input
            .get(start + 2..start + 3)
            .is_some_and(|ch| ch == "|" || ch.chars().next().is_some_and(|c| c.is_whitespace()))
        {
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
            if let Some(cache) = cache.as_deref_mut() {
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
        mut cache: Option<&mut BraceScanCache>,
    ) {
        if let Some(cache) = cache.as_deref_mut() {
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

/// Outer-loop state of `skip_brace`, kept in a struct so an interrupted
/// scan can be resumed after more physical lines are appended (rubash#176).
#[derive(Clone)]
struct SkipBraceScan {
    depth: usize,
    case_depth: usize,
    word: String,
    word_boundary: bool,
    current_word_boundary: bool,
    /// True when the scan stopped inside an unterminated `#' comment.
    pending_comment: bool,
    /// The scan starts just past the opening `{', which is itself a word
    /// start, so the character at hand is mid-word: `{#note' is one word in
    /// GNU (a `#' comments only at a word start), and the whitespace
    /// branches of the scan raise this again for `{ # note'.
    comment_start: bool,
    comment_at: Option<usize>,
    saw_top_level_whitespace: bool,
    ansi_single: bool,
    escaped: bool,
    /// GNU parse.y:3465-3469: a `}' closes the group only when the
    /// previous token can end a list — reserved_word_acceptable
    /// (parse.y:5899) at the lexical level means `;', `&', a newline,
    /// `)', `{'/`}', or a completed `fi'/`done'/`esac'. A `}' after an
    /// ordinary word is WORD text (`{ foo } }; }' — the first two `}` are
    /// arguments of `foo'; `f() { echo } ; }' — the first `}` is echo's
    /// argument; rubash#222).
    prev_accepts_close: bool,
    /// The next character begins a new word (previous char was whitespace
    /// or an operator token). A `}' with this false is glued into the
    /// current word (`hi}') and is word text (syntax.h:30: `}' is not in
    /// shell_break_chars).
    word_start: bool,
    /// The current word is pure unquoted identifier text so far; any
    /// quote, substitution, backslash or metacharacter makes the finished
    /// word ineligible as the reserved word that accepts a close.
    word_plain: bool,
    /// Whether the word now accumulating can still be the NAME word of
    /// a `function NAME' definition. GNU's grammar reads that name as
    /// an ordinary WORD (parse.y:1056 `function_def: FUNCTION WORD
    /// function_body'), so its characters are NOT limited to the
    /// identifier set `word_plain' demands: `a/b', `a:b', `a.b' and
    /// `a-b' are all single words and all legal definition names.
    /// `word_plain' is the wrong gate for the chain's stage 2 — it
    /// drops at the first `/`, so `{ function a/b { ... } }' never
    /// armed stage 2: the body's `{' was not counted as a nested
    /// opener while its `}' (after a `;') still counted as a closer,
    /// the enclosing group folded one `}' early, and the parser
    /// blamed the function body's `{' as unclosed at EOF
    /// (niubash#1182). Only structure-changing bytes disqualify:
    /// quotes, backtick, `$' and backslash (they open spans the
    /// tracker handles structurally) and the redirect operators
    /// `<`/`>' (they END the word in GNU's reader, so an unquoted
    /// name cannot contain one).
    word_name: bool,
    /// Close-acceptability tracker's own word accumulator (`_' letters,
    /// digits and `]' — enough to spell `fi' or `]]'), cleared whenever a
    /// word completes.
    close_word: String,
    /// `function NAME` chain for the nested keyword-form definition inside a
    /// scanned group: 0 = idle, 1 = the plain word `function' completed, 2 =
    /// the definition NAME completed after it. GNU's grammar reads the
    /// body's `{' as a compound_command at COMMAND position (parse.y:1056
    /// function_def: FUNCTION WORD function_body) — NOT gated by
    /// reserved_word_acceptable(last_read_token), which is false after the
    /// WORD. Without this chain the inner `{' is not counted as a nested
    /// opener while the body's `}' (after `;') still counts as a closer, so
    /// `{ function i { :; } }' closed one `}' early and the enclosing
    /// definition's close was misattributed (rubash#465, mirkop.sh).
    function_chain: u8,
    /// `coproc NAME` chain, the `function NAME' chain's sibling for
    /// the coproc productions (parse.y:1125-1175 `COPROC [WORD]
    /// shell_command`): 0 = idle, 1 = the plain word `coproc'
    /// completed at a command position, 2 = the NAME word completed
    /// after it. The body's `{' is a group opener at command
    /// position, but reserved_word_acceptable is false after the
    /// NAME word, so without this chain the scan treats the body's
    /// `{' as word text while its `}' still counts as a closer —
    /// `{ coproc FC2 { cat; }; ... }' folded one `}' early and the
    /// enclosing group's close was stolen (rubash#1625). Stage 1 is
    /// gated on `word_began_acceptable`: GNU produces COPROC only
    /// where a reserved word is acceptable (parse.y:5899
    /// CHECK_FOR_RESERVED_WORD), so an argument-position `coproc'
    /// (`echo coproc FC2 {') arms nothing.
    coproc_chain: u8,
    /// Whether the word now accumulating began at a close-acceptable
    /// position (the `prev_accepts_close` value in force at its
    /// first character). Refreshed at every word boundary.
    word_began_acceptable: bool,
}

impl SkipBraceScan {
    fn new() -> Self {
        Self {
            depth: 1,
            case_depth: 0,
            word: String::new(),
            word_boundary: true,
            current_word_boundary: true,
            pending_comment: false,
            comment_start: false,
            comment_at: None,
            saw_top_level_whitespace: false,
            ansi_single: false,
            escaped: false,
            prev_accepts_close: true,
            // The scan starts just past the opening `{' token: the next
            // character begins the group's first word.
            word_start: true,
            word_plain: true,
            word_name: true,
            close_word: String::new(),
            function_chain: 0,
            coproc_chain: 0,
            word_began_acceptable: true,
        }
    }

    fn from_resume(resume: BraceScanResume) -> Self {
        Self {
            depth: resume.depth,
            case_depth: resume.case_depth,
            word: resume.word,
            word_boundary: resume.word_boundary,
            current_word_boundary: resume.current_word_boundary,
            pending_comment: resume.pending_comment,
            comment_start: resume.comment_start,
            comment_at: resume.comment_at,
            saw_top_level_whitespace: resume.saw_top_level_whitespace,
            ansi_single: resume.ansi_single,
            escaped: resume.escaped,
            prev_accepts_close: resume.prev_accepts_close,
            word_start: resume.word_start,
            word_plain: resume.word_plain,
            word_name: resume.word_name,
            close_word: resume.close_word,
            function_chain: resume.function_chain,
            coproc_chain: resume.coproc_chain,
            word_began_acceptable: resume.word_began_acceptable,
        }
    }

    fn into_resume(self, pos: usize) -> BraceScanResume {
        BraceScanResume {
            pos,
            depth: self.depth,
            case_depth: self.case_depth,
            word: self.word,
            word_boundary: self.word_boundary,
            current_word_boundary: self.current_word_boundary,
            pending_comment: self.pending_comment,
            comment_start: self.comment_start,
            comment_at: self.comment_at,
            saw_top_level_whitespace: self.saw_top_level_whitespace,
            ansi_single: self.ansi_single,
            escaped: self.escaped,
            prev_accepts_close: self.prev_accepts_close,
            word_start: self.word_start,
            word_plain: self.word_plain,
            word_name: self.word_name,
            close_word: self.close_word,
            function_chain: self.function_chain,
            coproc_chain: self.coproc_chain,
            word_began_acceptable: self.word_began_acceptable,
        }
    }
}

/// Whether the text after a candidate closing `}' starts a new command (so
/// the `}' ends the group) — the reserved-word check of the compact-group
/// close. Returns `(answer, decided)`: `decided` is false when the answer
/// relied on the input ending (an exact reserved-word match at
/// end-of-input), which a later append could change.
fn brace_close_followed_by_reserved_word(rest: &str) -> (bool, bool) {
    const RESERVED: &[&str] = &["do", "done", "elif", "else", "esac", "fi", "then"];

    let mut answer = false;
    let mut decided = false;
    for word in RESERVED {
        if let Some(tail) = rest.strip_prefix(word) {
            match tail.chars().next() {
                Some(ch) => {
                    if ch.is_whitespace() || matches!(ch, ';' | '|' | '&' | '<' | '>' | ')' | '(') {
                        answer = true;
                        decided = true;
                    }
                }
                None => {
                    // The reserved word ends the input: `true' today, but an
                    // appended separator or word byte decides differently.
                    answer = true;
                }
            }
        }
    }
    (answer, decided)
}

fn update_brace_group_case_depth(
    ch: char,
    word: &mut String,
    case_depth: &mut usize,
    word_boundary: &mut bool,
    current_word_boundary: &mut bool,
    rest: &str,
    lookahead_truncated: &mut bool,
) {
    if ch == '_' || ch.is_ascii_alphanumeric() {
        if word.is_empty() {
            *current_word_boundary = *word_boundary;
        }
        word.push(ch);
        return;
    }

    if word.is_empty() {
        if brace_group_separator_allows_reserved_word(ch) {
            *word_boundary = true;
        } else if !ch.is_whitespace() {
            *word_boundary = false;
        }
        return;
    }

    let reserved_word_allows_next = update_brace_group_reserved_word_depth(
        word,
        *current_word_boundary,
        case_depth,
        ch,
        rest,
        lookahead_truncated,
    );
    word.clear();
    *word_boundary = reserved_word_allows_next || brace_group_separator_allows_reserved_word(ch);
}

fn update_brace_group_reserved_word_depth(
    word: &str,
    word_boundary: bool,
    case_depth: &mut usize,
    delimiter: char,
    rest: &str,
    lookahead_truncated: &mut bool,
) -> bool {
    if !word_boundary {
        return false;
    }

    match word {
        "case" => {
            *case_depth += 1;
            false
        }
        "esac" => {
            let (esac_is_pattern, truncated) = case_pattern_starts_with_esac_rest(delimiter, rest);
            if truncated {
                *lookahead_truncated = true;
            }
            if !esac_is_pattern {
                *case_depth = case_depth.saturating_sub(1);
                true
            } else {
                false
            }
        }
        "for" | "select" | "while" | "until" | "then" | "do" | "else" | "elif" | "in" | "fi"
        | "done" => true,
        _ => false,
    }
}

fn brace_group_separator_allows_reserved_word(ch: char) -> bool {
    matches!(ch, ';' | '&' | '|' | '(' | '{' | '\n')
}

/// Words whose reserved-word token is in GNU's reserved_word_acceptable
/// list (parse.y:5903-5933), so a following standalone `}' (or `{' opener)
/// is a token rather than word text. NOTE: `in', `case', `for', `select'
/// and `function' are NOT in that list.
fn brace_close_acceptable_word(word: &str) -> bool {
    matches!(
        word,
        "if" | "then"
            | "elif"
            | "else"
            | "fi"
            | "while"
            | "until"
            | "do"
            | "done"
            | "esac"
            | "time"
            | "coproc"
            | "]]"
    )
}

/// Stage tracker for the `case WORD in' chain, mirroring GNU
/// special_case_tokens (parse.y:3365):
///
/// - 0: idle.
/// - 1: `case' was recognized at a word boundary; the next word that
///   completes is the case SUBJECT (GNU: `reserved_word_acceptable(CASE)` is
///   false, parse.y:5899-5946 — the subject is a plain WORD).
/// - 2: the subject completed. GNU special_case_tokens rule 6
///   (parse.y:3369-3386): a word exactly `in' completing now is the IN token
///   (`last_read_token == WORD && token_before_that == CASE`), even though
///   the subject is not a reserved-word position.
/// - 3: directly after that IN. GNU parse.y:3433-3441: a word exactly `esac'
///   completing now is ESAC unconditionally ("case word in esac, which is a
///   legal construct" — the empty case; `esacs_needed_count` +
///   `last_read_token == IN`). Without this chain, `$(case z in esac)` never
///   balances its `)` because the `)` after `esac` is held back for a case
///   pattern list that the empty case never opens (rubash#284).
///
/// Only the same-line whitespace-separated chain is modeled: `case x\nin`
/// already reaches IN through the newline separator granting a boundary
/// (reserved_word_acceptable('\n'), parse.y:5903).
// `pub(crate)`: besides the lexer quote walkers, the executor's
// IFS-marking simulator (`command_prepare.rs`) replays the same machine so
// its verbatim `$(...)` copy finds the true span end (rubash#880).
pub(crate) fn update_command_substitution_case_depth(
    ch: char,
    single: bool,
    double: bool,
    word: &mut String,
    case_depth: &mut usize,
    word_boundary: &mut bool,
    current_word_boundary: &mut bool,
    next: Option<char>,
    case_in_stage: &mut u8,
    case_pattern_region: &mut bool,
    prev_sig: Option<char>,
) {
    if single || double {
        word.clear();
        *word_boundary = false;
        return;
    }

    // rubash#4442: `$`, `{` and `}` are word-internal punctuation:
    // a case subject such as `${A}${B}` or `$x$y` is ONE word in
    // GNU grammar, however many expansion segments it contains.
    // Feeding these chars through the completion path below
    // completes one "word" per segment, and the second completion
    // (stage already 2) zeroes the stage before `in` arrives --
    // `in` is then never recognized, the pattern region never
    // arms, and the pattern's `)` is misread as the end of the
    // command substitution, leaving the clause's `;;` outside it
    // (syntax error near unexpected token `;;').
    if matches!(ch, '$' | '{' | '}') {
        if word.is_empty() {
            *current_word_boundary = *word_boundary;
        }
        word.push('\u{1}');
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
            } else if ch == ';' && matches!(next, Some(';') | Some('&')) {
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
            // no case_pattern_starts_with_esac_rest guard on this arm: the
            // `)` right after `esac` is a stray top-level token, exactly
            // how GNU reports `case x in esac) echo hi;; esac` (syntax
            // error near unexpected token `)', verified vs WSL GNU 5.3.0).
            *case_depth = case_depth.saturating_sub(1);
            *case_in_stage = 0;
            *case_pattern_region = false;
            true
        }
        "esac" if *current_word_boundary => {
            // rubash#380 / parse.y:3177-3186 CHECK_FOR_RESERVED_WORD:
            // `esac' is pattern text ONLY when the previous token is `|'
            // (Posix rule 4) or the pattern-list `(' (phantom rule 4) —
            // witnessed by `prev_sig`, the last significant unquoted char
            // fed to this machine. Every other boundary `esac' (after
            // `;;', at a clause-body start) is the ESAC keyword. This
            // replaces the `)`-then-evidence FORWARD lookahead, whose
            // evidence could come from a construct outside the case
            // (`;; esac)` in a nested comsub).
            if matches!(prev_sig, Some('|') | Some('(')) {
                *case_in_stage = 0;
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
            // rubash#4440: stage 2 (subject seen, awaiting `in`) is
            // exempt. A case SUBJECT is one word token, but it can
            // complete in several pieces the machine sees separately
            // (`${a+b}` fragments, adjacent `${a}${b}` units, the
            // opaque-unit placeholder): the first piece rides
            // completing_after_case into stage 2, and resetting on a
            // later piece loses the preamble, so `in` never arms the
            // pattern region and the first pattern `)` closes the
            // substitution early. A truncated preamble is still
            // bounded: the caller's close arm closes the substitution
            // at a `)` while stage is 1 or 2.
            if !completing_after_case && *case_in_stage != 2 {
                *case_in_stage = 0;
            }
            false
        }
    };
    // PST_CASEPAT port, word-completion half (parse.y:3787-3788): the
    // unquoted `)` terminates the pattern list even when it is GLUED to
    // the last pattern word (`case k in x) body`) — the word-empty branch
    // above never sees this `)` because it completes the word. Without
    // clearing here the pattern region leaks into the clause body, the
    // reserved-word arms (`for`..`done`, `!in_pattern_region`) stop
    // matching, their completing SPACE clears word_boundary, and the real
    // closing `esac` is never recognized as the keyword — the comsub scan
    // then runs past its closer and swallows the rest of the line
    // (rubash#405: `$(case k in x) for f in 1 2; do printf x; done esac)`
    // lost everything after the comsub). Same tail re-check as
    // parser/command_substitution.rs and the embedded_mutations region
    // machine; every continuation.rs twin already has it. The `;;`/`;&`
    // re-arm uses `next` — this tail's `;` is the FIRST char of the pair,
    // so the word-empty branch's second `;` alone would re-arm too late
    // for a `case`-text pattern right after `;;` (`(case|d)` would push a
    // phantom nested case when the region is still clear).
    if *case_depth > 0 {
        if ch == ')' && *case_pattern_region {
            *case_pattern_region = false;
        } else if ch == ';' && matches!(next, Some(';') | Some('&')) {
            *case_pattern_region = true;
        }
    }
    word.clear();
    *word_boundary =
        reserved_word_allows_next || command_substitution_separator_allows_reserved_word(ch);
}

fn command_substitution_separator_allows_reserved_word(ch: char) -> bool {
    matches!(ch, ';' | '&' | '|' | '(' | ')' | '\n')
}

/// rubash#380: the char counts as the PREVIOUS-TOKEN witness for the
/// `esac` pattern-text rule (parse.y:3181/3183, `last_read_token == '|'
/// or '('`). Word characters belong to the CURRENT token — GNU's
/// last_read_token is the previous completed token — so only operator /
/// separator characters (non-word, non-whitespace) update the witness.
pub(crate) fn esac_prev_token_char(ch: char) -> bool {
    !ch.is_whitespace() && !ch.is_ascii_alphanumeric() && ch != '_'
}

fn case_pattern_starts_with_esac_rest(delimiter: char, rest: &str) -> (bool, bool) {
    if !matches!(delimiter, ')' | '|') {
        return (false, false);
    }

    let chars = std::iter::once(delimiter)
        .chain(rest.chars())
        .collect::<Vec<_>>();
    let mut close = 0usize;
    while close < chars.len() {
        match chars[close] {
            ')' => break,
            ';' | '\n' => return (false, false),
            _ => close += 1,
        }
    }
    if chars.get(close) != Some(&')') {
        // No `)` before the end of input: the answer was decided by EOF,
        // and more appended text could still supply the closer.
        return (false, true);
    }

    let mut scan = close + 1;
    let mut word = String::new();
    let mut word_boundary = true;
    while scan < chars.len() {
        let ch = chars[scan];
        if ch == ';' && chars.get(scan + 1) == Some(&';') {
            // `;;` right after `esac)` can be either a case-list separator
            // (esac is a pattern) or an arithmetic-for separator that lives
            // *outside* the command substitution (esac is the keyword and `)`
            // closes the `$(...)`).  GNU arith-for.tests:
            //   for (( $(case x in x) esac);; )); do break; done
            // After `;;`, a `)` (possibly following whitespace/newlines) closes
            // an enclosing `$(...)` or `(( ))`; that cannot be a case-list
            // context, so `esac` is the keyword, not a pattern.
            let mut after = scan + 2;
            while after < chars.len() && chars[after].is_whitespace() {
                after += 1;
            }
            if chars.get(after) == Some(&')') {
                return (false, false);
            }
            // Whitespace running to the end of input leaves the `)` check
            // undecided until more text arrives.
            return (true, after >= chars.len());
        }
        if ch == '_' || ch.is_ascii_alphanumeric() {
            word.push(ch);
            scan += 1;
            continue;
        }
        if word == "esac" && word_boundary {
            return (true, false);
        }
        if ch == ')' {
            return (false, false);
        }
        if word.is_empty() {
            if command_substitution_separator_allows_reserved_word(ch) {
                word_boundary = true;
            } else if !ch.is_whitespace() {
                word_boundary = false;
            }
            scan += 1;
            continue;
        }
        let reserved_word_allows_next =
            word_boundary && command_substitution_reserved_word_allows_next(&word);
        word.clear();
        word_boundary =
            reserved_word_allows_next || command_substitution_separator_allows_reserved_word(ch);
        scan += 1;
    }
    // The trailing word ends at end-of-input: a longer input could extend
    // it into `esac' (or past it), so this answer is EOF-based.
    (word == "esac" && word_boundary, true)
}

fn command_substitution_reserved_word_allows_next(word: &str) -> bool {
    matches!(
        word,
        "for"
            | "select"
            | "while"
            | "until"
            | "then"
            | "do"
            | "else"
            | "elif"
            | "in"
            | "fi"
            | "done"
            | "esac"
    )
}

// ---------------------------------------------------------------------------
// Corrected command-substitution balance check
//
// `has_unclosed_command_substitution` (continuation.rs, captain-exclusive) has
// a false positive for `$(case x in x) esac)` when `esac)` is followed by `;;`
// outside the command substitution: the case-depth tracker thinks `esac` is a
// case pattern, not the keyword, so the closing `)` is never found.  The
// actual tokenizer (`skip_cmd_subst` above) uses the corrected
// `case_pattern_starts_with_esac_rest` and tokenizes the input correctly.
//
// These standalone functions provide a secondary balance check using the same
// corrected case-depth tracking, so `has_unclosed_input_syntax` (mod.rs) can
// override the continuation.rs false positive without editing continuation.rs.
// ---------------------------------------------------------------------------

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
    let mut depth = 1usize;
    let mut scan = open + 1;
    let mut newlines = 0usize;
    let mut closed = false;
    let mut scan_single = false;
    let mut scan_double = false;
    let mut scan_ansi = false;
    let mut scan_escaped = false;
    while scan < chars.len() {
        let c = chars[scan];
        if c == '\n' {
            newlines += 1;
        }
        if scan_escaped {
            scan_escaped = false;
            scan += 1;
            continue;
        }
        if scan_ansi {
            if c == '\\' {
                scan_escaped = true;
            } else if c == '\'' {
                scan_ansi = false;
            }
            scan += 1;
            continue;
        }
        if scan_single {
            if c == '\'' {
                scan_single = false;
            }
            scan += 1;
            continue;
        }
        if scan_double {
            if c == '\\' {
                scan_escaped = true;
            } else if c == '"' {
                scan_double = false;
            }
            scan += 1;
            continue;
        }
        match c {
            '\\' => scan_escaped = true,
            '\'' => scan_single = true,
            '"' => scan_double = true,
            '$' if chars.get(scan + 1) == Some(&'$') => {
                scan += 1;
            }
            '$' if chars.get(scan + 1) == Some(&'\'') => {
                scan_ansi = true;
                scan += 1;
            }
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    closed = true;
                    scan += 1;
                    break;
                }
            }
            _ => {}
        }
        scan += 1;
    }
    (scan, newlines, closed)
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
                super::heredoc_scan::skip_heredoc_in_chars_with_closure(chars, index);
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
        if case_depth == 0 {
            case_pattern_seen = false;
        } else if ch == ';' && matches!(next, Some(';') | Some('&')) && case_pattern_region {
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
                    .is_some_and(|c| matches!(c, ' ' | '\t' | '\n' | '|')) =>
            {
                // GNU read_token_word (parse.y:5506-5509 -> parse_comsub):
                // consume nested `${ ... }' funsubs atomically so their
                // inner `case`/`in`/`)`/`;;`/`esac` never touch the outer
                // `$(...)` case tracker.
                if let Some(end) = super::alias_stream::skip_funsub_body(chars, index + 1) {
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
            let context = super::dolbrace::BraceContext {
                outer_double_quote: double,
                posix: false,
                replacement_context: false,
                initial_state: super::dolbrace::DolbraceState::Param,
            };
            if let Some(scan) = super::dolbrace::scan_braced_parameter_body_chars(body, context) {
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
                super::heredoc_scan::skip_heredoc_top_level(&chars, index)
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
    unclosed_array_subscript_walk(input, false, super::parse_extended_glob())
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
    unclosed_array_subscript_walk(input, true, super::parse_extended_glob())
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
fn word_at_command_position(command_position: bool, word: &str) -> bool {
    command_position && is_pure_identifier(word)
}

/// Whether the word accumulated so far ends with a PATTERN_CHAR
/// (`@*+?!`, syntax.h:90-92) — the only shape whose following `(`
/// read_token_word hands to the extglob matched pair
/// (parse.y:5466-5489).
fn word_ends_extglob_operator(word: &str) -> bool {
    matches!(word.chars().last(), Some('@' | '*' | '+' | '?' | '!'))
}

/// Whether the word accumulated so far is a compound-assignment
/// opener: `name=` or `name[subscript]=` (the subscript span is word
/// data by the time the `(` arrives). The `(` that follows opens a
/// PST_COMPASSIGN list (parse.y:5653-5658).
fn word_is_assignment_list_opener(word: &str) -> bool {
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
    // Fast reject: a group opens only at a glued PATTERN_CHAR + `(`
    // byte pair; with no pair in the text no group can be open.
    let bytes = input.as_bytes();
    let mut any_pair = false;
    for pair in bytes.windows(2) {
        if pair[1] == b'(' && matches!(pair[0], b'@' | b'*' | b'+' | b'?' | b'!') {
            any_pair = true;
            break;
        }
    }
    if !any_pair {
        return None;
    }
    let chars: Vec<char> = input.chars().collect();
    let mut index = 0usize;
    let mut single = false;
    let mut double = false;
    let mut ansi_single = false;
    let mut escaped = false;
    let mut in_comment = false;
    // Command-position tracking (parse.y:5899 assignment_acceptable),
    // the same model as the subscript walk above.
    let mut command_position = true;
    let mut word = String::new();
    // Compound-assignment `name=( ... )` depth (PST_COMPASSIGN); at
    // element start a `[` opens a subscript with no identifier
    // prefix needed.
    let mut compassign_depth = 0usize;
    let mut element_start = false;
    let mut in_cond = false;
    let mut line = 1usize;
    let mut extglob = extglob_seed;
    let mut line_start = 0usize;
    let mut seg_start = 0usize;

    while index < chars.len() {
        let ch = chars[index];
        if in_comment {
            if ch != '\n' {
                index += 1;
                continue;
            }
            in_comment = false;
        }
        if escaped {
            escaped = false;
            // A quoted newline is a line continuation: the physical
            // line still advances, so a group opened after it is
            // attributed to its own line.
            if ch == '\n' {
                line += 1;
                line_start = index + 1;
                seg_start = index + 1;
            }
            index += 1;
            continue;
        }
        if ansi_single {
            if ch == '\\' {
                escaped = true;
            } else if ch == '\'' {
                ansi_single = false;
            } else if ch == '\n' {
                line += 1;
            }
            index += 1;
            continue;
        }
        if single {
            if ch == '\'' {
                single = false;
            } else if ch == '\n' {
                line += 1;
            }
            index += 1;
            continue;
        }
        if double {
            // Inside double quotes `$(...)`, `${...}` and `` `...` ``
            // stay grouping constructs with fresh quote state (the
            // subscript walk's double-quote arm, parse.y:4044-4051);
            // skip balanced units, anything else is literal handling.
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
            } else if ch == '\n' {
                line += 1;
            }
            index += 1;
            continue;
        }
        // Top-level heredoc: the body is raw text (make_cmd.c:512),
        // so its parens never feed this scan (the subscript walk's
        // heredoc arm).
        if ch == '<' && chars.get(index + 1) == Some(&'<') && chars.get(index + 2) != Some(&'<') {
            if let Some((next, _terminator_found)) =
                super::heredoc_scan::skip_heredoc_top_level(&chars, index)
            {
                line += chars[index..next].iter().filter(|c| **c == '\n').count();
                command_position = true;
                word.clear();
                element_start = false;
                line_start = next;
                seg_start = next;
                index = next;
                continue;
            }
        }
        // `<<<` here-string (parse.y:3690-3706): one operator.
        if ch == '<' && chars.get(index + 1) == Some(&'<') && chars.get(index + 2) == Some(&'<') {
            index += 3;
            continue;
        }
        // A standalone `[[` word at a command position opens a
        // conditional command: pattern words inside are the
        // conditional parser's, so the walk only tracks the region
        // (a token-start `]]` ends it; a glued `]]` is word text,
        // exactly as GNU reads it).
        if ch == '['
            && !in_cond
            && word.is_empty()
            && command_position
            && chars.get(index + 1) == Some(&'[')
            && chars
                .get(index + 2)
                .is_none_or(|c| matches!(c, ' ' | '\t' | '\n' | ';' | '&' | '|'))
        {
            in_cond = true;
            command_position = false;
            index += 2;
            continue;
        }
        if ch == ']' && in_cond && word.is_empty() && chars.get(index + 1) == Some(&']') {
            in_cond = false;
            command_position = false;
            index += 2;
            continue;
        }
        // GNU parse.y:5466-5489 (read_token_word): while
        // `extended_glob` is live, a PATTERN_CHAR immediately
        // followed by `(` hands the whole balanced group to
        // parse_matched_pair. A balanced group is word data; an
        // unclosed one is the matched-pair EOF at the group's own
        // line — unless an outer family owns the tail (compound
        // assignment, above).
        if ch == '(' && extglob && !in_cond && word_ends_extglob_operator(&word) {
            match skip_extglob_group_chars(&chars, index) {
                Some(end) => {
                    line += chars[index..end].iter().filter(|c| **c == '\n').count();
                    index = end;
                    // The group is consumed: the word continues after
                    // it, and a following `(` needs its own operator.
                    word.push(')');
                    element_start = false;
                    continue;
                }
                None => {
                    if compassign_depth == 0 {
                        return Some(line);
                    }
                    return None;
                }
            }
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
                // parse_matched_pair ('{', '}') consumes the body at
                // the word level; an unclosed body is the close-char
                // family's `}' EOF, not this walk's claim.
                let (end, newlines, closed) = skip_braced_unit_scan(&chars, index + 1);
                if !closed {
                    return None;
                }
                line += newlines;
                index = end;
                word.clear();
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'[') => {
                // The `$[...]` legacy-arithmetic body is a grouping
                // scan of its own (parse.y:5527); its EOF belongs to
                // the dollar-bracket family.
                match dollar_word_group_len(&chars, index + 1, '[', ']') {
                    Some(end) => {
                        line += chars[index..end].iter().filter(|c| **c == '\n').count();
                        index = end;
                        word.clear();
                        continue;
                    }
                    None => return None,
                }
            }
            '$' if chars.get(index + 1) == Some(&'(') => {
                // Command-substitution body: skip the balanced unit.
                // An unclosed one falls through as word text so a
                // group inside the body still meets the arm above —
                // the body's own word read owns that EOF.
                if let Some(end) = skip_parenthesized_unit_corrected(&chars, index + 1) {
                    line += chars[index..end].iter().filter(|c| **c == '\n').count();
                    index = end;
                    word.clear();
                    continue;
                }
            }
            '`' => {
                // Old-style substitution: skip the balanced unit; an
                // unclosed one is the backquote family's own EOF.
                match skip_backtick_corrected(&chars, index) {
                    Some(end) => {
                        line += chars[index..end].iter().filter(|c| **c == '\n').count();
                        index = end;
                        word.clear();
                        continue;
                    }
                    None => return None,
                }
            }
            '\n' => {
                line += 1;
                command_position = true;
                word.clear();
                element_start = false;
                extglob = shopt_line_sets_extglob(&chars[line_start..index], extglob);
                line_start = index + 1;
                seg_start = index + 1;
                index += 1;
                continue;
            }
            ';' | '&' | '|' => {
                // A completed command at the boundary: GNU executes
                // it before reading the next, so a `shopt` flip in
                // the segment just ended applies from here on.
                extglob = shopt_line_sets_extglob(&chars[seg_start..index], extglob);
                seg_start = index + 1;
                command_position = true;
                word.clear();
                element_start = false;
                index += 1;
                continue;
            }
            '<' | '>' => {
                word.clear();
                index += 1;
                continue;
            }
            '{' | '}' => {
                command_position = true;
                word.clear();
                element_start = false;
                index += 1;
                continue;
            }
            '[' if (word_at_command_position(command_position, &word)
                || (compassign_depth > 0 && element_start && word.is_empty()))
                && !in_cond =>
            {
                // parse_matched_pair ('[', ']'): the span is word
                // data (parse.y:5635-5651). An unclosed span is the
                // subscript family's own EOF — do not claim.
                match arraysub_span_len(&chars[index..]) {
                    Some(len) => {
                        line += chars[index..index + len]
                            .iter()
                            .filter(|c| **c == '\n')
                            .count();
                        index += len;
                        word.clear();
                        element_start = false;
                        command_position = false;
                        continue;
                    }
                    None => return None,
                }
            }
            '(' => {
                // `name=(` opens a compound-assignment list; any
                // other `(` is a subshell/grouping whose body starts
                // a fresh command position.
                if word_is_assignment_list_opener(&word) {
                    compassign_depth += 1;
                    element_start = true;
                } else if compassign_depth > 0 {
                    compassign_depth += 1;
                } else {
                    command_position = true;
                }
                word.clear();
                index += 1;
                continue;
            }
            ')' => {
                if compassign_depth > 0 {
                    compassign_depth -= 1;
                } else {
                    command_position = true;
                }
                element_start = false;
                word.clear();
                index += 1;
                continue;
            }
            _ => {}
        }
        if ch.is_whitespace() {
            // `if`, `then`, `while`, ... keep the next word in
            // command position — but only when they themselves stood
            // at command position; a command word like `echo` ends
            // it (the subscript walk's whitespace rule).
            if !word.is_empty() {
                command_position = command_position && is_command_position_boundary(&word);
            }
            word.clear();
            if compassign_depth > 0 {
                element_start = true;
            }
            index += 1;
            continue;
        }
        word.push(ch);
        index += 1;
    }
    None
}

fn unclosed_array_subscript_walk(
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
    // (`super::parse_extended_glob()`): a `shopt` executed by an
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
                super::heredoc_scan::skip_heredoc_top_level(&chars, index)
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
            match skip_extglob_group_chars(&chars, index + 1) {
                Some(end) => {
                    word.push(ch);
                    word.push('(');
                    index = end;
                    continue;
                }
                None => return None,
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
                        match skip_parenthesized_unit_corrected(&chars, scan + 1) {
                            Some(end) => {
                                scan_line +=
                                    chars[scan..end].iter().filter(|c| **c == '\n').count();
                                scan = end;
                                continue;
                            }
                            None => return None,
                        }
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
                    '`' => match skip_backtick_corrected(&chars, scan) {
                        Some(end) => {
                            scan_line += chars[scan..end].iter().filter(|c| **c == '\n').count();
                            scan = end;
                            continue;
                        }
                        None => return None,
                    },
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
                match skip_extglob_group_chars(&chars, index) {
                    Some(end) => {
                        word.push('(');
                        index = end;
                        continue;
                    }
                    None => return None,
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

fn is_pure_identifier(word: &str) -> bool {
    !word.is_empty()
        && word
            .chars()
            .all(|ch| ch == '_' || ch.is_ascii_alphanumeric())
}

/// Shape of an unclosed `$( ...` command substitution at end of the eval
/// string (rubash#318). GNU parses the eval string as fresh parser input
/// (evalstring.c:357 with_input_from_string) continuing the caller's line
/// counter (evalstring.c:345-346 `line_number--`, no SEVAL_RESETLINE for
/// eval), so an EOF-class failure inside a comsub reports under
/// `<script>: eval: line N:` with two distinct shapes:
///
/// * `BareParen` — a subshell `(` that follows body text is immediately
///   followed by a newline or end of input. The comsub-body yyparse
///   (parse.y:4549) sees the offending newline token and
///   report_syntax_error prints `syntax error near unexpected token
///   \`newline' while looking for matching \`)'` (parse.y:6858-6859,
///   shell_eof_token == ')' from parse.y:4519) plus the offending source
///   line (parse.y:6865 print_offending_line), at the `(' line.
///   Non-interactive shells then exit 1 via parse.y:4588-4596
///   (r != 0 -> last_command_exit_value = EXECUTION_FAILURE,
///   jump_to_top_level(FORCE_EOF)). A `(` directly after the `$(` opener
///   (`$( (`) instead ends as a matched-pair EOF (parse.y:4576-4587) —
///   verified probe m8 — and falls to the plain shape.
/// * `NeverClosed` — everything else: `$(` at end of input (empty or
///   whitespace-only body) or a body that consumed input but never saw its
///   `)`. matched_pair_error propagates (parse.y:4586) and the plain
///   `unexpected EOF while looking for matching \`)'` wording reports at
///   one past the last input line of the string (caller + newlines + 1;
///   pinned vs WSL GNU 5.3.0 probes m3/m7/m9/m5/m8/m10), with eval's
///   status 2 and the script continuing.
///
/// The eval-string unclosed-paren classification, GNU Bash 5.3 taxonomy.
/// Every variant's message wording, report line, and abort class was
/// byte-verified against WSL GNU Bash 5.3.0 (probes p1-p28,
/// 2026-09-28 snaprec lane). The second tuple member returned by
/// [`unclosed_comsub_eof_shape`] is the string-relative line at which the
/// parse stopped — complete commands on earlier lines already ran
/// (evalstring.c:359-451 parses and executes command by command).
pub enum UnclosedComsubShape {
    /// `$( ...body... (` — a yacc token error inside a comsub body (the `(`
    /// follows body text; the grammar shifts it as a possible function
    /// definition and then chokes on the NEXT token). Message:
    /// "syntax error near unexpected token `<tok>' while looking for
    /// matching `)'" plus the offending source line, both at the `('s line
    /// (parse.y:6858-6865 with shell_eof_token == ')' from parse.y:4519).
    /// Abort: the comsub's own yyparse fails (r != 0) and parse.y:4588-4596
    /// jumps FORCE_EOF — exit 1, nothing after the eval runs, with NO
    /// `command'-builtin gate (verified: `command eval '$(echo ('` also
    /// dies, rc 1).
    ComsubBodyTokenError { line: usize, token: String },
    /// Unclosed command substitution at EOF — `$( `, `$(`, or `$( (` (a `(`
    /// directly after the opener opens a legal nested subshell, GNU probe
    /// m8). Message: "unexpected EOF while looking for matching `)'" at ONE
    /// PAST the last input line (parse.y:6891). Abort: the EOF_Reached arm
    /// of parse_comsub (parse.y:4576-4587) does NOT jump — the error is
    /// contained to the eval string; only the posix ERREXIT gate
    /// (evalstring.c:588-595) can exit, and `command eval` suppresses even
    /// that (executing_command_builtin, execute_cmd.c:4735).
    ComsubEof { line: usize },
    /// Unclosed arithmetic expansion `$(( ...` at EOF with grouping
    /// parens still open inside it (`$(( (echo`). GNU never reads the
    /// digraph as comsub+subshell: parse_comsub peeks the second `(`
    /// and hands the whole construct to the arithmetic matched-pair
    /// scan (parse.y:4463-4470, POSIX interp 217 — arithmetic has
    /// precedence), inside which every further `(` is a grouping
    /// count, and that scan's EOF reports its start_lineno — the
    /// arithmetic open line (parse.y:3908-3915). Message: "unexpected
    /// EOF while looking for matching `)'" at the open line. Abort:
    /// the same eval-string containment as ComsubEof.
    ArithEof { line: usize },
    /// Plain subshell `(` in command position at the eval-string main level
    /// (`( `, `( hi`, `echo a\n( hi`). Message: "syntax error: unexpected
    /// end of file from `(' command on line N" — the bash-5.3 compoundcmd
    /// report (y.tab.c:9258-9260; yyerror's EOF branch fires this shape
    /// because a plain `(` leaves shell_eof_token == 0 and pushes a
    /// compoundcmd_lineno record). Reported at ONE PAST the last input line
    /// with N = the `('s line. Abort: same contained/ERREXIT gate as
    /// ComsubEof (errors8.sub: `command eval '( '` must keep running the
    /// script — GNU prints ok 1..ok 8).
    PlainSubshellEof { line: usize, open_line: usize },
    /// `(` in an invalid position at the eval-string main level (after a
    /// complete word: `echo (`, `echo ((`, `echo (hi`). Message: "syntax
    /// error near unexpected token `<tok>'" plus the offending line, at the
    /// `('s line — yyerror branch 1 (y.tab.c:9208-9215) WITHOUT the
    /// "while looking for matching" suffix, because shell_eof_token is 0
    /// outside a comsub. The named token is the one AFTER the `(` (the
    /// function-definition shift consumes the paren first). Abort: the
    /// failing yyparse is the MAIN one, so parse_and_execute's else arm
    /// (evalstring.c:584-600) applies the posix ERREXIT gate — no
    /// unconditional exit.
    MainLevelTokenError { line: usize, token: String },
    /// A non-WORD token at a compound-assignment list's own level:
    /// parse_compound_assignment reads each element with read_token
    /// (parse.y:7141-7159) and hands anything that is not a WORD or
    /// ASSIGNMENT_WORD to yyerror, which names the token itself
    /// (error_token_from_token, parse.y:6783-6830). The class is every
    /// token read_token can return there: a BARE `(` that no
    /// word-internal construct consumes (`x=((`), a separator or pipe
    /// (`;`, `;;`, `;&`, `;;&`, `&`, `&&`, `|`, `||`, `|&`), or a
    /// redirect operator (`>`, `>>`, `>|`, `>&`, `<`, `<>`, `<&`, or
    /// the IO_NUMBER digit run of an fd redirect like `2>`).
    /// Word-internal openers — `$(`, `$((`, `<(`, `>(`, a `${` body's
    /// parens, and a pattern operator's group under the live extglob
    /// gate — are consumed by read_token_word itself (parse.y:5466,
    /// PST_COMPASSIGN) and never become tokens.
    /// `in_comsub` records whether the list sits inside a command or
    /// process substitution: the nested parse set shell_eof_token to
    /// `)' (parse.y:4727, restored at parse.y:4759), so
    /// report_syntax_error (parse.y:6858-6859) appends
    /// ` while looking for matching `)''.
    /// Abort: parse.y:7173-7179 — posix non-interactive shells jump
    /// FORCE_EOF with status 1 (no `command' gate; GNU `command eval
    /// 'x=('` posix dies rc 1), otherwise the DISCARD arm contains it and
    /// eval returns 1.
    CompassignTokenError {
        line: usize,
        token: String,
        in_comsub: bool,
    },
}

/// Whether a compound-assignment list whose frame is the stack top is
/// enclosed by a substitution whose nested parse set shell_eof_token
/// to `)' — a command substitution, or a process substitution (both
/// are parsed by the matched-pair machinery: parse.y:4727 sets
/// shell_eof_token = ')' and parse.y:4759 restores it), so
/// report_syntax_error (parse.y:6858-6859) appends the
/// ` while looking for matching `)'' suffix to a token error inside
/// the list. A plain subshell frame does NOT set it (the subshell is
/// parsed by the same yyparse), so only Comsub frames and
/// procsub-shaped Plain frames (opener immediately after an unescaped
/// `<`/`>`) count.
fn compassign_matching_suffix(chars: &[char], stack: &[(usize, usize, OpenerKind)]) -> bool {
    stack[..stack.len().saturating_sub(1)]
        .iter()
        .any(|&(idx, _, kind)| {
            kind == OpenerKind::Comsub
                || (kind == OpenerKind::Plain
                    && idx > 0
                    && matches!(chars.get(idx - 1), Some('<' | '>')))
        })
}

/// The IO_NUMBER token read_token returns for a redirect whose fd is
/// written explicitly: a digit run immediately before the `<`/`>` that
/// starts at a token boundary (the number is the redirect token
/// itself, and error_token_from_token names the digits — `v=(a 2>x`
/// reports `2', while `v=(a x2>x` reports `>' because there the run
/// is the tail of a word). Returns the digit run as the token text.
fn io_number_token(chars: &[char], redirect_index: usize) -> Option<String> {
    let mut start = redirect_index;
    while start > 0 && chars[start - 1].is_ascii_digit() {
        start -= 1;
    }
    if start == redirect_index {
        return None;
    }
    let boundary = start == 0
        || chars[start - 1].is_whitespace()
        || matches!(chars[start - 1], '(' | ';' | '&' | '|');
    if !boundary {
        return None;
    }
    Some(chars[start..redirect_index].iter().collect())
}

/// Classify the unclosed-paren shape of an eval string the way GNU's parser
/// does, or return None to defer to the generic close-char scan (the `x=(`
/// compound-assignment EOF family and the `(( `/`$(( ` arithmetic roots keep
/// their own report lines there).
///
/// GNU structure being ported (all line references are the vendored
/// bash.git @b4608166 tree):
/// - a `(` immediately after `$` opens a command substitution; after `=` a
///   compound assignment; anything else is a plain subshell paren;
/// - inside a comsub, the body's own yyparse owns the diagnostic: a token
///   error exits 1 through FORCE_EOF (parse.y:4588-4596), an EOF returns
///   matched_pair_error without jumping (parse.y:4576-4587);
/// - at the eval-string main level the main yyparse fails into
///   evalstring.c:584-600, whose only exit is the posix ERREXIT gate —
///   never a reader abort (push_stream/pop_stream clear EOF_Reached per
///   stream, parse.y:1908/1915, so an eval-string parse error cannot stop
///   the outer script by itself).
/// rubash#3405: a redirect operator inside an unclosed comsub body
/// whose target word never arrives — the next meaningful character is
/// the newline ending the operator's line or the end of the input.
/// GNU's nested yyparse inside parse_comsub (parse.y:4549-4555) reads
/// the body as a token stream, so the redirection production
/// (parse.y:532) fails on that newline token BEFORE the matched-pair
/// EOF is ever reached: report_syntax_error names `newline' with the
/// "while looking for matching `)'" suffix (parse.y:6858-6859). The
/// scan re-walks the innermost unclosed comsub's body region with the
/// same quote/comment/paren discipline as the shape scan and returns
/// (char index, line) of the FIRST such operator at the body's own
/// nesting depth. Heredoc operators are excluded (their next word is
/// the delimiter by construction; an unterminated heredoc is the
/// warning family), as are operators inside nested frames (an arith
/// command's `>' is a comparison, and a nested frame's own streaming
/// errors belong to that frame's parse).
fn comsub_body_dangling_redirect(
    chars: &[char],
    stack: &[(usize, usize, OpenerKind)],
) -> Option<(usize, usize)> {
    let &(open_idx, open_line, _) = stack
        .iter()
        .rev()
        .find(|&&(_, _, kind)| kind == OpenerKind::Comsub)?;
    // A `$((` digraph frame is the arithmetic matched-pair scan, not a
    // streamed comsub body (parse.y:4463-4470): no token error class.
    if chars.get(open_idx + 1) == Some(&'(') {
        return None;
    }
    let mut index = open_idx + 1;
    let mut line = open_line;
    let mut depth = 0usize;
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    let mut token_boundary = true;
    while index < chars.len() {
        let ch = chars[index];
        if escaped {
            escaped = false;
            if ch == '\n' {
                line += 1;
            }
            token_boundary = false;
            index += 1;
            continue;
        }
        if single {
            if ch == '\'' {
                single = false;
            } else if ch == '\n' {
                line += 1;
            }
            index += 1;
            continue;
        }
        if double {
            if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                double = false;
            } else if ch == '\n' {
                line += 1;
            }
            index += 1;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '\'' => single = true,
            '"' => double = true,
            '\n' => line += 1,
            '#' if token_boundary => {
                while index + 1 < chars.len() && chars[index + 1] != '\n' {
                    index += 1;
                }
                index += 1;
                token_boundary = false;
                continue;
            }
            '(' => depth += 1,
            ')' => {
                if depth == 0 {
                    // The comsub's own close: the body ended cleanly
                    // before this point, so no dangling operator in it
                    // can be the unclosed tail's error.
                    return None;
                }
                depth -= 1;
            }
            '<' | '>' if depth == 0 => {
                // Heredoc operators (`<<`, `<<<`) take their delimiter
                // as the next word by construction — not this class.
                if ch == '<' && chars.get(index + 1) == Some(&'<') {
                    index += 2;
                    token_boundary = false;
                    continue;
                }
                let mut end = index + 1;
                // Operator extent: `>>`, `>&`, `>|`, `<&`, `<>`.
                match ch {
                    '>' if chars.get(end) == Some(&'>') => end += 1,
                    _ => {}
                }
                if matches!(chars.get(end), Some('&') | Some('|')) {
                    end += 1;
                } else if ch == '<' && chars.get(end) == Some(&'>') {
                    end += 1;
                }
                // Skip blanks and backslash-newline continuations: the
                // target word may legitimately live on the next line
                // after a continuation. A bare newline (or the end of
                // the input) where the target should be is the error.
                let mut probe = end;
                let mut probe_line = line;
                loop {
                    match chars.get(probe) {
                        Some(' ') | Some('\t') | Some('\r') => probe += 1,
                        Some('\\') if chars.get(probe + 1) == Some(&'\n') => {
                            probe += 2;
                            probe_line += 1;
                        }
                        _ => break,
                    }
                }
                if probe >= chars.len() || chars[probe] == '\n' {
                    return Some((index, probe_line));
                }
                index = end;
                token_boundary = false;
                continue;
            }
            _ => {}
        }
        token_boundary =
            ch.is_whitespace() || matches!(ch, ';' | '&' | '|' | '(' | ')' | '<' | '>');
        index += 1;
    }
    None
}

pub fn unclosed_comsub_eof_shape(
    input: &str,
    extglob_live: bool,
) -> Option<(UnclosedComsubShape, usize)> {
    let chars: Vec<char> = input.chars().collect();
    let mut index = 0usize;
    // (char index of `(`, string-relative open line, opener kind)
    let mut stack: Vec<(usize, usize, OpenerKind)> = Vec::new();
    let mut line = 1usize;
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    // Whether the previously consumed character was backslash-escaped:
    // an escaped `$`, `<`, `>` or pattern operator does not open its
    // construct (GNU: `x=(\$(a))` and `x=(a\!(b))` keep the bare-`(`
    // token error), so the word-internal readings below require the
    // unescaped form.
    let mut prev_escaped = false;
    // GNU read_token (parse.y:3630-3643, word-initial test :3937-3940): `#`
    // introduces a comment only at a token boundary — after start of input,
    // whitespace, or a separator (`;&|()<>`). Without this, quote and paren
    // characters inside comment text corrupt the quote state and the paren
    // stack: `eval ': || $( : # "\n)'` (modernish lib/modernish/adj/fatal.sh
    // FTL_CSCMTQUOT, rubash#282) dies on a fabricated "unexpected EOF while
    // looking for matching `)'" because the in-comment `"' swallowed the
    // newline and the closing `)'.
    let mut token_boundary = true;
    // rubash#3904 (A29): the first metachar token seen at a compound-
    // assignment frame's own level — (frame's `(` char index, token
    // line, token text, matching-suffix state at record time). GNU's
    // token loop fails on that token before EOF is ever classified,
    // but only while the list is still open where the input ends: a
    // list that later closes hands the string back to the real parser,
    // whose own verdict this scan must not pre-empt. The record is
    // therefore held and surfaced at EOF (or yielded to by a bare `(`
    // in the same frame), keyed by the frame's opener index so a
    // closed frame's record can never fire for a later list.
    let mut ansi_single = false;
    let mut compassign_element_start = false;
    let mut compassign_token_error: Option<(usize, usize, String, bool)> = None;
    while index < chars.len() {
        let ch = chars[index];
        if escaped {
            escaped = false;
            if ch == '\n' {
                line += 1;
            }
            // A backslash-quoted character is word text (read_token_word:
            // `\;#' keeps `#' mid-word), so it never ends a token.
            token_boundary = false;
            prev_escaped = true;
            compassign_element_start = false;
            index += 1;
            continue;
        }
        if ansi_single {
            if ch == '\\' {
                escaped = true;
            } else if ch == '\'' {
                ansi_single = false;
            } else if ch == '\n' {
                line += 1;
            }
            prev_escaped = false;
            compassign_element_start = false;
            index += 1;
            continue;
        }
        if single {
            if ch == '\'' {
                single = false;
            } else if ch == '\n' {
                line += 1;
            }
            prev_escaped = false;
            compassign_element_start = false;
            index += 1;
            continue;
        }
        if double {
            if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                double = false;
            } else if ch == '\n' {
                line += 1;
            } else if ch == '`' {
                // rubash#3664: a backquote inside double quotes opens a
                // command substitution whose body is a unit — GNU
                // read_token_word hands it to parse_matched_pair
                // (parse.y:5419-5440) and string_extract_double_quoted
                // runs in backquote mode (subst.c:925-932), so the
                // body's `"` bytes neither close the enclosing quote
                // nor toggle this scan's state. Skip the unit whole,
                // with the same backslash walk the unquoted backquote
                // arm below performs; without this, the body's first
                // `"` closed the quote here and a quoted `(` in the
                // body (`"`: "("`"`) landed on the paren stack as a
                // bare opener, fabricating a token error at EOF. An
                // unterminated unit consumes the rest of the input;
                // the still-open quote is the close-char scan's
                // verdict, not this scan's.
                index += 1;
                while index < chars.len() {
                    match chars[index] {
                        '\\' => index += 1,
                        '`' => break,
                        '\n' => line += 1,
                        _ => {}
                    }
                    index += 1;
                }
            }
            prev_escaped = false;
            compassign_element_start = false;
            index += 1;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '\'' => {
                if !prev_escaped && index > 0 && chars[index - 1] == '$' {
                    ansi_single = true;
                } else {
                    single = true;
                }
            }
            '"' => double = true,
            '\n' => line += 1,
            '[' if compassign_element_start
                && matches!(stack.last().map(|e| e.2), Some(OpenerKind::Compassign)) =>
            {
                let mut sub_idx = index + 1;
                let mut sub_line = line;
                let mut sub_depth = 1usize;
                let mut sub_single = false;
                let mut sub_double = false;
                let mut sub_escaped = false;
                let mut closed_at = None;
                while sub_idx < chars.len() {
                    let sc = chars[sub_idx];
                    if sub_escaped {
                        sub_escaped = false;
                        if sc == '\n' {
                            sub_line += 1;
                        }
                        sub_idx += 1;
                        continue;
                    }
                    if sub_single {
                        if sc == '\'' {
                            sub_single = false;
                        } else if sc == '\n' {
                            sub_line += 1;
                        }
                        sub_idx += 1;
                        continue;
                    }
                    if sub_double {
                        if sc == '\\' {
                            sub_escaped = true;
                        } else if sc == '"' {
                            sub_double = false;
                        } else if sc == '\n' {
                            sub_line += 1;
                        }
                        sub_idx += 1;
                        continue;
                    }
                    match sc {
                        '\\' => sub_escaped = true,
                        '\'' => sub_single = true,
                        '"' => sub_double = true,
                        '\n' => sub_line += 1,
                        '[' => sub_depth += 1,
                        ']' => {
                            sub_depth -= 1;
                            if sub_depth == 0 {
                                closed_at = Some((sub_idx, sub_line));
                                break;
                            }
                        }
                        _ => {}
                    }
                    sub_idx += 1;
                }
                if let Some((close_idx, close_line)) = closed_at {
                    index = close_idx + 1;
                    line = close_line;
                    prev_escaped = false;
                    token_boundary = false;
                    compassign_element_start = false;
                    continue;
                }
            }
            '#' if token_boundary => {
                // parse.y read_token -> parse_comment: a word-initial `#'
                // comments out the rest of the physical line. Comment text —
                // quotes and parens included — is discarded; the terminating
                // newline is left for the main loop so the line counter stays
                // GNU-exact.
                while index + 1 < chars.len() && chars[index + 1] != '\n' {
                    index += 1;
                }
                prev_escaped = false;
                index += 1;
                continue;
            }
            '`' => {
                // Old-style comsub: skip its balanced body.
                index += 1;
                while index < chars.len() {
                    match chars[index] {
                        '\\' => index += 1,
                        '`' => break,
                        '\n' => line += 1,
                        _ => {}
                    }
                    index += 1;
                }
            }
            '(' => {
                let prev = if index > 0 {
                    Some(chars[index - 1])
                } else {
                    None
                };
                let top = stack.last().map(|e| e.2);
                // Word-internal openers are not paren TOKENS:
                // read_token_word consumes them into the word being
                // read — `$(` (and the `$((` digraph) as a substitution,
                // `<(`/`>(` as a process substitution, and, under the
                // live extglob gate, a pattern operator's `(` as the
                // group's matched pair (parse.y:5466). This holds
                // inside a compound-assignment list (PST_COMPASSIGN)
                // exactly as elsewhere: only a BARE `(` there is the
                // parse.y:7173-7179 token error (`x=((`), so the
                // word-internal readings are tested before it
                // (rubash#2876). An escaped opener char opens nothing
                // (GNU keeps the token error for `x=(\$(a))`).
                let extglob_group = extglob_live
                    && !prev_escaped
                    && matches!(prev, Some('@' | '*' | '+' | '?' | '!'));
                if matches!(top, Some(OpenerKind::Compassign))
                    && !extglob_group
                    && !(!prev_escaped && matches!(prev, Some('$' | '<' | '>')))
                {
                    // rubash#3904 (A29): an earlier metachar token at
                    // this same list level is the loop's first bad
                    // token — read_token returns it before this `(` —
                    // so it, not the paren, owns the report
                    // (`v=(a; (echo` names `;').
                    if let Some((_, token_line, token, in_comsub)) =
                        compassign_token_error.as_ref().filter(|(frame_idx, ..)| {
                            stack.last().is_some_and(|&(idx, _, _)| idx == *frame_idx)
                        })
                    {
                        let open_line = stack.first().map_or(*token_line, |&(_, open, _)| open);
                        return Some((
                            UnclosedComsubShape::CompassignTokenError {
                                line: *token_line,
                                token: token.clone(),
                                in_comsub: *in_comsub,
                            },
                            open_line,
                        ));
                    }
                    let open_line = stack.first().map_or(line, |&(_, open, _)| open);
                    return Some((
                        UnclosedComsubShape::CompassignTokenError {
                            line,
                            token: "(".to_string(),
                            in_comsub: compassign_matching_suffix(&chars, &stack),
                        },
                        open_line,
                    ));
                }
                let kind = match top {
                    // Inside an extglob group every further `(` is
                    // depth in the same matched pair; a `$(` still
                    // opens its own substitution frame.
                    Some(OpenerKind::ExtglobGroup) if prev != Some('$') => OpenerKind::ExtglobGroup,
                    // Inside a `${` body a bare `(` is paren depth in
                    // the body text; a `$(` opens a substitution.
                    Some(OpenerKind::Brace) | Some(OpenerKind::BraceParen) if prev != Some('$') => {
                        OpenerKind::BraceParen
                    }
                    _ if extglob_group
                        && matches!(
                            top,
                            Some(OpenerKind::Compassign) | Some(OpenerKind::ExtglobGroup)
                        ) =>
                    {
                        OpenerKind::ExtglobGroup
                    }
                    _ => match prev {
                        Some('$') => OpenerKind::Comsub,
                        Some('=')
                            if super::continuation::nested_compassign_opener(&chars, index) =>
                        {
                            OpenerKind::Compassign
                        }
                        _ => OpenerKind::Plain,
                    },
                };
                stack.push((index, line, kind));
            }
            ')' => {
                // A `)` in the text of a `${` body (not closing a
                // paren depth inside it) is literal word text, not a
                // frame close: `${y:-a)b}` keeps its `)'.
                if !matches!(stack.last().map(|e| e.2), Some(OpenerKind::Brace)) {
                    if let Some((popped_idx, _, popped_kind)) = stack.pop() {
                        if popped_kind == OpenerKind::Compassign
                            && compassign_token_error
                                .as_ref()
                                .is_some_and(|(frame_idx, ..)| *frame_idx == popped_idx)
                        {
                            compassign_token_error = None;
                        }
                    }
                }
            }
            ';' | '&' | '|' | '<' | '>' => {
                // rubash#3904 (A29): a metachar at a compound-
                // assignment frame's own level is a token read_token
                // returns to parse_compound_assignment's loop, which
                // yyerrors on it (parse.y:7141-7159) — the token text
                // is error_token_from_token's (parse.y:6783-6830),
                // digraphs included, and an fd redirect names its
                // IO_NUMBER. Record the FIRST one against its frame;
                // it surfaces only if the frame is still open at EOF
                // (see the record's declaration). `<(`/`>(` are
                // process substitutions — word-internal, consumed by
                // the `(` arm — and `<<` is the heredoc family, whose
                // inputs this scan's callers never admit.
                if compassign_token_error.is_none() {
                    if let Some(&(frame_idx, _, OpenerKind::Compassign)) = stack.last() {
                        let next = chars.get(index + 1);
                        let token: Option<String> = match ch {
                            ';' => Some(
                                match (next, chars.get(index + 2)) {
                                    (Some(';'), Some('&')) => ";;&",
                                    (Some(';'), _) => ";;",
                                    (Some('&'), _) => ";&",
                                    _ => ";",
                                }
                                .to_string(),
                            ),
                            '&' => Some(if next == Some(&'&') { "&&" } else { "&" }.to_string()),
                            '|' => Some(
                                match next {
                                    Some('&') => "|&",
                                    Some('|') => "||",
                                    _ => "|",
                                }
                                .to_string(),
                            ),
                            '<' | '>' => {
                                if next == Some(&'(') || (ch == '<' && next == Some(&'<')) {
                                    None
                                } else if let Some(digits) = io_number_token(&chars, index) {
                                    Some(digits)
                                } else {
                                    Some(
                                        match (ch, next) {
                                            ('>', Some('>')) => ">>",
                                            ('>', Some('|')) => ">|",
                                            ('>', Some('&')) => ">&",
                                            ('<', Some('>')) => "<>",
                                            ('<', Some('&')) => "<&",
                                            ('<', _) => "<",
                                            _ => ">",
                                        }
                                        .to_string(),
                                    )
                                }
                            }
                            _ => None,
                        };
                        if let Some(token) = token {
                            compassign_token_error = Some((
                                frame_idx,
                                line,
                                token,
                                compassign_matching_suffix(&chars, &stack),
                            ));
                        }
                    }
                }
            }
            '{' => {
                // An unescaped `${` opens a parameter-expansion body
                // (parse_matched_pair): parens inside it are word
                // text. Modeled only where this scan tracks
                // word-internal constructs — directly inside a
                // compound-assignment list or one of its matched
                // groups — so main-level brace classification is
                // untouched.
                let top = stack.last().map(|e| e.2);
                if !prev_escaped
                    && matches!(chars.get(index.wrapping_sub(1)), Some('$'))
                    && matches!(
                        top,
                        Some(OpenerKind::Compassign)
                            | Some(OpenerKind::ExtglobGroup)
                            | Some(OpenerKind::Brace)
                            | Some(OpenerKind::BraceParen)
                    )
                {
                    stack.push((index, line, OpenerKind::Brace));
                }
            }
            '}' => {
                // Close the innermost modeled `${` body: paren-depth
                // frames belonging to the body go with it (GNU:
                // `${y:-(a}` ends at the `}'), but a substitution or
                // other construct frame above the body means the `}`
                // is that construct's text (`${y:-$(echo hi}` is
                // still waiting for the substitution's `)').
                if let Some(pos) = stack.iter().rposition(|e| e.2 == OpenerKind::Brace) {
                    if stack[pos + 1..]
                        .iter()
                        .all(|e| e.2 == OpenerKind::BraceParen)
                    {
                        stack.truncate(pos);
                    }
                }
            }
            _ => {}
        }
        prev_escaped = false;
        compassign_element_start =
            matches!(stack.last().map(|e| e.2), Some(OpenerKind::Compassign))
                && (ch.is_whitespace()
                    || (ch == '(' && stack.last().is_some_and(|&(idx, _, _)| idx == index)));
        token_boundary =
            ch.is_whitespace() || matches!(ch, ';' | '&' | '|' | '(' | ')' | '<' | '>');
        index += 1;
    }
    // rubash#3904 (A29): a metachar token recorded at a compound-
    // assignment frame's own level owns the report when that frame is
    // still open at EOF — GNU's token loop (parse.y:7141-7159) fails
    // on the token before EOF is ever classified, so this precedes
    // every EOF verdict below, including the compound-assignment
    // deferral.
    if let Some((frame_idx, token_line, token, in_comsub)) = &compassign_token_error {
        if stack
            .iter()
            .any(|&(idx, _, kind)| idx == *frame_idx && kind == OpenerKind::Compassign)
        {
            let open_line = stack.first().map_or(*token_line, |&(_, open, _)| open);
            return Some((
                UnclosedComsubShape::CompassignTokenError {
                    line: *token_line,
                    token: token.clone(),
                    in_comsub: *in_comsub,
                },
                open_line,
            ));
        }
    }
    let &(open_idx, open_line, open_kind) = stack.last()?;
    let newlines = input.matches('\n').count();
    // rubash#3405: a dangling redirect inside the innermost unclosed
    // comsub's body is a token error in the body's own yyparse, which
    // GNU reaches before any EOF classification — it preempts the
    // ComsubEof tail below and, when it sits earlier in the text than
    // an invalid-position paren, that paren's error too.
    let dangling_redirect = comsub_body_dangling_redirect(&chars, &stack);

    // `x=(` is the compound-assignment EOF family — its own report/exit
    // rules live in the generic close-char scan. The same deferral
    // covers a construct left open inside the list (an extglob group
    // or a `${` body): the unclosed tail belongs to that same family.
    if matches!(
        open_kind,
        OpenerKind::Compassign
            | OpenerKind::ExtglobGroup
            | OpenerKind::Brace
            | OpenerKind::BraceParen
    ) {
        return None;
    }

    // The first `(` that does not open in command position is where the
    // grammar fails: after a complete word it is shifted as a possible
    // function-definition paren and the NEXT token becomes the yacc error
    // (`echo (` -> `newline', `echo ((` -> `(', `echo (hi` -> `hi'). This
    // check precedes the arithmetic exemption: `echo ((` is this class
    // (GNU probe p16), while `(( `/`$(( ` in command position are not.
    // A command-position `((` dparen root parses its body as ARITHMETIC
    // (parse.y:3726-3733 read_token → parse_dparen → parse_arith_cmd), so
    // every nested `(` in that body is arithmetic grouping — never a yacc
    // token error. An unterminated body reports the P_ARITH EOF wording
    // through the generic close-char scan exactly like the bare `((1+2`
    // root; classifying an inner `1+(` as a token error broke the q1
    // family (`((1+(2` printed `unexpected token `2'' instead of
    // `unexpected EOF while looking for matching `)'', issue #516
    // follow-up). `echo ((` has no command-position root and keeps the
    // token-error class.
    if let Some(&(root_idx, root_line, root_kind)) = stack.first() {
        if root_kind == OpenerKind::Plain
            && (opens_in_command_position(&chars, root_idx) || arith_for_pair_at(&chars, root_idx))
            && chars.get(root_idx + 1) == Some(&'(')
        {
            // rubash#2780: the arithmetic-`for' root is the one dparen
            // root whose EOF report the generic close-char scan gets
            // wrong: its word machine does not carry `for' as a
            // command-position keyword, so no frame is pushed for the
            // pair and the scan's verdict reports the EOF line. GNU's
            // header read is parse_arith_cmd's parse_matched_pair
            // (parse.y:4957), whose EOF report names the pair's
            // start_lineno (parse.y:3908-3915) like every matched pair —
            // classify it here, where the pair is recognized. The pair's
            // interior is that one scan in GNU, so no token-error class
            // below can preempt it. A command-position `((` root keeps
            // the deferral: the generic scan reports it correctly.
            if arith_for_pair_at(&chars, root_idx) {
                return Some((UnclosedComsubShape::ArithEof { line: root_line }, root_line));
            }
            return None;
        }
    }
    let invalid = stack
        .iter()
        .enumerate()
        .find(|&(pos, &(idx, _, kind))| {
            kind == OpenerKind::Plain
                && !opens_in_command_position(&chars, idx)
                && !arith_internal_frame(&stack, pos, &chars)
                // The arithmetic-`for' header pair (`for ((...`) is a
                // grammar opener, not a word-paren: neither of its two
                // frames is the #516 token error (rubash#2749 —
                // `for ((i=0;i<3;i++' at EOF is the matched-pair EOF
                // report, not `syntax error near unexpected token `('').
                && !arith_for_pair_at(&chars, idx)
                && !(idx > 0
                    && chars.get(idx - 1) == Some(&'(')
                    && arith_for_pair_at(&chars, idx - 1))
        })
        .map(|(_, &(idx, line, _))| (idx, line));
    if let Some((dangling_idx, dangling_line)) = dangling_redirect {
        let preempts_paren = invalid.as_ref().is_none_or(|&(idx, _)| dangling_idx < idx);
        if preempts_paren {
            return Some((
                UnclosedComsubShape::ComsubBodyTokenError {
                    line: dangling_line,
                    token: "newline".to_string(),
                },
                dangling_line,
            ));
        }
    }
    if let Some((idx, line)) = invalid {
        let inside_comsub = stack
            .iter()
            .any(|&(enc_idx, _, kind)| enc_idx < idx && kind == OpenerKind::Comsub);
        let token = if inside_comsub {
            token_after_paren(&chars, idx)
        } else {
            main_level_paren_token_name(&chars, idx)
        };
        return if inside_comsub {
            Some((
                UnclosedComsubShape::ComsubBodyTokenError { line, token },
                line,
            ))
        } else {
            Some((
                UnclosedComsubShape::MainLevelTokenError { line, token },
                line,
            ))
        };
    }

    // `(( `/`$(( ` arithmetic roots: matched-pair constructs with their
    // own report/exit rules — leave them to the generic close-char scan
    // (GNU probes p27/p28: both report at the OPEN line, which is the
    // generic path's behavior).
    if open_idx > 0 && chars[open_idx - 1] == '(' {
        return None;
    }
    // rubash#2342: the same `$((` arithmetic root with every inner paren
    // already closed — only the `$` frame of the digraph is left on the
    // stack (e.g. `$(( (2))`). Contiguous `$((` IS the arithmetic opener
    // in GNU's lexer; the comsub+subshell reading requires `$( (` with a
    // space, whose frame is followed by a blank and stays a ComsubEof.
    // This frame is therefore not a ComsubEof either: defer to the
    // generic close-char scan, which reports the arithmetic construct
    // at its open line (GNU parse.y:3912 start_lineno) instead of the
    // comsub EOF line.
    if open_kind == OpenerKind::Comsub && chars.get(open_idx + 1) == Some(&'(') {
        return None;
    }
    // rubash#2342, nested case: the same `$((` arithmetic root with
    // grouping parens still open inside it (e.g. `$(( (echo`). GNU
    // never reads the digraph as comsub+subshell at all: parse_comsub
    // peeks the second `(` and hands the whole construct to the
    // arithmetic matched-pair scan (parse.y:4463-4470, POSIX interp
    // 217 — arithmetic has precedence), inside which every further
    // `(` is a grouping count, and that scan's EOF reports its
    // start_lineno — the arithmetic open line (parse.y:3908-3915).
    // So when a `$((` digraph frame is on the stack and every frame
    // above it is a plain paren, the unclosed tail is that one
    // arithmetic scan, not a comsub: report the digraph's open line
    // (ArithEof). A comsub or compassign frame above the digraph is
    // a genuinely nested construct and keeps the classification
    // below.
    if let Some(digraph_pos) = stack
        .iter()
        .position(|&(idx, _, kind)| kind == OpenerKind::Comsub && chars.get(idx + 1) == Some(&'('))
    {
        if stack[digraph_pos + 1..]
            .iter()
            .all(|&(_, _, kind)| kind == OpenerKind::Plain)
        {
            let (_, digraph_line, _) = stack[digraph_pos];
            return Some((
                UnclosedComsubShape::ArithEof { line: digraph_line },
                digraph_line,
            ));
        }
    }

    // EOF shapes. A comsub anywhere in the enclosing chain keeps the
    // comsub EOF wording (probe m8: `$( (` is a matched-pair EOF inside the
    // comsub's own yyparse, shell_eof_token == ')').
    let any_comsub = stack.iter().any(|&(_, _, kind)| kind == OpenerKind::Comsub);
    if any_comsub {
        if let Some((_, dangling_line)) = dangling_redirect {
            return Some((
                UnclosedComsubShape::ComsubBodyTokenError {
                    line: dangling_line,
                    token: "newline".to_string(),
                },
                dangling_line,
            ));
        }
        return Some((
            UnclosedComsubShape::ComsubEof { line: newlines + 1 },
            open_line,
        ));
    }
    // Plain subshell at the main level: the bash-5.3 compoundcmd EOF report.
    Some((
        UnclosedComsubShape::PlainSubshellEof {
            line: newlines + 1,
            open_line,
        },
        open_line,
    ))
}

/// Locate the innermost unclosed `${<funsub_char>...` body in `input`
/// (GNU `parse_comsub`, `parse.y:4472-4490`: `FUNSUB_CHAR` is blank,
/// newline, or `|`). Returns `(body_start_byte, body_start_line)`
/// where `body_start_byte` is right after `${<char>` (or right at `\n`
/// for `${\n...` so line numbers match `parse.y:4482-4483`).
pub fn unclosed_funsub_body_start(input: &str) -> Option<(usize, usize)> {
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0usize;
    let mut line = 1usize;
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    let mut token_boundary = true;
    let mut last_unclosed: Option<(usize, usize)> = None;

    while i < chars.len() {
        let ch = chars[i];
        if escaped {
            escaped = false;
            token_boundary = false;
            if ch == '\n' {
                line += 1;
            }
            i += 1;
            continue;
        }
        if single {
            if ch == '\'' {
                single = false;
            } else if ch == '\n' {
                line += 1;
            }
            i += 1;
            continue;
        }
        if double {
            if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                double = false;
            } else if ch == '\n' {
                line += 1;
            } else if ch == '`' {
                i += 1;
                while i < chars.len() {
                    match chars[i] {
                        '\\' => {
                            i += 1;
                            if chars.get(i) == Some(&'\n') {
                                line += 1;
                            }
                        }
                        '`' => break,
                        '\n' => line += 1,
                        _ => {}
                    }
                    i += 1;
                }
            } else if ch == '$'
                && chars.get(i + 1) == Some(&'{')
                && matches!(chars.get(i + 2), Some(' ' | '\t' | '\n' | '|'))
            {
                if let Some(end) = super::alias_stream::skip_funsub_body(&chars, i + 1) {
                    line += chars[i..end].iter().filter(|&&c| c == '\n').count();
                    i = end;
                    continue;
                }
                let body_char_idx = if chars.get(i + 2) == Some(&'\n') {
                    i + 2
                } else {
                    i + 3
                };
                last_unclosed = Some((body_char_idx, line));
                double = false;
                token_boundary = true;
                i = body_char_idx;
                continue;
            }
            i += 1;
            continue;
        }

        match ch {
            '\\' => {
                escaped = true;
                token_boundary = false;
            }
            '\'' => {
                single = true;
                token_boundary = false;
            }
            '"' => {
                double = true;
                token_boundary = false;
            }
            '\n' => {
                line += 1;
                token_boundary = true;
            }
            '#' if token_boundary => {
                while i + 1 < chars.len() && chars[i + 1] != '\n' {
                    i += 1;
                }
            }
            '`' => {
                i += 1;
                while i < chars.len() {
                    match chars[i] {
                        '\\' => {
                            i += 1;
                            if chars.get(i) == Some(&'\n') {
                                line += 1;
                            }
                        }
                        '`' => break,
                        '\n' => line += 1,
                        _ => {}
                    }
                    i += 1;
                }
                token_boundary = false;
            }
            '$' if chars.get(i + 1) == Some(&'{')
                && matches!(chars.get(i + 2), Some(' ' | '\t' | '\n' | '|')) =>
            {
                if let Some(end) = super::alias_stream::skip_funsub_body(&chars, i + 1) {
                    line += chars[i..end].iter().filter(|&&c| c == '\n').count();
                    i = end;
                    token_boundary = false;
                    continue;
                }
                let body_char_idx = if chars.get(i + 2) == Some(&'\n') {
                    i + 2
                } else {
                    i + 3
                };
                last_unclosed = Some((body_char_idx, line));
                token_boundary = true;
                i = body_char_idx;
                continue;
            }
            ' ' | '\t' | ';' | '&' | '|' | '(' | ')' | '<' | '>' => {
                token_boundary = true;
            }
            _ => {
                token_boundary = false;
            }
        }
        i += 1;
    }

    last_unclosed.map(|(body_char_idx, body_line)| {
        let byte = input
            .char_indices()
            .nth(body_char_idx)
            .map(|(b, _)| b)
            .unwrap_or(input.len());
        (byte, body_line)
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OpenerKind {
    /// `$(`
    Comsub,
    /// `name=(`
    Compassign,
    /// A pattern operator's `(` under the live extglob gate, inside a
    /// compound-assignment list: the balanced group is element word
    /// text (parse.y:5466 read_token_word / parse_matched_pair).
    ExtglobGroup,
    /// A `${` body modeled inside a compound-assignment list: parens
    /// in the body are word text (parse_matched_pair).
    Brace,
    /// Paren depth inside a `Brace` body.
    BraceParen,
    /// any other `(`
    Plain,
}

/// Is the `(` at `idx` the first paren of an arithmetic-`for' opener?
/// GNU's arith_for_command (parse.y:945) reads FOR `((` as the header's
/// opening: the reserved word `for` at command position plus the glued
/// `((` pair is one grammar opener — not a subshell and not the #516
/// word-paren (which needs a command NAME before the paren). An
/// argument-position `for` (`echo for ((`) does not qualify: the word
/// itself must open in command position.
fn arith_for_pair_at(chars: &[char], idx: usize) -> bool {
    if chars.get(idx) != Some(&'(') || chars.get(idx + 1) != Some(&'(') {
        return false;
    }
    let mut end = idx;
    while end > 0 && matches!(chars[end - 1], ' ' | '\t' | '\r') {
        end -= 1;
    }
    let mut start = end;
    while start > 0 && (chars[start - 1].is_alphanumeric() || chars[start - 1] == '_') {
        start -= 1;
    }
    chars[start..end] == ['f', 'o', 'r'] && opens_in_command_position(chars, start)
}

/// Does the `(` at `idx` open in command position? Scanning backwards over
/// horizontal whitespace, a boundary character (start of input, newline,
/// `;`, `&`, `|`, or an enclosing `(`) means a command may start here;
/// anything else (a word character, `)`, `=`, a redirection operator, a
/// closing quote) means the `(` follows body text — an invalid position.
fn opens_in_command_position(chars: &[char], idx: usize) -> bool {
    let mut i = idx;
    while i > 0 {
        i -= 1;
        match chars[i] {
            ' ' | '\t' | '\r' => continue,
            '\n' | ';' | '&' | '|' | '(' => return true,
            _ => return false,
        }
    }
    true
}

/// Is the plain frame at stack position `pos` arithmetic-internal —
/// nested directly inside a `$((` digraph frame, i.e. its nearest
/// non-plain enclosing frame is the digraph? Such parens are grouping
/// counts in GNU's arithmetic matched-pair scan (parse_comsub hands
/// `$((` to parse_matched_pair, parse.y:4463-4470), never yyparse
/// tokens, so the invalid-position classification must not claim
/// them: the `(` in `$((a (b` is arithmetic text, and GNU reports
/// the arithmetic EOF there, not a token error.
fn arith_internal_frame(stack: &[(usize, usize, OpenerKind)], pos: usize, chars: &[char]) -> bool {
    stack[..pos]
        .iter()
        .rev()
        .find(|&&(_, _, kind)| kind != OpenerKind::Plain)
        .is_some_and(|&(idx, _, kind)| {
            kind == OpenerKind::Comsub && chars.get(idx + 1) == Some(&'(')
        })
}

/// The operator token starting at `chars[i]`, maximal-munch per GNU
/// read_token (parse.y:3630-3800), or None when the character starts no
/// operator. Spelling table byte-verified against GNU bash 5.3.20
/// (rubash#3405): `;;`/`;&`/`;;&`, `||`/`|&`, `&&`/`&>>`/`&>`,
/// `>>`/`>&`/`>|`, `<<<`/`<<-`/`<<`/`<>`/`<&`. Note `>>|` names `>>`
/// (the `|` is a separate token) and `>>>` names `>>`.
fn operator_token_at(chars: &[char], i: usize) -> Option<String> {
    let c = *chars.get(i)?;
    let n = |j: usize| chars.get(j).copied();
    let text: &str = match c {
        ';' => match (n(i + 1), n(i + 2)) {
            (Some(';'), Some('&')) => ";;&",
            (Some(';'), _) => ";;",
            (Some('&'), _) => ";&",
            _ => ";",
        },
        '|' => match n(i + 1) {
            Some('|') => "||",
            Some('&') => "|&",
            _ => "|",
        },
        '&' => match (n(i + 1), n(i + 2)) {
            (Some('&'), _) => "&&",
            (Some('>'), Some('>')) => "&>>",
            (Some('>'), _) => "&>",
            _ => "&",
        },
        '>' => match n(i + 1) {
            Some('>') => ">>",
            Some('&') => ">&",
            Some('|') => ">|",
            _ => ">",
        },
        '<' => match (n(i + 1), n(i + 2)) {
            (Some('<'), Some('<')) => "<<<",
            (Some('<'), Some('-')) => "<<-",
            (Some('<'), _) => "<<",
            (Some('>'), _) => "<>",
            (Some('&'), _) => "<&",
            _ => "<",
        },
        _ => return None,
    };
    Some(text.to_string())
}

/// The token a yacc error names for a `(` in invalid position: the grammar
/// shifts the paren (function-definition candidate) and fails on the NEXT
/// token — EOF/newline is reported as `newline' (GNU probe p14: `eval
/// 'echo ('` names `newline' though the string has none), another `(` as
/// `(', otherwise the following word's text (p21: `echo (hi' names `hi').
fn token_after_paren(chars: &[char], open_idx: usize) -> String {
    let mut i = open_idx + 1;
    while i < chars.len() && matches!(chars[i], ' ' | '\t' | '\r') {
        i += 1;
    }
    if i >= chars.len() || matches!(chars[i], '\n') {
        return "newline".to_string();
    }
    if chars[i] == '(' {
        return "(".to_string();
    }
    if chars[i] == '#' {
        // A `#' here is word-initial (parse.y:3937-3940): it comments out the
        // rest of the line, so the next token the grammar sees is the
        // newline / end of string.
        return "newline".to_string();
    }
    // GNU read_token's operator lexing (parse.y:3630-3800): the token after
    // an invalid `(` can itself be an operator — `>`, `;`, `|`, `&&` and
    // their compounds name themselves (rubash#3405: `x=$(echo (>` names
    // `>`, `x=$(echo (&&` names `&&`). The word scan below stops at the
    // first operator character and would return an empty token, so
    // operators take their own maximal-munch arm before it; a digit-led
    // word (`2>`) still falls through to the word scan, which names the
    // digits alone.
    if let Some(op) = operator_token_at(chars, i) {
        return op;
    }
    let start = i;
    while i < chars.len()
        && !matches!(
            chars[i],
            ' ' | '\t' | '\r' | '\n' | '(' | ')' | ';' | '&' | '|' | '<' | '>' | '`'
        )
    {
        i += 1;
    }
    chars[start..i].iter().collect()
}

/// The yacc token a TOP-LEVEL invalid-position `(` names. The grammar
/// shifts a `(` after EXACTLY ONE ordinary word as a function-definition
/// candidate and fails on the NEXT token (`echo (` -> `newline`,
/// `echo (hi` -> `hi`); two or more words, a redirection or an assignment
/// prefix have no `(` production at all, so the error names the `(` itself
/// (`echo x (y`, `x=1 (a`, the #516 F181 pattern word — GNU probes p14 /
/// p16 / p21 and the q-series).
fn main_level_paren_token_name(chars: &[char], idx: usize) -> String {
    let mut words = 0usize;
    let mut saw_redirect = false;
    let mut saw_equals = false;
    let mut in_word = false;
    let mut i = idx;
    while i > 0 {
        i -= 1;
        match chars[i] {
            '\n' | ';' | '&' | '|' | '(' => break,
            '<' | '>' => {
                saw_redirect = true;
                in_word = false;
            }
            ' ' | '\t' | '\r' => in_word = false,
            '=' => {
                saw_equals = true;
                in_word = false;
            }
            _ => {
                if !in_word {
                    words += 1;
                }
                in_word = true;
            }
        }
    }
    if words == 1 && !saw_redirect && !saw_equals {
        token_after_paren(chars, idx)
    } else {
        "(".to_string()
    }
}

/// Skip a `parse_matched_pair` expansion unit (`\`...``, `$(...)`, `$((...))`,
/// `${...}`, `$[...]`) at `index` inside an extglob group body.
/// Returns `None` if `chars[index]` does not open such a unit, `Some(Some(end))`
/// when the unit closes at `end`, or `Some(None)` if the unit is unclosed.
fn skip_extglob_unit(chars: &[char], index: usize) -> Option<Option<usize>> {
    match chars[index] {
        '`' => Some(skip_backtick_corrected(chars, index)),
        '$' => match chars.get(index + 1) {
            Some('(') => {
                if chars.get(index + 2) == Some(&'(')
                    && super::dollar_double_paren_is_arithmetic(
                        &chars[index + 1..].iter().collect::<String>(),
                    )
                {
                    Some(skip_arith_substitution_corrected(chars, index + 3))
                } else {
                    Some(skip_parenthesized_unit_corrected(chars, index + 1))
                }
            }
            Some('{') => {
                let (end, _, closed) = skip_braced_unit_scan(chars, index + 1);
                Some(closed.then_some(end))
            }
            Some('[') => Some(dollar_word_group_len(chars, index + 1, '[', ']')),
            _ => None,
        },
        _ => None,
    }
}

/// Quote/backslash-aware balanced-paren scan for an extglob pattern group
/// body (GNU parse_matched_pair, parse.y:3877: quotes nest, backslash
/// escapes, nested `(`/`)` count, and `` `...` `` / `$(...)` / `${...}` /
/// `$[...]` are scanned as their own matched-pair units). `open` is the index
/// of the `(`; returns the index past its matching `)` or `None` when EOF is
/// reached first.
pub(crate) fn skip_extglob_group_chars(chars: &[char], open: usize) -> Option<usize> {
    let mut depth = 1usize;
    let mut index = open + 1;
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    while index < chars.len() {
        let c = chars[index];
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        if single {
            if c == '\'' {
                single = false;
            }
            index += 1;
            continue;
        }
        if double {
            if c == '\\' {
                escaped = true;
            } else if c == '"' {
                double = false;
            } else if let Some(unit) = skip_extglob_unit(chars, index) {
                index = unit?;
                continue;
            }
            index += 1;
            continue;
        }
        if let Some(unit) = skip_extglob_unit(chars, index) {
            index = unit?;
            continue;
        }
        match c {
            '\\' => escaped = true,
            '\'' => single = true,
            '"' => double = true,
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(index + 1);
                }
            }
            _ => {}
        }
        index += 1;
    }
    None
}

/// Runtime `extended_glob` mirror for the text-level subscript pre-scan:
/// given one physical line's chars, return the updated extglob state. GNU
/// reads a script incrementally and executes each command before parsing
/// the next (so a `shopt -s extglob` line has already run when later lines
/// are parsed); only bare top-level `shopt` commands on this line are
/// recognized — `;`-separated segments each get a chance, quoted or
/// indirected flips stay out of scope and keep the previous state.
fn shopt_line_sets_extglob(line: &[char], current: bool) -> bool {
    let text: String = line.iter().collect();
    let mut result = current;
    for segment in text.split(';') {
        let mut tokens = segment.split_whitespace();
        if tokens.next() != Some("shopt") {
            continue;
        }
        let mut set: Option<bool> = None;
        for tok in tokens {
            if tok.starts_with('-') && tok != "--" && tok.len() > 1 {
                for flag in tok.chars().skip(1) {
                    match flag {
                        's' => set = Some(true),
                        'u' => set = Some(false),
                        _ => {}
                    }
                }
                continue;
            }
            if tok == "extglob" {
                if let Some(value) = set {
                    result = value;
                }
                // A later `-s`/`-u` + `extglob` on the same line wins.
                set = None;
            }
        }
    }
    result
}

fn is_command_position_boundary(word: &str) -> bool {
    matches!(
        word,
        "if" | "then"
            | "elif"
            | "else"
            | "fi"
            | "while"
            | "until"
            | "do"
            | "done"
            | "esac"
            | "!"
            | "time"
            | "coproc"
            | "{"
            | "}"
    )
}

/// Length (in chars, ending just past the closer) of an extglob pattern
/// group whose `(` sits at `open`, consumed the way GNU read_token_word's
/// extglob arm does (parse.y:5466-5475): parse_matched_pair over the
/// `(...)` span with its own quote/backslash state and nesting count.
/// Returns `None` when the group never closes. The PATTERN_CHAR admission
/// (`@ * + ? !`, syntax.h:90-92) and the extglob gate are judged by the
/// callers — this is only the balanced-span walker.
pub(crate) fn extglob_pattern_group_len(chars: &[char], open: usize) -> Option<usize> {
    let mut depth = 1usize;
    let mut index = open + 1;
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
        match ch {
            '\\' if !single => escaped = true,
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '(' if !single && !double => depth += 1,
            ')' if !single && !double => {
                depth -= 1;
                if depth == 0 {
                    return Some(index + 1);
                }
            }
            _ => {}
        }
        index += 1;
    }
    None
}

/// Length (in bytes, ending just past the closer) of the `[...]` array
/// subscript span whose `[` sits at `text[0]` — the same scan as
/// `arraysub_span_len` (same GNU owner, parse.y:5635-5651), but over the
/// string itself so storage splitters never `collect()` the whole rest of
/// the input into a `Vec<char>` just to measure one span (rubash#618: that
/// collect made every assoc segment cost O(remaining input), i.e. the whole
/// parse O(n^2)). Returns a byte index, always a char boundary (it stops
/// just past the ASCII `]`).
pub(crate) fn arraysub_span_len_str(text: &str) -> Option<usize> {
    let mut bytes = text.char_indices();
    // The caller guarantees `text[0] == '['`; depth starts covered.
    match bytes.next() {
        Some((_, '[')) => {}
        _ => return None,
    }
    let mut depth = 1usize;
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    for (off, ch) in bytes {
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if !single => escaped = true,
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '[' if !single && !double => depth += 1,
            ']' if !single && !double => {
                depth -= 1;
                if depth == 0 {
                    return Some(off + 1);
                }
            }
            _ => {}
        }
    }
    None
}

/// Length (in chars, ending just past the closer) of the `[...]` array
/// subscript span whose `[` sits at `chars[0]`, consumed the way GNU
/// read_token_word's element arm does under PST_COMPASSIGN
/// (parse.y:5635-5651): parse_matched_pair('[', ']', P_ARRAYSUB) with its
/// own quote/backslash state and nested `[` pairs, the span copied into
/// the word by strcpy (parse.y:5645-5647) — spaces inside are word DATA,
/// never element boundaries. Returns `None` when the `]` never comes (the
/// read-time EOF family owns that diagnostic; the splitters only walk
/// already-admitted bodies). The element-leading admission (token_index ==
/// 0 under PST_COMPASSIGN, parse.y:5637) is judged by the callers.
pub(crate) fn arraysub_span_len(chars: &[char]) -> Option<usize> {
    let mut depth = 1usize;
    let mut index = 1usize;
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
        match ch {
            '\\' if !single => escaped = true,
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '[' if !single && !double => depth += 1,
            ']' if !single && !double => {
                depth -= 1;
                if depth == 0 {
                    return Some(index + 1);
                }
            }
            _ => {}
        }
        index += 1;
    }
    None
}

/// rubash#390 q1: GNU read_token hands a `((` at a command position to
/// parse_dparen (parse.y:3726-3733) -> parse_arith_cmd (parse.y:4970), whose
/// parse_matched_pair(`(', `)', P_ARITH) scan counts parens across lines
/// with quote recursions (parse.y:4040-4051) and backslash escapes
/// (parse.y:3997-3998); EOF with the count still positive is the
/// `unexpected EOF while looking for matching `)'' report at the line the
/// group opened (parse.y:3908-3915, start_lineno) with exit 2 (the
/// `error yacc_EOF' production forces EX_BADUSAGE only when the status is
/// still 0 - parse.y:484-490).
///
/// Class A probe set (`((1+2', `((1+(2', `((x=(', `((x=()'): rc 2, `)' at
/// the `((` line. This walker answers one question for the diagnostic
/// router: given the 1-based `open_line` of an unclosed command `(`, does
/// that line start a `((` whose P_ARITH group NEVER closes before end of
/// input?
/// rubash#435: does `input` (the text read so far) end inside an OPEN
/// command-position `((` arithmetic group? GNU parse.y:3726-3733 read_token
/// hands a reserved-word-acceptable `((` to parse_dparen (parse.y:4895),
/// whose parse_matched_pair (P_ARITH) scan (parse.y:4963-4978) reads across
/// physical newlines — read_secondary_line keeps pulling lines until the
/// group closes. The batch tokenizer's logical-line completeness decision
/// therefore needs the same question the EOF diagnostic asks
/// (`dparen_arith_group_never_closes`, rubash#390 q1), asked about the
/// whole accumulated text instead of one line: a `((` whose group has not
/// closed as arithmetic yet means the construct is incomplete and the next
/// physical line belongs to it.
///
/// The scan mirrors parse_dparen's character rules: quote spans and
/// `$(` / `${` / `$[` units are opaque (parse.y:4138-4186
/// parse_dollar_word consumes them; their parens never count), a `#` in
/// command position comments to end of line (parse.y:3922), and a `((`
/// that closes WITHOUT the trailing `)` is the nested-subshell
/// reinterpretation (parse.y:4938-4948) — the reader then continues
/// normally, so only a group that never closes keeps the line open.
pub(crate) fn dparen_arith_group_open_at_end(input: &str) -> bool {
    let chars: Vec<char> = input.chars().collect();
    let len = chars.len();
    let mut index = 0usize;
    // GNU reserved_word_acceptable (parse.y:5899): start of input and the
    // positions after `;` `&` `|` `(` and newlines accept the `((` dispatch;
    // blanks keep the current answer.
    let mut command_position = true;
    while index < len {
        match chars[index] {
            '\\' => {
                index += 2;
                command_position = false;
                continue;
            }
            '\'' => {
                index += 1;
                while index < len && chars[index] != '\'' {
                    index += 1;
                }
                command_position = false;
            }
            '"' => {
                index += 1;
                while index < len {
                    if chars[index] == '\\' {
                        index += 2;
                        continue;
                    }
                    if chars[index] == '"' {
                        break;
                    }
                    index += 1;
                }
                command_position = false;
            }
            '`' => {
                index += 1;
                while index < len {
                    if chars[index] == '\\' {
                        index += 2;
                        continue;
                    }
                    if chars[index] == '`' {
                        break;
                    }
                    index += 1;
                }
                command_position = false;
            }
            '$' if matches!(chars.get(index + 1), Some('(' | '{' | '[')) => {
                let (open, close) = match chars[index + 1] {
                    '(' => ('(', ')'),
                    '{' => ('{', '}'),
                    _ => ('[', ']'),
                };
                // parse_dollar_word consumes the unit; its interior never
                // shifts command position. An unterminated unit (a `$((`
                // whose parens are still open — `(( c=$((a+1),` mid-body) is
                // itself an incomplete construct: keep reading until the
                // dedicated substitution gates can settle it.
                match dollar_word_group_len(&chars, index + 1, open, close) {
                    Some(end) => {
                        index = end;
                        command_position = false;
                        continue;
                    }
                    None => return true,
                }
            }
            '#' if command_position => {
                // parse.y:3922: word-initial `#` runs to end of line; the
                // newline after it restores command position.
                while index < len && chars[index] != '\n' {
                    index += 1;
                }
                continue;
            }
            '(' => {
                if command_position && chars.get(index + 1) == Some(&'(') {
                    return match paren_group_close(&chars, index + 2) {
                        // Group never closes in the text read so far: the
                        // construct is incomplete — keep reading.
                        None => true,
                        Some(close) => {
                            // parse.y:4976: a `)` right after the matched
                            // group makes this a closed arithmetic command;
                            // the reader resumes past `))`. Anything else is
                            // the subshell reinterpretation and continues
                            // after the group's own closer.
                            if chars.get(close + 1) == Some(&')') {
                                index = close + 2;
                            } else {
                                index = close + 1;
                            }
                            command_position = false;
                            continue;
                        }
                    };
                }
                command_position = false;
            }
            '\n' | ';' | '&' | '|' => command_position = true,
            c if c.is_whitespace() => {}
            _ => command_position = false,
        }
        index += 1;
    }
    false
}

pub(crate) fn dparen_arith_group_never_closes(input: &str, open_line: usize) -> bool {
    let chars: Vec<char> = input.chars().collect();
    let Some(start) = dparen_open_index(&chars, open_line) else {
        return false;
    };
    paren_group_close(&chars, start + 2).is_none()
}

/// rubash#390 q1 class B: the P_ARITH group CLOSES but the next character
/// is not `)` - GNU reinterprets the `((` as a nested subshell
/// (parse.y:4938-4948) whose pushed body re-lexes as `( span-minus-closer
/// )'. When that reparse leaves a compound assignment `name=(` still open
/// at a CLEAN EOF, parse_compound_assignment's yacc_EOF arm reports
/// `unexpected EOF while looking for matching `)'' at the line the
/// compound opened (parse.y:7151-7152, orig_line_number - the `((` line
/// for a same-line construct) and sets EXECUTION_FAILURE
/// (parse.y:7167-7169) - exit 1, which the `error yacc_EOF' production
/// keeps (parse.y:489-490 only forces 2 when the status is still 0).
/// Probe set (`((X=([))]`, `((X=([))]x`): rc 1, `)' at line 1. Contrast
/// shapes that stay with the existing wording: an unterminated `[` array
/// subscript inside the compound reports `]' (parse.y:3908-3915 with
/// close=`]', e.g. `((x=([y))`), and a fully-closed inner subshell leaves
/// only the outer `(` open (parse.y:6892-6901, e.g. `((x=(y))`).
pub(crate) fn dparen_subshell_reparse_compound_eof(input: &str, open_line: usize) -> bool {
    let chars: Vec<char> = input.chars().collect();
    let Some(start) = dparen_open_index(&chars, open_line) else {
        return false;
    };
    // The P_ARITH span starts just past the second `(` of `((` and includes
    // its balancing `)`.
    let Some(close) = paren_group_close(&chars, start + 2) else {
        return false;
    };
    // parse_arith_cmd:4976 - the character after the matched group decides;
    // `)` means a real arithmetic command, everything else the subshell
    // reinterpretation.
    if chars.get(close + 1) == Some(&')') {
        return false;
    }
    // The pushed body: parse.y:4999-5002 - '(' + span without its last
    // character + ')' (the span's closer becomes the subshell's closer).
    let span = &chars[start + 2..=close];
    let mut body: Vec<char> = Vec::with_capacity(chars.len());
    body.push('(');
    body.extend_from_slice(&span[..span.len() - 1]);
    body.push(')');
    body.extend_from_slice(&chars[close + 1..]);

    // Re-lex the body the way the parser does: the leading `(` opens the
    // inner subshell; `name=(` opens a compound assignment
    // (parse.y:5653-5658); a `[` at element start consumes the matched
    // `[...]` as word data (parse.y:5635-5651) - across the pushed-string
    // boundary into the real input tail; a `)` at element position closes
    // the compound (parse.y:7140's loop exit).
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    let mut paren_depth = 1usize; // the pushed body's own leading `(`
    let mut compassign_depth = 0usize;
    let mut word = String::new();
    let mut element_start = true;
    let mut index = 0usize;
    while index < body.len() {
        let ch = body[index];
        if escaped {
            escaped = false;
            word.push(ch);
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
            if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                double = false;
            }
            index += 1;
            continue;
        }
        match ch {
            '\\' => {
                escaped = true;
                word.clear();
            }
            '\'' => {
                single = true;
                word.clear();
            }
            '"' => {
                double = true;
                word.clear();
            }
            c if c.is_whitespace() => {
                word.clear();
                if compassign_depth > 0 {
                    element_start = true;
                }
            }
            '(' => {
                // `name=(` opens a compound assignment only when the word so
                // far is an identifier ending at `=` (parse.y:5653).
                if word.ends_with('=')
                    && !word[..word.len() - 1].is_empty()
                    && word[..word.len() - 1]
                        .chars()
                        .all(|c| c == '_' || c.is_ascii_alphanumeric())
                {
                    compassign_depth += 1;
                    element_start = true;
                } else {
                    paren_depth += 1;
                }
                word.clear();
            }
            ')' => {
                if compassign_depth > 0 {
                    compassign_depth -= 1;
                } else if paren_depth > 0 {
                    paren_depth -= 1;
                }
                word.clear();
                element_start = false;
            }
            '[' if compassign_depth > 0 && element_start && word.is_empty() => {
                // parse.y:5637: element-leading `[` under PST_COMPASSIGN -
                // P_ARRAYSUB scan over `[...]` (quotes, escapes and nested
                // `[` pairs, parse.y:3877+). An unterminated scan is the
                // `]' report shape, not this class.
                let mut sub_depth = 1usize;
                let mut scan = index + 1;
                let mut q_single = false;
                let mut q_double = false;
                let mut q_escaped = false;
                while scan < body.len() {
                    let c = body[scan];
                    if q_escaped {
                        q_escaped = false;
                        scan += 1;
                        continue;
                    }
                    if q_single {
                        if c == '\'' {
                            q_single = false;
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
                        '\'' => q_single = true,
                        '"' => q_double = true,
                        '[' => sub_depth += 1,
                        ']' => {
                            sub_depth -= 1;
                            if sub_depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    scan += 1;
                }
                if sub_depth > 0 {
                    // Unterminated subscript inside the reparse: the `]'
                    // family owns the report (probe `((x=([y))`).
                    return false;
                }
                index = scan;
                word.clear();
                element_start = false;
            }
            c => {
                word.push(c);
                if c != '=' && !(c == '_' || c.is_ascii_alphanumeric()) {
                    word.clear();
                }
                element_start = false;
            }
        }
        index += 1;
    }
    // Clean EOF with the compound still open: parse.y:7140-7152.
    compassign_depth > 0
}

/// Index of the first `((` on the 1-based `open_line` of `chars`, if any.
/// Find the `((` that `open_line`'s unclosed command-`(' verdict
/// refers to: the first arithmetic-dispatch `((` on that line.
///
/// GNU read_token hands a `((` to parse_dparen (parse.y:3726-3733)
/// only at a reserved-word-acceptable position (parse.y:5899), and
/// never inside a conditional command — the dispatch is gated on
/// `(parser_state & (PST_CASEPAT|PST_CONDCMD)) == 0' (parse.y:3780),
/// so inside `[[ ... ]]' the two parens are cond_term's own tokens
/// whatever precedes them (`[[ a == ((a ]]' has no P_ARITH group even
/// though the byte pair sits on the line, rubash#1538). The old
/// line-local scan matched the byte pair anywhere on the line, so
/// the diagnostic router believed a P_ARITH group was open, refused
/// the real parser's disproof, and pre-empted the conditional's own
/// diagnostic with the generic unclosed-`(' report.
///
/// This scan walks the whole input with the reserved-word machine
/// (the same model as dparen_arith_group_open_at_end): quotes and
/// `$(`/`${`/`$[` units are opaque, a `#` at a word start comments
/// to end of line, separators and subshell openers restore command
/// position, and a `[[` reserved word opens a conditional region —
/// ended by a token-start `]]` — inside which command position
/// never applies. An earlier line's `((` group that closes is
/// skipped reader-style; one that never closes swallows the rest
/// of the input, so no later line can hold the verdict's opener.
fn dparen_open_index(chars: &[char], open_line: usize) -> Option<usize> {
    let len = chars.len();
    let mut index = 0usize;
    let mut line = 1usize;
    let mut command_position = true;
    let mut in_cond = false;
    // Whether the scanner is inside a word (a word character, quote
    // span or $-unit has been consumed since the last boundary): a
    // `[[`/`]]` delimiter only counts at a token start, and a `(`
    // only opens a subshell there.
    let mut in_word = false;
    // The tracked word's span and whether it began in command
    // position, for the `for' test in the `(' arm: GNU's
    // arith_for_command (parse.y:945) opens its header at the `((`
    // following the reserved word FOR, so that pair is a dparen group
    // even though a word precedes it (rubash#2749). Words consumed
    // through the quote / $-unit / escape arms are untracked.
    let mut word_start = 0usize;
    let mut word_tracked = false;
    let mut word_at_command_position = false;
    let mut after_for_keyword = false;
    while index < len {
        let ch = chars[index];
        if ch == '\n' {
            line += 1;
            in_word = false;
            after_for_keyword = false;
            if !in_cond {
                command_position = true;
            }
            index += 1;
            continue;
        }
        match ch {
            '\\' => {
                if chars.get(index + 1) == Some(&'\n') {
                    line += 1;
                }
                in_word = true;
                word_tracked = false;
                after_for_keyword = false;
                command_position = false;
                index += 2;
            }
            '\'' | '"' | '`' => {
                let quote = ch;
                let start = index;
                index += 1;
                while index < len && chars[index] != quote {
                    if quote != '\'' && chars[index] == '\\' {
                        index += 1;
                    }
                    index += 1;
                }
                line += chars[start..index.min(len)]
                    .iter()
                    .filter(|c| **c == '\n')
                    .count();
                in_word = true;
                word_tracked = false;
                after_for_keyword = false;
                command_position = false;
            }
            '$' if matches!(chars.get(index + 1), Some('(' | '{' | '[')) => {
                let (open, close) = match chars[index + 1] {
                    '(' => ('(', ')'),
                    '{' => ('{', '}'),
                    _ => ('[', ']'),
                };
                // parse_dollar_word consumes the unit opaquely; an
                // unterminated unit swallows the rest of the input.
                match dollar_word_group_len(&chars, index + 1, open, close) {
                    Some(end) => {
                        line += chars[index..end].iter().filter(|c| **c == '\n').count();
                        index = end;
                    }
                    None => return None,
                }
                in_word = true;
                word_tracked = false;
                after_for_keyword = false;
                command_position = false;
                continue;
            }
            '#' if !in_word => {
                // parse.y:3922: a word-initial `#` comments to the
                // end of the line (the newline is handled above).
                while index < len && chars[index] != '\n' {
                    index += 1;
                }
                continue;
            }
            '[' if !in_cond
                && command_position
                && !in_word
                && chars.get(index + 1) == Some(&'[')
                && chars
                    .get(index + 2)
                    .is_none_or(|c| matches!(c, ' ' | '\t' | '\n' | ';' | '&' | '|')) =>
            {
                in_cond = true;
                command_position = false;
                in_word = false;
                index += 2;
                continue;
            }
            ']' if in_cond && !in_word && chars.get(index + 1) == Some(&']') => {
                in_cond = false;
                command_position = false;
                in_word = false;
                index += 2;
                continue;
            }
            '(' => {
                if !in_cond
                    && (command_position || after_for_keyword)
                    && chars.get(index + 1) == Some(&'(')
                {
                    if line == open_line {
                        return Some(index);
                    }
                    match paren_group_close(&chars, index + 2) {
                        None => return None,
                        Some(close) => {
                            line += chars[index..=close].iter().filter(|c| **c == '\n').count();
                            index = close + 1;
                            if chars.get(index) == Some(&')') {
                                index += 1;
                            }
                        }
                    }
                    command_position = false;
                    after_for_keyword = false;
                    in_word = false;
                    continue;
                }
                if !in_cond && !in_word {
                    // A subshell `(' at a token start: its body is
                    // command position again.
                    command_position = true;
                } else {
                    command_position = false;
                }
                after_for_keyword = false;
                in_word = false;
                index += 1;
                continue;
            }
            ')' => {
                in_word = false;
                after_for_keyword = false;
                command_position = false;
            }
            ';' | '&' | '|' => {
                in_word = false;
                after_for_keyword = false;
                if !in_cond {
                    command_position = true;
                }
            }
            ' ' | '\t' => {
                if in_word
                    && word_tracked
                    && word_at_command_position
                    && chars[word_start..index] == ['f', 'o', 'r']
                {
                    after_for_keyword = true;
                }
                in_word = false;
            }
            _ => {
                if !in_word {
                    word_start = index;
                    word_tracked = true;
                    word_at_command_position = command_position;
                }
                after_for_keyword = false;
                in_word = true;
                command_position = false;
            }
        }
        index += 1;
    }
    None
}

/// parse_matched_pair(`(', `)', P_ARITH) from `from`: quote recursions,
/// backslash escapes, `$(`/`${`/`$[` groups (parse.y:4131-4145). Returns
/// the index of the balancing `)`, or None when the group never closes.
fn paren_group_close(chars: &[char], from: usize) -> Option<usize> {
    let mut depth = 1usize;
    let mut scan = from;
    let mut single = false;
    let mut double = false;
    let mut backtick = false;
    let mut escaped = false;
    while scan < chars.len() {
        let ch = chars[scan];
        if escaped {
            escaped = false;
            scan += 1;
            continue;
        }
        if single {
            if ch == '\'' {
                single = false;
            }
            scan += 1;
            continue;
        }
        if double {
            if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                double = false;
            }
            scan += 1;
            continue;
        }
        if backtick {
            if ch == '\\' {
                escaped = true;
            } else if ch == '`' {
                backtick = false;
            }
            scan += 1;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '\'' => single = true,
            '"' => double = true,
            '`' => backtick = true,
            '$' if matches!(chars.get(scan + 1), Some('(' | '{' | '[')) => {
                let (open, close) = match chars[scan + 1] {
                    '(' => ('(', ')'),
                    '{' => ('{', '}'),
                    _ => ('[', ']'),
                };
                match dollar_word_group_len(chars, scan + 1, open, close) {
                    Some(end) => scan = end,
                    None => return None,
                }
                continue;
            }
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(scan);
                }
            }
            _ => {}
        }
        scan += 1;
    }
    None
}

/// Balanced span of a `$(`/`${`/`$[` group whose opener sits at `open`
/// (parse.y parse_dollar_word → parse_matched_pair with the pair's own
/// open/close). Returns the index just past the closer, or None when it
/// never closes. Quote/escape aware like the P_ARITH walker.
/// GNU parse.y:4976 (parse_arith_cmd via parse_matched_pair): a `$(("`
/// construct is an arithmetic expansion only when the parenthesis group
/// opened by the second `(` closes and the character immediately after the
/// close is `)`; anything else (`$((echo hi) 2>&1)`) makes the whole
/// construct a command substitution whose body begins at that second `(`.
/// `open` is the text starting at the two-character `((` opener — the
/// character rules are the ones dparen_lexically_arithmetic proven against
/// rubash#413: backslash escapes, quote spans and backtick spans are
/// opaque, `$(`/`${`/`$[` units are consumed whole by dollar_word_group_len
/// (parse.y:4138-4186 parse_dollar_word), every other unquoted paren
/// shifts the depth. An unclosed group is never arithmetic.
pub(crate) fn dollar_double_paren_is_arithmetic(open: &str) -> bool {
    let chars: Vec<char> = open.chars().collect();
    if chars.first() != Some(&'(') || chars.get(1) != Some(&'(') {
        return false;
    }
    let mut depth = 1usize;
    let mut scan = 2usize;
    while scan < chars.len() {
        match chars[scan] {
            '\\' => scan += 1,
            '\'' => {
                scan += 1;
                while scan < chars.len() && chars[scan] != '\'' {
                    scan += 1;
                }
            }
            '"' => {
                scan += 1;
                while scan < chars.len() {
                    if chars[scan] == '\\' {
                        scan += 2;
                        continue;
                    }
                    if chars[scan] == '"' {
                        break;
                    }
                    scan += 1;
                }
            }
            '`' => {
                scan += 1;
                while scan < chars.len() {
                    if chars[scan] == '\\' {
                        scan += 2;
                        continue;
                    }
                    if chars[scan] == '`' {
                        break;
                    }
                    scan += 1;
                }
            }
            '$' if matches!(chars.get(scan + 1), Some('(' | '{' | '[')) => {
                let (open_ch, close_ch) = match chars[scan + 1] {
                    '(' => ('(', ')'),
                    '{' => ('{', '}'),
                    _ => ('[', ']'),
                };
                match dollar_word_group_len(&chars, scan + 1, open_ch, close_ch) {
                    // `end` is already PAST the group's closer — resume on
                    // it directly; the loop-bottom `scan += 1` would skip
                    // one character too many (a `${name}` hugging the
                    // closing `))` made the walk swallow the first `)` of
                    // the pair and misread the construct as non-arithmetic
                    // — `$((10#${OMB_VERSINFO[0]}))` fell to the command
                    // substitution fallback, issue #512 follow-up).
                    Some(end) => {
                        scan = end;
                        continue;
                    }
                    None => return false,
                }
            }
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return chars.get(scan + 1) == Some(&')');
                }
            }
            _ => {}
        }
        scan += 1;
    }
    false
}

pub(crate) fn dollar_word_group_len(
    chars: &[char],
    open: usize,
    open_ch: char,
    close_ch: char,
) -> Option<usize> {
    let mut depth = 1usize;
    let mut index = open + 1;
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    // rubash#3859: `$'...'` is ANSI-C quoting (parse.y
    // read_token_word's dollar-quote arm -> parse_matched_pair
    // P_ALLOWESC): `\'` is an escaped quote, so without this region a
    // `'` after a backslash closes the plain single-quote state early
    // and the `close_ch` after it ends the group
    // (`$(echo $'a\')b')` truncated at `')`).
    let mut ansi_single = false;
    while index < chars.len() {
        let ch = chars[index];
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
            if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                double = false;
            }
            index += 1;
            continue;
        }
        match ch {
            '$' if chars.get(index + 1) == Some(&'$') => {
                index += 2;
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'\'') => {
                ansi_single = true;
                index += 1;
            }
            '\\' => escaped = true,
            '\'' => single = true,
            '"' => double = true,
            c if c == open_ch => depth += 1,
            c if c == close_ch => {
                depth -= 1;
                if depth == 0 {
                    return Some(index + 1);
                }
            }
            _ => {}
        }
        index += 1;
    }
    None
}

// ===========================================================================
// rubash#543: unterminated `$[` dollar-bracket (legacy arithmetic) EOF
// detection.
//
// GNU anchor: parse.y:5494-5527 read_token_word's shellexp arm — a `$` whose
// peek is `[` hands the bracket body to parse_matched_pair
// (`cd, '[', ']', P_ARITH`, parse.y:5527), a GROUPING scan (open != close)
// that reads across lines until the matching `]`. EOF inside it reports
// `unexpected EOF while looking for matching `]'` at the scan's start line
// (parse.y:3901-3912, start_lineno) and exits 2. Verified 2026-10-12 against
// WSL GNU Bash 5.2.21/5.3.0 (both identical):
//
//   `echo $[1+2`                      -> `]'` line 1, rc 2 (audited cell)
//   `echo one\necho $[1+2\n...`       -> `one` runs, `]'` at the `$[` line
//   `echo $[\n'q`                     -> the quote recursion reports `'` at
//                                        the QUOTE's line (parse.y:4040-4051
//                                        shellquote arm inside a grouping
//                                        scan); same for `"` and backticks
//   `echo $[a[1`                      -> EVERY `[` counts (parse.y:3979
//                                        generic `ch == open` increment), so
//                                        the outer hunt owns the EOF
//   `echo ${x[$[1}`                   -> the hunt, opened via parse_dollar_
//                                        word from the P_DOLBRACE scan
//                                        (parse.y:4131 LEX_WASDOL arm), owns
//                                        the EOF — `]'`, NOT the `}' report
//   `echo $(echo $[1+2`               -> `]'` at the `$[` line inside the
//                                        command substitution
//   `echo "$[1+2"`                    -> the hunt is NOT bounded by the
//                                        dquote span (rubash#2227): the
//                                        span's closing quote opens a quote
//                                        unit INSIDE the hunt whose EOF
//                                        reports the DQUOTE (`"'`) at the
//                                        UNIT's line — w1-w4 probes (` ]`,
//                                        `"]`, ` x ] y`, `; echo done`)
//                                        all sit on the span's line, where
//                                        unit line and span line coincide;
//                                        `echo "a $[1+<NL>2"` names `"'`
//                                        at line 2 (#2227 face 2)
//   `echo "$[`"`                      -> a backtick inside the span reports
//                                        itself (parse.y:4157 open=='"'
//                                        backtick arm)
//   `echo $(( $[1` / `(( x = $[1`     -> `)'`: the `$((`/`((` arithmetic scan
//                                        is the innermost grouping at EOF;
//                                        the existing dparen family owns it
//   `cat <<E\n$[1+2\nE`               -> body is raw text (make_cmd.c:512);
//                                        no parse error
//   `echo "\$[1+2"` / `echo '$[1+2'`  -> escaped/quoted `$` is literal data
// ===========================================================================

/// The `$[`-hunt EOF verdict: the closer named in the diagnostic, the line it
/// reports (parse_matched_pair's start_lineno — the opener of the innermost
/// failed scan), and the line the OUTER construct opened on (the prefix of
/// complete commands GNU executes before dying stops there).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DollarBracketEof {
    pub closer: char,
    pub report_line: usize,
    pub construct_line: usize,
}

/// Outcome of a nested context scan (dquote span / `${` body / `$( ` body /
/// bracket hunt). `Report` propagates verbatim — the innermost failed scan
/// wins. `Defer` means THIS context hit EOF with nothing of ours open: an
/// existing rubash diagnostic family (quotes / comsub / close-char / dparen)
/// already reports the GNU-matching verdict for that shape, so the caller
/// must answer None.
#[derive(Clone, Copy, Debug)]
enum DbScan {
    /// The context closed on its own delimiter; scanning continues after it.
    Closed,
    /// The context ran off the input with none of our constructs open.
    Defer,
    /// An innermost `$[`-family scan failed: report it.
    Report(DollarBracketEof),
}

/// A `$[` hunt opened at `hunt_line` (parse_matched_pair '[', ']' P_ARITH,
/// parse.y:5527 → 3901-3912). `i` sits just past the `$[`. Every `[`
/// increments and every `]` decrements (parse.y:3974-3980: `ch == close`
/// decrements, `ch == open` increments — the generic counting is not
/// LEX_WASDOL-gated, which is why `echo $[a[1` reports `]'`); quotes and
/// backticks recurse as units (parse.y:4040-4051) and report THEMSELVES at
/// their own line when they hit EOF (a5 probe: `echo $[\n'q` -> `'` line 2);
/// `$(`/`${` recurse via parse_dollar_word (parse.y:4166) — an unclosed one
/// inside the hunt is the innermost failed scan and defers to its own
/// rubash family (GNU names `)`/`}' there).
fn db_scan_bracket_hunt(
    chars: &[char],
    mut i: usize,
    mut line: usize,
    hunt_line: usize,
    root_line: usize,
) -> (DbScan, usize, usize) {
    let mut depth = 1usize;
    let mut escaped = false;
    while i < chars.len() {
        let ch = chars[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            i += 1;
            continue;
        }
        if ch == '\n' {
            line += 1;
            i += 1;
            continue;
        }
        match ch {
            '\'' => {
                // Quote recursion (parse.y:4040-4051): its own EOF names the
                // quote at its start_lineno (a5: line 2 `'').
                let (event, next, next_line) = db_scan_quote_unit(chars, i, line, '\'', false);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    DbScan::Defer => return (DbScan::Defer, i, line),
                    DbScan::Report(mut report) => {
                        // The prefix cut stops at the chain's ROOT construct
                        // line, not the quote's own line (a5: `echo $[\n'q`
                        // runs no prefix and reports `'` at line 2 only).
                        report.construct_line = root_line;
                        return (DbScan::Report(report), i, line);
                    }
                }
            }
            '"' => {
                let (event, next, next_line) = db_scan_quote_unit(chars, i, line, '"', false);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    DbScan::Defer => return (DbScan::Defer, i, line),
                    DbScan::Report(mut report) => {
                        report.construct_line = root_line;
                        return (DbScan::Report(report), i, line);
                    }
                }
            }
            '`' => {
                let (event, next, next_line) = db_scan_quote_unit(chars, i, line, '`', false);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    DbScan::Defer => return (DbScan::Defer, i, line),
                    DbScan::Report(mut report) => {
                        report.construct_line = root_line;
                        return (DbScan::Report(report), i, line);
                    }
                }
            }
            '$' if chars.get(i + 1) == Some(&'(') => {
                // parse_dollar_word (parse.y:4173): `$(` recurses as a real
                // command substitution. If IT uncloses with no inner hunt of
                // ours open, the comsub family owns the verdict (GNU names
                // `)' there) — Defer.
                let (event, next, next_line) = db_scan_comsub_body(chars, i + 2, line, root_line);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    DbScan::Defer => return (DbScan::Defer, i, line),
                    DbScan::Report(report) => return (DbScan::Report(report), i, line),
                }
            }
            '$' if chars.get(i + 1) == Some(&'{') => {
                // parse_dollar_word (parse.y:4177-4184): `${` recurses (the
                // FUNSUB peek is irrelevant for EOF verdicts here — both
                // spellings keep a `}'-terminated body).
                let (event, next, next_line) = db_scan_dolbrace_body(chars, i + 2, line, root_line);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    DbScan::Defer => return (DbScan::Defer, i, line),
                    DbScan::Report(report) => return (DbScan::Report(report), i, line),
                }
            }
            '$' if chars.get(i + 1) == Some(&'[') => {
                // parse.y:4185-4186: a nested `$[` recurses as its own
                // matched pair; its verdict propagates (innermost wins).
                let (event, next, next_line) =
                    db_scan_bracket_hunt(chars, i + 2, line, line, root_line);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    DbScan::Defer => return (DbScan::Defer, i, line),
                    DbScan::Report(report) => return (DbScan::Report(report), i, line),
                }
            }
            '[' => {
                depth += 1;
                i += 1;
            }
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return (DbScan::Closed, i + 1, line);
                }
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }
    (
        DbScan::Report(DollarBracketEof {
            closer: ']',
            report_line: hunt_line,
            construct_line: root_line,
        }),
        i,
        line,
    )
}

/// A quote/backtick unit inside a grouping scan: runs to the matching
/// delimiter (escapes honored; backslash-newline is a continuation,
/// parse.y:3946). EOF names the unit itself at its open line (parse.y:4047
/// recursion + 3901-3912 start_lineno report).
///
/// `ansi_c` marks the `$'...'` spelling (parse.y:3992 LEX_PASSNEXT via
/// P_ALLOWESC): a backslash escapes the next byte inside it. The plain
/// `'...'` spelling keeps the no-P_ALLOWESC rule — a backslash is LITERAL
/// data and only the closing `'` ends the unit (bash_completion:275-277
/// `${_word%'\'}'`, wt56-bash-completion-syntax, run 38404767765: the
/// escape-anywhere rule ate the closing quote and reported the unit unclosed
/// to EOF, aborting every source of the library). Treating the ANSI-C
/// spelling as plain instead made scop/bash-completion's nquote2.sh shapes
/// (`t "${v/$'\''/$'\''}"`, bash tests nquote2.sub:20-23) report phantom
/// `unexpected EOF while looking for matching `'' at every `${v/$'\''/...}`
/// substitution (GNU prints `'  |  '` there; WSL bash 5.3.0, 2026-10-13).
fn db_scan_quote_unit(
    chars: &[char],
    open: usize,
    mut line: usize,
    quote: char,
    ansi_c: bool,
) -> (DbScan, usize, usize) {
    let mut i = open + 1;
    let mut escaped = false;
    while i < chars.len() {
        let ch = chars[i];
        if escaped {
            escaped = false;
            if ch == '\n' {
                // parse.y:3946-3951: an escaped newline vanishes but was
                // still a physical line.
                line += 1;
            }
            i += 1;
            continue;
        }
        // parse_matched_pair (parse.y:3877): a backslash escapes the next
        // byte in every span EXCEPT the plain single-quoted one.
        if ch == '\\' && (quote != '\'' || ansi_c) {
            escaped = true;
            i += 1;
            continue;
        }
        if ch == '\n' {
            line += 1;
            i += 1;
            continue;
        }
        if ch == quote {
            return (DbScan::Closed, i + 1, line);
        }
        i += 1;
    }
    (
        DbScan::Report(DollarBracketEof {
            closer: quote,
            report_line: line_of_char(chars, open),
            construct_line: line_of_char(chars, open),
        }),
        i,
        line,
    )
}

/// A `${` body scan (P_FIRSTCLOSE|P_DOLBRACE): runs to the matching `}`.
/// A `$[` hunt opened inside (parse.y:4131 LEX_WASDOL arm) OWNS the EOF even
/// past the body's `}` is gone — `echo ${x[$[1}` reports `]'` (H probe), and
/// so does `echo ${x:$[1` where the `}` never came. With no hunt open, an
/// unclosed body defers to the close-char family (`echo ${x` -> `}'`).
///
/// The body ends at the FIRST unquoted `}` (P_FIRSTCLOSE): a bare `{` in the
/// pattern/operator text is WORD DATA, never a nesting opener — only a
/// nested `${` recurses (arm below). GNU bash 5.3.0 anchors (WSL, 2026-10-13):
/// `z='a{}c'; echo ${z%{}}` prints `a{}c}` — the pattern `{` did not nest, so
/// the expansion ended at the first `}` and the second survived as literal;
/// `z='x{a{bQ'; echo ${z%{a{b}}` prints `x{a{bQ}` likewise. Counting a bare
/// `{` as depth read scop/bash-completion's `option2=${option2%%[<{().[]*}`
/// (bash_completion:1755, inside `[<{().[]`) as an open nest, the scan walked
/// past its `}` through the rest of the library and the phantom-open body let
/// a much later quote report `unexpected EOF while looking for matching
/// `''` attributed to the `${` line (wt56-bash-completion-syntax layer 3).
fn db_scan_dolbrace_body(
    chars: &[char],
    mut i: usize,
    mut line: usize,
    root_line: usize,
) -> (DbScan, usize, usize) {
    // Bash 5.3 funsub (parser.h:85 FUNSUB_CHAR, parse.y:5506): `${` +
    // blank/newline/`|` opens a command list, not a P_FIRSTCLOSE parameter
    // body — `#` comments and heredoc bodies inside are opaque and the
    // `}` closes only in command position (parse.y:3631 shell_getc,
    // make_cmd.c:512, parse.y:5400-5416). Without this arm a `'` in a
    // comment (`# don't`) or a `}` inside a heredoc body owned the EOF
    // verdict (rubash#3823 f1/h2/h3).
    if matches!(chars.get(i), Some(' ' | '\t' | '\n' | '|')) {
        return db_scan_funsub_body(chars, i, line, root_line);
    }
    let mut escaped = false;
    while i < chars.len() {
        let ch = chars[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            i += 1;
            continue;
        }
        if ch == '\n' {
            line += 1;
            i += 1;
            continue;
        }
        match ch {
            '\'' | '"' | '`' => {
                let quote = ch;
                let (event, next, next_line) = db_scan_quote_unit(chars, i, line, quote, false);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    DbScan::Defer => return (DbScan::Defer, i, line),
                    DbScan::Report(mut report) => {
                        report.construct_line = root_line;
                        return (DbScan::Report(report), i, line);
                    }
                }
            }
            '$' if chars.get(i + 1) == Some(&'[') => {
                // The hunt owns everything from here (H probe).
                let (event, next, next_line) =
                    db_scan_bracket_hunt(chars, i + 2, line, line, root_line);
                return match event {
                    DbScan::Closed => (DbScan::Closed, next, next_line),
                    DbScan::Defer => (DbScan::Defer, i, line),
                    DbScan::Report(report) => (DbScan::Report(report), i, line),
                };
            }
            '$' if chars.get(i + 1) == Some(&'(') => {
                let (event, next, next_line) = db_scan_comsub_body(chars, i + 2, line, root_line);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    DbScan::Defer => return (DbScan::Defer, i, line),
                    DbScan::Report(report) => return (DbScan::Report(report), i, line),
                }
            }
            '$' if chars.get(i + 1) == Some(&'{') => {
                let (event, next, next_line) = db_scan_dolbrace_body(chars, i + 2, line, root_line);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    DbScan::Defer => return (DbScan::Defer, i, line),
                    DbScan::Report(report) => return (DbScan::Report(report), i, line),
                }
            }
            '$' if chars.get(i + 1) == Some(&'$') => {
                i += 2;
                continue;
            }
            '$' if chars.get(i + 1) == Some(&'\'') => {
                // $'...' ANSI-C unit inside the body: quote semantics.
                let (event, next, next_line) = db_scan_quote_unit(chars, i + 1, line, '\'', true);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    DbScan::Defer => return (DbScan::Defer, i, line),
                    DbScan::Report(report) => return (DbScan::Report(report), i, line),
                }
            }
            '}' => {
                // P_FIRSTCLOSE: the first unquoted `}` closes the body.
                return (DbScan::Closed, i + 1, line);
            }
            _ => {
                i += 1;
            }
        }
    }
    (DbScan::Defer, i, line)
}

/// A `${ command; }` funsub body scan (parse.y:5506 FUNSUB_CHAR ->
/// parse_comsub PST_FUNSUBST): the body is command text, so `#`
/// comments at token boundaries and heredoc bodies are opaque
/// (parse.y:3631 shell_getc, make_cmd.c:512) and the body closes at a
/// `}` that is a lone word in command position (parse.y:5400-5416),
/// not the first unquoted `}`. The term/paren model mirrors
/// alias_stream::skip_funsub_body and extract_funsub_body_tail. Same
/// DbScan contract as db_scan_comsub_body: a `$[` hunt opened inside
/// owns the EOF.
fn db_scan_funsub_body(
    chars: &[char],
    mut i: usize,
    mut line: usize,
    root_line: usize,
) -> (DbScan, usize, usize) {
    let mut depth = 1usize;
    let mut paren_depth = 0usize;
    // Command position: true at body start and after a command
    // terminator (`;` `&` `|` newline) or a closed `{ }` group /
    // `( )` subshell — only at funsub level, never inside `( ... )`.
    let mut term = true;
    // shell_getc token boundary for `#` comment recognition
    // (parse.y:3631-3645): false inside a word, true after blanks,
    // separators and operators at any depth.
    let mut at_word_start = true;
    // parse.y:5899 reserved_word_acceptable is a TOKEN-level predicate:
    // `term` alone sees only the last character class, so a body ending
    // in a compound command spelled by reserved words (`... fi`,
    // `... done`, `... esac`, `... ]]`) or a bare `)` needs the word
    // itself classified — the same tracker extract_funsub_body_tail,
    // skip_funsub_body and the continuation.rs funsub delimiters carry
    // (rubash#4017).
    let mut word = crate::lexer::classification::FunsubWordTracker::default();
    let mut escaped = false;
    while i < chars.len() {
        let ch = chars[i];
        if escaped {
            escaped = false;
            at_word_start = false;
            i += 1;
            continue;
        }
        if ch == '\\' {
            // An escape makes the word quoted — never a reserved word
            // (parse.y:3170 CHECK_FOR_RESERVED_WORD's `quoted` gate).
            word.poison(term);
            escaped = true;
            at_word_start = false;
            i += 1;
            continue;
        }
        if ch == '\n' {
            line += 1;
            word.finish_into(&mut term);
            word.note_hard_token();
            if paren_depth == 0 {
                term = true;
            }
            at_word_start = true;
            i += 1;
            continue;
        }
        // parse.y:3631 shell_getc: `#` at a token start discards to EOL;
        // a quote character inside the comment is inert. The newline is
        // left for the next iteration, which restores command position.
        if ch == '#' && at_word_start {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        // Heredoc bodies are raw lines (make_cmd.c:512): a `}` or a
        // quote character inside the body must not move this scan.
        // `<<<` is a herestring — no body to skip.
        if ch == '<' && chars.get(i + 1) == Some(&'<') && chars.get(i + 2) != Some(&'<') {
            word.finish_into(&mut term);
            word.note_hard_token();
            let (next, _closure) =
                super::heredoc_scan::skip_heredoc_in_chars_with_closure(chars, i);
            if next > i {
                line += chars[i..next].iter().filter(|c| **c == '\n').count();
                i = next;
                at_word_start = true;
                if paren_depth == 0 {
                    term = true;
                }
                continue;
            }
        }
        if ch == '<' && chars.get(i + 1) == Some(&'<') && chars.get(i + 2) == Some(&'<') {
            word.finish_into(&mut term);
            word.note_hard_token();
            i += 3;
            at_word_start = true;
            term = false;
            continue;
        }
        match ch {
            '\'' | '"' | '`' => {
                word.poison(term);
                let quote = ch;
                let (event, next, next_line) = db_scan_quote_unit(chars, i, line, quote, false);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    DbScan::Defer => return (DbScan::Defer, i, line),
                    DbScan::Report(mut report) => {
                        report.construct_line = root_line;
                        return (DbScan::Report(report), i, line);
                    }
                }
                term = false;
                at_word_start = false;
            }
            '$' if chars.get(i + 1) == Some(&'$') => {
                i += 2;
                continue;
            }
            '$' if chars.get(i + 1) == Some(&'\'') => {
                word.poison(term);
                let (event, next, next_line) = db_scan_quote_unit(chars, i + 1, line, '\'', true);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    DbScan::Defer => return (DbScan::Defer, i, line),
                    DbScan::Report(report) => return (DbScan::Report(report), i, line),
                }
                term = false;
                at_word_start = false;
            }
            '$' if chars.get(i + 1) == Some(&'[') => {
                word.poison(term);
                let (event, next, next_line) =
                    db_scan_bracket_hunt(chars, i + 2, line, line, root_line);
                return match event {
                    DbScan::Closed => (DbScan::Closed, next, next_line),
                    DbScan::Defer => (DbScan::Defer, i, line),
                    DbScan::Report(report) => (DbScan::Report(report), i, line),
                };
            }
            '$' if chars.get(i + 1) == Some(&'(') => {
                word.poison(term);
                if chars.get(i + 2) == Some(&'(') {
                    // `$((` arithmetic command: its own scan owns any EOF
                    // (`)' — a1); skip opaquely when it balances.
                    match db_skip_dparen_span(chars, i + 2, line) {
                        Some((next, next_line)) => {
                            i = next;
                            line = next_line;
                            term = false;
                            at_word_start = false;
                            continue;
                        }
                        None => return (DbScan::Defer, i, line),
                    }
                }
                let (event, next, next_line) = db_scan_comsub_body(chars, i + 2, line, root_line);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    DbScan::Defer => return (DbScan::Defer, i, line),
                    DbScan::Report(report) => return (DbScan::Report(report), i, line),
                }
                term = false;
                at_word_start = false;
            }
            '$' if chars.get(i + 1) == Some(&'{') => {
                word.poison(term);
                let (event, next, next_line) = db_scan_dolbrace_body(chars, i + 2, line, root_line);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    DbScan::Defer => return (DbScan::Defer, i, line),
                    DbScan::Report(report) => return (DbScan::Report(report), i, line),
                }
                term = false;
                at_word_start = false;
            }
            '(' => {
                word.finish_into(&mut term);
                word.note_hard_token();
                paren_depth += 1;
                term = false;
                at_word_start = true;
                i += 1;
            }
            ')' if paren_depth > 0 => {
                word.finish_into(&mut term);
                word.note_hard_token();
                paren_depth -= 1;
                term = paren_depth == 0;
                at_word_start = true;
                i += 1;
            }
            // A bare `)` (no open subshell) is a metacharacter, not word
            // text: `)` itself is in reserved_word_acceptable
            // (parse.y:5919), so a `}` after it is recognized.
            ')' => {
                word.finish_into(&mut term);
                word.note_hard_token();
                term = true;
                at_word_start = true;
                i += 1;
            }
            // A lone `{` opens a brace group at command position, at the
            // FUNCTION/COPROC-name fallback position, or under
            // PST_ALLOWOPNBRC after `function` (parse.y:3444-3451
            // `{'.tokstr is the single-char "{"' whole-token gate + parse.y:5940-5943);
            // `{x`-glued text stays word characters.
            '{' if !word.word_active()
                && (term || word.brace_open_ctx())
                && paren_depth == 0
                && crate::lexer::classification::brace_token_boundary_next(
                    chars.get(i + 1).copied(),
                ) =>
            {
                word.note_brace_open();
                word.finish_into(&mut term);
                depth += 1;
                term = true;
                at_word_start = true;
                i += 1;
            }
            '}' if (term || word.name_ctx_fallback()) && paren_depth == 0 => {
                // parse.y:5407-5416: a word beginning with `}` in an
                // acceptable position (reserved_word_acceptable —
                // including the FUNCTION/COPROC-name fallback,
                // parse.y:5940-5943) terminates the substitution;
                // term==false covers mid-word `}` (`a}b`, `\"}`) as word
                // text.
                if depth > 1 {
                    word.note_hard_token();
                    depth -= 1;
                    term = true;
                    at_word_start = true;
                    i += 1;
                    continue;
                }
                return (DbScan::Closed, i + 1, line);
            }
            ';' | '&' | '|' => {
                word.finish_into(&mut term);
                word.note_hard_token();
                // A separator is a token boundary at any depth, but it
                // restores command position only at funsub level.
                if paren_depth == 0 {
                    term = true;
                }
                at_word_start = true;
                i += 1;
            }
            ' ' | '\t' | '\r' => {
                // Whitespace is not a token: the verdict a pending
                // word earned (`fi` → FI, `x` → WORD) is what a
                // following `}` sees (parse.y:5899 `term` semantics).
                word.finish_into(&mut term);
                at_word_start = true;
                i += 1;
            }
            '<' | '>' => {
                word.finish_into(&mut term);
                word.note_hard_token();
                at_word_start = true;
                term = false;
                i += 1;
            }
            _ => {
                word.push(ch, term);
                term = false;
                at_word_start = false;
                i += 1;
            }
        }
    }
    (DbScan::Defer, i, line)
}

/// A `$( ` command-substitution body scan. The body is a command context
/// (heredocs, comments), but for the `$[`-family verdict the only states that
/// matter are: a `$[` hunt opened inside (it owns the EOF — t4 probe:
/// `echo $(echo $[1+2` -> `]'` at the `$[` line) or the body ran off the
/// input with no hunt (the comsub family's `)'` report owns it — Defer).
fn db_scan_comsub_body(
    chars: &[char],
    mut i: usize,
    mut line: usize,
    root_line: usize,
) -> (DbScan, usize, usize) {
    let mut depth = 1usize;
    let mut escaped = false;
    let mut comment_start = true;
    while i < chars.len() {
        let ch = chars[i];
        if escaped {
            escaped = false;
            comment_start = false;
            i += 1;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            i += 1;
            continue;
        }
        if ch == '\n' {
            line += 1;
            comment_start = true;
            i += 1;
            continue;
        }
        if ch == '#' && comment_start {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if ch.is_whitespace() || matches!(ch, ';' | '&' | '|' | '(' | ')' | '<' | '>') {
            comment_start = true;
        } else {
            comment_start = false;
        }
        // Top-level heredoc inside the body: the body is raw text.
        if ch == '<' && chars.get(i + 1) == Some(&'<') && chars.get(i + 2) != Some(&'<') {
            let (next, _closure) =
                super::heredoc_scan::skip_heredoc_in_chars_with_closure(chars, i);
            if next > i {
                line += chars[i..next].iter().filter(|c| **c == '\n').count();
                i = next;
                comment_start = true;
                continue;
            }
        }
        if ch == '<' && chars.get(i + 1) == Some(&'<') && chars.get(i + 2) == Some(&'<') {
            i += 3;
            comment_start = false;
            continue;
        }
        match ch {
            '\'' | '"' | '`' => {
                let quote = ch;
                let (event, next, next_line) = db_scan_quote_unit(chars, i, line, quote, false);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    DbScan::Defer => return (DbScan::Defer, i, line),
                    DbScan::Report(mut report) => {
                        report.construct_line = root_line;
                        return (DbScan::Report(report), i, line);
                    }
                }
            }
            '$' if chars.get(i + 1) == Some(&'[') => {
                let (event, next, next_line) =
                    db_scan_bracket_hunt(chars, i + 2, line, line, root_line);
                return match event {
                    DbScan::Closed => (DbScan::Closed, next, next_line),
                    DbScan::Defer => (DbScan::Defer, i, line),
                    DbScan::Report(report) => (DbScan::Report(report), i, line),
                };
            }
            '$' if chars.get(i + 1) == Some(&'(') => {
                if chars.get(i + 2) == Some(&'(') {
                    // `$((` arithmetic command: its own scan owns any EOF
                    // (`)' — a1); skip opaquely when it balances.
                    match db_skip_dparen_span(chars, i + 2, line) {
                        Some((next, next_line)) => {
                            i = next;
                            line = next_line;
                            continue;
                        }
                        None => return (DbScan::Defer, i, line),
                    }
                }
                let (event, next, next_line) = db_scan_comsub_body(chars, i + 2, line, root_line);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    DbScan::Defer => return (DbScan::Defer, i, line),
                    DbScan::Report(report) => return (DbScan::Report(report), i, line),
                }
            }
            '$' if chars.get(i + 1) == Some(&'{') => {
                let (event, next, next_line) = db_scan_dolbrace_body(chars, i + 2, line, root_line);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    DbScan::Defer => return (DbScan::Defer, i, line),
                    DbScan::Report(report) => return (DbScan::Report(report), i, line),
                }
            }
            '$' if chars.get(i + 1) == Some(&'$') => {
                i += 2;
                continue;
            }
            '$' if chars.get(i + 1) == Some(&'\'') => {
                let (event, next, next_line) = db_scan_quote_unit(chars, i + 1, line, '\'', true);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    DbScan::Defer => return (DbScan::Defer, i, line),
                    DbScan::Report(report) => return (DbScan::Report(report), i, line),
                }
            }
            '(' => {
                depth += 1;
                i += 1;
            }
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return (DbScan::Closed, i + 1, line);
                }
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }
    (DbScan::Defer, i, line)
}

/// A double-quoted span: the whole span is consumed by read_token_word's
/// shellquote arm (parse.y:5419-5437). A `$[` hunt opened INSIDE the span
/// runs the same parse_matched_pair grouping scan as an unquoted hunt —
/// the span's closing quote does NOT bound it; inside the hunt a quote
/// character recurses as a unit (parse.y:4040-4051), so the hunt is
/// delegated to `db_scan_bracket_hunt` verbatim (rubash#2227). Verdicts:
/// `echo "$[1+2"` -> `"'` (the span's closing quote OPENS a quote unit
/// inside the hunt and that unit's EOF names the quote at the UNIT's
/// line — the w1-w4/q12 probes sit on one line, where the unit's line
/// and the span's line coincide); `echo "a $[1+<newline>2"` -> `"'` at
/// line 2, the unit's line, not the span's (#2227 face 2, GNU 5.3.20);
/// `echo "$[1+2" "` -> `]'` (the trailing quote CLOSES the unit the
/// first one opened and the hunt then dies at EOF — the verdict the q6
/// detour through `db_tail_has_unclosed_quote` used to defer to the
/// generic close-char family now comes straight from the hunt). An
/// unclosed backtick inside the span still reports itself via Defer
/// (q13/a7: parse.y:4157 open=='"' arm — the generic quote family owns
/// that verdict, exactly as before). A `'` inside a dquote is DATA
/// (bash dquote rules) — no quote recursion at the span level. If the
/// span itself never closes, the quote family owns the verdict: Defer.
fn db_scan_dquote_span(chars: &[char], open: usize, mut line: usize) -> (DbScan, usize, usize) {
    let span_line = line;
    let mut i = open + 1;
    let mut escaped = false;
    while i < chars.len() {
        let ch = chars[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            i += 1;
            continue;
        }
        if ch == '\n' {
            line += 1;
            i += 1;
            continue;
        }
        if ch == '`' {
            // parse.y:4157: backticks inside a dquote span recurse as units;
            // EOF names the backtick (q13) — yielded to the quote family.
            let (event, next, next_line) = db_scan_quote_unit(chars, i, line, '`', false);
            match event {
                DbScan::Closed => {
                    i = next;
                    line = next_line;
                    continue;
                }
                _ => return (DbScan::Defer, i, line),
            }
        }
        // The span's closing quote ends the span when no hunt is open.
        if ch == '"' {
            return (DbScan::Closed, i + 1, line);
        }
        if ch == '$' && chars.get(i + 1) == Some(&'[') {
            // The hunt's root is the span: GNU's failed parse starts at
            // the quoted word, so the prefix cut uses the span's line
            // even when the EOF verdict names a unit inside the hunt.
            let (event, next, next_line) =
                db_scan_bracket_hunt(chars, i + 2, line, line, span_line);
            match event {
                DbScan::Closed => {
                    i = next;
                    line = next_line;
                    continue;
                }
                DbScan::Report(report) => return (DbScan::Report(report), i, line),
                _ => return (DbScan::Defer, i, line),
            }
        }
        i += 1;
    }
    // EOF: the span itself is unclosed — the quote family owns the verdict
    // (its `"'` report matches GNU for `echo "$[1+2`).
    (DbScan::Defer, i, line)
}

/// Opaque `$(( ... ))` arithmetic-command span: quotes and backticks are
/// units, parens count, `$`-constructs are plain data (their EOF belongs to
/// the dparen family — a1/a3: `echo $(( $[1` names `)'). Returns the index
/// just past the closing `))` or None when the span never closes.
fn db_skip_dparen_span(chars: &[char], open: usize, mut line: usize) -> Option<(usize, usize)> {
    // `open` sits at the FIRST `(` of `((`; consume both.
    let mut i = open + 2;
    let mut depth = 2usize;
    let mut escaped = false;
    while i < chars.len() {
        let ch = chars[i];
        if escaped {
            escaped = false;
            i += 1;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            i += 1;
            continue;
        }
        if ch == '\n' {
            line += 1;
            i += 1;
            continue;
        }
        match ch {
            '\'' | '"' | '`' => {
                let (event, next, next_line) = db_scan_quote_unit(chars, i, line, ch, false);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    _ => return None,
                }
            }
            '(' => {
                depth += 1;
                i += 1;
            }
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some((i + 1, line));
                }
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }
    None
}

/// Line (1-based) of the char at `index` — only used for construct-line
/// bookkeeping of openers this scan saw (cheap; error path only).
fn line_of_char(chars: &[char], index: usize) -> usize {
    chars[..index.min(chars.len())]
        .iter()
        .filter(|c| **c == '\n')
        .count()
        + 1
}

/// The rubash#543 detector: find the first unterminated `$[` construct and
/// return its GNU EOF verdict. Returns None whenever an existing diagnostic
/// family owns the input (unclosed quote at top level, unclosed comsub or
/// `${` with no `$[` hunt inside, unclosed `$((`/`((`, heredoc-introduced
/// inputs keep their raw-text bodies).
pub fn unclosed_dollar_bracket_eof(input: &str) -> Option<DollarBracketEof> {
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0usize;
    let mut line = 1usize;
    let mut escaped = false;
    let mut comment_start = true;
    while i < chars.len() {
        let ch = chars[i];
        if escaped {
            escaped = false;
            comment_start = false;
            i += 1;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            i += 1;
            continue;
        }
        if ch == '\n' {
            line += 1;
            comment_start = true;
            i += 1;
            continue;
        }
        if ch == '#' && comment_start {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if ch.is_whitespace() || matches!(ch, ';' | '&' | '|' | '(' | ')' | '<' | '>') {
            comment_start = true;
        } else {
            comment_start = false;
        }
        // Heredoc bodies are raw text (make_cmd.c:512) — a `$[` inside never
        // opens a hunt (a8).
        if ch == '<' && chars.get(i + 1) == Some(&'<') && chars.get(i + 2) != Some(&'<') {
            if let Some((next, _found)) = super::heredoc_scan::skip_heredoc_top_level(&chars, i) {
                line += chars[i..next].iter().filter(|c| **c == '\n').count();
                i = next;
                comment_start = true;
                continue;
            }
        }
        if ch == '<' && chars.get(i + 1) == Some(&'<') && chars.get(i + 2) == Some(&'<') {
            i += 3;
            comment_start = false;
            continue;
        }
        // `[[ ...]]` conditional bodies and `(( ...))` arithmetic commands
        // have their own rubash diagnostic families; a `$[` there either
        // stays literal-data to this detector or defers to those families
        // (a1/a3: `$(( $[1` / `(( x = $[1` name `)' from the dparen family).
        if ch == '[' && chars.get(i + 1) == Some(&'[') {
            let mut scan = i + 2;
            while scan + 1 < chars.len() {
                if chars[scan] == ']' && chars[scan + 1] == ']' {
                    break;
                }
                if chars[scan] == '\n' {
                    line += 1;
                }
                scan += 1;
            }
            i = (scan + 2).min(chars.len());
            comment_start = false;
            continue;
        }
        if ch == '(' && chars.get(i + 1) == Some(&'(') {
            return None;
        }
        match ch {
            '\'' => {
                let (event, next, next_line) = db_scan_quote_unit(&chars, i, line, '\'', false);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    // An unclosed top-level quote owns the input (quote
                    // family); a Report from a bare quote unit cannot happen
                    // (db_scan_quote_unit reports exactly when unclosed).
                    _ => return None,
                }
            }
            '"' => {
                let (event, next, next_line) = db_scan_dquote_span(&chars, i, line);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    // A `$[` hunt inside the span owns its EOF verdict
                    // (rubash#2227: the hunt is delegated, not bounded by
                    // the span — w1's `"'`, q6's `]'` and the face-2 line
                    // attribution all come from the hunt itself now).
                    DbScan::Report(report) => return Some(report),
                    _ => return None,
                }
            }
            '`' => {
                let (event, next, next_line) = db_scan_quote_unit(&chars, i, line, '`', false);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    _ => return None,
                }
            }
            '$' if chars.get(i + 1) == Some(&'$') => {
                i += 2;
                continue;
            }
            '$' if chars.get(i + 1) == Some(&'\'') => {
                let (event, next, next_line) = db_scan_quote_unit(&chars, i + 1, line, '\'', true);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    _ => return None,
                }
            }
            '$' if chars.get(i + 1) == Some(&'(') => {
                if chars.get(i + 2) == Some(&'(') {
                    // `$((` arithmetic command: the dparen family owns its
                    // EOF (`)' — a1); opaque here.
                    return None;
                }
                let (event, next, next_line) = db_scan_comsub_body(&chars, i + 2, line, line);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    // An inner `$[` hunt owns the EOF even inside a comsub
                    // whose `)` never came (t4 probe) or that already closed;
                    // a Defer (comsub itself unclosed, no hunt) leaves the
                    // verdict to the comsub family.
                    DbScan::Report(report) => return Some(report),
                    _ => return None,
                }
            }
            '$' if chars.get(i + 1) == Some(&'{') => {
                let (event, next, next_line) = db_scan_dolbrace_body(&chars, i + 2, line, line);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    // The hunt owns the EOF past a missing `}` too
                    // (`echo ${x:$[1`); without a hunt the close-char
                    // family's `}' verdict stands.
                    DbScan::Report(report) => return Some(report),
                    _ => return None,
                }
            }
            '$' if chars.get(i + 1) == Some(&'[') => {
                let (event, next, next_line) =
                    db_scan_bracket_hunt(&chars, i + 2, line, line, line);
                match event {
                    DbScan::Closed => {
                        i = next;
                        line = next_line;
                    }
                    // The hunt's own EOF is Report{']', hunt_line}; a quote/
                    // backtick recursion inside reports ITSELF (a5/q11).
                    DbScan::Report(report) => return Some(report),
                    _ => return None,
                }
            }
            _ => {
                i += 1;
            }
        }
    }
    None
}
