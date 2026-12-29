use super::*;

pub(super) fn command_substitution_needs_ast_execution(commands: &[CommandNode]) -> bool {
    commands.iter().any(command_has_ast_substitution_shape)
        || commands
            .iter()
            .any(command_contains_current_shell_substitution)
        || (commands.len() > 1 && commands.iter().all(command_is_ast_list_substitution))
}

// GNU subst.c treats a syntactically command-like $((...)) body as a
// command substitution fallback, even though arithmetic parsing rejects it.
// Keep ordinary arithmetic diagnostics (notably 1/0 and invalid octal 08).
pub(in crate::executor) fn collect_dollar_paren_arithmetic_expansion(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) -> (String, bool) {
    // GNU parse.y parse_comsub -> parse_matched_pair(P_ARITH): after `$((`
    // the scan is plain paren nesting, not an adjacent-`))` search — the
    // second `(` of `$((` is one open, so depth starts at 2 (the `$(` plus
    // that paren) and the word ends when it returns to 0. Quotes and
    // backslash escapes keep their `)`s out of the count.
    let mut expression = String::new();
    let mut paren_depth: usize = 2;
    let mut single = false;
    let mut double = false;
    let mut escaped = false;

    for ch in chars.by_ref() {
        if escaped {
            escaped = false;
            expression.push(ch);
            continue;
        }
        if single {
            expression.push(ch);
            if ch == '\'' {
                single = false;
            }
            continue;
        }
        if double {
            expression.push(ch);
            if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                double = false;
            }
            continue;
        }
        match ch {
            '\\' => {
                escaped = true;
                expression.push(ch);
            }
            '\'' => {
                single = true;
                expression.push(ch);
            }
            '"' => {
                double = true;
                expression.push(ch);
            }
            '(' => {
                paren_depth += 1;
                expression.push(ch);
            }
            ')' => {
                paren_depth -= 1;
                if paren_depth == 0 {
                    expression.push(ch);
                    return (expression, true);
                }
                expression.push(ch);
            }
            _ => expression.push(ch),
        }
    }

    (expression, false)
}

/// GNU subst.c:9727 chk_arithsub — paren-balance check on the inside of
/// `$(( ... ))`: a stray `)` means the construct is really a nested command
/// substitution (`$(( echo ab cde ) )`), not arithmetic. Quotes and
/// backslash escapes are skipped exactly like the C version.
pub(super) fn arith_sub_parens_balanced(s: &str) -> bool {
    let chars: Vec<char> = s.chars().collect();
    let mut count = 0i32;
    let mut index = 0usize;
    while index < chars.len() {
        match chars[index] {
            '\\' => {
                index += 2;
                continue;
            }
            '\'' | '"' => {
                let quote = chars[index];
                index += 1;
                while index < chars.len() {
                    if quote == '"' && chars[index] == '\\' {
                        index += 2;
                        continue;
                    }
                    if chars[index] == quote {
                        break;
                    }
                    index += 1;
                }
                index += 1;
                continue;
            }
            '(' => count += 1,
            ')' => {
                count -= 1;
                if count < 0 {
                    return false;
                }
            }
            _ => {}
        }
        index += 1;
    }
    count == 0
}

/// Collects a `$[...]` body (chars just past the `[`) through its matching
/// `]`, returning the body text and whether the close was found. This is
/// GNU's extraction machine — subst.c:1361 extract_delimited_string as
/// invoked by subst.c:1301 extract_arithmetic_subst — not plain bracket
/// counting: a backslash or CTLESC passes the next character verbatim (it
/// can neither delimit nor nest, so `$[1\]]` closes at the SECOND `]`),
/// single-quoted, double-quoted and backquote units are skipped whole (a
/// `]` inside one never closes, so `$["]"]` is a complete expansion), and
/// nested `[` / `$[` openers recurse the depth. Plain counting diverged
/// on every one of those shapes (rubash#2374). An unterminated quote unit
/// or exhausted input reports not-closed, like extraction running off the
/// end of the string.
pub(in crate::executor) fn collect_dollar_bracket_arithmetic_expansion(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    segment_bounded: bool,
) -> (String, bool) {
    let (expression, closed) =
        collect_dollar_bracket_arithmetic_expansion_inner(chars, segment_bounded);
    if !closed {
        return (expression, false);
    }
    // The collected body is an arithmetic string in GNU's alphabet
    // (subst.c:1301 extract_arithmetic_subst returns plain text), but
    // the word channels spell a quote character with data carriers —
    // the C0 DATA_* family and the assignment channel's ASSIGN_* family
    // (see markers.rs). Restore the plain characters so the evaluation
    // pipeline's quote machinery (expand_arith_string, subst.c:3981)
    // sees the same string GNU sees: without this an assignment-context
    // body reached evalexp still wearing ASSIGN_DATA_DQUOTE around the
    // text and named the raw carrier as the error token (rubash#2375).
    // The ASSIGN_ESCAPED_* carriers deliberately keep their spelling:
    // they denote a CTLESC-quoted character, not a plain one.
    if !expression.chars().any(|ch| {
        matches!(
            ch,
            crate::executor::markers::ASSIGN_DATA_DQUOTE
                | crate::executor::markers::ASSIGN_DATA_SQUOTE
                | crate::executor::markers::ASSIGN_HOISTED_SQUOTE
                | crate::executor::markers::ASSIGN_DATA_BACKTICK
                | crate::executor::markers::DATA_DQUOTE
                | crate::executor::markers::DATA_SQUOTE
                | crate::executor::markers::DATA_BACKTICK
                | crate::executor::markers::PROTECTED_ESCAPED_SQUOTE
        )
    }) {
        return (expression, true);
    }
    let decoded = expression
        .replace(crate::executor::markers::ASSIGN_DATA_DQUOTE, "\"")
        .replace(
            [
                crate::executor::markers::ASSIGN_DATA_SQUOTE,
                crate::executor::markers::ASSIGN_HOISTED_SQUOTE,
            ],
            "'",
        )
        .replace(crate::executor::markers::ASSIGN_DATA_BACKTICK, "`")
        .replace(crate::executor::markers::DATA_DQUOTE, "\"")
        .replace(crate::executor::markers::DATA_SQUOTE, "'")
        .replace(crate::executor::markers::DATA_BACKTICK, "`")
        // rubash#2227: the assignment-RHS channel re-encodes DATA_SQUOTE
        // (0x17) as PROTECTED_ESCAPED_SQUOTE (0x16) before the walk
        // (expand_embedded_parameters_preserving_escaped_single_quotes),
        // so a plain source `'` inside a `$[...]` body reaches the
        // collector spelled 0x16 — it arms as a single-quote unit and
        // decodes back to `'` exactly like 0x17 (a source `\'` arrives
        // as `\`+0x16 and the backslash-pass arm consumes the pair
        // first, so the escaped spelling never reaches the unit arm).
        .replace(crate::executor::markers::PROTECTED_ESCAPED_SQUOTE, "'");
    (decoded, true)
}

fn collect_dollar_bracket_arithmetic_expansion_inner(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    segment_bounded: bool,
) -> (String, bool) {
    let mut expression = String::new();
    let mut depth: usize = 1;
    let mut pending: Option<char> = None;
    // rubash#2441: in segment-bounded mode the body scan runs inside a
    // double-quoted segment of a raw-text walk, where GNU delimits the
    // segment BEFORE extraction (subst.c:1014 skip_double_quoted has no
    // $[...] case): a raw `"` at the body's top level ends the string
    // the extractor sees, so the span is unclosed there — it must not
    // open a quote unit. Quotes inside nested $( )/${ } units belong to
    // the unit (the segment scanner skips those units whole), tracked
    // by unit_depth; quote/backquote arms consume their own units as
    // before.
    let mut unit_depth: usize = 0;

    loop {
        if segment_bounded
            && unit_depth == 0
            && (pending == Some('"') || (pending.is_none() && chars.peek() == Some(&'"')))
        {
            return (expression, false);
        }
        let ch = match pending.take() {
            Some(ch) => ch,
            None => match chars.next() {
                Some(ch) => ch,
                None => return (expression, false),
            },
        };
        match ch {
            // GNU subst.c:1420-1425 (extract_delimited_string): a
            // backslash or CTLESC passes the next character — it can
            // neither delimit nor nest — and the pair is copied
            // verbatim (extract_delimited_string's result is a raw
            // substring, subst.c:1512-1518); what the pair MEANS is
            // decided later by expand_arith_string's route, not by
            // the extraction (rubash#2374).
            '\\' | CTLESC => {
                expression.push(ch);
                match chars.next() {
                    Some(next) => expression.push(next),
                    None => return (expression, false),
                }
            }
            '\'' | crate::executor::markers::DATA_SQUOTE
                // rubash#2227: the assignment-RHS channel re-encodes 0x17
                // as PROTECTED_ESCAPED_SQUOTE before the walk, so a plain
                // source `'` inside the body arrives spelled 0x16 — same
                // unit semantics (a source `\'` keeps its backslash and
                // is passed by the backslash arm above before this).
                | crate::executor::markers::PROTECTED_ESCAPED_SQUOTE
                | crate::executor::markers::ASSIGN_DATA_SQUOTE
                | crate::executor::markers::ASSIGN_HOISTED_SQUOTE => {
                expression.push(ch);
                loop {
                    match chars.next() {
                        Some(next) => {
                            expression.push(next);
                            // The closer may wear any of the family's
                            // carrier spellings — the channels do not
                            // spell the opener and closer alike (a raw
                            // `'` opening inside double quotes can
                            // close as DATA_SQUOTE, rubash#2374).
                            if matches!(
                                next,
                                '\'' | crate::executor::markers::DATA_SQUOTE
                                    | crate::executor::markers::PROTECTED_ESCAPED_SQUOTE
                                    | crate::executor::markers::ASSIGN_DATA_SQUOTE
                                    | crate::executor::markers::ASSIGN_HOISTED_SQUOTE
                            ) {
                                break;
                            }
                        }
                        None => return (expression, false),
                    }
                }
            }
            '"'
            | '`'
            | crate::executor::markers::DATA_DQUOTE
            | crate::executor::markers::DATA_BACKTICK
            | crate::executor::markers::ASSIGN_DATA_DQUOTE
            | crate::executor::markers::ASSIGN_DATA_BACKTICK => {
                // Quote/backquote unit, skipped whole (subst.c:1361
                // via skip_double_quoted / string_extract). The closer
                // may wear any of the family's carrier spellings.
                let family: &[char] = if matches!(
                    ch,
                    '`' | crate::executor::markers::DATA_BACKTICK
                        | crate::executor::markers::ASSIGN_DATA_BACKTICK
                ) {
                    &[
                        '`',
                        crate::executor::markers::DATA_BACKTICK,
                        crate::executor::markers::ASSIGN_DATA_BACKTICK,
                    ]
                } else {
                    &[
                        '"',
                        crate::executor::markers::DATA_DQUOTE,
                        crate::executor::markers::ASSIGN_DATA_DQUOTE,
                    ]
                };
                expression.push(ch);
                loop {
                    match chars.next() {
                        Some(pass @ ('\\' | CTLESC)) => {
                            expression.push(pass);
                            match chars.next() {
                                Some(next) => expression.push(next),
                                None => return (expression, false),
                            }
                        }
                        Some(next) => {
                            expression.push(next);
                            if family.contains(&next) {
                                break;
                            }
                        }
                        None => return (expression, false),
                    }
                }
            }
            '$' => {
                expression.push(ch);
                match chars.next() {
                    Some('[') => {
                        expression.push('[');
                        depth += 1;
                    }
                    // Segment-bounded mode: a $( )/${ } opener starts a
                    // nested unit the segment scanner skips whole, so
                    // consume it here (counted) instead of re-dispatching
                    // it through pending (rubash#2441).
                    Some(unit_open @ ('(' | '{')) if segment_bounded => {
                        expression.push(unit_open);
                        unit_depth += 1;
                    }
                    Some(other) => pending = Some(other),
                    None => return (expression, false),
                }
            }
            '[' => {
                depth += 1;
                expression.push(ch);
            }
            ']' => {
                depth -= 1;
                if depth == 0 {
                    return (expression, true);
                }
                expression.push(ch);
            }
            _ => {
                if segment_bounded && unit_depth > 0 {
                    match ch {
                        '(' | '{' => unit_depth += 1,
                        ')' | '}' => unit_depth -= 1,
                        _ => {}
                    }
                }
                expression.push(ch);
            }
        }
    }
}

pub(in crate::executor) fn collect_command_substitution_source(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    aliases: &std::collections::HashMap<String, crate::builtins::alias::Alias>,
) -> String {
    collect_command_substitution_source_ex(chars, aliases).0
}

/// Returns the collected source plus whether the closing `)` was found.
/// GNU parse.y parse_comsub reports `unexpected EOF` when the substitution
/// runs past the input; callers that only need the span keep the plain
/// variant.
pub(in crate::executor) fn collect_command_substitution_source_ex(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    aliases: &std::collections::HashMap<String, crate::builtins::alias::Alias>,
) -> (String, bool) {
    let mut depth = 1usize;
    let mut closed = false;
    let mut source = String::new();
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    let mut case_depth = 0usize;
    let mut word = String::new();
    let mut word_boundary = true;
    let mut current_word_boundary = true;
    let mut parameter_depth = 0usize;
    // `case WORD in' chain tracker (GNU special_case_tokens,
    // parse.y:3369-3386 + 3433-3441) — see
    // update_command_substitution_case_depth (rubash#284).
    let mut case_in_stage = 0u8;
    // PST_CASEPAT port (rubash#380): armed between a case's pattern lists
    // and their `)` — see update_command_substitution_case_depth_region.
    let mut case_pattern_region = false;
    // rubash#380: the last significant unquoted char fed to the case word
    // machine — the previous-token witness for the `esac` pattern-text rule
    // (parse.y:3181/3183).
    let mut prev_sig: Option<char> = None;
    // GNU read_token (parse.y:3630-3643): `#` introduces a comment only at
    // a token boundary — after whitespace, a separator (`;&|()<>`), or at
    // the start of the body. `word.is_empty()` alone is wrong: `$`, quotes,
    // escapes and other non-alphanumeric word characters never reach `word`,
    // so `$(echo $#)` and `$(echo 'a'#b)` would misread `#` as a comment.
    let mut token_boundary = true;

    while let Some(source_ch) = chars.next() {
        if escaped {
            source.push(source_ch);
            escaped = false;
            token_boundary = false;
            // A backslash-quoted character is word text (placeholder:
            // `c\ase` is not `case`), so a following `#` stays mid-word
            // (`\;#` in comsub1.sub).
            word.push('\u{1}');
            continue;
        }
        if source_ch == '\\' && !single {
            source.push(source_ch);
            escaped = true;
            token_boundary = false;
            continue;
        }
        // `${` opens parameter text: inside it `#` is a parameter operator
        // (e.g. `${#x}`), never a comment introducer.
        if source_ch == '$' && !single && chars.peek().copied() == Some('{') {
            if !double {
                // rubash#4031 graft: bounded lookahead for the FUNSUB_CHAR
                // predicate (see embedded_parameters.rs) — no full collect
                // of the remaining input for ordinary `${...}`.
                let mut lookahead = chars.clone();
                let funsub_open = lookahead.next() == Some('{')
                    && lookahead
                        .next()
                        .is_some_and(|c| matches!(c, ' ' | '\t' | '\n' | '|'));
                if funsub_open {
                    let rest: String = chars.clone().collect();
                    if let Some(len) = crate::lexer::skip_funsub_body_byte_len(&rest) {
                        source.push(source_ch);
                        source.push_str(&rest[..len]);
                        for _ in rest[..len].chars() {
                            chars.next();
                        }
                        word.push('\u{1}');
                        word_boundary = false;
                        token_boundary = false;
                        continue;
                    }
                }
            }
            source.push(source_ch);
            chars.next();
            source.push('{');
            parameter_depth += 1;
            token_boundary = false;
            continue;
        }
        if source_ch == '}' && parameter_depth > 0 {
            source.push(source_ch);
            parameter_depth -= 1;
            token_boundary = false;
            continue;
        }
        if source_ch == '#' && !single && !double && token_boundary && parameter_depth == 0 {
            source.push(source_ch);
            while let Some(comment_ch) = chars.peek().copied() {
                if comment_ch == '\n' {
                    break;
                }
                source.push(comment_ch);
                chars.next();
            }
            word.clear();
            word_boundary = true;
            current_word_boundary = true;
            token_boundary = true;
            continue;
        }
        if source_ch == '`' && !single {
            source.push(source_ch);
            token_boundary = false;
            let mut backtick_escaped = false;
            for backtick_ch in chars.by_ref() {
                source.push(backtick_ch);
                if backtick_escaped {
                    backtick_escaped = false;
                    continue;
                }
                if backtick_ch == '\\' {
                    backtick_escaped = true;
                    continue;
                }
                if backtick_ch == '`' {
                    break;
                }
            }
            continue;
        }
        // GNU parse.y:4463-4470 (parse_comsub peeks `$((` and hands the
        // whole construct to the P_ARITH matched-pair scan) + parse.y:4970
        // (parse_arith_cmd): a `$((...))` the gate classifies as
        // arithmetic is ONE opaque unit for this collector — copy it
        // verbatim. Without this arm the unit's parens merely depth-count
        // below, so a shift `<<` inside it reaches the heredoc arm and the
        // "body" swallows the substitution's closing parens (rubash#2930).
        // A subshell-or-list verdict falls through to the per-char walk.
        if source_ch == '$' && !single && !double && chars.peek().copied() == Some('(') {
            let rest: String = chars.clone().collect();
            // `rest` begins at the `((` opener itself — exactly the
            // gate's documented contract — so it is passed unchanged.
            if rest.starts_with('(') && crate::lexer::dollar_double_paren_is_arithmetic(&rest) {
                source.push(source_ch);
                for _ in 0..2 {
                    if let Some(c) = chars.next() {
                        source.push(c);
                    }
                }
                let mut arith_depth = 0usize;
                let mut arith_single = false;
                let mut arith_double = false;
                let mut arith_escaped = false;
                while let Some(arith_ch) = chars.next() {
                    source.push(arith_ch);
                    if arith_escaped {
                        arith_escaped = false;
                        continue;
                    }
                    if arith_single {
                        if arith_ch == '\'' {
                            arith_single = false;
                        }
                        continue;
                    }
                    if arith_double {
                        if arith_ch == '\\' {
                            arith_escaped = true;
                        } else if arith_ch == '"' {
                            arith_double = false;
                        }
                        continue;
                    }
                    match arith_ch {
                        '\\' => arith_escaped = true,
                        '\'' => arith_single = true,
                        '"' => arith_double = true,
                        '(' => arith_depth += 1,
                        ')' if arith_depth > 0 => arith_depth -= 1,
                        ')' if chars.peek().copied() == Some(')') => {
                            chars.next();
                            source.push(')');
                            break;
                        }
                        _ => {}
                    }
                }
                token_boundary = false;
                continue;
            }
        }
        if source_ch == '<' && !single && !double && chars.peek().copied() == Some('<') {
            let mut lookahead = chars.clone();
            lookahead.next();
            if lookahead.peek().copied() == Some('<') {
                // parse.y:3692-3704 read_token: after `<<` one more char is
                // read and a third `<` returns LESS_LESS_LESS — `<<<` is ONE
                // here-string operator (grammar parse.y:664
                // `LESS_LESS_LESS WORD`), never a heredoc opener. Consume all
                // three bytes here so the loop does not re-enter this branch
                // at the second `<` (whose one-char-shifted lookahead no
                // longer sees the third) and misread `<<< y)` as `<<` with
                // delimiter `y` plus an unterminated body — rubash#304:
                // `echo $(echo hi <<< y)#tail` reported an unclosed `)`
                // because the heredoc header scan ate the closer as body
                // data. The redirection operator ends the token, so a `#`
                // after it starts a comment exactly like GNU's read_token
                // (`$(echo hi <<< #x)` is an unclosed substitution).
                source.push(source_ch);
                chars.next();
                source.push('<');
                chars.next();
                source.push('<');
                token_boundary = true;
                continue;
            }
            if lookahead.peek().copied() != Some('<') {
                source.push(source_ch);
                chars.next();
                source.push('<');
                // `<<-` is ONE operator word carrying the tab-strip dash
                // (parse.y redirection). With a blank between `<<` and the
                // word the dash is delimiter TEXT instead — GNU:
                // `cat << -EOF` names `-EOF` (no strip), `cat <<- EOF`
                // strips and names `EOF`.
                let mut strip_tabs = false;
                if chars.peek().copied() == Some('-') {
                    strip_tabs = true;
                    chars.next();
                    source.push('-');
                }
                // Blanks between the operator and the delimiter word are
                // not delimiter text (`cat << EOF` names `EOF`).
                while let Some(&blank) = chars.peek() {
                    if !matches!(blank, ' ' | '\t') {
                        break;
                    }
                    chars.next();
                    source.push(blank);
                }
                // Delimiter text with quoting resolved the way the parser
                // reports it (make_cmd.c heredoc delimiter): quote bytes are
                // removed and a backslash contributes its escaped character.
                // `<<\)` names delimiter `)`; leaving the backslash in made
                // the body comparison impossible (comsub-eof5.sub `cat <<\)`).
                let mut delimiter = String::new();
                let mut header_single = false;
                let mut header_double = false;
                while let Some(&header_ch) = chars.peek() {
                    match header_ch {
                        '\'' if !header_double => header_single = !header_single,
                        '"' if !header_single => header_double = !header_double,
                        // An unquoted `)` ends the `<<word` header -- GNU's
                        // parser tokenizes it as the substitution closer
                        // (PST_EOFTOKEN), not as delimiter text.
                        ')' if !header_single && !header_double => break,
                        // rubash#703: the delimiter word ends at the first
                        // unquoted blank or shell metacharacter, exactly
                        // like read_token_word (parse.y:5688 shellbreak) and
                        // the lexer's own heredoc header scan
                        // (lexer/heredoc_scan.rs skip_heredoc_in_chars_core).
                        // `cat <<EOF | cat` declares `EOF` and leaves
                        // `| cat` on the header line; scanning the word past
                        // the blank made the delimiter `EOF | cat`, so the
                        // `EOF` terminator line never matched and the
                        // collector swallowed the rest of the script
                        // looking for it — `echo "X=$(cat <<EOF | cat` +
                        // `body` + `EOF` + `)"` died with
                        // `unexpected EOF while looking for matching )'`
                        // while GNU prints X=body.
                        _ if !header_single
                            && !header_double
                            && (header_ch.is_whitespace()
                                || matches!(header_ch, ';' | '|' | '&' | '(' | '<' | '>')) =>
                        {
                            break;
                        }
                        '\\' if !header_single => {
                            chars.next();
                            source.push(header_ch);
                            if let Some(&escaped) = chars.peek() {
                                chars.next();
                                source.push(escaped);
                                if escaped != '\n' {
                                    delimiter.push(escaped);
                                }
                            }
                            continue;
                        }
                        _ => delimiter.push(header_ch),
                    }
                    chars.next();
                    source.push(header_ch);
                }
                if !delimiter.is_empty() {
                    let mut body_line = String::new();
                    for body_ch in chars.by_ref() {
                        // GNU make_cmd.c:605-611 (PST_EOFTOKEN): a heredoc
                        // body line that starts with the delimiter and
                        // carries the eof token `)` later on ends the
                        // document as if it hit EOF; the `)` is pushed back
                        // to the parser input, where it closes the command
                        // substitution. A `)` inside an ordinary body line
                        // is data (`x=$(cat <<EOF` + `this paren ) ...`),
                        // while `EOF)` both ends the document and closes
                        // the substitution. Text between the delimiter and
                        // the `)` stays in the collected source the way
                        // GNU's ungets feeds it back to the comsub parser.
                        if body_ch == ')'
                            && (if strip_tabs {
                                body_line.trim_start_matches('\t')
                            } else {
                                body_line.as_str()
                            })
                            .starts_with(delimiter.as_str())
                        {
                            closed = true;
                            break;
                        }
                        source.push(body_ch);
                        if body_ch == '\n' {
                            // `<<-` strips leading tabs on the terminator
                            // line the same way the `)` check above does.
                            let terminator = if strip_tabs {
                                body_line.trim_start_matches('\t')
                            } else {
                                body_line.as_str()
                            };
                            if terminator.trim_end() == delimiter {
                                break;
                            }
                            body_line.clear();
                        } else {
                            body_line.push(body_ch);
                        }
                    }
                    if closed {
                        break;
                    }
                }
                // A heredoc terminator ends on its own line, so the next
                // character begins a fresh token.
                token_boundary = true;
                continue;
            }
        }

        // Only its first character is examined below.
        let rest = chars.peek().map(|c| c.to_string()).unwrap_or_default();
        // GNU parse.y alias_expand_token: inside a command substitution
        // body, alias expansion happens while parsing, so an alias for
        // `case` (e.g. `alias switch=case`) is recognized as the `case`
        // reserved word.  collect_command_substitution_source must track
        // case_depth through such aliases so a `)` in a case pattern does
        // not prematurely close the substitution (comsub5.sub: `echo $(
        // switch foo in foo) echo ok 2;; esac )`).  Check the word before
        // update_command_substitution_case_depth clears it.
        let word_for_alias = word.clone();
        let boundary_for_alias = current_word_boundary;
        let alias_case_delta =
            if !single && !double && !word_for_alias.is_empty() && boundary_for_alias {
                if let Some(alias) = aliases.get(&word_for_alias) {
                    match alias.value.split_whitespace().next() {
                        Some("case") => Some(1i32),
                        Some("esac") => Some(-1i32),
                        _ => None,
                    }
                } else {
                    None
                }
            } else {
                None
            };
        update_command_substitution_case_depth_region(
            source_ch,
            single,
            double,
            &mut word,
            &mut case_depth,
            &mut word_boundary,
            &mut current_word_boundary,
            &rest,
            &mut case_in_stage,
            &mut case_pattern_region,
            prev_sig,
        );
        if !single && !double && crate::lexer::esac_prev_token_char(source_ch) {
            prev_sig = Some(source_ch);
        }
        if let Some(delta) = alias_case_delta {
            if delta > 0 {
                case_depth += 1;
                // An alias for `case' starts the same `case WORD in' chain
                // the reserved word does (GNU alias expansion happens at
                // read time, parse.y alias_expand_token).
                case_in_stage = 1;
            } else {
                case_depth = case_depth.saturating_sub(1);
                case_in_stage = 0;
            }
        }
        match source_ch {
            // GNU parse.y:5541-5549 (read_token_word, shellexp branch): `$'`
            // is ONE self-contained ANSI-C quoted unit — parse_matched_pair
            // with P_ALLOWESC lets a backslash escape ANY following
            // character, including the closing `'`. The comsub body extent
            // is decided by that same reader (parse.y:4451 parse_comsub
            // runs yyparse with shell_eof_token = `)`), so in
            // `$(echo foo$'\''bar)` the unit ends at its third quote and
            // the following `)` is the substitution closer (rubash#384).
            // The lexer scanner (skip.rs skip_cmd_subst `$'` arm) already
            // consumes the unit; without the same invariant here `\'`
            // flips plain single-quote state and the closer looks quoted,
            // producing a spurious `unexpected EOF while looking for
            // matching `)'`.
            '$' if !single && !double && chars.peek().copied() == Some('\'') => {
                source.push(source_ch);
                chars.next();
                source.push('\'');
                let mut ansi_escaped = false;
                for ansi_ch in chars.by_ref() {
                    source.push(ansi_ch);
                    if ansi_escaped {
                        ansi_escaped = false;
                        continue;
                    }
                    if ansi_ch == '\\' {
                        ansi_escaped = true;
                    } else if ansi_ch == '\'' {
                        break;
                    }
                }
            }
            '\'' if !double => {
                single = !single;
                token_boundary = false;
                source.push(source_ch);
            }
            '"' if !single => {
                double = !double;
                token_boundary = false;
                source.push(source_ch);
            }
            '(' if !single && !double && case_depth == 0 => {
                depth += 1;
                source.push(source_ch);
            }
            ')' if !single && !double && case_depth == 0 => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    closed = true;
                    break;
                }
                source.push(source_ch);
            }
            ')' if !single && !double => {
                source.push(source_ch);
            }
            _ => source.push(source_ch),
        }
        // Quoted characters are word text handled by the quote arms; the
        // boundary only tracks characters the live tokenizer sees.
        if !single && !double {
            token_boundary = source_ch.is_whitespace()
                || matches!(source_ch, ';' | '&' | '|' | '(' | ')' | '<' | '>');
        }
    }

    // GNU parse.y parse_comsub feeds the collected body to the parser
    // verbatim — a `\"` inside is an escaped-quote token the INNER lexer
    // dequotes at execution time (PST_NOEXPAND keeps the backslash in the
    // token, parse.y:5366-5375). Post-processing the body with
    // unescape_storage_command_substitution_source stripped `\"` to `"`,
    // so the inner parse saw a syntactic quote and dropped it
    // (`$(echo $((x)) | echo "\"q\"")` printed `q` instead of `"q"`).
    (source, closed)
}

mod shape_and_heredoc;

pub(in crate::executor) use shape_and_heredoc::update_command_substitution_case_depth_region;
use shape_and_heredoc::{
    command_contains_current_shell_substitution, command_has_ast_substitution_shape,
    command_is_ast_list_substitution,
};
pub(super) use shape_and_heredoc::{
    command_substitution_contains_here_string, command_substitution_contains_heredoc,
    command_substitution_function_call_is_trivial, command_substitution_status,
    command_substitution_uses_specialized_path, command_substitution_words_contain_here_string,
    expand_here_string_segments_with, finalize_here_string_expansion,
    is_specialized_command_substitution_word,
};
