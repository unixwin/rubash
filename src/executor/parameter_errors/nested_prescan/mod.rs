mod word_context;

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
}
