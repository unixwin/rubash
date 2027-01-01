//! `printf -v name[sub]` and `read name[sub]` on an existing plain array write
//! the one element through the path `name[sub]=value` takes, instead of
//! parsing and re-rendering the whole array. Every other target is refused
//! here and keeps the builtin's own bind.

use super::*;
use crate::executor::assignment_helpers::{
    assoc_entries_uncached, assoc_storage_append_element, quote_assoc_key,
};
use crate::executor::markers::STORAGE_WORD_PREFIX;
use crate::shell::var_table::ElementEdit;
use std::ops::Range;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Indexed,
    Assoc,
}

/// `name[sub]` with a shell name and a non-empty subscript.
fn element_operand(operand: &str) -> Option<(&str, &str)> {
    let (name, subscript) = operand.split_once('[')?;
    let subscript = subscript.strip_suffix(']')?;
    (is_shell_name(name) && !subscript.is_empty()).then_some((name, subscript))
}

/// Whether storage text holds only spellings every parser splits the same
/// way: no `$'...'`, no escaped single quote, and no control or private use
/// (carrier) characters. One pass without early exit, so it stays a few
/// microseconds on large arrays.
fn spelled_plainly(text: &str) -> bool {
    let no_carriers = text.as_bytes().chunks(64).all(|chunk| {
        chunk.iter().fold(true, |plain, &byte| {
            // 0xEE and 0xEF lead the private use area.
            plain & (byte >= 0x20) & (byte != 0x7f) & (byte.wrapping_sub(0xee) > 1)
        })
    });
    no_carriers && !text.contains("$'") && !text.contains("\\'")
}

/// The storage string holding only `[index]=value`, when it parses back.
fn indexed_segment(index: usize, value: &str) -> Option<String> {
    let quoted = quote_array_value(value);
    if !spelled_plainly(&quoted) {
        return None;
    }
    let prefix = STORAGE_WORD_PREFIX;
    let segment = format!("{prefix}([{index}]={quoted})");
    let mut entries = indexed_array_segment(&segment).into_iter();
    let (read_index, read_value) = entries.next()?;
    (read_index == index && read_value == value && entries.next().is_none()).then_some(segment)
}

/// The `([key]=value)` segment of an assoc write, when it parses back.
fn assoc_segment(key: &str, value: &str) -> Option<String> {
    let mut segment = String::from("()");
    if !assoc_storage_append_element(&mut segment, key, value) || !spelled_plainly(&segment) {
        return None;
    }
    let entries = assoc_entries_uncached(&segment);
    matches!(entries.as_slice(), [(k, v)] if k == key && v == value).then_some(segment)
}

/// Where the segment starting with `head` (`[subscript]=`) lies in a plainly
/// spelled mirror. `None` when that cannot be told, or there is more than one.
fn find_segment(mirror: &str, head: &str) -> Option<Option<Range<usize>>> {
    let open = mirror.strip_prefix(STORAGE_WORD_PREFIX).unwrap_or(mirror);
    let body = open.strip_prefix('(')?.strip_suffix(')')?;
    // The offset of `body` in the mirror.
    let base = mirror.len() - body.len() - 1;
    let escapes = body.contains('\\');
    let mut found = None;
    let (mut scanned, mut quoted) = (0, false);
    for (at, _) in body.match_indices(head) {
        // Quote parity up to the match.
        let mut skip = false;
        for &byte in &body.as_bytes()[scanned..at] {
            if skip {
                skip = false;
            } else if byte == b'"' {
                quoted = !quoted;
            } else if escapes && byte == b'\\' && quoted {
                skip = true;
            }
        }
        scanned = at;
        if quoted || !(at == 0 || body.as_bytes()[at - 1] == b' ') {
            continue;
        }
        let value = &body.as_bytes()[at + head.len()..];
        let length = if value.first() == Some(&b'"') {
            let mut end = 1;
            while *value.get(end)? != b'"' {
                end += 1 + usize::from(value[end] == b'\\');
            }
            end + 1
        } else {
            value.iter().position(|&b| b == b' ').unwrap_or(value.len())
        };
        if !matches!(value.get(length), None | Some(b' ')) || found.is_some() {
            return None;
        }
        found = Some(base + at..base + at + head.len() + length);
    }
    Some(found)
}

impl Executor {
    /// The kind of `name` when a bare element store is all its bind does: an
    /// existing array with stored elements, no attribute that changes or
    /// rejects the value, and no name the shell watches.
    fn plain_element_kind(&self, name: &str) -> Option<Kind> {
        let env = &self.shell_state.env_vars;
        let attrs = env.attr_of(name);
        if attrs.array == attrs.assoc
            || attrs.readonly
            || attrs.integer
            || attrs.uppercase
            || attrs.lowercase
            || attrs.nameref
            || attrs.declared_unset
            || name.starts_with("BASH")
            || name.starts_with("LC_")
            || matches!(
                name,
                "LANG" | "PATH" | "IFS" | "DIRSTACK" | "GROUPS" | "FUNCNAME" | "PIPESTATUS"
            )
            || is_marked_var(env, CAPCASE_VARS, name)
            || env.shell_option_enabled("allexport")
        {
            return None;
        }
        let value = env.get(name)?;
        let (kind, body) = if attrs.assoc {
            (Kind::Assoc, value.as_str())
        } else {
            (Kind::Indexed, value.strip_prefix(STORAGE_WORD_PREFIX)?)
        };
        (body.starts_with('(') && body.ends_with(')')).then_some(kind)
    }

    /// Run `name[subscript]=value`; `subscript` is a decimal index or an
    /// encoded associative key, and `value` is already in storage form.
    /// `None` means nothing was done: the one-segment write could not leave
    /// the array reading as a full render would.
    fn store_plain_element(
        &mut self,
        name: &str,
        kind: Kind,
        subscript: &str,
        value: &str,
    ) -> Option<bool> {
        let mirror = self.shell_state.env_vars.get(name)?;
        let body = mirror.strip_prefix(STORAGE_WORD_PREFIX).unwrap_or(mirror);
        if !spelled_plainly(body) {
            return None;
        }
        let old_len = mirror.len();
        // An overwrite appends a second segment for the element, which not
        // every reader folds: find the first one so it can be replaced.
        let (segment, one, head, bound) = match kind {
            Kind::Indexed => {
                let index: usize = subscript.parse().ok()?;
                let segment = indexed_segment(index, value)?;
                let one = STORAGE_WORD_PREFIX.len_utf8() + 1..segment.len() - 1;
                let bound = self
                    .shell_state
                    .variables
                    .indexed_element(name, i64::try_from(index).ok()?)
                    .is_some();
                (segment, one, format!("[{index}]="), bound)
            }
            Kind::Assoc => {
                let key = super::arithmetic::decode_arithmetic_assoc_key(subscript)?;
                let segment = assoc_segment(&key, value)?;
                let one = 1..segment.len() - 1;
                let bound = self
                    .shell_state
                    .variables
                    .associative_element(name, &key)
                    .is_some();
                (segment, one, format!("[{}]=", quote_assoc_key(&key)), bound)
            }
        };
        let overwrite = find_segment(mirror, &head)?;
        if overwrite.is_none() && bound {
            return None;
        }
        // The append needs a compaction budget, and leaves nothing to
        // compact: the writes that follow find the budget as it was, as they
        // would after the builtin's own bind.
        let budgets = &mut self.shell_state.array_compact_budget;
        let budget = budgets.get(name).copied();
        if budget.is_none_or(|left| left == 0) {
            budgets.insert(name.to_string(), 1);
        }
        let mut command = CommandNode::new();
        command.words = vec![format!("{name}[{subscript}]={value}")];
        let stored = self.execute_array_element_assignment(&command) && self.exit_code == 0;
        let budgets = &mut self.shell_state.array_compact_budget;
        match budget {
            Some(left) => budgets.insert(name.to_string(), left),
            None => budgets.remove(name),
        };
        if let Some(old) = overwrite {
            self.fold_appended_segment(name, kind, old, old_len, &segment, one);
        }
        Some(stored)
    }

    /// Move the segment just appended to a mirror of `old_len` bytes over the
    /// earlier one for the same element, at `old`: the string a full render
    /// writes. A mirror that was rendered in full is left alone. `segment` is
    /// a storage string holding only the new element, spelled at `one`.
    fn fold_appended_segment(
        &mut self,
        name: &str,
        kind: Kind,
        old: Range<usize>,
        old_len: usize,
        segment: &str,
        one: Range<usize>,
    ) {
        let one = &segment[one];
        // The append added a space and `one`.
        let appended = self.shell_state.env_vars.get(name).is_some_and(|mirror| {
            mirror.len() == old_len + 1 + one.len()
                && mirror
                    .strip_suffix(')')
                    .and_then(|body| body.strip_suffix(one))
                    .is_some_and(|head| head.ends_with(' '))
        });
        if !appended {
            return;
        }
        let change = match kind {
            Kind::Indexed => ElementEdit::SetIndexed {
                segment,
                replaced: false,
            },
            Kind::Assoc => ElementEdit::SetAssoc {
                segment,
                replaced: false,
            },
        };
        self.shell_state
            .env_vars
            .edit_element(name, change, |mirror| {
                mirror.truncate(old_len - 1);
                mirror.push(')');
                mirror.replace_range(old, one);
                true
            });
        self.note_typed_cell_synced(name);
    }

    /// `printf -v 'name[sub]' [--] format args...`. `None` leaves the command
    /// to the builtin, with nothing printed or stored.
    pub(in crate::executor) fn try_printf_element(
        &mut self,
        words: &[String],
        stderr: &mut Vec<u8>,
    ) -> Result<Option<i32>, ExecuteError> {
        use crate::builtins::arrayref::take_arrayref_flag;
        let Some(first) = words.first() else {
            return Ok(None);
        };
        let (operand, mut at) = if first == "-v" {
            match words.get(1) {
                Some(operand) => (operand.as_str(), 2),
                None => return Ok(None),
            }
        } else if let Some(fused) = first.strip_prefix("-v") {
            (fused, 1)
        } else {
            return Ok(None);
        };
        let operand = take_arrayref_flag(operand).1;
        let Some((name, subscript)) = element_operand(operand) else {
            return Ok(None);
        };
        // The builtin reports an operand it does not take as an identifier.
        if !crate::builtins::printf::valid_printf_array_target(operand, &self.shell_state.env_vars)
        {
            return Ok(None);
        }
        if words.get(at).is_some_and(|word| word == "--") {
            at += 1;
        } else if words.get(at).is_some_and(|word| word.starts_with('-')) {
            return Ok(None);
        }
        let Some(format) = words.get(at) else {
            return Ok(None);
        };
        if self.plain_element_kind(name).is_none() {
            return Ok(None);
        }
        let format = take_arrayref_flag(format).1;
        let args: Vec<&str> = words[at + 1..]
            .iter()
            .map(|word| take_arrayref_flag(word).1)
            .collect();
        let mut diagnostics = Vec::new();
        let (raw_output, value, status) = crate::builtins::printf::render_element_value(
            format,
            &args,
            &mut self.shell_state.env_vars,
            &mut diagnostics,
        )?;
        // Once rendering ran, `%n` or conversion side effects have already
        // touched live state; any late refusal must bind `raw_output` directly
        // instead of returning `None` and triggering a second render.
        let fallback_assign = |shell_state: &mut crate::shell::ShellState,
                               raw: String,
                               mut diag: Vec<u8>,
                               stderr: &mut Vec<u8>|
         -> Result<Option<i32>, ExecuteError> {
            stderr.append(&mut diag);
            let assign_status = crate::builtins::printf::assign_printf_output(
                &mut shell_state.env_vars,
                operand,
                raw,
                Some(&mut shell_state.variables),
                stderr,
                Default::default(),
            )?;
            Ok(Some(assign_status.unwrap_or(status)))
        };
        // `%n` in the format may have just changed the target.
        let Some(kind) = self.plain_element_kind(name) else {
            return fallback_assign(&mut self.shell_state, raw_output, diagnostics, stderr);
        };
        let subscript = match kind {
            Kind::Assoc => {
                let key = super::arithmetic::decode_arithmetic_assoc_key(subscript)
                    .unwrap_or_else(|| subscript.to_string());
                if matches!(key.as_str(), "" | "@" | "*") {
                    return fallback_assign(&mut self.shell_state, raw_output, diagnostics, stderr);
                }
                super::arithmetic::encode_arithmetic_assoc_key(&key)
            }
            Kind::Indexed => {
                let Some(index) = crate::builtins::printf::resolve_printf_indexed_subscript(
                    &self.shell_state.env_vars,
                    name,
                    subscript,
                ) else {
                    return fallback_assign(&mut self.shell_state, raw_output, diagnostics, stderr);
                };
                index.to_string()
            }
        };
        let Some(stored) = self.store_plain_element(name, kind, &subscript, &value) else {
            return fallback_assign(&mut self.shell_state, raw_output, diagnostics, stderr);
        };
        stderr.append(&mut diagnostics);
        Ok(Some(if stored { status } else { 1 }))
    }

    /// `read`'s bind of one `name[sub]` operand. `false` means nothing was
    /// done and the general assignment has to run.
    pub(in crate::executor) fn try_read_element(&mut self, operand: &str, value: &str) -> bool {
        let operand = crate::builtins::arrayref::take_arrayref_flag(operand).1;
        let Some((name, subscript)) = element_operand(operand) else {
            return false;
        };
        let Some(kind) = self.plain_element_kind(name) else {
            return false;
        };
        let subscript = match kind {
            // A key that no expansion pass can change.
            Kind::Assoc
                if !matches!(subscript, "@" | "*")
                    && subscript.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric() || b"_-+=.,:;/ %^#!?*@{}()<>&|".contains(&byte)
                    }) =>
            {
                super::arithmetic::encode_arithmetic_assoc_key(subscript)
            }
            Kind::Indexed => match self.pure_element_index(subscript) {
                Some(index) => index.to_string(),
                None => return false,
            },
            _ => return false,
        };
        self.store_plain_element(name, kind, &subscript, value)
            .is_some_and(|stored| stored)
    }

    /// A non-negative index from a subscript whose evaluation changes nothing
    /// and prints nothing; anything else is left to the general assignment.
    fn pure_element_index(&self, subscript: &str) -> Option<usize> {
        if let Some(index) = super::arithmetic::literal_decimal_subscript(subscript) {
            return usize::try_from(index).ok();
        }
        if !subscript
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_+-*/% ".contains(&byte))
            || subscript.contains("++")
            || subscript.contains("--")
        {
            return None;
        }
        // Any identifier whose value is not a plain decimal integer (e.g.
        // `idx=SECONDS`, `idx='x+1'`) can follow indirect arithmetic
        // references into dynamic shell variables (`SECONDS`, `RANDOM`,
        // `LINENO`, ...) that the scratch evaluator lacks live context for.
        let bytes = subscript.as_bytes();
        let mut cursor = 0usize;
        while cursor < bytes.len() {
            if bytes[cursor].is_ascii_alphabetic() || bytes[cursor] == b'_' {
                let start = cursor;
                cursor += 1;
                while cursor < bytes.len()
                    && (bytes[cursor].is_ascii_alphanumeric() || bytes[cursor] == b'_')
                {
                    cursor += 1;
                }
                let ident = &subscript[start..cursor];
                if matches!(
                    ident,
                    "RANDOM"
                        | "SRANDOM"
                        | "SECONDS"
                        | "EPOCHSECONDS"
                        | "EPOCHREALTIME"
                        | "BASH_MONOSECONDS"
                        | "LINENO"
                ) {
                    return None;
                }
                if let Some(raw_val) = self.shell_state.env_vars.get(ident) {
                    let trimmed = raw_val.trim();
                    let digits = trimmed.strip_prefix(['+', '-']).unwrap_or(trimmed);
                    if !trimmed.is_empty()
                        && (digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()))
                    {
                        return None;
                    }
                }
            } else {
                cursor += 1;
            }
        }
        let (index, writes, _) =
            super::arithmetic::eval_conditional_arith_value_categorized_with_writes(
                subscript,
                &self.shell_state.env_vars,
            );
        if !writes.is_empty() {
            return None;
        }
        usize::try_from(index?).ok()
    }
}
