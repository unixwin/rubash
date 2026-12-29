use super::super::*;

/// Skip a `parse_matched_pair` expansion unit (`\`...``, `$(...)`, `$((...))`,
/// `${...}`, `$[...]`) at `index` inside an extglob group body.
/// Returns `None` if `chars[index]` does not open such a unit, `Some(Some(end))`
/// when the unit closes at `end`, or `Some(None)` if the unit is unclosed.
pub(super) fn skip_extglob_unit(chars: &[char], index: usize) -> Option<Option<usize>> {
    match chars[index] {
        '`' => Some(skip_backtick_corrected(chars, index)),
        '$' => match chars.get(index + 1) {
            Some('(') => {
                if chars.get(index + 2) == Some(&'(')
                    && super::dollar_double_paren_is_arithmetic(
                        &chars[index + 1..].iter().collect::<String>(),
                    )
                {
                    Some(skip_arith_substitution_corrected(chars, index + 3))
                } else {
                    Some(skip_parenthesized_unit_corrected(chars, index + 1))
                }
            }
            Some('{') => {
                let (end, _, closed) = skip_braced_unit_scan(chars, index + 1);
                Some(closed.then_some(end))
            }
            Some('[') => Some(dollar_word_group_len(chars, index + 1, '[', ']')),
            _ => None,
        },
        _ => None,
    }
}

/// Quote/backslash-aware balanced-paren scan for an extglob pattern group
/// body (GNU parse_matched_pair, parse.y:3877: quotes nest, backslash
/// escapes, nested `(`/`)` count, and `` `...` `` / `$(...)` / `${...}` /
/// `$[...]` are scanned as their own matched-pair units). `open` is the index
/// of the `(`; returns the index past its matching `)` or `None` when EOF is
/// reached first.
pub(crate) fn skip_extglob_group_chars(chars: &[char], open: usize) -> Option<usize> {
    let mut depth = 1usize;
    let mut index = open + 1;
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    while index < chars.len() {
        let c = chars[index];
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        if single {
            if c == '\'' {
                single = false;
            }
            index += 1;
            continue;
        }
        if double {
            if c == '\\' {
                escaped = true;
            } else if c == '"' {
                double = false;
            } else if let Some(unit) = skip_extglob_unit(chars, index) {
                index = unit?;
                continue;
            }
            index += 1;
            continue;
        }
        if let Some(unit) = skip_extglob_unit(chars, index) {
            index = unit?;
            continue;
        }
        match c {
            '\\' => escaped = true,
            '\'' => single = true,
            '"' => double = true,
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(index + 1);
                }
            }
            _ => {}
        }
        index += 1;
    }
    None
}

/// Runtime `extended_glob` mirror for the text-level subscript pre-scan:
/// given one physical line's chars, return the updated extglob state. GNU
/// reads a script incrementally and executes each command before parsing
/// the next (so a `shopt -s extglob` line has already run when later lines
/// are parsed); only bare top-level `shopt` commands on this line are
/// recognized — `;`-separated segments each get a chance, quoted or
/// indirected flips stay out of scope and keep the previous state.
pub(in super::super) fn shopt_line_sets_extglob(line: &[char], current: bool) -> bool {
    let text: String = line.iter().collect();
    let mut result = current;
    for segment in text.split(';') {
        let mut tokens = segment.split_whitespace();
        if tokens.next() != Some("shopt") {
            continue;
        }
        let mut set: Option<bool> = None;
        for tok in tokens {
            if tok.starts_with('-') && tok != "--" && tok.len() > 1 {
                for flag in tok.chars().skip(1) {
                    match flag {
                        's' => set = Some(true),
                        'u' => set = Some(false),
                        _ => {}
                    }
                }
                continue;
            }
            if tok == "extglob" {
                if let Some(value) = set {
                    result = value;
                }
                // A later `-s`/`-u` + `extglob` on the same line wins.
                set = None;
            }
        }
    }
    result
}

pub(in super::super) fn is_command_position_boundary(word: &str) -> bool {
    matches!(
        word,
        "if" | "then"
            | "elif"
            | "else"
            | "fi"
            | "while"
            | "until"
            | "do"
            | "done"
            | "esac"
            | "!"
            | "time"
            | "coproc"
            | "{"
            | "}"
    )
}

/// Length (in chars, ending just past the closer) of an extglob pattern
/// group whose `(` sits at `open`, consumed the way GNU read_token_word's
/// extglob arm does (parse.y:5466-5475): parse_matched_pair over the
/// `(...)` span with its own quote/backslash state and nesting count.
/// Returns `None` when the group never closes. The PATTERN_CHAR admission
/// (`@ * + ? !`, syntax.h:90-92) and the extglob gate are judged by the
/// callers — this is only the balanced-span walker.
pub(crate) fn extglob_pattern_group_len(chars: &[char], open: usize) -> Option<usize> {
    let mut depth = 1usize;
    let mut index = open + 1;
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    while index < chars.len() {
        let ch = chars[index];
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        match ch {
            '\\' if !single => escaped = true,
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '(' if !single && !double => depth += 1,
            ')' if !single && !double => {
                depth -= 1;
                if depth == 0 {
                    return Some(index + 1);
                }
            }
            _ => {}
        }
        index += 1;
    }
    None
}

/// Length (in bytes, ending just past the closer) of the `[...]` array
/// subscript span whose `[` sits at `text[0]` — the same scan as
/// `arraysub_span_len` (same GNU owner, parse.y:5635-5651), but over the
/// string itself so storage splitters never `collect()` the whole rest of
/// the input into a `Vec<char>` just to measure one span (rubash#618: that
/// collect made every assoc segment cost O(remaining input), i.e. the whole
/// parse O(n^2)). Returns a byte index, always a char boundary (it stops
/// just past the ASCII `]`).
pub(crate) fn arraysub_span_len_str(text: &str) -> Option<usize> {
    use crate::executor::markers::{ASSIGN_DATA_DQUOTE, ASSIGN_HOISTED_SQUOTE};
    let mut bytes = text.char_indices();
    // The caller guarantees `text[0] == '['`; depth starts covered.
    match bytes.next() {
        Some((_, '[')) => {}
        _ => return None,
    }
    let mut depth = 1usize;
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    // A `$'...'` key directly behind the `[` hides its `\'` and `]`.
    let span_end = crate::executor::assignment_helpers::storage_ansi_c_span_len("[", &text[1..])
        .map_or(0, |len| 1 + len);
    for (off, ch) in bytes {
        if off < span_end {
            continue;
        }
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if !single => escaped = true,
            // The compound walk's quote carriers are the same operators.
            '\'' | ASSIGN_HOISTED_SQUOTE if !double => single = !single,
            '"' | ASSIGN_DATA_DQUOTE if !single => double = !double,
            '[' if !single && !double => depth += 1,
            ']' if !single && !double => {
                depth -= 1;
                if depth == 0 {
                    return Some(off + 1);
                }
            }
            _ => {}
        }
    }
    None
}

/// Length (in chars, ending just past the closer) of the `[...]` array
/// subscript span whose `[` sits at `chars[0]`, consumed the way GNU
/// read_token_word's element arm does under PST_COMPASSIGN
/// (parse.y:5635-5651): parse_matched_pair('[', ']', P_ARRAYSUB) with its
/// own quote/backslash state and nested `[` pairs, the span copied into
/// the word by strcpy (parse.y:5645-5647) — spaces inside are word DATA,
/// never element boundaries. Returns `None` when the `]` never comes (the
/// read-time EOF family owns that diagnostic; the splitters only walk
/// already-admitted bodies). The element-leading admission (token_index ==
/// 0 under PST_COMPASSIGN, parse.y:5637) is judged by the callers.
pub(crate) fn arraysub_span_len(chars: &[char]) -> Option<usize> {
    let mut depth = 1usize;
    let mut index = 1usize;
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    while index < chars.len() {
        let ch = chars[index];
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        match ch {
            '\\' if !single => escaped = true,
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '[' if !single && !double => depth += 1,
            ']' if !single && !double => {
                depth -= 1;
                if depth == 0 {
                    return Some(index + 1);
                }
            }
            _ => {}
        }
        index += 1;
    }
    None
}
