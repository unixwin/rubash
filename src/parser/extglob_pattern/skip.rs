pub(super) fn skip_quoted(chars: &[char], start: usize, delimiter: char) -> Option<usize> {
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
            if let Some(next_index) =
                super::super::pathname_pattern::skip_nested_expansion(chars, index)
            {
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

pub(super) fn skip_dollar_paren(chars: &[char], start: usize) -> Option<usize> {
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

pub(super) fn skip_dollar_bracket(chars: &[char], start: usize) -> Option<usize> {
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

pub(super) fn skip_braced_parameter(chars: &[char], start: usize) -> Option<usize> {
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

pub(super) fn skip_backtick(chars: &[char], start: usize) -> Option<usize> {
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
