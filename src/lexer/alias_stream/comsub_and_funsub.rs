//! Command-substitution and funsub body alias expansion and extent scanning.

use super::*;

/// GNU expands aliases while reading a `$(...)` body — parse_comsub feeds
/// the same token reader, so alias_expand_token applies inside the
/// substitution (comsub5.sub: `alias switch=case` + `$( switch foo in foo)
/// ...)` runs to the `)` after `esac`, not `foo)`). The substitution's
/// extent is therefore decided on post-alias text; iterate because a splice
/// can move the close paren (`case` protects a mid-body `)`, and an alias
/// can contribute the closing `)` itself: `short='echo ok 8 )'`).
/// `'` bodies and `\` escapes hide `$(`; `"` and `` ` `` interiors do not.
// nested aggregate named by its use sites; an alias would only restate it
#[allow(clippy::type_complexity)]
pub(super) fn expand_comsub_alias_bodies_marked(
    source: &str,
    lookup: &AliasLookup<'_>,
    posix: bool,
) -> (String, Vec<usize>, Vec<(String, Vec<usize>)>) {
    if !source.contains("$(")
        && !source.contains("${ ")
        && !source.contains("${\t")
        && !source.contains("${\n")
        && !source.contains("${|")
    {
        return (source.to_string(), Vec::new(), Vec::new());
    }
    let mut chars: Vec<char> = source.chars().collect();
    let mut pos = 0usize;
    let mut in_double = false;
    let mut changed = false;
    let mut comsub_char_marks: Vec<usize> = Vec::new();
    let mut comsub_body_records: Vec<(String, Vec<usize>)> = Vec::new();
    // Whether the next character begins a new token (shell_getc position,
    // parse.y:3631): `#' only starts a comment at token start — after the
    // input start, a blank, a newline, or an operator. A `#' reached there
    // is ALWAYS a comment for GNU's reader (read_token_word consumes word
    // characters — including `#' — without returning to shell_getc, so a
    // mid-word `#' like `a#b' never comments); the walker must skip its
    // text without quote-tracking, or an apostrophe inside a comment
    // ("modernish's") opens a phantom string that swallows the rest of the
    // input and hides real `$(' units from expansion.
    let mut at_word_start = true;
    while pos < chars.len() {
        match chars[pos] {
            ' ' | '\t' | '\n' | ';' | '&' | '|' | '(' | ')' | '<' | '>' => {
                pos += 1;
                at_word_start = true;
            }
            '#' if at_word_start => {
                while pos < chars.len() && chars[pos] != '\n' {
                    pos += 1;
                }
            }
            '\\' => {
                pos = (pos + 2).min(chars.len());
                at_word_start = false;
            }
            '$' if chars.get(pos + 1) == Some(&'$') => {
                pos += 2;
            }
            '$' if chars.get(pos + 1) == Some(&'\'') => {
                // ANSI-C `$'...'`: `\'` inside is an escaped quote, not the
                // close — skip_single_quote would end the span at `')`.
                pos = skip_ansi_quote(&chars, pos + 2);
                at_word_start = false;
            }
            '\'' if !in_double => {
                pos = skip_single_quote(&chars, pos);
                at_word_start = false;
            }
            '"' => {
                in_double = !in_double;
                pos += 1;
                at_word_start = false;
            }
            '`' if !in_double => {
                pos = skip_backtick(&chars, pos);
                at_word_start = false;
            }
            '$' if chars.get(pos + 1) == Some(&'(') => {
                pos = splice_substitution_body(
                    &mut chars,
                    pos,
                    lookup,
                    posix,
                    &mut changed,
                    &mut comsub_char_marks,
                    &mut comsub_body_records,
                    crate::lexer::skip_parenthesized_unit_corrected,
                );
                at_word_start = false;
            }
            // Bash 5.3 funsub (parser.h:85, the live `#else' arm of
            // FUNSUB_CHAR, parse.y:5506): `${ ' followed by blank, newline
            // or `|' parses a command list like `$(` — its body gets the
            // same one-pass expansion. A `(' right after `${' is NOT a
            // funsub opener (the parser.h:83 spelling listing `(' is `#if 0'
            // dead code): `${(M)x}' stays parameter text for
            // parse_matched_pair (parse.y:5513) and fails at expansion time.
            '$' if chars.get(pos + 1) == Some(&'{')
                && chars
                    .get(pos + 2)
                    .is_some_and(|c| matches!(c, ' ' | '\t' | '\n' | '|')) =>
            {
                pos = splice_substitution_body(
                    &mut chars,
                    pos,
                    lookup,
                    posix,
                    &mut changed,
                    &mut comsub_char_marks,
                    &mut comsub_body_records,
                    skip_funsub_body,
                );
                at_word_start = false;
            }
            _ => {
                pos += 1;
                at_word_start = false;
            }
        }
    }
    let out = if changed {
        chars.into_iter().collect()
    } else {
        source.to_string()
    };
    (out, comsub_char_marks, comsub_body_records)
}

fn byte_offsets_to_char_offsets(text: &str, byte_offsets: &[usize]) -> Vec<usize> {
    if byte_offsets.is_empty() {
        return Vec::new();
    }
    let mut char_offsets = Vec::with_capacity(byte_offsets.len());
    let mut next = 0usize;
    for (char_idx, (byte_idx, _)) in text.char_indices().enumerate() {
        while next < byte_offsets.len() && byte_offsets[next] < byte_idx {
            next += 1;
        }
        if next < byte_offsets.len() && byte_offsets[next] == byte_idx {
            char_offsets.push(char_idx);
            next += 1;
        }
    }
    char_offsets
}

pub(super) fn char_offsets_to_byte_offsets(text: &str, char_offsets: &[usize]) -> Vec<usize> {
    if char_offsets.is_empty() {
        return Vec::new();
    }
    let mut sorted = char_offsets.to_vec();
    sorted.sort_unstable();
    let mut byte_offsets = Vec::with_capacity(sorted.len());
    let mut next = 0usize;
    let mut byte = 0usize;
    for (idx, ch) in text.chars().enumerate() {
        while next < sorted.len() && sorted[next] < idx {
            next += 1;
        }
        if next < sorted.len() && sorted[next] == idx {
            byte_offsets.push(byte);
            next += 1;
        }
        byte += ch.len_utf8();
    }
    byte_offsets
}

/// Shared body expansion for `$(` and `${ `: expand the body in ONE pass —
/// alias chains already resolve inside expand_aliases_in_source via
/// pushed-text boundaries. Expansion can move the closer's extent (e.g.
/// `switch`→`case` makes a following `foo)` case syntax, not the closer);
/// the freshly included tail is then new input and gets its own pass.
/// Already-spliced text is never rescanned — a self-referential alias must
/// not fire twice (AL_BEINGEXPANDED, parse.y:3259): `let` → `let --`
/// stays. The loop is bounded so an unclosed body cannot spin.
/// `extent(chars, open)` returns the index just past the closer, like
/// skip_parenthesized_unit_corrected.
#[allow(clippy::too_many_arguments)]
pub(super) fn splice_substitution_body(
    chars: &mut Vec<char>,
    pos: usize,
    lookup: &AliasLookup<'_>,
    posix: bool,
    changed: &mut bool,
    comsub_char_marks: &mut Vec<usize>,
    comsub_body_records: &mut Vec<(String, Vec<usize>)>,
    extent: fn(&[char], usize) -> Option<usize>,
) -> usize {
    let open = pos + 1;
    let is_funsub = chars.get(open) == Some(&'{');
    let body_end = extent(chars, open)
        .unwrap_or(chars.len() + 1)
        .saturating_sub(1)
        .min(chars.len());
    let body: String = chars[open + 1..body_end].iter().collect();
    let (expanded, body_byte_marks, nested_records) =
        expand_aliases_in_source_marked_with_comsubs(&body, lookup, posix);
    comsub_body_records.extend(nested_records);
    let mut local_char_marks = byte_offsets_to_char_offsets(&expanded, &body_byte_marks);
    if expanded != body {
        chars.splice(open + 1..body_end, expanded.chars());
        *changed = true;
    }
    let mut consumed = expanded.chars().count();
    for _ in 0..8 {
        let new_end = extent(chars, open)
            .unwrap_or(chars.len() + 1)
            .saturating_sub(1)
            .min(chars.len());
        let tail_start = open + 1 + consumed;
        if new_end <= tail_start || tail_start >= chars.len() {
            break;
        }
        let tail: String = chars[tail_start..new_end].iter().collect();
        let (tail_expanded, tail_byte_marks, tail_nested) =
            expand_aliases_in_source_marked_with_comsubs(&tail, lookup, posix);
        comsub_body_records.extend(tail_nested);
        for c in byte_offsets_to_char_offsets(&tail_expanded, &tail_byte_marks) {
            local_char_marks.push(consumed + c);
        }
        if tail_expanded == tail {
            break;
        }
        chars.splice(tail_start..new_end, tail_expanded.chars());
        *changed = true;
        consumed += tail_expanded.chars().count();
    }
    let end = extent(chars, open).unwrap_or(chars.len() + 1);
    let final_body_end = end.saturating_sub(1).min(chars.len());
    if !local_char_marks.is_empty() {
        for &c in &local_char_marks {
            comsub_char_marks.push(open + 1 + c);
        }
        let full_body: String = chars[open + 1..final_body_end].iter().collect();
        let full_byte_marks = char_offsets_to_byte_offsets(&full_body, &local_char_marks);
        if !full_byte_marks.is_empty() {
            if is_funsub {
                // function_substitute receives the body with the single
                // leading introducer (` `, `\t`, `\n`, `|`) stripped
                // (expand_word.rs / extract_funsub_body).
                if full_body
                    .as_bytes()
                    .first()
                    .is_some_and(|b| matches!(b, b' ' | b'\t' | b'\n' | b'|'))
                {
                    let no_intro_marks: Vec<usize> = full_byte_marks
                        .iter()
                        .copied()
                        .filter(|&m| m >= 1)
                        .map(|m| m - 1)
                        .collect();
                    if !no_intro_marks.is_empty() {
                        comsub_body_records.push((full_body[1..].to_string(), no_intro_marks));
                    }
                }
            }
            // Execution callers (`expand_command_substitution_*`) trim
            // leading/trailing whitespace (and strip leading `|` for
            // valsub), so record the trimmed form too.
            let stripped = if is_funsub {
                full_body.strip_prefix('|').unwrap_or(&full_body)
            } else {
                &full_body
            };
            let lead_strip = full_body.len() - stripped.len();
            let trimmed = stripped.trim();
            let lead_trim = stripped.len() - stripped.trim_start().len();
            let total_lead = lead_strip + lead_trim;
            if total_lead > 0 || trimmed.len() != full_body.len() {
                let trimmed_marks: Vec<usize> = full_byte_marks
                    .iter()
                    .copied()
                    .filter(|&m| m >= total_lead && m < total_lead + trimmed.len())
                    .map(|m| m - total_lead)
                    .collect();
                if !trimmed_marks.is_empty() {
                    comsub_body_records.push((trimmed.to_string(), trimmed_marks));
                }
            }
            comsub_body_records.push((full_body, full_byte_marks));
        }
    }
    end.max(pos + 2).min(chars.len())
}

/// Extent of a `${ command; }' funsub body: `open` is the index of `{` —
/// scan to the `}` that returns depth to 0, skipping quoted spans and
/// escape pairs (mirrors Lexer::skip_braced's funsub branch, skip.rs).
/// GNU parse.y:4451 parse_comsub parses the body with the real parser, so
/// the closing `}` must be a LONE WORD in command position
/// (parse.y:3465-3468 special_case_tokens +
/// reserved_word_acceptable): after `;', `&', `|', a newline, or a closed
/// `{ }'/`( )' command construct, and with a word-breaking char (or end
/// of input) following. Returns the index just past the closing `}`.
/// Byte length of a `${ command; }` funsub body starting at `{` (index 0 of
/// `rest_from_open`), returning `None` if unclosed.
pub(crate) fn skip_funsub_body_byte_len(rest_from_open: &str) -> Option<usize> {
    let chars: Vec<char> = rest_from_open.chars().collect();
    let end_char = skip_funsub_body(&chars, 0)?;
    Some(chars[..end_char].iter().map(|c| c.len_utf8()).sum())
}

pub(crate) fn skip_funsub_body(chars: &[char], open: usize) -> Option<usize> {
    let mut depth = 1usize;
    let mut index = open + 1;
    let mut single = false;
    let mut double = false;
    // Command position: true at body start and after a command terminator
    // (`;` `&` `|` newline) or a closed `{ }` group / `( )` subshell.
    let mut term = true;
    let mut paren_depth = 0usize;
    // Shell_getc token-boundary state for `#` comment recognition
    // (parse.y:3631-3645): true at the body start and after a blank,
    // newline, or operator (`;` `&` `|` `(` `)` `<` `>`); false inside
    // a word. `term` above answers a different question (is `}` a group
    // closer here) — after `echo hi ` it is false while a `#` still
    // comments — so the comment arm needs its own state, kept in
    // lockstep with the batch walkers (expand_comsub_alias_bodies) and
    // with skip_parenthesized_unit_corrected's token_boundary. Without
    // it an apostrophe inside a comment (`# don't`) opened a phantom
    // single-quote that swallowed the rest of the input (rubash#3813,
    // same class as #2033's pre-pass walkers).
    let mut at_word_start = true;
    // parse.y:5899 reserved_word_acceptable is a TOKEN-level predicate:
    // `term` alone sees only the last character class, so a body ending
    // in a compound command spelled by reserved words (`... fi`,
    // `... done`, `... esac`, `... ]]`) or a bare `)` needs the word
    // itself classified — the same tracker extract_funsub_body_tail and
    // the continuation.rs funsub delimiters carry (rubash#4017).
    let mut word = crate::lexer::classification::FunsubWordTracker::default();
    while index < chars.len() {
        let ch = chars[index];
        if ch == '\\' && !single {
            // An escape makes the word quoted — never a reserved word
            // (parse.y:3170 CHECK_FOR_RESERVED_WORD's `quoted` gate).
            word.poison(term);
            if !double {
                term = false;
            }
            at_word_start = false;
            index += 2;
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
            if ch == '"' {
                double = false;
            }
            index += 1;
            continue;
        }
        match ch {
            '$' => {
                // parse.y:5494 read_token_word (shellexp branch): `$'
                // followed by `{', `(' or `'' is consumed as ONE unit at
                // ANY word position — no command-position gate, unlike the
                // bare `{' group opener below. A nested `${ ... }' inside
                // the funsub body therefore never opens a bare brace group
                // and its matching `}' never terminates the body; only a
                // word BEGINNING with `}' does (parse.y:5400-5416).
                // Without this arm `${ echo X${ echo nested; }Y; }' ended
                // the outer body at the inner funsub's `}' (341bf41b
                // follow-up; the same rule lives in skip.rs,
                // command_substitution.rs and embedded_mutations.rs).
                // A `$` unit is expansion material: the word is quoted
                // for reserved-word purposes (parse.y:3170).
                word.poison(term);
                index = match chars.get(index + 1) {
                    Some('{')
                        if chars
                            .get(index + 2)
                            .is_some_and(|c| *c == '|' || c.is_whitespace()) =>
                    {
                        skip_funsub_body(chars, index + 1).unwrap_or(chars.len())
                    }
                    Some('{') => skip_dollar_brace(chars, index),
                    Some('(') => skip_dollar_paren(chars, index),
                    Some('\'') => skip_ansi_quote(chars, index),
                    _ => index + 1,
                };
                term = false;
                at_word_start = false;
                continue;
            }
            '\'' => {
                single = true;
                word.poison(term);
                term = false;
                at_word_start = false;
            }
            '"' => {
                double = true;
                word.poison(term);
                term = false;
                at_word_start = false;
            }
            '(' => {
                word.finish_into(&mut term);
                word.note_hard_token();
                paren_depth += 1;
                term = false;
                at_word_start = true;
            }
            ')' if paren_depth > 0 => {
                word.finish_into(&mut term);
                word.note_hard_token();
                paren_depth -= 1;
                term = paren_depth == 0;
                at_word_start = true;
            }
            // A bare `)` (no open subshell) is a metacharacter, not word
            // text: `)` itself is in reserved_word_acceptable
            // (parse.y:5919), so a `}` after it is recognized.
            ')' => {
                word.finish_into(&mut term);
                word.note_hard_token();
                term = true;
                at_word_start = true;
            }
            // A lone `{` opens a brace group at command position, at the
            // FUNCTION/COPROC-name fallback position, or under
            // PST_ALLOWOPNBRC after `function` (parse.y:3444-3451
            // `{'.tokstr is the single-char "{"' whole-token gate + parse.y:5940-5943);
            // `{x`-glued text stays word characters.
            '{' if !word.word_active()
                && (term || word.brace_open_ctx())
                && paren_depth == 0
                && crate::lexer::classification::brace_token_boundary_next(
                    chars.get(index + 1).copied(),
                ) =>
            {
                word.note_brace_open();
                depth += 1;
                term = true;
            }
            '}' if (term || word.name_ctx_fallback()) && paren_depth == 0 => {
                // parse.y:5407-5416: a word beginning with `}` in an
                // acceptable position (reserved_word_acceptable —
                // including the FUNCTION/COPROC-name fallback,
                // parse.y:5940-5943) terminates the substitution;
                // term==false covers mid-word `}` (`a}b`, `\"}`) as word
                // text.
                if depth > 1 {
                    word.note_hard_token();
                    depth -= 1;
                    term = true;
                    at_word_start = true;
                    index += 1;
                    continue;
                }
                return Some(index + 1);
            }
            ';' | '&' | '|' | '\n' => {
                // Flush the pending word before the separator verdict:
                // `x;` must not leave "x" active to be classified at the
                // NEXT whitespace, where its Word verdict would clobber
                // the command position this separator just restored.
                word.finish();
                word.note_hard_token();
                // `term` stays false inside a subshell (an inner group's
                // `}` must not read as this funsub's closer), but the
                // token boundary is real at any depth: `#` after `;`
                // comments even inside `( ... )`.
                if paren_depth == 0 {
                    term = true;
                }
                at_word_start = true;
            }
            ' ' | '\t' | '\r' => {
                // Whitespace is not a token: the verdict a pending
                // word earned (`fi` → FI, `x` → WORD) is what a
                // following `}` sees (parse.y:5899 `term` semantics).
                word.finish_into(&mut term);
                at_word_start = true;
            }
            // parse.y:3631 shell_getc: `#` at a token start discards to
            // EOL; a quote character inside the comment is inert, so an
            // apostrophe (`# don't`) must not open a phantom quote that
            // swallows the rest of the input (rubash#3813). The newline
            // itself is left for the next iteration (`;`/`&`/`|`/`\n`
            // arm), which restores command position.
            '#' if at_word_start => {
                while index + 1 < chars.len() && chars[index + 1] != '\n' {
                    index += 1;
                }
            }
            // Heredoc bodies are raw lines (make_cmd.c:512): a `}` or a
            // quote character inside the body must not move this scan
            // (rubash#3813: a `}` line ended the funsub early, an
            // apostrophe swallowed it). `<<<` is a herestring — no body
            // to skip — and falls through to the plain `<`/`>` arm.
            '<' if chars.get(index + 1) == Some(&'<') && chars.get(index + 2) != Some(&'<') => {
                word.finish_into(&mut term);
                word.note_hard_token();
                let (next, _closes) =
                    crate::lexer::heredoc_scan::skip_heredoc_in_chars_with_closure(chars, index);
                index = next;
                // A heredoc terminator ends on its own line, so the next
                // character begins a fresh token — and, at funsub level,
                // a `}` there is the body's closer.
                at_word_start = true;
                if paren_depth == 0 {
                    term = true;
                }
                continue;
            }
            '<' | '>' => {
                // A redirection operator ends the previous word: the
                // target word starts here, so a `#` there comments
                // (parse.y:3631; `echo >#f` is a comment in GNU, #2033).
                // `term` is untouched — a `}` right after `>` is the
                // redirect's target word, not this body's closer.
                word.finish_into(&mut term);
                word.note_hard_token();
                at_word_start = true;
                term = false;
            }
            // A backquote span is one word element (parse.y:5494's
            // backquote branch → parse_matched_pair P_COMMAND): consume
            // it whole so `;`/`}`/quotes inside cannot move this scan.
            '`' => {
                word.poison(term);
                term = false;
                at_word_start = false;
                index += 1;
                while index < chars.len() {
                    match chars[index] {
                        '\\' => index += 2,
                        '`' => {
                            index += 1;
                            break;
                        }
                        _ => index += 1,
                    }
                }
                continue;
            }
            _ => {
                word.push(ch, term);
                term = false;
                at_word_start = false;
            }
        }
        index += 1;
    }
    None
}
