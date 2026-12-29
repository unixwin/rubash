mod record;
mod state;

pub(super) use state::{LexerBoundaryState, LexerParseState, OpenerSnapshot};

use super::brace_scan_cache::{BraceScanCache, HeredocOpEntry, HeredocOpScanResume};
use super::classification::{
    is_assignment_word, is_brace_expansion, is_keyword, is_word_delimiter,
};
use super::quotes::normalize_backtick_command_substitution;
use super::token::{Token, TokenKind};
use crate::token_str::TokStr;

pub(super) struct Lexer<'a> {
    pub(super) input: &'a str,
    pub(super) position: usize,
    /// POSIX parse mode (Austin Group Interp 221): single quotes inside a
    /// double-quoted `${...}` are literal, so `}` closes the expansion.
    pub(super) posix: bool,
    /// Parse-time extglob gate (rubash#131): GNU read_token_word consumes
    /// `?(`/`*(`/`+(`/`@(`/`!(` pattern groups only while the `extglob`
    /// shopt is on (parse.y:5466 `extended_glob && PATTERN_CHAR`); without
    /// it the `(` is an ordinary token (a case pattern then fails with
    /// "syntax error near unexpected token `('").
    pub(super) extended_glob: bool,
    parse_state: LexerParseState,
    /// Resumable brace-group scan continuations shared by every re-tokenize
    /// pass over one accumulating logical line (rubash#176/#178). `None`
    /// for one-shot Lexer uses that get no reuse anyway.
    pub(super) brace_cache: Option<&'a mut BraceScanCache>,
    /// Continuation-join columns of the logical line being scanned
    /// (rubash#3210): byte offsets where a backslash-newline join
    /// consumed a physical line break, as recorded by the feeder
    /// (`GroupScanFeeder::continuation_join_columns`, mod.rs:1469).
    /// One-shot tokenize paths flow through the feeder too, so they
    /// carry joins; only the cond-command probe (which consumes no
    /// tokens) passes empty.
    pub(super) join_columns: Vec<usize>,
    /// Open `(` groups of the logical line being scanned, innermost last.
    /// An entry is an arithmetic-command candidate when it is the first
    /// `(` of an adjacent `((` pair; `arith_close_verified` memoizes the
    /// parse_dparen-style verification that the group ends in `))`.
    open_parens: Vec<OpenParenGroup>,
    /// End offset of the last emitted token (for `((` adjacency) and
    /// whether that token was an unquoted `(`.
    last_token_end: Option<usize>,
    last_token_was_open_paren: bool,
    /// Set by `skip_word_inner` when the word scan broke at a `(' directly
    /// after an extglob operator with the parse-time gate closed; consumed
    /// by `finish_word_token` onto the produced token (rubash#131).
    pub(super) extglob_split_pending: bool,
    /// rubash#281 opener-state checkpoint, captured at the FIRST bare `{`
    /// group opener this pass emits (per-pass field: a fresh capture wins,
    /// so a pass that re-lexes from the top re-arms it at the outermost
    /// still-open opener). `None` when the pass emitted no bare `{` or the
    /// emission point was not a clean between-token boundary.
    pub(super) opener_snapshot: Option<OpenerSnapshot>,
    /// Set by `skip_word_inner` when the word ended with a compound-assignment
    /// list still open (rubash#413); consumed by `finish_word_token` onto the
    /// produced token so the parser reports parse_compound_assignment's
    /// clean-EOF diagnostic instead of storing the truncated list.
    pub(super) compound_unclosed_pending: bool,
}

/// One open `(` group tracked while scanning a logical line.
#[derive(Clone)]
struct OpenParenGroup {
    /// True once an immediately adjacent second `(` made this group the
    /// opener of a possible `(( ... ))` arithmetic command.
    arithmetic_candidate: bool,
    /// Offset of the first `(` of the (possible) pair.
    open_pos: usize,
    /// Memoized result of `closes_as_arithmetic_group` for this group.
    arith_close_verified: Option<bool>,
}

impl<'a> Lexer<'a> {
    pub(super) fn new(input: &'a str, posix: bool) -> Self {
        Self {
            input,
            position: 0,
            posix,
            extended_glob: false,
            parse_state: LexerParseState::default(),
            brace_cache: None,
            join_columns: Vec::new(),
            open_parens: Vec::new(),
            last_token_end: None,
            last_token_was_open_paren: false,
            extglob_split_pending: false,
            compound_unclosed_pending: false,
            opener_snapshot: None,
        }
    }

    /// Tokenize with the shared resumable brace-scan cache of an
    /// accumulating logical line (see `BraceScanCache`).
    pub(super) fn new_with_cache(
        input: &'a str,
        posix: bool,
        brace_cache: &'a mut BraceScanCache,
    ) -> Self {
        Self {
            brace_cache: Some(brace_cache),
            ..Self::new(input, posix)
        }
    }

    /// Carry the feeder's continuation-join columns into this pass
    /// (rubash#3210). Cloned: joins are rare (usually zero) and the
    /// pass is short-lived.
    pub(super) fn set_join_columns(&mut self, joins: &[usize]) {
        self.join_columns = joins.to_vec();
    }

    /// Carry the GNU reader state in from a previous logical line
    /// (parse.y keeps one parser_state for the whole input).
    pub(super) fn restore_parse_state(&mut self, state: LexerParseState) {
        self.parse_state = state;
    }

    /// Export the GNU reader state after this logical line so the next
    /// logical line resumes where the parser would have (PST_CASEPAT,
    /// last_read_token, expecting_in_command).
    pub(super) fn take_parse_state(&mut self) -> LexerParseState {
        self.parse_state.clone()
    }

    #[inline]
    pub(super) fn at_end(&self) -> bool {
        self.position >= self.input.len()
    }

    #[inline]
    pub(super) fn peek(&self) -> Option<char> {
        if self.at_end() {
            None
        } else {
            self.input[self.position..].chars().next()
        }
    }

    #[inline]
    pub(super) fn peek_after(&self, offset: usize) -> Option<char> {
        self.input[self.position..].chars().nth(offset)
    }

    #[inline]
    pub(super) fn advance(&mut self) -> Option<char> {
        if self.at_end() {
            None
        } else {
            let c = self.input[self.position..].chars().next()?;
            self.position += c.len_utf8();
            Some(c)
        }
    }

    pub(super) fn skip_ws(&mut self) {
        while let Some(c) = self.peek() {
            if c == ' ' || c == '\t' {
                self.advance();
            } else {
                break;
            }
        }
    }

    pub(super) fn slice(&self, start: usize) -> &str {
        let end = self.position.min(self.input.len());
        &self.input[start..end]
    }

    pub(super) fn next_token(&mut self) -> Option<Token> {
        let token = self.scan_token()?;
        self.note_open_paren_group(&token);
        Some(token)
    }

    /// Track `(` group opens/closes so the `<<` decision can tell an
    /// arithmetic-command body from command context (GNU parse.y:2626 hands
    /// `((` to parse_dparen, which consumes the body through
    /// parse_matched_pair before read_token's REDIR_LESSLESS branch at
    /// parse.y:2630+ could ever see the `<<`).
    fn note_open_paren_group(&mut self, token: &Token) {
        if token.kind == TokenKind::Keyword {
            match token.value.as_str() {
                "(" => {
                    let adjacent_pair = self.last_token_was_open_paren
                        && self.last_token_end == Some(token.position);
                    if adjacent_pair {
                        if let Some(first) = self.open_parens.last_mut() {
                            first.arithmetic_candidate = true;
                        }
                    }
                    self.open_parens.push(OpenParenGroup {
                        arithmetic_candidate: false,
                        open_pos: token.position,
                        arith_close_verified: None,
                    });
                }
                ")" => {
                    self.open_parens.pop();
                }
                _ => {}
            }
        }
        self.last_token_was_open_paren = token.kind == TokenKind::Keyword && token.value == "(";
        self.last_token_end = Some(token.position + token.raw.len());
    }

    /// Whether the scan position currently sits inside an open `((` group
    /// that closes as an arithmetic command (the `))` sits directly after
    /// the balanced inner group — the parse_dparen verdict). Used to keep `<<`
    /// the shift/shift-assign operator instead of a here-document opener
    /// (rubash#181: `((x<<=2))` swallowed the rest of the script).
    pub(super) fn inside_arithmetic_command(&mut self) -> bool {
        for index in 0..self.open_parens.len() {
            if !self.open_parens[index].arithmetic_candidate {
                continue;
            }
            let verified = match self.open_parens[index].arith_close_verified {
                Some(verified) => verified,
                None => {
                    let verified =
                        closes_as_arithmetic_group(self.input, self.open_parens[index].open_pos);
                    self.open_parens[index].arith_close_verified = Some(verified);
                    verified
                }
            };
            if verified {
                return true;
            }
        }
        false
    }

    fn scan_token(&mut self) -> Option<Token> {
        self.skip_ws();
        if self.at_end() {
            return Some(Token::new(TokenKind::Eof, "", self.position));
        }

        let start = self.position;
        let c = self.advance()?;

        match c {
            '\r' => {
                if self.peek() == Some('\n') {
                    self.advance();
                }
                let mut token = Token::new(TokenKind::Semicolon, ";", start);
                token.line_break = true;
                Some(token)
            }
            '\n' => {
                let mut token = Token::new(TokenKind::Semicolon, ";", start);
                token.line_break = true;
                Some(token)
            }
            '|' => {
                if self.peek() == Some('|') {
                    self.advance();
                    Some(Token::new(TokenKind::Or, "||", start))
                } else if self.peek() == Some('&') {
                    self.advance();
                    Some(Token::new(TokenKind::PipeErr, "|&", start))
                } else {
                    Some(Token::new(TokenKind::Pipe, "|", start))
                }
            }
            '&' => {
                if self.peek() == Some('&') {
                    self.advance();
                    Some(Token::new(TokenKind::And, "&&", start))
                } else if self.peek() == Some('>') {
                    self.advance();
                    if self.peek() == Some('>') {
                        self.advance();
                        Some(Token::new(TokenKind::Append, "&>>", start))
                    } else {
                        Some(Token::new(TokenKind::RedirectOut, "&>", start))
                    }
                } else if self.peek().is_some_and(|ch| ch.is_ascii_digit()) {
                    self.skip_word_at(start);
                    Some(Token::new(TokenKind::Word, self.slice(start), start))
                } else {
                    Some(Token::new(TokenKind::Background, "&", start))
                }
            }
            // GNU parse.y:3728-3734 read_token hands a word-initial `((' to
            // parse_dparen (parse.y:4895) BEFORE any word-level scanning:
            // when reserved_word_acceptable holds (parse.y:4926) and the
            // parenthesis pair is followed by `)' (parse_arith_cmd,
            // parse.y:4965-4978), the ENTIRE body becomes one ARITH_CMD
            // token read by parse_matched_pair (P_ARITH) as raw text —
            // read_token's `#' comment branch (parse.y:3607) never sees the
            // body, so `#', `;'-looking text and newlines inside stay data
            // (rubash#222: `((# 1 + 2))' must parse). `for ((' keeps the
            // separate-token form: the arith-for parser owns it (GNU's
            // parse_dparen FOR branch runs before the reserved-word gate,
            // and `for' is not in rubash's reserved_word_position list).
            '(' if self.peek() == Some('(')
                && self.reserved_word_position()
                && closes_as_arithmetic_group(self.input, start) =>
            {
                self.advance();
                self.skip_arith_paren();
                Some(Token::new(TokenKind::Keyword, self.slice(start), start))
            }
            '(' | ')' => Some(Token::new(TokenKind::Keyword, self.slice(start), start)),
            '!' => {
                if self.peek() == Some('=') {
                    self.skip_word_at(start);
                    Some(Token::new(TokenKind::Word, self.slice(start), start))
                } else if self.peek() == Some('(')
                    && !self.extended_glob
                    && self.reserved_word_position()
                {
                    // Gate closed at command position (rubash#361): GNU
                    // read_token reads the word `!`, the gate-off split
                    // ends it at `(` (parse.y:5466 `extended_glob`), and
                    // CHECK_FOR_RESERVED_WORD (parse.y:3168-3181) makes it
                    // the BANG keyword — `!(*.mp3|*.wmv)` is `!` negating
                    // the subshell `(*.mp3|*.wmv)`, rc 0 under `bash -n`.
                    Some(Token::new(TokenKind::Keyword, "!", start))
                } else if self.peek() == Some('(') {
                    Some(self.finish_word_token(start, false))
                } else if self
                    .peek()
                    .is_some_and(|ch| !is_word_delimiter(ch) && !ch.is_whitespace())
                {
                    // `!!`, `!2`, `!$`, history word designators and `!foo` are
                    // words when not isolated as the `!` pipeline negation
                    // keyword. Splitting `!!` into two `!` keywords makes
                    // `eval echo '!!'` print `! !` (histexp).
                    // parse.y:5305 read_token_word: non-reserved words still
                    // need normal quote handling before IFS splitting.
                    Some(self.finish_word_token(start, false))
                } else {
                    Some(Token::new(TokenKind::Keyword, "!", start))
                }
            }
            ';' => {
                if self.peek() == Some(';') {
                    self.advance();
                    if self.peek() == Some('&') {
                        self.advance();
                        Some(Token::new(TokenKind::Word, ";;&", start))
                    } else {
                        Some(Token::new(TokenKind::Word, ";;", start))
                    }
                } else if self.peek() == Some('&') {
                    self.advance();
                    Some(Token::new(TokenKind::Word, ";&", start))
                } else {
                    Some(Token::new(TokenKind::Semicolon, ";", start))
                }
            }
            '<' => match self.peek() {
                Some('<') => {
                    self.advance();
                    if self.inside_arithmetic_command() {
                        // GNU parse.y:2626 read_token routes `((` to
                        // parse_dparen (parse.y:3517+), which consumes the
                        // entire arithmetic body through parse_matched_pair
                        // as raw text — read_token's redirection branch
                        // (parse.y:2630+) never sees the `<<`, so inside an
                        // arithmetic command `<<` is the shift operator and
                        // `<<=` the shift-assign, never REDIR_LESSLESS
                        // (rubash#181: `((x<<=2))` opened a here-document
                        // and swallowed the rest of the script). The
                        // arithmetic parser re-combines `<<` with the
                        // following `=…` token (arithmetic_combined_operator).
                        return Some(Token::new(TokenKind::Word, "<<", start));
                    }
                    if self.peek() == Some('<') {
                        self.advance();
                        Some(Token::new(TokenKind::HereString, "<<<", start))
                    } else if self.peek() == Some('-') {
                        self.advance();
                        Some(Token::new(TokenKind::HereDoc, "<<-", start))
                    } else {
                        Some(Token::new(TokenKind::HereDoc, "<<", start))
                    }
                }
                Some('>') => {
                    self.advance();
                    Some(Token::new(TokenKind::RedirectOut, "<>", start))
                }
                Some('&') => {
                    self.advance();
                    Some(Token::new(TokenKind::RedirectIn, "<&", start))
                }
                _ => Some(Token::new(TokenKind::RedirectIn, "<", start)),
            },
            '>' => {
                if self.peek() == Some('>') {
                    self.advance();
                    Some(Token::new(TokenKind::Append, ">>", start))
                } else if self.peek() == Some('&') {
                    self.advance();
                    Some(Token::new(TokenKind::RedirectOut, ">&", start))
                } else if self.peek() == Some('|') {
                    self.advance();
                    Some(Token::new(TokenKind::RedirectOut, ">|", start))
                } else {
                    Some(Token::new(TokenKind::RedirectOut, ">", start))
                }
            }
            '0'..='9' if self.peek().is_some_and(|ch| ch.is_ascii_digit()) => {
                Some(self.finish_number_token(start))
            }
            // GNU parse.y:5490-5524 read_token_word's shellexp arm
            // (syntax.h:84: `<`/`>` are shellexp characters): a `<`/`>`
            // immediately followed by `(` NEVER terminates the word — the
            // whole `<(...)`/`>(...)` process substitution is consumed into
            // the token, so `cat 2>(echo x)` / `cat 3<(echo y)` are single
            // WORDS (rubash#339) whose digits are literal text glued to the
            // substitution result. The digit-prefixed redirection operators
            // engage only when the `(` does not follow (the NUMBER decision
            // at parse.y:5729 requires the word to have ENDED at the `<`/
            // `>`, which `(` prevents).
            '0'..='9'
                if matches!(self.peek(), Some('<' | '>')) && self.peek_after(1) == Some('(') =>
            {
                self.skip_word_at(start);
                Some(Token::new(TokenKind::Word, self.slice(start), start))
            }
            '0'..='9' if c != '2' && self.peek() == Some('>') => {
                self.advance();
                if self.peek() == Some('>') {
                    self.advance();
                    Some(Token::new(TokenKind::Append, self.slice(start), start))
                } else if matches!(self.peek(), Some('&') | Some('|')) {
                    self.advance();
                    Some(Token::new(TokenKind::RedirectOut, self.slice(start), start))
                } else {
                    Some(Token::new(TokenKind::RedirectOut, self.slice(start), start))
                }
            }
            '0'..='9' if c != '2' && self.peek() == Some('<') => {
                Some(self.finish_prefixed_input_redirect(start))
            }
            '2' => {
                if self.peek() == Some('>') {
                    self.advance();
                    if self.peek() == Some('>') {
                        self.advance();
                        Some(Token::new(TokenKind::RedirectErrAppend, "2>>", start))
                    } else if self.peek() == Some('&') {
                        self.advance();
                        Some(Token::new(TokenKind::RedirectErr, "2>&", start))
                    } else if self.peek() == Some('|') {
                        self.advance();
                        Some(Token::new(TokenKind::RedirectErr, "2>|", start))
                    } else {
                        Some(Token::new(TokenKind::RedirectErr, "2>", start))
                    }
                } else if self.peek() == Some('<') {
                    Some(self.finish_prefixed_input_redirect(start))
                } else {
                    // GNU parse.y read_token_word: `2` is an ordinary word
                    // character; the io-number reading (parse.y's
                    // read_token exit) engages only when the finished token
                    // ENDS immediately before a `<`/`>` at token position.
                    // A word merely STARTING with `2` (`2$x`, `2\y`, `2>f`
                    // mid-word) must go through the normal word finish so
                    // $'...' decoding and backslash folding run — the raw
                    // slice shortcut left `2$'x'` undecoded (rubash#1184
                    // finding 1).
                    Some(self.finish_word_token(start, false))
                }
            }
            '#' => {
                // GNU parse.y:3630-3643 read_token(): a word-initial `#`
                // comments out the rest of the physical line, and the lexer
                // then RETURNS A NEWLINE token (`character = '\n';` falls
                // into the newline branch) — the newline that terminates the
                // comment still separates commands (compound_list
                // `list1 '\n' newline_list`, parse.y:1262-1279). Emit the
                // same line-break `;' token a bare newline produces, so a
                // command followed by a comment line is a COMPLETED command
                // (rubash#219: `{ case...esac; cmd # comment` + newline +
                // `}' died as "unexpected end of file from `{'" because the
                // `}' followed a bare word with no terminator). At EOF with
                // no trailing newline GNU returns yacc_EOF without the
                // newline token — keep the old fall-through there.
                //
                // EXCEPT inside an open `=~' RHS word (PST_REGEXP,
                // parse.y:5169): GNU's read_token_word consumed the whole
                // regex as ONE word — `(' groups verbatim through
                // parse_matched_pair (parse.y:5443-5461) — so its `#'
                // characters are word DATA and read_token's comment branch
                // (parse.y:3607) never sees them. Rubash splits that word
                // into several tokens; when the RHS word is still open
                // (first fragment consumed, and either inside a `(' group or
                // directly abutting the previous fragment), a token-initial
                // `#' must scan as an ordinary word instead of a comment
                // (rubash#322: `[[ "#FFFFFF" =~ ^(#?([a-fA-F0-9]{6}|...))$ ]]`
                // died as "unexpected end of file from `('").
                if self.parse_state.cond_rhs_regexp
                    && self.parse_state.cond_rhs_started
                    && (self.parse_state.cond_rhs_paren_depth > 0
                        || self.parse_state.cond_rhs_last_token_end == start)
                {
                    self.skip_word_at(start);
                    return Some(self.finish_word_token(start, false));
                }
                let mut terminated_by_newline = false;
                loop {
                    match self.advance() {
                        Some('\n') => {
                            terminated_by_newline = true;
                            break;
                        }
                        Some(_) => continue,
                        None => break,
                    }
                }
                if terminated_by_newline {
                    let mut token = Token::new(TokenKind::Semicolon, ";", start);
                    token.line_break = true;
                    Some(token)
                } else {
                    self.next_token()
                }
            }
            '$' => match self.peek() {
                Some('\'') => {
                    self.advance();
                    self.skip_ansi_c_single();
                    Some(self.finish_word_token(start, false))
                }
                Some('"') => {
                    self.advance();
                    self.skip_double();
                    Some(self.finish_word_token(start, false))
                }
                Some('(') => {
                    self.advance();
                    // GNU parse.y:4976: `$((` is arithmetic only when the
                    // group opened by the second `(` closes right before a
                    // `)`; otherwise the construct is a command substitution
                    // whose body starts at that second `(` (`$((echo hi)
                    // 2>&1)` runs `(echo hi) 2>&1`), so the `$(` opener the
                    // advance() above consumed closes at its own matching
                    // `)` — not at a `))` pair (issue #512).
                    if self.peek() == Some('(')
                        && crate::lexer::dollar_double_paren_is_arithmetic(&self.input[start + 1..])
                    {
                        self.advance();
                        self.skip_arith_paren();
                    } else {
                        self.skip_cmd_subst();
                    }
                    if self.peek().is_some_and(|ch| !is_word_delimiter(ch)) {
                        return Some(self.finish_word_token(start, false));
                    }
                    Some(Token::new(
                        TokenKind::CommandSubst,
                        self.slice(start),
                        start,
                    ))
                }
                Some('{') => {
                    self.advance();
                    self.skip_braced(false);
                    // A brace group adjacent to a closed parameter expansion
                    // continues the same word (parse.y read_token_word keeps
                    // scanning until a real metacharacter): "${a}{x,y}" is
                    // one word whose brace group then expands. A `}` right
                    // after the close is literal word text too (GNU probe:
                    // `echo ${x-d{}}` is the single word d{}; splitting it
                    // off made the trailing brace a standalone word).
                    // `{`/`}` are not word delimiters (syntax.h:29-30), so
                    // is_word_delimiter alone answers the continuation.
                    if self.peek().is_some_and(|ch| !is_word_delimiter(ch)) {
                        return Some(self.finish_word_token(start, false));
                    }
                    Some(Token::new(TokenKind::Variable, self.slice(start), start))
                }
                Some('[') => {
                    self.advance();
                    self.skip_arith_bracket();
                    if self.peek().is_some_and(|ch| !is_word_delimiter(ch)) {
                        return Some(self.finish_word_token(start, false));
                    }
                    Some(Token::new(TokenKind::Word, self.slice(start), start))
                }
                _ => {
                    let pos = self.position;
                    self.skip_word_at(start);
                    if !is_simple_parameter_tail(self.slice(pos)) {
                        return Some(self.finish_word_token(start, false));
                    }
                    Some(Token::new(
                        TokenKind::Variable,
                        &format!("${}", self.slice(pos)),
                        start,
                    ))
                }
            },
            '`' => {
                self.skip_backtick();
                if self.peek().is_some_and(|ch| !is_word_delimiter(ch)) {
                    return Some(self.finish_word_token(start, false));
                }
                let raw = self.slice(start);
                let value = normalize_backtick_command_substitution(raw);
                Some(Token::new_with_raw_owned(
                    TokenKind::CommandSubst,
                    value,
                    raw,
                    start,
                ))
            }
            '\'' => {
                self.skip_single();
                Some(self.finish_word_token(start, false))
            }
            '"' => {
                self.skip_double();
                Some(self.finish_word_token(start, false))
            }
            '\\' => {
                self.advance();
                Some(self.finish_word_token(start, false))
            }
            '{' => {
                if self.brace_group_contains_heredoc_operator() {
                    return Some(Token::new(TokenKind::Keyword, "{", start));
                }
                // GNU parse.y: `{` is the group reserved word only where
                // reserved_word_acceptable (parse.y:5899) and outside a
                // case pattern list (PST_CASEPAT, parse.y:3177). Everywhere
                // else `{` is an ordinary word character (read_token_word):
                // `case x in {)` keeps `{` as the pattern instead of
                // folding `{...}` across the enclosing function's `}` and
                // silently dropping every definition in between (the
                // git-completion.bash `__git_aliased_command` clause).
                if self.parse_state.case_pattern || !self.reserved_word_position() {
                    let mut token = self.finish_word_token(start, false);
                    // `{a,b}`-family words still brace-expand anywhere
                    // (expansion is orthogonal to reserved-word status).
                    if token.kind == TokenKind::Word && is_brace_expansion(&token.raw) {
                        token.kind = TokenKind::BraceExpand;
                    }
                    return Some(token);
                }
                // GNU parse.y read_token: `{` is a reserved word only as a
                // standalone token — read_token_word treats a brace glued
                // to a word character (`{xxx) as an ordinary word that
                // ends at the first shell break char (`{` is not in
                // shell_break_chars, syntax.h:30). Such a word never opens
                // a group and must NOT be scanned across whitespace for a
                // matching `}`: `if {[catch {` tokenizes as `if' `{[catch'
                // `{' and EOF inside the `if' then reports "unexpected end
                // of file from `if' command on line 1" (rubash#135; the
                // cross-whitespace swallow used to fold the rest of the
                // file into one Word token and cascade into a spurious
                // `;' token error).
                if self.input[start + 1..]
                    .chars()
                    .next()
                    .is_some_and(|ch| !"()<>;&| \t\n\r".contains(ch))
                {
                    let mut token = self.finish_word_token(start, false);
                    if token.kind == TokenKind::Word && is_brace_expansion(&token.raw) {
                        token.kind = TokenKind::BraceExpand;
                    }
                    return Some(token);
                }
                let scan = self.skip_brace();
                if !scan.closed {
                    // rubash#281: capture the between-token state as of
                    // BEFORE this opener so the fold pass can resume here
                    // instead of re-lexing the whole accumulated buffer.
                    // Only a clean boundary qualifies (`boundary_state`
                    // refuses open `(`/extglob-split states); the FIRST
                    // capture per pass wins (the outermost still-open
                    // opener of this pass — a fold pass resuming from an
                    // earlier opener re-captures at that same opener).
                    if self.opener_snapshot.is_none() {
                        if let Some(state) = self.boundary_state() {
                            self.opener_snapshot = Some(OpenerSnapshot {
                                brace_offset: start,
                                state,
                            });
                        }
                    }
                    // GNU parse.y read_token: `{` is an ordinary word
                    // character (it is not in shell_break_chars,
                    // syntax.h:30); it becomes the reserved word '{' only
                    // when the whole token is `{' and the grammar is in
                    // command position (reserved_word_acceptable,
                    // parse.y:5899). A group whose `}' is not on this
                    // logical line must not be folded into one token: emit
                    // just the opener and rescan the rest of the line as
                    // ordinary tokens, so the parser pairs the `{` with a
                    // `}' from a later logical line
                    // (matching_brace_group_end) -- the path multiline
                    // `f() {' bodies already take. Without this,
                    // `f() { echo x;' + `}' and `f() { echo x; # note' + `}'
                    // died as "unexpected end of file from `{' command"
                    // even though GNU reads on to the close brace
                    // (niubash#130). Only a standalone `{' qualifies: the
                    // byte after the brace must end the word the way GNU's
                    // break set ends a token, because `{a,b'/`{#note' are
                    // single words there.
                    if self.input[start + 1..]
                        .chars()
                        .next()
                        .is_none_or(|ch| "()<>;&| \t\n\r".contains(ch))
                    {
                        self.position = start + 1;
                        return Some(Token::new(TokenKind::Keyword, "{", start));
                    }
                    if let Some(comment_start) = scan.comment_start {
                        // A word-initial `#' at the group's top level is a
                        // comment, not group text (parse.y read_token ->
                        // parse_comment). When the logical line ends inside the
                        // group -- `f() { # note' is the whole first logical
                        // line -- slicing to end of input used to fuse the
                        // comment into the token (`{ # note'), which then
                        // failed the parser's `value == "{"' body gate and
                        // degraded into `syntax error near unexpected token
                        // `('' (niubash #120 follow-up). Emit only the group
                        // text seen before the comment and rescan from the
                        // comment, which the dispatcher then drops like any
                        // other comment.
                        let value = self.input[start..comment_start].trim_end().to_string();
                        let kind = if is_brace_expansion(&value) {
                            TokenKind::BraceExpand
                        } else {
                            TokenKind::Keyword
                        };
                        self.position = comment_start;
                        return Some(Token::new(kind, &value, start));
                    }
                }
                // rubash#3210: a continuation join inside the group span
                // destroys the body's relative line stamps when the group
                // is folded into one token: the re-lex
                // (tokenize_locked_body) sees the joined value with no
                // newlines, so every body command reports the group's
                // first line (GNU reports each first element's physical
                // end line — parse.y:5849 simplecmd_lineno,
                // execute_cmd.c:936). Refuse the fold exactly when a
                // join falls strictly inside the span (a join at the `{`
                // column or at the byte past `}` is a join before/after
                // the group, not inside it) and emit the bare opener
                // like the unclosed path, so the parser takes the
                // already-correct slice path (matching_brace_group_end)
                // with feeder-stamped tokens.
                if self
                    .join_columns
                    .iter()
                    .any(|&join| join > start && join < self.position)
                {
                    if self.opener_snapshot.is_none() {
                        if let Some(state) = self.boundary_state() {
                            self.opener_snapshot = Some(OpenerSnapshot {
                                brace_offset: start,
                                state,
                            });
                        }
                    }
                    self.position = start + 1;
                    return Some(Token::new(TokenKind::Keyword, "{", start));
                }
                // `{`/`}` are not word delimiters (syntax.h:29-30): any brace
                // glued to the closed group keeps the word alive, matching
                // read_token_word's metacharacter set.
                if self.peek().is_some_and(|ch| !is_word_delimiter(ch)) {
                    return Some(self.finish_word_token(start, false));
                }
                let v = self.slice(start);
                let kind = if is_brace_expansion(v) {
                    TokenKind::BraceExpand
                } else if self.input[start + 1..]
                    .chars()
                    .next()
                    .is_some_and(|ch| !"()<>;&| \t\n\r".contains(ch))
                {
                    // GNU parse.y: `{' is a reserved word only as a
                    // standalone token — `{xxx}` (brace followed by a word
                    // character) is an ordinary word, never a group
                    // opener. The unclosed scan above applies the same
                    // break-set test to decide whether `{' qualifies.
                    TokenKind::Word
                } else {
                    TokenKind::Keyword
                };
                let mut token = Token::new(kind, v, start);
                // rubash#131: stamp this pass's extglob gate for the body
                // re-parse (see Token::extglob_gate).
                token.extglob_gate = self.extended_glob;
                // rubash#1544: same read-time snapshot for the posix mode
                // (see Token::posix_gate).
                token.posix_gate = self.posix;
                Some(token)
            }
            '}' => {
                // GNU syntax.h:29-30: `}' is neither a shell metacharacter
                // (shell_meta_chars "()<>;&|") nor a word-break char
                // (shell_break_chars "()<>;&| \t\n"), so read_token_word
                // collects `}}'/`}x'/`}{' as ONE word; CHECK_FOR_RESERVED_WORD
                // (parse.y:3168, exact STREQ at parse.y:3174-3175) yields the
                // reserved `}' token only when the whole word is exactly `}'
                // in a reserved-word-acceptable position (parse.y:5899)
                // outside a case pattern list (parse.y:3177). `{{ echo hi; }}'
                // therefore lexes `{{' and `}}' as literal words (GNU runs
                // both as commands: "{{: command not found" / "}}: command
                // not found"), and `echo } }x }}' passes three arguments.
                if self.parse_state.case_pattern
                    || !self.reserved_word_position()
                    || self.input[start + 1..]
                        .chars()
                        .next()
                        .is_some_and(|ch| !"()<>;&| \t\n\r".contains(ch))
                {
                    return Some(self.finish_word_token(start, false));
                }
                Some(Token::new(TokenKind::Keyword, "}", start))
            }
            _ => Some(self.finish_word_token(start, true)),
        }
    }

    fn brace_group_contains_heredoc_operator(&mut self) -> bool {
        // rubash#176/#178: this query used to rebuild and walk the whole
        // rest of the buffer per `{` per re-tokenize pass. Like `skip_brace`
        // it is a left-to-right DFA over the accumulating logical line, so
        // its result or continuation is cached per opening-brace offset
        // (GNU reads the input exactly once — parse.y:3557 read_token — and
        // never re-scans text for a nested construct).
        let brace_offset = self.position - 1;
        let mut cache = self.brace_cache.take();
        let found = match cache
            .as_deref_mut()
            .and_then(|cache| cache.lookup_operator(brace_offset).cloned())
        {
            Some(HeredocOpEntry::Found) => true,
            Some(HeredocOpEntry::Absent) => false,
            Some(HeredocOpEntry::Resume(resume)) => {
                let (found, state) = self.scan_brace_group_for_heredoc_operator(Some(resume));
                if let Some(cache) = cache.as_deref_mut() {
                    cache.record_operator(brace_offset, state);
                }
                found
            }
            None => {
                let (found, state) = self.scan_brace_group_for_heredoc_operator(None);
                if let Some(cache) = cache.as_deref_mut() {
                    cache.record_operator(brace_offset, state);
                }
                found
            }
        };
        self.brace_cache = cache;
        found
    }

    /// The operator scan itself: does the brace group opened at the current
    /// position contain an unquoted `<<` (heredoc) before its close? Pure
    /// query — `self.position` is not moved. Returns the answer plus the
    /// cache entry describing how the scan ended (found / closed cleanly /
    /// resumable).
    fn scan_brace_group_for_heredoc_operator(
        &self,
        resume: Option<HeredocOpScanResume>,
    ) -> (bool, HeredocOpEntry) {
        let scan_start = self.position;
        let mut index = resume.as_ref().map_or(0usize, |state| state.index);
        let mut depth = resume.as_ref().map_or(1usize, |state| state.depth);
        let mut single = resume.as_ref().is_some_and(|state| state.single);
        let mut double = resume.as_ref().is_some_and(|state| state.double);
        let mut escaped = resume.as_ref().is_some_and(|state| state.escaped);

        let input = self.input;
        let char_at =
            |pos: usize| -> Option<char> { input.get(pos..).and_then(|rest| rest.chars().next()) };
        while let Some(ch) = char_at(scan_start + index) {
            if escaped {
                escaped = false;
                index += ch.len_utf8();
                continue;
            }
            if ch == '\\' && !single {
                escaped = true;
                index += ch.len_utf8();
                continue;
            }
            if ch == '\'' && !double {
                single = !single;
                index += ch.len_utf8();
                continue;
            }
            if ch == '"' && !single {
                double = !double;
                index += ch.len_utf8();
                continue;
            }
            if single || double {
                index += ch.len_utf8();
                continue;
            }

            match ch {
                '{' => depth += 1,
                '}' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return (false, HeredocOpEntry::Absent);
                    }
                }
                // GNU read_token tokenizes a `<` run greedily at its
                // FIRST `<`: `<<` is the heredoc operator, `<<<` the
                // here-string, and a longer run leaves a stray operator
                // that errors — a `<` in the middle of a run never
                // starts an operator. Testing every position instead
                // let the second `<` of `<<<` pose as `<<`, reporting a
                // phantom heredoc inside e.g. `{ x=$(cat <<<foo); }`
                // and refusing the fold for a group with no heredoc at
                // all (rubash#3967). Only a run-start `<` (previous
                // char is not `<`) can open the operator.
                '<' if (index == 0 || char_at(scan_start + index - 1) != Some('<'))
                    && char_at(scan_start + index + 1) == Some('<')
                    && char_at(scan_start + index + 2) != Some('<') =>
                {
                    return (true, HeredocOpEntry::Found);
                }
                _ => {}
            }
            index += ch.len_utf8();
        }

        (
            false,
            HeredocOpEntry::Resume(HeredocOpScanResume {
                index,
                depth,
                single,
                double,
                escaped,
            }),
        )
    }

    fn finish_prefixed_input_redirect(&mut self, start: usize) -> Token {
        if self.peek_after(1) == Some('<') {
            return self.finish_number_token(start);
        }

        self.advance();
        if matches!(self.peek(), Some('>' | '&')) {
            self.advance();
        }
        let kind = if self.slice(start).ends_with("<>") {
            TokenKind::RedirectOut
        } else {
            TokenKind::RedirectIn
        };
        Token::new(kind, self.slice(start), start)
    }
}

fn is_simple_parameter_tail(value: &str) -> bool {
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return false;
    };

    if matches!(first, '?' | '$' | '!' | '@' | '*' | '#' | '-') {
        return chars.next().is_none();
    }

    if first.is_ascii_digit() {
        return chars.next().is_none();
    }

    (first == '_' || first.is_ascii_alphabetic())
        && chars.all(|ch| ch == '_' || ch.is_ascii_alphanumeric())
}

impl<'a> Iterator for Lexer<'a> {
    type Item = Token;
    fn next(&mut self) -> Option<Self::Item> {
        let mut token = self.next_token();
        if let Some(token) = &mut token {
            // Eof is not a real GNU token: last_read_token stays the last
            // real token, which the next logical line's reserved-word
            // decisions must see (the `{` fold checks it).
            if token.kind != TokenKind::Eof {
                self.record_token(token);
            }
        }
        token
    }
}

/// GNU parse_dparen verdict in text space: does the `((` pair at `open_pos`
/// close as an arithmetic command — the balanced inner group followed
/// directly by `))` (parse.y:3517+ reads the matched pair and accepts the
/// arithmetic reading only when the next character is `)`)? A `((` that
/// closes as a subshell (`((echo hi); cat <<X)`) keeps its here-document
/// semantics. Quote- and backslash-aware like parse_matched_pair; iterating
/// raw bytes is safe because every delimiter checked is ASCII and UTF-8
/// continuation bytes never collide with them.
fn closes_as_arithmetic_group(input: &str, open_pos: usize) -> bool {
    let bytes = input.as_bytes();
    let mut index = open_pos + 2;
    let mut depth = 1usize;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => {
                index += 2;
                continue;
            }
            b'\'' => {
                index += 1;
                while index < bytes.len() && bytes[index] != b'\'' {
                    index += 1;
                }
            }
            b'"' => {
                index += 1;
                while index < bytes.len() {
                    if bytes[index] == b'\\' {
                        index += 2;
                        continue;
                    }
                    if bytes[index] == b'"' {
                        break;
                    }
                    index += 1;
                }
            }
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    return bytes.get(index + 1) == Some(&b')');
                }
            }
            _ => {}
        }
        index += 1;
    }
    false
}
