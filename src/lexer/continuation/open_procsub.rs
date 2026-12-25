//! Open process-substitution continuation scanners and quote-balance oracle.

use super::{quotes_residuals_advance, QuotesResidualState};

/// rubash#463: True when the word token's scanned span `raw` ends inside an
/// unclosed word-attached process substitution. GNU read_token_word's
/// shellexp arm (parse.y:5494-5524) folds the `(...)` body of a `<(`/`>(`
/// that directly follows word text into the SAME token, and the
/// parse_matched_pair LEX_GTLT discipline (parse.y:4147-4153) reads
/// newlines as ordinary body characters — so a body spanning physical lines
/// keeps read_secondary_line pulling input until the matching `)` arrives.
/// Only the span-final state matters: an earlier `<(`/`>(` that already
/// closed cannot hold the word open, and a body-closing `)` followed by more
/// word text re-arms nothing.
///
/// Quote/escape/backtick aware with nested-paren depth (`$( ... )` bodies
/// contribute their own balanced parens, mirroring skip_cmd_subst's depth
/// discipline). This is the JOIN GATE's oracle — the full re-lex of the
/// joined logical line re-runs the real word scanner (skip_word_inner's
/// `<(`/`>(` arm), so the gate only needs to answer "did the word scan hit
/// end-of-line inside the body".
pub(crate) fn word_ends_in_open_process_substitution(raw: &str) -> bool {
    let chars: Vec<char> = raw.chars().collect();
    let len = chars.len();
    let mut index = 0usize;
    let mut single = false;
    let mut double = false;
    while index < len {
        let ch = chars[index];
        if single {
            if ch == '\'' {
                single = false;
            }
            index += 1;
            continue;
        }
        if double {
            if ch == '\\' {
                index += 2;
                continue;
            }
            if ch == '"' {
                double = false;
            }
            index += 1;
            continue;
        }
        match ch {
            '\\' => index += 2,
            '\'' => {
                single = true;
                index += 1;
            }
            '"' => {
                double = true;
                index += 1;
            }
            '`' => {
                // Backtick unit: the body scan never sees its interior.
                index += 1;
                while index < len && chars[index] != '`' {
                    if chars[index] == '\\' {
                        index += 1;
                    }
                    index += 1;
                }
                index += 1;
            }
            '<' | '>'
                if chars.get(index + 1) == Some(&'(')
                    && index > 0
                    && !" \t\r\n|&;<>()".contains(chars[index - 1]) =>
            {
                // Word-attached introducer (GNU syntax.h:84 shellexp): scan
                // the `(...)` body with the same quote/escape discipline.
                let mut depth = 1usize;
                let mut scan = index + 2;
                let mut body_single = false;
                let mut body_double = false;
                while scan < len && depth > 0 {
                    let body_ch = chars[scan];
                    if body_single {
                        if body_ch == '\'' {
                            body_single = false;
                        }
                    } else if body_double {
                        if body_ch == '\\' {
                            scan += 1;
                        } else if body_ch == '"' {
                            body_double = false;
                        }
                    } else {
                        match body_ch {
                            '\\' => scan += 1,
                            '\'' => body_single = true,
                            '"' => body_double = true,
                            '(' => depth += 1,
                            ')' => depth -= 1,
                            _ => {}
                        }
                    }
                    scan += 1;
                }
                if depth > 0 {
                    return true;
                }
                index = scan;
                continue;
            }
            _ => index += 1,
        }
    }
    false
}

/// rubash#564: True when the accumulated line ends inside an unclosed
/// OPERATOR-position process substitution (`cat <(` NL ...). GNU read_token
/// (parse.y:3776-3796) declines to return an adjacent `<`/`>` + `(` as the
/// redirection operator and falls into read_token_word, whose shellexp arm
/// (parse.y:5494-5524) reads the `(...)` body via parse_comsub across
/// physical newlines — regardless of what token precedes the introducer.
/// This is the feeder JOIN GATE's text-level oracle for the space-separated
/// form (the mod.rs dparen gate's shape); the word-ATTACHED form is
/// `word_ends_in_open_process_substitution` (rubash#463). The introducer
/// conditions are complements: a word character precedes the `<` there, a
/// separator (or line start) here.
pub(crate) fn line_ends_in_open_operator_process_substitution(raw: &str) -> bool {
    let chars: Vec<char> = raw.chars().collect();
    let len = chars.len();
    let mut index = 0usize;
    let mut single = false;
    let mut double = false;
    while index < len {
        let ch = chars[index];
        if single {
            if ch == '\'' {
                single = false;
            }
            index += 1;
            continue;
        }
        if double {
            if ch == '\\' {
                index += 2;
                continue;
            }
            if ch == '"' {
                double = false;
            }
            index += 1;
            continue;
        }
        match ch {
            '\\' => index += 2,
            '\'' => {
                single = true;
                index += 1;
            }
            '"' => {
                double = true;
                index += 1;
            }
            '`' => {
                // Backtick unit: the body scan never sees its interior.
                index += 1;
                while index < len && chars[index] != '`' {
                    if chars[index] == '\\' {
                        index += 1;
                    }
                    index += 1;
                }
                index += 1;
            }
            '<' | '>'
                if chars.get(index + 1) == Some(&'(')
                    && (index == 0 || " \t\r\n|&;<>(){}".contains(chars[index - 1])) =>
            {
                // Operator-position introducer (GNU parse.y:3776-3796):
                // scan the `(...)` body with the same quote/escape
                // discipline as the word-attached oracle above.
                let mut depth = 1usize;
                let mut scan = index + 2;
                let mut body_single = false;
                let mut body_double = false;
                while scan < len && depth > 0 {
                    let body_ch = chars[scan];
                    if body_single {
                        if body_ch == '\'' {
                            body_single = false;
                        }
                    } else if body_double {
                        if body_ch == '\\' {
                            scan += 1;
                        } else if body_ch == '"' {
                            body_double = false;
                        }
                    } else {
                        match body_ch {
                            '\\' => scan += 1,
                            '\'' => body_single = true,
                            '"' => body_double = true,
                            '(' => depth += 1,
                            ')' => depth -= 1,
                            _ => {}
                        }
                    }
                    scan += 1;
                }
                if depth > 0 {
                    return true;
                }
                index = scan;
                continue;
            }
            _ => index += 1,
        }
    }
    false
}

pub(in super::super) fn has_unclosed_quotes(input: &str) -> bool {
    // TODO(parse.y): Bash reads parser input with full quoting state,
    // continuations, command substitutions, arithmetic contexts, and here-doc
    // deferral. This tracks only enough single/double quote state to keep a
    // multi-line alias definition as one parser unit.
    //
    // Crucially, quote characters that live *inside* a parameter expansion
    // (`${...}`), command substitution (`$(...)` / backticks), or ANSI-C string
    // (`$'...'`) must NOT toggle the surrounding word's quote state. GNU Bash
    // scans these nested contexts with their own quote rules; a `'` inside
    // `${IFS+'}'z}` is balanced within the expansion and must not leak a
    // dangling single-quote into the rest of the line.
    //
    // rubash#292 plan-B shape (perf8): this is the full-buffer oracle; the
    // join gate (GroupScanFeeder::advance_quotes_scan) drives
    // quotes_residuals_advance incrementally over the same bytes.
    let chars = input.chars().collect::<Vec<_>>();
    let mut state = QuotesResidualState::default();
    let _ = quotes_residuals_advance(&chars, 0, &mut state);
    state.is_open()
}
