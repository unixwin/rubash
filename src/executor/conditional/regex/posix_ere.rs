//! POSIX ERE quantifier validation, error diagnostics, and bracket-class translation.

/// POSIX ERE has no `(?...)` construct: glibc regcomp rejects every
/// unescaped `(?` outside a bracket expression with REG_BADRPT
/// ("Invalid preceding regular expression") — `(?:...)`, `(?i)`,
/// `(?=...)` alike (rubash#1058). The regex crate accepts several of
/// these extensions, so scan for the shape before compiling.
pub(in super::super) fn posix_ere_has_extended_group(pattern: &str) -> bool {
    let chars: Vec<char> = pattern.chars().collect();
    let mut index = 0usize;
    let mut in_class = false;
    while index < chars.len() {
        match chars[index] {
            '\\' => index += 1,
            '[' if !in_class => in_class = true,
            ']' if in_class => in_class = false,
            '(' if !in_class && chars.get(index + 1) == Some(&'?') => {
                return true;
            }
            _ => {}
        }
        index += 1;
    }
    false
}

/// Parse a POSIX ERE interval token at chars[start] == '{': `{n}`,
/// `{n,}`, `{n,m}`, and the glibc empty-minimum forms `{,m}` / `{,}`
/// (an omitted minimum is 0). Returns (end index, minimum, maximum)
/// with maximum None for an open upper bound, or None when the brace
/// does not form an interval and is literal text.
fn ere_interval_at(chars: &[char], start: usize) -> Option<(usize, u64, Option<u64>)> {
    let mut i = start + 1;
    let min_start = i;
    while i < chars.len() && chars[i].is_ascii_digit() {
        i += 1;
    }
    let min_text: String = chars[min_start..i].iter().collect();
    let (max_text, end) = if i < chars.len() && chars[i] == ',' {
        i += 1;
        let max_start = i;
        while i < chars.len() && chars[i].is_ascii_digit() {
            i += 1;
        }
        if i >= chars.len() || chars[i] != '}' {
            return None;
        }
        (Some(chars[max_start..i].iter().collect::<String>()), i + 1)
    } else if i < chars.len() && chars[i] == '}' && !min_text.is_empty() {
        (None, i + 1)
    } else {
        return None;
    };
    let minimum: u64 = if min_text.is_empty() {
        0
    } else {
        min_text.parse().unwrap_or(u64::MAX)
    };
    let maximum: Option<u64> = match &max_text {
        None => Some(minimum),
        Some(text) if text.is_empty() => None,
        Some(text) => Some(text.parse().unwrap_or(u64::MAX)),
    };
    Some((end, minimum, maximum))
}

/// Index just past the bracket expression at chars[start] == '[', or
/// None when it never closes (the `[` is then literal text).
fn bracket_expression_end(chars: &[char], start: usize) -> Option<usize> {
    translate_bracket_expression(chars, start, false).map(|(next, _)| next)
}

/// glibc regcomp (REG_BADRPT): a repetition operator with no
/// quantifiable operand — at the start of the pattern or a
/// subexpression, right after `|` or `(`, or right after an anchor
/// (an anchor is not an operand: `a^*`, `$*a`, and `a$*` all fail
/// with REG_BADRPT in glibc regcomp; integration re-verified against
/// regcomp directly and GNU bash 5.3.20, correcting an earlier probe
/// note that claimed `$*a` compiles). Stacked operators are fine
/// (`a**`, `a*{2}` nest); only the first operator of a run can
/// dangle.
pub(in super::super) fn posix_ere_has_dangling_quantifier(pattern: &str) -> bool {
    let chars: Vec<char> = pattern.chars().collect();
    let mut have_atom = false;
    let mut i = 0usize;
    while i < chars.len() {
        match chars[i] {
            '\\' => {
                have_atom = true;
                i += 2;
            }
            '[' => {
                have_atom = true;
                i = bracket_expression_end(&chars, i).unwrap_or(i + 1);
            }
            '(' => {
                have_atom = false;
                i += 1;
            }
            ')' => {
                have_atom = true;
                i += 1;
            }
            '|' => {
                have_atom = false;
                i += 1;
            }
            '^' | '$' => {
                have_atom = false;
                i += 1;
            }
            '*' | '+' | '?' => {
                if !have_atom {
                    return true;
                }
                i += 1;
            }
            '{' => {
                if let Some((next, _, _)) = ere_interval_at(&chars, i) {
                    if !have_atom {
                        return true;
                    }
                    i = next;
                } else {
                    have_atom = true;
                    i += 1;
                }
            }
            _ => {
                have_atom = true;
                i += 1;
            }
        }
    }
    false
}

/// glibc regcomp (REG_BADBR): an interval whose minimum exceeds its
/// maximum, `a{2,1}` — "Invalid content of \{\}". Bracket spans are
/// skipped (a `{` inside one is a member character).
fn posix_ere_has_bad_interval(pattern: &str) -> bool {
    let chars: Vec<char> = pattern.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 2,
            '[' => i = bracket_expression_end(&chars, i).unwrap_or(i + 1),
            '{' => {
                if let Some((next, minimum, Some(maximum))) = ere_interval_at(&chars, i) {
                    if minimum > maximum {
                        return true;
                    }
                    i = next;
                } else {
                    i += 1;
                }
            }
            _ => i += 1,
        }
    }
    false
}

/// Whether the pattern contains an interval with an omitted minimum
/// (`{,5}` / `{,}`) outside brackets and escapes. POSIX ERE requires
/// the leading number; glibc regcomp accepts the omission as {0,5},
/// but the strict regcomp reading — the GNU oracle rubash#1658 was
/// filed against — rejects it with "invalid repetition count(s)", so
/// the compile gate does too.
pub(in super::super) fn posix_ere_has_empty_min_interval(pattern: &str) -> bool {
    let chars: Vec<char> = pattern.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 2,
            '[' => i = bracket_expression_end(&chars, i).unwrap_or(i + 1),
            '{' => {
                if chars.get(i + 1) == Some(&',') && ere_interval_at(&chars, i).is_some() {
                    return true;
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    false
}

/// Rewrite the two POSIX ERE quantifier spellings the regex crate
/// reads differently, leaving everything else byte-identical:
///
/// - A `?` directly after another quantifier is a NESTED quantifier
///   in ERE (glibc: `a+?` is `(a+)?`, leftmost-longest, so it matches
///   greedily) but the regex crate's LAZY marker. Wrap the whole
///   repetition in a non-capturing group so the `?` quantifies it:
///   `a+?` -> `(?:a+)?`, `a{2,}?` -> `(?:a{2,})?`, `(aa)+?` ->
///   `(?:(aa)+)?`. Other stacked operators (`**`, `*{2}`, `?+`) nest
///   identically in both engines and pass through.
///
/// Empty-minimum intervals (`{,m}` / `{,}`) never reach this rewrite:
/// the compile gate rejects them first (rubash#1658).
pub(in super::super) fn translate_posix_ere_quantifiers(pattern: &str) -> String {
    let chars: Vec<char> = pattern.chars().collect();
    let mut out: Vec<char> = Vec::with_capacity(chars.len() + 8);
    // (start, end) span in `out` of the most recent atom, and whether
    // a quantifier already applies to it (the repetition tail a
    // following `?` would nest over).
    let mut last_atom: Option<(usize, usize)> = None;
    let mut quantified = false;
    let mut group_starts: Vec<usize> = Vec::new();
    let mut i = 0usize;
    while i < chars.len() {
        match chars[i] {
            '\\' => {
                let start = out.len();
                out.push('\\');
                if i + 1 < chars.len() {
                    out.push(chars[i + 1]);
                    i += 2;
                } else {
                    i += 1;
                }
                last_atom = Some((start, out.len()));
                quantified = false;
            }
            '[' => {
                let start = out.len();
                match bracket_expression_end(&chars, i) {
                    Some(next) => {
                        out.extend_from_slice(&chars[i..next]);
                        i = next;
                    }
                    None => {
                        out.push('[');
                        i += 1;
                    }
                }
                last_atom = Some((start, out.len()));
                quantified = false;
            }
            '(' => {
                group_starts.push(out.len());
                out.push('(');
                last_atom = None;
                quantified = false;
                i += 1;
            }
            ')' => {
                out.push(')');
                let start = group_starts.pop().unwrap_or_else(|| out.len() - 1);
                last_atom = Some((start, out.len()));
                quantified = false;
                i += 1;
            }
            '|' => {
                out.push('|');
                last_atom = None;
                quantified = false;
                i += 1;
            }
            '*' | '+' => {
                out.push(chars[i]);
                if last_atom.is_some() {
                    quantified = true;
                }
                i += 1;
            }
            '?' => {
                if let (true, Some((atom_start, _))) = (quantified, last_atom) {
                    let mut wrapped: Vec<char> = Vec::with_capacity(out.len() + 4);
                    wrapped.extend_from_slice(&out[..atom_start]);
                    wrapped.extend(['(', '?', ':']);
                    wrapped.extend_from_slice(&out[atom_start..]);
                    wrapped.push(')');
                    let group_end = wrapped.len();
                    wrapped.push('?');
                    out = wrapped;
                    last_atom = Some((atom_start, group_end));
                    // `quantified` stays true: the `?` just pushed is
                    // the wrapped group's own quantifier, so a further
                    // `?` nests over the whole group again (`a+??`).
                } else {
                    out.push('?');
                    if last_atom.is_some() {
                        quantified = true;
                    }
                }
                i += 1;
            }
            '{' => match ere_interval_at(&chars, i) {
                Some((next, _, _)) => {
                    out.extend_from_slice(&chars[i..next]);
                    if last_atom.is_some() {
                        quantified = true;
                    }
                    i = next;
                }
                None => {
                    let start = out.len();
                    out.push('{');
                    last_atom = Some((start, out.len()));
                    quantified = false;
                    i += 1;
                }
            },
            _ => {
                let start = out.len();
                out.push(chars[i]);
                last_atom = Some((start, out.len()));
                quantified = false;
                i += 1;
            }
        }
    }
    out.into_iter().collect()
}

/// glibc regcomp repetition/interval errors, scanned left to right
/// with bracket expressions and backslash escapes skipped (their own
/// errors belong to the bracket scan in [`regexp_error_reason`]).
/// Verified against the system regcomp (rubash#1491 family):
/// - a repetition operator (`*`/`+`/`?`/valid `{m,n}`) with no
///   preceding atom (pattern start, after `(` or `|`) fails with
///   REG_BADRPT, "Invalid preceding regular expression" — `*a`, `(*a)`,
///   `a|*b`, `{2}a`; stacked operators after an atom (`a**`) are fine;
/// - `{...}` after an atom: unclosed is REG_EBRACE "Unmatched \{"
///   (`a{2`), closed with invalid content is REG_BADBR "Invalid
///   content of \{\}" (`a{}`, `a{abc}`, `a{2,1}`); `{5,}` is a valid
///   interval, while `{,5}` (omitted minimum) is rejected with
///   "invalid repetition count(s)" (rubash#1658).
fn regexp_repetition_error(pattern: &str) -> Option<&'static str> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut prev_atom = false;
    let mut i = 0usize;
    while i < chars.len() {
        match chars[i] {
            '\\' => {
                prev_atom = true;
                i += 2;
                continue;
            }
            '[' => {
                // Skip the bracket expression; an unterminated one is
                // the bracket scan's error to report, not this scan's.
                let mut j = i + 1;
                if chars.get(j) == Some(&'^') {
                    j += 1;
                }
                if chars.get(j) == Some(&']') {
                    j += 1;
                }
                let mut closed = false;
                while j < chars.len() {
                    if chars[j] == ']' {
                        closed = true;
                        break;
                    }
                    j += 1;
                }
                if !closed {
                    return None;
                }
                prev_atom = true;
                i = j + 1;
                continue;
            }
            '(' | '|' => prev_atom = false,
            ')' => prev_atom = true,
            '*' | '+' | '?' => {
                if !prev_atom {
                    return Some("Invalid preceding regular expression");
                }
            }
            '{' => {
                let mut j = i + 1;
                let mut content = String::new();
                let mut closed = false;
                while j < chars.len() {
                    if chars[j] == '}' {
                        closed = true;
                        break;
                    }
                    content.push(chars[j]);
                    j += 1;
                }
                if !closed {
                    if prev_atom {
                        return Some("Unmatched \\{");
                    }
                    return None;
                }
                // An omitted minimum (`{,5}` / `{,}`) after an atom is
                // an invalid repetition count (rubash#1658); without a
                // preceding atom the interval is a dangling operator
                // and the interval_like path below reports it as such.
                if prev_atom && content.starts_with(',') && ere_interval_at(&chars, i).is_some() {
                    return Some("invalid repetition count(s)");
                }
                // Interval syntax: digits with an optional comma and
                // optional upper bound (`{2}`, `{2,}`, `{,5}`, `{2,3}`).
                let interval_like = {
                    let mut parts = content.splitn(2, ',');
                    let lo = parts.next().unwrap_or("");
                    let hi = parts.next();
                    let digits = |s: &str| s.chars().all(|c| c.is_ascii_digit());
                    !content.is_empty()
                        && digits(lo)
                        && hi.map(digits).unwrap_or(true)
                        && (!lo.is_empty() || hi.is_some_and(|h| !h.is_empty()))
                };
                if interval_like {
                    if !prev_atom {
                        return Some("Invalid preceding regular expression");
                    }
                    let mut parts = content.splitn(2, ',');
                    let lo: Option<u64> = parts.next().and_then(|s| s.parse().ok());
                    let hi: Option<u64> = parts.next().and_then(|s| s.parse().ok());
                    if let (Some(lo), Some(hi)) = (lo, hi) {
                        if lo > hi {
                            return Some("Invalid content of \\{\\}");
                        }
                    }
                } else if prev_atom {
                    return Some("Invalid content of \\{\\}");
                } else {
                    return None;
                }
                i = j + 1;
                continue;
            }
            _ => prev_atom = true,
        }
        i += 1;
    }
    None
}

/// Best-effort glibc regerror wording for patterns the regex crate
/// rejected, so `[[ x =~ bad ]]` diagnostics match GNU's
/// `invalid regular expression `<pat>': <reason>` shape.
pub(in super::super) fn regexp_error_reason(pattern: &str) -> &'static str {
    if posix_ere_has_extended_group(pattern) {
        return "Invalid preceding regular expression";
    }
    if let Some(reason) = regexp_repetition_error(pattern) {
        return reason;
    }
    let chars: Vec<char> = pattern.chars().collect();
    // Trailing backslash (odd-length run of backslashes at the end).
    let trailing_bs = chars.iter().rev().take_while(|&&c| c == '\\').count();
    if trailing_bs % 2 == 1 {
        return "Trailing backslash";
    }
    // glibc REG_BADRPT, checked before REG_BADBR: `{2,1}` at the start
    // of a pattern reports the dangling operator, not the bad range.
    if posix_ere_has_dangling_quantifier(pattern) {
        return "Invalid preceding regular expression";
    }
    // Bracket expression scan.
    let mut depth_paren = 0i32;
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
                let mut closed = false;
                while j < chars.len() {
                    if chars[j] == '\\' {
                        j += 1;
                    } else if chars[j] == ']' {
                        closed = true;
                        break;
                    } else if chars[j] == '[' && chars.get(j + 1) == Some(&':') {
                        let name_end = chars[j + 2..]
                            .iter()
                            .position(|&c| c == ':')
                            .filter(|&pos| chars.get(j + 2 + pos + 1) == Some(&']'))
                            .map(|pos| j + 2 + pos);
                        if let Some(end) = name_end {
                            let name: String = chars[j + 2..end].iter().collect();
                            const CLASSES: [&str; 12] = [
                                "alnum", "alpha", "blank", "cntrl", "digit", "graph", "lower",
                                "print", "punct", "space", "upper", "xdigit",
                            ];
                            if !CLASSES.contains(&name.as_str()) {
                                return "Invalid character class name";
                            }
                            j = end + 1;
                        }
                    } else if chars[j] == '-'
                        && j > i + 1
                        && j + 1 < chars.len()
                        && chars[j - 1] != '['
                        && chars[j + 1] != ']'
                        && chars[j - 1] > chars[j + 1]
                    {
                        return "Invalid range end";
                    }
                    j += 1;
                }
                if !closed {
                    // glibc regcomp distinguishes a bracket that is the
                    // very END of the pattern (nothing after `[`, or
                    // nothing after `[^`): that shape fails with
                    // REG_BADPAT, whose regerror text is "Invalid regular
                    // expression" — verified against the system regcomp
                    // (`[` and `a[` -> err 2) versus `[a` / `[]` ->
                    // REG_EBRACK "Unmatched [, ..." (err 7). GNU prints
                    // the regerror text verbatim (lib/sh/shmatch.c:58
                    // sh_regmatch -> execute_cmd.c invalid-regex report),
                    // so `[[ x =~ [ ]]` reads "Invalid regular
                    // expression", not the EBRACK wording (rubash#1491).
                    let mut content_start = i + 1;
                    if chars.get(content_start) == Some(&'^') {
                        content_start += 1;
                    }
                    if content_start >= chars.len() {
                        return "Invalid regular expression";
                    }
                    return "Unmatched [, [^, [:, [., or [=";
                }
                i = j;
            }
            '(' => depth_paren += 1,
            ')' => {
                depth_paren -= 1;
                if depth_paren < 0 {
                    return "Unmatched ) or \\)";
                }
            }
            _ => {}
        }
        i += 1;
    }
    if depth_paren > 0 {
        return "Unmatched ( or \\(";
    }
    if posix_ere_has_bad_interval(pattern) {
        return "Invalid content of \\{\\}";
    }
    "Invalid regular expression"
}

pub(in super::super) fn append_literal_glob_text(output: &mut String, text: &str) {
    for ch in text.chars() {
        // GNU pathexp.c:212 quote_string_for_globbing backslash-escapes
        // every quoted character in pathexp.c:164 glob_char_p's set;
        // under EXTENDED_GLOB that set includes the group-grammar
        // characters `(`, `|`, `)` alongside the plain glob operators.
        // A quoted paren or pipe that reached the pattern bare would be
        // read by the extglob scanner as group structure (opening,
        // closing, or splitting the group), so `@("a(b")` never matched
        // (rubash#3231). The matchers' `\` arms (and the group scanners'
        // escape skips, lib/glob/sm_loop.c:676 PATSCAN) treat `\(`,
        // `\)`, `\|` as the literal characters, in both the extglob and
        // the plain pattern matcher.
        // rubash#4126: `]` and `-` belong to the same set (glob_char_p
        // covers both): a quoted `]` left bare closed a bracket
        // expression before its real members were read, and a quoted
        // `-` between two members became a range. The shared bracket
        // parser's escape arm reads `\]` / `\-` as literal members,
        // so escaping them here is the same spelling as the rest.
        if matches!(
            ch,
            '*' | '?'
                | '['
                | '\\'
                | '('
                | ')'
                | '|'
                | ']'
                | '-'
                | '!'
                | '^'
                | '+'
                | '@'
                | '.'
                | ':'
                | '='
                | '#'
                | '%'
        ) {
            output.push('\\');
        }
        output.push(ch);
    }
}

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
pub(in super::super) fn posix_bracket_class_names_valid(pattern: &str) -> bool {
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

pub(in super::super) fn translate_posix_bracket_classes(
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
fn translate_bracket_expression(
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
