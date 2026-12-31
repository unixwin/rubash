mod alternate;
mod raw_quote;

pub(in crate::executor) use alternate::{
    alternate_raw_has_dollar_at, embedded_braced_alternate_parts,
    embedded_braced_list_default_parts,
};
pub(super) use alternate::{
    alternate_raw_has_list_expansion, balanced_alternate_span_end, emit_unquoted_alternate_fields,
    expanded_ends_with_ifs_separator, field_split_escaped_ifs, merge_alternate_emits,
    quoted_alternate_body_has_list, segment_alternate_raw, skip_raw_ansi_c_span, skip_raw_backtick,
    skip_raw_braced_parameter, skip_raw_command_substitution, strip_ifs_protection_markers,
    unquoted_alternate_text_has_dollar_at, unquoted_alternate_text_has_list,
    unquoted_list_token_end, AlternateEmit, AlternatePiece,
};
pub(in crate::executor) use raw_quote::{
    mark_quoted_ifs_from_raw, mark_quoted_ifs_from_raw_checked,
};

use super::*;

/// Whitelist predicates for the IFS-marking skip in `expand_command_word`
/// (rubash#117 discipline: doubt falls through to the full passes).
/// `ifs_literal_marks_possible` is false exactly when `mark_literal_ifs_chars`
/// cannot insert a mark (its only mutation needs a non-blank IFS char);
/// `raw_has_ifs_quote_bytes` is false exactly when `mark_quoted_ifs_from_raw`
/// cannot record a position (every recording arm needs `'`, `"`, or `\`).
pub(super) fn ifs_literal_marks_possible(ifs: &str) -> bool {
    ifs.bytes().any(|b| !matches!(b, b' ' | b'\t' | b'\n'))
}

pub(super) fn raw_has_ifs_quote_bytes(raw: &str) -> bool {
    raw.bytes().any(|b| matches!(b, b'\'' | b'"' | b'\\'))
}

/// Mark literal IFS characters in the word with \x1c so the field splitter
/// keeps them as field data. GNU marks literal word characters with CTLESC
/// during expansion (subst.c expand_word_internal), so only characters that
/// come from variable/command expansion (without CTLESC) are eligible for
/// IFS splitting. Rubash's expansion does not carry CTLESC, so we mark
/// literal IFS characters here before expansion; the \x1c sentinel passes
/// through the expansion walker unchanged and the field splitter consumes
/// it (arrays.rs split_ifs_whitespace / split_mixed_ifs / the
/// non-whitespace IFS path).
///
/// Only non-whitespace IFS characters are marked: whitespace IFS characters
/// (space, tab, newline) are already consumed as word boundaries by the
/// lexer, so literal whitespace never reaches field splitting. Quoted-segment
/// whitespace protection is handled separately by mark_quoted_ifs_from_raw
/// (rubash#743), which uses the raw word's quote positions.
pub(in crate::executor) fn mark_literal_ifs_chars(word: &str, ifs: &str) -> String {
    if !ifs_literal_marks_possible(ifs)
        || !word
            .chars()
            .any(|ch| !matches!(ch, ' ' | '\t' | '\n') && ifs.contains(ch))
    {
        return word.to_string();
    }
    let chars: Vec<char> = word.chars().collect();
    let mut output = String::with_capacity(word.len());
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        if ch == '$' {
            if let Some(&next) = chars.get(index + 1) {
                if next == '\'' || next == '"' {
                    // $'...' / $"..." — copy through, skip the span. The
                    // ANSI-C content is already lexer-decoded (with its own
                    // IFS guards); the locale span's quotes are operators,
                    // not outer quoting of the word.
                    output.push(ch);
                    output.push(next);
                    index += 2;
                    while index < chars.len() && chars[index] != next {
                        if chars[index] == '\\' && index + 1 < chars.len() {
                            output.push(chars[index]);
                            index += 1;
                        }
                        output.push(chars[index]);
                        index += 1;
                    }
                    if index < chars.len() {
                        output.push(chars[index]);
                        index += 1;
                    }
                    continue;
                }
                if is_shell_name_start(next) {
                    // $name — copy through, skip the name characters
                    output.push(ch);
                    index += 1;
                    while index < chars.len() && is_shell_name_char(chars[index]) {
                        output.push(chars[index]);
                        index += 1;
                    }
                    continue;
                }
                if next == '{' {
                    // ${...} — copy through, skip the braced parameter body
                    output.push(ch);
                    index += 1;
                    // rubash#743 followup: the raw-skip helpers return
                    // beyond-the-buffer sentinels for UNCLOSED quotes or
                    // sub-scans ("scan to EOF"), and a sentineled end above
                    // the buffer length panicked the copy loop below with an
                    // index-out-of-bounds (`${v/\'/x}` in a word, probe
                    // 2026-10-18). Clamp to the buffer: an unclosed body is
                    // copied verbatim, which is exactly what GNU's word
                    // contains at this stage.
                    let end = skip_raw_braced_parameter(&chars, index + 1).min(chars.len());
                    while index < end {
                        output.push(chars[index]);
                        index += 1;
                    }
                    continue;
                }
                if next == '(' {
                    // $(...) or $((...))
                    output.push(ch);
                    index += 1;
                    if chars.get(index + 1) == Some(&'(') {
                        // $((...)) — copy through, skip until matching ))
                        output.push(chars[index]);
                        index += 1;
                        output.push(chars[index]);
                        index += 1;
                        let mut depth = 1usize;
                        while index < chars.len() {
                            if chars[index] == '(' {
                                depth += 1;
                            } else if chars[index] == ')' {
                                depth = depth.saturating_sub(1);
                                if depth == 0 {
                                    output.push(chars[index]);
                                    index += 1;
                                    if index < chars.len() && chars[index] == ')' {
                                        output.push(chars[index]);
                                        index += 1;
                                    }
                                    break;
                                }
                            }
                            output.push(chars[index]);
                            index += 1;
                        }
                    } else {
                        // $(...) — copy through, skip until matching )
                        // rubash#875: the same beyond-the-buffer sentinel the
                        // braced branch clamps above — an unclosed $( whose
                        // quoted span ends in a trailing backslash (the word
                        // is $("a\ ) makes skip_raw_command_substitution
                        // return len+1 through skip_raw_quote's `index += 2`,
                        // and an unclamped copy loop then indexes chars[len]
                        // and panics the whole shell (release-journey P7
                        // panic, command_prepare.rs:3919, run 39233051251).
                        // Clamp to the buffer: an unclosed body is copied
                        // verbatim, which is exactly what the word contains
                        // at this stage.
                        let end = skip_raw_command_substitution(&chars, index + 1).min(chars.len());
                        while index < end {
                            output.push(chars[index]);
                            index += 1;
                        }
                    }
                    continue;
                }
                if matches!(next, '?' | '$' | '!' | '@' | '*' | '#' | '-' | '0'..='9') {
                    // $special — copy through, skip one character
                    output.push(ch);
                    index += 1;
                    output.push(chars[index]);
                    index += 1;
                    continue;
                }
                // $ followed by something else — literal $
                output.push(ch);
                index += 1;
                continue;
            }
            // $ at end of word — literal $
            output.push(ch);
            index += 1;
            continue;
        }
        if ch == '`' {
            // Backtick — copy through, skip the body
            // rubash#875: same sentinel clamp as the $() branch above — a
            // trailing backslash inside an unclosed backtick span (the word
            // is `a\ ) sends skip_raw_backtick past the buffer (the
            // `index += 2` escape hop), and the copy loop below would index
            // chars[len] and panic the shell.
            output.push(ch);
            index += 1;
            let end = skip_raw_backtick(&chars, index).min(chars.len());
            while index < end {
                output.push(chars[index]);
                index += 1;
            }
            continue;
        }
        if ch == '\\' {
            // Escape sequence — copy through
            output.push(ch);
            index += 1;
            if index < chars.len() {
                output.push(chars[index]);
                index += 1;
            }
            continue;
        }
        // Protected markers from the lexer — copy through
        if matches!(
            ch,
            DATA_DOLLAR
                | crate::executor::markers::DATA_BACKTICK
                | crate::executor::markers::DATA_SQUOTE
                | crate::executor::markers::DATA_DQUOTE
                | crate::executor::markers::DATA_BACKSLASH
                | crate::executor::markers::PARAM_NAME_END_MARKER
        ) {
            output.push(ch);
            index += 1;
            continue;
        }
        // CTLESC (\x11) — protects the next character, copy both through
        if ch == crate::executor::markers::CTLESC {
            output.push(ch);
            index += 1;
            if index < chars.len() {
                output.push(chars[index]);
                index += 1;
            }
            continue;
        }
        // Existing \x1c markers — copy through with the protected char. The
        // byte is dual-role (markers.rs QUOTED_WORD_VALUE_PREFIX): when the
        // lexer's mark_quoted_assignment_value placed it after the `=` of a
        // quoted assignment-shaped word (`t3=\x1c${q%%:*}`, the quoted-RHS
        // signal), the next character is the RHS's first character and may
        // open an expansion unit. Swallowing it here as "the protected
        // char" desyncs the scanner past the `$`/backtick introducer, the
        // `${...}` body then falls to the literal arm, and every IFS char
        // inside the pattern text gets spuriously guarded — with IFS=:,
        // `${q%%:*}` reached the pattern matcher as `\x1c:*` and matched
        // nothing (rubash#175 PATH probes). Only take a payload character
        // that cannot start a unit; let the unit arms below own `$`,
        // backtick, and their carrier forms.
        if ch == crate::executor::markers::IFS_GLUE {
            output.push(ch);
            index += 1;
            let opens_unit = chars.get(index).is_some_and(|next| {
                matches!(
                    *next,
                    '$' | '`' | DATA_DOLLAR | crate::executor::markers::DATA_BACKTICK
                )
            });
            if !opens_unit && index < chars.len() {
                output.push(chars[index]);
                index += 1;
            }
            continue;
        }
        // Literal character — mark non-whitespace IFS chars with \x1c.
        // (Quoted-segment IFS protection is handled by
        // mark_quoted_ifs_from_raw using the raw word; the cooked word here
        // has no quote positions left to track.)
        if ifs.contains(ch) && !matches!(ch, ' ' | '\t' | '\n') {
            output.push(crate::executor::markers::IFS_GLUE);
        }
        output.push(ch);
        index += 1;
    }
    output
}

/// rubash#743: protect IFS chars that appear inside `'...'`/`"..."` segments
/// of the raw word. The cooked word has already lost quote positions, so we
/// re-parse the raw word, simulate quote removal, and verify the result
/// matches the cooked word before applying \x1c marks. If the simulation
/// diverges (complex lexer transformations), we bail out without marking
/// rather than misaligning.
///
/// rubash#868: the simulator is carrier-aware. The lexer cook
/// (lexer/quotes.rs `remove_shell_quotes` and its cursor walk) replaces
/// quote-source bytes with the markers.rs carrier protocol on its way out,
/// and a raw word whose cook produces or keeps carriers used to compare
/// unequal to the simulation on every char — the mark pass silently
/// degraded to the coarse split-everything-or-nothing fallback exactly for
/// the words that most need the per-char rule. The simulator now replays
/// the walk's carrier arms per the markers.rs registry:
///
/// - backslash escapes (in and out of quote spans) cook to DATA_DOLLAR /
///   DATA_BACKTICK / DATA_SQUOTE / DATA_BACKSLASH / DATA_DQUOTE; escaped
///   IFS blanks cook to the ANSI_C_IFS_GUARD pair (self-guarded — split
///   sites convert the guard to IFS_GLUE, so no extra mark is recorded);
///   escaped pattern-significant chars cook to CTLESC pairs;
/// - `'...'` spans cook `$`/`` ` ``/`"` to their DATA_* carriers;
/// - `"..."` spans additionally cook `'` to DATA_SQUOTE and the glob set
///   `* ? [ @ + !` to CTLESC pairs, and a `$` that starts no expansion to
///   DATA_DOLLAR (GNU parse.y skip_double_quoted);
/// - `$'...'` decodes through the authoritative ANSI-C pipeline
///   (`decode_ansi_c_quoted` + `escape_decoded_ansi_c_quotes`), whose
///   output carries the same E010/E011/E401/CTLESC quoting the lexer emits;
/// - `$"..."` enters the double-quote rules with the `$` dropped;
/// - an unbraced `$name` keeps the walk's pending_name protocol: the next
///   `$`/`'`/`"`/`\` trigger first emits PARAM_NAME_END_MARKER.
///
/// Quoted-segment IFS chars (including escaped and ANSI-C-decoded ones) are
/// recorded and marked. A char that an IFS_GLUE in cooked_with_marks
/// already protects is not marked a second time: the splitter consumes a
/// glue as "protect the next char", so a doubled glue would spend the first
/// on the second and release the IFS char itself (the #868 battery: with
/// IFS=:, `"a:b"$w` used to split its quoted colon through exactly that
/// double mark).
///
/// GNU subst.c:11639-11673 CTLESC-protects quoted source characters during
/// expansion; the field splitter (subst.c:3119 list_string) skips them.
/// This is the rubash port for the mixed-quote case: `"a b"$w` must protect
/// the quoted space while the unquoted `$w` result still splits.
/// Verbatim `"..."` span copy for the IFS-marking simulator (arm-for-arm
/// with lexer/quotes.rs copy_double_quoted_raw): `\` pairs through, an
/// unquoted `"` closes, and a nested `$(...)` recurses into
/// copy_comsub_body_verbatim_for_ifs_marking so a `"` inside it cannot close
/// the outer span (rubash#880). `*index` enters just past the opening `"`.
fn copy_dquote_span_verbatim_for_ifs_marking(
    simulated: &mut String,
    raw_chars: &[char],
    index: &mut usize,
) {
    while *index < raw_chars.len() {
        let ch = raw_chars[*index];
        simulated.push(ch);
        *index += 1;
        match ch {
            '"' => break,
            '\\' => {
                if let Some(escaped) = raw_chars.get(*index).copied() {
                    simulated.push(escaped);
                    *index += 1;
                }
            }
            '$' if raw_chars.get(*index).copied() == Some('(') => {
                simulated.push('(');
                *index += 1;
                copy_comsub_body_verbatim_for_ifs_marking(simulated, raw_chars, index);
            }
            _ => {}
        }
    }
}

/// Verbatim `$(...)` body copy for the IFS-marking simulator, case-aware
/// (arm-for-arm with lexer/quotes.rs copy_dollar_paren_body_raw; GNU
/// parse.y:4451 parse_comsub + parse.y:3465-3468 special_case_tokens via
/// lexer::skip::update_command_substitution_case_depth). `*index` enters
/// just past the opening `$(`.
///
/// Every byte is pushed verbatim — inner quotes are syntax, so no IFS marks
/// are recorded inside — and the loop only determines the true span end: a
/// pattern `)` while `case_depth > 0` never touches the paren depth, and
/// quote/comment spans are skipped opaquely so a `)` inside them cannot
/// close early either (rubash#880). On an unclosed body the loop runs to the
/// end; the equality guard below then bails exactly as before (safe
/// direction).
fn copy_comsub_body_verbatim_for_ifs_marking(
    simulated: &mut String,
    raw_chars: &[char],
    index: &mut usize,
) {
    use crate::lexer::{esac_prev_token_char, update_command_substitution_case_depth};

    let mut depth = 1usize;
    let mut case_depth = 0usize;
    let mut word = String::new();
    let mut word_boundary = true;
    let mut current_word_boundary = true;
    // `case WORD in' chain tracker (GNU special_case_tokens,
    // parse.y:3369-3386 + 3433-3441); see skip.rs (rubash#284).
    let mut case_in_stage = 0u8;
    let mut case_pattern_region = false;
    // rubash#380: previous significant char fed to the case word machine
    // (the `esac` previous-token witness, parse.y:3181/3183).
    let mut prev_sig: Option<char> = None;
    // GNU read_token (parse.y:3630-3643): `#` opens a comment only at a
    // token boundary (issue #513). The verbatim copy carries its bytes.
    let mut token_boundary = true;
    // rubash#3605: paren depth of a `$(` nested inside the case context
    // (`$(case $(w) in e) ...`) — arm-for-arm with the parser extractor
    // (nested_case_subst).
    let mut nested_case_subst = 0usize;
    while *index < raw_chars.len() {
        let ch = raw_chars[*index];
        simulated.push(ch);
        *index += 1;
        if ch == '\\' {
            // A backslash-quoted character is word text, never a reserved
            // word (`c\ase` is not `case`); push the same placeholder the
            // authoritative copy feeds the tracker.
            if let Some(escaped) = raw_chars.get(*index).copied() {
                simulated.push(escaped);
                *index += 1;
                word.push('\u{1}');
            }
            token_boundary = false;
            continue;
        }
        if ch == '#' && token_boundary {
            while *index < raw_chars.len() {
                let comment = raw_chars[*index];
                simulated.push(comment);
                *index += 1;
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
        // The machine only needs the char after `ch` (the `;;`/`;&`
        // pattern-list re-arm of parse.y:3710/3759).
        let next = raw_chars.get(*index).copied();
        update_command_substitution_case_depth(
            ch,
            false,
            false,
            &mut word,
            &mut case_depth,
            &mut word_boundary,
            &mut current_word_boundary,
            next,
            &mut case_in_stage,
            &mut case_pattern_region,
            prev_sig,
        );
        if esac_prev_token_char(ch) {
            prev_sig = Some(ch);
        }
        match ch {
            '$' if next == Some('{')
                && raw_chars
                    .get(*index + 1)
                    .copied()
                    .is_some_and(crate::lexer::is_funsub_char) =>
            {
                if let Some(end) = crate::lexer::skip_funsub_body(raw_chars, *index) {
                    for &c in &raw_chars[*index..end] {
                        simulated.push(c);
                    }
                    *index = end;
                    word.push('\u{1}');
                    word_boundary = false;
                    token_boundary = false;
                    continue;
                }
            }
            '$' if next == Some('\'') => {
                simulated.push('\'');
                *index += 1;
                // ANSI-C span: `\` pairs through, an unescaped `'` closes
                // (copy_ansi_c_single_quoted_raw).
                let mut escaped = false;
                while *index < raw_chars.len() {
                    let c = raw_chars[*index];
                    simulated.push(c);
                    *index += 1;
                    if escaped {
                        escaped = false;
                    } else if c == '\\' {
                        escaped = true;
                    } else if c == '\'' {
                        break;
                    }
                }
                word.clear();
                word_boundary = false;
            }
            '$' if next == Some('(') => {
                // GNU parse.y:4173: a nested `$(` hands its whole span to
                // parse_comsub — its `)` owns the inner substitution, never
                // the enclosing case machinery. Skip the body opaquely via
                // the same verbatim copy; the flat `depth += 1` here fed the
                // span's interior to the case word machine, so `$(case
                // $(ls) in *) ... ;; esac)` read `ls` as the subject word,
                // then `ls`'s `)` never decremented the paren depth and the
                // copy overran the substitution end. The `\u{1}` placeholder
                // marks the skipped span as one word unit (the `\\` arm's
                // convention), letting a `$(...)` case subject still
                // complete `case WORD` for the `in` arm.
                simulated.push('(');
                *index += 1;
                depth += 1;
                if case_depth > 0 {
                    nested_case_subst += 1;
                }
                // rubash#3605: feed the skipped `(` to the case word
                // machine — `(` ends a token, so `case` right after `$(`
                // is a command-position keyword; otherwise `$(case` never
                // armed the tracker and the pattern `)` closed the body
                // one `)` early.
                update_command_substitution_case_depth(
                    '(',
                    false,
                    false,
                    &mut word,
                    &mut case_depth,
                    &mut word_boundary,
                    &mut current_word_boundary,
                    raw_chars.get(*index).copied(),
                    &mut case_in_stage,
                    &mut case_pattern_region,
                    prev_sig,
                );
                if esac_prev_token_char('(') {
                    prev_sig = Some('(');
                }
            }
            '\'' => {
                // Single-quoted span: through the closing `'` with no
                // backslash processing (copy_single_quoted_raw).
                while *index < raw_chars.len() {
                    let c = raw_chars[*index];
                    simulated.push(c);
                    *index += 1;
                    if c == '\'' {
                        break;
                    }
                }
                word.clear();
                word_boundary = false;
            }
            '"' => {
                copy_dquote_span_verbatim_for_ifs_marking(simulated, raw_chars, index);
                word.clear();
                word_boundary = false;
            }
            '`' => {
                // Backtick span: verbatim except `\<newline>` / `\<CRLF>`
                // elision (copy_backtick_raw — the non-dq behavior; inside a
                // comsub body PST_NOEXPAND keeps the backslash, so no `"`
                // fold unlike a directly dquote-wrapped backtick, rubash#880).
                while *index < raw_chars.len() {
                    let c = raw_chars[*index];
                    if c == '`' {
                        simulated.push(c);
                        *index += 1;
                        break;
                    }
                    if c == '\\' {
                        match raw_chars.get(*index + 1).copied() {
                            Some('\n') => {
                                *index += 2;
                                continue;
                            }
                            Some('\r') if raw_chars.get(*index + 2).copied() == Some('\n') => {
                                *index += 3;
                                continue;
                            }
                            // Any other escaped char travels as a verbatim
                            // pair (copy_backtick_body_preserving_syntax /
                            // copy_backtick_body_cursor): consumed together
                            // so an escaped `` ` `` cannot close the span
                            // early and an escaped `\\` cannot re-arm as a
                            // new escape (rubash#880 review: single-stepping
                            // here let `\`` early-close the backtick and the
                            // tail then early-closed the `$()`).
                            Some(escaped) => {
                                simulated.push(c);
                                simulated.push(escaped);
                                *index += 2;
                                continue;
                            }
                            None => {
                                simulated.push(c);
                                *index += 1;
                                continue;
                            }
                        }
                    }
                    simulated.push(c);
                    *index += 1;
                }
                word.clear();
                word_boundary = false;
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
