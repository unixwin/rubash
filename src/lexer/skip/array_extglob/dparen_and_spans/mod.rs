mod dparen;

mod extglob_and_arraysub;
pub(super) use dparen::paren_group_close;
pub(crate) use dparen::{
    dollar_double_paren_is_arithmetic, dollar_word_group_len, dparen_arith_group_never_closes,
    dparen_arith_group_open_at_end, dparen_subshell_reparse_compound_eof,
};

pub(crate) use extglob_and_arraysub::{
    arraysub_span_len, arraysub_span_len_str, extglob_pattern_group_len, skip_extglob_group_chars,
};
pub(super) use extglob_and_arraysub::{is_command_position_boundary, shopt_line_sets_extglob};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum OpenerKind {
    /// `$(`
    Comsub,
    /// `name=(`
    Compassign,
    /// A pattern operator's `(` under the live extglob gate, inside a
    /// compound-assignment list: the balanced group is element word
    /// text (parse.y:5466 read_token_word / parse_matched_pair).
    ExtglobGroup,
    /// A `${` body modeled inside a compound-assignment list: parens
    /// in the body are word text (parse_matched_pair).
    Brace,
    /// Paren depth inside a `Brace` body.
    BraceParen,
    /// any other `(`
    Plain,
}

/// Is the `(` at `idx` the first paren of an arithmetic-`for' opener?
/// GNU's arith_for_command (parse.y:945) reads FOR `((` as the header's
/// opening: the reserved word `for` at command position plus the glued
/// `((` pair is one grammar opener — not a subshell and not the #516
/// word-paren (which needs a command NAME before the paren). An
/// argument-position `for` (`echo for ((`) does not qualify: the word
/// itself must open in command position.
pub(super) fn arith_for_pair_at(chars: &[char], idx: usize) -> bool {
    if chars.get(idx) != Some(&'(') || chars.get(idx + 1) != Some(&'(') {
        return false;
    }
    let mut end = idx;
    while end > 0 && matches!(chars[end - 1], ' ' | '\t' | '\r') {
        end -= 1;
    }
    let mut start = end;
    while start > 0 && (chars[start - 1].is_alphanumeric() || chars[start - 1] == '_') {
        start -= 1;
    }
    chars[start..end] == ['f', 'o', 'r'] && opens_in_command_position(chars, start)
}

/// Does the `(` at `idx` open in command position? Scanning backwards over
/// horizontal whitespace, a boundary character (start of input, newline,
/// `;`, `&`, `|`, or an enclosing `(`) means a command may start here;
/// anything else (a word character, `)`, `=`, a redirection operator, a
/// closing quote) means the `(` follows body text — an invalid position.
pub(super) fn opens_in_command_position(chars: &[char], idx: usize) -> bool {
    let mut i = idx;
    while i > 0 {
        i -= 1;
        match chars[i] {
            ' ' | '\t' | '\r' => continue,
            '\n' | ';' | '&' | '|' | '(' => return true,
            _ => return false,
        }
    }
    true
}

/// Is the plain frame at stack position `pos` arithmetic-internal —
/// nested directly inside a `$((` digraph frame, i.e. its nearest
/// non-plain enclosing frame is the digraph? Such parens are grouping
/// counts in GNU's arithmetic matched-pair scan (parse_comsub hands
/// `$((` to parse_matched_pair, parse.y:4463-4470), never yyparse
/// tokens, so the invalid-position classification must not claim
/// them: the `(` in `$((a (b` is arithmetic text, and GNU reports
/// the arithmetic EOF there, not a token error.
pub(super) fn arith_internal_frame(
    stack: &[(usize, usize, OpenerKind)],
    pos: usize,
    chars: &[char],
) -> bool {
    stack[..pos]
        .iter()
        .rev()
        .find(|&&(_, _, kind)| kind != OpenerKind::Plain)
        .is_some_and(|&(idx, _, kind)| {
            kind == OpenerKind::Comsub && chars.get(idx + 1) == Some(&'(')
        })
}

/// The operator token starting at `chars[i]`, maximal-munch per GNU
/// read_token (parse.y:3630-3800), or None when the character starts no
/// operator. Spelling table byte-verified against GNU bash 5.3.20
/// (rubash#3405): `;;`/`;&`/`;;&`, `||`/`|&`, `&&`/`&>>`/`&>`,
/// `>>`/`>&`/`>|`, `<<<`/`<<-`/`<<`/`<>`/`<&`. Note `>>|` names `>>`
/// (the `|` is a separate token) and `>>>` names `>>`.
pub(super) fn operator_token_at(chars: &[char], i: usize) -> Option<String> {
    let c = *chars.get(i)?;
    let n = |j: usize| chars.get(j).copied();
    let text: &str = match c {
        ';' => match (n(i + 1), n(i + 2)) {
            (Some(';'), Some('&')) => ";;&",
            (Some(';'), _) => ";;",
            (Some('&'), _) => ";&",
            _ => ";",
        },
        '|' => match n(i + 1) {
            Some('|') => "||",
            Some('&') => "|&",
            _ => "|",
        },
        '&' => match (n(i + 1), n(i + 2)) {
            (Some('&'), _) => "&&",
            (Some('>'), Some('>')) => "&>>",
            (Some('>'), _) => "&>",
            _ => "&",
        },
        '>' => match n(i + 1) {
            Some('>') => ">>",
            Some('&') => ">&",
            Some('|') => ">|",
            _ => ">",
        },
        '<' => match (n(i + 1), n(i + 2)) {
            (Some('<'), Some('<')) => "<<<",
            (Some('<'), Some('-')) => "<<-",
            (Some('<'), _) => "<<",
            (Some('>'), _) => "<>",
            (Some('&'), _) => "<&",
            _ => "<",
        },
        _ => return None,
    };
    Some(text.to_string())
}

/// The token a yacc error names for a `(` in invalid position: the grammar
/// shifts the paren (function-definition candidate) and fails on the NEXT
/// token — EOF/newline is reported as `newline' (GNU probe p14: `eval
/// 'echo ('` names `newline' though the string has none), another `(` as
/// `(', otherwise the following word's text (p21: `echo (hi' names `hi').
pub(super) fn token_after_paren(chars: &[char], open_idx: usize) -> String {
    let mut i = open_idx + 1;
    while i < chars.len() && matches!(chars[i], ' ' | '\t' | '\r') {
        i += 1;
    }
    if i >= chars.len() || matches!(chars[i], '\n') {
        return "newline".to_string();
    }
    if chars[i] == '(' {
        return "(".to_string();
    }
    if chars[i] == '#' {
        // A `#' here is word-initial (parse.y:3937-3940): it comments out the
        // rest of the line, so the next token the grammar sees is the
        // newline / end of string.
        return "newline".to_string();
    }
    // GNU read_token's operator lexing (parse.y:3630-3800): the token after
    // an invalid `(` can itself be an operator — `>`, `;`, `|`, `&&` and
    // their compounds name themselves (rubash#3405: `x=$(echo (>` names
    // `>`, `x=$(echo (&&` names `&&`). The word scan below stops at the
    // first operator character and would return an empty token, so
    // operators take their own maximal-munch arm before it; a digit-led
    // word (`2>`) still falls through to the word scan, which names the
    // digits alone.
    if let Some(op) = operator_token_at(chars, i) {
        return op;
    }
    let start = i;
    while i < chars.len()
        && !matches!(
            chars[i],
            ' ' | '\t' | '\r' | '\n' | '(' | ')' | ';' | '&' | '|' | '<' | '>' | '`'
        )
    {
        i += 1;
    }
    chars[start..i].iter().collect()
}

/// The yacc token a TOP-LEVEL invalid-position `(` names. The grammar
/// shifts a `(` after EXACTLY ONE ordinary word as a function-definition
/// candidate and fails on the NEXT token (`echo (` -> `newline`,
/// `echo (hi` -> `hi`); two or more words, a redirection or an assignment
/// prefix have no `(` production at all, so the error names the `(` itself
/// (`echo x (y`, `x=1 (a`, the #516 F181 pattern word — GNU probes p14 /
/// p16 / p21 and the q-series).
pub(super) fn main_level_paren_token_name(chars: &[char], idx: usize) -> String {
    let mut words = 0usize;
    let mut saw_redirect = false;
    let mut saw_equals = false;
    let mut in_word = false;
    let mut i = idx;
    while i > 0 {
        i -= 1;
        match chars[i] {
            '\n' | ';' | '&' | '|' | '(' => break,
            '<' | '>' => {
                saw_redirect = true;
                in_word = false;
            }
            ' ' | '\t' | '\r' => in_word = false,
            '=' => {
                saw_equals = true;
                in_word = false;
            }
            _ => {
                if !in_word {
                    words += 1;
                }
                in_word = true;
            }
        }
    }
    if words == 1 && !saw_redirect && !saw_equals {
        token_after_paren(chars, idx)
    } else {
        "(".to_string()
    }
}
