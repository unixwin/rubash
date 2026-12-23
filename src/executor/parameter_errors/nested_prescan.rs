use super::*;

impl Executor {
    /// `quote_aware` mirrors GNU word expansion (subst.c): quotes in a word
    /// delimit data, so `${` inside `'...'`, a $'...' string, a backtick
    /// body or a $(...) body is not an expansion start of THIS word
    /// (quote.tests:117 `echo \`echo '${'\```). Heredoc bodies keep the raw
    /// scan because quotes are literal there.
    /// The nested-error verdict for the operator word of one `${...}`
    /// span: GNU expands that word exactly when the operator selects it
    /// (`-`/`=` when the parameter is unset, `:-`/`:=` when unset or
    /// null, `+` when set, `:+` when set and non-null —
    /// subst.c parameter_brace_expand / parameter_brace_expand_rhs), so
    /// only then can an error inside the word fire. The `?`/`:?` message
    /// word is NOT handled here: it is expanded by
    /// parameter_brace_expand_error under its own rule, at the `:?`
    /// check above. The operator is identified by the first split whose
    /// left side is a valid parameter reference, which keeps
    /// operator-shaped text inside a message or pattern from being
    /// mistaken for the span's own operator (rubash#2343).
    pub(super) fn nested_operator_word_error(
        &self,
        inner: &str,
        raw_inner_info: Option<(&str, bool)>,
        quote_aware: bool,
    ) -> Option<(String, String, i32)> {
        for op in [":=", ":-", ":+", "=", "-", "+"] {
            let Some((var_name, word)) = split_once_outside_subscript_str(inner, op) else {
                continue;
            };
            if !is_parameter_error_name(var_name) {
                continue;
            }
            // rubash#2527: the verdict must not come from an evaluating
            // fetch — the real expansion fetches the parameter itself,
            // and GNU fetches exactly once (subst.c:9777
            // parameter_brace_expand → one array_value_internal). A
            // subscript the probe cannot settle without evaluating is
            // left to that single real fetch. rubash#2762: the probe is
            // simulation-aware, so a `:=` fragment earlier in the same
            // walk already counts for the word-selection test.
            let Some(value) = self.scan_operator_value(var_name) else {
                continue;
            };
            let word_evaluated = match op {
                ":=" | ":-" => value.as_deref().map(str::is_empty).unwrap_or(true),
                "=" | "-" => value.is_none(),
                ":+" => value.as_deref().is_some_and(|value| !value.is_empty()),
                _ => value.is_some(),
            };
            if !word_evaluated {
                return None;
            }
            // rubash#3543: propagate the enclosing scan's quote context —
            // a here-document body's operator word is runtime text whose
            // `$(` spans GNU cites raw, exactly like the outer body.
            // rubash#4029: when the enclosing word's raw text is known,
            // the nested word's raw tail names the citation instead.
            let raw_tail = raw_inner_info.and_then(|(raw_body, in_double)| {
                split_once_outside_subscript_str(raw_body, op).map(|(_, tail)| (tail, in_double))
            });
            return self.scan_nested_raw_word(word, raw_tail, quote_aware);
        }
        // rubash#2701 — `${var/pat/repl}`: GNU expands the replacement
        // word (parameter_brace_patsub -> expand_string on the repl text,
        // subst.c:9408+ skip_to_delim split) whenever the variable is SET
        // — even when the value is empty or the pattern never matches
        // (WSL 5.3.20 probe: `v=""; ${v/b/${u:?m}}` still reports
        // `u: m`). A nested `:?` inside it is fatal exactly like the
        // `-`/`+`/`=` operator words above.
        if let Some((var_name, tail)) = split_once_outside_subscript_str(inner, "/") {
            if is_parameter_error_name(var_name) {
                let tail = tail.strip_prefix('/').unwrap_or(tail);
                let tail = tail.strip_prefix(['#', '%']).unwrap_or(tail);
                if let Some((_, replacement)) = split_parameter_separator(tail) {
                    if !replacement.is_empty()
                        && self
                            .scan_operator_value(var_name)
                            .is_some_and(|value| value.is_some())
                    {
                        let raw_repl = raw_inner_info.and_then(|(raw_body, in_double)| {
                            let (_, raw_tail) = split_once_outside_subscript_str(raw_body, "/")?;
                            let raw_tail = raw_tail.strip_prefix('/').unwrap_or(raw_tail);
                            let raw_tail = raw_tail.strip_prefix(['#', '%']).unwrap_or(raw_tail);
                            let (_, raw_repl) = split_parameter_separator(raw_tail)?;
                            Some((raw_repl, in_double))
                        });
                        return self.scan_nested_raw_word(replacement, raw_repl, quote_aware);
                    }
                }
            }
        }
        None
    }

    pub(super) fn scan_nested_raw_word(
        &self,
        word: &str,
        raw_info: Option<(&str, bool)>,
        quote_aware: bool,
    ) -> Option<(String, String, i32)> {
        if let Some((raw_tail, in_double)) = raw_info {
            return self.parameter_expansion_error_in_word_context_with_raw(
                word,
                quote_aware,
                Some(ScanRawContext {
                    display_raw: raw_tail,
                    scan_raw: raw_tail,
                    outer_double_quoted: in_double,
                }),
            );
        }
        self.parameter_expansion_error_in_word_context(word, quote_aware)
    }

    /// Adjudicate a nested `${...}` inside the leading reference's
    /// subscript (rubash#2596). GNU `parameter_brace_expand`
    /// (subst.c:9777) fetches the parameter before any operator,
    /// transform, length or indirect adjudication, and the fetch
    /// expands the subscript (expand_array_subscript → expand_string,
    /// subst.c:11063 `expand_subscript_string`), which recurses into
    /// a nested `${...}` under its own name — a `:?` there is fatal
    /// for the inner parameter (`${a[${b:?e}]}` reports `b: e`).
    /// The pre-scan never descended into subscripts: it consumed the
    /// outer span whole, so the nested error was swallowed (and the
    /// real expansion's subscript walk yields empty for it). Scan the
    /// subscript text before the operator arms, so the subscript
    /// error pre-empts them exactly like the fetch does.
    pub(super) fn nested_subscript_word_error(
        &self,
        inner: &str,
        raw_inner_info: Option<(&str, bool)>,
        quote_aware: bool,
    ) -> Option<(String, String, i32)> {
        let subscript = leading_reference_subscript(inner)?;
        if !subscript.contains("${") {
            return None;
        }
        self.scan_subscript_text_for_errors(
            subscript,
            raw_inner_info.and_then(|(raw_body, _)| leading_reference_subscript(raw_body)),
            quote_aware,
        )
    }

    /// Walk subscript text for nested `${...}` errors (rubash#2596).
    /// Quote-transparent — GNU expands a nested expansion inside a
    /// subscript even in single quotes (`${a['${b:?e}']}` reports
    /// `b: e`; the quotes survive into the arithmetic evaluation,
    /// subst.c:11063 expand_subscript_string → expand_string) — but
    /// `$(...)`/backtick spans are opaque: a `:?` inside one belongs
    /// to the inner command, which reports it itself while the outer
    /// command continues. `$((...))` arithmetic units stay opaque
    /// like the top-level scan's P_ARITH rule (rubash#533).
    pub(super) fn scan_subscript_text_for_errors(
        &self,
        text: &str,
        raw_subscript: Option<&str>,
        quote_aware: bool,
    ) -> Option<(String, String, i32)> {
        let bytes = text.as_bytes();
        let mut index = 0usize;
        while index < bytes.len() {
            match bytes[index] {
                b'\\' => {
                    index += 2;
                }
                b'$' if bytes.get(index + 1) == Some(&b'\'') => {
                    // ANSI-C string: backslash escapes carry through.
                    index += 2;
                    while index < bytes.len() {
                        if bytes[index] == b'\\' {
                            index += 2;
                            continue;
                        }
                        if bytes[index] == b'\'' {
                            index += 1;
                            break;
                        }
                        index += 1;
                    }
                }
                b'$' if bytes.get(index + 1) == Some(&b'(') => {
                    // $(...) / $((...)) body: a separate expansion
                    // source with its own scan; skip it whole.
                    index += 2;
                    let mut depth = 1usize;
                    let mut single = false;
                    let mut double = false;
                    while index < bytes.len() {
                        let current = bytes[index];
                        if current == b'\\' && !single {
                            index += 2;
                            continue;
                        }
                        match current {
                            b'\'' if !double => single = !single,
                            b'"' if !single => double = !double,
                            b'(' if !single && !double => depth += 1,
                            b')' if !single && !double => {
                                depth -= 1;
                                if depth == 0 {
                                    index += 1;
                                    break;
                                }
                            }
                            _ => {}
                        }
                        index += 1;
                    }
                }
                b'`' => {
                    index += 1;
                    while index < bytes.len() {
                        if bytes[index] == b'\\' {
                            index += 2;
                            continue;
                        }
                        if bytes[index] == b'`' {
                            index += 1;
                            break;
                        }
                        index += 1;
                    }
                }
                b'$' if bytes.get(index + 1) == Some(&b'{') => {
                    let after = &text[index + 2..];
                    let Some(end) = matching_parameter_brace(after) else {
                        return Some((
                            "${".to_string() + after + "}",
                            "unexpected EOF while looking for matching `}'`".to_string(),
                            2,
                        ));
                    };
                    let span = &text[index..index + 2 + end + 1];
                    let raw_span = raw_subscript.unwrap_or(span);
                    if let Some(error) = self.parameter_expansion_error_in_word_context_with_raw(
                        span,
                        quote_aware,
                        Some(ScanRawContext {
                            display_raw: raw_span,
                            scan_raw: raw_span,
                            outer_double_quoted: false,
                        }),
                    ) {
                        return Some(error);
                    }
                    index += 2 + end + 1;
                }
                _ => {
                    index += 1;
                }
            }
        }
        None
    }

    /// rubash#2527: the set/null verdict the error pre-scan needs for an
    /// operator's left-hand side, derived WITHOUT evaluating a subscript.
    /// GNU `parameter_brace_expand` (subst.c:9777) fetches the parameter
    /// exactly once — `array_value_internal` (arrayfunc.c) evaluates the
    /// subscript inside that single fetch and prints `err_badarraysub`
    /// there — so a layered pre-scan that fetches an element reference
    /// runs the subscript (and its diagnostic) a second time when the
    /// real expansion repeats the fetch. Plain names and the `[@]`/`[*]`
    /// joins read storage without evaluating anything and keep the
    /// ordinary fetch. An element reference is answered from the same
    /// sources the fetch's own legs read — the live dynamic view, the
    /// typed assoc cell / storage mirror, `resolve_indexed_array_subscript`
    /// over the storage render, and the scalar leg's element-0 rule —
    /// whose values the fetch is invariant-bound to agree with, and only
    /// for subscript shapes whose evaluation is provably side-effect-free
    /// (a clean integer literal; expansion-free assoc key text). Any
    /// other subscript returns `None` (undecidable): the caller skips
    /// the span and the real expansion's single fetch adjudicates it.
    /// Pure (non-reporting) resolution of the target parameter name named by an
    /// indirect expansion `!body`. Returns:
    /// - `None` when `name` is not an indirect form (or is bare `!`),
    /// - `Some(None)` when `name` is indirect but the source is unset or
    ///   undecidable in scan mode,
    /// - `Some(Some(target))` for the resolved target parameter name `t`.
    ///
    /// Note: callers must check `nameref_target_name(body)` first if they want
    /// GNU's `${!nameref}` target-name form instead of indirection.
    pub(in crate::executor) fn scan_indirect_target_name(
        &self,
        name: &str,
    ) -> Option<Option<String>> {
        let body = self.indirect_parameter_body(name)?;
        if body.is_empty() {
            return None;
        }
        if matches!(body, "#" | "?" | "@" | "*") || body.parse::<usize>().is_ok() {
            return Some(self.parameter_error_value(body));
        }
        if parse_array_subscript(body).is_some() {
            return Some(self.pre_scan_operator_value(body).flatten());
        }
        Some(self.indirect_source_scalar_value(body))
    }

    /// Negative-length verdict for one operand name, resolving `!`-indirect
    /// holders first (rubash#4447 follow-up). A `!src` operand whose source is
    /// itself a nameref judges the TARGET NAME's length — GNU expands
    /// `${!r}` on `r->s` to the target name `"s"` (subst.c:7883-7955), so
    /// `${!r:0:-2}` errors against len("s")=1 while `${!p:1:-1}` on the plain
    /// holder `p=s` still slices the target's own value (`bcd`). Plain
    /// holders recurse to the resolved target; direct forms take the
    /// storage-bound legs below.
    pub(super) fn substring_negative_length_is_invalid(
        &self,
        name: &str,
        offset: isize,
        length: isize,
    ) -> bool {
        if let Some(body) = self.indirect_parameter_body(name) {
            if !body.is_empty() {
                if let Some(target_name) = self.nameref_target_name(body) {
                    return parameter_substring_has_negative_result(
                        crate::executor::expand_braced_indices::parameter_char_length(&target_name),
                        offset,
                        length,
                    );
                }
                let Some(Some(target)) = self.scan_indirect_target_name(name) else {
                    return false;
                };
                if matches!(target.as_str(), "@" | "*") {
                    // GNU parameter_brace_expand_indir: `${!p:off:-len}` with
                    // `p=@`/`p=*` takes the NULL shortcut when `$@` is empty,
                    // and errors when `$@` has elements.
                    return !self.shell_state.positional_window().is_empty();
                }
                return self.substring_negative_length_is_invalid(&target, offset, length);
            }
        }
        let array_form_base = name
            .strip_suffix("[@]")
            .or_else(|| name.strip_suffix("[*]"));
        if matches!(name, "@" | "*") {
            true
        } else if let Some(base) = array_form_base {
            if self.parameter_is_array_variable(base) {
                // VT_ARRAYVAR: error exactly when the array has elements (its
                // operator value is Some).
                self.parameter_operator_value(name).is_some()
            } else {
                // Scalar (or unset) base under [@]/[*]: VT_VARIABLE rules over
                // the base's own value.
                self.parameter_error_value(base).is_some_and(|value| {
                    parameter_substring_has_negative_result(
                        crate::executor::expand_braced_indices::parameter_char_length(&value),
                        offset,
                        length,
                    )
                })
            }
        } else {
            // rubash#2527: same single-fetch discipline as
            // nested_operator_word_error — a subscripted element name is
            // answered by the pure probe, never by an evaluating fetch the real
            // expansion would repeat. rubash#2762: the probe is
            // simulation-aware.
            self.scan_operator_value(name)
                .and_then(|value| value)
                .is_some_and(|value| {
                    parameter_substring_has_negative_result(
                        crate::executor::expand_braced_indices::parameter_char_length(&value),
                        offset,
                        length,
                    )
                })
        }
    }

    pub(in crate::executor) fn pre_scan_operator_value(
        &self,
        name: &str,
    ) -> Option<Option<String>> {
        // A `!`-indirect operand resolves t = the parameter the source's
        // value names (parameter_brace_expand_indir, subst.c:7883-7955)
        // BEFORE any operator test or substring verdict runs on it — the
        // same first step parameter_operator_value takes for the real
        // expansion (rubash#4447: the raw `!src` spelling has no env cell,
        // so the scan's null probe read every `!src` operand as unset and
        // the substring parse short-circuited to the empty (0, Some(0))
        // sentinel before the negative-length verdict ever saw the length).
        // Set-ness goes through parameter_error_value, which natively
        // answers the t kinds find_indir can land on: `@`/`*` positionals,
        // digits, specials, `arr[@]` joins, plain scalars. The bare `!`
        // parameter and the posix-mode `!?`/`!#` spellings
        // (indirect_parameter_body declines them) keep the plain fetch.
        if let Some(body) = self
            .indirect_parameter_body(name)
            .filter(|body| !body.is_empty())
        {
            return match self.indirect_holder_target_name(body) {
                Some(target) if Self::is_valid_indirect_target(&target) => {
                    Some(self.parameter_error_value(&target))
                }
                // An unresolvable or invalid target is no temp: the
                // operator adjudicates an unset parameter.
                _ => Some(None),
            };
        }
        if !name.contains('[') {
            if self.shell_state.env_vars.attr_of(name).nameref {
                return match self.nameref_resolution(name) {
                    NamerefResolution::Target(target) => self.pre_scan_operator_value(&target),
                    NamerefResolution::Circular => Some(self.circular_fallback_value(name)),
                    NamerefResolution::MaxDepth | NamerefResolution::Unresolved => Some(None),
                    NamerefResolution::NotNameref => Some(self.parameter_error_value(name)),
                };
            }
            return Some(self.parameter_error_value(name));
        }
        if name.ends_with("[@]") || name.ends_with("[*]") {
            return Some(self.parameter_operator_value(name));
        }
        let (array_name, key) = parse_array_subscript(name)?;
        // Nameref/storage resolution, mirroring the prologue of
        // array_element_parameter_value_uncached: assoc-ness is judged
        // on the storage (resolved) name.
        let pre_attrs = self.shell_state.env_vars.attr_of(array_name);
        let storage_owned: String;
        let storage_name: &str = if pre_attrs.nameref {
            match self.resolved_variable_name(array_name) {
                Some(resolved) => {
                    storage_owned = resolved;
                    &storage_owned
                }
                // The fetch itself answers None for an unresolvable
                // nameref, so the verdict is decided: unset.
                None => return Some(None),
            }
        } else {
            array_name
        };
        let assoc_marked = if pre_attrs.nameref {
            is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, storage_name)
        } else {
            pre_attrs.assoc
        };
        if assoc_marked {
            if key == "*" {
                return Some(self.parameter_operator_value(name));
            }
            // assoc_subscript_key expands the key text; only
            // expansion-free key text is provably side-effect-free.
            if key.contains('$') || key.contains('`') {
                return None;
            }
            let key = self.assoc_subscript_key(key);
            if key.is_empty() {
                // The fetch answers Some("") here (its diagnostic is
                // printed by the real fetch, once).
                return Some(Some(String::new()));
            }
            if let Some(settled) = self.assoc_element_value_settled(array_name, &key) {
                return Some(settled);
            }
            let storage = self.parameter_array_storage(array_name).unwrap_or_default();
            return Some(assoc_value_at(&storage, &key));
        }
        let index = clean_integer_literal_subscript(key)?;
        if let Some(values) = self.dynamic_stack_array_values(array_name) {
            if storage_name == "PIPESTATUS" {
                return Some(self.pipestatus_element(index));
            }
            return Some(crate::executor::dynamic_arrays::dense_view_element(
                &values, index,
            ));
        }
        let storage = self.parameter_array_storage(array_name);
        let storage_is_none = storage.is_none();
        let storage = storage.unwrap_or_default();
        if !self.parameter_is_array_variable(storage_name) {
            // The fetch's scalar leg: element 0 is the scalar itself
            // (a live dynamic value shadows the stored seed), an unset
            // base has no element 0, and any other index is unset.
            if index == 0 {
                if let Some(dynamic) = self.dynamic_parameter_value(storage_name) {
                    return Some(Some(dynamic));
                }
                if storage_is_none {
                    return Some(None);
                }
                return Some(Some(shell_safe_value(&storage)));
            }
            return Some(None);
        }
        Some(
            resolve_indexed_array_subscript(&storage, index)
                .and_then(|resolved| array_value_at(&storage, resolved)),
        )
    }

    /// The simulated-binding table's verdict for `name`, if it has one
    /// (rubash#2762). Exact-name matches win; a bare name also reads
    /// the simulated element 0 (GNU reads element 0 for a bare array
    /// name, variables.c get_string_value); an element query reads a
    /// simulated scalar base's element 0 — and only that, unless the
    /// live base is an array, whose other elements the simulation did
    /// not touch. `[@]` / `[*]` joins take no simulated verdict (the
    /// pure probe answers them from the live elements).
    pub(super) fn scan_sim_value(&self, name: &str) -> Option<ScanValue> {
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
    pub(super) fn scan_error_value(&self, name: &str) -> ScanValue {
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
    pub(super) fn scan_operator_value(&self, name: &str) -> Option<Option<String>> {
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
    pub(super) fn scan_substring_operand_value(&self, name: &str) -> Option<Option<String>> {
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
    pub(super) fn scan_sim_value_for_resolved(&self, name: &str) -> Option<ScanValue> {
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
    pub(super) fn scan_question_is_error(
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
    pub(super) fn scan_record_assignment(&self, inner: &str) {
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
    pub(super) fn scan_bad_substitution_defers_to_expansion(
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

    pub(super) fn parameter_expansion_error_in_word_context(
        &self,
        word: &str,
        quote_aware: bool,
    ) -> Option<(String, String, i32)> {
        self.parameter_expansion_error_in_word_context_with_raw(word, quote_aware, None)
    }

    pub(super) fn parameter_expansion_error_in_word_context_with_raw(
        &self,
        word: &str,
        quote_aware: bool,
        raw_ctx: Option<ScanRawContext<'_>>,
    ) -> Option<(String, String, i32)> {
        self.parameter_expansion_error_in_word_context_with_raw_and_defer(
            word,
            quote_aware,
            raw_ctx,
            false,
            true,
            true,
        )
        .0
    }

    /// Graft synthesis (rubash#4068 onto #4039): the raw-context scan
    /// core plus the defer verdict. When `defer_bad_subst` is set, a
    /// pure bad-substitution verdict is reported as `(None, true)` so
    /// the simple-command pre-scan yields and the real left-to-right
    /// expansion produces the diagnostic itself — after executing the
    /// comsubs that precede the bad fragment. Every other verdict
    /// class keeps the scan's immediate return.
    ///
    /// Graft synthesis (rubash#4001 onto #4068): `check_nounset` is
    /// the redirect-word gate — `reject_invalid_redirects` already
    /// ran the masked `nounset` check, so the redirect-word entry
    /// passes `false` and the unmasked nounset arm below is skipped
    /// while `:?`, bad substitution, and bad array subscript verdicts
    /// keep the scan's immediate return.
    ///
    /// rubash#4323: `record_arith_writes` gates the arithmetic-unit
    /// verdict in the fragment walk below. That verdict fully
    /// evaluates each `$((...))` body against a cloned evolved table
    /// (clone + evaluate + whole-table diff) purely to record the
    /// body's binds in the simulated table, where the only readers
    /// are later judgments of the SAME scan call: `${...}` fragment
    /// verdicts and — under `set -u` — the nounset arm's `$name`
    /// adjudication of later words. The simple-command pre-scan
    /// passes `false` when neither reader can occur for the command
    /// (nounset off and no `${` in any word or assignment value), so
    /// the common `$((...))`-only command skips the duplicate
    /// evaluation entirely; every other entry passes `true` and keeps
    /// the historical behavior byte for byte.
    pub(super) fn parameter_expansion_error_in_word_context_with_raw_and_defer(
        &self,
        word: &str,
        quote_aware: bool,
        raw_ctx: Option<ScanRawContext<'_>>,
        defer_bad_subst: bool,
        check_nounset: bool,
        record_arith_writes: bool,
    ) -> (Option<(String, String, i32)>, bool) {
        // perf6 admission: same necessary condition as
        // parameter_assignment_error_in_word — every arm (nounset `$ref`,
        // `${` spans, `${|`) needs an ASCII `$`; a `$`-free word cannot
        // produce a diagnostic. Heredoc bodies route here too (quotes are
        // literal data there, but the `$` requirement is unchanged).
        if !word.as_bytes().contains(&b'$') {
            return (None, false);
        }
        let word = word
            .strip_prefix(crate::executor::markers::QUOTED_WORD_PREFIX)
            .or_else(|| word.strip_prefix(STORAGE_WORD_PREFIX))
            .unwrap_or(word);
        // Preserve Rubash's nested current-shell extension; its `${| ... }`
        // marker disambiguates the legacy enclosing form from this Bash error.
        if word.contains("${|") {
            return (None, false);
        }
        // rubash#1597: a triggered `=`/`:=` on the all-elements
        // spelling errors in EVERY word position GNU expands (for-list
        // words, the case subject, [[ ]] operands reach this scan, not
        // the simple-command pre-scan). EX_BADUSAGE, like the readonly
        // assignment class.
        if let Some(name) = self.bad_array_subscript_assignment_in_word(word) {
            return (Some((name, "bad array subscript".to_string(), 2)), false);
        }
        if check_nounset && self.shell_state.env_vars.shell_option_enabled("nounset") {
            // niubash#993 §1: the nounset walk records each `:=`/`=`
            // bind it passes so a later `$name`/`${name}` fragment
            // adjudicates the evolved state. Its records are private
            // to this pass — the `${...}` walk below re-records every
            // fragment in order — so restore the incoming table before
            // that walk starts.
            let sim_snapshot = crate::executor::expand_braced_indices::scan_sim_snapshot();
            let unbound_hit = self.nounset_unbound_parameter(word);
            crate::executor::expand_braced_indices::scan_sim_restore(sim_snapshot);
            if let Some(name) = unbound_hit {
                // expr.c expr_streval raises FORCE_EOF for unbound vars
                // under set -u — fatal like `${x?}` (see command_execute).
                let (name, message) = self.nounset_unbound_diagnostic(name);
                return (
                    Some((name, message, Self::FATAL_PARAMETER_EXPANSION_STATUS)),
                    false,
                );
            }
        }
        let format_bad_sub = |ordinal: usize| -> String {
            if let Some(ctx) = raw_ctx {
                if let Some(dollar_offset) =
                    crate::executor::expand_word::nth_quoted_parameter_expansion_start(
                        ctx.scan_raw,
                        ordinal,
                        ctx.outer_double_quoted,
                    )
                {
                    // Captain graft synthesis (rubash#4029 × rubash#3543):
                    // the raw channel names WHICH word is cited (rebuilt
                    // with its quote delimiters and backslashes); the
                    // display decides how its comsub spans print — a
                    // parser word's spans canonicalize, runtime text
                    // (`!quote_aware`) stays raw.
                    let rendered =
                        crate::executor::expand_word::bad_substitution_diagnostic_word_from_raw(
                            ctx.display_raw,
                            dollar_offset,
                            ctx.outer_double_quoted,
                        );
                    return crate::executor::expand_word::bad_substitution_display(
                        &rendered,
                        !quote_aware,
                    );
                }
            }
            crate::executor::expand_word::bad_substitution_display(word, !quote_aware)
        };
        let mut rest = word;
        let mut frag_ordinal = 0usize;
        let mut scan_in_double = raw_ctx.is_some_and(|ctx| ctx.outer_double_quoted);
        loop {
            // P_ARITH units are opaque to this scan (rubash#533): GNU reads
            // a `$((...))`/`$[...]` body through parse_matched_pair (P_ARITH)
            // where a `$`-`{` is literal text, so a `${` inside belongs to
            // the arithmetic string, never to a parameter expansion of this
            // word. An unterminated unit consumes the rest of the word; the
            // arithmetic expansion family owns that diagnostic.
            if let Some(len) = Self::arithmetic_unit_prefix_span(rest) {
                // rubash#3563 rows 2-3: the nounset section above records
                // a `$((...))` body's assignments, then restores them away
                // so this walk re-records every fragment in order (the
                // `:?` ordering rule — a `:?` earlier in the list must
                // not see a later fragment's bind). The walk re-records
                // `:=` binds as it reaches them; it must re-record
                // arithmetic binds the same way, or a later word's `$k` /
                // `${h[k]}` is judged against a table that never saw the
                // bind (GNU binds as it expands, subst.c:11229). The
                // trap itself was already judged by the nounset section,
                // so only the write set is re-recorded here — against
                // the evolved state (scan_evolved_env_vars), so a unit
                // that READS an earlier unit's bind (`$(( j+=1 ))`
                // after `$(( j=2 ))`) still yields its write set
                // instead of a phantom trap skipping the re-record.
                if record_arith_writes && rest.starts_with("$((") {
                    let chars: Vec<char> = rest.chars().collect();
                    if let Some((body, _end)) =
                        arith_expansion_body_at(&chars, 1).filter(|(body, _)| {
                            !crate::executor::arithmetic::arith_expansion_char_present(body)
                        })
                    {
                        let overlaid = self.scan_evolved_env_vars();
                        let (trap, writes) =
                            crate::executor::arithmetic::arith_body_nounset_verdict(
                                &body, &overlaid,
                            );
                        if trap.is_none() {
                            for (name, value) in &writes {
                                self.scan_sim_record_arith_write(name, value, &overlaid);
                            }
                        }
                    }
                }
                scan_in_double = advance_scan_double_quote_state(&rest[..len], scan_in_double);
                rest = &rest[len..];
                continue;
            }
            let start = if quote_aware {
                next_quoted_parameter_expansion_start_in_context(rest, scan_in_double)
            } else {
                rest.find("${")
            };
            let Some(start) = start else {
                break;
            };
            let current_ordinal = frag_ordinal;
            frag_ordinal += 1;
            let after_start = &rest[start + 2..];
            // GNU subst.c:10775-10798 param_expand `case LBRACE`:
            // `${` + FUNSUB_CHAR (parser.h:85 — blank/newline/`|`)
            // routes to function_substitute (subst.c:6917) BEFORE
            // parameter_brace_expand ever runs, so the
            // valid_brace_expansion_word gate (subst.c:10053/7583)
            // and every operator arm below see command text, never a
            // parameter name — `${ cmd; }` bodies must not be judged
            // by braced_name_is_bad_substitution (rubash#3502
            // follow-up: the scan read ` case x in x) esac; ` as an
            // illegal name). Mirror the real path's admission —
            // expand_word.rs / embedded_parameters.rs run the same
            // three steps: funsub_introducer, extract_funsub_body,
            // funsub_body_is_terminated. An introducer-led span that
            // fails them is not a funsub and falls through to the
            // parameter checks unchanged.
            let mut funsub_chars = after_start.chars().peekable();
            if funsub_chars
                .peek()
                .copied()
                .and_then(crate::executor::command_substitution::funsub_introducer)
                .is_some()
            {
                if let Some((body, _)) =
                    crate::executor::command_substitution::extract_funsub_body(&mut funsub_chars)
                {
                    if crate::executor::command_substitution::funsub_body_is_terminated(&body) {
                        // The funsub extent is introducer + body + `}`;
                        // the `}` sits body.chars().count() + 1 chars
                        // into after_start (introducer at 0, body
                        // 1..=N, `}` at N+1) — the offset arithmetic
                        // current_shell_command_substitution_span
                        // (parameter_core.rs) already uses.
                        if let Some((close, _)) =
                            after_start.char_indices().nth(body.chars().count() + 1)
                        {
                            scan_in_double =
                                advance_scan_double_quote_state(&rest[..start], scan_in_double);
                            rest = &after_start[close + 1..];
                            continue;
                        }
                    }
                }
            }
            let Some(end) = matching_parameter_brace(after_start) else {
                return (
                    Some((
                        "${".to_string() + after_start + "}",
                        "unexpected EOF while looking for matching `}'".to_string(),
                        2,
                    )),
                    false,
                );
            };
            let inner = &after_start[..end];
            // GNU subst.c:10053 parameter_brace_expand -> valid_brace_expansion_word
            // (subst.c:7583): the reference must be all digits, a special
            // parameter, a valid identifier, or ONE well-formed non-empty
            // array subscript (valid_array_reference, arrayfunc.c:885). An
            // empty subscript (`${x[]}`) or a second subscript
            // (`${a[0][1]}`) is a bad substitution reported with the whole
            // WORD being expanded (subst.c:10278 report_error names the
            // expand_word_internal string — `a2:[${arr[0][0]}]`, not the
            // `${...}` span; the two coincide only when the word IS the
            // fragment, rubash#1483) — the read path used to expand
            // both silently empty (rubash#536). The check runs first
            // because GNU validates the reference before the operator
            // dispatch, and it covers the indirect/length prefixes (`${!x[]}`,
            // `${#x[]}`) whose reference obeys the same rule.
            if Self::malformed_braced_reference(inner) {
                if defer_bad_subst {
                    return (None, true);
                }
                return (
                    Some((
                        format_bad_sub(current_ordinal),
                        "bad substitution".to_string(),
                        1,
                    )),
                    false,
                );
            }
            // GNU rejects a parameter expansion nested inside another
            // parameter expansion inside an array subscript. Reject it
            // before the mutable whole-word expander can recurse indefinitely;
            // a single nested subscript such as `${A[${i}]}` remains valid.
            if inner.contains("[${${") {
                if defer_bad_subst {
                    return (None, true);
                }
                return (
                    Some((
                        format_bad_sub(current_ordinal),
                        "bad substitution".to_string(),
                        1,
                    )),
                    false,
                );
            }
            // GNU subst.c:10053 valid_brace_expansion_word: after ${, the
            // parameter name must be a valid name/special-var/subscripted
            // form. `${$(...` parses as special var $ followed by a (`
            // token, which is not a valid operator tail — bad substitution
            // (new-exp.tests `${c//${$(($#-1))}/x/}`).
            if inner.starts_with("$(") || inner.contains("${$(") {
                if defer_bad_subst {
                    return (None, true);
                }
                return (
                    Some((
                        format_bad_sub(current_ordinal),
                        "bad substitution".to_string(),
                        1,
                    )),
                    false,
                );
            }
            let raw_inner_info: Option<(&str, bool)> = raw_ctx.and_then(|ctx| {
                let (dollar_offset, in_double) =
                    crate::executor::expand_word::nth_quoted_parameter_expansion_start_and_quote_state(
                        ctx.scan_raw,
                        current_ordinal,
                        ctx.outer_double_quoted,
                    )?;
                let body = crate::executor::expand_word::raw_dollar_brace_body_slice(
                    ctx.display_raw,
                    dollar_offset,
                    in_double,
                )?;
                Some((body, in_double))
            });
            // rubash#2596: the subscript is expanded while the
            // parameter is fetched, before any operator, transform,
            // length or indirect adjudication (subst.c:9777
            // parameter_brace_expand; expand_subscript_string,
            // subst.c:11063) — a nested error inside it pre-empts
            // every arm below.
            if let Some(nested) =
                self.nested_subscript_word_error(inner, raw_inner_info, quote_aware)
            {
                return (Some(nested), false);
            }
            // GNU subst.c:8944-8951 parameter_brace_transform +
            // valid_parameter_transform (subst.c:8898): a `@xform` suffix on
            // a parameter name must be exactly one valid transform
            // character; `${x@C}`/`${x@}` are fatal bad substitutions.
            if let Some(base) = invalid_at_transform_base(inner) {
                // parameter_brace_transform (subst.c:8927) returns NULL for
                // an unset variable BEFORE validating the transform
                // character, so `${unset@C}`/`${unset@}` expand empty
                // without error; only a set variable reaches the fatal
                // valid_parameter_transform check at subst.c:8944.
                // rubash#2762: the set test is simulation-aware, so a
                // `:=` fragment earlier in the same walk already counts.
                let is_set = self.shell_state.env_vars.contains_key(base)
                    || match self.scan_error_value(base) {
                        ScanValue::Unset => false,
                        ScanValue::Set(_) | ScanValue::SetUnknown => true,
                        // Pure (pipeline-admission) mode never evaluates:
                        // an undecidable base counts as unset here, so the
                        // span is skipped and the stage scan adjudicates
                        // it for real.
                        ScanValue::Undecidable
                            if crate::executor::expand_braced_indices::scan_pure_mode() =>
                        {
                            false
                        }
                        ScanValue::Undecidable => self.parameter_error_value(base).is_some(),
                    };
                if is_set {
                    if defer_bad_subst {
                        return (None, true);
                    }
                    return (
                        Some((
                            format_bad_sub(current_ordinal),
                            "bad substitution".to_string(),
                            Self::FATAL_PARAMETER_EXPANSION_STATUS,
                        )),
                        false,
                    );
                }
            }
            // `${#X}` is the length form. X must be a valid parameter name
            // (special, shell name, numeric positional, or `arr[@]` index form).
            // Other suffixes such as `${#:}`, `${#/}`, `${#1xyz}` are bad
            // substitution in GNU Bash.
            if let Some(length_name) = inner.strip_prefix('#') {
                if !Self::is_valid_length_parameter_name(length_name) {
                    if defer_bad_subst {
                        return (None, true);
                    }
                    return (
                        Some((
                            format_bad_sub(current_ordinal),
                            "bad substitution".to_string(),
                            1,
                        )),
                        false,
                    );
                }
            }
            // Indirect expansions accept a simple parameter reference, an
            // array subscript form, or the prefix@ variable-name listing
            // form; anything else (e.g. a stray trailing '!' in ${!bad!})
            // is a bad substitution in GNU.
            if let Some(indirect) = self.indirect_parameter_body(inner) {
                if !Self::is_valid_indirect_expression(indirect) {
                    if defer_bad_subst {
                        return (None, true);
                    }
                    return (
                        Some((
                            format_bad_sub(current_ordinal),
                            "bad substitution".to_string(),
                            1,
                        )),
                        false,
                    );
                }
                // Value-dependent GNU diagnostics for the plain indirect
                // form ${!name} (subst.c parameter_brace_expand_indir): an
                // unset name reports "invalid indirect expansion" and aborts
                // the command; a set name whose value is not a valid
                // indirect target reports "invalid variable name". A set
                // name whose value is a valid identifier expands normally -
                // even when the target itself is unset (GNU probe:
                // x=validname with validname unset expands empty).
                //
                // "Unset" here means NO variable ENTRY: the nameref walk
                // find_variable_last_nameref (variables.c:2051) reports no
                // entry for an absent name and for a nameref chain that
                // stops on an empty cell (or cycles / exceeds depth) — both
                // keep the fatal (subst.c:7913 fires it exactly when the
                // walk found nothing and the body is a plain identifier).
                // A declared-unset non-nameref entry (bare `declare x` /
                // `local x`, the att_invisible port) IS found, so
                // parameter_brace_find_indir yields an unset value and the
                // whole expansion is empty — WSL 5.3.0:
                // `declare x; echo "[${!x}]"` prints `[]` and the script
                // continues (rubash#529).
                if !indirect.is_empty() && is_shell_name(indirect) {
                    let source_found = match self.nameref_resolution(indirect) {
                        NamerefResolution::Target(_) => true,
                        NamerefResolution::NotNameref => {
                            self.shell_state.env_vars.contains_key(indirect)
                                || is_marked_var(
                                    &self.shell_state.env_vars,
                                    DECLARED_UNSET_VARS,
                                    indirect,
                                )
                                || self.pipestatus_cell_exists(indirect)
                        }
                        NamerefResolution::Unresolved
                        | NamerefResolution::Circular
                        | NamerefResolution::MaxDepth => false,
                    };
                    match self.shell_state.env_vars.get(indirect) {
                        None if !source_found => {
                            return (
                                Some((
                                    indirect.to_string(),
                                    "invalid indirect expansion".to_string(),
                                    1,
                                )),
                                false,
                            );
                        }
                        None => {
                            // Declared-unset entry: the expansion is empty,
                            // never a diagnostic (rubash#529).
                        }
                        Some(_) => {
                            // GNU validates t — the scalar-form value from
                            // parameter_brace_find_indir (array element 0
                            // / assoc key "0") — not the raw storage text
                            // (rubash#1147: `${!a}` with a=(p q) validated
                            // the marker-joined storage and leaked it).
                            if let Some(t) = self.indirect_source_scalar_value(indirect) {
                                if !Self::is_valid_indirect_target(&t) {
                                    return (
                                        Some((t, "invalid variable name".to_string(), 1)),
                                        false,
                                    );
                                }
                            }
                        }
                    }
                }
                // GNU subst.c:7907-7910 parameter_brace_expand_indir: a
                // positional source skips the valid_identifier existence
                // check entirely — find_indir resolves it and an invalid
                // t (`${!0}` through $0's script name) reports
                // `<t>: invalid variable name`. An unset positional
                // yields no t and proceeds silently (`${!9}`).
                else if !indirect.is_empty() && indirect.bytes().all(|b| b.is_ascii_digit()) {
                    // GNU parameter_brace_find_indir resolves a positional
                    // source through the parameter itself:
                    // parameter_error_value reads it via get_dollar_var_value
                    // (subst.c:3707), so `${!0}`/`${!00}` read $0 and an
                    // invalid t (the script path) reports `<t>: invalid
                    // variable name` (rubash#3784).
                    if let Some(t) = self.parameter_error_value(indirect) {
                        if !Self::is_valid_indirect_target(&t) {
                            return (Some((t, "invalid variable name".to_string(), 1)), false);
                        }
                    }
                }
                // GNU subst.c:9978-10007 parameter_brace_expand:
                // `${!NAME*}` / `${!NAME@}` with a valid-name prefix is the
                // variable-name-prefix list form — handled before the indir
                // validation, so a trailing `@` or `*` is the list marker,
                // not an operator tail.
                else if indirect
                    .strip_suffix(['@', '*'])
                    .is_none_or(|prefix| prefix.is_empty() || !is_shell_name(prefix))
                {
                    // `${!name-op...}` indirect-with-operator form: GNU
                    // parameter_brace_expand_indir (subst.c:7911-7918) checks
                    // the indirect NAME before the operator tail is applied —
                    // a valid identifier that does not name a variable is an
                    // "invalid indirect expansion" error, aborting the command
                    // without evaluating the operator's rhs (nameref3.sub:29
                    // `recho "${!foo-unset}"` prints nothing).
                    //
                    // The source may also be a positional or special
                    // parameter (subst.c:7907-7910): a leading `#`/`?`/`@`
                    // `*` is a one-character head before the operator tail
                    // (`${!@:-d}`), while digits keep the alnum run
                    // (`${!1:-d}`).
                    let head_end = if matches!(indirect.chars().next(), Some('#' | '?' | '@' | '*'))
                    {
                        1
                    } else {
                        indirect
                            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                            .unwrap_or(indirect.len())
                    };
                    let (head, tail) = indirect.split_at(head_end);
                    if head_end > 0
                        && is_shell_name(head)
                        && !tail.starts_with('[')
                        && matches!(
                            tail.chars().next(),
                            Some(':' | '-' | '+' | '=' | '?' | '#' | '%' | '/' | '^' | ',' | '@')
                        )
                        && self.shell_state.env_vars.get(head).is_none()
                        && self.shell_state.variables.get(head).is_none()
                        && !self.pipestatus_cell_exists(head)
                    {
                        return (
                            Some((
                                head.to_string(),
                                "invalid indirect expansion".to_string(),
                                1,
                            )),
                            false,
                        );
                    }
                    // GNU subst.c:7924-7934 parameter_brace_expand_indir:
                    // for `${!name[sub]}` an unresolvable BASE variable is
                    // an error — array_variable_part reduces to
                    // find_variable(base), which follows namerefs, so a
                    // nameref whose target is unset reports
                    // `name[sub]: invalid indirect expansion` while a set
                    // scalar/array base expands silently even when the
                    // element itself is unset.
                    if head_end > 0 && is_shell_name(head) && tail.starts_with('[') {
                        // The subscript group may close mid-tail when an
                        // operator follows (`${!m[@]:-x}`): GNU reports
                        // the reference through the closing `]` (subst.c
                        // parameter_brace_expand_indir), so the diagnostic
                        // names `head + tail[..close]`, not the whole body
                        // (rubash#1147: unset m with `[@]:-` was silent).
                        if let Some(close) = Self::skip_indirect_array_subscript(tail) {
                            // The PURE keys form — the `[@]`/`[*]` group
                            // closes the body — never reaches
                            // parameter_brace_expand_indir at all: GNU
                            // parameter_brace_expand (subst.c:10016)
                            // dispatches it to array_keys first, which
                            // reports an absent variable's keys as the
                            // empty list, so there is no base-existence
                            // error to mirror (rubash#1566). An operator
                            // tail after the group (`${!m[@]:-x}`) is
                            // NOT the pure form and keeps the error.
                            let pure_keys_form =
                                close == tail.len() && matches!(&tail[1..close - 1], "@" | "*");
                            let base_exists = match self.nameref_resolution(head) {
                                NamerefResolution::Target(target) => {
                                    let base = target.split('[').next().unwrap_or(target.as_str());
                                    self.shell_state.env_vars.contains_key(base)
                                        || self.shell_state.variables.get(base).is_some()
                                        || self.pipestatus_cell_exists(base)
                                }
                                NamerefResolution::NotNameref => {
                                    self.shell_state.env_vars.contains_key(head)
                                        || self.shell_state.variables.get(head).is_some()
                                        || self.pipestatus_cell_exists(head)
                                }
                                // Unresolved (empty/unresolvable cell), Circular,
                                // and MaxDepth all mean find_variable returned
                                // NULL for the base.
                                _ => false,
                            };
                            if !base_exists && !pure_keys_form {
                                return (
                                    Some((
                                        format!("{}{}", head, &tail[..close]),
                                        "invalid indirect expansion".to_string(),
                                        1,
                                    )),
                                    false,
                                );
                            }
                            // The PLAIN subscripted form (the group closes
                            // the body) validates t too — here t is the
                            // ELEMENT value (subst.c:7955-7961): `${!v[0]}`
                            // with v="1bad" errors, while an unset element
                            // yields no t and proceeds silently. The
                            // trailing [@]/[*] KEYS form never validates
                            // (subst.c:7887 keys shortcut) — rubash#1147.
                            if close == tail.len() {
                                let subscript = &tail[1..close - 1];
                                if subscript != "@" && subscript != "*" {
                                    let reference = format!("{head}{}", &tail[..close]);
                                    if let Some(element) =
                                        self.array_element_parameter_value(&reference)
                                    {
                                        if !Self::is_valid_indirect_target(&element) {
                                            return (
                                                Some((
                                                    element,
                                                    "invalid variable name".to_string(),
                                                    1,
                                                )),
                                                false,
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                    // GNU subst.c:7955-7961 parameter_brace_expand_indir:
                    // with an operator tail the form is indirection
                    // through t, the head's scalar-form value, and an
                    // invalid t reports `<t>: invalid variable name`
                    // BEFORE the operator applies — for scalar sources
                    // too (`${!v:-d}` with v="" or v="1bad"), not only
                    // for the `[@]` form (rubash#1147). A source with no
                    // scalar-form value proceeds silently; a nameref head
                    // names its target's value, adjudicated by the
                    // nameref arms.
                    //
                    // A positional or special source takes the same
                    // validation (subst.c:7907-7910 "an indirect reference
                    // to a positional parameter or a special parameter is
                    // ok"): t comes from parameter_brace_find_indir —
                    // `${!1:-${1}}` with $1=-3 reports
                    // `-3: invalid variable name` (errors6.sub), `${!0-d}`
                    // reports $0's text; an unset positional yields no t
                    // and proceeds silently.
                    let head_is_name = is_shell_name(head);
                    if head_end > 0
                        && (head_is_name
                            || head.bytes().all(|b| b.is_ascii_digit())
                            || matches!(head, "#" | "?" | "@" | "*"))
                        && !tail.starts_with('[')
                        && matches!(
                            tail.chars().next(),
                            Some(':' | '-' | '+' | '=' | '?' | '#' | '%' | '/' | '^' | ',' | '@')
                        )
                        && (!head_is_name || self.nameref_target_name(head).is_none())
                    {
                        let t = if head_is_name {
                            self.indirect_source_scalar_value(head)
                        } else {
                            self.parameter_error_value(head)
                        };
                        if let Some(t) = t {
                            if !Self::is_valid_indirect_target(&t) {
                                return (Some((t, "invalid variable name".to_string(), 1)), false);
                            }
                        }
                    }
                }
                // GNU subst.c:7883-7952 parameter_brace_expand_indir on a
                // SPECIAL source: `${!*}` / `${!@}` indirect through the
                // positional parameters themselves. find_indir expands
                // the source with PF_ASSIGNRHS + no-split dollar star
                // (subst.c:7847-7861): `*` joins with IFS[0], `@` joins
                // with a space. The joined text is then judged exactly
                // like any other t (subst.c:7947): non-empty and not a
                // valid brace-expansion word reports
                // `<t>: invalid variable name`; an empty join (no
                // positionals) proceeds silently (rubash#2649).
                if indirect == "*" || indirect == "@" {
                    let t = if indirect == "*" {
                        self.positional_params_star_joined()
                    } else {
                        self.shell_state.positional_window().join(" ")
                    };
                    if !t.is_empty() && !Self::is_valid_indirect_target(&t) {
                        return (Some((t, "invalid variable name".to_string(), 1)), false);
                    }
                }
                // Same adjudication for a special source WITH an operator
                // tail (subst.c:9844-9860 + parameter_brace_find_indir
                // subst.c:7839-7881): `${!@/a/Q}` resolves t = "a b" and
                // reports `a b: invalid variable name` before the operator
                // ever runs.
                if let Some(head) = indirect
                    .chars()
                    .next()
                    .filter(|c| matches!(c, '#' | '?' | '@' | '*'))
                    .filter(|_| indirect.len() > 1)
                {
                    if let Some(t) = self.parameter_error_value(&head.to_string()) {
                        if !t.is_empty() && !Self::is_valid_indirect_target(&t) {
                            return (Some((t, "invalid variable name".to_string(), 1)), false);
                        }
                    }
                }
                if Self::is_indirect_array_operator_expression(indirect) {
                    // GNU treats `${!name[@]<op>...}` as indirection through
                    // the VALUE of `name` re-expanded as a parameter
                    // (parameter_brace_expand_indir, subst.c:7941-7945), so a
                    // value that is not a valid indirect target reports
                    // "<value>: invalid variable name" (new-exp13.sub:56
                    // ${!VAR4[@]@Q}). The plain `${!name[@]}` form has no
                    // operator tail: it is the KEYS expansion and never
                    // validates the value here.
                    let open = indirect.find('[').unwrap_or(0);
                    let base = &indirect[..open];
                    if !base.is_empty() && is_shell_name(base) {
                        // The join adjudication below is GNU's rule for
                        // the `[@]`/`[*]` subscript ONLY: AV_ALLOWALL
                        // makes t the dollar_at join of every element.
                        // A general subscript names ONE element, and t
                        // is that element's value — the same fetch the
                        // plain form validates with above
                        // (array_element_parameter_value on the full
                        // reference, subst.c:7924-7945 + 7955-7961).
                        // Judging the join for every subscript made
                        // each multi-element array an "invalid variable
                        // name" under any operator tail
                        // (`${!holders[0]@a}` with holders=(arr zz)
                        // reported t="arr zz"; rubash#2608).
                        let close = Self::skip_indirect_array_subscript(&indirect[open..])
                            .unwrap_or(indirect.len() - open);
                        let subscript = &indirect[open + 1..open + close - 1];
                        if subscript != "@" && subscript != "*" {
                            if let Some(t) =
                                self.array_element_parameter_value(&indirect[..open + close])
                            {
                                if !Self::is_valid_indirect_target(&t) {
                                    return (
                                        Some((t, "invalid variable name".to_string(), 1)),
                                        false,
                                    );
                                }
                            }
                        } else {
                            // The PIPESTATUS array object lives in
                            // shell_state, not env_vars (rubash#1566): its
                            // storage render comes from
                            // parameter_array_storage, so the t-join
                            // adjudication below sees the same element
                            // values GNU joins.
                            let pipestatus_storage;
                            let base_value = match self.shell_state.env_vars.get(base) {
                                Some(value) => Some(value),
                                None if self.pipestatus_cell_exists(base) => {
                                    pipestatus_storage = self.parameter_array_storage(base);
                                    pipestatus_storage.as_ref()
                                }
                                None => None,
                            };
                            if let Some(value) = base_value {
                                // GNU's t here is the dollar_at join of the
                                // variable's ELEMENT VALUES (array_value with
                                // AV_ALLOWALL, arrayfunc.c:1563), and validity
                                // is judged on that join — not on the raw
                                // storage text, whose in-band separators made
                                // every multi-element array "invalid" and
                                // every empty assoc "invalid" too (rubash#1147:
                                // `${!assoc[@]:-d}` errored on an empty assoc
                                // whose t is NULL and proceeds silently, and on
                                // a one-element assoc whose value IS valid).
                                // An array with no elements yields no t at all;
                                // a scalar base yields its value as the sole
                                // element.
                                let element_values = if is_marked_var(
                                    &self.shell_state.env_vars,
                                    ASSOC_VARS,
                                    base,
                                ) {
                                    self.parameter_array_storage(base).map(|storage| {
                                        assoc_hash_ordered_values(
                                            &storage,
                                            assoc_nbuckets(&self.shell_state.env_vars, base),
                                        )
                                    })
                                } else if is_array_storage(value) {
                                    Some(array_values(value))
                                } else {
                                    None
                                };
                                let t = match element_values {
                                    Some(values) if !values.is_empty() => Some(values.join(" ")),
                                    Some(_) => None,
                                    None => Some(value.clone()),
                                };
                                if let Some(t) = t {
                                    if !Self::is_valid_indirect_target(&t) {
                                        return (
                                            Some((t, "invalid variable name".to_string(), 1)),
                                            false,
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }
            // `${ command; }` is not Bash command substitution. Rubash also
            // supports the distinct `${| command; }` current-shell form, so
            // reject only the whitespace-led form as a bad substitution.
            if inner.chars().next().is_some_and(char::is_whitespace)
                && !word_contains_current_shell_command_substitution(word)
            {
                if defer_bad_subst {
                    return (None, true);
                }
                return (
                    Some((
                        format_bad_sub(current_ordinal),
                        "bad substitution".to_string(),
                        1,
                    )),
                    false,
                );
            }
            // GNU subst.c:10053 parameter_brace_expand ->
            // valid_brace_expansion_word (subst.c:7583): the extracted
            // parameter name must be all digits, a single special
            // parameter, a valid array reference, or an identifier —
            // anything else (`${-x}`, `${(M)y}`, `${1a}`) is the
            // subst.c:10276-10288 `bad substitution` default reported
            // with the whole word being expanded. The real expansion
            // applies the same gate (expand_word.rs
            // braced_name_is_bad_substitution); the scan needs it so a
            // bad substitution inside an operator word part surfaces as
            // the INNER error — GNU's expand_string longjmps out of
            // parameter_brace_expand_error (subst.c:8224-8228) before the
            // outer `name: word` report can run (rubash#3502:
            // `${v:?${-x}}` prints only `${-x}: bad substitution`,
            // never `v: `). The scan may only emit that verdict when it
            // coincides with the real expansion's — same name judgment,
            // same display word, same error class (rubash#3864); where
            // it cannot, the check defers and the real expansion reports
            // (see scan_bad_substitution_defers_to_expansion).
            if !self.scan_bad_substitution_defers_to_expansion(word, inner)
                && crate::executor::expand_word::braced_name_is_bad_substitution(inner)
            {
                if defer_bad_subst {
                    return (None, true);
                }
                return (
                    Some((
                        format_bad_sub(current_ordinal),
                        "bad substitution".to_string(),
                        1,
                    )),
                    false,
                );
            }
            if let Some((name, message, require_non_empty)) =
                parse_parameter_error_operator(inner, self.posix_mode_enabled())
            {
                // rubash#2595/#2762: the verdict comes from the scan's
                // in-order simulated walk (or the pure probe), not from
                // an evaluating fetch — a command substitution inside
                // the tested subscript must execute exactly once, in
                // the real expansion (subst.c:9777 single fetch).
                match self.scan_question_is_error(name, require_non_empty) {
                    QuestionOutcome::NoError => {}
                    QuestionOutcome::ProvisionalPending => {
                        // Pure (pipeline-admission) mode: count the
                        // span as pending without evaluating anything
                        // — not even its message word.
                        let message = if require_non_empty {
                            "parameter null or not set".to_string()
                        } else {
                            "parameter not set".to_string()
                        };
                        return (
                            Some((
                                parameter_error_display_name(name, quote_aware),
                                message,
                                Self::FATAL_PARAMETER_EXPANSION_STATUS,
                            )),
                            false,
                        );
                    }
                    QuestionOutcome::Error => {
                        // GNU subst.c:8216-8230 parameter_brace_expand_error
                        // expands the message word (expand_string) before it
                        // reports; a `:?` failure inside that word is itself
                        // fatal, pre-empts the outer report, and names the
                        // INNER variable (rubash#2343: `${a:?${b:?inner}}`
                        // reports `b: inner`, never `a: inner`).
                        if !message.is_empty() {
                            let op = if require_non_empty { ":?" } else { "?" };
                            let raw_msg_info = raw_inner_info.and_then(|(raw_body, in_double)| {
                                split_once_outside_subscript_str(raw_body, op)
                                    .map(|(_, raw_msg)| (raw_msg, in_double))
                            });
                            if let Some(nested) =
                                self.scan_nested_raw_word(message, raw_msg_info, quote_aware)
                            {
                                return (Some(nested), false);
                            }
                        }
                        let message = if message.is_empty() {
                            if require_non_empty {
                                "parameter null or not set".to_string()
                            } else {
                                "parameter not set".to_string()
                            }
                        } else {
                            // rubash#3260: the `:?` message is display text,
                            // not a value — GNU subst.c:8216
                            // parameter_brace_expand_error expands the word
                            // (expand_string, quote removal included) and
                            // reports the plain text. `expand_parameter_word`
                            // keeps quoted whitespace behind the IFS_GLUE
                            // carrier for field splitting, so the message
                            // must go through the sanctioned visible-text
                            // decoder before it is reported, or the carrier
                            // leaks into the diagnostic (`e\x1c f`).
                            crate::locale::decode_to_visible_text(
                                &self.expand_parameter_word(message),
                            )
                        };
                        // GNU subst.c:8221 parameter_brace_expand_error →
                        // expand_wdesc_fatal (FORCE_EOF): `${x?}`/`${x:?}` abort
                        // the whole noninteractive script; subshell, pipeline,
                        // and command-substitution boundaries contain it.
                        return (
                            Some((
                                parameter_error_display_name(name, quote_aware),
                                message,
                                Self::FATAL_PARAMETER_EXPANSION_STATUS,
                            )),
                            false,
                        );
                    }
                }
            }
            // GNU subst.c parameter_brace_expand: the word of a `-`/`+`/`=`
            // family operator is expanded (parameter_brace_expand_rhs)
            // exactly when the operator selects it, and a failure inside
            // that word — a nested `${inner:?msg}` above all — is fatal
            // and reported for the inner parameter (rubash#2343:
            // `${a:-${b:?inner}}` with a unset reports `b: inner` and
            // aborts; it never yields the message text as a value).
            if let Some(nested) =
                self.nested_operator_word_error(inner, raw_inner_info, quote_aware)
            {
                return (Some(nested), false);
            }
            // rubash#3225: the scan parse must not probe through the
            // reporting element fetch (parse_parameter_substring's NULL
            // probe printed `bad array subscript` twice here before the
            // real expansion printed it once) — the scan twin derives
            // NULL-ness from the non-evaluating pre-scan probe, exactly
            // like the verdict arm below already does.
            if let Some((name, offset, Some(length))) =
                self.parse_parameter_substring_for_scan(inner)
            {
                // GNU parameter_brace_find_indir (subst.c:7839-7881): a
                // `!src` operand resolves t = the parameter the source's
                // value names, and verify_substring_values runs on THAT
                // parameter's value and type — not on the raw `!src`
                // spelling (rubash#4447: the scan's fetch of `!src` itself
                // is always unset, so a negative length silently clamped
                // in the expansion; `${!y:1:-6}` with y=x must error
                // exactly like `${x:1:-6}`). An unresolvable or invalid
                // target (`a b c: invalid variable name` is that arm's own
                // diagnostic) never reaches the substring verdict.
                let verdict_name = match self.indirect_parameter_body(name) {
                    Some(body) if !body.is_empty() => self
                        .indirect_holder_target_name(body)
                        .filter(|target| Self::is_valid_indirect_target(target)),
                    _ => Some(name.to_string()),
                };
                // The parse's offset bounds check ran on the RAW name, so a
                // `!src` operand reaches the verdict with its offset
                // unnormalized. The offset precondition therefore rides
                // ONLY on the unconditional-error legs below, where the
                // bound comes from storage (positional/array element
                // counts, no evaluating fetch): an out-of-range offset
                // returns -1 BEFORE the length is examined (subst.c:8459;
                // `${!y: -9:-1}` on y="arr[@]" is empty, not an error).
                // Direct forms were already normalized to the
                // (0, Some(0)) sentinel by the parse, and the scalar legs
                // need no gate at all — parameter_substring_start's None
                // answer already keeps has_negative_result false out of
                // range. No fetch happens outside `length < 0`: a probe
                // that evaluates (and reports) for every parsed substring
                // would multiply the real expansion's single diagnostic
                // (rubash#3225).
                if let Some(verdict_name) = verdict_name {
                    if length < 0 {
                        // GNU subst.c:8395 verify_substring_values, reached from
                        // parameter_brace_substring (subst.c:9050) only when the
                        // parameter's value is non-NULL: a negative length is an
                        // unconditional error for VT_POSPARMS (@/*) and for
                        // VT_ARRAYVAR. The [@]/[*] spelling alone does NOT make
                        // the operand an array — get_var_and_type resolves a
                        // scalar base to VT_VARIABLE, so the length is adjusted
                        // by the string length and errors only when the adjusted
                        // end still precedes the start (rubash#1600). An unset
                        // base (either spelling) and an array with no elements
                        // take parameter_brace_substring's early NULL return and
                        // never error.
                        let is_invalid = if self.indirect_parameter_body(name).is_some() {
                            // rubash#4447 follow-up: a `!src` operand is
                            // adjudicated through the indirect scan — the
                            // source's nameref arm judges the TARGET NAME's
                            // length (GNU `${!r:0:-2}` on r->s errors against
                            // len("s")=1 because `${!r}` expands to the name
                            // `s`, subst.c:7883-7955), while plain holders
                            // recurse to the target's own value/type rules.
                            self.substring_negative_length_is_invalid(name, offset, length)
                        } else {
                            let array_form_base = verdict_name
                                .strip_suffix("[@]")
                                .or_else(|| verdict_name.strip_suffix("[*]"));
                            if matches!(verdict_name.as_str(), "@" | "*") {
                                !self.substring_offset_out_of_range(&verdict_name, offset)
                            } else if let Some(base) = array_form_base {
                                // GNU find_variable follows namerefs
                                // (rubash#4447): `declare -n r=x` judges the
                                // RESOLVED base's value/type, never the cell
                                // text — the cell text made `${r[@]:1:-1}`
                                // false-error against a scalar target.
                                let resolved_base = match self.nameref_resolution(base) {
                                    NamerefResolution::Target(target) => Some(target),
                                    NamerefResolution::NotNameref => Some(base.to_string()),
                                    // An unresolvable chain reads NULL:
                                    // parameter_brace_substring's early NULL
                                    // return never reaches the verdict.
                                    NamerefResolution::Unresolved
                                    | NamerefResolution::Circular
                                    | NamerefResolution::MaxDepth => None,
                                };
                                match resolved_base {
                                    None => false,
                                    Some(resolved_base) => {
                                        let resolved_name = format!(
                                            "{resolved_base}{}",
                                            &verdict_name[base.len()..]
                                        );
                                        if self.parameter_is_array_variable(&resolved_base) {
                                            // VT_ARRAYVAR: the offset must first
                                            // resolve in range (storage-count
                                            // bound, no evaluating fetch), then
                                            // the error fires exactly when the
                                            // array has elements (its operator
                                            // value is Some).
                                            !self.substring_offset_out_of_range(
                                                &resolved_name,
                                                offset,
                                            ) && self
                                                .parameter_operator_value(&resolved_name)
                                                .is_some()
                                        } else {
                                            // Scalar (or unset) base under [@]/[*]:
                                            // VT_VARIABLE rules over the base's own value.
                                            self.scan_substring_operand_value(&resolved_base)
                                                .and_then(|value| value)
                                                .is_some_and(|value| {
                                                    parameter_substring_has_negative_result(
                                                        value.chars().count(),
                                                        offset,
                                                        length,
                                                    )
                                                })
                                        }
                                    }
                                }
                            } else {
                                // rubash#2527: same single-fetch discipline as
                                // nested_operator_word_error — a subscripted
                                // element name is answered by the pure probe,
                                // never by an evaluating fetch the real
                                // expansion would repeat. rubash#2762: the
                                // probe is simulation-aware. rubash#4447: a
                                // nameref operand resolves through
                                // find_variable, so the verdict sees the
                                // target's value length, not the cell text.
                                self.scan_substring_operand_value(&verdict_name)
                                    .and_then(|value| value)
                                    .is_some_and(|value| {
                                        parameter_substring_has_negative_result(
                                            crate::executor::expand_braced_indices::parameter_char_length(
                                                &value,
                                            ),
                                            offset,
                                            length,
                                        )
                                    })
                            }
                        };
                        if is_invalid {
                            // GNU subst.c:8487/8502 reports the RAW length
                            // slice (text after the separator colon, verbatim)
                            // in this diagnostic, not the evaluated number:
                            // `${arr[@]: 1: -1}` reads ` -1: substring
                            // expression < 0` with the leading blank kept
                            // (rubash#2713). The evaluated value remains the
                            // fallback for any shape the raw split cannot see.
                            let display = Self::parameter_substring_raw_length_text(inner)
                                .map(str::to_string)
                                .unwrap_or_else(|| length.to_string());
                            return (
                                Some((display, "substring expression < 0".to_string(), 1)),
                                false,
                            );
                        }
                    }
                }
            }
            // rubash#2762: record a `:=` / `=` bind this fragment
            // applied, after its own arms (a nested `:?` inside the
            // operator word still sees the pre-bind value) — later
            // fragments of the same walk are adjudicated against the
            // evolved state.
            self.scan_record_assignment(inner);
            scan_in_double = advance_scan_double_quote_state(&rest[..start], scan_in_double);
            rest = &after_start[end + 1..];
        }
        (None, false)
    }
}
