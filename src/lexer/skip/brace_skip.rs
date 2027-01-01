//! Brace-group (`{ ... }`) skipping and per-logical-line scan caching.

use super::*;

impl<'a> Lexer<'a> {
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
    pub(in crate::lexer) fn skip_brace(&mut self) -> BraceScan {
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
