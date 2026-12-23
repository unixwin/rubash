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
    let body = word.strip_prefix("${")?.strip_suffix('}')?;
    let (length, body) = match body.strip_prefix('#') {
        Some(rest) => (true, rest),
        None => (false, body),
    };
    let end = body
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(body.len());
    let (name, rest) = body.split_at(end);
    if !is_shell_name(name) {
        return None;
    }
    // An empty subscript marks a scalar read, admitted only where it does
    // more than `$name` (length and default).
    let (subscript, tail) = match rest.strip_prefix('[') {
        // Subscripts admitted below never hold `]`, so the first one closes.
        Some(rest) => {
            let (subscript, tail) = rest.split_once(']')?;
            (Some(subscript).filter(|s| !s.is_empty())?, tail)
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
        if !word.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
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
        return parse_array_read(raw).filter(|_| value == raw);
    };
    let cooked = value.strip_prefix(QUOTED_WORD_VALUE_PREFIX_STR)?;
    let cooked = cooked
        .strip_suffix(PARAM_NAME_END_MARKER_STR)
        .unwrap_or(cooked);
    parse_array_read(inner).filter(|_| cooked == inner)
}

/// A decimal constant both `expr.c` and Rust read the same way.
fn plain_decimal(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    if bytes.is_empty()
        || !bytes.iter().all(u8::is_ascii_digit)
        || (bytes.len() > 1 && bytes[0] == b'0')
    {
        return None;
    }
    text.parse().ok()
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
        plain_decimal(self.executor.plain_read_scalar(token)?)
    }
}

impl Executor {
    /// A set, ordinary, non-dynamic scalar.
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
        subscript
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b':' | b'/'))
            .then_some(subscript)
    }

    /// The structured cell of `name` when it is the whole truth about a
    /// visible, ordinary array.
    pub(in crate::executor) fn plain_array_cell(&self, name: &str) -> Option<&ShellValue> {
        let env_vars = &self.shell_state.env_vars;
        let attrs = env_vars.attr_of(name);
        if attrs.nameref
            || attrs.declared_unset
            || crate::executor::dynamic_arrays::is_dynamic_array_name(name)
            || !array_store_enabled(env_vars)
            || (env_vars.array_cells_dirty() && !env_vars.cell_is_fresh(name))
        {
            return None;
        }
        match &self.shell_state.variables.get(name)?.value {
            cell @ ShellValue::IndexedArray(_) if !attrs.assoc => Some(cell),
            cell @ ShellValue::AssociativeArray(_) if attrs.assoc => Some(cell),
            _ => None,
        }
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
            let value = self.plain_read_scalar(read.name)?;
            if contains_word_marker_bytes(value) {
                return None;
            }
            return Some(match read.form {
                Form::Length => Cow::Owned(parameter_char_length(value).to_string()),
                Form::Default { word, colon: true } if value.is_empty() => {
                    Cow::Owned(word.to_string())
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
            return Some(Cow::Owned(count.to_string()));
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
            Form::Length => Cow::Owned(element.map_or(0, parameter_char_length).to_string()),
            Form::Default { word, colon } => match element {
                Some(value) if !colon || !value.is_empty() => Cow::Borrowed(value),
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
        let inner = raw?.strip_prefix('"')?.strip_suffix('"')?;
        let read = parse_array_read(inner)?;
        let cooked = word.strip_prefix(STORAGE_WORD_PREFIX)?;
        // Declaration builtins and eval re-read their operands.
        if index == 0
            || cooked != inner
            || cmd.words.first().is_none_or(|head| {
                matches!(
                    head.as_str(),
                    "[[" | "eval" | "declare" | "typeset" | "local" | "export" | "readonly"
                )
            })
            || !cmd.assignments.is_empty()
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
            .all(|b| {
                b.is_ascii_alphanumeric()
                    || matches!(
                        b,
                        b' ' | b'_' | b'.' | b'/' | b':' | b',' | b'=' | b'-' | b'+' | b'@' | b'%'
                    )
            })
            .then(|| value.into_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_direct_read_answers_only_what_cannot_run_code() {
        let mut executor = Executor::new();
        let setup = "A=(x 'b c'); declare -A M=([k]=v); i=1; j=i++; s=; declare -n r=A";
        let ast = crate::parser::parse(&crate::lexer::tokenize(setup));
        executor.execute_ast(&ast).expect("setup runs");
        for (word, expected) in [
            ("${A[1]}", Some("b c")),
            ("${A[$((i-1))]}", Some("x")),
            ("${#A[i]}", Some("3")),
            ("${#A[@]}", Some("2")),
            ("${#M[*]}", Some("1")),
            ("${M[k]}", Some("v")),
            ("${M[no]:-d}", Some("d")),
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
