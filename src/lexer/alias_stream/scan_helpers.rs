use super::{
    skip_ansi_quote, skip_backtick, skip_double_quote, skip_funsub_body, skip_single_quote,
};

/// Skip `$( ... )` to just past its matching `)`, or to end of input when
/// unbalanced. Delegates to the corrected paren scanner
/// (`skip_parenthesized_unit_corrected`, skip.rs): the previous local
/// depth-only scan treated quote characters inside `#` comments and
/// heredoc bodies as real quotes, so an apostrophe in a comment
/// (`# don't`) opened a phantom single-quote that swallowed the rest of
/// the input — and every alias after the substitution with it
/// (rubash#3813: alias `E='}; }'` never expanded, leaving the
/// alias-introduced `{` unclosed). The corrected scanner skips comments
/// at token boundaries and heredoc bodies as opaque (parse.y:3631
/// shell_getc; parse.y:4451 parse_comsub), and resolves case-pattern
/// `)` like the body parser instead of closing at the first paren.
/// Unbalanced input still swallows to EOF, exactly as before.
pub(super) fn skip_dollar_paren(buf: &[char], pos: usize) -> usize {
    crate::lexer::skip_parenthesized_unit_corrected(buf, pos + 1).unwrap_or(buf.len())
}

pub(super) fn skip_dollar_brace(buf: &[char], mut pos: usize) -> usize {
    pos += 2;
    // Bash 5.3 funsub (parser.h:85 FUNSUB_CHAR, parse.y:5506): `${ ` /
    // `${|` opens a command list, not a parameter form — its body is
    // scanned by the funsub extent scanner (the same one
    // `expand_comsub_alias_bodies` uses), whose `#`-comment and heredoc
    // arms keep quotes inside them opaque. Without this branch the naive
    // depth count below treats a `'` in a comment or heredoc body as a
    // real quote and swallows the rest of the input, hiding every later
    // alias from the main scan (rubash#3823 f1/h2/h3: the closing alias
    // `E` never expanded).
    if buf
        .get(pos)
        .is_some_and(|c| matches!(c, ' ' | '\t' | '\n' | '|'))
    {
        return skip_funsub_body(buf, pos - 1).unwrap_or(buf.len());
    }
    let mut depth = 1usize;
    while pos < buf.len() && depth > 0 {
        match buf[pos] {
            '\\' => pos = (pos + 2).min(buf.len()),
            '\'' => pos = skip_single_quote(buf, pos),
            '$' if buf.get(pos + 1) == Some(&'$') => {
                pos += 2;
            }
            '$' if buf.get(pos + 1) == Some(&'\'') => {
                pos = skip_ansi_quote(buf, pos + 2);
            }
            '"' => pos = skip_double_quote(buf, pos),
            // A nested `$(...)` inside `${...}` is a command list of its
            // own: its `#` comments and heredoc bodies are opaque, so a
            // quote character inside them must not leak into this brace
            // scan (rubash#3813: `${x:-$(echo hi # don't\n)}` swallowed
            // the rest of the input the same way). Delegate to the
            // corrected paren scanner. `#` itself stays an operator
            // here — no comment arm: `${x:-a # b}` must keep passing.
            '$' if buf.get(pos + 1) == Some(&'(') => {
                pos = skip_dollar_paren(buf, pos);
            }
            '{' => {
                depth += 1;
                pos += 1;
            }
            '}' => {
                depth -= 1;
                pos += 1;
            }
            _ => pos += 1,
        }
    }
    pos
}

/// Match `(( ... ))` from `pos` (which points at the first `(`). Returns
/// the index just past the closing `))`, or None for a nested subshell.
pub(super) fn match_dparen(buf: &[char], mut pos: usize) -> Option<usize> {
    pos += 2;
    let mut depth = 2usize;
    while pos < buf.len() {
        match buf[pos] {
            '\\' => pos = (pos + 2).min(buf.len()),
            '\'' => pos = skip_single_quote(buf, pos),
            '$' if buf.get(pos + 1) == Some(&'$') => pos += 2,
            '$' if buf.get(pos + 1) == Some(&'\'') => pos = skip_ansi_quote(buf, pos + 2),
            '"' => pos = skip_double_quote(buf, pos),
            '`' => pos = skip_backtick(buf, pos),
            '$' if buf.get(pos + 1) == Some(&'$') => {
                pos += 2;
            }
            '$' if buf.get(pos + 1) == Some(&'\'') => {
                pos = skip_ansi_quote(buf, pos + 2);
            }
            '(' => {
                depth += 1;
                pos += 1;
            }
            ')' => {
                depth -= 1;
                pos += 1;
                if depth == 0 {
                    return Some(pos);
                }
            }
            _ => pos += 1,
        }
    }
    None
}

/// Length of a redirection operator at `pos` (`buf[pos]` is `<` or `>`).
pub(super) fn redir_op_len(buf: &[char], pos: usize) -> usize {
    let c = buf[pos];
    let next = buf.get(pos + 1).copied();
    let third = buf.get(pos + 2).copied();
    match (c, next, third) {
        ('<', Some('<'), Some('<')) => 3, // <<<
        ('<', Some('<'), Some('-')) => 3, // <<-
        ('<', Some('<'), _) => 2,         // <<
        ('>', Some('>'), _) => 2,         // >>
        ('<', Some('&'), _) => 2,         // <&
        ('>', Some('&'), _) => 2,         // >&
        ('<', Some('>'), _) => 2,         // <>
        ('>', Some('|'), _) => 2,         // >|
        _ => 1,
    }
}

/// Strip quote syntax from a heredoc delimiter word for the body-line
/// comparison (parse.y: the delimiter is remembered dequoted; a quoted
/// delimiter only suppresses body expansion, not matching).
///
/// rubash#738: this used to drop every `\` along with the quote characters,
/// so `<<E\'OF` compared against `EOF` and the heredoc ran to EOF. The
/// shared helper performs GNU quote removal instead (an escaped character
/// stays literal).
pub(super) fn dequote_heredoc_delimiter(word: &str) -> String {
    super::super::dequote_heredoc_delimiter(word)
}

/// `{name}` redirection target prefix (exec {fd}>file).
pub(super) fn is_var_redir_name(word: &str) -> bool {
    word.len() > 2
        && word.starts_with('{')
        && word.ends_with('}')
        && word[1..word.len() - 1]
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// GNU general.c assignment(): NAME=, NAME+=, NAME[subscript]= — the
/// value may be empty and the subscript may contain anything balanced.
pub(super) fn is_assignment_syntax(word: &str) -> bool {
    let chars: Vec<char> = word.chars().collect();
    let mut i = 0usize;
    if i >= chars.len() || !(chars[i].is_ascii_alphabetic() || chars[i] == '_') {
        return false;
    }
    while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
        i += 1;
    }
    if i < chars.len() && chars[i] == '[' {
        // Skip a bracketed subscript (may itself contain quotes/brackets).
        let mut depth = 0usize;
        while i < chars.len() {
            match chars[i] {
                '[' => depth += 1,
                ']' => {
                    depth -= 1;
                    if depth == 0 {
                        i += 1;
                        break;
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }
    if i < chars.len() && chars[i] == '+' {
        i += 1;
    }
    i < chars.len() && chars[i] == '='
}

// ---------------------------------------------------------------------
// Streaming alias expansion (rubash#1961).
//
// The batch entry points above expand a whole command group at once.
// The source gather used to re-run that batch expansion AND a full
// re-lex over the whole accumulated group at EVERY candidate line of
// the alias-live arm — the O(group^2) disease #1940 fixed for the
// certified arm. The scanners below drive the same two phases
// (comsub-body pre-pass, then the parse.y main scan) incrementally:
// input is fed line by line, each phase advances as far as the
// available text decides, and output is released only up to a commit
// watermark — text the scan has provably finished with, which later
// input can never rewrite (splices only ever target the word currently
// being scanned, and comsub bodies are rewritten only inside their own
// extent).
//
// A phase PARKS when the next decision needs input that has not been
// fed yet (an unterminated word/quote/substitution, an operator whose
// pairing character is still missing, a heredoc body line that has not
// arrived complete): it stops with its position rewound to the unit
// start, so a later feed resumes the unit from scratch under the same
// state. Parking is always safe — the caller falls back to the batch
// verdict for that candidate. Two shapes cannot be rewound and POISON
// the scanner instead (the caller then uses the batch verdict for the
// rest of the group, exactly the pre-#1961 behavior):
//   - a comsub body whose expansion reached for input beyond what was
//     fed (an internal extent computation missed during
//     splice_substitution_body: the closer moved past the fed text);
//   - a compound-assignment word whose glued continuation word is
//     unterminated after element words already spliced.
// While a scanner is not parked, the committed output is EXACTLY the
// batch expansion of the input fed so far (the differential tests at
// the bottom of this file pin that identity line by line); while it is
// parked, the committed output is a prefix of it.

thread_local! {
    /// Set by the tracked extent wrappers when an extent computation
    /// inside splice_substitution_body missed (returned None and was
    /// treated as "to end of buffer").
    pub(super) static COMSUB_EXTENT_MISS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub(super) fn extent_paren_tracked(chars: &[char], open: usize) -> Option<usize> {
    let resolved = crate::lexer::skip_parenthesized_unit_corrected(chars, open);
    if resolved.is_none() {
        COMSUB_EXTENT_MISS.with(|flag| flag.set(true));
    }
    resolved
}

pub(super) fn extent_funsub_tracked(chars: &[char], open: usize) -> Option<usize> {
    let resolved = skip_funsub_body(chars, open);
    if resolved.is_none() {
        COMSUB_EXTENT_MISS.with(|flag| flag.set(true));
    }
    resolved
}

/// End (index just past the closer) of the single-quoted span starting
/// at `pos`, or None when the available text ends inside it.
pub(super) fn single_quote_end(buf: &[char], pos: usize) -> Option<usize> {
    let mut index = pos + 1;
    while index < buf.len() {
        if buf[index] == '\'' {
            return Some(index + 1);
        }
        index += 1;
    }
    None
}

/// End of the backtick span starting at `pos`, or None when the
/// available text ends inside it (mirrors skip_backtick's escapes).
pub(super) fn backtick_end(buf: &[char], pos: usize) -> Option<usize> {
    let mut index = pos + 1;
    while index < buf.len() {
        match buf[index] {
            '\\' => index += 2,
            '`' => return Some(index + 1),
            _ => index += 1,
        }
    }
    None
}

/// Retry deadline for a span-rescan park: the buffer length at which
/// the parked unit may be re-scanned. The interval is proportional
/// to the UNIT's span (buffer end minus park position), not to the
/// whole buffer: a buffer-proportional interval pushes the retry
/// past end-of-input on any large group (a unit that closed a line
/// later would stay "parked" for the rest of the file, and every
/// later candidate would pay the caller's speculative path). With a
/// span-proportional interval the total re-scan work stays within a
/// small multiple of the span, and a unit that closes is retried
/// within a few chars of fed text. There is deliberately no absolute
/// floor on the interval: a floor of N chars strands every unit whose
/// span is under ~16*N for the whole of any shorter input (rubash#2653
/// — a 22-char span under a 2048-char floor was never retried across a
/// ~110-byte script). The span/16 growth alone keeps the re-scan count
/// geometric, so the total re-scan work stays linear in the span fed.
/// Parking longer is safe for the commit contract (nothing is
/// released meanwhile), but a park the throttle re-arms without a
/// re-scan is STALE — it testifies nothing about the text fed since —
/// and the phases report that through `park_stale` so no caller
/// mistakes it for a current "unterminated" verdict.
pub(super) fn retry_deadline(buffer_len: usize, park_pos: usize) -> usize {
    let span = buffer_len.saturating_sub(park_pos);
    buffer_len + (span / 16).max(1)
}
