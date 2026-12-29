//! Evaluate the typed `${...}` form (`parser::braced_word`) on a plain
//! value, and tell the expansion-error pre-scan which commands it cannot
//! report anything about.

use super::*;
use crate::parser::braced_word::{visit_parts, BracedOp, BracedWord, Part};
use std::borrow::Cow;

/// Bytes on which every later marker, quoting and locale pass is the identity.
fn plain_text(value: &str) -> bool {
    // Whole blocks without an early exit, so the compiler can vectorize.
    let plain = |b: u8| (0x20..0x7f).contains(&b) | (b == b'\n') | (b == b'\t');
    value
        .as_bytes()
        .chunks(64)
        .all(|block| block.iter().fold(true, |ok, &b| ok & plain(b)))
}

/// Text no later marker pass can touch: no control byte but newline and tab,
/// and nothing in the private-use range the carriers live in. Unlike
/// `plain_text` it admits multibyte characters, which the transforms' own
/// functions handle by locale.
fn marker_free(value: &str) -> bool {
    plain_text(value)
        || value.chars().all(|c| {
            matches!(c, '\n' | '\t')
                || !c.is_control() && !(0xe000..=0xf8ff).contains(&u32::from(c))
        })
}

impl Executor {
    /// The value `name` reads when nothing about the read can be observed:
    /// outer `None` means the general walker has to do it.
    fn typed_scalar(&self, name: &str) -> Option<Option<&str>> {
        if name == "_" {
            return None;
        }
        // Order matters: the name list refuses RANDOM before anything can
        // draw from it.
        let value = self.plain_scalar_value_ref(name)?;
        self.dynamic_parameter_value(name)
            .is_none()
            .then_some(value)
    }

    /// The parameter's value (`None` = unset) for a typed word. Reads only.
    fn typed_parameter<'a>(&'a self, word: &BracedWord<'_>) -> Option<Option<Cow<'a, str>>> {
        // `${!r}` on a nameref is its target's name and `${r@A}` spells it;
        // every other operator reads through to the target's value.
        if matches!(word.op, BracedOp::Indirect | BracedOp::Transform(_))
            && self.shell_state.env_vars.attr_of(word.name).nameref
        {
            return None;
        }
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
        let admitted = match word.op {
            // Escape decoding and prompt decoding can write carrier bytes,
            // and a prompt string with `$` or a backquote runs code: all of
            // that stays with the walker.
            BracedOp::Transform(letter) => value.as_deref().is_none_or(|v| {
                marker_free(v)
                    && match letter {
                        b'E' => !v.contains('\\'),
                        b'P' => !v.contains(['$', '`', '\\']),
                        _ => true,
                    }
            }),
            _ => value.as_deref().is_none_or(plain_text),
        };
        admitted.then_some(value)
    }

    /// Concatenate literal text and typed references, or `None` to leave the
    /// word to the general passes. Every refusal happens before any side
    /// effect. `literal` admits the bytes between references and `admit` the
    /// text each reference produced.
    fn expand_typed_parts(
        &self,
        text: &str,
        literal: impl Fn(u8) -> bool,
        admit: impl Fn(&str) -> bool,
    ) -> Option<String> {
        if !text.contains('$') || self.shell_state.env_vars.shell_option_enabled("nounset") {
            return None;
        }
        let mut out = String::new();
        visit_parts(text, |part| {
            match part {
                Part::Text(text) => {
                    text.bytes().all(&literal).then_some(())?;
                    out.push_str(text);
                }
                Part::Dollar(word) => {
                    let value = self.expand_typed_word(&word)?;
                    admit(&value).then_some(())?;
                    if out.is_empty() {
                        out = value;
                    } else {
                        out.push_str(&value);
                    }
                }
            }
            Some(())
        })?;
        Some(out)
    }

    /// The inside of a double-quoted word or assignment value: no splitting,
    /// globbing or tilde, so only quoting syntax has to be refused.
    pub(in crate::executor) fn expand_typed_quoted_body(&self, body: &str) -> Option<String> {
        self.expand_typed_parts(
            body,
            |b| {
                (0x20..0x7f).contains(&b) && !matches!(b, b'"' | b'\\' | b'`')
                    || matches!(b, b'\n' | b'\t')
            },
            |_| true,
        )
    }

    /// An unquoted assignment value: no splitting or globbing.
    pub(in crate::executor) fn expand_typed_assignment_body(&self, body: &str) -> Option<String> {
        self.expand_typed_parts(
            body,
            |b| b.is_ascii_alphanumeric() || FAST_RHS_LITERAL.contains(&b),
            |_| true,
        )
    }

    /// An unquoted command word. Only the inert bytes of
    /// `is_expand_fast_literal_word` may appear, none of them in `$IFS`, and
    /// the result may not be empty: splitting, globbing and null-word removal
    /// all stay with the pipeline.
    pub(in crate::executor) fn expand_typed_unquoted_word(&self, word: &str) -> Option<String> {
        let inert = |b: u8| b.is_ascii_alphanumeric() || b"_./:,-+%@".contains(&b);
        let ifs = self
            .shell_state
            .env_vars
            .get("IFS")
            .map_or(" \t\n", String::as_str);
        // The default separators are not inert, so only a custom one can split.
        let splits = ifs.bytes().any(inert);
        self.expand_typed_parts(word, inert, |value| {
            value.bytes().all(inert)
                && !(splits && value.bytes().any(|b| ifs.as_bytes().contains(&b)))
        })
        .filter(|out| !out.is_empty())
    }

    // The caller has already checked nounset and the cooked/source
    // correspondence. A whole reference needs neither the parts visitor
    // nor a concatenation buffer. Keep the same parser and value gates.
    pub(in crate::executor) fn whole_replacement_rhs(&self, text: &str) -> Option<String> {
        let word = crate::parser::braced_word::parse_braced_word(text)?;
        if !matches!(word.op, BracedOp::Replace { .. }) {
            return None;
        }
        self.expand_typed_word(&word)
    }

    /// One typed reference; `set -u` is the caller's to refuse.
    fn expand_typed_word(&self, word: &BracedWord<'_>) -> Option<String> {
        let value = self.typed_parameter(word)?;
        let set = |colon: bool| value.as_deref().is_some_and(|v| !colon || !v.is_empty());
        let result = match word.op {
            BracedOp::Value | BracedOp::Indirect => value.unwrap_or_default().into_owned(),
            BracedOp::Length => value.map_or(0, |v| v.len()).to_string(),
            // The general path's own transform, on a value just admitted.
            BracedOp::Transform(letter) => {
                if word.subscript.is_some() {
                    return None;
                }
                let spec = format!("{}@{}", word.name, char::from(letter));
                self.expand_braced_transform_parameter(&spec)
                    .filter(|result| marker_free(result))?
            }
            // The value is ASCII (`plain_text`), so bytes are characters.
            BracedOp::Substring { offset, length } => value.map_or_else(String::new, |v| {
                let start = offset.min(v.len());
                let end = length.map_or(v.len(), |n| v.len().min(start + n));
                v[start..end].to_string()
            }),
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
                // The typed form admits no metacharacter but `*` and `?`, and no
                // `&`: anything else is a plain substring replacement.
                Some(value)
                    if !pattern.is_empty()
                        && !pattern.contains(['*', '?'])
                        && !self.nocasematch_enabled() =>
                {
                    if global {
                        value.replace(pattern, replacement)
                    } else {
                        // subst.c:9184 pat_subst, first literal match only.
                        // Size the result once, even for a growing replacement.
                        let Some((before, after)) = value.split_once(pattern) else {
                            return Some(value.into_owned());
                        };
                        let mut out =
                            String::with_capacity(before.len() + replacement.len() + after.len());
                        out.push_str(before);
                        out.push_str(replacement);
                        out.push_str(after);
                        out
                    }
                }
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
        let cannot_fail = |word: BracedWord<'_>| {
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
        let inert = |raw: &str| {
            let unquoted = raw
                .strip_prefix('"')
                .and_then(|r| r.strip_suffix('"'))
                .unwrap_or(raw);
            let typed = visit_parts(unquoted, |part| match part {
                Part::Text(text) => (!text.contains(['"', '\'', '\\', '`', '{'])).then_some(()),
                Part::Dollar(word) => cannot_fail(word).then_some(()),
            });
            // Other text: nothing that expands.
            typed.is_some() || !raw.contains('$') && !raw.contains('`')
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
    fn whole_replacement_matches_parts_and_reads_live_options() {
        let mut exec = Executor::new();
        for setup in ["v=foofoo", "v=FOOfoo", "shopt -s nocasematch", "unset v"] {
            exec.execute_ast(&crate::parser::parse(&crate::lexer::tokenize(setup)))
                .unwrap();
            for rhs in ["${v/foo/longer}", "${v//foo/x}", "${v/nope/x}", "${v/foo/}"] {
                assert_eq!(
                    exec.whole_replacement_rhs(rhs),
                    exec.expand_typed_assignment_body(rhs)
                );
            }
        }
        assert_eq!(exec.whole_replacement_rhs("${v/a/b}${v/b/c}"), None);
    }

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
