//! Diagnostic formatting, operand quoting, and top-level colon splitting for parameter substrings.

use super::super::*;

impl Executor {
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
    pub(super) fn report_single_quoted_substring_operand(&self, var_name: &str, span: &str) {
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
pub(super) fn quoted_operand_display_text(operand: &str, span: &str) -> String {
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
pub(super) fn single_quoted_operand_span(text: &str) -> Option<String> {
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

pub(in crate::executor) fn split_top_level_colon(input: &str) -> (&str, &str, bool) {
    // GNU subst.c skip_to_delim (subst.c:2198-2300) finds the offset/length
    // separator colon with full shell-syntax awareness. In arithmetic context
    // (SD_ARITHEXP, used by parameter_brace_substring) it additionally:
    //   - counts each top-level `?` so the *following* `:` is treated as the
    //     ternary's own separator, not the slice separator (subst.c:2254-2264);
    //   - skips a whole `(...)` group via extract_delimited_string
    //     (subst.c:2282-2296), so colons inside parens are literal data.
    // Without this, `${v:j?1:0:j}` split as offset `j?1` / length `0:j`
    // instead of GNU's offset `j?1:0` / length `j`.
    let mut brace_depth = 0usize;
    let mut paren_depth = 0usize;
    let mut skipcol = 0usize;
    let mut escaped = false;
    let bytes = input.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        let ch = bytes[index];
        if ch == b'\\' {
            escaped = true;
            index += 1;
            continue;
        }
        if ch == b'$' && bytes.get(index + 1) == Some(&b'{') {
            brace_depth += 1;
            index += 2;
            continue;
        }
        if ch == b'}' && brace_depth > 0 {
            brace_depth -= 1;
            index += 1;
            continue;
        }
        if brace_depth == 0 {
            if ch == b'(' {
                paren_depth += 1;
                index += 1;
                continue;
            }
            if ch == b')' && paren_depth > 0 {
                paren_depth -= 1;
                index += 1;
                continue;
            }
            if paren_depth == 0 {
                if ch == b'?' {
                    // A `?` in the very first position, immediately
                    // followed by the separator colon, is the parameter
                    // NAME itself (`$?`), not a ternary marker. GNU
                    // extracts the name in param_expand before
                    // skip_to_delim's ternary rule (subst.c:2262) ever
                    // scans text: that rule runs via skiparith on the
                    // post-colon substring text only (subst.c:8407, in
                    // verify_substring_values). Counting the name's own
                    // `?` here would eat the name's colon and split
                    // `?:0:1` as name `?:0`, killing the substring parse
                    // at the name gate (rubash#3063).
                    if !(index == 0 && bytes.get(index + 1) == Some(&b':')) {
                        skipcol += 1;
                    }
                    index += 1;
                    continue;
                }
                if ch == b':' {
                    if skipcol > 0 {
                        skipcol -= 1;
                        index += 1;
                        continue;
                    }
                    return (&input[..index], &input[index + 1..], true);
                }
            }
        }
        index += 1;
    }
    (input, "", false)
}
