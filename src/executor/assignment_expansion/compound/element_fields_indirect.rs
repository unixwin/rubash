use super::super::super::*;

impl Executor {
    /// Compound-assignment element values for a `"${!ref}"` token (GNU
    /// parameter_brace_expand_indir plus the array-assignment element
    /// splitting): a direct array reference in the braced name expands as
    /// KEYS (arrayfunc.c array_keys), any other value is indirection
    /// through the target parameter -- `@`/`*` targets keep their
    /// $@/$* word semantics, `[@]`/`[*]` targets expand the array values,
    /// and scalars read their value cell (field split when the token is
    /// unquoted). Returns None for unrecognized names so the token stays
    /// literal.
    pub(in crate::executor::assignment_expansion::compound) fn indirect_compound_assignment_values(
        &self,
        indirect_name: &str,
        quoted: bool,
    ) -> Option<Vec<String>> {
        if let Some(array_name) = indirect_name
            .strip_suffix("[@]")
            .or_else(|| indirect_name.strip_suffix("[*]"))
        {
            if is_shell_name(array_name) {
                let storage_name = self.resolved_variable_name(array_name)?;
                let storage = self.parameter_array_storage(array_name)?;
                let keys = if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &storage_name) {
                    assoc_keys(
                        &storage,
                        assoc_nbuckets(&self.shell_state.env_vars, &storage_name),
                    )
                } else {
                    array_indices(&storage)
                };
                if indirect_name.ends_with("[*]") {
                    return Some(vec![quote_array_value(
                        &keys.join(&self.ifs_first_char_separator()),
                    )]);
                }
                return Some(
                    keys.into_iter()
                        .map(|key| quote_array_value(&key))
                        .collect(),
                );
            }
        }

        // A nameref indirection yields the referenced NAME itself, not the
        // target value (GNU parameter_brace_expand_indir subst.c:7896).
        if is_marked_var(&self.shell_state.env_vars, NAMEREF_VARS, indirect_name) {
            return None;
        }
        let target_expr = self.resolve_indirect_target_expr(indirect_name)?;
        match target_expr.as_str() {
            "@" => {
                return Some(
                    self.shell_state
                        .positional_window()
                        .iter()
                        .map(|value| quote_array_value(value))
                        .collect(),
                )
            }
            "*" => {
                return Some(vec![quote_array_value(
                    &self
                        .shell_state
                        .positional_window()
                        .join(&self.ifs_first_char_separator()),
                )])
            }
            _ => {}
        }
        let starred = target_expr.ends_with("[*]");
        if starred || target_expr.ends_with("[@]") {
            let values = self.indirect_target_values(&target_expr);
            if starred {
                if quoted {
                    return Some(vec![quote_array_value(
                        &values.join(&self.ifs_first_char_separator()),
                    )]);
                }
                return Some(
                    field_split_array_values_with_ifs(
                        values,
                        self.shell_state.env_vars.get("IFS").map(String::as_str),
                    )
                    .into_iter()
                    .map(|value| quote_array_value(&value))
                    .collect(),
                );
            }
            return Some(
                values
                    .into_iter()
                    .map(|value| quote_array_value(&value))
                    .collect(),
            );
        }
        // Same bare-array decoding as the word path: implicit
        // `name=(...)` storage may be unmarked, so prefer
        // indirect_target_values before the parameter resolution.
        let mut target_values = self.indirect_target_values(&target_expr);
        let scalar = if target_values.len() == 1 {
            target_values.remove(0)
        } else if target_values.len() > 1 {
            target_values.join(&self.ifs_first_char_separator())
        } else {
            self.parameter_pattern_scalar_value(&target_expr)
                .unwrap_or_default()
        };
        if quoted {
            return Some(vec![quote_array_value(&scalar)]);
        }
        Some(
            field_split_values_with_ifs(
                &scalar,
                self.shell_state.env_vars.get("IFS").map(String::as_str),
            )
            .into_iter()
            .map(|value| quote_array_value(&value))
            .collect(),
        )
    }

    /// GNU arrayfunc.c:557-605 expand_compound_array_assignment runs brace
    /// expansion on the RAW element words (parse_string_to_word_list
    /// tokenization, arrayfunc.c:581) before any parameter expansion
    /// (expand_words_no_vars -> subst.c:12590 expand_word_list_internal:
    /// WEXP_BRACEEXP precedes WEXP_PARAMEXP, subst.c:12570/13235-13240).
    /// Split the raw `( ... )` body into storage words and brace-expand each
    /// word, re-joining the products as separate elements. A raw
    /// `[sub]=value` word keeps its braces literal: GNU
    /// quote_array_assignment_chars (arrayfunc.c:633-650) quote_assign-wraps
    /// it and marks W_NOGLOB before expansion, so the brace scanner sees a
    /// fully quoted word (`c=([k]={1,2})` stores one literal element).
    pub(in crate::executor::assignment_expansion) fn brace_expand_compound_body_words(
        &self,
        value: &str,
    ) -> String {
        let Some(inner) = value.strip_prefix('(').and_then(|v| v.strip_suffix(')')) else {
            return value.to_string();
        };
        if !inner.contains('{') {
            return value.to_string();
        }
        let mut products: Vec<String> = Vec::new();
        let mut changed = false;
        for stored_word in crate::executor::assignment_helpers::split_storage_words(inner) {
            if !stored_word.contains('{')
                || stored_word.starts_with(crate::executor::markers::STORAGE_WORD_PREFIX)
                || (stored_word.starts_with('[') && stored_word.contains('='))
            {
                // A fully double-quoted word (\x1d marker) never
                // brace-expands — GNU subst.c:13235 brace_expand_word_list
                // sees words whose W_QUOTED flag the tokenizer preserved,
                // and quoted braces are data.
                products.push(stored_word);
                continue;
            }
            // Decode the lexer's DATA-quote sentinels (E301/E302) back to
            // real quote characters before expanding: GNU braces.c operates
            // on the RAW word (quotes intact), and the brace products are
            // raw word text again — `{"$A","$B"}` yields the products
            // `"$A"` `"$B"` with their member quotes. The downstream
            // compound walkers understand real quote syntax; leaving the
            // sentinels would make the products carry unpaired carriers
            // that storage re-quoting turns into stray quotes.
            let word = crate::executor::markers::restore_bare_sentinels(
                &stored_word,
                // Registry-zone sentinels: a typed `$'\uE301'`/`$'\uE302'`
                // arrives E400-escaped and is user data — only BARE
                // carriers restore (rubash#840).
                &[
                    (crate::executor::markers::ASSIGN_DATA_DQUOTE, "\""),
                    (crate::executor::markers::ASSIGN_DATA_SQUOTE, "'"),
                ],
            );
            let expanded = crate::expand::braces::expand_braces_tagged(&word);
            if expanded.len() > 1 || expanded.first().is_some_and(|p| p.text != word) {
                // rubash#3969: expand_words_no_vars hands every product
                // to expand_word_internal as a fresh word
                // (subst.c:13240-13256), so a raw backquote that never
                // closes — a sequence's `` ` `` element glued to more
                // text, `{a..A}x` / `{a..A}{1..2}` — is the same
                // expand_word_error the command-word path reports
                // (subst.c:11587 `bad substitution: no closing "`" in
                // …`), abandoning the whole assignment. The lone `` ` ``
                // product stays a literal element (subst.c:11574-11576).
                // Judge each product in GNU's expansion order and stop
                // at the first verdict.
                if let Some(tail) = expanded.iter().find_map(|p| {
                    crate::expand::braces::unclosed_backquote_index(&p.text)
                        .map(|index| &p.text[index..])
                }) {
                    self.report_brace_product_backquote_failure(tail);
                    return value.to_string();
                }
                changed = true;
                products.extend(expanded.iter().map(compound_brace_product_transport));
            } else {
                products.push(stored_word);
            }
        }
        if !changed {
            return value.to_string();
        }
        format!("({})", products.join(" "))
    }
}
