//! Physical line feeding, awaiting heredoc body ingestion, and stream finish for `GroupScanFeeder`.

use super::*;

impl GroupScanFeeder {
    /// Feed one physical line (its raw text without the '\n'). The caller
    /// passes the byte length of the whole accumulated input AFTER this line
    /// was appended: the original loop derives `line_had_terminator` from
    /// its running position against the input length, and the parked feeder
    /// must keep that arithmetic (a final `...\r` line without '\n' counts
    /// as terminated there).
    pub(crate) fn push_line(&mut self, raw_line: &str, total_input_len: usize) {
        self.push_line_counted(raw_line, total_input_len, true);
    }

    /// `counted` answers whether this physical line advances
    /// `line_number`. GNU bumps the counter only when yy_readline_get
    /// fetches a real input line (parse.y:2504); pushed alias text is
    /// consumed by shell_getc without the bump, so a line whose
    /// terminating newline arrived inside alias expansion passes
    /// counted=false (rubash#3605 run-nquote).
    pub(crate) fn push_line_counted(
        &mut self,
        raw_line: &str,
        total_input_len: usize,
        counted: bool,
    ) {
        if let Some(walk) = &mut self.stdin_walk {
            walk.lexed_to_end = false;
        }
        let tokenize_depth = TOKENIZE_DEPTH.with(|depth| {
            let value = depth.get() + 1;
            depth.set(value);
            value
        });
        if !self.awaiting_bodies.is_empty() {
            self.feed_awaiting_body(raw_line, counted);
            TOKENIZE_DEPTH.with(|depth| depth.set(depth.get().saturating_sub(1)));
            return;
        }
        self.push_main_line(raw_line, total_input_len, tokenize_depth, counted);
        TOKENIZE_DEPTH.with(|depth| depth.set(depth.get().saturating_sub(1)));
    }

    /// The parked body-pull loop: one pushed line serves the front awaiting
    /// heredoc (the original pulls body lines one at a time from the same
    /// input stream, in delimiter order).
    fn feed_awaiting_body(&mut self, raw_line: &str, counted: bool) {
        // Body lines never enter the logical-line mirror, so the gather's
        // pending text is no longer the mirror's twin (perf21 battery fusion).
        self.group_clean = false;
        let body_line = if cfg!(windows) {
            raw_line.strip_suffix('\r').unwrap_or(raw_line).to_string()
        } else {
            raw_line.to_string()
        };
        self.position += body_line.len() + 1;
        if counted {
            self.line_number += 1;
        }
        let (found, found_with_warning) = {
            let awaiting = &mut self.awaiting_bodies[0];
            let mut comparable = body_line;
            if !awaiting.delimiter.quoted {
                let trailing_slashes = comparable
                    .chars()
                    .rev()
                    .take_while(|ch| *ch == '\\')
                    .count();
                if trailing_slashes % 2 == 1 {
                    comparable.pop();
                    awaiting.continued_body_line.push_str(&comparable);
                    return;
                }
                if !awaiting.continued_body_line.is_empty() {
                    awaiting.continued_body_line.push_str(&comparable);
                    comparable = std::mem::take(&mut awaiting.continued_body_line);
                }
            }
            // parse.y:2197 read_a_line joins continuations before
            // make_cmd.c:512 make_here_document strips initial tabs.
            let comparable = if awaiting.delimiter.strip_tabs {
                comparable.trim_start_matches('\t')
            } else {
                comparable.as_str()
            };
            let value = awaiting.delimiter.value.clone();
            let allow_closing_paren = awaiting.delimiter.allow_closing_paren;
            let strip_suffix_match = comparable
                .strip_suffix(')')
                .is_some_and(|value| *value == awaiting.delimiter.value);
            let mut found = false;
            let mut found_with_warning = false;
            if comparable == value {
                found = true;
            } else if allow_closing_paren
                && (strip_suffix_match
                    || (comparable.starts_with(value.as_str())
                        && comparable[value.len()..].contains(')')))
            {
                found = true;
                found_with_warning = true;
            } else if self.in_comsub
                && comparable.starts_with(value.as_str())
                && crate::executor::markers::strip_ifs_glue(&comparable[value.len()..])
                    .trim()
                    .is_empty()
            {
                // rubash#4141: the residue after the delimiter may carry
                // the reader's IFS_GLUE record byte — the outer reader
                // splices it in front of the closing `)` to record that
                // the substitution closed on this line (make_cmd.c:
                // 602-611), and extraction consumes the `)` itself, so
                // in the re-tokenized body the record is the only trace
                // of GNU's PST_EOFTOKEN terminator (make_cmd.c:606-611).
                // The glue is reader metadata, never body text: a
                // delimiter followed only by glue and whitespace ends
                // the document here, like the exact-line arm above.
                found = true;
            }
            if !found {
                awaiting.body.push_str(comparable);
                awaiting.body.push('\n');
            }
            (found, found_with_warning)
        };
        if found {
            let mut awaiting = self.awaiting_bodies.remove(0);
            // GNU gather_here_documents (parse.y:3130) passes the parser's
            // advancing line_number into each make_here_document call: after
            // one document's delimiter line is read, the next pending heredoc
            // of the same batch gathers from that same physical line. The
            // queue is a single gather batch (a later command header cannot
            // be lexed until this batch finishes), so carry the boundary into
            // the next awaiting entry instead of reusing the logical command
            // line for every heredoc.
            if let Some(next) = self.awaiting_bodies.first_mut() {
                next.gather_line = self.line_number.saturating_sub(1);
            }
            if found_with_warning {
                awaiting
                    .body
                    .insert(0, crate::executor::markers::HEREDOC_WARNED_BODY_PREFIX);
            }
            if awaiting.delimiter.quoted {
                awaiting.body.insert_str(0, QUOTED_HEREDOC_MARKER);
            }
            let mut token =
                Token::new(TokenKind::HereDocBody, &awaiting.body, awaiting.gather_line);
            // rubash#305: feed_awaiting_body already advanced line_number
            // past the closing-delimiter line (one increment per physical
            // body line, mirroring GNU make_cmd.c:580). rubash's counter
            // tracks "one past the last consumed line" (same convention as
            // gather_line above), so the physical closing line — the line
            // GNU's line_number names for a syntax error on the NEWLINE
            // after gathering (parse.y:3651) — is line_number - 1.
            token.heredoc_end_line = Some(self.line_number.saturating_sub(1));
            // Same fold-before-push move as emit_line_separator: fold_token
            // does not read `output`, so the clone was pure allocator churn.
            self.fold_token(&token);
            self.output.push(token);
            if self.awaiting_bodies.is_empty() {
                self.emit_line_separator();
                // rubash#1544: the drained body completes the unit its
                // header line belonged to — a parked posix flip lands
                // here if that unit is now closed.
                self.apply_deferred_posix_at_unit_boundary();
                // rubash#3205: the parked extglob flip lands at the
                // same boundary, under the same guard.
                self.apply_deferred_extglob_at_unit_boundary();
            }
        }
    }

    pub(super) fn emit_line_separator(&mut self) {
        let mut separator = Token::new(TokenKind::Semicolon, ";", self.logical_start_line);
        separator.line_break = true;
        // Fold BEFORE the push and move the token in: fold_token reads only
        // the separator and the summary stacks, never `output`, so the
        // order is observationally identical — and the per-line Token
        // clone (three String copies per committed line) is gone
        // (issue #241 attribution).
        self.fold_token(&separator);
        self.output.push(separator);
        // GNU read_token reads this line break as a '\n' token before the
        // next line's first token (reserved_word_acceptable, parse.y:5902);
        // the separator above is emitted downstream of the Lexer, so the
        // carried reader state must record the break itself.
        self.lexer_parse_state.note_line_break();
        // The open logical line is fully committed: the next line starts a
        // fresh one, and a later full re-lex must refold from here.
        self.open_folded = 0;
        if let Some(walk) = &mut self.stdin_walk {
            walk.line_start = walk.current.clone();
        }
        self.open_snapshot = (
            self.keyword_stack.clone(),
            self.last_significant.clone(),
            self.stray_close,
        );
    }

    /// The parked main loop: the body of the original `while let
    /// Some(raw_line) = lines.next()` iteration.
    /// End of input: the original loop's post-loop flush (leftover open
    /// logical line) plus the parked body-pull loops' EOF exits — an
    /// unterminated heredoc keeps the DATA_DOLLAR "not found" marker.
    pub(crate) fn finish(&mut self) -> Vec<Token> {
        if !self.awaiting_bodies.is_empty() {
            while let Some(mut awaiting) = self.awaiting_bodies.pop() {
                awaiting.body.insert(0, DATA_DOLLAR);
                if awaiting.delimiter.quoted {
                    awaiting.body.insert_str(0, QUOTED_HEREDOC_MARKER);
                }
                let mut token =
                    Token::new(TokenKind::HereDocBody, &awaiting.body, awaiting.gather_line);
                // rubash#305: EOF-unterminated gathering ends at the last
                // physical line read (GNU's line_number at EOF, make_cmd.c
                // 580's loop exits on read_secondary_line returning NULL).
                token.heredoc_end_line = Some(self.line_number.saturating_sub(1));
                self.output.push(token.clone());
                self.fold_token(&token);
            }
            self.emit_line_separator();
        }
        if !self.logical_line.is_empty() {
            // GNU parse.y parse_comsub (PST_EOFTOKEN) + print_comsub
            // (parse.y:4632): a `)` on a heredoc header line inside `$(...)`
            // closes the substitution while the still-pending body was gathered
            // from the following input lines, and the substitution text is
            // reprinted with the body inside the closing `)`. Rotate
            // `$(cat <<EOF)\nfoo\nEOF` into `$(cat <<EOF\nfoo\nEOF)` so every
            // downstream consumer sees the GNU reprint order (heredoc7.sub).
            // rubash#2025: when the delimiter line never arrives and input
            // ends inside the header-close shape, GNU still closes at the
            // header `)` and gathers the body to EOF (parse.y:4563-4567 +
            // make_cmd.c:627); complete the line to that reprint instead of
            // reporting an unclosed `(`.
            if let Some(completed) = complete_comsub_heredoc_header_close(&self.logical_line) {
                self.logical_line = completed;
                self.brace_cache.clear();
                self.boundary = None;
                self.opener = None;
                // End of input: no further gate calls read these offsets,
                // but keep the mirror honest anyway (rubash#292).
                self.rebuild_comsub_mirror();
            } else if let Some(rotated) = relocate_comsub_heredoc_paren(&self.logical_line) {
                self.logical_line = rotated;
                self.brace_cache.clear();
                self.boundary = None;
                self.opener = None;
                // End of input: no further gate calls read these offsets,
                // but keep the mirror honest anyway (rubash#292).
                self.rebuild_comsub_mirror();
            }
            // rubash#1554: the flush re-lex below is a full pass over the
            // open logical line, so its tokens are owed the same
            // leading_ws capture push_main_line runs (issue #241
            // admission) — the passes that accumulated this line
            // discarded their token lists at the join returns, so
            // without the capture the flushed tokens reach the
            // conditional classifier with every inter-token gap empty
            // and its near-token walk-back glues across spaces that are
            // really there (`[[ x && ((a ]]' reported near `&((a]]' for
            // GNU's `]]'). The admission is snapshotted BEFORE the
            // re-lex: the pass mutates the very state it reads.
            let ws_capture_armed = self.logical_line.contains("((")
                || self.logical_line.contains("[[")
                || self.logical_line.contains("case")
                || self.keyword_stack.contains(&"esac")
                || LexerParseState::cond_command_open(&self.lexer_parse_state);
            let (mut line_tokens, _, _, _) = tokenize_with_boundary(
                self.boundary.take(),
                self.opener.take(),
                false,
                &self.logical_line,
                self.parse_posix,
                &mut self.lexer_parse_state,
                &mut self.brace_cache,
                &self.continuation_join_columns,
            );
            if ws_capture_armed {
                let mut previous_end = 0usize;
                for token in line_tokens.iter_mut() {
                    let start = token.column.min(self.logical_line.len());
                    // Same monotonicity guard as push_main_line's
                    // capture: skip tokens whose columns do not advance
                    // through the logical line instead of slicing an
                    // inverted byte range.
                    if start >= previous_end {
                        let gap = &self.logical_line[previous_end..start];
                        if gap.chars().all(char::is_whitespace) {
                            token.leading_ws = gap.to_string();
                        }
                    }
                    previous_end = previous_end
                        .max(start.saturating_add(token.raw.len()))
                        .min(self.logical_line.len());
                }
            }
            // The flush's full re-lex replaces the open line's pass results:
            // refold from the line-start snapshot (a fresh scan folds the
            // committed tokens plus this list exactly once).
            self.fold_pass_tokens(&line_tokens, false);
            // GNU parse.y line_number is PHYSICAL: the reader increments it per
            // physical line consumed, and the unclosed-construct EOF diagnostics
            // ("unexpected end of file from `{' command on line N") number both
            // the innermost opener and the EOF position from it. The leftover
            // logical line at end of input spans every physical line the open
            // construct accumulated, so map each token's byte offset (its
            // `column`) back to its physical line instead of stamping the whole
            // run with the first line (`{ </n>cmd1 </n>cmd2` reported the EOF at
            // line 2 where GNU reports line 4, rubash#278).
            // Same physical-line mapping as the accept path, continuation
            // joins included (rubash#411).
            let leftover_spans_lines =
                self.logical_line.contains('\n') || !self.continuation_join_columns.is_empty();
            // Same prefix-count restructure as the accept path: collect the
            // newline byte offsets once, binary-search per token (identical
            // counts; the per-token prefix re-walk was O(line x tokens)).
            let newline_offsets: Vec<usize> = self
                .logical_line
                .match_indices('\n')
                .map(|(offset, _)| offset)
                .filter(|offset| {
                    self.noncounting_logical_offsets
                        .binary_search(offset)
                        .is_err()
                })
                .collect();
            for token in &mut line_tokens {
                token.position = if leftover_spans_lines {
                    let column = token.column.min(self.logical_line.len());
                    self.logical_start_line
                        + newline_offsets.partition_point(|&offset| offset < column)
                        + self
                            .continuation_join_columns
                            .iter()
                            .filter(|&&join| join <= column)
                            .count()
                } else {
                    self.logical_start_line
                };
                // rubash#3028: same end-line stamp as the accept path
                // (see there) — the leftover run's tokens feed the same
                // first-word capture in the parser.
                token.end_position = if leftover_spans_lines {
                    let column = token.column.min(self.logical_line.len());
                    let end_column = column + token.raw.len();
                    (self.logical_start_line
                        + newline_offsets.partition_point(|&offset| offset < end_column)
                        + self
                            .continuation_join_columns
                            .iter()
                            .filter(|&&join| join <= end_column)
                            .count())
                    .max(token.position)
                } else {
                    token.position
                };
                token.logical_line = self.logical_start_line;
            }
            self.output.append(&mut line_tokens);
            let mut separator = Token::new(TokenKind::Semicolon, ";", self.logical_start_line);
            separator.line_break = true;
            self.output.push(separator.clone());
            self.fold_token(&separator);
        }
        std::mem::take(&mut self.output)
    }
}
