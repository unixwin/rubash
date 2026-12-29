use crate::executor::markers::DATA_DOLLAR;

pub(in crate::executor) fn apply_simple_sed_args(input: &str, args: &[String]) -> Option<String> {
    let scripts = sed_script_args(args)?;
    apply_simple_sed_substitutions(input, &scripts)
}

fn sed_script_args(args: &[String]) -> Option<Vec<&str>> {
    let mut scripts = Vec::new();
    let mut index = 0;
    while index < args.len() {
        let arg = &args[index];
        if arg == "-e" {
            scripts.push(args.get(index + 1)?.as_str());
            index += 2;
            continue;
        }
        if let Some(script) = arg.strip_prefix("-e").filter(|script| !script.is_empty()) {
            scripts.push(script);
            index += 1;
            continue;
        }
        if arg.starts_with('-') {
            return None;
        }
        if !scripts.is_empty() || index + 1 != args.len() {
            return None;
        }
        scripts.push(arg.as_str());
        index += 1;
    }
    (!scripts.is_empty()).then_some(scripts)
}

fn apply_simple_sed_substitutions(input: &str, scripts: &[&str]) -> Option<String> {
    // GNU sed `1d` (delete line N) and `s/pat/rep/` (substitute) cover the
    // upstream test pipelines that reach this bridge. Delete commands apply
    // before substitutions, exactly like sed processing order.
    let mut delete_lines = Vec::new();
    let mut substitutions = Vec::new();
    for script in scripts {
        if let Some(rest) = script.strip_suffix('d').filter(|_| script.len() > 1) {
            if let Ok(line_number) = rest.trim().parse::<usize>() {
                if line_number == 0 {
                    // GNU sed rejects address 0 outright ("invalid usage
                    // of line address 0", exit 1); decline so the real
                    // sed delivers that error instead of this engine
                    // silently treating `0d` as a no-op (rubash#2065).
                    return None;
                }
                delete_lines.push(line_number);
                continue;
            }
        }
        substitutions.extend(parse_sed_substitutions(script)?);
    }
    // A pattern this BRE engine cannot parse at all (`\{m,n\}` intervals,
    // unknown `[:name:]` classes, unterminated groups) must decline the
    // whole fast path: apply_simple_sed_line used to swallow the parse
    // failure per line and pass the input through unchanged, so the
    // internal sed silently shadowed the real one with wrong output
    // (rubash#1462). GNU sed either handles the pattern or errors —
    // both live on the external path this None selects.
    for (pattern, replacement, _) in &substitutions {
        let pattern_chars: Vec<char> = pattern.chars().collect();
        // Same acceptance as parse_bre, but keeps the group count the
        // replacement validation below is bounded by.
        let mut group_count = 0usize;
        match parse_bre_atoms(&pattern_chars, 0, &mut group_count, false) {
            Some((_, next)) if next == pattern_chars.len() => {}
            _ => return None,
        }
        if !replacement_escapes_supported(replacement, group_count) {
            return None;
        }
    }
    let mut output = input
        .lines()
        .enumerate()
        .filter(|(index, _)| !delete_lines.contains(&(index + 1)))
        .map(|line| {
            let (_, line) = line;
            substitutions
                .iter()
                .fold(line.to_string(), |line, (pattern, replacement, global)| {
                    apply_simple_sed_line(&line, pattern, replacement, *global)
                })
        })
        .collect::<Vec<_>>()
        .join("\n");
    if input.ends_with('\n') {
        output.push('\n');
    }
    Some(output)
}

/// Whether every backslash escape in an `s` replacement is one this
/// engine replicates byte-for-byte: `\n`, `\t`, `\1`-`\9` bounded by
/// the pattern's group count, and a backslash quoting an ASCII
/// non-alphanumeric (`\&`, `\\`, an escaped delimiter, ...). GNU sed
/// errors on a reference past the last group, expands `\0` to the
/// whole match, folds case for `\U \L \u \l \E`, and maps `\a \f \r
/// \v` to control characters — none of which expand_sed_replacement
/// does, so those decline here instead of being silently literalized
/// by its catch-all (rubash#2065, same flip as the pattern side).
fn replacement_escapes_supported(replacement: &str, group_count: usize) -> bool {
    let mut chars = replacement.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            continue;
        }
        match chars.next() {
            Some('n' | 't') => {}
            Some(digit @ '1'..='9') => {
                if digit as usize - '0' as usize > group_count {
                    return false;
                }
            }
            Some(other) if other.is_ascii() && !other.is_ascii_alphanumeric() => {}
            _ => return false,
        }
    }
    true
}

fn parse_sed_substitutions(script: &str) -> Option<Vec<(&str, &str, bool)>> {
    let mut substitutions = Vec::new();
    let mut saw_unparsable_line = false;
    for line in script.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        match parse_sed_substitution(line) {
            Some(substitution) => substitutions.push(substitution),
            None => {
                saw_unparsable_line = true;
                break;
            }
        }
    }
    if !substitutions.is_empty() {
        // A script only partly understood must decline whole: the old
        // filter_map silently dropped lines it could not parse (a
        // `y/.../.../` or address command sharing a multi-line script
        // with one good substitution) and answered the remainder as
        // if it were the entire script (rubash#2065).
        if saw_unparsable_line {
            return None;
        }
        return Some(substitutions);
    }
    parse_sed_substitution(script).map(|substitution| vec![substitution])
}

#[derive(Clone, Debug, PartialEq)]
enum BreAtom {
    Char(char),
    /// Backslash-escaped ordinary char. POSIX.1-2017 §9.3.4/§9.3.6 BREs and
    /// GNU sed (regexec(3), RE grammar): a `<backslash>` removes any special
    /// meaning from the following ordinary character, so an escaped `*` is a
    /// literal asterisk and NEVER the `*` duplication operator. Verified
    /// against WSL GNU Bash 5.3.0 / GNU sed: `echo 'a*b' | sed 's/a\*/X/'`
    /// prints `Xb`, and aliasconv.bash's `s/\!\*/...` matches the two-char
    /// `!*` (a quantifier reading would degenerate to an empty match at
    /// every position).
    EscapedChar(char),
    Any,
    Class {
        negated: bool,
        ranges: Vec<(char, char)>,
    },
    Group {
        index: usize,
        atoms: Vec<BreAtom>,
    },
    AnchorStart,
    AnchorEnd,
    Backref(usize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum BreQuantifier {
    One,
    ZeroOrMore,
}

#[derive(Clone, Debug)]
struct BrePiece {
    atom: BreAtom,
    quantifier: BreQuantifier,
}

// GNU sed(1) BRE as documented in regex(7): `^`/`$` anchors, `.`, `*`,
// `[...]` classes, `\(...\)` subexpressions, `\1`-`\9` backreferences, and the
// GNU `\+`/`\?` extensions. Anything outside this surface (`\{...\}`
// intervals, `\|` alternation) fails the parse and the caller falls through
// to the real `sed` binary. The backslash dispatch is a whitelist: besides
// the arms above, only `\n`, `\t`, and a backslash quoting an ASCII
// non-alphanumeric (POSIX.1-2017 §9.3.4: the backslash removes any special
// meaning from an ordinary character) are replicated; every other escape
// (the GNU `\b \B \w \W \s \S \< \> \` \'` anchors/classes, `\a \f \r \v`,
// and letters GNU leaves undefined) fails the parse the same way
// (rubash#2065).
fn parse_bre(pattern: &[char]) -> Option<Vec<BrePiece>> {
    let mut group_count = 0usize;
    let (atoms, next) = parse_bre_atoms(pattern, 0, &mut group_count, false)?;
    if next != pattern.len() {
        return None;
    }
    Some(atoms_to_pieces(&atoms))
}

/// C-locale ranges for a POSIX named character class `[:name:]`
/// (POSIX.1-2017 §9.3.5 / glibc ctype tables under LC_ALL=C, the locale
/// this BRE engine's other tables already assume). None for an unknown
/// class name, which GNU sed rejects outright.
fn named_char_class_ranges(name: &str) -> Option<Vec<(char, char)>> {
    let ranges: &[(char, char)] = match name {
        "alnum" => &[('0', '9'), ('A', 'Z'), ('a', 'z')],
        "alpha" => &[('A', 'Z'), ('a', 'z')],
        "blank" => &[(' ', ' '), ('\t', '\t')],
        "cntrl" => &[('\0', '\u{1f}'), ('\u{7f}', '\u{7f}')],
        "digit" => &[('0', '9')],
        "graph" => &[('\u{21}', '\u{7e}')],
        "lower" => &[('a', 'z')],
        "print" => &[(' ', '\u{7e}')],
        "punct" => &[('!', '/'), (':', '@'), ('[', '`'), ('{', '~')],
        "space" => &[('\t', '\r'), (' ', ' ')],
        "upper" => &[('A', 'Z')],
        "xdigit" => &[('0', '9'), ('A', 'F'), ('a', 'f')],
        _ => return None,
    };
    Some(ranges.to_vec())
}

/// Read one bracket-expression item character at `index`, returning
/// the character and the index just past it. Backslash inside a
/// bracket expression follows its own GNU rules, not the pattern
/// dispatch's (rubash#2065 census against GNU sed): `\n` and `\t`
/// denote the control character (and can bound a range, `[\t-z]`),
/// `\\` denotes the backslash itself, and every other escape
/// declines the parse — the remaining letters are irregular in GNU
/// (`[\a]` matches the BEL character, `[\d]` silently swallows the
/// backslash, `[\b]` keeps it as a member), so no single literal
/// reading is byte-exact for them.
fn parse_bre_class_item(pattern: &[char], index: usize) -> Option<(char, usize)> {
    let item = *pattern.get(index)?;
    if item != '\\' {
        return Some((item, index + 1));
    }
    match pattern.get(index + 1) {
        Some('n') => Some(('\n', index + 2)),
        Some('t') => Some(('\t', index + 2)),
        Some('\\') => Some(('\\', index + 2)),
        _ => None,
    }
}

fn parse_bre_atoms(
    pattern: &[char],
    mut index: usize,
    group_count: &mut usize,
    in_group: bool,
) -> Option<(Vec<BreAtom>, usize)> {
    let mut atoms = Vec::new();
    while index < pattern.len() {
        let ch = pattern[index];
        match ch {
            '\\' => {
                index += 1;
                let esc = *pattern.get(index)?;
                index += 1;
                match esc {
                    '(' => {
                        *group_count += 1;
                        if *group_count > 9 {
                            return None;
                        }
                        let group_index = *group_count;
                        let (inner, next) = parse_bre_atoms(pattern, index, group_count, true)?;
                        atoms.push(BreAtom::Group {
                            index: group_index,
                            atoms: inner,
                        });
                        index = next;
                    }
                    ')' => {
                        if !in_group {
                            return None;
                        }
                        return Some((atoms, index));
                    }
                    '1'..='9' => atoms.push(BreAtom::Backref(esc as usize - '0' as usize)),
                    '+' => {
                        let last = atoms.pop()?;
                        atoms.push(BreAtom::Group {
                            index: usize::MAX,
                            atoms: vec![last],
                        });
                    }
                    '?' => {
                        let last = atoms.pop()?;
                        atoms.push(BreAtom::Group {
                            index: usize::MAX - 1,
                            atoms: vec![last],
                        });
                    }
                    'n' => atoms.push(BreAtom::EscapedChar('\n')),
                    't' => atoms.push(BreAtom::EscapedChar('\t')),
                    // GNU-special despite being punctuation: interval
                    // and alternation (never implemented here), and
                    // the word/buffer anchors `\<` `\>` `` \` `` `\'`
                    // — the quoting rule below must not literalize
                    // them into the characters `<`, `>`, '`', '\''
                    // (rubash#2065).
                    '{' | '|' | '<' | '>' | '`' | '\'' => return None,
                    // Whitelist tail (rubash#2065): a backslash quoting
                    // an ASCII non-alphanumeric is the one remaining
                    // escape class replicated byte-for-byte (the quoted
                    // character is literal). Every other escape
                    // declines the whole parse so the real sed answers:
                    // the old catch-all literalized the GNU extension
                    // family (`\b` read as the letter b, in both
                    // directions — over- and under-matching) and the
                    // `\a \f \r \v` character escapes.
                    other if other.is_ascii() && !other.is_ascii_alphanumeric() => {
                        atoms.push(BreAtom::EscapedChar(other))
                    }
                    _ => return None,
                }
            }
            '[' => {
                index += 1;
                let mut negated = false;
                if pattern.get(index) == Some(&'^') {
                    negated = true;
                    index += 1;
                }
                let mut ranges = Vec::new();
                let mut first = true;
                loop {
                    let item = *pattern.get(index)?;
                    if item == ']' && !first {
                        index += 1;
                        break;
                    }
                    first = false;
                    // POSIX named class `[:name:]` (POSIX.1-2017 §9.3.5,
                    // glibc regex): a single class item denoting the
                    // C-locale ranges of named_char_class_ranges, NOT the
                    // literal characters '[', ':', ... it is spelled
                    // with — the old fall-through parsed `[[:space:]]`
                    // as the set {[, :, s, p, a, c, e} plus a literal ']'
                    // atom, so it could never match whitespace
                    // (rubash#1462). An unknown class name fails the
                    // whole parse (GNU sed: "invalid character class
                    // name", exit 1) so the caller declines to the
                    // external sed instead of guessing.
                    if item == '[' && pattern.get(index + 1) == Some(&':') {
                        let mut end = index + 2;
                        let mut name = String::new();
                        while pattern.get(end).is_some_and(|c| *c != ':') {
                            name.push(pattern[end]);
                            end += 1;
                        }
                        if pattern.get(end) == Some(&':') && pattern.get(end + 1) == Some(&']') {
                            let class_ranges = named_char_class_ranges(&name)?;
                            ranges.extend(class_ranges);
                            index = end + 2;
                            continue;
                        }
                    }
                    let (lo, next) = parse_bre_class_item(pattern, index)?;
                    index = next;
                    if pattern.get(index) == Some(&'-')
                        && pattern.get(index + 1).is_some_and(|c| *c != ']')
                    {
                        index += 1;
                        let (hi, next) = parse_bre_class_item(pattern, index)?;
                        index = next;
                        if hi < lo {
                            // GNU sed rejects a reversed range
                            // ("Invalid range end", exit 1); decline
                            // instead of silently never matching
                            // (rubash#2065 census).
                            return None;
                        }
                        ranges.push((lo, hi));
                    } else {
                        ranges.push((lo, lo));
                    }
                }
                atoms.push(BreAtom::Class { negated, ranges });
            }
            '^' if atoms.is_empty() && !in_group => {
                atoms.push(BreAtom::AnchorStart);
                index += 1;
            }
            '$' if index + 1 == pattern.len() => {
                atoms.push(BreAtom::AnchorEnd);
                index += 1;
            }
            '.' => {
                atoms.push(BreAtom::Any);
                index += 1;
            }
            other => {
                atoms.push(BreAtom::Char(other));
                index += 1;
            }
        }
    }
    if in_group {
        return None;
    }
    Some((atoms, index))
}

fn atoms_to_pieces(atoms: &[BreAtom]) -> Vec<BrePiece> {
    let mut pieces = Vec::new();
    for atom in atoms {
        // Only an UNescaped `*` is the BRE duplication operator
        // (POSIX.1-2017 §9.3.6); `\*` arrives as EscapedChar('*') and stays
        // literal. An unescaped leading `*` (no preceding piece) is also
        // literal per GNU regexec.
        if *atom == BreAtom::Char('*') {
            if let Some(last) = pieces.last_mut() {
                let last: &mut BrePiece = last;
                if last.quantifier == BreQuantifier::One
                    && !matches!(last.atom, BreAtom::AnchorStart | BreAtom::AnchorEnd)
                {
                    last.quantifier = BreQuantifier::ZeroOrMore;
                    continue;
                }
            }
        }
        pieces.push(BrePiece {
            atom: atom.clone(),
            quantifier: BreQuantifier::One,
        });
    }
    pieces
}

type BreCaptures = [Option<(usize, usize)>; 10];

fn bre_atom_match(
    atom: &BreAtom,
    text: &[char],
    pos: usize,
    captures: &BreCaptures,
) -> Option<usize> {
    match atom {
        BreAtom::Char(expected) | BreAtom::EscapedChar(expected) => {
            (text.get(pos) == Some(expected)).then_some(pos + 1)
        }
        BreAtom::Any => text.get(pos).is_some().then_some(pos + 1),
        BreAtom::Class { negated, ranges } => {
            let ch = *text.get(pos)?;
            let inside = ranges.iter().any(|(lo, hi)| ch >= *lo && ch <= *hi);
            (inside != *negated).then_some(pos + 1)
        }
        BreAtom::Backref(index) => {
            let (start, end) = captures.get(*index).copied().flatten()?;
            let len = end - start;
            if text.len() - pos < len || text[pos..pos + len] != text[start..end] {
                return None;
            }
            Some(pos + len)
        }
        BreAtom::Group { .. } | BreAtom::AnchorStart | BreAtom::AnchorEnd => None,
    }
}

// Greedy backtracking match of `pieces` at `pos`; returns the longest end
// position reachable along the first successful path, recording `\(...\)`
// captures. GNU's matcher is leftmost-longest (regexec); the greedy order
// here agrees for the s/// surface the upstream tests exercise.
fn bre_match_pieces(
    pieces: &[BrePiece],
    text: &[char],
    pos: usize,
    captures: &mut BreCaptures,
) -> Option<usize> {
    let Some((piece, rest)) = pieces.split_first() else {
        return Some(pos);
    };
    match &piece.atom {
        BreAtom::AnchorStart => {
            if pos == 0 {
                bre_match_pieces(rest, text, pos, captures)
            } else {
                None
            }
        }
        BreAtom::AnchorEnd => {
            if pos == text.len() {
                bre_match_pieces(rest, text, pos, captures)
            } else {
                None
            }
        }
        _ => {
            let (min, max) = match piece.quantifier {
                BreQuantifier::One => (1, 1),
                BreQuantifier::ZeroOrMore => (0, usize::MAX),
            };
            bre_match_repetitions(piece, rest, text, pos, captures, 0, min, max)
        }
    }
}

// wide flat parameter list mirrors the upstream bash call shape
#[allow(clippy::too_many_arguments)]
fn bre_match_repetitions(
    piece: &BrePiece,
    rest: &[BrePiece],
    text: &[char],
    pos: usize,
    captures: &mut BreCaptures,
    count: usize,
    min: usize,
    max: usize,
) -> Option<usize> {
    // Greedy: try one more repetition first (longer match), then back off.
    if count < max {
        if let Some((next, trial)) = bre_match_single(piece, text, pos, captures) {
            if next > pos {
                let mut trial = trial;
                if let Some(end) =
                    bre_match_repetitions(piece, rest, text, next, &mut trial, count + 1, min, max)
                {
                    *captures = trial;
                    return Some(end);
                }
            } else if count + 1 >= min {
                // A zero-width repetition — the empty arm of `a\?`, or
                // a group whose body matched empty — completes this
                // piece but cannot repeat further. The old `next >
                // pos` guard discarded it outright, so `a\?b` never
                // matched "b" and `\(a*\)b` never matched "b" at all
                // (rubash#2065 census).
                let mut trial = trial;
                if let Some(end) = bre_match_pieces(rest, text, pos, &mut trial) {
                    *captures = trial;
                    return Some(end);
                }
            }
        }
    }
    if count >= min {
        return bre_match_pieces(rest, text, pos, captures);
    }
    None
}

fn bre_match_single(
    piece: &BrePiece,
    text: &[char],
    pos: usize,
    captures: &BreCaptures,
) -> Option<(usize, BreCaptures)> {
    match &piece.atom {
        BreAtom::Group { index, atoms } => {
            if *index == usize::MAX - 1 {
                // `a\?` — zero or one.
                let inner = atoms_to_pieces(atoms);
                let mut trial = *captures;
                if let Some(end) = bre_match_pieces(&inner, text, pos, &mut trial) {
                    return Some((end, trial));
                }
                return Some((pos, *captures));
            }
            if *index == usize::MAX {
                // `a\+` — one or more.
                let inner = atoms_to_pieces(atoms);
                let mut trial = *captures;
                let mut cursor = bre_match_pieces(&inner, text, pos, &mut trial)?;

                loop {
                    let mut t2 = trial;
                    match bre_match_pieces(&inner, text, cursor, &mut t2) {
                        Some(next) if next > cursor => {
                            trial = t2;
                            cursor = next;
                        }
                        _ => break,
                    }
                }
                return Some((cursor, trial));
            }
            let inner = atoms_to_pieces(atoms);
            let mut trial = *captures;
            let end = bre_match_pieces(&inner, text, pos, &mut trial)?;
            if *index > 0 && *index < 10 {
                trial[*index] = Some((pos, end));
            }
            Some((end, trial))
        }
        atom => bre_atom_match(atom, text, pos, captures).map(|end| (end, *captures)),
    }
}

fn bre_substitute(line: &str, pattern: &str, replacement: &str, global: bool) -> Option<String> {
    let pattern_chars: Vec<char> = pattern.chars().collect();
    let pieces = parse_bre(&pattern_chars)?;
    let text: Vec<char> = line.chars().collect();
    let mut output = String::new();
    let mut cursor = 0usize;
    let mut replaced = false;
    while cursor <= text.len() {
        let mut found = None;
        for start in cursor..=text.len() {
            let mut captures: BreCaptures = [None; 10];
            if let Some(end) = bre_match_pieces(&pieces, &text, start, &mut captures) {
                found = Some((start, end, captures));
                break;
            }
        }
        let Some((start, end, captures)) = found else {
            break;
        };
        for ch in &text[cursor..start] {
            output.push(*ch);
        }
        expand_sed_replacement(&mut output, replacement, &text, start, end, &captures);
        replaced = true;
        if !global {
            cursor = end;
            break;
        }
        cursor = end.max(start + 1);
        if end == start {
            if let Some(ch) = text.get(start) {
                output.push(*ch);
            }
        }
    }
    if !replaced {
        return Some(line.to_string());
    }
    for ch in &text[cursor.min(text.len())..] {
        output.push(*ch);
    }
    Some(output)
}

fn expand_sed_replacement(
    output: &mut String,
    replacement: &str,
    text: &[char],
    start: usize,
    end: usize,
    captures: &BreCaptures,
) {
    let mut chars = replacement.chars();
    while let Some(ch) = chars.next() {
        match ch {
            '&' => {
                for ch in &text[start..end] {
                    output.push(*ch);
                }
            }
            '\\' => match chars.next() {
                Some('n') => output.push('\n'),
                Some('t') => output.push('\t'),
                Some(digit @ '1'..='9') => {
                    if let Some(Some((s, e))) = captures.get(digit as usize - '0' as usize) {
                        for ch in &text[*s..*e] {
                            output.push(*ch);
                        }
                    }
                }
                Some('&') => output.push('&'),
                Some(other) => output.push(other),
                None => output.push('\\'),
            },
            other => output.push(other),
        }
    }
}

fn parse_sed_substitution(script: &str) -> Option<(&str, &str, bool)> {
    let rest = script.strip_prefix('s')?;
    let separator = rest.chars().next()?;
    let rest = &rest[separator.len_utf8()..];
    let (pattern, rest) = split_escaped_separator(rest, separator)?;
    let (replacement, flags) = split_escaped_separator(rest, separator)?;
    let mut global = false;
    for flag in flags.chars() {
        match flag {
            'g' => global = true,
            _ => return None,
        }
    }
    Some((pattern, replacement, global))
}

fn split_escaped_separator(value: &str, separator: char) -> Option<(&str, &str)> {
    let mut escaped = false;
    for (index, ch) in value.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == separator {
            return Some((&value[..index], &value[index + ch.len_utf8()..]));
        }
    }
    None
}

fn apply_simple_sed_line(line: &str, pattern: &str, replacement: &str, global: bool) -> String {
    // Only the rubash-internal marker bytes are unmarked here; the
    // pattern text itself is the user's, verbatim. An earlier
    // `\\.` -> `\.` rewrite corrupted the GNU shape `\\.` (escaped
    // backslash + any-char) on the verbatim argv faces in both
    // directions (rubash#2065): `s/\\./X/` matched a literal dot and
    // missed a real backslash.
    let pattern = pattern
        .replace(DATA_DOLLAR, "$")
        .replace(crate::executor::markers::CTLESC, "");
    bre_substitute(line, &pattern, replacement, global).unwrap_or_else(|| line.to_string())
}
