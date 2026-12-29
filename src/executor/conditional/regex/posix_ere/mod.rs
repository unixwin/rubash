//! POSIX ERE quantifier validation, error diagnostics, and bracket-class translation.

mod bracket_classes;
use bracket_classes::translate_bracket_expression;
pub(in super::super) use bracket_classes::{
    posix_bracket_class_names_valid, translate_posix_bracket_classes,
};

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

/// Move each empty branch of an alternation behind its non-empty ones
/// (`a||b` -> `a|b|`, `(|b)` -> `(b|)`). glibc regexec (lib/sh/shmatch.c
/// sh_regmatch) returns the leftmost-LONGEST match, so an empty branch wins
/// only when no other branch matches there; the regex crate prefers branches
/// left to right and would stop at the empty one. An empty branch holds no
/// group, so capture numbering is unchanged.
pub(in super::super) fn move_empty_ere_branches_last(pattern: &str) -> String {
    let chars: Vec<char> = pattern.chars().collect();
    // Per open level: finished non-empty branches, empty-branch count, and
    // the branch being read.
    let mut stack: Vec<(Vec<String>, usize, String)> = Vec::new();
    let mut level: (Vec<String>, usize, String) = Default::default();
    let end_branch = |level: &mut (Vec<String>, usize, String)| {
        if level.2.is_empty() {
            level.1 += 1;
        } else {
            let branch = std::mem::take(&mut level.2);
            level.0.push(branch);
        }
    };
    let join = |level: (Vec<String>, usize, String)| {
        let (mut branches, empty, _) = level;
        branches.resize(branches.len() + empty, String::new());
        branches.join("|")
    };
    let mut i = 0usize;
    while i < chars.len() {
        let next = match chars[i] {
            '\\' => (i + 2).min(chars.len()),
            '[' => bracket_expression_end(&chars, i).unwrap_or(i + 1),
            _ => i + 1,
        };
        match chars[i] {
            '(' => stack.push(std::mem::take(&mut level)),
            ')' if !stack.is_empty() => {
                end_branch(&mut level);
                let inner = join(std::mem::take(&mut level));
                level = stack.pop().unwrap_or_default();
                level.2.push('(');
                level.2.push_str(&inner);
                level.2.push(')');
            }
            '|' => end_branch(&mut level),
            _ => level.2.extend(&chars[i..next]),
        }
        i = next;
    }
    // An unclosed group is an error for the compiler to report.
    if !stack.is_empty() {
        return pattern.to_string();
    }
    end_branch(&mut level);
    join(level)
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

/// Quoted text as GNU `set -x` shows it in a `[[ == ]]` pattern:
/// pathexp.c:212 quote_string_for_globbing backslashes only what
/// pathexp.c:193 glob_quote_char accepts. `+` and `@` count only before an
/// unquoted `(` (`followed_by_paren`, for the last character); a quoted
/// `(` is preceded by its CTLESC there.
pub(in super::super) fn append_traced_quoted_text(
    output: &mut String,
    text: &str,
    followed_by_paren: bool,
) {
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        let special = matches!(ch, '!' | '^' | '-' | '.' | ':' | '=' | '*' | '?')
            || matches!(ch, '[' | ']' | '\\' | '%' | '#' | '(' | '|' | ')')
            || (matches!(ch, '+' | '@') && followed_by_paren && chars.peek().is_none());
        if special {
            output.push('\\');
        }
        output.push(ch);
    }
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
