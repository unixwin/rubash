use crate::executor::markers::DATA_DOLLAR;
pub(in crate::executor) fn split_shell_words(source: &str) -> Vec<String> {
    split_shell_words_with_quote_info(source)
        .into_iter()
        .map(|(word, _)| word)
        .collect()
}

/// Word-splits a command-substitution source, additionally reporting whether
/// each word was wrapped in quotes. Quote state is needed to protect tilde
/// expansion inside quoted command-substitution arguments: `$(printf '%s'
/// "~/repo")` must not expand `~` (Bash keeps quoted `~` literal).
pub(in crate::executor) fn split_shell_words_with_quote_info(source: &str) -> Vec<(String, bool)> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut quote = None;
    let mut word_quoted = false;
    // rubash#2219: a word EXISTS once any segment of it has been seen —
    // a quote pair, an ANSI-C quote, or any pushed character — even when
    // the accumulated text is empty. GNU's lexer produces a word for
    // `""` / `''` / `$''` (parse.y read_token_word: the quoted empty
    // string is a complete word token), and consumers deciding operand
    // presence from this split (the `$(cd X && pwd)` fast path) must see
    // that word: dropping it turned `$(cd "" && pwd)` into the
    // operand-less $HOME move. Push decisions key on this flag, not on
    // `!current.is_empty()`.
    let mut word_started = false;
    let mut backtick = false;
    let mut chars = source.chars().peekable();
    while let Some(ch) = chars.next() {
        if backtick {
            current.push(ch);
            if ch == '\\' {
                if let Some(escaped) = chars.next() {
                    current.push(escaped);
                }
            } else if ch == '`' {
                backtick = false;
            }
            continue;
        }

        // GNU parse.y/quotes.rs quote removal: backslash handling depends on
        // the surrounding quote state. Outside quotes a backslash escapes any
        // character and is removed. Inside double quotes the backslash only
        // retains its special meaning before \, $, `, ", and newline; before
        // other characters it is preserved. Inside single quotes the backslash
        // is literal. Without this, command substitution bodies that bypass
        // the lexer's quote removal (e.g. `$(echo \a)`) keep the backslash
        // where GNU removes it (more-exp.tests:297 `recho \a` -> a).
        if ch == '\\' {
            match quote {
                None => {
                    let Some(escaped) = chars.next() else {
                        current.push(ch);
                        continue;
                    };
                    match escaped {
                        '\\' => current.push(crate::executor::markers::DATA_BACKSLASH),
                        '$' => current.push(DATA_DOLLAR),
                        '`' => current.push(crate::executor::markers::DATA_BACKTICK),
                        '\'' => current.push(crate::executor::markers::DATA_SQUOTE),
                        '"' => current.push(crate::executor::markers::DATA_DQUOTE),
                        '\n' => {}
                        _ => current.push(escaped),
                    }
                    continue;
                }
                Some('"') => match chars.peek().copied() {
                    Some(escaped @ ('\\' | '"' | '$' | '`' | '\n')) => {
                        chars.next();
                        match escaped {
                            '\\' => current.push(crate::executor::markers::DATA_BACKSLASH),
                            '"' => current.push(crate::executor::markers::DATA_DQUOTE),
                            '$' => current.push(DATA_DOLLAR),
                            '`' => current.push(crate::executor::markers::DATA_BACKTICK),
                            '\n' => {}
                            _ => unreachable!(),
                        }
                        continue;
                    }
                    _ => {
                        current.push(ch);
                        continue;
                    }
                },
                _ => {
                    // Inside single quotes: fall through to the match block so
                    // push_single_quoted_shell_word_char converts \ to \x15,
                    // preserving the literal through unescape_remaining_shell_escapes.
                }
            }
        }

        match (ch, quote) {
            ('$', None) if chars.peek().copied() == Some('(') => {
                copy_dollar_paren_word(&mut current, &mut chars);
            }
            // Inside double quotes, `$(...)` is still a command substitution
            // (GNU parse.y `xparse_dolparen`): a `"` inside the nested `$(...)`
            // does NOT close the outer double quote.  Consume the whole
            // `$(...)` as a unit so the outer quote state is preserved.
            ('$', Some('"')) if chars.peek().copied() == Some('(') => {
                copy_dollar_paren_word(&mut current, &mut chars);
            }
            // GNU parse.y: `$'...'` is an ANSI-C quoted word (outside double
            // quotes only). The body is decoded (strtrans.c ansicstr) and the
            // result is literal data, so a `)` inside the quote does NOT close
            // the enclosing command substitution (nquote5.sub:
            // `$(echo a$'\01)'b)` -> `a^A)b`). Handle this before the bare `'`
            // arm so the single quote is not mistaken for an ordinary quote
            // start. Inside double quotes `$'` is literal `$` + `'`, not an
            // ANSI-C quote (bash manual: $'...' is not recognized within
            // double quotes).
            ('$', None) if chars.peek().copied() == Some('\'') => {
                chars.next();
                let mut body = String::new();
                let mut escaped = false;
                for body_ch in chars.by_ref() {
                    if escaped {
                        body.push('\\');
                        body.push(body_ch);
                        escaped = false;
                        continue;
                    }
                    if body_ch == '\\' {
                        escaped = true;
                        continue;
                    }
                    if body_ch == '\'' {
                        break;
                    }
                    body.push(body_ch);
                }
                let decoded = crate::lexer::decode_ansi_c_quoted(&body);
                // Mark the word as quoted: ANSI-C quotes suppress field
                // splitting and tilde expansion like other quotes.
                word_quoted = true;
                // $'' decodes to the empty string but is still a word.
                word_started = true;
                current.push_str(&decoded);
            }
            ('<', None) if chars.peek().copied() == Some('(') => {
                copy_process_substitution_word(&mut current, &mut chars);
            }
            ('`', None) => {
                backtick = true;
                current.push(ch);
            }
            // Inside double quotes, backticks are command substitutions: a `"`
            // inside the backtick body does NOT close the outer double quote.
            ('`', Some('"')) => {
                current.push(ch);
                copy_backtick_word_part(&mut current, &mut chars);
            }
            ('\'' | '"', None) => {
                quote = Some(ch);
                word_quoted = true;
                word_started = true;
            }
            (q, Some(active)) if q == active => quote = None,
            (ch, Some('\'')) => push_single_quoted_shell_word_char(&mut current, ch),
            (' ' | '\t', None) => {
                if word_started || !current.is_empty() {
                    words.push((std::mem::take(&mut current), word_quoted));
                    word_quoted = false;
                    word_started = false;
                }
            }
            _ => current.push(ch),
        }
    }
    if word_started || !current.is_empty() {
        words.push((current, word_quoted));
    }
    words
}

fn copy_dollar_paren_word(
    current: &mut String,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) {
    current.push('$');
    if chars.next() != Some('(') {
        return;
    }
    current.push('(');
    copy_dollar_paren_body(current, chars);
}

/// Copies the body of a `$(...)` command substitution (after the leading `$(
/// has already been consumed and pushed), tracking parenthesis depth, quote
/// state, backticks, and nested `$(...)`.  A `)` inside single or double
/// quotes does NOT count toward the parenthesis depth — this mirrors GNU
/// `extract_command_substitution` (subst.c) and `xparse_dolparen` (parse.y),
/// where the parser tracks quote state independently inside the substitution.
///
/// rubash#3605: the depth counter also has to know the shell structure GNU's
/// reader knows. `parse_comsub` reads the body as fresh input
/// (parse.y:4451), so `case` after `$(` is a command-position reserved word
/// (parse.y:3369-3386 `special_case_tokens`) — feed the skipped `(` to the
/// `case WORD in` machine or `$(case` never arms it. A `)` closing a case
/// pattern list is grammar, not grouping, and `#` at a token boundary
/// comments out the rest of the line (parse.y:3630-3643). Arm-for-arm with
/// `lexer::quotes::copy_dollar_paren_body_raw_cursor`, which runs the same
/// `update_command_substitution_case_depth` tracker.
fn copy_dollar_paren_body(
    current: &mut String,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) {
    let mut depth = 1usize;
    let mut case_depth = 0usize;
    let mut word = String::new();
    let mut word_boundary = true;
    let mut current_word_boundary = true;
    let mut case_in_stage = 0u8;
    let mut case_pattern_region = false;
    // rubash#380: previous significant char fed to the case word machine
    // (the `esac` previous-token witness, parse.y:3181/3183).
    let mut prev_sig: Option<char> = None;
    // Paren depth of a `$(` nested inside the case context
    // (`$(case $(w) in e) ...`): counted in `depth` unconditionally, this
    // only marks how many `)`s the nested substitution owns.
    let mut nested_case_subst = 0usize;
    // parse.y:3630-3643: `#` at a token boundary starts a comment to end of
    // line; its `)` never closes the body.
    let mut token_boundary = true;
    while let Some(ch) = chars.next() {
        current.push(ch);
        if ch == '\\' {
            // A backslash-quoted character is word text, never a reserved
            // word; push the same placeholder the lexer walkers use.
            if let Some(escaped) = chars.next() {
                current.push(escaped);
                word.push('\u{1}');
            }
            token_boundary = false;
            continue;
        }
        if ch == '#' && token_boundary {
            for comment in chars.by_ref() {
                current.push(comment);
                if comment == '\n' {
                    break;
                }
            }
            word.clear();
            word_boundary = true;
            current_word_boundary = true;
            token_boundary = true;
            continue;
        }
        crate::lexer::update_command_substitution_case_depth(
            ch,
            false,
            false,
            &mut word,
            &mut case_depth,
            &mut word_boundary,
            &mut current_word_boundary,
            chars.peek().copied(),
            &mut case_in_stage,
            &mut case_pattern_region,
            prev_sig,
        );
        if crate::lexer::esac_prev_token_char(ch) {
            prev_sig = Some(ch);
        }
        match ch {
            '\'' => {
                copy_quoted_word_part(current, chars, '\'');
                word.clear();
                word_boundary = false;
            }
            '"' => {
                copy_quoted_word_part(current, chars, '"');
                word.clear();
                word_boundary = false;
            }
            '`' => {
                copy_backtick_word_part(current, chars);
                word.clear();
                word_boundary = false;
            }
            '$' if chars.peek().copied() == Some('\'') => {
                // ANSI-C `$'...'` (parse.y:5476-5480 read_token_word ->
                // parse_matched_pair P_ALLOWESC): `\'` is an escaped
                // quote, not the close; a `)` inside is body text. The
                // plain `'` arm would end the region at `\'` and let
                // the following `)` close the substitution.
                chars.next();
                current.push('\'');
                let mut ansi_c_escaped = false;
                for body_ch in chars.by_ref() {
                    current.push(body_ch);
                    if ansi_c_escaped {
                        ansi_c_escaped = false;
                        continue;
                    }
                    match body_ch {
                        '\\' => ansi_c_escaped = true,
                        '\'' => break,
                        _ => {}
                    }
                }
                word.clear();
                word_boundary = false;
            }
            '$' if chars.peek().copied() == Some('(') => {
                chars.next();
                current.push('(');
                depth += 1;
                if case_depth > 0 {
                    nested_case_subst += 1;
                }
                // Feed the skipped `(` to the case word machine — `(` ends
                // a token, so `case` right after `$(` is a command-position
                // keyword; otherwise `$(case` never armed the tracker and
                // the pattern `)` closed the body one `)` early.
                crate::lexer::update_command_substitution_case_depth(
                    '(',
                    false,
                    false,
                    &mut word,
                    &mut case_depth,
                    &mut word_boundary,
                    &mut current_word_boundary,
                    chars.peek().copied(),
                    &mut case_in_stage,
                    &mut case_pattern_region,
                    prev_sig,
                );
                if crate::lexer::esac_prev_token_char('(') {
                    prev_sig = Some('(');
                }
            }
            '(' if case_depth == 0 || nested_case_subst > 0 => {
                depth += 1;
                if nested_case_subst > 0 {
                    nested_case_subst += 1;
                }
            }
            ')' if case_depth == 0 || nested_case_subst > 0 => {
                depth = depth.saturating_sub(1);
                nested_case_subst = nested_case_subst.saturating_sub(1);
                if depth == 0 {
                    break;
                }
            }
            _ => {}
        }
        token_boundary =
            ch.is_whitespace() || matches!(ch, ';' | '&' | '|' | '(' | ')' | '<' | '>');
    }
}

/// Copies a process substitution word `<(...)` (or `>(...)`) as a single
/// token, honouring nested quotes/backticks and nested parens. Word splitting
/// must not break `<printf 'x'` apart; the substitution is materialized to a
/// file path later, exactly like `$(...)`.
fn copy_process_substitution_word(
    current: &mut String,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) {
    current.push('<');
    if chars.next() != Some('(') {
        return;
    }
    current.push('(');
    copy_dollar_paren_body(current, chars);
}

/// Copies characters until the matching closing quote, honouring nested
/// `$(...)` command substitutions and backticks when inside double quotes.
///
/// Inside double quotes, `$(...)` and `` `...` `` are still parsed as command
/// substitutions (GNU parse.y `xparse_dolparen` / subst.c
/// `extract_command_substitution`): a `"` that appears *inside* a nested
/// `$(...)` or backtick body does NOT close the outer double quote.  Without
/// this, `$(echo "foo$(echo ")")")` misparses the inner `"` as the close of
/// the outer quote, leaving stray `)` characters in the word.
///
/// Single quotes have no special characters inside, so only the closing `'`
/// is tracked.
fn copy_quoted_word_part(
    current: &mut String,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    quote: char,
) {
    while let Some(ch) = chars.next() {
        current.push(ch);
        if ch == '\\' && quote != '\'' {
            if let Some(escaped) = chars.next() {
                current.push(escaped);
            }
        } else if ch == quote {
            break;
        } else if quote == '"' && ch == '$' && chars.peek().copied() == Some('(') {
            // Nested command substitution inside double quotes: consume the
            // full `$(...)` body so a `"` inside it does not close the outer
            // double quote.
            chars.next();
            current.push('(');
            copy_dollar_paren_body(current, chars);
        } else if quote == '"' && ch == '`' {
            // Backtick command substitution inside double quotes: consume
            // until the matching backtick so a `"` inside does not close the
            // outer double quote.
            copy_backtick_word_part(current, chars);
        }
    }
}

fn copy_backtick_word_part(
    current: &mut String,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) {
    while let Some(ch) = chars.next() {
        current.push(ch);
        if ch == '\\' {
            if let Some(escaped) = chars.next() {
                current.push(escaped);
            }
        } else if ch == '`' {
            break;
        }
    }
}

fn push_single_quoted_shell_word_char(current: &mut String, ch: char) {
    match ch {
        '$' => current.push(DATA_DOLLAR),
        '`' => current.push(crate::executor::markers::DATA_BACKTICK),
        '\\' => current.push(crate::executor::markers::PROTECTED_BACKSLASH),
        _ => current.push(ch),
    }
}

pub(in crate::executor) fn split_first_shell_word(source: &str) -> Option<(String, &str)> {
    let trimmed = source.trim_start();
    let offset = source.len() - trimmed.len();
    let mut quote = None;
    for (index, ch) in trimmed.char_indices() {
        match (ch, quote) {
            ('\'' | '"', None) => quote = Some(ch),
            (q, Some(active)) if q == active => quote = None,
            (' ' | '\t' | '\n' | '\r', None) => {
                let word = trimmed[..index].to_string();
                let remainder = &source[offset + index + ch.len_utf8()..];
                return Some((word, remainder));
            }
            _ => {}
        }
    }

    if trimmed.is_empty() {
        None
    } else {
        Some((trimmed.to_string(), ""))
    }
}

mod simple_sed;
pub(in crate::executor) use simple_sed::apply_simple_sed_args;

pub(in crate::executor) fn split_unquoted_and_and(source: &str) -> Option<(&str, &str)> {
    split_unquoted_token(source, "&&")
}

pub(in crate::executor) fn split_unquoted_semicolon(source: &str) -> Option<(&str, &str)> {
    split_unquoted_token(source, ";")
}

fn split_unquoted_token<'a>(source: &'a str, token: &str) -> Option<(&'a str, &'a str)> {
    let mut single = false;
    let mut double = false;
    let mut escaped = false;
    let chars = source.char_indices().collect::<Vec<_>>();
    let mut index = 0;

    while index < chars.len() {
        let (byte_index, ch) = chars[index];
        if escaped {
            escaped = false;
            index += 1;
            continue;
        }
        if ch == '\\' && !single {
            escaped = true;
            index += 1;
            continue;
        }
        match ch {
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            _ if !single && !double && source[byte_index..].starts_with(token) => {
                return Some((&source[..byte_index], &source[byte_index + token.len()..]));
            }
            _ => {}
        }
        index += 1;
    }

    None
}
