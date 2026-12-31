#[path = "lvalue/assoc_and_names.rs"]
mod assoc_and_names;

use super::{ArithEntry, ArithLValue, ConditionalArithParser, SubscriptIndex};
use crate::executor::arithmetic::{assignment_operator_at, skip_arith_ws};
use crate::executor::{is_marked_var, ASSOC_VARS};

/// Outcome of `parse_assoc_subscript`: the resolved key, an invalid
/// `name[...]` token (unterminated quote/missing `]`), or a nonempty
/// bracket text whose resolution is EMPTY (the rubash#860 empty-span
/// family — `['']`, `[$'']`).
pub(super) enum ParsedAssocSubscript {
    Key(String),
    Invalid,
    /// The bracket text is literally empty (`name[]`, e.g. `C[$undef]`
    /// with `$undef` unset): GNU keeps the `name[]` TOKEN — the read
    /// diagnoses it twice (array_variable_part + get_array_value,
    /// expr.c:1183/1224) and the bind fails it as an invalid identifier
    /// (expr_bind_variable -> bind_int_variable -> sh_invalidid,
    /// expr.c:1052 / variables.c:3403). The read-law parse must NOT
    /// resolve it to `Key("")` (that loses the token and lets `++`/`--`
    /// bind `C[""]` silently); the caller maps it to
    /// `ArithLValue::InvalidElement`, whose read reports the two
    /// bad-subscript lines and whose bind reports the invalid-id line —
    /// the same shape as the indexed `a[]` arm (rubash#3252).
    EmptyBracket,
    /// The bracket text rode verbatim into `expand_subscript_string` and
    /// resolved to nothing: GNU arrayfunc.c:1598-1606 (reads, INDEX_ERROR)
    /// and :402-407 (binds, err_badarraysub) diagnose per context and the
    /// bind stores nothing. `token` is the bracket text for the
    /// `name[sub]` bind diagnostic.
    EmptyKey {
        token: String,
    },
}

/// GNU array_expand_index (arrayfunc.c): a subscript that — after the
/// expand_arith_string quote removal — is exactly `@` or `*` is not an
/// index expression at all; it is the bad-array-subscript case
/// (`arr[@]: bad array subscript`, value 0, rubash#1136).
fn is_at_star_subscript(subscript: &str) -> bool {
    let stripped = crate::executor::arithmetic::strip_arith_double_quotes(subscript);
    matches!(stripped.trim(), "@" | "*")
}

impl ConditionalArithParser<'_> {
    /// Parse an lvalue for an assignment target. GNU expr.c:1395-1401: the
    /// STR's value (and subscript) is evaluated at token time only when the
    /// next token is NOT `=` — `a[sub] = rhs` keeps the raw subscript text
    /// and the assignment machinery re-expands it at bind time, after the
    /// RHS (`a[n]=++n` stores at a[1]). Compound assignment operators
    /// (`a[sub] += rhs`) are not EQ, so expr_streval runs early and the
    /// precomputed index is bound (`a[n]+=++n` stores at a[0]).
    pub(super) fn parse_lvalue_for_assignment(&mut self) -> Option<ArithLValue> {
        self.skip_ws();
        let start = self.pos;
        let first = self.peek()?;
        if !(first == b'_' || first.is_ascii_alphabetic()) {
            return None;
        }
        self.pos += 1;
        while self
            .peek()
            .is_some_and(|ch| ch == b'_' || ch.is_ascii_alphanumeric())
        {
            self.pos += 1;
        }
        let name = std::str::from_utf8(&self.input[start..self.pos]).ok()?;

        // GNU expr.c:1350: `[` must immediately follow the name — `a [0]`
        // is STR `a` followed by the junk char `[`.
        if self.peek() != Some(b'[') {
            let resolved = self.resolved_lvalue_name(name);
            return Some(ArithLValue::Scalar {
                name: resolved,
                written: name.to_string(),
            });
        }
        self.pos += 1;

        let resolved_name = self.resolved_lvalue_name(name);
        if is_marked_var(self.env_vars, ASSOC_VARS, &resolved_name) {
            // Associative arrays use the key verbatim; no deferred evaluation.

            match self.parse_assoc_subscript(&resolved_name, true)? {
                ParsedAssocSubscript::Key(key) => {
                    return Some(ArithLValue::Assoc {
                        name: resolved_name,
                        written: name.to_string(),
                        key,
                    });
                }
                ParsedAssocSubscript::EmptyKey { token } => {
                    return Some(ArithLValue::AssocEmptyKey {
                        bind_display: format!("{resolved_name}[{token}]"),
                        name: resolved_name,
                        written: name.to_string(),
                    });
                }
                ParsedAssocSubscript::Invalid => {
                    return Some(ArithLValue::InvalidElement {
                        display: self.invalid_subscript_display(start),
                    });
                }
                ParsedAssocSubscript::EmptyBracket => {
                    // Unreachable in practice: for_assignment=true takes
                    // the Invalid arm above for empty bracket text. The
                    // same law as Invalid if ever reached.
                    return Some(ArithLValue::InvalidElement {
                        display: self.invalid_subscript_display(start),
                    });
                }
            }
        }

        if self.peek() == Some(b']') {
            // `a[]` — STR token `a[]`; the bind fails with
            // `` `a[]': not a valid identifier `` (expr_bind_variable ->
            // sh_invalidid) but the expression keeps evaluating.
            self.pos += 1;
            return Some(ArithLValue::InvalidElement {
                display: format!("{resolved_name}[]"),
            });
        }

        let subscript = self.collect_raw_subscript(start)?;
        if is_at_star_subscript(&subscript) {
            return Some(ArithLValue::BadSubscriptElement {
                display: format!("{resolved_name}[{}]", subscript.trim()),
            });
        }

        // GNU readtok's peektok: `=` (exactly EQ) defers the subscript;
        // any other assignment operator evaluated it during expr_streval.
        let mut op_pos = self.pos;
        skip_arith_ws(self.input, &mut op_pos);
        match assignment_operator_at(self.input, op_pos) {
            Some("=") => Some(ArithLValue::IndexedRaw {
                name: resolved_name,
                written: name.to_string(),
                subscript,
            }),
            _ => {
                let index = match self.eval_subscript_index(&subscript)? {
                    SubscriptIndex::Value(index) => index,
                    // A compound-assignment operator is not `=`, so the
                    // STR token was already read at token time (GNU
                    // expr.c:1395-1401): the empty-bracket token
                    // diagnoses there, and the bind below fails as
                    // `` `name[]': not a valid identifier `` — the early
                    // read in parse_assignment (expression.rs) records
                    // the two bad-subscript lines (rubash#3252).
                    SubscriptIndex::Empty => {
                        return Some(ArithLValue::InvalidElement {
                            display: format!("{resolved_name}[]"),
                        });
                    }
                };
                Some(ArithLValue::Indexed {
                    bind_display: format!("{resolved_name}[{subscript}]"),
                    name: resolved_name,
                    written: name.to_string(),
                    index,
                })
            }
        }
    }

    /// Collect the raw text between `[` and `]` without evaluating it.
    /// `str_start` is the position of the STR token's name — GNU's lasttp
    /// for an unterminated subscript (expr.c:1365-1367 evalerror
    /// `bad array subscript`).
    fn collect_raw_subscript(&mut self, str_start: usize) -> Option<String> {
        let start = self.pos;
        let mut depth = 1usize;
        let mut single = false;
        let mut double = false;
        while self.pos < self.input.len() {
            match self.input[self.pos] {
                b'\\' => {
                    self.pos += 1;
                }
                b'\'' if !double => single = !single,
                b'"' if !single => double = !double,
                b'[' if !single && !double => {
                    depth += 1;
                }
                b']' if !single && !double => {
                    depth -= 1;
                    if depth == 0 {
                        let text = std::str::from_utf8(&self.input[start..self.pos])
                            .ok()?
                            .to_string();
                        self.pos += 1;
                        return Some(text);
                    }
                }
                _ => {}
            }
            self.pos += 1;
        }
        self.fail("bad array subscript", str_start);
        None
    }

    pub(super) fn parse_lvalue(&mut self) -> Option<ArithLValue> {
        self.skip_ws();
        let start = self.pos;
        let first = self.peek()?;
        if !(first == b'_' || first.is_ascii_alphabetic()) {
            return None;
        }
        self.pos += 1;
        while self
            .peek()
            .is_some_and(|ch| ch == b'_' || ch.is_ascii_alphanumeric())
        {
            self.pos += 1;
        }
        let name = std::str::from_utf8(&self.input[start..self.pos]).ok()?;

        // GNU expr.c:1350: `[` must immediately follow the name
        // characters — `a [0]` is STR `a` then junk `[` -> "invalid
        // arithmetic operator" (verified: `(( a [0] ))` reports
        // `(error token is "[0] ")`).
        if self.peek() != Some(b'[') {
            let resolved = self.resolved_lvalue_name(name);
            return Some(ArithLValue::Scalar {
                name: resolved,
                written: name.to_string(),
            });
        }
        self.pos += 1;

        // B15 (expr.c readtok): an empty bracket pair in an arithmetic
        // expansion fails at the start of the name, before either lookup.
        // Assignment targets use parse_lvalue_for_assignment instead.
        if self.entry == ArithEntry::WordExpansion && self.noeval == 0 && self.peek() == Some(b']')
        {
            self.fail("bad array subscript", start);
            return None;
        }
        let resolved_name = self.resolved_lvalue_name(name);
        if is_marked_var(self.env_vars, ASSOC_VARS, &resolved_name) {
            match self.parse_assoc_subscript(&resolved_name, false)? {
                ParsedAssocSubscript::Key(key) => {
                    return Some(ArithLValue::Assoc {
                        name: resolved_name,
                        written: name.to_string(),
                        key,
                    });
                }
                ParsedAssocSubscript::EmptyKey { token } => {
                    return Some(ArithLValue::AssocEmptyKey {
                        bind_display: format!("{resolved_name}[{token}]"),
                        name: resolved_name,
                        written: name.to_string(),
                    });
                }
                ParsedAssocSubscript::Invalid => {
                    return Some(ArithLValue::InvalidElement {
                        display: self.invalid_subscript_display(start),
                    });
                }
                ParsedAssocSubscript::EmptyBracket => {
                    // `C[]` — the empty-bracket TOKEN survives the
                    // read-law parse (it must not collapse to `Key("")`):
                    // reads report `C[]: bad array subscript` twice via
                    // `lvalue_value(&InvalidElement)`, writes report
                    // `` `C[]': not a valid identifier `` via
                    // `set_lvalue` — the indexed `a[]` shape (rubash#3252).
                    return Some(ArithLValue::InvalidElement {
                        display: format!("{resolved_name}[]"),
                    });
                }
            }
        }

        if self.peek() == Some(b']') {
            // `a[]` — STR `a[]`; reads report `a[]: bad array subscript`
            // (twice — array_variable_part and get_array_value), writes
            // report `` `a[]': not a valid identifier ``. `a[ ]`/`a[""]`
            // are NOT this: their subscript text is non-empty and
            // evaluates to 0.
            self.pos += 1;
            return Some(ArithLValue::InvalidElement {
                display: format!("{resolved_name}[]"),
            });
        }

        // The subscript expression is captured raw; it is evaluated when
        // the lvalue's value is fetched (readtok's STR processing runs
        // expr_streval, expr.c:1397) — once, not twice, since GNU's
        // get_array_value reuses array_variable_part's work for the
        // side-effectful cases.
        let subscript = self.collect_raw_subscript(start)?;
        if is_at_star_subscript(&subscript) {
            return Some(ArithLValue::BadSubscriptElement {
                display: format!("{resolved_name}[{}]", subscript.trim()),
            });
        }
        Some(ArithLValue::IndexedRaw {
            name: resolved_name,
            written: name.to_string(),
            subscript,
        })
    }
}
