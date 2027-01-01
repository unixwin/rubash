use super::*;
use crate::executor::markers::STORAGE_WORD_PREFIX;

mod assignment_apply;
mod fragment_analysis;
mod operator_context_and_ascii;
mod quote_helpers;
mod routed_body;

pub(in crate::executor) use fragment_analysis::word_has_assignment_fragment;
use fragment_analysis::*;
use operator_context_and_ascii::*;
use quote_helpers::*;
pub(in crate::executor) use quote_helpers::{
    decode_double_quotes_in_quoted_parameter_word, dequote_stored_parameter_value,
    restore_deferred_operator_backslashes, unescape_parameter_operator_result,
};

/// The RUBASH_TRACE_APPAE debug switch is fixed for the process lifetime,
/// so read it once (same contract as trace_stdio_write's cached switch): a
/// raw std::env::var_os per `${...}` walker tail took the std::env lock and
/// scanned the environment on every parameter expansion in every loop
/// (rubash#437 measured the same pattern at 122ns/call missing / 1.2us
/// present on Windows).
fn apfae_trace_enabled() -> bool {
    static TRACE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *TRACE.get_or_init(|| std::env::var_os("RUBASH_TRACE_APPAE").is_some())
}

thread_local! {
    /// Depth pool of synthetic `${name}` words for
    /// [`Executor::expand_braced_parameter_fragment_in_word`]. One buffer is
    /// live per nesting level, so sibling fragments reuse the same allocation
    /// and a nested fragment only allocates while an outer buffer is checked
    /// out. See that function for the GNU anchor.
    static SYNTHETIC_FRAGMENT_WORD: std::cell::RefCell<Vec<String>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Check out a synthetic-`${...}` buffer from the depth pool (see above).
/// The caller fills it, expands through it, and returns it via
/// [`recycle_synthetic_fragment_word`]; buffers are returned to the pool on
/// every path so a nested fragment only allocates while an outer buffer is
/// checked out.
pub(in crate::executor) fn pop_synthetic_fragment_word() -> String {
    SYNTHETIC_FRAGMENT_WORD
        .with(|pool| pool.borrow_mut().pop())
        .unwrap_or_default()
}

/// Return a buffer checked out via [`pop_synthetic_fragment_word`].
pub(in crate::executor) fn recycle_synthetic_fragment_word(word: String) {
    SYNTHETIC_FRAGMENT_WORD.with(|pool| pool.borrow_mut().push(word));
}

impl Executor {
    pub(in crate::executor) fn expand_parameter_word(&self, word: &str) -> String {
        // TODO(subst.c/parse.y): The `word` half of ${parameter:-word},
        // ${parameter:=word}, and ${parameter+word} has quote-aware expansion
        // flags. This covers tilde2.tests while the lexer still discards most
        // quote state.
        //
        // GNU subst.c:4462 expand_string_for_rhs (quoted == 0) +
        // posixexp2 37: whitespace that was quoted inside the rhs keeps its
        // quoted status through field splitting. The protect-ifs walk is the
        // designated engine (it marks quoted whitespace with the \x1c
        // sentinel while bare spaces stay splittable); the plain walk lost
        // that distinction and made `a=(${v:-"a b"})` two elements where GNU
        // stores ONE (rubash#212; arrayfunc.c:610 expand_words_no_vars
        // splits only unquoted expansion whitespace).
        // rubash#3088: the walk also carries expansion-result and
        // single-quoted-span backslashes as U+E30D (see
        // expand_embedded_parameters_protect_ifs_and_data); the final
        // unescape below must not fold them as source escapes, so the
        // carrier is restored after it.
        let assign_rhs = self.inside_assignment_rhs.get()
            || super::expand_braced_replacement::ASSIGNMENT_RHS.with(|f| f.get());
        let ifs_is_null = self
            .shell_state
            .env_vars
            .get("IFS")
            .is_some_and(|ifs| ifs.is_empty());
        let clear_nosplit = !assign_rhs
            && ifs_is_null
            && !crate::executor::expand_word::extquote_name_quoted_context();
        let expanded =
            crate::executor::expand_word::with_pending_diagnostic_raw(word, false, || {
                if clear_nosplit {
                    super::expand_braced_replacement::without_no_split_dollar_star(|| {
                        self.expand_embedded_parameters_protect_ifs_and_data(word)
                    })
                } else {
                    self.expand_embedded_parameters_protect_ifs_and_data(word)
                }
            });
        // GNU subst.c:4807 dequote_string: quote removal ran inside the
        // expansion pass, so `'`/`"` left in its output are
        // expansion-produced data, not syntax. Mark them \x17/\x18 before
        // decode_parameter_word_quotes, whose quote rules would otherwise
        // re-read a data `"` as an opener and drop it plus everything after
        // (array6.sub: `X${dbg-'x"'}Y` -> `Ax"Y`, not `AxY`).
        let expanded = expanded
            .replace('"', crate::executor::markers::DATA_DQUOTE_STR)
            .replace('\'', crate::executor::markers::DATA_SQUOTE_STR);
        // GNU subst.c:4462 expand_string_for_rhs with quoted == 0 runs the
        // rhs through expand_word_internal, whose unquoted backslash branch
        // (subst.c:11671-11674) consumes the backslash before ANY character
        // — CTLESC + c for the glob-metacharacter class, the plain char
        // otherwise (`${x:+a\qb}` is `aqb`; rubash#209). The former
        // admission-list unescape kept `\@`/`\q` pairs outside the
        // whole-word argument position.
        let expanded = unescape_unquoted_rhs_escapes(
            &decode_parameter_word_quotes(&expanded),
            self.current_ifs(),
        );
        let expanded = restore_deferred_operator_backslashes(&expanded);
        let expanded = self.expand_operand_tilde(word, expanded);
        // GNU subst.c:12123 + :12153 expand_word_internal end-of-word:
        // when the rhs word's expansion produced a $@-family word list
        // (has_dollar_at), the assembled istring is list_string'd over
        // the ambient IFS and the surviving words are rejoined through
        // string_list_dollar_star (subst.c:2902, ifs[0] separators,
        // each element's own protection kept). That is what lets an
        // empty "$@" contribute NOTHING (affixes glue together:
        // `Q${q- "$@" }W` -> `QW`), and glues edge text onto the
        // boundary elements (`A${q- "$@" }B` -> `Ap`,`q r`,`rB`).
        // subst.c:12074 W_ASSIGNRHS keeps the istring verbatim instead
        // (`x=${q- "$@" }` stores ` p q r `) — inside_assignment_rhs
        // is that flag here.
        if !self.inside_assignment_rhs.get() && rhs_expansion_has_dollar_at(word) {
            let ifs = self.shell_state.env_vars.get("IFS").map(String::as_str);
            let joiner: String = ifs
                .and_then(|ifs| ifs.chars().next())
                .unwrap_or(' ')
                .to_string();
            split_operator_rhs_fields(&expanded, ifs).join(&joiner)
        } else {
            expanded
        }
    }

    /// GNU expand_string_for_rhs (subst.c:4489): when unquoted, not `op == '='`,
    /// and IFS is set-but-null, `expand_no_split_dollar_star` is cleared so
    /// `${x:-$*}` takes the interp-888 `' '`-join instead of inheriting an
    /// enclosing conditional/pattern no-split flag.
    fn expand_unquoted_operator_rhs_mut(&mut self, word: &str) -> String {
        let assign_rhs = self.inside_assignment_rhs.get()
            || super::expand_braced_replacement::ASSIGNMENT_RHS.with(|f| f.get());
        let ifs_is_null = self
            .shell_state
            .env_vars
            .get("IFS")
            .is_some_and(|ifs| ifs.is_empty());
        if !assign_rhs && ifs_is_null {
            super::expand_braced_replacement::without_no_split_dollar_star(|| {
                self.expand_embedded_parameters_alternate_mut(word)
            })
        } else {
            self.expand_embedded_parameters_alternate_mut(word)
        }
    }

    // Alternate word of the `-`/`+`/`:-`/`:+` operators. GNU expands the
    // rhs like an unquoted word (subst.c parameter_brace_expand_rhs with
    // quoted == 0) while keeping quoted/escaped whitespace out of field
    // splitting (posixexp2 37). The walk-time variant in
    // expand_embedded_parameters_alternate_mut applies Unquoted quote
    // removal, the whitespace sentinel, and unquoted backslash rules in
    // one pass, so expansions inside quoted regions see the quote state
    // and their own whitespace stays protected (more-exp ${B:-"$A"}).
    pub(in crate::executor) fn expand_alternate_parameter_word(&mut self, word: &str) -> String {
        let expanded =
            crate::executor::expand_word::with_pending_diagnostic_raw(word, false, || {
                self.expand_unquoted_operator_rhs_mut(word)
            });
        let expanded = self.expand_operand_tilde(word, expanded);
        // Same subst.c:12123/12153 has_dollar_at rejoin as
        // expand_parameter_word; W_ASSIGNRHS keeps the verbatim string.
        if !self.inside_assignment_rhs.get() && rhs_expansion_has_dollar_at(word) {
            let ifs = self.shell_state.env_vars.get("IFS").map(String::as_str);
            let joiner: String = ifs
                .and_then(|ifs| ifs.chars().next())
                .unwrap_or(' ')
                .to_string();
            split_operator_rhs_fields(&expanded, ifs).join(&joiner)
        } else {
            expanded
        }
    }

    pub(in crate::executor) fn expand_parameter_word_mut(&mut self, word: &str) -> String {
        // GNU subst.c:4462 expand_string_for_rhs with quoted == 0 (the
        // `=`/`:=` rhs on an assignment RHS is the same unquoted-rhs
        // expansion): the alternate-rhs walker resolves backslashes for ANY
        // character in one pass, CTLESC-quotes the glob-metachar class, and
        // IFS-glues escaped whitespace — a final text unescape cannot
        // distinguish a source `\X` from a `\` the generic walker already
        // collapsed out of `\\` (rubash#209: `${z=a\\b}` stores `a\b`,
        // `${z=a\@b}` stores `a@b`).
        let expanded =
            crate::executor::expand_word::with_pending_diagnostic_raw(word, false, || {
                self.expand_unquoted_operator_rhs_mut(word)
            });
        self.expand_operand_tilde(word, expanded)
    }

    /// GNU subst.c pos_params (3745) + string_list_pos_params (3030):
    // GNU subst.c:9050 parameter_brace_substring returns the raw
    // string_list_pos_params (:3030) join for unquoted assignment '*'
    // slices. remove_quoted_nulls (:4994) and dequote_string (:4807)
    // then consume CTLNUL and CTLESC. Quoted slices and '@' are already
    // protected, as are the unsliced parameters.
    fn dequote_star_slice(&self, name: &str, value: String) -> String {
        if !value.contains(['\x01', '\x7f'])
            || !(name == "*" || matches!(parse_array_subscript(name), Some((_, "*"))))
            || crate::executor::expand_word::extquote_name_quoted_context()
            || !(self.inside_assignment_rhs.get()
                || super::expand_braced_replacement::ASSIGNMENT_RHS.with(|f| f.get())
                || super::expand_braced_replacement::NO_SPLIT_DOLLAR_STAR.with(|f| f.get()))
        {
            return value;
        }
        let mut out = String::with_capacity(value.len());
        let mut chars = value.chars();
        while let Some(c) = chars.next() {
            match c {
                '\x01' => out.push(chars.next().unwrap_or(c)),
                '\x7f' => {}
                _ => out.push(c),
            }
        }
        out
    }

    // subst.c:3030 string_list_pos_params passes zero flags to
    // string_list_dollar_at for quoted slices, even on an assignment RHS.
    // A nonempty IFS therefore supplies the join character. Unsliced @
    // keeps PF_ASSIGNRHS and unquoted @ slices still join with spaces.
    fn quoted_parameter_slice(&self, name: &str, offset: isize, length: Option<isize>) -> String {
        let at_separator = self
            .inside_assignment_rhs
            .get()
            .then(|| self.ifs_first_char_separator())
            .filter(|sep| !sep.is_empty());
        self.expand_parameter_slice(name, offset, length, at_separator.as_deref())
    }

    /// GNU subst.c:9990-9993 + param_expand: for a list operand
    /// (`name[@]`, `name[*]`, `@`, `*`) the `-`/`:-`/`+`/`:+` set/null test
    /// applies to the operand's string form — string_list_dollar_at joins
    /// [@]/@ with " ", string_list_dollar_star joins [*]/* with IFS[0] — so
    /// `"<${A[*]:-X}>"` under IFS='' with A=('' '') joins to "" and yields
    /// `X`, while `"${A[@]:-Y}"` joins to " " and expands (array22.sub).
    /// Returns Some((joined_word, non_empty)) for list operands.
    fn list_operand_joined_word(&self, var_name: &str) -> Option<(String, bool)> {
        let (values, is_at) = self.braced_operator_list_values(var_name)?;
        let separator = if is_at {
            " ".to_string()
        } else {
            self.ifs_first_char_separator()
        };
        let non_empty = !values.is_empty();
        Some((values.join(&separator), non_empty))
    }

    /// Quoted-operator-word expansion with expansion-result backslash
    /// protection (rubash#3088): the `&self` quoted chain's operator arms
    /// (`:-`/`:+`/`-`/`+`, for regular and list-operand names alike)
    /// expand the alternate word with the data-protecting non-mut walk
    /// and restore the carrier after the double-quote unescape, so a
    /// `$y` result's backslashes survive it (GNU subst.c:4773
    /// quote_string CTLESC-protects expansion results; subst.c:4807
    /// dequote_string strips only CTLESC). Live source escapes still
    /// resolve in the pass — the walk's fall-through backslash arm stays
    /// unprotected, so source `\}` still folds to `}`.
    fn expand_quoted_operator_word_protected(&self, word: &str) -> String {
        restore_deferred_operator_backslashes(&unescape_parameter_operator_result(
            &self.expand_embedded_parameters_protect_data_double_quoted(
                &decode_double_quotes_in_quoted_parameter_word(
                    word,
                    self.posix_mode_enabled(),
                    false,
                ),
            ),
            SubstitutionQuoteContext::DoubleQuoted,
            self.shell_state.env_vars.get("IFS").map(String::as_str),
        ))
    }

    /// Embedded-parameter walk for a word the lexer marked fully
    /// double-quoted (STORAGE_WORD_PREFIX, lexer/word.rs): quote removal
    /// stripped every `"` delimiter, so the walker's own in_double tracker
    /// never engages even though every character sits inside the
    /// double-quoted region. GNU expand_word_internal tracks
    /// per-character quote flags instead (subst.c:11639-11673 CTLESC /
    /// Q_DOUBLE_QUOTES), so re-enter the walk inside a synthetic
    /// `"..."` span: fragments then dispatch with in_double set — the
    /// same quoted bit the mutable walker passes as
    /// SubstitutionQuoteContext::DoubleQuoted (embedded_mutations.rs
    /// fragment_context), which routes the `${var op word}` RHS through
    /// the double-quoted expansion (subst.c:7982-7993
    /// parameter_brace_expand_rhs). Without it `"a b${W:-'}'}"` lost the
    /// quotes in the default word and produced `a b}` where GNU produces
    //  `a b'}'` (rubash#4004).
    fn expand_embedded_parameters_fully_quoted(&self, word: &str) -> String {
        let quoted = format!("\"{word}\"");
        self.expand_embedded_parameters(&quoted)
    }

    /// Fallback walk for a word that is not one whole `${...}` span:
    /// the fully-quoted re-entry above, unless the word carries an
    /// assignment fragment — those words keep the plain walk so the
    /// rubash#1169 freeze/apply machinery sees the master's routing
    /// (see `word_has_assignment_fragment`).
    fn expand_embedded_parameters_quote_aware(&self, word: &str) -> String {
        if word_has_assignment_fragment(word) {
            self.expand_embedded_parameters(word)
        } else {
            self.expand_embedded_parameters_fully_quoted(word)
        }
    }

    pub(in crate::executor) fn expand_quoted_parameter_word(&self, word: &str) -> String {
        // TODO(subst.c/parse.y): Quoted parameter expansion should carry
        // CTLESC/CTLQUOTEMARK state from the parser. This preserves the
        // tilde2.tests distinction that quoted default/alternate words do not
        // perform tilde expansion.
        let Some(name) = word
            .strip_prefix("${")
            .and_then(|word| word.strip_suffix('}'))
        else {
            return self.expand_embedded_parameters_quote_aware(word);
        };
        if !braced_parameter_spans_whole_word(word) {
            return self.expand_embedded_parameters_quote_aware(word);
        }

        // Plain indirect forms (`"${!ref}"`, `"${!arr[sub]}"`, `"${!arr[@]}"`)
        // carry no operator tail, so dispatch before the quoted operator chain.
        if let Some(indirect_name) = name.strip_prefix('!') {
            if is_shell_name(indirect_name)
                || Self::is_valid_indirect_array_reference(indirect_name)
            {
                if let Some(value) = self.expand_braced_special_or_indirect_parameter(name, false) {
                    return value;
                }
            }
        }

        // GNU subst.c:9777-9917 `parameter_brace_expand` dispatches on
        // the ONE character that ends the parameter name: `/` routes to
        // pattern substitution (`want_patsub`), and no operator character
        // inside the pattern or replacement is ever an operator candidate.
        // The unquoted chain (expand_braced_parameter_word) already claims
        // the replacement arm first; this quoted chain ran its operator
        // arms first, so a patsub body whose replacement carries an
        // operator character (`${foo/[/]-}`: the `-` in `]-`) was
        // misclaimed by the `-` arm, which re-read `foo/[/]` as an array
        // element and evaluated the `/` subscript arithmetically
        // (rubash#3022). Claim the replacement arm here first — it only
        // fires when the name head is immediately followed by `/`, so no
        // `:`/`=`/`+`/`-`/`?` operator body can be stolen, and it returns
        // None for unrecognized names.
        if let Some(value) = self.expand_braced_replacement_parameter(name) {
            return value;
        }

        if let Some((var_name, default)) =
            super::expand_braced_ops::split_once_outside_subscript_str(name, ":-")
        {
            if is_parameter_error_name(var_name) {
                if let Some((joined, _)) = self.list_operand_joined_word(var_name) {
                    if !joined.is_empty() {
                        return joined;
                    }
                    return self.expand_quoted_operator_word_protected(default);
                }
                return self
                    .parameter_operator_value(var_name)
                    .filter(|value| !value.is_empty())
                    .map(|value| shell_safe_value(&value))
                    .unwrap_or_else(|| self.expand_quoted_operator_word_protected(default));
            }
        }

        if let Some((var_name, alternate)) =
            super::expand_braced_ops::split_once_outside_subscript_str(name, ":+")
        {
            if is_parameter_error_name(var_name) {
                if let Some((joined, _)) = self.list_operand_joined_word(var_name) {
                    if !joined.is_empty() {
                        return self.expand_quoted_operator_word_protected(alternate);
                    }
                    return String::new();
                }
                if self
                    .parameter_operator_value(var_name)
                    .is_some_and(|value| !value.is_empty())
                {
                    return self.expand_quoted_operator_word_protected(alternate);
                }
                return String::new();
            }
        }

        if let Some((var_name, error_word)) =
            super::expand_braced_ops::split_once_outside_subscript_str(name, ":?")
        {
            if is_parameter_error_name(var_name) {
                if let Some(value) = self
                    .parameter_operator_value(var_name)
                    .filter(|value| !value.is_empty())
                {
                    return shell_safe_value(&value);
                }
                return self.expand_embedded_parameters(error_word);
            }
        }

        if let Some((var_name, error_word)) =
            super::expand_braced_ops::split_once_outside_subscript(name, '?')
        {
            // GNU subst.c parameter_brace_expand: `${#?}` is the length of
            // `$?`, not `$#` with the `?` error operator. Only the bare `#?`
            // form (no error word) is the length-of-special case; `${#?word}`
            // stays the `?` operator.
            if is_parameter_error_name(var_name) && !(var_name == "#" && error_word.is_empty()) {
                return self
                    .parameter_operator_value(var_name)
                    .map(|value| shell_safe_value(&value))
                    .unwrap_or_else(|| self.expand_embedded_parameters(error_word));
            }
        }

        if let Some((var_name, word)) =
            super::expand_braced_ops::split_once_outside_subscript_str(name, ":=")
        {
            if is_parameter_error_name(var_name) {
                return self
                    .parameter_operator_value(var_name)
                    .filter(|value| !value.is_empty())
                    .map(|value| shell_safe_value(&value))
                    .unwrap_or_else(|| self.expand_embedded_parameters(word));
            }
        }

        if let Some((var_name, word)) =
            super::expand_braced_ops::split_once_outside_subscript(name, '=')
        {
            if is_parameter_error_name(var_name) {
                return self
                    .parameter_operator_value(var_name)
                    .map(|value| shell_safe_value(&value))
                    .unwrap_or_else(|| {
                        if let Some(key) =
                            crate::executor::expand_braced_indices::sub_site_key(name)
                        {
                            if let Some(resolved) =
                                crate::executor::expand_braced_indices::assign_applied_lookup(&key)
                            {
                                return resolved;
                            }
                        }
                        self.expand_embedded_parameters(word)
                    });
            }
        }

        if let Some(((var_name, offset, length), writes)) =
            self.parse_parameter_substring_with_writes(name)
        {
            // rubash#3649: this parse's result is the expansion, so commit
            // its offset/length arithmetic writes.
            self.queue_pending_subscript_writes(writes);
            // `${#:offset}` / `${#?:0}` slice the special parameter value,
            // not a length expansion. expand_braced_substring_parameter does
            // not resolve special-parameter names, so fetch the value here.
            if is_special_parameter_name(var_name) || var_name.parse::<usize>().is_ok() {
                let value = self.expand_parameter_named_value(var_name);
                return parameter_substring(&value, offset, length);
            }
            let value = self.quoted_parameter_slice(var_name, offset, length);
            return self.dequote_star_slice(var_name, value);
        }

        if name.starts_with('#') && !hash_is_special_param_with_operator(name) {
            if let Some(value) = self.expand_braced_indexed_parameter(name) {
                return value;
            }
        }

        if let Some((array_name, _)) = parse_array_subscript(name) {
            // GNU valid_array_reference only treats NAME[...] as a subscript
            // when NAME is a valid identifier; pattern words like `z//[^;]`
            // or `z/#[^;][^;]` must not produce a spurious bad-array-
            // subscript diagnostic here (new-exp8.sub).
            if is_shell_name(array_name) {
                if let Some(value) = self.array_element_parameter_value(name) {
                    return shell_safe_value(&value);
                }
            }
        }

        if let Some(array_name) = name
            .strip_suffix("[@]")
            .or_else(|| name.strip_suffix("[*]"))
            .filter(|array_name| is_shell_name(array_name))
        {
            // rubash#375: dynamic stack arrays join from the live view
            // (GNU: real ARRAY objects, variables.c INIT_DYNAMIC_VAR).
            if let Some(joined) = self.dynamic_array_joined(name) {
                return joined;
            }
            return self
                .parameter_array_storage(array_name)
                .map(|value| {
                    // Scalar base: one element, the whole string, joined
                    // with itself — never list storage re-parsed
                    // (rubash#755).
                    if self.parameter_is_array_variable(array_name) {
                        self.join_array_parameter_values(&value, name)
                    } else {
                        shell_safe_value(&value)
                    }
                })
                .unwrap_or_default();
        }

        if let Some((var_name, alternate)) =
            super::expand_braced_ops::split_once_outside_subscript(name, '+')
        {
            if is_parameter_error_name(var_name) {
                if let Some((_, non_empty)) = self.list_operand_joined_word(var_name) {
                    if non_empty {
                        return self.expand_quoted_operator_word_protected(alternate);
                    }
                    return String::new();
                }
                if self.parameter_operator_value(var_name).is_some() {
                    return self.expand_quoted_operator_word_protected(alternate);
                }
                return String::new();
            }
        }

        if let Some((var_name, default)) =
            super::expand_braced_ops::split_once_outside_subscript(name, '-')
        {
            if is_parameter_error_name(var_name) {
                if let Some((joined, non_empty)) = self.list_operand_joined_word(var_name) {
                    if non_empty {
                        return joined;
                    }
                    return self.expand_quoted_operator_word_protected(default);
                }
                return self
                    .parameter_operator_value(var_name)
                    .map(|value| shell_safe_value(&value))
                    .unwrap_or_else(|| self.expand_quoted_operator_word_protected(default));
            }
        }

        if let Some(value) =
            crate::executor::expand_word::with_extquote_name_quoted_context(true, || {
                self.expand_braced_pattern_or_transform_parameter(name, true)
            })
        {
            return value;
        }

        if let Some(value) = self.expand_braced_special_or_indirect_parameter(name, false) {
            return value;
        }

        self.expand_word(word)
    }

    /// Resolve one `${...}` fragment collected by the embedded walker
    /// WITHOUT re-entering the whole word-expansion pipeline (rubash#281).
    ///
    /// GNU anchor — subst.c:11229 `expand_word_internal()` is a single pass
    /// over the word: its `${` arm calls `parameter_brace_expand`
    /// (subst.c:9777) inline, and only the fragment's own machinery runs;
    /// GNU never re-enters a fresh expand_word_internal over a synthetic
    /// `${...}` word. The old rubash reconstruction
    /// (`expand_word_mut_with_context(&format!("${{{name}}}"))`) re-ran the
    /// pipeline preamble per fragment — a fresh SubXpassFrame scope, the
    /// `:=`/`=` assignment pre-scan, the funsub and whole-word routing
    /// scans — which was 2.5M allocations on expansion-heavy probes
    /// (perf2 profile: ~58 allocs per `${}` fragment).
    ///
    /// Equivalence admission (rubash#117 whitelist — each condition proves
    /// one preamble step of `expand_word_mut_with_context` is a no-op for
    /// the synthetic `${name}` word, so its routing lands on
    /// `expand_quoted_parameter_word_mut(synthetic, context)`, the exact
    /// call made here):
    ///
    /// - `name` contains no `=`: both splits of
    ///   `apply_parameter_assignment_expansions_in_word`
    ///   (`split_once_outside_subscript_str(inner, ":=")` and
    ///   `split_once_outside_subscript(inner, '=')`) fail, so the pre-scan
    ///   assigns nothing. (`split_assignment_word` also cannot match: the
    ///   word begins with `$`, not a legal variable starter.)
    /// - `name` does not start with a funsub introducer (whitespace/`|`):
    ///   the synthetic word's only top-level `${` is not a current-shell
    ///   command substitution, so the funsub routing branch is not taken; a
    ///   funsub NESTED in the name is not top-level (the outer `${` counts
    ///   as an open brace) and reaches the same braced expander either way.
    /// - `braced_parameter_spans_whole_word(synthetic)`: the re-entry's
    ///   whole-word `${...}` routing applies; without the span the old path
    ///   fell through to later arms, so those shapes keep the full
    ///   re-entry.
    ///
    /// SubXpassFrame memo semantics: the skipped frame is the point of the
    /// change. The nested fragment's cross-pass entries now land in the
    /// ENCLOSING word's frame instead of a private one dropped on return.
    /// Keys are (word-context id, fragment path, text) and the walker's
    /// site guard has already extended the path with this fragment's
    /// ordinal, so sibling fragments cannot false-hit; a fragment re-probed
    /// by a later pass over the same word now HITS the memo — the memo's
    /// documented purpose (one `${}` evaluation per GNU
    /// parameter_brace_expand, subscript side effects included). The
    /// WordCtxGuard is kept so a walker entered without an active word
    /// context still keys its fragments exactly as before.
    pub(in crate::executor) fn expand_braced_parameter_fragment_in_word(
        &mut self,
        name: &str,
        context: SubstitutionQuoteContext,
    ) -> String {
        // Fall-through shapes (a `=` assignment-operator candidate, or a
        // funsub introducer `|`/whitespace) need the full pipeline; they
        // keep the allocating form because they are the rare arm.
        if name.contains('=')
            || name
                .chars()
                .next()
                .is_some_and(|first| first == '|' || first.is_whitespace())
        {
            return self.expand_word_mut_with_context(&format!("${{{name}}}"), context);
        }
        // GNU subst.c:11229 expand_word_internal runs parameter_brace_expand
        // inline on the SAME word buffer; the fragment re-entry needs a
        // standalone `${...}` string, so reuse one from the depth pool
        // instead of allocating per fragment. The buffer is returned to the
        // pool after the expansion, so a nested fragment (which re-enters
        // this function) only allocates while an outer buffer is live.
        let mut synthetic = pop_synthetic_fragment_word();
        synthetic.clear();
        synthetic.push_str("${");
        synthetic.push_str(name);
        synthetic.push('}');
        let result = if braced_parameter_spans_whole_word(&synthetic) {
            let _wctx = crate::executor::expand_braced_indices::WordCtxGuard::new_if_absent();
            self.expand_quoted_parameter_word_mut_routed(&synthetic, context, true)
        } else {
            self.expand_word_mut_with_context(&synthetic, context)
        };
        recycle_synthetic_fragment_word(synthetic);
        result
    }

    pub(in crate::executor) fn expand_quoted_parameter_word_mut(
        &mut self,
        word: &str,
        context: SubstitutionQuoteContext,
    ) -> String {
        // Non-POSIX whole-word span, computed once here and threaded into
        // the routed body so the per-`${}`-fragment re-entry below can skip
        // its own scan (same string, same value).
        let spans_nonposix = braced_parameter_spans_whole_word(word);
        // Bash 5.3 (parser.h FUNSUB_CHAR): a whitespace-led `${ command; }` /
        // `${|command;}` word is a nofork command substitution, not a
        // parameter form. The operator split_once parsing below would treat
        // the body's first `=` as ${name=word} assignment syntax and expand
        // the rest of the body as literal text (comsub22.sub: a multi-line
        // funsub in double quotes printed the body instead of executing it).
        // Route the whole word through the embedded walker, which collects
        // the funsub span and executes it in the current shell. Nested
        // funsubs inside an outer parameter form stay on the operator path.
        if crate::executor::parameter_core::word_contains_current_shell_command_substitution(word)
            && crate::executor::parameter_core::funsub_span_is_top_level(word)
        {
            // Frame placement mirrors the routed body below: the whole-word
            // gate value decides, so a funsub word keeps the exact memo
            // scope the pre-split code provided (push-if-empty shares nested
            // `${}`s with the outer scope either way).
            let _memo_frame =
                spans_nonposix.then(crate::executor::expand_braced_indices::AepvMemoFrame::new);
            return self.expand_embedded_parameters_mut_with_context(word, context);
        }
        self.expand_quoted_parameter_word_mut_routed(word, context, spans_nonposix)
    }

    /// Routed body of [`Executor::expand_quoted_parameter_word_mut`] after
    /// the funsub scan. `spans_nonposix` MUST be
    /// `braced_parameter_spans_whole_word(word)` for this exact `word` (the
    /// outer entry just computed it; the fragment entry re-proved it on its
    /// identical synthetic word) — it feeds both the memo-frame gate and the
    /// non-POSIX span verdict below, so neither is re-scanned. Callers that
    /// reach here have proven the word carries no TOP-LEVEL funsub span:
    /// the outer entry ran the scan; the fragment entry's whitelist (see
    /// `expand_braced_parameter_fragment_in_word`) admits only a synthetic
    /// word whose sole top-level `${` is not a funsub introducer, and any
    /// `${...}` nested inside its name is enclosed by that outer `${`, so
    /// `funsub_span_is_top_level` is false either way and the routed arm
    /// runs. GNU subst.c:11229 runs the same inline parameter_brace_expand
    /// with no re-scan.
    pub(in crate::executor) fn expand_quoted_parameter_word_mut_routed(
        &mut self,
        word: &str,
        context: SubstitutionQuoteContext,
        spans_nonposix: bool,
    ) -> String {
        // The fragment's pattern / replacement sub-words are expanded
        // by the context-free embedded walker; record this fragment's
        // quote context so a nested `$'name'` there is judged by the
        // enclosing word's quoting, as GNU's read-time translation
        // judges it (rubash#2650). Recorded HERE, at the routed entry,
        // because fragment entries (the mutable walker's per-`${}`
        // dispatch, heredoc bodies included) reach the routed body
        // directly without passing the whole-word entry above.
        crate::executor::expand_word::with_extquote_name_quoted_context(
            matches!(
                context,
                SubstitutionQuoteContext::DoubleQuoted | SubstitutionQuoteContext::HereDocument
            ),
            || self.expand_quoted_parameter_word_mut_routed_body(word, context, spans_nonposix),
        )
    }
}

#[cfg(test)]
mod tests;
