use super::*;

impl Executor {
    /// The key of an associative-array subscript, expanded through the one
    /// shared `expand_subscript_string` pass (`subscript_expansion.rs`) that
    /// the arithmetic path also uses, so `${A[key]=v}`, `A[key]=v` and
    /// `(( A[key] ))` always agree.
    pub(in crate::executor) fn assoc_subscript_key(&self, key: &str) -> String {
        // A `\x1d` marker is the lexer's wholly-double-quoted word bookkeeping
        // and never part of the key text.
        // rubash#2595: the error pre-scan already resolved this subscript
        // (its evaluating fetch) — reuse the resolved text instead of
        // re-executing it; the real expansion reads the element live.
        // Out of scope (pre-scan) a resolution is PEEKED, not consumed:
        // identical fragments share the scan's single evaluation, and
        // the entry stays for the real expansion. In scope (real
        // expansion) it is CONSUMED: each fragment's fetch takes
        // exactly one entry, so a later identical fragment re-expands
        // — GNU evaluates the substitution once per fragment.
        let in_word_scope = crate::executor::expand_braced_indices::word_ctx_active();
        let carried = if in_word_scope {
            crate::executor::expand_braced_indices::scan_carry_take(key)
        } else {
            crate::executor::expand_braced_indices::scan_carry_peek(key)
        };
        let expanded = match carried {
            Some(expanded) => expanded,
            None => {
                let writes_before =
                    crate::executor::expand_braced_indices::PENDING_SUBSCRIPT_WRITES
                        .with(|w| w.borrow().len());
                let expanded = self.expand_subscript_string(key);
                // Only carry a pre-scan resolution the real expansion
                // may replay: no deferred writes were queued during the
                // resolution (a `$((i++))` inside the subscript must be
                // re-evaluated, not replayed from stale text), and the
                // raw text is carryable (no `$?`, no reference to a
                // simulated bind). A real-expansion fetch never stores:
                // its re-expansion belongs to this fragment alone.
                if !in_word_scope
                    && crate::executor::expand_braced_indices::PENDING_SUBSCRIPT_WRITES
                        .with(|w| w.borrow().len())
                        == writes_before
                    && crate::executor::expand_braced_indices::scan_carry_may_store(key)
                {
                    crate::executor::expand_braced_indices::scan_carry_store(key, expanded.clone());
                }
                expanded
            }
        };
        expanded.trim_matches(STORAGE_WORD_PREFIX).to_string()
    }

    pub(in crate::executor) fn apply_array_element_parameter_assignment(
        &mut self,
        expression: &str,
        value: String,
    ) -> Option<String> {
        let (array_name, key) = parse_array_subscript(expression)?;
        let array_name = self.resolved_variable_name(array_name)?;
        let array_name = array_name.as_str();
        if !is_shell_name(array_name)
            || is_marked_var(&self.shell_state.env_vars, READONLY_VARS, array_name)
            || is_live_noassign_bash_array(&self.shell_state.env_vars, array_name)
        {
            return None;
        }

        // Integer/uppercase/lowercase attributes transform the stored value
        // exactly like the declare assignment path does (arrayfunc.c). This
        // applies to both indexed and associative arrays.
        let value = if is_marked_var(&self.shell_state.env_vars, INTEGER_VARS, array_name) {
            match self.eval_arithmetic_expansion_value(&value) {
                Some(evaluated) => evaluated.to_string(),
                None => value,
            }
        } else {
            value
        };
        let value = if is_marked_var(&self.shell_state.env_vars, UPPERCASE_VARS, array_name) {
            crate::locale::simple_uppercase(&value)
        } else if is_marked_var(&self.shell_state.env_vars, LOWERCASE_VARS, array_name) {
            crate::locale::simple_lowercase(&value)
        } else {
            value
        };

        if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, array_name) {
            let key = self.assoc_subscript_key(key);
            let current = self
                .shell_state
                .env_vars
                .get(array_name)
                .cloned()
                .unwrap_or_default();
            let mut entries = assoc_entries(&current);
            if let Some((_, entry_value)) = entries
                .iter_mut()
                .rev()
                .find(|(entry_key, _)| entry_key == &key)
            {
                *entry_value = value.clone();
            } else {
                entries.push((key, value.clone()));
            }
            // Typed-cell sync (rubash#616 follow-up): `entries` is the exact
            // key list the render folds, so the structured assoc cell is
            // synced from the same list before the render consumes it. GNU
            // subst.c:7966 parameter_brace_expand_rhs runs the `${A[k]=v}`
            // assignment through subst.c:8145 assign_array_element ->
            // arrayfunc.c:262 bind_array_variable -> assoc.c:68 assoc_insert,
            // one assoc table, so the O(1) `${A[k]}` / `${#A[@]}` cell
            // (assoc.c:120 assoc_reference) can never stay stale behind the
            // mirror.
            sync_typed_assoc_array(&mut self.shell_state.variables, array_name, &entries);
            self.shell_state
                .env_vars
                .insert(array_name.to_string(), format_assoc_storage(entries));
            return Some(value);
        }

        // GNU evaluates indexed-array subscripts arithmetically at assignment
        // time (subst.c/eval_arith_subscript): ${a[$(echo 42)]=x} lands at
        // index 42 instead of being dropped as an unparseable literal key.
        // The @ and * subscripts are expansion operators, not arithmetic
        // operands, and keep their existing handling. The subscript here is
        // the raw ${} inner text, so it receives its single
        // expand_subscript_string pass (Raw) and the product is evaluated
        // under no-expand rules — a surviving $name/$(...) is "operand
        // expected" (expr.c evalerror), not a silent drop.
        let resolved = self.resolve_array_subscript(SubscriptSource::Raw(key));
        if matches!(resolved.as_str(), "@" | "*") || resolved.trim().is_empty() {
            return None;
        }
        let index = match self.eval_indexed_subscript_expression(&resolved, false) {
            Some(index) => index,
            None => {
                self.report_indexed_subscript_error_unless_nounset(&resolved);
                // A nounset trap already set the fatal status and raised the
                // abort — skip the generic fatal flags below (rubash#639).
                if self.raise_nounset_subscript_abort() {
                    return None;
                }
                // Runs during word expansion of a pending command: the
                // evalerror DISCARDs the command itself
                // (eval_indexed_subscript_deferred documents the model).
                self.shell_state.arithmetic_expansion_error.set(true);
                self.shell_state.arithmetic_fatal_error.set(true);
                return None;
            }
        };
        let Ok(index) = usize::try_from(index) else {
            return None;
        };

        let current = self
            .shell_state
            .env_vars
            .get(array_name)
            .cloned()
            .unwrap_or_default();
        let mut entries = indexed_array_entries(&current);
        entries.insert(index, value.clone());
        // Typed-cell sync (rubash#616 follow-up), symmetric with the assoc
        // leg above: GNU subst.c:7966 parameter_brace_expand_rhs runs the
        // `${a[i]=v}` assignment through subst.c:8145 assign_array_element ->
        // arrayfunc.c:334 assign_array_element -> arrayfunc.c:262
        // bind_array_variable -> array.c array_insert, so the ARRAY object
        // the O(1) `${#a[@]}` / `${a[i]}` fast paths read (subst.c:7533
        // array_num_elements, array.h:121 num_elements) is the same one this
        // mirror render projects. Without the sync the structured cell kept
        // the pre-assignment length and `${#a[@]}` reported the old count.
        sync_typed_indexed_array(&mut self.shell_state.variables, array_name, &entries);
        self.shell_state.env_vars.insert(
            array_name.to_string(),
            format_indexed_array_storage(entries),
        );
        mark_env_name(&mut self.shell_state.env_vars, ARRAY_VARS, array_name);
        Some(value)
    }
}
