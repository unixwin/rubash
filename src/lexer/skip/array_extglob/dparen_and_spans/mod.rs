use super::*;

mod dparen;

pub(super) use dparen::paren_group_close;
pub(crate) use dparen::{
    dollar_double_paren_is_arithmetic, dollar_word_group_len, dparen_arith_group_never_closes,
    dparen_arith_group_open_at_end, dparen_subshell_reparse_compound_eof,
};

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

/// Skip a `parse_matched_pair` expansion unit (`\`...``, `$(...)`, `$((...))`,
/// `${...}`, `$[...]`) at `index` inside an extglob group body.
/// Returns `None` if `chars[index]` does not open such a unit, `Some(Some(end))`
/// when the unit closes at `end`, or `Some(None)` if the unit is unclosed.
pub(super) fn skip_extglob_unit(chars: &[char], index: usize) -> Option<Option<usize>> {
    match chars[index] {
        '`' => Some(skip_backtick_corrected(chars, index)),
        '$' => match chars.get(index + 1) {
            Some('(') => {
                if chars.get(index + 2) == Some(&'(')
                    && super::dollar_double_paren_is_arithmetic(
                        &chars[index + 1..].iter().collect::<String>(),
                    )
                {
                    Some(skip_arith_substitution_corrected(chars, index + 3))
                } else {
                    Some(skip_parenthesized_unit_corrected(chars, index + 1))
                }
            }
            Some('{') => {
                let (end, _, closed) = skip_braced_unit_scan(chars, index + 1);
                Some(closed.then_some(end))
            }
            Some('[') => Some(dollar_word_group_len(chars, index + 1, '[', ']')),
            _ => None,
        },
        _ => None,
    }
}

/// Quote/backslash-aware balanced-paren scan for an extglob pattern group
/// body (GNU parse_matched_pair, parse.y:3877: quotes nest, backslash
/// escapes, nested `(`/`)` count, and `` `...` `` / `$(...)` / `${...}` /
/// `$[...]` are scanned as their own matched-pair units). `open` is the index
/// of the `(`; returns the index past its matching `)` or `None` when EOF is
/// reached first.
pub(crate) fn skip_extglob_group_chars(chars: &[char], open: usize) -> Option<usize> {
    let mut depth = 1usize;
    let mut index = open + 1;
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    while index < chars.len() {
        let c = chars[index];
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        if single {
            if c == '\'' {
                single = false;
            }
            index += 1;
            continue;
        }
        if double {
            if c == '\\' {
                escaped = true;
            } else if c == '"' {
                double = false;
            } else if let Some(unit) = skip_extglob_unit(chars, index) {
                index = unit?;
                continue;
            }
            index += 1;
            continue;
        }
        if let Some(unit) = skip_extglob_unit(chars, index) {
            index = unit?;
            continue;
        }
        match c {
            '\\' => escaped = true,
            '\'' => single = true,
            '"' => double = true,
            '(' => depth += 1,
            ')' => {
                depth -= 1;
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

/// Runtime `extended_glob` mirror for the text-level subscript pre-scan:
/// given one physical line's chars, return the updated extglob state. GNU
/// reads a script incrementally and executes each command before parsing
/// the next (so a `shopt -s extglob` line has already run when later lines
/// are parsed); only bare top-level `shopt` commands on this line are
/// recognized — `;`-separated segments each get a chance, quoted or
/// indirected flips stay out of scope and keep the previous state.
pub(super) fn shopt_line_sets_extglob(line: &[char], current: bool) -> bool {
    let text: String = line.iter().collect();
    let mut result = current;
    for segment in text.split(';') {
        let mut tokens = segment.split_whitespace();
        if tokens.next() != Some("shopt") {
            continue;
        }
        let mut set: Option<bool> = None;
        for tok in tokens {
            if tok.starts_with('-') && tok != "--" && tok.len() > 1 {
                for flag in tok.chars().skip(1) {
                    match flag {
                        's' => set = Some(true),
                        'u' => set = Some(false),
                        _ => {}
                    }
                }
                continue;
            }
            if tok == "extglob" {
                if let Some(value) = set {
                    result = value;
                }
                // A later `-s`/`-u` + `extglob` on the same line wins.
                set = None;
            }
        }
    }
    result
}

pub(super) fn is_command_position_boundary(word: &str) -> bool {
    matches!(
        word,
        "if" | "then"
            | "elif"
            | "else"
            | "fi"
            | "while"
            | "until"
            | "do"
            | "done"
            | "esac"
            | "!"
            | "time"
            | "coproc"
            | "{"
            | "}"
    )
}

/// Length (in chars, ending just past the closer) of an extglob pattern
/// group whose `(` sits at `open`, consumed the way GNU read_token_word's
/// extglob arm does (parse.y:5466-5475): parse_matched_pair over the
/// `(...)` span with its own quote/backslash state and nesting count.
/// Returns `None` when the group never closes. The PATTERN_CHAR admission
/// (`@ * + ? !`, syntax.h:90-92) and the extglob gate are judged by the
/// callers — this is only the balanced-span walker.
pub(crate) fn extglob_pattern_group_len(chars: &[char], open: usize) -> Option<usize> {
    let mut depth = 1usize;
    let mut index = open + 1;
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
        match ch {
            '\\' if !single => escaped = true,
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '(' if !single && !double => depth += 1,
            ')' if !single && !double => {
                depth -= 1;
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

/// Length (in bytes, ending just past the closer) of the `[...]` array
/// subscript span whose `[` sits at `text[0]` — the same scan as
/// `arraysub_span_len` (same GNU owner, parse.y:5635-5651), but over the
/// string itself so storage splitters never `collect()` the whole rest of
/// the input into a `Vec<char>` just to measure one span (rubash#618: that
/// collect made every assoc segment cost O(remaining input), i.e. the whole
/// parse O(n^2)). Returns a byte index, always a char boundary (it stops
/// just past the ASCII `]`).
pub(crate) fn arraysub_span_len_str(text: &str) -> Option<usize> {
    use crate::executor::markers::{ASSIGN_DATA_DQUOTE, ASSIGN_HOISTED_SQUOTE};
    let mut bytes = text.char_indices();
    // The caller guarantees `text[0] == '['`; depth starts covered.
    match bytes.next() {
        Some((_, '[')) => {}
        _ => return None,
    }
    let mut depth = 1usize;
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    // A `$'...'` key directly behind the `[` hides its `\'` and `]`.
    let span_end = crate::executor::assignment_helpers::storage_ansi_c_span_len("[", &text[1..])
        .map_or(0, |len| 1 + len);
    for (off, ch) in bytes {
        if off < span_end {
            continue;
        }
        if escaped {
            escaped = false;
            continue;
        }
        match ch {
            '\\' if !single => escaped = true,
            // The compound walk's quote carriers are the same operators.
            '\'' | ASSIGN_HOISTED_SQUOTE if !double => single = !single,
            '"' | ASSIGN_DATA_DQUOTE if !single => double = !double,
            '[' if !single && !double => depth += 1,
            ']' if !single && !double => {
                depth -= 1;
                if depth == 0 {
                    return Some(off + 1);
                }
            }
            _ => {}
        }
    }
    None
}

/// Length (in chars, ending just past the closer) of the `[...]` array
/// subscript span whose `[` sits at `chars[0]`, consumed the way GNU
/// read_token_word's element arm does under PST_COMPASSIGN
/// (parse.y:5635-5651): parse_matched_pair('[', ']', P_ARRAYSUB) with its
/// own quote/backslash state and nested `[` pairs, the span copied into
/// the word by strcpy (parse.y:5645-5647) — spaces inside are word DATA,
/// never element boundaries. Returns `None` when the `]` never comes (the
/// read-time EOF family owns that diagnostic; the splitters only walk
/// already-admitted bodies). The element-leading admission (token_index ==
/// 0 under PST_COMPASSIGN, parse.y:5637) is judged by the callers.
pub(crate) fn arraysub_span_len(chars: &[char]) -> Option<usize> {
    let mut depth = 1usize;
    let mut index = 1usize;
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
        match ch {
            '\\' if !single => escaped = true,
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '[' if !single && !double => depth += 1,
            ']' if !single && !double => {
                depth -= 1;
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
