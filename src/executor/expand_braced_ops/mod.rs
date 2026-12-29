mod split;

pub(in crate::executor) use split::{
    split_once_outside_subscript, split_once_outside_subscript_str, TopLevelOpIndex,
};

use super::*;

impl Executor {
    pub(in crate::executor) fn expand_braced_operator_or_array_parameter(
        &self,
        name: &str,
    ) -> Option<String> {
        // GNU subst.c:8927 parameter_brace_transform: for an unset variable
        // the `@xform` transform returns NULL before the transform's
        // validity is even checked, so `${unset@-d}` expands empty rather
        // than letting `-d` parse as a default-value operator on `x@`.
        // Set variables with an invalid xform were already reported as a
        // fatal bad substitution by the parameter-error pre-scan.
        if let Some(base) = invalid_at_transform_base(name) {
            let is_set = self.parameter_error_value(base).is_some()
                || self.shell_state.env_vars.contains_key(base);
            if !is_set {
                return Some(String::new());
            }
        }
        if let Some((var_name, word)) = split_once_outside_subscript_str(name, ":=") {
            if let Some(value) = self
                .parameter_operator_value(var_name)
                .filter(|value| !value.is_empty())
            {
                return Some(super::parameter_words::dequote_stored_parameter_value(
                    shell_safe_value(&value),
                ));
            }
            // GNU evaluates the `:=` operator once per `${}` occurrence
            // (subst.c:9777 parameter_brace_expand -> subst.c:10346
            // `case '='` with check_nullness -> parameter_brace_expand_rhs).
            // When the pre-scan already applied this fragment and the
            // alternate resolved to NULL (the set-check above fails),
            // reuse the memoized result instead of re-expanding the
            // alternate — a `$(...)` alternate would otherwise re-execute.
            if let Some(key) = crate::executor::expand_braced_indices::sub_site_key(name) {
                if let Some(resolved) =
                    crate::executor::expand_braced_indices::assign_applied_lookup(&key)
                {
                    return Some(super::parameter_words::dequote_stored_parameter_value(
                        resolved,
                    ));
                }
            }
            // GNU parameter_brace_expand_word sets expand_no_split_dollar_star
            // for op == '=' (subst.c:4487), which includes `:=`. This makes
            // unquoted $* with null IFS join with IFS[0] inside the value.
            let old = super::expand_braced_replacement::ASSIGNMENT_RHS.with(|f| f.get());
            super::expand_braced_replacement::ASSIGNMENT_RHS.with(|f| f.set(true));
            let result = self.expand_parameter_word(word);
            super::expand_braced_replacement::ASSIGNMENT_RHS.with(|f| f.set(old));
            return Some(super::parameter_words::dequote_stored_parameter_value(
                result,
            ));
        }
        if let Some((var_name, word)) = split_once_outside_subscript_str(name, ":-") {
            if let Some(value) = self
                .parameter_operator_value(var_name)
                .filter(|value| !value.is_empty())
            {
                return Some(super::parameter_words::dequote_stored_parameter_value(
                    shell_safe_value(&value),
                ));
            }
            return Some(self.expand_parameter_word(word));
        }
        if let Some((var_name, word)) = split_once_outside_subscript_str(name, ":+") {
            if self
                .parameter_operator_value(var_name)
                .is_some_and(|value| !value.is_empty())
            {
                return Some(self.expand_parameter_word(word));
            }
            return Some(String::new());
        }
        if let Some((var_name, word)) = split_once_outside_subscript_str(name, ":?") {
            if !var_name.is_empty() {
                if let Some(value) = self
                    .parameter_operator_value(var_name)
                    .filter(|value| !value.is_empty())
                {
                    return Some(shell_safe_value(&value));
                }
                return Some(self.expand_parameter_word(word));
            }
        }
        if let Some((var_name, word)) = split_once_outside_subscript(name, '?') {
            // `${!?-d}`: outside posix mode `!` + `?` is an indirect
            // source, not the `$!` parameter under `?` — the operator
            // split on the FOLLOWING `-`/`=`/`+`/`:` owns that form
            // (subst.c:9920 want_indir with VALID_INDIR_PARAM `?`,
            // subst.c:122). The `!` parameter's own `?` operator only
            // survives in posix mode (`${!?msg}` -> `!: msg`).
            let bang_indirect_question = var_name == "!" && !self.posix_mode_enabled();
            // `${!??v}`: the first `?` is the indirect SOURCE ($?,
            // subst.c:9920 want_indir / subst.c:122 VALID_INDIR_PARAM),
            // so the error operator is the NEXT `?` and the subject is
            // the two-character `!?`. The value is what
            // `${!?}` already produces — `$?` text names `$0`
            // (parameter_brace_find_indir, subst.c:7839-7881).
            let (var_name, word) = if bang_indirect_question {
                match name
                    .strip_prefix("!?")
                    .and_then(|tail| tail.strip_prefix('?'))
                {
                    Some(word) => ("!?", word),
                    None => (var_name, word),
                }
            } else {
                (var_name, word)
            };
            let bang_indirect_question = var_name == "!";
            if !var_name.is_empty() && !bang_indirect_question {
                return Some(
                    self.parameter_operator_value(var_name)
                        .map(|value| shell_safe_value(&value))
                        .unwrap_or_else(|| self.expand_parameter_word(word)),
                );
            }
        }
        if let Some((var_name, word)) = split_once_outside_subscript(name, '=') {
            if let Some(value) = self.parameter_operator_value(var_name) {
                return Some(super::parameter_words::dequote_stored_parameter_value(
                    shell_safe_value(&value),
                ));
            }
            // Mirror the `:=` arm above (GNU subst.c:9777 -> subst.c:10346
            // `case '='` -> parameter_brace_expand_rhs): reuse the pre-scan's
            // memoized alternate when AEPV_MEMO still holds pre-bind `None`
            // for an array-element target.
            if let Some(key) = crate::executor::expand_braced_indices::sub_site_key(name) {
                if let Some(resolved) =
                    crate::executor::expand_braced_indices::assign_applied_lookup(&key)
                {
                    return Some(super::parameter_words::dequote_stored_parameter_value(
                        resolved,
                    ));
                }
            }
            // GNU parameter_brace_expand_word sets expand_no_split_dollar_star
            // for op == '=' (subst.c:4487). This makes unquoted $* with null
            // IFS join with IFS[0] inside the value (exp11.sub ${c=${*/}}).
            let old = super::expand_braced_replacement::ASSIGNMENT_RHS.with(|f| f.get());
            super::expand_braced_replacement::ASSIGNMENT_RHS.with(|f| f.set(true));
            let result = self.expand_parameter_word(word);
            super::expand_braced_replacement::ASSIGNMENT_RHS.with(|f| f.set(old));
            // GNU parameter_brace_expand_rhs (subst.c:8172): the `=` result
            // is quote_escapes'd — its CTLNUL is field-internal data, never
            // an empty-field anchor (see dequote_stored_parameter_value).
            return Some(super::parameter_words::dequote_stored_parameter_value(
                result,
            ));
        }
        if let Some((var_name, word)) = split_once_outside_subscript(name, '+') {
            if self.parameter_operator_value(var_name).is_some() {
                return Some(self.expand_parameter_word(word));
            }
            return Some(String::new());
        }
        if let Some((array_name, index)) = parse_array_integer_subscript(name)
            .filter(|(array_name, _)| !self.is_assoc_parameter_array(array_name))
        {
            if array_name == "GROUPS" && !self.groups_shadowed() {
                let Ok(index) = usize::try_from(index) else {
                    return Some(String::new());
                };
                return Some(self.group_value_at(index).unwrap_or_default());
            }
            // rubash#1364 R3: PIPESTATUS subscripts resolve against
            // the sparse cell (silent posture, like the dynamic leg).
            if self.resolved_variable_name(array_name).as_deref() == Some("PIPESTATUS") {
                return Some(self.pipestatus_element(index).unwrap_or_default());
            }
            // rubash#375: dynamic stack arrays read the element straight
            // from the live view (silent None posture, same as the storage
            // path this replaces).
            if let Some(values) = self.dynamic_stack_array_values(array_name) {
                return Some(dense_view_element(&values, index).unwrap_or_default());
            }
            if !self.parameter_is_array_variable(array_name) {
                // Scalar base is GNU VT_VARIABLE: element 0 holds the whole
                // string, every other index is absent (rubash#755). An
                // unresolvable negative reports `bad array subscript`
                // inside the element fetch itself (arrayfunc.c
                // array_value_internal INDEX_ERROR), and the indexed arm
                // of the braced chain has already run that fetch — and
                // its report — before this arm is consulted, so this arm
                // stays silent to avoid a double report (rubash#1555).
                if index == 0 {
                    return Some(
                        self.parameter_array_storage(array_name)
                            .map(|value| shell_safe_value(&value))
                            .unwrap_or_default(),
                    );
                }
                return Some(String::new());
            }
            return Some(
                self.parameter_array_storage(array_name)
                    .and_then(|value| {
                        resolve_indexed_array_subscript(&value, index)
                            .and_then(|index| array_value_at(&value, index))
                    })
                    .map(normalize_array_expanded_value)
                    .unwrap_or_default(),
            );
        }
        if let Some((var_name, word)) = split_once_outside_subscript(name, '-') {
            // The VALUE side of `-` returns the stored parameter text
            // verbatim (GNU subst.c:8090 `w->word = temp`): a CTLNUL
            // sitting in the variable's data is field-internal data that
            // dequotes to nothing and drops the empty field — it never
            // anchors (W_HASQUOTEDNULL is expansion-result provenance,
            // lost on bind). The unset side keeps the RHS expansion's
            // marker so `${v- "$@" }` still anchors `<>`.
            return Some(
                self.parameter_operator_value(var_name)
                    .map(|value| shell_safe_value(&value))
                    .map(super::parameter_words::dequote_stored_parameter_value)
                    .unwrap_or_else(|| self.expand_parameter_word(word)),
            );
        }
        if let Some((array_name, default)) = name
            .strip_suffix("[@]")
            .or_else(|| name.strip_suffix("[*]"))
            .and_then(|array_name| {
                split_once_outside_subscript(array_name, '-').map(|_| (array_name, ""))
            })
        {
            // rubash#375: dynamic stack arrays join from the live view. The
            // empty-view test mirrors the storage path's `!value.is_empty()`
            // filter exactly (an empty view renders the empty storage
            // string; a non-empty view never does, even when every element
            // is empty).
            if let Some(values) = self.dynamic_stack_array_values(array_name) {
                if values.is_empty() {
                    return Some(default.to_string());
                }
                let joined = self.dynamic_array_joined(name).unwrap_or_default();
                return Some(joined);
            }
            return Some(
                self.parameter_array_storage(array_name)
                    .filter(|value| !value.is_empty())
                    .map(|value| self.join_array_parameter_values(&value, name))
                    .unwrap_or_else(|| default.to_string()),
            );
        }
        if let Some((array_expr, default)) = split_once_outside_subscript(name, '-') {
            if let Some(array_name) = array_expr
                .strip_suffix("[@]")
                .or_else(|| array_expr.strip_suffix("[*]"))
            {
                // rubash#375: dynamic stack arrays join from the live view
                // (same empty-view mirror as the plain `[@]-` arm above).
                if let Some(values) = self.dynamic_stack_array_values(array_name) {
                    if values.is_empty() {
                        return Some(default.to_string());
                    }
                    let joined = self.dynamic_array_joined(array_expr).unwrap_or_default();
                    return Some(joined);
                }
                return Some(
                    self.parameter_array_storage(array_name)
                        .filter(|value| !value.is_empty())
                        .map(|value| self.join_array_parameter_values(&value, array_expr))
                        .unwrap_or_else(|| default.to_string()),
                );
            }
            return Some(
                self.shell_variable_value(array_expr)
                    .filter(|value| !value.is_empty() && !is_array_storage(value))
                    .map(|value| shell_safe_value(&value))
                    .map(super::parameter_words::dequote_stored_parameter_value)
                    .unwrap_or_else(|| default.to_string()),
            );
        }
        if let Some(array_name) = name
            .strip_suffix("[@]")
            .or_else(|| name.strip_suffix("[*]"))
        {
            if array_name == "GROUPS" && !self.groups_shadowed() {
                return Some(self.groups_words().join(" "));
            }
            // rubash#375: dynamic stack arrays join from the live view.
            if let Some(joined) = self.dynamic_array_joined(name) {
                return Some(joined);
            }
            return Some(
                self.parameter_array_storage(array_name)
                    .map(|value| {
                        // GNU subst.c get_var_and_type: a scalar base is
                        // VT_VARIABLE — a one-element list whose element is
                        // the whole string, never list storage re-parsed
                        // (rubash#755).
                        if self.parameter_is_array_variable(array_name) {
                            self.join_array_parameter_values(&value, name)
                        } else {
                            shell_safe_value(&value)
                        }
                    })
                    .unwrap_or_default(),
            );
        }
        // A digit subscript of an associative array is a key, never a position:
        // the assoc arm below owns it.
        if let Some((array_name, index)) = parse_array_numeric_subscript(name)
            .filter(|(array_name, _)| !self.is_assoc_parameter_array(array_name))
        {
            if array_name == "GROUPS" && !self.groups_shadowed() {
                return Some(self.group_value_at(index).unwrap_or_default());
            }
            // rubash#375: dynamic stack arrays read the element straight
            // from the live view.
            if let Some(values) = self.dynamic_stack_array_values(array_name) {
                return Some(dense_view_element(&values, index as i128).unwrap_or_default());
            }
            if !self.parameter_is_array_variable(array_name) {
                // Scalar base: only element 0 exists (rubash#755).
                if index == 0 {
                    return Some(
                        self.parameter_array_storage(array_name)
                            .map(|value| shell_safe_value(&value))
                            .unwrap_or_default(),
                    );
                }
                return Some(String::new());
            }
            return Some(
                self.parameter_array_storage(array_name)
                    .and_then(|value| array_value_at(&value, index))
                    .map(normalize_array_expanded_value)
                    .unwrap_or_default(),
            );
        }
        if let Some((array_name, key)) = parse_array_subscript(name) {
            if self.is_assoc_parameter_array(array_name) {
                // A plain `${name[key]}` reaches this handler only after
                // the indexed handler's typed fetch returned None. When
                // that fetch was settled by the typed cell, its miss is
                // authoritative: re-deriving it from the serialized
                // storage would clone the whole storage and linear-scan
                // it per read (Θ(n) per missed read, the assoc_get_miss
                // shape), and would evaluate a side-effecting subscript
                // a second time where GNU evaluates it once. Answer the
                // miss directly; every unsettled state keeps the storage
                // leg below as the source of truth.
                if self.assoc_element_fetch_settled(name) {
                    return Some(String::new());
                }
                let key = self.assoc_subscript_key(key);
                return Some(
                    self.parameter_array_storage(array_name)
                        .and_then(|value| assoc_value_at(&value, &key))
                        .unwrap_or_default(),
                );
            }
            if let Some(value) = self.array_element_parameter_value(name) {
                return Some(normalize_array_expanded_value(value));
            }
        }
        None
    }
}
