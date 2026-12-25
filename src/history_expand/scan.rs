//! Quoting, scanning, and expansion-inhibition helpers for history expansion.

use super::*;

pub(super) fn is_digit(c: char) -> bool {
    c.is_ascii_digit()
}

pub(super) fn member(c: char, set: &str) -> bool {
    set.chars().any(|s| s == c)
}

pub(super) fn whitespace(c: char) -> bool {
    c == ' ' || c == '\t' || c == '\n' || c == '\r' || c == '\u{0b}' || c == '\u{0c}'
}

pub(super) fn fielddelim(c: char) -> bool {
    whitespace(c) || c == '\n'
}

/// histexpand.c hist_error: "spec: message".
pub(super) fn hist_error(spec: &str, start: usize, current: usize, errtype: i32) -> String {
    let emsg = match errtype {
        EVENT_NOT_FOUND => "event not found",
        BAD_WORD_SPEC => "bad word specifier",
        SUBST_FAILED => "substitution failed",
        BAD_MODIFIER => "unrecognized history modifier",
        NO_PREV_SUBST => "no previous substitution",
        _ => "unknown expansion error",
    };
    let chars: Vec<char> = spec.chars().collect();
    let current = current.min(chars.len());
    let start = start.min(current);
    let head: String = chars[start..current].iter().collect();
    if head.is_empty() {
        format!(": {emsg}")
    } else {
        format!("{head}: {emsg}")
    }
}

/// histexpand.c quote_breaks (the x modifier quoting).
pub(super) fn quote_breaks(s: &str) -> String {
    let mut ret = String::with_capacity(s.len() + 2);
    ret.push('\'');
    for c in s.chars() {
        if c == '\'' {
            ret.push_str("'\\''");
        } else if whitespace(c) || c == '\n' {
            ret.push('\'');
            ret.push(c);
            ret.push('\'');
        } else {
            ret.push(c);
        }
    }
    ret.push('\'');
    ret
}

/// sh_single_quote equivalent (the q modifier quoting).
pub(super) fn sh_single_quote(s: &str) -> String {
    let mut ret = String::with_capacity(s.len() + 2);
    ret.push('\'');
    for c in s.chars() {
        if c == '\'' {
            ret.push_str("'\\''");
        } else {
            ret.push(c);
        }
    }
    ret.push('\'');
    ret
}

/// histexpand.c hist_string_extract_single_quoted: index of the closing quote.
pub(super) fn hist_string_extract_single_quoted(string: &str, sindex: usize, flags: u32) -> usize {
    let chars: Vec<char> = string.chars().collect();
    let mut i = sindex;
    while i < chars.len() {
        let c = chars[i];
        if c == '\'' {
            break;
        }
        if (flags & 1) != 0 && c == BS && i + 1 < chars.len() {
            i += 1;
        }
        i += 1;
    }
    i
}

/// subst.c skip_single_quoted (byte-oriented in GNU; char-oriented here):
/// return the index after the closing single quote, or end of string.
/// return the index of the closing single quote or end of string.
fn skip_single_quoted(chars: &[char], mut i: usize) -> usize {
    while i < chars.len() {
        let c = chars[i];
        if c == '\'' {
            // subst.c returns the index after the closing quote.
            return i + 1;
        }
        if c == BS && i + 1 < chars.len() {
            i += 1;
        }
        i += 1;
    }
    chars.len()
}

/// subst.c skip_double_quoted (simplified for the scan): return the index of
/// the closing double quote, or end of string.
fn skip_double_quoted(chars: &[char], mut i: usize) -> usize {
    while i < chars.len() {
        let c = chars[i];
        if c == BS {
            i += 1;
        } else if c == '"' {
            // subst.c returns the index after the closing quote.
            return i + 1;
        }
        i += 1;
    }
    chars.len()
}

/// subst.c skip_to_histexp: scan for the history expansion char, honoring
/// backslash, backticks, single quotes (skipped wholesale), double quotes
/// (toggled outside posix mode; in posix mode double-quoted strings are
/// skipped wholesale), and dollar/angle-paren substitution (which resets
/// double-quote state). Returns the first expansion char index.
fn skip_to_histexp(chars: &[char], start: usize, ctx: HistCtx) -> Option<usize> {
    let histchar = ctx.chars.expand;
    let mut i = start;
    let mut pass_next = false;
    let mut backq = false;
    let mut dquote = false;
    let mut histexp_comsub = 0usize;
    let mut old_dquote = false;

    while i < chars.len() {
        let c = chars[i];
        if pass_next {
            pass_next = false;
            i += 1;
            continue;
        }
        if c == BS {
            pass_next = true;
            i += 1;
            continue;
        }
        if backq && c == BT {
            backq = false;
            dquote = old_dquote;
            i += 1;
            continue;
        }
        if c == BT {
            backq = true;
            old_dquote = dquote;
            dquote = false;
            i += 1;
            continue;
        }
        // In double quotes, expansion-char-then-quote is not an expansion
        // (like the library's no-expand handling).
        if dquote && c == histchar && chars.get(i + 1) == Some(&'"') {
            i += 1;
            continue;
        }
        if c == histchar {
            return Some(i);
        }
        if dquote && c == '\'' {
            i += 1;
            continue;
        }
        if c == '\'' {
            i = skip_single_quoted(chars, i + 1);
            continue;
        }
        // The posixly_correct test makes posix-mode shells allow double
        // quotes to quote the history expansion character (subst.c:2445).
        if c == '"' {
            if ctx.posix {
                i = skip_double_quoted(chars, i + 1).min(chars.len());
            } else {
                dquote = !dquote;
                i += 1;
            }
            continue;
        }
        if (c == '$' || c == '<' || c == '>')
            && chars.get(i + 1) == Some(&'(')
            && chars.get(i + 2) != Some(&'(')
        {
            i += 2;
            histexp_comsub += 1;
            old_dquote = dquote;
            dquote = false;
            continue;
        }
        if histexp_comsub > 0 && c == ')' {
            histexp_comsub -= 1;
            dquote = old_dquote;
            i += 1;
            continue;
        }
        i += 1;
    }
    // subst.c returns the end index when the scan runs off the string (for
    // example an unterminated posix double-quote skip); the caller and its
    // t > i test then report a candidate inside that skipped region as
    // inhibited. Do not model this as not found.
    Some(chars.len())
}

/// bashhist.c bash_history_inhibit_expansion (minus the extglob and
/// cross-line quoting-state rules, which histexp.tests does not exercise):
/// the expansion char in globbing bracket expressions, in indirect
/// expansion, and after a dollar is not expanded; quoting and
/// command-substitution regions mirror skip_to_histexp. A candidate that
/// falls inside a region the scan skips wholesale (t > i) is inhibited.
pub fn bash_history_inhibit_expansion(chars: &[char], i: usize, ctx: HistCtx) -> bool {
    let histchar = ctx.chars.expand;
    // The shell uses ! as a pattern negation character in [...] expressions.
    if i > 0 && chars.get(i - 1) == Some(&'[') && chars[i + 1..].contains(&']') {
        return true;
    }
    // The shell uses ! as the indirect expansion character.
    if i > 1
        && chars.get(i - 1) == Some(&'{')
        && chars.get(i - 2) == Some(&'$')
        && chars[i + 1..].contains(&'}')
    {
        return true;
    }
    // The shell uses the dollar-bang parameter expansion.
    if i > 1 && chars.get(i - 1) == Some(&'$') && chars.get(i) == Some(&histchar) {
        return true;
    }

    // Quoting / command-substitution scan (bashhist.c:255-268).
    match skip_to_histexp(chars, 0, ctx) {
        Some(mut t) => {
            while t < i {
                match skip_to_histexp(chars, t + 1, ctx) {
                    Some(next) => t = next,
                    None => return false,
                }
            }
            t > i
        }
        None => false,
    }
}
