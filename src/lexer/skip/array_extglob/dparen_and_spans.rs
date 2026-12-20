use super::*;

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
    for (off, ch) in bytes {
        if escaped {
            escaped = false;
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

/// rubash#390 q1: GNU read_token hands a `((` at a command position to
/// parse_dparen (parse.y:3726-3733) -> parse_arith_cmd (parse.y:4970), whose
/// parse_matched_pair(`(', `)', P_ARITH) scan counts parens across lines
/// with quote recursions (parse.y:4040-4051) and backslash escapes
/// (parse.y:3997-3998); EOF with the count still positive is the
/// `unexpected EOF while looking for matching `)'' report at the line the
/// group opened (parse.y:3908-3915, start_lineno) with exit 2 (the
/// `error yacc_EOF' production forces EX_BADUSAGE only when the status is
/// still 0 - parse.y:484-490).
///
/// Class A probe set (`((1+2', `((1+(2', `((x=(', `((x=()'): rc 2, `)' at
/// the `((` line. This walker answers one question for the diagnostic
/// router: given the 1-based `open_line` of an unclosed command `(`, does
/// that line start a `((` whose P_ARITH group NEVER closes before end of
/// input?
/// rubash#435: does `input` (the text read so far) end inside an OPEN
/// command-position `((` arithmetic group? GNU parse.y:3726-3733 read_token
/// hands a reserved-word-acceptable `((` to parse_dparen (parse.y:4895),
/// whose parse_matched_pair (P_ARITH) scan (parse.y:4963-4978) reads across
/// physical newlines — read_secondary_line keeps pulling lines until the
/// group closes. The batch tokenizer's logical-line completeness decision
/// therefore needs the same question the EOF diagnostic asks
/// (`dparen_arith_group_never_closes`, rubash#390 q1), asked about the
/// whole accumulated text instead of one line: a `((` whose group has not
/// closed as arithmetic yet means the construct is incomplete and the next
/// physical line belongs to it.
///
/// The scan mirrors parse_dparen's character rules: quote spans and
/// `$(` / `${` / `$[` units are opaque (parse.y:4138-4186
/// parse_dollar_word consumes them; their parens never count), a `#` in
/// command position comments to end of line (parse.y:3922), and a `((`
/// that closes WITHOUT the trailing `)` is the nested-subshell
/// reinterpretation (parse.y:4938-4948) — the reader then continues
/// normally, so only a group that never closes keeps the line open.
pub(crate) fn dparen_arith_group_open_at_end(input: &str) -> bool {
    let chars: Vec<char> = input.chars().collect();
    let len = chars.len();
    let mut index = 0usize;
    // GNU reserved_word_acceptable (parse.y:5899): start of input and the
    // positions after `;` `&` `|` `(` and newlines accept the `((` dispatch;
    // blanks keep the current answer.
    let mut command_position = true;
    while index < len {
        match chars[index] {
            '\\' => {
                index += 2;
                command_position = false;
                continue;
            }
            '\'' => {
                index += 1;
                while index < len && chars[index] != '\'' {
                    index += 1;
                }
                command_position = false;
            }
            '"' => {
                index += 1;
                while index < len {
                    if chars[index] == '\\' {
                        index += 2;
                        continue;
                    }
                    if chars[index] == '"' {
                        break;
                    }
                    index += 1;
                }
                command_position = false;
            }
            '`' => {
                index += 1;
                while index < len {
                    if chars[index] == '\\' {
                        index += 2;
                        continue;
                    }
                    if chars[index] == '`' {
                        break;
                    }
                    index += 1;
                }
                command_position = false;
            }
            '$' if matches!(chars.get(index + 1), Some('(' | '{' | '[')) => {
                let (open, close) = match chars[index + 1] {
                    '(' => ('(', ')'),
                    '{' => ('{', '}'),
                    _ => ('[', ']'),
                };
                // parse_dollar_word consumes the unit; its interior never
                // shifts command position. An unterminated unit (a `$((`
                // whose parens are still open — `(( c=$((a+1),` mid-body) is
                // itself an incomplete construct: keep reading until the
                // dedicated substitution gates can settle it.
                match dollar_word_group_len(&chars, index + 1, open, close) {
                    Some(end) => {
                        index = end;
                        command_position = false;
                        continue;
                    }
                    None => return true,
                }
            }
            '#' if command_position => {
                // parse.y:3922: word-initial `#` runs to end of line; the
                // newline after it restores command position.
                while index < len && chars[index] != '\n' {
                    index += 1;
                }
                continue;
            }
            '(' => {
                if command_position && chars.get(index + 1) == Some(&'(') {
                    return match paren_group_close(&chars, index + 2) {
                        // Group never closes in the text read so far: the
                        // construct is incomplete — keep reading.
                        None => true,
                        Some(close) => {
                            // parse.y:4976: a `)` right after the matched
                            // group makes this a closed arithmetic command;
                            // the reader resumes past `))`. Anything else is
                            // the subshell reinterpretation and continues
                            // after the group's own closer.
                            if chars.get(close + 1) == Some(&')') {
                                index = close + 2;
                            } else {
                                index = close + 1;
                            }
                            command_position = false;
                            continue;
                        }
                    };
                }
                command_position = false;
            }
            '\n' | ';' | '&' | '|' => command_position = true,
            c if c.is_whitespace() => {}
            _ => command_position = false,
        }
        index += 1;
    }
    false
}

pub(crate) fn dparen_arith_group_never_closes(input: &str, open_line: usize) -> bool {
    let chars: Vec<char> = input.chars().collect();
    let Some(start) = dparen_open_index(&chars, open_line) else {
        return false;
    };
    paren_group_close(&chars, start + 2).is_none()
}

/// rubash#390 q1 class B: the P_ARITH group CLOSES but the next character
/// is not `)` - GNU reinterprets the `((` as a nested subshell
/// (parse.y:4938-4948) whose pushed body re-lexes as `( span-minus-closer
/// )'. When that reparse leaves a compound assignment `name=(` still open
/// at a CLEAN EOF, parse_compound_assignment's yacc_EOF arm reports
/// `unexpected EOF while looking for matching `)'' at the line the
/// compound opened (parse.y:7151-7152, orig_line_number - the `((` line
/// for a same-line construct) and sets EXECUTION_FAILURE
/// (parse.y:7167-7169) - exit 1, which the `error yacc_EOF' production
/// keeps (parse.y:489-490 only forces 2 when the status is still 0).
/// Probe set (`((X=([))]`, `((X=([))]x`): rc 1, `)' at line 1. Contrast
/// shapes that stay with the existing wording: an unterminated `[` array
/// subscript inside the compound reports `]' (parse.y:3908-3915 with
/// close=`]', e.g. `((x=([y))`), and a fully-closed inner subshell leaves
/// only the outer `(` open (parse.y:6892-6901, e.g. `((x=(y))`).
pub(crate) fn dparen_subshell_reparse_compound_eof(input: &str, open_line: usize) -> bool {
    let chars: Vec<char> = input.chars().collect();
    let Some(start) = dparen_open_index(&chars, open_line) else {
        return false;
    };
    // The P_ARITH span starts just past the second `(` of `((` and includes
    // its balancing `)`.
    let Some(close) = paren_group_close(&chars, start + 2) else {
        return false;
    };
    // parse_arith_cmd:4976 - the character after the matched group decides;
    // `)` means a real arithmetic command, everything else the subshell
    // reinterpretation.
    if chars.get(close + 1) == Some(&')') {
        return false;
    }
    // The pushed body: parse.y:4999-5002 - '(' + span without its last
    // character + ')' (the span's closer becomes the subshell's closer).
    let span = &chars[start + 2..=close];
    let mut body: Vec<char> = Vec::with_capacity(chars.len());
    body.push('(');
    body.extend_from_slice(&span[..span.len() - 1]);
    body.push(')');
    body.extend_from_slice(&chars[close + 1..]);

    // Re-lex the body the way the parser does: the leading `(` opens the
    // inner subshell; `name=(` opens a compound assignment
    // (parse.y:5653-5658); a `[` at element start consumes the matched
    // `[...]` as word data (parse.y:5635-5651) - across the pushed-string
    // boundary into the real input tail; a `)` at element position closes
    // the compound (parse.y:7140's loop exit).
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    let mut paren_depth = 1usize; // the pushed body's own leading `(`
    let mut compassign_depth = 0usize;
    let mut word = String::new();
    let mut element_start = true;
    let mut index = 0usize;
    while index < body.len() {
        let ch = body[index];
        if escaped {
            escaped = false;
            word.push(ch);
            index += 1;
            continue;
        }
        if single {
            if ch == '\'' {
                single = false;
            }
            index += 1;
            continue;
        }
        if double {
            if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                double = false;
            }
            index += 1;
            continue;
        }
        match ch {
            '\\' => {
                escaped = true;
                word.clear();
            }
            '\'' => {
                single = true;
                word.clear();
            }
            '"' => {
                double = true;
                word.clear();
            }
            c if c.is_whitespace() => {
                word.clear();
                if compassign_depth > 0 {
                    element_start = true;
                }
            }
            '(' => {
                // `name=(` opens a compound assignment only when the word so
                // far is an identifier ending at `=` (parse.y:5653).
                if word.ends_with('=')
                    && !word[..word.len() - 1].is_empty()
                    && word[..word.len() - 1]
                        .chars()
                        .all(|c| c == '_' || c.is_ascii_alphanumeric())
                {
                    compassign_depth += 1;
                    element_start = true;
                } else {
                    paren_depth += 1;
                }
                word.clear();
            }
            ')' => {
                if compassign_depth > 0 {
                    compassign_depth -= 1;
                } else {
                    paren_depth = paren_depth.saturating_sub(1);
                }
                word.clear();
                element_start = false;
            }
            '[' if compassign_depth > 0 && element_start && word.is_empty() => {
                // parse.y:5637: element-leading `[` under PST_COMPASSIGN -
                // P_ARRAYSUB scan over `[...]` (quotes, escapes and nested
                // `[` pairs, parse.y:3877+). An unterminated scan is the
                // `]' report shape, not this class.
                let mut sub_depth = 1usize;
                let mut scan = index + 1;
                let mut q_single = false;
                let mut q_double = false;
                let mut q_escaped = false;
                while scan < body.len() {
                    let c = body[scan];
                    if q_escaped {
                        q_escaped = false;
                        scan += 1;
                        continue;
                    }
                    if q_single {
                        if c == '\'' {
                            q_single = false;
                        }
                        scan += 1;
                        continue;
                    }
                    if q_double {
                        if c == '\\' {
                            q_escaped = true;
                        } else if c == '"' {
                            q_double = false;
                        }
                        scan += 1;
                        continue;
                    }
                    match c {
                        '\\' => q_escaped = true,
                        '\'' => q_single = true,
                        '"' => q_double = true,
                        '[' => sub_depth += 1,
                        ']' => {
                            sub_depth -= 1;
                            if sub_depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    scan += 1;
                }
                if sub_depth > 0 {
                    // Unterminated subscript inside the reparse: the `]'
                    // family owns the report (probe `((x=([y))`).
                    return false;
                }
                index = scan;
                word.clear();
                element_start = false;
            }
            c => {
                word.push(c);
                if c != '=' && !(c == '_' || c.is_ascii_alphanumeric()) {
                    word.clear();
                }
                element_start = false;
            }
        }
        index += 1;
    }
    // Clean EOF with the compound still open: parse.y:7140-7152.
    compassign_depth > 0
}

/// Index of the first `((` on the 1-based `open_line` of `chars`, if any.
/// Find the `((` that `open_line`'s unclosed command-`(' verdict
/// refers to: the first arithmetic-dispatch `((` on that line.
///
/// GNU read_token hands a `((` to parse_dparen (parse.y:3726-3733)
/// only at a reserved-word-acceptable position (parse.y:5899), and
/// never inside a conditional command — the dispatch is gated on
/// `(parser_state & (PST_CASEPAT|PST_CONDCMD)) == 0' (parse.y:3780),
/// so inside `[[ ... ]]' the two parens are cond_term's own tokens
/// whatever precedes them (`[[ a == ((a ]]' has no P_ARITH group even
/// though the byte pair sits on the line, rubash#1538). The old
/// line-local scan matched the byte pair anywhere on the line, so
/// the diagnostic router believed a P_ARITH group was open, refused
/// the real parser's disproof, and pre-empted the conditional's own
/// diagnostic with the generic unclosed-`(' report.
///
/// This scan walks the whole input with the reserved-word machine
/// (the same model as dparen_arith_group_open_at_end): quotes and
/// `$(`/`${`/`$[` units are opaque, a `#` at a word start comments
/// to end of line, separators and subshell openers restore command
/// position, and a `[[` reserved word opens a conditional region —
/// ended by a token-start `]]` — inside which command position
/// never applies. An earlier line's `((` group that closes is
/// skipped reader-style; one that never closes swallows the rest
/// of the input, so no later line can hold the verdict's opener.
pub(super) fn dparen_open_index(chars: &[char], open_line: usize) -> Option<usize> {
    let len = chars.len();
    let mut index = 0usize;
    let mut line = 1usize;
    let mut command_position = true;
    let mut in_cond = false;
    // Whether the scanner is inside a word (a word character, quote
    // span or $-unit has been consumed since the last boundary): a
    // `[[`/`]]` delimiter only counts at a token start, and a `(`
    // only opens a subshell there.
    let mut in_word = false;
    // The tracked word's span and whether it began in command
    // position, for the `for' test in the `(' arm: GNU's
    // arith_for_command (parse.y:945) opens its header at the `((`
    // following the reserved word FOR, so that pair is a dparen group
    // even though a word precedes it (rubash#2749). Words consumed
    // through the quote / $-unit / escape arms are untracked.
    let mut word_start = 0usize;
    let mut word_tracked = false;
    let mut word_at_command_position = false;
    let mut after_for_keyword = false;
    while index < len {
        let ch = chars[index];
        if ch == '\n' {
            line += 1;
            in_word = false;
            after_for_keyword = false;
            if !in_cond {
                command_position = true;
            }
            index += 1;
            continue;
        }
        match ch {
            '\\' => {
                if chars.get(index + 1) == Some(&'\n') {
                    line += 1;
                }
                in_word = true;
                word_tracked = false;
                after_for_keyword = false;
                command_position = false;
                index += 2;
            }
            '\'' | '"' | '`' => {
                let quote = ch;
                let start = index;
                index += 1;
                while index < len && chars[index] != quote {
                    if quote != '\'' && chars[index] == '\\' {
                        index += 1;
                    }
                    index += 1;
                }
                line += chars[start..index.min(len)]
                    .iter()
                    .filter(|c| **c == '\n')
                    .count();
                in_word = true;
                word_tracked = false;
                after_for_keyword = false;
                command_position = false;
            }
            '$' if matches!(chars.get(index + 1), Some('(' | '{' | '[')) => {
                let (open, close) = match chars[index + 1] {
                    '(' => ('(', ')'),
                    '{' => ('{', '}'),
                    _ => ('[', ']'),
                };
                // parse_dollar_word consumes the unit opaquely; an
                // unterminated unit swallows the rest of the input.
                {
                    let end = dollar_word_group_len(chars, index + 1, open, close)?;
                    line += chars[index..end].iter().filter(|c| **c == '\n').count();
                    index = end;
                }
                in_word = true;
                word_tracked = false;
                after_for_keyword = false;
                command_position = false;
                continue;
            }
            '#' if !in_word => {
                // parse.y:3922: a word-initial `#` comments to the
                // end of the line (the newline is handled above).
                while index < len && chars[index] != '\n' {
                    index += 1;
                }
                continue;
            }
            '[' if !in_cond
                && command_position
                && !in_word
                && chars.get(index + 1) == Some(&'[')
                && chars
                    .get(index + 2)
                    .is_none_or(|c| matches!(c, ' ' | '\t' | '\n' | ';' | '&' | '|')) =>
            {
                in_cond = true;
                command_position = false;
                in_word = false;
                index += 2;
                continue;
            }
            ']' if in_cond && !in_word && chars.get(index + 1) == Some(&']') => {
                in_cond = false;
                command_position = false;
                in_word = false;
                index += 2;
                continue;
            }
            '(' => {
                if !in_cond
                    && (command_position || after_for_keyword)
                    && chars.get(index + 1) == Some(&'(')
                {
                    if line == open_line {
                        return Some(index);
                    }
                    {
                        let close = paren_group_close(chars, index + 2)?;
                        line += chars[index..=close].iter().filter(|c| **c == '\n').count();
                        index = close + 1;
                        if chars.get(index) == Some(&')') {
                            index += 1;
                        }
                    }
                    command_position = false;
                    after_for_keyword = false;
                    in_word = false;
                    continue;
                }
                if !in_cond && !in_word {
                    // A subshell `(' at a token start: its body is
                    // command position again.
                    command_position = true;
                } else {
                    command_position = false;
                }
                after_for_keyword = false;
                in_word = false;
                index += 1;
                continue;
            }
            ')' => {
                in_word = false;
                after_for_keyword = false;
                command_position = false;
            }
            ';' | '&' | '|' => {
                in_word = false;
                after_for_keyword = false;
                if !in_cond {
                    command_position = true;
                }
            }
            ' ' | '\t' => {
                if in_word
                    && word_tracked
                    && word_at_command_position
                    && chars[word_start..index] == ['f', 'o', 'r']
                {
                    after_for_keyword = true;
                }
                in_word = false;
            }
            _ => {
                if !in_word {
                    word_start = index;
                    word_tracked = true;
                    word_at_command_position = command_position;
                }
                after_for_keyword = false;
                in_word = true;
                command_position = false;
            }
        }
        index += 1;
    }
    None
}

/// parse_matched_pair(`(', `)', P_ARITH) from `from`: quote recursions,
/// backslash escapes, `$(`/`${`/`$[` groups (parse.y:4131-4145). Returns
/// the index of the balancing `)`, or None when the group never closes.
pub(super) fn paren_group_close(chars: &[char], from: usize) -> Option<usize> {
    let mut depth = 1usize;
    let mut scan = from;
    let mut single = false;
    let mut double = false;
    let mut backtick = false;
    let mut escaped = false;
    while scan < chars.len() {
        let ch = chars[scan];
        if escaped {
            escaped = false;
            scan += 1;
            continue;
        }
        if single {
            if ch == '\'' {
                single = false;
            }
            scan += 1;
            continue;
        }
        if double {
            if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                double = false;
            }
            scan += 1;
            continue;
        }
        if backtick {
            if ch == '\\' {
                escaped = true;
            } else if ch == '`' {
                backtick = false;
            }
            scan += 1;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '\'' => single = true,
            '"' => double = true,
            '`' => backtick = true,
            '$' if matches!(chars.get(scan + 1), Some('(' | '{' | '[')) => {
                let (open, close) = match chars[scan + 1] {
                    '(' => ('(', ')'),
                    '{' => ('{', '}'),
                    _ => ('[', ']'),
                };
                {
                    let end = dollar_word_group_len(chars, scan + 1, open, close)?;
                    scan = end
                }
                continue;
            }
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return Some(scan);
                }
            }
            _ => {}
        }
        scan += 1;
    }
    None
}

/// Balanced span of a `$(`/`${`/`$[` group whose opener sits at `open`
/// (parse.y parse_dollar_word → parse_matched_pair with the pair's own
/// open/close). Returns the index just past the closer, or None when it
/// never closes. Quote/escape aware like the P_ARITH walker.
/// GNU parse.y:4976 (parse_arith_cmd via parse_matched_pair): a `$(("`
/// construct is an arithmetic expansion only when the parenthesis group
/// opened by the second `(` closes and the character immediately after the
/// close is `)`; anything else (`$((echo hi) 2>&1)`) makes the whole
/// construct a command substitution whose body begins at that second `(`.
/// `open` is the text starting at the two-character `((` opener — the
/// character rules are the ones dparen_lexically_arithmetic proven against
/// rubash#413: backslash escapes, quote spans and backtick spans are
/// opaque, `$(`/`${`/`$[` units are consumed whole by dollar_word_group_len
/// (parse.y:4138-4186 parse_dollar_word), every other unquoted paren
/// shifts the depth. An unclosed group is never arithmetic.
pub(crate) fn dollar_double_paren_is_arithmetic(open: &str) -> bool {
    let chars: Vec<char> = open.chars().collect();
    if chars.first() != Some(&'(') || chars.get(1) != Some(&'(') {
        return false;
    }
    let mut depth = 1usize;
    let mut scan = 2usize;
    while scan < chars.len() {
        match chars[scan] {
            '\\' => scan += 1,
            '\'' => {
                scan += 1;
                while scan < chars.len() && chars[scan] != '\'' {
                    scan += 1;
                }
            }
            '"' => {
                scan += 1;
                while scan < chars.len() {
                    if chars[scan] == '\\' {
                        scan += 2;
                        continue;
                    }
                    if chars[scan] == '"' {
                        break;
                    }
                    scan += 1;
                }
            }
            '`' => {
                scan += 1;
                while scan < chars.len() {
                    if chars[scan] == '\\' {
                        scan += 2;
                        continue;
                    }
                    if chars[scan] == '`' {
                        break;
                    }
                    scan += 1;
                }
            }
            '$' if matches!(chars.get(scan + 1), Some('(' | '{' | '[')) => {
                let (open_ch, close_ch) = match chars[scan + 1] {
                    '(' => ('(', ')'),
                    '{' => ('{', '}'),
                    _ => ('[', ']'),
                };
                match dollar_word_group_len(&chars, scan + 1, open_ch, close_ch) {
                    // `end` is already PAST the group's closer — resume on
                    // it directly; the loop-bottom `scan += 1` would skip
                    // one character too many (a `${name}` hugging the
                    // closing `))` made the walk swallow the first `)` of
                    // the pair and misread the construct as non-arithmetic
                    // — `$((10#${OMB_VERSINFO[0]}))` fell to the command
                    // substitution fallback, issue #512 follow-up).
                    Some(end) => {
                        scan = end;
                        continue;
                    }
                    None => return false,
                }
            }
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    return chars.get(scan + 1) == Some(&')');
                }
            }
            _ => {}
        }
        scan += 1;
    }
    false
}

pub(crate) fn dollar_word_group_len(
    chars: &[char],
    open: usize,
    open_ch: char,
    close_ch: char,
) -> Option<usize> {
    let mut depth = 1usize;
    let mut index = open + 1;
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    // rubash#3859: `$'...'` is ANSI-C quoting (parse.y
    // read_token_word's dollar-quote arm -> parse_matched_pair
    // P_ALLOWESC): `\'` is an escaped quote, so without this region a
    // `'` after a backslash closes the plain single-quote state early
    // and the `close_ch` after it ends the group
    // (`$(echo $'a\')b')` truncated at `')`).
    let mut ansi_single = false;
    while index < chars.len() {
        let ch = chars[index];
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        if ansi_single {
            if ch == '\\' {
                escaped = true;
            } else if ch == '\'' {
                ansi_single = false;
            }
            index += 1;
            continue;
        }
        if single {
            if ch == '\'' {
                single = false;
            }
            index += 1;
            continue;
        }
        if double {
            if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                double = false;
            }
            index += 1;
            continue;
        }
        match ch {
            '$' if chars.get(index + 1) == Some(&'$') => {
                index += 2;
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'\'') => {
                ansi_single = true;
                index += 1;
            }
            '\\' => escaped = true,
            '\'' => single = true,
            '"' => double = true,
            c if c == open_ch => depth += 1,
            c if c == close_ch => {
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

// ===========================================================================
// rubash#543: unterminated `$[` dollar-bracket (legacy arithmetic) EOF
// detection.
//
// GNU anchor: parse.y:5494-5527 read_token_word's shellexp arm — a `$` whose
// peek is `[` hands the bracket body to parse_matched_pair
// (`cd, '[', ']', P_ARITH`, parse.y:5527), a GROUPING scan (open != close)
// that reads across lines until the matching `]`. EOF inside it reports
// `unexpected EOF while looking for matching `]'` at the scan's start line
// (parse.y:3901-3912, start_lineno) and exits 2. Verified 2026-10-12 against
// WSL GNU Bash 5.2.21/5.3.0 (both identical):
//
//   `echo $[1+2`                      -> `]'` line 1, rc 2 (audited cell)
//   `echo one\necho $[1+2\n...`       -> `one` runs, `]'` at the `$[` line
//   `echo $[\n'q`                     -> the quote recursion reports `'` at
//                                        the QUOTE's line (parse.y:4040-4051
//                                        shellquote arm inside a grouping
//                                        scan); same for `"` and backticks
//   `echo $[a[1`                      -> EVERY `[` counts (parse.y:3979
//                                        generic `ch == open` increment), so
//                                        the outer hunt owns the EOF
//   `echo ${x[$[1}`                   -> the hunt, opened via parse_dollar_
//                                        word from the P_DOLBRACE scan
//                                        (parse.y:4131 LEX_WASDOL arm), owns
//                                        the EOF — `]'`, NOT the `}' report
//   `echo $(echo $[1+2`               -> `]'` at the `$[` line inside the
//                                        command substitution
//   `echo "$[1+2"`                    -> the hunt is NOT bounded by the
//                                        dquote span (rubash#2227): the
//                                        span's closing quote opens a quote
//                                        unit INSIDE the hunt whose EOF
//                                        reports the DQUOTE (`"'`) at the
//                                        UNIT's line — w1-w4 probes (` ]`,
//                                        `"]`, ` x ] y`, `; echo done`)
//                                        all sit on the span's line, where
//                                        unit line and span line coincide;
//                                        `echo "a $[1+<NL>2"` names `"'`
//                                        at line 2 (#2227 face 2)
//   `echo "$[`"`                      -> a backtick inside the span reports
//                                        itself (parse.y:4157 open=='"'
//                                        backtick arm)
//   `echo $(( $[1` / `(( x = $[1`     -> `)'`: the `$((`/`((` arithmetic scan
//                                        is the innermost grouping at EOF;
//                                        the existing dparen family owns it
//   `cat <<E\n$[1+2\nE`               -> body is raw text (make_cmd.c:512);
//                                        no parse error
//   `echo "\$[1+2"` / `echo '$[1+2'`  -> escaped/quoted `$` is literal data
// ===========================================================================
