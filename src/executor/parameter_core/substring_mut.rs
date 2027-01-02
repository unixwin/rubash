use super::super::*;
use super::split_top_level_colon;

impl Executor {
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

    /// GNU subst.c parameter_brace_substring sets `this_command_name` to the
    /// parameter name before calling verify_substring_values → evalexp. When
    /// evalexp fails (expr.c evalerror), the diagnostic is formatted as
    /// `<varname>: <expression>: <msg> (error token is "<token>")` — the
    /// varname prefix comes from `this_command_name`, the expression from the
    /// offset/length text. Rubash mirrors this by prepending the varname to
    /// the standard `arithmetic_error_message` output.
    pub(super) fn report_substring_arithmetic_error(&self, var_name: &str, expression: &str) {
        self.shell_state.arithmetic_fatal_error.set(true);
        if !self.shell_state.arithmetic_expansion_error.replace(true) {
            // Prefer the expanded expression saved by eval_parameter_substring_offset
            // — GNU evalexp runs after parameter/command substitution, so the
            // error token must come from the post-expansion form (e.g.
            // `${HOME:`echo }`}` → `}` not `` `echo }` ``).
            let saved = self.arithmetic_last_error_expression.borrow().clone();
            let expression = if saved.is_empty() {
                expression.to_string()
            } else {
                saved
            };
            let expression = expression.as_str();
            let mut message = crate::executor::arithmetic::arithmetic_error_message(
                expression,
                true,
                &self.shell_state.env_vars,
            )
            .unwrap_or_else(|| {
                format!(
                    "{expression}: arithmetic syntax error in expression (error token is \"{expression}\")"
                )
            });
            // GNU expr.c: when the expression is entirely an operator with no
            // left operand (e.g. `${#:%}` where the offset is `%`), the parser
            // raises "arithmetic syntax error: operand expected" from expvalue
            // (expr.c:1120), not "arithmetic syntax error in expression" from
            // trailing input (expr.c:485). Rubash's arithmetic_error_message
            // checks trailing_input_token before trailing_operator_error, so a
            // bare operator is misclassified as trailing input. Detect the
            // parse-failed-entirely case (trailing token == entire expression)
            // and fix the message to match GNU.
            if message.contains("arithmetic syntax error in expression") {
                if let Some((token, _)) =
                    crate::executor::arithmetic::trailing_input_token(expression)
                {
                    if token.trim() == expression.trim() {
                        // expr.c:1120 — context-free message (5.3.0 keeps the
                        // `arithmetic` prefix everywhere; see
                        // arithmetic::arithmetic_error_message's doc comment).
                        let operand_expected = "arithmetic syntax error: operand expected";
                        let display = expression.trim_start();
                        message =
                            format!("{display}: {operand_expected} (error token is \"{token}\")");
                    }
                }
            }
            self.write_diagnostic_fd2(
                format!("{}{}: {}\n", self.error_prefix(), var_name, message).as_bytes(),
            );
            use std::io::Write;
            let _ = std::io::stderr().flush();
        }
    }

    /// GNU verify_substring_values → evalexp on the raw single-quoted
    /// operand: expr.c readtok fails a quoted span as a string operand —
    /// `<var>: <text>: arithmetic syntax error: operand expected (error
    /// token is "<text>")` — with the varname from this_command_name
    /// (parameter_brace_substring). `span` is the display text chosen by
    /// quoted_operand_display_text: the bare span (rubash#539), or the
    /// whole operand when trailing blanks belong to it (rubash#2713).
    fn report_single_quoted_substring_operand(&self, var_name: &str, span: &str) {
        self.shell_state.arithmetic_fatal_error.set(true);
        if !self.shell_state.arithmetic_expansion_error.replace(true) {
            self.write_diagnostic_fd2(
                format!(
                    "{}{}: {}: arithmetic syntax error: operand expected (error token is \"{}\")\n",
                    self.error_prefix(),
                    var_name,
                    span,
                    span
                )
                .as_bytes(),
            );
            use std::io::Write;
            let _ = std::io::stderr().flush();
        }
    }
}

/// The body of an offset/length operand that is exactly one `$(( ... ))`.
/// GNU subst.c:8395 verify_substring_values hands the operand text to
/// expand_arith_string/evalexp whole, so parentheses are arithmetic: `()`
/// is an error and `(1)+(2)` or `$((1))+$((2))` are sums. Only a single
/// arithsub may be peeled here (its evalexp is the one GNU reports).
pub(super) fn whole_arithsub_body(value: &str) -> Option<&str> {
    let body = value.strip_prefix("$((")?.strip_suffix("))")?;
    let mut depth = 0i32;
    for byte in body.bytes() {
        depth += match byte {
            b'(' => 1,
            b')' => -1,
            _ => 0,
        };
        if depth < 0 {
            return None;
        }
    }
    Some(body)
}

/// GNU verify_substring_values hands evalexp the raw operand text, so
/// when the operand is exactly one single-quoted span plus surrounding
/// blanks, evalerror's echoed expression and its lasttp token are the
/// whole (leading-trimmed) operand — trailing blanks included
/// (`${v: '1' }` reports `'1' ` as both, rubash#2713). A span embedded in
/// a larger expression keeps the span-only report (rubash#539).
fn quoted_operand_display_text(operand: &str, span: &str) -> String {
    let display = operand.trim_start();
    if display.trim_end() == span {
        display.to_string()
    } else {
        span.to_string()
    }
}

/// Splits a slice rest (`offset[:length]`) on the first *top-level* colon,
/// skipping `:` inside nested `${...}` groups: `${v:${w:-4}}` must split on
/// the colon after `v`, not on the `:` inside `${w:-4}`.
/// The first single-quoted span in a substring offset/length operand that
/// is NOT part of a nested substitution: quotes inside `${...}`/`$(...)`/
/// backtick spans belong to the nested expansion, `$'...'` is ANSI-C
/// quoting (never an operand quote), and `\` escapes its successor.
/// Returns the span text including its quotes (the GNU error token).
fn single_quoted_operand_span(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut index = 0usize;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index += 2,
            b'`' => {
                index += 1;
                while index < bytes.len() && bytes[index] != b'`' {
                    if bytes[index] == b'\\' {
                        index += 1;
                    }
                    index += 1;
                }
                index += 1;
            }
            b'$' if bytes.get(index + 1) == Some(&b'\'') => index += 2,
            b'$' if bytes.get(index + 1) == Some(&b'{') => {
                let after = &text[index + 2..];
                match crate::executor::parameter_ops::matching_parameter_brace(after) {
                    Some(end) => index = index + 2 + end + 1,
                    None => index += 2,
                }
            }
            b'$' if bytes.get(index + 1) == Some(&b'(') => {
                let mut depth = 0usize;
                while index < bytes.len() {
                    match bytes[index] {
                        b'(' => depth += 1,
                        b')' => {
                            depth -= 1;
                            if depth == 0 {
                                index += 1;
                                break;
                            }
                        }
                        b'\'' => {
                            index += 1;
                            while index < bytes.len() && bytes[index] != b'\'' {
                                index += 1;
                            }
                        }
                        _ => {}
                    }
                    index += 1;
                }
            }
            b'\'' => {
                let mut end = index + 1;
                while end < bytes.len() && bytes[end] != b'\'' {
                    end += 1;
                }
                let span_end = (end + 1).min(text.len());
                return Some(text[index..span_end].to_string());
            }
            _ => index += 1,
        }
    }
    None
}
