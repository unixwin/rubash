//! An assignment RHS that is one `$((...))` or one `${...}` over plain text.
//!
//! The general walker scans and rebuilds the word several times before it
//! reaches the operator. The shapes here have one answer that needs no pass:
//! nothing to split, glob, diagnose or write. Anything else answers `None`.

use super::*;
use crate::executor::arithmetic::plain_text;
use crate::executor::arithmetic::PureSubscript;

/// A pattern of literal text with at most one `*`, at either end.
struct Pattern {
    star_before: bool,
    text: String,
    star_after: bool,
}

/// Ordinary pattern and replacement bytes: nothing that quotes, expands,
/// brackets, or that patsub_replacement or tilde expansion reads.
fn plain_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b" _.,:;=@+-%#/".contains(&byte)
}

/// Read a pattern up to the end, or up to an unescaped `stop`; also returns
/// what follows the `stop`.
fn pattern(source: &str, stop: Option<u8>, escapes: bool) -> Option<(Pattern, Option<&str>)> {
    let bytes = source.as_bytes();
    let mut out = Pattern {
        star_before: false,
        text: String::new(),
        star_after: false,
    };
    let mut at = 0;
    let mut rest = None;
    while at < bytes.len() {
        let byte = bytes[at];
        if Some(byte) == stop {
            rest = Some(&source[at + 1..]);
            break;
        }
        if byte == b'*' {
            if out.text.is_empty() && !out.star_before {
                out.star_before = true;
            } else if !out.star_after {
                out.star_after = true;
            } else {
                return None;
            }
        } else {
            if out.star_after {
                return None;
            }
            if byte == b'\\' && escapes {
                at += 1;
                let quoted = *bytes.get(at).filter(|b| matches!(b, b' '..=b'~'))?;
                out.text.push(char::from(quoted));
            } else if plain_byte(byte) {
                out.text.push(char::from(byte));
            } else {
                return None;
            }
        }
        at += 1;
    }
    Some((out, rest))
}

/// `${v#p}` and `${v##p}`.
fn remove_prefix<'a>(value: &'a str, pattern: &Pattern, longest: bool) -> Option<&'a str> {
    let text = pattern.text.as_str();
    Some(match (pattern.star_before, pattern.star_after) {
        (false, false) => value.strip_prefix(text).unwrap_or(value),
        (true, false) if text.is_empty() => {
            if longest {
                ""
            } else {
                value
            }
        }
        (true, false) => {
            let found = if longest {
                value.rfind(text)
            } else {
                value.find(text)
            };
            found.map_or(value, |at| &value[at + text.len()..])
        }
        (false, true) => match value.strip_prefix(text) {
            Some(_) if longest => "",
            Some(rest) => rest,
            None => value,
        },
        (true, true) => return None,
    })
}

/// `${v%p}` and `${v%%p}`.
fn remove_suffix<'a>(value: &'a str, pattern: &Pattern, longest: bool) -> Option<&'a str> {
    let text = pattern.text.as_str();
    Some(match (pattern.star_before, pattern.star_after) {
        (false, false) => value.strip_suffix(text).unwrap_or(value),
        (true, false) if text.is_empty() => {
            if longest {
                ""
            } else {
                value
            }
        }
        (true, false) => match value.strip_suffix(text) {
            Some(_) if longest => "",
            Some(rest) => rest,
            None => value,
        },
        (false, true) => {
            let found = if longest {
                value.find(text)
            } else {
                value.rfind(text)
            };
            found.map_or(value, |at| &value[..at])
        }
        (true, true) => return None,
    })
}

fn decimal(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let canonical = !bytes.is_empty()
        && bytes.len() <= 9
        && bytes.iter().all(u8::is_ascii_digit)
        && (bytes.len() == 1 || bytes[0] != b'0');
    canonical.then(|| text.parse().ok())?
}

impl Executor {
    pub(in crate::executor) fn fast_operator_rhs(
        &self,
        value: &str,
        raw: Option<&str>,
    ) -> Option<String> {
        let raw = raw?;
        // A value with no `$` left was expanded by the caller already.
        if !value.contains('$') {
            return None;
        }
        let quoted = raw
            .strip_prefix('"')
            .and_then(|rest| rest.strip_suffix('"'));
        let text = quoted.unwrap_or(raw);
        if let Some(body) = text
            .strip_prefix("$((")
            .and_then(|rest| rest.strip_suffix("))"))
        {
            return self.pure_arith_value(body).map(|n| n.to_string());
        }
        let body = text.strip_prefix("${")?.strip_suffix('}')?;
        // Inside double quotes a backslash follows other rules.
        if quoted.is_some() && body.contains('\\') {
            return None;
        }
        if let Some(of) = body.strip_prefix('#') {
            let (value, rest) = self.plain_rhs_operand(of)?;
            return rest.is_empty().then(|| value.len().to_string());
        }
        let (value, operator) = self.plain_rhs_operand(body)?;
        if operator.is_empty() {
            return Some(value.to_string());
        }
        if let Some(range) = operator.strip_prefix(':') {
            let (offset, length) = match range.split_once(':') {
                Some((offset, length)) => (offset, Some(decimal(length)?)),
                None => (range, None),
            };
            let start = decimal(offset)?.min(value.len());
            let end = length.map_or(value.len(), |n| start.saturating_add(n).min(value.len()));
            return Some(value[start..end].to_string());
        }
        if crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "nocasematch") {
            return None;
        }
        let escapes = quoted.is_none();
        if let Some(source) = operator.strip_prefix('#') {
            let longest = source.starts_with('#');
            let (pattern, _) = pattern(&source[usize::from(longest)..], None, escapes)?;
            return remove_prefix(value, &pattern, longest).map(str::to_string);
        }
        if let Some(source) = operator.strip_prefix('%') {
            let longest = source.starts_with('%');
            let (pattern, _) = pattern(&source[usize::from(longest)..], None, escapes)?;
            return remove_suffix(value, &pattern, longest).map(str::to_string);
        }
        let source = operator.strip_prefix('/')?;
        let global = source.starts_with('/');
        let source = &source[usize::from(global)..];
        // A leading `#` or `%` anchors the match.
        if source.starts_with(['#', '%', '/']) {
            return None;
        }
        let (pattern, replacement) = pattern(source, Some(b'/'), escapes)?;
        let replacement = replacement.unwrap_or("");
        if pattern.star_before
            || pattern.star_after
            || pattern.text.is_empty()
            || !replacement.bytes().all(plain_byte)
        {
            return None;
        }
        Some(if global {
            value.replace(&pattern.text, replacement)
        } else {
            value.replacen(&pattern.text, replacement, 1)
        })
    }

    /// The printable value of a leading `name` or `name[sub]`, and the text
    /// after it.
    fn plain_rhs_operand<'a>(&self, body: &'a str) -> Option<(&str, &'a str)> {
        let end = body
            .bytes()
            .position(|b| !(b.is_ascii_alphanumeric() || b == b'_'))
            .unwrap_or(body.len());
        let (name, rest) = body.split_at(end);
        if !is_shell_name(name) {
            return None;
        }
        let (value, rest) = if let Some(rest) = rest.strip_prefix('[') {
            // The subscript ends at the first `]`; an arithmetic one holds none.
            let (subscript, rest) = rest.split_once(']')?;
            let index = if let Some(body) = subscript
                .strip_prefix("$((")
                .and_then(|s| s.strip_suffix("))"))
            {
                i64::try_from(self.pure_arith_value(body)?).ok()?
            } else if let Some(index) = decimal(subscript) {
                index as i64
            } else {
                let name = subscript.strip_prefix('$').unwrap_or(subscript);
                if !is_shell_name(name) {
                    return None;
                }
                self.live_subscript(&PureSubscript::Name(name.to_string()))?
            };
            (self.live_element(name, index)?, rest)
        } else {
            (self.live_scalar(name)?, rest)
        };
        plain_text(value).then_some((value, rest))
    }
}
