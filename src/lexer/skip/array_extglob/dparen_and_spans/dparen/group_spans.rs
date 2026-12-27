//! Matched-paren and `$`-group span scanners for arithmetic `((` and `$(` forms.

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
    // expw hotspot H2: decide the `((` prefix on bytes before collecting
    // the whole remainder into a Vec<char>. Every caller that reaches this
    // with a non-`((` word (each double-quoted command word goes through
    // whole_word_arithmetic_substitution_body) used to pay the collect for
    // a guaranteed `false`. `(` is ASCII, so the byte test is exact.
    if !open.as_bytes().starts_with(b"((") {
        return false;
    }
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
