//! Evaluate the typed `${...}` form (`parser::braced_word`) on a plain
//! value, and tell the expansion-error pre-scan which commands it cannot
//! report anything about.

use super::*;
use crate::parser::braced_word::{parse_braced_word, BracedOp, BracedWord};
use std::borrow::Cow;

/// Bytes on which every later marker, quoting and locale pass is the identity.
fn plain_text(value: &str) -> bool {
    value
        .bytes()
        .all(|b| (0x20..0x7f).contains(&b) || b == b'\n' || b == b'\t')
}

impl Executor {
    /// The value `name` reads when nothing about the read can be observed:
    /// outer `None` means the general walker has to do it.
    fn typed_scalar(&self, name: &str) -> Option<Option<&str>> {
        // Order matters: the name list refuses RANDOM before anything can
        // draw from it.
        let value = self.plain_scalar_value_ref(name)?;
        self.dynamic_parameter_value(name)
            .is_none()
            .then_some(value)
    }

    /// The parameter's value (`None` = unset) for a typed word. Reads only.
    fn typed_parameter<'a>(&'a self, word: &BracedWord<'_>) -> Option<Option<Cow<'a, str>>> {
        let value = if let Some(key) = word.subscript {
            let attrs = self.shell_state.env_vars.attr_of(word.name);
            // An indexed subscript is arithmetic: only a decimal literal
            // reads no variable.
            let literal_index = key.len() < 10
                && key.bytes().all(|b| b.is_ascii_digit())
                && (key == "0" || !key.starts_with('0'));
            if attrs.nameref
                || !(attrs.assoc || attrs.array && literal_index)
                || self.dynamic_parameter_value(word.name).is_some()
                || matches!(word.name, "FUNCNAME" | "DIRSTACK" | "GROUPS" | "PIPESTATUS")
                || word.name.starts_with("BASH")
            {
                return None;
            }
            let element = self.array_element_parameter_value(&format!("{}[{key}]", word.name));
            // `printf -v m` on an associative array stores a bare scalar, which
            // the general walker reads as key `0`.
            if element.is_none()
                && attrs.assoc
                && self
                    .shell_state
                    .env_vars
                    .get(word.name)
                    .is_some_and(|storage| !storage.starts_with('('))
            {
                return None;
            }
            element.map(Cow::Owned)
        } else if word.op == BracedOp::Indirect {
            // GNU bash: `${!nameref}` expands to the name the nameref points
            // to, not an indirect lookup through the target's value.
            if self.shell_state.env_vars.attr_of(word.name).nameref {
                return None;
            }
            let target = self.typed_scalar(word.name)??;
            if !is_shell_name(target) {
                return None;
            }
            self.typed_scalar(target)?.map(Cow::Borrowed)
        } else {
            self.typed_scalar(word.name)?.map(Cow::Borrowed)
        };
        value.as_deref().is_none_or(plain_text).then_some(value)
    }

    /// Expand a whole-word typed `${...}`, or `None` to leave it to the
    /// general passes. Every refusal happens before any side effect.
    pub(in crate::executor) fn expand_typed_braced_word(&self, text: &str) -> Option<String> {
        let word = parse_braced_word(text)?;
        if self.shell_state.env_vars.shell_option_enabled("nounset") {
            return None;
        }
        let value = self.typed_parameter(&word)?;
        let set = |colon: bool| value.as_deref().is_some_and(|v| !colon || !v.is_empty());
        let result = match word.op {
            BracedOp::Value | BracedOp::Indirect => value.unwrap_or_default().into_owned(),
            BracedOp::Length => value.map_or(0, |v| v.len()).to_string(),
            BracedOp::Test { op, colon, word } => match (op, set(colon)) {
                (b'+', true) => word.to_string(),
                (b'+', false) => String::new(),
                (b'-', false) => word.to_string(),
                // `=` / `?` with nothing to assign or report.
                (_, true) => value.unwrap_or_default().into_owned(),
                (_, false) => return None,
            },
            BracedOp::Trim {
                suffix,
                longest,
                pattern,
            } => match value {
                None => String::new(),
                Some(value) => {
                    let operation = match (suffix, longest) {
                        (false, false) => PatternRemoval::ShortestPrefix,
                        (false, true) => PatternRemoval::LongestPrefix,
                        (true, false) => PatternRemoval::ShortestSuffix,
                        (true, true) => PatternRemoval::LongestSuffix,
                    };
                    remove_parameter_pattern(&value, pattern, operation, false)
                }
            },
            BracedOp::Replace {
                global,
                pattern,
                replacement,
            } => match value {
                None => String::new(),
                Some(value) => self.replace_patsub_pattern(&value, pattern, replacement, global),
            },
            BracedOp::Case {
                upper,
                all,
                pattern,
            } => {
                let operation = match (upper, all) {
                    (true, true) => CaseMod::UpperAll,
                    (true, false) => CaseMod::UpperFirst,
                    (false, true) => CaseMod::LowerAll,
                    (false, false) => CaseMod::LowerFirst,
                };
                value.map_or_else(String::new, |v| {
                    apply_parameter_case_mod(&v, operation, pattern)
                })
            }
        };
        Some(result)
    }

    /// True when every `${` of the command is a whole typed word, so the
    /// expansion-error pre-scan has no verdict to reach. The caller has
    /// already excluded `set -u`.
    pub(in crate::executor) fn command_braces_cannot_fail(&self, cmd: &CommandNode) -> bool {
        if !cmd.process_substitutions.is_empty()
            || cmd.word_metadata.len() < cmd.words.len()
            || cmd.assignment_raws.len() != cmd.assignments.len()
        {
            return false;
        }
        // A verdict that depends on a value is only good while no earlier
        // word or assignment of the same command can change that value.
        let alone = cmd.words.len() + cmd.assignments.len() == 1;
        let inert = |raw: &str| {
            let unquoted = raw
                .strip_prefix('"')
                .and_then(|r| r.strip_suffix('"'))
                .unwrap_or(raw);
            let Some(word) = parse_braced_word(unquoted) else {
                // Other text: nothing that expands.
                return !raw.contains('$') && !raw.contains('`');
            };
            // Reading these draws a number or follows a reference: leave the
            // pre-scan to read them exactly as often as it always has.
            if matches!(word.name, "RANDOM" | "SRANDOM")
                || self.shell_state.env_vars.attr_of(word.name).nameref
            {
                return false;
            }
            match word.op {
                BracedOp::Indirect => alone && self.typed_parameter(&word).is_some(),
                BracedOp::Test {
                    op: b'=' | b'?', ..
                } => {
                    alone
                        && self
                            .typed_parameter(&word)
                            .flatten()
                            .is_some_and(|value| !value.is_empty())
                }
                _ => true,
            }
        };
        cmd.word_metadata
            .iter()
            .take(cmd.words.len())
            .map(|metadata| metadata.raw.as_str())
            .chain(cmd.assignment_raws.iter().map(String::as_str))
            .all(|raw| !raw.is_empty() && inert(raw))
    }
}

#[cfg(test)]
mod nameref_indirect_tests {
    use crate::executor::Executor;

    #[test]
    fn indirect_expansion_of_nameref_yields_target_name() {
        let script = "t=hello\nhello=wrong\ndeclare -n nr=t\nnval=${!nr}\n";
        let tokens = crate::lexer::tokenize(script);
        let ast = crate::parser::parse(&tokens);
        let mut exec = Executor::new();
        exec.execute_ast(&ast).ok();
        assert_eq!(exec.last_exit_code(), 0);
        assert_eq!(exec.get_env("nval"), Some("t"));
    }
}
