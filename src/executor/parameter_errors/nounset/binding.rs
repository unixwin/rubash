//! Variable, array-element, and subscript binding checks for nounset.

use super::super::*;

impl Executor {
    /// niubash#993 §1: does the in-order scan's simulated-binding table
    /// already hold a `:=`/`=` bind for `name`? Exact set-ness and
    /// set-unknown both count as bound — GNU's
    /// parameter_brace_expand_rhs (subst.c:7966) bound them by the time
    /// a later fragment is judged.
    pub(in crate::executor::parameter_errors) fn scan_sim_says_bound(&self, name: &str) -> bool {
        matches!(
            self.scan_sim_value(name),
            Some(ScanValue::Set(_)) | Some(ScanValue::SetUnknown)
        )
    }

    /// GNU subst.c check_unbound_variable: a variable is unbound under
    /// nounset when it has no value — and an array/assoc cell with zero
    /// elements counts as unset for scalar-form expansions (new-exp15
    /// `-uc`: `${foo}` / `${foo@a}` on `declare -a foo=()` report
    /// `foo: unbound variable`, while `${foo[@]}` stays bound).
    pub(in crate::executor::parameter_errors) fn nounset_variable_bound(&self, name: &str) -> bool {
        // niubash#993 §1: a `:=`/`=` fragment earlier in the same
        // left-to-right expansion walk already bound this name when the
        // reference is judged — the simulated table holds that evolved
        // state (subst.c:7966 parameter_brace_expand_rhs binds as it
        // goes inside expand_word_internal's single walk).
        if self.scan_sim_says_bound(name) {
            return true;
        }
        if self.dynamic_parameter_is_set(name) {
            return true;
        }
        // GNU variables.c: the dynamic stack arrays (BASH_SOURCE,
        // BASH_LINENO, FUNCNAME, BASH_ARGV, BASH_ARGC, PIPESTATUS) are
        // dynamic-var cells whose value is composed live from the
        // call/source stacks, so the scalar form is bound exactly when
        // element 0 of that composed view exists. The env mirror is only
        // refreshed where source frames are pushed, so mirror-based
        // adjudication can report a live array as unbound on paths the
        // push never took (bats#385 under rubash#2212: ${BASH_SOURCE[0]}
        // in a command substitution at a fresh main script's top level).
        // An explicit `unset` of the name (UNSET_DYNAMIC_VARS) keeps the
        // unbound verdict.
        if !is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, name) {
            if let Some(view) = self.dynamic_stack_array_values(name) {
                return !view.is_empty();
            }
        }
        // GNU variables.c bind: att_invisible (rubash DECLARED_UNSET_VARS)
        // means the cell carries no value — the name is unbound even when a
        // stale typed-mirror cell or an inherited process-env residue
        // exists (the same invariant the scalar value read applies at
        // variable_state.rs — rubash#409; a `local NAME` declared-unset
        // must report `NAME: unbound variable`, rubash#970). The
        // contains_key conjunct keeps a leftover mark from masking a real
        // binding the way a re-assignment leaves it.
        if is_marked_var(&self.shell_state.env_vars, DECLARED_UNSET_VARS, name)
            && !self.shell_state.env_vars.contains_key(name)
        {
            return false;
        }
        // GNU variables.c find_variable returns the CELL, and the scalar
        // form reads element/key "0" of it:
        //   subst.c:7787-7790 parameter_brace_expand_word()
        //     assoc_p (var) -> assoc_reference (assoc_cell (var), "0")
        //     array_p (var) -> array_reference (array_cell (var), 0)
        //   array.c:657 array_reference() / assoc.c:120 assoc_reference()
        //     return NULL when that element is absent
        //   subst.c:10162-10169 parameter_brace_expand()
        //     var_is_set == 0 -> err_unboundvar (error.c:448)
        // So the scalar form is bound EXACTLY when element 0 exists: a
        // non-empty array holding no element 0 (`a=([3]=x)`, or `(x y)` after
        // `unset "a[0]"`) is unbound for `${a}`, while `${a[@]}` stays bound
        // because all_element_arrayref exempts the `@`/`*` forms from that
        // check. The previous rule ("the cell holds any element") was wrong
        // in both directions. A scalar whose text merely looks like an array
        // (x='()', rubash #311: liquidprompt tools/config-from-doc.sh) is
        // still bound — it is a scalar cell, not an array one.
        //
        // For arrays and assoc arrays the MIRROR decides, through the same
        // helpers the value read uses (variable_state.rs:462-470
        // scalar_parameter_value -> assoc_value_at(storage, "0") /
        // array_value_at(storage, 0)), so boundness and the value it guards
        // agree by construction. The typed cell is consulted for scalars and
        // for unmarked arrays only: the ASSOC cell has no writer-side sync
        // at all — only declare/printf create it, and every later mirror
        // write (`m[k]=v`, `unset "m[k]"`, `m=(...)`, `printf -v m[k]`, …)
        // leaves it stale (rubash#618) — so trusting it let a stale cell
        // print a value while calling the name bound, or abort a working
        // script as unbound. Both parses are content-addressed memos
        // (arrays/storage.rs:64, assignment_helpers.rs:491) and the value
        // read performs the same one, so this costs a cache hit.
        let assoc_marked = is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, name);
        let array_marked = is_marked_array_var(&self.shell_state.env_vars, name);
        if assoc_marked || array_marked {
            return self.array_scalar_form_is_bound(name, assoc_marked);
        }
        if let Some(variable) = self.shell_state.variables.get(name) {
            return match &variable.value {
                crate::shell::ShellValue::Scalar(_) => true,
                crate::shell::ShellValue::IndexedArray(entries) => entries.contains_key(&0),
                crate::shell::ShellValue::AssociativeArray(entries) => entries.contains_key("0"),
            };
        }
        match self.shell_state.env_vars.get(name) {
            Some(value) => {
                if value.starts_with(STORAGE_WORD_PREFIX) {
                    let resolved = self
                        .resolved_variable_name(name)
                        .unwrap_or_else(|| name.to_string());
                    return self
                        .parameter_array_storage(&resolved)
                        .map(|storage| {
                            if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &resolved) {
                                assoc_value_at(&storage, "0").is_some()
                            } else {
                                array_value_at(&storage, 0).is_some()
                            }
                        })
                        .unwrap_or(false);
                }
                true
            }
            None => !array_marked && self.session_env_var_exact(name).is_some(),
        }
    }

    /// Boundness of the scalar form for an array/assoc-marked name: element
    /// 0 (array.c:657) or key "0" (assoc.c:120), read from the mirror — the
    /// same representation the value read consults, so the two cannot
    /// disagree (see nounset_variable_bound).
    pub(in crate::executor::parameter_errors) fn array_scalar_form_is_bound(
        &self,
        name: &str,
        assoc_marked: bool,
    ) -> bool {
        let resolved = self
            .resolved_variable_name(name)
            .unwrap_or_else(|| name.to_string());
        let assoc =
            assoc_marked || is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &resolved);
        self.parameter_array_storage(&resolved)
            .map(|storage| {
                if assoc {
                    assoc_value_at(&storage, "0").is_some()
                } else {
                    array_value_at(&storage, 0).is_some()
                }
            })
            .unwrap_or(false)
    }

    /// Boundness of an attribute-transform TARGET (`${name@a}` /
    /// `${name@A}` / the `!indirect@a` forms) under nounset: the
    /// attribute-display transforms never consume the scalar value, so GNU
    /// judges them by the CELL, not by element 0 — variables.c:1912
    /// `var_isset` (`var->value != 0`; for an array cell the pointer is
    /// non-NULL the moment ANY element exists) and subst.c:8927
    /// parameter_brace_transform's `if (value == 0 && xc != 'A' && xc !=
    /// 'a') return NULL`, which lets the display transforms run on a NULL
    /// value. Empirical GNU 5.3.20 matrix (probes 2026-12-16,
    /// new-exp15.sub -uc block): `declare -a A=([1]=one)` keeps `${A@a}`
    /// bound (prints `a`) while the scalar form `${A}` — array.c:657
    /// `array_reference(cell, 0)` — reports `A: unbound variable`; an
    /// empty `declare -a A=()` is unbound for BOTH forms.
    ///
    /// The prologue mirrors `nounset_variable_bound` (simulated `:=`/`=`
    /// binds, dynamic parameters, dynamic stack arrays, declared-unset
    /// invisibility); only the array/assoc verdict differs — ANY element
    /// instead of element 0.
    pub(in crate::executor::parameter_errors) fn nounset_transform_target_bound(
        &self,
        name: &str,
    ) -> bool {
        if self.scan_sim_says_bound(name) {
            return true;
        }
        if self.dynamic_parameter_is_set(name) {
            return true;
        }
        if !is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, name) {
            if let Some(view) = self.dynamic_stack_array_values(name) {
                return !view.is_empty();
            }
        }
        if is_marked_var(&self.shell_state.env_vars, DECLARED_UNSET_VARS, name)
            && !self.shell_state.env_vars.contains_key(name)
        {
            return false;
        }
        let resolved = self
            .resolved_variable_name(name)
            .unwrap_or_else(|| name.to_string());
        let assoc_marked = is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &resolved);
        let array_marked = is_marked_array_var(&self.shell_state.env_vars, &resolved);
        if assoc_marked || array_marked {
            return self
                .parameter_array_storage(&resolved)
                .map(|storage| {
                    if assoc_marked {
                        !assoc_entries(&storage).is_empty()
                    } else {
                        !array_values(&storage).is_empty()
                    }
                })
                .unwrap_or(false);
        }
        if let Some(variable) = self.shell_state.variables.get(name) {
            return match &variable.value {
                crate::shell::ShellValue::Scalar(_) => true,
                crate::shell::ShellValue::IndexedArray(entries) => !entries.is_empty(),
                crate::shell::ShellValue::AssociativeArray(entries) => !entries.is_empty(),
            };
        }
        match self.shell_state.env_vars.get(name) {
            Some(value) => {
                if value.starts_with(STORAGE_WORD_PREFIX) {
                    let resolved = self
                        .resolved_variable_name(name)
                        .unwrap_or_else(|| name.to_string());
                    return self
                        .parameter_array_storage(&resolved)
                        .map(|storage| {
                            if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &resolved) {
                                !assoc_entries(&storage).is_empty()
                            } else {
                                !array_values(&storage).is_empty()
                            }
                        })
                        .unwrap_or(false);
                }
                true
            }
            None => !array_marked && self.session_env_var_exact(name).is_some(),
        }
    }

    /// GNU subst.c check_unbound_variable: whether an `a[sub]` element
    /// reference is unbound -- `[@]`/`[*]` are never unbound, an absent
    /// element reports the whole `a[k]` reference text.
    /// GNU subst.c:7502-7508 array_length_reference: in the `${#base[sub]}`
    /// length form, an absent (var == 0), declared-unset (att_invisible ->
    /// DECLARED_UNSET_VARS), or non-array (assoc_p == 0 && array_p == 0,
    /// i.e. a plain scalar) base under nounset returns INTMAX_MIN, which the
    /// caller (subst.c:9945-9951 parameter_brace_expand) turns into a fatal
    /// `base[sub]: unbound variable`. A real array/assoc base never reaches
    /// that branch: unset elements report length 0 (subst.c:7538-7539).
    pub(in crate::executor::parameter_errors) fn nounset_length_reference_unbound(
        &self,
        base: &str,
        reported: &str,
    ) -> Option<String> {
        let storage = self.parameter_array_storage(base);
        let resolved = self
            .resolved_variable_name(base)
            .unwrap_or_else(|| base.to_string());
        let is_array = storage.as_deref().is_some_and(is_array_storage)
            || is_marked_array_var(&self.shell_state.env_vars, &resolved);
        // FUNCNAME is att_invisible outside functions (variables.c:1812),
        // so it is in the unbound class at function_depth == 0 here too.
        let unbound = storage.is_none()
            || (base == "FUNCNAME" && self.shell_state.function_depth == 0)
            || is_marked_var(&self.shell_state.env_vars, DECLARED_UNSET_VARS, &resolved)
            || !is_array;
        unbound.then(|| reported.to_string())
    }

    /// Build the printed (name, message) pair for a nounset fatal.
    /// GNU parameter_brace_expand evaluates the subscript before
    /// check_unbound_variable, so an indexed reference whose negative
    /// subscript lands before the array start first draws
    /// `base: bad array subscript` and only then the fatal
    /// `base[sub]: unbound variable` (rubash#1170). The nounset scan is
    /// side-effect-free (it can run speculatively), so the earlier line
    /// rides inside the message of the single diagnostic the caller
    /// prints: every print site formats `{prefix}{name}: {message}`,
    /// which reproduces the two GNU lines byte-for-byte. Positive-index
    /// and associative references are valid references and keep the
    /// plain single-line form.
    pub(in crate::executor::parameter_errors) fn nounset_unbound_diagnostic(
        &self,
        reported: String,
    ) -> (String, String) {
        if let Some((base, sub)) = parse_array_subscript(&reported) {
            if !self.is_assoc_parameter_array(base) {
                let index = self.eval_integer_assignment_value(sub);
                // A scalar/unset base has only element 0, so every
                // negative subscript is an invalid reference; an array
                // base is invalid only when the element is absent (the
                // subscript lands before the array start).
                let invalid = index < 0
                    && (!self.parameter_is_array_variable(base)
                        || self.nounset_indexed_element_absent(base, sub));
                if invalid {
                    return (
                        base.to_string(),
                        format!(
                            "bad array subscript\n{}{reported}: unbound variable",
                            self.diagnostic_prefix()
                        ),
                    );
                }
            }
        }
        (reported, "unbound variable".to_string())
    }

    pub(in crate::executor::parameter_errors) fn nounset_array_element_unbound(
        &self,
        base: &str,
        sub: &str,
        reported: &str,
    ) -> Option<String> {
        if sub == "@" || sub == "*" {
            return None;
        }
        // niubash#993 §1: an `:=`/`=` fragment earlier in this walk may
        // have bound exactly this element — `${a[0]:=el}` makes
        // `${a[0]}` (and the bare `$a` scalar read of element 0)
        // bound for everything the walk judges after it.
        if self.scan_sim_says_bound(&format!("{base}[{sub}]")) {
            return None;
        }
        // Dynamic stack arrays: adjudicate the element against the live
        // composed view, as in nounset_variable_bound — the env mirror
        // below is not refreshed on every path the stack itself takes
        // (bats#385 under rubash#2212).
        if !is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, base) {
            if let Some(view) = self.dynamic_stack_array_values(base) {
                let index = self.eval_integer_assignment_value(sub);
                let len = view.len() as i128;
                let effective = if index < 0 { len + index } else { index };
                return (effective < 0 || effective >= len).then(|| reported.to_string());
            }
        }
        if self.is_assoc_parameter_array(base) {
            let key = self.assoc_subscript_key(sub);
            return self
                .parameter_array_storage(base)
                .and_then(|storage| assoc_value_at(&storage, &key))
                .is_none()
                .then(|| reported.to_string());
        }
        // Scalar (or unset) base: only element 0 exists, and only when the
        // variable itself is set. Array storage consults the element table.
        // rubash#4689: check the declared array type (`parameter_is_array_variable`),
        // never a bare leading `'('` on a scalar value such as `COMP_WORDS="()"`
        // from prefix assignment `COMP_WORDS=() _get_cword`.
        match self.shell_state.env_vars.get(base) {
            Some(_) if self.parameter_is_array_variable(base) => self
                .nounset_indexed_element_absent(base, sub)
                .then(|| reported.to_string()),
            Some(_) => (self.eval_integer_assignment_value(sub) != 0).then(|| reported.to_string()),
            None => (!self.dynamic_parameter_is_set(base) && self.session_env_var(base).is_none()
                || self.eval_integer_assignment_value(sub) != 0)
                .then(|| reported.to_string()),
        }
    }

    /// GNU arrayfunc.c valid_array_reference + variables.c array_value:
    /// element existence for an indexed-array `a[sub]` reference. `sub` has
    /// already been screened for unset names by the caller.
    pub(in crate::executor::parameter_errors) fn nounset_indexed_element_absent(
        &self,
        base: &str,
        sub: &str,
    ) -> bool {
        // niubash#993 §1: a simulated `:=`/`=` bind for this element
        // counts as present.
        if self.scan_sim_says_bound(&format!("{base}[{sub}]")) {
            return false;
        }
        let index = self.eval_integer_assignment_value(sub);
        self.shell_state
            .env_vars
            .get(base)
            .and_then(|storage| {
                resolve_indexed_array_subscript(storage, index)
                    .and_then(|i| array_value_at(storage, i))
            })
            .is_none()
    }

    /// GNU arith.c: while evaluating an indexed-array subscript under
    /// nounset, the first unset variable name in the expression is the one
    /// reported as unbound (nameref25.sub ok 4).
    pub(in crate::executor::parameter_errors) fn nounset_subscript_unset_name(
        &self,
        subscript: &str,
    ) -> Option<String> {
        if subscript.contains('"') || subscript.contains('\'') {
            return None;
        }
        let mut chars = subscript.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '`' {
                // A command substitution inside the subscript is evaluated
                // by expand_arith_string (subst.c:3981) in a forked child
                // (subst.c:7143) — its variables are the child's business
                // and never leak to this scan (rubash#3540).
                while let Some(body_ch) = chars.next() {
                    if body_ch == '\\' {
                        chars.next();
                        continue;
                    }
                    if body_ch == '`' {
                        break;
                    }
                }
                continue;
            }
            if ch == '$' && chars.peek().copied() == Some('(') {
                chars.next();
                let mut depth = 1usize;
                while let Some(body_ch) = chars.next() {
                    if body_ch == '\\' {
                        chars.next();
                        continue;
                    }
                    if body_ch == '(' {
                        depth += 1;
                    } else if body_ch == ')' {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                }
                continue;
            }
            if !is_shell_name_start(ch) {
                continue;
            }
            let mut token = String::from(ch);
            while let Some(&next) = chars.peek() {
                if !is_shell_name_char(next) {
                    break;
                }
                token.push(next);
                chars.next();
            }
            if !self.dynamic_parameter_is_set(&token)
                && !self.shell_state.env_vars.contains_key(&token)
                && self.session_env_var(&token).is_none()
            {
                return Some(token);
            }
        }
        None
    }

    /// GNU subst.c:3707 get_dollar_var_value: numeric parameter 0 is the
    /// special `$0` cell (dollar_vars[0], the shell/script name), while
    /// 1.. index the positional window. This is the lookup
    /// parameter_brace_expand_word (subst.c:7684 valid_number) performs
    /// for an all-digit NAME, so `${!0}`/`${!00}` indirect through $0's
    /// VALUE, never through $1 (rubash#3784).
    pub(in crate::executor) fn numeric_parameter_value(&self, index: usize) -> Option<String> {
        if index == 0 {
            return Some(self.script_name_value());
        }
        self.shell_state.positional_window().get(index - 1).cloned()
    }

    pub(in crate::executor) fn parameter_error_value(&self, name: &str) -> Option<String> {
        // GNU subst.c:7786 (parameter_brace_expand_word, PF_ALLINDS) +
        // subst.c:10142 (var_is_set/var_is_null): for `${arr[@]}` /
        // `${arr[*]}` the value an operator tests is the whole-array join
        // — NULL only when the array has NO elements, never merely
        // because an all-element subscript is not an element reference.
        // parameter_operator_value implements exactly that rule for
        // `:-`/`:=`; route the error-operator scan through it too, or
        // `${a[@]:?}` on a non-empty array misreads as unset
        // (array_element_parameter_value returns None for `[@]`/`[*]`)
        // and aborts the script (rubash#1174).
        if name.ends_with("[@]") || name.ends_with("[*]") {
            return self.parameter_operator_value(name);
        }
        match name {
            "#" => Some(self.shell_state.positional_window().len().to_string()),
            // GNU chk_atstar (subst.c): `$@`/`$*` are UNSET with zero
            // positional parameters, so `-` substitutes the default word
            // (more-exp.tests `${*-x}` with no args prints x) instead of
            // keeping a null value.
            "@" | "*" if self.shell_state.positional_window().is_empty() => None,
            // GNU string_list_dollar_star: `*` joins with IFS[0]; `@` space.
            "@" => Some(self.shell_state.positional_window().join(" ")),
            "*" => Some(self.positional_params_star_joined()),
            "?" => Some(self.dollar_question_status().to_string()),
            "$" => Some(self.shell_pid_value().to_string()),
            // `$!` is unset until the first background job (variables.c), so
            // `${!-ok 27}` substitutes `ok 27` and `${@-x}`/`${*-x}` with no
            // positionals substitute their default word.
            "!" if self.shell_state.last_background_pid.is_none() => None,
            "!" => Some(self.last_background_pid_value()),
            "-" => Some(self.shell_option_flags()),
            "0" => Some(self.script_name_value()),
            _ => {
                // GNU subst.c:10131: the five dynamic stack arrays
                // fetch element 0 of the live ARRAY object for the
                // operator tests — NULL when it has no element 0
                // (rubash#2334; see dynamic_stack_array_scalar).
                if let Some(fetch) = self.dynamic_stack_array_scalar(name) {
                    return fetch;
                }
                if let Some(value) = self.dynamic_parameter_value(name) {
                    return Some(value);
                }
                if let Ok(index) = name.parse::<usize>() {
                    return self.numeric_parameter_value(index);
                }
                if let Some(value) = self.array_element_parameter_value(name) {
                    return Some(value);
                }
                // GNU var_is_set/var_is_null on a BARE array name read
                // element 0 (variables.c get_string_value; assoc: key
                // "0"): an assoc without key "0", or a sparse indexed
                // array with no element 0, is NULL for the error
                // operators even though other elements exist. The raw
                // storage string is non-empty for any non-empty array,
                // so reading it directly made `${m:?}`/`${a:?}` on such
                // arrays silently pass (rubash#1597).
                if self.shell_state.env_vars.attr_of(name).nameref {
                    return match self.nameref_resolution(name) {
                        NamerefResolution::Target(target) => self.parameter_error_value(&target),
                        NamerefResolution::Circular => self.circular_fallback_value(name),
                        NamerefResolution::MaxDepth | NamerefResolution::Unresolved => None,
                        NamerefResolution::NotNameref => {
                            match self.shell_state.env_vars.get(name) {
                                Some(value) if self.parameter_is_array_variable(name) => {
                                    self.scalar_parameter_value(name, value)
                                }
                                value => value.cloned(),
                            }
                        }
                    };
                }
                match self.shell_state.env_vars.get(name) {
                    Some(value) if self.parameter_is_array_variable(name) => {
                        self.scalar_parameter_value(name, value)
                    }
                    value => value.cloned(),
                }
            }
        }
    }
}
