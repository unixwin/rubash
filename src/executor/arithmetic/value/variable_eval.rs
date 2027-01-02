use super::*;

impl ConditionalArithParser<'_> {
    /// GNU expr.c:269-272 pushexp: evaluation depth reaching
    /// MAX_EXPR_RECURSION_LEVEL (1024) evalerrors "expression recursion
    /// level exceeded" — and since pushexp runs before subexpr installs the
    /// new frame's globals, the diagnostic still describes frame 1023: its
    /// expression text and lasttp.
    ///
    /// Rubash detects the same failure either on a variable-value cycle
    /// (the C equivalent of GNU's longjmp arriving when the depth limit is
    /// reached inside the cycle) or on sheer depth. For a cycle
    /// `C = resolving[j..k]` of length L detected at depth k, frame 1023
    /// evaluates the value of `C[(1022 - k) mod L]` and its error token is
    /// the STR read there, `C[(1023 - k) mod L]` — for `a=b; b=a` GNU
    /// prints `b: expression recursion level exceeded (error token is
    /// "b")`.
    fn record_recursion_error(&mut self, name: &str) {
        if self.error.is_some() {
            return;
        }
        let (expr, tok_name) = match self.resolving.iter().position(|r| r == name) {
            Some(j) => {
                let l = self.resolving.len() - j;
                // The cycle resolving[j..] repeats: name at depth d is
                // resolving[j + (d - j) % l]. GNU fails in pushexp before
                // frame 1024 installs, so the diagnostic describes frame
                // 1023: the expression is the value of the name resolved at
                // depth 1022, the error token the STR read at depth 1023.
                let expr_name = self.resolving[j + (1022usize - j) % l].clone();
                let tok_name = self.resolving[j + (1023usize - j) % l].clone();
                (
                    element_write::string_value(self.env_vars, &expr_name).unwrap_or(expr_name),
                    tok_name,
                )
            }
            // Depth hit without a detected cycle: this frame is 1023, so
            // its own input is the displayed expression and the STR being
            // resolved is the error token.
            None => (
                String::from_utf8_lossy(self.input).into_owned(),
                name.to_string(),
            ),
        };
        let tok_start = expr.find(tok_name.as_str()).unwrap_or(0);
        let display_end = expr.len();
        self.error = Some(super::super::ArithEvalError {
            expr,
            msg: "expression recursion level exceeded".to_string(),
            tok_start,
            display_end,
        });
    }

    pub(in super::super) fn variable_value(&mut self, name: &str) -> Option<i128> {
        // GNU expr.c:271 pushexp: only DEPTH is bounded — a name resolving
        // to itself is legal while the recursion converges
        // (arith6.sub: `a[0]` holding `(a[n]=++n)<7&&a[0]` recurses until
        // n reaches 7; `a=a` errors only at depth 1024).
        if self.resolving.len() >= 1023 {
            self.record_recursion_error(name);
            return None;
        }
        // Every dynamic shell variable (RANDOM, SRANDOM, LINENO, SECONDS,
        // EPOCH*, BASH*, FUNCNAME, GROUPS, HISTCMD, SHELLOPTS, PIPESTATUS)
        // starts with an ASCII uppercase letter. Lowercase loop counters
        // and scalars skip the dynamic checks entirely.
        if name.as_bytes().first().is_some_and(u8::is_ascii_uppercase) {
            // rubash#2720: a name a plain local/tempenv binding owned when
            // the context was built reads as that plain cell (find_variable
            // precedes the global dynamic cell) — skip every dynamic leg
            // below and let the stored-value legs answer.
            let shadowed = self
                .dynamic_values
                .is_some_and(|context| context.name_shadowed(name));
            // GNU variables.c:3839 unbind_variable: `unset -v` unbinds a
            // dynamic variable permanently — the name then reads like an
            // ordinary unset variable through the env fallback below.
            if !shadowed && !is_marked_var(self.env_vars, UNSET_DYNAMIC_VARS, name) {
                if name == "RANDOM" {
                    return self
                        .random_state
                        .map(|state| i128::from(next_random_from_state(state, self.env_vars)));
                }
                if name == "SRANDOM" {
                    return self
                        .random_state
                        .map(|state| i128::from(next_srandom_from_state(state)));
                }
                if name == "LINENO" {
                    return self
                        .env_vars
                        .get("__RUBASH_CURRENT_LINE")
                        .and_then(|line| line.parse::<i128>().ok())
                        .or(Some(1));
                }
                // Dynamic parameters ($SECONDS, $EPOCHSECONDS, ...) never have a
                // stored env_vars entry, so the fallback below would read them as 0.
                // Resolve them through the same path parameter expansion uses.
                if let Some(value) = env_derived_dynamic_parameter_value(self.env_vars, name) {
                    if let Ok(number) = value.parse::<i128>() {
                        return Some(bash_arith(number));
                    }
                }
                // Executor-injected dynamic values (BASHPID, BASH_SUBSHELL,
                // ...) — GNU expr.c:1150 expr_streval reaches them through
                // find_variable; the evaluator has no Executor handle, so they
                // arrive as a lazily-resolved context (the INIT_DYNAMIC_VAR
                // getter port). String values (SHELLOPTS, BASH_COMMAND)
                // re-enter as nested expressions, matching expr_streval's
                // evalexp recursion.
                if let Some(context) = self.dynamic_values {
                    // rubash#2384: a bare PIPESTATUS read is element 0 of
                    // the same store the indexed reads use — after an
                    // in-evaluation write the snapshot's first element is
                    // stale, so yield to the mirror legs below.
                    if name != "PIPESTATUS" || !super::super::super::arith_write_recorded(name) {
                        if let Some(value) = context.resolve(self.env_vars, name) {
                            return self.evaluate_variable_text(name, &value);
                        }
                    }
                }
            }
        }

        // Single lookup + attr_of probe for the common scalar read path:
        // preserves GNU expr.c:1190 nounset/invisible_p, bare indexed-array
        // element-0 read (niubash#508), and session-env fallback while
        // avoiding redundant HashMap probes and String clones on plain
        // numeric scalars.
        let attrs = self.env_vars.attr_of(name);
        match self.env_vars.get(name) {
            Some(stored) => {
                if stored.is_empty()
                    && attrs.declared_unset
                    && self.env_vars.shell_option_enabled("nounset")
                {
                    self.error_category =
                        Some(super::super::super::ArithmeticErrorCategory::UnboundVariable);
                    super::super::super::record_arith_unbound_name(name.to_string());
                    return None;
                }
                if attrs.array {
                    return match array_value_at(stored, 0) {
                        Some(elem) => self.evaluate_variable_text(name, &elem),
                        None => Some(0),
                    };
                }
                if attrs.assoc {
                    return match assoc_value_at(stored, "0") {
                        Some(elem) => self.evaluate_variable_text(name, &elem),
                        None => Some(0),
                    };
                }
                let trimmed = stored.trim();
                if trimmed.is_empty() {
                    return Some(0);
                }
                if let Some(number) = strlong_leading_zero_octal(trimmed) {
                    return Some(bash_arith(number));
                }
                if !leading_zero_digit_string(trimmed) {
                    if let Ok(number) = trimmed.parse::<i128>() {
                        return Some(bash_arith(number));
                    }
                }
                let owned = stored.clone();
                self.evaluate_variable_text(name, &owned)
            }
            None => {
                let session_val = crate::executor::session_env::active_session_env_var(name);
                if session_val.is_none()
                    && super::super::super::arithmetic_name_is_unbound(name, self.env_vars)
                    && self.env_vars.shell_option_enabled("nounset")
                {
                    self.error_category =
                        Some(super::super::super::ArithmeticErrorCategory::UnboundVariable);
                    super::super::super::record_arith_unbound_name(name.to_string());
                    return None;
                }
                if attrs.array || attrs.assoc {
                    return Some(0);
                }
                match session_val {
                    Some(value) => self.evaluate_variable_text(name, &value),
                    None => Some(0),
                }
            }
        }
    }

    pub(in super::super) fn evaluate_variable_text(
        &mut self,
        resolving_name: &str,
        value: &str,
    ) -> Option<i128> {
        // GNU expr.c:271: same depth-only bound as variable_value —
        // re-entering a name is how convergent self-recursion works.
        if self.resolving.len() >= 1023 {
            self.record_recursion_error(resolving_name);
            return None;
        }

        // GNU expr.c:1241 expr_streval hands the RAW value to subexpr,
        // whose `expression' global is the value verbatim (expr.c:469):
        // evalerror echoes it with only leading blanks skipped
        // (expr.c:1528-1530) and lasttp runs to its end, so a trailing
        // blank is part of both the echoed text and the error token
        // (`A="4 + "; $(( A ))` reports `4 + ' / token `+ '`). The trim
        // below therefore feeds only the empty check and the strlong /
        // plain-decimal shortcuts; the nested parser's input is the
        // value as stored (rubash#3184).
        let trimmed = value.trim();
        if trimmed.is_empty() {
            return Some(0);
        }
        // GNU expr.c:1557 strlong (contract at expr.c:1539: "0nnn ->
        // base 8"): a variable value with a leading zero and only octal
        // digits re-parses octal — `x=010; $((x))` is 8 (rubash#341).
        // `0x` hex and `base#n` forms keep flowing to the nested
        // expression parser below.
        if let Some(number) = strlong_leading_zero_octal(trimmed) {
            return Some(bash_arith(number));
        }
        // rubash#1101: a leading-zero digit string containing 8/9 (`08`,
        // `-08`, `+09`) is NOT decimal — GNU strlong takes the octal arm
        // for every `0nnn` value and evalerrors "value too great for
        // base" (expr.c:1539-1557). The plain-decimal shortcut must not
        // swallow it; let it fall through to the nested expression parser,
        // whose literal reader raises exactly that error (the same path
        // that already handles `08x` / `0x1g` values correctly).
        if !leading_zero_digit_string(trimmed) {
            if let Ok(number) = trimmed.parse::<i128>() {
                return Some(bash_arith(number));
            }
        }

        let mut resolving = self.resolving.clone();
        resolving.push(resolving_name.to_string());
        let mut parser = ConditionalArithParser {
            input: value.as_bytes(),
            pos: 0,
            env_vars: &mut *self.env_vars,
            resolving,
            random_state: self.random_state,
            dynamic_values: self.dynamic_values,
            cells: self.cells,
            error_category: None,
            // Variable-value recursion: the value text reaches subexpr
            // verbatim (expr.c:1241), so a non-empty bracket span there
            // never diagnoses on expansion (rubash#3252).
            expanded_entry: false,
            error: None,
            last_tok_start: 0,
            last_tok_operand: false,
            noeval: 0,
        };
        let value = parser.parse_comma();
        parser.skip_ws();
        let complete = parser.pos == parser.input.len();
        if !complete {
            // GNU expr.c:484-485: the nested frame's subexpr evalerrors on
            // its own trailing input ("in expression") before unwinding.
            parser.record_trailing();
        }
        if let Some(category) = parser.error_category {
            self.error_category = Some(category);
        }
        // GNU expr.c: the nested subexpr frame's evalerror ran through the
        // shared globals — its expression text and lasttp are what the
        // diagnostic prints (expr.c:1241 expr_streval -> subexpr).
        let inner_error = parser.error.take();
        self.adopt_error(inner_error);
        // The nested frame's diagnostics were recorded directly
        // into the shared event log at their production points
        // (rubash#3078).
        if !complete {
            return None;
        }
        value
    }
}
