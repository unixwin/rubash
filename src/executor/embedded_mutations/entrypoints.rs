//! Public wrapper entrypoints for mutable embedded parameter expansion.

use super::*;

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

    /// Expand raw input whose escapes are still syntax (GNU subst.c:11614
    /// expand_word_internal). Both eval operand paths pass source slices
    /// here, so an escaped dollar must survive until eval reparses it.
    /// In the prompt-render walk (expand_prompt_string_mut), the input is
    /// decode_prompt_string's output — synthetic text whose backslash
    /// pairs are the decoder's own quoting (a non-root `\$` is emitted
    /// backslash-quoted so this pass keeps the dollar literal,
    /// parse.y:6586-6592), NOT lexer-cooked word text. The rubash#4195
    /// cooked-word gate therefore stays off for this entry: a raw `\`
    /// here is escape syntax the general `\` arm must resolve, exactly
    /// like the operator-half entry below.
    pub(in crate::executor) fn expand_raw_embedded_parameters_mut(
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
}
