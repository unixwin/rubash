use super::*;

#[allow(dead_code)]
#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::executor) struct SubstitutionSpan {
    pub(in crate::executor) start: usize,
    pub(in crate::executor) end: usize,
    pub(in crate::executor) context: SubstitutionQuoteContext,
}

#[allow(dead_code)]
pub(in crate::executor) fn scan_substitution_spans(raw: &str) -> Vec<SubstitutionSpan> {
    // Whitelist admission (rubash#117 discipline): a span can only open on
    // `$(` or a backtick (the quote arms below only skip). With neither
    // byte present the scan provably finds nothing, so skip the
    // char-collect + DFA and the caller's fragment Vec stays empty-cost.
    // A present byte only runs the full scan — a false admission costs
    // speed, never a missed span.
    if !raw.contains("$(") && !raw.contains('`') {
        return Vec::new();
    }
    let chars: Vec<(usize, char)> = raw.char_indices().collect();
    let mut spans = Vec::new();
    let mut index = 0usize;
    let mut single = false;
    let mut double = false;
    while index < chars.len() {
        let (offset, ch) = chars[index];
        if ch == '\\' && !single {
            index += 2;
            continue;
        }
        if ch == '\'' && !double {
            single = !single;
            index += 1;
            continue;
        }
        if ch == '"' && !single {
            double = !double;
            index += 1;
            continue;
        }
        let dollar_paren = ch == '$'
            && chars.get(index + 1).is_some_and(|(_, next)| *next == '(')
            && chars.get(index + 2).is_none_or(|(_, next)| *next != '(');
        let backtick = ch == char::from(96);
        if !single && (dollar_paren || backtick) {
            let start = offset;
            let context = if double {
                SubstitutionQuoteContext::DoubleQuoted
            } else {
                SubstitutionQuoteContext::Unquoted
            };
            let mut depth = if dollar_paren { 1usize } else { 0usize };
            let mut cursor = index + if dollar_paren { 2 } else { 1 };
            let mut inner_single = false;
            let mut inner_double = false;
            // Track `case ... esac` pattern lists inside the span: a pattern
            // clause's `)` (`case 1 in 1) echo;; esac`) must not close the
            // substitution. Same word-boundary rules as the lexer's comsub
            // scanner (lexer/skip.rs) and the embedded walker.
            let mut inner_case_depth = 0usize;
            let mut inner_word = String::new();
            let mut inner_word_boundary = true;
            let mut inner_current_word_boundary = true;
            // `case WORD in' chain tracker (GNU special_case_tokens,
            // parse.y:3369-3386 + 3433-3441) — see embedded_mutations
            // update_command_substitution_case_depth (rubash#284).
            let mut inner_case_in_stage = 0u8;
            // PST_CASEPAT port (rubash#380).
            let mut inner_case_pattern_region = false;
            // rubash#380: previous significant unquoted char fed to the
            // case word machine (the `esac` previous-token witness,
            // parse.y:3181/3183).
            let mut inner_prev_sig: Option<char> = None;
            // GNU read_token (parse.y:3630-3643): `#` opens a comment only
            // at a token boundary — after whitespace, a separator, or the
            // body start. The comment runs to end of line and its text
            // never reaches token recognition, so a `)` inside it does not
            // close the span (issue #513).
            let mut inner_token_boundary = true;
            // rubash#3605: paren depth of a `$(` nested inside the case
            // context (`$(case $(w) in e) ...`) — arm-for-arm with the
            // parser extractor (nested_case_subst).
            let mut inner_nested_case_subst = 0usize;
            while cursor < chars.len() {
                let (_, inner) = chars[cursor];
                if inner == '\\' && !inner_single {
                    cursor += 2;
                    inner_token_boundary = false;
                    continue;
                }
                if backtick && inner == char::from(96) && !inner_single && !inner_double {
                    spans.push(SubstitutionSpan {
                        start,
                        end: chars[cursor].0 + 1,
                        context,
                    });
                    index = cursor + 1;
                    break;
                }
                if dollar_paren {
                    // GNU parse_comsub (parse.y:4451) parses the `$(...)`
                    // body as a command stream, so a nested backquote
                    // substitution is its own command-substitution unit.
                    // Quote state inside that nested unit must not leak into
                    // the outer paren matcher: in
                    // `$(echo `echo "x`; echo world)` the unbalanced `"` is
                    // diagnosed by the inner backquote parse, while the outer
                    // `)` still closes its substitution. Skip the backquote
                    // body as a unit for span-boundary scanning.
                    if inner == char::from(96) && !inner_single {
                        cursor += 1;
                        let mut backtick_escaped = false;
                        while cursor < chars.len() {
                            let c = chars[cursor].1;
                            cursor += 1;
                            if backtick_escaped {
                                backtick_escaped = false;
                            } else if c == '\\' {
                                backtick_escaped = true;
                            } else if c == char::from(96) {
                                break;
                            }
                        }
                        inner_word.clear();
                        inner_word_boundary = false;
                        inner_current_word_boundary = false;
                        inner_token_boundary = false;
                        continue;
                    }
                    if inner == '#' && !inner_single && !inner_double && inner_token_boundary {
                        while cursor < chars.len() && chars[cursor].1 != '\n' {
                            cursor += 1;
                        }
                        inner_word.clear();
                        inner_word_boundary = true;
                        inner_current_word_boundary = true;
                        inner_token_boundary = true;
                        continue;
                    }
                    crate::executor::embedded_mutations::update_command_substitution_case_depth_region(
                        inner,
                        inner_single,
                        inner_double,
                        &mut inner_word,
                        &mut inner_case_depth,
                        &mut inner_word_boundary,
                        &mut inner_current_word_boundary,
                        &raw[chars[cursor].0 + inner.len_utf8()..],
                        &mut inner_case_in_stage,
                        &mut inner_case_pattern_region,
                        inner_prev_sig,
                    );
                    if !inner_single && !inner_double && crate::lexer::esac_prev_token_char(inner) {
                        inner_prev_sig = Some(inner);
                    }
                    // Heredoc bodies are literal data for substitution-span
                    // matching: parse.y gather_here_documents reads the whole
                    // body before the parser looks at the next token, so a `)`
                    // inside the body must not close the substitution. Mirrors
                    // lexer/skip.rs skip_heredoc_in_command_substitution and
                    // parser skip_command_substitution_heredoc.
                    if !inner_single
                        && !inner_double
                        && inner == '<'
                        && chars.get(cursor + 1).is_some_and(|&(_, next)| next == '<')
                        && chars.get(cursor + 2).is_none_or(|&(_, next)| next != '<')
                    {
                        if let Some(next_cursor) =
                            skip_command_substitution_heredoc_body(&chars, cursor)
                        {
                            cursor = next_cursor;
                            continue;
                        }
                    }
                    // ANSI-C `$'...'` inside the body (parse.y
                    // xparse_dolparen keeps it a quoted region): `\'` is an
                    // escaped quote, so it must not toggle `inner_single`,
                    // and a `)` inside is body text. The plain `'`
                    // toggle below would end the region early at `\'`,
                    // letting `')` close the span (`$(echo $'a\')b')`).
                    if !inner_single
                        && !inner_double
                        && inner == '$'
                        && chars.get(cursor + 1).is_some_and(|&(_, next)| next == '\'')
                    {
                        cursor += 2;
                        let mut ansi_escaped = false;
                        while cursor < chars.len() {
                            let c = chars[cursor].1;
                            cursor += 1;
                            if ansi_escaped {
                                ansi_escaped = false;
                            } else if c == '\\' {
                                ansi_escaped = true;
                            } else if c == '\'' {
                                break;
                            }
                        }
                        inner_word.clear();
                        inner_word_boundary = false;
                        inner_token_boundary = false;
                        continue;
                    }
                    if inner == '\'' && !inner_double {
                        inner_single = !inner_single;
                    }
                    // Inside double quotes, `$(...)` is a nested command
                    // substitution (GNU parse.y `xparse_dolparen` / subst.c
                    // `extract_command_substitution`): a `"` inside the nested
                    // `$(...)` does NOT close the outer double quote.  Skip the
                    // nested `$(...)` as a unit *before* the `"` toggle below so
                    // the outer `inner_double` state is preserved.
                    if inner_double
                        && inner == '$'
                        && chars.get(cursor + 1).is_some_and(|(_, next)| *next == '(')
                        && chars.get(cursor + 2).is_none_or(|(_, next)| *next != '(')
                    {
                        if let Some(next_cursor) = skip_nested_dollar_paren_in_span(&chars, cursor)
                        {
                            cursor = next_cursor;
                            continue;
                        }
                    }
                    if inner == '"' && !inner_single {
                        inner_double = !inner_double;
                    }
                    if !inner_single
                        && !inner_double
                        && inner == '$'
                        && chars.get(cursor + 1).is_some_and(|(_, next)| *next == '(')
                    {
                        depth += 1;
                        if inner_case_depth > 0 {
                            inner_nested_case_subst += 1;
                        }
                        // rubash#3605: the `(` of `$(` is a token boundary
                        // for the case word machine (a reserved word may
                        // follow, parse.y:4451 parse_comsub reads the body
                        // as fresh input). Skipping it left word_boundary
                        // false, so `$(case` never armed the tracker and the
                        // pattern `)` closed this span one `)` early
                        // (`$(echo $(case w in e) x;; esac))`).
                        crate::executor::embedded_mutations::update_command_substitution_case_depth_region(
                            '(',
                            inner_single,
                            inner_double,
                            &mut inner_word,
                            &mut inner_case_depth,
                            &mut inner_word_boundary,
                            &mut inner_current_word_boundary,
                            &raw[chars[cursor].0 + inner.len_utf8() + '('.len_utf8()..],
                            &mut inner_case_in_stage,
                            &mut inner_case_pattern_region,
                            inner_prev_sig,
                        );
                        if crate::lexer::esac_prev_token_char('(') {
                            inner_prev_sig = Some('(');
                        }
                        cursor += 2;
                        inner_token_boundary = false;
                        continue;
                    }
                    // GNU parse.y:3952-3956 parse_matched_pair: a `)` closes
                    // only after count reaches zero, and EVERY unquoted `(`
                    // nests (`ch == open` -> count++, no `$` prefix required)
                    // — parse_comsub (parse.y:4451) parses `$(printf "%b"
                    // @(hugo))` with the extglob group's `(` counted, so
                    // hugo's `)` does not close the substitution. Counting
                    // only `$(`-introduced parens truncated the span at the
                    // first inner `)` and the fragment expander ran
                    // `printf "%b" @(hugo` as the body (printf.tests line
                    // 359 red gate).
                    if !inner_single
                        && !inner_double
                        && inner == '('
                        && (inner_case_depth == 0 || inner_nested_case_subst > 0)
                    {
                        depth += 1;
                        if inner_nested_case_subst > 0 {
                            inner_nested_case_subst += 1;
                        }
                    }
                    if !inner_single
                        && !inner_double
                        && inner == ')'
                        && (inner_case_depth == 0 || inner_nested_case_subst > 0)
                    {
                        depth = depth.saturating_sub(1);
                        inner_nested_case_subst = inner_nested_case_subst.saturating_sub(1);
                        if depth == 0 {
                            spans.push(SubstitutionSpan {
                                start,
                                end: chars[cursor].0 + 1,
                                context,
                            });
                            index = cursor + 1;
                            break;
                        }
                    }
                    // The boundary tracks what the live body tokenizer sees:
                    // quote-delimited bytes are word text.
                    if !inner_single && !inner_double {
                        inner_token_boundary = inner.is_whitespace()
                            || matches!(inner, ';' | '&' | '|' | '(' | ')' | '<' | '>');
                    }
                }
                cursor += 1;
            }
            if index <= cursor {
                index = cursor;
            }
            continue;
        }
        index += 1;
    }
    spans
}

/// Skip a nested `$(...)` command substitution that appears inside double
/// quotes within a command-substitution span, returning the character index
/// just past the matching `)`.
///
/// The nested `$(...)` has its own independent quote state: a `"` inside it
/// does not affect the caller's `inner_double` flag.  This mirrors GNU
/// `xparse_dolparen` (parse.y) and `extract_command_substitution` (subst.c),
/// where the parser tracks quote state independently inside each nested
/// substitution.
pub(in super::super) fn skip_nested_dollar_paren_in_span(
    chars: &[(usize, char)],
    start: usize,
) -> Option<usize> {
    let mut depth = 1usize;
    let mut cursor = start + 2; // skip `$(``
    let mut single = false;
    let mut double = false;
    while cursor < chars.len() {
        let (_, ch) = chars[cursor];
        if ch == '\\' && !single {
            cursor += 2;
            continue;
        }
        // ANSI-C `$'...'` inside the nested body: `\'` is an escaped quote,
        // not the close (parse.y:5476-5480 -> parse_matched_pair
        // P_ALLOWESC); the plain `'` toggle below would end the region
        // early at `\'` and a following `)` would close the span.
        if !single
            && !double
            && ch == '$'
            && chars.get(cursor + 1).is_some_and(|(_, next)| *next == '\'')
        {
            cursor += 2;
            let mut ansi_escaped = false;
            while cursor < chars.len() {
                let c = chars[cursor].1;
                cursor += 1;
                if ansi_escaped {
                    ansi_escaped = false;
                } else if c == '\\' {
                    ansi_escaped = true;
                } else if c == '\'' {
                    break;
                }
            }
            continue;
        }
        if ch == '\'' && !double {
            single = !single;
            cursor += 1;
            continue;
        }
        if ch == '"' && !single {
            double = !double;
            cursor += 1;
            continue;
        }
        // Recursively skip nested `$(...)` inside double quotes so a `"`
        // inside it does not toggle our `double` flag.
        if double
            && ch == '$'
            && chars.get(cursor + 1).is_some_and(|(_, next)| *next == '(')
            && chars.get(cursor + 2).is_none_or(|(_, next)| *next != '(')
        {
            if let Some(next_cursor) = skip_nested_dollar_paren_in_span(chars, cursor) {
                cursor = next_cursor;
                continue;
            }
        }
        if !single
            && !double
            && ch == '$'
            && chars.get(cursor + 1).is_some_and(|(_, next)| *next == '(')
            && chars.get(cursor + 2).is_none_or(|(_, next)| *next != '(')
        {
            depth += 1;
            cursor += 2;
            continue;
        }
        if !single && !double && ch == '(' {
            depth += 1;
        }
        if !single && !double && ch == ')' {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return Some(cursor + 1);
            }
        }
        cursor += 1;
    }
    None
}

/// Advance past a here-document that appears inside a command-substitution
/// span. `cursor` is the character index of the first `<` of `<<`; returns
/// the character index just past the closing delimiter line.
///
/// Returns `None` when the header cannot be resolved (no delimiter word), in
/// which case the caller falls back to ordinary character-by-character
/// scanning.
pub(in super::super) fn skip_command_substitution_heredoc_body(
    chars: &[(usize, char)],
    cursor: usize,
) -> Option<usize> {
    let mut header_end = cursor + 2;
    while header_end < chars.len() && chars[header_end].1 != '\n' {
        header_end += 1;
    }
    if header_end >= chars.len() {
        return None;
    }
    let header: String = chars[cursor + 2..header_end]
        .iter()
        .map(|&(_, ch)| ch)
        .collect();
    let strip_tabs = header.trim_start().starts_with('-');
    let trimmed = if strip_tabs {
        header.trim_start_matches([' ', '\t', '-'])
    } else {
        header.trim_start()
    };
    let raw_delimiter = trimmed.split_whitespace().next()?;
    let delimiter = raw_delimiter
        .trim_matches(['\'', '"'])
        .trim_start_matches('\\');
    if delimiter.is_empty() {
        return None;
    }

    let mut line_start = header_end + 1;
    while line_start <= chars.len() {
        let mut line_end = line_start;
        while line_end < chars.len() && chars[line_end].1 != '\n' {
            line_end += 1;
        }
        let line: String = chars[line_start..line_end]
            .iter()
            .map(|&(_, ch)| ch)
            .collect();
        let candidate = if strip_tabs {
            line.trim_start_matches('\t')
        } else {
            line.as_str()
        };
        if candidate == delimiter {
            return Some((line_end + (line_end < chars.len()) as usize).min(chars.len()));
        }
        // GNU make_cmd.c:602-611 (PST_EOFTOKEN): a body line that is the
        // delimiter followed by `)` closes the heredoc and that `)` then
        // closes the enclosing command substitution. Resume the span scan at
        // the `)` so the caller's paren check closes the substitution there.
        if candidate.strip_suffix(')') == Some(delimiter) {
            let stripped = line.chars().count() - candidate.chars().count();
            return Some((line_start + stripped + delimiter.chars().count()).min(chars.len()));
        }
        if line_end >= chars.len() {
            break;
        }
        line_start = line_end + 1;
    }
    Some(chars.len())
}

#[allow(dead_code)]
#[derive(Clone, Debug, Eq, PartialEq)]
pub(in crate::executor) struct RawWordFragment {
    pub(in crate::executor) text: String,
    pub(in crate::executor) substitution: bool,
    pub(in crate::executor) context: Option<SubstitutionQuoteContext>,
}

#[allow(dead_code)]
pub(in crate::executor) fn split_raw_word_fragments(raw: &str) -> Vec<RawWordFragment> {
    let spans = scan_substitution_spans(raw);
    if spans.is_empty() {
        return vec![RawWordFragment {
            text: raw.to_string(),
            substitution: false,
            context: None,
        }];
    }
    let mut fragments = Vec::new();
    let mut cursor = 0usize;
    for span in spans {
        if span.start > cursor {
            fragments.push(RawWordFragment {
                text: raw[cursor..span.start].to_string(),
                substitution: false,
                context: None,
            });
        }
        fragments.push(RawWordFragment {
            text: raw[span.start..span.end].to_string(),
            substitution: true,
            context: Some(span.context),
        });
        cursor = span.end;
    }
    if cursor < raw.len() {
        fragments.push(RawWordFragment {
            text: raw[cursor..].to_string(),
            substitution: false,
            context: None,
        });
    }
    fragments
}
