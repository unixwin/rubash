//! History expansion engine (the event/word-designator/modifier language).
//!
//! GNU Bash source ownership (vendored 5.3 sources):
//! - lib/readline/histexpand.c: history_expand (pass 1 and pass 2),
//!   history_expand_internal, get_history_event, get_history_word_specifier,
//!   history_arg_extract, get_subst_pattern, postproc_subst_rhs,
//!   quote_breaks, hist_error, hist_string_extract_single_quoted,
//!   history_tokenize/_internal/_word, history_find_word
//! - bashhist.c: bash_history_inhibit_expansion, bash_history_no_expand_chars
//! - subst.c: skip_to_histexp (quoting/command-substitution aware scan)
//!
//! Expansion happens once on the raw text before the shell parses it, exactly
//! like GNU's pre_process_line call path. histchars maps to (expansion char,
//! quick-substitution char, comment char).

/// histexpand.c HISTORY_WORD_DELIMITERS.
pub const HISTORY_WORD_DELIMITERS: &str = " \t\n;&()|<>";
/// histexpand.c HISTORY_EVENT_DELIMITERS.
const HISTORY_EVENT_DELIMITERS: &str = "^$*%-";
/// bashhist.c bash_history_no_expand_chars (bash override of the library set).
const NO_EXPAND_CHARS: &str = " \t\n\r=;&|()<>";
/// bashhist.c bash_initialize_history: history_search_delimiter_chars.
const SEARCH_DELIMITER_CHARS: &str = ";&()|<>";
/// histexpand.c HISTORY_QUOTE_CHARACTERS (double quote, quote, backtick).
const HISTORY_QUOTE_CHARACTERS: &str = "\"'\u{60}";
/// histexpand.c slashify_in_quotes (backslash, backtick, quote, dollar).
const SLASHIFY_IN_QUOTES: &str = "\\\u{60}\"$";

const EVENT_NOT_FOUND: i32 = 1;
const BAD_WORD_SPEC: i32 = 2;
const SUBST_FAILED: i32 = 3;
const BAD_MODIFIER: i32 = 4;
const NO_PREV_SUBST: i32 = 5;

/// Backslash as a char constant.
const BS: char = '\\';
/// Backtick as a char constant (escape form for source hygiene).
const BT: char = '\u{60}';

/// Expansion state persisting across expansions within one session
/// (histexpand.c statics: search_string, search_match, subst_lhs, subst_rhs).
#[derive(Debug, Default, Clone)]
pub struct HistEngineState {
    pub search_string: Option<String>,
    pub search_match: Option<String>,
    pub subst_lhs: Option<String>,
    pub subst_rhs: Option<String>,
}

/// histchars=(expansion, quick-substitution, comment) — defaults ! ^ #.
#[derive(Debug, Clone, Copy)]
pub struct HistChars {
    pub expand: char,
    pub subst: char,
    pub comment: char,
}

impl Default for HistChars {
    fn default() -> Self {
        Self {
            expand: '!',
            subst: '^',
            comment: '#',
        }
    }
}

/// Expansion context threaded through the engine (histchars plus the posix
/// mode flag that changes double-quote handling in the scan).
#[derive(Debug, Clone, Copy)]
pub struct HistCtx {
    pub chars: HistChars,
    pub posix: bool,
}

/// history_expand return: GNU codes -1/0/1/2.
#[derive(Debug)]
pub struct HistExpandResult {
    /// -1 error (text holds the engine message), 0 no expansion, 1 expanded,
    /// 2 print-only (the p modifier).
    pub status: i32,
    pub text: String,
}

mod scan;
pub use scan::bash_history_inhibit_expansion;
use scan::{
    fielddelim, hist_error, hist_string_extract_single_quoted, is_digit, member, quote_breaks,
    sh_single_quote, whitespace,
};

/// History list access used by the event resolver (decouples the engine from
/// the storage representation; mirrors history.c history_get).
pub trait HistLookup {
    /// history_base
    fn base(&self) -> usize;
    /// history_length
    fn length(&self) -> usize;
    /// history_get(offset): offset is absolute (relative to history_base).
    fn get(&self, offset: usize) -> Option<&str>;
}

/// histexpand.c get_history_event: resolve the event at caller_index.
/// Returns the event line (None on failure) and the post-parse index in both
/// cases (the failure index feeds hist_error, like the C *caller_index).
fn get_history_event(
    string: &str,
    caller_index: usize,
    delimiting_quote: Option<char>,
    hist: &dyn HistLookup,
    state: &mut HistEngineState,
    ctx: HistCtx,
) -> (Option<String>, usize) {
    let chars: Vec<char> = string.chars().collect();
    let histchar = ctx.chars.expand;
    let mut i = caller_index;
    if chars.get(i).copied() != Some(histchar) {
        return (None, i);
    }
    i += 1;

    // Double expansion char: the previous command.
    if chars.get(i).copied() == Some(histchar) {
        i += 1;
        let which = hist.base().saturating_add(hist.length().saturating_sub(1));
        return (hist.get(which).map(|line| line.to_string()), i);
    }

    let mut sign = 1;
    if chars.get(i) == Some(&'-') && chars.get(i + 1).map(|c| is_digit(*c)) == Some(true) {
        sign = -1;
        i += 1;
    }

    // Numeric specification.
    if chars.get(i).map(|c| is_digit(*c)) == Some(true) {
        let mut which: usize = 0;
        while let Some(digit) = chars
            .get(i)
            .filter(|c| is_digit(**c))
            .and_then(|c| c.to_digit(10))
        {
            which = which.saturating_mul(10).saturating_add(digit as usize);
            i += 1;
        }
        if sign < 0 {
            let total = hist.length().saturating_add(hist.base());
            if which >= total {
                return (None, i);
            }
            which = total - which;
        }
        return (hist.get(which).map(|line| line.to_string()), i);
    }

    // question-mark substring search.
    let mut substring_okay = false;
    if chars.get(i) == Some(&'?') {
        substring_okay = true;
        i += 1;
    }

    let local_index = i;
    while i < chars.len() {
        let c = chars[i];
        let breaks = (!substring_okay
            && (whitespace(c)
                || c == ':'
                || (i > local_index && c == '-')
                || (c != '-' && member(c, HISTORY_EVENT_DELIMITERS))
                || member(c, SEARCH_DELIMITER_CHARS)
                || delimiting_quote == Some(c)))
            || c == '\n'
            || (substring_okay && c == '?');
        if breaks {
            break;
        }
        i += 1;
    }

    let which = i - local_index;
    let mut temp: String = chars[local_index..local_index + which].iter().collect();

    if substring_okay && chars.get(i) == Some(&'?') {
        i += 1;
    }

    // Empty substring search reuses the last search string.
    if temp.is_empty() && substring_okay {
        match state.search_string.clone() {
            Some(s) if !s.is_empty() => temp = s,
            _ => return (None, i),
        }
    }

    // Search backwards through the history list (histsearch.c
    // history_search_internal with listdir=-1).
    let mut position = hist.length().saturating_sub(1);
    loop {
        if hist.length() == 0 {
            return (None, i);
        }
        let Some(entry) = hist.get(hist.base() + position) else {
            if position == 0 {
                return (None, i);
            }
            position -= 1;
            continue;
        };
        let found = if substring_okay {
            entry.rfind(&temp)
        } else {
            entry.starts_with(&temp).then_some(0usize)
        };
        if let Some(line_index) = found {
            if substring_okay {
                state.search_string = Some(temp.clone());
                state.search_match = history_find_word(entry, line_index, ctx);
            }
            return (Some(entry.to_string()), i);
        }
        if position == 0 {
            return (None, i);
        }
        position -= 1;
    }
}

/// histexpand.c get_subst_pattern: extract the pattern delimited by
/// the given char from index i; backslash quotes the delimiter.
fn get_subst_pattern(
    chars: &[char],
    i: usize,
    delimiter: char,
    is_rhs: bool,
) -> (Option<String>, usize) {
    let mut si = i;
    while si < chars.len() && chars[si] != delimiter {
        if chars[si] == BS && chars.get(si + 1) == Some(&delimiter) {
            si += 1;
        }
        si += 1;
    }
    let closed = si < chars.len();
    let mut s: Option<String> = None;
    if si > i || is_rhs {
        let mut buf = String::new();
        let mut k = i;
        while k < si {
            if chars[k] == BS && chars.get(k + 1) == Some(&delimiter) {
                k += 1;
            }
            buf.push(chars[k]);
            k += 1;
        }
        s = Some(buf);
    }
    let mut ni = si;
    if closed {
        ni += 1;
    }
    (s, ni)
}

/// histexpand.c postproc_subst_rhs: replace unquoted ampersand in rhs with lhs.
fn postproc_subst_rhs(state: &mut HistEngineState) {
    let lhs = state.subst_lhs.clone().unwrap_or_default();
    let rhs = state.subst_rhs.clone().unwrap_or_default();
    let chars: Vec<char> = rhs.chars().collect();
    let mut new = String::new();
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i] == '&' {
            new.push_str(&lhs);
        } else {
            if chars[i] == BS && chars.get(i + 1) == Some(&'&') {
                i += 1;
            }
            new.push(chars[i]);
        }
        i += 1;
    }
    state.subst_rhs = Some(new);
}

/// histexpand.c history_expand_internal: expand one event occurrence.
#[allow(clippy::too_many_arguments)]
fn history_expand_internal(
    string: &str,
    start: usize,
    qc: Option<char>,
    end_index_ptr: &mut usize,
    ret_string: &mut Option<String>,
    current_line: &str,
    hist: &dyn HistLookup,
    state: &mut HistEngineState,
    ctx: HistCtx,
) -> i32 {
    let chars: Vec<char> = string.chars().collect();
    let mut i = start;
    let mut substitute_globally = false;
    let mut subst_bywords = false;
    let mut want_quotes: Option<char> = None;
    let mut print_only = false;

    // Expansion char followed by a word-specifier starter implies the
    // previous event (histexpand.c:549-557).
    let event: String = if chars.get(i + 1).map(|c| member(*c, ":$*%^")) == Some(true) {
        let fake = format!("{}{}", ctx.chars.expand, ctx.chars.expand);
        let (resolved, _) = get_history_event(&fake, 0, None, hist, state, ctx);
        match resolved {
            Some(line) => {
                i += 1;
                line
            }
            None => {
                *ret_string = Some(hist_error(string, start, start + 1, EVENT_NOT_FOUND));
                return -1;
            }
        }
    } else if chars.get(i + 1) == Some(&'#') {
        // The text entered so far (histexpand.c:558-562).
        i += 2;
        current_line.to_string()
    } else {
        let (resolved, ni) = get_history_event(string, i, qc, hist, state, ctx);
        i = ni;
        match resolved {
            Some(line) => line,
            None => {
                *ret_string = Some(hist_error(string, start, i, EVENT_NOT_FOUND));
                return -1;
            }
        }
    };

    // Word designator (histexpand.c:574-589).
    let starting_index = i;
    let word_spec = get_history_word_specifier(string, &event, &mut i, state, ctx);
    let mut temp: String = match word_spec {
        Err(bad) => {
            *ret_string = Some(hist_error(string, starting_index, bad, BAD_WORD_SPEC));
            return -1;
        }
        Ok(spec) => spec.unwrap_or_else(|| event.clone()),
    };

    // Modifiers (histexpand.c:592-836).
    let starting_index = i;
    while chars.get(i) == Some(&':') {
        let mut c = match chars.get(i + 1) {
            Some(c) => *c,
            None => break,
        };

        if c == 'g' || c == 'a' {
            substitute_globally = true;
            i += 1;
            c = chars.get(i + 1).copied().unwrap_or('\0');
        } else if c == 'G' {
            subst_bywords = true;
            i += 1;
            c = chars.get(i + 1).copied().unwrap_or('\0');
        }

        match c {
            'q' => want_quotes = Some('q'),
            'x' => want_quotes = Some('x'),
            'p' => print_only = true,
            't' => {
                if let Some(pos) = temp.rfind('/') {
                    temp = temp[pos + 1..].to_string();
                }
            }
            'h' => {
                if let Some(pos) = temp.rfind('/') {
                    temp.truncate(pos);
                }
            }
            'r' => {
                if let Some(pos) = temp.rfind('.') {
                    temp.truncate(pos);
                }
            }
            'e' => {
                if let Some(pos) = temp.rfind('.') {
                    temp = temp[pos..].to_string();
                }
            }
            '&' | 's' => {
                if c == 's' {
                    if chars.get(i + 2).is_none() {
                        break;
                    }
                    let delimiter = chars[i + 2];
                    i += 3;
                    let (lhs, ni) = get_subst_pattern(&chars, i, delimiter, false);
                    i = ni;
                    match lhs {
                        Some(lhs) => state.subst_lhs = Some(lhs),
                        None => {
                            if state.subst_lhs.is_none() {
                                if let Some(ss) = &state.search_string {
                                    if !ss.is_empty() {
                                        state.subst_lhs = Some(ss.clone());
                                    }
                                }
                            }
                        }
                    }
                    let (rhs, ni) = get_subst_pattern(&chars, i, delimiter, true);
                    i = ni;
                    state.subst_rhs = rhs;
                    if state.subst_lhs.is_some()
                        && state
                            .subst_rhs
                            .as_deref()
                            .map(|r| r.contains('&'))
                            .unwrap_or(false)
                    {
                        postproc_subst_rhs(state);
                    }
                } else {
                    i += 2;
                }

                let lhs_len = state
                    .subst_lhs
                    .as_ref()
                    .map(|s| s.chars().count())
                    .unwrap_or(0);
                if lhs_len == 0 {
                    *ret_string = Some(hist_error(string, starting_index, i, NO_PREV_SUBST));
                    return -1;
                }
                let lhs: Vec<char> = state
                    .subst_lhs
                    .clone()
                    .unwrap_or_default()
                    .chars()
                    .collect();
                let rhs: Vec<char> = state
                    .subst_rhs
                    .clone()
                    .unwrap_or_default()
                    .chars()
                    .collect();
                let mut work: Vec<char> = temp.chars().collect();
                if lhs_len > work.len() {
                    *ret_string = Some(hist_error(string, starting_index, i, SUBST_FAILED));
                    return -1;
                }

                // Substitute RHS for LHS in temp. Three cases (histexpand.c
                // 759-769): first occurrence only; every occurrence (global);
                // the first occurrence of each word (by-words).
                let mut si = 0usize;
                let mut we = 0usize;
                let mut failed = true;
                while si + lhs_len <= work.len() {
                    if subst_bywords && si > we {
                        let text: String = work.iter().collect();
                        let mut skip = si;
                        while text.chars().nth(skip).is_some_and(fielddelim) {
                            skip += 1;
                        }
                        we = history_tokenize_word(&text, skip, ctx.chars.comment);
                    }
                    if work[si..si + lhs_len] == lhs[..] {
                        let mut next: Vec<char> = Vec::new();
                        next.extend_from_slice(&work[..si]);
                        next.extend_from_slice(&rhs);
                        next.extend_from_slice(&work[si + lhs_len..]);
                        work = next;
                        failed = false;
                        if substitute_globally {
                            // histexpand.c:804: si += subst_rhs_len - 1 (an
                            // empty rhs walks back one, then the loop's si++
                            // re-examines the same position).
                            if rhs.is_empty() {
                                si = si.saturating_sub(1);
                            } else {
                                si += rhs.len() - 1;
                            }
                            continue;
                        } else if subst_bywords {
                            si = we;
                            continue;
                        } else {
                            break;
                        }
                    }
                    si += 1;
                }
                temp = work.iter().collect();
                if failed {
                    *ret_string = Some(hist_error(string, starting_index, i, SUBST_FAILED));
                    return -1;
                }
                continue;
            }
            _ => {
                *ret_string = Some(hist_error(string, i + 1, i + 2, BAD_MODIFIER));
                return -1;
            }
        }
        i += 2;
    }
    // histexpand.c:839 does "--i" because its caller re-increments i after
    // taking *end_index_ptr; this engine's caller does not re-increment, so
    // i already points at the first unconsumed character.

    let temp = match want_quotes {
        Some('q') => sh_single_quote(&temp),
        Some('x') => quote_breaks(&temp),
        _ => temp,
    };

    *end_index_ptr = i;
    *ret_string = Some(temp);
    if print_only {
        1
    } else {
        0
    }
}

mod word_and_driver;
use word_and_driver::{get_history_word_specifier, history_find_word};
pub use word_and_driver::{
    history_arg_extract, history_expand, history_tokenize, history_tokenize_word,
};
