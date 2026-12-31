pub(in crate::lexer) fn ends_with_unquoted_backslash(input: &str) -> bool {
    // GNU parse.y shell_getc remove_quoted_newline: backslash-newline is ignored
    // unless the current delimiter is a single quote (qc == '\''). The dstack
    // correctly nests quotes inside command substitutions: a single quote
    // inside $(...) is quoted even when the substitution itself is inside
    // double quotes (quote.tests: echo "$(echo 'foo\↵bar')" must keep the
    // backslash). The old boolean single/double tracker treated '\'' as
    // literal when double==true, so the trailing '\' inside that nested
    // single was misclassified as unquoted and the logical line was joined
    // with the backslash removed (foobar instead of foo\↵bar).
    // Track a delimiter stack mirroring parse.y dstack for the cases that
    // affect this probe: ' " ` and $(.
    let chars: Vec<char> = input.chars().collect();
    let mut stack: Vec<char> = Vec::new();
    let mut i = 0usize;
    // Track word boundary for comment detection: a `#` at the top level
    // (no quote on stack) at a word boundary starts a comment, and a
    // trailing backslash inside a comment is NOT a line continuation.
    let mut comment_start = true;
    while i < chars.len() {
        let ch = chars[i];
        let top = stack.last().copied();
        if top == Some('\'') {
            if ch == '\'' {
                stack.pop();
                comment_start = false;
            }
            i += 1;
            continue;
        }
        if top == Some('"') {
            if ch == '\\' {
                // Inside double quotes a backslash escapes the next char
                // (parse.y parse_matched_pair LEX_PASSNEXT). Consume both
                // so a trailing '\' inside double is correctly seen as
                // an escaped newline that should be removed.
                if i + 1 < chars.len() {
                    i += 2;
                } else {
                    i += 1;
                }
                continue;
            }
            if ch == '"' {
                stack.pop();
                comment_start = false;
                i += 1;
                continue;
            }
            if ch == '$' && i + 1 < chars.len() && chars[i + 1] == '(' {
                stack.push('(');
                i += 2;
                continue;
            }
            if ch == '`' {
                stack.push('`');
                i += 1;
                continue;
            }
            // Single quote inside double quotes is literal (POSIX).
            i += 1;
            continue;
        }
        if top == Some('`') {
            if ch == '\\' {
                if i + 1 < chars.len() {
                    i += 2;
                } else {
                    i += 1;
                }
                continue;
            }
            if ch == '`' {
                stack.pop();
                comment_start = false;
            }
            i += 1;
            continue;
        }
        if top == Some('(') {
            // Inside command substitution quoting resets: ' " ` and nested $(
            // are delimiters again (parse.y read_token_word / parse_matched_pair).
            // A `#` at a word boundary starts a comment here too — a `\`
            // inside the comment is literal text, not a line continuation
            // (`$(echo x # \` + `)` in comsub-posix.tests).
            if ch == '#' && comment_start {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
                if i >= chars.len() {
                    return false;
                }
                continue;
            }
            if ch.is_whitespace() {
                comment_start = true;
                i += 1;
                continue;
            }
            // GNU read_token: shell separators also begin a fresh token,
            // so `;#x` / `(#x` are comments while `$#` / `a#` are not.
            comment_start = matches!(ch, ';' | '&' | '|' | '(' | ')' | '<' | '>');
            if ch == '\'' {
                stack.push('\'');
                i += 1;
                continue;
            }
            if ch == '"' {
                stack.push('"');
                i += 1;
                continue;
            }
            if ch == '`' {
                stack.push('`');
                i += 1;
                continue;
            }
            if ch == '$' && i + 1 < chars.len() && chars[i + 1] == '(' {
                stack.push('(');
                // A fresh substitution body starts at a token boundary:
                // `$(#c` is a comment, not word text.
                comment_start = true;
                i += 2;
                continue;
            }
            if ch == ')' {
                stack.pop();
                i += 1;
                continue;
            }
            if ch == '\\' {
                if i + 1 < chars.len() {
                    i += 2;
                } else {
                    i += 1;
                }
                continue;
            }
            i += 1;
            continue;
        }
        // Top-level (no quote or other)
        // A `#` at a word boundary starts a comment — the rest of the
        // line is not scanned for backslash-newline continuation. Only
        // return early when the comment runs to EOF; a later line can
        // still end in a real continuation.
        if ch == '#' && comment_start {
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            if i >= chars.len() {
                return false;
            }
            continue;
        }
        if ch.is_whitespace() {
            comment_start = true;
            i += 1;
            continue;
        }
        comment_start = matches!(ch, ';' | '&' | '|' | '(' | ')' | '<' | '>');
        if ch == '\'' {
            stack.push('\'');
            i += 1;
            continue;
        }
        if ch == '"' {
            stack.push('"');
            i += 1;
            continue;
        }
        if ch == '`' {
            stack.push('`');
            i += 1;
            continue;
        }
        if ch == '$' && i + 1 < chars.len() && chars[i + 1] == '(' {
            stack.push('(');
            // A fresh substitution body starts at a token boundary:
            // `$(#c` is a comment, not word text.
            comment_start = true;
            i += 2;
            continue;
        }
        if ch == '\\' {
            if i + 1 < chars.len() {
                i += 2;
            } else {
                i += 1;
            }
            continue;
        }
        i += 1;
    }

    if stack.last() == Some(&'\'') {
        return false;
    }
    let trailing_backslashes = input.chars().rev().take_while(|ch| *ch == '\\').count();
    trailing_backslashes % 2 == 1
}

/// One pending matched-pair construct on the delimiter stack.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct UnclosedDelim {
    /// Close delimiter of this construct.
    pub(super) close: char,
    /// Line the construct opened on.
    pub(super) open_line: usize,
    /// Backslash escapes the next char inside (false only in '...').
    pub(super) escapes: bool,
    /// parse_matched_pair site (parse.y:3912): report the open line.
    /// Otherwise the yyerror site (parse.y:6891) reports the EOF line.
    pub(super) report_open: bool,
    /// `${ ' function-substitution (parse.y:5506 FUNSUB_CHAR ->
    /// parse_comsub) or a `{ }' command group: `}' only closes at command
    /// position, after a command terminator.
    pub(super) funsub: bool,
    /// `name=(` array list: GNU exits 1 on EOF (matched-pair in an
    /// assignment), not 2 like a syntax error.
    pub(super) array_list: bool,
    /// A complete command ended here (subshell `( )' or `{ }' group).
    /// Closing such a construct resumes the enclosing funsub at command
    /// position; expansions like `$(...)'/`${...}' are mid-word and do not.
    pub(super) command: bool,
    /// funsub: the last significant char was a command terminator
    /// (';', '&', '|', newline, or a closed command construct).
    pub(super) term_ready: bool,
    /// rubash#380: a pattern-list `(` pushed while the case pattern region is armed —
    /// pattern punctuation (parse.y:3383 case_item_patten), not a subshell; its `)`
    /// is the pattern terminator, so the pop bypasses the case-depth guard.
    pub(super) pattern_paren: bool,
    /// The delimiter opens a P_ARITH arithmetic body (`$(( `, `$[`, the
    /// inner paren of a `))`-closing command-position `((` group): GNU's
    /// arithmetic matched-pair scan treats a `$`-`{` inside as literal
    /// text (only the `${|` funsub form nests), so the parameter-brace
    /// push must be suppressed while this delimiter is on top.
    pub(super) arith: bool,
    /// perf19: the case-clause depth when this delimiter was pushed — a
    /// `)` only closes this delimiter when the case depth has returned to
    /// its push-time level (a `case` opened OUTSIDE never blocks the
    /// closer; one opened INSIDE holds it through its `esac`).
    pub(super) case_depth_at_push: usize,
}

/// GNU parse.y reports `unexpected EOF while looking for matching `X'' where
/// X is the close delimiter of the innermost unclosed matched-pair
/// construct: `}' for `${...}', `)' for `$(...)' / `( ... )' / `$(( ... ))',
/// ``' for backquotes, and the quote characters themselves.
///
/// Two different C sites produce the diagnostic and they number lines
/// differently: parse_matched_pair (parse.y:3912, quotes, backquotes and
/// `$(( )` arithmetic) reports `start_lineno` — the line the construct
/// opened on — while the `$(`/`${` paths take the yyerror route
/// (parse.y:6891) and report `line_number` at EOF.
///
/// `${ ' followed by a FUNSUB_CHAR (parser.h:85, the live `#else` arm —
/// space, tab, newline, `|'; the parser.h:83 spelling that also lists `(' is
/// inside `#if 0' dead code) is a ksh-style function substitution parsed by
/// parse_comsub (parse.y:5506): its `}' only closes at command position, so
/// `_[${ a }]' is unterminated while `_[${ a; }]' runs `a'. A `(' right after
/// `${' is NOT a funsub opener: it takes parse_matched_pair
/// (parse.y:5513, P_FIRSTCLOSE|P_DOLBRACE) where `(' is an ordinary
/// character and the first unquoted `}' closes — `${(M)x}' parses fine and
/// fails later as a runtime `bad substitution' (subst.c:10278).
///
/// Returns (close char, open line, EOF line, report_open_line) for the
/// innermost pending construct: callers print `open_line' when
/// report_open_line is set, otherwise the line at EOF.
/// POSIX mode honors the Austin Group Interp 221 rule already implemented in
/// `dolbrace::scan_braced_parameter`: inside `"${...}"` a `'` is literal text,
/// not a quote opener, so `"${IFS+'bar}` is complete input. Outside POSIX
/// mode (or outside double quotes) the `'` still opens a quote that can keep
/// the input unclosed.
pub(super) fn squote_is_literal_in_posix_braced_dquote(stack: &[UnclosedDelim]) -> bool {
    let mut in_brace = false;
    for d in stack.iter().rev() {
        match d.close {
            '}' if !d.funsub => in_brace = true,
            '"' => return in_brace,
            // `'`, '`', `)` (`$(`/subshell/arithmetic) and funsub `}` reset the
            // parse context: quotes inside them behave normally.
            _ => return false,
        }
    }
    false
}

/// The unclosed-delim verdict of [`unclosed_input_close_char_posix`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct UnclosedInput {
    /// Close delimiter of the innermost pending construct.
    pub(crate) close: char,
    /// Line the innermost construct opened on.
    pub(crate) open_line: usize,
    /// Line at EOF (last content line + 1).
    pub(crate) eof_line: usize,
    /// parse_matched_pair site (parse.y:3912): report the open line.
    /// Otherwise the yyerror site (parse.y:6891) reports the EOF line.
    pub(crate) report_open: bool,
    /// `( ...`/`{ ...; }` command-position construct: GNU's yyerror names it
    /// "from `(' command", as opposed to `$(`/`$((`/quote matched pairs that
    /// take the "matching `X'" wording.
    pub(crate) command: bool,
    /// `name=(` constructs — GNU exits 1 rather than 2 for those. Any open
    /// array list keeps that exit family even when the innermost unclosed
    /// construct sits inside it (`v=(<(echo` still exits 1, 2026-10-12 WSL
    /// GNU 5.3.0 probe).
    pub(crate) array_list: bool,
    /// Line the OUTERMOST pending construct opened on: GNU's incremental
    /// reader runs the complete commands BEFORE that line and reports the
    /// failed group once (the innermost construct's own diagnostic), so the
    /// prefix cut must not re-run text inside the failed group (#551 C5).
    pub(crate) outermost_line: usize,
}

/// rubash#3905: does the `(` at `chars[i]` open a compound assignment —
/// a `name=(` / `name+=(` / `name[sub]=(` word in a position where GNU's
/// read_token_word hands it to parse_compound_assignment? GNU's gate is
/// parse.y:5653: the word being read is token_is_assignment (parse.y:5270,
/// via assignment() in variables.c: an identifier or subscripted name
/// directly followed by `=`/`+=`) AND assignment_acceptable(last_read_token)
/// (parse.y:3163: command_token_position, parse.y:3156-3161, and not
/// PST_CASEPAT) or PST_ASSIGNOK (the command word was declare / local /
/// export / readonly / typeset) holds. The scans in this file do not feed
/// their word machine inside a delimiter body, so the nested `(` arm
/// judges the shape from the raw text: scan back over the assignment
/// word, then judge the position from what precedes it (a command
/// boundary, a command keyword, an assignment builtin, or another
/// assignment word).
pub(in crate::lexer) fn nested_compassign_opener(chars: &[char], i: usize) -> bool {
    if i == 0 || chars[i - 1] != '=' {
        return false;
    }
    let mut end = i - 1;
    if end > 0 && chars[end - 1] == '+' {
        end -= 1;
    }
    // The assignment target ends at `end`: an identifier run, or a
    // subscripted name `name[...]` whose `]` sits directly before `=`.
    let start = if end > 0 && chars[end - 1] == ']' {
        let mut depth = 0usize;
        let mut open = None;
        let mut j = end;
        while j > 0 {
            j -= 1;
            match chars[j] {
                ']' => depth += 1,
                '[' => {
                    depth -= 1;
                    if depth == 0 {
                        open = Some(j);
                        break;
                    }
                }
                _ => {}
            }
        }
        let Some(open) = open else { return false };
        match identifier_run_start(chars, open) {
            Some(s) => s,
            None => return false,
        }
    } else {
        match identifier_run_start(chars, end) {
            Some(s) => s,
            None => return false,
        }
    };
    // Position of the assignment word: start of input, or directly after
    // a command boundary, is a command token position.
    if start == 0 {
        return true;
    }
    let b = chars[start - 1];
    if b == '(' {
        return !(start >= 2 && chars[start - 2] == '(' && (start < 3 || chars[start - 3] != '$'));
    }
    if matches!(b, ';' | '&' | '|' | '\n' | '{' | '}') {
        return true;
    }
    if b != ' ' && b != '\t' {
        return false;
    }
    // After whitespace the preceding significant token decides: a
    // boundary char, a command keyword (reserved_word_acceptable), an
    // assignment builtin (PST_ASSIGNOK), or another assignment word
    // (ASSIGNMENT_WORD is itself a command token position).
    let mut p = start;
    let mut saw_option = false;
    loop {
        while p > 0 && (chars[p - 1] == ' ' || chars[p - 1] == '\t') {
            p -= 1;
        }
        if p == 0 {
            return !saw_option;
        }
        let pb = chars[p - 1];
        if matches!(pb, '(' | ')' | ';' | '&' | '|' | '\n' | '{' | '}') {
            return !saw_option;
        }
        let mut w = p;
        while w > 0 {
            let c = chars[w - 1];
            if c.is_whitespace() || matches!(c, '(' | ')' | ';' | '&' | '|' | '<' | '>' | '{' | '}')
            {
                break;
            }
            w -= 1;
        }
        if w == p {
            return false;
        }
        let word: String = chars[w..p].iter().collect();
        if matches!(
            word.as_str(),
            "declare" | "local" | "export" | "readonly" | "typeset"
        ) {
            return true;
        }
        if !saw_option
            && matches!(
                word.as_str(),
                "if" | "then"
                    | "else"
                    | "elif"
                    | "while"
                    | "until"
                    | "do"
                    | "!"
                    | "time"
                    | "coproc"
            )
        {
            return true;
        }
        if word.starts_with('-') || word.starts_with('+') {
            saw_option = true;
            p = w;
            continue;
        }
        if word_is_assignment_shaped(&word) {
            if !saw_option {
                return true;
            }
            p = w;
            continue;
        }
        return false;
    }
}

/// Start of the identifier run that ends at `end` (exclusive), or None
/// when the run is empty or does not start with [A-Za-z_]. A
/// backslash-newline pair inside the run is a line continuation: GNU
/// reads the joined token (`a\<NL>=(` is one assignment word), so the
/// pair is skipped like an identifier char.
pub(super) fn identifier_run_start(chars: &[char], end: usize) -> Option<usize> {
    let mut k = end;
    while k > 0 {
        let c = chars[k - 1];
        if c == '_' || c.is_ascii_alphanumeric() {
            k -= 1;
        } else if c == '\n' && k > 1 && chars[k - 2] == '\\' {
            k -= 2;
        } else {
            break;
        }
    }
    if k == end {
        return None;
    }
    let first = chars[k];
    if first == '_' || first.is_ascii_alphabetic() {
        Some(k)
    } else {
        None
    }
}

/// True when `word` is itself an assignment word (`name=...`,
/// `name+=...`, `name[sub]=...`): an assignment word is a command token
/// position (parse.y:3156-3164 command_token_position), so a following
/// `name=(` continues the same assignment statement.
pub(super) fn word_is_assignment_shaped(word: &str) -> bool {
    let Some(eq) = word.find('=') else {
        return false;
    };
    let mut head = &word[..eq];
    if let Some(stripped) = head.strip_suffix('+') {
        head = stripped;
    }
    if let Some(bracket) = head.find('[') {
        if !head.ends_with(']') {
            return false;
        }
        head = &head[..bracket];
    }
    !head.is_empty()
        && head
            .chars()
            .next()
            .is_some_and(|c| c == '_' || c.is_ascii_alphabetic())
        && head.chars().all(|c| c == '_' || c.is_ascii_alphanumeric())
}
