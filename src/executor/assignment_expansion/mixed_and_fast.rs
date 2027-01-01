//! Mixed command-substitution, fast-path, tilde, and prompt-arithmetic
//! assignment expansion helpers.

use super::*;

impl Executor {
    pub(super) fn expand_mixed_command_substitution_assignment(
        &mut self,
        value: &str,
    ) -> Option<String> {
        // GNU parse.y:4096-4125 rewrites $"..." into an ordinary
        // double-quoted string at parse time (locale_expand is the identity
        // without a translation catalog), so every later expansion pass sees
        // plain "..." (subst.c:1626-1649 re-decodes at quote removal). The
        // mixed-substitution splitter runs on raw word text where the $"
        // prefix would otherwise survive as a literal dollar plus a quoted
        // span (y=$"A$(echo B)C" stored `$"ABC` instead of `ABC`).
        let value = normalize_dollar_double_quotes(value);
        let all_spans = scan_substitution_spans(&value);
        if all_spans.is_empty() {
            return None;
        }
        // GNU subst.c:10345-10444 parameter_brace_expand: the operator RHS
        // of `${param:-word}` / `${param-word}` / `${param=word}` /
        // `${param?word}` is part of the `${...}` expansion unit. When the
        // parameter is set (non-null for the `:` forms) the RHS is freed
        // WITHOUT being expanded (subst.c:10385 FREE(value)) — nested
        // `$(...)`/backticks never execute; when it is used, the RHS is
        // expanded exactly once inside that unit. This splitter expands
        // pieces independently, so a span nested inside a top-level
        // `${...}` body must NOT be split out: running it here executed
        // skipped default values (side effects ran; output was appended
        // after the real value as `<value><output>}`, rubash#150) and ran
        // used `:=` words a second time. Leave the whole braced region to
        // the embedded-parameter walker, which consumes `${...}` as one
        // fragment with the operator's lazy semantics.
        //
        // The same unit discipline applies to a top-level arithmetic
        // region (`$((...))` / `$[...]`): GNU expands the whole
        // expression first and evaluates it once (subst.c:10862
        // chk_arithsub -> expand_arith_string -> evalexp), so a `$(...)`
        // nested inside the expression is part of that unit, not a
        // top-level span. Splitting it out left `$(( ` and ` + 1 ))` as
        // plain text around the substitution output — the value was
        // stored unevaluated (rubash#4130). Leave the whole arithmetic
        // region to the embedded walker, like the braced regions.
        let braced_regions = top_level_braced_parameter_regions(&value, &all_spans);
        let arithmetic_regions = top_level_arithmetic_regions(&value, &all_spans);
        let spans: Vec<_> = all_spans
            .into_iter()
            .filter(|span| {
                !braced_regions
                    .iter()
                    .any(|(start, end)| span.start >= *start && span.end <= *end)
                    && !arithmetic_regions
                        .iter()
                        .any(|(start, end)| span.start >= *start && span.end <= *end)
            })
            .collect();
        if spans.is_empty() {
            return None;
        }
        // GNU subst.c:10278: a bad substitution in any fragment of the
        // assignment RHS names the whole RHS word, not the post-comsub
        // suffix slice.
        crate::executor::expand_word::with_pending_diagnostic_word(&value, false, || {
            let mut word = ExpandedWord::default();
            let mut cursor = 0usize;
            for span in spans {
                let raw = value.get(span.start..span.end)?;
                // GNU dequote_string (subst.c:4807) runs on the stored
                // assignment value: the CTLESC markers the quote scanner puts
                // before quoted glob metacharacters are dropped, because an
                // assignment value never undergoes pathname expansion. The
                // fragment byte splice below re-tags every C0 byte as DATA
                // (bytes_to_shell_text), which would freeze the markers into
                // literal  bytes in storage and every later read
                // (rubash#179: x="a*$(echo hi)*b"; echo $x printed
                // a*hi*b).
                // rubash#796: the ANSI_C_IFS_GUARD is field-split transport
                // (rubash#379); an assignment value never field-splits, so this
                // boundary drops the BARE guard exactly like the funnel's tail
                // strip. It must fall here, BEFORE append_expanded_shell_text:
                // the payload splice re-encodes marker-zone glyphs with the
                // E400 literal-char escape, and an escaped E400 E401 pair is
                // indistinguishable from rubash#735 user data — the tail strip
                // would preserve it and the guard byte would reach the cell
                // (`v2=$'p\nq'$(echo r)s` stored 6 characters instead of 5).
                // rubash#3058: the same boundary must also drop bare IFS_GLUE.
                // A fragment expansion whose site was quoted carries the
                // QUOTED_EXPANSION_SITE verdict, and the walker IFS-protects
                // that expansion's result span — every IFS char of the result
                // preceded by IFS_GLUE — because in word position the portion
                // "will be split, but this portion should not be" (subst.c:
                // 11552; protection added via quote_string, subst.c:4773 /
                // add_quoted_string, subst.c:11862). An assignment RHS is one
                // W_ASSIGNRHS word that is dequoted into storage without ever
                // splitting (expand_string_assignment, subst.c:4357), so the
                // glue is dead transport here: the quoted and unquoted tails of
                // expand_assignment_value_inner both strip it at this same
                // boundary, and only this mixed path missed it — the glue rode
                // the payload splice into the cell verbatim
                // (`v="$(echo x)/z${v:+":${v}"}"` stored `x/z:/c/aa\x1c bb`,
                // one glue before every space of the nested result). A bare
                // IFS_GLUE in walker output is always this protocol byte: a
                // genuine 0x1C data byte travels as a U+E000 raw-byte pair and
                // the comsub fragments appended below are payload that never
                // passes through this strip, so neither can be eaten here.
                let prefix = crate::executor::markers::strip_ansi_c_ifs_guard(
                    &crate::executor::markers::dequote_ctlesc_pairs(
                        &self.expand_embedded_parameters_mut(value.get(cursor..span.start)?),
                    ),
                )
                .replace(crate::executor::markers::IFS_GLUE, "");
                if self.shell_state.parameter_bad_substitution.get()
                    || self.no_closing_brace_failure.get()
                {
                    return Some(String::new());
                }
                // Walker output is storage-domain text, not source text: its
                // raw-byte marker pairs are transport for payload bytes. GNU's
                // quoted-context splice re-escapes expansion output uniformly
                // (subst.c:4773 quote_string via subst.c:11862 add_quoted_string)
                // and dequote_string (subst.c:4807) restores the bytes at the
                // store boundary — the E400 literal-char escape is reserved for
                // source-word characters (parse.y:5694-5706 got_character), so
                // append the fragment as payload, not as source literal
                // (rubash#296 carrier leak).
                word.append_expanded_shell_text(&prefix, true);
                let output = if let Some(source) = raw
                    .strip_prefix("$(")
                    .and_then(|rest| rest.strip_suffix(')'))
                {
                    self.expand_command_substitution_mut_typed_with_context(source, span.context)
                } else if raw.starts_with('`') {
                    self.expand_backtick_substitution_typed(
                        raw,
                        matches!(span.context, SubstitutionQuoteContext::DoubleQuoted),
                    )?
                } else {
                    return None;
                };
                word.append_substitution(output);
                cursor = span.end;
            }
            // Same guard drop as the prefix fragment above (rubash#796): the
            // suffix's bare guard must not ride the payload splice into an
            // E400-escaped pair. Same IFS_GLUE drop as the prefix fragment
            // above (rubash#3058).
            let suffix = crate::executor::markers::strip_ansi_c_ifs_guard(
                &crate::executor::markers::dequote_ctlesc_pairs(
                    &self.expand_embedded_parameters_mut(value.get(cursor..)?),
                ),
            )
            .replace(crate::executor::markers::IFS_GLUE, "");
            // Same payload provenance as the prefix fragment above (rubash#296).
            word.append_expanded_shell_text(&suffix, true);
            self.last_command_substitution_status.set(word.status);
            Some(word.materialize_lossy_at_boundary())
        })
    }

    pub(super) fn expand_fast_assignment_value(&mut self, value: &str) -> Option<String> {
        // rubash#2715: admission is the same whole-word verdict the
        // sibling arms use (parameter_core / expand_word) — the naive
        // prefix+suffix strip paired the first `$((` with the LAST
        // `))`, and on eval failure the old code returned None, so
        // the slower expanders re-processed the text and stored the
        // spliced expression literally (`y=$(( ; echo 1))`). GNU's
        // classification (subst.c:10842-10862 chk_arithsub) precedes
        // expansion; once admitted as arithmetic, an evalexp failure
        // is final (expand_wdesc_error), never a fall-through.
        if let Some(expression) =
            crate::executor::parameter_ops::whole_word_arithmetic_substitution_body(value)
                .filter(|expression| !expression.contains("${"))
        {
            let Some(value) = self.eval_arithmetic_command_value_unlabeled(expression) else {
                // GNU expr.c raises evalerror from the actual evaluation, so
                // the recorded real-environment category decides fatality.
                // A fresh-environment re-evaluation would lose state-dependent
                // errors like `x+=2` on a declared integer, and a `set -u`
                // unbound variable must stay fatal even though a fresh
                // environment would happily evaluate it as 0.
                let actual_fatal = self
                    .shell_state
                    .arithmetic_last_error_category
                    .take()
                    .is_some()
                    || self.shell_state.arithmetic_nounset_error.get();
                if !actual_fatal
                    && !crate::executor::arithmetic::arithmetic_expansion_is_fatal(expression)
                {
                    self.shell_state.arithmetic_nonfatal_error.set(true);
                }
                if self.shell_state.arithmetic_nounset_error.get() {
                    // `set -u` unbound is script-fatal (command_prepare turns
                    // the recorded flag into ExitCode). Returning an empty
                    // value here stops the slower assignment expanders from
                    // re-processing the `$(( ))` text as a command
                    // substitution, which produced a spurious
                    // `b: command not found` (issue #67).
                    return Some(String::new());
                }
                if actual_fatal
                    || crate::executor::arithmetic::arithmetic_expansion_is_fatal(expression)
                {
                    self.shell_state.arithmetic_fatal_error.set(true);
                }
                if !self.shell_state.arithmetic_expansion_error.replace(true) {
                    // GNU evalexp reports against the post-expansion
                    // string (expand_arith_string ran first); the
                    // captured eval input is that spliced text.
                    let eval_input = self.arithmetic_last_eval_input.borrow().clone();
                    let display = if eval_input.is_empty() {
                        expression
                    } else {
                        eval_input.as_str()
                    };
                    let message = crate::executor::arithmetic::arithmetic_error_message(
                        display,
                        true,
                        &self.shell_state.env_vars,
                    )
                    .unwrap_or_else(|| {
                        format!(
                            "{display}: arithmetic syntax error in expression (error token is \"{display}\")"
                        )
                    });
                    self.write_diagnostic_fd2(
                        format!("{}{}\n", self.error_prefix(), message).as_bytes(),
                    );
                }
                return Some(String::new());
            };
            return Some(self.expand_assignment_tilde_if_needed(value.to_string()));
        }

        let parameter = value.strip_prefix('$')?;
        if parameter.len() != 1 {
            return None;
        }

        let expanded = match parameter.as_bytes()[0] {
            b'0' => self.script_name_value(),
            b'1'..=b'9' => {
                let index = usize::from(parameter.as_bytes()[0] - b'0' - 1);
                self.shell_state
                    .positional_window()
                    .get(index)
                    .cloned()
                    .unwrap_or_default()
            }
            // Assignment RHS: $* joins with the first IFS character
            // (GNU subst.c:2930 string_list_dollar_star — IFS unset joins
            // with space, IFS empty joins with nothing), while $@ always
            // joins with a space (subst.c:3006 string_list_dollar_at —
            // PF_ASSIGNRHS || ifs == 0 || *ifs == 0 selects ' ').
            b'@' => self.shell_state.positional_window().join(" "),
            b'*' => self
                .shell_state
                .positional_window()
                .join(&self.ifs_first_char_separator()),
            b'#' => self.shell_state.positional_window().len().to_string(),
            b'?' => self.exit_code.to_string(),
            b'$' => self.shell_pid_value().to_string(),
            b'!' => self.last_background_pid_value(),
            b'-' => self.shell_option_flags(),
            _ => return None,
        };
        Some(self.expand_assignment_tilde_if_needed(expanded))
    }

    fn expand_assignment_tilde_if_needed(&self, value: String) -> String {
        if value.contains('=')
            || !tilde_expand::assignment_value_needs_tilde_expansion(&value, true)
            || (self
                .shell_state
                .env_vars
                .get("__RUBASH_POSIX_MODE")
                .map(String::as_str)
                == Some("1")
                && !value.starts_with("~/"))
        {
            return value;
        }

        self.expand_assignment_tilde(&value)
    }

    pub(super) fn expand_quoted_prompt_arithmetic_assignment(&mut self, value: &str) -> String {
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum QuoteMode {
            None,
            Single,
            Double,
        }

        let mut output = String::with_capacity(value.len());
        let mut segment = String::new();
        let mut mode = QuoteMode::None;

        let chars: Vec<char> = value.chars().collect();
        let mut index = 0usize;
        while index < chars.len() {
            let ch = chars[index];
            // GNU parse.y:4451 parse_comsub: a nested substitution is a
            // unit whose interior quotes belong to its own parse — they
            // neither split the enclosing value's quote segments nor
            // toggle its quote mode. Consume $(...), ${...} and `...`
            // atomically into the current segment (in Single mode `$`
            // and the backtick are literal text, which the state machine
            // below already treats so). rubash#1468: a `"` inside the
            // unit used to flip the mode and hand the expander a fragment
            // (`$(echo `), which it reported as an unterminated command
            // substitution and the whole assignment was dropped.
            if mode != QuoteMode::Single {
                if ch == '$' && chars.get(index + 1) == Some(&'(') {
                    if let Some(end) =
                        crate::lexer::skip_parenthesized_unit_corrected(&chars, index + 1)
                    {
                        segment.extend(chars[index..end].iter());
                        index = end;
                        continue;
                    }
                } else if ch == '$' && chars.get(index + 1) == Some(&'{') {
                    let context = BraceContext {
                        outer_double_quote: mode == QuoteMode::Double,
                        posix: false,
                        replacement_context: false,
                        initial_state: DolbraceState::Param,
                    };
                    if let Some(scan) = crate::lexer::dolbrace::scan_braced_parameter_body_chars(
                        &chars[index..],
                        context,
                    ) {
                        let end = index + 2 + scan.end;
                        if end <= chars.len() {
                            segment.extend(chars[index..end].iter());
                            index = end;
                            continue;
                        }
                    }
                } else if ch == '`' {
                    // Backtick unit: a backslash escapes the next
                    // character (including the closing backtick); an
                    // unterminated unit runs to the end of the value.
                    let mut end = index + 1;
                    while end < chars.len() {
                        match chars[end] {
                            '\\' => end += 2,
                            '`' => {
                                end += 1;
                                break;
                            }
                            _ => end += 1,
                        }
                    }
                    let end = end.min(chars.len());
                    segment.extend(chars[index..end].iter());
                    index = end;
                    continue;
                }
            }
            match (mode, ch) {
                (QuoteMode::None, '\'') => {
                    output.push_str(&self.expand_embedded_parameters_mut(&segment));
                    segment.clear();
                    mode = QuoteMode::Single;
                }
                (QuoteMode::None, '"') => {
                    output.push_str(&self.expand_embedded_parameters_mut(&segment));
                    segment.clear();
                    mode = QuoteMode::Double;
                }
                (QuoteMode::Single, '\'') => {
                    output.push_str(&segment);
                    segment.clear();
                    mode = QuoteMode::None;
                }
                (QuoteMode::Double, '"') => {
                    output.push_str(&self.expand_embedded_parameters_mut(&segment));
                    segment.clear();
                    mode = QuoteMode::None;
                }
                _ => segment.push(ch),
            }
            index += 1;
        }

        if mode == QuoteMode::Single {
            output.push_str(&segment);
        } else {
            output.push_str(&self.expand_embedded_parameters_mut(&segment));
        }

        preserve_prompt_escapes(&output)
    }
}
