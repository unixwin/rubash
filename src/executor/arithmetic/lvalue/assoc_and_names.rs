use super::{ConditionalArithParser, ParsedAssocSubscript};
use crate::executor::arithmetic::assignment_operator_at;
use crate::executor::{
    is_marked_var, is_shell_name, is_shell_name_char, is_shell_name_start, strip_matching_quotes,
    NAMEREF_VARS,
};
use std::collections::HashSet;

impl ConditionalArithParser<'_> {
    pub(in super::super) fn resolved_lvalue_name_cow<'a>(
        &self,
        name: &'a str,
    ) -> std::borrow::Cow<'a, str> {
        if !is_marked_var(self.env_vars, NAMEREF_VARS, name) {
            return std::borrow::Cow::Borrowed(name);
        }
        std::borrow::Cow::Owned(self.resolved_lvalue_name(name))
    }

    pub(in super::super) fn resolved_lvalue_name(&self, name: &str) -> String {
        if !is_marked_var(self.env_vars, NAMEREF_VARS, name) {
            return name.to_owned();
        }
        let mut current = name;
        let mut seen = HashSet::new();
        for _ in 0..16 {
            if !seen.insert(current) {
                return name.to_string();
            }
            if !is_marked_var(self.env_vars, NAMEREF_VARS, current) {
                return current.to_string();
            }
            let Some(target) = self.env_vars.get(current) else {
                return current.to_string();
            };
            if !is_shell_name(target) {
                return current.to_string();
            }
            current = target;
        }
        name.to_string()
    }

    /// The `name[...]` text GNU prints for an invalid subscript reference
    /// (`a[80's]: bad array subscript`, `` `a[80's]': not a valid
    /// identifier ``) — the STR token text: name through the first `]`,
    /// or to the end of input when no `]` exists at all.
    pub(super) fn invalid_subscript_display(&self, start: usize) -> String {
        let end = self.input[start..]
            .iter()
            .position(|&byte| byte == b']')
            .map(|offset| start + offset + 1)
            .unwrap_or(self.input.len());
        String::from_utf8_lossy(&self.input[start..end]).into_owned()
    }

    /// Scan the assoc subscript after `name[` with flag-0
    /// skip_matched_pair semantics (subst.c:2186): quotes, escapes and
    /// nested brackets are structure, so a `]` inside `'...'`/`"..."` stays
    /// data. An unterminated quote or missing close makes the whole
    /// `name[...]` token invalid — `AssocSubscript::Invalid` carries the
    /// lvalue text GNU prints in `bad array subscript` /
    /// `not a valid identifier` diagnostics.
    ///
    /// `for_assignment` selects the bind-time law (`parse_lvalue_for_assignment`
    /// vs `parse_lvalue`): an empty-bracket-text token writes as
    /// `` `name[]': not a valid identifier `` (expr_bind_variable ->
    /// sh_invalidid) while a NONEMPTY bracket text whose expansion resolves
    /// empty (`['']`, `[$'']` — the rubash#860 empty-span family) takes
    /// GNU's `*akey == 0` law instead: arrayfunc.c:402-407 diagnoses
    /// `name[sub]: bad array subscript` at the bind and stores nothing;
    /// the read path diagnoses the bare name once through INDEX_ERROR
    /// (arrayfunc.c:1462-1470).
    pub(in super::super) fn parse_assoc_subscript(
        &mut self,
        _name: &str,
        for_assignment: bool,
    ) -> Option<ParsedAssocSubscript> {
        let start = self.pos;
        let mut depth = 0usize;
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
                    if depth == 0 {
                        // The raw subscript is data: GNU expand_subscript_string
                        // keeps IFS whitespace that surrounds or makes up the key
                        // (`k=$'\t'; A[$k]=2` keys on the tab, and `A[ $k ]` keys
                        // on ` x `), so it must not be trimmed away.
                        let raw = std::str::from_utf8(&self.input[start..self.pos])
                            .ok()?
                            .to_string();
                        self.pos += 1;
                        // A pre-expanded key (the Executor-side
                        // expand_subscript_string pass) is already the final
                        // string: use it verbatim and never expand it again.
                        // An empty encoded payload (marker only) is the
                        // pre-pass's empty resolution — its bracket text is
                        // genuinely empty (the pre-pass emits `[]` for the
                        // empty-token class, so a surviving marker here is the
                        // array_expand_once verbatim arm of an empty key).
                        let decoded_raw = super::super::super::decode_arithmetic_assoc_key(&raw);
                        let bracket_text = decoded_raw.as_deref().unwrap_or(&raw);
                        let key = match &decoded_raw {
                            Some(literal) => literal.clone(),
                            None => self.expand_assoc_subscript_key(&raw),
                        };
                        if key.is_empty() {
                            if bracket_text.is_empty() {
                                if for_assignment {
                                    // GNU expr_bind_variable fails the `name[]`
                                    // bind with sh_invalidid; the expression
                                    // keeps evaluating.
                                    return Some(ParsedAssocSubscript::Invalid);
                                }
                                // The `name[]` TOKEN survives: do not resolve
                                // it to `Key("")` here — the two bad-subscript
                                // lines are reported at read time by
                                // `lvalue_value(&InvalidElement)` (the indexed
                                // `a[]` shape) and the bind reports the
                                // invalid-id line via `set_lvalue`. Resolving
                                // eagerly would let `++`/`--` bind `C[""]`
                                // silently (rubash#3252).
                                return Some(ParsedAssocSubscript::EmptyBracket);
                            }
                            // Nonempty bracket text resolving empty: the
                            // `*akey == 0` law, not the `name[]` law.
                            return Some(ParsedAssocSubscript::EmptyKey {
                                token: bracket_text.to_string(),
                            });
                        }
                        return Some(ParsedAssocSubscript::Key(key));
                    }

                    depth -= 1;
                }
                _ => {}
            }
            self.pos += 1;
        }
        // Unterminated quote or missing `]` (subst.c:2186 skipsubscript
        // flag-0): the whole `name[...]` token is not an array reference —
        // `a[80's]` reports `a[80's]: bad array subscript` on read and
        // `` `a[80's]': not a valid identifier `` on write.
        Some(ParsedAssocSubscript::Invalid)
    }

    pub(in super::super) fn expand_assoc_subscript_key(&self, key: &str) -> String {
        // A wholly single-quoted subscript is literal data: GNU's
        // expand_subscript_string removes the quotes but runs no expansion
        // inside a single-quoted span, so `A['$var']` keys on the text `$var`
        // and `A['a b']` keys on `a b`.
        if let Some(literal) =
            crate::executor::subscript_expansion::wholly_single_quoted_literal(key)
        {
            return literal;
        }

        let mut output = String::new();
        let mut chars = key.chars().peekable();

        while let Some(ch) = chars.next() {
            if ch == '\\' {
                // GNU expr_streval -> expand_subscript_string dequotes
                // the key text: a backslash-escaped byte (including the
                // abstab escapes expand_array_subscript added to
                // expansion products) is literal data.
                if let Some(next) = chars.next() {
                    output.push(next);
                }
                continue;
            }
            if ch != '$' {
                output.push(ch);
                continue;
            }

            match chars.peek().copied() {
                Some('{') => {
                    chars.next();
                    let mut name = String::new();
                    for name_ch in chars.by_ref() {
                        if name_ch == '}' {
                            break;
                        }
                        name.push(name_ch);
                    }
                    output.push_str(self.env_vars.get(&name).map(String::as_str).unwrap_or(""));
                }
                Some(first) if is_shell_name_start(first) => {
                    chars.next();
                    let mut name = String::from(first);
                    while let Some(&ch) = chars.peek() {
                        if !is_shell_name_char(ch) {
                            break;
                        }
                        name.push(ch);
                        let _ = chars.next();
                    }
                    output.push_str(self.env_vars.get(&name).map(String::as_str).unwrap_or(""));
                }
                _ => output.push(ch),
            }
        }

        // Quote removal only: an associative subscript is a string key, so
        // surrounding IFS whitespace is data, not padding (GNU keeps it).
        strip_matching_quotes(&output).to_string()
    }

    pub(in super::super) fn consume_assignment_operator(&mut self) -> Option<&'static str> {
        let op = assignment_operator_at(self.input, self.pos)?;
        self.pos += op.len();
        Some(op)
    }
}
