use super::super::*;
use crate::executor::markers::STORAGE_WORD_PREFIX;

impl Executor {
    /// nocasematch shopt state for pattern substitution (GNU subst.c applies
    /// FNMATCH_IGNCASE in match_upattern when nocasematch is set).
    pub(in crate::executor) fn nocasematch_enabled(&self) -> bool {
        crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "nocasematch")
    }

    /// extglob shopt state for pattern removal (GNU subst.c match_upattern
    /// passes FNM_EXTMATCH when the extglob option is on).
    pub(in crate::executor) fn extglob_enabled(&self) -> bool {
        crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "extglob")
    }

    pub(in crate::executor) fn parameter_pattern_scalar_value_cow<'a>(
        &'a self,
        name: &'a str,
    ) -> Option<std::borrow::Cow<'a, str>> {
        if is_special_parameter_name(name) {
            return Some(std::borrow::Cow::Owned(super::dequote_storage_marks(
                &self.expand_parameter_named_value(name),
            )));
        }

        if let Some(value) = self.dynamic_parameter_value(name) {
            return Some(std::borrow::Cow::Owned(super::dequote_storage_marks(
                &value,
            )));
        }

        let resolved: std::borrow::Cow<'a, str> =
            if !is_marked_var(&self.shell_state.env_vars, NAMEREF_VARS, name) {
                std::borrow::Cow::Borrowed(name)
            } else {
                std::borrow::Cow::Owned(self.resolved_variable_name(name)?)
            };
        // GNU subst.c: a nameref cell that is an array reference names the
        // element, not a variable literally called "arr[i]" — resolve it
        // through the array element path (nameref9.sub ${f/x/X} with
        // f -> arr[1]).
        if resolved.as_bytes().contains(&b'[') && parse_array_subscript(&resolved).is_some() {
            return self
                .array_element_parameter_value(&resolved)
                .map(|value| std::borrow::Cow::Owned(super::dequote_storage_marks(&value)));
        }
        let value = self.shell_state.env_vars.get(resolved.as_ref())?;
        // GNU subst.c resolves a bare array name to one element, not the whole
        // array (get_var_and_type -> VT_ARRAYVAR): associative arrays read key
        // "0" (assoc_cell), indexed arrays read element [0] (array_cell). Expanding
        // the raw storage marker here leaks ([FOO]=BAR) where GNU prints the
        // element value or empty when key "0" is absent.
        // A missing element is NOT an empty element: GNU get_string_value
        // yields no value for an array whose [0] (assoc: key "0") does not
        // exist, so the expansion behaves like an unset parameter —
        // `${a@Q}` with a=() produces zero words, while a=("") produces
        // the quoted empty string `''` (rubash#1112). Returning None here
        // preserves that distinction; every caller maps None to "" for
        // the value-only operations (pattern removal, case mods), where
        // absent and empty are indistinguishable in GNU too.
        if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &resolved) {
            return assoc_value_at(value, "0")
                .map(|value| std::borrow::Cow::Owned(super::dequote_storage_marks(&value)));
        }

        if is_marked_var(&self.shell_state.env_vars, ARRAY_VARS, &resolved) {
            return array_value_at(value, 0)
                .or_else(|| assoc_value_at(value, "0"))
                .map(|value| std::borrow::Cow::Owned(super::dequote_storage_marks(&value)));
        }

        Some(super::dequote_storage_marks_cow(value))
    }

    pub(in crate::executor) fn parameter_pattern_scalar_value(&self, name: &str) -> Option<String> {
        self.parameter_pattern_scalar_value_cow(name)
            .map(std::borrow::Cow::into_owned)
    }

    pub(in crate::executor) fn expand_parameter_pattern_word(&self, pattern: &str) -> String {
        // rubash#281 (rubash#117 whitelist): a pattern whose every byte is
        // printable ASCII and outside `'"${}\`` carries no quote, expansion,
        // escape or sentinel syntax — every step below (the unclosed-quote
        // gate, quote masking, `${}` slotting, anchor marking, quote
        // decoding, the embedded-parameter walk and the marker replaces) is
        // the identity on such input, so the result is the pattern verbatim.
        // One clone replaces ~8 String builds plus a full walker pass, which
        // the pattern removals pay once per `${a#pat}` fragment.
        if pattern.bytes().all(|b| {
            (b.is_ascii_graphic() || b == b' ')
                && !matches!(b, b'\'' | b'"' | b'$' | b'{' | b'}' | b'\\' | b'`' | b'~')
        }) {
            return pattern.to_string();
        }
        // rubash#3501/#4039: a pattern word is an operator-word family and
        // must re-root the pending diagnostic raw at its own text, like the
        // operator-word entries in parameter_words.rs do. Without this the
        // embedded walker's fragment arm rebuilds the citation from slot 0
        // of the still-live OUTER word record and cites the whole outer
        // word for a bad fragment nested in the pattern.
        crate::executor::expand_word::with_pending_diagnostic_raw(pattern, false, || {
            // GNU parse.y parse_matched_pair: an unclosed quote inside the
            // ${...} word is an EOF syntax error, so expansion aborts the
            // command (`${c%' z'}` is fine; `${c%\' z'}` leaves an unclosed '
            // after the escaped quote and the whole command fails).
            if let Some(quote) = unclosed_pattern_quote(pattern) {
                eprintln!(
                    "{}unexpected EOF while looking for matching `{}'",
                    self.diagnostic_prefix(),
                    quote
                );
                self.shell_state.arithmetic_fatal_error.set(true);
                self.shell_state.arithmetic_expansion_error.set(true);
                return String::new();
            }
            // Decode quotes before embedded expansion so quoted glob
            // metacharacters stay marked, but mask nested braced parameters
            // first so the decoder does not tag glob chars inside an inner
            // expansion (keeps ? a glob in the inner removal).
            let mut masked = String::with_capacity(pattern.len());
            let mut slots: Vec<String> = Vec::new();
            // GNU subst.c: a double-quoted span in a pattern word expands its
            // substitutions with quoting live, so the OUTPUT chars carry CTLESC
            // (`"${x//"$p"/!}"` with p='*' matches a literal `*`, and `p='\'`
            // matches a literal `\` — an unquoted `$p` instead feeds a live
            // escape to the matcher). The shared embedded expander strips the
            // marker context, so expand the span here and emit every output
            // char literal-marked through the slot mechanism below.
            // GNU subst.c:5681 getpattern -> expand_string_for_pat: an unquoted
            // leading tilde in a pattern word undergoes tilde expansion, and the
            // expanded prefix is quoted as literal characters for glob matching
            // (`HOME=/tmp; x=/tmp/a; ${x/~/Y}` -> `Y/a`, `${x#~/}` -> `a`).
            let effective_pattern = if pattern.starts_with('~') {
                if let Some((prefix, rest)) = crate::expand::tilde::tilde::tilde_prefix_split(
                    pattern,
                    &self.shell_state.env_vars,
                ) {
                    let mut marked = String::new();
                    crate::executor::parameter_decode::push_literal_pattern_str(
                        &mut marked,
                        &prefix,
                    );
                    slots.push(marked);
                    masked.push(crate::executor::markers::IFS_GLUE);
                    masked.push_str(&(slots.len() - 1).to_string());
                    rest
                } else {
                    pattern
                }
            } else {
                pattern
            };
            let pre_masked = mask_quoted_pattern_spans(effective_pattern, self, &mut slots);
            // rubash#4653: mask unquoted `${...}`, `$(...)`, and `` `...` ``
            // units into `slots` before `decode_parameter_pattern_quotes` runs
            // so quotes/backslashes inside an inner command substitution are
            // not decoded as the pattern's own quotes, while single-quoted
            // (`'...'` / `$'...'`) and backslash-escaped spans pass through
            // untouched so `'${x}'` stays literal.
            let pre_chars: Vec<char> = pre_masked.chars().collect();
            let mut idx = 0usize;
            while idx < pre_chars.len() {
                let ch = pre_chars[idx];
                if ch == '$' && pre_chars.get(idx + 1) == Some(&'\'') {
                    masked.push(ch);
                    masked.push('\'');
                    idx += 2;
                    while idx < pre_chars.len() {
                        let sc = pre_chars[idx];
                        masked.push(sc);
                        idx += 1;
                        if sc == '\\' && idx < pre_chars.len() {
                            masked.push(pre_chars[idx]);
                            idx += 1;
                            continue;
                        }
                        if sc == '\'' {
                            break;
                        }
                    }
                    continue;
                }
                if ch == '\'' {
                    masked.push(ch);
                    idx += 1;
                    while idx < pre_chars.len() {
                        let sc = pre_chars[idx];
                        masked.push(sc);
                        idx += 1;
                        if sc == '\'' {
                            break;
                        }
                    }
                    continue;
                }
                if ch == '\\' && idx + 1 < pre_chars.len() {
                    masked.push(ch);
                    masked.push(pre_chars[idx + 1]);
                    idx += 2;
                    continue;
                }
                if ch == '$' && pre_chars.get(idx + 1) == Some(&'(') {
                    if let Some(end) =
                        crate::lexer::skip_parenthesized_unit_corrected(&pre_chars, idx + 1)
                    {
                        slots.push(pre_chars[idx..end].iter().collect());
                        masked.push(crate::executor::markers::IFS_GLUE);
                        masked.push_str(&(slots.len() - 1).to_string());
                        idx = end;
                        continue;
                    }
                }
                if ch == '$' && pre_chars.get(idx + 1) == Some(&'{') {
                    let after: String = pre_chars[idx + 2..].iter().collect();
                    if let Some(end_chars) = matching_parameter_brace(&after)
                        .and_then(|end| after.get(..end))
                        .map(|prefix| prefix.chars().count())
                    {
                        slots.push(pre_chars[idx..idx + 2 + end_chars + 1].iter().collect());
                        masked.push(crate::executor::markers::IFS_GLUE);
                        masked.push_str(&(slots.len() - 1).to_string());
                        idx += 2 + end_chars + 1;
                        continue;
                    }
                }
                if ch == '`' {
                    let start = idx;
                    idx += 1;
                    let mut closed = false;
                    while idx < pre_chars.len() {
                        let bt = pre_chars[idx];
                        idx += 1;
                        if bt == '\\' && idx < pre_chars.len() {
                            idx += 1;
                            continue;
                        }
                        if bt == '`' {
                            closed = true;
                            break;
                        }
                    }
                    if closed {
                        slots.push(pre_chars[start..idx].iter().collect());
                        masked.push(crate::executor::markers::IFS_GLUE);
                        masked.push_str(&(slots.len() - 1).to_string());
                    } else {
                        masked.extend(pre_chars[start..idx].iter());
                    }
                    continue;
                }
                masked.push(ch);
                idx += 1;
            }

            // GNU subst.c: an escaped anchor char `\%` or `\#` in a pattern
            // substitution pattern is a literal character, not a suffix/prefix
            // anchor. `decode_parameter_pattern_quotes` strips the backslash and
            // leaves a bare `%`/`#` which `replace_parameter_pattern` would
            // misinterpret as an anchor (subst.c parameter_brace_patsub:9451-
            // 9465). Mark the escaped anchor with \x11 so the backslash survives
            // as a glob escape (`\%`) after the final `.replace(crate::executor::markers::CTLESC, "\\")`,
            // routing through the glob matcher for a literal match instead of
            // the anchor fast path. Only mark backslashes that are not
            // themselves escaped (`\\%` keeps `\\` for the decoder).
            let masked = mark_escaped_pattern_anchors(&masked);

            let decoded = decode_parameter_pattern_quotes(&masked)
                .replace(crate::executor::markers::QUOTED_WORD_PREFIX, "");

            let mut restored = String::with_capacity(decoded.len());
            let mut rest = decoded.as_str();
            while let Some(pos) = rest.find(crate::executor::markers::IFS_GLUE) {
                restored.push_str(&rest[..pos]);
                let digits: String = rest[pos + 1..]
                    .chars()
                    .take_while(|ch| ch.is_ascii_digit())
                    .collect();
                if digits.is_empty() {
                    restored.push(crate::executor::markers::IFS_GLUE);
                    rest = &rest[pos + 1..];
                    continue;
                }
                let index: usize = digits.parse().unwrap_or(0);
                if let Some(slot) = slots.get(index) {
                    restored.push_str(slot);
                }
                rest = &rest[pos + 1 + digits.len()..];
            }
            restored.push_str(rest);

            // \x18 is the literal-backslash marker from decode_parameter_pattern_quotes,
            // but expand_embedded_parameters_preserving_escaped_single_quotes treats \x18
            // as a double-quote marker and converts it to `"`.  Protect it by mapping
            // to \x14 (which the expander preserves as a literal backslash) and restore
            // after expansion so the pattern matcher sees the correct marker.
            let protected = restored.replace(
                crate::executor::markers::PATTERN_LITERAL_BACKSLASH,
                crate::executor::markers::DATA_BACKSLASH_STR,
            );
            let expanded =
                crate::executor::expand_braced_replacement::with_no_split_dollar_star(|| {
                    // GNU expand_string_for_pat (subst.c:4518): a pattern word
                    // expands with expand_no_split_dollar_star set — an unquoted
                    // `$*` inside the pattern takes string_list_dollar_star
                    // (null-IFS concatenation, subst.c:3048), not the dollar_at
                    // ' '-join + W_SPLITSPACE treatment of a split context.
                    self.expand_embedded_parameters_preserving_escaped_single_quotes(&protected)
                });

            // Quoted glob metacharacters remain pattern literals. Preserve the
            // escape for the parameter matcher instead of exposing a raw marker.
            // rubash#4421: the walk carries an unquoted source `\`` as the
            // DATA_BACKTICK carrier (embedded_parameters.rs, the `\` arm that
            // suppresses the old-style command substitution). Every other
            // boundary decodes that carrier; the pattern tail must too — GNU's
            // getpattern (subst.c:5681 -> expand_string_for_pat subst.c:4507 ->
            // quote_string_for_globbing pathexp.c:212) drops the CTLESC on a
            // non-glob-special escaped char, so the matcher sees a bare ` and
            // `${v#\`}` / `${v//\`/rep}` match it.
            expanded
                .replace(crate::executor::markers::CTLESC, "\\")
                .replace(crate::executor::markers::DATA_BACKTICK, "`")
                .replace(crate::executor::markers::DATA_DOLLAR, "$")
                .replace(
                    crate::executor::markers::DATA_BACKSLASH,
                    crate::executor::markers::PATTERN_LITERAL_BACKSLASH_STR,
                )
        })
    }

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
        let Some((array_name, key)) = parse_array_subscript(expression) else {
            return None;
        };
        let Some(array_name) = self.resolved_variable_name(array_name) else {
            return None;
        };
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

/// Replace `\%` with `\x11%` and `\#` with `\x11#` for backslashes that are
/// not themselves escaped, so the escape survives `decode_parameter_pattern_quotes`
/// and the final `\x11 → \\` restoration produces `\%`/`\#` (a glob literal)
/// instead of a bare `%`/`#` (which `replace_parameter_pattern` would treat
/// as a suffix/prefix anchor).
fn mark_escaped_pattern_anchors(pattern: &str) -> String {
    let chars: Vec<char> = pattern.chars().collect();
    let mut output = String::with_capacity(pattern.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() {
            match chars[i + 1] {
                '\\' => {
                    output.push('\\');
                    output.push('\\');
                    i += 2;
                }
                '%' | '#' => {
                    output.push(crate::executor::markers::CTLESC);
                    output.push(chars[i + 1]);
                    i += 2;
                }
                _ => {
                    output.push(chars[i]);
                    i += 1;
                }
            }
        } else {
            output.push(chars[i]);
            i += 1;
        }
    }
    output
}

/// Scan a pattern word for a single/double quote that never closes.
/// Mirrors the quote tracking GNU's parse_matched_pair performs while
/// finding the `}` of `${...}` (parse.y:3877-3912): a backslash escapes its
/// successor only OUTSIDE quotes; inside a double-quoted span it escapes
/// only the dquote escapables `$ ` " \ newline` (parse.y:3992 LEX_PASSNEXT
/// via the dquote recursion — any other `\x` pair is two literal bytes);
/// inside a single-quoted span a backslash is LITERAL data and only the
/// closing `'` ends the span. The escape-anywhere rule read the closing
/// quote of `${_word%'\'}` as escaped (scop/bash-completion:277,
/// `_comp_dequote_incomplete`), reported an unclosed `'`, and aborted every
/// sourcing of the library (wt56-bash-completion-syntax; release run
/// 38404767765 J6/P3-S4/P4-S1/P8-S4).
fn unclosed_pattern_quote(pattern: &str) -> Option<char> {
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let chars: Vec<char> = pattern.chars().collect();
    let mut index = 0usize;
    while index < chars.len() {
        let ch = chars[index];
        index += 1;
        if escaped {
            escaped = false;
            continue;
        }
        match quote {
            // Single-quote span: literal context — nothing is escapable.
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                }
            }
            // Double-quote span: only the dquote escapables are escaped.
            Some('"') => {
                if ch == '\\' {
                    if matches!(chars.get(index), Some('$' | '`' | '"' | '\\' | '\n')) {
                        escaped = true;
                    }
                } else if ch == '"' {
                    quote = None;
                }
            }
            // Unquoted: a backslash quotes the next byte.
            None => match ch {
                '\\' => escaped = true,
                '\'' => quote = Some('\''),
                '"' => quote = Some('"'),
                // `$'...'` ANSI-C word (parse.y:3992 LEX_PASSNEXT via
                // P_ALLOWESC): backslash escapes live inside it and the
                // closing `'` ends the unit. scop/bash-completion's nquote
                // shapes (`${v/$'\''/$'\''}`, bash tests nquote2.sub:20-23)
                // are complete units here, not an unterminated `'` span
                // (GNU bash 5.3.0 prints `'  |  '` for every row; WSL probe
                // 2026-10-13).
                '$' if chars.get(index) == Some(&'\'') => {
                    index += 1;
                    while index < chars.len() {
                        let unit_ch = chars[index];
                        index += 1;
                        if unit_ch == '\\' {
                            index += 1;
                        } else if unit_ch == '\'' {
                            break;
                        }
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }
    quote
}
