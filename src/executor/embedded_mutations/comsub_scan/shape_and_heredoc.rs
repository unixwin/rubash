use super::*;

pub(in crate::executor::embedded_mutations) fn command_substitution_status(
    result: Result<(), ExecuteError>,
    exit_code: i32,
) -> i32 {
    match result {
        Ok(()) => exit_code,
        Err(ExecuteError::Return(status)) => status,
        Err(ExecuteError::ExitCode(status)) | Err(ExecuteError::ExpansionFailure(status)) => status,
        Err(_) => 1,
    }
}

pub(super) fn command_has_ast_substitution_shape(command: &CommandNode) -> bool {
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

pub(super) fn command_contains_current_shell_substitution(command: &CommandNode) -> bool {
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

pub(super) fn command_is_ast_list_substitution(command: &CommandNode) -> bool {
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

pub(in crate::executor::embedded_mutations) fn command_substitution_uses_specialized_path(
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

pub(in crate::executor::embedded_mutations) fn command_substitution_words_contain_here_string(
    words: &[String],
) -> bool {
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
pub(in crate::executor::embedded_mutations) fn command_substitution_function_call_is_trivial(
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
pub(in crate::executor::embedded_mutations) fn is_specialized_command_substitution_word(
    words: &[String],
) -> bool {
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

pub(in crate::executor::embedded_mutations) fn command_substitution_contains_here_string(
    source: &str,
) -> bool {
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

pub(in crate::executor::embedded_mutations) fn command_substitution_contains_heredoc(
    source: &str,
) -> bool {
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

pub(in crate::executor::embedded_mutations) fn finalize_here_string_expansion(
    expanded: &str,
) -> String {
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
pub(in crate::executor::embedded_mutations) fn expand_here_string_segments_with(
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
