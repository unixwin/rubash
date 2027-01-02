mod word_context;

use super::*;

mod scan_state;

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
}
