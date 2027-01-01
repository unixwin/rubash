//! Lookahead and group-boundary helpers for `Lexer`.

use super::super::brace_scan_cache::{HeredocOpEntry, HeredocOpScanResume};
use super::super::token::{Token, TokenKind};
use super::{Lexer, OpenParenGroup};

impl<'a> Lexer<'a> {
    /// Track `(` group opens/closes so the `<<` decision can tell an
    /// arithmetic-command body from command context (GNU parse.y:2626 hands
    /// `((` to parse_dparen, which consumes the body through
    /// parse_matched_pair before read_token's REDIR_LESSLESS branch at
    /// parse.y:2630+ could ever see the `<<`).
    pub(super) fn note_open_paren_group(&mut self, token: &Token) {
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
    pub(in super::super) fn inside_arithmetic_command(&mut self) -> bool {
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

    pub(super) fn brace_group_contains_heredoc_operator(&mut self) -> bool {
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

    pub(super) fn finish_prefixed_input_redirect(&mut self, start: usize) -> Token {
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

pub(super) fn is_simple_parameter_tail(value: &str) -> bool {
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

/// GNU parse_dparen verdict in text space: does the `((` pair at `open_pos`
/// close as an arithmetic command — the balanced inner group followed
/// directly by `))` (parse.y:3517+ reads the matched pair and accepts the
/// arithmetic reading only when the next character is `)`)? A `((` that
/// closes as a subshell (`((echo hi); cat <<X)`) keeps its here-document
/// semantics. Quote- and backslash-aware like parse_matched_pair; iterating
/// raw bytes is safe because every delimiter checked is ASCII and UTF-8
/// continuation bytes never collide with them.
pub(super) fn closes_as_arithmetic_group(input: &str, open_pos: usize) -> bool {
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
