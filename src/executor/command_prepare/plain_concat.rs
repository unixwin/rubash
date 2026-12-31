//! A double-quoted word made only of literal text and plain scalar
//! `$name` / `${name}` parameters.
//!
//! GNU subst.c:11229 expand_word_internal copies the literal characters and
//! appends each parameter value (param_expand, subst.c:10464); inside double
//! quotes nothing is split or globbed, so the word is the concatenation.
//! Admission is a whitelist: every shape or shell state that is not modelled
//! here returns `None` and takes the general expansion.

use super::*;
use crate::executor::markers::{
    PARAM_NAME_END_MARKER, QUOTED_WORD_VALUE_PREFIX, STORAGE_WORD_PREFIX,
};

enum Segment<'a> {
    Literal(&'a str),
    Name(&'a str),
}

/// Bytes that are never a marker carrier and never need a locale.
fn plain_byte(byte: u8) -> bool {
    matches!(byte, b' '..=b'~' | b'\t' | b'\n')
}

/// Splits `inner` (the text between the quotes) or declines it.
fn segments(inner: &str) -> Option<Vec<Segment<'_>>> {
    if !inner
        .bytes()
        .all(|b| plain_byte(b) && !matches!(b, b'"' | b'\\' | b'`'))
    {
        return None;
    }
    let name_end = |text: &str| {
        text.bytes()
            .position(|b| !(b.is_ascii_alphanumeric() || b == b'_'))
            .unwrap_or(text.len())
    };
    let mut out = Vec::with_capacity(4);
    let mut rest = inner;
    let mut parameters = 0usize;
    while let Some(dollar) = rest.find('$') {
        if dollar > 0 {
            out.push(Segment::Literal(&rest[..dollar]));
        }
        let after = &rest[dollar + 1..];
        let (name, next) = match after.strip_prefix('{') {
            Some(body) => {
                let end = name_end(body);
                (&body[..end], body[end..].strip_prefix('}')?)
            }
            None => after.split_at(name_end(after)),
        };
        if !is_shell_name(name) {
            return None;
        }
        out.push(Segment::Name(name));
        parameters += 1;
        rest = next;
    }
    if parameters == 0 {
        return None;
    }
    if !rest.is_empty() {
        out.push(Segment::Literal(rest));
    }
    Some(out)
}

/// `true` when the lexed word is `inner` plus only the lexer's quote and
/// name-end records, so no rewrite (alias, locale, brace) happened to it.
fn cooked_matches(cooked: &str, inner: &str) -> bool {
    let cooked = cooked
        .strip_prefix([STORAGE_WORD_PREFIX, QUOTED_WORD_VALUE_PREFIX])
        .unwrap_or(cooked);
    cooked
        .chars()
        .filter(|&c| c != PARAM_NAME_END_MARKER)
        .eq(inner.chars())
}

impl Executor {
    /// A literal or a concatenation of literals and stored scalar reads
    /// can be sized without executing shell code. The document expander
    /// still owns quote removal and the actual bytes (redir.c heredoc_expand).
    #[cfg(target_os = "linux")]
    pub(super) fn passive_document_word(&self, raw: &str) -> bool {
        let inner = raw
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .unwrap_or(raw);
        if !inner.contains(['$', '`']) {
            return true;
        }
        segments(inner).is_some_and(|parts| {
            parts.iter().all(|part| match part {
                Segment::Literal(_) => true,
                Segment::Name(name) => self.plain_scalar_value_ref(name).flatten().is_some(),
            })
        })
    }

    /// Expansion of the quoted word `raw` (lexed as `cooked`), or `None`.
    pub(in crate::executor) fn expand_plain_quoted_concat(
        &self,
        cooked: &str,
        raw: &str,
    ) -> Option<String> {
        let inner = raw.strip_prefix('"')?.strip_suffix('"')?;
        let segments = segments(inner)?;
        if !cooked_matches(cooked, inner) || !self.plain_concat_state_allows() {
            return None;
        }
        let mut value = String::with_capacity(inner.len() + 16);
        for segment in segments {
            match segment {
                Segment::Literal(text) => value.push_str(text),
                Segment::Name(name) => value.push_str(self.plain_concat_parameter(name)?),
            }
        }
        Some(value)
    }

    /// A set scalar with no attribute but export; specials, dynamic
    /// variables, arrays, namerefs and unset names decline.
    fn plain_concat_parameter(&self, name: &str) -> Option<&str> {
        let mut attrs = self.shell_state.env_vars.attr_of(name);
        attrs.exported = false;
        if !attrs.is_empty() || name.starts_with("BASH") || name.starts_with("__") {
            return None;
        }
        let value = self.plain_scalar_value_ref(name)??;
        value.bytes().all(plain_byte).then_some(value)
    }

    /// Shell states whose expansion behaviour is left to the general path.
    fn plain_concat_state_allows(&self) -> bool {
        let env = &self.shell_state.env_vars;
        ![
            "nounset",
            "xtrace",
            "verbose",
            "noexec",
            "restricted",
            "allexport",
            "functrace",
        ]
        .iter()
        .any(|option| env.shell_option_enabled(option))
            && !self.posix_mode_enabled()
            && crate::builtins::trap::get_trap_action_fast_ref(env, "DEBUG").is_none()
            && crate::builtins::trap::get_trap_action_fast_ref(env, "ERR").is_none()
    }

    /// The command-word form: [`Self::expand_plain_quoted_concat`] for a word
    /// of a command that gives quoted operands no extra meaning.
    pub(super) fn plain_quoted_concat_word(
        &self,
        cmd: &CommandNode,
        index: usize,
        word: &str,
        raw: Option<&str>,
    ) -> Option<String> {
        let raw = raw?;
        if !raw.starts_with('"')
            || !cmd.assignments.is_empty()
            || !cmd.process_substitutions.is_empty()
            || cmd.conditional_command.is_some()
            || cmd.words.first().is_some_and(|first| first == "[[")
            || cmd
                .word_metadata
                .get(index)
                .is_none_or(|metadata| !metadata.process_substitutions.is_empty())
            || cmd
                .array_element_assignments
                .iter()
                .any(|assignment| assignment.word_index == Some(index))
            || assignment_builtin_receives_assignment_word(cmd, index, word)
            || compound_assignment_operand_word(cmd, index, word)
        {
            return None;
        }
        // eval has its own reading of a quoted `name=(...)` operand.
        if raw.contains('(') && cmd.words.first().is_some_and(|first| first == "eval") {
            return None;
        }
        self.expand_plain_quoted_concat(word, raw)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_literals_and_named_parameters_are_admitted() {
        for inner in ["o_$i=v$i", "${a}b", "a$b$c", "x {a,b} *? $_y"] {
            assert!(segments(inner).is_some(), "{inner}");
        }
        for inner in [
            "literal", "$1", "$@", "$*", "$?", "a$", "$(x)", "$((1))", "${#a}", "${a:-b}",
            "${a[0]}", "${!a}", "$[1]", "a\\$b", "`x`$a", "a\"$b", "\u{e9}$a",
        ] {
            assert!(segments(inner).is_none(), "{inner}");
        }
        assert!(segments(&format!("{PARAM_NAME_END_MARKER}$a")).is_none());
    }

    #[test]
    fn rewritten_words_do_not_match_their_raw_text() {
        assert!(cooked_matches(
            &format!("{STORAGE_WORD_PREFIX}${{a}}"),
            "${a}"
        ));
        assert!(cooked_matches(
            &format!("a$b{PARAM_NAME_END_MARKER}"),
            "a$b"
        ));
        assert!(!cooked_matches("other", "a$b"));
    }
}
