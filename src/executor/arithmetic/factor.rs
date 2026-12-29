use super::expression::parse_comma_with;
use super::{ArithBackend, ArithUnaryOp, ConditionalArithParser};
use crate::executor::arithmetic::bash_arith;

/// GNU expr.c `is_arithop` characters (expr.c:1285-1303): `=`, `>`, `<`,
/// `+`, `-`, `*`, `/`, `%`, `!`, `(`, `)`, `&`, `|`, `^`, `~`, `?`, `:`,
/// `,`. Anything else at token-start position hits readtok's junk branch
/// (expr.c:1502-1510), which splits on the previous token: an operand
/// (NUM/STR) before it yields "invalid arithmetic operator"; an operator or
/// no previous token yields "operand expected".
fn is_arithop_char(ch: u8) -> bool {
    matches!(
        ch,
        b'=' | b'>'
            | b'<'
            | b'+'
            | b'-'
            | b'*'
            | b'/'
            | b'%'
            | b'!'
            | b'('
            | b')'
            | b'&'
            | b'|'
            | b'^'
            | b'~'
            | b'?'
            | b':'
            | b','
    )
}

/// GNU expr.c:1502-1510 readtok junk branch vs expr.c:1120 exp0
/// operand-expected.
fn fail_operand_position_with<B: ArithBackend + ?Sized>(b: &mut B) -> Option<B::Val> {
    if b.peek()
        .is_some_and(|ch| !is_arithop_char(ch) && b.last_tok_operand())
    {
        b.fail_invalid_operator()
    } else {
        b.fail_operand_expected()
    }
}

pub(super) fn parse_factor_with<B: ArithBackend + ?Sized>(b: &mut B) -> Option<B::Val> {
    if !b.enter_depth() {
        return None;
    }
    let result = parse_factor_inner(b);
    b.leave_depth();
    result
}

fn parse_factor_inner<B: ArithBackend + ?Sized>(b: &mut B) -> Option<B::Val> {
    b.skip_ws();
    // GNU expr.c:1034-1059 exp0 PREINC/PREDEC: readtok produces
    // PREINC/PREDEC only when `++`/`--` is followed by (optional
    // whitespace and) an identifier start (expr.c:1472-1481) — otherwise
    // the second `+`/`-` is ungot and the text parses as two unary
    // operators (`++4` is `+(+4)` = 4).
    if b.input()[b.pos()..].starts_with(b"++") {
        if let Some(val) = b.try_parse_pre_incdec(1)? {
            return Some(val);
        }
    }
    if b.input()[b.pos()..].starts_with(b"--") {
        if let Some(val) = b.try_parse_pre_incdec(-1)? {
            return Some(val);
        }
    }
    match b.peek() {
        // GNU expr.c readtok tokenizes greedily: `+=`, `-=`, `!=` are
        // single OP_ASSIGN/NEQ tokens, so in operand position they are
        // "operand expected" with lasttp at the operator's first char
        // (`+=2` reports `+=2`, `++=2` reports `+=2` after the first
        // unary `+`). The unary `+`/`-`/`!` below must not consume the
        // first byte of a compound token.
        Some(b'+') | Some(b'-') | Some(b'!') if b.input().get(b.pos() + 1) == Some(&b'=') => {
            b.fail_operand_expected()
        }
        Some(b'+') => {
            b.note_op(b.pos());
            b.set_pos(b.pos() + 1);
            let operand = parse_factor_with(b)?;
            b.unary(ArithUnaryOp::Plus, operand)
        }
        Some(b'-') => {
            b.note_op(b.pos());
            b.set_pos(b.pos() + 1);
            let operand = parse_factor_with(b)?;
            b.unary(ArithUnaryOp::Neg, operand)
        }
        Some(b'!') => {
            b.note_op(b.pos());
            b.set_pos(b.pos() + 1);
            let operand = parse_factor_with(b)?;
            b.unary(ArithUnaryOp::LogicalNot, operand)
        }
        Some(b'~') => {
            b.note_op(b.pos());
            b.set_pos(b.pos() + 1);
            let operand = parse_factor_with(b)?;
            b.unary(ArithUnaryOp::BitNot, operand)
        }
        Some(b'(') => {
            b.note_op(b.pos());
            b.set_pos(b.pos() + 1);
            let value = parse_comma_with(b)?;
            b.skip_ws();
            // GNU expr.c:1066-1067: `curtok != RPAR` -> "missing `)'";
            // lasttp is the current token start (the last consumed token
            // when input ran out).
            if b.peek() != Some(b')') {
                let tok = if b.pos() < b.input().len() {
                    b.pos()
                } else {
                    b.last_tok_start()
                };
                return b.fail("missing `)'", tok);
            }
            b.note_op(b.pos());
            b.set_pos(b.pos() + 1);
            Some(value)
        }
        Some(b'$') => fail_operand_position_with(b),
        Some(ch) if ch.is_ascii_digit() => parse_number_with(b),
        Some(ch) if ch == b'_' || ch.is_ascii_alphabetic() => b.parse_variable_factor(),
        _ => fail_operand_position_with(b),
    }
}

/// GNU expr.c:1461-1470: after a PREINC/PREDEC result (curtok==NUM with
/// lasttok still PREINC/PREDEC) a following `++`/`--` evalerrors
/// "++/--: assignment requires lvalue" (`--x++`, `++x--`).
/// Returns `true` if no trailing `++`/`--` was found.
pub(super) fn post_incdec_after_preincdec_with<B: ArithBackend + ?Sized>(b: &mut B) -> bool {
    b.skip_ws();
    if b.input()[b.pos()..].starts_with(b"++") {
        let pos = b.pos();
        b.fail("++: assignment requires lvalue", pos);
        false
    } else if b.input()[b.pos()..].starts_with(b"--") {
        let pos = b.pos();
        b.fail("--: assignment requires lvalue", pos);
        false
    } else {
        true
    }
}

/// GNU expr.c:1406-1418 readtok NUM + 1551-1636 strlong.
fn parse_number_with<B: ArithBackend + ?Sized>(b: &mut B) -> Option<B::Val> {
    let start = b.pos();
    while b
        .peek()
        .is_some_and(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'#' | b'@' | b'_'))
    {
        b.set_pos(b.pos() + 1);
    }
    let end = b.pos();
    b.note_operand(start);
    let token = &b.input()[start..end];
    match strlong_value(token) {
        Ok(value) => b.lit(value),
        Err(msg) => b.fail_display(msg, start, end),
    }
}

impl ConditionalArithParser<'_> {
    /// GNU expr.c:1344-1404 readtok STR + 1077-1118 exp0: the
    /// `name`/`name[subscript]` token is read with its lvalue context (the
    /// evaluated subscript index is kept in `curlval`), then the following
    /// token is peeked — whitespace before a trailing `++`/`--` is allowed
    /// because readtok's own whitespace skip runs first (expr.c:1329), so
    /// `a[0] ++` is a valid post-increment.
    pub(super) fn parse_variable(&mut self) -> Option<i128> {
        let tok_start = self.pos;
        // Fast path for plain scalar reads (no `[` subscript, no trailing `++`/`--`):
        // avoids allocating two `String`s inside `ArithLValue::Scalar`.
        let mut scan = self.pos;
        if let Some(&first) = self.input.get(scan) {
            if first == b'_' || first.is_ascii_alphabetic() {
                scan += 1;
                while self
                    .input
                    .get(scan)
                    .is_some_and(|&ch| ch == b'_' || ch.is_ascii_alphanumeric())
                {
                    scan += 1;
                }
                if self.input.get(scan) != Some(&b'[') {
                    let mut after = scan;
                    while self.input.get(after).is_some_and(u8::is_ascii_whitespace) {
                        after += 1;
                    }
                    let rest = &self.input[after..];
                    if !rest.starts_with(b"++") && !rest.starts_with(b"--") {
                        let name = std::str::from_utf8(&self.input[tok_start..scan]).ok()?;
                        self.pos = after;
                        self.note_operand(tok_start);
                        if self.noeval > 0 {
                            return Some(0);
                        }
                        let resolved = self.resolved_lvalue_name_cow(name);
                        let value = self.variable_value(resolved.as_ref());
                        if value.is_none() && self.error.is_none() {
                            self.fail_operand_expected();
                        }
                        return value;
                    }
                } else if self.noeval == 0
                    && self.resolving.is_empty()
                    && !self.env_vars.array_cells_dirty()
                    && !self.env_vars.shell_option_enabled("nounset")
                {
                    // Fast path for plain indexed-array reads (`a[expr]` without
                    // trailing `++`/`--`): evaluates read-only subscripts via the
                    // compiled cache and reads the typed cell directly, avoiding
                    // ArithLValue String allocations and a nested parser frame.
                    if let Some((val, after)) = self.try_read_indexed_element_fast(tok_start, scan)
                    {
                        self.pos = after;
                        self.note_operand(tok_start);
                        return Some(val);
                    }
                }
            }
        }
        let lvalue = self.parse_lvalue()?;
        // GNU expr.c:1458-1459: `++`/`--` directly after the STR token
        // (whitespace already skipped by readtok) is POSTINC/POSTDEC; exp0
        // then binds through the saved lvalue (expr.c:1097-1105).
        self.skip_ws();
        if self.input[self.pos..].starts_with(b"++") {
            self.pos += 2;
            self.note_operand(tok_start);
            return self.update_lvalue(&lvalue, 1, false);
        }
        if self.input[self.pos..].starts_with(b"--") {
            self.pos += 2;
            self.note_operand(tok_start);
            return self.update_lvalue(&lvalue, -1, false);
        }
        self.note_operand(tok_start);
        let value = self.lvalue_value(&lvalue);
        if value.is_none() && self.error.is_none() {
            // GNU expr.c:271 pushexp already recorded the recursion error in
            // variable_value; anything else that returned no value without
            // a record is exp0's operand-expected (expr.c:1120).
            self.fail_operand_expected();
        }
        value
    }

    /// Zero-allocation fast path for plain indexed-array element reads
    /// (`name[expr]` with no trailing `++`/`--`, printable-ASCII read-only
    /// subscript, non-negative index, plain-decimal typed cell element).
    /// Returns `None` on any doubt so `parse_lvalue()` runs unchanged.
    fn try_read_indexed_element_fast(
        &self,
        tok_start: usize,
        bracket_pos: usize,
    ) -> Option<(i128, usize)> {
        let cells = self.cells?;
        let name = std::str::from_utf8(&self.input[tok_start..bracket_pos]).ok()?;
        if name == "PIPESTATUS"
            || crate::executor::is_marked_var(self.env_vars, crate::executor::NAMEREF_VARS, name)
            || crate::executor::is_marked_var(self.env_vars, crate::executor::ASSOC_VARS, name)
        {
            return None;
        }
        let sub_start = bracket_pos + 1;
        let mut i = sub_start;
        while i < self.input.len() {
            match self.input[i] {
                b']' => break,
                b'\\' | b'\'' | b'"' | b'[' => return None,
                _ => i += 1,
            }
        }
        if i >= self.input.len() || i == sub_start {
            return None;
        }
        let mut after = i + 1;
        while self.input.get(after).is_some_and(u8::is_ascii_whitespace) {
            after += 1;
        }
        let rest = &self.input[after..];
        if rest.starts_with(b"++") || rest.starts_with(b"--") {
            return None;
        }
        let raw_sub = std::str::from_utf8(&self.input[sub_start..i]).ok()?;
        let mut decoded_buf = [0u8; 64];
        let sub = if let Some(hex) = raw_sub.strip_prefix(super::super::ARITH_ASSOC_KEY_MARKER) {
            let digits = hex.as_bytes();
            let out_len = digits.len() / 2;
            if digits.is_empty() || !digits.len().is_multiple_of(2) || out_len > decoded_buf.len() {
                return None;
            }
            let (pairs, _) = digits.as_chunks::<2>();
            for (slot, &[hi_byte, lo_byte]) in decoded_buf[..out_len].iter_mut().zip(pairs) {
                let hi = hex_nibble(hi_byte)?;
                let lo = hex_nibble(lo_byte)?;
                let byte = (hi << 4) | lo;
                if !((0x20..=0x7e).contains(&byte) || byte == b'\t' || byte == b'\n') {
                    return None;
                }
                *slot = byte;
            }
            std::str::from_utf8(&decoded_buf[..out_len]).ok()?.trim()
        } else {
            if !raw_sub
                .bytes()
                .all(|b| (0x20..=0x7e).contains(&b) || b == b'\t' || b == b'\n')
            {
                return None;
            }
            raw_sub.trim()
        };
        if sub.is_empty() || matches!(sub, "@" | "*") {
            return None;
        }
        let index = super::compiled::eval_compiled_fast_readonly(sub, self.env_vars)?;
        if index < 0 {
            return None;
        }
        let typed_index = i64::try_from(index).ok()?;
        let text = cells.indexed_element(name, typed_index)?;
        let value = crate::executor::arithmetic::arith_parse_cache_plain_load(text)?;
        Some((value, after))
    }
}

/// GNU expr.c:1551-1636 strlong: base-prefixed integer literal parsing.
/// `VALID_NUMCHAR(c)` is ISALNUM plus `_` and `@` (expr.c:1549). Returns
/// the value or the evalerror message.
fn strlong_value(num: &[u8]) -> Result<i128, &'static str> {
    let mut index = 0usize;
    let mut base = 10u32;
    let mut foundbase = false;
    if num.first() == Some(&b'0') {
        index += 1;
        if index == num.len() {
            return Ok(0);
        }
        if num[index] == b'x' || num[index] == b'X' {
            base = 16;
            index += 1;
            // STRICT_ARITH_PARSING is not defined in the GNU build
            // (verified 5.3: `$((0x))` is 0), so a bare `0x` yields 0.
        } else {
            base = 8;
        }
        foundbase = true;
    }
    let mut value = 0i128;
    while index < num.len() {
        let c = num[index];
        index += 1;
        if c == b'#' {
            if foundbase {
                return Err("invalid number");
            }
            if !(2..=64).contains(&value) {
                return Err("invalid arithmetic base");
            }
            base = value as u32;
            value = 0;
            foundbase = true;
            if index >= num.len() || !valid_numchar(num[index]) {
                return Err("invalid integer constant");
            }
            continue;
        }
        if !valid_numchar(c) {
            break;
        }
        let digit = if c.is_ascii_digit() {
            u32::from(c - b'0')
        } else if c.is_ascii_lowercase() {
            u32::from(c) - u32::from(b'a') + 10
        } else if c.is_ascii_uppercase() {
            u32::from(c) - u32::from(b'A') + if base <= 36 { 10 } else { 36 }
        } else if c == b'@' {
            62
        } else {
            // `_`
            63
        };
        if digit >= base {
            return Err("value too great for base");
        }
        value = bash_arith(value * i128::from(base) + i128::from(digit));
    }
    Ok(value)
}

/// expr.c:1549 `VALID_NUMCHAR` — ISALNUM plus `_` and `@`.
fn valid_numchar(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c == b'@'
}

#[inline]
fn hex_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}
