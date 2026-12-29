use super::*;

impl Executor {
    /// The canonical text of one heredoc/herestring redirect entry
    /// (redir.c here_document_to_fd). The form the parser stored decides
    /// the expansion ladder: a typed carrier expands through its
    /// snapshot; a here-string's STORAGE_WORD_PREFIX storage word is
    /// ANSI-C-decoded when it has that form, else word-expanded; a plain
    /// here-string body takes the here-string expansion; a heredoc body
    /// takes the heredoc expansion. A here-string's bytes always end
    /// with a newline — that terminator is what lets a final `read`
    /// still return the last line. Every staging consumer (compound fd
    /// binds, dynamic-fd allocation, /dev/fd materialization) must use
    /// this ladder: feeding the raw stored body to the heredoc
    /// expansion leaks the storage prefix into the delivered stream and
    /// drops the trailing newline (rubash#1867).
    /// Expand one STORAGE_WORD_PREFIX here-string word (the parser's
    /// stored token value) to its final data bytes: ANSI-C decode when
    /// the word kept its textual `$'...'` form, else word expansion.
    /// The result is a byte stream (redir.c here_document_to_fd), so
    /// the field-split transport guard on lexer-decoded `$'...'` blanks
    /// (ANSI_C_IFS_GUARD) must not survive into it — the same
    /// value-boundary strip the redirect-filename path applies
    /// (expand_word.rs, rubash#379); the strip is E400-aware, so a
    /// user-typed literal U+E401 stays data (rubash#735, rubash#1867).
    pub(in crate::executor) fn expand_stored_here_string_word(&mut self, word: &str) -> String {
        let input = decode_ansi_c_quoted_word(word).unwrap_or_else(|| self.expand_word(word));
        // Same final-data boundary as expand_here_string_mut: GNU's expanded
        // redirection word is dequote_string'd (subst.c:4807) before
        // here_document_to_fd writes it, so source-quoting CTLESC
        // introducers must not survive into the stdin byte stream.
        crate::executor::markers::strip_ansi_c_ifs_guard(
            &crate::executor::markers::dequote_ctlesc_pairs_cow(&input),
        )
    }

    pub(in crate::executor) fn expand_heredoc_redirect_text(
        &mut self,
        redirect: &crate::parser::HereDocRedirect,
    ) -> String {
        if redirect.body_carrier.is_some() {
            let mut input = if redirect.here_string {
                self.expand_here_string_mut_from_carrier(&redirect.body_carrier)
            } else {
                self.expand_heredoc_body_mut_from_carrier(&redirect.body_carrier)
            };
            if redirect.here_string {
                input.push('\n');
            }
            return input;
        }
        let body = redirect.body.as_deref().unwrap_or("");
        if redirect.here_string {
            let mut input = if let Some(word) = body.strip_prefix(STORAGE_WORD_PREFIX) {
                self.expand_stored_here_string_word(word)
            } else {
                self.expand_here_string_mut(body)
            };
            input.push('\n');
            input
        } else {
            self.expand_heredoc_body_mut(body)
        }
    }

    /// rubash#2309: classifies `body` (an unquoted heredoc body about to
    /// be expanded) for the first expansion failure in scan order,
    /// mirroring GNU's left-to-right expansion scan of the body word.
    /// On a failure this prints the owning layer's diagnostic, latches
    /// the expansion failure (the redirect is abandoned and the command
    /// fails with status 1 — GNU's expand_word error return propagating
    /// through do_redirections), and returns true; the caller then
    /// substitutes the empty body.
    fn report_heredoc_body_failure(&self, body: &str) -> bool {
        let Some(failure) = self.heredoc_body_first_failure(body) else {
            return false;
        };
        match &failure {
            HeredocBodyFailure::Backquote { text } => {
                // GNU report_error (error.c) line: the line of the
                // command being executed — the heredoc's command line,
                // regardless of which body line the backquote sits on.
                let line = self
                    .shell_state
                    .env_vars
                    .get("__RUBASH_CURRENT_LINE")
                    .and_then(|line| line.parse::<usize>().ok())
                    .unwrap_or(1);
                eprintln!(
                    "{}bad substitution: no closing \"`\" in {}",
                    self.error_prefix_for_line(line),
                    text
                );
            }
            HeredocBodyFailure::Comsub { close, line } => {
                eprintln!(
                    "{}unexpected EOF while looking for matching `{close}'",
                    self.comsub_eof_error_diagnostic(*line)
                );
            }
        }
        self.shell_state.arithmetic_fatal_error.set(true);
        self.shell_state.arithmetic_expansion_error.set(true);
        true
    }

    /// The first construct in a heredoc body whose expansion cannot
    /// complete, in the body's own scan order. Only the constructs the
    /// expansion scan itself delimits are judged: a backquote span
    /// (delimited atomically), a `$(` span (delimited by the comsub
    /// collector, then judged by the close-char verdict scan — the
    /// parse_comsub stand-in), and a `${` span (skipped when closed;
    /// when unterminated it is the parameter layer's own failure and is
    /// NOT claimed here). `$'` opens nothing in a heredoc body — quote
    /// processing does not run there — so it stays literal text, as do
    /// bare quotes.
    fn heredoc_body_first_failure(&self, body: &str) -> Option<HeredocBodyFailure> {
        let current_line = self
            .shell_state
            .env_vars
            .get("__RUBASH_CURRENT_LINE")
            .and_then(|line| line.parse::<usize>().ok())
            .unwrap_or(1);
        // GNU seeds the command-substitution stream of a heredoc body at
        // the body's first line: EOF inside a `$(` reports that base
        // plus the lines consumed WITHIN the extracted substitution
        // text — not the opener's own body line, not the delimiter line
        // (oracle probes: a `$(` on body line 3 of 3 reports the same
        // line as one on body line 1 whose text spans all three).
        let body_first_line = current_line + 1;
        let posix = self
            .shell_state
            .env_vars
            .get("__RUBASH_POSIX_MODE")
            .map(|mode| mode == "1")
            .unwrap_or(false);
        let mut pos = 0usize;
        while pos < body.len() {
            let rest = &body[pos..];
            let Some(ch) = rest.chars().next() else {
                break;
            };
            match ch {
                // A backslash quotes the next character in expansion
                // text: it cannot open a construct.
                '\\' => {
                    pos += 1 + rest[1..].chars().next().map_or(0, |next| next.len_utf8());
                }
                '`' => match heredoc_backquote_span_end(rest) {
                    Some(len) => pos += len,
                    None => {
                        return Some(HeredocBodyFailure::Backquote {
                            text: rest.to_string(),
                        });
                    }
                },
                '$' if rest[1..].starts_with('(') => {
                    // GNU parse.y:4463-4470 + parse.y:4970 (rubash#2930):
                    // a `$((` the arithmetic gate classifies as arithmetic
                    // is an arithmetic expansion, not a command
                    // substitution — its `<<` is a shift operator, so
                    // there is no comsub span for the collector below to
                    // delimit. Skip the whole unit; a subshell-or-list
                    // verdict falls through to the collector unchanged.
                    // `rest[1..]` begins at the `((` opener — exactly the
                    // gate's documented contract.
                    if rest[1..].starts_with("((")
                        && crate::lexer::dollar_double_paren_is_arithmetic(&rest[1..])
                    {
                        let unit_chars: Vec<char> = rest.chars().collect();
                        if let Some(end) =
                            crate::lexer::skip_arith_substitution_corrected(&unit_chars, 3)
                        {
                            pos += rest
                                .char_indices()
                                .nth(end)
                                .map(|(byte, _)| byte)
                                .unwrap_or(rest.len());
                            continue;
                        }
                    }
                    let mut iter = rest[2..].chars().peekable();
                    let (source, closed) =
                        super::embedded_mutations::collect_command_substitution_source_ex(
                            &mut iter,
                            &self.shell_state.aliases,
                        );
                    if closed {
                        pos += 2
                            + (rest[2..].len() - iter.clone().map(|c| c.len_utf8()).sum::<usize>());
                        continue;
                    }
                    // The extracted body runs out: parse_comsub owns the
                    // verdict — the innermost pending construct in the
                    // extracted text names the missing delimiter, at its
                    // own line within that text (the verdict scan's
                    // report_open) or at the text's EOF line.
                    let (close, line) =
                        match crate::lexer::unclosed_input_close_char_posix(&source, posix) {
                            Some(verdict) => {
                                let verdict_line = if verdict.report_open {
                                    verdict.open_line
                                } else {
                                    verdict.eof_line
                                };
                                (verdict.close, body_first_line + verdict_line - 1)
                            }
                            None => (')', body_first_line + source.matches('\n').count()),
                        };
                    return Some(HeredocBodyFailure::Comsub { close, line });
                }
                '$' if rest[1..].starts_with('{') => {
                    let len = heredoc_parameter_span_end(rest, &self.shell_state.aliases)?;
                    pos += len
                }
                _ => pos += ch.len_utf8(),
            }
        }
        None
    }

    /// Expands an unquoted heredoc body like Bash: parameter, command and
    /// arithmetic expansions run in the context of the receiving command.
    /// A dedicated quoted-heredoc marker keeps the body literal without sharing
    /// the compound-assignment transport protocol.
    pub(in crate::executor) fn expand_heredoc_body_mut(&mut self, body: &str) -> String {
        if let Some(pre) = preexpanded_stdin_body(body) {
            return decode_stdin_body_enq(pre);
        }
        let quoted = body.starts_with(crate::lexer::QUOTED_HEREDOC_MARKER);
        let body = strip_unterminated_heredoc_marker(strip_quoted_heredoc_marker(body));
        if quoted {
            return decode_stdin_body_enq(body);
        }
        // comsub-eof6 + rubash#2309: a heredoc body is expanded as a word,
        // so a construct the expansion cannot complete fails HERE, in the
        // expansion layer, with that layer's diagnostic — classified by
        // report_heredoc_body_failure in scan order. (The genuine eof6
        // shape: body `$(seq 10` must not expand to `1`; GNU reports
        // `command substitution: … matching `)'`, leaves foo empty, and
        // the command fails.)
        if self.report_heredoc_body_failure(body) {
            return String::new();
        }
        let prepared = prepare_unquoted_heredoc_expansion(body);
        // rubash#2676: the body is expanded as a word, so install the
        // word-expansion frame every other word entry installs
        // (expand_word.rs, parameter_core.rs). Without a word context
        // the cross-pass site keys are inert (sub_site_key returns
        // None), the applied-assignment memo never engaged for heredoc
        // bodies, and a `${var:=$(...)}` word ran its substitution
        // twice — once when the assignment applied, once when the
        // fragment rendered.
        let _xpass = crate::executor::expand_braced_indices::SubXpassFrame::new();
        let _wctx = crate::executor::expand_braced_indices::WordCtxGuard::new_if_absent();
        let expanded = self.expand_embedded_parameters_mut_with_context(
            &prepared,
            SubstitutionQuoteContext::HereDocument,
        );
        // Same decode boundary as the &self expand_heredoc_body below: the
        // mutable walker's substitution splices re-protect their output, so
        // C0 carriers and payload escapes must restore here or they leak as
        // raw bytes into the heredoc text.
        decode_stdin_body_enq(&decode_command_substitution_payload(
            &restore_command_substitution_output(&expanded),
        ))
    }

    /// Expands a heredoc body from a typed carrier. Returns the body verbatim
    /// if preexpanded; otherwise performs expansion.
    pub(in crate::executor) fn expand_heredoc_body_mut_from_carrier(
        &mut self,
        carrier: &Option<crate::parser::StdinBody>,
    ) -> String {
        match carrier {
            Some(crate::parser::StdinBody::Preexpanded(text)) => decode_stdin_body_enq(text),
            Some(crate::parser::StdinBody::NeedsExpansion(body)) => {
                self.expand_heredoc_body_mut(body)
            }
            None => String::new(),
        }
    }

    pub(in crate::executor) fn expand_heredoc_body_readback(
        &self,
        body: &str,
    ) -> SubstitutionOutput {
        let expanded = self.expand_heredoc_body(body);
        // expand_heredoc_body returns shell text; readback takes raw bytes,
        // so decode marker pairs once instead of re-encoding them.
        SubstitutionOutput::stdin_body(
            crate::executor::substitution_metadata::shell_text_to_raw_bytes(&expanded),
            0,
            SubstitutionQuoteContext::HereDocument,
        )
    }

    /// Readback variant of `expand_heredoc_body_mut_from_carrier`: a
    /// `Preexpanded` carrier is already expanded text (preexpand_command_stdin
    /// ran at the GNU do_redirections point), so it returns verbatim —
    /// expanding again would re-run embedded substitutions and collapse
    /// backslash sequences a second time (e.g. `c\\`<newline>`d` -> `cd`).
    pub(in crate::executor) fn expand_heredoc_body_readback_from_carrier(
        &self,
        carrier: &Option<crate::parser::StdinBody>,
        fallback_body: Option<&str>,
    ) -> SubstitutionOutput {
        match carrier {
            Some(crate::parser::StdinBody::Preexpanded(text)) => {
                return SubstitutionOutput::stdin_body(
                    crate::executor::substitution_metadata::shell_text_to_raw_bytes(
                        &decode_stdin_body_enq(text),
                    ),
                    0,
                    SubstitutionQuoteContext::HereDocument,
                );
            }
            Some(crate::parser::StdinBody::NeedsExpansion(body)) => {
                return self.expand_heredoc_body_readback(body);
            }
            None => {}
        }
        self.expand_heredoc_body_readback(fallback_body.unwrap_or_default())
    }

    pub(in crate::executor) fn expand_heredoc_body(&self, body: &str) -> String {
        if let Some(pre) = preexpanded_stdin_body(body) {
            return decode_stdin_body_enq(pre);
        }
        let quoted = body.starts_with(crate::lexer::QUOTED_HEREDOC_MARKER);
        let body = strip_unterminated_heredoc_marker(strip_quoted_heredoc_marker(body));
        if quoted {
            return decode_stdin_body_enq(body);
        }
        // Same classification as the mut variant above (rubash#2309).
        if self.report_heredoc_body_failure(body) {
            return String::new();
        }
        let expanded =
            self.expand_embedded_parameters_for_heredoc(&prepare_unquoted_heredoc_expansion(body));
        decode_stdin_body_enq(&decode_command_substitution_payload(
            &restore_command_substitution_output(&expanded),
        ))
    }
}
