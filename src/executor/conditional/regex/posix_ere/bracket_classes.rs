//! POSIX bracket-class validation and translation for ERE patterns.

/// Translates POSIX bracket-expression collation syntax that the regex
/// crate does not understand into equivalent bracket members before
/// compiling a [[ ... =~ ... ]] right-hand side. POSIX recognizes three
/// bracket prefixes: [=c=] equivalence classes, [.s.] collating symbols,
/// and [:class:] character classes. The regex crate supports [:class:]
/// natively, so only the first two are rewritten; in the C locale an
/// equivalence class is the single character itself. Escapes and
/// bracket-span rules follow POSIX ERE bracket expressions (a ] as the
/// first member is literal, a backslash escapes the next character, an
/// unterminated bracket is literal text).
/// GNU regcomp's bracket-expression parser only accepts the POSIX class
/// names in `[:name:]`; anything else is REG_ECTYPE. The regex crate has
/// no such validation (an unknown name degrades to a nested class), so
/// scan the post-translation pattern the same way regcomp does.
pub(in super::super::super) fn posix_bracket_class_names_valid(pattern: &str) -> bool {
    // The twelve wctype property names (glibc and bionic alike);
    // `word`/`ascii` are regex-crate Perl classes, not regcomp
    // classes, and GNU rejects them with REG_ECTYPE (rubash#1717).
    // The glob matcher has its own 14-name table on purpose
    // (lib/glob/smatch.c cclass_name[]) — that side is not this gate.
    const CLASSES: [&str; 12] = [
        "alnum", "alpha", "blank", "cntrl", "digit", "graph", "lower", "print", "punct", "space",
        "upper", "xdigit",
    ];
    let chars: Vec<char> = pattern.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 1,
            '[' => {
                let mut j = i + 1;
                if chars.get(j) == Some(&'^') {
                    j += 1;
                }
                if chars.get(j) == Some(&']') {
                    j += 1;
                }
                while j < chars.len() {
                    if chars[j] == '\\' {
                        j += 1;
                    } else if chars[j] == ']' {
                        break;
                    } else if chars[j] == '[' && chars.get(j + 1) == Some(&':') {
                        let name_end = chars[j + 2..]
                            .iter()
                            .position(|&c| c == ':')
                            .filter(|&pos| chars.get(j + 2 + pos + 1) == Some(&']'))
                            .map(|pos| j + 2 + pos);
                        if let Some(end) = name_end {
                            let name: String = chars[j + 2..end].iter().collect();
                            if !CLASSES.contains(&name.as_str()) {
                                return false;
                            }
                            j = end + 1;
                        }
                    }
                    j += 1;
                }
                i = j;
            }
            _ => {}
        }
        i += 1;
    }
    true
}

pub(in super::super::super) fn translate_posix_bracket_classes(
    pattern: &str,
    unicode_classes: bool,
) -> String {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = String::with_capacity(pattern.len());
    let mut index = 0usize;
    while index < chars.len() {
        if chars[index] == '\u{5c}' && index + 1 < chars.len() {
            out.push(chars[index]);
            out.push(chars[index + 1]);
            index += 2;
            continue;
        }
        if chars[index] == '[' {
            if let Some((next, translated)) =
                translate_bracket_expression(&chars, index, unicode_classes)
            {
                out.push_str(&translated);
                index = next;
                continue;
            }
        }
        out.push(chars[index]);
        index += 1;
    }
    out
}

/// Parses one bracket expression starting at start (a [), returning the
/// index just past its closing ] and the regex-crate text with [=c=] and
/// [.s.] spans rewritten. Returns None when the bracket is unterminated,
/// in which case the caller emits the [ literally.
pub(super) fn translate_bracket_expression(
    chars: &[char],
    start: usize,
    unicode_classes: bool,
) -> Option<(usize, String)> {
    let mut out = String::from("[");
    let mut index = start + 1;
    if index < chars.len() && chars[index] == '^' {
        out.push('^');
        index += 1;
    }
    let mut first = true;
    while index < chars.len() {
        let c = chars[index];
        if c == ']' && !first {
            out.push(']');
            return Some((index + 1, out));
        }
        if c == ']' && first {
            // POSIX: a `]` as the first member is literal data.
            out.push('\u{5c}');
            out.push(']');
            first = false;
            index += 1;
            continue;
        }
        first = false;
        if c == '\u{5c}' {
            // A bare backslash inside a POSIX bracket expression is a
            // literal member (pathexp.c bracket scan has no backslash
            // case) — the regex crate needs it escaped.
            out.push('\u{5c}');
            out.push('\u{5c}');
            index += 1;
            continue;
        }
        if c == '[' {
            if let Some((next, text)) = translate_bracket_prefix(chars, index, unicode_classes) {
                out.push_str(&text);
                index = next;
                continue;
            }
            // A plain literal `[` member (POSIX: `[` has no special meaning
            // inside a bracket expression) must be escaped for the regex
            // crate — `[\][a-z]` is an "unclosed character class" parse
            // error there because the class only closes at the final `]`
            // while the crate re-scans the inner `[`. GNU's own ERE
            // pipeline produces exactly this shape for a class with a
            // quoted leading `]` member (pathexp.c:257 quote_string_for_
            // globbing drops the backslash of a quoted `]` since `]` is
            // not an ere_char, so `[[ =~ [\]\[a-z]+ ]]` reaches regcomp as
            // `[][a-z]+`); glibc regcomp accepts the POSIX form, the regex
            // crate does not (bash-completion tar.bash line 142,
            // rubash#153).
            out.push('\\');
            out.push('[');
            index += 1;
            continue;
        }
        out.push(c);
        index += 1;
    }
    None
}

/// Handles the three [-led bracket prefixes at index. Returns None for a
/// plain literal [ member. [=c=] becomes the equivalent character, [.s.]
/// the collating symbol, and [:class:] passes through verbatim (the regex
/// crate understands POSIX classes) — except in a UTF-8 locale, where
/// [:class:] expands to the locale's Unicode tables instead
/// (rubash#1621, [`posix_class_unicode_expansion`]).
fn translate_bracket_prefix(
    chars: &[char],
    index: usize,
    unicode_classes: bool,
) -> Option<(usize, String)> {
    let close = |open: char, from: usize| -> Option<usize> {
        let mut scan = from;
        while scan + 1 < chars.len() {
            if chars[scan] == open && chars[scan + 1] == ']' {
                return Some(scan + 2);
            }
            scan += 1;
        }
        None
    };
    match chars.get(index + 1) {
        Some('=') => {
            let end = close('=', index + 2)?;
            let body: String = chars[index + 2..end - 2].iter().collect();
            let mut text = String::new();
            for c in body.chars() {
                for e in escape_bracket_char(c) {
                    text.push(e);
                }
            }
            Some((end, text))
        }
        Some('.') => {
            let end = close('.', index + 2)?;
            let body: String = chars[index + 2..end - 2].iter().collect();
            let mut text = String::new();
            for c in body.chars() {
                for e in escape_bracket_char(c) {
                    text.push(e);
                }
            }
            Some((end, text))
        }
        Some(':') => {
            let end = close(':', index + 2)?;
            if unicode_classes {
                let name: String = chars[index + 2..end - 2].iter().collect();
                if let Some(expanded) = posix_class_unicode_expansion(&name) {
                    return Some((end, expanded));
                }
            }
            // The body spans from the leading [ (already part of the text) so
            // it is passed through verbatim without prepending another one.
            let body: String = chars[index..end].iter().collect();
            Some((end, body))
        }
        _ => None,
    }
}

/// The regex-crate text for one POSIX class under a UTF-8 locale,
/// mirroring [`crate::locale::utf8_posix_class_matches`] — the pattern
/// matcher's predicate form of the same glibc tables (rubash#1621).
/// `print`/`graph`/`punct` come out as single negated classes by De
/// Morgan: graph = print minus blank, punct = graph minus alnum.
/// `digit` and `xdigit` return None: the crate's own [:name:]
/// classes already are glibc's ASCII-only tables there. `word` and
/// `ascii` have no expansion either — they are not regcomp classes
/// at all, so the verbatim span reaches the class-name gate in
/// [`posix_bracket_class_names_valid`] and fails with REG_ECTYPE
/// (rubash#1717).
fn posix_class_unicode_expansion(class: &str) -> Option<String> {
    const BLANK_ITEMS: &str = "\\t \\u{1680}\\u{2000}-\\u{200A}\\u{205F}\\u{3000}";
    const CNTRL_ITEMS: &str = "\\p{Cc}\\u{2028}\\u{2029}";
    Some(match class {
        "upper" => "\\p{Uppercase}".to_string(),
        "lower" => "\\p{Lowercase}".to_string(),
        "alpha" => format!(
            "\\p{{Alphabetic}}{}",
            crate::locale::non_ascii_nd_class_items()
        ),
        "alnum" => "\\p{Alphabetic}\\p{Nd}".to_string(),
        "cntrl" => CNTRL_ITEMS.to_string(),
        "print" => format!("[^{}]", CNTRL_ITEMS),
        "graph" => format!("[^{}{}]", CNTRL_ITEMS, BLANK_ITEMS),
        "punct" => format!(
            "[^{}{}\\p{{Alphabetic}}\\p{{Nd}}]",
            CNTRL_ITEMS, BLANK_ITEMS
        ),
        "space" => {
            "\\t\\n\\x0B\\f\\r \\u{1680}\\u{2000}-\\u{200A}\\u{2028}\\u{2029}\\u{205F}\\u{3000}"
                .to_string()
        }
        "blank" => BLANK_ITEMS.to_string(),
        _ => return None,
    })
}

fn escape_bracket_char(c: char) -> Vec<char> {
    if matches!(c, ']' | '\u{5c}' | '[' | '-' | '^') {
        vec!['\u{5c}', c]
    } else {
        vec![c]
    }
}
