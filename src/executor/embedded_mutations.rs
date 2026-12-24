use super::*;
use crate::executor::markers::{ASSIGN_DATA_DQUOTE, CTLESC, DATA_DOLLAR, STORAGE_WORD_PREFIX};
use crate::executor::parameter_core::word_contains_current_shell_command_substitution;

// The quoted-null carrier (GNU subst.c CTLNUL): an empty quoted span
// ('', "", an unset "$e", a no-output "$( : )") in a ${var+word}
// alternate leaves a marker in the expansion so the field splitter can
// keep it as an empty argument (subst.c expand_word_internal adds CTLNUL
// to the word text at 11940-11944 / 11841-11847, and list_string:3181-3186
// keeps a QUOTED_NULL field as an empty argv entry). U+E000/U+E001 are
// taken by the raw-byte and assignment data-quote sentinels; U+E002 free.
pub(crate) const QUOTED_NULL_MARKER: char = crate::executor::markers::QUOTED_NULL_MARKER;

// Whitespace that an expansion produced inside a quoted region of an
// alternate word must survive field splitting (GNU carries CTLESC on
// quoted expansion results); the \x1c prefix marks it for the splitter.
pub(in crate::executor) fn mark_alternate_whitespace(value: &str) -> String {
    let mut marked = String::with_capacity(value.len());
    for ch in value.chars() {
        if matches!(ch, ' ' | '\t' | '\n') {
            marked.push(crate::executor::markers::IFS_GLUE);
        }
        marked.push(ch);
    }
    marked
}

// GNU arrayfunc.c: an associative compound word is expanded with
// expand_assignment_string_to_string / expand_subscript_string (line 652,
// 817, 865), which never field-splits, while indexed elements go through
// expand_words_no_vars (line 610), which does. In preserve_quotes mode the
// walker therefore tags whitespace produced by an expansion in an unquoted
// region: the associative storage pass keeps it glued inside the element
// and the indexed pass re-splits on it. Alternate rhs words keep their
// existing quoted-region marking.
fn expansion_ws_marked(alternate: bool, preserve_quotes: bool, in_double: bool) -> bool {
    (alternate && in_double) || (preserve_quotes && !in_double)
}

// The compound tag must NOT be \x1c: that byte is the IFS-protection
// sentinel (command_prepare.rs mark_literal_ifs_chars /
// strip_ifs_protection_markers), and the assignment-builtin boundary
// strips it before the value reaches storage. U+E309 is disjoint from the
// DATA_* quote sentinels (E301-E308) and survives to split_storage_words,
// where it glues its whitespace into the element word.
pub(crate) const COMPOUND_EXPANSION_WS_TAG: char =
    crate::executor::markers::COMPOUND_EXPANSION_WS_TAG;

pub(in crate::executor) fn mark_expansion_whitespace(value: &str, preserve_quotes: bool) -> String {
    if !preserve_quotes {
        return mark_alternate_whitespace(value);
    }
    let mut marked = String::with_capacity(value.len());
    let mut chars = value.chars().peekable();
    while let Some(ch) = chars.next() {
        // An IFS_GLUE pair is whitespace that was QUOTED inside the
        // expansion result (the alternate-rhs walker's marking, posixexp2
        // 37): it must stay glued — GNU arrayfunc.c:610 expand_words_no_vars
        // field-splits only unquoted expansion whitespace, so
        // `${v:-"a b"}` as a compound element is ONE field (rubash#212).
        // Tag only bare whitespace with the splitting tag.
        if ch == crate::executor::markers::IFS_GLUE {
            marked.push(ch);
            if let Some(next) = chars.next() {
                marked.push(next);
            }
            continue;
        }
        if matches!(ch, ' ' | '\t' | '\n') {
            marked.push(COMPOUND_EXPANSION_WS_TAG);
        }
        marked.push(ch);
    }
    marked
}

impl Executor {
    pub(in crate::executor) fn expand_embedded_parameters_mut(&mut self, word: &str) -> String {
        self.expand_embedded_parameters_mut_with_context(word, SubstitutionQuoteContext::Unquoted)
    }

    /// Unquoted assignment-RHS walk (`v=${1-U},${2-U}`): GNU
    /// subst.c:11862 `add_quoted_string:` passes every parameter-expansion
    /// result through `quote_string` (subst.c:4773), CTLESC-protecting each
    /// character, so the assignment's final dequote
    /// (expand_string_assignment -> dequote_list, subst.c:4388) can never
    /// read expansion bytes as source-word backslash syntax. This mode is
    /// the port: parameter values carry their backslashes as the
    /// ASSIGN_EXPANSION_BACKSLASH marker, and the assignment path restores
    /// them after its final unescape pass (rubash#218 — `v=${1-U}` with
    /// `\\` data collapsed the pair). Source-word escapes still resolve
    /// exactly as before; only expansion-result data is protected.
    ///
    /// rubash#3663: the literal DATA_BACKSLASH carrier the lexer emitted
    /// for a source `\\` is deferred the same way (rubash#3088 pattern):
    /// restoring it in the walker tail handed the assignment path's final
    /// `unescape_remaining_shell_escapes` pass a raw `\` it folded as
    /// source escape syntax, so `x=a\\*e` stored `a*e`. The caller
    /// (`expand_assignment_value_inner`) restores the carrier after its
    /// unescape pass.
    pub(in crate::executor) fn expand_embedded_parameters_assignment_rhs_mut(
        &mut self,
        word: &str,
    ) -> String {
        self.expand_embedded_parameters_mut_inner(
            word,
            SubstitutionQuoteContext::Unquoted,
            false,
            false,
            false,
            true,
            false,
            false,
            false,
            true,
            true,
            false,
        )
    }

    pub(in crate::executor) fn expand_embedded_parameters_mut_with_context(
        &mut self,
        word: &str,
        context: SubstitutionQuoteContext,
    ) -> String {
        let heredoc = matches!(context, SubstitutionQuoteContext::HereDocument);
        // Protection on, restore here (rubash#2210): this entry's callers
        // consume the walker's output as final text, so the walker's own
        // trailing unescape pass must see expansion results protected —
        // the same invariant the assignment-RHS entry documents, with the
        // restore done at this layer instead of by the caller.
        // rubash#2676: the HereDocument context is GNU's single-pass
        // heredoc expansion (redir.c:374), so it walks in order; every
        // other context keeps the pre-scan walk.
        self.expand_embedded_parameters_mut_inner(
            word, context, heredoc, false, false, true, true, heredoc, false, false, true, false,
        )
    }

    pub(in crate::executor) fn expand_embedded_parameters_mut_with_context_preserve_quoted_nulls(
        &mut self,
        word: &str,
        context: SubstitutionQuoteContext,
    ) -> String {
        let heredoc = matches!(context, SubstitutionQuoteContext::HereDocument);
        self.expand_embedded_parameters_mut_inner(
            word, context, heredoc, false, false, true, true, heredoc, false, false, true, true,
        )
    }

    /// Prompt-render walk (expand_prompt_string_mut): the input is
    /// decode_prompt_string's output — synthetic text whose backslash
    /// pairs are the decoder's own quoting (a non-root `\$` is emitted
    /// backslash-quoted so this pass keeps the dollar literal,
    /// parse.y:6586-6592), NOT lexer-cooked word text. The rubash#4195
    /// cooked-word gate therefore stays off for this entry: a raw `\`
    /// here is escape syntax the general `\` arm must resolve, exactly
    /// like the operator-half entry below.
    pub(in crate::executor) fn expand_embedded_parameters_mut_prompt(
        &mut self,
        word: &str,
        context: SubstitutionQuoteContext,
    ) -> String {
        let heredoc = matches!(context, SubstitutionQuoteContext::HereDocument);
        self.expand_embedded_parameters_mut_inner(
            word, context, heredoc, false, false, true, true, heredoc, false, false, false, false,
        )
    }

    /// Operator-word-half walk with deferred restores (rubash#3088):
    /// like `expand_embedded_parameters_mut_with_context` but the
    /// expansion-result backslash carrier (U+E30D) and the literal
    /// DATA_BACKSLASH carrier are NOT restored here. The caller runs one
    /// more unescape pass over the result
    /// (`unescape_parameter_operator_result`) and restores afterwards:
    /// restoring first would hand that pass raw `\` pairs assembled from
    /// expansion data, which it would fold as source escapes — and a
    /// restored literal `\` in front of a value starting with `$` would
    /// fold the same way. GNU subst.c:4773 `quote_string` CTLESC-protects
    /// expansion results; subst.c:4807 `dequote_string` strips only
    /// CTLESC bytes, so assembled data is never re-scanned as escape
    /// syntax.
    pub(in crate::executor) fn expand_embedded_parameters_mut_with_context_no_restore(
        &mut self,
        word: &str,
        context: SubstitutionQuoteContext,
    ) -> String {
        let heredoc = matches!(context, SubstitutionQuoteContext::HereDocument);
        self.expand_embedded_parameters_mut_inner(
            word, context, heredoc, false, false, true, false, heredoc, false, true, false, false,
        )
    }

    // Compound array assignment RHS (`a=( ... )`): GNU defers expansion to
    // the per-word pass (arrayfunc.c:557 expand_compound_array_assignment
    // tokenizes the raw text; each element is then expanded individually),
    // so quote characters produced by an element's quote removal are DATA
    // and are never re-scanned as syntax. Rubash expands the whole `( ... )`
    // body in one pass and re-splits it, which would read a dequoted `"`
    // back as a delimiter. This variant keeps the element quote syntax in
    // the output so the storage tokenizer sees the same quoting GNU's raw
    // tokenization kept (assoc11.sub: ('"' dquote "'" squote) must store
    // the keys " and ').
    pub(in crate::executor) fn expand_compound_assignment_parameters_mut(
        &mut self,
        word: &str,
    ) -> String {
        self.expand_embedded_parameters_mut_inner(
            word,
            SubstitutionQuoteContext::Unquoted,
            false,
            false,
            true,
            false,
            false,
            false,
            false,
            false,
            false,
            false,
        )
    }

    // Alternate-operator rhs (`${var-word}` word half) expansion: the same
    // walker with Unquoted quote removal plus two additions GNU applies to
    // an unquoted word's expansion (subst.c expand_string_for_rhs with
    // quoted == 0): whitespace that was quoted or escaped is marked with
    // the \x1c sentinel so the field splitter keeps it glued to its field
    // (posixexp2 37, more-exp ${B:-"$A"}), and backslash escapes resolve
    // per unquoted-word rules (\$name is a protected literal $ that must
    // NOT expand -- rhs-exp t33/t34 -- while \p drops the backslash,
    // t47). The quote structure stays in the word during the walk, so
    // expansions that happen inside a quoted region see in_double and
    // their own whitespace gets the sentinel too.
    pub(in crate::executor) fn expand_embedded_parameters_alternate_mut(
        &mut self,
        word: &str,
    ) -> String {
        // GNU subst.c:7663 parameter_brace_expand_word hands the
        // `${var op word}` word half back to expand_word_internal,
        // whose scan owns the `<`/`>` process-substitution cases
        // (subst.c:11365-11385 — subst.c:11369 also skips them inside
        // double quotes, which this Unquoted walker's quote state
        // reproduces). An unquoted `<(`/ `>(` in the alternative's own
        // text therefore materializes when — and only when — the arm
        // that expands the alternative is taken
        // (`cat ${foo:-<(echo a)}` -> /dev/fd/N, new-exp1.sub). A `<(`
        // arriving from a variable's value is appended as expansion
        // output below and never re-scanned, so value-borne text stays
        // data. The materializer's quote-aware scan leaves quoted or
        // escaped spans literal, matching the same GNU conditions.
        let word_owned;
        let word = if word.contains("<(") || word.contains(">(") {
            match self.materialize_assignment_process_substitutions(word) {
                Ok(materialized) => {
                    word_owned = materialized;
                    word_owned.as_str()
                }
                Err(_) => word,
            }
        } else {
            word
        };
        self.expand_embedded_parameters_mut_inner(
            word,
            SubstitutionQuoteContext::Unquoted,
            false,
            true,
            false,
            false,
            false,
            false,
            true,
            false,
            false,
            false,
        )
    }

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

    // wide flat parameter list mirrors the upstream bash call shape
    #[allow(clippy::too_many_arguments)]
    fn expand_embedded_parameters_mut_inner(
        &mut self,
        word: &str,
        context: SubstitutionQuoteContext,
        heredoc: bool,
        alternate: bool,
        preserve_quotes: bool,
        protect_rhs_data: bool,
        restore_rhs_data: bool,
        in_order: bool,
        protect_expansion_results: bool,
        defer_data_backslash_restore: bool,
        cooked_word: bool,
        preserve_quoted_nulls: bool,
    ) -> String {
        // rubash#2676: heredoc bodies (and here-string words) expand in
        // GNU's single left-to-right pass (redir.c:374 heredoc_expand ->
        // subst.c expand_string_internal), so an in-order walk must NOT
        // hoist every `${var:=word}` binding ahead of the pass the way
        // the whole-word pre-scan does for ordinary words — the ordered
        // pass applies each fragment's assignment as it reaches the
        // fragment (apply_fragment_assignment_in_order) and renders
        // against the live environment, so in-pass bindings are visible
        // to later fragments in document order. Ordinary words keep the
        // pre-scan: their render pass is `&self` and relies on it.
        if !in_order {
            self.apply_parameter_assignment_expansions_in_word(word);
        }
        let saved_parameter_state = if in_order {
            None
        } else {
            word_contains_current_shell_command_substitution(word).then(|| {
                (
                    self.shell_state.env_vars.clone(),
                    self.shell_state.pipestatus.clone(),
                )
            })
        };
        let expanded = self.expand_embedded_parameters_ordered_mut(
            word,
            saved_parameter_state.as_ref(),
            context,
            heredoc,
            alternate,
            preserve_quotes,
            protect_rhs_data,
            in_order,
            protect_expansion_results,
            cooked_word,
        );
        let expanded = if word.contains("$(") || word.contains('`') {
            if preserve_quotes || matches!(context, SubstitutionQuoteContext::HereDocument) {
                // Compound RHS keeps escape syntax for the storage
                // tokenizer; stripping it here would turn escaped data
                // quotes back into syntax (assoc compound elements).
                expanded
            } else {
                // cow_replace: each restore link borrows when its marker is
                // absent (GNU dequote_string/dequote_escapes walk in place —
                // no copy for marker-free values).
                let unescaped = unescape_remaining_shell_escapes_cow(&expanded);
                let unescaped = crate::executor::markers::cow_replace(&unescaped, "\\\\'", "'");
                let unescaped = crate::executor::markers::cow_replace(&unescaped, "\\'", "'");
                unescaped.into_owned()
            }
        } else {
            expanded
        };
        // rubash#2210: when the walk ran with expansion-result protection
        // and THIS function ran the final unescape pass above, the pass has
        // already skipped the protected backslashes (they rode as the
        // marker, not as `\`), so restore them to real backslashes here.
        // GNU subst.c:4773 quote_string CTLESC-protects every character of
        // a parameter-expansion result merged into a word (subst.c:11862
        // add_quoted_string), and subst.c:4807 dequote_string only strips
        // CTLESC bytes — assembled expansion data is never re-scanned as
        // escape syntax. The assignment-RHS entry keeps restore=false:
        // its caller's own later unescape pass needs the marker alive, and
        // that caller restores it (rubash#218).
        //
        // rubash#2999: the alternate entry also restores here. Its
        // single-quote arm rides literal backslashes as the same marker
        // (protect_rhs_data=false there, so no other carrier can be
        // present), but its consumers — the whole-word `${}` path via the
        // non-mut `expand_word`, the `=` RHS store, the compound store —
        // never restore it, so an unrestored marker would leak into final
        // text. Restoring at this boundary is the exact inverse of that
        // arm: a comsub-suffixed alternate half is re-protected by the
        // enclosing walker's `${` splice (protect_rhs_value) before the
        // enclosing trailing pass, so the fold stays fixed there too.
        let expanded = if restore_rhs_data || alternate {
            crate::executor::markers::restore_bare_sentinels(
                &expanded,
                &[(crate::executor::markers::ASSIGN_EXPANSION_BACKSLASH, "\\")],
            )
        } else {
            expanded
        };
        let restored = restore_protected_replacement_quotes_cow(&expanded);
        let restored = crate::executor::markers::cow_replace(
            &restored,
            crate::executor::markers::DATA_DOLLAR_STR,
            "$",
        );
        let restored = crate::executor::markers::cow_replace(
            &restored,
            crate::executor::markers::DATA_BACKTICK_STR,
            "`",
        );
        // rubash#3088: when the caller defers restores, the literal
        // DATA_BACKSLASH carrier stays alive past this boundary — a
        // restored `\` in front of a value starting with `$` would read
        // as a source escape to the caller's next unescape pass (source
        // `\\` + `$y` with y=`$b` folded to `$b`). The double-quote
        // unescape converts the carrier itself, so it is safe to carry
        // through; the caller restores it after its pass.
        let restored = if defer_data_backslash_restore {
            restored
        } else {
            crate::executor::markers::cow_replace(
                &restored,
                crate::executor::markers::DATA_BACKSLASH_STR,
                "\\",
            )
        };
        let restored = crate::executor::markers::cow_replace(
            &restored,
            crate::executor::markers::PARAM_NAME_END_MARKER_STR,
            "",
        );
        // Quoted-null markers only matter to the alternate field splitter
        // (unquoted_outer_braced_alternate_values); every other consumer
        // (assignment rhs, quoted alternates) drops them like GNU's
        // dequote_list.
        if alternate || preserve_quoted_nulls {
            restored.into_owned()
        } else {
            // E400-aware (rubash#2882): drop only the BARE quoted-null
            // carrier; a typed `$'\uE002'` rides as an E400-escaped pair
            // and is user data, not a quoted null.
            crate::executor::markers::restore_bare_sentinels(
                &restored,
                &[(crate::executor::markers::QUOTED_NULL_MARKER, "")],
            )
        }
    }

    // wide flat parameter list mirrors the upstream bash call shape
    #[allow(clippy::too_many_arguments)]
    fn expand_embedded_parameters_ordered_mut(
        &mut self,
        word: &str,
        saved_parameter_state: Option<&(crate::shell::var_table::VarTable, Vec<(i64, i32)>)>,
        context: SubstitutionQuoteContext,
        heredoc: bool,
        alternate: bool,
        preserve_quotes: bool,
        protect_rhs_data: bool,
        in_order: bool,
        protect_expansion_results: bool,
        cooked_word: bool,
    ) -> String {
        // GNU subst.c:11862 `add_quoted_string:` -> quote_string
        // (subst.c:4773): a parameter-expansion result merged into the word
        // is CTLESC-protected wholesale, so no later pass on the merged word
        // (the assignment-RHS unescape included) can read its bytes as
        // source-word backslash syntax. Assignment-RHS mode ports this by
        // rewriting the value's backslashes to the assignment marker; the
        // caller restores them after its final unescape pass (rubash#218).
        // Command-substitution sites already carry the equivalent
        // PROTECTED_BACKSLASH protection, and $((...)) / $[...] results are
        // numeric text, so neither needs the rewrite.
        //
        // rubash#3088: `protect_expansion_results` is the same protection
        // restricted to expansion-result splices — it does NOT carry the
        // literal-text backslash arms (`protect_rhs_data` gates those too,
        // and turning that flag on for the alternate walker would break
        // its unquoted escape rules: source `\\` must still collapse to
        // one `\`). The alternate walker sets only this flag, so its
        // trailing unescape pass cannot fold a spliced `$y` result while
        // source escapes still resolve exactly as before.
        fn protect_rhs_value(value: &str, protect: bool) -> std::borrow::Cow<'_, str> {
            if protect && value.contains('\\') {
                std::borrow::Cow::Owned(value.replace(
                    '\\',
                    crate::executor::markers::ASSIGN_EXPANSION_BACKSLASH_STR,
                ))
            } else {
                std::borrow::Cow::Borrowed(value)
            }
        }
        let mut output = String::new();
        let mut chars = word.chars().peekable();
        let mut in_double = false;
        // Top-level `${` ordinal for the cross-pass subscript-eval memo —
        // matches the pre-scan counter (SUB_RES_XPASS).
        let mut frag_index = 0usize;
        // rubash#4190: top-level command-substitution ordinal within
        // this word walk, for the occurrence-site mark the comsub arms
        // mint before dispatching their funnel. The &self walker
        // (embedded_parameters.rs) enumerates the same spans in the
        // same order, so one occurrence's two entry faces mint the
        // same ordinal.
        let mut comsub_ordinal = 0u32;
        // Output length when the current double-quoted span opened, for the
        // quoted-null carrier below (alternate mode only).
        let mut dquote_open_len: Option<usize> = None;
        // rubash#2706: a QUOTED_EXPANSION_SITE marker (inserted by the
        // pre-expansion marking pass, command_prepare.rs) flags the
        // next expansion arm — that arm's result span is IFS-protected
        // when the arm completes, the add_quoted_string treatment
        // (subst.c:11862) for a result whose site was quoted. The
        // protection is applied lazily at the top of the next loop
        // iteration (and after the loop), because arms exit through
        // both fall-through and `continue` — by the next iteration the
        // arm's output is complete either way. A marker byte that is
        // the escaped half of an E400 literal-char pair is user data,
        // not a site (prev_literal_escape).
        let mut quoted_site = false;
        let mut quoted_span_start: Option<usize> = None;
        let mut prev_literal_escape = false;

        while let Some(ch) = chars.next() {
            if let Some(span_start) = quoted_span_start.take() {
                if output.len() == span_start {
                    // rubash#4682: an empty quoted expansion anchors its own
                    // empty field when adjacent to an unquoted expansion.
                    output.push(crate::executor::markers::QUOTED_NULL_MARKER);
                } else {
                    let ifs = self.current_ifs();
                    // subst.c:11535/12103-12107 — a word carrying W_SPLITSPACE
                    // (the sentinel an unquoted $*/${*} piece emitted under a
                    // set-null IFS) splits on " ": a quoted-site span's ' ' is
                    // CTLESC-protected data in GNU, so it joins the protected
                    // set exactly like a literal IFS char.
                    let splitspace = crate::executor::markers::contains_split_on_spaces_sentinel(
                        &output[..span_start.min(output.len())],
                    );
                    let ifs = if splitspace {
                        format!("{ifs} ")
                    } else {
                        ifs.to_string()
                    };
                    crate::executor::markers::protect_ifs_chars_in_span(
                        &mut output,
                        span_start,
                        &ifs,
                    );
                    // rubash#4444 follow-up: the span is quoted data, so
                    // its glob metacharacters take CTLESC protection
                    // too — the pathname half of add_quoted_string.
                    crate::executor::markers::protect_glob_chars_in_span(&mut output, span_start);
                }
            }
            let was_literal_escape = prev_literal_escape;
            prev_literal_escape = ch == crate::executor::markers::LITERAL_CHAR_ESCAPE;
            if ch == crate::executor::markers::QUOTED_EXPANSION_SITE && !was_literal_escape {
                quoted_site = true;
                continue;
            }
            // Alternate rhs: quoted chars are CTLESC-protected data in
            // GNU (subst.c:11639-11673 quoted-character path /
            // 11882-11886 add_quoted_string), so ANY IFS char inside a
            // "..." span keeps its split protection — not only
            // whitespace (rubash#4003: `${w:-"a:b"}` under IFS=': ').
            // `$ ` " \ ' stay live syntax / need their own arms below.
            if alternate
                && in_double
                && (matches!(ch, ' ' | '\t' | '\n')
                    || (self.current_ifs().contains(ch)
                        && !matches!(ch, '$' | '`' | '\\' | '"' | '\'')))
            {
                output.push(crate::executor::markers::IFS_GLUE);
                output.push(ch);
                continue;
            }
            // GNU subst.c:11939-11949 (case ' ' of expand_word_internal):
            // a LITERAL ' ' in the word text is CTLESC-protected whenever
            // IFS is set-but-null or the word already carries
            // W_SPLITSPACE, so the deferred split on " "
            // (subst.c:12103-12107) fires only at the $* join bytes and
            // affix/rhs spaces stay glued (`a${0+ $* }b` -> `a X Y` `Z b`,
            // not `a` `X Y` `Z` `b`).
            if alternate
                && !in_double
                && ch == ' '
                && (self
                    .shell_state
                    .env_vars
                    .get("IFS")
                    .is_some_and(|ifs| ifs.is_empty())
                    || crate::executor::markers::contains_split_on_spaces_sentinel(&output))
            {
                output.push(crate::executor::markers::IFS_GLUE);
                output.push(ch);
                continue;
            }
            if ch == crate::executor::markers::DATA_BACKTICK {
                output.push('`');
                continue;
            }

            if ch == crate::lexer::PARAM_NAME_END_MARKER {
                // Lexer quote removal marks where a quote boundary ends an
                // unbraced $name; the name already stopped (the marker is a
                // non-name character) and must not reach the output.
                continue;
            }

            if ch == DATA_DOLLAR {
                output.push('$');
                continue;
            }

            if ch == crate::executor::markers::DATA_SQUOTE {
                // Only command-substitution words cross a later quote-removal
                // pass; ordinary words retain their existing decoding path.
                if word.contains("$(") || word.contains('`') {
                    output.push(crate::executor::markers::DATA_SQUOTE);
                } else {
                    output.push('\'');
                }
                continue;
            }

            if ch == crate::executor::markers::DATA_DQUOTE {
                // Quoted double marks are lexer sentinels; preserve the
                // quote and its expansion context for nested single quotes.
                if matches!(context, SubstitutionQuoteContext::Unquoted) {
                    in_double = !in_double;
                }
                // Compound RHS: emit the data-double-quote carrier the
                // storage tokenizer recognizes instead of a bare quote
                // that would reopen a quoted span during the re-split.
                output.push(if preserve_quotes {
                    ASSIGN_DATA_DQUOTE
                } else {
                    '"'
                });
                continue;
            }

            if ch == ASSIGN_DATA_DQUOTE {
                // DATA_DOUBLE_QUOTE (assignment_expansion.rs): the compound
                // hoist encodes the lexer's \x18 quote sentinels as E302 so
                // they pass through untouched. They still delimit a "..."
                // region for quote-state tracking (GNU parse.y:5305
                // read_token_word keeps the dquote bit on the word), which
                // is what makes `$'` literal inside it (issue #109).
                if matches!(context, SubstitutionQuoteContext::Unquoted) {
                    in_double = !in_double;
                }
                output.push(ch);
                continue;
            }

            // Quotes that survive to expansion belong to parameter-expansion
            // bodies (the lexer keeps `${...}` verbatim). GNU removes them
            // only in unquoted expansions; a double-quoted expansion keeps
            // them in its result (`"${IFS+'}'z}"` -> `'}'z`). Heredoc text
            // treats quotes as data.
            if !heredoc && matches!(context, SubstitutionQuoteContext::Unquoted) && ch == '"' {
                let closing = in_double;
                in_double = !in_double;
                // Compound RHS: keep the element's quote syntax so the
                // storage tokenizer splits on GNU's raw tokens.
                if preserve_quotes {
                    output.push('"');
                    continue;
                }
                // A double-quoted span whose expansion produced nothing is a
                // quoted null: "" and $xxx"" become CTLNUL (subst.c
                // 11841-11847 "What we have is \"\""). Alternate mode only:
                // the marker is consumed by the alternate field splitter.
                if alternate {
                    if closing {
                        if dquote_open_len == Some(output.len()) {
                            output.push(QUOTED_NULL_MARKER);
                        }
                        dquote_open_len = None;
                    } else {
                        dquote_open_len = Some(output.len());
                    }
                }
                continue;
            }

            if !heredoc
                && matches!(context, SubstitutionQuoteContext::Unquoted)
                && ch == '\''
                && !in_double
            {
                if preserve_quotes {
                    // Compound RHS: a single-quoted element is literal text
                    // (GNU tokenizes it before any expansion); keep the
                    // quote characters so the storage tokenizer sees one
                    // word exactly like GNU's raw token stream.
                    output.push('\'');
                    for quoted_ch in chars.by_ref() {
                        output.push(quoted_ch);
                        if quoted_ch == '\'' {
                            break;
                        }
                    }
                    continue;
                }
                let span_start = output.len();
                let mut closed = false;
                for quoted_ch in chars.by_ref() {
                    if quoted_ch == '\'' {
                        closed = true;
                        break;
                    }
                    // Every char of a '...' span is CTLESC-protected
                    // literal data in GNU (subst.c:11882-11886
                    // add_quoted_string), so ANY IFS char — not only
                    // whitespace — keeps its split protection
                    // (rubash#4003: `x${w:-'a:b'}` under IFS=': ' split
                    // to `xa` `b` without it).
                    if alternate
                        && (matches!(quoted_ch, ' ' | '\t' | '\n')
                            || self.current_ifs().contains(quoted_ch))
                    {
                        output.push(crate::executor::markers::IFS_GLUE);
                    }
                    // rubash#2999: the non-mut walker's #2216 twin for
                    // raw single-quoted spans. A span's backslashes are
                    // literal data (GNU subst.c:11882-11886 hands the
                    // whole span to add_quoted_string); in the
                    // protecting walk — and in the alternate walk, whose
                    // word halves face the same trailing unescape pass
                    // (`${x-'a\$b'$(...)}`) — they ride as the carrier
                    // so that pass cannot fold them with the following
                    // data `$`. The carrier restores at the mut_inner
                    // boundary (the ordinary walk when restore_rhs_data,
                    // the alternate walk for its own entry); a
                    // comsub-suffixed alternate half is re-protected by
                    // the enclosing walker's `${` splice before the
                    // enclosing trailing pass. Compound RHS never reaches
                    // this arm (its own branch above keeps the span
                    // verbatim for the storage tokenizer).
                    if (protect_rhs_data || alternate) && quoted_ch == '\\' {
                        output.push(crate::executor::markers::ASSIGN_EXPANSION_BACKSLASH);
                    } else {
                        output.push(quoted_ch);
                    }
                }
                // An empty single-quoted span is a quoted null (subst.c
                // 11940-11944: c = CTLNUL; goto add_character).
                if alternate && closed && output.len() == span_start {
                    output.push(QUOTED_NULL_MARKER);
                }
                continue;
            }

            if ch == '\'' && in_double {
                // GNU parse.y:5305 read_token_word only treats ' as quote
                // syntax at unquoted level; inside a "..." region it is
                // ordinary data. Emit the ANSI-C data-quote marker (the
                // CTLESC-analog used for decoded $'...' quotes, quotes.rs
                // ANSI_C_QUOTE_MARKER) so downstream quote removal can
                // never re-read it as a quote delimiter.
                output.push(crate::lexer::ANSI_C_QUOTE_MARKER);
                continue;
            }

            if ch == '\\' && alternate {
                // Unquoted-word escape rules for the alternate rhs: $, `,
                // \\, " keep their protection; an escaped blank stays out
                // of field splitting; a backslash before any other
                // character is removed (GNU quote removal).
                match chars.peek().copied() {
                    Some('`') => {
                        chars.next();
                        output.push(crate::executor::markers::DATA_BACKTICK);
                        continue;
                    }
                    Some(next @ ('$' | '"')) => {
                        chars.next();
                        if preserve_quotes {
                            // Keep the escape pair verbatim so the storage
                            // tokenizer sees escaped data rather than a
                            // quote/dollar that reopens syntax.
                            output.push('\\');
                        }
                        // The escaped char is CTLESC-quoted data in GNU
                        // (subst.c:11671-11674); glue it when it is an
                        // IFS delimiter (rubash#4003).
                        if self.current_ifs().contains(next) {
                            output.push(crate::executor::markers::IFS_GLUE);
                        }
                        output.push(next);
                        continue;
                    }
                    Some('\\') => {
                        chars.next();
                        if self.current_ifs().contains('\\') {
                            output.push(crate::executor::markers::IFS_GLUE);
                        }
                        output.push('\\');
                        continue;
                    }
                    Some('\'') => {
                        chars.next();
                        if preserve_quotes && !in_double {
                            // Keep \' verbatim: the data quote must not
                            // reopen a single-quoted span in the re-split.
                            output.push('\\');
                            output.push('\'');
                            continue;
                        }
                        if in_double {
                            // GNU dquote rule: a backslash before an
                            // ordinary character is literal data.
                            output.push('\\');
                        }
                        if self.current_ifs().contains('\'') {
                            output.push(crate::executor::markers::IFS_GLUE);
                        }
                        output.push('\'');
                        continue;
                    }
                    Some('\n') | Some('\r') => {
                        chars.next();
                        continue;
                    }
                    Some(ws @ (' ' | '\t')) => {
                        chars.next();
                        output.push(crate::executor::markers::IFS_GLUE);
                        output.push(ws);
                        continue;
                    }
                    Some(other) => {
                        chars.next();
                        if in_double {
                            // GNU dquote rule: a backslash before an
                            // ordinary character is literal data.
                            output.push('\\');
                        } else if matches!(other, '*' | '?' | '[' | '@' | '+' | '!') {
                            // GNU subst.c:11671-11674 (expand_word_internal
                            // backslash branch, unquoted context): the
                            // escaped character is added as CTLESC + c — a
                            // QUOTED literal. quote removal takes the
                            // backslash but the character keeps its quoted
                            // status through field splitting and pathname
                            // expansion (pathexp.c unquoted_glob_pattern_p
                            // skips CTLESC-protected chars), so
                            // ${x:+glob.t\*} yields the literal glob.t* even
                            // when a file matches. Emit the CTLESC port for
                            // the glob-metacharacter class (markers.rs CTLESC
                            // contract); dequote drops it before argv
                            // (glob.rs dequote_pathname / command_prepare
                            // materialize_expanded_command_word).
                            output.push(crate::executor::markers::CTLESC);
                        }
                        // The escaped char is CTLESC-quoted data in GNU —
                        // a NON-BLANK IFS char keeps its split protection
                        // (rubash#4003: `${w:-a\:b}` under IFS=': ' split
                        // to `a` `b` without it). For the glob class the
                        // CTLESC port goes first and the glue second so
                        // the splitter protects the char while the
                        // CTLESC+char pair still dequotes to the literal.
                        if self.current_ifs().contains(other) {
                            output.push(crate::executor::markers::IFS_GLUE);
                        }
                        output.push(other);
                        continue;
                    }
                    None => {}
                }
            }

            if ch == '\\' && preserve_quotes {
                // Compound RHS: GNU keeps every escape pair in the token
                // text until quote removal (parse.y:5368-5397
                // read_token_word; dequote happens in subst.c:4807
                // dequote_word). The storage tokenizer + unquote pass are
                // the same two phases, so copying `\` + next verbatim is
                // the exact port: \\ stays an escaped backslash instead of
                // collapsing to a \ that would glue the next word (assoc11
                // `\\ 5`), and \" / \' / \$ stay data instead of reopening
                // quote or expansion syntax. Newline joins are the only
                // pair GNU removes at read time.
                match chars.peek().copied() {
                    Some('\n') | Some('\r') => {
                        chars.next();
                    }
                    Some(next) => {
                        chars.next();
                        output.push('\\');
                        output.push(next);
                    }
                    None => output.push('\\'),
                }
                continue;
            }

            // rubash#4195: in a protecting walk (protect_rhs_data) over
            // a lexer-cooked word outside heredoc text, a surviving raw
            // `\` before a live expansion introducer is quoted-span
            // DATA — the lexer already resolved every live source
            // escape into its carrier (\$ -> DATA_DOLLAR, \\ ->
            // DATA_BACKSLASH, \" -> DATA_DQUOTE), so a raw pair that
            // reaches this arm with `$` or a backquote after it is the
            // remnant of a '...' span whose delimiters the lexer
            // stripped (`'\'$(pwd)'` cooked to `\$(pwd)`): resolving
            // the pair as escape syntax here eats the backslash AND
            // kills the live syntax byte after it (the substitution
            // expanded away). Skip this arm for those pairs only: the
            // ch != '$' fall-through below emits the
            // ASSIGN_EXPANSION_BACKSLASH carrier (the rubash#2999 arm)
            // and the next byte is then processed as the live syntax
            // it is.
            //
            // rubash#4201: the skip must NOT cover the other pairs.
            // Two raw-text channels reach the same cooked-word entries
            // with genuine escape pairs the arm must resolve: a comsub
            // body's re-lexed word carries its double-quoted spans in
            // escaped form (`"\"q\""` arrives as `\"\\\"q\\\"` — the
            // \" and \\ pairs are the encoding's escapes, and skipping
            // them turned `0"q"` into `0\q\`), and an assignment value
            // spliced in DoubleQuoted context keeps a source-level \`
            // escape (the backquote is DATA there, never a group
            // opener). So: `$` pairs skip in any context (the F5/F7/F8
            // remnants), backquote pairs skip only in Unquoted context
            // (the F6 remnant — a backquote group the span preceded),
            // and every other pair resolves through the arm exactly as
            // before. Only the cooked-word entries set cooked_word:
            // the no-restore entry walks a decoded ${...} operator
            // half — RAW body text whose \" and \$ pairs are genuine
            // escapes this arm must resolve — and heredoc bodies are
            // raw text too (CBSHDOC escapes), so both keep this arm.
            let span_data_pair = cooked_word
                && protect_rhs_data
                && !heredoc
                && match chars.peek().copied() {
                    Some('$') => true,
                    Some('`') => {
                        matches!(context, SubstitutionQuoteContext::Unquoted)
                    }
                    _ => false,
                };
            if ch == '\\' && !span_data_pair {
                if let Some(&next) = chars.peek() {
                    // rubash#2210: inside a double-quoted span a backslash
                    // is special only before the CBSDQUOTE set ($ ` " \
                    // newline, syntax.h:58); before any other character
                    // BOTH bytes are literal data (subst.c:11671-11674's
                    // dquote counterpart — the character is added quoted,
                    // backslash included). The arms below resolve the
                    // escapable set inline; every other pair must reach
                    // the output with its backslash protected, or the
                    // trailing unescape pass in mut_inner would eat it as
                    // if it were unquoted escape syntax. Emit the
                    // DATA_BACKSLASH carrier; mut_inner's tail chain
                    // restores it after that pass.
                    let in_dquote_span = !heredoc
                        && (in_double || matches!(context, SubstitutionQuoteContext::DoubleQuoted));
                    match next {
                        '`' => {
                            chars.next();
                            output.push(crate::executor::markers::DATA_BACKTICK);
                            continue;
                        }
                        // GNU subst.c: backslash before backslash is
                        // consumed, leaving one literal \.  This must
                        // happen before the `\$` check below so that
                        // `\\$var` yields `\<expanded>` rather than
                        // `\$var` (rhs-exp.tests t5/t6). Inside a dquote
                        // span the surviving backslash is itself literal
                        // data: carry it protected (see above), or a
                        // following metacharacter would pair with it in
                        // the trailing pass (`"a\\(b"` -> `a\(b`, not
                        // `a(b`).
                        '\\' => {
                            chars.next();
                            if in_dquote_span {
                                output.push(crate::executor::markers::DATA_BACKSLASH);
                            } else if protect_rhs_data && !heredoc {
                                // rubash#2999: in a protecting walk over a
                                // lexer-cooked word a `\\` pair is literal
                                // single-quote data — the lexer already
                                // resolved every live `\\` escape into
                                // DATA_BACKSLASH, so collapsing the pair
                                // here eats one literal backslash (GNU
                                // subst.c:11882-11886: a single-quoted
                                // span reaches add_quoted_string
                                // CTLESC-protected, never re-scanned as
                                // escape syntax). Carry both backslashes
                                // so the trailing unescape pass cannot
                                // eat them; mut_inner restores the carrier
                                // after that pass. Heredoc text is raw:
                                // `\\` there is live escape syntax
                                // collapsing to one `\`, keep it.
                                //
                                // rubash#4201: this branch was deleted by
                                // the first #4195 round on the theory that
                                // the cooked-word gate subsumed it; that
                                // held only while the gate skipped EVERY
                                // pair. The gate now skips only the
                                // expansion-introducer pairs, so `\\`
                                // reaches this arm again and the branch
                                // is load-bearing once more (`'a\\b'$(x)`
                                // lost a backslash without it).
                                output.push(crate::executor::markers::ASSIGN_EXPANSION_BACKSLASH);
                                output.push(crate::executor::markers::ASSIGN_EXPANSION_BACKSLASH);
                            } else {
                                output.push('\\');
                            }
                            continue;
                        }
                        // A backslash inside a parameter body protects the
                        // next special character (GNU subst.c: the backslash
                        // keeps its escaping meaning before $, `, ", \.
                        // Emit $ and " literally here: by the time the later
                        // unescape pass runs, an unprotected $ has already
                        // opened a parameter expansion (esc6/esc7 probes:
                        // "${v-\$x}" must yield a$x, not drop the $x).
                        '$' => {
                            chars.next();
                            output.push(next);
                            continue;
                        }
                        '"' if !matches!(context, SubstitutionQuoteContext::HereDocument) => {
                            chars.next();
                            output.push(next);
                            continue;
                        }
                        // GNU dquote escape set (subst.c CBSDQUOTE): inside a
                        // "..." region \ only escapes $ ` " \ newline, so \'
                        // is literal backslash + quote data. Emit the
                        // backslash self-escaped (\\) so the later
                        // unescape pass keeps it, and the ' as the ANSI-C
                        // data-quote marker (CTLESC-analog).
                        '\'' if in_double => {
                            chars.next();
                            output.push_str("\\\\");
                            output.push(crate::lexer::ANSI_C_QUOTE_MARKER);
                            continue;
                        }
                        // GNU parse.y:5368-5397 read_token_word: outside
                        // quotes ' is a quoted literal ' - the backslash
                        // is consumed and the quote is DATA (o=${c='q'}
                        // stores 'q'). Emit the ANSI-C data-quote carrier
                        // so downstream quote removal never re-reads it as
                        // a delimiter.
                        '\'' if !matches!(context, SubstitutionQuoteContext::HereDocument) => {
                            chars.next();
                            output.push(crate::lexer::ANSI_C_QUOTE_MARKER);
                            continue;
                        }
                        // rubash#2210: inside a dquote span, a backslash
                        // before a character outside the escapable set is
                        // literal data (CBSDQUOTE) — emit it protected so
                        // the trailing unescape pass keeps both bytes
                        // (`"a\(b"` stays `a\(b`). The newline pair is the
                        // line continuation and keeps the fall-through.
                        _ if in_dquote_span && !matches!(next, '\n' | '\r') => {
                            chars.next();
                            output.push(crate::executor::markers::DATA_BACKSLASH);
                            output.push(next);
                            continue;
                        }
                        // Here-document bodies expand with Q_HERE_DOCUMENT,
                        // where the escape set is CBSHDOC and not CBSDQUOTE
                        // (subst.c:11628; syntax.h slashify_in_here_document
                        // = backslash, backtick, dollar). The double quote is
                        // not special inside an unquoted heredoc body, so a
                        // backslash before one is literal data (heredoc.tests
                        // "echo \""). Fall through to the literal copy.
                        _ => {}
                    }
                }
            }

            if ch == '`' {
                // rubash#4190: this backquote span's occurrence identity
                // within the word — the newlines before the span (the
                // header line offset) and its comsub ordinal. The mark
                // is set at the dispatch below, after the body scan.
                let site_prefix_newlines = word
                    [..word.len() - chars.clone().collect::<String>().len()]
                    .matches('\n')
                    .count();
                let site_ordinal = comsub_ordinal;
                comsub_ordinal += 1;
                if quoted_site {
                    quoted_span_start = Some(output.len());
                    quoted_site = false;
                }
                let mut source = String::new();
                let mut escaped = false;
                let mut closed = false;
                for source_ch in chars.by_ref() {
                    if escaped {
                        if !matches!(source_ch, '$' | '`' | '\\' | '\n' | '\r') {
                            source.push('\\');
                        }
                        source.push(source_ch);
                        escaped = false;
                        continue;
                    }
                    if source_ch == '\\' {
                        escaped = true;
                        continue;
                    }
                    if source_ch == '`' {
                        closed = true;
                        break;
                    }
                    source.push(source_ch);
                }
                if closed {
                    // rubash#1184 f6, layer 2: same ambient backtick window
                    // as the whole-word entries (issue #515) — this arm
                    // cuts and dispatches the backquote body itself, so it
                    // opens the window here. The heredoc route reaches the
                    // typed funnel's unclosed-body pre-check through this
                    // dispatch (context HereDocument).
                    //
                    // rubash#3816: the scanned body can carry bare DATA_*
                    // carriers produced upstream (prepare_unquoted_heredoc_expansion
                    // turns `\``/`\$` into DATA_BACKTICK/DATA_DOLLAR so the
                    // walker scan does not read them as syntax). The whole-word
                    // backtick entry restores those carriers before the re-parse
                    // (decode_backtick_substitution_source); this embedded arm
                    // must do the same. Without the restore the re-parse's
                    // dequote tags a bare carrier byte as a literal source byte
                    // (lexer tagging, #3816), and the argv materialization
                    // restore (which only handles bare carriers) misses it —
                    // a literal backtick then leaks as raw 0x1a (heredoc test).
                    // The walker's scan above already consumed `\` escapes, so
                    // only the carrier restores apply here (no
                    // decode_old_style_backtick_source re-pass).
                    let source = source
                        .replace(crate::executor::markers::DATA_BACKTICK, "`")
                        .replace(crate::executor::markers::CTLESC, "")
                        .replace(crate::executor::markers::DATA_DOLLAR, "$")
                        .replace(crate::executor::markers::PROTECTED_BACKSLASH, "\\");
                    let saved_backtick_context = self.backtick_body_diagnostic.replace(true);
                    self.comsub_site_mark
                        .set(Some(crate::executor::ComsubSiteMark {
                            ordinal: site_ordinal,
                            line_offset: site_prefix_newlines,
                        }));
                    let substitution_output =
                        self.expand_command_substitution_mut_typed_with_context(&source, context);
                    self.backtick_body_diagnostic.set(saved_backtick_context);
                    let expanded =
                        substitution_result_visible_text(&substitution_output.text_lossy());
                    let protected = protect_command_substitution_output(&expanded);
                    if expansion_ws_marked(alternate, preserve_quotes, in_double) {
                        let value = mark_expansion_whitespace(&protected, preserve_quotes);
                        if matches!(context, SubstitutionQuoteContext::HereDocument) {
                            output.push_str(&value.replace(
                                crate::executor::markers::PROTECTED_BACKSLASH,
                                crate::executor::markers::DATA_BACKSLASH_STR,
                            ));
                        } else {
                            output.push_str(&value);
                        }
                    } else if matches!(context, SubstitutionQuoteContext::HereDocument) {
                        output.push_str(&protected.replace(
                            crate::executor::markers::PROTECTED_BACKSLASH,
                            crate::executor::markers::DATA_BACKSLASH_STR,
                        ));
                    } else {
                        output.push_str(&protected);
                    }
                } else {
                    output.push('`');
                    output.push_str(&source);
                }
                continue;
            }

            if ch != '$' {
                // A site marker is only ever emitted immediately before
                // an expansion introducer; a literal char here means the
                // flag has nothing to attach to — drop it.
                quoted_site = false;
                // rubash#2999: the non-mut walker's #2216 twin. A
                // backslash that reaches this fall-through was not
                // consumed as an escape by the arms above — for a
                // lexer-cooked word it is literal data (a
                // single-quoted span's `\`, a trailing backslash). In
                // the protecting walk it rides as the carrier so the
                // trailing unescape pass cannot fold it with the
                // following data `$` (DATA_DOLLAR decodes mid-walk,
                // so the assembled string would otherwise hold a fake
                // `\$` pair); mut_inner restores it after that pass.
                // GNU subst.c:4773/4807: assembled data is never
                // re-scanned as escape syntax.
                if protect_rhs_data && ch == '\\' {
                    output.push(crate::executor::markers::ASSIGN_EXPANSION_BACKSLASH);
                } else {
                    output.push(ch);
                }
                continue;
            }

            // Mirror of the &self walker: QUOTED_EXPANSION_SITE before a
            // `${}` fragment means the lexer saw it inside quotes — GNU's
            // `quoted` bit for the fragment dispatch (rubash#3581).
            let fragment_site_quoted = quoted_site;
            if quoted_site {
                quoted_span_start = Some(output.len());
                quoted_site = false;
            }
            match chars.peek().copied() {
                Some('?') => {
                    chars.next();
                    output.push_str(&self.exit_code.to_string());
                }
                Some('$') => {
                    chars.next();
                    output.push_str(&self.shell_pid_value().to_string());
                }
                Some('!') => {
                    chars.next();
                    output.push_str(&self.last_background_pid_value());
                }
                Some('@') => {
                    chars.next();
                    // GNU subst.c:12054-12153 param_expand `@` case: `$@`
                    // contributes one word-list element per positional
                    // parameter — each element's own whitespace stays
                    // CTLESC-protected while the element BOUNDARIES remain
                    // real separators. Joining first and then marking the
                    // whole value glued the elements into one field
                    // (dollar-at-star9 `Q${q- "$@" }W`); emitting bare
                    // whitespace inside an element split `q r` instead
                    // (`${v- "$@" }` with `set -- p 'q r' r`). Mark each
                    // element's whitespace, then join with the first IFS
                    // character — string_list_dollar_at separates the
                    // positional parameters with $IFS[0] (subst.c:12097),
                    // so under IFS=: the boundary byte is ':' and splits.
                    // string_list_dollar_at separates positional
                    // parameters with a space under PF_ASSIGNRHS, else
                    // with $IFS[0] when IFS is set non-empty, else ' '
                    // (subst.c:2975-3000) — a set-but-empty IFS still
                    // yields ' ' for `$@`.
                    let assign_rhs = self.inside_assignment_rhs.get()
                        || super::expand_braced_replacement::ASSIGNMENT_RHS.with(|f| f.get());
                    // GNU quote_escapes_internal (subst.c:4620-4650):
                    // element whitespace is protected only when IFS is
                    // set-but-null (quote_spaces); unset/non-null IFS leaves
                    // it split-eligible. preserve_quotes keeps its own
                    // compound tag for the storage pass, independent of IFS.
                    let no_split =
                        super::expand_braced_replacement::NO_SPLIT_DOLLAR_STAR.with(|f| f.get());
                    let ifs_first = if assign_rhs || no_split {
                        ' '
                    } else {
                        self.shell_state
                            .env_vars
                            .get("IFS")
                            .and_then(|ifs| ifs.chars().next())
                            .unwrap_or(' ')
                    }
                    .to_string();
                    let quoted_at = in_double
                        || fragment_site_quoted
                        || matches!(
                            context,
                            SubstitutionQuoteContext::DoubleQuoted
                                | SubstitutionQuoteContext::HereDocument
                        );
                    let ifs_is_null = self
                        .shell_state
                        .env_vars
                        .get("IFS")
                        .is_some_and(|ifs| ifs.is_empty());
                    let value = self
                        .shell_state
                        .positional_window()
                        .iter()
                        .map(|element| {
                            let element = protect_rhs_value(
                                element,
                                protect_rhs_data || protect_expansion_results,
                            );
                            // rubash#4441: a here-document body is final
                            // text — no field splitting or storage pass
                            // downstream consumes the whitespace glue, so
                            // marking only leaks the carrier byte into the
                            // text. Other quoted contexts keep the marking
                            // for their splitter/storage consumers.
                            if (quoted_at || (ifs_is_null && !no_split) || preserve_quotes)
                                && !matches!(context, SubstitutionQuoteContext::HereDocument)
                            {
                                std::borrow::Cow::Owned(mark_expansion_whitespace(
                                    &element,
                                    preserve_quotes,
                                ))
                            } else {
                                element
                            }
                        })
                        .collect::<Vec<_>>()
                        .join(&ifs_first);
                    // W_SPLITSPACE (subst.c:11535 → 12103-12107): the
                    // assembled word splits on " " when a piece was
                    // produced under a set-null IFS, independent of later
                    // mid-word IFS binds. Never on the assignment-RHS or
                    // quoted paths — those never split.
                    if ifs_is_null && !assign_rhs && !no_split && !preserve_quotes && !quoted_at {
                        output.push(crate::executor::markers::SPLIT_ON_SPACES_SENTINEL);
                    }
                    output.push_str(&value);
                }
                Some('*') => {
                    chars.next();
                    // Same element model as `@` above, but unquoted `$*`
                    // outside an assignment RHS dispatches to
                    // string_list_dollar_at (Posix interp 888,
                    // subst.c:10662-10670): separator ' ' when IFS is unset
                    // or set-but-null, ifs[0] otherwise. Assignment RHS
                    // takes string_list_dollar_star (subst.c:10612-10660),
                    // where a set-but-empty IFS joins with no separator
                    // (`IFS='' x=$*` concatenates). A QUOTED `$*` (double
                    // quotes or a here-document) always takes
                    // string_list_dollar_star: string_list_pos_params
                    // (subst.c:3040-3056) checks the quoted context BEFORE
                    // the interp-888 dollar_at fall-through, which is
                    // unquoted-only (rubash#4273).
                    let star_assign_rhs = self.inside_assignment_rhs.get()
                        || super::expand_braced_replacement::ASSIGNMENT_RHS.with(|f| f.get());
                    // expand_no_split_dollar_star (subst.c:237,
                    // expand_string_for_pat at subst.c:4518): no-split
                    // contexts take string_list_dollar_star like the
                    // assignment-RHS arm (subst.c:3048, 10612-10660).
                    let star_no_split =
                        super::expand_braced_replacement::NO_SPLIT_DOLLAR_STAR.with(|f| f.get());
                    // Same quoted signal as the `@` arm's quoted_at.
                    let quoted_star = in_double
                        || fragment_site_quoted
                        || matches!(
                            context,
                            SubstitutionQuoteContext::DoubleQuoted
                                | SubstitutionQuoteContext::HereDocument
                        );
                    let dollar_star = star_assign_rhs || star_no_split || quoted_star;
                    let star_ifs_value = self.shell_state.env_vars.get("IFS");
                    let ifs_is_null = star_ifs_value.is_some_and(|ifs| ifs.is_empty());
                    let ifs_first = match star_ifs_value {
                        Some(ifs) => {
                            ifs.chars()
                                .next()
                                .map(|c| c.to_string())
                                .unwrap_or_else(|| {
                                    if dollar_star {
                                        String::new()
                                    } else {
                                        " ".to_string()
                                    }
                                })
                        }
                        None => " ".to_string(),
                    };
                    let value = self
                        .shell_state
                        .positional_window()
                        .iter()
                        .map(|element| {
                            let element = protect_rhs_value(
                                element,
                                protect_rhs_data || protect_expansion_results,
                            );
                            // rubash#4441: same here-document exemption
                            // as the `@` arm above — verbatim elements.
                            if ((ifs_is_null && !star_no_split) || preserve_quotes)
                                && !matches!(context, SubstitutionQuoteContext::HereDocument)
                            {
                                std::borrow::Cow::Owned(mark_expansion_whitespace(
                                    &element,
                                    preserve_quotes,
                                ))
                            } else {
                                element
                            }
                        })
                        .collect::<Vec<_>>()
                        .join(&ifs_first);
                    // W_SPLITSPACE (subst.c:10665-10668 → 11535 → 12103-12107).
                    if ifs_is_null && !dollar_star && !preserve_quotes {
                        output.push(crate::executor::markers::SPLIT_ON_SPACES_SENTINEL);
                    }
                    output.push_str(&value);
                }
                Some('#') => {
                    chars.next();
                    output.push_str(&self.shell_state.positional_window().len().to_string());
                }
                Some('-') => {
                    chars.next();
                    output.push_str(&self.shell_option_flags());
                }
                Some('{') => {
                    chars.next();
                    let this_frag = frag_index;
                    frag_index += 1;
                    // A bad-substitution diagnostic raised while expanding
                    // this fragment must name the whole enclosing word (GNU
                    // subst.c:10278), not the `${...}` span (rubash#758).
                    // A here-document body is runtime text GNU never ran
                    // parse_comsub on — its `$(` spans cite raw
                    // (rubash#3543). When a raw source word is recorded,
                    // the citation is rebuilt from it instead, keeping
                    // quote delimiters and backslashes (rubash#4029).
                    let raw_diag =
                        crate::executor::expand_word::diagnostic_word_for_fragment(this_frag);
                    let diag_word = raw_diag.as_deref().unwrap_or(word);
                    enum BracedFragmentControl {
                        Continue,
                        Break,
                        Done,
                    }
                    let control = crate::executor::expand_word::with_pending_diagnostic_word(
                        diag_word,
                        matches!(context, SubstitutionQuoteContext::HereDocument),
                        || {
                            // GNU param_expand resolves one `${}` expansion once:
                            // memoize array-element fetches for this fragment so a
                            // subscript's side effects run once (AEPV_MEMO).
                            let _memo_frame =
                                crate::executor::expand_braced_indices::AepvMemoFrame::new();
                            // Record this fragment's site (word pointer + `$`
                            // offset) so layered re-checks of the same `${}`
                            // dedup subscript side effects (SUB_RES_XPASS). When
                            // the walked word IS the `${}` fragment being
                            // evaluated (a `${name}` body re-walked inside the
                            // enclosing fragment's site), it inherits that site
                            // instead of re-keying on the synthetic string.
                            let whole_braced = crate::executor::expand_braced_indices::sub_site_active()
                        && crate::executor::parameter_ops::braced_parameter_spans_whole_word(word);
                            let _site_guard = (!whole_braced).then(|| {
                                crate::executor::expand_braced_indices::SubSiteGuard::new(this_frag)
                            });
                            // rubash#2676: in an in-order (heredoc) walk, this
                            // fragment's `$` offset in the word — the in-order
                            // assignment application below derives its quote
                            // state from the word prefix ending here. `chars`
                            // still starts at the `{`, so the `$` sits one byte
                            // before the remaining suffix.
                            let frag_start = in_order.then(|| {
                                let suffix: String = chars.clone().collect();
                                word.len() - suffix.len() - 1
                            });
                            if let Some(value) =
                                self.expand_current_shell_braced_substitution(&mut chars)
                            {
                                let value = protect_rhs_value(
                                    &value,
                                    protect_rhs_data || protect_expansion_results,
                                );
                                if expansion_ws_marked(alternate, preserve_quotes, in_double) {
                                    output.push_str(&mark_expansion_whitespace(
                                        &value,
                                        preserve_quotes,
                                    ));
                                } else {
                                    output.push_str(&value);
                                }
                            } else if self.posix_mode_enabled()
                        // rubash#1109 item 2: the Interp 221 literal-quote
                        // rule applies only above compat 42 — at <= 42 a
                        // single quote inside ${...} quotes again, even in
                        // POSIX mode (GNU parse.y compat gate).
                        && crate::builtins::shopt::compatibility_level(&self.shell_state.env_vars) > 42
                        && (matches!(
                            context,
                            SubstitutionQuoteContext::DoubleQuoted
                                | SubstitutionQuoteContext::HereDocument
                        ) || in_double
                            // The lexer already applied the rule when it
                            // tokenized the word: it early-closed the span
                            // and marked the tail's quote as DATA_SQUOTE,
                            // but stripped the quote context, so the word
                            // arrives Unquoted. That marker immediately
                            // after the in-context close is the lexer's own
                            // boundary decision surfacing in the token —
                            // honor it instead of re-pairing the quotes.
                            || {
                                let remainder: String = chars.clone().collect();
                                matching_parameter_brace_in_context(&remainder, true, true)
                                    .is_some_and(|close| {
                                        remainder.chars().nth(close + 1)
                                            == Some(crate::executor::markers::DATA_SQUOTE)
                                    })
                            }) {
                                let remainder: String = chars.clone().collect();
                                if let Some(close) =
                                    matching_parameter_brace_in_context(&remainder, true, true)
                                {
                                    let consumed = word.len() - remainder.len();
                                    let name = remainder[..close].to_string();
                                    chars = word[consumed + close + 1..].chars().peekable();
                                    if let Some(start) = frag_start {
                                        self.apply_fragment_assignment_in_order(&name, word, start);
                                    }
                                    let fragment_context = if (fragment_site_quoted || in_double)
                                        && matches!(context, SubstitutionQuoteContext::Unquoted)
                                    {
                                        SubstitutionQuoteContext::DoubleQuoted
                                    } else {
                                        context
                                    };
                                    let value = self.expand_with_parameter_env(
                                        saved_parameter_state,
                                        |executor| {
                                            executor.expand_word_mut_with_context(
                                                &format!("${{{name}}}"),
                                                fragment_context,
                                            )
                                        },
                                    );
                                    if self.shell_state.parameter_bad_substitution.get()
                                        || self.no_closing_brace_failure.get()
                                    {
                                        return BracedFragmentControl::Break;
                                    }
                                    let value = protect_rhs_value(
                                        &value,
                                        protect_rhs_data || protect_expansion_results,
                                    );
                                    if expansion_ws_marked(alternate, preserve_quotes, in_double) {
                                        output.push_str(&mark_expansion_whitespace(
                                            &value,
                                            preserve_quotes,
                                        ));
                                    } else {
                                        output.push_str(&value);
                                    }
                                } else {
                                    let (name, terminated) =
                                        collect_braced_parameter_body(&mut chars);
                                    if self.no_closing_brace_verdict(
                                        &name,
                                        terminated,
                                        matches!(
                                            context,
                                            SubstitutionQuoteContext::DoubleQuoted
                                                | SubstitutionQuoteContext::HereDocument
                                        ) || in_double,
                                        &format!("\"{word}\""),
                                    ) {
                                        return BracedFragmentControl::Continue;
                                    }
                                    if let Some(start) = frag_start {
                                        self.apply_fragment_assignment_in_order(&name, word, start);
                                    }
                                    let fragment_context = if (fragment_site_quoted || in_double)
                                        && matches!(context, SubstitutionQuoteContext::Unquoted)
                                    {
                                        SubstitutionQuoteContext::DoubleQuoted
                                    } else {
                                        context
                                    };
                                    let value = self.expand_with_parameter_env(
                                        saved_parameter_state,
                                        |executor| {
                                            executor.expand_word_mut_with_context(
                                                &format!("${{{name}}}"),
                                                fragment_context,
                                            )
                                        },
                                    );
                                    if self.shell_state.parameter_bad_substitution.get()
                                        || self.no_closing_brace_failure.get()
                                    {
                                        return BracedFragmentControl::Break;
                                    }
                                    let value = protect_rhs_value(
                                        &value,
                                        protect_rhs_data || protect_expansion_results,
                                    );
                                    if expansion_ws_marked(alternate, preserve_quotes, in_double) {
                                        output.push_str(&mark_expansion_whitespace(
                                            &value,
                                            preserve_quotes,
                                        ));
                                    } else {
                                        output.push_str(&value);
                                    }
                                }
                            } else {
                                let (name, terminated) = collect_braced_parameter_body(&mut chars);
                                if self.no_closing_brace_verdict(
                                    &name,
                                    terminated,
                                    matches!(
                                        context,
                                        SubstitutionQuoteContext::DoubleQuoted
                                            | SubstitutionQuoteContext::HereDocument
                                    ) || in_double,
                                    &format!("\"{word}\""),
                                ) {
                                    return BracedFragmentControl::Continue;
                                }
                                if let Some(start) = frag_start {
                                    self.apply_fragment_assignment_in_order(&name, word, start);
                                }
                                // rubash#3581: a `${}` fragment inside a `"..."`
                                // span (walker's own in_double, or the lexer's
                                // QUOTED_EXPANSION_SITE marker) is double-quoted
                                // context for the fragment dispatch — without it a
                                // quoted `"${a[*]#...}"` would read the removal
                                // gate's silent branch as if unquoted.
                                let fragment_context = if (fragment_site_quoted || in_double)
                                    && matches!(context, SubstitutionQuoteContext::Unquoted)
                                {
                                    SubstitutionQuoteContext::DoubleQuoted
                                } else {
                                    context
                                };
                                let value = self.expand_with_parameter_env(
                                    saved_parameter_state,
                                    |executor| {
                                        // Propagate the outer quote context so a
                                        // double-quoted "${v:-~}" keeps its quoted
                                        // default-word semantics (no tilde expansion).
                                        // rubash#281: resolve the fragment without
                                        // re-entering the whole pipeline (GNU
                                        // subst.c:11229 expand_word_internal is a
                                        // single pass; its `${` arm runs
                                        // parameter_brace_expand inline).
                                        // GNU param_expand passes `quoted` down to
                                        // parameter_brace_expand_word
                                        // (subst.c:7840-7860): when this fragment
                                        // sits inside a double-quoted region the
                                        // alternate expands under Q_DOUBLE_QUOTES,
                                        // which is also what keeps an unquoted-
                                        // looking `<(`/`>(` inside it literal
                                        // (subst.c:11369 — the procsub cases skip
                                        // double-quoted text, `"${v:-<( )}"`).
                                        executor.expand_braced_parameter_fragment_in_word(
                                            &name,
                                            fragment_context,
                                        )
                                    },
                                );
                                if self.shell_state.parameter_bad_substitution.get()
                                    || self.no_closing_brace_failure.get()
                                {
                                    return BracedFragmentControl::Break;
                                }
                                let value = protect_rhs_value(
                                    &value,
                                    protect_rhs_data || protect_expansion_results,
                                );
                                if expansion_ws_marked(alternate, preserve_quotes, in_double) {
                                    output.push_str(&mark_expansion_whitespace(
                                        &value,
                                        preserve_quotes,
                                    ));
                                } else {
                                    output.push_str(&value);
                                }
                            }
                            BracedFragmentControl::Done
                        },
                    );
                    match control {
                        BracedFragmentControl::Continue => continue,
                        BracedFragmentControl::Break => break,
                        BracedFragmentControl::Done => {}
                    }
                }
                Some('(') => {
                    // rubash#4190: this span's occurrence identity within
                    // the word (see the backquote arm) — one ordinal per
                    // `$(` span, whether the span resolves as arithmetic,
                    // a forced comsub, or a plain comsub; the &self
                    // walker enumerates identically.
                    let site_prefix_newlines = word
                        [..word.len() - chars.clone().collect::<String>().len()]
                        .matches('\n')
                        .count();
                    let site_ordinal = comsub_ordinal;
                    comsub_ordinal += 1;
                    chars.next();
                    if chars.peek().copied() == Some('(') {
                        chars.next();
                        let (expression, matched) =
                            collect_dollar_paren_arithmetic_expansion(&mut chars);
                        if matched {
                            // GNU subst.c:10842-10862: `$((` content is
                            // arithmetic only when the text inside the outer
                            // parens ends in `)` and survives chk_arithsub's
                            // balance check; otherwise the whole construct is
                            // a nested command substitution (`$(( echo ab
                            // cde ) )` runs `( echo ab cde )`).
                            let temp2 = expression.strip_suffix(')').unwrap_or(expression.as_str());
                            let (expression, force_comsub) =
                                if let Some(inner) = temp2.strip_suffix(')') {
                                    if arith_sub_parens_balanced(inner) {
                                        (inner.to_string(), false)
                                    } else {
                                        (format!("({temp2}"), true)
                                    }
                                } else {
                                    (format!("({temp2}"), true)
                                };
                            if force_comsub {
                                // rubash#2677: GNU parses this fallback body
                                // in the substituted child at execution time
                                // (subst.c:10841-10866 LPAREN arm -> comsub;
                                // subst.c:7143 parse_and_execute), never at
                                // read time — the ambient arith-fallback
                                // window lasts through the expansion so a
                                // body parse error is contained (same
                                // pattern as the backtick window, issue
                                // #515), instead of latching a fatal
                                // read-time failure of the enclosing command.
                                let saved_arith_fallback =
                                    self.arith_fallback_comsub_body.replace(true);
                                self.comsub_site_mark
                                    .set(Some(crate::executor::ComsubSiteMark {
                                        ordinal: site_ordinal,
                                        line_offset: site_prefix_newlines,
                                    }));
                                let expanded = self.expand_command_substitution_mut_with_context(
                                    &expression,
                                    context,
                                );
                                self.arith_fallback_comsub_body.set(saved_arith_fallback);
                                let value = protect_command_substitution_output(&expanded);
                                if expansion_ws_marked(alternate, preserve_quotes, in_double) {
                                    output.push_str(&mark_expansion_whitespace(
                                        &value,
                                        preserve_quotes,
                                    ));
                                } else {
                                    output.push_str(&value);
                                }
                            } else if let Some(value) =
                                self.eval_arithmetic_expansion_value(&expression)
                            {
                                let value = value.to_string();
                                if expansion_ws_marked(alternate, preserve_quotes, in_double) {
                                    output.push_str(&mark_expansion_whitespace(
                                        &value,
                                        preserve_quotes,
                                    ));
                                } else {
                                    output.push_str(&value);
                                }
                            } else {
                                let actual_fatal = self
                                    .shell_state
                                    .arithmetic_last_error_category
                                    .take()
                                    .is_some();
                                if self.shell_state.arithmetic_nounset_error.get() {
                                    // GNU expr.c:1524 evalerror under
                                    // `set -u` exits the shell — the
                                    // expansion produced nothing and the
                                    // expression text must NOT fall
                                    // through to the command-substitution
                                    // retry below (`NOPE+1` is not a
                                    // command; probe 2026-10: `set -u;
                                    // echo "x=$((NOPE+1))"` executed it).
                                } else if self.shell_state.arithmetic_nonfatal_error.get() {
                                    // GNU param_expand failed the string
                                    // before evalexp (rubash#533 bad
                                    // substitution): the expansion is
                                    // discarded — no command-substitution
                                    // retry, no further diagnostic. The
                                    // flag drives expand_command_words'
                                    // ExpansionFailure(1) so the list is
                                    // abandoned and the script continues.
                                } else if actual_fatal
                                    || crate::executor::arithmetic::arithmetic_expansion_is_fatal(
                                        &expression,
                                    )
                                {
                                    self.shell_state.arithmetic_fatal_error.set(true);
                                    if !self.shell_state.arithmetic_expansion_error.replace(true) {
                                        // GNU evalexp reports against the
                                        // post-expansion string
                                        // (expand_arith_string ran first);
                                        // the captured eval input echoes
                                        // `$var` values, not literal text.
                                        let eval_input =
                                            self.arithmetic_last_eval_input.borrow().clone();
                                        let display = if eval_input.is_empty() {
                                            expression.as_str()
                                        } else {
                                            eval_input.as_str()
                                        };
                                        if let Some(message) =
                                            crate::executor::arithmetic::arithmetic_error_message(
                                                display,
                                                true,
                                                &self.shell_state.env_vars,
                                            )
                                        {
                                            eprintln!("{}{}", self.error_prefix(), message);
                                        }
                                    }
                                } else {
                                    // rubash#2715: the classification
                                    // above is final (subst.c:10842-10862
                                    // decides arithmetic vs comsub BEFORE
                                    // expansion, on paren balance alone).
                                    // An evalexp failure on the spliced
                                    // text is expand_wdesc_error — the
                                    // expansion is discarded with the
                                    // arithmetic diagnostic, and the
                                    // spliced text is NEVER executed as
                                    // commands (the old retry here ran
                                    // `;`-spliced text and produced
                                    // `3: command not found`).
                                    self.shell_state.arithmetic_nonfatal_error.set(true);
                                    if !self.shell_state.arithmetic_expansion_error.replace(true) {
                                        let eval_input =
                                            self.arithmetic_last_eval_input.borrow().clone();
                                        let display = if eval_input.is_empty() {
                                            expression.as_str()
                                        } else {
                                            eval_input.as_str()
                                        };
                                        if let Some(message) =
                                            crate::executor::arithmetic::arithmetic_error_message(
                                                display,
                                                true,
                                                &self.shell_state.env_vars,
                                            )
                                        {
                                            eprintln!("{}{}", self.error_prefix(), message);
                                        }
                                    }
                                }
                            }
                        } else {
                            output.push_str("$((");
                            output.push_str(&expression);
                        }
                        continue;
                    }

                    let (source, closed) = collect_command_substitution_source_ex(
                        &mut chars,
                        &self.shell_state.aliases,
                    );
                    if !closed {
                        // GNU parse.y parse_comsub: an unclosed `$(` reports
                        // `unexpected EOF` and the expansion fails, aborting
                        // the command while the script continues (braces.tests
                        // "${a+'$('\'}"). parser_error (error.c:300) uses
                        // yy_input_name()=="command substitution" and the
                        // inherited line_number — command_substitute re-parses
                        // the extracted body through parse_and_execute
                        // (subst.c:7413) with no SEVAL_RESETLINE, so the base
                        // is the script's line_number at expansion minus one
                        // (evalstring.c:345 line_number--); the body's own
                        // lines plus its EOF read then push it to
                        // current + body_lines + 1. Measured on GNU 5.3.20:
                        // "${a+'$('\'}" at line N reports N+2 for a one-line
                        // body, N+3 for a two-line body (rubash#3605 class B,
                        // run-braces).
                        let eof_line = self
                            .shell_state
                            .env_vars
                            .get("__RUBASH_CURRENT_LINE")
                            .and_then(|line| line.parse::<usize>().ok())
                            .unwrap_or(1)
                            + source.lines().count()
                            + 1;
                        eprintln!(
                            "{}unexpected EOF while looking for matching `)'",
                            self.comsub_eof_error_diagnostic(eof_line)
                        );
                        self.shell_state.arithmetic_fatal_error.set(true);
                        self.shell_state.arithmetic_expansion_error.set(true);
                        continue;
                    }
                    self.comsub_site_mark
                        .set(Some(crate::executor::ComsubSiteMark {
                            ordinal: site_ordinal,
                            line_offset: site_prefix_newlines,
                        }));
                    let value =
                        protect_command_substitution_output(&substitution_result_visible_text(
                            &self.expand_command_substitution_mut_with_context(&source, context),
                        ));
                    if expansion_ws_marked(alternate, preserve_quotes, in_double) {
                        output.push_str(&mark_expansion_whitespace(&value, preserve_quotes));
                    } else {
                        output.push_str(&value);
                    }
                }
                Some('[') => {
                    chars.next();
                    // rubash#2441: in_double marks a raw-text walk
                    // inside a double-quoted segment — the collector
                    // then runs segment-bounded (a raw `"` truncates
                    // the string the extraction sees, subst.c:1014
                    // skip_double_quoted).
                    let (expression, matched) =
                        collect_dollar_bracket_arithmetic_expansion(&mut chars, in_double);
                    if matched {
                        if let Some(value) = self.eval_arithmetic_expansion_value(&expression) {
                            let value = value.to_string();
                            if expansion_ws_marked(alternate, preserve_quotes, in_double) {
                                output
                                    .push_str(&mark_expansion_whitespace(&value, preserve_quotes));
                            } else {
                                output.push_str(&value);
                            }
                        } else {
                            // GNU subst.c: `$[` is unambiguous arithmetic
                            // (no `$(` comsub fallback like `$((`). An eval
                            // error is a word-expansion failure — expr.c
                            // evalerror DISCARDs the command, so the echo
                            // never runs (errors.tests line 286).
                            if self
                                .shell_state
                                .arithmetic_last_error_category
                                .take()
                                .is_some()
                            {
                                self.shell_state.arithmetic_fatal_error.set(true);
                            }
                            if !self.shell_state.arithmetic_expansion_error.replace(true) {
                                // GNU evalexp reports against the
                                // post-expansion string (expand_arith_string
                                // ran first).
                                let eval_input = self.arithmetic_last_eval_input.borrow().clone();
                                let display = if eval_input.is_empty() {
                                    expression.as_str()
                                } else {
                                    eval_input.as_str()
                                };
                                if let Some(message) =
                                    crate::executor::arithmetic::arithmetic_error_message(
                                        display,
                                        true,
                                        &self.shell_state.env_vars,
                                    )
                                {
                                    eprintln!("{}{}", self.error_prefix(), message);
                                }
                            }
                        }
                    } else {
                        // rubash#2441: extraction found no closing `]`
                        // in the string handed to this expansion level —
                        // GNU reports `bad substitution: no closing `]'`
                        // and discards the command (subst.c
                        // extract_delimited_string failure site). A
                        // heredoc walk names the whole body; any other
                        // walk names its string through the failing span.
                        let string = if heredoc {
                            word.to_string()
                        } else {
                            let tail: String = chars.clone().collect();
                            dollar_bracket_no_closing_string(word, &expression, &tail)
                        };
                        self.no_closing_bracket_verdict(&string);
                    }
                }
                Some(first) if first.is_ascii_digit() => {
                    chars.next();
                    let index = first.to_digit(10).unwrap_or(0) as usize;
                    if index == 0 {
                        let value = self.script_name_value();
                        let value = protect_rhs_value(
                            &value,
                            protect_rhs_data || protect_expansion_results,
                        );
                        if expansion_ws_marked(alternate, preserve_quotes, in_double) {
                            output.push_str(&mark_expansion_whitespace(&value, preserve_quotes));
                        } else {
                            output.push_str(&value);
                        }
                    } else {
                        let value = self
                            .shell_state
                            .positional_window()
                            .get(index - 1)
                            .map(String::as_str)
                            .unwrap_or("");
                        let value =
                            protect_rhs_value(value, protect_rhs_data || protect_expansion_results);
                        if expansion_ws_marked(alternate, preserve_quotes, in_double) {
                            output.push_str(&mark_expansion_whitespace(&value, preserve_quotes));
                        } else {
                            output.push_str(&value);
                        }
                    }
                }
                Some(first) if is_shell_name_start(first) => {
                    let mut name = String::new();
                    while let Some(name_ch) = chars.peek().copied() {
                        if !is_shell_name_char(name_ch) {
                            break;
                        }
                        chars.next();
                        name.push(name_ch);
                    }
                    if let Some(value) =
                        self.expand_with_parameter_env(saved_parameter_state, |executor| {
                            executor.dynamic_parameter_value(&name).or_else(|| {
                                executor
                                    .shell_variable_value(&name)
                                    .or_else(|| executor.session_env_var_exact(&name))
                            })
                        })
                    {
                        // A stored value's QUOTED_NULL_MARKER is field data,
                        // never an anchor (GNU subst.c:8090 verbatim value
                        // read + remove_quoted_nulls at field assembly):
                        // `S $n T` with n=' ␂ ' yields `S`,`T`, not `S <E002> T`.
                        let value = shell_safe_value(&value);
                        let value =
                            crate::executor::parameter_words::dequote_stored_parameter_value(value);
                        let value = protect_rhs_value(
                            &value,
                            protect_rhs_data || protect_expansion_results,
                        );
                        if expansion_ws_marked(alternate, preserve_quotes, in_double) {
                            output.push_str(&mark_expansion_whitespace(&value, preserve_quotes));
                        } else {
                            output.push_str(&value);
                        }
                    }
                }
                // GNU subst.c: `$'...'` is a self-contained ANSI-C quoted
                // string. Consuming only the `$` and the opening quote would
                // leave the closing quote for the single-quoted span pass
                // below, which then swallows the rest of the word (unicode1.sub
                // array elements: `A=([k]=$'\001')` stored `$'\001`).
                // Decode the span here, the way the lexer does for whole words.
                //
                // Heredoc exception: GNU does NOT expand `$'...'` in
                // here-documents (subst.c heredoc_expand calls
                // expand_string_to_string with Q_HERE_DOCUMENT, and
                // param_expand has no case for `'` — `$'` falls through to
                // the default variable-name lookup, which rejects `'` and
                // outputs `$` literally, then `'` is a literal character).
                // nquote5.sub: `od -c <<EOF` with body `a$'\01'b` must keep
                // the literal text `a$'\01'b`, not decode to `a\001b`.
                Some('\'') if heredoc => {
                    chars.next();
                    output.push('$');
                    output.push('\'');
                    // Copy the ANSI-C quoted body verbatim (no decode).
                    let mut escaped = false;
                    for quoted_ch in chars.by_ref() {
                        if escaped {
                            output.push('\\');
                            output.push(quoted_ch);
                            escaped = false;
                            continue;
                        }
                        if quoted_ch == '\\' {
                            escaped = true;
                            continue;
                        }
                        if quoted_ch == '\'' {
                            output.push('\'');
                            break;
                        }
                        output.push(quoted_ch);
                    }
                    if escaped {
                        output.push('\\');
                    }
                }
                Some('\'') => {
                    chars.next();
                    if in_double {
                        // GNU parse.y:5546-5566 read_token_word dispatches
                        // $'...' to ansiexpand only at unquoted token level;
                        // inside a "..." region $ is not an expansion
                        // introducer before ' and the ' is data. Emit the $
                        // self-escaped (\$ = literal $ for the later
                        // unescape pass) and the ' as the ANSI-C data-quote
                        // marker (CTLESC-analog), then keep processing the
                        // region normally so `"$'a$y'"` still expands $y
                        // (issue #109 class).
                        output.push_str("\\$");
                        output.push(crate::lexer::ANSI_C_QUOTE_MARKER);
                    } else {
                        let mut quoted = String::new();
                        let mut escaped = false;
                        let mut closed = false;
                        for quoted_ch in chars.by_ref() {
                            if escaped {
                                quoted.push('\\');
                                quoted.push(quoted_ch);
                                escaped = false;
                                continue;
                            }
                            if quoted_ch == '\\' {
                                escaped = true;
                                continue;
                            }
                            if quoted_ch == '\'' {
                                closed = true;
                                break;
                            }
                            quoted.push(quoted_ch);
                        }
                        if escaped {
                            quoted.push('\\');
                        }
                        if closed {
                            let decoded = crate::lexer::decode_ansi_c_quoted(&quoted);
                            if decoded.is_empty() {
                                // GNU parse.y:5566 wraps the ansiexpand result in
                                // sh_single_quote, so $'' stays a QUOTED empty
                                // word: `x=($'')` stores an empty element and
                                // `echo a$''b` still yields `ab` after quote
                                // removal. Emit a quoted-empty token so the word
                                // is not dropped from the word list (issue #109
                                // class: decoded $'...' array elements).
                                output.push_str("\"\"");
                            } else if alternate {
                                for ch in decoded.chars() {
                                    if matches!(ch, ' ' | '\t' | '\n') {
                                        output.push(crate::executor::markers::IFS_GLUE);
                                    }
                                    output.push(ch);
                                }
                            } else if decoded
                                .chars()
                                // GNU subst.c keeps a quoted span one word even when
                                // it decodes to whitespace, so re-quote the decoded
                                // value when it would otherwise be field-split
                                // (A=( $'n\nl' ) is one element, not `n` and `l`).
                                // ASCII whitespace here, not char::is_whitespace:
                                // StorageWordIter splits on is_ascii_whitespace,
                                // which includes form feed (unicode1.sub
                                // [0x000c]=$'\f' stored an empty element), while
                                // char::is_whitespace would additionally hide
                                // non-ASCII space separators we must not quote.
                                .any(|ch| ch.is_ascii_whitespace() || ch == '\x0b')
                            {
                                // When the expansion context is already
                                // double-quoted (e.g. `"${var:-$'\t'}"`), the
                                // outer quotes already protect the decoded value
                                // from field splitting. Use the \x1c whitespace
                                // sentinel instead of wrapping in synthetic
                                // double quotes, which would leak literal `"`
                                // into the output (nquote.tests: `"${mytab:-$'\t'}"`
                                // must yield a bare tab, not `"^I"`).
                                if matches!(context, SubstitutionQuoteContext::DoubleQuoted) {
                                    for ch in decoded.chars() {
                                        if matches!(ch, ' ' | '\t' | '\n') {
                                            output.push(crate::executor::markers::IFS_GLUE);
                                        }
                                        output.push(ch);
                                    }
                                } else {
                                    output.push('"');
                                    for ch in decoded.chars() {
                                        match ch {
                                            '\\' => output.push_str("\\\\"),
                                            '"' => output.push_str("\\\""),
                                            '$' => output.push_str("\\$"),
                                            '`' => output.push_str("\\`"),
                                            _ => output.push(ch),
                                        }
                                    }
                                    output.push('"');
                                }
                            } else if preserve_quotes {
                                // GNU parse.y:5564-5571 read_token_word: the
                                // ansiexpand result is re-wrapped with
                                // sh_single_quote, so the decoded bytes stay a
                                // QUOTED span through the single quote-removal
                                // pass (arrayfunc.c:610 expand_words_no_vars).
                                // Emitting them raw left them in an unquoted
                                // region of the storage token, whose bare `\x`
                                // escape decode then ate the literal
                                // backslashes (`A=([0]=$'\[\e[33m\]Z')` stored
                                // `[<ESC>[33m]Z`, rubash#288). E010/E011
                                // tagging keeps decoded quotes from closing
                                // the synthetic span.
                                output.push('\'');
                                output.push_str(
                                    &crate::lexer::escape_decoded_ansi_c_quotes_unprotected(
                                        &decoded,
                                    ),
                                );
                                output.push('\'');
                            } else {
                                // Tag decoded quotes with E010/E011 markers so
                                // downstream quote removal (remove_shell_quotes in
                                // append_array_value) treats them as data, not
                                // syntax operators. Without this, `$'a"b'` decodes
                                // to `a"b` and the bare `"` is stripped when stored
                                // in an array (issue #109).
                                output.push_str(&crate::lexer::escape_decoded_ansi_c_quotes(
                                    &decoded,
                                ));
                            }
                        } else {
                            output.push('$');
                            output.push('\'');
                            output.push_str(&quoted);
                        }
                    }
                }
                Some('"')
                    if !heredoc
                        && !in_double
                        && matches!(context, SubstitutionQuoteContext::Unquoted) =>
                {
                    chars.next();
                    // rubash#3086: `$"..."` locale string — the mutable
                    // walker's twin of the `&self` walker's arm in
                    // embedded_parameters.rs (GNU subst.c:4133
                    // expand_string_dollar_quote; subst.c:1639): consume
                    // the dollar as quote syntax and open a double-quoted
                    // span exactly like this walker's bare `"` arm,
                    // including compound quote retention and the
                    // alternate-mode quoted-null bookkeeping. Inside an
                    // open span, in heredocs, and in quoted contexts the
                    // `$` stays literal via the fall-through below.
                    in_double = true;
                    if preserve_quotes {
                        output.push('"');
                    } else if alternate {
                        dquote_open_len = Some(output.len());
                    }
                }
                Some(other) => {
                    chars.next();
                    output.push('$');
                    output.push(other);
                }
                None => output.push('$'),
            }
            // GNU arrayfunc.c:1353 array_expand_index -> evalexp evaluates
            // subscript arithmetic against the live environment, so a write
            // (`${a[$((i++))]}`) is visible to the very next fragment of the
            // same word. The `&self` subscript evaluators queue theirs
            // through PENDING_SUBSCRIPT_WRITES; flush them here so the
            // left-to-right order holds inside this mutable walk.
            self.apply_pending_subscript_writes();
        }

        // rubash#2706: close out a quoted-site span that ran to the
        // end of the word (the loop-top close only fires when another
        // character follows the expansion).
        if let Some(span_start) = quoted_span_start.take() {
            if output.len() == span_start {
                output.push(crate::executor::markers::QUOTED_NULL_MARKER);
            } else {
                let ifs = self.current_ifs();
                // subst.c:11535/12103-12107 — a word carrying W_SPLITSPACE
                // (the sentinel an unquoted $*/${*} piece emitted under a
                // set-null IFS) splits on " ": a quoted-site span's ' ' is
                // CTLESC-protected data in GNU, so it joins the protected
                // set exactly like a literal IFS char.
                let splitspace = crate::executor::markers::contains_split_on_spaces_sentinel(
                    &output[..span_start.min(output.len())],
                );
                let ifs = if splitspace {
                    format!("{ifs} ")
                } else {
                    ifs.to_string()
                };
                crate::executor::markers::protect_ifs_chars_in_span(&mut output, span_start, &ifs);
                // rubash#4444 follow-up: glob half, as at the loop-top
                // close above.
                crate::executor::markers::protect_glob_chars_in_span(&mut output, span_start);
            }
        }

        output
    }

    fn expand_with_parameter_env<T>(
        &mut self,
        saved_parameter_state: Option<&(crate::shell::var_table::VarTable, Vec<(i64, i32)>)>,
        expand: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let Some((saved_parameter_env, saved_parameter_pipestatus)) = saved_parameter_state else {
            return expand(self);
        };

        let current_env =
            std::mem::replace(&mut self.shell_state.env_vars, saved_parameter_env.clone());
        let current_pipestatus = std::mem::replace(
            &mut self.shell_state.pipestatus,
            saved_parameter_pipestatus.clone(),
        );
        let expanded = expand(self);
        self.shell_state.env_vars = current_env;
        self.shell_state.pipestatus = current_pipestatus;
        expanded
    }

    pub(in crate::executor) fn expand_current_shell_braced_substitution(
        &mut self,
        chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    ) -> Option<String> {
        let pipe_output = chars.peek().copied() == Some('|');
        if pipe_output {
            chars.next();
        } else if !chars.peek().is_some_and(|ch| ch.is_whitespace()) {
            return None;
        }

        // GNU parse.y:4451 parse_comsub parses the funsub body with the
        // real parser (yyparse, DOLBRACE), so the closing `}` must be a
        // LONE WORD in command position (parse.y:3465-3468
        // special_case_tokens + reserved_word_acceptable): after `;`, `&`,
        // `|`, a newline, or a closed `{ }`/`( )` command construct, and
        // with a word-breaking char or end of input following. A `}` inside
        // a word (`\"}` in `${ echo \"}\"; }`, `a}b`, `x=}`) is word text,
        // and a `{` opens a brace group only in command position. Same
        // term model as continuation.rs's funsub delimiter and
        // extract_funsub_body.
        let mut depth = 1usize;
        let mut source = String::new();
        let mut single = false;
        let mut double = false;
        let mut escaped = false;
        let mut closed = false;
        let mut term = true;
        let mut paren_depth = 0usize;
        // Shell_getc token-boundary state for `#` comment recognition
        // (parse.y:3631-3645): true at the body start and after a blank,
        // newline, or operator (`;` `&` `|` `(` `)` `<` `>`); false inside
        // a word. `term` above answers a different question (is `}` a
        // group closer here) — after `echo hi ` it is false while a `#`
        // still comments — so the comment arm needs its own state, the
        // same split as extract_funsub_body_tail's `at_word_start`
        // (command_substitution.rs, rubash#3823). Without it an apostrophe
        // inside a comment (`# don't`) opened a phantom single-quote that
        // swallowed the closing `}`.
        let mut at_word_start = true;
        // parse.y:5899 reserved_word_acceptable is a TOKEN-level predicate:
        // `term` alone sees only the last character class, so a body ending
        // in a compound command spelled by reserved words (`... fi`,
        // `... done`, `... esac`, `... ]]`) or a bare `)` needs the word
        // itself classified — the same tracker extract_funsub_body_tail
        // and the other funsub extent scanners carry (rubash#4017).
        let mut word = crate::lexer::classification::FunsubWordTracker::default();
        // `while let` (not `for ... in chars.by_ref()`): the lone-`}` check
        // needs chars.peek() while the loop owns the iterator.
        while let Some(source_ch) = chars.next() {
            if escaped {
                source.push(source_ch);
                escaped = false;
                at_word_start = false;
                continue;
            }
            if source_ch == '\\' && !single {
                source.push(source_ch);
                escaped = true;
                // An escape makes the word quoted — never a reserved word
                // (parse.y:3170 CHECK_FOR_RESERVED_WORD's `quoted` gate).
                word.poison(term);
                if !double {
                    term = false;
                }
                at_word_start = false;
                continue;
            }
            if single {
                if source_ch == '\'' {
                    single = false;
                }
                source.push(source_ch);
                continue;
            }
            if double {
                if source_ch == '"' {
                    double = false;
                }
                source.push(source_ch);
                continue;
            }
            // parse.y:3631 shell_getc: `#` at a token start discards to
            // EOL; a quote character inside the comment is inert. The
            // comment is pushed verbatim into the body (the re-parse in
            // expand_current_shell_command_substitution is the real
            // parser, which recognizes it); only the extent scan must not
            // quote-track through it. The newline itself is left for the
            // next iteration's separator arm, which restores command
            // position.
            if source_ch == '#' && at_word_start {
                source.push(source_ch);
                while chars.peek().is_some_and(|&next| next != '\n') {
                    if let Some(c) = chars.next() {
                        source.push(c);
                    }
                }
                continue;
            }
            let mut word_text = false;
            match source_ch {
                '$' => {
                    // parse.y:5494 read_token_word (shellexp branch): a `$'
                    // unit is one word element at any position — see
                    // consume_nested_dollar_unit. Without this arm
                    // `${ echo X${ echo nested; }Y; }' ended the outer body
                    // at the inner funsub's `}' (341bf41b follow-up).
                    // A `$` unit is expansion material: the word is quoted
                    // for reserved-word purposes (parse.y:3170).
                    source.push(source_ch);
                    word.poison(term);
                    super::command_substitution::consume_nested_dollar_unit(chars, &mut source);
                    term = false;
                    at_word_start = false;
                    continue;
                }
                '\'' => {
                    single = true;
                    word.poison(term);
                    term = false;
                    at_word_start = false;
                }
                '"' => {
                    double = true;
                    word.poison(term);
                    term = false;
                    at_word_start = false;
                }
                '(' => {
                    word.finish_into(&mut term);
                    word.note_hard_token();
                    paren_depth += 1;
                    term = false;
                    at_word_start = true;
                }
                ')' if paren_depth > 0 => {
                    word.finish_into(&mut term);
                    word.note_hard_token();
                    paren_depth -= 1;
                    // A closed outermost `( ... )` is a complete command.
                    term = paren_depth == 0;
                    at_word_start = true;
                }
                // A bare `)` (no open subshell) is a metacharacter, not
                // word text: `)` itself is in reserved_word_acceptable
                // (parse.y:5919), so a `}` after it is recognized.
                ')' => {
                    word.finish_into(&mut term);
                    word.note_hard_token();
                    term = true;
                    at_word_start = true;
                }
                // A lone `{` opens a brace group at command position, at
                // the FUNCTION/COPROC-name fallback position, or under
                // PST_ALLOWOPNBRC after `function` (parse.y:3444-3451
                // `{'.tokstr is the single-char "{"' whole-token gate + parse.y:5940-5943);
                // `{x`-glued text stays word characters.
                '{' if !word.word_active()
                    && (term || word.brace_open_ctx())
                    && paren_depth == 0
                    && crate::lexer::classification::brace_token_boundary_next(
                        chars.peek().copied(),
                    ) =>
                {
                    word.note_brace_open();
                    depth += 1;
                    // A command follows the opening brace.
                    term = true;
                }
                '}' if (term || word.name_ctx_fallback()) && paren_depth == 0 => {
                    // parse.y:5407-5416 read_token_word: a word BEGINNING
                    // with `}` in an acceptable position (reserved_word_
                    // acceptable — including the FUNCTION/COPROC-name
                    // fallback, parse.y:5940-5943) terminates the
                    // substitution even when more characters follow;
                    // term==false covers the mid-word case (`a}b`, `\"}`)
                    // — those `}` are word text.
                    if depth > 1 {
                        // A closed `{ }` group is a complete command: the
                        // funsub's own `}` may follow without another
                        // separator.
                        word.note_hard_token();
                        depth -= 1;
                        term = true;
                        at_word_start = true;
                    } else {
                        closed = true;
                        break;
                    }
                }
                // Heredoc bodies are raw lines (make_cmd.c:512): a `}` or
                // a quote character inside the body must not move this
                // scan (rubash#3823 h2/h3). A second `<` starts the
                // heredoc (the helper copies the header and body lines
                // verbatim); a third `<` makes `<<<`, a herestring with
                // no body to skip, and stays for the next iteration's
                // plain `<` arm.
                '<' if chars.peek() == Some(&'<') => {
                    word.finish_into(&mut term);
                    word.note_hard_token();
                    source.push(source_ch);
                    if let Some(second) = chars.next() {
                        source.push(second);
                    }
                    if chars.peek() == Some(&'<') {
                        // `<<<` herestring: mid-operator, not a token start.
                        at_word_start = false;
                        term = false;
                        continue;
                    }
                    super::command_substitution::push_funsub_heredoc(chars, &mut source);
                    // A heredoc terminator ends on its own line, so the
                    // next character begins a fresh token — and, at funsub
                    // level, a `}` there is the body's closer. `term`
                    // stays false inside a subshell (an inner group's `}`
                    // must not read as this funsub's closer), mirroring
                    // extract_funsub_body_tail (#3823).
                    at_word_start = true;
                    if paren_depth == 0 {
                        term = true;
                    }
                    continue;
                }
                // A redirection operator ends the previous word: the
                // target word starts here, so a `#` there comments
                // (parse.y:3631; `echo >#f` is a comment in GNU, #2033).
                // `term` is untouched — a `}` right after `>` is the
                // redirect's target word, not this body's closer.
                '<' | '>' => {
                    word.finish_into(&mut term);
                    word.note_hard_token();
                    term = false;
                    at_word_start = true;
                }
                ';' | '&' | '|' | '\n' => {
                    word.finish_into(&mut term);
                    word.note_hard_token();
                    // A separator is a token boundary at any depth (`#`
                    // after `;` comments even inside `( ... )`), but it
                    // restores command position only at funsub level —
                    // `term` stays false inside a subshell (an inner
                    // group's `}` must not read as this funsub's closer),
                    // mirroring extract_funsub_body_tail (#3823).
                    if paren_depth == 0 {
                        term = true;
                    }
                    at_word_start = true;
                }
                ' ' | '\t' | '\r' => {
                    // Whitespace is not a token: the verdict a pending
                    // word earned (`fi` → FI, `x` → WORD) is what a
                    // following `}` sees (parse.y:5899 `term` semantics).
                    word.finish_into(&mut term);
                    at_word_start = true;
                }
                // A backquote span is one word element (parse.y:5494's
                // backquote branch → parse_matched_pair P_COMMAND):
                // consume it whole so `;`/`}`/quotes inside cannot move
                // this scan.
                '`' => {
                    word.poison(term);
                    term = false;
                    at_word_start = false;
                    source.push(source_ch);
                    while let Some(inner) = chars.next() {
                        source.push(inner);
                        match inner {
                            '\\' => {
                                if let Some(escaped_inner) = chars.next() {
                                    source.push(escaped_inner);
                                }
                            }
                            '`' => break,
                            _ => {}
                        }
                    }
                    continue;
                }
                _ => {
                    word.push(source_ch, term);
                    word_text = true;
                }
            }
            if word_text {
                term = false;
                at_word_start = false;
            }
            source.push(source_ch);
        }

        if closed {
            Some(protect_command_substitution_output(
                &self.expand_current_shell_command_substitution(&source, pipe_output),
            ))
        } else {
            let mut literal = if pipe_output {
                "${|".to_string()
            } else {
                "${".to_string()
            };
            literal.push_str(&source);
            Some(literal)
        }
    }

    fn expand_current_shell_command_substitution(
        &mut self,
        source: &str,
        pipe_output: bool,
    ) -> String {
        // The body text was cut out of the current word, so its tokens would
        // restart at line 1. GNU parse.y keeps the in-place line counter for
        // command substitutions — diagnostics inside the body report the
        // original script line of the substitution (comsub2.tests: line 68).
        let body_start_line = self
            .shell_state
            .env_vars
            .get("__RUBASH_CURRENT_LINE")
            .and_then(|line| line.parse::<usize>().ok())
            .filter(|line| *line > 0)
            .unwrap_or(1);
        let (alias_spliced, comsub_marks, _nested_comsubs) =
            self.comsub_body_alias_splice_extracted_marked(source);
        // GNU's parse_and_execute reads the backtick body as a LINE — the
        // body is newline-terminated at its parse (subst.c string_locale),
        // so a 1-line unterminated `case x in` body reports its EOF on the
        // NEXT line (`command substitution: line 2: ... on line 1`, issue
        // #515). A `$(` body keeps the verbatim text (the outer parse owns
        // its EOF shape). The terminator is withheld when the body ends
        // with an active backslash: it would be quoted into a line
        // continuation instead of terminating (see
        // backtick_body_ends_with_active_backslash in
        // command_substitution.rs).
        let newline_terminated;
        let source: &str = if self.backtick_body_diagnostic.get()
            && !alias_spliced.ends_with('\n')
            && !super::command_substitution::backtick_body_ends_with_active_backslash(
                &alias_spliced,
            ) {
            newline_terminated = format!("{alias_spliced}\n");
            &newline_terminated
        } else {
            &alias_spliced
        };
        let tokens = crate::lexer::tokenize_comsub_body_marked(
            source,
            self.posix_mode_enabled(),
            body_start_line,
            true,
            &comsub_marks,
        );
        let mut commands = crate::parser::parse(&tokens);
        super::command_substitution::normalize_comsub_body_statement_lines(&mut commands, &tokens);

        // GNU subst.c function_substitute: a funsub `${ ...; }` redirects the
        // body's stdout to the anonymous capture file (its expansion value);
        // a valsub `${| ...; }` does NOT redirect stdout — the body writes to
        // the caller's real stdout — and instead makes REPLY a fresh local of
        // the body frame (subst.c:7054 make_local_variable +
        // uw_unbind_localvar), whose final value is the expansion value.
        // GNU subst.c:7020-7030 function_substitute: unless inherit_errexit
        // is set (POSIX mode enables it), the nofork comsub clears the -e
        // flag itself for the body — `set -e; ${ false; echo x; }` still
        // prints x (comsub22.sub), and an explicit `set -e` inside the body
        // re-enables it. The flag lives in env_vars, so save/restore around
        // the body like uw_restore_errexit does.
        let inherit_errexit = self.posix_mode_enabled()
            || crate::builtins::shopt::option_enabled(
                &self.shell_state.env_vars,
                "inherit_errexit",
            );
        let saved_errexit_opt = self.shell_state.env_vars.shell_option_enabled("errexit");
        if !inherit_errexit {
            crate::builtins::set::set_shell_option(
                &mut self.shell_state.env_vars,
                "errexit",
                false,
            );
        }

        // The body's alias expansion already ran at stream level in
        // comsub_body_alias_splice (parse.y alias_expand_token on the fresh
        // input); executor-level expansion must not fire a second time.
        let saved_alias_streamed = self.mark_alias_streamed();
        let (captured, body_reply, result);
        if pipe_output {
            self.shell_state.local_var_scopes.push(HashMap::new());
            self.shell_state.local_attr_scopes.push(HashMap::new());
            self.shell_state.local_typed_scopes.push(HashMap::new());
            if let Some(scope) = self.shell_state.local_var_scopes.last_mut() {
                scope.insert(
                    "REPLY".to_string(),
                    self.shell_state.env_vars.get("REPLY").cloned(),
                );
            }
            if let Some(typed) = self.shell_state.local_typed_scopes.last_mut() {
                typed.insert(
                    "REPLY".to_string(),
                    self.shell_state.variables.get("REPLY").cloned(),
                );
            }
            // Fresh local: the body sees REPLY unset; restore_function_locals
            // brings the caller's value (or unset) back afterwards.
            self.shell_state.env_vars.remove("REPLY");
            self.shell_state.variables.remove("REPLY");
            self.shell_state.function_depth += 1;
            let r = self.execute_ast(&commands);
            self.shell_state.function_depth -= 1;
            body_reply = self.shell_state.env_vars.get("REPLY").cloned();
            self.restore_function_locals();
            captured = Vec::new();
            result = r;
        } else {
            let saved_capture = self.stdout_capture.take();
            // rubash#4526: duplicate fd 1's kernel handle via saved_entry(1)
            // before rebinding fd 1 to Stdout for the funsub body, so an
            // enclosing stdout redirect (`{ x=${ echo fun; }; } > out`) does
            // not steal body writes and closing a shared alias (`exec 3>&-`)
            // inside the body cannot retire the restored fd 1 endpoint.
            let saved_fd1 = match self.fd_table.saved_entry(1) {
                Ok(entry) => entry,
                Err(_) => self.fd_table.entries.get(&1).cloned(),
            };
            self.fd_table.entries.insert(
                1,
                crate::executor::fd_table::FdEntry {
                    read: None,
                    write: Some(FdWriteEndpoint::Stdout),
                    closed: false,
                    dynamic: false,
                },
            );
            // rubash#4530: clear any inherited fd 1 stdout_alias_generation
            // (e.g. after `exec >&3`) so builtin writes inside `${ cmd; }`
            // route into this capture rather than the terminal.
            let saved_alias_gen = self.fd_table.stdout_alias_generation.remove(&1);
            self.stdout_capture = Some(Vec::new());
            // Direct-stdout builtins inside the body consult the thread-local
            // capture, which belongs to an enclosing pipeline stage when this
            // substitution runs inside one; give the body its own capture.
            let (thread_captured, r) = crate::executor::shell_options::capture_stdout(|| {
                self.execute_current_shell_body(&commands)
            });
            let mut cap = self.stdout_capture.take().unwrap_or_default();
            cap.extend_from_slice(&thread_captured);
            self.stdout_capture = saved_capture;
            match saved_fd1 {
                Some(entry) => {
                    self.fd_table.entries.insert(1, entry);
                }
                None => {
                    self.fd_table.entries.remove(&1);
                }
            }
            if let Some(alias_gen) = saved_alias_gen {
                self.fd_table.stdout_alias_generation.insert(1, alias_gen);
            }
            captured = cap;
            body_reply = None;
            result = r;
        }
        self.resume_alias_streamed(saved_alias_streamed);

        if !inherit_errexit {
            crate::builtins::set::set_shell_option(
                &mut self.shell_state.env_vars,
                "errexit",
                saved_errexit_opt,
            );
        }

        // `exit N` inside the body aborts the enclosing (sub)shell with N
        // (comsub26.sub line 32: the subshell never prints and $? = 42).
        if let Err(crate::executor::ExecuteError::ExitCode(code)) = &result {
            self.current_shell_substitution_exit.set(Some(*code));
        }
        let status = command_substitution_status(result, self.exit_code);

        // The body's own exit status is $? for expansions later on the same
        // command line (comsub26.sub line 35: `echo ${ ...; return 42; } $?`
        // prints `var=inside 42`); the finished command then overwrites $?
        // with its own status as usual.
        self.exit_code = status;
        self.last_command_substitution_status.set(Some(status));

        if pipe_output {
            body_reply.unwrap_or_default()
        } else {
            bytes_to_shell_text(&captured)
                .trim_capture_terminator()
                .to_string()
        }
    }

    /// Bash 5.3 nofork command substitution (subst.c): the `${ command; }` /
    /// `${| command; }` body runs in the current shell but with a
    /// function-like variable frame — `local` scopes to the body and `return`
    /// ends only the body, while plain assignments still mutate the current
    /// environment (comsub2.tests: `outside: 42` vs `outside:` empty).
    fn execute_current_shell_body(
        &mut self,
        commands: &crate::parser::Ast,
    ) -> Result<(), ExecuteError> {
        self.shell_state.local_var_scopes.push(HashMap::new());
        self.shell_state.local_attr_scopes.push(HashMap::new());
        self.shell_state.local_typed_scopes.push(HashMap::new());
        self.shell_state.function_depth += 1;
        // GNU subst.c:7101 parses the funsub body with parse_and_execute
        // ("nofork comsub") → evalstring.c:348 indirection_level++, so the
        // in-place body's traces render one PS4 level deeper (rubash#254).
        let result = self.with_xtrace_indirection(|executor| executor.execute_ast(commands));
        self.shell_state.function_depth -= 1;
        self.restore_function_locals();
        result
    }

    pub(in crate::executor) fn expand_command_substitution_mut_typed_with_context(
        &mut self,
        source: &str,
        context: SubstitutionQuoteContext,
    ) -> SubstitutionOutput {
        // rubash#815 profiler: the command-substitution frame (subst.c:7143
        // command_substitute) for the assignment/parameter expansion
        // dispatch — this entry runs shortcut bodies (function calls,
        // heredocs, word lists) in the current shell, so the frame must open
        // here rather than at the child-executor path. enter_comsub
        // deduplicates against the &self wrapper entry this function calls
        // into for its specialized routes.
        let _profiler_comsub = super::profiler::enter_comsub();
        // rubash#1551: this dispatcher is a comsub fork face of its own
        // (its shortcut routes run bodies without reaching the &self
        // wrapper's bracket), so the hash-table mirror fork bracket
        // opens here too; routes that fall through to
        // expand_command_substitution_with_context nest a second,
        // inner bracket harmlessly.
        let _hashed_fork =
            crate::executor::path::hashed_cache_fork_guard(&self.shell_state.env_vars);
        // GNU command_substitute (subst.c:7143) runs the body in a subshell:
        // arithmetic subscript writes queued inside never reach the parent
        // environment. Scope the deferred-write queue to this substitution.
        let _subscript_writes_guard =
            crate::executor::expand_braced_indices::PendingSubscriptWritesGuard::new();
        // GNU make_cmd.c:602-611: a heredoc inside a command substitution
        // where the `)` closes on the delimiter line (e.g. `EOF)`) is
        // "delimited by end-of-file" and gets a warning. Both heredoc and
        // plain bodies trim here on master; the raw text still rides along
        // to the body-error report (rubash#2785). Also count leading
        // newlines to adjust the comsub start line
        // for heredoc warning line numbers (GNU reports the line of the
        // `cat` command, not the line of the outer `$(`).
        let leading_newlines = source.chars().take_while(|ch| *ch == '\n').count();
        // rubash#2785: the untrimmed body text rides along to the
        // body-error report — trimming here destroyed the evidence
        // that a closing `)` was separated from the body's last
        // token by a blank (the conditional near-token walk).
        let raw_source = source;
        let source = source.trim();
        // Store leading newlines for the heredoc path to adjust warning
        // line numbers: when `$(` is at end of line, the comsub body starts
        // on the next line, and the `cat` command line is
        // current_line + leading_newlines.
        self.comsub_leading_newlines.set(leading_newlines);
        // The heredoc word shortcut bypasses the execute_cmd.c:4649 head
        // line (`++ cat`); under `set -x` it is disqualified so the body
        // reaches a real-executor path (rubash#254).
        if !self.xtrace_enabled() {
            if let Some(output) =
                self.command_substitution_heredoc_output_mut_typed(source, context)
            {
                return output;
            }
        }
        // rubash#703 followup: the lexer marks a heredoc whose `)` closes on
        // the delimiter line by splicing an IFS_GLUE byte before that `)`
        // (lexer/mod.rs, make_cmd.c:602-611 shape). The typed path above
        // already consumed that signal; it must not survive into the real
        // parser, where the terminator line reads `EOF\x1c` and stops
        // matching its delimiter — the heredoc then runs to end of body and
        // the delimiter leaks into the substitution output
        // (`x=$(cat <<EOF | cat` + `body` + `EOF)` printed `body` AND `EOF`).
        // The marker is lexer-inserted bookkeeping, never body text (the
        // typed path strips it the same way).
        let cleaned;
        let source: &str = if source.contains(crate::executor::markers::IFS_GLUE) {
            cleaned = source.replace(crate::executor::markers::IFS_GLUE, "");
            &cleaned
        } else {
            source
        };
        // GNU applies alias expansion while reading the substitution body
        // (parse.y alias_expand_token + push_string): expand once at stream
        // level for this body's own word scan; downstream real-parser paths
        // receive the raw source and splice for themselves at their own
        // parse boundary.
        let words = split_shell_words(&self.comsub_body_alias_splice_extracted(source));
        let saved_positional_params = self.shell_state.positional_window_cloned();
        // GNU subst.c:7143 command_substitute feeds the body to
        // parse_and_execute, so the real parser owns each word's quoting:
        // `"$x"` stays one field, `""` stays one empty argument, and `"*"`
        // never reaches pathname expansion. The function-call shortcut
        // re-splits the body with split_shell_words, which erases that
        // quote state — the stored word `$x` then looks unquoted and
        // field-splits (issue #116). Keep the shortcut only for bodies the
        // text split provably cannot misread: whitespace-separated plain
        // words with no quoting, expansion, escape, redirection, or
        // command-syntax characters. Everything else falls through to the
        // real parser/executor paths below.
        // rubash#1473: the in-shell function shortcut dispatches the call
        // directly, so it can express none of the substitution child's
        // trace semantics — GNU subst.c:7143 command_substitute runs the
        // body through parse_and_execute in the child, where an inherited
        // DEBUG trap (functrace, trap.c reset_or_restore_signal_handlers)
        // fires per inner command with the INNER command text (the
        // shortcut produced only the function-entry fire, reading the
        // OUTER command's __RUBASH_LAST_COMMAND), an inherited ERR trap
        // (set -E) fires inside the child, and every simple command gets
        // its execute_cmd.c:4649 xtrace head line. Disqualify the
        // shortcut under exactly the conditions that disqualify the
        // &self shortcut family in expand_command_substitution_inner;
        // the body then reaches the real child executor below.
        let comsub_trap_context_disqualifies = self.xtrace_enabled()
            || self.err_trap_inherited_into_comsub()
            || (crate::builtins::set::shell_option_enabled(
                &self.shell_state.env_vars,
                "functrace",
            ) && crate::builtins::trap::active_trap_action_ref(
                &self.shell_state.env_vars,
                "DEBUG",
            )
            .is_some());
        if command_substitution_function_call_is_trivial(source, &words)
            && !comsub_trap_context_disqualifies
        {
            if let Some(output) = self.run_function_command_substitution(&words) {
                self.set_positional_params(saved_positional_params);
                let status = self.last_command_substitution_status.get().unwrap_or(0);
                // Shell text -> raw capture bytes: decode marker pairs once
                // so readback/assignment_text encode exactly once.
                return SubstitutionOutput::readback(
                    crate::executor::substitution_metadata::shell_text_to_raw_bytes(&output),
                    status,
                    context,
                );
            }
        }
        self.set_positional_params(saved_positional_params);
        if command_substitution_words_contain_here_string(&words) {
            // The words were already stream-expanded above; pass the raw
            // source so run_ast's own splice performs the single expansion
            // (re-expanding joined words would expand the alias a second
            // time — parse.y never re-reads pushed text twice).
            if let Some(output) =
                self.run_ast_command_substitution_with_context(source, context, raw_source)
            {
                return output;
            }
        }
        if command_substitution_uses_specialized_path(self, source, &words) {
            let output = self.expand_command_substitution_with_context(source, context);
            let status = self.last_command_substitution_status.get().unwrap_or(0);
            // rubash#485: the &self wrapper cannot write exit_code; publish
            // the reaped substitution's status here (see the AST tail).
            self.exit_code = status;
            return SubstitutionOutput::readback(
                crate::executor::substitution_metadata::shell_text_to_raw_bytes(&output),
                status,
                context,
            );
        }
        // A command list (`echo a; echo b`, `a && b`) must run as an AST, not
        // through the single-command specialized dispatch below: routing
        // `echo mn; echo op` to the echo shortcut treats `;` as an argument
        // and yields `mn; echo op` instead of `mn\nop` (comsub.tests
        // `ab$(echo mn; echo op)yz`). A quoted `a;b` argument is harmless to
        // route here too: the AST still prints it correctly. Newlines in the
        // raw source are command separators the same way (old-style
        // backticks span lines: `echo ab\ncd` runs two commands).
        if words
            .iter()
            .any(|word| word.contains(';') || matches!(word.as_str(), "&&" | "||"))
            || source.contains('\n')
        {
            if let Some(output) =
                self.run_ast_command_substitution_with_context(source, context, raw_source)
            {
                return output;
            }
        }
        // Simple builtins that the non-mut special-case dispatch handles with
        // proper quote stripping (echo/printf/cat/...). Prefer that path so
        // nested `"$(...)"` arguments do not leak quote characters through
        // the full-AST execution path.
        if is_specialized_command_substitution_word(&words) {
            let output = self.expand_command_substitution_with_context(source, context);
            let status = self.last_command_substitution_status.get().unwrap_or(0);
            self.exit_code = status;
            return SubstitutionOutput::readback(
                crate::executor::substitution_metadata::shell_text_to_raw_bytes(&output),
                status,
                context,
            );
        }
        if let Some(output) =
            self.run_ast_command_substitution_with_context(source, context, raw_source)
        {
            return output;
        }
        let output = self.expand_command_substitution_with_context(source, context);
        let status = self.last_command_substitution_status.get().unwrap_or(0);
        self.exit_code = status;
        SubstitutionOutput::readback(
            crate::executor::substitution_metadata::shell_text_to_raw_bytes(&output),
            status,
            context,
        )
    }

    pub(in crate::executor) fn expand_command_substitution_mut_with_context(
        &mut self,
        source: &str,
        context: SubstitutionQuoteContext,
    ) -> String {
        self.expand_command_substitution_mut_typed_with_context(source, context)
            .text_lossy()
    }

    pub(in crate::executor) fn run_ast_command_substitution_with_context(
        &mut self,
        source: &str,
        context: SubstitutionQuoteContext,
        // The untrimmed extracted body, carried only for the
        // body-error report (rubash#2785).
        body_text: &str,
    ) -> Option<SubstitutionOutput> {
        if command_substitution_contains_heredoc(source) {
            return None;
        }

        // Keep GNU's in-place line counter: the body was extracted from the
        // current word, so body diagnostics must report the original script
        // line instead of restarting at 1.
        let body_start_line = self
            .shell_state
            .env_vars
            .get("__RUBASH_CURRENT_LINE")
            .and_then(|line| line.parse::<usize>().ok())
            .filter(|line| *line > 0)
            .unwrap_or(1);
        let (alias_spliced, comsub_marks, nested_comsubs) =
            self.comsub_body_alias_splice_extracted_marked(source);
        // GNU's parse_and_execute reads the backtick body as a LINE — the
        // body is newline-terminated at its parse (subst.c string_locale),
        // so a 1-line unterminated `case x in` body reports its EOF on the
        // NEXT line (`command substitution: line 2: ... on line 1`, issue
        // #515). A `$(` body keeps the verbatim text (the outer parse owns
        // its EOF shape). The terminator is withheld when the body ends
        // with an active backslash: it would be quoted into a line
        // continuation instead of terminating (see
        // backtick_body_ends_with_active_backslash in
        // command_substitution.rs).
        let newline_terminated;
        let source: &str = if self.backtick_body_diagnostic.get()
            && !alias_spliced.ends_with('\n')
            && !super::command_substitution::backtick_body_ends_with_active_backslash(
                &alias_spliced,
            ) {
            newline_terminated = format!("{alias_spliced}\n");
            &newline_terminated
        } else {
            &alias_spliced
        };
        let tokens = crate::lexer::tokenize_comsub_body_marked(
            source,
            self.posix_mode_enabled(),
            body_start_line,
            true,
            &comsub_marks,
        );
        // GNU parses the body as its own input (subst.c parse_and_execute)
        // and echoes the offending line verbatim (parse.y print_offending_line
        // over the body's shell_input_line) — thread the body text so the
        // near guard slices it instead of joining tokens (`( 1 + 2)x', not
        // `( 1 + 2 ) x', rubash#2677). Tokens are seeded at body_start_line,
        // so the offset maps them back to lines of the body text.
        let mut commands = crate::parser::parse_with_options(
            &tokens,
            crate::parser::ParseLoopOptions {
                source_text: Some(source.into()),
                source_line_offset: body_start_line - 1,
                ..crate::parser::ParseLoopOptions::default()
            },
        );
        super::command_substitution::normalize_comsub_body_statement_lines(&mut commands, &tokens);
        // rubash#2751: the same body screen the typed route runs —
        // a parse-errored body executes nothing and reports once, in
        // the child shape; executing it here would run the body's
        // early commands and re-report through the execute arms
        // under the enclosing script's prefix, with the enclosing
        // command's escalation printing a second line.
        if self.report_comsub_body_error_if_any(&commands.commands, Some(body_text)) {
            return Some(SubstitutionOutput::readback(Vec::new(), 2, context));
        }
        if !command_substitution_needs_ast_execution(&commands.commands) {
            return None;
        }

        // subst.c:7143 command_substitute / execute_cmd.c:1576
        // execute_in_subshell: the body runs in a forked child, so NO shell
        // state — variables, functions, aliases, positional params, the job
        // registry (`$( sleep 5 & )` jobs stay invisible to the parent),
        // coproc names, scopes, RNG, or expansion-error latches — may leak
        // back. The typed ShellState clone is the whole boundary (the cwd
        // rides it since G-02); process resources (OS env, exit code,
        // captures) are handled separately below.
        let saved_state = self.shell_state.save_for_in_place_child();
        // The forked child owns its descriptor table: `exec 2>/dev/null`
        // inside the body (modernish fatal.sh line 37) must not silence the
        // parent's stderr or xtrace after the substitution returns. The
        // flat `( )` region (ast_exec.rs) uses the same clone/restore
        // boundary; GNU has it for free from fork() (subst.c:7143
        // command_substitute -> the child's do_redirections die with the
        // child).
        let saved_fd_table = self.fd_table.saved_table();
        // The body is fresh parser input whose alias expansion GNU applies
        // at its read (subst.c:7143 parse_and_execute); it already ran at
        // stream level in comsub_body_alias_splice above, so mark the inner
        // execution streamed — saved_state rolls the marker back below.
        self.mark_alias_streamed();
        if !nested_comsubs.is_empty() {
            self.shell_state
                .record_comsub_alias_newlines(nested_comsubs);
        }
        self.shell_state
            .subshell_depth
            .set(saved_state.subshell_depth.get() + 1);
        // rubash#1115: the substitution child reseeds RANDOM
        // (variables.c:1418-1423 get_random_number); saved_state keeps
        // the parent's sequence for the restore.
        self.shell_state.random_state.reseed_fresh();
        self.shell_state.in_command_substitution.set(true);

        let saved_capture = self.stdout_capture.take();
        self.stdout_capture = Some(Vec::new());
        // GNU subst.c:7306-7313 command_substitute: the substitution
        // child's stdout is the capture pipe, never the caller's fd 1 —
        // dup2(fildes[1], 1) replaces whatever binding the parent carried,
        // so an enclosing function-call/group redirect (`f >/dev/null`,
        // `for ...; do ...; done > summary`) must not route the body's
        // writes to the outer target while the capture reads empty
        // (rubash#362: direnv path_add's `path=$(IFS=:; echo "${a[*]}")`
        // under `layout go >/dev/null` exported an EMPTY PATH). This body
        // runs in place on the caller's executor, so the same fd-1 rebind
        // the subshell path (command_list_substitution_output_typed) and
        // the function shortcut (rubash#161) apply must be bracketed here
        // too: saved_fd_table (cloned above) restores the caller's binding
        // afterwards, and body-level redirects rebind fd 1 on this table
        // for their own duration. fd 2 stays inherited — `$()` does not
        // capture stderr (GNU subst.c:7149).
        self.fd_table.entries.insert(
            1,
            crate::executor::fd_table::FdEntry {
                read: None,
                write: Some(FdWriteEndpoint::Stdout),
                closed: false,
                dynamic: false,
            },
        );
        // rubash#4530: clear any inherited fd 1 stdout_alias_generation (e.g.
        // from `exec >&3`) so builtin writes inside `$(cmd1; cmd2)` go to this
        // capture instead of bypassing it to the terminal. `saved_fd_table`
        // restores the caller's map afterwards.
        self.fd_table.stdout_alias_generation.remove(&1);
        // GNU trap.c reset_or_restore_signal_handlers (~1480): the forked
        // command-substitution child resets every inherited non-ignored
        // trap, so a parent trap cannot fire inside the substitution. The
        // in-place body below runs on this executor, but the wholesale
        // state restore at the end rolls the parent's trap table back.
        // The ERR trap is the errtrace exception (rubash#1133): under
        // `set -E` it stays live in the child, like the `( )` path.
        let termsig_scope = self.begin_inplace_comsub_termsig_scope();
        crate::builtins::trap::reset_for_subshell_child(&mut self.shell_state.env_vars);
        // Bash runs command substitution in a subshell where the -e option
        // is turned off at child entry: `$(false; echo ok)` prints ok
        // because the inner `false` does not abort the substitution
        // (set-e.tests "command subst should not inherit -e"); only the
        // substitution's final status (echo's 0) propagates to the outer
        // assignment, which then checks -e. POSIX mode (and the
        // inherit_errexit shopt it enables) is the exception:
        // `set -o posix; z=$(false;echo posix)` exits (set-e1.sub), so the
        // adjustments below are skipped there and errexit stays active.
        let posix_mode = self
            .shell_state
            .env_vars
            .get("__RUBASH_POSIX_MODE")
            .map(String::as_str)
            == Some("1");
        let inherit_errexit =
            crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "inherit_errexit");
        // GNU subst.c:7356-7362 command_substitute child: without
        // inherit_errexit (POSIX mode enables it) the child runs
        // `builtin_ignoring_errexit = 0; change_flag ('e', FLAG_OFF);
        // set_shellopts();` — it clears the -e OPTION itself, so `${-}` and
        // `$SHELLOPTS` inside the body show no errexit and an explicit
        // `set -e` inside the body re-enables it (set-e.tests
        // `x=$(set -e; false; echo bad)` prints nothing). This body runs
        // in place on the caller's executor, so the adjustments are
        // bracketed: restore_flat_subshell rolls the env pair back from
        // saved_state, and the caller's suppression counter (the
        // `builtin_ignoring_errexit` counterpart) is restored after the
        // capture, alongside the fd/exit-code restores.
        let saved_suppress_errexit = self.suppress_errexit;
        if !posix_mode && !inherit_errexit {
            self.suppress_errexit = 0;
            crate::builtins::set::set_shell_option(
                &mut self.shell_state.env_vars,
                "errexit",
                false,
            );
        }
        // Direct-stdout builtins inside the body consult the thread-local
        // capture, which belongs to an enclosing pipeline stage when this
        // substitution runs inside one; give the body its own capture.
        // GNU subst.c:7340-7341: the child ends with `rc = run_exit_trap ();
        // exit (rc);` — an EXIT trap the body installed (directly, or
        // indirectly through eval, a function, or a sourced file —
        // modernish fatal.sh via `command . "$MSH_AUX/fatal.sh"`,
        // rubash#252) runs HERE, its stdout joining the capture, and its
        // status becoming the substitution's status. It must run before
        // restore_flat_subshell, which is the in-place fork boundary that
        // discards the child's trap table.
        // errpath2 (#1541/#1542): this body runs in place on the caller's
        // executor, but GNU runs it in the forked substitution child
        // (subst.c:7143 command_substitute), whose frame folds DISCARD-class
        // statuses (evalstring.c:423-426 catch) and whose expansion-error
        // latches die with the child — this fn's own boundary comment above
        // already promises latch isolation, and the ShellState clone does
        // not cover the Executor-side latch cells. Carry the same
        // __RUBASH_COMSUB_BODY frame mark the forked-child path inserts for
        // the body's duration (restore_flat_subshell rolls the env back),
        // and bracket the discard latches explicitly.
        let saved_discard_latches = self.snapshot_discard_latches();
        self.shell_state
            .env_vars
            .insert("__RUBASH_COMSUB_BODY".to_string(), "1".to_string());
        let mut trap_status: Option<i32> = None;
        // rubash#3932: the body's single plain command takes GNU's
        // fork-suppression mark (evalstring.c:532 should_suppress_fork in
        // the forked comsub child) and exports live-1 (execute_cmd.c
        // 5816-5817). Redirects block (the comsub face passes
        // subshell==0 to should_optimize_fork); the trap gate is
        // re-checked at the spawn seam against this child's reset table.
        self.nofork_spawn_face_allows_redirects.set(false);
        self.nofork_spawn_body_walk_pending.set(true);
        self.nofork_spawn_body_candidate_pending.set(
            crate::executor::Executor::nofork_spawn_body_tail_ok(&commands.commands, false),
        );
        let (thread_captured, result) = crate::executor::shell_options::capture_stdout(|| {
            // GNU subst.c:7413 parse_and_execute ("command substitution") →
            // evalstring.c:348 indirection_level++: the body's traces render
            // one PS4 level deeper (rubash#254).
            self.with_xtrace_indirection(|executor| {
                // The GNU child adjustments (marker removed, option off,
                // counter reset) were applied above; the body itself — and
                // an explicit `set -e` inside it — decides errexit from the
                // live env, exactly like the forked child (flags.c:261-263
                // recompute exit_immediately_on_error from errexit_flag).
                let result = executor.execute_ast(&commands);
                let body_status = match &result {
                    Ok(()) => executor.exit_code,
                    Err(ExecuteError::Return(status))
                    | Err(ExecuteError::ExitCode(status))
                    | Err(ExecuteError::ExpansionFailure(status)) => *status,
                    Err(_) => 1,
                };
                // rubash#1541: a no_args DISCARD raised inside this
                // in-place body folds at the body's parse_and_execute
                // catch (builtins/evalstring.c:423-426) to
                // EXECUTION_FAILURE, and the EXIT trap below runs on
                // the CAUGHT status (subst.c:7340-7341). The walk's own
                // tail conversion cannot see this case: it is gated on
                // the reader-top frame, and this body runs nested
                // inside the caller's walk on the shared executor. A
                // too-many pending that survives to here was raised by
                // the body and never consumed (a loop abandon leaves
                // it armed past the loop's end).
                let body_status = if executor.evalerror_exit_toomany_pending.get() {
                    1
                } else if body_status == 2 && executor.command_expansion_failed.get() {
                    // rubash#1563: the same catch folds the param-assign
                    // DISCARD class (`${var:=word}` against a readonly
                    // target, subst.c's EX_BADUSAGE preset): the body's
                    // last command died on the failed bind
                    // (command_expansion_failed is reset per command, so
                    // it names that command's class), and the catch the
                    // DISCARD lands on is this body's parse_and_execute
                    // frame. A plain status-2 command (exit 2, a failing
                    // test) carries no expansion failure and keeps 2.
                    1
                } else {
                    body_status
                };
                if let Ok(exit_status) = executor.run_exit_trap_for_status(body_status) {
                    trap_status = Some(exit_status);
                }
                result
            })
        });
        let mut output = self.stdout_capture.take().unwrap_or_default();
        output.extend_from_slice(&thread_captured);
        self.stdout_capture = saved_capture;

        let status = match result {
            Ok(()) => trap_status.unwrap_or(self.exit_code),
            Err(ExecuteError::Return(status)) => trap_status.unwrap_or(status),
            Err(ExecuteError::ExitCode(status)) | Err(ExecuteError::ExpansionFailure(status)) => {
                trap_status.unwrap_or(status)
            }
            Err(_) => trap_status.unwrap_or(1),
        };

        // GNU parse.y: a syntax error inside the substitution body is a
        // read-time failure of the ENCLOSING command — after this command
        // finishes, the reader stops (`$( esac ; ...)` in a case pattern:
        // the `*)` arm still prints `ok 2`, `echo we should not see this`
        // never runs). The body ran in place, so its parse_error latch is
        // already ours — propagate it to the abort flag the commands loop checks.
        if self.parse_error_occurred {
            self.latch_command_substitution_parse_error();
        }

        self.restore_flat_subshell(saved_state);
        self.restore_discard_latches(&saved_discard_latches);
        self.end_inplace_comsub_termsig_scope(termsig_scope);
        self.fd_table = saved_fd_table;
        // rubash#846: the substitution body ran in a fork-equivalent child
        // frame (GNU subst.c:7143 command_substitute has no :1831-style
        // invert step), so an inner compound's own redirect failure arrives
        // here as plain status — never flipped. Discard the mark; the
        // parent judges the enclosing command by status only.
        self.compound_redirect_failed.set(false);
        // rubash#485: GNU subst.c command_substitute reaps the substitution
        // child in the parent and its exit status becomes the shell's
        // last_command_exit_value BEFORE the enclosing command runs, so a
        // later `$?` on the same command line (word list, later assignment
        // RHS on the same simple command) sees the substitution's status:
        // `echo "$(exit 3)" $?` -> " 3", and a SUCCESSFUL substitution
        // clobbers it just the same (`false; echo "$(true) $?"` -> " 0").
        // The enclosing command's own status then overwrites it when it runs.
        self.exit_code = status;
        self.suppress_errexit = saved_suppress_errexit;
        self.last_command_substitution_status.set(Some(status));

        Some(SubstitutionOutput::readback(output, status, context))
    }

    pub(in crate::executor) fn run_function_command_substitution(
        &mut self,
        words: &[String],
    ) -> Option<String> {
        let name = words.first()?;
        if !self.shell_state.functions.contains_key(name) {
            return None;
        }
        // A function call is only a shortcut when the substitution body is a
        // single simple command. GNU subst.c parses the body into a command
        // list first: `$(f a b | wc -l)` must pipe f's output through wc,
        // not run f with `| wc -l` in its positional params (issue #70).
        if command_substitution_words_have_operators(words) {
            return None;
        }

        let args = words[1..]
            .iter()
            .flat_map(|word| self.expand_command_substitution_arg_values(word))
            .collect::<Vec<_>>();
        let mut call = CommandNode::new();
        call.words = words.to_vec();

        // `$(f)` runs the function inside the substitution's subshell — a
        // forked child in GNU — so variable/scope/job mutations of the call
        // die with the substitution. Whole-state clone, not a field list.
        let saved_state = self.shell_state.save_for_in_place_child();
        // GNU subst.c:7143 command_substitute forks a child whose
        // execute_in_subshell frame carries the parent's subshell level + 1
        // (execute_cmd.c:1576). The in-place call must carry that level too:
        // without it the shared-process boundary poll treats the body as the
        // parent shell and can consume a signal that belongs to the comsub
        // conduit before the foreground wait records it.
        self.shell_state
            .subshell_depth
            .set(saved_state.subshell_depth.get() + 1);
        self.shell_state.in_command_substitution.set(true);
        // rubash#1115: the substitution child reseeds RANDOM
        // (variables.c:1418-1423 get_random_number); saved_state keeps
        // the parent's sequence for restore_flat_subshell.
        self.shell_state.random_state.reseed_fresh();
        let saved_capture = self.stdout_capture.take();
        self.stdout_capture = Some(Vec::new());
        // GNU subst.c:7306-7313 command_substitute: the substitution child's
        // stdout is the capture pipe, never the caller's fd 1 — dup2
        // (fildes[1], 1) replaces whatever binding the parent carried. This
        // shortcut runs the function on the caller's own executor, so the
        // same replacement must be bracketed around the call (identical to
        // the fd-1 rebind in command_list_substitution_output_typed,
        // niubash shell-quirks Q16). Without it, an enclosing `exec > f` /
        // `source f > f` fd-1 file binding routes the function's stdout to
        // the outer file while the capture reads an empty pipe (rubash#161:
        // bash-it alias reload empty, nvm `nvm ls` missing default aliases).
        // fd 2 stays inherited — `$()` does not capture stderr (GNU
        // subst.c:7149) — but a forked child's descriptor changes all die
        // with the child, so snapshot the whole table here: an
        // `exec 2>/dev/null` inside the function must not silence the
        // caller's stderr after the substitution returns.
        let saved_fd_table = self.fd_table.saved_table();
        let _saved_fd1 = self.fd_table.entries.insert(
            1,
            crate::executor::fd_table::FdEntry {
                read: None,
                write: Some(FdWriteEndpoint::Stdout),
                closed: false,
                dynamic: false,
            },
        );
        // The fresh fd 1 is the LIVE alias of this capture, exactly like the
        // subshell rebind in command_list_substitution_output_typed
        // (command_substitution.rs). An alias-generation record left on fd 1
        // by an enclosing `1>&N` dup (fd_table dup_output propagates the
        // source's record onto fd 1) reroutes the function body's stdout
        // writes to that snapshot's capture generation instead of the
        // substitution's own buffer — the #335 residue: inside nvm's
        // `{ provided="$(nvm_rc_version 3>&1 1>&4)"; } 4>&1` every nested
        // `$(func)` fast-path capture leaked one level up and read back
        // empty. GNU subst.c:7306-7313 command_substitute dup2's the pipe
        // onto fd 1: the child's fd 1 is a NEW open file description and
        // inherits none of the parent fd 1's dup2 aliases.
        self.fd_table.stdout_alias_generation.remove(&1);
        // GNU subst.c:7356-7362 command_substitute child (this shortcut is
        // the `$(f)` instance of that child): without inherit_errexit (POSIX
        // mode enables it) the child resets builtin_ignoring_errexit and
        // turns the -e OPTION itself off — change_flag('e', FLAG_OFF)
        // clears errexit_flag (flags.c:171), exit_immediately_on_error
        // follows (flags.c:261-263), and set_shellopts() re-renders. The
        // function body therefore runs to completion under a parent
        // `set -e` (`set -e; f() { false; echo inner; }; echo $(f)` captures
        // `inner`), and an explicit `set -e` inside the body re-enables it.
        // The in-place call is bracketed: restore_flat_subshell rolls the
        // env pair back from saved_state and the caller's suppression
        // counter is restored after the capture.
        let posix_mode = self.posix_mode_enabled();
        let inherit_errexit =
            crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "inherit_errexit");
        let saved_suppress_errexit = self.suppress_errexit;
        if !posix_mode && !inherit_errexit {
            self.suppress_errexit = 0;
            crate::builtins::set::set_shell_option(
                &mut self.shell_state.env_vars,
                "errexit",
                false,
            );
        }
        // Direct-stdout builtins inside the function consult the thread-local
        // capture, which belongs to an enclosing pipeline stage when this
        // substitution runs inside one; give the call its own capture.
        // GNU trap.c reset_or_restore_signal_handlers (~1480): the forked
        // command-substitution child resets every inherited non-ignored
        // trap, so a parent trap cannot fire inside the substitution. The
        // in-place call runs on this executor, but the wholesale state
        // restore at the end rolls the parent's trap table back.
        let termsig_scope = self.begin_inplace_comsub_termsig_scope();
        crate::builtins::trap::reset_for_subshell(&mut self.shell_state.env_vars);
        // errpath2 (#1541/#1542): this body runs in place on the caller's
        // executor, but GNU runs it in the forked substitution child
        // (subst.c:7143 command_substitute), whose frame folds DISCARD-class
        // statuses (evalstring.c:423-426 catch) and whose expansion-error
        // latches die with the child — this fn's own boundary comment above
        // already promises latch isolation, and the ShellState clone does
        // not cover the Executor-side latch cells. Carry the same
        // __RUBASH_COMSUB_BODY frame mark the forked-child path inserts for
        // the body's duration (restore_flat_subshell rolls the env back),
        // and bracket the discard latches explicitly.
        let saved_discard_latches = self.snapshot_discard_latches();
        self.shell_state
            .env_vars
            .insert("__RUBASH_COMSUB_BODY".to_string(), "1".to_string());
        let (thread_captured, result) = crate::executor::shell_options::capture_stdout(|| {
            // GNU runs `$(f)` through command_substitute → parse_and_execute
            // → evalstring, whose reader bumps indirection_level
            // (builtins/evalstring.c:348), so the whole substitution — the
            // invocation head line and the body's traces alike — renders one
            // PS4 level deeper (`++ f`, `++ echo ...`). execute_cmd.c:4649
            // still prints the head before the function dispatch (issue
            // #247); the fast path bypasses execute_materialized_command, so
            // trace the head here from the (provably trivial) words.
            self.with_xtrace_indirection(|executor| {
                if executor.xtrace_enabled() {
                    let prefix = executor.xtrace_prefix();
                    let mut trace = Vec::new();
                    for line in executor.xtrace_command_lines(&call) {
                        writeln!(trace, "{prefix}{line}").ok();
                    }
                    executor.xtrace_write(&trace);
                }
                executor.execute_function(name, &args, &call)
            })
        });
        self.fd_table = saved_fd_table;
        // GNU subst.c:7340-7341: the child ends with `rc = run_exit_trap ();
        // exit (rc);` — an EXIT trap the function installed runs HERE, its
        // stdout joining the capture and its status becoming the
        // substitution's status (rubash#1104: `x=$(f)` with `trap ... EXIT`
        // inside f captures the trap output). It must run before
        // restore_flat_subshell, the in-place fork boundary that discards
        // the child's trap table — the same shape as the AST substitution
        // tail above. A bare `return` from the EXIT action cannot re-fire
        // anything (no function frame is exiting here); absorb it into the
        // status like the body-result arms do.
        let body_status = match &result {
            Ok(()) => self.exit_code,
            Err(ExecuteError::Return(status))
            | Err(ExecuteError::ExitCode(status))
            | Err(ExecuteError::ExpansionFailure(status)) => *status,
            Err(_) => 1,
        };
        // rubash#1541: same parse_and_execute catch fold as the AST
        // substitution above — the trap below runs on the caught status.
        // rubash#1563: the param-assign DISCARD class folds there too
        // (see the AST substitution tail for the discriminator).
        let body_status = if self.evalerror_exit_toomany_pending.get()
            || (body_status == 2 && self.command_expansion_failed.get())
        {
            1
        } else {
            body_status
        };
        let mut trap_status: Option<i32> = None;
        let (trap_thread_captured, _) = crate::executor::shell_options::capture_stdout(|| {
            if let Ok(exit_status) = self.run_exit_trap_for_status(body_status) {
                trap_status = Some(exit_status);
            }
        });
        let mut output = self.stdout_capture.take().unwrap_or_default();
        output.extend_from_slice(&thread_captured);
        output.extend_from_slice(&trap_thread_captured);
        self.stdout_capture = saved_capture;
        let status = match result {
            Ok(()) => trap_status.unwrap_or(self.exit_code),
            Err(ExecuteError::Return(status)) => trap_status.unwrap_or(status),
            Err(ExecuteError::ExitCode(status)) | Err(ExecuteError::ExpansionFailure(status)) => {
                trap_status.unwrap_or(status)
            }
            Err(_) => trap_status.unwrap_or(1),
        };
        self.restore_flat_subshell(saved_state);
        self.restore_discard_latches(&saved_discard_latches);
        self.end_inplace_comsub_termsig_scope(termsig_scope);
        // Same rubash#485 reap contract as the AST substitution tail above:
        // the substitution's status is the executor's $? the moment the
        // child is reaped, before the enclosing command runs.
        self.exit_code = status;
        self.suppress_errexit = saved_suppress_errexit;
        self.last_command_substitution_status.set(Some(status));

        Some(
            bytes_to_shell_text(&output)
                .trim_capture_terminator()
                .to_string(),
        )
    }

    fn begin_inplace_comsub_termsig_scope(
        &mut self,
    ) -> (Option<i32>, Option<i32>, Option<i32>, bool, bool) {
        let saved_termsig_death = self.termsig_death_pending.take();
        let saved_termsig_trap_status = self.termsig_death_trap_status.take();
        let saved_comsub_termsig = self.comsub_termsig_pending.replace(None);
        let saved_comsub_drain_permit = self.comsub_drain_permit.replace(true);
        let saved_comsub_parent_exit_armed = self.comsub_parent_exit_armed.replace(
            self.comsub_parent_exit_armed.get()
                || crate::builtins::trap::get_trap_action(&self.shell_state.env_vars, "EXIT")
                    .is_some(),
        );
        (
            saved_termsig_death,
            saved_termsig_trap_status,
            saved_comsub_termsig,
            saved_comsub_drain_permit,
            saved_comsub_parent_exit_armed,
        )
    }

    fn end_inplace_comsub_termsig_scope(
        &mut self,
        (
            saved_termsig_death,
            saved_termsig_trap_status,
            saved_comsub_termsig,
            saved_comsub_drain_permit,
            saved_comsub_parent_exit_armed,
        ): (Option<i32>, Option<i32>, Option<i32>, bool, bool),
    ) {
        self.comsub_drain_permit.set(saved_comsub_drain_permit);
        self.comsub_parent_exit_armed
            .set(saved_comsub_parent_exit_armed);
        let child_termsig = self
            .comsub_termsig_pending
            .replace(saved_comsub_termsig)
            .or_else(|| self.termsig_death_pending.take());
        self.termsig_death_pending = saved_termsig_death;
        self.termsig_death_trap_status = saved_termsig_trap_status;
        if let Some(sig) = child_termsig {
            self.handoff_comsub_termsig_to_parent(sig);
        }
    }
}

fn command_substitution_needs_ast_execution(commands: &[CommandNode]) -> bool {
    commands.iter().any(command_has_ast_substitution_shape)
        || commands
            .iter()
            .any(command_contains_current_shell_substitution)
        || (commands.len() > 1 && commands.iter().all(command_is_ast_list_substitution))
}

// GNU subst.c treats a syntactically command-like $((...)) body as a
// command substitution fallback, even though arithmetic parsing rejects it.
// Keep ordinary arithmetic diagnostics (notably 1/0 and invalid octal 08).
pub(in crate::executor) fn collect_dollar_paren_arithmetic_expansion(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) -> (String, bool) {
    // GNU parse.y parse_comsub -> parse_matched_pair(P_ARITH): after `$((`
    // the scan is plain paren nesting, not an adjacent-`))` search — the
    // second `(` of `$((` is one open, so depth starts at 2 (the `$(` plus
    // that paren) and the word ends when it returns to 0. Quotes and
    // backslash escapes keep their `)`s out of the count.
    let mut expression = String::new();
    let mut paren_depth: usize = 2;
    let mut single = false;
    let mut double = false;
    let mut escaped = false;

    for ch in chars.by_ref() {
        if escaped {
            escaped = false;
            expression.push(ch);
            continue;
        }
        if single {
            expression.push(ch);
            if ch == '\'' {
                single = false;
            }
            continue;
        }
        if double {
            expression.push(ch);
            if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                double = false;
            }
            continue;
        }
        match ch {
            '\\' => {
                escaped = true;
                expression.push(ch);
            }
            '\'' => {
                single = true;
                expression.push(ch);
            }
            '"' => {
                double = true;
                expression.push(ch);
            }
            '(' => {
                paren_depth += 1;
                expression.push(ch);
            }
            ')' => {
                paren_depth -= 1;
                if paren_depth == 0 {
                    expression.push(ch);
                    return (expression, true);
                }
                expression.push(ch);
            }
            _ => expression.push(ch),
        }
    }

    (expression, false)
}

/// GNU subst.c:9727 chk_arithsub — paren-balance check on the inside of
/// `$(( ... ))`: a stray `)` means the construct is really a nested command
/// substitution (`$(( echo ab cde ) )`), not arithmetic. Quotes and
/// backslash escapes are skipped exactly like the C version.
fn arith_sub_parens_balanced(s: &str) -> bool {
    let chars: Vec<char> = s.chars().collect();
    let mut count = 0i32;
    let mut index = 0usize;
    while index < chars.len() {
        match chars[index] {
            '\\' => {
                index += 2;
                continue;
            }
            '\'' | '"' => {
                let quote = chars[index];
                index += 1;
                while index < chars.len() {
                    if quote == '"' && chars[index] == '\\' {
                        index += 2;
                        continue;
                    }
                    if chars[index] == quote {
                        break;
                    }
                    index += 1;
                }
                index += 1;
                continue;
            }
            '(' => count += 1,
            ')' => {
                count -= 1;
                if count < 0 {
                    return false;
                }
            }
            _ => {}
        }
        index += 1;
    }
    count == 0
}

/// Collects a `$[...]` body (chars just past the `[`) through its matching
/// `]`, returning the body text and whether the close was found. This is
/// GNU's extraction machine — subst.c:1361 extract_delimited_string as
/// invoked by subst.c:1301 extract_arithmetic_subst — not plain bracket
/// counting: a backslash or CTLESC passes the next character verbatim (it
/// can neither delimit nor nest, so `$[1\]]` closes at the SECOND `]`),
/// single-quoted, double-quoted and backquote units are skipped whole (a
/// `]` inside one never closes, so `$["]"]` is a complete expansion), and
/// nested `[` / `$[` openers recurse the depth. Plain counting diverged
/// on every one of those shapes (rubash#2374). An unterminated quote unit
/// or exhausted input reports not-closed, like extraction running off the
/// end of the string.
pub(in crate::executor) fn collect_dollar_bracket_arithmetic_expansion(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    segment_bounded: bool,
) -> (String, bool) {
    let (expression, closed) =
        collect_dollar_bracket_arithmetic_expansion_inner(chars, segment_bounded);
    if !closed {
        return (expression, false);
    }
    // The collected body is an arithmetic string in GNU's alphabet
    // (subst.c:1301 extract_arithmetic_subst returns plain text), but
    // the word channels spell a quote character with data carriers —
    // the C0 DATA_* family and the assignment channel's ASSIGN_* family
    // (see markers.rs). Restore the plain characters so the evaluation
    // pipeline's quote machinery (expand_arith_string, subst.c:3981)
    // sees the same string GNU sees: without this an assignment-context
    // body reached evalexp still wearing ASSIGN_DATA_DQUOTE around the
    // text and named the raw carrier as the error token (rubash#2375).
    // The ASSIGN_ESCAPED_* carriers deliberately keep their spelling:
    // they denote a CTLESC-quoted character, not a plain one.
    if !expression.chars().any(|ch| {
        matches!(
            ch,
            crate::executor::markers::ASSIGN_DATA_DQUOTE
                | crate::executor::markers::ASSIGN_DATA_SQUOTE
                | crate::executor::markers::ASSIGN_HOISTED_SQUOTE
                | crate::executor::markers::ASSIGN_DATA_BACKTICK
                | crate::executor::markers::DATA_DQUOTE
                | crate::executor::markers::DATA_SQUOTE
                | crate::executor::markers::DATA_BACKTICK
                | crate::executor::markers::PROTECTED_ESCAPED_SQUOTE
        )
    }) {
        return (expression, true);
    }
    let decoded = expression
        .replace(crate::executor::markers::ASSIGN_DATA_DQUOTE, "\"")
        .replace(
            [
                crate::executor::markers::ASSIGN_DATA_SQUOTE,
                crate::executor::markers::ASSIGN_HOISTED_SQUOTE,
            ],
            "'",
        )
        .replace(crate::executor::markers::ASSIGN_DATA_BACKTICK, "`")
        .replace(crate::executor::markers::DATA_DQUOTE, "\"")
        .replace(crate::executor::markers::DATA_SQUOTE, "'")
        .replace(crate::executor::markers::DATA_BACKTICK, "`")
        // rubash#2227: the assignment-RHS channel re-encodes DATA_SQUOTE
        // (0x17) as PROTECTED_ESCAPED_SQUOTE (0x16) before the walk
        // (expand_embedded_parameters_preserving_escaped_single_quotes),
        // so a plain source `'` inside a `$[...]` body reaches the
        // collector spelled 0x16 — it arms as a single-quote unit and
        // decodes back to `'` exactly like 0x17 (a source `\'` arrives
        // as `\`+0x16 and the backslash-pass arm consumes the pair
        // first, so the escaped spelling never reaches the unit arm).
        .replace(crate::executor::markers::PROTECTED_ESCAPED_SQUOTE, "'");
    (decoded, true)
}

fn collect_dollar_bracket_arithmetic_expansion_inner(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    segment_bounded: bool,
) -> (String, bool) {
    let mut expression = String::new();
    let mut depth: usize = 1;
    let mut pending: Option<char> = None;
    // rubash#2441: in segment-bounded mode the body scan runs inside a
    // double-quoted segment of a raw-text walk, where GNU delimits the
    // segment BEFORE extraction (subst.c:1014 skip_double_quoted has no
    // $[...] case): a raw `"` at the body's top level ends the string
    // the extractor sees, so the span is unclosed there — it must not
    // open a quote unit. Quotes inside nested $( )/${ } units belong to
    // the unit (the segment scanner skips those units whole), tracked
    // by unit_depth; quote/backquote arms consume their own units as
    // before.
    let mut unit_depth: usize = 0;

    loop {
        if segment_bounded
            && unit_depth == 0
            && (pending == Some('"') || (pending.is_none() && chars.peek() == Some(&'"')))
        {
            return (expression, false);
        }
        let ch = match pending.take() {
            Some(ch) => ch,
            None => match chars.next() {
                Some(ch) => ch,
                None => return (expression, false),
            },
        };
        match ch {
            // GNU subst.c:1420-1425 (extract_delimited_string): a
            // backslash or CTLESC passes the next character — it can
            // neither delimit nor nest — and the pair is copied
            // verbatim (extract_delimited_string's result is a raw
            // substring, subst.c:1512-1518); what the pair MEANS is
            // decided later by expand_arith_string's route, not by
            // the extraction (rubash#2374).
            '\\' | CTLESC => {
                expression.push(ch);
                match chars.next() {
                    Some(next) => expression.push(next),
                    None => return (expression, false),
                }
            }
            '\'' | crate::executor::markers::DATA_SQUOTE
                // rubash#2227: the assignment-RHS channel re-encodes 0x17
                // as PROTECTED_ESCAPED_SQUOTE before the walk, so a plain
                // source `'` inside the body arrives spelled 0x16 — same
                // unit semantics (a source `\'` keeps its backslash and
                // is passed by the backslash arm above before this).
                | crate::executor::markers::PROTECTED_ESCAPED_SQUOTE
                | crate::executor::markers::ASSIGN_DATA_SQUOTE
                | crate::executor::markers::ASSIGN_HOISTED_SQUOTE => {
                expression.push(ch);
                loop {
                    match chars.next() {
                        Some(next) => {
                            expression.push(next);
                            // The closer may wear any of the family's
                            // carrier spellings — the channels do not
                            // spell the opener and closer alike (a raw
                            // `'` opening inside double quotes can
                            // close as DATA_SQUOTE, rubash#2374).
                            if matches!(
                                next,
                                '\'' | crate::executor::markers::DATA_SQUOTE
                                    | crate::executor::markers::PROTECTED_ESCAPED_SQUOTE
                                    | crate::executor::markers::ASSIGN_DATA_SQUOTE
                                    | crate::executor::markers::ASSIGN_HOISTED_SQUOTE
                            ) {
                                break;
                            }
                        }
                        None => return (expression, false),
                    }
                }
            }
            '"'
            | '`'
            | crate::executor::markers::DATA_DQUOTE
            | crate::executor::markers::DATA_BACKTICK
            | crate::executor::markers::ASSIGN_DATA_DQUOTE
            | crate::executor::markers::ASSIGN_DATA_BACKTICK => {
                // Quote/backquote unit, skipped whole (subst.c:1361
                // via skip_double_quoted / string_extract). The closer
                // may wear any of the family's carrier spellings.
                let family: &[char] = if matches!(
                    ch,
                    '`' | crate::executor::markers::DATA_BACKTICK
                        | crate::executor::markers::ASSIGN_DATA_BACKTICK
                ) {
                    &[
                        '`',
                        crate::executor::markers::DATA_BACKTICK,
                        crate::executor::markers::ASSIGN_DATA_BACKTICK,
                    ]
                } else {
                    &[
                        '"',
                        crate::executor::markers::DATA_DQUOTE,
                        crate::executor::markers::ASSIGN_DATA_DQUOTE,
                    ]
                };
                expression.push(ch);
                loop {
                    match chars.next() {
                        Some(pass @ ('\\' | CTLESC)) => {
                            expression.push(pass);
                            match chars.next() {
                                Some(next) => expression.push(next),
                                None => return (expression, false),
                            }
                        }
                        Some(next) => {
                            expression.push(next);
                            if family.contains(&next) {
                                break;
                            }
                        }
                        None => return (expression, false),
                    }
                }
            }
            '$' => {
                expression.push(ch);
                match chars.next() {
                    Some('[') => {
                        expression.push('[');
                        depth += 1;
                    }
                    // Segment-bounded mode: a $( )/${ } opener starts a
                    // nested unit the segment scanner skips whole, so
                    // consume it here (counted) instead of re-dispatching
                    // it through pending (rubash#2441).
                    Some(unit_open @ ('(' | '{')) if segment_bounded => {
                        expression.push(unit_open);
                        unit_depth += 1;
                    }
                    Some(other) => pending = Some(other),
                    None => return (expression, false),
                }
            }
            '[' => {
                depth += 1;
                expression.push(ch);
            }
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return (expression, true);
                }
                expression.push(ch);
            }
            _ => {
                if segment_bounded && unit_depth > 0 {
                    match ch {
                        '(' | '{' => unit_depth += 1,
                        ')' | '}' => unit_depth -= 1,
                        _ => {}
                    }
                }
                expression.push(ch);
            }
        }
    }
}

pub(in crate::executor) fn collect_command_substitution_source(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    aliases: &std::collections::HashMap<String, crate::builtins::alias::Alias>,
) -> String {
    collect_command_substitution_source_ex(chars, aliases).0
}

/// Returns the collected source plus whether the closing `)` was found.
/// GNU parse.y parse_comsub reports `unexpected EOF` when the substitution
/// runs past the input; callers that only need the span keep the plain
/// variant.
pub(in crate::executor) fn collect_command_substitution_source_ex(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    aliases: &std::collections::HashMap<String, crate::builtins::alias::Alias>,
) -> (String, bool) {
    let mut depth = 1usize;
    let mut closed = false;
    let mut source = String::new();
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    let mut case_depth = 0usize;
    let mut word = String::new();
    let mut word_boundary = true;
    let mut current_word_boundary = true;
    let mut parameter_depth = 0usize;
    // `case WORD in' chain tracker (GNU special_case_tokens,
    // parse.y:3369-3386 + 3433-3441) — see
    // update_command_substitution_case_depth (rubash#284).
    let mut case_in_stage = 0u8;
    // PST_CASEPAT port (rubash#380): armed between a case's pattern lists
    // and their `)` — see update_command_substitution_case_depth_region.
    let mut case_pattern_region = false;
    // rubash#380: the last significant unquoted char fed to the case word
    // machine — the previous-token witness for the `esac` pattern-text rule
    // (parse.y:3181/3183).
    let mut prev_sig: Option<char> = None;
    // GNU read_token (parse.y:3630-3643): `#` introduces a comment only at
    // a token boundary — after whitespace, a separator (`;&|()<>`), or at
    // the start of the body. `word.is_empty()` alone is wrong: `$`, quotes,
    // escapes and other non-alphanumeric word characters never reach `word`,
    // so `$(echo $#)` and `$(echo 'a'#b)` would misread `#` as a comment.
    let mut token_boundary = true;

    while let Some(source_ch) = chars.next() {
        if escaped {
            source.push(source_ch);
            escaped = false;
            token_boundary = false;
            // A backslash-quoted character is word text (placeholder:
            // `c\ase` is not `case`), so a following `#` stays mid-word
            // (`\;#` in comsub1.sub).
            word.push('\u{1}');
            continue;
        }
        if source_ch == '\\' && !single {
            source.push(source_ch);
            escaped = true;
            token_boundary = false;
            continue;
        }
        // `${` opens parameter text: inside it `#` is a parameter operator
        // (e.g. `${#x}`), never a comment introducer.
        if source_ch == '$' && !single && chars.peek().copied() == Some('{') {
            if !double {
                // rubash#4031 graft: bounded lookahead for the FUNSUB_CHAR
                // predicate (see embedded_parameters.rs) — no full collect
                // of the remaining input for ordinary `${...}`.
                let mut lookahead = chars.clone();
                let funsub_open = lookahead.next() == Some('{')
                    && lookahead
                        .next()
                        .is_some_and(|c| matches!(c, ' ' | '\t' | '\n' | '|'));
                if funsub_open {
                    let rest: String = chars.clone().collect();
                    if let Some(len) = crate::lexer::skip_funsub_body_byte_len(&rest) {
                        source.push(source_ch);
                        source.push_str(&rest[..len]);
                        for _ in rest[..len].chars() {
                            chars.next();
                        }
                        word.push('\u{1}');
                        word_boundary = false;
                        token_boundary = false;
                        continue;
                    }
                }
            }
            source.push(source_ch);
            chars.next();
            source.push('{');
            parameter_depth += 1;
            token_boundary = false;
            continue;
        }
        if source_ch == '}' && parameter_depth > 0 {
            source.push(source_ch);
            parameter_depth -= 1;
            token_boundary = false;
            continue;
        }
        if source_ch == '#' && !single && !double && token_boundary && parameter_depth == 0 {
            source.push(source_ch);
            while let Some(comment_ch) = chars.peek().copied() {
                if comment_ch == '\n' {
                    break;
                }
                source.push(comment_ch);
                chars.next();
            }
            word.clear();
            word_boundary = true;
            current_word_boundary = true;
            token_boundary = true;
            continue;
        }
        if source_ch == '`' && !single {
            source.push(source_ch);
            token_boundary = false;
            let mut backtick_escaped = false;
            for backtick_ch in chars.by_ref() {
                source.push(backtick_ch);
                if backtick_escaped {
                    backtick_escaped = false;
                    continue;
                }
                if backtick_ch == '\\' {
                    backtick_escaped = true;
                    continue;
                }
                if backtick_ch == '`' {
                    break;
                }
            }
            continue;
        }
        // GNU parse.y:4463-4470 (parse_comsub peeks `$((` and hands the
        // whole construct to the P_ARITH matched-pair scan) + parse.y:4970
        // (parse_arith_cmd): a `$((...))` the gate classifies as
        // arithmetic is ONE opaque unit for this collector — copy it
        // verbatim. Without this arm the unit's parens merely depth-count
        // below, so a shift `<<` inside it reaches the heredoc arm and the
        // "body" swallows the substitution's closing parens (rubash#2930).
        // A subshell-or-list verdict falls through to the per-char walk.
        if source_ch == '$' && !single && !double && chars.peek().copied() == Some('(') {
            let rest: String = chars.clone().collect();
            // `rest` begins at the `((` opener itself — exactly the
            // gate's documented contract — so it is passed unchanged.
            if rest.starts_with('(') && crate::lexer::dollar_double_paren_is_arithmetic(&rest) {
                source.push(source_ch);
                for _ in 0..2 {
                    if let Some(c) = chars.next() {
                        source.push(c);
                    }
                }
                let mut arith_depth = 0usize;
                let mut arith_single = false;
                let mut arith_double = false;
                let mut arith_escaped = false;
                while let Some(arith_ch) = chars.next() {
                    source.push(arith_ch);
                    if arith_escaped {
                        arith_escaped = false;
                        continue;
                    }
                    if arith_single {
                        if arith_ch == '\'' {
                            arith_single = false;
                        }
                        continue;
                    }
                    if arith_double {
                        if arith_ch == '\\' {
                            arith_escaped = true;
                        } else if arith_ch == '"' {
                            arith_double = false;
                        }
                        continue;
                    }
                    match arith_ch {
                        '\\' => arith_escaped = true,
                        '\'' => arith_single = true,
                        '"' => arith_double = true,
                        '(' => arith_depth += 1,
                        ')' if arith_depth > 0 => arith_depth -= 1,
                        ')' if chars.peek().copied() == Some(')') => {
                            chars.next();
                            source.push(')');
                            break;
                        }
                        _ => {}
                    }
                }
                token_boundary = false;
                continue;
            }
        }
        if source_ch == '<' && !single && !double && chars.peek().copied() == Some('<') {
            let mut lookahead = chars.clone();
            lookahead.next();
            if lookahead.peek().copied() == Some('<') {
                // parse.y:3692-3704 read_token: after `<<` one more char is
                // read and a third `<` returns LESS_LESS_LESS — `<<<` is ONE
                // here-string operator (grammar parse.y:664
                // `LESS_LESS_LESS WORD`), never a heredoc opener. Consume all
                // three bytes here so the loop does not re-enter this branch
                // at the second `<` (whose one-char-shifted lookahead no
                // longer sees the third) and misread `<<< y)` as `<<` with
                // delimiter `y` plus an unterminated body — rubash#304:
                // `echo $(echo hi <<< y)#tail` reported an unclosed `)`
                // because the heredoc header scan ate the closer as body
                // data. The redirection operator ends the token, so a `#`
                // after it starts a comment exactly like GNU's read_token
                // (`$(echo hi <<< #x)` is an unclosed substitution).
                source.push(source_ch);
                chars.next();
                source.push('<');
                chars.next();
                source.push('<');
                token_boundary = true;
                continue;
            }
            if lookahead.peek().copied() != Some('<') {
                source.push(source_ch);
                chars.next();
                source.push('<');
                // `<<-` is ONE operator word carrying the tab-strip dash
                // (parse.y redirection). With a blank between `<<` and the
                // word the dash is delimiter TEXT instead — GNU:
                // `cat << -EOF` names `-EOF` (no strip), `cat <<- EOF`
                // strips and names `EOF`.
                let mut strip_tabs = false;
                if chars.peek().copied() == Some('-') {
                    strip_tabs = true;
                    chars.next();
                    source.push('-');
                }
                // Blanks between the operator and the delimiter word are
                // not delimiter text (`cat << EOF` names `EOF`).
                while let Some(&blank) = chars.peek() {
                    if !matches!(blank, ' ' | '\t') {
                        break;
                    }
                    chars.next();
                    source.push(blank);
                }
                // Delimiter text with quoting resolved the way the parser
                // reports it (make_cmd.c heredoc delimiter): quote bytes are
                // removed and a backslash contributes its escaped character.
                // `<<\)` names delimiter `)`; leaving the backslash in made
                // the body comparison impossible (comsub-eof5.sub `cat <<\)`).
                let mut delimiter = String::new();
                let mut header_single = false;
                let mut header_double = false;
                while let Some(&header_ch) = chars.peek() {
                    match header_ch {
                        '\'' if !header_double => header_single = !header_single,
                        '"' if !header_single => header_double = !header_double,
                        // An unquoted `)` ends the `<<word` header -- GNU's
                        // parser tokenizes it as the substitution closer
                        // (PST_EOFTOKEN), not as delimiter text.
                        ')' if !header_single && !header_double => break,
                        // rubash#703: the delimiter word ends at the first
                        // unquoted blank or shell metacharacter, exactly
                        // like read_token_word (parse.y:5688 shellbreak) and
                        // the lexer's own heredoc header scan
                        // (lexer/heredoc_scan.rs skip_heredoc_in_chars_core).
                        // `cat <<EOF | cat` declares `EOF` and leaves
                        // `| cat` on the header line; scanning the word past
                        // the blank made the delimiter `EOF | cat`, so the
                        // `EOF` terminator line never matched and the
                        // collector swallowed the rest of the script
                        // looking for it — `echo "X=$(cat <<EOF | cat` +
                        // `body` + `EOF` + `)"` died with
                        // `unexpected EOF while looking for matching )'`
                        // while GNU prints X=body.
                        _ if !header_single
                            && !header_double
                            && (header_ch.is_whitespace()
                                || matches!(header_ch, ';' | '|' | '&' | '(' | '<' | '>')) =>
                        {
                            break;
                        }
                        '\\' if !header_single => {
                            chars.next();
                            source.push(header_ch);
                            if let Some(&escaped) = chars.peek() {
                                chars.next();
                                source.push(escaped);
                                if escaped != '\n' {
                                    delimiter.push(escaped);
                                }
                            }
                            continue;
                        }
                        _ => delimiter.push(header_ch),
                    }
                    chars.next();
                    source.push(header_ch);
                }
                if !delimiter.is_empty() {
                    let mut body_line = String::new();
                    for body_ch in chars.by_ref() {
                        // GNU make_cmd.c:605-611 (PST_EOFTOKEN): a heredoc
                        // body line that starts with the delimiter and
                        // carries the eof token `)` later on ends the
                        // document as if it hit EOF; the `)` is pushed back
                        // to the parser input, where it closes the command
                        // substitution. A `)` inside an ordinary body line
                        // is data (`x=$(cat <<EOF` + `this paren ) ...`),
                        // while `EOF)` both ends the document and closes
                        // the substitution. Text between the delimiter and
                        // the `)` stays in the collected source the way
                        // GNU's ungets feeds it back to the comsub parser.
                        if body_ch == ')'
                            && (if strip_tabs {
                                body_line.trim_start_matches('\t')
                            } else {
                                body_line.as_str()
                            })
                            .starts_with(delimiter.as_str())
                        {
                            closed = true;
                            break;
                        }
                        source.push(body_ch);
                        if body_ch == '\n' {
                            // `<<-` strips leading tabs on the terminator
                            // line the same way the `)` check above does.
                            let terminator = if strip_tabs {
                                body_line.trim_start_matches('\t')
                            } else {
                                body_line.as_str()
                            };
                            if terminator.trim_end() == delimiter {
                                break;
                            }
                            body_line.clear();
                        } else {
                            body_line.push(body_ch);
                        }
                    }
                    if closed {
                        break;
                    }
                }
                // A heredoc terminator ends on its own line, so the next
                // character begins a fresh token.
                token_boundary = true;
                continue;
            }
        }

        let rest = chars.clone().collect::<String>();
        // GNU parse.y alias_expand_token: inside a command substitution
        // body, alias expansion happens while parsing, so an alias for
        // `case` (e.g. `alias switch=case`) is recognized as the `case`
        // reserved word.  collect_command_substitution_source must track
        // case_depth through such aliases so a `)` in a case pattern does
        // not prematurely close the substitution (comsub5.sub: `echo $(
        // switch foo in foo) echo ok 2;; esac )`).  Check the word before
        // update_command_substitution_case_depth clears it.
        let word_for_alias = word.clone();
        let boundary_for_alias = current_word_boundary;
        let alias_case_delta =
            if !single && !double && !word_for_alias.is_empty() && boundary_for_alias {
                if let Some(alias) = aliases.get(&word_for_alias) {
                    match alias.value.split_whitespace().next() {
                        Some("case") => Some(1i32),
                        Some("esac") => Some(-1i32),
                        _ => None,
                    }
                } else {
                    None
                }
            } else {
                None
            };
        update_command_substitution_case_depth_region(
            source_ch,
            single,
            double,
            &mut word,
            &mut case_depth,
            &mut word_boundary,
            &mut current_word_boundary,
            &rest,
            &mut case_in_stage,
            &mut case_pattern_region,
            prev_sig,
        );
        if !single && !double && crate::lexer::esac_prev_token_char(source_ch) {
            prev_sig = Some(source_ch);
        }
        if let Some(delta) = alias_case_delta {
            if delta > 0 {
                case_depth += 1;
                // An alias for `case' starts the same `case WORD in' chain
                // the reserved word does (GNU alias expansion happens at
                // read time, parse.y alias_expand_token).
                case_in_stage = 1;
            } else {
                case_depth = case_depth.saturating_sub(1);
                case_in_stage = 0;
            }
        }
        match source_ch {
            // GNU parse.y:5541-5549 (read_token_word, shellexp branch): `$'`
            // is ONE self-contained ANSI-C quoted unit — parse_matched_pair
            // with P_ALLOWESC lets a backslash escape ANY following
            // character, including the closing `'`. The comsub body extent
            // is decided by that same reader (parse.y:4451 parse_comsub
            // runs yyparse with shell_eof_token = `)`), so in
            // `$(echo foo$'\''bar)` the unit ends at its third quote and
            // the following `)` is the substitution closer (rubash#384).
            // The lexer scanner (skip.rs skip_cmd_subst `$'` arm) already
            // consumes the unit; without the same invariant here `\'`
            // flips plain single-quote state and the closer looks quoted,
            // producing a spurious `unexpected EOF while looking for
            // matching `)'`.
            '$' if !single && !double && chars.peek().copied() == Some('\'') => {
                source.push(source_ch);
                chars.next();
                source.push('\'');
                let mut ansi_escaped = false;
                for ansi_ch in chars.by_ref() {
                    source.push(ansi_ch);
                    if ansi_escaped {
                        ansi_escaped = false;
                        continue;
                    }
                    if ansi_ch == '\\' {
                        ansi_escaped = true;
                    } else if ansi_ch == '\'' {
                        break;
                    }
                }
            }
            '\'' if !double => {
                single = !single;
                token_boundary = false;
                source.push(source_ch);
            }
            '"' if !single => {
                double = !double;
                token_boundary = false;
                source.push(source_ch);
            }
            '(' if !single && !double && case_depth == 0 => {
                depth += 1;
                source.push(source_ch);
            }
            ')' if !single && !double && case_depth == 0 => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    closed = true;
                    break;
                }
                source.push(source_ch);
            }
            ')' if !single && !double => {
                source.push(source_ch);
            }
            _ => source.push(source_ch),
        }
        // Quoted characters are word text handled by the quote arms; the
        // boundary only tracks characters the live tokenizer sees.
        if !single && !double {
            token_boundary = source_ch.is_whitespace()
                || matches!(source_ch, ';' | '&' | '|' | '(' | ')' | '<' | '>');
        }
    }

    // GNU parse.y parse_comsub feeds the collected body to the parser
    // verbatim — a `\"` inside is an escaped-quote token the INNER lexer
    // dequotes at execution time (PST_NOEXPAND keeps the backslash in the
    // token, parse.y:5366-5375). Post-processing the body with
    // unescape_storage_command_substitution_source stripped `\"` to `"`,
    // so the inner parse saw a syntactic quote and dropped it
    // (`$(echo $((x)) | echo "\"q\"")` printed `q` instead of `"q"`).
    (source, closed)
}

fn command_substitution_status(result: Result<(), ExecuteError>, exit_code: i32) -> i32 {
    match result {
        Ok(()) => exit_code,
        Err(ExecuteError::Return(status)) => status,
        Err(ExecuteError::ExitCode(status)) | Err(ExecuteError::ExpansionFailure(status)) => status,
        Err(_) => 1,
    }
}

fn command_has_ast_substitution_shape(command: &CommandNode) -> bool {
    command.and_or_list.is_some()
        || command.inverted_command.is_some()
        || command.background_command.is_some()
        || command_has_here_string_substitution(command)
        || command_has_compound_substitution(command)
}

fn command_has_compound_substitution(command: &CommandNode) -> bool {
    command.pipeline_command.as_ref().is_some_and(|pipeline| {
        pipeline
            .stages
            .iter()
            .any(command_has_compound_substitution)
    }) || command
        .and_or_list
        .as_ref()
        .is_some_and(|list| list.commands.iter().any(command_has_compound_substitution))
        || command
            .inverted_command
            .as_ref()
            .is_some_and(|inverted| command_has_compound_substitution(&inverted.command))
        || command
            .time_command
            .as_ref()
            .is_some_and(|time| command_has_compound_substitution(&time.command))
        || command.for_command.is_some()
        || command.if_command.is_some()
        || command.loop_command.is_some()
        || command.select_command.is_some()
        || command.case_command.is_some()
        || command.coproc_command.is_some()
        || command.subshell_command.is_some()
        || command.brace_group.is_some()
        || command.arithmetic_command.is_some()
        || command.conditional_command.is_some()
}

fn command_contains_current_shell_substitution(command: &CommandNode) -> bool {
    command
        .words
        .iter()
        .any(|word| word_contains_current_shell_command_substitution(word))
}

fn command_has_here_string_substitution(command: &CommandNode) -> bool {
    command.here_string.is_some()
        || command
            .heredoc_redirects
            .iter()
            .any(|redirect| redirect.here_string)
        || command.pipeline_command.as_ref().is_some_and(|pipeline| {
            pipeline
                .stages
                .iter()
                .any(command_has_here_string_substitution)
        })
        || command.and_or_list.as_ref().is_some_and(|list| {
            list.commands
                .iter()
                .any(command_has_here_string_substitution)
        })
        || command
            .inverted_command
            .as_ref()
            .is_some_and(|inverted| command_has_here_string_substitution(&inverted.command))
        || command
            .time_command
            .as_ref()
            .is_some_and(|time| command_has_here_string_substitution(&time.command))
}

fn command_is_ast_list_substitution(command: &CommandNode) -> bool {
    if !command_has_simple_substitution_shape(command) {
        return false;
    }
    if !command.assignments.is_empty() {
        return true;
    }
    matches!(
        command.words.first().map(String::as_str),
        Some("echo" | "printf" | "true" | "false" | ":" | "pwd")
    )
}

fn command_has_simple_substitution_shape(command: &CommandNode) -> bool {
    command.pipeline_command.is_none()
        && command.and_or_list.is_none()
        && command.inverted_command.is_none()
        && command.background_command.is_none()
        && command.time_command.is_none()
        && command.for_command.is_none()
        && command.if_command.is_none()
        && command.loop_command.is_none()
        && command.select_command.is_none()
        && command.case_command.is_none()
        && command.coproc_command.is_none()
        && command.subshell_command.is_none()
        && command.brace_group.is_none()
        && command.arithmetic_command.is_none()
        && command.conditional_command.is_none()
}

fn command_substitution_uses_specialized_path(
    _executor: &Executor,
    source: &str,
    words: &[String],
) -> bool {
    command_substitution_contains_heredoc(source)
        || (words.iter().any(|word| word == "|")
            && !command_substitution_contains_here_string(source))
        || words.first().map(String::as_str) == Some("time")
        // rubash#375 second cut: shape-only cd/pwd admission. The helper
        // returns Some for every body passing its shape gate (both failure
        // arms yield Some(String::new())), so the old full probe — a whole
        // expand_word + CreateFileW/GetFinalPathNameByHandleW round trip whose
        // result was discarded before the real expansion paid it again — is
        // equivalent to the shared shape predicate. See
        // command_substitution_cd_pwd_shape for the pinned equivalence.
        || crate::executor::command_substitution::command_substitution_cd_pwd_shape(source)
            .is_some()
}

fn command_substitution_words_contain_here_string(words: &[String]) -> bool {
    words
        .iter()
        .any(|word| word == "<<<" || word.ends_with("<<<"))
}

/// Whitelist admission for the word-level function-call substitution
/// shortcut. GNU subst.c:7143 command_substitute hands the body to
/// parse_and_execute unconditionally; the shortcut is equivalent only when
/// `split_shell_words` reproduces the real token stream exactly — every
/// character is plain word text or inline whitespace, so no quote is
/// stripped (a stripped quote also erases field-split/glob suppression:
/// `$(f "$x")` split `$x` into three args, issue #116), no escape produces
/// a carrier, no `$`/backtick expands, no `*`/`?`/`~`/`[...]` pattern or
/// redirection/operator character needs the lexer, and no `""` empty word
/// is dropped. `source` is the raw body; `words` are the post-alias split
/// words, checked too because alias expansion can inject characters the
/// source never contained.
fn command_substitution_function_call_is_trivial(source: &str, words: &[String]) -> bool {
    fn plain_char(ch: char) -> bool {
        ch.is_ascii_alphanumeric()
            || matches!(
                ch,
                '_' | '-' | '.' | ',' | '/' | ':' | '=' | '+' | '%' | '@'
            )
    }
    source
        .chars()
        .all(|ch| ch == ' ' || ch == '\t' || plain_char(ch))
        && words
            .iter()
            .all(|word| !word.is_empty() && word.chars().all(plain_char))
}

/// Builtin commands whose command-substitution output is produced by the
/// non-mut special-case dispatch in `expand_command_substitution` (echo,
/// printf, cat, basename, ...). Routing these through that path keeps nested
/// `"$(...)"` argument quote handling consistent with Bash.
fn is_specialized_command_substitution_word(words: &[String]) -> bool {
    matches!(
        words.first().map(String::as_str),
        Some(
            "echo"
                | "printf"
                | "cat"
                | "basename"
                | "umask"
                | "ulimit"
                | "pwd"
                | "type"
                | "kill"
                | "trap"
                | "mktemp"
                | "set"
                | "export"
                | "true"
                | ":"
        )
    )
}

fn command_substitution_contains_here_string(source: &str) -> bool {
    let mut chars = source.chars().peekable();
    let mut single = false;
    let mut double = false;
    let mut escaped = false;

    while let Some(ch) = chars.next() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' && !single {
            escaped = true;
            continue;
        }
        match ch {
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '<' if !single && !double && chars.peek().copied() == Some('<') => {
                chars.next();
                if chars.peek().copied() == Some('<') {
                    return true;
                }
            }
            _ => {}
        }
    }

    false
}

fn command_substitution_contains_heredoc(source: &str) -> bool {
    let mut chars = source.chars().peekable();
    let mut single = false;
    let mut double = false;
    let mut escaped = false;

    while let Some(ch) = chars.next() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' && !single {
            escaped = true;
            continue;
        }
        match ch {
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '<' if !single && !double && chars.peek().copied() == Some('<') => {
                chars.next();
                if chars.peek().copied() == Some('<') {
                    chars.next();
                    continue;
                }
                return true;
            }
            _ => {}
        }
    }

    false
}
/// GNU parse.y:3177-3186 CHECK_FOR_RESERVED_WORD + parser.h:29 PST_CASEPAT
/// port (rubash#380): inside a case pattern list, a reserved-word-looking
/// word is a PATTERN, not the keyword — `$(case y in (b|case) echo x;; esac)`
/// must not count the pattern-position `case` and lose the closing `)`.
/// Region armed at the case's `in` (parse.y:3379/3396 set PST_CASEPAT),
/// re-armed at the `;;`/`;&`/`;;&` clause terminators (parse.y:3710/3759),
/// disarmed at the `)` that closes a pattern list (parse.y:3787-3788) and
/// at a recognized `esac` (parse.y:3186). A single `;` inside a clause body
/// does NOT re-arm it — GNU accepts a nested `case` there (probe 2026-10-02:
/// `$(case b in (b) :; case b in (b) echo IN;; esac;; esac)` prints IN).
// wide flat parameter list mirrors the upstream bash call shape
#[allow(clippy::too_many_arguments)]
pub(in crate::executor) fn update_command_substitution_case_depth_region(
    ch: char,
    single: bool,
    double: bool,
    word: &mut String,
    case_depth: &mut usize,
    word_boundary: &mut bool,
    current_word_boundary: &mut bool,
    rest: &str,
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
                // parse.y:3787-3788: `)` closes the pattern list, the
                // clause body begins (reserved words live again).
                *case_pattern_region = false;
            } else if ch == ';' && (rest.starts_with(';') || rest.starts_with('&')) {
                // parse.y:3710/3759: `;;`, `;&` and `;;&` end the clause
                // body — the next pattern list begins.
                *case_pattern_region = true;
            }
            if *case_pattern_region && *case_in_stage == 3 && matches!(ch, '(' | '|') {
                // A `(` pattern-list opener (parse.y:3183's phantom Posix
                // rule 4: `esac` directly after `(` is a pattern too) or a
                // `|` pattern separator ends the directly-after-`in` window
                // in which an `esac` closes an empty case (parse.y:3433-
                // 3441 needs last_read_token == IN). Demote the stage so
                // the empty-case arm cannot fire for `(esac)`.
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
    // (stage 1 -> 2); specific arms below may then rewrite the stage. See
    // the stage-tracker comment on the skip.rs twin for the GNU citations
    // (special_case_tokens parse.y:3369-3386 + 3433-3441, rubash#284).
    let completing_after_case = *case_in_stage == 1;
    if completing_after_case {
        *case_in_stage = 2;
    }

    // parse.y:3177: inside PST_CASEPAT only ESAC may still be the keyword.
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
            // reserved-word boundary.
            *case_in_stage = 3;
            // parse.y:3379/3396: the IN of a case arms the pattern region.
            *case_pattern_region = true;
            true
        }
        "esac" if *case_in_stage == 3 => {
            // GNU parse.y:3433-3441: `esac' directly after IN is ESAC — the
            // empty case `case WORD in esac' — unconditionally.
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
            // evidence could come from a construct outside the case.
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
            if !completing_after_case && *case_in_stage != 2 {
                *case_in_stage = 0;
            }
            false
        }
    };
    if *case_depth > 0 {
        if ch == ')' && *case_pattern_region {
            *case_pattern_region = false;
        } else if ch == ';' && (rest.starts_with(';') || rest.starts_with('&')) {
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

fn finalize_here_string_expansion(expanded: &str) -> String {
    let carrier_decoded = crate::executor::markers::decode_word_position_carriers(expanded);
    let dequoted = crate::executor::markers::dequote_ctlesc_pairs_cow(&carrier_decoded);
    let sentinel_stripped = crate::executor::markers::strip_split_on_spaces_sentinel(&dequoted);
    let ansi_stripped = crate::executor::markers::strip_ansi_c_ifs_guard(&sentinel_stripped);
    let decoded = crate::executor::execution_misc::decode_command_substitution_payload(
        &crate::executor::markers::restore_bare_sentinels(
            &ansi_stripped,
            &[
                (crate::executor::markers::DATA_BACKSLASH, "\\"),
                (crate::executor::markers::PROTECTED_BACKSLASH, "\\"),
            ],
        ),
    );
    crate::executor::execution_misc::decode_stdin_body_enq(&decoded)
}
/// Segment walker for the here-string word: a top-level `'...'` span is
/// literal (GNU subst.c:11882-11886); `$'...'` gets ANSI-C decoding;
/// `"..."` spans and unquoted segments go through the heredoc-mode
/// expansion walker, where a `'` inside double quotes is data (parse.y
/// read_token_word's double-quote scanner never opens single-quote
/// state). Substitution units (`$(...)`, `${...}`, `` `...` ``) own
/// their internal quoting (parse.y parse_matched_pair), so the bare-
/// segment scanner skips them whole instead of reading their quotes as
/// span delimiters.
fn expand_here_string_segments_with(
    raw: &str,
    mut expand_segment: impl FnMut(&str, &mut String),
) -> String {
    let chars: Vec<char> = raw.chars().collect();
    let mut output = String::new();
    let mut index = 0usize;

    while index < chars.len() {
        if chars[index] == '$' && matches!(chars.get(index + 1), Some('\'' | '"')) {
            let quote = chars[index + 1];
            if let Some(end) = crate::executor::compound_exec::quoted_case_pattern_end(
                &chars,
                index + 2,
                quote,
                quote == '\'',
            ) {
                let body: String = chars[index + 2..end].iter().collect();
                if quote == '\'' {
                    output.push_str(&crate::executor::parse_helpers::decode_ansi_c_escapes(
                        &body,
                    ));
                } else {
                    expand_segment(&body, &mut output);
                }
                index = end + 1;
                continue;
            } else {
                // Unclosed unit: advance as data rather than spin.
                output.push(chars[index]);
                index += 1;
                continue;
            }
        }

        if chars[index] == '\'' {
            if let Some(end) = crate::executor::compound_exec::quoted_case_pattern_end(
                &chars,
                index + 1,
                '\'',
                false,
            ) {
                output.push_str(&chars[index + 1..end].iter().collect::<String>());
                index = end + 1;
                continue;
            } else {
                output.push(chars[index]);
                index += 1;
                continue;
            }
        }

        if chars[index] == '"' {
            if let Some(end) = crate::executor::compound_exec::quoted_case_pattern_end(
                &chars,
                index + 1,
                '"',
                false,
            ) {
                let body: String = chars[index + 1..end].iter().collect();
                expand_segment(&body, &mut output);
                index = end + 1;
                continue;
            } else {
                output.push(chars[index]);
                index += 1;
                continue;
            }
        }

        let mut pending_start = index;
        while index < chars.len()
            && chars[index] != '\''
            && chars[index] != '"'
            && !(chars[index] == '$' && matches!(chars.get(index + 1), Some('\'' | '"')))
        {
            if chars[index] == '$' && chars.get(index + 1) == Some(&'(') {
                if let Some(close) =
                    crate::lexer::skip_parenthesized_unit_corrected(&chars, index + 1)
                {
                    index = close.min(chars.len());
                    continue;
                }
            }
            if chars[index] == '$' && chars.get(index + 1) == Some(&'{') {
                if let Some(close) =
                    crate::executor::compound_exec::skip_braced_case_pattern_unit(&chars, index + 1)
                {
                    index = close + 1;
                    continue;
                }
            }
            if chars[index] == '`' {
                index += 1;
                while index < chars.len() && chars[index] != '`' {
                    if chars[index] == '\\' && index + 1 < chars.len() {
                        index += 1;
                    }
                    index += 1;
                }
                if index < chars.len() {
                    index += 1;
                }
                continue;
            }
            if chars[index] == '\\' && index + 1 < chars.len() {
                // GNU parse.y:5366-5398 read_token_word: an unquoted
                // backslash quotes exactly the next character, which
                // survives as a quoted literal (got_escaped_character,
                // parse.y:5694-5706). Flush the pending expandable run,
                // then emit the escaped character as data.
                if pending_start < index {
                    let segment: String = chars[pending_start..index].iter().collect();
                    expand_segment(&segment, &mut output);
                }
                output.push(chars[index + 1]);
                index += 2;
                pending_start = index;
                continue;
            }
            index += 1;
        }
        if pending_start < index {
            let segment: String = chars[pending_start..index].iter().collect();
            expand_segment(&segment, &mut output);
        }
    }

    output
}

#[cfg(test)]
mod case_pattern_region_tests {
    use super::update_command_substitution_case_depth_region;

    /// Drive the word machine over `source`, one char per call, and return
    /// the final (case_depth, case_pattern_region).
    fn scan(source: &str) -> (usize, bool) {
        let mut word = String::new();
        let mut case_depth = 0usize;
        let mut word_boundary = true;
        let mut current_word_boundary = true;
        let mut case_in_stage = 0u8;
        let mut region = false;
        // rubash#380: the `esac` previous-token witness — the last
        // significant char fed before the current one.
        let mut prev_sig: Option<char> = None;
        // The machine completes a word only AT a delimiter character, so a
        // source that ends with the bare final word never closes it — append
        // the newline separator a real comsub body's `)` supplies.
        let mut source = source.to_string();
        source.push('\n');
        let chars: Vec<char> = source.chars().collect();
        for (index, ch) in chars.iter().copied().enumerate() {
            let rest: String = chars[index + 1..].iter().collect();
            update_command_substitution_case_depth_region(
                ch,
                false,
                false,
                &mut word,
                &mut case_depth,
                &mut word_boundary,
                &mut current_word_boundary,
                &rest,
                &mut case_in_stage,
                &mut region,
                prev_sig,
            );
            if crate::lexer::esac_prev_token_char(ch) {
                prev_sig = Some(ch);
            }
        }
        (case_depth, region)
    }

    #[test]
    fn pattern_position_case_is_not_the_keyword() {
        // rubash#380: `$(case y in (b|case) echo x;; esac)` — the pattern
        // `case` must not inflate case_depth (GNU parse.y:3177-3186
        // PST_CASEPAT).
        assert_eq!(scan("case y in (b|case) echo x;; esac"), (0, false));
        assert_eq!(scan("case y in (case) echo x;; esac"), (0, false));
        assert_eq!(scan("case y in case) echo x;; esac"), (0, false));
        assert_eq!(scan("case y in b|case) echo x;; esac"), (0, false));
    }

    #[test]
    fn plain_case_clauses_still_count() {
        assert_eq!(scan("case y in (b) echo x;; esac"), (0, false));
        assert_eq!(scan("case y in b) echo x;; esac"), (0, false));
        // Nested case in a clause body stays balanced.
        assert_eq!(
            scan("case y in (b) case q in (c) :;; esac;; esac"),
            (0, false)
        );
    }

    #[test]
    fn empty_case_and_clause_terminators() {
        // `case WORD in esac` closes at the directly-after-in esac
        // (parse.y:3433-3441)...
        assert_eq!(scan("case y in esac"), (0, false));
        // ...but `(esac` is a pattern (phantom rule 4, parse.y:3183) —
        // the count stays open until the real esac.
        assert_eq!(scan("case y in (esac) :;; esac"), (0, false));
        // A clause terminator re-arms the region: a keyword in the NEXT
        // pattern list is a pattern.
        assert_eq!(scan("case y in (a) :;; (case) :;; esac"), (0, false));
        assert_eq!(scan("case y in b) :;; case*|z) :;; esac"), (0, false));
    }

    /// rubash#380 `esac` previous-token rule (parse.y:3177-3186
    /// CHECK_FOR_RESERVED_WORD): `esac' is WORD data only when the
    /// previous token is `|' (Posix rule 4) or the pattern-list `('
    /// (phantom rule 4); every other boundary `esac' — after `;;', at a
    /// clause-body start — is the ESAC keyword. The old
    /// `)`-then-evidence forward lookahead misjudged `;; esac)` whenever
    /// a construct outside the case supplied the evidence (nested comsub
    /// bodies). GNU-verified vs WSL bash 5.3.0.
    #[test]
    fn esac_after_pipe_or_pattern_paren_is_pattern_text() {
        // `a|esac` / `(esac)` / `(case|esac)`: pattern text — the depth
        // only returns at the final keyword `esac`.
        assert_eq!(scan("case b in a|esac) x;; esac"), (0, false));
        assert_eq!(scan("case b in (esac) x;; esac"), (0, false));
        assert_eq!(scan("case y in (case|esac) x;; esac"), (0, false));
        // Word characters of the completing word are NOT the previous
        // token: `(case|esac)` must not read `esac` as following a word.
        assert_eq!(scan("case y in (b|case) x;; esac"), (0, false));
    }

    #[test]
    fn esac_after_clause_separator_is_the_keyword() {
        // After `;;` (region re-armed) the `esac` closes the case.
        assert_eq!(scan("case b in (b) n;; esac"), (0, false));
        // Clause-body start (`x) esac`): PST_CASEPAT is off, the `esac`
        // is the keyword (GNU errors later on the stray `;;` — the depth
        // must return here).
        assert_eq!(scan("case b in x) esac;; esac"), (0, false));
        // The nested-comsub shape from the issue: the inner `;;` before
        // the inner `esac` belongs to the INNER case, not evidence for a
        // forward lookahead.
        assert_eq!(
            scan("case y in (b) echo $(case b in (b) n;; esac);; esac"),
            (0, false)
        );
    }
}
