use super::super::*;

pub(in crate::executor) fn restore_pathname_escape_markers(word: &str) -> String {
    let word = crate::expand::tilde::tilde::strip_assignment_quote_marker(word);
    let word = word
        .split_once('=')
        .and_then(|(name, value)| {
            value
                .strip_prefix(crate::expand::tilde::tilde::QUOTED_ASSIGNMENT_VALUE)
                .map(|value| format!("{name}={value}"))
        })
        .unwrap_or_else(|| word.to_string());
    word.replace(crate::executor::markers::CTLESC, "")
}

pub(in crate::executor) fn raw_word_suppresses_pathname_expansion(
    raw: Option<&str>,
    metadata: Option<&WordMetadata>,
) -> bool {
    // The existing whole-word array guard yields only quoted elements.
    // In ${a[@]+"${a[@]}"} the outer expansion is unquoted, but none of
    // its result is a live pattern (GNU subst.c:7966 parameter_brace_expand_rhs,
    // :12602 glob_expand_word_list). Keep a literal '*' as one argv entry
    // when _comp_get_words forwards it to _comp_upvars (rubash#4689).
    if raw.and_then(Executor::guarded_quoted_array_rhs).is_some() {
        return true;
    }
    // GNU quoting suppresses pathname expansion per CHARACTER, not per
    // word: a word that mixes unquoted pattern syntax with quoted literal
    // text still expands its unquoted parts. An UNQUOTED extglob opener
    // (`@(`, `!(`, `+(`, `*(`, `?(` — read_token_word's PATTERN_CHAR arm,
    // parse.y:5466-5489, consumes the group as pattern text) keeps the
    // whole word a live pattern even when the group's characters are
    // quoted: `@('a b')` matches the file `a b` with the quoted space
    // literal (rubash#350; glob.c udequote_pathname strips the quoting
    // inside the group). The recorded-patterns half stays as the
    // suppression for words whose glob characters were all quoted away.
    raw_word_is_quoted(raw)
        && !raw.is_some_and(raw_has_unquoted_extglob_operator)
        && !raw
            .is_some_and(|raw| raw_has_unquoted_expansion(raw) && !raw_has_quoted_glob_chars(raw))
        && metadata
            .map(|metadata| metadata.pathname_patterns.is_empty())
            .unwrap_or(true)
}

/// Whether `raw` contains an expansion unit — `$name`, `${...}`, `$(...)`,
/// `$((...))`, or a backtick substitution — OUTSIDE every quoted span.
/// Bytes produced by such a unit are glob-active in GNU: subst.c
/// expand_word_internal CTLESC-protects only characters that were quoted,
/// so an unquoted expansion's result merges into the word unprotected and
/// its metacharacters pathname-expand even when another segment of the
/// word is quoted. A word carrying one must therefore not take the
/// whole-word suppression above (rubash#4444: modernish's countfiles does
/// `set -- "${_Msh_cF_dir}"/${_Msh_cF_pat}` — quoted dir, pattern from a
/// variable — and the literal pattern came back unexpanded, so the count
/// stayed 0 and builtin.t 029 reported 'wrong number' against the correct
/// `command set --` result). Expansions inside `"..."` are quoted and do
/// not count; `$'...'` is a literal span, not an expansion; `\$` is a
/// literal dollar.
fn raw_has_unquoted_expansion(raw: &str) -> bool {
    let chars: Vec<char> = raw.chars().collect();
    let mut index = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    while index < chars.len() {
        let ch = chars[index];
        if in_single {
            if ch == '\'' {
                in_single = false;
            }
            index += 1;
            continue;
        }
        if ch == '\\' {
            // Outside single quotes a backslash escapes the next byte, so
            // `\$` is a literal dollar, never an expansion introducer.
            // (Inside double quotes the same skip covers the CBSDQUOTE
            // set; before any other byte the backslash is literal, and
            // skipping its follower cannot hide a `$` or backtick.)
            index += 2;
            continue;
        }
        if in_double {
            // Quoted expansions do not count, but their bodies must be
            // skipped whole so a quote byte inside one cannot desync the
            // span tracking.
            match ch {
                '"' => in_double = false,
                '$' if chars.get(index + 1) == Some(&'{') => {
                    index = skip_raw_braced_parameter(&chars, index + 2);
                    continue;
                }
                '$' if chars.get(index + 1) == Some(&'(') => {
                    index = skip_raw_command_substitution(&chars, index + 2);
                    continue;
                }
                '`' => {
                    index = skip_raw_backtick(&chars, index + 1);
                    continue;
                }
                _ => {}
            }
            index += 1;
            continue;
        }
        match ch {
            '\'' => in_single = true,
            '"' => in_double = true,
            '`' => return true,
            '$' => match chars.get(index + 1) {
                Some('\'') => {
                    index = skip_raw_ansi_c_span(&chars, index + 2);
                    continue;
                }
                Some('"') => {
                    // $"..." locale string: a quoted span.
                    in_double = true;
                    index += 2;
                    continue;
                }
                Some(&next) if is_unquoted_expansion_start(next) => return true,
                _ => {}
            },
            _ => {}
        }
        index += 1;
    }
    false
}

/// Whether any quoted span of `raw` carries a glob metacharacter
/// (`*`, `?`, `[`) in its raw text. Spans counted: single-quoted,
/// double-quoted and ANSI-C spans, plus quoted spans nested inside a
/// `${...}` body — quotes there are expansion-word syntax, so
/// `${x:-'*.mm'}` produces a literal `*.mm` in GNU. Spans inside
/// `$(...)` and backticks are the inner command's own syntax and are
/// skipped whole (their results are unquoted data), as are `$(...)`
/// bodies inside double quotes.
///
/// This bounds the carve-out in raw_word_suppresses_pathname_
/// expansion: expansion results are glob-active, but characters that
/// were quoted are protected in GNU by CTLESC, and rubash's
/// expansion does not CTLESC-protect every quoted producer (single-
/// quoted segments adjacent to an expansion, quoted defaults inside
/// `${...}`) — the glob stage would treat their metacharacters as
/// live. When a quoted span carries a metacharacter the whole-word
/// suppression therefore stays, exactly as on master; the residual
/// divergence (an unquoted expansion pattern in the SAME word as a
/// quoted metacharacter stays literal too) is pre-existing and
/// narrower than the mispredicted glob. Words whose quoted spans
/// carry no metacharacters — the modernish shape, quoted directory
/// plus expansion pattern — are unaffected.
fn raw_has_quoted_glob_chars(raw: &str) -> bool {
    let chars: Vec<char> = raw.chars().collect();
    let mut index = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    while index < chars.len() {
        let ch = chars[index];
        if in_single {
            if ch == '\'' {
                in_single = false;
            } else if matches!(ch, '*' | '?' | '[') {
                return true;
            }
            index += 1;
            continue;
        }
        if ch == '\\' {
            index += 2;
            continue;
        }
        if in_double {
            match ch {
                '"' => in_double = false,
                '*' | '?' | '[' => return true,
                '$' if chars.get(index + 1) == Some(&'{') => {
                    // A ${...} inside double quotes is still quoted
                    // text: scan the body bytes for metacharacters
                    // without letting quote bytes inside it desync
                    // the span.
                    let end = skip_raw_braced_parameter(&chars, index + 2).min(chars.len());
                    if chars[index + 2..end]
                        .iter()
                        .any(|c| matches!(c, '*' | '?' | '['))
                    {
                        return true;
                    }
                    index = end;
                    continue;
                }
                '$' if chars.get(index + 1) == Some(&'(') => {
                    index = skip_raw_command_substitution(&chars, index + 2);
                    continue;
                }
                '`' => {
                    index = skip_raw_backtick(&chars, index + 1);
                    continue;
                }
                _ => {}
            }
            index += 1;
            continue;
        }
        match ch {
            '\'' => in_single = true,
            '"' => in_double = true,
            '`' => {
                index = skip_raw_backtick(&chars, index + 1);
                continue;
            }
            '$' => match chars.get(index + 1) {
                Some('\'') => {
                    let end = skip_raw_ansi_c_span(&chars, index + 2);
                    if chars[index + 2..end]
                        .iter()
                        .any(|c| matches!(c, '*' | '?' | '['))
                    {
                        return true;
                    }
                    index = end;
                    continue;
                }
                Some('"') => {
                    in_double = true;
                    index += 2;
                    continue;
                }
                // Step INTO a ${...} body rather than skipping it:
                // quoted spans inside are expansion-word syntax and
                // their metacharacters count (see the doc above).
                // A $(...) body is an inner command: skip it whole.
                Some('{') => {
                    index += 2;
                    continue;
                }
                Some('(') => {
                    index = skip_raw_command_substitution(&chars, index + 2);
                    continue;
                }
                _ => {}
            },
            _ => {}
        }
        index += 1;
    }
    false
}

/// Bytes that can follow an unquoted `$` to open an expansion: a name
/// start, a digit or special parameter, or a `${`/`$(`/`$((` introducer.
/// Anything else (notably end-of-word and whitespace) leaves `$` literal.
fn is_unquoted_expansion_start(ch: char) -> bool {
    matches!(
        ch,
        'a'..='z' | 'A'..='Z' | '0'..='9' | '_' | '{' | '(' | '@' | '*' | '#' | '?' | '-' | '$'
            | '!'
    )
}

/// Whether the raw word text contains an extglob operator group introducer
/// (`@(`, `!(`, `+(`, `*(`, `?(`) outside any quoting span. Mirrors the
/// lexer's PATTERN_CHAR check (parse.y:5466: the operator must be unquoted
/// for read_token_word to consume `(` as pattern-group text).
fn raw_has_unquoted_extglob_operator(raw: &str) -> bool {
    let chars: Vec<char> = raw.chars().collect();
    let mut index = 0usize;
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
        if !single {
            if let Some(next) =
                crate::parser::pathname_pattern::skip_nested_expansion(&chars, index)
            {
                index = next;
                continue;
            }
        }
        if ch == '\\' && !single {
            escaped = true;
            index += 1;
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
        if !single
            && !double
            && matches!(ch, '@' | '!' | '+' | '*' | '?')
            && chars.get(index + 1) == Some(&'(')
        {
            return true;
        }
        index += 1;
    }
    false
}
