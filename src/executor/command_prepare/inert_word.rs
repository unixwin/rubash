//! Command words that expand to themselves modulo plain scalar lookups.
//!
//! A word made only of inert literal bytes and `$name` / `${name}`
//! references to set, plain scalar variables whose values are inert too has
//! exactly one result: the concatenation. GNU subst.c:11229
//! expand_word_internal copies every such byte, no field splitting happens
//! (no value byte is in $IFS) and pathname expansion has no metacharacter to
//! act on. Admitting the word here skips the whole expansion pipeline, which
//! matters most for brace products (`{1..4096}$l` is 4096 such words).

use super::super::*;

/// The byte class of `is_expand_fast_literal_word`: no quoting, expansion,
/// brace, tilde, glob, assignment or carrier syntax.
fn is_inert_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
        || matches!(
            byte,
            b'_' | b'.' | b'/' | b':' | b',' | b'-' | b'+' | b'%' | b'@'
        )
}

/// Variables whose read is computed rather than a stored scalar.
fn is_computed_name(name: &str) -> bool {
    name.starts_with("BASH")
        || matches!(
            name,
            "_" | "SECONDS"
                | "EPOCHSECONDS"
                | "EPOCHREALTIME"
                | "RANDOM"
                | "SRANDOM"
                | "FUNCNAME"
                | "GROUPS"
                | "LINENO"
                | "SHELLOPTS"
                | "PIPESTATUS"
                | "HISTCMD"
                | "DIRSTACK"
        )
}

impl Executor {
    /// The expansion of `word` when it belongs to the class described in the
    /// module docs; `None` (never an error, never a side effect) otherwise.
    pub(super) fn expand_inert_scalar_word(&self, word: &str) -> Option<String> {
        let bytes = word.as_bytes();
        let mut out = String::with_capacity(word.len() + 8);
        let mut literal_start = 0;
        let mut index = 0;
        while index < bytes.len() {
            if is_inert_byte(bytes[index]) {
                index += 1;
                continue;
            }
            if bytes[index] != b'$' {
                return None;
            }
            out.push_str(&word[literal_start..index]);
            let braced = bytes.get(index + 1) == Some(&b'{');
            let start = index + 1 + usize::from(braced);
            let mut end = start;
            while end < bytes.len() && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_') {
                end += 1;
            }
            if end == start || bytes[start].is_ascii_digit() {
                return None;
            }
            index = end;
            if braced {
                if bytes.get(end) != Some(&b'}') {
                    return None;
                }
                index += 1;
            }
            literal_start = index;
            self.push_inert_scalar_value(&word[start..end], &mut out)?;
        }
        out.push_str(&word[literal_start..]);
        // An empty result is an unquoted null: word removal is the
        // pipeline's decision.
        (!out.is_empty()).then_some(out)
    }

    fn push_inert_scalar_value(&self, name: &str, out: &mut String) -> Option<()> {
        if is_computed_name(name) {
            return None;
        }
        let attrs = self.shell_state.env_vars.attr_of(name);
        if attrs.nameref || attrs.array || attrs.assoc || attrs.declared_unset {
            return None;
        }
        // Unset names (nounset diagnostics) fall through to the pipeline.
        let value = self.shell_variable_value(name)?;
        let ifs = self
            .shell_state
            .env_vars
            .get("IFS")
            .map_or(" \t\n", String::as_str);
        // Only an inert byte can be both admitted and in $IFS; with the
        // default $IFS the second test reads nothing.
        if !value.bytes().all(is_inert_byte)
            || ifs
                .bytes()
                .any(|byte| is_inert_byte(byte) && value.as_bytes().contains(&byte))
        {
            return None;
        }
        out.push_str(&value);
        Some(())
    }
}
