use super::*;

impl Executor {
    /// Apply side-effect writes from arithmetic evaluation in array
    /// subscripts (e.g. `count++` in `${arr[$((count++))]}`) to the real
    /// env_vars. Called by the mutable parameter expansion path after
    /// `expand_braced_indexed_parameter` or `array_element_parameter_value`
    /// returns.
    ///
    /// The deferred `&self` subscript evaluation records its
    /// evaluation-order events (rubash#3246: a failed nameref bind,
    /// rubash#3078: a locale bind) in the shared ArithEvalEvent log,
    /// but no arithmetic entry ever drains them — the subscript is
    /// memoized, so the mutable entry never re-evaluates it. Drain
    /// them here, at the same boundary where the evaluation's writes
    /// land, with no command label: GNU array_expand_index runs with
    /// this_command_name NULL (arrayfunc.c:1374-1378), so
    /// expansion-context diagnostics carry none. The drain runs even
    /// when the write queue is empty — a failed bind writes nothing —
    /// and it can only see expansion-context events: the four call
    /// sites are word-expansion/command boundaries, never inside an
    /// arithmetic entry's clear-to-drain window, so no entry-owned
    /// event can be in the log here.
    pub(in crate::executor) fn apply_pending_subscript_writes(&mut self) {
        self.drain_arith_eval_events();
        let writes = PENDING_SUBSCRIPT_WRITES.with(|w| std::mem::take(&mut *w.borrow_mut()));
        for (name, value) in writes {
            if self.shell_state.env_vars.get(&name) != Some(&value) {
                self.shell_state
                    .env_vars
                    .insert(name.clone(), value.clone());
                // Also sync to shell_state.variables, which is checked
                // first by shell_variable_value (variable_state.rs:178-184).
                if let Some(variable) = self.shell_state.variables.get_mut(&name) {
                    variable.value = crate::shell::ShellValue::Scalar(value);
                } else if !name.starts_with("__RUBASH_") {
                    let _ = self.shell_state.variables.set_scalar(&name, &value);
                }
            }
        }
    }

    /// rubash#3649: commit arithmetic writes a substring offset/length
    /// evaluation produced. The `&self` substring parse evaluates the
    /// offset against a snapshot env, so its writes ride with the parse
    /// result (`parse_parameter_substring_with_writes`); only the caller
    /// that actually USES the parsed result may call this -- a probe
    /// that discards the result must never commit them, or the real
    /// expansion's re-evaluation would apply the write twice.
    pub(in crate::executor) fn queue_pending_subscript_writes(
        &self,
        writes: Vec<(String, String)>,
    ) {
        if !writes.is_empty() {
            PENDING_SUBSCRIPT_WRITES.with(|pending| pending.borrow_mut().extend(writes));
        }
    }

    /// rubash#2558: mark the deferred-write queue before a command-level
    /// `:?`/`?` pre-scan pass, and roll the queue back to the mark when
    /// the scan reaches no error verdict.
    ///
    /// GNU fetches a `${parameter:?word}` parameter exactly once:
    /// `parameter_brace_expand` (subst.c:9777) calls
    /// `array_value_internal` (arrayfunc.c), which evaluates the
    /// subscript inside that single fetch, and the error check reads the
    /// fetched value (`parameter_brace_expand_error`, subst.c:8216-8230,
    /// expands the message word only on the error path). Rubash's
    /// pre-scan is a second, verdict-only fetch layered over the real
    /// expansion, so the side-effect writes its subscript evaluations
    /// queue here must not survive a no-error verdict — the real
    /// expansion is about to evaluate the same subscript for real, and
    /// applying both copies runs the side effect twice (and the real
    /// fetch reads the element at the already-advanced index). On an
    /// error verdict the command aborts before any real expansion, so
    /// the scan's evaluation is the only one and its writes stay queued
    /// for the usual apply points, exactly as if no window existed.
    ///
    /// The mark is taken at whole-scan granularity, never per fragment:
    /// later fragments of the same scan legitimately observe earlier
    /// fragments' queued writes through the overlay (sparse-array
    /// verdicts depend on it), and nested scan windows compose because
    /// each rollback only truncates what its own window appended.
    pub(in crate::executor) fn scan_pending_writes_mark() -> usize {
        PENDING_SUBSCRIPT_WRITES.with(|w| w.borrow().len())
    }

    /// Roll back the deferred-write queue to a mark taken by
    /// `scan_pending_writes_mark`, discarding every write a no-error
    /// pre-scan pass appended. A queue shorter than the mark (a mid-scan
    /// apply drained it) truncates as a no-op.
    pub(in crate::executor) fn scan_pending_writes_rollback(mark: usize) {
        PENDING_SUBSCRIPT_WRITES.with(|w| w.borrow_mut().truncate(mark));
    }

    pub(in crate::executor) fn expand_braced_indexed_parameter(
        &self,
        name: &str,
    ) -> Option<String> {
        // A plain local/tempenv shadow owns the name (rubash#2424):
        // the carrier-derived faces below are the dynamic variable's
        // reads and must not answer for the shadowing binding.
        if name == "DIRSTACK[@]" || name == "DIRSTACK[*]" {
            if self.dirstack_shadowed() {
                return None;
            }
            return Some(crate::builtins::pushd::stack_words(
                &self.shell_state.env_vars,
                &self.shell_state.cwd,
            ));
        }
        if let Some(rest) = name
            .strip_prefix("DIRSTACK[")
            .and_then(|r| r.strip_suffix(']'))
        {
            if !self.dirstack_shadowed() {
                if let Some(index) = self.dirstack_subscript(rest) {
                    return Some(
                        crate::builtins::pushd::stack_value(
                            &self.shell_state.env_vars,
                            &self.shell_state.cwd,
                            index,
                        )
                        .unwrap_or_default(),
                    );
                }
            }
        }
        // The substring form is tried BEFORE the `#`-prefix arms below:
        // `${#:0:1}` is a substring of the `$#` value, but the `#` arm
        // claims every `#`-initial name and returns None for non-length
        // operands, so a substring arm placed after them never saw it
        // (rubash#3063). The parse admits only a bare `#`
        // name before the colon, so the length forms (`${#arr[@]}`,
        // `${#?}`, `${#v}`) — none of which carry a top-level colon
        // after a bare `#` — still fall through to the arms below.
        if let Some(((var_name, offset, length), writes)) = name
            .contains(':')
            .then(|| self.parse_parameter_substring_with_writes(name))
            .flatten()
        {
            // rubash#3649: this parse's result is the expansion, so commit
            // its offset/length arithmetic writes.
            self.queue_pending_subscript_writes(writes);
            return Some(self.expand_braced_substring_parameter(var_name, offset, length));
        }
        if let Some(array_name) = name.strip_prefix('#').and_then(|name| {
            name.strip_suffix("[@]")
                .or_else(|| name.strip_suffix("[*]"))
        }) {
            if array_name == "GROUPS" && !self.groups_shadowed() {
                return Some(self.groups_words().len().to_string());
            }
            // A visible array with a current cell is set: no nounset case,
            // and no storage render or second lookup just to count it.
            if let Some(cell) = self.plain_array_cell(array_name) {
                let len = match cell {
                    crate::shell::ShellValue::IndexedArray(entries) => entries.len(),
                    crate::shell::ShellValue::AssociativeArray(entries) => entries.len(),
                    _ => self.array_length(array_name),
                };
                return Some(len.to_string());
            }
            // Only whether the name is bound matters here; a plain array
            // answers that without cloning its storage.
            let (bound, resolved) = match self.plain_array_storage_name(array_name) {
                Some(storage_name) => (
                    self.shell_state
                        .env_vars
                        .contains_key(storage_name.as_ref()),
                    storage_name,
                ),
                None => (
                    self.parameter_array_storage(array_name).is_some(),
                    std::borrow::Cow::Owned(
                        self.resolved_variable_name(array_name)
                            .unwrap_or_else(|| array_name.to_string()),
                    ),
                ),
            };
            // Cell type, not storage text: `${#x[@]}` on a scalar
            // `x='(a b c)'` is 1, not 3 (rubash#755).
            let is_array = self.parameter_is_array_variable(&resolved);
            // GNU subst.c:7502-7517 array_length_reference: with nounset
            // active, an absent (var == 0), declared-unset
            // (att_invisible -> DECLARED_UNSET_VARS), or non-array
            // (assoc_p == 0 && array_p == 0, i.e. a plain scalar) variable
            // is an error in the all-elements length form. Because the
            // subscript IS `@'/`*', the ksh93 branch applies (subst.c:7510-
            // 7516): err_unboundvar prints `name: unbound variable` (the
            // subscript is temporarily NUL'd at subst.c:7512-7513, so the
            // message carries only the bare name), set_exit_status(1) runs
            // (subst.c:7504), and the returned -1 becomes &expand_wdesc_error
            // (subst.c:9955-9956): the enclosing command is abandoned but
            // the script continues with $? == 1. The non-fatal
            // expansion-error rails below mirror the err_badarraysub path
            // (subst.c:7568) already used by expand_braced_length_parameter.
            // FUNCNAME carries att_invisible outside any function
            // (variables.c:1812 make_funcname_visible), so it joins the
            // unbound class at function_depth == 0 even though the init
            // marks it in ARRAY_VARS (probe 2026-09-27: set -u;
            // echo ${#FUNCNAME[@]} at top level errors non-fatally, the
            // other dynamic arrays do not).
            let unbound_class = !bound
                || (array_name == "FUNCNAME" && self.shell_state.function_depth == 0)
                || is_marked_var(&self.shell_state.env_vars, DECLARED_UNSET_VARS, &resolved)
                || !is_array;
            if unbound_class && self.shell_state.env_vars.shell_option_enabled("nounset") {
                self.write_diagnostic_fd2(
                    format!("{}{array_name}: unbound variable\n", self.error_prefix()).as_bytes(),
                );
                self.shell_state.arithmetic_nonfatal_error.set(true);
                self.shell_state.arithmetic_nonfatal_errexit.set(true);
                return Some(String::new());
            }
            let count = match (bound, is_array) {
                (false, _) => 0,
                (true, true) => self.array_length(array_name),
                (true, false) => 1,
            };
            return Some(count.to_string());
        }
        // `${#}` is the braced spelling of `$#`; `${##pat}` and `${#%pat}`
        // are prefix/suffix removal on `$#`, not length expansions. The
        // bare `${##}` however is the LENGTH of `$#` (exp.tests:376 prints
        // 1 with $#=5), like `${#!}` is the length of `$!`.
        if name == "#" {
            return Some(self.expand_parameter_named_value("#"));
        }
        if let Some(rest) = name.strip_prefix('#') {
            // subst.c:9798-9810 + 9837-9862 + 9931-9938
            // valid_length_expression: `${#` is the length form only when
            // the text after `#` is an identifier, an all-digit
            // positional, an array reference, or a single
            // special-parameter char (`${#-}` is len($-), `${##}` is
            // len($#)). Otherwise `#` IS the `$#` parameter and the next
            // char is an operator on it — `${#/x/y}` is pattern
            // substitution on `$#`, `${#-x}` the default-word op, and
            // `${##pat}`/`${#%pat}` are removal ops on `$#`. The
            // parameter_errors gate (is_length_operator_expression) has
            // already rejected the empty-word operator forms and the
            // `#`+starter bad-length names.
            let bytes = rest.as_bytes();
            // rubash#1287: `${#$'...'}` — GNU accepts a complete ANSI-C
            // quoted literal as the length operand and expands the
            // length of the unset parameter: 0.
            if crate::executor::expand_word::ansi_c_literal_end(bytes) == Some(bytes.len() - 1) {
                return Some("0".to_string());
            }
            let is_length_operand = bytes.iter().all(|b| b.is_ascii_digit())
                || is_shell_name(rest)
                || (rest.len() == 1
                    && matches!(bytes[0], b'@' | b'*' | b'#' | b'?' | b'-' | b'$' | b'!'))
                || parse_array_subscript(rest)
                    .is_some_and(|(array_name, _)| is_shell_name(array_name));
            if is_length_operand {
                return Some(self.expand_braced_length_parameter(rest));
            }
            return None;
        }
        // (The substring form is handled near the top of this function,
        // before the `#`-prefix arms — see the comment there.)
        // GNU valid_array_reference only treats NAME[...] as an array
        // subscript when NAME is a valid identifier. A pattern-replacement
        // word like `z//[^;]` extracts array name "z//" here; without the
        // identifier check the `;` key failed arithmetic evaluation and
        // printed a spurious "z//: bad array subscript" (new-exp8.sub).
        if let Some((array_name, _)) = parse_array_subscript(name) {
            if is_shell_name(array_name) {
                return self.array_element_parameter_value(name);
            }
        }
        None
    }

    fn expand_braced_length_parameter(&self, var_name: &str) -> String {
        if let Some(scalar_opt) = is_shell_name(var_name)
            .then(|| self.plain_scalar_value_ref(var_name))
            .flatten()
        {
            return scalar_opt
                .map(|v| parameter_char_length(v).to_string())
                .unwrap_or_else(|| "0".to_string());
        }
        if matches!(var_name, "@" | "*") {
            return self.shell_state.positional_window().len().to_string();
        }
        if is_special_parameter_name(var_name) || var_name.parse::<usize>().is_ok() {
            // rubash#1635: measure in data units like every other leg
            // of this function — the transport text counts a carrier
            // escape pair (U+E400 + payload, raw-byte pair) as two
            // chars for what is one data character.
            return parameter_char_length(&self.expand_parameter_named_value(var_name)).to_string();
        }
        if let Some((array_name, index)) = parse_array_integer_subscript(var_name)
            .filter(|(array_name, _)| !self.is_assoc_parameter_array(array_name))
        {
            // GNU subst.c:7488 array_length_reference: an absent or
            // invisible (declared-unset) variable returns 0 BEFORE the
            // subscript is adjudicated — no diagnostic even for a
            // negative subscript.
            if is_marked_var(&self.shell_state.env_vars, DECLARED_UNSET_VARS, array_name) {
                return "0".to_string();
            }
            // PIPESTATUS elements live in the cell, never in the env
            // mirror, so the mirror legs below read 0 for every live
            // element; adjudicate through the shape machinery instead
            // (rubash#1555: live lengths, and the scalar-shape window
            // form ${#PIPESTATUS[-1]} is the bad-subscript case).
            if self.resolved_variable_name(array_name).as_deref() == Some("PIPESTATUS") {
                use crate::shell::state::PipestatusShape;
                let shape = self.shell_state.pipestatus_shape;
                if shape == PipestatusShape::Absent {
                    return "0".to_string();
                }
                if let Some(element) = self.pipestatus_element(index) {
                    return parameter_char_length(&element).to_string();
                }
                if index < 0
                    && matches!(shape, PipestatusShape::Scalar | PipestatusShape::LiveArray)
                    && !self.pipestatus_subscript_resolves(index)
                {
                    self.write_diagnostic_fd2(
                        format!("{}[{}]: bad array subscript\n", self.error_prefix(), index)
                            .as_bytes(),
                    );
                    self.shell_state.arithmetic_nonfatal_error.set(true);
                    return String::new();
                }
                return "0".to_string();
            }
            // GNU subst.c:7561-7569: negative subscripts to indexed arrays
            // count back from end; if still negative, err_badarraysub is
            // called and the expansion returns empty (array.tests:232-240
            // ${#xpath[-10]} with max_index=5 -> -4 -> bad array subscript,
            // echo produces an empty line, not "0"). The rebase is gated
            // on array_p(var) (subst.c:7563), so a SCALAR base with a
            // negative subscript takes the same error return
            // (rubash#1555: ${#v[-1]} printed the scalar's length via
            // the dense mirror resolve instead).
            if index < 0 && !self.parameter_is_array_variable(array_name) {
                if self.shell_state.env_vars.get(array_name).is_none() {
                    return "0".to_string();
                }
                self.write_diagnostic_fd2(
                    format!("{}[{}]: bad array subscript\n", self.error_prefix(), index).as_bytes(),
                );
                self.shell_state.arithmetic_nonfatal_error.set(true);
                return String::new();
            }
            if let Some(crate::shell::ShellValue::IndexedArray(entries)) =
                self.plain_array_cell(array_name)
            {
                let resolved: Option<i64> = if index >= 0 {
                    i64::try_from(index).ok()
                } else {
                    entries
                        .keys()
                        .next_back()
                        .and_then(|&max| i128::from(max).checked_add(1)?.checked_add(index))
                        .filter(|&i| i >= 0)
                        .and_then(|i| i64::try_from(i).ok())
                };
                if let Some(resolved) = resolved {
                    return entries
                        .get(&resolved)
                        .map(|element| parameter_char_length(element).to_string())
                        .unwrap_or_else(|| "0".to_string());
                }
                if index < 0 {
                    self.write_diagnostic_fd2(
                        format!("{}[{}]: bad array subscript\n", self.error_prefix(), index)
                            .as_bytes(),
                    );
                    self.shell_state.arithmetic_nonfatal_error.set(true);
                    return String::new();
                }
                return "0".to_string();
            }
            if let Some(entries) = self.shell_state.env_vars.indexed_view(array_name) {
                if let Some(resolved) = resolve_indexed_subscript_in(&entries, index) {
                    if let Some(element) = entries.get(&resolved) {
                        return parameter_char_length(element).to_string();
                    }
                } else if index < 0 {
                    self.write_diagnostic_fd2(
                        format!("{}[{}]: bad array subscript\n", self.error_prefix(), index)
                            .as_bytes(),
                    );
                    self.shell_state.arithmetic_nonfatal_error.set(true);
                    return String::new();
                }
            }
            return "0".to_string();
        }
        if let Some((array_name, index)) = parse_array_numeric_subscript(var_name)
            .filter(|(array_name, _)| !self.is_assoc_parameter_array(array_name))
        {
            return self.stored_element_length(array_name, index);
        }
        if let Some((array_name, raw_key)) = parse_array_subscript(var_name) {
            if self.is_assoc_parameter_array(array_name) {
                let key = self.assoc_subscript_key(raw_key);
                // GNU subst.c:7545-7552: for assoc arrays, if the expanded
                // key is empty, report `bad array subscript` and return empty
                // (assoc.tests:99 ${#wheat[$unset]} with $unset empty).
                // GNU reports the raw (unexpanded) subscript text in the
                // error: `[$unset]: bad array subscript`.
                if key.is_empty() {
                    self.write_diagnostic_fd2(
                        format!(
                            "{}[{}]: bad array subscript\n",
                            self.error_prefix(),
                            raw_key
                        )
                        .as_bytes(),
                    );
                    self.shell_state.arithmetic_nonfatal_error.set(true);
                    return String::new();
                }
                // rubash#2004: the typed cell settles hit and miss; the
                // storage leg below runs only when it cannot.
                if let Some(settled) = self.assoc_element_value_settled(array_name, &key) {
                    return settled
                        .map(|value| parameter_char_length(&value).to_string())
                        .unwrap_or_else(|| "0".to_string());
                }
                return self
                    .parameter_array_storage(array_name)
                    .and_then(|value| assoc_value_at(&value, &key))
                    .map(|value| parameter_char_length(&value).to_string())
                    .unwrap_or_else(|| "0".to_string());
            }
            // GNU subst.c param_expand: a subscript that is not a plain
            // integer is evaluated as an arithmetic expression
            // (array4.sub: ${#LNAME[$(( 0 ))]} -> length of LNAME[0]).
            // parse_array_integer_subscript / parse_array_numeric_subscript
            // only accept bare digit strings, so evaluate the subscript
            // here for scalar vars and indexed arrays alike.
            let index = if let Some(raw_expr) =
                crate::executor::parameter_ops::whole_word_arithmetic_substitution_body(raw_key)
            {
                // rubash#4768: expand nested parameter/command/arithmetic
                // substitutions and `$#`/`$-` inside `$((...))` before evalexp.
                let expr = self.expand_arithmetic_special_parameters(raw_expr.trim());
                let expr = self.expand_embedded_parameters(&expr);
                // `$((...))` keeps its own writes-capturing evaluation so
                // `count++` side effects survive the cloned env. Dynamic
                // variables resolve through the Executor's RNG/dynamic
                // snapshot like every other subscript evaluation path
                // (arrayfunc.c:1353 -> expr.c:1183 expr_streval,
                // rubash#299).
                let overlaid = env_vars_with_pending_subscript_writes(&self.shell_state.env_vars);
                let dynamic_values = self.arith_dynamic_context();
                // GNU arrayfunc.c:1373-1377 array_expand_index clears
                // this_command_name around evalexp (rubash#3295).
                let (result, writes) = {
                    let _arith_label = crate::executor::arithmetic::arith_eval_label_scope(None);
                    eval_conditional_arith_value_with_writes(
                        &expr,
                        &overlaid,
                        Some(&self.shell_state.random_state),
                        Some(&dynamic_values),
                        if matches!(&overlaid, std::borrow::Cow::Borrowed(_)) {
                            Some(&self.shell_state.variables)
                        } else {
                            None
                        },
                    )
                };
                if !writes.is_empty() {
                    PENDING_SUBSCRIPT_WRITES.with(|w| {
                        w.borrow_mut().extend(writes);
                    });
                }
                result
            } else {
                // GNU array_expand_index -> evalexp (arrayfunc.c:1353-1391):
                // one expand_subscript_string pass (Raw), then no-expand
                // evaluation — a surviving $name/$(...) is "operand
                // expected" and evalerror aborts the command list.
                match self.eval_indexed_subscript_deferred(SubscriptSource::Raw(raw_key)) {
                    IndexedSubscript::Index(index) => Some(index),
                    // Empty (${#a[]}) and Error both abandon the expansion;
                    // GNU reports the error / drops the word and produces
                    // empty output (bad substitution / operand expected).
                    IndexedSubscript::Empty | IndexedSubscript::Error => None,
                }
            };
            if let Some(index) = index {
                if let Some(crate::shell::ShellValue::IndexedArray(entries)) =
                    self.plain_array_cell(array_name)
                {
                    let resolved: Option<i64> = if index >= 0 {
                        i64::try_from(index).ok()
                    } else {
                        entries
                            .keys()
                            .next_back()
                            .and_then(|&max| i128::from(max).checked_add(1)?.checked_add(index))
                            .filter(|&i| i >= 0)
                            .and_then(|i| i64::try_from(i).ok())
                    };
                    return resolved
                        .and_then(|idx| entries.get(&idx))
                        .map(|element| parameter_char_length(element).to_string())
                        .unwrap_or_else(|| "0".to_string());
                }
                if let Some(value) = self.shell_state.env_vars.get(array_name) {
                    if let Some(entries) = self.shell_state.env_vars.indexed_view(array_name) {
                        if let Some(element) = resolve_indexed_subscript_in(&entries, index)
                            .and_then(|resolved| entries.get(&resolved))
                        {
                            return parameter_char_length(element).to_string();
                        }
                    }
                    // Scalar variable: ${#scalar[$(( 0 ))]} is the length
                    // of the scalar value (GNU variables.c: a scalar is a
                    // one-element array at index 0).
                    if !self.parameter_is_array_variable(array_name) && index == 0 {
                        if let Some(scalar) = self.scalar_parameter_value(array_name, value) {
                            return parameter_char_length(&scalar).to_string();
                        }
                    }
                }
            }
            return "0".to_string();
        }
        if let Some(value) = self.dynamic_parameter_value(var_name) {
            return parameter_char_length(&value).to_string();
        }
        // GNU subst.c ${#name} over a nameref: the length of the value the
        // reference resolves to. A cell naming a variable resolves through
        // it (an array contributes element 0); a cell naming an array
        // element contributes that element; an invalid cell falls back to
        // the length of the cell string itself
        // (nameref24.sub: name4 -> 'aa&bb' prints 5, name2 -> unset prints 0).
        if is_marked_var(&self.shell_state.env_vars, NAMEREF_VARS, var_name) {
            let cell = self
                .shell_state
                .env_vars
                .get(var_name)
                .cloned()
                .unwrap_or_default();
            if is_shell_name(&cell) {
                // The resolved target may itself be a dynamic variable
                // (SECONDS/RANDOM/...): the read runs its get hook, so
                // the length is the dynamic value's (rubash#1352).
                if let Some(dynamic) = self.dynamic_parameter_value(&cell) {
                    return parameter_char_length(&dynamic).to_string();
                }
                if let Some(target_value) = self.shell_state.env_vars.get(&cell) {
                    if self.parameter_is_array_variable(&cell) {
                        return self.element_zero_length(&cell);
                    }
                    return parameter_char_length(target_value).to_string();
                }
                if let Some(crate::shell::Variable {
                    value: crate::shell::ShellValue::Scalar(scalar),
                    ..
                }) = self.shell_state.variables.get(&cell)
                {
                    return parameter_char_length(scalar).to_string();
                }
                return "0".to_string();
            }
            if let Some((array_name, key)) = parse_array_subscript(&cell) {
                if self.is_assoc_parameter_array(array_name) {
                    let key = self.assoc_subscript_key(key);
                    // rubash#2004: settled cell lookup first, as in the
                    // direct length leg above.
                    if let Some(settled) = self.assoc_element_value_settled(array_name, &key) {
                        return settled
                            .map(|value| parameter_char_length(&value).to_string())
                            .unwrap_or_else(|| "0".to_string());
                    }
                    return self
                        .parameter_array_storage(array_name)
                        .and_then(|value| assoc_value_at(&value, &key))
                        .map(|value| parameter_char_length(&value).to_string())
                        .unwrap_or_else(|| "0".to_string());
                }
                if let Ok(index) = key.parse::<usize>() {
                    return self.stored_element_length(array_name, index);
                }
                return "0".to_string();
            }
            return parameter_char_length(&cell).to_string();
        }
        self.shell_state
            .env_vars
            .get(var_name)
            .map(|value| {
                // Cell type, not storage text: `${#x}` is the whole-string
                // length for a scalar `x='(a b c)'`, element 0's length for
                // a genuine array (rubash#755).
                if self.parameter_is_array_variable(var_name) {
                    self.element_zero_length(var_name)
                } else {
                    parameter_char_length(value).to_string()
                }
            })
            .unwrap_or_else(|| "0".to_string())
    }

    /// `${#name[index]}` read from the stored value of `name` itself.
    fn stored_element_length(&self, name: &str, index: usize) -> String {
        if let Some(crate::shell::ShellValue::IndexedArray(entries)) = self.plain_array_cell(name) {
            return i64::try_from(index)
                .ok()
                .and_then(|idx| entries.get(&idx))
                .map(|element| parameter_char_length(element).to_string())
                .unwrap_or_else(|| "0".to_string());
        }
        self.shell_state
            .env_vars
            .indexed_view(name)
            .and_then(|entries| {
                entries
                    .get(&index)
                    .map(|element| parameter_char_length(element).to_string())
            })
            .unwrap_or_else(|| "0".to_string())
    }

    /// `${#name}` of an array: the length of element 0, the key `0` for an
    /// associative one (subst.c array_length_reference).
    fn element_zero_length(&self, name: &str) -> String {
        if !self.is_assoc_parameter_array(name) {
            return self.stored_element_length(name, 0);
        }
        if let Some(crate::shell::ShellValue::AssociativeArray(entries)) =
            self.plain_array_cell(name)
        {
            return entries
                .get("0")
                .map(|value| parameter_char_length(value))
                .unwrap_or(0)
                .to_string();
        }
        self.shell_state
            .env_vars
            .assoc_view(name)
            .and_then(|view| view.get("0").map(|value| parameter_char_length(value)))
            .unwrap_or(0)
            .to_string()
    }

    pub(in crate::executor) fn expand_braced_substring_parameter(
        &self,
        var_name: &str,
        offset: isize,
        length: Option<isize>,
    ) -> String {
        self.expand_parameter_slice(var_name, offset, length, None)
    }

    pub(in crate::executor) fn expand_parameter_slice(
        &self,
        var_name: &str,
        offset: isize,
        length: Option<isize>,
        at_separator: Option<&str>,
    ) -> String {
        if let Some(scalar_opt) = is_shell_name(var_name)
            .then(|| self.plain_scalar_value_ref(var_name))
            .flatten()
        {
            match scalar_opt {
                Some(value)
                    if !value
                        .bytes()
                        .any(|b| matches!(b, 0x14 | 0x17 | 0x18 | 0x1a | 0x1f | 0xEE)) =>
                {
                    return parameter_substring(value, offset, length);
                }
                None => return String::new(),
                _ => {}
            }
        }
        if let Some(value) = self.indirect_substring_parameter(var_name, offset, length) {
            return value;
        }
        if matches!(var_name, "@" | "*") {
            let separator = if var_name == "*" {
                self.ifs_first_char_separator()
            } else {
                at_separator.unwrap_or(" ").to_string()
            };
            return positional_parameter_substring_with_zero(
                self.shell_state.positional_window(),
                &self.script_name_value(),
                offset,
                length,
            )
            .join(&separator);
        }
        if let Some(array_name) = var_name
            .strip_suffix("[@]")
            .or_else(|| var_name.strip_suffix("[*]"))
        {
            return self
                .array_subscript_range_values(array_name, offset, length)
                .map(|values| {
                    let values = values
                        .into_iter()
                        .map(normalize_array_expanded_value)
                        .collect::<Vec<_>>();
                    if let Some(separator) = at_separator.filter(|_| var_name.ends_with("[@]")) {
                        return values.join(separator);
                    }
                    self.join_expanded_array_values(values, var_name)
                })
                .unwrap_or_default();
        }
        if let Some(value) = self.array_element_parameter_value(var_name) {
            return parameter_substring(&value, offset, length);
        }
        // GNU param_expand fetches the parameter's value generically
        // BEFORE the substring dispatch and hands it to
        // parameter_brace_substring (subst.c:9050, call site
        // subst.c:10179) — special parameters included (`?` is
        // itos(last_command_exit_value)). Resolve them here, in the
        // callee, the same way expand_braced_length_parameter does:
        // two of the call sites used to fetch the value on this
        // function's behalf, but the plain-word dispatcher path did
        // not, so the whole family sliced empty there (rubash#3063).
        if is_special_parameter_name(var_name) || var_name.parse::<usize>().is_ok() {
            let value = self.expand_parameter_named_value(var_name);
            return parameter_substring(&value, offset, length);
        }
        if is_shell_name(var_name) {
            // GNU variables.c get_string_value returns element [0] when a
            // bare array name is expanded without a subscript, so the slice
            // must operate on element 0 rather than the raw typed array
            // storage (probe: av=(abcd efgh); ${av:1:2} -> "bc").
            return self
                .parameter_pattern_scalar_value(var_name)
                .map(|value| parameter_substring(&value, offset, length))
                .unwrap_or_default();
        }
        String::new()
    }

    fn indirect_substring_parameter(
        &self,
        var_name: &str,
        offset: isize,
        length: Option<isize>,
    ) -> Option<String> {
        let indirect_name = self
            .indirect_parameter_body(var_name)
            .filter(|body| !body.is_empty())?;
        // A bare nameref `${!r:off:len}` slices the target's NAME text
        // (GNU parameter_brace_expand_indir), not the target's value.
        if is_shell_name(indirect_name) {
            if let Some(target_name) = self.nameref_target_name(indirect_name) {
                return Some(parameter_substring(&target_name, offset, length));
            }
        }
        // rubash#4633: resolve every indirect holder (`y`, `y[@]`, `y[*]`,
        // `y[0]`, `#`, `?`, `@`, `*`, digits) through the unified
        // `indirect_holder_target_name` and delegate the slice to
        // `expand_braced_substring_parameter(&target_expr, ...)` so array
        // targets (including sparse arrays and `[*]`), positionals, and
        // scalars all share GNU's exact slicing semantics.
        let Some(target_expr) = self.indirect_holder_target_name(indirect_name) else {
            return Some(String::new());
        };
        if !Self::is_valid_indirect_target(&target_expr) {
            // `<target_expr>: invalid variable name` is diagnosed by the
            // parameter-expansion error pre-scan.
            return Some(String::new());
        }
        if target_expr == "*" {
            return Some(
                positional_parameter_substring_with_zero(
                    self.shell_state.positional_window(),
                    &self.script_name_value(),
                    offset,
                    length,
                )
                .join(" "),
            );
        }
        Some(self.expand_braced_substring_parameter(&target_expr, offset, length))
    }
}

/// GNU subst.c ${#name} length: MB_STRLEN over the value (subst.c:8308)
/// -> MBSLEN (include/shmbutil.h:48-49) -> mbstrlen
/// (lib/sh/shmbchar.c:56-79), which steps with the C library's
/// `mbrlen`.
///
/// In a multibyte locale this is one character per valid multibyte sequence,
/// one per byte of an invalid sequence (MB_INVALIDCH -> clen = 1). In a
/// single-byte locale MB_CUR_MAX is 1 and every byte is one character,
/// including a byte that only starts a multibyte sequence, so intl1.sub
/// reports 31/30 instead of 16/15 once setlocale() has fallen back to the C
/// locale.
///
/// Raw bytes >= 0x80 travel inside rubash words as U+E000 marker pairs
/// (substitution_metadata), so the value must be decoded to its byte view
/// before counting (intl.tests: a=$'\303\251' is 1, not the 4 chars of two
/// marker pairs).
pub(in crate::executor) fn parameter_char_length(value: &str) -> usize {
    // expw hotspot H5: an all-ASCII value has one character per byte in
    // every locale this resolves (byte mode, and UTF-8 via
    // multibyte_char_count), and it can carry neither marker family
    // (RAW_BYTE_MARKER_ESCAPE and LITERAL_CHAR_ESCAPE are non-ASCII). The
    // answer is therefore `len()` without the locale resolution below
    // (four environment reads per call when no locale table is synced)
    // or the byte copy.
    if value.is_ascii() {
        return value.len();
    }
    if crate::executor::parameter_ops::is_unmarked_text(value) {
        // Unmarked text is valid UTF-8 carrying its own bytes: in a
        // multibyte locale each `char` is one mbrlen step.
        return if !crate::locale::is_multi_byte() {
            value.len()
        } else {
            value.chars().count()
        };
    }
    // decode_raw_byte_markers also restores the E400 literal-char escape
    // (E400 + c -> c), so a value carrying user PUA data like
    // `$'\uE301'` (stored as E400 E301) must take the decode path too —
    // otherwise the escape introducer is miscounted as a character
    // (rubash#735: `${#x}` was 2, not 1).
    let literal_escape = crate::executor::markers::LITERAL_CHAR_ESCAPE;
    let has_sentinel =
        char::from_u32(crate::executor::substitution_metadata::RAW_BYTE_MARKER_ESCAPE)
            .is_some_and(|sentinel| value.contains(sentinel));
    let bytes = if has_sentinel || value.contains(literal_escape) {
        crate::executor::substitution_metadata::decode_raw_byte_markers(value.as_bytes())
    } else {
        value.as_bytes().to_vec()
    };

    if !crate::locale::is_multi_byte() {
        return bytes.len();
    }

    // mbstrlen (lib/sh/shmbchar.c:56) counts one character per valid
    // mbrlen sequence — including glibc's extended 5/6-byte UTF-8 forms
    // — and one per byte of an invalid sequence (utf8_mblen,
    // locale.rs).
    crate::locale::multibyte_char_count(&bytes)
}

#[cfg(test)]
mod fragment_path_tests {
    use super::*;

    #[test]
    fn live_path_restores_parent_and_frozen_values_do_not_cross_sites() {
        // GNU subst.c:9777 parameter_brace_expand resolves each occurrence
        // at its own position, even if two fragments have identical text.
        let _ctx = WordCtxGuard::new(next_word_ctx());
        assert!(sub_site_key("same").is_none());
        {
            let _outer = SubSiteGuard::new(3);
            let key = sub_site_key("same").unwrap();
            assert_eq!(key.0 .1, vec![3]);
            assert_eq!(frozen_fragment_for("same"), None);
            frozen_fragment_store(key.clone(), "before".to_owned());
            {
                let _nested = SubSiteGuard::new(usize::MAX);
                let child = sub_site_key("same").unwrap();
                assert_eq!(child.0 .1, vec![3, usize::MAX]);
                assert_eq!(frozen_fragment_for("same"), None);
            }
            assert_eq!(sub_site_key("same").unwrap(), key);
            assert_eq!(frozen_fragment_for("same").as_deref(), Some("before"));
        }
        assert!(!sub_site_active());
        let _sibling = SubSiteGuard::new(4);
        assert_eq!(frozen_fragment_for("same"), None);
    }
}
