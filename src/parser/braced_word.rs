//! Typed form of the simplest `${...}` words: one parameter, at most one
//! operator, operand made only of bytes that carry no quoting, expansion or
//! tilde syntax. GNU subst.c parameter_brace_expand resolves such a word by
//! reading one value and applying one operator; a word of this form lets the
//! executor do the same without re-scanning the text.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BracedOp<'a> {
    /// `${p}`
    Value,
    /// `${#p}`
    Length,
    /// `${!p}`
    Indirect,
    /// `${p@X}`, `X` one of GNU's transform letters.
    Transform(u8),
    /// `${p:N}` `${p:N:M}` with decimal literals.
    Substring {
        offset: usize,
        length: Option<usize>,
    },
    /// `${p-w}` `${p+w}` `${p=w}` `${p?w}` and their `:` forms.
    Test { op: u8, colon: bool, word: &'a str },
    /// `${p#w}` `${p##w}` `${p%w}` `${p%%w}`
    Trim {
        suffix: bool,
        longest: bool,
        pattern: &'a str,
    },
    /// `${p/w/r}` `${p//w/r}`
    Replace {
        global: bool,
        pattern: &'a str,
        replacement: &'a str,
    },
    /// `${p^w}` `${p^^w}` `${p,w}` `${p,,w}`
    Case {
        upper: bool,
        all: bool,
        pattern: &'a str,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct BracedWord<'a> {
    pub(crate) name: &'a str,
    /// A literal `[sub]`: plain `[A-Za-z0-9_]` text.
    pub(crate) subscript: Option<&'a str>,
    pub(crate) op: BracedOp<'a>,
}

fn literal(text: &str, extra: &[u8]) -> bool {
    text.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b"_.,:=@+-".contains(&b) || extra.contains(&b))
}

/// Split a leading shell identifier off `text`.
fn identifier(text: &str) -> Option<(&str, &str)> {
    let bytes = text.as_bytes();
    if !bytes
        .first()
        .is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_')
    {
        return None;
    }
    let end = bytes
        .iter()
        .position(|b| !(b.is_ascii_alphanumeric() || *b == b'_'))
        .unwrap_or(bytes.len());
    Some(text.split_at(end))
}

/// Split a literal `[sub]` off `text`; `None` when a bracket group is present
/// but is not literal.
fn subscript(text: &str) -> Option<(Option<&str>, &str)> {
    let Some(inner) = text.strip_prefix('[') else {
        return Some((None, text));
    };
    let (sub, rest) = inner.split_once(']')?;
    let plain = !sub.is_empty() && sub.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    plain.then_some((Some(sub), rest))
}

/// A decimal literal arithmetic reads as written: no sign, no octal prefix.
fn decimal(text: &str) -> Option<usize> {
    let plain = !text.is_empty()
        && text.len() < 10
        && text.bytes().all(|b| b.is_ascii_digit())
        && (text == "0" || !text.starts_with('0'));
    plain.then(|| text.parse().ok())?
}

fn substring(spec: &str) -> Option<BracedOp<'_>> {
    let (offset, length) = match spec.split_once(':') {
        Some((offset, length)) => (offset, Some(decimal(length)?)),
        None => (spec, None),
    };
    Some(BracedOp::Substring {
        offset: decimal(offset)?,
        length,
    })
}

fn operator(rest: &str) -> Option<BracedOp<'_>> {
    let bytes = rest.as_bytes();
    let Some(&first) = bytes.first() else {
        return Some(BracedOp::Value);
    };
    // `${sé}`: no operator starts with a multibyte character, and the byte
    // offsets below would split it.
    if !first.is_ascii() {
        return None;
    }
    let doubled = bytes.get(1) == Some(&first);
    let tail = &rest[1 + usize::from(doubled)..];
    match first {
        b':' | b'-' | b'+' | b'=' | b'?' => {
            let colon = first == b':';
            let op = *bytes.get(usize::from(colon))?;
            if !matches!(op, b'-' | b'+' | b'=' | b'?') {
                return colon.then(|| substring(&rest[1..]))?;
            }
            let word = &rest[1 + usize::from(colon)..];
            literal(word, b"/%#").then_some(BracedOp::Test { op, colon, word })
        }
        b'#' | b'%' => literal(tail, b"/%#*?").then_some(BracedOp::Trim {
            suffix: first == b'%',
            longest: doubled,
            pattern: tail,
        }),
        b'/' => {
            let (pattern, replacement) = tail.split_once('/').unwrap_or((tail, ""));
            (!pattern.is_empty()
                && !pattern.starts_with(['#', '%'])
                && literal(pattern, b"%#*?")
                && literal(replacement, b"/%#*?"))
            .then_some(BracedOp::Replace {
                global: doubled,
                pattern,
                replacement,
            })
        }
        b'^' | b',' => tail
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'?')
            .then_some(BracedOp::Case {
                upper: first == b'^',
                all: doubled,
                pattern: tail,
            }),
        b'@' => match bytes {
            [_, letter] if b"QEPAaKkUuL".contains(letter) => Some(BracedOp::Transform(*letter)),
            _ => None,
        },
        _ => None,
    }
}

/// Parse `word` when it is exactly one `${...}` of the typed form.
pub(crate) fn parse_braced_word(word: &str) -> Option<BracedWord<'_>> {
    let body = word.strip_prefix("${")?.strip_suffix('}')?;
    let (prefix, body) = match body.as_bytes().first()? {
        &c @ (b'#' | b'!') => (Some(c), &body[1..]),
        _ => (None, body),
    };
    let (name, rest) = identifier(body)?;
    let (subscript, rest) = subscript(rest)?;
    let op = match prefix {
        Some(b'#') => rest.is_empty().then_some(BracedOp::Length)?,
        Some(_) => (rest.is_empty() && subscript.is_none()).then_some(BracedOp::Indirect)?,
        None => operator(rest)?,
    };
    Some(BracedWord {
        name,
        subscript,
        op,
    })
}

/// One piece of a word made of literal text and typed references.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Part<'a> {
    Text(&'a str),
    /// `$name` or a typed `${...}`.
    Dollar(BracedWord<'a>),
}

/// Split `text` at its `$` references, handing each piece to `visit`. `None`
/// when a `$` starts anything but `$name` or a typed `${...}`, or when
/// `visit` refuses a piece. The caller judges the literal text.
pub(crate) fn visit_parts<'a>(
    mut text: &'a str,
    mut visit: impl FnMut(Part<'a>) -> Option<()>,
) -> Option<()> {
    while let Some(dollar) = text.find('$') {
        if dollar > 0 {
            visit(Part::Text(&text[..dollar]))?;
        }
        let from = &text[dollar..];
        let (word, end) = if from.starts_with("${") {
            let end = from.find('}')? + 1;
            (parse_braced_word(&from[..end])?, end)
        } else {
            let (name, rest) = identifier(&from[1..])?;
            let word = BracedWord {
                name,
                subscript: None,
                op: BracedOp::Value,
            };
            (word, from.len() - rest.len())
        };
        visit(Part::Dollar(word))?;
        text = &from[end..];
    }
    if !text.is_empty() {
        visit(Part::Text(text))?;
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_forms_and_refusals() {
        let trim = parse_braced_word("${s##*/}").unwrap();
        assert_eq!(
            trim.op,
            BracedOp::Trim {
                suffix: false,
                longest: true,
                pattern: "*/"
            }
        );
        assert_eq!(parse_braced_word("${#a[3]}").unwrap().subscript, Some("3"));
        for word in [
            "${s: -1}",
            "${s:010}",
            "${s:i}",
            "${s:1:-1}",
            "${s:-$t}",
            "${s:-~}",
            "${s/#a/b}",
            "${s/a/&}",
            "${s//}",
            "${a[@]}",
            "${a[i+1]}",
            "${!a[0]}",
            "${#}",
            "${##}",
            "${1}",
            "${s}x${t}",
            "${s@Z}",
            "${s@QQ}",
            "${!s@Q}",
            "${sé}",
            "${s[0]中}",
        ] {
            assert_eq!(parse_braced_word(word), None, "{word}");
        }
    }
}
