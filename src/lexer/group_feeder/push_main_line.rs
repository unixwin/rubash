use super::*;

impl GroupScanFeeder {
    pub(super) fn push_main_line(
        &mut self,
        raw_line: &str,
        total_input_len: usize,
        tokenize_depth: usize,
        counted: bool,
    ) {
        if self.overflowed {
            return;
        }
        // niubash #106: a '\r' immediately before the '\n' belongs to the
        // CRLF line terminator, not to the last word — a Windows-native
        // shell must accept CRLF scripts (v1.1.1 did; the shipped
        // oh-my-niu bundle is 100% CRLF). The GNU-fidelity rule this loop
        // documents below still applies to a '\r' NOT followed by '\n':
        // `set ""<CR>` with a bare carriage return keeps $1 = "\r".
        // rubash#140: the tolerance is a Windows product decision
        // (CRT text-mode compensation, niubash#120 family). GNU on unix
        // keeps the '\r' as literal word data — CRLF scripts there fail
        // with `$'getopts\r': command not found` (parse.y read_token /
        // read_secondary_line have no CR stripping) — so gate it.
        let line = if cfg!(windows) {
            raw_line.strip_suffix('\r').unwrap_or(raw_line)
        } else {
            raw_line
        };
        if self.logical_line.is_empty() {
            self.logical_start_line = self.line_number;
            self.continuation_join_columns.clear();
            self.noncounting_logical_offsets.clear();
        }
        if !self.logical_line.is_empty() && !self.continued_line {
            if !self.last_line_counted {
                self.noncounting_logical_offsets
                    .push(self.logical_line.len());
            }
            self.logical_line.push('\n');
            self.comsub_chars.push('\n');
        }
        self.continued_line = false;
        self.logical_line.push_str(line);
        self.comsub_chars.extend(line.chars());
        self.position += line.len() + 1;
        let line_had_terminator = self.position <= total_input_len;
        if counted {
            self.line_number += 1;
        }
        self.last_line_counted = counted;

        // rubash#155 / #130 fast path. GNU reads tokens sequentially
        // (parse.y:3557 read_token): one pass over the input, with the
        // reader state carried token to token. The full-buffer
        // re-tokenization below is this tokenizer's substitute for that
        // streaming model, and re-running it per appended physical line is
        // what made a single `{` group spanning N lines O(N^2) (nvm.sh
        // shape: 4000 lines = 14.3s vs GNU 9.7ms).
        //
        // While the only reason the logical line stays open is the
        // token-level brace-group signal from the previous pass (quotes,
        // command substitutions and compound assignments were all closed —
        // reaching the join `continue` below proves that), a physical line
        // without any quote, escape, expansion, brace, paren, comment,
        // heredoc or `posix` bytes provably cannot change any of the
        // decisions this iteration would recompute (full byte-set
        // justification in the landed r#155/#130 audit). Every other
        // intermediate result is discarded by the join `continue` and
        // recomputed by the final full pass, so the accepted token stream
        // is byte-identical; only the per-line work drops from
        // O(accumulated buffer) to O(this line).
        let fast_line =
            self.stdin_walk.is_none() && self.brace_join_active && brace_join_fast_path_line(line);
        if fast_line {
            self.header_scan_from = self.logical_line.len();
            return;
        }

        let comsub_open = self.advance_comsub_scan();
        // Between this scan and the join-gate re-scan further down, the only
        // mutation `self.logical_line` can undergo on a path that reaches
        // that re-scan is the IFS_GLUE insert below (the backslash-
        // continuation pop returns early). GNU parse.y:3557 read_token is a
        // streaming reader — it never re-scans already-read input — so when
        // the buffer is byte-identical the first answer stays valid (the
        // scan is pure over its input) and the re-scan only has to run
        // after the insert actually rewrote the buffer.
        let mut comsub_state_changed = false;
        if !comsub_open {
            // GNU make_cmd.c:602-611: when the `)` closing the command
            // substitution sits on the heredoc delimiter line (e.g. `EOF)`),
            // the heredoc is "delimited by end-of-file" and a warning is
            // issued. Mark the logical line with \x1c before the `)` so
            // command_substitution_heredoc_output_mut_typed can detect this
            // case. Only mark when the current line matches a tracked heredoc
            // delimiter followed by `)` — NOT when `)` is on the header line
            // (e.g. `cat << EOF)`), which is a different case handled by
            // heredoc_header_closes_command_substitution.
            if let Some(front) = self.comsub_heredocs.first().cloned() {
                let comparable = if front.strip_tabs {
                    line.trim_start_matches('\t')
                } else {
                    line
                };
                if comparable.starts_with(front.delimiter.as_str())
                    && comparable[front.delimiter.len()..].contains(')')
                    && self.mark_comsub_heredoc_delimiter_paren(line, comparable, &front.delimiter)
                {
                    comsub_state_changed = true;
                }
            }
            self.comsub_heredocs.clear();
        } else if let Some(front) = self.comsub_heredocs.first().cloned() {
            // The appended line is a heredoc body line inside the open
            // substitution: close the heredoc on an exact delimiter line or
            // on a delimiter-prefixed `)` line (GNU make_cmd.c:602-611).
            let comparable = if front.strip_tabs {
                line.trim_start_matches('\t')
            } else {
                line
            };
            if comparable == front.delimiter {
                self.comsub_heredocs.remove(0);
            } else if comparable.starts_with(front.delimiter.as_str())
                && comparable[front.delimiter.len()..].contains(')')
            {
                // The delimiter line carries the `)` closing THIS
                // substitution and then opens the next one (e.g.
                // `E); w=$(cat <<E`): the record insert applies exactly
                // as in the no-substitution-open arm above, or the
                // earlier substitution's plan never sees the
                // delimiter-line mark and its end-of-file warning is
                // lost (rubash#4169).
                if self.mark_comsub_heredoc_delimiter_paren(line, comparable, &front.delimiter) {
                    comsub_state_changed = true;
                }
                self.comsub_heredocs.remove(0);
            }
        }
        let in_comsub_heredoc_body = comsub_open && !self.comsub_heredocs.is_empty();

        // Admission gate for the whole-buffer backslash scan below: the
        // scan's ONLY `true` exit is the trailing-backslash parity test
        // (continuation.rs `ends_with_unquoted_backslash` epilogue), which
        // requires the buffer's final byte to be `\`; every other exit
        // (comment-to-EOF, innermost-open `'`) returns false regardless of
        // the scan. A logical line not ending in `\` therefore provably
        // answers false without the O(whole logical line) delimiter-stack
        // walk, so gate on the final byte and skip the scan for it
        // (nvm.sh -n: ~5420 calls -> ~120; GNU parse.y:3557 read_token
        // streams and never re-walks consumed text — the scan is this
        // port's substitute and only lines that can answer true need it).
        let active_backslash = self.logical_line.ends_with('\\')
            && !in_comsub_heredoc_body
            && ends_with_unquoted_backslash(&self.logical_line);
        if active_backslash && line_had_terminator {
            self.logical_line.pop();
            // GNU parse.y read_token_word on `\` + newline: the pair is
            // elided from the token text but the reader still crosses the
            // physical line (line_number++ in the loop). Record where the
            // elision happened so token positions can map back to physical
            // lines at accept time (rubash#411).
            self.continuation_join_columns.push(self.logical_line.len());
            // The popped byte changes the text every later offset depends
            // on: positional scan caches invalid. The pop also joins the
            // next line WITHOUT a '\n' separator, so a two-character
            // lookahead (`$(`, `<<`, ...) can newly straddle the join —
            // every residual checkpoint must be dropped, not just advanced
            // back (rubash#292; same rule for the quotes/compound
            // checkpoints, perf8).
            self.comsub_chars.pop();
            self.comsub_checkpoint = None;
            self.quotes_checkpoint = None;
            self.compound_checkpoint = None;
            self.param_checkpoint = None;
            self.brace_cache.clear();
            self.param_open_cache = None;
            self.boundary = None;
            self.opener = None;
            self.posix_scan.reset();
            self.heredoc_scan_upto = 0;
            self.heredoc_prefix_present = false;
            self.continued_line = true;
            self.brace_join_active = false;
            self.group_clean = false;
            return;
        } else if active_backslash {
            // At EOF shell_getc preserves the backslash instead of adding
            // a newline (parse.y:2735-2744). Finishing the word then reads
            // once more, advancing line_number (parse.y:2504) before
            // read_token_word captures simplecmd_lineno (parse.y:5849-5851).
            // Record that crossing after the literal byte, without popping it.
            self.continuation_join_columns.push(self.logical_line.len());
        }

        // Fresh header scan once the accumulated text is stable (after the
        // join decision): a header whose delimiter is completed by the next
        // physical line (`cat <<\EOT\` + `4` = delimiter `EOT4`) is only
        // complete after the join, so the scan resumes from the last `<<`.
        if comsub_open && self.comsub_heredocs.is_empty() {
            let slice_from = self.header_scan_from.min(self.logical_line.len());
            let slice = &self.logical_line[slice_from..];
            let (mut headers, consumed) = scan_line_for_comsub_heredoc_headers(slice);
            if consumed == slice.len() || headers.is_empty() {
                self.header_scan_from = self.logical_line.len();
            } else {
                self.header_scan_from = self.logical_line.len() - slice.len() + consumed;
            }
            self.comsub_heredocs.append(&mut headers);
        } else if !comsub_open {
            // Keep pace with consumed text: earlier substitutions' headers are
            // already gathered and must not be rediscovered on the next scan.
            self.header_scan_from = self.logical_line.len();
        }

        // rubash#292 plan-B shape (perf8): the unclosed-quote gate reads the
        // quotes checkpoint over the persistent `comsub_chars` mirror —
        // per line only the appended tail is scanned, plus the re-derivation
        // of any parked `${`/`$(`/backtick skip. This replaces the old
        // `unclosed_quotes_cache` + `line_is_quote_inert` answer cache
        // (which only covered appended lines with no quote-state bytes and
        // full-rescanned every quote-bearing line).
        let hq = self.advance_quotes_scan();
        if hq {
            self.brace_join_active = false;
            return;
        }
        // Join-gate re-scan: reuse the loop-head answer unless the IFS_GLUE
        // insert rewrote the buffer this iteration (`comsub_open || ...` —
        // an open substitution never takes the insert path, and the un-rewritten
        // buffer answer is the loop-head answer by purity). See the comment
        // at the loop-head scan. The insert invalidated the residual
        // checkpoint (rubash#292), so this advance is the rewritten buffer's
        // full scan and re-establishes the checkpoint for the next line.
        if comsub_open || (comsub_state_changed && self.advance_comsub_scan()) {
            self.brace_join_active = false;
            return;
        }
        // A `name=(` compound array assignment keeps reading physical lines
        // until its matching `)` (parse.y; ISSUE #78). rubash#292 plan-B
        // shape (perf8): answered from the compound checkpoint over the
        // mirror, replacing the unconditional whole-buffer rescan per line
        // (perf7 previously gated this on a `=(` byte admission —
        // parse.y:5785-5791 adjacency — which the checkpoint model now
        // subsumes: the opener bytes are carried in the residual state).
        let compound_open = self.advance_compound_scan();
        if compound_open {
            self.brace_join_active = false;
            return;
        }
        // rubash#3229: an extglob pattern group is word-internal, so
        // none of the join gates above can see it — the word reader
        // folds the group into the word even when the pair never
        // closes on the accumulated text (skip_extglob_group has no
        // unclosed marker), and the logical line would be tokenized
        // as complete with the group cut at the newline. GNU
        // read_token_word's matched pair reads across lines
        // (parse.y:5466-5489 -> parse_matched_pair), so while the
        // pair is open the logical line is not finished. The scan is
        // seeded with the parse gate in force at this logical line's
        // start (shopt flips land when a line tokenizes, i.e. after
        // the previous logical line completed — GNU's read-execute
        // cadence); `shopt` lines inside the accumulated text itself
        // are mirrored by the scan.
        if unclosed_extglob_group_line(&self.logical_line, parse_extended_glob()).is_some() {
            self.brace_join_active = false;
            return;
        }
        // GNU parse.y parse_comsub (PST_EOFTOKEN) + print_comsub
        // (parse.y:4632): a `)` on a heredoc header line inside `$(...)`
        // closes the substitution while the still-pending body was gathered
        // from the following input lines, and the substitution text is
        // reprinted with the body inside the closing `)`. Rotate
        // `$(cat <<EOF)\nfoo\nEOF` into `$(cat <<EOF\nfoo\nEOF)` so every
        // downstream consumer sees the GNU reprint order (heredoc7.sub).
        if let Some(rotated) = relocate_comsub_heredoc_paren(&self.logical_line) {
            self.logical_line = rotated;
            // Rotation rewrites the middle of the line: caches invalid.
            self.brace_cache.clear();
            self.param_open_cache = None;
            self.boundary = None;
            self.opener = None;
            self.posix_scan.reset();
            self.heredoc_scan_upto = 0;
            self.heredoc_prefix_present = false;
            self.group_clean = false;
            self.rebuild_comsub_mirror();
        }
        // GNU reads tokens sequentially (parse.y read_token): the reader
        // state feeding reserved_word_acceptable (parse.y:5899) is the state
        // after the tokens BEFORE this logical line — newlines are just
        // whitespace between them. The join loop below re-tokenizes the
        // whole accumulated logical line after each joined physical line,
        // so every retry must replay from the SAME line-start state; the
        // end state of a partial tokenization describes the end of the
        // partial text, not the start of the longer one. Feeding it back
        // made `{)\t: brace ;;` fold after `esac` joined (the previous
        // partial ended with last=esac, so `{` sat in reserved-word
        // position) and swallowed the rest of the function body.
        let mut line_lex_state = self.lexer_parse_state.clone();
        let boundary_taken = self.boundary.take();
        let boundary_was_some = boundary_taken.is_some();

        // rubash#281 resume gate. The blanket rule was "a `}` byte in the
        // appended line refuses the resume" — but the ONLY thing a `}` can
        // change in the already-checkpointed prefix is completing the
        // `{`-arm fold of a still-open brace group (scanner.rs `{` arm:
        // an open group is emitted as a bare `{` Keyword plus body tokens
        // and folds into ONE token in exactly the pass where its matching
        // `}` arrives). Refine the refusal to exactly that case, decided by
        // the same scan the fold itself would run — `skip_brace` from the
        // innermost open `{`, which resumes from the shared BraceScanCache
        // continuation (O(appended tail), rubash#176/#178):
        //   - no bare `{` Keyword in the checkpoint tokens: no pre-offset
        //     opener exists, so no fold can complete — resume is safe;
        //   - the innermost open group's scan says `closed`: this pass
        //     would fold it — refuse, restoring the full re-lex exactly on
        //     fold passes (conservative for heredoc-bearing groups, whose
        //     `{` arm never folds: their scan answer only costs one extra
        //     tail scan);
        //   - not closed (the `}` bytes are quoted, word-glued or inside a
        //     nested construct): braces nest, so while the innermost group
        //     stays open no outer group's depth can return to zero either —
        //     no fold can complete anywhere — resume is safe.
        // GNU anchor: parse.y:3557 read_token reads the input once and
        // never re-lexes consumed text; the blanket `}` refusal was this
        // port's stand-in for "the fold may complete" (nvm.sh -n: 194
        // refused passes re-lexed 1.8MB — 570ms of a 2.2s run — and the
        // fold completes on only a fraction of them).
        let resume_allowed = if !line.contains('}') {
            true
        } else {
            // rubash#1955: the innermost bare `{` of the checkpoint token
            // list is the fold-maintained mirror stored alongside the
            // checkpoint (`innermost_brace_column`), not a fresh
            // `rposition` over the whole list — that scan was Θ(tokens)
            // on every `}`-bearing appended line (the dominant single
            // cost of the defs-wrap shape: ~14s of a ~47s debug run).
            let opener_column = if boundary_taken.is_some() {
                self.innermost_brace_column
            } else {
                None
            };
            match opener_column {
                None => true,
                Some(column) => {
                    let mut probe = Lexer::new_with_cache(
                        &self.logical_line,
                        self.parse_posix,
                        &mut self.brace_cache,
                    );
                    probe.position = column + 1;
                    let closed = probe.skip_brace().closed;
                    !closed
                }
            }
        };
        // Only detach the opener checkpoint when a pass will actually
        // consume it: a tail-resumed pass never revisits the opener (its
        // resume offset is past it), so the stored checkpoint must survive
        // until the fold pass. Detaching unconditionally used to drop it on
        // the first inert appended line and push every fold pass back to
        // the full re-lex.
        let opener_taken = if resume_allowed && boundary_was_some {
            None
        } else {
            self.opener.take()
        };
        let (mut line_tokens, pass_boundary, pass_opener, tail_resumed) = tokenize_with_boundary(
            boundary_taken,
            opener_taken,
            resume_allowed,
            &self.logical_line,
            self.parse_posix,
            &mut line_lex_state,
            &mut self.brace_cache,
            &self.continuation_join_columns,
        );
        // Summary fold BEFORE the join branch moves `line_tokens` into the
        // next boundary checkpoint: a tail-resumed pass extends the previous
        // list (fold only the delta); an opener-resumed pass or a full
        // re-lex rewrites the list from the fold point / line start, so the
        // summary refolds from the open line's start snapshot (the list is
        // byte-identical to a fresh full pass in all three cases).
        let _fold_chars = line_tokens.len() as u64;
        self.fold_pass_tokens(&line_tokens, tail_resumed);
        if let Some(walk) = &mut self.stdin_walk {
            walk.lexed_to_end = true;
        }
        if let Some(updated) =
            line_posix_mode_change(&mut self.posix_scan, &line_tokens, tail_resumed)
        {
            // rubash#1544: never apply the flip here. This pass may sit
            // inside a still-open complete_command (an accumulating brace
            // group re-lexes its earlier lines on every appended line;
            // if/while/case/subshell bodies commit line by line while
            // their unit is open), and GNU reads the whole unit under the
            // mode in effect when the unit STARTED (parse.y read_command
            // / evalstring.c parse_and_execute cadence) — a mid-unit
            // application re-lexed the unit's later lines under the
            // flipped mode (`{\nset -o posix\ntime -p true\n}` reported
            // `time: command not found`). Park the flip; it lands at the
            // commit that closes the unit
            // (`apply_deferred_posix_at_unit_boundary`). A re-scan of an
            // accumulated line re-detects the same flip, so the parked
            // value always tracks the last `set` seen in the unit so far.
            self.deferred_posix = Some(updated);
        }
        // rubash#131: a top-level `shopt -s/-u extglob` executes before the
        // next line parses in GNU's read-execute loop; mirror that for the
        // parse-time gate. Disabled under -n (nothing executes) and after a
        // top-level `set -n` (GNU executes `set -n` and then only parses).
        // `tokenize_depth == 1` is the outermost script tokenization.
        //
        // rubash#3205: like the posix flip above, the flip is PARKED, not
        // applied. This pass may sit inside a still-open complete_command
        // (a multi-line unit re-lexes its earlier lines on every appended
        // line, and its later lines are first lexed while the unit is
        // open), and GNU reads the whole unit under the gate in effect
        // when the unit STARTED (parse.y read_command; parse.y:5466
        // read_token_word consults the read-time extended_glob per
        // token) — the shopt cannot execute until the unit has been read
        // in full. The parked flip lands at the commit that closes the
        // unit (`apply_deferred_extglob_at_unit_boundary`). A re-scan of
        // an accumulated line re-detects the same flip, so the parked
        // value always tracks the last `shopt` seen in the unit so far.
        // `extglob_toggled` still records the effective toggle at
        // detection time (parked value differs from the gate the unit
        // is being read under): token-reuse consumers refuse such
        // groups and take the caller's entry-pinned re-lex instead.
        if parse_execution_expected() && self.extglob_flips_allowed && tokenize_depth == 1 {
            let effect = line_extglob_mode_change(&line_tokens);
            match effect.flip {
                ExtglobFlip::Enable => {
                    if !parse_extended_glob() {
                        self.extglob_toggled = true;
                    }
                    self.deferred_extglob = Some(true);
                }
                ExtglobFlip::Disable => {
                    if parse_extended_glob() {
                        self.extglob_toggled = true;
                    }
                    self.deferred_extglob = Some(false);
                }
                ExtglobFlip::None => {}
            }
            if effect.execution_off {
                self.extglob_flips_allowed = false;
            }
        }
        // Record the whitespace run before each token. Token::column stays a
        // byte offset into the logical line (only the position field is
        // overwritten with the line number below), so consecutive columns
        // recover the exact inter-token spacing for raw arithmetic capture.
        let _gap_tokens = line_tokens.len() as u64;
        // issue #241 admission: the leading_ws capture feeds five consumers
        // (arithmetic_command.rs `(( ))` raw text, arithmetic_for.rs
        // `for ((;;))` parts, case_command.rs's offending-line echo,
        // conditional_command/args_expr.rs's `[[ ]]` body/regexp fragments, and the
        // lexer's own `=~` RHS end decision in record_token, which reads
        // the token stream of the SAME pass), and all five read tokens
        // INSIDE a construct whose opener either contributes literal bytes
        // to the accumulated logical line (`((`, `[[`, `case`) or arrives
        // through per-token alias expansion, where the fold state is the
        // ground truth: fold_pass_tokens has already run for THIS pass (it
        // precedes this capture), so `keyword_stack` holding `esac` proves
        // a case construct is open regardless of how the `case` keyword
        // bytes entered the token stream, and `in_cond_command` (the
        // PST_CONDCMD port) proves the same for `[[`. Every pass that lexes
        // any of those tokens has therefore already appended the opener's
        // line (direct bytes) or folded its opener token (alias-borne), so
        // this gate admits exactly the passes that can ever feed a read
        // site; substring hits over-capture, which is identity for
        // behavior. Under-capture would be a behavior change (adversarial
        // probe: alias-borne `case` + indented offending-line echo lost its
        // four-space indent without the keyword_stack arm — rubash#131
        // reproducer shape). Alias-borne `((` has no feeder-visible state
        // (open_parens is Lexer-internal); the four-shape adversarial
        // matrix (multi-line alias `((` bodies, arith-error raw echoes with
        // multi-space gaps) is byte-identical with the capture disarmed.
        // nvm.sh -n: 5166 capture passes -> 2243 (the `esac` arm holds the
        // capture open across in-case passes whose accumulated line no
        // longer carries the `case` bytes); the capture was 62.8k of
        // the 459k allocations on master (worst per-line allocator after
        // token construction).
        let ws_capture_armed = self.logical_line.contains("((")
            || self.logical_line.contains("[[")
            || self.logical_line.contains("case")
            || self.keyword_stack.contains(&"esac")
            || LexerParseState::cond_command_open(&self.lexer_parse_state);
        if ws_capture_armed {
            let mut previous_end = 0usize;
            for token in line_tokens.iter_mut() {
                let start = token.column.min(self.logical_line.len());
                // Some lexer paths emit tokens whose columns do not advance
                // monotonically through the logical line; skip the gap capture
                // for those instead of slicing an inverted byte range.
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
        // rubash#1955: the join branch below needs only heredoc PRESENCE,
        // which the watermark scan answers over the appended delta alone
        // (presence is a pure `windows(2)` predicate over token kinds).
        // The delimiter structs are computed by the full
        // `heredoc_delimiters` call on the commit path below — once per
        // logical line, against the final source text their operator
        // contexts read (perf21's compute-once, moved to the one path
        // that consumes the Vec).
        let has_heredoc = self.heredoc_present_scan(&line_tokens, tail_resumed);
        // Join forward only on signals the tokens themselves prove: an
        // unclosed reserved-word `{` group (see tokens_open_unclosed_brace_group)
        // or an unterminated `${...}` parameter expansion. The old text-level
        // has_unclosed_brace_group counted `case x in {)`'s pattern brace as a
        // group opener, joining the pattern line to far-away text.
        let brace_group_open = tokens_open_unclosed_brace_group(&line_tokens);
        // Admission + false-answer cache (`param_open_cache`): the scan's
        // only `true` exit is a `${` whose body scan failed, so a `$`-free
        // line admits false outright and a cached false survives a `$`-free
        // appended line (rubash#281/perf4 re-land; GNU anchor: parse.y:3557
        // read_token computes no such rescan — the expansion is consumed
        // with the word that contains it). perf15: the scan itself now runs
        // incrementally from `param_checkpoint` (only the appended tail,
        // plus re-derivation of a still-undecided `${` park), replacing the
        // whole-`logical_line` recollect-and-rescan that every `$`-bearing
        // appended line paid.
        let param_expansion_open = match self.param_open_cache {
            Some(false) if !line.contains('$') => false,
            _ => {
                let value = self.advance_param_scan();
                self.param_open_cache = Some(value);
                value
            }
        };
        let funcheck =
            opens_function_body_after_previous_signature(&self.logical_line, &self.output);
        // rubash#435: GNU parse.y:4904 parse_dparen -> parse.y:4963
        // parse_arith_cmd reads the arithmetic command body through
        // parse_matched_pair (P_ARITH) across physical newlines —
        // read_secondary_line keeps pulling lines while a command-position
        // `((` group is still open. Join the same way: the accumulated
        // logical line ending inside an open `((` group is an incomplete
        // construct, not a command. The walker re-verifies from the text
        // (the `((` byte pair is only the admission prefilter); a dparen
        // join arms no brace fast path because the mid-arith scan has no
        // token checkpoint to resume.
        let dparen_open =
            self.logical_line.contains("((") && dparen_arith_group_open_at_end(&self.logical_line);
        // rubash#463: a word-attached process substitution whose `(...)` body
        // spans physical lines (`echo outer<(` NL `echo inner` NL `)`) is ONE
        // word in GNU (parse.y:5494-5524 read_token_word's shellexp arm +
        // parse_matched_pair's newline-transparent LEX_GTLT body scan,
        // parse.y:4147-4153): read_secondary_line keeps pulling until the
        // matching `)` arrives. The last token of this pass is that word —
        // its scan consumed the `<(`/`>(` introducer and broke at end of
        // line inside the body — so ask its raw span whether the body is
        // still open.
        let procsub_word_open = line_tokens.last().is_some_and(|token| {
            token.kind == TokenKind::Word && word_ends_in_open_process_substitution(&token.raw)
        });
        // rubash#564: the SPACE-SEPARATED form joins too. GNU read_token's
        // procsub check (parse.y:3776-3796) declines to return the `<`/`>`
        // operator when peek_char == '(' and falls into read_token_word —
        // the substitution is ONE word token regardless of what precedes the
        // introducer, and parse_comsub reads its body across physical lines.
        // The old claim that "the parser's procsub target collection bridges
        // the line separators already" is wrong at the reader layer: the
        // logical line commits after the introducer line and the parser sees
        // a bare `<(` (`echo <(echo` NL died with `syntax error near
        // unexpected token `('`). Text-level oracle in the dparen gate's
        // shape (cheap byte admission + span scan), introducer condition the
        // exact complement of the word-attached gate above.
        let procsub_operator_open = (self.logical_line.contains("<(")
            || self.logical_line.contains(">("))
            && line_ends_in_open_operator_process_substitution(&self.logical_line);
        if (brace_group_open
            || param_expansion_open
            || dparen_open
            || procsub_word_open
            || procsub_operator_open)
            && !funcheck
            && !has_heredoc
        {
            // Reaching here proves quotes, command substitutions and
            // compound assignments are all closed: the join stands on the
            // token-level brace-group flag (and/or an open `${...}`, which
            // an inert line cannot close either). Arm the rubash#155 fast
            // path for the next physical line.
            //
            // rubash#281: when the join stands on the brace-group flag
            // ALONE (no open `${...}` — an open expansion means the pass
            // ended inside a word span), the pass ended between tokens and
            // `pass_boundary` is Some: checkpoint its tokens + lexer state
            // so the next pass lexes only the appended tail. The token Vec
            // moves in (the join `return` discards it anyway).
            if brace_group_open {
                // rubash#281: a pass that emitted a bare `{` at a clean
                // between-token boundary re-arms the opener checkpoint (a
                // tail-resumed pass re-emits nothing before its offset and
                // returns None — the stored opener's append-only prefix
                // stays valid). The prefix tokens are the list's head up to
                // the opener, exactly the bytes a fold-pass resume skips
                // re-lexing. If the opener token cannot be located (a
                // capture whose emission point was not the one this list
                // shows), drop the checkpoint: the fold pass falls back to
                // the full re-lex.
                if let Some((brace_offset, state)) = pass_opener {
                    let opener_index = line_tokens.iter().position(|token| {
                        token.kind == TokenKind::Keyword
                            && token.value == "{"
                            && token.column == brace_offset
                    });
                    self.opener = opener_index
                        .map(|index| (brace_offset, line_tokens[..index].to_vec(), state));
                }
            }
            if brace_group_open && !param_expansion_open {
                if let Some(state) = pass_boundary {
                    self.boundary = Some((self.logical_line.len(), line_tokens, state));
                    // rubash#1955: snapshot the fold's last-bare-`{`
                    // mirror for THIS stored list; the resume gate reads
                    // it instead of re-scanning the checkpoint tokens.
                    self.innermost_brace_column = self.fold_brace_column;
                }
            } else if param_expansion_open {
            }
            // rubash#463/#564: a procsub join's pass ended INSIDE a word (the
            // word broke at end of line) or inside an operator-position
            // body, so the tail-resume checkpoint — which only trusts
            // token-boundary ends — must not survive to the longer buffer's
            // pass; a full re-lex is the only sound retry (same reasoning
            // the dparen join documents above).
            if procsub_word_open || procsub_operator_open {
                self.boundary = None;
                self.procsub_word_join_open = true;
            }
            if brace_group_open || param_expansion_open {
                self.brace_join_active = true;
            }
            return;
        }

        // GNU parse.y: a command's reported line is the reader's
        // line_number when its first token was read — the PHYSICAL line
        // the token starts on. A logical line that spans physical lines
        // (brace groups keep their newline separators; backslash-newline
        // continuations are recorded in continuation_join_columns) must
        // therefore stamp each token with its own physical line, not the
        // logical line's start (rubash#411: `readonly RO=1; \`
        // continued onto `RO=2` reports line 2 like GNU, not the
        // flattened line 1).
        if self.logical_line.contains('\n') || !self.continuation_join_columns.is_empty() {
            let joins = &self.continuation_join_columns;
            let logical_line = &self.logical_line;
            let logical_start_line = self.logical_start_line;
            // GNU parse.y line_number is PHYSICAL: one increment per line
            // crossed. The per-token answer "how many newlines precede this
            // token's column" is a prefix count; collecting the newline byte
            // offsets once and binary-searching per token replaces the old
            // per-token prefix re-walk (O(line x tokens) on the accumulated
            // multi-megabyte-capable logical lines) with O(line + tokens x
            // log(line)) — identical counts, byte for byte (nvm.sh -n: the
            // 51 multi-line stamps held ~3 ms of the lextok slice).
            let newline_offsets: Vec<usize> = logical_line
                .match_indices('\n')
                .map(|(offset, _)| offset)
                .filter(|offset| {
                    self.noncounting_logical_offsets
                        .binary_search(offset)
                        .is_err()
                })
                .collect();
            for token in &mut line_tokens {
                let column = token.column.min(logical_line.len());
                token.position = logical_start_line
                    + newline_offsets.partition_point(|&offset| offset < column)
                    + joins.iter().filter(|&&join| join <= column).count();
                // rubash#3028: the token's END line — the same prefix
                // count taken at the token's end column. A join AT the
                // end column counts as crossed: a token whose last byte
                // abuts the join had the backslash-newline inside its
                // own scan (the reader crossed the line before the scan
                // terminated — `foo\<newline>` at EOF finishes the word
                // on line 2), while a token terminated before the join
                // has a delimiter byte in between and ends strictly
                // before it (`foo \<newline>` keeps line 1). This also
                // makes abutting tokens agree: one token's end line is
                // the next token's start line. GNU captures
                // simplecmd_lineno at exactly this point: after the
                // word's scan terminated (parse.y:5849-5851).
                let end_column = column + token.raw.len();
                token.end_position = (logical_start_line
                    + newline_offsets.partition_point(|&offset| offset < end_column)
                    + joins.iter().filter(|&&join| join <= end_column).count())
                .max(token.position);
                // DISCARD-family skips (GNU eval.c:111 — the rest of the
                // current command LIST is abandoned) span the whole logical
                // line; executor skip loops compare this, not `position`,
                // so continuation-joined commands stay comparable.
                token.logical_line = logical_start_line;
            }
        } else {
            for token in &mut line_tokens {
                token.position = self.logical_start_line;
                token.end_position = self.logical_start_line;
                token.logical_line = self.logical_start_line;
            }
        }
        // GNU parse.y push_heredoc (shell.h HEREDOC_MAX 16): the 17th heredoc
        // on one command is a fatal parse error. GNU runs report_syntax_error
        // then exit_shell(EX_BADUSAGE), so the shell dies with status 2 and
        // nothing after the bad command runs. exportfunc1.sub line 14 (18
        // heredocs) relies on that: its golden output has the diagnostic and
        // the sub-shell exits 2, while the parent exportfunc.tests continues.
        //
        // The lexer cannot return an error, so record the fatal condition with
        // its script-relative line and stop tokenizing. `main` converts the
        // recorded flag into the EX_BADUSAGE exit status.
        let delimiters = heredoc_delimiters(&line_tokens, &self.logical_line, self.in_comsub);
        if delimiters.len() > 16 {
            if std::env::var_os("RUBASH_DBG_543").is_some() {
                eprintln!(
                    "DBG543 park at logical_start_line={} delims={} in_comsub={}",
                    self.logical_start_line,
                    delimiters.len(),
                    self.in_comsub
                );
            }
            crate::lexer::record_heredoc_overflow(self.logical_start_line);
            self.overflowed = true;
            return;
        }
        self.output.append(&mut line_tokens);
        // Commit only when the logical line is accepted: the `return`s above
        // discard the partial state so the next, longer retry replays from
        // the same line-start state (see the comment at tokenize_plain).
        self.lexer_parse_state = line_lex_state;
        self.logical_line.clear();
        // The open logical line committed: any held procsub join is closed.
        self.procsub_word_join_open = false;
        self.param_open_cache = None;
        self.boundary = None;
        self.opener = None;
        self.posix_scan.reset();
        self.heredoc_scan_upto = 0;
        self.heredoc_prefix_present = false;
        // Offsets restart for the next logical line: cache invalid. Every
        // residual checkpoint resets to the fresh-scan state (the empty
        // buffer's full scan is `Default`), so the next logical line's
        // first gate call resumes instead of full-scanning (rubash#292;
        // quotes + compound, perf8).
        self.brace_cache.clear();
        self.header_scan_from = 0;
        self.brace_join_active = false;
        // rubash#2309: the compound checkpoint is the one reset that may
        // NOT go back to `initial()` unconditionally. Its case-region
        // state (parse.y:3379/3396 PST_CASEPAT) spans logical lines
        // without holding any join gate open — this commit can sit
        // between `case WORD in` and its first arm line — so when the
        // committed scan ended clean (no park stored: `resume` reached
        // the mirror end, and the end state is not the `forced_closed`
        // terminal), carry the line-boundary state (the snapshot
        // replayed through the line's newline; see
        // `compound_line_boundary_state`) into the next logical line's
        // checkpoint over the cleared mirror. In every other case —
        // parked, forced-closed, or no case open, where the boundary
        // state is observationally the reset — keep today's `initial()`.
        let compound_checkpoint = match self.compound_checkpoint.take() {
            Some(checkpoint)
                if checkpoint.resume == self.comsub_chars.len()
                    && !checkpoint.snapshot.forced_closed
                    && checkpoint.snapshot.case_depth > 0 =>
            {
                CompoundScanCheckpoint {
                    resume: 0,
                    snapshot: continuation::compound_line_boundary_state(&checkpoint.snapshot),
                }
            }
            _ => CompoundScanCheckpoint::initial(),
        };
        self.comsub_chars.clear();
        self.comsub_checkpoint = Some(ComsubScanCheckpoint::initial());
        self.quotes_checkpoint = Some(QuoteScanCheckpoint::initial());
        self.compound_checkpoint = Some(compound_checkpoint);
        self.param_checkpoint = Some(ParamScanCheckpoint::initial());

        for delimiter in delimiters {
            // GNU parse.y:3120-3135 gather_here_documents passes the parser's
            // current line_number to make_here_document for each redirect: the
            // physical line on which the logical command line ended (this
            // line_number is already one past it), advanced by the body lines
            // any earlier heredoc of the same command consumed.  The
            // "here-document at line N" warning reports this gather line, not
            // the `<<` line, so it must travel with the body token.
            let gather_line = self.line_number.saturating_sub(1);
            // Alias reparsing must leave the caller's physical input available:
            // its heredoc body belongs to the outer parse, not this replacement.
            if self.input_origin == InputOrigin::AliasReplacementDeferredHeredoc {
                let body = if delimiter.quoted {
                    QUOTED_HEREDOC_MARKER.to_string()
                } else {
                    String::new()
                };
                let mut token = Token::new(TokenKind::HereDocBody, &body, gather_line);
                // rubash#305: this deferred body never gathers physical
                // lines (the outer parse owns them), so its gathering
                // "ends" on the delimiter line itself.
                token.heredoc_end_line = Some(gather_line);
                self.output.push(token.clone());
                self.fold_token(&token);
                continue;
            }
            self.awaiting_bodies.push(AwaitingHeredocBody {
                delimiter,
                body: String::new(),
                continued_body_line: String::new(),
                gather_line,
            });
        }
        if self.awaiting_bodies.is_empty() {
            self.emit_line_separator();
        }
        // rubash#1544: the committed line may have closed the unit a
        // parked `set -o/+o posix` flip belongs to — land it before the
        // next logical line's first pass.
        self.apply_deferred_posix_at_unit_boundary();
        // rubash#3205: the parked extglob flip lands at the same
        // boundary, under the same guard.
        self.apply_deferred_extglob_at_unit_boundary();
    }
}
