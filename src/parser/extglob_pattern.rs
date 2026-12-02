use super::{CommandNode, ExtglobPattern};

pub(super) fn record_extglob_patterns_for_assignment(
    command: &mut CommandNode,
    assignment_name: &str,
    value: &str,
    raw_value: &str,
    word_index: Option<usize>,
    read_gate_on: bool,
) {
    let patterns = extglob_patterns_in_word_with_raw(value, raw_value)
        .into_iter()
        .map(|mut pattern| {
            pattern.assignment_name = Some(assignment_name.to_string());
            pattern.word_index = word_index;
            // rubash#3224: the read-time gate of the producing token
            // (see ExtglobPattern::read_gate_on).
            pattern.read_gate_on = read_gate_on;
            pattern
        });
    command.extglob_patterns.extend(patterns);
}

pub(super) fn extglob_patterns_in_word(word: &str) -> Vec<ExtglobPattern> {
    let chars = word.chars().collect::<Vec<_>>();
    extglob_patterns_in_chars(&chars)
}

pub(super) fn extglob_patterns_in_word_with_raw(word: &str, raw: &str) -> Vec<ExtglobPattern> {
    // Provably-empty admission (rubash#117 whitelist discipline): every
    // production this scan can find requires the trigger byte below, so its
    // absence proves the empty answer and skips the char collect + walk.
    // GNU anchor: parse.y:5305 read_token_word reads a word once; GNU runs
    // NO per-word expansion scans at parse time at all (subst.c analyzes at
    // execution) — this port's scans are the executor-facing metadata
    // source, and the gate only skips scans that cannot match.
    if !word.contains('(') && !raw.contains('(') {
        return Vec::new();
    }

    if word == raw && !raw_contains_shell_quotes(raw) {
        return extglob_patterns_in_word(word);
    }

    let chars = raw.chars().collect::<Vec<_>>();
    extglob_patterns_in_raw_chars(&chars)
}

fn raw_contains_shell_quotes(raw: &str) -> bool {
    raw.contains('\'') || raw.contains('"')
}

fn extglob_patterns_in_chars(chars: &[char]) -> Vec<ExtglobPattern> {
    let mut patterns = Vec::new();
    let mut index = 0;
    while index < chars.len() {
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

        if matches!(chars[index], '@' | '!' | '+' | '?' | '*') && chars.get(index + 1) == Some(&'(')
        {
            if let Some((pattern, next_index)) = extglob_pattern(&chars, index) {
                let nested = extglob_patterns_in_word(&pattern.pattern);
                patterns.push(pattern);
                patterns.extend(nested);
                index = next_index;
                continue;
            }
        }
        index += 1;
    }
    patterns
}

fn extglob_patterns_in_raw_chars(chars: &[char]) -> Vec<ExtglobPattern> {
    let mut patterns = Vec::new();
    let mut index = 0;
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

        if matches!(chars[index], '@' | '!' | '+' | '?' | '*') && chars.get(index + 1) == Some(&'(')
        {
            if let Some((pattern, next_index)) = extglob_pattern(&chars, index) {
                let nested = extglob_patterns_in_word(&pattern.pattern);
                patterns.push(pattern);
                patterns.extend(nested);
                index = next_index;
                continue;
            }
        }

        index += 1;
    }
    patterns
}

fn extglob_pattern(chars: &[char], start: usize) -> Option<(ExtglobPattern, usize)> {
    let operator = chars[start];
    let open = start + 1;
    let close = matching_group_end(chars, open)?;
    let pattern = chars[open + 1..close].iter().collect::<String>();
    let (alternatives, operators) = split_alternatives(&pattern);
    Some((
        ExtglobPattern {
            text: chars[start..=close].iter().collect(),
            open_delimiter: format!("{operator}("),
            open_delimiter_metadata: delimiter_metadata(&format!("{operator}(")),
            operator,
            operator_metadata: delimiter_metadata(&operator.to_string()),
            pattern,
            close_delimiter: ")".to_string(),
            close_delimiter_metadata: delimiter_metadata(")"),
            alternative_operator_metadata: operators
                .iter()
                .map(|operator| operator_token_metadata(operator))
                .collect(),
            operators,
            alternatives,
            word_index: None,
            assignment_name: None,
            // Stamped by the recording intake (see
            // ExtglobPattern::read_gate_on); the bare text scan does
            // not know the producing pass's gate.
            read_gate_on: false,
        },
        close + 1,
    ))
}

fn operator_token_metadata(operator: &str) -> crate::parser::WordMetadata {
    crate::parser::WordMetadata::literal(0, operator.to_string(), operator.to_string())
}

fn delimiter_metadata(delimiter: &str) -> Box<crate::parser::WordMetadata> {
    Box::new(crate::parser::WordMetadata::new(
        0,
        delimiter.to_string(),
        delimiter.to_string(),
    ))
}

fn matching_group_end(chars: &[char], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    let mut index = open;
    while index < chars.len() {
        match chars[index] {
            '(' => depth += 1,
            ')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return Some(index);
                }
            }
            '[' => {
                index += 1;
                while index < chars.len() && chars[index] != ']' {
                    if chars[index] == '\\' {
                        index += 1;
                    }
                    index += 1;
                }
            }
            '\\' => index += 1,
            _ => {}
        }
        index += 1;
    }
    None
}

fn split_alternatives(pattern: &str) -> (Vec<String>, Vec<String>) {
    let chars = pattern.chars().collect::<Vec<_>>();
    let mut alternatives = Vec::new();
    let mut operators = Vec::new();
    let mut start = 0usize;
    let mut depth = 0usize;
    let mut index = 0usize;
    while index < chars.len() {
        match chars[index] {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            '|' if depth == 0 => {
                alternatives.push(chars[start..index].iter().collect());
                operators.push("|".to_string());
                start = index + 1;
            }
            '[' => {
                index += 1;
                while index < chars.len() && chars[index] != ']' {
                    if chars[index] == '\\' {
                        index += 1;
                    }
                    index += 1;
                }
            }
            '\\' => index += 1,
            _ => {}
        }
        index += 1;
    }
    alternatives.push(chars[start..].iter().collect());
    (alternatives, operators)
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
        // rubash#4346 / GNU parse.y xparse_dolparen: inside double quotes a
        // `$(...)`, `$[...]`, `${...}`, or `` `...` `` body owns its own
        // quote state — a `"` inside `'...'` (e.g. `"$(echo 'a"?(b')"`) does
        // NOT close the outer double quote or expose `?(` as an unquoted
        // extglob group in the enclosing word.
        if delimiter == '"' {
            if let Some(next_index) = super::pathname_pattern::skip_nested_expansion(chars, index) {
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

fn skip_dollar_paren(chars: &[char], start: usize) -> Option<usize> {
    let mut index = start + 2;
    let mut depth = 1usize;
    let mut single = false;
    let mut double = false;
    // A backquote group is its own quote state (parse.y:3877
    // parse_matched_pair's grouping branch does not parse constructs
    // inside a backquote body, so a quote inside it is ordinary text):
    // track it like `skip_compound_subscript_span` does, so an unbalanced
    // `"` inside `` `...` `` cannot leak into the paren count (rubash#3435:
    // `@(ax|$(echo `echo "q`)ay)` must still parse as an extglob group).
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

fn skip_dollar_bracket(chars: &[char], start: usize) -> Option<usize> {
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

fn skip_braced_parameter(chars: &[char], start: usize) -> Option<usize> {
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

fn skip_backtick(chars: &[char], start: usize) -> Option<usize> {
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

#[cfg(test)]
mod tests {
    use super::extglob_patterns_in_word_with_raw;

    #[test]
    fn issue4346_double_quoted_comsub_with_single_quoted_quote_and_extglob_is_inert() {
        for raw in [
            r#""$(echo 'a"?(b')""#,
            r#""$(echo 'a"*(b')""#,
            r#""$(echo 'a"+(b')""#,
            r#""$(echo 'a"@(b')""#,
            r#""$(echo 'a"!(b')""#,
            r#""$(echo 'a"b?(c')""#,
            r##""$(sed -nE 's/^base_ref:[[:space:]]*"?([^"#[:space:]]+)"?.*$/\1/p' "$CONFIG_FILE" | head -n 1)""##,
        ] {
            let patterns = extglob_patterns_in_word_with_raw(raw, raw);
            assert!(
                patterns.is_empty(),
                "expected no top-level extglob pattern for {raw}, got {patterns:?}"
            );
        }
    }
}
