mod diagnostics;
pub(in crate::executor) use diagnostics::split_top_level_colon;
use diagnostics::{quoted_operand_display_text, single_quoted_operand_span, whole_arithsub_body};

use super::*;

impl Executor {
    /// The RAW length text of a substring operand, exactly as written
    /// after the offset/length separator colon (GNU subst.c:8395
    /// verify_substring_values: `t = skiparith(substr, ':')`, then `t++`
    /// past the colon; the negative-length diagnostic at subst.c:8487/
    /// 8502 reports that slice verbatim — `${v:1: -1}` reports ` -1`,
    /// leading blank included, never the evaluated number; rubash#2713).
    /// `None` when the operand has no top-level separator colon or no
    /// length part.
    pub(in crate::executor) fn parameter_substring_raw_length_text(name: &str) -> Option<&str> {
        let (_var_name, rest, has_colon) = split_top_level_colon(name);
        if !has_colon {
            return None;
        }
        let (_offset, length, has_length) = split_top_level_colon(rest);
        if has_length {
            Some(length)
        } else {
            None
        }
    }

    /// The element count and highest index of an ordinary array named by a
    /// `name[@]` / `name[*]` operand, read from the parsed view: the slice
    /// verdicts need no element text, so none is rendered or cloned. `None`
    /// for every other operand, including the computed arrays.
    fn stored_array_extent(&self, var_name: &str) -> Option<ArrayExtent> {
        let base = var_name
            .strip_suffix("[@]")
            .or_else(|| var_name.strip_suffix("[*]"))?;
        if !is_shell_name(base) || !self.parameter_is_array_variable(base) {
            return None;
        }
        let name = self.resolved_variable_name(base)?;
        if name.starts_with("BASH")
            || matches!(
                name.as_str(),
                "PIPESTATUS" | "FUNCNAME" | "GROUPS" | "DIRSTACK"
            )
        {
            return None;
        }
        if self.is_assoc_parameter_array(base) {
            let count = self.shell_state.env_vars.assoc_view(&name)?.len();
            return Some(ArrayExtent {
                assoc: true,
                count,
                max_index: None,
            });
        }
        let entries = self.shell_state.env_vars.indexed_view(&name)?;
        Some(ArrayExtent {
            assoc: false,
            count: entries.len(),
            max_index: entries.keys().next_back().copied(),
        })
    }

    /// GNU verify_substring_values' `len` (subst.c:8428-8452): the bound
    /// an offset is range-checked against, by value kind — VT_POSPARMS
    /// (`@`/`*`): `number_of_args() + 1`, plus one when the offset is 0
    /// (counting from $0); VT_ARRAYVAR under `[@]`/`[*]`: assoc element
    /// count / indexed max index, plus one for a negative offset;
    /// VT_VARIABLE / VT_ARRAYMEMBER: the value's character length.
    /// `None` when this layer cannot price the bound (e.g. no storage
    /// rendering for the array); the caller then keeps the eager
    /// evaluation order rather than guessing.
    fn substring_offset_bound(&self, var_name: &str, offset: isize) -> Option<i128> {
        // rubash#4633: for `!src` indirect operands (including `!y[@]`,
        // `!y[*]`, `!y[0]`), range-check the offset against the RESOLVED
        // target parameter's bound (array max_index / positional count /
        // scalar length), never against `!src`'s raw operator value.
        if let Some(body) = self
            .indirect_parameter_body(var_name)
            .filter(|body| !body.is_empty())
        {
            if is_shell_name(body) {
                if let Some(target_name) = self.nameref_target_name(body) {
                    return Some(
                        crate::executor::expand_braced_indices::parameter_char_length(&target_name)
                            as i128,
                    );
                }
            }
            let target = self.indirect_holder_target_name(body)?;
            if !Self::is_valid_indirect_target(&target) {
                return None;
            }
            return self.substring_offset_bound(&target, offset);
        }
        if var_name == "@" || var_name == "*" {
            let mut bound = self.shell_state.positional_window().len() as i128 + 1;
            if offset == 0 {
                bound += 1;
            }
            return Some(bound);
        }
        if let Some(extent) = self.stored_array_extent(var_name) {
            let bound = if extent.assoc {
                extent.count as i128
            } else {
                extent.max_index.map_or(-1, |index| index as i128)
            };
            return Some(if offset < 0 { bound + 1 } else { bound });
        }
        if let Some(base) = var_name
            .strip_suffix("[@]")
            .or_else(|| var_name.strip_suffix("[*]"))
        {
            if self.parameter_is_array_variable(base) {
                let storage = self.parameter_array_storage(base)?;
                if self.is_assoc_parameter_array(base) {
                    let count =
                        crate::executor::assignment_helpers::assoc_entries(&storage).len() as i128;
                    return Some(if offset < 0 { count + 1 } else { count });
                }
                let entries = crate::executor::arrays::indexed_array_entries(&storage);
                let max_index = entries
                    .keys()
                    .next_back()
                    .map(|index| *index as i128)
                    .unwrap_or(-1);
                return Some(if offset < 0 { max_index + 1 } else { max_index });
            }
        }
        let value = self.parameter_operator_value(var_name)?;
        Some(crate::executor::expand_braced_indices::parameter_char_length(&value) as i128)
    }

    /// GNU subst.c:8459-8464: a negative offset is first adjusted by the
    /// bound; the offset is out of range when it then exceeds the bound
    /// or is still negative, and verify_substring_values returns -1
    /// BEFORE the length text is expanded or evaluated (rubash#2752).
    pub(in crate::executor) fn substring_offset_out_of_range(
        &self,
        var_name: &str,
        offset: isize,
    ) -> bool {
        let Some(bound) = self.substring_offset_bound(var_name, offset) else {
            return false;
        };
        let adjusted = if offset < 0 {
            offset as i128 + bound
        } else {
            offset as i128
        };
        adjusted > bound || adjusted < 0
    }

    /// Probe/verdict-only parse of a `${var:offset:length}` form: the
    /// offset/length are evaluated (so the verdict sees the same
    /// operands), but any arithmetic writes they produce are DISCARDED
    /// -- a probe must never apply a side effect the real expansion
    /// will apply itself, or the write would land twice (rubash#3649).
    pub(in crate::executor) fn parse_parameter_substring<'a>(
        &self,
        name: &'a str,
    ) -> Option<(&'a str, isize, Option<isize>)> {
        let mut writes = Vec::new();
        self.parse_parameter_substring_impl(name, false, &mut writes)
    }

    /// Like [`Executor::parse_parameter_substring`], but returns the
    /// arithmetic writes (name, new value) the offset/length evaluation
    /// produced, so the caller that USES the parsed result can commit
    /// them exactly once via `queue_pending_subscript_writes`
    /// (rubash#3649). A caller whose parse is only a probe must use the
    /// plain parse instead.
    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    pub(in crate::executor) fn parse_parameter_substring_with_writes<'a>(
        &self,
        name: &'a str,
    ) -> Option<((&'a str, isize, Option<isize>), Vec<(String, String)>)> {
        let mut writes = Vec::new();
        let parsed = self.parse_parameter_substring_impl(name, false, &mut writes);
        parsed.map(|parsed| (parsed, writes))
    }

    /// Verdict-scan twin of [`Executor::parse_parameter_substring`]: the
    /// parameter-expansion error pre-scan (parameter_errors.rs) is a
    /// verdict-only pass layered over the real expansion, so its parse
    /// must not perform the NULL probe through the REPORTING element
    /// fetch — GNU fetches the parameter exactly once, inside the real
    /// `parameter_brace_expand` (subst.c:9777), and a probe fetch in the
    /// scan prints `err_badarraysub` a second (and, via
    /// parameter_operator_value's error-value fallback, a third) time
    /// for a bad subscript (rubash#3225, the same single-fetch
    /// discipline #2527 applied to the operator arms). The scan parse
    /// derives NULL-ness from `pre_scan_operator_value` instead: a
    /// provably-set parameter continues the full parse (offset/length
    /// evaluation included, so the negative-length verdict sees the
    /// same operands), and anything else — provably unset, or a
    /// subscript the probe cannot settle without evaluating — takes
    /// the NULL shortcut, which is verdict-equivalent for the scan's
    /// only question: GNU's substring error fires only for a non-NULL
    /// value, and the scan's verdict arm itself re-derives invalidity
    /// through the same probe, answering "no error" for exactly the
    /// undecidable shapes.
    pub(in crate::executor) fn parse_parameter_substring_for_scan<'a>(
        &self,
        name: &'a str,
    ) -> Option<(&'a str, isize, Option<isize>)> {
        // The scan is verdict-only: discard the offset/length writes
        // (rubash#3649) -- the real expansion applies them.
        let mut writes = Vec::new();
        let parsed = self.parse_parameter_substring_impl(name, true, &mut writes);
        // The scan is verdict-only: its offset/length evaluation must
        // not leave diagnostics behind, or the real expansion's drain
        // prints them a second time (rubash#3296; #3225 precedent --
        // a probe judges truth, it does not report). The verdict
        // itself travels in the return value.
        crate::executor::arithmetic::clear_arith_eval_events();
        parsed
    }

    fn parse_parameter_substring_impl<'a>(
        &self,
        name: &'a str,
        scan_mode: bool,
        writes_out: &mut Vec<(String, String)>,
    ) -> Option<(&'a str, isize, Option<isize>)> {
        // Use split_top_level_colon to skip `:` inside $(...), ${...}, and
        // quoted regions — a plain split_once(':') would match `$( : )` in
        // `${x+ab "$( : )"}` and misroute a `+`-operator word to the substring
        // path (quote.tests quote3.sub).
        let (var_name, rest, has_colon) = split_top_level_colon(name);
        if !has_colon {
            return None;
        }
        let var_name = var_name.trim_end();
        // GNU string_extract (parse.y) stops the variable name at the first
        // character in "#%^,:-=?+/@}" — so a name containing `/` (e.g.
        // `XPATH//` from `${XPATH//:/ }`) is a pattern substitution, not a
        // substring. Reject names with operator characters before attempting
        // substring parsing. `#` is excluded because it is a valid special
        // parameter name (${#} = positional param count).
        if var_name.is_empty()
            || var_name
                .chars()
                .any(|c| matches!(c, '/' | '%' | '^' | ',' | '~'))
            // GNU subst.c parameter_brace_expand: string_extract stops the
            // variable name at the first character in `#%^,:-=?+/@}`, so a
            // `:` inside an operator word (`${var+"a: b"}`) never reaches
            // the substring path — the operator parse owns it. Require a
            // valid parameter name before `:` (covers shell names, special
            // parameters, positional digits, `!name`, array subscripts).
            // A bare `!` is admitted alongside the `!name` indirect form:
            // it is the `$!` special parameter itself (indirection needs
            // a following name character), and GNU slices it like every
            // other special parameter (rubash#3063).
            || !(crate::executor::parameter_ops::is_parameter_error_name(var_name)
                || var_name == "!")
        {
            return None;
        }
        if matches!(rest.chars().next(), Some('=' | '+' | '?')) {
            return None;
        }
        if rest.starts_with('-') {
            return None;
        }

        // Split offset/length on a *top-level* `:` only: `${v:${w:-4}}` has
        // offset `${w:-4}` whose inner `:` is default-value syntax, not the
        // slice separator (Bash extracts nested `${...}` as one unit).
        let (offset_str, length_str, has_length) = split_top_level_colon(rest);
        let offset_str = offset_str.trim_start();
        if rest.is_empty() {
            // `${v:}`: an empty substring operand. The braced-name gate
            // rejects this shape as a bad substitution
            // (braced_name_has_empty_substring_operand); this layer keeps
            // returning None so a stray call can never slice. A
            // whitespace-only operand (`${v: }`) is NOT empty — GNU's
            // evalexp reads it as offset 0 (rubash#758).
            return None;
        }

        // GNU subst.c:9050-9057 parameter_brace_substring: when the
        // parameter's value is NULL (unset) — and the name is not exactly
        // `@` or `*` — the expansion returns NULL before
        // verify_substring_values ever evaluates the offset/length
        // arithmetic, so an unset variable with garbage offsets expands to
        // empty with no diagnostic (rubash#3024: `${foo:t5:h2:l}` with
        // `foo` unset must print an empty line, rc 0). The offset text is
        // never expanded: a comsub or `$((i++))` inside the offsets never
        // runs. A set-but-null variable has a non-NULL value, so its
        // offsets are still evaluated and bad offsets still error. The
        // operator-value probe answers exactly GNU's NULL test (None
        // iff unset — plain names, unset array elements, unset indirect
        // targets, unset positionals, whole arrays with no elements);
        // the element fetch is AEPV-memoized, so a side-effecting
        // subscript still runs once per expansion. The (0, Some(0))
        // slice of the caller's empty value is the empty string.
        // In scan mode the probe is the non-reporting
        // `pre_scan_operator_value` (see parse_parameter_substring_for_scan):
        // only a provably-set parameter proceeds to offset/length
        // evaluation; unset and undecidable shapes take the shortcut.
        let value_is_null = if let Some(extent) = self.stored_array_extent(var_name) {
            extent.count == 0
        } else if scan_mode {
            !matches!(self.pre_scan_operator_value(var_name), Some(Some(_)))
        } else {
            self.parameter_operator_value(var_name).is_none()
        };
        if !matches!(var_name, "@" | "*") && value_is_null {
            return Some((var_name, 0, Some(0)));
        }

        let offset = if offset_str.is_empty() {
            0
        } else if let Some(lit) = Self::literal_arith_integer_text(offset_str) {
            // GNU subst.c:~4038 expand_arith_string literal fast path +
            // evalexp of a bare integer literal, computed once per operand.
            lit
        } else {
            match self.eval_parameter_substring_offset(var_name, offset_str) {
                (Some(value), writes) => {
                    writes_out.extend(writes);
                    value
                }
                (None, writes) => {
                    writes_out.extend(writes);
                    // GNU subst.c verify_substring_values: an invalid offset
                    // expression is an arithmetic error (expok == 0), not a
                    // "not a substring" result. parameter_brace_substring
                    // returns &expand_param_error, which propagates as an
                    // expansion error. Returning None here would let the
                    // caller fall through to non-substring handlers (e.g.
                    // ${#} length), producing wrong output.
                    if self
                        .shell_state
                        .arithmetic_last_error_category
                        .take()
                        .is_some()
                    {
                        self.report_substring_arithmetic_error(var_name, offset_str);
                        return Some((var_name, 0, Some(0)));
                    }
                    return None;
                }
            }
        };
        // GNU verify_substring_values (subst.c:8459-8464): the offset
        // bounds check runs BEFORE the length text is expanded or
        // evaluated — an out-of-range offset returns -1 (empty result,
        // no diagnostic), so the length operand's side effects and
        // errors never happen (rubash#2752). The (0, Some(0)) sentinel
        // is the same empty slice the unset early return above yields.
        if self.substring_offset_out_of_range(var_name, offset) {
            return Some((var_name, 0, Some(0)));
        }
        let length = if !has_length {
            None
        } else if length_str.is_empty() {
            Some(0)
        } else if let Some(lit) = Self::literal_arith_integer_text(length_str) {
            // GNU literal fast path (same as offset above), computed once.
            Some(lit)
        } else {
            match self.eval_parameter_substring_offset(var_name, length_str) {
                (Some(value), writes) => {
                    writes_out.extend(writes);
                    Some(value)
                }
                (None, writes) => {
                    writes_out.extend(writes);
                    if self
                        .shell_state
                        .arithmetic_last_error_category
                        .take()
                        .is_some()
                    {
                        self.report_substring_arithmetic_error(var_name, length_str);
                        return Some((var_name, 0, Some(0)));
                    }
                    return None;
                }
            }
        };

        Some((var_name, offset, length))
    }

    pub(in crate::executor) fn eval_parameter_substring_offset(
        &self,
        var_name: &str,
        value: &str,
    ) -> (Option<isize>, Vec<(String, String)>) {
        // GNU parameter_brace_expand sets this_command_name = varname
        // for the whole `${var:...}` expansion (subst.c:9372-9378), so
        // arithmetic diagnostics produced by the offset/length
        // evalexp carry the parameter name as their label
        // (rubash#3295).
        let _arith_label =
            crate::executor::arithmetic::arith_eval_label_scope(Some(var_name.to_string()));
        // GNU verify_substring_values (subst.c:8395) hands the RAW operand
        // text to expand_arith_string/evalexp; evalerror (expr.c:1526-1537)
        // skips only the expression's LEADING whitespace at display time
        // and reports lasttp verbatim, trailing blanks included. Trimming
        // the tail here would rewrite both the echoed expression and the
        // error token (`${v: 1 + }` must report token "+ ", not "+";
        // rubash#2713), so only the head is trimmed — display layers skip
        // leading blanks exactly like evalerror does.
        let arithsub_body = whole_arithsub_body(value);
        let expression = arithsub_body.unwrap_or(value).trim_start();
        // GNU subst.c:11395-11404 expand_array_subscript (under Q_ARITH):
        // a `name[sub]` inside the offset/length expands its subscript once
        // and backslash-quotes the products (abstab), so `A[$k]` with
        // k=`$(echo %)` keys on the literal `$(echo %)`. Encoding the assoc
        // key FIRST matters: if the $-passes below ran on `A[$k2]` first,
        // the raw `$(echo %)` product would sit inside the brackets and the
        // encoder would execute it a second time.
        let expression = self.expand_substring_assoc_subscripts(expression);
        let expression = self.expand_arithmetic_special_parameters(&expression);
        // Expand nested parameter expansions in the offset/length expression
        // first: `${v:${w:-4}}` has offset `${w:-4}` which must become `4`
        // before arithmetic evaluation (Bash evaluates the slice offset as
        // an arithmetic expression after parameter expansion).
        let expression = self.expand_embedded_parameters(&expression);
        // rubash#3649: the offset/length arithmetic runs against a
        // snapshot env on this `&self` path, so its writes (e.g. `i+=1`)
        // must ride back out with the result instead of being dropped --
        // the caller that USES the parsed substring commits them exactly
        // once (see parse_parameter_substring_with_writes). Deliberately
        // NO overlay of queued writes here: the same fragment is parsed
        // more than once by layered fan-out probes, and every parse must
        // read the same live value.
        // GNU subst.c:10873-10878 arithsub clears this_command_name
        // around evalexp: an operand that IS the `$(( ... ))`
        // expansion evaluates its evalexp under the NULL window, not
        // the varname window (rubash#3296). The textual strip above
        // conflates the arithsub evalexp with the outer verify
        // evalexp, so NULL only the final evaluation -- the expansion
        // preamble still runs under the varname window, as in GNU's
        // expand_arith_string. A `(...)` operand keeps the varname
        // label (subst.c:8395 verify path does not NULL).
        let dollar_arith_operand = arithsub_body.is_some();
        let (evaluated, writes, category) = {
            let _arith_label = dollar_arith_operand
                .then(|| crate::executor::arithmetic::arith_eval_label_scope(None));
            eval_conditional_arith_value_categorized_with_writes(
                &expression,
                &self.shell_state.env_vars,
            )
        };
        if evaluated.is_none() {
            self.shell_state
                .arithmetic_last_error_category
                .set(category);
            // Save the expanded expression so report_substring_arithmetic_error
            // can use it — GNU evalexp operates on the expanded text, so the
            // error token must come from the post-expansion form (e.g.
            // `${HOME:`echo }`}` → offset `}` not `` `echo }` ``).
            *self.arithmetic_last_error_expression.borrow_mut() = expression.to_string();
        }
        let Some(evaluated) = evaluated else {
            return (None, writes);
        };
        (isize::try_from(evaluated).ok(), writes)
    }

    /// `&self` counterpart of
    /// [`Executor::expand_arithmetic_assoc_subscripts`] for the substring
    /// offset/length scan: finds `name[sub]` references to associative
    /// variables and replaces the subscript with the opaque encoded key
    /// after one `expand_subscript_string` pass.
    fn expand_substring_assoc_subscripts(&self, expression: &str) -> String {
        let bytes = expression.as_bytes();
        if !bytes.contains(&b'[') {
            return expression.to_string();
        }
        let mut output = String::with_capacity(expression.len());
        let mut index = 0usize;
        while index < bytes.len() {
            let ch = bytes[index];
            if !(ch.is_ascii_alphabetic() || ch == b'_') {
                let next = expression[index..].chars().next().unwrap_or_default();
                output.push(next);
                index += next.len_utf8();
                continue;
            }
            let start = index;
            index += 1;
            while index < bytes.len()
                && (bytes[index].is_ascii_alphanumeric() || bytes[index] == b'_')
            {
                index += 1;
            }
            let name = &expression[start..index];
            if index < bytes.len()
                && bytes[index] == b'['
                && is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, name)
            {
                // The subscript ends at skipsubscript's balance-0 `]`
                // (subst.c:11129 expand_array_subscript -> subst.c:2186,
                // flags 0 — the shared scan in arrays/storage.rs): a
                // quoted `]` inside the key (`${s:${m['x]y']}}`) is
                // data, not the closer (rubash#2605 round 3; the naive
                // first-`]` hunt read the key as `'x`).
                if let Some(close) = skipsubscript_close(bytes, index) {
                    let raw = &expression[index + 1..close];
                    if !raw.is_empty() {
                        let key = self.expand_subscript_string(raw);
                        output.push_str(name);
                        output.push('[');
                        output.push_str(&crate::executor::arithmetic::encode_arithmetic_assoc_key(
                            &key,
                        ));
                        output.push(']');
                        index = close + 1;
                        continue;
                    }
                }
            }
            output.push_str(name);
        }
        output
    }

    pub(in crate::executor) fn parse_parameter_substring_mut<'a>(
        &mut self,
        name: &'a str,
    ) -> Option<(&'a str, isize, Option<isize>)> {
        let (var_name, rest, has_colon) = split_top_level_colon(name);
        if !has_colon {
            return None;
        }
        let var_name = var_name.trim_end();
        // GNU string_extract (parse.y) stops the variable name at the first
        // character in "#%^,:-=?+/@}" — so a name containing `/` (e.g.
        // `XPATH//` from `${XPATH//:/ }`) is a pattern substitution, not a
        // substring. Reject names with operator characters before attempting
        // substring parsing. `#` is excluded because it is a valid special
        // parameter name (${#} = positional param count).
        if var_name.is_empty()
            || var_name
                .chars()
                .any(|c| matches!(c, '/' | '%' | '^' | ',' | '~'))
            // GNU subst.c parameter_brace_expand: string_extract stops the
            // variable name at the first character in `#%^,:-=?+/@}`, so a
            // `:` inside an operator word (`${var+"a: b"}`) never reaches
            // the substring path — the operator parse owns it. Require a
            // valid parameter name before `:` (covers shell names, special
            // parameters, positional digits, `!name`, array subscripts).
            // A bare `!` is admitted alongside the `!name` indirect form:
            // it is the `$!` special parameter itself (indirection needs
            // a following name character), and GNU slices it like every
            // other special parameter (rubash#3063).
            || !(crate::executor::parameter_ops::is_parameter_error_name(var_name)
                || var_name == "!")
        {
            return None;
        }
        if matches!(rest.chars().next(), Some('=' | '+' | '?')) {
            return None;
        }
        if rest.starts_with('-') {
            return None;
        }

        let (offset_str, length_str, has_length) = split_top_level_colon(rest);
        let offset_str = offset_str.trim_start();
        if rest.is_empty() {
            // `${v:}`: an empty substring operand. The braced-name gate
            // rejects this shape as a bad substitution
            // (braced_name_has_empty_substring_operand); this layer keeps
            // returning None so a stray call can never slice. A
            // whitespace-only operand (`${v: }`) is NOT empty — GNU's
            // evalexp reads it as offset 0 (rubash#758).
            return None;
        }

        // GNU subst.c:9050-9057 parameter_brace_substring: when the
        // parameter's value is NULL (unset) — and the name is not exactly
        // `@` or `*` — the expansion returns NULL before
        // verify_substring_values ever evaluates the offset/length
        // arithmetic, so an unset variable with garbage offsets expands to
        // empty with no diagnostic (rubash#3024: `${foo:t5:h2:l}` with
        // `foo` unset must print an empty line, rc 0). The offset text is
        // never expanded: a comsub or `$((i++))` inside the offsets never
        // runs. A set-but-null variable has a non-NULL value, so its
        // offsets are still evaluated and bad offsets still error. The
        // operator-value probe answers exactly GNU's NULL test (None
        // iff unset — plain names, unset array elements, unset indirect
        // targets, unset positionals, whole arrays with no elements);
        // the element fetch is AEPV-memoized, so a side-effecting
        // subscript still runs once per expansion. The (0, Some(0))
        // slice of the caller's empty value is the empty string.
        // Placed before the single-quoted-operand check: GNU returns
        // before verify_substring_values, so an unset variable never
        // reaches the evalexp that would fail the quoted span either.
        let value_is_null = match self.stored_array_extent(var_name) {
            Some(extent) => extent.count == 0,
            None => self.parameter_operator_value(var_name).is_none(),
        };
        if !matches!(var_name, "@" | "*") && value_is_null {
            return Some((var_name, 0, Some(0)));
        }

        // GNU verify_substring_values hands the RAW operand text to evalexp:
        // a single-quoted span is a string operand, never a number (expr.c
        // readtok fails it as "operand expected"), and unlike the
        // double-quoted `${x:1:"2"}` form the quotes are not stripped
        // (rubash#539: `${x:1:'2'}` is an arithmetic error, never `bc`).
        if let Some(span) = single_quoted_operand_span(offset_str) {
            let display = quoted_operand_display_text(offset_str, &span);
            self.report_single_quoted_substring_operand(var_name, &display);
            return Some((var_name, 0, Some(0)));
        }
        if let Some(span) = single_quoted_operand_span(length_str) {
            let display = quoted_operand_display_text(length_str, &span);
            self.report_single_quoted_substring_operand(var_name, &display);
            return Some((var_name, 0, Some(0)));
        }

        let offset = if offset_str.is_empty() {
            0
        } else if let Some(lit) = Self::literal_arith_integer_text(offset_str) {
            // GNU subst.c:~4038 expand_arith_string literal fast path +
            // evalexp of a bare integer literal, computed once per operand.
            lit
        } else {
            match self.eval_parameter_substring_offset_mut(var_name, offset_str) {
                Some(value) => value,
                None => {
                    // GNU subst.c verify_substring_values: an invalid offset
                    // expression is an arithmetic error (expok == 0), not a
                    // "not a substring" result. parameter_brace_substring
                    // returns &expand_param_error, which propagates as an
                    // expansion error. Returning None here would let the
                    // caller fall through to non-substring handlers (e.g.
                    // ${#} length), producing wrong output.
                    if self
                        .shell_state
                        .arithmetic_last_error_category
                        .take()
                        .is_some()
                    {
                        self.report_substring_arithmetic_error(var_name, offset_str);
                        return Some((var_name, 0, Some(0)));
                    }
                    return None;
                }
            }
        };
        // Same verify_substring_values bounds gate as the &self parse:
        // an out-of-range offset discards the length operand
        // unevaluated (subst.c:8459-8464; rubash#2752).
        if self.substring_offset_out_of_range(var_name, offset) {
            return Some((var_name, 0, Some(0)));
        }
        let length = if !has_length {
            None
        } else if length_str.is_empty() {
            Some(0)
        } else if let Some(lit) = Self::literal_arith_integer_text(length_str) {
            // GNU literal fast path (same as offset above), computed once.
            Some(lit)
        } else {
            match self.eval_parameter_substring_offset_mut(var_name, length_str) {
                Some(value) => Some(value),
                None => {
                    if self
                        .shell_state
                        .arithmetic_last_error_category
                        .take()
                        .is_some()
                    {
                        self.report_substring_arithmetic_error(var_name, length_str);
                        return Some((var_name, 0, Some(0)));
                    }
                    return None;
                }
            }
        };

        Some((var_name, offset, length))
    }

    fn eval_parameter_substring_offset_mut(
        &mut self,
        var_name: &str,
        value: &str,
    ) -> Option<isize> {
        // Same varname label window as eval_parameter_substring_offset
        // (subst.c:9372-9378; rubash#3295).
        let _arith_label =
            crate::executor::arithmetic::arith_eval_label_scope(Some(var_name.to_string()));
        // Raw operand text, head-trimmed only — same GNU evalerror
        // contract as eval_parameter_substring_offset (subst.c:8395,
        // expr.c:1526-1537; rubash#2713).
        let arithsub_body = whole_arithsub_body(value);
        let expression = arithsub_body.unwrap_or(value).trim_start();
        // Same expand_array_subscript protection as the &self variant:
        // encode `name[sub]` assoc subscripts before the $-passes, so
        // expansion products inside the subscript stay verbatim keys.
        // Reader entry: `$'...'` spans decode (issue rubash#828).
        let expression = self.expand_arithmetic_assoc_subscripts(
            expression,
            false,
            crate::executor::subscript_expansion::ArithAnsiSpanMode::Decode,
        );
        let expression = self.expand_arithmetic_special_parameters(&expression);
        let expression = self.expand_embedded_parameters_mut(&expression);
        // The offset/length evalexp runs under parameter_brace_expand's
        // this_command_name = varname window (subst.c:9372-9378), not
        // arithsub's NULL -- inherit the label scope installed above
        // (rubash#3295). Except when the operand IS the `$(( ... ))`
        // expansion: its evalexp runs under arithsub's NULL window
        // (subst.c:10873-10878; rubash#3296) -- see the &self variant.
        let dollar_arith_operand = arithsub_body.is_some();
        let evaluated = {
            let _arith_label = dollar_arith_operand
                .then(|| crate::executor::arithmetic::arith_eval_label_scope(None));
            self.eval_arithmetic_expansion_value_inherit_label(&expression)
        };
        if evaluated.is_none() {
            // Save the expanded expression for report_substring_arithmetic_error
            // (same rationale as eval_parameter_substring_offset).
            *self.arithmetic_last_error_expression.borrow_mut() = expression.to_string();
        }
        isize::try_from(evaluated?).ok()
    }
}
