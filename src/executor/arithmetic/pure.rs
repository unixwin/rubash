//! `$((...))` bodies that only read: evaluated against the live variables
//! without rebuilding the text, scanning it, or copying the table.
//!
//! GNU expands `$x` into the text before parsing it. A leaf whose value is a
//! canonical decimal, delimited from its neighbours, parses the same as that
//! text would, so the body is compiled once with the leaves as operands.
//! Anything unproven, a write, or an error answers `None`, having changed
//! nothing, and the full path runs.

use super::parser::compiled::{self, PureLeaf, PureSubscript};
use crate::executor::Executor;

/// A canonical decimal: no leading zero (octal), no sign but `-`.
fn canonical(text: &str) -> Option<i64> {
    let digits = text.strip_prefix('-').unwrap_or(text).as_bytes();
    let plain = !digits.is_empty()
        && digits.len() <= 18
        && digits.iter().all(u8::is_ascii_digit)
        && (digits.len() == 1 || digits[0] != b'0')
        && text != "-0";
    plain.then(|| text.parse().ok())?
}

/// Printable ASCII: no carrier bytes, and one byte per character in every
/// locale.
pub(in crate::executor) fn plain_text(text: &str) -> bool {
    text.bytes().all(|byte| matches!(byte, b' '..=b'~'))
}

impl Executor {
    /// A set scalar variable whose read is only a table lookup.
    pub(in crate::executor) fn live_scalar(&self, name: &str) -> Option<&str> {
        if !self.live_name(name) {
            return None;
        }
        let attrs = self.shell_state.env_vars.attr_of(name);
        if attrs.nameref || attrs.array || attrs.assoc {
            return None;
        }
        let value = self.shell_state.env_vars.get(name)?;
        (!value.starts_with(crate::executor::markers::STORAGE_WORD_PREFIX))
            .then_some(value.as_str())
    }

    fn live_name(&self, name: &str) -> bool {
        !name.starts_with("__RUBASH_")
            && !super::arith_parse_cache_is_dynamic(name)
            && !crate::locale::is_locale_family_name(name)
            && self.dynamic_parameter_value(name).is_none()
    }

    /// A set element of an indexed array, from its typed cell.
    pub(in crate::executor) fn live_element(&self, name: &str, index: i64) -> Option<&str> {
        let attrs = self.shell_state.env_vars.attr_of(name);
        if index < 0
            || !attrs.array
            || attrs.assoc
            || attrs.nameref
            || !self.live_name(name)
            || self.shell_state.env_vars.array_cells_dirty()
        {
            return None;
        }
        self.shell_state.variables.indexed_element(name, index)
    }

    pub(in crate::executor) fn live_subscript(&self, subscript: &PureSubscript) -> Option<i64> {
        match subscript {
            PureSubscript::Literal(index) => Some(*index),
            PureSubscript::Name(name) | PureSubscript::Var(name) => {
                canonical(self.live_scalar(name)?)
            }
            PureSubscript::Quoted(_) => None,
            PureSubscript::Expr(text) => i64::try_from(self.pure_arith_value(text)?).ok(),
        }
    }

    /// `${name[sub]}` with an optional default. An associative key is taken
    /// as it stands or from a plain variable. An absent indexed element cannot
    /// be told from an unproven one here, so it never takes the default.
    fn braced_element(
        &self,
        name: &str,
        subscript: &PureSubscript,
        default: Option<i64>,
    ) -> Option<i64> {
        let attrs = self.shell_state.env_vars.attr_of(name);
        if !attrs.assoc {
            return canonical(self.live_element(name, self.live_subscript(subscript)?)?);
        }
        if attrs.nameref || name.starts_with("BASH_") || !self.live_name(name) {
            return None;
        }
        let number;
        let key = match subscript {
            PureSubscript::Literal(index) => {
                number = index.to_string();
                number.as_str()
            }
            PureSubscript::Name(word) => word.as_str(),
            PureSubscript::Var(variable) | PureSubscript::Quoted(variable) => {
                self.live_scalar(variable)?
            }
            PureSubscript::Expr(_) => return None,
        };
        // `@` and `*` name the whole array, and an empty key is diagnosed.
        if matches!(key, "" | "@" | "*") || !plain_text(key) {
            return None;
        }
        match self.assoc_element_value_settled(name, key)? {
            Some(value) if !value.is_empty() => canonical(&value),
            _ => default,
        }
    }

    fn pure_leaf(&self, leaf: &PureLeaf) -> Option<i64> {
        match leaf {
            PureLeaf::Scalar(name) => canonical(self.live_scalar(name)?),
            PureLeaf::Positional(number) => canonical(
                self.shell_state
                    .positional_window()
                    .get(number.checked_sub(1)?)?,
            ),
            PureLeaf::Count => i64::try_from(self.shell_state.positional_window().len()).ok(),
            PureLeaf::Length(name) => {
                let value = self.live_scalar(name)?;
                plain_text(value).then_some(value.len() as i64)
            }
            PureLeaf::Element(name, subscript) => {
                canonical(self.live_element(name, self.live_subscript(subscript)?)?)
            }
            PureLeaf::Braced(name, subscript, default) => {
                self.braced_element(name, subscript, *default)
            }
            PureLeaf::ElementLength(name, subscript) => {
                let value = self.live_element(name, self.live_subscript(subscript)?)?;
                plain_text(value).then_some(value.len() as i64)
            }
        }
    }

    /// The value of a `$((body))` that has no side effect and cannot fail.
    pub(in crate::executor) fn pure_arith_value(&self, body: &str) -> Option<i128> {
        let template = compiled::lookup_or_compile_template(body)?;
        template.eval(
            &|leaf, after_sign| {
                let value = self.pure_leaf(leaf)?;
                // `a-$x` with a negative x is `a--1` as text.
                (value >= 0 || !after_sign).then_some(value)
            },
            &|name| canonical(self.live_scalar(name)?),
        )
    }
}

#[cfg(test)]
mod tests {
    use crate::executor::Executor;

    fn run(source: &str) -> Executor {
        let mut executor = Executor::new();
        let ast = crate::parser::parse(&crate::lexer::tokenize(source));
        executor.execute_ast(&ast).expect("setup runs");
        executor
    }

    #[test]
    fn pure_bodies_answer_and_the_rest_decline() {
        let executor = run("x=3; neg=-2; e=1+2; o=08; s=abc; V=(4 5); set -- 7");
        for (body, expected) in [
            ("x+1", Some(4)),
            ("$x*2 + ${x}", Some(9)),
            ("${#s}+$#+$1", Some(11)),
            ("V[1]+${V[0]}+${#V[0]}", Some(10)),
            ("V[1]+${V[x-3]}", Some(9)),
            ("V[x%2]+V[(x-1)/2]", Some(10)),
            ("V[x&1]*10+V[x^3]+V[x&0|1]", Some(59)),
            ("V[x&x++]", None),
            ("V[x++]", None),
            ("V[x-4]", None),
            ("V[nope+1]", None),
            ("$neg*2", Some(-4)),
            ("5-$neg", None),
            ("$e*2", None),
            ("e*2", None),
            ("$o", None),
            ("$x$x", None),
            ("1$x", None),
            ("x++", None),
            ("x||$x++", None),
            ("x?2:$x++", None),
            ("0&&++$x", None),
            ("0&&$x=1", None),
            ("0&&${x}--", None),
            ("x||${V[0]}+=1", None),
            ("$x=1", None),
            ("x/0", None),
            ("0?$unset:1", None),
            ("0?unset:1", Some(1)),
            ("unset+1", None),
            ("RANDOM", None),
            ("\"1\"", None),
            ("$(echo 1)", None),
        ] {
            assert_eq!(executor.pure_arith_value(body), expected, "{body}");
        }
    }

    #[test]
    fn a_random_subscript_in_an_element_write_draws_once() {
        // GNU's first draw after seed 1 is 16807.
        let executor = run("RANDOM=1; a[$RANDOM]=1");
        assert_eq!(executor.live_element("a", 16807), Some("1"));
    }

    #[test]
    fn associative_reads_answer_only_what_the_cell_proves() {
        let executor = run("declare -A f=([k]=4 ['a b']=7 [w]=x); declare -a n=(3); \
             k=k; l='a b'; m=none; at=@; e=");
        for (body, expected) in [
            ("${f[k]}+1", Some(5)),
            ("${f[$k]}+${f[\"$l\"]}", Some(11)),
            ("${f[\"$m\"]:-0}+1", Some(1)),
            ("5-${f[\"$m\"]:--1}", None),
            ("${f[m]:-9}", Some(9)),
            ("${f[$m]}+1", None),
            ("${f[w]:-0}", None),
            ("${f[\"$at\"]:-0}", None),
            ("${f[\"$e\"]:-0}", None),
            ("${f[\"$unset\"]:-0}", None),
            ("${f[k]:-x}", None),
            ("f[k]+1", None),
            ("${n[0]:-8}", Some(3)),
            ("${n[1]:-8}", None),
            ("${n[\"$e\"]}", None),
            ("${g[k]:-0}", None),
        ] {
            assert_eq!(executor.pure_arith_value(body), expected, "{body}");
        }
    }

    #[test]
    fn a_fast_operator_rhs_equals_the_walker() {
        let mut executor = run("x='k=v a/b.c'; V=('p q'); i=0");
        for raw in [
            "${#x}",
            "${x:2}",
            "${x:1:3}",
            "${x#*=}",
            "${x##* }",
            "${x%/*}",
            "${x%%=*}",
            "${x// /_}",
            "${x/\\ /_}",
            "${x//\\//-}",
            "${x#k=}",
            "${x%c}",
            "${V[i]/ /}",
            "${#V[0]}",
            "$((${#x}+1))",
        ] {
            let fast = executor.fast_operator_rhs(raw, Some(raw));
            let full = executor.expand_assignment_value("y", raw);
            assert_eq!(fast, Some(full), "{raw}");
        }
    }
}
