//! `printf -v name[sub]` and `read name[sub]` on an existing plain array write
//! the one element through the path `name[sub]=value` takes, instead of
//! parsing and re-rendering the whole array. Every other target is refused
//! here and keeps the builtin's own bind.

use super::*;
use crate::executor::markers::STORAGE_WORD_PREFIX;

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
    fn store_plain_element(&mut self, name: &str, subscript: &str, value: &str) -> bool {
        let mut command = CommandNode::new();
        command.words = vec![format!("{name}[{subscript}]={value}")];
        self.execute_array_element_assignment(&command) && self.exit_code == 0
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
        let (value, status) = crate::builtins::printf::render_element_value(
            format,
            &args,
            &mut self.shell_state.env_vars,
            &mut diagnostics,
        )?;
        // `%n` in the format may have just changed the target.
        let subscript = match self.plain_element_kind(name) {
            Some(Kind::Assoc) => {
                let key = super::arithmetic::decode_arithmetic_assoc_key(subscript)
                    .unwrap_or_else(|| subscript.to_string());
                if matches!(key.as_str(), "" | "@" | "*") {
                    return Ok(None);
                }
                super::arithmetic::encode_arithmetic_assoc_key(&key)
            }
            Some(Kind::Indexed) => {
                let Some(index) = crate::builtins::printf::resolve_printf_indexed_subscript(
                    &self.shell_state.env_vars,
                    name,
                    subscript,
                ) else {
                    return Ok(None);
                };
                index.to_string()
            }
            None => return Ok(None),
        };
        stderr.append(&mut diagnostics);
        if !self.store_plain_element(name, &subscript, &value) {
            return Ok(Some(1));
        }
        Ok(Some(status))
    }

    /// `read`'s bind of one `name[sub]` operand. `false` means nothing was
    /// done and the general assignment has to run.
    pub(in crate::executor) fn try_read_element(&mut self, operand: &str, value: &str) -> bool {
        let operand = crate::builtins::arrayref::take_arrayref_flag(operand).1;
        let Some((name, subscript)) = element_operand(operand) else {
            return false;
        };
        let subscript = match self.plain_element_kind(name) {
            // A key that no expansion pass can change.
            Some(Kind::Assoc)
                if !matches!(subscript, "@" | "*")
                    && subscript.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric() || b"_-+=.,:;/ %^#!?*@{}()<>&|".contains(&byte)
                    }) =>
            {
                super::arithmetic::encode_arithmetic_assoc_key(subscript)
            }
            Some(Kind::Indexed) => match self.pure_element_index(subscript) {
                Some(index) => index.to_string(),
                None => return false,
            },
            _ => return false,
        };
        self.store_plain_element(name, &subscript, value)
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
            || subscript.contains("RANDOM")
        {
            return None;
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
