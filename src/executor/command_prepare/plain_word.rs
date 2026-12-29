//! A word made only of inert text and plain `$name` reads.
//!
//! Such a word expands to the splice of its values: one field, nothing to
//! glob, no side effect. Every other shape, and every value that could
//! split, glob or carry a marker, takes the full pipeline.

use super::*;
use crate::executor::declare_local::is_ordinary_name;
use crate::executor::markers::{contains_word_marker_bytes, PARAM_NAME_END_MARKER};

/// Bytes no splitting (under a default IFS), glob, brace or tilde pass
/// reacts to.
fn inert_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
        || matches!(
            byte,
            b'_' | b'.' | b'/' | b':' | b',' | b'=' | b'-' | b'+' | b'@' | b'%'
        )
}

impl Executor {
    /// The expansion of an operand word this module can prove, else `None`.
    pub(super) fn plain_parameter_word(
        &self,
        cmd: &CommandNode,
        index: usize,
        word: &str,
        raw: Option<&str>,
    ) -> Option<String> {
        let raw = raw?;
        // GNU arrayfunc.c:334 assign_array_element evaluates the index
        // at bind time. A parser-marked standalone assignment with an
        // inert subscript needs no whole-word expansion before that.
        // Never infer assignment context from brackets in an operand.
        if index == 0 && cmd.words.len() == 1 && cmd.array_element_assignments.len() == 1 {
            let assignment = &cmd.array_element_assignments[0];
            let key = assignment.subscript_metadata.raw.as_str();
            if assignment.word_index != Some(0)
                || !cmd.assignments.is_empty()
                || !cmd.process_substitutions.is_empty()
                || self.pipeline_stage_word_memo.borrow().is_some()
                || key.is_empty()
                || !key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_+-%/".contains(&b))
                || !is_shell_name(&assignment.name)
                || !crate::executor::assignment_expansion::cooked_is_source_text(word, raw)
            {
                return None;
            }
            let (left, rhs) = raw.split_once('=')?;
            if left
                .strip_prefix(&assignment.name)?
                .strip_prefix('[')?
                .strip_suffix(']')?
                != key
            {
                return None;
            }
            let plain = |s: &str| {
                s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
            };
            if plain(rhs) && raw == word {
                return Some(word.to_owned());
            }
            let name = rhs.strip_prefix('$')?;
            if !is_ordinary_name(name) || self.shell_state.env_vars.shell_option_enabled("nounset")
            {
                return None;
            }
            let value = self.plain_parameter_value(name)?;
            return plain(&value).then(|| format!("{left}={value}"));
        }
        let inner = raw
            .strip_prefix('"')
            .and_then(|rest| rest.strip_suffix('"'));
        let quoted = inner.is_some();
        let text = inner.unwrap_or(raw);
        if index == 0
            || !text.contains('$')
            || !word
                .chars()
                .filter(|&c| c != PARAM_NAME_END_MARKER)
                .eq(text.chars())
            || cmd.words.first().is_some_and(|head| head == "[[")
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
            // `"name=(...)"` has expansion rules of its own under eval.
            || (quoted && text.split_once('=').is_some_and(|(name, _)| is_shell_name(name)))
        {
            return None;
        }
        let ifs = self.shell_state.env_vars.get("IFS");
        let bytes = text.as_bytes();
        let mut out = String::with_capacity(text.len() + 8);
        let mut at = 0;
        // A quoted word splits nothing; its other bytes can pick up the
        // glob carrier in the full pipeline.
        let keeps_byte = |byte: u8| {
            if quoted {
                byte == b' ' || inert_byte(byte)
            } else {
                inert_byte(byte) && !ifs.is_some_and(|ifs| ifs.as_bytes().contains(&byte))
            }
        };
        while at < bytes.len() {
            if bytes[at] != b'$' {
                let literal = bytes[at] == b' ' && quoted || inert_byte(bytes[at]);
                if !literal {
                    return None;
                }
                out.push(char::from(bytes[at]));
                at += 1;
                continue;
            }
            let braced = bytes.get(at + 1) == Some(&b'{');
            let start = at + 1 + usize::from(braced);
            let mut end = start;
            if bytes
                .get(end)
                .is_some_and(|byte| matches!(byte, b'1'..=b'9'))
            {
                end += 1;
            } else {
                while bytes
                    .get(end)
                    .is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
                {
                    end += 1;
                }
            }
            if end == start || (braced && bytes.get(end) != Some(&b'}')) {
                return None;
            }
            let value = self.plain_parameter_value(&text[start..end])?;
            // An empty unquoted value could remove the whole word.
            let keeps = (quoted || !value.is_empty()) && value.bytes().all(keeps_byte);
            if !keeps || contains_word_marker_bytes(&value) {
                return None;
            }
            out.push_str(&value);
            at = end + usize::from(braced);
        }
        Some(out)
    }

    /// The value of a set positional parameter or ordinary scalar variable.
    fn plain_parameter_value(&self, name: &str) -> Option<String> {
        if let [digit @ b'1'..=b'9'] = name.as_bytes() {
            return self
                .shell_state
                .positional_window()
                .get(usize::from(digit - b'1'))
                .cloned();
        }
        if !is_ordinary_name(name) || self.dynamic_parameter_value(name).is_some() {
            return None;
        }
        let attrs = self.shell_state.env_vars.attr_of(name);
        if attrs.nameref || attrs.array || attrs.assoc {
            return None;
        }
        self.shell_variable_value(name)
            .or_else(|| self.session_env_var_exact(name))
            .filter(|value| !value.starts_with(STORAGE_WORD_PREFIX))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standalone_element_keeps_subscript_for_binding() {
        let mut executor = Executor::new();
        executor
            .execute_ast(&crate::parser::parse(&crate::lexer::tokenize("i=7")))
            .unwrap();
        for (source, expected) in [
            ("a[i%64]=x", Some("a[i%64]=x")),
            ("a[i]=$i", Some("a[i]=7")),
            ("a[$i]=x", None),
            ("a[1]=~", None),
            ("a[1]='x'", None),
        ] {
            let ast = crate::parser::parse(&crate::lexer::tokenize(source));
            let cmd = &ast.commands[0];
            let result = executor.plain_parameter_word(
                cmd,
                0,
                &cmd.words[0],
                Some(&cmd.word_metadata[0].raw),
            );
            assert_eq!(result.as_deref(), expected, "{source}");
        }
    }

    #[test]
    fn a_spliced_word_equals_the_full_expansion() {
        let mut executor = Executor::new();
        let setup = "i=7; x=ab.c; e=; s='a b'; g='*'; set -- p1 p2; declare -a arr=(1 2)";
        let ast = crate::parser::parse(&crate::lexer::tokenize(setup));
        executor.execute_ast(&ast).expect("setup runs");
        for (word, admitted) in [
            ("$i", true),
            ("x$i", true),
            ("r$i=1", true),
            ("dr$i=$i", true),
            ("di=$i+1", true),
            ("${x}y", true),
            ("a=$1", true),
            ("$2$10", true),
            ("\"$i\"", true),
            ("\"a $s $e\"", true),
            ("\"$g\"", false),
            ("\"[$i]\"", false),
            ("$e", false),
            ("$s", false),
            ("$g", false),
            ("$unset", false),
            ("$arr", false),
            ("$9", false),
            ("~/$i", false),
            ("$i*", false),
            ("$i{a,b}", false),
            ("$RANDOM", false),
            ("$HOME", false),
            ("${i:-1}", false),
            ("$((i+1))", false),
            ("\"x=($i)\"", false),
            ("a'b'$i", false),
        ] {
            for head in ["echo", "declare", "eval"] {
                let source = format!("{head} {word}");
                let ast = crate::parser::parse(&crate::lexer::tokenize(&source));
                let cmd = &ast.commands[0];
                let raw = cmd.word_metadata.get(1).map(|m| m.raw.clone());
                let spliced = executor.plain_parameter_word(cmd, 1, &cmd.words[1], raw.as_deref());
                assert_eq!(
                    spliced.is_some(),
                    admitted,
                    "{source} {:?} {:?}",
                    cmd.words[1],
                    raw
                );
                if let Some(spliced) = spliced {
                    let full = executor.expand_command_word(cmd, 1, &cmd.words[1], raw.as_deref());
                    assert_eq!(full, vec![spliced], "{source}");
                }
            }
        }
    }
}
