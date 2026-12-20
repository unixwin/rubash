//! Word specifiers, history tokenizer, top-level expansion passes, and unit tests.

use super::*;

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

/// histexpand.c history_expand (with bash configuration: quotes inhibit
/// expansion, bash no-expand char set, comment char from histchars[2]).
pub fn history_expand(
    hstring: &str,
    hist: &dyn HistLookup,
    state: &mut HistEngineState,
    ctx: HistCtx,
) -> HistExpandResult {
    let mut modified = false;
    let mut only_printing = false;

    // Quick substitution: caret-x-caret-y equals double-bang :s with carets
    // (histexpand.c:952-961).
    if hstring.starts_with(ctx.chars.subst) {
        let string = format!("{}{}:s{}", ctx.chars.expand, ctx.chars.expand, hstring);
        let result = expand_pass(&string, hist, state, ctx, &mut modified, &mut only_printing);
        if result.status < 0 {
            return result;
        }
        if only_printing {
            return HistExpandResult {
                status: 2,
                text: result.text,
            };
        }
        return HistExpandResult {
            status: i32::from(modified),
            text: result.text,
        };
    }

    // Pass 1: find the first expansion candidate (histexpand.c:990-1079).
    let chars: Vec<char> = hstring.chars().collect();
    let len = chars.len();
    let mut dquote = false;
    let mut i = 0usize;
    let mut candidate: Option<usize> = None;
    while i < len {
        let c = chars[i];
        let cc = chars.get(i + 1).copied();
        if ctx.chars.comment != '\0'
            && c == ctx.chars.comment
            && !dquote
            && (i == 0 || member(chars[i - 1], HISTORY_WORD_DELIMITERS))
        {
            // The rest of the line is a comment: no expansion.
            break;
        } else if c == ctx.chars.expand {
            if cc.is_none_or(|ch| member(ch, NO_EXPAND_CHARS))
                || (dquote && cc == Some('"'))
                || bash_history_inhibit_expansion(&chars, i, ctx)
            {
                i += 1;
                continue;
            } else {
                candidate = Some(i);
                break;
            }
        } else if dquote && c == BS && cc == Some('"') {
            i += 1;
        } else if c == '"' {
            dquote = !dquote;
        } else if !dquote && c == '\'' {
            // Single quotes inhibit history expansion (outside double quotes;
            // histexpand.c:1052-1063).
            let flag = i > 0 && chars[i - 1] == '$';
            i += 1;
            i = hist_string_extract_single_quoted(hstring, i, u32::from(flag));
            if i >= len {
                break;
            }
        } else if c == BS && (cc == Some('\'') || cc == Some(ctx.chars.expand)) {
            i += 1;
        }
        i += 1;
    }

    if candidate.is_none() {
        return HistExpandResult {
            status: 0,
            text: hstring.to_string(),
        };
    }

    // Pass 2: perform the substitutions (histexpand.c:1105-1290).
    let result = expand_pass(hstring, hist, state, ctx, &mut modified, &mut only_printing);
    if result.status < 0 {
        return result;
    }
    if only_printing {
        return HistExpandResult {
            status: 2,
            text: result.text,
        };
    }
    HistExpandResult {
        status: i32::from(modified),
        text: result.text,
    }
}

/// The expansion pass (histexpand.c:1105-1290).
fn expand_pass(
    string: &str,
    hist: &dyn HistLookup,
    state: &mut HistEngineState,
    ctx: HistCtx,
    modified: &mut bool,
    only_printing: &mut bool,
) -> HistExpandResult {
    let chars: Vec<char> = string.chars().collect();
    let len = chars.len();
    let mut result = String::new();
    let mut i = 0usize;
    let mut dquote = false;
    let mut passc = false;

    while i < len {
        let tchar = chars[i];
        if passc {
            passc = false;
            result.push(tchar);
            i += 1;
            continue;
        }

        if tchar == ctx.chars.expand {
            let cc = chars.get(i + 1).copied();
            if cc.is_none_or(|ch| member(ch, NO_EXPAND_CHARS)) || (dquote && cc == Some('"')) {
                result.push(tchar);
                i += 1;
                continue;
            }
            // Inhibit check against the expansion-so-far (histexpand.c:1229):
            // append the expansion char and the following char, check, then
            // un-add the following char on inhibition.
            let save_len = result.chars().count();
            let mut probe = result.clone();
            probe.push(tchar);
            if let Some(ccc) = cc {
                probe.push(ccc);
            }
            let probe_chars: Vec<char> = probe.chars().collect();
            let inhibited = bash_history_inhibit_expansion(&probe_chars, save_len, ctx);
            if inhibited {
                result.push(tchar);
                i += 1;
                continue;
            }

            let qc = if dquote { Some('"') } else { None };
            let mut eindex = i;
            let mut temp: Option<String> = None;
            let current_line = result.clone();
            let r = history_expand_internal(
                string,
                i,
                qc,
                &mut eindex,
                &mut temp,
                &current_line,
                hist,
                state,
                ctx,
            );
            if r < 0 {
                return HistExpandResult {
                    status: -1,
                    text: temp.unwrap_or_else(|| "history expansion failed".to_string()),
                };
            }
            if let Some(temp) = temp {
                *modified = true;
                if !temp.is_empty() {
                    result.push_str(&temp);
                }
            }
            *only_printing |= r == 1;
            i = eindex;
            continue;
        }

        match tchar {
            BS => {
                passc = true;
                result.push(tchar);
            }
            '"' => {
                dquote = !dquote;
                result.push(tchar);
            }
            '\'' if !dquote => {
                // Single quotes inhibit history expansion: copy verbatim,
                // including the opening quote, through the closing quote
                // (histexpand.c:1171-1185).
                let flag = i > 0 && chars[i - 1] == '$';
                result.push(chars[i]);
                i += 1;
                let end = hist_string_extract_single_quoted(string, i, u32::from(flag));
                let upto = (end + 1).min(len);
                while i < upto {
                    result.push(chars[i]);
                    i += 1;
                }
                continue;
            }
            c if ctx.chars.comment != '\0'
                && c == ctx.chars.comment
                && !dquote
                && (i == 0 || member(chars[i - 1], HISTORY_WORD_DELIMITERS)) =>
            {
                // The comment char at a word start: copy the rest verbatim
                // (histexpand.c:1196-1208).
                while i < len {
                    result.push(chars[i]);
                    i += 1;
                }
                break;
            }
            _ => result.push(tchar),
        }
        i += 1;
    }

    HistExpandResult {
        status: 0,
        text: result,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct SingleEntryHist;

    impl HistLookup for SingleEntryHist {
        fn base(&self) -> usize {
            1
        }
        fn length(&self) -> usize {
            1
        }
        fn get(&self, offset: usize) -> Option<&str> {
            (offset == 1).then_some("echo alpha beta")
        }
    }

    #[test]
    fn overflowing_event_and_word_specifiers_fail_without_panicking() {
        let ctx = HistCtx {
            chars: HistChars::default(),
            posix: false,
        };
        let mut state = HistEngineState::default();

        let ev = history_expand(
            "!999999999999999999999999",
            &SingleEntryHist,
            &mut state,
            ctx,
        );
        assert_eq!(ev.status, -1);
        assert!(ev.text.contains("event not found"), "text={}", ev.text);

        let ws = history_expand("!!:9223372036854775807", &SingleEntryHist, &mut state, ctx);
        assert_eq!(ws.status, -1);
        assert!(ws.text.contains("bad word specifier"), "text={}", ws.text);

        assert_eq!(history_arg_extract(0, i64::MAX, "echo a b", ctx), None);
        assert_eq!(history_arg_extract(i64::MIN, 0, "echo a b", ctx), None);
    }
}
