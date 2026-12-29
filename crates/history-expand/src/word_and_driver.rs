//! Word specifiers, history tokenizer, top-level expansion passes, and unit tests.

use super::*;

#[path = "driver.rs"]
mod driver;

pub use driver::history_expand;

/// Sentinel for the dollar word designator inside history_arg_extract.
const DOLLAR: i64 = -2;

/// histexpand.c get_history_word_specifier. Err holds the updated index for
/// the bad-word-specifier error.
pub(super) fn get_history_word_specifier(
    spec: &str,
    from: &str,
    caller_index: &mut usize,
    state: &mut HistEngineState,
    ctx: HistCtx,
) -> Result<Option<String>, usize> {
    let chars: Vec<char> = spec.chars().collect();
    let mut i = *caller_index;
    let first: i64;
    let last: i64;
    let mut expecting_word_spec = false;

    if chars.get(i) == Some(&':') {
        i += 1;
        expecting_word_spec = true;
    }

    // Percent: the word last matched by the substring search
    // (histexpand.c:1335-1339).
    if chars.get(i) == Some(&'%') {
        *caller_index = i + 1;
        return Ok(Some(state.search_match.clone().unwrap_or_default()));
    }
    // Star: all arguments; an empty result is still a word spec
    // (histexpand.c:1342-1347).
    if chars.get(i) == Some(&'*') {
        *caller_index = i + 1;
        return Ok(Some(
            history_arg_extract(1, DOLLAR, from, ctx).unwrap_or_default(),
        ));
    }
    // Dollar: last argument (histexpand.c:1350-1354).
    if chars.get(i) == Some(&'$') {
        *caller_index = i + 1;
        return Ok(history_arg_extract(DOLLAR, DOLLAR, from, ctx));
    }

    if chars.get(i) == Some(&'-') {
        first = 0;
    } else if chars.get(i) == Some(&'^') {
        first = 1;
        i += 1;
    } else if chars.get(i).map(|c| is_digit(*c)) == Some(true) && expecting_word_spec {
        let mut value: i64 = 0;
        while let Some(digit) = chars
            .get(i)
            .filter(|c| is_digit(**c))
            .and_then(|c| c.to_digit(10))
        {
            value = value.saturating_mul(10).saturating_add(digit as i64);
            i += 1;
        }
        first = value;
    } else {
        return Ok(None);
    }

    if chars.get(i) == Some(&'^') || chars.get(i) == Some(&'*') {
        last = if chars.get(i) == Some(&'^') {
            1
        } else {
            DOLLAR
        };
        i += 1;
    } else if chars.get(i) != Some(&'-') {
        last = first;
    } else {
        i += 1;
        if chars.get(i).map(|c| is_digit(*c)) == Some(true) {
            let mut value: i64 = 0;
            while let Some(digit) = chars
                .get(i)
                .filter(|c| is_digit(**c))
                .and_then(|c| c.to_digit(10))
            {
                value = value.saturating_mul(10).saturating_add(digit as i64);
                i += 1;
            }
            last = value;
        } else if chars.get(i) == Some(&'$') {
            i += 1;
            last = DOLLAR;
        } else if chars.get(i) == Some(&'^') {
            i += 1;
            last = 1;
        } else {
            last = -1; // x- abbreviates x through second-to-last
        }
    }

    *caller_index = i;

    if last >= first || last == DOLLAR || last < 0 {
        match history_arg_extract(first, last, from, ctx) {
            Some(result) => Ok(Some(result)),
            None => Err(i),
        }
    } else {
        Err(i)
    }
}

/// histexpand.c history_arg_extract: extract words first..last (inclusive).
pub fn history_arg_extract(first: i64, last: i64, string: &str, ctx: HistCtx) -> Option<String> {
    let list = history_tokenize(string, Some(ctx.chars.comment))?;
    let len = list.len() as i128;
    let dollar = i128::from(DOLLAR);

    let mut first = i128::from(first);
    let mut last = i128::from(last);
    if last < 0 && last != dollar {
        last = len + last - 1;
    }
    if first < 0 && first != dollar {
        first = len + first - 1;
    }
    if last == dollar {
        last = len - 1;
    }
    if first == dollar {
        first = len - 1;
    }
    last += 1;

    if first >= len || last > len || first < 0 || last < 0 || first > last {
        return None;
    }

    let mut parts: Vec<&str> = Vec::new();
    let mut index = first as usize;
    let end = last as usize;
    while index < end {
        parts.push(&list[index]);
        index += 1;
    }
    Some(parts.join(" "))
}

/// histexpand.c history_tokenize_word: end of the word at char index ind,
/// honoring quotes, command/process substitution, and extglob parens.
pub fn history_tokenize_word(string: &str, ind: usize, comment_char: char) -> usize {
    let chars: Vec<char> = string.chars().collect();
    let len = chars.len();
    let mut i = ind;
    let mut delimiter: char = '\0';
    let mut nestdelim = 0usize;
    let mut delimopen: char = '\0';

    if i < len && member(chars[i], "()\n") {
        return i + 1;
    }

    // Digit sequence that may start a file descriptor redirection
    // (histexpand.c:1497-1511).
    if i < len && is_digit(chars[i]) {
        let mut j = i;
        while j < len && is_digit(chars[j]) {
            j += 1;
        }
        if j == len {
            return j;
        }
        if chars[j] == '<' || chars[j] == '>' {
            i = j;
        } else {
            return get_word_tail(&chars, i, delimiter, nestdelim, delimopen);
        }
    }

    if i < len && member(chars[i], "<>;&|") {
        let peek = chars.get(i + 1).copied();
        if peek == Some(chars[i]) {
            if peek == Some('<') && matches!(chars.get(i + 2), Some(&'-') | Some(&'<')) {
                i += 1;
            }
            return i + 2;
        } else if peek == Some('&') && (chars[i] == '>' || chars[i] == '<') {
            let mut j = i + 2;
            while j < len && is_digit(chars[j]) {
                j += 1;
            }
            if j < len && chars[j] == '-' {
                j += 1;
            }
            return j;
        } else if (peek == Some('>') && chars[i] == '&') || (peek == Some('|') && chars[i] == '>') {
            return i + 2;
        } else if peek == Some('(') && (chars[i] == '>' || chars[i] == '<') {
            i += 2;
            delimopen = '(';
            delimiter = ')';
            nestdelim = 1;
            return get_word_tail(&chars, i, delimiter, nestdelim, delimopen);
        }
        return i + 1;
    }

    let _ = comment_char;
    get_word_tail(&chars, i, delimiter, nestdelim, delimopen)
}

fn get_word_tail(
    chars: &[char],
    mut i: usize,
    mut delimiter: char,
    mut nestdelim: usize,
    mut delimopen: char,
) -> usize {
    let len = chars.len();

    if delimiter == '\0' && i < len && member(chars[i], HISTORY_QUOTE_CHARACTERS) {
        delimiter = chars[i];
        i += 1;
    }

    while i < len {
        let c = chars[i];
        if c == BS && chars.get(i + 1) == Some(&'\n') {
            i += 1;
            continue;
        }
        if c == BS && delimiter != '\'' && (delimiter != '"' || member(c, SLASHIFY_IN_QUOTES)) {
            i += 1;
            if i == len {
                break;
            }
            continue;
        }
        if nestdelim > 0 && c == delimopen {
            nestdelim += 1;
            i += 1;
            continue;
        }
        if nestdelim > 0 && c == delimiter {
            nestdelim -= 1;
            if nestdelim == 0 {
                delimiter = '\0';
            }
            i += 1;
            continue;
        }
        if delimiter != '\0' && c == delimiter {
            delimiter = '\0';
            i += 1;
            continue;
        }
        // Command/process substitution and extended glob stay one word
        // (histexpand.c:1599-1608).
        if nestdelim == 0
            && delimiter == '\0'
            && member(c, "<>$!@?+*")
            && chars.get(i + 1) == Some(&'(')
        {
            i += 1;
            if chars.get(i + 1).is_none() {
                break;
            }
            delimopen = '(';
            delimiter = ')';
            nestdelim = 1;
            i += 1;
            continue;
        }
        if delimiter == '\0' && member(c, HISTORY_WORD_DELIMITERS) {
            break;
        }
        if delimiter == '\0' && member(c, HISTORY_QUOTE_CHARACTERS) {
            delimiter = c;
        }
        i += 1;
    }
    i
}

/// histexpand.c history_tokenize_internal: a token starting with the history
/// comment char terminates tokenization (histexpand.c:1656).
fn history_tokenize_internal(
    string: &str,
    wind: i64,
    comment_char: Option<char>,
) -> (Vec<String>, i64) {
    let mut result: Vec<String> = Vec::new();
    let mut result_index: i64 = -1;
    let mut i = 0usize;
    let chars: Vec<char> = string.chars().collect();
    let len = chars.len();

    while i < len {
        while i < len && fielddelim(chars[i]) {
            i += 1;
        }
        if i >= len || Some(chars[i]) == comment_char {
            break;
        }
        let start = i;
        i = history_tokenize_word(string, start, comment_char.unwrap_or('#'));
        if i == start && i < len {
            i += 1;
            while i < len && member(chars[i], HISTORY_WORD_DELIMITERS) {
                i += 1;
            }
        }
        if wind != -1 && wind >= start as i64 && wind < i as i64 {
            result_index = result.len() as i64;
        }
        result.push(chars[start..i].iter().collect());
    }
    (result, result_index)
}

/// histexpand.c history_tokenize.
pub fn history_tokenize(string: &str, comment_char: Option<char>) -> Option<Vec<String>> {
    let (result, _) = history_tokenize_internal(string, -1, comment_char);
    if result.is_empty() {
        None
    } else {
        Some(result)
    }
}

/// histexpand.c history_find_word: the word containing char index ind.
pub(super) fn history_find_word(line: &str, ind: usize, _ctx: HistCtx) -> Option<String> {
    let (words, wind) = history_tokenize_internal(line, ind as i64, None);
    if wind < 0 {
        return None;
    }
    words.get(wind as usize).cloned()
}
