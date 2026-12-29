use super::*;

/// Faithful port of GNU bash-5.2 `test.c` (`posixtest`/`two_arguments`/
/// `three_arguments`/`term`/`expr`/`or`/`and` plus the leftover-argument
/// checks in `test_command`). The baseline is WSL GNU bash 5.2.21, whose
/// parser differs from bash-5.3 (5.2: term parens always re-enter expr();
/// posixtest 0/1/2/(..) cases discard leftovers via pos=argc; `-t` with a
/// non-numeric operand is FALSE; `!` in two_arguments does not advance
/// pos). Malformed expressions report GNU's specific diagnostics
/// (`unary operator expected`, ``syntax error: `-ne' unexpected``,
/// `too many arguments`, ```)' expected``, ...) instead of a generic
/// `syntax error`.
pub(super) struct TestParser<'a> {
    pub(super) args: &'a [&'a str],
    pub(super) pos: usize,
    pub(super) bracket: bool,
    pub(super) env_vars: &'a crate::shell::var_table::VarTable,
    pub(super) positional_count: usize,
}

impl TestParser<'_> {
    /// 5.2 test.c counts `argc` including the command word (`test`/`[`), and
    /// `pos` starts at 1 (past it), so argc = args.len() + 1 and argv[argc]
    /// is one past the end (NULL in C).
    pub(super) fn argc(&self) -> usize {
        self.args.len() + 1
    }

    /// argv[i] in 5.2 terms: argv[0] is the command word, argv[i] = args[i-1].
    fn argv(&self, i: usize) -> Option<&str> {
        if i == 0 {
            Some("test")
        } else if i - 1 < self.args.len() {
            Some(self.args[i - 1])
        } else {
            None
        }
    }

    /// The current token (argv[pos]); only valid while pos < argc.
    pub(super) fn cur(&self) -> &str {
        self.args[self.pos - 1]
    }

    /// GNU `advance(f)`: `++pos`; if `f` and we moved past the end, report
    /// `argument expected`.
    fn advance(&mut self, check: bool) -> Result<(), String> {
        self.pos += 1;
        if check && self.pos >= self.argc() {
            return Err("argument expected".to_string());
        }
        Ok(())
    }

    /// 5.2 `posixtest()`: dispatch on the number of real arguments
    /// (`argc - 1`); the 0/1/2 and `(...)` cases discard any leftovers by
    /// setting pos = argc.
    pub(super) fn posixtest(&mut self) -> Result<bool, String> {
        match self.argc() - 1 {
            0 => {
                self.pos = self.argc();
                Ok(false)
            }
            1 => {
                let value = !self.argv(1).unwrap_or("").is_empty();
                self.pos = self.argc();
                Ok(value)
            }
            2 => {
                let value = self.two_arguments()?;
                self.pos = self.argc();
                Ok(value)
            }
            3 => self.three_arguments(),
            4 => {
                if self.cur() == "!" {
                    self.advance(true)?;
                    let value = self.three_arguments()?;
                    Ok(!value)
                } else if self.cur() == "(" && self.argv(self.argc() - 1) == Some(")") {
                    self.advance(true)?;
                    let value = self.two_arguments()?;
                    self.pos = self.argc();
                    Ok(value)
                } else {
                    self.expr()
                }
            }
            _ => self.expr(),
        }
    }

    /// 5.3 `posixtest(nargs)` called from `term()` for parenthesized
    /// sub-expressions with ≤4 arguments (test.c:287-296,
    /// `shell_compatibility_level > 52`).  Unlike the top-level
    /// `posixtest()`, this dispatches on `nargs` and adjusts `pos` to
    /// point at the closing `)` after evaluation, so the caller can
    /// verify and consume it.
    fn posixtest_nargs(&mut self, nargs: usize) -> Result<bool, String> {
        let close_pos = self.pos + nargs;
        match nargs {
            0 => Ok(false),
            1 => {
                let value = !self.cur().is_empty();
                self.pos = close_pos;
                Ok(value)
            }
            2 => {
                let value = self.two_arguments()?;
                self.pos = close_pos;
                Ok(value)
            }
            3 => {
                let value = self.three_arguments()?;
                self.pos = close_pos;
                Ok(value)
            }
            4 => {
                if self.cur() == "!" {
                    self.advance(true)?;
                    let value = self.three_arguments()?;
                    self.pos = close_pos;
                    Ok(!value)
                } else if self.cur() == "(" && self.argv(self.pos + 3) == Some(")") {
                    self.advance(true)?;
                    let value = self.two_arguments()?;
                    self.pos = close_pos;
                    Ok(value)
                } else {
                    self.expr()
                }
            }
            _ => self.expr(),
        }
    }

    /// 5.2 `two_arguments()`: the `!` form reads its operand but does not
    /// advance pos (the callers set pos = argc to discard leftovers).
    fn two_arguments(&mut self) -> Result<bool, String> {
        if self.cur() == "!" {
            return Ok(self.argv(self.pos + 1).unwrap_or("").is_empty());
        }
        let first = self.cur();
        // Single-letter `-X` form: a valid unary runs it; anything else
        // (including `-A` and long options like `-eq`) is `unary operator
        // expected` on that token.
        if first.starts_with('-') && first.len() == 2 {
            if is_unary_operator(first) {
                return self.unary_operator();
            }
            return Err(format!("{}: unary operator expected", first));
        }
        Err(format!("{}: unary operator expected", first))
    }

    /// 5.2 `three_arguments()`.
    fn three_arguments(&mut self) -> Result<bool, String> {
        let middle = self.argv(self.pos + 1).unwrap_or("");
        if is_binary_operator(middle) {
            let value = self.binary_operator()?;
            self.pos = self.argc();
            return Ok(value);
        }
        if middle == "-a" || middle == "-o" {
            let left = !self.cur().is_empty();
            let right = !self.argv(self.pos + 2).unwrap_or("").is_empty();
            let value = if middle == "-a" {
                left && right
            } else {
                left || right
            };
            self.pos = self.argc();
            return Ok(value);
        }
        if self.cur() == "!" {
            self.advance(true)?;
            let value = self.two_arguments()?;
            self.pos = self.argc();
            return Ok(!value);
        }
        if self.cur() == "(" && self.argv(self.pos + 2) == Some(")") {
            let value = !self.argv(self.pos + 1).unwrap_or("").is_empty();
            self.pos = self.argc();
            return Ok(value);
        }
        Err(format!("{}: binary operator expected", middle))
    }

    /// 5.3 `unary_operator()` (test.c:499-535): `-t` may or may not take an
    /// argument.  When it does and the argument is not a valid number, GNU
    /// 5.3 calls `integer_expected_error` (exit 2) — unless the argument is
    /// `-a`/`-o` AND there are enough args, in which case `-t` defaults to fd
    /// 1.  Without an argument `-t` tests fd 1.
    fn unary_operator(&mut self) -> Result<bool, String> {
        let op = self.cur();
        if op == "-t" {
            self.advance(false)?;
            if self.pos < self.argc() {
                if let Some(r) = valid_number(self.cur()) {
                    let _ = r;
                    let operand = self.cur().to_string();
                    self.advance(false)?;
                    return eval_unary("-t", &operand, self.env_vars, self.positional_count);
                }
                // test.c:519 — ANDOR fallback: `-t -a ...` / `-t -o ...`
                // with argc >= 5 defaults to fd 1.
                if self.argc() >= 5 && is_andor(self.cur()) {
                    return eval_unary("-t", "1", self.env_vars, self.positional_count);
                }
                // test.c:522 — non-numeric operand is a syntax error.
                return Err(format!("{}: integer expected", self.cur()));
            }
            return eval_unary("-t", "1", self.env_vars, self.positional_count);
        }
        if self.pos + 1 >= self.argc() {
            return Err("argument expected".to_string());
        }
        let operand = self.argv(self.pos + 1).unwrap_or("");
        let value = eval_unary(op, operand, self.env_vars, self.positional_count)?;
        self.pos += 2;
        Ok(value)
    }

    /// 5.2 `binary_operator()`.
    fn binary_operator(&mut self) -> Result<bool, String> {
        let left = self.cur();
        let op = self.argv(self.pos + 1).unwrap_or("");
        let right = self.argv(self.pos + 2).unwrap_or("");
        let value = eval_binary(left, op, right, self.env_vars)?;
        self.pos += 3;
        Ok(value)
    }

    /// 5.2 `expr()` -> `or()` -> `and()` -> `term()`.
    fn expr(&mut self) -> Result<bool, String> {
        if self.pos >= self.argc() {
            return Err("argument expected".to_string());
        }
        self.or()
    }

    fn or(&mut self) -> Result<bool, String> {
        let mut value = self.and()?;
        while self.pos < self.argc() && self.cur() == "-o" {
            self.advance(false)?;
            // 5.2 always parses the right operand (errors propagate) even
            // when the left value would short-circuit the boolean result.
            let v2 = self.or()?;
            value = value || v2;
        }
        Ok(value)
    }

    fn and(&mut self) -> Result<bool, String> {
        let mut value = self.term()?;
        while self.pos < self.argc() && self.cur() == "-a" {
            self.advance(false)?;
            let v2 = self.and()?;
            value = value && v2;
        }
        Ok(value)
    }

    fn term(&mut self) -> Result<bool, String> {
        if self.pos >= self.argc() {
            return Err("argument expected".to_string());
        }
        // Leading `!`s toggle the result of the following term.
        if self.cur() == "!" {
            let mut negate = false;
            while self.pos < self.argc() && self.cur() == "!" {
                self.advance(true)?;
                negate = !negate;
            }
            let inner = self.term()?;
            return Ok(if negate { !inner } else { inner });
        }
        // Parenthesized expression: 5.3 `term()` (test.c:268-296) scans
        // forward to find the matching `)`.  If the sub-expression has
        // ≤4 arguments, `posixtest(nargs)` is used instead of `expr()`,
        // which properly bounds the parse and prevents the inner
        // expression from consuming the closing `)`.
        if self.cur() == "(" {
            self.advance(true)?;
            // Scan forward to find the matching `)` and count nargs.
            let mut nargs = 1usize;
            let mut count = 1i32;
            while self.pos + nargs < self.argc() {
                match self.argv(self.pos + nargs) {
                    Some(")") => count -= 1,
                    Some("(") => count += 1,
                    _ => {}
                }
                if count == 0 {
                    break;
                }
                nargs += 1;
            }
            let found_close = count == 0 && self.pos + nargs < self.argc();
            let value = if found_close && nargs <= 4 {
                self.posixtest_nargs(nargs)?
            } else {
                self.expr()?
            };
            // After the sub-expression the closing token must be a `)`. For
            // `[ ... ]` the already-consumed `]` is reported as the offender.
            if self.pos >= self.argc() {
                if self.bracket {
                    return Err("`)' expected, found ]".to_string());
                }
                return Err("`)' expected".to_string());
            }
            if self.cur() != ")" {
                return Err(format!("`)' expected, found {}", self.cur()));
            }
            self.advance(false)?;
            return Ok(value);
        }
        // Binary, then unary, then a plain string term.
        if self.pos + 3 <= self.argc() && is_binary_operator(self.argv(self.pos + 1).unwrap_or(""))
        {
            return self.binary_operator();
        }
        if self.pos + 2 <= self.argc() && is_unary_operator(self.cur()) {
            return self.unary_operator();
        }
        let value = !self.cur().is_empty();
        self.advance(false)?;
        Ok(value)
    }
}
