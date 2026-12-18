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

        let rest = chars.clone().collect::<String>();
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

pub(super) fn command_substitution_status(result: Result<(), ExecuteError>, exit_code: i32) -> i32 {
    match result {
        Ok(()) => exit_code,
        Err(ExecuteError::Return(status)) => status,
        Err(ExecuteError::ExitCode(status)) | Err(ExecuteError::ExpansionFailure(status)) => status,
        Err(_) => 1,
    }
}

fn command_has_ast_substitution_shape(command: &CommandNode) -> bool {
    command.and_or_list.is_some()
        || command.inverted_command.is_some()
        || command.background_command.is_some()
        || command_has_here_string_substitution(command)
        || command_has_compound_substitution(command)
}

fn command_has_compound_substitution(command: &CommandNode) -> bool {
    command.pipeline_command.as_ref().is_some_and(|pipeline| {
        pipeline
            .stages
            .iter()
            .any(command_has_compound_substitution)
    }) || command
        .and_or_list
        .as_ref()
        .is_some_and(|list| list.commands.iter().any(command_has_compound_substitution))
        || command
            .inverted_command
            .as_ref()
            .is_some_and(|inverted| command_has_compound_substitution(&inverted.command))
        || command
            .time_command
            .as_ref()
            .is_some_and(|time| command_has_compound_substitution(&time.command))
        || command.for_command.is_some()
        || command.if_command.is_some()
        || command.loop_command.is_some()
        || command.select_command.is_some()
        || command.case_command.is_some()
        || command.coproc_command.is_some()
        || command.subshell_command.is_some()
        || command.brace_group.is_some()
        || command.arithmetic_command.is_some()
        || command.conditional_command.is_some()
}

fn command_contains_current_shell_substitution(command: &CommandNode) -> bool {
    command
        .words
        .iter()
        .any(|word| word_contains_current_shell_command_substitution(word))
}

fn command_has_here_string_substitution(command: &CommandNode) -> bool {
    command.here_string.is_some()
        || command
            .heredoc_redirects
            .iter()
            .any(|redirect| redirect.here_string)
        || command.pipeline_command.as_ref().is_some_and(|pipeline| {
            pipeline
                .stages
                .iter()
                .any(command_has_here_string_substitution)
        })
        || command.and_or_list.as_ref().is_some_and(|list| {
            list.commands
                .iter()
                .any(command_has_here_string_substitution)
        })
        || command
            .inverted_command
            .as_ref()
            .is_some_and(|inverted| command_has_here_string_substitution(&inverted.command))
        || command
            .time_command
            .as_ref()
            .is_some_and(|time| command_has_here_string_substitution(&time.command))
}

fn command_is_ast_list_substitution(command: &CommandNode) -> bool {
    if !command_has_simple_substitution_shape(command) {
        return false;
    }
    if !command.assignments.is_empty() {
        return true;
    }
    matches!(
        command.words.first().map(String::as_str),
        Some("echo" | "printf" | "true" | "false" | ":" | "pwd")
    )
}

fn command_has_simple_substitution_shape(command: &CommandNode) -> bool {
    command.pipeline_command.is_none()
        && command.and_or_list.is_none()
        && command.inverted_command.is_none()
        && command.background_command.is_none()
        && command.time_command.is_none()
        && command.for_command.is_none()
        && command.if_command.is_none()
        && command.loop_command.is_none()
        && command.select_command.is_none()
        && command.case_command.is_none()
        && command.coproc_command.is_none()
        && command.subshell_command.is_none()
        && command.brace_group.is_none()
        && command.arithmetic_command.is_none()
        && command.conditional_command.is_none()
}

pub(super) fn command_substitution_uses_specialized_path(
    _executor: &Executor,
    source: &str,
    words: &[String],
) -> bool {
    command_substitution_contains_heredoc(source)
        || (words.iter().any(|word| word == "|")
            && !command_substitution_contains_here_string(source))
        || words.first().map(String::as_str) == Some("time")
        // rubash#375 second cut: shape-only cd/pwd admission. The helper
        // returns Some for every body passing its shape gate (both failure
        // arms yield Some(String::new())), so the old full probe — a whole
        // expand_word + CreateFileW/GetFinalPathNameByHandleW round trip whose
        // result was discarded before the real expansion paid it again — is
        // equivalent to the shared shape predicate. See
        // command_substitution_cd_pwd_shape for the pinned equivalence.
        || crate::executor::command_substitution::command_substitution_cd_pwd_shape(source)
            .is_some()
}

pub(super) fn command_substitution_words_contain_here_string(words: &[String]) -> bool {
    words
        .iter()
        .any(|word| word == "<<<" || word.ends_with("<<<"))
}

/// Whitelist admission for the word-level function-call substitution
/// shortcut. GNU subst.c:7143 command_substitute hands the body to
/// parse_and_execute unconditionally; the shortcut is equivalent only when
/// `split_shell_words` reproduces the real token stream exactly — every
/// character is plain word text or inline whitespace, so no quote is
/// stripped (a stripped quote also erases field-split/glob suppression:
/// `$(f "$x")` split `$x` into three args, issue #116), no escape produces
/// a carrier, no `$`/backtick expands, no `*`/`?`/`~`/`[...]` pattern or
/// redirection/operator character needs the lexer, and no `""` empty word
/// is dropped. `source` is the raw body; `words` are the post-alias split
/// words, checked too because alias expansion can inject characters the
/// source never contained.
pub(super) fn command_substitution_function_call_is_trivial(
    source: &str,
    words: &[String],
) -> bool {
    fn plain_char(ch: char) -> bool {
        ch.is_ascii_alphanumeric()
            || matches!(
                ch,
                '_' | '-' | '.' | ',' | '/' | ':' | '=' | '+' | '%' | '@'
            )
    }
    source
        .chars()
        .all(|ch| ch == ' ' || ch == '\t' || plain_char(ch))
        && words
            .iter()
            .all(|word| !word.is_empty() && word.chars().all(plain_char))
}

/// Builtin commands whose command-substitution output is produced by the
/// non-mut special-case dispatch in `expand_command_substitution` (echo,
/// printf, cat, basename, ...). Routing these through that path keeps nested
/// `"$(...)"` argument quote handling consistent with Bash.
pub(super) fn is_specialized_command_substitution_word(words: &[String]) -> bool {
    matches!(
        words.first().map(String::as_str),
        Some(
            "echo"
                | "printf"
                | "cat"
                | "basename"
                | "umask"
                | "ulimit"
                | "pwd"
                | "type"
                | "kill"
                | "trap"
                | "mktemp"
                | "set"
                | "export"
                | "true"
                | ":"
        )
    )
}

pub(super) fn command_substitution_contains_here_string(source: &str) -> bool {
    let mut chars = source.chars().peekable();
    let mut single = false;
    let mut double = false;
    let mut escaped = false;

    while let Some(ch) = chars.next() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' && !single {
            escaped = true;
            continue;
        }
        match ch {
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '<' if !single && !double && chars.peek().copied() == Some('<') => {
                chars.next();
                if chars.peek().copied() == Some('<') {
                    return true;
                }
            }
            _ => {}
        }
    }

    false
}

pub(super) fn command_substitution_contains_heredoc(source: &str) -> bool {
    let mut chars = source.chars().peekable();
    let mut single = false;
    let mut double = false;
    let mut escaped = false;

    while let Some(ch) = chars.next() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' && !single {
            escaped = true;
            continue;
        }
        match ch {
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            '<' if !single && !double && chars.peek().copied() == Some('<') => {
                chars.next();
                if chars.peek().copied() == Some('<') {
                    chars.next();
                    continue;
                }
                return true;
            }
            _ => {}
        }
    }

    false
}
/// GNU parse.y:3177-3186 CHECK_FOR_RESERVED_WORD + parser.h:29 PST_CASEPAT
/// port (rubash#380): inside a case pattern list, a reserved-word-looking
/// word is a PATTERN, not the keyword — `$(case y in (b|case) echo x;; esac)`
/// must not count the pattern-position `case` and lose the closing `)`.
/// Region armed at the case's `in` (parse.y:3379/3396 set PST_CASEPAT),
/// re-armed at the `;;`/`;&`/`;;&` clause terminators (parse.y:3710/3759),
/// disarmed at the `)` that closes a pattern list (parse.y:3787-3788) and
/// at a recognized `esac` (parse.y:3186). A single `;` inside a clause body
/// does NOT re-arm it — GNU accepts a nested `case` there (probe 2026-10-02:
/// `$(case b in (b) :; case b in (b) echo IN;; esac;; esac)` prints IN).
// wide flat parameter list mirrors the upstream bash call shape
#[allow(clippy::too_many_arguments)]
pub(in crate::executor) fn update_command_substitution_case_depth_region(
    ch: char,
    single: bool,
    double: bool,
    word: &mut String,
    case_depth: &mut usize,
    word_boundary: &mut bool,
    current_word_boundary: &mut bool,
    rest: &str,
    case_in_stage: &mut u8,
    case_pattern_region: &mut bool,
    prev_sig: Option<char>,
) {
    if single || double {
        word.clear();
        *word_boundary = false;
        return;
    }

    // rubash#4442: `$`, `{` and `}` are word-internal punctuation:
    // a case subject such as `${A}${B}` or `$x$y` is ONE word in
    // GNU grammar, however many expansion segments it contains.
    // Feeding these chars through the completion path below
    // completes one "word" per segment, and the second completion
    // (stage already 2) zeroes the stage before `in` arrives --
    // `in` is then never recognized, the pattern region never
    // arms, and the pattern's `)` is misread as the end of the
    // command substitution, leaving the clause's `;;` outside it
    // (syntax error near unexpected token `;;').
    if matches!(ch, '$' | '{' | '}') {
        if word.is_empty() {
            *current_word_boundary = *word_boundary;
        }
        word.push('\u{1}');
        return;
    }

    if ch == '_' || ch.is_ascii_alphanumeric() {
        if word.is_empty() {
            *current_word_boundary = *word_boundary;
        }
        word.push(ch);
        return;
    }

    if word.is_empty() {
        if *case_depth > 0 {
            if ch == ')' && *case_pattern_region {
                // parse.y:3787-3788: `)` closes the pattern list, the
                // clause body begins (reserved words live again).
                *case_pattern_region = false;
            } else if ch == ';' && (rest.starts_with(';') || rest.starts_with('&')) {
                // parse.y:3710/3759: `;;`, `;&` and `;;&` end the clause
                // body — the next pattern list begins.
                *case_pattern_region = true;
            }
            if *case_pattern_region && *case_in_stage == 3 && matches!(ch, '(' | '|') {
                // A `(` pattern-list opener (parse.y:3183's phantom Posix
                // rule 4: `esac` directly after `(` is a pattern too) or a
                // `|` pattern separator ends the directly-after-`in` window
                // in which an `esac` closes an empty case (parse.y:3433-
                // 3441 needs last_read_token == IN). Demote the stage so
                // the empty-case arm cannot fire for `(esac)`.
                *case_in_stage = 4;
            }
        }
        if command_substitution_separator_allows_reserved_word(ch) {
            *word_boundary = true;
        } else if !ch.is_whitespace() {
            *word_boundary = false;
        }
        return;
    }

    // The word completing while `case' awaits its subject IS the subject
    // (stage 1 -> 2); specific arms below may then rewrite the stage. See
    // the stage-tracker comment on the skip.rs twin for the GNU citations
    // (special_case_tokens parse.y:3369-3386 + 3433-3441, rubash#284).
    let completing_after_case = *case_in_stage == 1;
    if completing_after_case {
        *case_in_stage = 2;
    }

    // parse.y:3177: inside PST_CASEPAT only ESAC may still be the keyword.
    let in_pattern_region = *case_pattern_region;
    let reserved_word_allows_next = match word.as_str() {
        "case" if *current_word_boundary && !in_pattern_region => {
            *case_depth += 1;
            *case_in_stage = 1;
            *case_pattern_region = false;
            false
        }
        "in" if *case_in_stage == 2 => {
            // GNU special_case_tokens rule 6 (parse.y:3369-3386): this `in'
            // follows the case subject, so it is the IN token even off a
            // reserved-word boundary.
            *case_in_stage = 3;
            // parse.y:3379/3396: the IN of a case arms the pattern region.
            *case_pattern_region = true;
            true
        }
        "esac" if *case_in_stage == 3 => {
            // GNU parse.y:3433-3441: `esac' directly after IN is ESAC — the
            // empty case `case WORD in esac' — unconditionally.
            *case_depth = case_depth.saturating_sub(1);
            *case_in_stage = 0;
            *case_pattern_region = false;
            true
        }
        "esac" if *current_word_boundary => {
            // rubash#380 / parse.y:3177-3186 CHECK_FOR_RESERVED_WORD:
            // `esac' is pattern text ONLY when the previous token is `|'
            // (Posix rule 4) or the pattern-list `(' (phantom rule 4) —
            // witnessed by `prev_sig`, the last significant unquoted char
            // fed to this machine. Every other boundary `esac' (after
            // `;;', at a clause-body start) is the ESAC keyword. This
            // replaces the `)`-then-evidence FORWARD lookahead, whose
            // evidence could come from a construct outside the case.
            if matches!(prev_sig, Some('|') | Some('(')) {
                *case_in_stage = 0;
                false
            } else {
                *case_depth = case_depth.saturating_sub(1);
                *case_in_stage = 0;
                *case_pattern_region = false;
                true
            }
        }
        "for" | "select" | "while" | "until" | "then" | "do" | "else" | "elif" | "in" | "fi"
        | "done"
            if *current_word_boundary && !in_pattern_region =>
        {
            *case_in_stage = 0;
            true
        }
        _ => {
            if !completing_after_case && *case_in_stage != 2 {
                *case_in_stage = 0;
            }
            false
        }
    };
    if *case_depth > 0 {
        if ch == ')' && *case_pattern_region {
            *case_pattern_region = false;
        } else if ch == ';' && (rest.starts_with(';') || rest.starts_with('&')) {
            *case_pattern_region = true;
        }
    }
    word.clear();
    *word_boundary =
        reserved_word_allows_next || command_substitution_separator_allows_reserved_word(ch);
}

fn command_substitution_separator_allows_reserved_word(ch: char) -> bool {
    matches!(ch, ';' | '&' | '|' | '(' | ')' | '\n')
}

pub(super) fn finalize_here_string_expansion(expanded: &str) -> String {
    let carrier_decoded = crate::executor::markers::decode_word_position_carriers(expanded);
    let dequoted = crate::executor::markers::dequote_ctlesc_pairs_cow(&carrier_decoded);
    let sentinel_stripped = crate::executor::markers::strip_split_on_spaces_sentinel(&dequoted);
    let ansi_stripped = crate::executor::markers::strip_ansi_c_ifs_guard(&sentinel_stripped);
    let decoded = crate::executor::execution_misc::decode_command_substitution_payload(
        &crate::executor::markers::restore_bare_sentinels(
            &ansi_stripped,
            &[
                (crate::executor::markers::DATA_BACKSLASH, "\\"),
                (crate::executor::markers::PROTECTED_BACKSLASH, "\\"),
            ],
        ),
    );
    crate::executor::execution_misc::decode_stdin_body_enq(&decoded)
}
/// Segment walker for the here-string word: a top-level `'...'` span is
/// literal (GNU subst.c:11882-11886); `$'...'` gets ANSI-C decoding;
/// `"..."` spans and unquoted segments go through the heredoc-mode
/// expansion walker, where a `'` inside double quotes is data (parse.y
/// read_token_word's double-quote scanner never opens single-quote
/// state). Substitution units (`$(...)`, `${...}`, `` `...` ``) own
/// their internal quoting (parse.y parse_matched_pair), so the bare-
/// segment scanner skips them whole instead of reading their quotes as
/// span delimiters.
pub(super) fn expand_here_string_segments_with(
    raw: &str,
    mut expand_segment: impl FnMut(&str, &mut String),
) -> String {
    let chars: Vec<char> = raw.chars().collect();
    let mut output = String::new();
    let mut index = 0usize;

    while index < chars.len() {
        if chars[index] == '$' && matches!(chars.get(index + 1), Some('\'' | '"')) {
            let quote = chars[index + 1];
            if let Some(end) = crate::executor::compound_exec::quoted_case_pattern_end(
                &chars,
                index + 2,
                quote,
                quote == '\'',
            ) {
                let body: String = chars[index + 2..end].iter().collect();
                if quote == '\'' {
                    output.push_str(&crate::executor::parse_helpers::decode_ansi_c_escapes(
                        &body,
                    ));
                } else {
                    expand_segment(&body, &mut output);
                }
                index = end + 1;
                continue;
            } else {
                // Unclosed unit: advance as data rather than spin.
                output.push(chars[index]);
                index += 1;
                continue;
            }
        }

        if chars[index] == '\'' {
            if let Some(end) = crate::executor::compound_exec::quoted_case_pattern_end(
                &chars,
                index + 1,
                '\'',
                false,
            ) {
                output.push_str(&chars[index + 1..end].iter().collect::<String>());
                index = end + 1;
                continue;
            } else {
                output.push(chars[index]);
                index += 1;
                continue;
            }
        }

        if chars[index] == '"' {
            if let Some(end) = crate::executor::compound_exec::quoted_case_pattern_end(
                &chars,
                index + 1,
                '"',
                false,
            ) {
                let body: String = chars[index + 1..end].iter().collect();
                expand_segment(&body, &mut output);
                index = end + 1;
                continue;
            } else {
                output.push(chars[index]);
                index += 1;
                continue;
            }
        }

        let mut pending_start = index;
        while index < chars.len()
            && chars[index] != '\''
            && chars[index] != '"'
            && !(chars[index] == '$' && matches!(chars.get(index + 1), Some('\'' | '"')))
        {
            if chars[index] == '$' && chars.get(index + 1) == Some(&'(') {
                if let Some(close) =
                    crate::lexer::skip_parenthesized_unit_corrected(&chars, index + 1)
                {
                    index = close.min(chars.len());
                    continue;
                }
            }
            if chars[index] == '$' && chars.get(index + 1) == Some(&'{') {
                if let Some(close) =
                    crate::executor::compound_exec::skip_braced_case_pattern_unit(&chars, index + 1)
                {
                    index = close + 1;
                    continue;
                }
            }
            if chars[index] == '`' {
                index += 1;
                while index < chars.len() && chars[index] != '`' {
                    if chars[index] == '\\' && index + 1 < chars.len() {
                        index += 1;
                    }
                    index += 1;
                }
                if index < chars.len() {
                    index += 1;
                }
                continue;
            }
            if chars[index] == '\\' && index + 1 < chars.len() {
                // GNU parse.y:5366-5398 read_token_word: an unquoted
                // backslash quotes exactly the next character, which
                // survives as a quoted literal (got_escaped_character,
                // parse.y:5694-5706). Flush the pending expandable run,
                // then emit the escaped character as data.
                if pending_start < index {
                    let segment: String = chars[pending_start..index].iter().collect();
                    expand_segment(&segment, &mut output);
                }
                output.push(chars[index + 1]);
                index += 2;
                pending_start = index;
                continue;
            }
            index += 1;
        }
        if pending_start < index {
            let segment: String = chars[pending_start..index].iter().collect();
            expand_segment(&segment, &mut output);
        }
    }

    output
}

#[cfg(test)]
mod case_pattern_region_tests {
    use super::update_command_substitution_case_depth_region;

    /// Drive the word machine over `source`, one char per call, and return
    /// the final (case_depth, case_pattern_region).
    fn scan(source: &str) -> (usize, bool) {
        let mut word = String::new();
        let mut case_depth = 0usize;
        let mut word_boundary = true;
        let mut current_word_boundary = true;
        let mut case_in_stage = 0u8;
        let mut region = false;
        // rubash#380: the `esac` previous-token witness — the last
        // significant char fed before the current one.
        let mut prev_sig: Option<char> = None;
        // The machine completes a word only AT a delimiter character, so a
        // source that ends with the bare final word never closes it — append
        // the newline separator a real comsub body's `)` supplies.
        let mut source = source.to_string();
        source.push('\n');
        let chars: Vec<char> = source.chars().collect();
        for (index, ch) in chars.iter().copied().enumerate() {
            let rest: String = chars[index + 1..].iter().collect();
            update_command_substitution_case_depth_region(
                ch,
                false,
                false,
                &mut word,
                &mut case_depth,
                &mut word_boundary,
                &mut current_word_boundary,
                &rest,
                &mut case_in_stage,
                &mut region,
                prev_sig,
            );
            if crate::lexer::esac_prev_token_char(ch) {
                prev_sig = Some(ch);
            }
        }
        (case_depth, region)
    }

    #[test]
    fn pattern_position_case_is_not_the_keyword() {
        // rubash#380: `$(case y in (b|case) echo x;; esac)` — the pattern
        // `case` must not inflate case_depth (GNU parse.y:3177-3186
        // PST_CASEPAT).
        assert_eq!(scan("case y in (b|case) echo x;; esac"), (0, false));
        assert_eq!(scan("case y in (case) echo x;; esac"), (0, false));
        assert_eq!(scan("case y in case) echo x;; esac"), (0, false));
        assert_eq!(scan("case y in b|case) echo x;; esac"), (0, false));
    }

    #[test]
    fn plain_case_clauses_still_count() {
        assert_eq!(scan("case y in (b) echo x;; esac"), (0, false));
        assert_eq!(scan("case y in b) echo x;; esac"), (0, false));
        // Nested case in a clause body stays balanced.
        assert_eq!(
            scan("case y in (b) case q in (c) :;; esac;; esac"),
            (0, false)
        );
    }

    #[test]
    fn empty_case_and_clause_terminators() {
        // `case WORD in esac` closes at the directly-after-in esac
        // (parse.y:3433-3441)...
        assert_eq!(scan("case y in esac"), (0, false));
        // ...but `(esac` is a pattern (phantom rule 4, parse.y:3183) —
        // the count stays open until the real esac.
        assert_eq!(scan("case y in (esac) :;; esac"), (0, false));
        // A clause terminator re-arms the region: a keyword in the NEXT
        // pattern list is a pattern.
        assert_eq!(scan("case y in (a) :;; (case) :;; esac"), (0, false));
        assert_eq!(scan("case y in b) :;; case*|z) :;; esac"), (0, false));
    }

    /// rubash#380 `esac` previous-token rule (parse.y:3177-3186
    /// CHECK_FOR_RESERVED_WORD): `esac' is WORD data only when the
    /// previous token is `|' (Posix rule 4) or the pattern-list `('
    /// (phantom rule 4); every other boundary `esac' — after `;;', at a
    /// clause-body start — is the ESAC keyword. The old
    /// `)`-then-evidence forward lookahead misjudged `;; esac)` whenever
    /// a construct outside the case supplied the evidence (nested comsub
    /// bodies). GNU-verified vs WSL bash 5.3.0.
    #[test]
    fn esac_after_pipe_or_pattern_paren_is_pattern_text() {
        // `a|esac` / `(esac)` / `(case|esac)`: pattern text — the depth
        // only returns at the final keyword `esac`.
        assert_eq!(scan("case b in a|esac) x;; esac"), (0, false));
        assert_eq!(scan("case b in (esac) x;; esac"), (0, false));
        assert_eq!(scan("case y in (case|esac) x;; esac"), (0, false));
        // Word characters of the completing word are NOT the previous
        // token: `(case|esac)` must not read `esac` as following a word.
        assert_eq!(scan("case y in (b|case) x;; esac"), (0, false));
    }

    #[test]
    fn esac_after_clause_separator_is_the_keyword() {
        // After `;;` (region re-armed) the `esac` closes the case.
        assert_eq!(scan("case b in (b) n;; esac"), (0, false));
        // Clause-body start (`x) esac`): PST_CASEPAT is off, the `esac`
        // is the keyword (GNU errors later on the stray `;;` — the depth
        // must return here).
        assert_eq!(scan("case b in x) esac;; esac"), (0, false));
        // The nested-comsub shape from the issue: the inner `;;` before
        // the inner `esac` belongs to the INNER case, not evidence for a
        // forward lookahead.
        assert_eq!(
            scan("case y in (b) echo $(case b in (b) n;; esac);; esac"),
            (0, false)
        );
    }
}
