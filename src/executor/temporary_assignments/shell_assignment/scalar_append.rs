//! Marks-free scalar `+=` append fast path for `apply_shell_assignment_inner`.

use super::*;

impl Executor {
    /// Parse a plain signed ASCII decimal integer (optional leading whitespace,
    /// optional single `+`/`-`, non-zero-led digits or lone `0`) into `i64`.
    /// Octal-looking (`010`), hex (`0x10`), expressions, or overflow return
    /// `None` so the caller falls through to the full arithmetic evaluator.
    fn parse_plain_signed_decimal(raw: &str) -> Option<i64> {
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

    /// Marks-free scalar `name+=value` fast path, the append counterpart of
    /// [`Executor::bind_marks_free_scalar`]: mutates both `variables` and
    /// `env_vars` in place (`String::push_str`, amortized O(1) instead of
    /// O(len) copy per append) for plain scalars, and performs checked
    /// decimal integer addition in place for integer-only scalars (`declare -i
    /// n; n+=1`). Any attribute mark beyond `exported` (or `integer` alone),
    /// compound/storage prefix, subscript, special/dynamic/session-env name,
    /// readonly variable, or non-decimal integer operand falls through to the
    /// generic path unchanged.
    pub(super) fn append_marks_free_scalar(&mut self, base: &str, value: &str) -> Option<bool> {
        let mut non_export_attrs = self.shell_state.env_vars.attr_of(base);
        non_export_attrs.exported = false;
        let integer_only = if non_export_attrs.integer {
            let mut only_integer = non_export_attrs;
            only_integer.integer = false;
            only_integer == VarAttrs::default()
        } else {
            false
        };
        if base.contains('[')
            || value.starts_with(COMPOUND_ASSIGNMENT_MARKER)
            || value.starts_with(STORAGE_WORD_PREFIX)
            || matches!(
                base,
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
            )
            || shell_assignment_needs_session_env(base)
            || (non_export_attrs != VarAttrs::default() && !integer_only)
            || is_marked_var(&self.shell_state.env_vars, CAPCASE_VARS, base)
        {
            return None;
        }
        // An unmarked storage-word mirror is treated as an indexed array by the
        // generic path; check before mutating anything.
        if self
            .shell_state
            .env_vars
            .get(base)
            .is_some_and(|cur| cur.starts_with(STORAGE_WORD_PREFIX))
        {
            return None;
        }
        if integer_only {
            let rhs = Self::parse_plain_signed_decimal(value)?;
            let cur_num = match self.shell_state.env_vars.get(base) {
                Some(cur)
                    if cur
                        .trim_matches(|c: char| c.is_ascii_whitespace())
                        .is_empty() =>
                {
                    0i64
                }
                Some(cur) => Self::parse_plain_signed_decimal(cur)?,
                None => 0i64,
            };
            let sum = crate::executor::arithmetic::intmax_append_sum(
                i128::from(cur_num),
                i128::from(rhs),
            );
            let allexport = self.shell_state.env_vars.shell_option_enabled("allexport");
            self.pending_scalar_assignment = false;
            match self.shell_state.variables.get_mut(base) {
                Some(v) => {
                    if v.readonly {
                        return None;
                    }
                    match &mut v.value {
                        crate::shell::ShellValue::Scalar(cur) => {
                            use std::fmt::Write as _;
                            cur.clear();
                            let _ = write!(cur, "{sum}");
                        }
                        _ => return None,
                    }
                }
                None => {
                    if self
                        .shell_state
                        .variables
                        .set(
                            base.to_string(),
                            crate::shell::Variable::scalar(sum.to_string()),
                        )
                        .is_err()
                    {
                        return None;
                    }
                }
            }
            if let Some(cur) = self.shell_state.env_vars.get_mut(base) {
                use std::fmt::Write as _;
                cur.clear();
                let _ = write!(cur, "{sum}");
            } else {
                self.shell_state
                    .env_vars
                    .insert(base.to_string(), sum.to_string());
            }
            if allexport {
                self.mark_exported(base);
            }
            return Some(true);
        }
        let allexport = self.shell_state.env_vars.shell_option_enabled("allexport");
        self.pending_scalar_assignment = false;
        match self.shell_state.variables.get_mut(base) {
            Some(v) => {
                if v.readonly {
                    return None;
                }
                match &mut v.value {
                    crate::shell::ShellValue::Scalar(cur) => {
                        if let Some(ecur) = self.shell_state.env_vars.get_mut(base) {
                            cur.push_str(value);
                            ecur.push_str(value);
                        } else {
                            cur.push_str(value);
                            self.shell_state
                                .env_vars
                                .insert(base.to_string(), cur.clone());
                        }
                    }
                    _ => return None,
                }
            }
            None => {
                if let Some(ecur) = self.shell_state.env_vars.get_mut(base) {
                    ecur.push_str(value);
                    let updated = ecur.clone();
                    let _ = self
                        .shell_state
                        .variables
                        .set(base.to_string(), crate::shell::Variable::scalar(updated));
                } else {
                    if self
                        .shell_state
                        .variables
                        .set(base.to_string(), crate::shell::Variable::scalar(value))
                        .is_err()
                    {
                        return None;
                    }
                    self.shell_state
                        .env_vars
                        .insert(base.to_string(), value.to_string());
                }
            }
        }
        if allexport {
            self.mark_exported(base);
        }
        Some(true)
    }
}

#[cfg(test)]
mod scalar_append_tests {
    use super::Executor;

    #[test]
    fn plain_signed_decimal_admission() {
        assert_eq!(Executor::parse_plain_signed_decimal("0"), Some(0));
        assert_eq!(Executor::parse_plain_signed_decimal("42"), Some(42));
        assert_eq!(Executor::parse_plain_signed_decimal(" -7 "), Some(-7));
        assert_eq!(Executor::parse_plain_signed_decimal("+15"), Some(15));
        assert_eq!(Executor::parse_plain_signed_decimal("010"), None);
        assert_eq!(Executor::parse_plain_signed_decimal("0x10"), None);
        assert_eq!(Executor::parse_plain_signed_decimal("1+2"), None);
        assert_eq!(Executor::parse_plain_signed_decimal(""), None);
    }
}
