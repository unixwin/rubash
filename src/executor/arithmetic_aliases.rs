use super::*;
use crate::executor::markers::{DATA_DOLLAR, STORAGE_WORD_PREFIX};

impl Executor {
    pub(in crate::executor) fn reparse_reserved_word_aliases(
        &self,
        source: &str,
    ) -> Option<String> {
        let mut tokens = crate::lexer::tokenize(source);
        let mut changed = false;
        for token in &mut tokens {
            if !matches!(
                token.kind,
                crate::lexer::TokenKind::Word | crate::lexer::TokenKind::Keyword
            ) {
                continue;
            }
            let Some(alias) = self.shell_state.aliases.get(&token.value) else {
                continue;
            };
            let value = alias.value.trim();
            if !matches!(value, "if" | "then" | "elif" | "else" | "fi") {
                continue;
            }
            token.value = value.to_string();
            token.raw = value.to_string();
            changed = true;
        }
        if !changed {
            return None;
        }
        Some(
            tokens
                .iter()
                .filter(|token| token.kind != crate::lexer::TokenKind::Eof)
                .map(|token| token.raw.as_str())
                .collect::<Vec<_>>()
                .join(" "),
        )
    }

    pub(in crate::executor) fn report_arithmetic_error_with_label(
        &self,
        label: &str,
        expression: &str,
        trailing_space: bool,
    ) {
        // GNU expr.c evalerror longjmps only to the innermost evalexp
        // (expr.c:429-445). For `((`/`let`/`[[` that frame belongs to the
        // command itself — expok==0 makes it a status-1 continuation
        // (execute_cmd.c:3940+, let.def, test.c arithcomp), not a command
        // list abort; DISCARD is chosen only by array_expand_index /
        // make_variable_value / word-expansion callers.
        if let Some(record) = crate::executor::arithmetic::take_arith_eval_error() {
            // GNU expr.c:1528 evalerror is internal_error (error_prolog
            // family): the prefix honors gnu_errfmt (rubash#1038). The
            // routing is the fd-2 dispatch (rubash#1127): pre-redirect the
            // bound fd 2 IS the session stderr, so expansion-phase errors
            // still land where GNU's error.c would put them.
            self.arith_diag(&format!(
                "{}{}: {}\n",
                self.error_prefix(),
                label,
                record.render()
            ));
        } else if let Some(token) = arithmetic_division_by_zero_token(expression) {
            self.arith_diag(&format!(
                "{}{}: {expression}: division by 0 (error token is \"{token}\")\n",
                self.error_prefix(),
                label
            ));
        } else if let Some(token) = self.undefined_var_operand_token(expression) {
            // GNU expr.c: when $var expands to empty (undefined variable),
            // the arithmetic evaluator reports "operand expected" with the
            // original $var token (e.g. `jv += $iv` -> token "$iv").
            self.arith_diag(&format!(
                "{}{}: {expression}: arithmetic syntax error: operand expected (error token is \"{token}\")\n",
                self.error_prefix(),
                label
            ));
        } else if let Some(message) = crate::executor::arithmetic::arithmetic_command_error_message(
            expression,
            trailing_space,
        ) {
            self.arith_diag(&format!("{}{}: {message}\n", self.error_prefix(), label));
        }
    }

    /// GNU error.c writes a command's diagnostics to fd 2 *as currently
    /// bound* — the `(( ))`/`let`/`[[ ]]` command's own redirections are
    /// installed in the fd table before it runs, so `((a+=1)) 2>&1`
    /// reports on stdout (rubash#1127). A raw eprintln! here leaks the
    /// diagnostic to the shell's outer stderr. Route through the fd-2
    /// dispatch (the same mechanism expansion diagnostics use, #167).
    pub(in crate::executor) fn arith_diag(&self, text: &str) {
        self.write_diagnostic_fd2(text.as_bytes());
    }

    /// Detect a $var reference in the expression that would expand to empty
    /// because the variable is undefined (not in env_vars or shell variables).
    /// Returns the $var token as it appears in the expression.
    fn undefined_var_operand_token(&self, expression: &str) -> Option<String> {
        let bytes = expression.as_bytes();
        let mut index = 0;
        while index < bytes.len() {
            if bytes[index] == 0x24 && index + 1 < bytes.len() {
                let start = index;
                index += 1;
                let braced = bytes[index] == 0x7b;
                if braced {
                    index += 1;
                }
                let name_start = index;
                while index < bytes.len()
                    && (bytes[index].is_ascii_alphanumeric() || bytes[index] == 0x5f)
                {
                    index += 1;
                }
                if index > name_start {
                    let name = &expression[name_start..index];
                    if braced && index < bytes.len() && bytes[index] == 0x7d {
                        index += 1;
                    }
                    let end = index;
                    let defined = self.dynamic_parameter_value(name).is_some()
                        || self.shell_variable_value(name).is_some()
                        || self.session_env_var_exact(name).is_some();
                    if !defined {
                        return Some(expression[start..end].to_string());
                    }
                }
            } else {
                index += 1;
            }
        }
        None
    }

    pub(in crate::executor) fn report_arithmetic_error(&self, expression: &str) {
        self.report_arithmetic_error_with_label("((", expression, true);
    }

    /// GNU expr.c::evalerror for the raw-captured `(( ))` expression: the
    /// echoed expression skips leading blanks only, and the division-by-0
    /// error token is the real lasttp remainder (trailing blank included),
    /// so no synthesized token space is added. All other diagnostics keep
    /// the established normalized-expression path byte for byte.
    ///
    /// Arithmetic-for loop sections report through the same raw-display
    /// contract: the parser records each section's whitespace-carrying text
    /// (`7++ ` keeps its trailing blank before `))`), and the error token is
    /// the raw suffix, so the caller must not synthesize an extra space.
    /// GNU arrayfunc.c:1353-1391 array_expand_index runs the subscript
    /// through a nested `evalexp`, so when the subscript itself is the
    /// failure, evalerror names the SUBSCRIPT text — no `((`/`let`/`[[`
    /// label prefix (`matrix: a[$x]` prints `$(...): arithmetic syntax
    /// error`, not `((: a[$(...)]`). The evaluator records that text in
    /// __RUBASH_ARITH_SUBSCRIPT_EXPR (lvalue.rs / value.rs).
    fn report_subscript_eval_failure(&self) -> bool {
        let Some(subscript) = self
            .shell_state
            .env_vars
            .get("__RUBASH_ARITH_SUBSCRIPT_EXPR")
        else {
            return false;
        };
        let subscript = subscript.clone();
        self.report_indexed_subscript_error(&subscript);
        true
    }

    pub(in crate::executor) fn report_arithmetic_error_raw_display(&self, raw_display: &str) {
        // GNU expr.c:1190-1216 expr_streval: an unbound variable under
        // `set -u` reports `name: unbound variable` at the trap site and
        // jumps straight out — evalerror never runs, so no second
        // diagnostic may be synthesized from the expression text. The
        // text heuristics below misread a postfix `u++`/`u--` whose
        // operand trapped as a trailing-operator syntax error
        // (rubash#1150: `((u++))` printed both lines).
        if self.shell_state.arithmetic_nounset_error.get() {
            return;
        }
        // rubash#1238: a readonly bind failure already printed its one
        // diagnostic (`name: readonly variable`); GNU emits no evalerror
        // after it, so suppress the synthesized syntax error.
        if self.shell_state.arithmetic_readonly_error.get() {
            return;
        }
        if self.report_subscript_eval_failure() {
            return;
        }
        // Nonfatal: `((` and arithmetic-for sections return status 1 and
        // continue (the evalerror longjmp only reaches the command's own
        // evalexp frame).
        let record_opt = crate::executor::arithmetic::take_arith_eval_error();
        if let Some(record) = record_opt {
            let rendered = record.render();
            self.arith_diag(&format!("{}((: {}\n", self.error_prefix(), rendered));
            return;
        }
        // A fatal NESTED expansion error (`((i<$((1/0))))`) already
        // printed its own diagnostic during expand_arith_string and the
        // evaluation was abandoned before parsing (evalerror); do not
        // synthesize a second message from the raw text.
        if self.shell_state.arithmetic_fatal_error.get()
            || self.shell_state.arithmetic_nonfatal_error.get()
        {
            return;
        }
        let display = raw_display.trim_start_matches([' ', '\t']);
        if let Some(message) =
            crate::executor::arithmetic::arithmetic_command_error_message(display, false)
        {
            self.arith_diag(&format!("{}((: {message}\n", self.error_prefix()));
        }
    }

    pub(in crate::executor) fn report_let_arithmetic_error(&self, expression: &str) {
        // GNU expr.c:1190-1216 expr_streval: the nounset trap already
        // reported the unbound variable and jumped out — no evalerror
        // follows (rubash#1150, `let u++` double-reported).
        if self.shell_state.arithmetic_nounset_error.get() {
            return;
        }
        // rubash#1238: same single-diagnostic rule for readonly binds.
        if self.shell_state.arithmetic_readonly_error.get() {
            return;
        }
        // GNU expr.c: a failed array SUBSCRIPT eval (nested evalexp inside
        // array_expand_index) names the subscript, not the let operand.
        if self.report_subscript_eval_failure() {
            return;
        }
        // GNU let.def: let_builtin passes EXP_EXPANDED to evalexp, so the
        // arithmetic evaluator does NOT expand $var. In GNU expr.c,
        // legal_variable_starter(c) is the CNAMESTART syntax-table test
        // (general.h:117; ISALPHA-gated before bash53-019), so '$' is
        // not a valid operand character. When the evaluator sees '$var'
        // after an operator, it reports "operand expected" with the '$var'
        // token. The recorded evalerror carries that token already; the
        // text scan is the fallback for paths that never reached the parser.
        if crate::executor::arithmetic::peek_arith_eval_error().is_none() {
            if let Some(token) = dollar_var_operand_token(expression) {
                self.arith_diag(&format!(
                    "{}let: {expression}: arithmetic syntax error: operand expected (error token is \"{token}\")\n",
                    self.error_prefix()
                ));
                return;
            }
        }
        self.report_arithmetic_error_with_label("let", expression, true);
    }

    pub(in crate::executor) fn report_conditional_arithmetic_error(&self, expression: &str) {
        if self.report_subscript_eval_failure() {
            return;
        }
        // [[ ]] conditional context: GNU expr.c omits the trailing space
        // in the error token (e.g. "+" not "+ ").
        self.report_arithmetic_error_with_label("[[", expression, false);
    }

    // rubash#3287: returns Err(ExpansionFailure) when THIS command's own
    // expansion failed fatally (a nested `$(( 1/0 ))` inside the body)
    // — GNU's expand_wdesc_error DISCARD (subst.c:4296): the `(( ))`
    // is abandoned with the rest of its line, the script continues on
    // the next line, and the error flags are consumed HERE so they
    // cannot leak into the next command. (A bad substitution instead
    // returns status 1 with the flags cleared — rubash#533 — see the
    // arm below.)
    pub(in crate::executor) fn execute_arithmetic_command(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<i32, ExecuteError> {
        // GNU execute_cmd.c:3904 SET_LINE_NUMBER(arith_command->line):
        // execute_arith_command runs only after the :1141 frame's
        // do_redirections succeeded, so reaching this point is the
        // post-redirect own-line stamp (rubash#3553).
        if !self.error_trap_running {
            self.err_trap_line.set(cmd.line);
        }
        let raw_expression = cmd
            .arithmetic_command
            .as_ref()
            .and_then(|command| command.raw_expression.as_deref());
        let expression = cmd
            .arithmetic_command
            .as_ref()
            .map(|command| command.expression.as_str())
            .or_else(|| cmd.words.get(1).map(String::as_str))
            .unwrap_or_default();
        // GNU execute_cmd.c:3940-3945: if `set -x` is on, print `(( expr ))`
        // before evaluating the arithmetic command. print_cmd.c:986
        // xtrace_print_arith_cmd renders the EXPANDED expression
        // (expand_arith_string output) with its whitespace verbatim,
        // wrapped as `(( <text> ))` — `(( 1 + 1 ))` traces
        // `+ ((  1 + 1  ))`, `((1+1))` traces `+ (( 1+1 ))`. The old call
        // used the arith-for renderer, whose leading-blank trim fits the
        // for-loop sections (their word lists drop the blanks) but eats
        // a plain (( )) body's leading blanks (rubash#1344).
        // arith_display_expand applies the parameter part of
        // expand_arith_string to the raw capture; a command substitution
        // in the body still renders literally here (residual).
        if self.xtrace_enabled() {
            let raw = raw_expression.unwrap_or(expression);
            let display = self.arith_display_expand(raw);
            self.xtrace_print_arith_cmd_raw(&display);
        }
        // GNU parse.y parse_arith_cmd captures the text between `((` and `))`
        // verbatim (whitespace included) and execute_arith_command hands it to
        // evalexp after expand_arith_string. The parser's joined `expression`
        // loses that whitespace (`x ++ = 7 ` keeps the blank before `))` in
        // every GNU diagnostic), so the raw slice is the faithful eval input.
        // GNU execute_arith_command (execute_cmd.c:3937) runs the string
        // through expand_arith_string (param_expand) before evalexp: an
        // unterminated `${` in it is the bad_substitution verdict —
        // `<string>: bad substitution`, status 1, the command discarded
        // while the script continues (rubash#533).
        let eval_input_expr = raw_expression.unwrap_or(expression);
        if crate::executor::arithmetic::expression_has_unterminated_parameter_brace(eval_input_expr)
        {
            // No nonfatal marker here: the `(( ))` command itself reports
            // status 1 and the reader continues (GNU expand_wdesc_error
            // DISCARD at execute_cmd.c:3937's expansion step); a marker
            // would leak into the NEXT command's expansion and discard it.
            if !self.shell_state.arithmetic_expansion_error.replace(true) {
                // GNU subst.c report_error (error_prolog family): honors
                // gnu_errfmt (rubash#1038).
                self.arith_diag(&format!(
                    "{}{eval_input_expr}: bad substitution\n",
                    self.error_prefix()
                ));
            }
            // rubash#3287: consume the record this arm just latched and
            // return the plain status 1 (rubash#533: the command is
            // discarded, the script continues on the next line). An
            // Err(ExpansionFailure) return here regressed #533: the
            // DISCARD arm's same-line skip reads the command's
            // logical_line, which the unterminated `${` continuation
            // scan extends past the failing line, so the NEXT line's
            // commands were skipped too. The status-1 return keeps
            // #533 byte-exact while the flag clear removes the leak
            // (a stale latch would suppress the next command's own
            // arithmetic diagnostics through the print guards).
            self.shell_state.arithmetic_expansion_error.set(false);
            self.shell_state.arithmetic_fatal_error.set(false);
            self.shell_state.arithmetic_nonfatal_error.set(false);
            self.shell_state.arithmetic_nonfatal_errexit.set(false);
            self.exit_code = 1;
            self.command_expansion_failed.set(true);
            return Ok(1);
        }
        self.shell_state.arithmetic_readonly_error.set(false);
        let eval_result = self.eval_arithmetic_command_value(raw_expression.unwrap_or(expression));
        // rubash#3246: a failed nameref bind is non-fatal (GNU
        // expr.c:331-354 — no longjmp on the NULL bind): the diagnostic
        // already drained in evaluation order inside the evaluation
        // above, and the status is the expression value below — the
        // old post-hoc reporter that forced status 1 here is gone.
        match eval_result {
            Some(0) => Ok(1),
            Some(_) => Ok(0),
            None => {
                // GNU expr.c:1528 evalerror echoes the expression with only
                // leading whitespace skipped, and every error token is the
                // raw lasttp remainder to end-of-input (trailing blanks
                // included). execute_arith_command (execute_cmd.c:3937)
                // expands the string before evalexp, so the diagnostic text
                // is the post-expansion expression — `(( 4 ? : $A ))` echoes
                // `4 ? : 7 `. arith_display_expand applies the parameter part
                // of expand_arith_string to the raw capture; the parser's
                // joined `expression` field (which loses token adjacency like
                // `<=`) and literal `$var` text are both wrong here. The
                // expanded evaluator input is the fallback when no raw
                // capture exists, normalized words the last resort.
                if let Some(raw) = raw_expression {
                    let display = self.arith_display_expand(raw);
                    self.report_arithmetic_error_raw_display(&display);
                } else {
                    let eval_input = self.arithmetic_last_eval_input.borrow().clone();
                    if !eval_input.is_empty() {
                        self.report_arithmetic_error_raw_display(&eval_input);
                    } else {
                        self.report_arithmetic_error(expression);
                    }
                }
                if self.shell_state.arithmetic_nounset_error.get() {
                    Ok(127)
                } else if self.shell_state.arithmetic_fatal_error.get() {
                    // rubash#3287: a fatal error raised by a NESTED
                    // expansion inside this `(( ))` — e.g.
                    // `(( x = $(( 1/0 )) ))` — is GNU's expand_wdesc_error
                    // DISCARD (subst.c:10877-10889 + subst.c:4296): the
                    // `(( ))` is abandoned with the rest of its line and
                    // the script continues on the next line. The nested
                    // expansion already printed its diagnostic; the report
                    // above prints nothing further because the fatal flag
                    // suppresses the synthesized line. Consume the whole
                    // error record here: returning a plain status 1 left
                    // the flags standing, and the NEXT command was then
                    // skipped (a following `(( ))` / `let` / `for (( ))`
                    // header bails out early on a set fatal flag) or
                    // discarded (a simple command's abort check).
                    self.shell_state.arithmetic_fatal_error.set(false);
                    self.shell_state.arithmetic_expansion_error.set(false);
                    self.shell_state.arithmetic_nonfatal_error.set(false);
                    self.shell_state.arithmetic_nonfatal_errexit.set(false);
                    self.exit_code = 1;
                    // rubash#439: an expansion error, not a failed
                    // command — no ERR trap.
                    self.command_expansion_failed.set(true);
                    // rubash#1518: the arithmetic evalerror class — the
                    // reader's errexit promotion skips it.
                    self.evalerror_arith_pending.set(true);
                    Err(ExecuteError::ExpansionFailure(1))
                } else if self.shell_state.arithmetic_nonfatal_error.get() {
                    // rubash#4689: non-fatal expansion error (e.g. `${#arr[@]}`
                    // under `set -u`, GNU subst.c:7510-7516 `&expand_wdesc_error`)
                    // abandons the `(( ))` command and the rest of its line with
                    // status 1 without leaking the flag to the next command.
                    self.shell_state.arithmetic_nonfatal_error.set(false);
                    self.shell_state.arithmetic_nonfatal_errexit.set(false);
                    self.shell_state.arithmetic_expansion_error.set(false);
                    self.exit_code = 1;
                    self.command_expansion_failed.set(true);
                    Err(ExecuteError::ExpansionFailure(1))
                } else {
                    Ok(1)
                }
            }
        }
    }

    /// Parameter-level expansion of an arithmetic expression for error display.
    /// GNU's execute_arith_command (execute_cmd.c:3937) runs the raw expression
    /// through expand_arith_string(Q_DOUBLE_QUOTES|Q_ARITH) before evalexp, so a
    /// diagnostic like `(( 4 ? : $A ))` echoes the expanded text (`4 ? : 7 `).
    /// Only `$name`, `${name}`, positional, and special parameters are expanded
    /// here — `$(...)` command substitution and `${name:-...}` operators are left
    /// literal so nothing executes twice (the evaluation already expanded them).
    fn arith_display_expand(&self, expression: &str) -> String {
        if !expression.contains('$') {
            return expression.to_string();
        }
        let mut output = String::with_capacity(expression.len());
        let mut chars = expression.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '[' {
                // GNU subst.c:11107 expand_array_subscript (reached only
                // under Q_ARITH): the subscript is expanded once and every
                // expansion product byte that could restart an expansion or
                // delimit a subscript is backslash-quoted (abstab:
                // `[` `]` `$` `` ` `` `~` `\` `'` `"`). evalexp's error
                // token then echoes the escaped text — `assoc[x\],b\[
                // \$(...)]++`, not the bare product.
                let mut inner = String::new();
                let mut closed = false;
                for inner_ch in chars.by_ref() {
                    if inner_ch == ']' {
                        closed = true;
                        break;
                    }
                    inner.push(inner_ch);
                }
                if !closed {
                    // No terminator: skipsubscript fails and the `[` stays
                    // plain text in evalexp's input (subst.c:11133-11141).
                    output.push('[');
                    output.push_str(&inner);
                    continue;
                }
                let expanded_inner = self.arith_display_expand(&inner);
                output.push('[');
                for inner_ch in expanded_inner.chars() {
                    if matches!(inner_ch, '[' | ']' | '$' | '`' | '~' | '\\' | '\'' | '"') {
                        output.push('\\');
                    }
                    output.push(inner_ch);
                }
                output.push(']');
                continue;
            }
            if ch != '$' {
                output.push(ch);
                continue;
            }
            let lookup = |name: &str| -> Option<String> {
                self.dynamic_parameter_value(name)
                    .or_else(|| self.shell_variable_value(name))
                    .or_else(|| self.session_env_var_exact(name))
            };
            match chars.peek().copied() {
                Some('{') => {
                    chars.next();
                    let (name, _terminated) = collect_braced_parameter_body(&mut chars);
                    // Only a plain `${name}` is expanded for display; operators
                    // like `${x:-word}` stay literal (rare inside failing arith).
                    if is_shell_name(&name) {
                        if let Some(value) = lookup(&name) {
                            output.push_str(&value);
                        }
                    } else {
                        output.push_str("${");
                        output.push_str(&name);
                        output.push('}');
                    }
                }
                Some('?') => {
                    chars.next();
                    output.push_str(&self.exit_code.to_string());
                }
                Some('$') => {
                    chars.next();
                    output.push_str(&self.shell_pid_value().to_string());
                }
                Some('!') => {
                    chars.next();
                    output.push_str(&self.last_background_pid_value());
                }
                Some('@') | Some('*') => {
                    chars.next();
                    output.push_str(&self.shell_state.positional_window().join(" "));
                }
                Some('#') => {
                    chars.next();
                    output.push_str(&self.shell_state.positional_window().len().to_string());
                }
                Some('-') => {
                    chars.next();
                    output.push_str(&self.shell_option_flags());
                }
                Some(first) if first.is_ascii_digit() => {
                    chars.next();
                    let index = first.to_digit(10).unwrap_or(0) as usize;
                    if index == 0 {
                        output.push_str(&self.script_name_value());
                    } else {
                        output.push_str(
                            self.shell_state
                                .positional_window()
                                .get(index - 1)
                                .map(String::as_str)
                                .unwrap_or(""),
                        );
                    }
                }
                Some(first) if is_shell_name_start(first) => {
                    let mut name = String::new();
                    while let Some(name_ch) = chars.peek().copied() {
                        if !is_shell_name_char(name_ch) {
                            break;
                        }
                        chars.next();
                        name.push(name_ch);
                    }
                    if let Some(value) = lookup(&name) {
                        output.push_str(&value);
                    }
                }
                Some(_) => output.push('$'),
                None => output.push('$'),
            }
        }
        output
    }

    pub(in crate::executor) fn execute_let(&mut self, expressions: &[String]) -> i32 {
        self.shell_state.arithmetic_readonly_error.set(false);
        // GNU let.def:85: a leading `--` argument is skipped (ISOPTION),
        // so `let -- 'expr'` evaluates expr, not `--` as an operand.
        let expressions = if expressions.first().map(String::as_str) == Some("--") {
            &expressions[1..]
        } else {
            expressions
        };
        if expressions.is_empty() {
            // GNU execute_cmd.c: the diagnostic goes to the shell's
            // CURRENTLY BOUND fd 2 (redir.c) — an enclosing
            // `exec 2>/dev/null` contains it (rubash#218/#222-era leak).
            // builtins/let.def: the message is a full line — the trailing
            // newline is part of it (rubash#1242: the missing '\n' glued
            // the next prompt/diagnostic onto the same line).
            let _ = self.write_default_stderr(
                format!("{}let: expression expected\n", self.diagnostic_prefix()).as_bytes(),
            );
            return 1;
        }

        let mut value = None;
        let mut index = 0;
        while index < expressions.len() {
            // W_ARRAYREF (in-band ARRAYREF_FLAG) is a no-op for let — GNU
            // marks `let a[k]` operands but let.def never consults it.
            let raw = crate::builtins::arrayref::take_arrayref_flag(&expressions[index]).1;
            let expression: std::borrow::Cow<'_, str> = if raw.contains(COMPOUND_ASSIGNMENT_MARKER)
            {
                let mut joined = raw.to_string();
                if expressions
                    .get(index + 1)
                    .is_some_and(|word| arithmetic_assignment_suffix(word))
                {
                    joined.push_str(&expressions[index + 1]);
                    index += 1;
                }
                std::borrow::Cow::Owned(arithmetic_expression_arg(&joined))
            } else {
                std::borrow::Cow::Borrowed(raw)
            };
            // GNU let.def:102 evalexp(arg, EXP_EXPANDED): the operand was
            // word-expanded once already — top-level `$name`/`$(...)` is
            // readtok junk ("operand expected"), never re-expanded. Indexed
            // subscripts still expand inside array_expand_index unless
            // `shopt -s array_expand_once` (expr.c:1171 AV_NOEXPAND);
            // eval handles that internally.
            value = if let Some(fast_val) = self.fast_eval_let_expression(&expression) {
                Some(i128::from(fast_val))
            } else {
                self.eval_arithmetic_command_value_no_expand(&expression)
            };
            if value.is_none() {
                self.report_let_arithmetic_error(&expression);
                return 1;
            }
            // rubash#3246: a failed nameref bind is non-fatal — the
            // diagnostic already drained in evaluation order inside
            // the evaluation above, and later operands still evaluate
            // (GNU let.def:102 evalexp keeps going); the status is the
            // last operand's value below.
            index += 1;
        }
        match value {
            Some(0) | None => 1,
            Some(_) => 0,
        }
    }

    /// Zero-allocation fast path for common `let` expressions operating on
    /// existing plain decimal scalar variables:
    /// - `var++`, `++var`, `var--`, `--var`
    /// - `var += rhs`, `var -= rhs`, `var *= rhs`
    /// - `var = rhs`, `var = a + b`, `var = a - b`, `var = a * b`, `var = a / b`, `var = a % b`
    ///
    /// Returns `None` on any special/dynamic/session-env/readonly/nameref/array/
    /// case-converting/unset variable, `allexport` mode, non-decimal value,
    /// overflow, division by zero, or compound expression so the full
    /// `eval_arithmetic_command_value_no_expand` path handles it identically.
    fn fast_eval_let_expression(&mut self, expression: &str) -> Option<i64> {
        let trimmed = expression.trim_matches(|c: char| c.is_ascii_whitespace());
        if trimmed.is_empty() || self.shell_state.env_vars.shell_option_enabled("allexport") {
            return None;
        }

        // 1. Pre/post increment & decrement: `var++`, `var--`, `++var`, `--var`.
        if let Some(name) = trimmed.strip_suffix("++") {
            let name = name.trim_matches(|c: char| c.is_ascii_whitespace());
            let old = self.fast_let_read_mutable_scalar_i64(name)?;
            let next = old.checked_add(1)?;
            self.fast_let_write_existing_scalar_i64(name, next)?;
            return Some(old);
        }
        if let Some(name) = trimmed.strip_suffix("--") {
            let name = name.trim_matches(|c: char| c.is_ascii_whitespace());
            let old = self.fast_let_read_mutable_scalar_i64(name)?;
            let next = old.checked_sub(1)?;
            self.fast_let_write_existing_scalar_i64(name, next)?;
            return Some(old);
        }
        if let Some(name) = trimmed.strip_prefix("++") {
            let name = name.trim_matches(|c: char| c.is_ascii_whitespace());
            let old = self.fast_let_read_mutable_scalar_i64(name)?;
            let next = old.checked_add(1)?;
            self.fast_let_write_existing_scalar_i64(name, next)?;
            return Some(next);
        }
        if let Some(name) = trimmed.strip_prefix("--") {
            let name = name.trim_matches(|c: char| c.is_ascii_whitespace());
            let old = self.fast_let_read_mutable_scalar_i64(name)?;
            let next = old.checked_sub(1)?;
            self.fast_let_write_existing_scalar_i64(name, next)?;
            return Some(next);
        }

        // 2. Assignment & compound assignment: `lhs = rhs`, `lhs += rhs`, `lhs -= rhs`, `lhs *= rhs`.
        if let Some(eq_idx) = trimmed.as_bytes().iter().position(|&b| b == b'=') {
            let bytes = trimmed.as_bytes();
            if bytes.get(eq_idx + 1) == Some(&b'=') {
                return None;
            }
            if eq_idx == 0 {
                return None;
            }
            let prev = bytes[eq_idx - 1];
            let (lhs_raw, assign_op) = match prev {
                b'+' | b'-' | b'*' => (&trimmed[..eq_idx - 1], Some(prev)),
                b'!' | b'<' | b'>' | b'/' | b'%' | b'&' | b'|' | b'^' => return None,
                _ => (&trimmed[..eq_idx], None),
            };
            let lhs = lhs_raw.trim_matches(|c: char| c.is_ascii_whitespace());
            let rhs_raw = &trimmed[eq_idx + 1..];
            let rhs_val = self.fast_let_eval_simple_rhs(rhs_raw)?;
            let next = match assign_op {
                None => {
                    self.fast_let_check_mutable_scalar_target(lhs)?;
                    rhs_val
                }
                Some(b'+') => self
                    .fast_let_read_mutable_scalar_i64(lhs)?
                    .checked_add(rhs_val)?,
                Some(b'-') => self
                    .fast_let_read_mutable_scalar_i64(lhs)?
                    .checked_sub(rhs_val)?,
                Some(b'*') => self
                    .fast_let_read_mutable_scalar_i64(lhs)?
                    .checked_mul(rhs_val)?,
                _ => return None,
            };
            self.fast_let_write_existing_scalar_i64(lhs, next)?;
            return Some(next);
        }

        None
    }

    fn fast_let_parse_plain_i64(raw: &str) -> Option<i64> {
        let text = raw.trim_matches(|c: char| c.is_ascii_whitespace());
        if text.is_empty() {
            return None;
        }
        let digits = text
            .strip_prefix('-')
            .or_else(|| text.strip_prefix('+'))
            .unwrap_or(text);
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        if digits.len() > 1 && digits.starts_with('0') {
            return None;
        }
        text.parse::<i64>().ok()
    }

    fn fast_let_is_plain_scalar_name(&self, name: &str) -> bool {
        if !is_shell_name(name)
            || matches!(
                name,
                "IGNOREEOF"
                    | "ignoreeof"
                    | "SECONDS"
                    | "RANDOM"
                    | "SRANDOM"
                    | "BASHPID"
                    | "BASH_SUBSHELL"
                    | "FUNCNAME"
                    | "LINENO"
                    | "BASH_COMMAND"
                    | "BASH_ARGC"
                    | "BASH_ARGV"
                    | "BASH_LINENO"
                    | "BASH_SOURCE"
                    | "PIPESTATUS"
                    | "GLOBIGNORE"
                    | "EPOCHSECONDS"
                    | "EPOCHREALTIME"
                    | "OPTIND"
            )
            || shell_assignment_needs_session_env(name)
        {
            return false;
        }
        let env = &self.shell_state.env_vars;
        let attrs = env.attr_of(name);
        !attrs.readonly
            && !attrs.nameref
            && !attrs.array
            && !attrs.assoc
            && !attrs.declared_unset
            && !attrs.lowercase
            && !attrs.uppercase
            && !is_marked_var(env, CAPCASE_VARS, name)
    }

    fn fast_let_check_mutable_scalar_target(&self, name: &str) -> Option<()> {
        if !self.fast_let_is_plain_scalar_name(name) {
            return None;
        }
        match self.shell_state.variables.get(name) {
            Some(v) if !v.readonly && matches!(v.value, crate::shell::ShellValue::Scalar(_)) => {
                if self
                    .shell_state
                    .env_vars
                    .get(name)
                    .is_some_and(|s| !s.starts_with(STORAGE_WORD_PREFIX))
                {
                    Some(())
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    fn fast_let_read_mutable_scalar_i64(&self, name: &str) -> Option<i64> {
        self.fast_let_check_mutable_scalar_target(name)?;
        let raw = self.shell_state.env_vars.get(name)?;
        Self::fast_let_parse_plain_i64(raw)
    }

    fn fast_let_read_atom_i64(&self, raw: &str) -> Option<i64> {
        if let Some(n) = Self::fast_let_parse_plain_i64(raw) {
            return Some(n);
        }
        let name = raw.trim_matches(|c: char| c.is_ascii_whitespace());
        if !self.fast_let_is_plain_scalar_name(name) {
            return None;
        }
        let stored = self.shell_state.env_vars.get(name)?;
        if stored.starts_with(STORAGE_WORD_PREFIX) {
            return None;
        }
        Self::fast_let_parse_plain_i64(stored)
    }

    fn fast_let_eval_simple_rhs(&self, raw: &str) -> Option<i64> {
        if let Some(n) = self.fast_let_read_atom_i64(raw) {
            return Some(n);
        }
        let trimmed = raw.trim_matches(|c: char| c.is_ascii_whitespace());
        let bytes = trimmed.as_bytes();
        if bytes.len() < 3 {
            return None;
        }
        let op_idx =
            bytes.iter().enumerate().skip(1).find_map(|(idx, &b)| {
                matches!(b, b'+' | b'-' | b'*' | b'/' | b'%').then_some(idx)
            })?;
        let op = bytes[op_idx];
        let lhs = &trimmed[..op_idx];
        let rhs = &trimmed[op_idx + 1..];
        if rhs
            .as_bytes()
            .first()
            .is_none_or(|b| matches!(b, b'+' | b'-' | b'*' | b'/' | b'%' | b'='))
        {
            return None;
        }
        let a = self.fast_let_read_atom_i64(lhs)?;
        let b = self.fast_let_read_atom_i64(rhs)?;
        match op {
            b'+' => a.checked_add(b),
            b'-' => a.checked_sub(b),
            b'*' => a.checked_mul(b),
            b'/' => {
                if b == 0 {
                    None
                } else {
                    a.checked_div(b)
                }
            }
            b'%' => {
                if b == 0 {
                    None
                } else {
                    a.checked_rem(b)
                }
            }
            _ => None,
        }
    }

    fn fast_let_write_existing_scalar_i64(&mut self, name: &str, value: i64) -> Option<()> {
        use std::fmt::Write as _;
        match self.shell_state.variables.get_mut(name) {
            Some(v) => {
                if v.readonly {
                    return None;
                }
                match &mut v.value {
                    crate::shell::ShellValue::Scalar(cur) => {
                        cur.clear();
                        let _ = write!(cur, "{value}");
                    }
                    _ => return None,
                }
            }
            None => return None,
        }
        if let Some(ecur) = self.shell_state.env_vars.get_mut(name) {
            ecur.clear();
            let _ = write!(ecur, "{value}");
            Some(())
        } else {
            None
        }
    }

    pub(crate) fn expand_aliases(&self, words: &[String]) -> Vec<String> {
        if !self.alias_expansion_enabled() || self.alias_streamed() {
            return words.to_vec();
        }

        let mut expanded = Vec::new();
        let mut expand_next = true;

        for word in words {
            if expand_next {
                let mut seen = Vec::new();
                let (mut alias_words, alias_expand_next) = self.expand_alias_word(word, &mut seen);
                if alias_words.is_empty() && !self.shell_state.aliases.contains_key(word) {
                    expanded.push(word.clone());
                } else {
                    expanded.append(&mut alias_words);
                }
                expand_next = alias_expand_next;
            } else {
                expanded.push(word.clone());
                expand_next = false;
            }
        }

        expanded
    }

    /// Alias expansion that honours quote state: Bash never expands an alias
    /// whose word is quoted (`'hi'`, `"hi"` stay literal). `raws` carries the
    /// per-word raw text from word metadata so the caller can distinguish
    /// `hi` from `'hi'` after quote removal.
    pub(in crate::executor) fn expand_aliases_with_raw(
        &self,
        words: &[String],
        raws: &[Option<&str>],
    ) -> Vec<String> {
        if !self.alias_expansion_enabled() || self.alias_streamed() {
            self.alias_introduced_words.set(0);
            return words.to_vec();
        }

        let mut expanded = Vec::new();
        let mut expand_next = true;
        // parse.y push_string: words emitted by alias VALUES are the only
        // alias-introduced syntax; the first original word that is not
        // itself an alias ends that region (command position moves on).
        let mut introduced = 0_usize;

        for (index, word) in words.iter().enumerate() {
            let raw = raws.get(index).copied().flatten();
            if expand_next && !raw_word_suppresses_alias_expansion(raw) {
                let mut seen = Vec::new();
                let (mut alias_words, alias_expand_next) = self.expand_alias_word(word, &mut seen);
                // The word came from an alias VALUE only when the table has
                // it and the expansion replaced it (expand_alias_word passes
                // non-aliases and suppressed aliases through verbatim).
                let replaced_by_alias = self.shell_state.aliases.contains_key(word)
                    && !(alias_words.len() == 1 && alias_words[0] == *word);
                if replaced_by_alias {
                    introduced += alias_words.len();
                    expanded.append(&mut alias_words);
                    expand_next = alias_expand_next;
                } else {
                    expanded.push(word.clone());
                    expand_next = false;
                }
            } else {
                expanded.push(word.clone());
                expand_next = false;
            }
        }
        self.alias_introduced_words.set(introduced);

        expanded
    }

    pub(in crate::executor) fn expand_aliases_preserving_reserved(
        &self,
        words: &[String],
    ) -> Vec<String> {
        if !self.alias_expansion_enabled() || self.alias_streamed() {
            return words.to_vec();
        }

        // TODO(parse.y/alias.c): In POSIX mode Bash does not alias reserved
        // words. This keeps just enough parser-state awareness for alias7.sub.
        let mut expanded = Vec::new();
        let mut expand_next = true;

        for word in words {
            if expand_next && !is_reserved_word(word) {
                let mut seen = Vec::new();
                let (mut alias_words, alias_expand_next) = self.expand_alias_word(word, &mut seen);
                expanded.append(&mut alias_words);
                expand_next = alias_expand_next;
            } else {
                expanded.push(word.clone());
                expand_next = false;
            }
        }

        expanded
    }

    /// GNU parse.y alias_expand_token + push_string over a fresh parser
    /// input (command-substitution body, eval string, trap action): the
    /// whole input is re-read as one token stream, so command-position
    /// words expand against the alias table live NOW — an alias defined
    /// inside the input is not yet visible to it (GNU parses the whole
    /// string before executing: `eval 'alias echo="echo a"; echo b'`
    /// prints `b`, `$(alias echo="echo a"; echo b)` captures `b`).
    ///
    /// This replaces the earlier first-word-only splice: a body like
    /// `x | y` expands both command positions, a trailing-blank alias
    /// chains through AL_EXPANDNEXT, and a self-referencing alias does
    /// not re-expand inside its own pushed text (AL_BEINGEXPANDED), all
    /// handled by lexer::expand_aliases_in_source. The executor-level
    /// word expanders are suppressed for the parsed result via
    /// __RUBASH_ALIAS_STREAMED so nothing expands a second time.
    pub(in crate::executor) fn comsub_body_alias_splice(&self, source: &str) -> String {
        self.comsub_body_alias_splice_marked(source).0
    }

    /// `comsub_body_alias_splice` plus expansion-introduced newline byte
    /// offsets for the spliced body and any nested comsub bodies
    /// (rubash#3838).
    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    pub(in crate::executor) fn comsub_body_alias_splice_marked(
        &self,
        source: &str,
    ) -> (String, Vec<usize>, Vec<(String, Vec<usize>)>) {
        if !(self.alias_expansion_enabled() || self.posix_mode_enabled())
            || self.shell_state.aliases.is_empty()
        {
            return (source.to_string(), Vec::new(), Vec::new());
        }
        let lookup = |word: &str| {
            self.shell_state
                .aliases
                .get(word)
                .map(|alias| (alias.value.replace(DATA_DOLLAR, "$"), alias.expand_next))
        };
        // parse.y:4526-4533 parse_comsub: inside the comsub body the
        // reader runs with expand_aliases = posixly_correct — when that is
        // the live leg, read_token_word's posix reserved-word-first order
        // (parse.y:5751-5769) applies to the body too (rubash#414).
        crate::lexer::expand_aliases_in_source_marked_with_comsubs(
            source,
            &lookup as &crate::lexer::AliasLookup<'_>,
            self.posix_mode_enabled(),
        )
    }

    /// `comsub_body_alias_splice` for a body extracted from input the
    /// grouped driver already ran through expand_aliases_in_source
    /// (__RUBASH_ALIAS_STREAMED): its `$(` bodies were spliced there, so a
    /// second pass would fire self-referential aliases again (`let` →
    /// `let --` → `let -- --`; AL_BEINGEXPANDED, parse.y:3259). Eval
    /// strings and trap actions are fresh input streams — their callers
    /// use `comsub_body_alias_splice` directly.
    pub(in crate::executor) fn comsub_body_alias_splice_extracted(&self, source: &str) -> String {
        self.comsub_body_alias_splice_extracted_marked(source).0
    }

    /// `comsub_body_alias_splice_extracted` plus expansion-introduced
    /// newline byte offsets (looked up from the pre-pass map when
    /// already streamed, or computed live for unstreamed/backtick
    /// bodies, rubash#3838).
    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    pub(in crate::executor) fn comsub_body_alias_splice_extracted_marked(
        &self,
        source: &str,
    ) -> (String, Vec<usize>, Vec<(String, Vec<usize>)>) {
        // The stream-level pass splices `$(` bodies only (its walkers skip
        // backquote units), so a backquote body is still unexpanded.
        if self.alias_streamed() && !self.backtick_body_diagnostic.get() {
            let marks = self
                .shell_state
                .comsub_alias_newlines
                .get(source)
                .cloned()
                .unwrap_or_default();
            (source.to_string(), marks, Vec::new())
        } else {
            self.comsub_body_alias_splice_marked(source)
        }
    }

    pub(in crate::executor) fn execute_parser_level_alias(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<bool, ExecuteError> {
        if !self.alias_expansion_enabled() || self.alias_streamed() {
            return Ok(false);
        }

        // TODO(parse.y/alias.c): GNU Bash pushes alias text back into the
        // parser input stream (`alias_expand_token` + `push_string`). This
        // reparses complex alias values at command position so aliases that
        // introduce `;`, newlines, or redirections behave closer to Bash until
        // Rubash has a real parser input stack.
        let Some(word) = cmd.words.first() else {
            return Ok(false);
        };

        if self
            .shell_state
            .expanding_aliases
            .iter()
            .any(|alias| alias == word)
        {
            return Ok(false);
        }

        // Bash never expands a quoted or backslash-escaped word as an alias
        // (`'hi'`, `"hi"`, `\hi`).
        let word_is_quoted = cmd
            .word_metadata
            .first()
            .map(|metadata| raw_word_suppresses_alias_expansion(Some(&metadata.raw)))
            .unwrap_or(false);
        if word_is_quoted {
            return Ok(false);
        }

        let Some(alias) = self.shell_state.aliases.get(word).cloned() else {
            return Ok(false);
        };

        if !needs_parser_level_alias_expansion(&alias.value) {
            return Ok(false);
        }

        let mut source = alias.value.replace(DATA_DOLLAR, "$");
        if !cmd.words[1..].is_empty()
            && (has_unclosed_quote(&alias.value)
                || (!source.ends_with(' ') && !source.ends_with('\t')))
        {
            source.push(' ');
        }
        source.push_str(&cmd.words[1..].join(" "));

        self.shell_state.expanding_aliases.push(word.clone());
        let tokens = crate::lexer::tokenize_with_options(
            &source,
            crate::lexer::TokenizeOptions {
                input_origin: crate::lexer::InputOrigin::AliasReplacementDeferredHeredoc,
                ..Default::default()
            },
        );
        let ast = crate::parser::parse(&tokens);
        let result = self.execute_ast(&ast);
        self.shell_state.expanding_aliases.pop();
        result.map(|_| true)
    }

    pub(in crate::executor) fn alias_parser_source(
        &self,
        word: &str,
        rest: &[String],
    ) -> Option<String> {
        let mut seen = Vec::new();
        let mut source = self.alias_parser_source_inner(word, rest, &mut seen)?;
        while let Some((first, remainder)) = split_first_shell_word(&source) {
            let remainder = remainder.to_string();
            if seen.iter().any(|seen_word| seen_word == &first) {
                break;
            }
            let Some(expanded) = self.alias_parser_source_inner(&first, &[], &mut seen) else {
                break;
            };
            source = expanded;
            if !remainder.is_empty() {
                if !source.ends_with(' ') && !source.ends_with('\t') && !source.ends_with('\n') {
                    source.push('\n');
                }
                source.push_str(&remainder);
            }
        }
        Some(source)
    }

    pub(in crate::executor) fn alias_parser_source_inner(
        &self,
        word: &str,
        rest: &[String],
        seen: &mut Vec<String>,
    ) -> Option<String> {
        if seen.iter().any(|seen_word| seen_word == word) {
            return None;
        }
        let alias = self.shell_state.aliases.get(word)?;
        if !needs_parser_level_alias_expansion(&alias.value)
            && !matches!(alias.value.trim(), "if" | "then" | "elif" | "else" | "fi")
        {
            return None;
        }

        seen.push(word.to_string());
        let mut source = alias.value.replace(DATA_DOLLAR, "$");
        if !rest.is_empty()
            && (has_unclosed_quote(&alias.value)
                || (!source.ends_with(' ') && !source.ends_with('\t')))
        {
            source.push(' ');
        }
        source.push_str(&rest.join(" "));
        Some(source)
    }

    pub(in crate::executor) fn expand_alias_word(
        &self,
        word: &str,
        seen: &mut Vec<String>,
    ) -> (Vec<String>, bool) {
        // TODO(alias.c/alias.h/parse.y): Bash marks AL_BEINGEXPANDED in
        // parse.y::alias_expand_token and re-reads parser input. This executor-level
        // approximation preserves AL_EXPANDNEXT and recursion suppression, but it
        // cannot make redirections or compound commands introduced by aliases parse
        // exactly like GNU Bash yet.
        if seen.iter().any(|seen_word| seen_word == word) {
            return (vec![word.to_string()], false);
        }

        let Some(alias) = self.shell_state.aliases.get(word) else {
            return (vec![word.to_string()], false);
        };

        // Bash expands aliases while reading a line. An alias defined earlier
        // on the same physical line is therefore not visible to later tokens
        // on that line; the executor otherwise sees the mutation immediately.
        if self.alias_defined_on_current_line(word)
            && !needs_parser_level_alias_expansion(&alias.value)
            && !alias_value_starts_reserved_word(&alias.value)
        {
            return (vec![word.to_string()], false);
        }

        if alias.value.is_empty() {
            return (Vec::new(), false);
        }

        seen.push(word.to_string());
        // GNU parse.y: alias value is pushed back into the parser input and
        // re-tokenized. split_whitespace() would break command substitutions
        // (`echo $(echo $DATE)` → `["echo", "$(echo", "$DATE)"]`); use the
        // shell word splitter that respects `$(...)`, backticks, and quotes
        // (comsub6.sub: `alias foo='echo $(echo $DATE)'` → `foo` prints the
        // date, not `$(echo $DATE)`). Alias values store `$` as \x1f, so
        // restore it before splitting.
        let alias_value = alias.value.replace(DATA_DOLLAR, "$");
        let mut parts = super::alias_helpers::split_shell_words(&alias_value);

        if let Some(first) = parts.first().cloned() {
            let (mut first_expanded, nested_expand_next) = self.expand_alias_word(&first, seen);
            parts.remove(0);
            first_expanded.extend(parts);
            // TODO(alias.c/parse.y): Bash preserves AL_EXPANDNEXT through
            // chained alias expansion. This approximates that propagation for
            // nested aliases like `a2=a1`, `a1='echo '`.
            (first_expanded, alias.expand_next || nested_expand_next)
        } else {
            (Vec::new(), alias.expand_next)
        }
    }

    fn alias_defined_on_current_line(&self, word: &str) -> bool {
        let Some(current_line) = self
            .shell_state
            .env_vars
            .get("__RUBASH_CURRENT_LINE")
            .and_then(|line| line.parse::<usize>().ok())
        else {
            return false;
        };
        let key = format!("__RUBASH_ALIAS_LINE_{word}");
        if self
            .shell_state
            .env_vars
            .get(&key)
            .and_then(|line| line.parse::<usize>().ok())
            != Some(current_line)
        {
            return false;
        }
        // rubash#817: the physical line alone misfires across nested read
        // units — a definition recorded by a `source`d file (renumbered
        // from 1 per file) or an `eval` string (caller_line + i - 1)
        // collides with the sourcer's own later physical lines, and GNU
        // expands there: the rule is same-READ, not same-line (parse.y
        // expands an alias only for tokens read after the definition in
        // the same input stream). Suppress only when the executing
        // generation matches the definition's; sibling units never share
        // a value (monotonic ceiling), and a marker predating the
        // generation field reads as generation 0 — the top level's own.
        let gen_key = format!("__RUBASH_ALIAS_GEN_{word}");
        let defined_generation = self
            .shell_state
            .env_vars
            .get(&gen_key)
            .and_then(|generation| generation.parse::<usize>().ok())
            .unwrap_or(0);
        defined_generation == self.shell_state.read_generation
    }
}

/// Detect ANY $var reference in the expression (defined or undefined).
/// Used for let context where GNU expr.c does not expand $var and treats
/// '$' as an invalid operand character, reporting "operand expected".
fn dollar_var_operand_token(expression: &str) -> Option<String> {
    let bytes = expression.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == 0x24 && index + 1 < bytes.len() {
            let start = index;
            index += 1;
            let braced = bytes[index] == 0x7b;
            if braced {
                index += 1;
            }
            let name_start = index;
            while index < bytes.len()
                && (bytes[index].is_ascii_alphanumeric() || bytes[index] == 0x5f)
            {
                index += 1;
            }
            if index > name_start {
                if braced && index < bytes.len() && bytes[index] == 0x7d {
                    index += 1;
                }
                // GNU expr.c::readtok skips trailing whitespace after the
                // token, and lasttp points at the start of the token. The
                // error token includes trailing whitespace (e.g. "$iv " for
                // `jv += $iv `). Include trailing spaces/tabs.
                while index < bytes.len() && (bytes[index] == b' ' || bytes[index] == b'\t') {
                    index += 1;
                }
                let end = index;
                return Some(expression[start..end].to_string());
            }
        } else {
            index += 1;
        }
    }
    None
}

fn alias_value_starts_reserved_word(value: &str) -> bool {
    matches!(
        value.split_whitespace().next(),
        Some(
            "if" | "case"
                | "for"
                | "while"
                | "until"
                | "select"
                | "function"
                | "!"
                | "("
                | "{"
                | "then"
                | "elif"
                | "else"
                | "fi"
                | "do"
                | "done"
                | "in"
                | "esac"
                | "coproc",
        )
    )
}

/// Bash suppresses alias expansion for both quoted command words (`'hi'`,
/// `"hi"`) and unquoted leading-backslash escapes (`\hi`, rubash#4684).
/// `raw_word_is_quoted` only checks quote delimiters, so direct-AST execution
/// (which does not set `__RUBASH_ALIAS_STREAMED`) must also check for a
/// leading unquoted backslash on the raw command word.
fn raw_word_suppresses_alias_expansion(raw: Option<&str>) -> bool {
    crate::executor::command_prepare::raw_word_is_quoted(raw)
        || raw.is_some_and(|raw| raw.starts_with('\\'))
}
