use super::comsub_scan::{expand_here_string_segments_with, finalize_here_string_expansion};
use super::*;
use crate::executor::markers::STORAGE_WORD_PREFIX;

impl Executor {
    // GNU redir.c:373 (r_reading_string) runs the redirectee word through
    // expand_assignment_string_to_string, and inside that pipeline every
    // single-quoted span is literal data (subst.c:11882-11886 — the '...'
    // body goes to add_quoted_string without consulting the comsub
    // scanner). The parser stores the raw herestring word (span boundaries
    // intact, redirections.rs assign_here_string_redirect_raw), so walk it
    // segment by segment: '...' spans verbatim, "..." spans and unquoted
    // segments through the expansion walker, then a final
    // dequote_string-equivalent carrier decode. Handing the
    // quote-stripped value straight to the comsub walker executed
    // `<<<'a'\''`b`'` and leaked \x17 (rubash#153 n20/n21/n25).
    pub(in crate::executor) fn expand_here_string_mut(&mut self, word: &str) -> String {
        if let Some(pre) = preexpanded_stdin_body(word) {
            return crate::executor::execution_misc::decode_stdin_body_enq(pre);
        }
        // rubash#2676: same word-expansion frame as the heredoc body
        // entry — the here-string word is one word, expanded once.
        // GNU redir.c:373 heredoc_expand expands `r_reading_string` with
        // `expand_assignment_string_to_string` (W_ASSIGNMENT / PF_ASSIGNRHS),
        // so `$*` concatenates under null IFS and `$@` joins with ' '.
        let _xpass = crate::executor::expand_braced_indices::SubXpassFrame::new();
        let _wctx = crate::executor::expand_braced_indices::WordCtxGuard::new_if_absent();
        let expanded = crate::executor::expand_braced_replacement::with_assignment_rhs(|| {
            self.expand_here_string_segments(word)
        });
        // GNU redir.c:373-374 (heredoc_expand): the expanded here-string
        // word is final data — heredoc_write emits it verbatim, and a
        // substitution's output bytes are never re-interpreted
        // (subst.c:7143 command_substitute yields raw stdout bytes). The
        // walker splices substitution output with its backslashes
        // re-protected as PROTECTED_BACKSLASH (0x15); both backslash
        // carriers are Boundary::Output in the marker registry, so this
        // final-value boundary must restore them — the sibling heredoc
        // boundary does it via restore_command_substitution_output
        // (expand_heredoc_body_mut). decode_word_position_carriers alone
        // restores only the quote/dollar carriers, so `<<<"$(<file)"`
        // staged the file's backslashes as raw 0x15 bytes (rubash#1842).
        // rubash#3650: the sibling heredoc boundary decodes the
        // command-substitution payload (U+E319 + hex + `;`) here
        // (expand_heredoc_body_mut); the here-string boundary never did,
        // so a comsub byte the walker re-protected (0x01/0x02/0x05/0x10/0x12
        // — the protect set outside the assignment-carrier set) leaked into
        // the stdin body as transport text and `read`/`mapfile` stored it
        // verbatim, comparing unequal under `[` (whose operands decode the
        // payload). Decode AFTER the carrier restores, like the heredoc: a
        // decoded byte may equal a carrier codepoint (e.g. 0x15) and must
        // not be claimed by the restores. Typed U+E319 data stays safe:
        // the ANSI-C entry E400-escapes it and this decoder skips
        // E400-escaped sentinels (rubash#840).
        // GNU redir.c heredoc_expand returns the expanded word to
        // here_document_to_fd as data after word expansion's final dequote
        // (subst.c:4807 dequote_string strips CTLESC markers). The
        // here-string expansion walker preserves source-quoting markers in
        // the same CTLESC port, so this byte-stream boundary must drop the
        // marker introducers before the body is staged; literal user 0x11
        // bytes entered through source are raw-byte-marker tagged and are
        // not affected (rubash#3816).
        finalize_here_string_expansion(&expanded)
    }

    /// Read-only (`&self`) twin of `expand_here_string_mut` used by
    /// `stdin_string_for_command` (e.g. `cat <<< "3"` inside arithmetic
    /// expansion `$(( ... ))`, rubash#4655). Shares the exact segment walker
    /// and value-boundary marker finalizer so single quotes, double quotes,
    /// ANSI-C quotes, and backslash escapes undergo quote removal identically
    /// to GNU `redir.c:373 heredoc_expand`.
    pub(in crate::executor) fn expand_here_string(&self, word: &str) -> String {
        if let Some(pre) = preexpanded_stdin_body(word) {
            return crate::executor::execution_misc::decode_stdin_body_enq(pre);
        }
        let _xpass = crate::executor::expand_braced_indices::SubXpassFrame::new();
        let _wctx = crate::executor::expand_braced_indices::WordCtxGuard::new_if_absent();
        let expanded = crate::executor::expand_braced_replacement::with_assignment_rhs(|| {
            expand_here_string_segments_with(word, |segment, sink| {
                sink.push_str(&self.expand_embedded_parameters_for_heredoc(segment));
            })
        });
        finalize_here_string_expansion(&expanded)
    }

    fn expand_here_string_segments(&mut self, raw: &str) -> String {
        expand_here_string_segments_with(raw, |segment, sink| {
            // rubash#2676: a here-string word expands at the same
            // do_redirections point as a heredoc body (redir.c:373
            // heredoc_expand, r_reading_string), in the same single
            // left-to-right pass — walk it in order too.
            sink.push_str(&self.expand_embedded_parameters_mut_inner(
                segment,
                SubstitutionQuoteContext::Unquoted,
                true,
                false,
                false,
                false,
                false,
                true,
                false,
                false,
                false,
                false,
            ));
        })
    }

    /// Expands a here-string from a typed carrier. Returns the preexpanded
    /// text if present; otherwise performs expansion.
    pub(in crate::executor) fn expand_here_string_mut_from_carrier(
        &mut self,
        carrier: &Option<crate::parser::StdinBody>,
    ) -> String {
        match carrier {
            Some(crate::parser::StdinBody::Preexpanded(text)) => {
                crate::executor::execution_misc::decode_stdin_body_enq(text)
            }
            Some(crate::parser::StdinBody::NeedsExpansion(word)) => {
                // rubash#1867: preexpand_command_stdin wraps a numbered
                // here-string's STORAGE_WORD_PREFIX body verbatim into a
                // NeedsExpansion carrier (stdin_body_needs_expansion
                // exempts the storage form). The prefix is a parser
                // transport encoding, never data: a carrier still
                // carrying it takes the storage ladder (ANSI-C decode
                // or word expansion), exactly like the un-carried body.
                if let Some(word) = word.strip_prefix(STORAGE_WORD_PREFIX) {
                    self.expand_stored_here_string_word(word)
                } else {
                    self.expand_here_string_mut(word)
                }
            }
            None => String::new(),
        }
    }
}
