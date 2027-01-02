//! Whole-word reads of one array element, scalar default or length.
//!
//! `${a[s]}`, `${a[s]:-lit}`, `${#a[s]}` and `${#a[@]}` over a structured
//! cell are one lookup when the subscript cannot run code. Anything not
//! proven here (other shapes, absent bases, stale cells, diagnostics)
//! answers `None` and takes the full expansion.

use super::*;
use crate::executor::expand_braced_indices::parameter_char_length;
use crate::executor::expand_braced_indices::PENDING_SUBSCRIPT_WRITES;
use crate::executor::markers::{
    contains_word_marker_bytes, PARAM_NAME_END_MARKER_STR, QUOTED_WORD_VALUE_PREFIX_STR,
    STORAGE_WORD_PREFIX,
};
use crate::shell::ShellValue;
use std::borrow::Cow;

const SMALL_DECIMALS: [&str; 129] = [
    "0", "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16",
    "17", "18", "19", "20", "21", "22", "23", "24", "25", "26", "27", "28", "29", "30", "31", "32",
    "33", "34", "35", "36", "37", "38", "39", "40", "41", "42", "43", "44", "45", "46", "47", "48",
    "49", "50", "51", "52", "53", "54", "55", "56", "57", "58", "59", "60", "61", "62", "63", "64",
    "65", "66", "67", "68", "69", "70", "71", "72", "73", "74", "75", "76", "77", "78", "79", "80",
    "81", "82", "83", "84", "85", "86", "87", "88", "89", "90", "91", "92", "93", "94", "95", "96",
    "97", "98", "99", "100", "101", "102", "103", "104", "105", "106", "107", "108", "109", "110",
    "111", "112", "113", "114", "115", "116", "117", "118", "119", "120", "121", "122", "123",
    "124", "125", "126", "127", "128",
];

#[inline]
fn usize_to_cow(n: usize) -> Cow<'static, str> {
    if let Some(&s) = SMALL_DECIMALS.get(n) {
        Cow::Borrowed(s)
    } else {
        Cow::Owned(n.to_string())
    }
}

const SAFE_QUOTED_VALUE_BYTE: [bool; 256] = {
    let mut table = [false; 256];
    let mut b = 0usize;
    while b < 256 {
        let c = b as u8;
        table[b] = c.is_ascii_alphanumeric()
            || matches!(
                c,
                b' ' | b'_' | b'.' | b'/' | b':' | b',' | b'=' | b'-' | b'+' | b'@' | b'%'
            );
        b += 1;
    }
    table
};

#[inline]
fn is_braced_word(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.len() >= 4 && bytes[0] == b'$' && bytes[1] == b'{' && bytes[bytes.len() - 1] == b'}'
}

#[inline]
fn is_plain_assoc_key_literal(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':' | b'/'))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form<'a> {
    Value,
    /// `-lit` (`colon` false) or `:-lit`.
    Default {
        word: &'a str,
        colon: bool,
    },
    Length,
    Count,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::executor) struct ArrayRead<'a> {
    name: &'a str,
    subscript: &'a str,
    form: Form<'a>,
}

/// Recognize the shapes above in an unquoted `${...}` word.
fn parse_array_read(word: &str) -> Option<ArrayRead<'_>> {
    if !is_braced_word(word) {
        return None;
    }
    let body = &word[2..word.len() - 1];
    let (length, body) = match body.strip_prefix('#') {
        Some(rest) => (true, rest),
        None => (false, body),
    };
    let bytes = body.as_bytes();
    if bytes.is_empty() || !(bytes[0].is_ascii_alphabetic() || bytes[0] == b'_') {
        return None;
    }
    let mut end = 1;
    while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
        end += 1;
    }
    let (name, rest) = body.split_at(end);
    // An empty subscript marks a scalar read, admitted only where it does
    // more than `$name` (length and default).
    let (subscript, tail) = match rest.strip_prefix('[') {
        // Subscripts admitted below never hold `]`, so the first one closes.
        Some(rest) => {
            let (subscript, tail) = rest.split_once(']')?;
            if subscript.is_empty() {
                return None;
            }
            (subscript, tail)
        }
        None if length || rest.starts_with([':', '-']) => ("", rest),
        None => return None,
    };
    let all = matches!(subscript, "@" | "*");
    let form = if length {
        if !tail.is_empty() {
            return None;
        }
        if all {
            Form::Count
        } else {
            Form::Length
        }
    } else if all {
        return None;
    } else if tail.is_empty() {
        Form::Value
    } else {
        let (colon, word) = match tail.strip_prefix(":-") {
            Some(word) => (true, word),
            None => (false, tail.strip_prefix('-')?),
        };
        if !word
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'/' | b':'))
        {
            return None;
        }
        Form::Default { word, colon }
    };
    Some(ArrayRead {
        name,
        subscript,
        form,
    })
}

/// An assignment RHS that is one read, bare or double-quoted, as the lexer
/// cooked it.
pub(in crate::executor) fn array_read_rhs<'a>(value: &str, raw: &'a str) -> Option<ArrayRead<'a>> {
    let Some(inner) = raw.strip_prefix('"').and_then(|r| r.strip_suffix('"')) else {
        if !is_braced_word(raw) || value != raw {
            return None;
        }
        return parse_array_read(raw);
    };
    if !is_braced_word(inner) {
        return None;
    }
    let cooked = value.strip_prefix(QUOTED_WORD_VALUE_PREFIX_STR)?;
    let cooked = cooked
        .strip_suffix(PARAM_NAME_END_MARKER_STR)
        .unwrap_or(cooked);
    if cooked != inner {
        return None;
    }
    parse_array_read(inner)
}

/// A decimal constant both `expr.c` and Rust read the same way.
#[inline]
fn plain_decimal(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    if bytes.is_empty() || (bytes.len() > 1 && bytes[0] == b'0') {
        return None;
    }
    let mut acc: i64 = 0;
    for &b in bytes {
        if !b.is_ascii_digit() {
            return None;
        }
        acc = acc.checked_mul(10)?.checked_add(i64::from(b - b'0'))?;
    }
    Some(acc)
}

/// `+ - * / %` and parentheses over constants and names whose values are
/// plain constants: no assignment, recursion or diagnostic is possible.
struct Sum<'a> {
    executor: &'a Executor,
    text: &'a str,
    at: usize,
    depth: u8,
}

impl Sum<'_> {
    fn peek(&mut self) -> Option<u8> {
        let bytes = self.text.as_bytes();
        while bytes.get(self.at) == Some(&b' ') {
            self.at += 1;
        }
        bytes.get(self.at).copied()
    }

    fn sum(&mut self) -> Option<i64> {
        let mut total = self.product()?;
        while let Some(op @ (b'+' | b'-')) = self.peek() {
            self.at += 1;
            let rhs = self.product()?;
            total = if op == b'+' {
                total.checked_add(rhs)?
            } else {
                total.checked_sub(rhs)?
            };
        }
        Some(total)
    }

    fn product(&mut self) -> Option<i64> {
        let mut total = self.atom()?;
        while let Some(op @ (b'*' | b'/' | b'%')) = self.peek() {
            self.at += 1;
            let rhs = self.atom()?;
            total = match op {
                b'*' => total.checked_mul(rhs)?,
                b'/' => total.checked_div(rhs)?,
                _ => total.checked_rem(rhs)?,
            };
        }
        Some(total)
    }

    fn atom(&mut self) -> Option<i64> {
        let first = self.peek()?;
        if first == b'(' {
            self.at += 1;
            self.depth = self.depth.checked_sub(1)?;
            let value = self.sum()?;
            self.depth += 1;
            if self.peek()? != b')' {
                return None;
            }
            self.at += 1;
            return Some(value);
        }
        let dollar = first == b'$';
        let start = self.at + usize::from(dollar);
        let bytes = self.text.as_bytes();
        let mut end = start;
        while bytes
            .get(end)
            .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
        {
            end += 1;
        }
        self.at = end;
        let token = &self.text[start..end];
        if token.bytes().next()?.is_ascii_digit() {
            // `$1` is a positional parameter, not a constant.
            return if dollar { None } else { plain_decimal(token) };
        }
        // `token` is non-empty ASCII alphanumeric/`_` not starting with a digit,
        // so it is already a valid shell name.
        plain_decimal(self.executor.plain_scalar_value_ref(token).flatten()?)
    }
}

impl Executor {
    /// A set, ordinary, non-dynamic scalar.
    #[inline]
    fn plain_read_scalar(&self, name: &str) -> Option<&str> {
        if !is_shell_name(name) {
            return None;
        }
        self.plain_scalar_value_ref(name).flatten()
    }

    /// The index a side-effect-free indexed subscript names.
    fn plain_index(&self, subscript: &str) -> Option<i64> {
        if let Some(index) = plain_decimal(subscript) {
            return Some(index);
        }
        // Fast lane for single-variable subscripts (`${A[i]}`, `${A[$i]}`, `${A[${i}]}`):
        // bypasses arithmetic expression parsing completely.
        let bare_var = if let Some(rest) = subscript.strip_prefix('$') {
            rest.strip_prefix('{')
                .and_then(|s| s.strip_suffix('}'))
                .unwrap_or(rest)
        } else {
            subscript
        };
        if is_shell_name(bare_var) {
            return plain_decimal(self.plain_scalar_value_ref(bare_var).flatten()?);
        }
        let text = subscript
            .strip_prefix("$((")
            .and_then(|rest| rest.strip_suffix("))"))
            .unwrap_or(subscript);
        if text.contains("++") || text.contains("--") {
            return None;
        }
        let mut sum = Sum {
            executor: self,
            text,
            at: 0,
            depth: 8,
        };
        let value = sum.sum()?;
        (sum.peek().is_none() && value >= 0).then_some(value)
    }

    /// The key a literal or single-parameter assoc subscript names.
    fn plain_key<'a>(&'a self, subscript: &'a str) -> Option<&'a str> {
        if let Some(single) = subscript
            .strip_prefix('\'')
            .and_then(|rest| rest.strip_suffix('\''))
        {
            return is_plain_assoc_key_literal(single).then_some(single);
        }
        let bare = subscript
            .strip_prefix('"')
            .and_then(|rest| rest.strip_suffix('"'))
            .unwrap_or(subscript);
        if let Some(name) = bare.strip_prefix('$') {
            let name = name
                .strip_prefix('{')
                .and_then(|rest| rest.strip_suffix('}'))
                .unwrap_or(name);
            let key = self.plain_read_scalar(name)?;
            return (!key.is_empty() && !contains_word_marker_bytes(key)).then_some(key);
        }
        is_plain_assoc_key_literal(bare).then_some(bare)
    }

    /// The structured cell of `name` when it is the whole truth about a
    /// visible, ordinary array.
    pub(in crate::executor) fn plain_array_cell(&self, name: &str) -> Option<&ShellValue> {
        let cell = &self.shell_state.variables.get(name)?.value;
        let is_assoc_cell = match cell {
            ShellValue::IndexedArray(_) => false,
            ShellValue::AssociativeArray(_) => true,
            ShellValue::Scalar(_) => return None,
        };
        let env_vars = &self.shell_state.env_vars;
        let attrs = env_vars.attr_of(name);
        if attrs.assoc != is_assoc_cell
            || attrs.nameref
            || attrs.declared_unset
            || (name.as_bytes().first().is_some_and(u8::is_ascii_uppercase)
                && crate::executor::dynamic_arrays::is_dynamic_array_name(name))
            || !array_store_enabled(env_vars)
            || (env_vars.array_cells_dirty() && !env_vars.cell_is_fresh(name))
        {
            return None;
        }
        Some(cell)
    }

    /// The expansion of `read`. The caller has ruled out `set -u`.
    pub(in crate::executor) fn plain_array_read<'a>(
        &'a self,
        read: ArrayRead<'_>,
    ) -> Option<Cow<'a, str>> {
        // An earlier subscript's `i++` may not be applied to the store yet.
        if PENDING_SUBSCRIPT_WRITES.with(|writes| !writes.borrow().is_empty()) {
            return None;
        }
        if read.subscript.is_empty() {
            // `read.name` was already validated as a shell name by `parse_array_read`.
            let value = self.plain_scalar_value_ref(read.name).flatten()?;
            if contains_word_marker_bytes(value) {
                return None;
            }
            return Some(match read.form {
                Form::Length => usize_to_cow(parameter_char_length(value)),
                Form::Default { word, colon: true } if value.is_empty() => {
                    if word.is_empty() {
                        Cow::Borrowed("")
                    } else {
                        Cow::Owned(word.to_string())
                    }
                }
                _ => Cow::Borrowed(value),
            });
        }
        let cell = self.plain_array_cell(read.name)?;
        if read.form == Form::Count {
            let count = match cell {
                ShellValue::IndexedArray(entries) => entries.len(),
                ShellValue::AssociativeArray(entries) => entries.len(),
                ShellValue::Scalar(_) => return None,
            };
            return Some(usize_to_cow(count));
        }
        let element = match cell {
            ShellValue::IndexedArray(entries) => entries.get(&self.plain_index(read.subscript)?),
            ShellValue::AssociativeArray(entries) => entries.get(self.plain_key(read.subscript)?),
            ShellValue::Scalar(_) => return None,
        };
        let element = element.map(String::as_str);
        if element.is_some_and(contains_word_marker_bytes) {
            return None;
        }
        Some(match read.form {
            Form::Value => Cow::Borrowed(element?),
            Form::Length => usize_to_cow(element.map_or(0, parameter_char_length)),
            Form::Default { word, colon } => match element {
                Some(value) if !colon || !value.is_empty() => Cow::Borrowed(value),
                _ if word.is_empty() => Cow::Borrowed(""),
                _ => Cow::Owned(word.to_string()),
            },
            Form::Count => return None,
        })
    }
}

impl Executor {
    /// A command operand that is one quoted read whose value no later pass
    /// can reinterpret: it is exactly one field. Success also proves the
    /// expansion raises no diagnostic.
    pub(in crate::executor) fn plain_quoted_array_word(
        &self,
        cmd: &CommandNode,
        index: usize,
        word: &str,
        raw: Option<&str>,
    ) -> Option<String> {
        if index == 0 {
            return None;
        }
        let inner = raw?.strip_prefix('"')?.strip_suffix('"')?;
        if !is_braced_word(inner) {
            return None;
        }
        let cooked = word.strip_prefix(STORAGE_WORD_PREFIX)?;
        if cooked != inner {
            return None;
        }
        let read = parse_array_read(inner)?;
        // Declaration builtins and eval re-read their operands.
        if cmd.words.first().is_none_or(|head| {
            matches!(
                head.as_str(),
                "[[" | "eval" | "declare" | "typeset" | "local" | "export" | "readonly"
            )
        }) || !cmd.assignments.is_empty()
            || !cmd.process_substitutions.is_empty()
            || cmd
                .word_metadata
                .get(index)
                .is_none_or(|metadata| !metadata.process_substitutions.is_empty())
            || cmd
                .array_element_assignments
                .iter()
                .any(|assignment| assignment.word_index == Some(index))
            || self.pipeline_stage_word_memo.borrow().is_some()
            || self.shell_state.env_vars.shell_option_enabled("nounset")
        {
            return None;
        }
        let value = self.plain_array_read(read)?;
        value
            .bytes()
            .all(|b| SAFE_QUOTED_VALUE_BYTE[b as usize])
            .then(|| value.into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_direct_read_answers_only_what_cannot_run_code() {
        let mut executor = Executor::new();
        let setup = "A=(x 'b c'); declare -A M=([k]=v [a-b]=w); i=1; j=i++; s=; declare -n r=A";
        let ast = crate::parser::parse(&crate::lexer::tokenize(setup));
        executor.execute_ast(&ast).expect("setup runs");
        for (word, expected) in [
            ("${A[1]}", Some("b c")),
            ("${A[i]}", Some("b c")),
            ("${A[$i]}", Some("b c")),
            ("${A[${i}]}", Some("b c")),
            ("${A[$((i-1))]}", Some("x")),
            ("${#A[i]}", Some("3")),
            ("${#A[@]}", Some("2")),
            ("${#M[*]}", Some("2")),
            ("${M[k]}", Some("v")),
            ("${M[\"k\"]}", Some("v")),
            ("${M['k']}", Some("v")),
            ("${M[a-b]}", Some("w")),
            ("${M[no]:-d}", Some("d")),
            ("${M[no]:-foo-bar}", Some("foo-bar")),
            ("${M[no]:-}", Some("")),
            ("${s:-d}", Some("d")),
            ("${#i}", Some("1")),
            ("${A[9]}", None),
            ("${A[-1]}", None),
            ("${A[j]}", None),
            ("${A[i++]}", None),
            ("${r[1]}", None),
            ("${unset:-d}", None),
            ("${A[1]:-$i}", None),
        ] {
            let read = parse_array_read(word).and_then(|read| executor.plain_array_read(read));
            assert_eq!(read.as_deref(), expected, "{word}");
        }
    }
}
