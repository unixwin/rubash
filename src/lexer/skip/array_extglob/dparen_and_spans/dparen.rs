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
fn dparen_open_index(chars: &[char], open_line: usize) -> Option<usize> {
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
pub(in crate::lexer::skip::array_extglob) fn paren_group_close(
    chars: &[char],
    from: usize,
) -> Option<usize> {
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
