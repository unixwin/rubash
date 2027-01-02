use super::*;

impl Executor {
    /// The simulated-binding table's verdict for `name`, if it has one
    /// (rubash#2762). Exact-name matches win; a bare name also reads
    /// the simulated element 0 (GNU reads element 0 for a bare array
    /// name, variables.c get_string_value); an element query reads a
    /// simulated scalar base's element 0 — and only that, unless the
    /// live base is an array, whose other elements the simulation did
    /// not touch. `[@]` / `[*]` joins take no simulated verdict (the
    /// pure probe answers them from the live elements).
    pub(in crate::executor::parameter_errors) fn scan_sim_value(
        &self,
        name: &str,
    ) -> Option<ScanValue> {
        use crate::executor::expand_braced_indices::ScanSimValue;
        let to_value = |sim: ScanSimValue| match sim {
            ScanSimValue::Exact(value) => ScanValue::Set(value),
            ScanSimValue::SetUnknown => ScanValue::SetUnknown,
        };
        if let Some(sim) = crate::executor::expand_braced_indices::scan_sim_lookup(name) {
            return Some(to_value(sim));
        }
        if name.ends_with("[@]") || name.ends_with("[*]") {
            return None;
        }
        if let Some((base, key)) = parse_array_subscript(name) {
            if let Some(sim) = crate::executor::expand_braced_indices::scan_sim_lookup(base) {
                return match clean_integer_literal_subscript(key) {
                    Some(0) => Some(to_value(sim)),
                    Some(_) => {
                        if self.parameter_is_array_variable(base)
                            || is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, base)
                        {
                            None
                        } else {
                            Some(ScanValue::Unset)
                        }
                    }
                    None => None,
                };
            }
            return None;
        }
        if is_shell_name(name) {
            let element0 = format!("{name}[0]");
            if let Some(sim) = crate::executor::expand_braced_indices::scan_sim_lookup(&element0) {
                return Some(to_value(sim));
            }
        }
        None
    }

    /// The scan's set/null verdict for `name`: simulated bindings
    /// first (an earlier `:=` / `=` fragment of the same walk), then
    /// the #2527 pure probe. Never evaluates a subscript.
    pub(in crate::executor::parameter_errors) fn scan_error_value(&self, name: &str) -> ScanValue {
        if let Some(value) = self.scan_sim_value(name) {
            return value;
        }
        match self.pre_scan_operator_value(name) {
            Some(value) => match value {
                Some(value) => ScanValue::Set(value),
                None => ScanValue::Unset,
            },
            None => ScanValue::Undecidable,
        }
    }

    /// The `Option<Option<String>>` shape the operator-word and
    /// substring arms need: `None` means undecidable (skip the span,
    /// as the pure probe does today).
    pub(in crate::executor::parameter_errors) fn scan_operator_value(
        &self,
        name: &str,
    ) -> Option<Option<String>> {
        match self.scan_error_value(name) {
            ScanValue::Unset => Some(None),
            ScanValue::Set(value) => Some(Some(value)),
            ScanValue::SetUnknown | ScanValue::Undecidable => None,
        }
    }

    /// The substring negative-length verdict's operand value, with GNU
    /// find_variable's nameref resolution (rubash#4447): a nameref operand
    /// reads its RESOLVED target's value — `declare -n r=x` must see x's
    /// length, not the cell text "x" (the cell text made `${r:1:-1}`
    /// false-error on any offset >= 1 and `${r:1:-6}` false-pass on a
    /// 7-character target name). An unresolvable chain reads NULL
    /// (parameter_brace_substring's early NULL return never reaches
    /// verify_substring_values), and everything else defers to
    /// [`Executor::scan_operator_value`] (simulation + #2527 pure probe).
    pub(in crate::executor::parameter_errors) fn scan_substring_operand_value(
        &self,
        name: &str,
    ) -> Option<Option<String>> {
        match self.nameref_resolution(name) {
            NamerefResolution::NotNameref => self.scan_operator_value(name),
            NamerefResolution::Target(target) => self.scan_operator_value(&target),
            NamerefResolution::Unresolved
            | NamerefResolution::Circular
            | NamerefResolution::MaxDepth => Some(None),
        }
    }

    /// The simulation's verdict for `name` by its RESOLVED element
    /// name, after an evaluating fetch populated the subscript carry.
    /// `None` when the fetch resolved nothing the simulation knows.
    pub(in crate::executor::parameter_errors) fn scan_sim_value_for_resolved(
        &self,
        name: &str,
    ) -> Option<ScanValue> {
        let (base, key) = parse_array_subscript(name)?;
        let expanded = crate::executor::expand_braced_indices::scan_carry_peek(key)?;
        let resolved = format!("{base}[{expanded}]");
        self.scan_sim_value(&resolved)
    }

    /// Adjudicate one `:?` / `?` span (rubash#2595 / #2762). The
    /// verdict comes from the simulated walk or the pure probe
    /// wherever possible, so a command substitution inside the tested
    /// subscript is not executed by the scan; only an undecidable span
    /// falls through to the evaluating fetch — whose resolution the
    /// real expansion reuses through the subscript carry, so the
    /// substitution still executes exactly once (subst.c:9777 single
    /// fetch). In pure (pipeline-admission) mode no span is ever
    /// evaluated: an undecidable span is provisional.
    pub(in crate::executor::parameter_errors) fn scan_question_is_error(
        &self,
        name: &str,
        require_non_empty: bool,
    ) -> QuestionOutcome {
        // GNU subst.c:10060-10076: a `!`-indirect source is resolved FIRST —
        // parameter_brace_expand_indir -> parameter_brace_find_indir
        // (subst.c:7839-7881) turns `!src` into the VALUE of src (t), and
        // parameter_brace_expand_word(t) (subst.c:7907) then produces the
        // value the operator tests. The `?`/`:?` verdict therefore keys on
        // the resolved target, not on the raw `!src` name: with
        // `u=x; x=hello`, `${!u?v}` is set and expands to `hello`, while an
        // unset x leaves temp NULL and the SAME report still names the
        // original expression (`!u: v`, subst.c:10412
        // parameter_brace_expand_error). `indirect_parameter_operator_value`
        // is that two-step resolution (it already answers the `-`/`+`/`=`
        // family); an unresolvable source yields no temp, i.e. unset.
        if let Some(body) = self.indirect_parameter_body(name) {
            if !body.is_empty() {
                return match self.indirect_parameter_operator_value(name) {
                    Some(Some(value)) => {
                        if require_non_empty && value.is_empty() {
                            QuestionOutcome::Error
                        } else {
                            QuestionOutcome::NoError
                        }
                    }
                    Some(None) | None => QuestionOutcome::Error,
                };
            }
        }
        // A negative-literal subscript can carry the fetch's own `bad
        // array subscript` diagnostic (GNU arrayfunc.c:1582-1583
        // INDEX_ERROR), which the pure probe cannot reproduce — let the
        // evaluating fetch adjudicate (it executes nothing: the
        // subscript is a literal). Pure mode stays evaluation-free.
        let negative_literal = parse_array_subscript(name).is_some_and(|(_, key)| {
            clean_integer_literal_subscript(key).is_some_and(|index| index < 0)
        });
        if negative_literal && crate::executor::expand_braced_indices::scan_pure_mode() {
            return QuestionOutcome::ProvisionalPending;
        }
        if !negative_literal {
            match self.scan_error_value(name) {
                ScanValue::Unset => return QuestionOutcome::Error,
                ScanValue::Set(value) => {
                    return if require_non_empty && value.is_empty() {
                        QuestionOutcome::Error
                    } else {
                        QuestionOutcome::NoError
                    };
                }
                ScanValue::SetUnknown => {
                    // Set-ness is known; only the colon form needs the
                    // value. A bare `?` is decided; `:?` falls through
                    // to the fetch, whose pre-command value is the
                    // fallback today's scan used.
                    if !require_non_empty {
                        return QuestionOutcome::NoError;
                    }
                }
                ScanValue::Undecidable => {}
            }
        }
        if crate::executor::expand_braced_indices::scan_pure_mode() {
            return QuestionOutcome::ProvisionalPending;
        }
        // rubash#3541: GNU's evalerror (arrayfunc.c:1356 array_expand_index
        // -> evalexp -> expr.c error jump) abandons parameter_brace_expand
        // BEFORE subst.c:8216 parameter_brace_expand_error can run, so an
        // arithmetic failure inside the tested subscript is the whole
        // verdict — the `:?` report must not follow it. The fetch below
        // raises the fatal-expansion flags on that path; honor them and
        // defer instead of layering the `:?` report on top.
        let pre_fetch_arith_error = self.shell_state.arithmetic_expansion_error.get()
            || self.shell_state.arithmetic_fatal_error.get();
        let fetched = self.parameter_error_value(name);
        if !pre_fetch_arith_error
            && (self.shell_state.arithmetic_expansion_error.get()
                || self.shell_state.arithmetic_fatal_error.get())
        {
            return QuestionOutcome::NoError;
        }
        // The fetch resolved the subscript (carry map): re-check the
        // simulation by the RESOLVED name — an earlier `:=` may have
        // bound exactly this element, and the fetched (pre-command)
        // value would then be stale.
        if let Some(sim) = self.scan_sim_value_for_resolved(name) {
            return match sim {
                ScanValue::Unset => QuestionOutcome::Error,
                ScanValue::Set(value) => {
                    if require_non_empty && value.is_empty() {
                        QuestionOutcome::Error
                    } else {
                        QuestionOutcome::NoError
                    }
                }
                ScanValue::SetUnknown => {
                    if !require_non_empty {
                        QuestionOutcome::NoError
                    } else if fetched.as_deref().map(str::is_empty).unwrap_or(true) {
                        QuestionOutcome::Error
                    } else {
                        QuestionOutcome::NoError
                    }
                }
                // Unreachable: the simulation never reports Undecidable.
                ScanValue::Undecidable => QuestionOutcome::NoError,
            };
        }
        let is_error = if require_non_empty {
            fetched.as_deref().map(str::is_empty).unwrap_or(true)
        } else {
            fetched.is_none()
        };
        if is_error {
            QuestionOutcome::Error
        } else {
            QuestionOutcome::NoError
        }
    }

    /// Record a `:=` / `=` bind the walk just passed (rubash#2762),
    /// so later fragments are adjudicated against the evolved state
    /// (subst.c:13219 left-to-right walk; subst.c:7966 binds as it
    /// goes). The bind is recorded only when the trigger condition is
    /// decidable without evaluating (pure probe / simulation) and the
    /// target can bind (not positional, readonly, or noassign — the
    /// same predicates as the assignment-error scan); a non-literal
    /// operator word records set-ness only, never its unevaluated
    /// text. Recorded AFTER the span's own arms, so a nested `:?`
    /// inside the operator word still sees the pre-bind value — GNU
    /// expands the right-hand side before binding it.
    pub(in crate::executor::parameter_errors) fn scan_record_assignment(&self, inner: &str) {
        let Some((name, require_non_empty)) = parse_parameter_assignment_operator(inner) else {
            return;
        };
        if name.parse::<usize>().is_ok_and(|index| index > 0) {
            return;
        }
        // A negative-literal element target may fail to resolve at bind
        // time (GNU arrayfunc.c:1582-1583 INDEX_ERROR on an empty array),
        // so a simulated bind for it would be a promise the real bind
        // may not keep — leave the later `:?` to the fetch, which
        // reports the failure itself.
        if parse_array_subscript(name).is_some_and(|(_, key)| {
            clean_integer_literal_subscript(key).is_some_and(|index| index < 0)
        }) {
            return;
        }
        let target = parse_array_subscript(name)
            .map(|(array_name, _)| array_name.to_string())
            .unwrap_or_else(|| {
                self.nameref_target_name(name)
                    .unwrap_or_else(|| name.to_string())
            });
        if is_marked_var(&self.shell_state.env_vars, READONLY_VARS, &target)
            || is_live_noassign_bash_array(&self.shell_state.env_vars, &target)
        {
            return;
        }
        // The trigger condition, judged without evaluating: the bind
        // happens when the parameter is unset (`=` and `:=`) or null
        // (`:=` only). Undecidable means the condition needs the
        // subscript evaluated — do not record; later fragments keep
        // today's pre-command verdict for this name.
        let triggered = match self.scan_error_value(name) {
            ScanValue::Unset => true,
            ScanValue::Set(value) => require_non_empty && value.is_empty(),
            ScanValue::SetUnknown | ScanValue::Undecidable => return,
        };
        if !triggered {
            return;
        }
        let word = inner
            .split_once(":=")
            .and_then(|(n, w)| (n == name).then_some(w))
            .or_else(|| {
                inner
                    .split_once('=')
                    .and_then(|(n, w)| (n == name).then_some(w))
            });
        let Some(word) = word else {
            return;
        };
        use crate::executor::expand_braced_indices::ScanSimValue;
        let value = if word.contains('$') || word.contains('`') {
            ScanSimValue::SetUnknown
        } else {
            ScanSimValue::Exact(self.expand_parameter_word(word))
        };
        crate::executor::expand_braced_indices::scan_sim_record(name.to_string(), value);
    }

    /// Whether the #3855 bad-substitution gate must defer to the real
    /// expansion for this span instead of emitting the scan's verdict
    /// (rubash#3864). GNU's `bad substitution` default
    /// (subst.c:10276-10288) reports the WORD BEING EXPANDED with the
    /// error class of the context; the scan's whole-word display and
    /// status 1 coincide with that only when none of these hold:
    ///
    /// - the scanned word is (or contains) a compound assignment
    ///   value: GNU expands elements individually (arrayfunc.c:557
    ///   `expand_compound_array_assignment`) and the diagnostic names
    ///   the element word (`\[0\]=${-x}`), which the scan's whole-word
    ///   display cannot name (issue3500);
    /// - the span's name head is a `$'...'` literal the real expansion
    ///   decodes: subst.c:7583 `valid_brace_expansion_word` judges the
    ///   extracted NAME, and the real expansion decodes `$'x1'` to
    ///   `x1` in a quoted context — the gate on the raw literal
    ///   misjudges it (issue2650);
    /// - the verdict is POSIX-fatal: subst.c:10285-10286 makes a bad
    ///   substitution FORCE_EOF when POSIX + non-interactive + compat
    ///   > 43, which the scan's status 1 cannot express (audit
    ///   > B4-F08). The predicate mirrors the fatal arm in
    ///   > command_execute.rs.
    ///
    /// Every deferral restores the pre-#3855 behavior for that slice:
    /// the scan returns nothing here and the real expansion reports
    /// (or stays silent for an unevaluated word), exactly as it did
    /// when the census was green.
    pub(in crate::executor::parameter_errors) fn scan_bad_substitution_defers_to_expansion(
        &self,
        word: &str,
        inner: &str,
    ) -> bool {
        // Compound assignment value: the parser's compound marker at
        // the value start, an unmarked parenthesised value, or a
        // `name=<marker>(...)` declare operand (the marker sits after
        // the `=` there). Prefix checks only — no textual `.contains`
        // on the marker, per the #2885 E7 blind-consumer lint.
        if word.starts_with(crate::executor::markers::COMPOUND_ASSIGNMENT_MARKER)
            || word.starts_with('(')
            || word.split_once('=').is_some_and(|(_, rhs)| {
                rhs.starts_with(crate::executor::markers::COMPOUND_ASSIGNMENT_MARKER)
                    || rhs.starts_with('(')
            })
        {
            return true;
        }
        // A `$'name'` head the real expansion decodes to a valid name.
        let head = crate::executor::expand_word::brace_name_head(inner.as_bytes());
        if head.starts_with(b"$'")
            && std::str::from_utf8(head).is_ok_and(|head_str| {
                crate::executor::expand_word::resolve_dollar_quoted_parameter_name(head_str)
                    .is_some()
            })
        {
            return true;
        }
        // POSIX-fatal class the scan cannot express.
        self.posix_mode_enabled()
            && !self.invocation_interactive()
            && crate::builtins::shopt::compatibility_level(&self.shell_state.env_vars) > 43
    }
}
