use super::*;

pub fn unclosed_comsub_eof_shape(
    input: &str,
    extglob_live: bool,
) -> Option<(UnclosedComsubShape, usize)> {
    let chars: Vec<char> = input.chars().collect();
    let mut index = 0usize;
    // (char index of `(`, string-relative open line, opener kind)
    let mut stack: Vec<(usize, usize, OpenerKind)> = Vec::new();
    let mut line = 1usize;
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    // Whether the previously consumed character was backslash-escaped:
    // an escaped `$`, `<`, `>` or pattern operator does not open its
    // construct (GNU: `x=(\$(a))` and `x=(a\!(b))` keep the bare-`(`
    // token error), so the word-internal readings below require the
    // unescaped form.
    let mut prev_escaped = false;
    // GNU read_token (parse.y:3630-3643, word-initial test :3937-3940): `#`
    // introduces a comment only at a token boundary — after start of input,
    // whitespace, or a separator (`;&|()<>`). Without this, quote and paren
    // characters inside comment text corrupt the quote state and the paren
    // stack: `eval ': || $( : # "\n)'` (modernish lib/modernish/adj/fatal.sh
    // FTL_CSCMTQUOT, rubash#282) dies on a fabricated "unexpected EOF while
    // looking for matching `)'" because the in-comment `"' swallowed the
    // newline and the closing `)'.
    let mut token_boundary = true;
    // rubash#3904 (A29): the first metachar token seen at a compound-
    // assignment frame's own level — (frame's `(` char index, token
    // line, token text, matching-suffix state at record time). GNU's
    // token loop fails on that token before EOF is ever classified,
    // but only while the list is still open where the input ends: a
    // list that later closes hands the string back to the real parser,
    // whose own verdict this scan must not pre-empt. The record is
    // therefore held and surfaced at EOF (or yielded to by a bare `(`
    // in the same frame), keyed by the frame's opener index so a
    // closed frame's record can never fire for a later list.
    let mut ansi_single = false;
    let mut compassign_element_start = false;
    let mut compassign_token_error: Option<(usize, usize, String, bool)> = None;
    while index < chars.len() {
        let ch = chars[index];
        if escaped {
            escaped = false;
            if ch == '\n' {
                line += 1;
            }
            // A backslash-quoted character is word text (read_token_word:
            // `\;#' keeps `#' mid-word), so it never ends a token.
            token_boundary = false;
            prev_escaped = true;
            compassign_element_start = false;
            index += 1;
            continue;
        }
        if ansi_single {
            if ch == '\\' {
                escaped = true;
            } else if ch == '\'' {
                ansi_single = false;
            } else if ch == '\n' {
                line += 1;
            }
            prev_escaped = false;
            compassign_element_start = false;
            index += 1;
            continue;
        }
        if single {
            if ch == '\'' {
                single = false;
            } else if ch == '\n' {
                line += 1;
            }
            prev_escaped = false;
            compassign_element_start = false;
            index += 1;
            continue;
        }
        if double {
            if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                double = false;
            } else if ch == '\n' {
                line += 1;
            } else if ch == '`' {
                // rubash#3664: a backquote inside double quotes opens a
                // command substitution whose body is a unit — GNU
                // read_token_word hands it to parse_matched_pair
                // (parse.y:5419-5440) and string_extract_double_quoted
                // runs in backquote mode (subst.c:925-932), so the
                // body's `"` bytes neither close the enclosing quote
                // nor toggle this scan's state. Skip the unit whole,
                // with the same backslash walk the unquoted backquote
                // arm below performs; without this, the body's first
                // `"` closed the quote here and a quoted `(` in the
                // body (`"`: "("`"`) landed on the paren stack as a
                // bare opener, fabricating a token error at EOF. An
                // unterminated unit consumes the rest of the input;
                // the still-open quote is the close-char scan's
                // verdict, not this scan's.
                index += 1;
                while index < chars.len() {
                    match chars[index] {
                        '\\' => index += 1,
                        '`' => break,
                        '\n' => line += 1,
                        _ => {}
                    }
                    index += 1;
                }
            }
            prev_escaped = false;
            compassign_element_start = false;
            index += 1;
            continue;
        }
        match ch {
            '\\' => escaped = true,
            '\'' => {
                if !prev_escaped && index > 0 && chars[index - 1] == '$' {
                    ansi_single = true;
                } else {
                    single = true;
                }
            }
            '"' => double = true,
            '\n' => line += 1,
            '[' if compassign_element_start
                && matches!(stack.last().map(|e| e.2), Some(OpenerKind::Compassign)) =>
            {
                let mut sub_idx = index + 1;
                let mut sub_line = line;
                let mut sub_depth = 1usize;
                let mut sub_single = false;
                let mut sub_double = false;
                let mut sub_escaped = false;
                let mut closed_at = None;
                while sub_idx < chars.len() {
                    let sc = chars[sub_idx];
                    if sub_escaped {
                        sub_escaped = false;
                        if sc == '\n' {
                            sub_line += 1;
                        }
                        sub_idx += 1;
                        continue;
                    }
                    if sub_single {
                        if sc == '\'' {
                            sub_single = false;
                        } else if sc == '\n' {
                            sub_line += 1;
                        }
                        sub_idx += 1;
                        continue;
                    }
                    if sub_double {
                        if sc == '\\' {
                            sub_escaped = true;
                        } else if sc == '"' {
                            sub_double = false;
                        } else if sc == '\n' {
                            sub_line += 1;
                        }
                        sub_idx += 1;
                        continue;
                    }
                    match sc {
                        '\\' => sub_escaped = true,
                        '\'' => sub_single = true,
                        '"' => sub_double = true,
                        '\n' => sub_line += 1,
                        '[' => sub_depth += 1,
                        ']' => {
                            sub_depth -= 1;
                            if sub_depth == 0 {
                                closed_at = Some((sub_idx, sub_line));
                                break;
                            }
                        }
                        _ => {}
                    }
                    sub_idx += 1;
                }
                if let Some((close_idx, close_line)) = closed_at {
                    index = close_idx + 1;
                    line = close_line;
                    prev_escaped = false;
                    token_boundary = false;
                    compassign_element_start = false;
                    continue;
                }
            }
            '#' if token_boundary => {
                // parse.y read_token -> parse_comment: a word-initial `#'
                // comments out the rest of the physical line. Comment text —
                // quotes and parens included — is discarded; the terminating
                // newline is left for the main loop so the line counter stays
                // GNU-exact.
                while index + 1 < chars.len() && chars[index + 1] != '\n' {
                    index += 1;
                }
                prev_escaped = false;
                index += 1;
                continue;
            }
            '`' => {
                // Old-style comsub: skip its balanced body.
                index += 1;
                while index < chars.len() {
                    match chars[index] {
                        '\\' => index += 1,
                        '`' => break,
                        '\n' => line += 1,
                        _ => {}
                    }
                    index += 1;
                }
            }
            '(' => {
                let prev = if index > 0 {
                    Some(chars[index - 1])
                } else {
                    None
                };
                let top = stack.last().map(|e| e.2);
                // Word-internal openers are not paren TOKENS:
                // read_token_word consumes them into the word being
                // read — `$(` (and the `$((` digraph) as a substitution,
                // `<(`/`>(` as a process substitution, and, under the
                // live extglob gate, a pattern operator's `(` as the
                // group's matched pair (parse.y:5466). This holds
                // inside a compound-assignment list (PST_COMPASSIGN)
                // exactly as elsewhere: only a BARE `(` there is the
                // parse.y:7173-7179 token error (`x=((`), so the
                // word-internal readings are tested before it
                // (rubash#2876). An escaped opener char opens nothing
                // (GNU keeps the token error for `x=(\$(a))`).
                let extglob_group = extglob_live
                    && !prev_escaped
                    && matches!(prev, Some('@' | '*' | '+' | '?' | '!'));
                if matches!(top, Some(OpenerKind::Compassign))
                    && !extglob_group
                    && !(!prev_escaped && matches!(prev, Some('$' | '<' | '>')))
                {
                    // rubash#3904 (A29): an earlier metachar token at
                    // this same list level is the loop's first bad
                    // token — read_token returns it before this `(` —
                    // so it, not the paren, owns the report
                    // (`v=(a; (echo` names `;').
                    if let Some((_, token_line, token, in_comsub)) =
                        compassign_token_error.as_ref().filter(|(frame_idx, ..)| {
                            stack.last().is_some_and(|&(idx, _, _)| idx == *frame_idx)
                        })
                    {
                        let open_line = stack.first().map_or(*token_line, |&(_, open, _)| open);
                        return Some((
                            UnclosedComsubShape::CompassignTokenError {
                                line: *token_line,
                                token: token.clone(),
                                in_comsub: *in_comsub,
                            },
                            open_line,
                        ));
                    }
                    let open_line = stack.first().map_or(line, |&(_, open, _)| open);
                    return Some((
                        UnclosedComsubShape::CompassignTokenError {
                            line,
                            token: "(".to_string(),
                            in_comsub: compassign_matching_suffix(&chars, &stack),
                        },
                        open_line,
                    ));
                }
                let kind = match top {
                    // Inside an extglob group every further `(` is
                    // depth in the same matched pair; a `$(` still
                    // opens its own substitution frame.
                    Some(OpenerKind::ExtglobGroup) if prev != Some('$') => OpenerKind::ExtglobGroup,
                    // Inside a `${` body a bare `(` is paren depth in
                    // the body text; a `$(` opens a substitution.
                    Some(OpenerKind::Brace) | Some(OpenerKind::BraceParen) if prev != Some('$') => {
                        OpenerKind::BraceParen
                    }
                    _ if extglob_group
                        && matches!(
                            top,
                            Some(OpenerKind::Compassign) | Some(OpenerKind::ExtglobGroup)
                        ) =>
                    {
                        OpenerKind::ExtglobGroup
                    }
                    _ => match prev {
                        Some('$') => OpenerKind::Comsub,
                        Some('=')
                            if crate::lexer::continuation::nested_compassign_opener(
                                &chars, index,
                            ) =>
                        {
                            OpenerKind::Compassign
                        }
                        _ => OpenerKind::Plain,
                    },
                };
                stack.push((index, line, kind));
            }
            ')' => {
                // A `)` in the text of a `${` body (not closing a
                // paren depth inside it) is literal word text, not a
                // frame close: `${y:-a)b}` keeps its `)'.
                if !matches!(stack.last().map(|e| e.2), Some(OpenerKind::Brace)) {
                    if let Some((popped_idx, _, popped_kind)) = stack.pop() {
                        if popped_kind == OpenerKind::Compassign
                            && compassign_token_error
                                .as_ref()
                                .is_some_and(|(frame_idx, ..)| *frame_idx == popped_idx)
                        {
                            compassign_token_error = None;
                        }
                    }
                }
            }
            ';' | '&' | '|' | '<' | '>' => {
                // rubash#3904 (A29): a metachar at a compound-
                // assignment frame's own level is a token read_token
                // returns to parse_compound_assignment's loop, which
                // yyerrors on it (parse.y:7141-7159) — the token text
                // is error_token_from_token's (parse.y:6783-6830),
                // digraphs included, and an fd redirect names its
                // IO_NUMBER. Record the FIRST one against its frame;
                // it surfaces only if the frame is still open at EOF
                // (see the record's declaration). `<(`/`>(` are
                // process substitutions — word-internal, consumed by
                // the `(` arm — and `<<` is the heredoc family, whose
                // inputs this scan's callers never admit.
                if compassign_token_error.is_none() {
                    if let Some(&(frame_idx, _, OpenerKind::Compassign)) = stack.last() {
                        let next = chars.get(index + 1);
                        let token: Option<String> = match ch {
                            ';' => Some(
                                match (next, chars.get(index + 2)) {
                                    (Some(';'), Some('&')) => ";;&",
                                    (Some(';'), _) => ";;",
                                    (Some('&'), _) => ";&",
                                    _ => ";",
                                }
                                .to_string(),
                            ),
                            '&' => Some(if next == Some(&'&') { "&&" } else { "&" }.to_string()),
                            '|' => Some(
                                match next {
                                    Some('&') => "|&",
                                    Some('|') => "||",
                                    _ => "|",
                                }
                                .to_string(),
                            ),
                            '<' | '>' => {
                                if next == Some(&'(') || (ch == '<' && next == Some(&'<')) {
                                    None
                                } else if let Some(digits) = io_number_token(&chars, index) {
                                    Some(digits)
                                } else {
                                    Some(
                                        match (ch, next) {
                                            ('>', Some('>')) => ">>",
                                            ('>', Some('|')) => ">|",
                                            ('>', Some('&')) => ">&",
                                            ('<', Some('>')) => "<>",
                                            ('<', Some('&')) => "<&",
                                            ('<', _) => "<",
                                            _ => ">",
                                        }
                                        .to_string(),
                                    )
                                }
                            }
                            _ => None,
                        };
                        if let Some(token) = token {
                            compassign_token_error = Some((
                                frame_idx,
                                line,
                                token,
                                compassign_matching_suffix(&chars, &stack),
                            ));
                        }
                    }
                }
            }
            '{' => {
                // An unescaped `${` opens a parameter-expansion body
                // (parse_matched_pair): parens inside it are word
                // text. Modeled only where this scan tracks
                // word-internal constructs — directly inside a
                // compound-assignment list or one of its matched
                // groups — so main-level brace classification is
                // untouched.
                let top = stack.last().map(|e| e.2);
                if !prev_escaped
                    && matches!(chars.get(index.wrapping_sub(1)), Some('$'))
                    && matches!(
                        top,
                        Some(OpenerKind::Compassign)
                            | Some(OpenerKind::ExtglobGroup)
                            | Some(OpenerKind::Brace)
                            | Some(OpenerKind::BraceParen)
                    )
                {
                    stack.push((index, line, OpenerKind::Brace));
                }
            }
            '}' => {
                // Close the innermost modeled `${` body: paren-depth
                // frames belonging to the body go with it (GNU:
                // `${y:-(a}` ends at the `}'), but a substitution or
                // other construct frame above the body means the `}`
                // is that construct's text (`${y:-$(echo hi}` is
                // still waiting for the substitution's `)').
                if let Some(pos) = stack.iter().rposition(|e| e.2 == OpenerKind::Brace) {
                    if stack[pos + 1..]
                        .iter()
                        .all(|e| e.2 == OpenerKind::BraceParen)
                    {
                        stack.truncate(pos);
                    }
                }
            }
            _ => {}
        }
        prev_escaped = false;
        compassign_element_start =
            matches!(stack.last().map(|e| e.2), Some(OpenerKind::Compassign))
                && (ch.is_whitespace()
                    || (ch == '(' && stack.last().is_some_and(|&(idx, _, _)| idx == index)));
        token_boundary =
            ch.is_whitespace() || matches!(ch, ';' | '&' | '|' | '(' | ')' | '<' | '>');
        index += 1;
    }
    // rubash#3904 (A29): a metachar token recorded at a compound-
    // assignment frame's own level owns the report when that frame is
    // still open at EOF — GNU's token loop (parse.y:7141-7159) fails
    // on the token before EOF is ever classified, so this precedes
    // every EOF verdict below, including the compound-assignment
    // deferral.
    if let Some((frame_idx, token_line, token, in_comsub)) = &compassign_token_error {
        if stack
            .iter()
            .any(|&(idx, _, kind)| idx == *frame_idx && kind == OpenerKind::Compassign)
        {
            let open_line = stack.first().map_or(*token_line, |&(_, open, _)| open);
            return Some((
                UnclosedComsubShape::CompassignTokenError {
                    line: *token_line,
                    token: token.clone(),
                    in_comsub: *in_comsub,
                },
                open_line,
            ));
        }
    }
    let &(open_idx, open_line, open_kind) = stack.last()?;
    let newlines = input.matches('\n').count();
    // rubash#3405: a dangling redirect inside the innermost unclosed
    // comsub's body is a token error in the body's own yyparse, which
    // GNU reaches before any EOF classification — it preempts the
    // ComsubEof tail below and, when it sits earlier in the text than
    // an invalid-position paren, that paren's error too.
    let dangling_redirect = comsub_body_dangling_redirect(&chars, &stack);

    // `x=(` is the compound-assignment EOF family — its own report/exit
    // rules live in the generic close-char scan. The same deferral
    // covers a construct left open inside the list (an extglob group
    // or a `${` body): the unclosed tail belongs to that same family.
    if matches!(
        open_kind,
        OpenerKind::Compassign
            | OpenerKind::ExtglobGroup
            | OpenerKind::Brace
            | OpenerKind::BraceParen
    ) {
        return None;
    }

    // The first `(` that does not open in command position is where the
    // grammar fails: after a complete word it is shifted as a possible
    // function-definition paren and the NEXT token becomes the yacc error
    // (`echo (` -> `newline', `echo ((` -> `(', `echo (hi` -> `hi'). This
    // check precedes the arithmetic exemption: `echo ((` is this class
    // (GNU probe p16), while `(( `/`$(( ` in command position are not.
    // A command-position `((` dparen root parses its body as ARITHMETIC
    // (parse.y:3726-3733 read_token → parse_dparen → parse_arith_cmd), so
    // every nested `(` in that body is arithmetic grouping — never a yacc
    // token error. An unterminated body reports the P_ARITH EOF wording
    // through the generic close-char scan exactly like the bare `((1+2`
    // root; classifying an inner `1+(` as a token error broke the q1
    // family (`((1+(2` printed `unexpected token `2'' instead of
    // `unexpected EOF while looking for matching `)'', issue #516
    // follow-up). `echo ((` has no command-position root and keeps the
    // token-error class.
    if let Some(&(root_idx, root_line, root_kind)) = stack.first() {
        if root_kind == OpenerKind::Plain
            && (opens_in_command_position(&chars, root_idx) || arith_for_pair_at(&chars, root_idx))
            && chars.get(root_idx + 1) == Some(&'(')
        {
            // rubash#2780: the arithmetic-`for' root is the one dparen
            // root whose EOF report the generic close-char scan gets
            // wrong: its word machine does not carry `for' as a
            // command-position keyword, so no frame is pushed for the
            // pair and the scan's verdict reports the EOF line. GNU's
            // header read is parse_arith_cmd's parse_matched_pair
            // (parse.y:4957), whose EOF report names the pair's
            // start_lineno (parse.y:3908-3915) like every matched pair —
            // classify it here, where the pair is recognized. The pair's
            // interior is that one scan in GNU, so no token-error class
            // below can preempt it. A command-position `((` root keeps
            // the deferral: the generic scan reports it correctly.
            if arith_for_pair_at(&chars, root_idx) {
                return Some((UnclosedComsubShape::ArithEof { line: root_line }, root_line));
            }
            return None;
        }
    }
    let invalid = stack
        .iter()
        .enumerate()
        .find(|&(pos, &(idx, _, kind))| {
            kind == OpenerKind::Plain
                && !opens_in_command_position(&chars, idx)
                && !arith_internal_frame(&stack, pos, &chars)
                // The arithmetic-`for' header pair (`for ((...`) is a
                // grammar opener, not a word-paren: neither of its two
                // frames is the #516 token error (rubash#2749 —
                // `for ((i=0;i<3;i++' at EOF is the matched-pair EOF
                // report, not `syntax error near unexpected token `('').
                && !arith_for_pair_at(&chars, idx)
                && !(idx > 0
                    && chars.get(idx - 1) == Some(&'(')
                    && arith_for_pair_at(&chars, idx - 1))
        })
        .map(|(_, &(idx, line, _))| (idx, line));
    if let Some((dangling_idx, dangling_line)) = dangling_redirect {
        let preempts_paren = invalid.as_ref().is_none_or(|&(idx, _)| dangling_idx < idx);
        if preempts_paren {
            return Some((
                UnclosedComsubShape::ComsubBodyTokenError {
                    line: dangling_line,
                    token: "newline".to_string(),
                },
                dangling_line,
            ));
        }
    }
    if let Some((idx, line)) = invalid {
        let inside_comsub = stack
            .iter()
            .any(|&(enc_idx, _, kind)| enc_idx < idx && kind == OpenerKind::Comsub);
        let token = if inside_comsub {
            token_after_paren(&chars, idx)
        } else {
            main_level_paren_token_name(&chars, idx)
        };
        return if inside_comsub {
            Some((
                UnclosedComsubShape::ComsubBodyTokenError { line, token },
                line,
            ))
        } else {
            Some((
                UnclosedComsubShape::MainLevelTokenError { line, token },
                line,
            ))
        };
    }

    // `(( `/`$(( ` arithmetic roots: matched-pair constructs with their
    // own report/exit rules — leave them to the generic close-char scan
    // (GNU probes p27/p28: both report at the OPEN line, which is the
    // generic path's behavior).
    if open_idx > 0 && chars[open_idx - 1] == '(' {
        return None;
    }
    // rubash#2342: the same `$((` arithmetic root with every inner paren
    // already closed — only the `$` frame of the digraph is left on the
    // stack (e.g. `$(( (2))`). Contiguous `$((` IS the arithmetic opener
    // in GNU's lexer; the comsub+subshell reading requires `$( (` with a
    // space, whose frame is followed by a blank and stays a ComsubEof.
    // This frame is therefore not a ComsubEof either: defer to the
    // generic close-char scan, which reports the arithmetic construct
    // at its open line (GNU parse.y:3912 start_lineno) instead of the
    // comsub EOF line.
    if open_kind == OpenerKind::Comsub && chars.get(open_idx + 1) == Some(&'(') {
        return None;
    }
    // rubash#2342, nested case: the same `$((` arithmetic root with
    // grouping parens still open inside it (e.g. `$(( (echo`). GNU
    // never reads the digraph as comsub+subshell at all: parse_comsub
    // peeks the second `(` and hands the whole construct to the
    // arithmetic matched-pair scan (parse.y:4463-4470, POSIX interp
    // 217 — arithmetic has precedence), inside which every further
    // `(` is a grouping count, and that scan's EOF reports its
    // start_lineno — the arithmetic open line (parse.y:3908-3915).
    // So when a `$((` digraph frame is on the stack and every frame
    // above it is a plain paren, the unclosed tail is that one
    // arithmetic scan, not a comsub: report the digraph's open line
    // (ArithEof). A comsub or compassign frame above the digraph is
    // a genuinely nested construct and keeps the classification
    // below.
    if let Some(digraph_pos) = stack
        .iter()
        .position(|&(idx, _, kind)| kind == OpenerKind::Comsub && chars.get(idx + 1) == Some(&'('))
    {
        if stack[digraph_pos + 1..]
            .iter()
            .all(|&(_, _, kind)| kind == OpenerKind::Plain)
        {
            let (_, digraph_line, _) = stack[digraph_pos];
            return Some((
                UnclosedComsubShape::ArithEof { line: digraph_line },
                digraph_line,
            ));
        }
    }

    // EOF shapes. A comsub anywhere in the enclosing chain keeps the
    // comsub EOF wording (probe m8: `$( (` is a matched-pair EOF inside the
    // comsub's own yyparse, shell_eof_token == ')').
    let any_comsub = stack.iter().any(|&(_, _, kind)| kind == OpenerKind::Comsub);
    if any_comsub {
        if let Some((_, dangling_line)) = dangling_redirect {
            return Some((
                UnclosedComsubShape::ComsubBodyTokenError {
                    line: dangling_line,
                    token: "newline".to_string(),
                },
                dangling_line,
            ));
        }
        return Some((
            UnclosedComsubShape::ComsubEof { line: newlines + 1 },
            open_line,
        ));
    }
    // Plain subshell at the main level: the bash-5.3 compoundcmd EOF report.
    Some((
        UnclosedComsubShape::PlainSubshellEof {
            line: newlines + 1,
            open_line,
        },
        open_line,
    ))
}
