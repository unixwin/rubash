use super::PathnamePattern;

pub(super) fn pathname_patterns_in_word(word: &str, raw: &str) -> Vec<PathnamePattern> {
    // Provably-empty admission (rubash#117 whitelist discipline): every
    // production this scan can find requires the trigger byte below, so its
    // absence proves the empty answer and skips the char collect + walk.
    // GNU anchor: parse.y:5305 read_token_word reads a word once; GNU runs
    // NO per-word expansion scans at parse time at all (subst.c analyzes at
    // execution) — this port's scans are the executor-facing metadata
    // source, and the gate only skips scans that cannot match.
    if !raw.contains('*') && !raw.contains('?') && !raw.contains('[') {
        return Vec::new();
    }

    if word.contains('=') {
        return Vec::new();
    }

    let chars = raw.chars().collect::<Vec<_>>();
    let mut index = 0usize;
    let mut has_star = false;
    let mut has_question = false;
    let mut has_bracket = false;
    let mut globstar = false;
    let mut operators = Vec::new();

    while index < chars.len() {
        if chars[index] == '$' && chars.get(index + 1) == Some(&'\'') {
            if let Some(next_index) = skip_quoted(&chars, index + 2, '\'') {
                index = next_index;
                continue;
            }
        }

        if chars[index] == '$' && chars.get(index + 1) == Some(&'"') {
            if let Some(next_index) = skip_quoted(&chars, index + 2, '"') {
                index = next_index;
                continue;
            }
        }

        if chars[index] == '\'' {
            if let Some(next_index) = skip_quoted(&chars, index + 1, '\'') {
                index = next_index;
                continue;
            }
        }

        if chars[index] == '"' {
            if let Some(next_index) = skip_quoted(&chars, index + 1, '"') {
                index = next_index;
                continue;
            }
        }

        if chars[index] == '`' {
            if let Some(next_index) = skip_backtick(&chars, index) {
                index = next_index;
                continue;
            }
        }

        if chars[index] == '$' && chars.get(index + 1) == Some(&'(') {
            if let Some(next_index) = skip_dollar_paren(&chars, index) {
                index = next_index;
                continue;
            }
        }

        if chars[index] == '$' && chars.get(index + 1) == Some(&'[') {
            if let Some(next_index) = skip_dollar_bracket(&chars, index) {
                index = next_index;
                continue;
            }
        }

        if chars[index] == '$' && chars.get(index + 1) == Some(&'{') {
            if let Some(next_index) = skip_braced_parameter(&chars, index) {
                index = next_index;
                continue;
            }
        }

        match chars[index] {
            '*' => {
                has_star = true;
                if chars.get(index + 1) == Some(&'*') {
                    globstar = true;
                    operators.push("**".to_string());
                    index += 1;
                } else {
                    operators.push("*".to_string());
                }
            }
            '?' => {
                has_question = true;
                operators.push("?".to_string());
            }
            '[' => {
                if let Some(next_index) = skip_bracket_class(&chars, index) {
                    has_bracket = true;
                    operators.push(chars[index..next_index].iter().collect());
                    index = next_index;
                    continue;
                }
            }
            '\\' => index += 1,
            _ => {}
        }
        index += 1;
    }

    if has_star || has_question || has_bracket {
        let operator_metadata = operators
            .iter()
            .map(|operator| operator_metadata(operator))
            .collect();
        vec![PathnamePattern {
            text: word.to_string(),
            operators,
            operator_metadata,
            has_star,
            has_question,
            has_bracket,
            globstar,
            word_index: None,
            assignment_name: None,
        }]
    } else {
        Vec::new()
    }
}

fn operator_metadata(operator: &str) -> crate::parser::WordMetadata {
    crate::parser::WordMetadata::literal(0, operator.to_string(), operator.to_string())
}

fn skip_bracket_class(chars: &[char], start: usize) -> Option<usize> {
    let mut index = start + 1;
    if matches!(chars.get(index), Some('!' | '^')) {
        index += 1;
    }
    if chars.get(index) == Some(&']') {
        index += 1;
    }
    while index < chars.len() {
        match chars[index] {
            ']' => return Some(index + 1),
            '\\' => index += 1,
            _ => {}
        }
        index += 1;
    }
    None
}

fn skip_quoted(chars: &[char], start: usize, delimiter: char) -> Option<usize> {
    let mut index = start;
    let mut escaped = false;
    while index < chars.len() {
        let ch = chars[index];
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        if delimiter == '"' && ch == '\\' {
            escaped = true;
            index += 1;
            continue;
        }
        // GNU parse.y xparse_dolparen: inside double quotes a `$(...)` or
        // `` `...` `` body is parsed with its own quote state — a `"`
        // inside it does NOT close the outer quote. Skip the nested body
        // wholesale so `"$(printf "%s" "*")"` keeps the inner `*` quoted.
        // The same holds for `${...}` operator words (`"${v:-"*"}"`).
        if delimiter == '"' && ch == '$' && chars.get(index + 1) == Some(&'(') {
            if let Some(next_index) = skip_dollar_paren(chars, index) {
                index = next_index;
                continue;
            }
        }
        if delimiter == '"' && ch == '$' && chars.get(index + 1) == Some(&'{') {
            if let Some(next_index) = skip_braced_parameter(chars, index) {
                index = next_index;
                continue;
            }
        }
        if delimiter == '"' && ch == '`' {
            if let Some(next_index) = skip_backtick(chars, index) {
                index = next_index;
                continue;
            }
        }
        if ch == delimiter {
            return Some(index + 1);
        }
        index += 1;
    }
    None
}

pub(crate) fn skip_dollar_paren(chars: &[char], start: usize) -> Option<usize> {
    let mut index = start + 2;
    let mut depth = 1usize;
    let mut single = false;
    let mut double = false;
    let mut in_backtick = false;
    let mut escaped = false;
    while index < chars.len() {
        let ch = chars[index];
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        if ch == '\\' && !single {
            escaped = true;
            index += 1;
            continue;
        }
        if !single && !double && !in_backtick && ch == '$' && chars.get(index + 1) == Some(&'\'') {
            if let Some(next_index) = skip_ansi_c_single_quoted(chars, index + 2) {
                index = next_index;
                continue;
            }
        }
        match ch {
            '\'' if !double && !in_backtick => single = !single,
            '"' if !single && !in_backtick => double = !double,
            '`' if !single => in_backtick = !in_backtick,
            '(' if !single && !double && !in_backtick => depth += 1,
            ')' if !single && !double && !in_backtick => {
                depth = depth.saturating_sub(1);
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

fn skip_ansi_c_single_quoted(chars: &[char], start: usize) -> Option<usize> {
    let mut index = start;
    while index < chars.len() {
        if chars[index] == '\\' {
            index += 2;
            continue;
        }
        if chars[index] == '\'' {
            return Some(index + 1);
        }
        index += 1;
    }
    None
}

pub(crate) fn skip_dollar_bracket(chars: &[char], start: usize) -> Option<usize> {
    let mut index = start + 2;
    let mut depth = 0usize;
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
        if ch == '\\' {
            escaped = true;
            index += 1;
            continue;
        }
        match ch {
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '[' if !single && !double => depth += 1,
            ']' if !single && !double && depth > 0 => depth -= 1,
            ']' if !single && !double => return Some(index + 1),
            _ => {}
        }
        index += 1;
    }
    None
}

pub(crate) fn skip_braced_parameter(chars: &[char], start: usize) -> Option<usize> {
    let mut index = start + 2;
    let mut depth = 1usize;
    while index < chars.len() {
        if chars[index] == '$' && chars.get(index + 1) == Some(&'{') {
            depth += 1;
            index += 2;
            continue;
        }
        if chars[index] == '}' {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return Some(index + 1);
            }
        }
        index += 1;
    }
    None
}

pub(crate) fn skip_backtick(chars: &[char], start: usize) -> Option<usize> {
    let mut index = start + 1;
    let mut escaped = false;
    while index < chars.len() {
        let ch = chars[index];
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            index += 1;
            continue;
        }
        if ch == '`' {
            return Some(index + 1);
        }
        index += 1;
    }
    None
}

/// Skip a nested `$(...)` / `${...}` / `` `...` `` expansion body that starts
/// at `chars[index]`, returning the index just past it. GNU gives each such
/// body its own quote state (parse.y xparse_dolparen / parse_matched_pair),
/// so quote characters and backslash escapes inside never apply to the
/// enclosing word. Returns None when `chars[index]` does not open a nested
/// body or the body is unterminated.
pub(crate) fn skip_nested_expansion(chars: &[char], index: usize) -> Option<usize> {
    match (chars.get(index), chars.get(index + 1)) {
        (Some('$'), Some('(')) => skip_dollar_paren(chars, index),
        (Some('$'), Some('[')) => skip_dollar_bracket(chars, index),
        (Some('$'), Some('{')) => skip_braced_parameter(chars, index),
        (Some('`'), _) => skip_backtick(chars, index),
        _ => None,
    }
}
