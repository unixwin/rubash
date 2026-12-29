//! Whitelist of word texts the `set +u` parameter-error pre-scan can never
//! report on, so the common command skips the scan altogether.
//!
//! The scan only speaks for `?`/`:?`, `=`/`:=`, `!` indirection, `@`
//! transforms, a negative substring length and malformed references. A text
//! is clean when every `$` expansion and every `{` in it is one of the forms
//! below, none of which belongs to those classes. Anything else (quotes or
//! backslashes inside `${}`, command substitutions, brace expansion) is
//! simply not proven and keeps the scan.
//!
//! Inside a default, pattern or replacement word nothing may evaluate
//! arithmetic: the expander can drop such an error there (after an earlier
//! `${x}`, `${*:+${r[0],}/${i:08}}` prints nothing), and then the scan is
//! the only thing that reports it.

/// True when the pre-scan cannot produce a verdict for `text` with nounset
/// off. Allocation-free: one pass over the bytes.
pub(super) fn scan_cannot_report(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            // A `{` that no `${` below consumed may brace-expand into
            // products the scan has to judge one by one.
            b'{' | b'`' => return false,
            b'$' => match bytes.get(index + 1) {
                Some(b'{' | b'(') => match dollar_group(bytes, index, 0, false) {
                    Some(end) => index = end,
                    None => return false,
                },
                Some(b'[') => return false,
                Some(b'$') => index += 2,
                _ => index += 1,
            },
            _ => index += 1,
        }
    }
    true
}

/// Deeper nesting than this is not worth proving.
const MAX_DEPTH: u32 = 8;

/// `bytes[at..]` starts with `${` or `$(`: the index past a clean group.
fn dollar_group(bytes: &[u8], at: usize, depth: u32, in_word: bool) -> Option<usize> {
    if depth >= MAX_DEPTH {
        return None;
    }
    match (bytes.get(at + 1)?, bytes.get(at + 2)) {
        (b'{', _) => braced(bytes, at + 2, depth + 1, in_word),
        (b'(', Some(b'(')) if !in_word => arithmetic(bytes, at + 3, depth + 1),
        _ => None,
    }
}

/// `$name`, `$1`, `$((...))` or `${...}` in a position where only these are
/// accepted.
fn inner_dollar(bytes: &[u8], at: usize, depth: u32, in_word: bool) -> Option<usize> {
    match *bytes.get(at + 1)? {
        b'{' | b'(' => dollar_group(bytes, at, depth, in_word),
        b'0'..=b'9' | b'@' | b'*' | b'#' | b'?' => Some(at + 2),
        next if is_name_start(next) => Some(name_end(bytes, at + 1)),
        _ => None,
    }
}

/// The body of `$((`, from `index` past the closing `))`. The scan treats
/// the unit as opaque; its binds only matter to forms rejected here.
fn arithmetic(bytes: &[u8], mut index: usize, depth: u32) -> Option<usize> {
    let mut parens = 0usize;
    loop {
        match *bytes.get(index)? {
            b'(' => parens += 1,
            b')' if parens > 0 => parens -= 1,
            b')' => return (bytes.get(index + 1) == Some(&b')')).then_some(index + 2),
            b'{' | b'}' | b'`' | b'\'' | b'"' | b'\\' => return None,
            b'$' => {
                index = inner_dollar(bytes, index, depth, false)?;
                continue;
            }
            _ => {}
        }
        index += 1;
    }
}

fn is_name_start(byte: u8) -> bool {
    byte == b'_' || byte.is_ascii_alphabetic()
}

fn name_end(bytes: &[u8], mut index: usize) -> usize {
    while bytes
        .get(index)
        .is_some_and(|byte| *byte == b'_' || byte.is_ascii_alphanumeric())
    {
        index += 1;
    }
    index
}

/// A parameter reference: name with at most one subscript, digits, or a
/// special parameter other than `!` and `-`.
fn reference(bytes: &[u8], index: usize, depth: u32, in_word: bool) -> Option<usize> {
    let first = *bytes.get(index)?;
    if first.is_ascii_digit() {
        let mut end = index + 1;
        while bytes.get(end).is_some_and(u8::is_ascii_digit) {
            end += 1;
        }
        return Some(end);
    }
    if matches!(first, b'@' | b'*' | b'#' | b'?' | b'$') {
        return Some(index + 1);
    }
    if !is_name_start(first) {
        return None;
    }
    let end = name_end(bytes, index);
    if bytes.get(end) != Some(&b'[') {
        return Some(end);
    }
    if in_word {
        return literal_subscript(bytes, end + 1);
    }
    subscript(bytes, end + 1, depth)
}

/// `@`, `*` or a plain decimal: a subscript whose evaluation cannot fail.
fn literal_subscript(bytes: &[u8], index: usize) -> Option<usize> {
    let end = match *bytes.get(index)? {
        b'@' | b'*' | b'0' => index + 1,
        b'1'..=b'9' => {
            let mut end = index + 1;
            while end < index + 9 && bytes.get(end).is_some_and(u8::is_ascii_digit) {
                end += 1;
            }
            end
        }
        _ => return None,
    };
    (bytes.get(end) == Some(&b']')).then_some(end + 1)
}

/// A non-empty subscript with nothing that assigns or nests an operator;
/// returns the index past its `]`.
fn subscript(bytes: &[u8], mut index: usize, depth: u32) -> Option<usize> {
    if matches!(bytes.get(index), Some(b'@' | b'*')) {
        return (bytes.get(index + 1) == Some(&b']')).then_some(index + 2);
    }
    let start = index;
    loop {
        match *bytes.get(index)? {
            b']' => return (index > start).then_some(index + 1),
            b'$' => {
                index = inner_dollar(bytes, index, depth, false)?;
                continue;
            }
            byte @ (b'+' | b'-') if bytes.get(index + 1) == Some(&byte) => return None,
            b'+' | b'-' | b'*' | b'/' | b'%' | b' ' | b'_' => {}
            byte if byte.is_ascii_alphanumeric() => {}
            _ => return None,
        }
        index += 1;
    }
}

/// From just past `${`, the index past the matching `}` of a clean form.
fn braced(bytes: &[u8], index: usize, depth: u32, in_word: bool) -> Option<usize> {
    if bytes.get(index) == Some(&b'#') {
        let next = *bytes.get(index + 1)?;
        if next == b'}' {
            return Some(index + 2);
        }
        // `${#ref}`; `${##pat}` and friends are left to the scan.
        if next.is_ascii_alphanumeric() || matches!(next, b'_' | b'@' | b'*') {
            let end = reference(bytes, index + 1, depth, in_word)?;
            return (bytes.get(end) == Some(&b'}')).then_some(end + 1);
        }
        return None;
    }
    let end = reference(bytes, index, depth, in_word)?;
    match *bytes.get(end)? {
        b'}' => Some(end + 1),
        b'-' | b'+' | b'#' | b'%' | b'/' | b'^' | b',' => operator_word(bytes, end + 1, depth),
        b':' => match *bytes.get(end + 1)? {
            b'-' | b'+' => operator_word(bytes, end + 2, depth),
            _ if in_word => None,
            _ => substring(bytes, end + 1, depth),
        },
        _ => None,
    }
}

/// Default, pattern and replacement words: literal text plus clean
/// expansions, since the scan descends into them.
fn operator_word(bytes: &[u8], mut index: usize, depth: u32) -> Option<usize> {
    loop {
        match *bytes.get(index)? {
            b'}' => return Some(index + 1),
            b'{' | b'`' | b'\'' | b'"' | b'\\' => return None,
            b'$' => {
                index = inner_dollar(bytes, index, depth, true)?;
                continue;
            }
            _ => index += 1,
        }
    }
}

/// `offset}` or `offset:N}`. Only a literal non-negative length is proven:
/// any other length may come out below zero, which the scan reports.
fn substring(bytes: &[u8], mut index: usize, depth: u32) -> Option<usize> {
    let start = index;
    loop {
        match *bytes.get(index)? {
            b'}' => return (index > start).then_some(index + 1),
            b':' if index > start => break,
            b'$' => {
                index = inner_dollar(bytes, index, depth, false)?;
                continue;
            }
            byte @ (b'+' | b'-') if bytes.get(index + 1) == Some(&byte) => return None,
            b'+' | b'-' | b'*' | b'/' | b'%' | b' ' | b'_' | b'(' | b')' => {}
            byte if byte.is_ascii_alphanumeric() => {}
            _ => return None,
        }
        index += 1;
    }
    index += 1;
    while bytes.get(index) == Some(&b' ') {
        index += 1;
    }
    let digits = index;
    while bytes.get(index).is_some_and(u8::is_ascii_digit) {
        index += 1;
    }
    (index > digits && bytes.get(index) == Some(&b'}')).then_some(index + 1)
}

#[cfg(test)]
mod tests {
    use super::scan_cannot_report;

    #[test]
    fn clean_forms_skip_the_scan() {
        for text in [
            "plain",
            "$x",
            "${x}",
            "${#x}",
            "${#}",
            "${10}",
            "${a[0]}",
            "${a[$i]}",
            "${a[i+1]}",
            "${a[$((i%20))]}",
            "${#a[i]}",
            "${#a[@]}",
            "${a[@]}",
            "${x:1}",
            "${x: -1}",
            "${x:$i:2}",
            "${@:1:2}",
            "${x#*:}",
            "${x%%.*}",
            "${x//[0-9]/_}",
            "${x^^}",
            "${x:-$y}",
            "${x:-${y}}",
            "${x:-${a[1]}}",
            "${x:+${a[@]}}",
            "${x+set}",
            "$((n+${#l}))",
            "$((j=2))",
            "a$$b",
        ] {
            assert!(scan_cannot_report(text), "{text}");
        }
    }

    #[test]
    fn anything_that_may_report_keeps_the_scan() {
        for text in [
            "${x?}",
            "${x:?msg}",
            "${x=1}",
            "${x:=1}",
            "${a[@]:=1}",
            "${!x}",
            "${!a[@]}",
            "${x@Q}",
            "${x:1:-1}",
            "${x:1:$n}",
            "${x:-${y:?}}",
            "${x#${y?}}",
            "${a[${y:?}]}",
            "${a[]}",
            "${a[0][1]}",
            "${}",
            "${-x}",
            "${1a}",
            "${ echo; }",
            "${x",
            "${#:}",
            "${##a}",
            "$(echo ${x})",
            "`echo`",
            "$[1]",
            "{a,b}${x}",
            "$${a,b}",
            "${x:-\"q\"}",
            "$((${x:?}))",
            "${x:+${i:1}}",
            "${x:+$((n))}",
            "${x:-${a[i]}}",
            "${x:-${a[08]}}",
        ] {
            assert!(!scan_cannot_report(text), "{text}");
        }
    }
}
