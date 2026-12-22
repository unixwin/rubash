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
                    .is_some_and(|c| matches!(c, ' ' | '\t' | '\n' | '|')) =>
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
pub(in crate::executor) fn mark_quoted_ifs_from_raw(
    raw: &str,
    cooked_with_marks: &str,
    ifs: &str,
    posix: bool,
) -> String {
    mark_quoted_ifs_from_raw_checked(raw, cooked_with_marks, ifs, posix).0
}

/// Same as [`mark_quoted_ifs_from_raw`], returning `(marked, simulation_ok)`
/// where `simulation_ok` is `true` iff the raw-to-cooked quote-removal
/// simulation matched `cooked` and quoted IFS/expansion-site marks were
/// applied (rubash#3263: callers must not infer simulation success from the
/// mere presence of `IFS_GLUE`, because `mark_literal_ifs_chars` places
/// `IFS_GLUE` on literal non-whitespace IFS chars even when the quoted-IFS
/// simulation bails out).
pub(in crate::executor) fn mark_quoted_ifs_from_raw_checked(
    raw: &str,
    cooked_with_marks: &str,
    ifs: &str,
    posix: bool,
) -> (String, bool) {
    use crate::executor::markers::{
        ANSI_C_IFS_GUARD, CTLESC, DATA_BACKSLASH, DATA_BACKTICK, DATA_DOLLAR, DATA_DQUOTE,
        DATA_SQUOTE, IFS_GLUE, PARAM_NAME_END_MARKER, QUOTED_EXPANSION_SITE, QUOTED_NULL_MARKER,
    };

    const fn is_name_start(c: char) -> bool {
        c == '_' || c.is_ascii_alphabetic()
    }
    const fn is_name_byte(c: char) -> bool {
        c.is_ascii_alphanumeric() || c == '_'
    }

    // Strip existing \x1c marks to get the base cooked word for comparison.
    let cooked: String = cooked_with_marks.replace(IFS_GLUE, "");

    let raw_chars: Vec<char> = raw.chars().collect();
    let mut simulated = String::with_capacity(raw.len());
    // Positions in `simulated` that were inside quotes and are IFS chars.
    let mut quoted_ifs_positions = Vec::new();
    // rubash#2706: byte positions in `simulated` of expansion
    // introducers (`$`, backtick) whose site is inside a quoted span.
    // GNU's walk tracks each site's quoting itself and adds a quoted
    // site's result through add_quoted_string (subst.c:11862); the
    // cooked word has lost the quote characters, so the site verdict
    // is carried in-band as QUOTED_EXPANSION_SITE and the expansion
    // walkers IFS-protect that one result span. `$@`/`$*` sites are
    // NOT recorded: their results are assembled by the positional
    // junction machinery, not spliced as one string.
    let mut quoted_expansion_sites = Vec::new();
    // rubash#4682: byte positions in `simulated` where an empty quoted span
    // (`''`, `""`, `$''`, `$""`) occurred, so field splitting preserves the
    // quoted-null anchor when adjacent to an unquoted expansion.
    let mut quoted_null_positions = Vec::new();
    let mut single_open_pos: Option<usize> = None;
    let mut double_open_pos: Option<usize> = None;
    let mut index = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    // The walk's pending_name: the emitted tail is an unbraced `$name`, so
    // the next trigger arm emits PARAM_NAME_END_MARKER first (outer `$` /
    // `'` / `"` / `\` arms, and the closing `"` of a double-quote span).
    let mut pending_name = false;

    // Push one quoted-span char, recording its position when it is an IFS
    // char. The position is the BYTE offset in `simulated` (which the
    // equality guard below pins to `cooked`), and the apply loop counts in
    // the same byte units (`ch.len_utf8()`) — a char-count basis desyncs the
    // moment a multi-byte char precedes the IFS char (rubash#876: with
    // IFS=' :', `"é a"$w` recorded the space at byte 2 but applied at char
    // 1, so the quoted space split). `recorded=false` covers the one shape
    // that protects itself and must never take a second glue: the
    // ANSI_C_IFS_GUARD blank pair — split sites convert the guard to
    // IFS_GLUE, and a doubled glue would spend the first glue on the second
    // and re-release the blank.
    fn push_quoted_char(
        simulated: &mut String,
        quoted_ifs_positions: &mut Vec<usize>,
        ch: char,
        ifs: &str,
        recorded: bool,
    ) {
        if recorded && ifs.contains(ch) {
            quoted_ifs_positions.push(simulated.len());
        }
        simulated.push(ch);
    }

    while index < raw_chars.len() {
        let ch = raw_chars[index];
        if ch == '\\' {
            // Backslash: quote-state dispatch, arm-for-arm with the lexer
            // walk (lexer/quotes.rs remove_shell_quotes `\` arm and
            // remove_double_quoted_into_cursor `\` arm).
            if pending_name && !in_single && !in_double {
                simulated.push(PARAM_NAME_END_MARKER);
                pending_name = false;
            }
            let next = raw_chars.get(index + 1).copied();
            if in_single {
                // Single-quote span: a backslash is ordinary span data.
                // GNU calls string_extract_single_quoted with allowesc=0
                // (subst.c:1088, subst.c:11887), so the backslash neither
                // escapes nor consumes the following byte; the extracted
                // span is then quoted byte-by-byte by quote_string
                // (subst.c:4773). Consume only the backslash here and let
                // the next byte take its normal single-quoted arm, so an
                // IFS byte after `\` is recorded as quoted and a closing
                // quote still closes the span.
                push_quoted_char(&mut simulated, &mut quoted_ifs_positions, ch, ifs, true);
                index += 1;
                continue;
            }
            if in_double {
                // The walk's dquote `\` arm clears a pending name silently
                // (no PARAM_NAME_END_MARKER inside the span).
                pending_name = false;
                match next {
                    Some('\\') => simulated.push(DATA_BACKSLASH),
                    Some('"') => simulated.push(DATA_DQUOTE),
                    Some('$') => simulated.push(DATA_DOLLAR),
                    Some('`') => simulated.push(DATA_BACKTICK),
                    // \<newline> line continuation: both bytes drop.
                    Some('\n') => {
                        index += 2;
                        continue;
                    }
                    // Any other escaped char keeps the backslash; the
                    // payload is processed by the default arm on the next
                    // iteration (walk dquote `\` else arm).
                    _ => {
                        simulated.push(ch);
                        index += 1;
                        continue;
                    }
                }
                index += 2;
                continue;
            }
            // Outside quotes (walk outer `\` arm).
            match next {
                // The five expansion-trigger bytes cook to their carriers and
                // consume BOTH bytes — leaving the escaped char to the next
                // iteration would let a data `\'` toggle the quote state and
                // desync every later arm (probe 2026-10-19:
                // `\'${x//"'"/...}}\'` bailed its quoted trailing space).
                Some(c @ ('$' | '`' | '\'' | '"' | '\\')) => {
                    simulated.push(match c {
                        '$' => DATA_DOLLAR,
                        '`' => DATA_BACKTICK,
                        '\'' => DATA_SQUOTE,
                        '"' => DATA_DQUOTE,
                        _ => DATA_BACKSLASH,
                    });
                    index += 2;
                    continue;
                }
                // Escaped IFS whitespace is quoted data: it travels as the
                // ANSI_C_IFS_GUARD pair and is self-guarded at split time
                // (rubash#742) — no extra mark recorded.
                Some(b @ (' ' | '\t' | '\n')) => {
                    simulated.push(ANSI_C_IFS_GUARD);
                    simulated.push(b);
                    index += 2;
                    continue;
                }
                // GNU parse.y:5694-5706 got_escaped_character marks
                // pattern-significant escaped chars with CTLESC.
                Some(
                    b @ ('*' | '?' | '[' | ']' | '@' | '+' | '!' | '(' | ')' | '|' | '/' | '-'
                    | '^' | '.' | '=' | ':'),
                ) => {
                    simulated.push(CTLESC);
                    push_quoted_char(&mut simulated, &mut quoted_ifs_positions, b, ifs, true);
                    index += 2;
                    continue;
                }
                // Any other escaped char is quoted data (push the char, drop
                // the backslash).
                Some(b) => {
                    push_quoted_char(&mut simulated, &mut quoted_ifs_positions, b, ifs, true);
                    index += 2;
                    continue;
                }
                // Trailing backslash: the walk pushes it verbatim.
                None => simulated.push(ch),
            }
            index += 1;
            continue;
        }
        if ch == '$' {
            if in_single {
                // Single-quote span: `$` is span data cooked to DATA_DOLLAR.
                simulated.push(DATA_DOLLAR);
                index += 1;
                continue;
            }
            // Outer walk `$` arm: a pending unbraced name ends here.
            if !in_double && pending_name {
                simulated.push(PARAM_NAME_END_MARKER);
            }
            pending_name = false;
            match raw_chars.get(index + 1) {
                Some('{') => {
                    if in_double {
                        quoted_expansion_sites.push(simulated.len());
                    }
                    // ${...} — verbatim copy through the cook's own span
                    // boundary. The walk routes `${` to
                    // copy_braced_parameter_unquoted (outer) /
                    // copy_braced_parameter_after_dollar (inside "..."):
                    // the same cursor functions own the end here (GNU
                    // parse.y:3877 parse_matched_pair P_FIRSTCLOSE|
                    // P_DOLBRACE — '...'/"..."/`...`/$'...' spans, $(...)/
                    // <(...)/>(...) units and nested ${...} are skipped
                    // opaquely, and a bare `{` never nests). The previous
                    // naive `{`/`}` depth scan counted a `}` inside those
                    // opaque regions, closed the span early, re-walked the
                    // tail as outer text, desynced `simulated` from
                    // `cooked` and bailed the whole mark pass — the quoted
                    // IFS char then split ("a b"${x:-'}'}$w → <a> <bVp>
                    // <q>, rubash#977).
                    let byte_index = raw_chars[..index]
                        .iter()
                        .map(|c| c.len_utf8())
                        .sum::<usize>();
                    let rest = if in_double {
                        crate::lexer::quotes::copy_braced_parameter_after_dollar_cursor(
                            &mut simulated,
                            &raw[byte_index..],
                            posix,
                        )
                    } else {
                        crate::lexer::quotes::copy_braced_parameter_unquoted_cursor(
                            &mut simulated,
                            &raw[byte_index..],
                        )
                    };
                    index += raw[byte_index..raw.len() - rest.len()].chars().count();
                    continue;
                }
                Some('(') => {
                    if in_double {
                        quoted_expansion_sites.push(simulated.len());
                    }
                    // $(...) — verbatim span copy, case-aware (arm-for-arm
                    // with lexer/quotes.rs copy_dollar_paren_body_raw; GNU
                    // parse.y:4451 parse_comsub + parse.y:3465-3468
                    // special_case_tokens via update_command_substitution_case_depth).
                    // The naive depth count closed early on pattern parens in
                    // `$(case x in ...)` (rubash#880): the tail was re-walked
                    // as outer text, so a `\`/`"`/`'` there desynced the cook
                    // and the equality guard bailed, splitting quoted IFS.
                    simulated.push(ch);
                    simulated.push('(');
                    index += 2;
                    copy_comsub_body_verbatim_for_ifs_marking(
                        &mut simulated,
                        &raw_chars,
                        &mut index,
                    );
                    continue;
                }
                // $'...' — the cook decodes the span through the ANSI-C
                // pipeline and quotes every decoded byte
                // (escape_decoded_ansi_c_quotes): decoded quote/dollar/
                // backtick chars arrive as their carriers, decoded blanks as
                // ANSI_C_IFS_GUARD pairs (self-guarded), decoded glob chars
                // as CTLESC pairs. Span extraction keeps `\`+char pairs for
                // the decoder (decode_ansi_c_span_cursor).
                Some('\'') if !in_double => {
                    let mut body = String::new();
                    index += 2;
                    let mut escaped = false;
                    while index < raw_chars.len() {
                        let c = raw_chars[index];
                        if escaped {
                            escaped = false;
                            body.push('\\');
                            body.push(c);
                            index += 1;
                            continue;
                        }
                        if c == '\\' {
                            escaped = true;
                            index += 1;
                            continue;
                        }
                        if c == '\'' {
                            index += 1;
                            break;
                        }
                        body.push(c);
                        index += 1;
                    }
                    if escaped {
                        body.push('\\');
                    }
                    let decoded = crate::lexer::quotes::escape_decoded_ansi_c_quotes(
                        &crate::lexer::ansi::decode_ansi_c_quoted(&body),
                    );
                    if decoded.is_empty() {
                        quoted_null_positions.push(simulated.len());
                    }
                    let mut guarded = false;
                    for c in decoded.chars() {
                        // A char right behind ANSI_C_IFS_GUARD is already
                        // protected; a second mark would double-guard it.
                        push_quoted_char(
                            &mut simulated,
                            &mut quoted_ifs_positions,
                            c,
                            ifs,
                            !guarded,
                        );
                        guarded = c == ANSI_C_IFS_GUARD;
                    }
                    continue;
                }
                // $"..." — locale quoting: the `$` drops and the span cooks
                // with the double-quote rules (walk dispatches into
                // remove_double_quoted_into_cursor).
                Some('"') if !in_double => {
                    index += 2;
                    in_double = true;
                    double_open_pos = Some(simulated.len());
                    continue;
                }
                _ => {}
            }
            if in_double {
                // Double-quote span `$` rules (walk dquote `$` arm).
                match raw_chars.get(index + 1) {
                    // Special parameters travel as the raw pair.
                    Some(c @ ('?' | '$' | '!' | '#' | '-' | '@' | '*' | '0'..='9')) => {
                        // rubash#2706: record the quoted site (except
                        // $@/$* — positional junction machinery, see
                        // the quoted_expansion_sites declaration).
                        if !matches!(c, '@' | '*') {
                            quoted_expansion_sites.push(simulated.len());
                        }
                        simulated.push(ch);
                        simulated.push(*c);
                        index += 2;
                    }
                    Some(c) if is_name_start(*c) => {
                        quoted_expansion_sites.push(simulated.len());
                        simulated.push(ch);
                        pending_name = true;
                        index += 1;
                    }
                    // A `$` that starts no expansion is literal data
                    // (GNU parse.y skip_double_quoted) — DATA_DOLLAR.
                    _ => {
                        simulated.push(DATA_DOLLAR);
                        index += 1;
                    }
                }
                continue;
            }
            // Outside quotes: `$` copies raw; a name-start follower arms
            // pending_name so the next trigger emits PARAM_NAME_END_MARKER
            // (walk outer `$` arm; the name bytes themselves flow through
            // the default arm).
            simulated.push(ch);
            pending_name = raw_chars.get(index + 1).is_some_and(|c| is_name_start(*c));
            index += 1;
            continue;
        }
        if ch == '`' && !in_single {
            // Backtick span — the walker routes both the outer `` ` `` arm
            // and the dquote preserve_backticks arm through
            // copy_backtick_body_cursor(dq=in_double): `\<newline>` and
            // `\<CRLF>` elide under either flag, and `\"` folds to a bare
            // `"` only in the dquote arm (GNU subst.c:921-931
            // string_extract_double_quoted stripdq; rubash#880). Simulate
            // the same rewrites so the equality guard below sees the cooked
            // bytes the walker produced (no PARAM_NAME_END_MARKER emission).
            if in_double {
                quoted_expansion_sites.push(simulated.len());
            }
            pending_name = false;
            simulated.push(ch);
            index += 1;
            while index < raw_chars.len() && raw_chars[index] != '`' {
                if raw_chars[index] == '\\' {
                    match raw_chars.get(index + 1).copied() {
                        // dq fold: \" → " (the dquote scan already consumed
                        // the escape; the cooked body holds a bare 0x22, not
                        // a DATA_DQUOTE carrier — the fold produced real
                        // data, so the simulator must push the same byte).
                        Some('"') if in_double => {
                            simulated.push('"');
                            index += 2;
                            continue;
                        }
                        // \<newline> / \<CRLF> elision
                        // (copy_backtick_body_cursor swallows the bytes
                        // under either dq flag).
                        Some('\n') => {
                            index += 2;
                            continue;
                        }
                        Some('\r') if raw_chars.get(index + 2) == Some(&'\n') => {
                            index += 3;
                            continue;
                        }
                        // Any other escaped char travels as a verbatim
                        // pair — consumed together so an escaped `` ` ``
                        // cannot close the span early.
                        Some(escaped) => {
                            simulated.push(raw_chars[index]);
                            simulated.push(escaped);
                            index += 2;
                            continue;
                        }
                        // Trailing backslash: pushed verbatim.
                        None => {
                            simulated.push(raw_chars[index]);
                            index += 1;
                            continue;
                        }
                    }
                }
                simulated.push(raw_chars[index]);
                index += 1;
            }
            if index < raw_chars.len() {
                simulated.push(raw_chars[index]);
                index += 1;
            }
            continue;
        }
        if ch == '\'' && !in_double {
            if pending_name {
                simulated.push(PARAM_NAME_END_MARKER);
            }
            pending_name = false;
            if in_single {
                if single_open_pos.take() == Some(simulated.len()) {
                    quoted_null_positions.push(simulated.len());
                }
                in_single = false;
            } else {
                single_open_pos = Some(simulated.len());
                in_single = true;
            }
            index += 1; // drop the quote
            continue;
        }
        if ch == '"' && !in_single {
            if in_double {
                // Closing `"` of a double-quote span (walk dquote `"` arm).
                if pending_name {
                    simulated.push(PARAM_NAME_END_MARKER);
                }
                pending_name = false;
                if double_open_pos.take() == Some(simulated.len()) {
                    quoted_null_positions.push(simulated.len());
                }
                in_double = false;
            } else {
                // Opening `"` (walk outer `"` arm).
                if pending_name {
                    simulated.push(PARAM_NAME_END_MARKER);
                }
                pending_name = false;
                double_open_pos = Some(simulated.len());
                in_double = true;
            }
            index += 1; // drop the quote
            continue;
        }
        // Regular char, by span context.
        if in_single {
            // Single-quote span: only the three expansion-trigger bytes cook
            // to carriers (walk `'` span loop); everything else is quoted
            // data.
            match ch {
                '`' => simulated.push(DATA_BACKTICK),
                '"' => simulated.push(DATA_DQUOTE),
                _ => push_quoted_char(&mut simulated, &mut quoted_ifs_positions, ch, ifs, true),
            }
            index += 1;
            continue;
        }
        if in_double {
            // Double-quote span: `'` cooks to DATA_SQUOTE and the glob set
            // to CTLESC pairs (walk dquote arms); everything else is quoted
            // data. pending_name continues only through name bytes.
            match ch {
                '\'' => {
                    pending_name = false;
                    simulated.push(DATA_SQUOTE);
                }
                '*' | '?' | '[' | '@' | '+' | '!' => {
                    pending_name = false;
                    simulated.push(CTLESC);
                    push_quoted_char(&mut simulated, &mut quoted_ifs_positions, ch, ifs, true);
                }
                _ => push_quoted_char(&mut simulated, &mut quoted_ifs_positions, ch, ifs, true),
            }
            if !matches!(ch, '*' | '?' | '[' | '@' | '+' | '!' | '\'') {
                pending_name = pending_name && is_name_byte(ch);
            }
            index += 1;
            continue;
        }
        // Outside quotes: literal character (mark_literal_ifs_chars owns
        // the literal IFS marks; nothing recorded here). pending_name
        // continues only through name bytes (walk span arm's name-run
        // logic).
        pending_name = pending_name && is_name_byte(ch);
        simulated.push(ch);
        index += 1;
    }
    // Only apply if our simulation matches the actual cooked word.
    if simulated != cooked {
        return (cooked_with_marks.to_string(), false);
    }
    // Apply \x1c marks at the recorded positions. The cooked_with_marks may
    // already have marks from mark_literal_ifs_chars; we need to account for
    // them when mapping positions — and a char those marks already protect
    // must NOT be marked again: the splitter consumes each glue as "protect
    // the next char", so a doubled glue spends the first glue on the second
    // and releases the IFS char itself (rubash#868 battery: IFS=:,
    // `"a:b"$w` split its quoted colon through exactly that double mark).
    // Positions are byte offsets in `cooked` (== `simulated`, rubash#876):
    // IFS_GLUE is skipped without advancing the counter, every other char
    // advances it by its UTF-8 length, so the counter always names the byte
    // offset of the current char.
    let mut result = String::with_capacity(cooked_with_marks.len() + quoted_ifs_positions.len());
    let mut cooked_pos = 0usize;
    let mut prev_glued = false;
    let quoted_set: std::collections::HashSet<usize> = quoted_ifs_positions.into_iter().collect();
    let site_set: std::collections::HashSet<usize> = quoted_expansion_sites.into_iter().collect();
    let null_set: std::collections::HashSet<usize> = quoted_null_positions.into_iter().collect();
    let mut emitted_null_pos: Option<usize> = None;
    for ch in cooked_with_marks.chars() {
        if !prev_glued && null_set.contains(&cooked_pos) && emitted_null_pos != Some(cooked_pos) {
            result.push(QUOTED_NULL_MARKER);
            emitted_null_pos = Some(cooked_pos);
        }
        if ch == IFS_GLUE {
            result.push(ch);
            // Next char is the protected one; don't advance cooked_pos yet.
            prev_glued = true;
            continue;
        }
        // rubash#2706: the site marker goes immediately before the
        // expansion introducer so the walkers' one-shot flag attaches
        // to exactly that expansion.
        if site_set.contains(&cooked_pos) {
            result.push(QUOTED_EXPANSION_SITE);
        }
        if quoted_set.contains(&cooked_pos) && !prev_glued {
            result.push(IFS_GLUE);
        }
        result.push(ch);
        prev_glued = false;
        cooked_pos += ch.len_utf8();
    }
    if null_set.contains(&cooked_pos) && emitted_null_pos != Some(cooked_pos) {
        result.push(QUOTED_NULL_MARKER);
    }
    (result, true)
}

/// Strip \x1c IFS-protection markers from a string. Used for non-field-split
/// return paths where the markers served their purpose (or were never
/// needed) and must not leak into command arguments or assignment values.
/// The ANSI-C_IFS_GUARD pairs (decoded `$'...'` blanks, rubash#379) drop
/// their guard the same way, keeping the blank itself.
pub(super) fn strip_ifs_protection_markers(value: &str) -> std::borrow::Cow<'_, str> {
    // Borrowing form (same contract as markers::cow_replace): a word
    // carrying neither IFS_GLUE nor an ANSI_C_IFS_GUARD pair is returned
    // borrowed, sparing the hot tail (every expanded operand) two
    // allocations + two scans. A marked word keeps the exact old
    // pipeline (glue removal, then guard strip).
    let has_quoted_null = crate::executor::markers::contains_bare_sentinel(
        value,
        crate::executor::markers::QUOTED_NULL_MARKER,
    );
    if !value.contains(crate::executor::markers::IFS_GLUE)
        && !value.contains(crate::executor::markers::ANSI_C_IFS_GUARD)
        && !crate::executor::markers::contains_split_on_spaces_sentinel(value)
        && !has_quoted_null
    {
        return std::borrow::Cow::Borrowed(value);
    }
    let stripped = crate::executor::markers::strip_ansi_c_ifs_guard(
        &crate::executor::markers::strip_split_on_spaces_sentinel(
            &value.replace(crate::executor::markers::IFS_GLUE, ""),
        ),
    );
    if has_quoted_null {
        std::borrow::Cow::Owned(crate::executor::markers::restore_bare_sentinels(
            &stripped,
            &[(crate::executor::markers::QUOTED_NULL_MARKER, "")],
        ))
    } else {
        std::borrow::Cow::Owned(stripped)
    }
}

pub(super) fn field_split_escaped_ifs(value: &str, ifs: Option<&str>) -> Vec<String> {
    const PROTECTED_IFS: char = crate::executor::markers::ESCAPED_IFS_GUARD;
    let ifs = ifs.unwrap_or(" \t\n");
    let mut protected = String::with_capacity(value.len());
    let chars = value.chars().collect::<Vec<_>>();
    let mut index = 0;
    while index < chars.len() {
        if chars[index] == '\\' && chars.get(index + 1).is_some_and(|next| ifs.contains(*next)) {
            protected.push(PROTECTED_IFS);
            protected.push(chars[index + 1]);
            index += 2;
        } else {
            protected.push(chars[index]);
            index += 1;
        }
    }

    field_split_values_with_ifs(&protected, Some(ifs))
        .into_iter()
        .map(|field| field.replace(PROTECTED_IFS, "").chars().collect::<String>())
        .collect()
}

pub(super) fn expanded_ends_with_ifs_separator(expanded: &str, executor: &Executor) -> bool {
    let chars: Vec<char> = expanded.chars().collect();
    let Some(last) = chars.last().copied() else {
        return false;
    };
    // A \x1c-protected literal IFS char (or an ANSI-C_IFS_GUARD-decoded
    // blank) at the end is data, not a separator.
    if chars.len() >= 2
        && (chars[chars.len() - 2] == crate::executor::markers::IFS_GLUE
            || chars[chars.len() - 2] == crate::executor::markers::ANSI_C_IFS_GUARD)
    {
        return false;
    }
    executor
        .shell_state
        .env_vars
        .get("IFS")
        .map(String::as_str)
        .unwrap_or(" \t\n")
        .contains(last)
}

pub(super) fn skip_raw_command_substitution(chars: &[char], mut index: usize) -> usize {
    let mut depth = 1usize;
    while index < chars.len() {
        match chars[index] {
            '\'' => {
                index = skip_raw_quote(chars, index + 1, '\'');
                continue;
            }
            '"' => {
                index = skip_raw_quote(chars, index + 1, '"');
                continue;
            }
            '`' => {
                index = skip_raw_backtick(chars, index + 1);
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'\'') => {
                index = skip_raw_ansi_c_span(chars, index + 2);
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'(') => {
                depth += 1;
                index += 2;
                continue;
            }
            ')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return index + 1;
                }
            }
            '\\' => index += 1,
            _ => {}
        }
        index += 1;
    }
    index
}

pub(super) fn skip_raw_braced_parameter(chars: &[char], mut index: usize) -> usize {
    let mut depth = 1usize;
    while index < chars.len() {
        match chars[index] {
            // The skip_* helpers return one past the closing quote;
            // that position is the next UNEXAMINED character (often
            // the closing `}` itself), so these arms must not fall
            // through to the trailing `index += 1` — doing so jumped
            // over the brace, desynced the span, and let the returned
            // endpoint overshoot the word end (rubash#4452).
            '\'' => {
                index = skip_raw_quote(chars, index + 1, '\'');
                continue;
            }
            '"' => {
                index = skip_raw_quote(chars, index + 1, '"');
                continue;
            }
            '`' => {
                index = skip_raw_backtick(chars, index + 1);
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'{') => {
                depth += 1;
                index += 2;
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'(') => {
                index = skip_raw_command_substitution(chars, index + 2);
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'\'') => {
                index = skip_raw_ansi_c_span(chars, index + 2);
                continue;
            }
            '$' if chars.get(index + 1) == Some(&'"') => {
                index = skip_raw_quote(chars, index + 2, '"');
                continue;
            }
            '}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return index + 1;
                }
            }
            '\\' => index += 1,
            _ => {}
        }
        index += 1;
    }
    index
}

fn skip_raw_quote(chars: &[char], mut index: usize, quote: char) -> usize {
    while index < chars.len() {
        if chars[index] == '\\' && quote != '\'' {
            index += 2;
            continue;
        }
        if chars[index] == quote {
            return index + 1;
        }
        index += 1;
    }
    index
}

pub(super) fn skip_raw_backtick(chars: &[char], mut index: usize) -> usize {
    while index < chars.len() {
        if chars[index] == '\\' {
            index += 2;
            continue;
        }
        if chars[index] == '`' {
            return index + 1;
        }
        index += 1;
    }
    index
}

/// Skip a raw `$'...'` span (index just past the opening `$'`): GNU
/// parse.y:5546-5558 hands the span to parse_matched_pair with P_ALLOWESC,
/// so a backslash escapes the next character (`\'` does not close) and the
/// closing `'` ends the span. Quotes inside the span are decoded DATA, not
/// outer word quoting.
pub(super) fn skip_raw_ansi_c_span(chars: &[char], mut index: usize) -> usize {
    while index < chars.len() {
        if chars[index] == '\\' {
            index = (index + 2).min(chars.len());
            continue;
        }
        if chars[index] == '\'' {
            return index + 1;
        }
        index += 1;
    }
    index
}

/// One emission in the `${param OP word}` alternate merge stream.
pub(super) enum AlternateEmit {
    /// Literal source text or an expanded field: glues to the open field
    /// or opens a new one.
    Text(String),
    /// A collapsed boundary (an ambient-IFS whitespace run, or an internal
    /// field edge inside a piece): closes the open field without
    /// producing an empty one.
    WordBoundary,
    /// A non-whitespace IFS delimiter: closes the current slot and
    /// materializes it — GNU keeps the empty field a delimiter pair
    /// bounds (`x::y` -> x, "", y) and even a leading one (`:x` -> "", x;
    /// measured GNU 5.3.20).
    DelimBoundary,
}

pub(super) enum AlternatePiece {
    /// Source text outside every quote: expands, then splits on every
    /// ambient IFS char — expand_string_for_rhs runs the alternate under
    /// W_NOSPLIT2, so add_ifs_character leaves literal IFS bytes raw
    /// (subst.c:4462-4501, :11950-11980).
    Unquoted(String),
    /// A `'...'`, `"..."`, `$'...'` or `$"..."` span including its
    /// delimiters: its expanded fields stay whole.
    Quoted(String),
}

/// Split an alternate raw word at its top-level quote toggles. `$()`,
/// `${}` and backtick bodies are opaque (a quote char inside an expansion
/// does not toggle the word's quote state). `squotes_literal` is the
/// `"${...}"`-outer case where `'` is an ordinary character (it never
/// opens a quote inside double quotes), so only `"`-spans become Quoted
/// pieces.
pub(super) fn segment_alternate_raw(raw: &str, squotes_literal: bool) -> Vec<AlternatePiece> {
    let chars: Vec<char> = raw.chars().collect();
    let mut pieces = Vec::new();
    let mut current = String::new();
    let mut index = 0usize;
    macro_rules! flush {
        () => {
            if !current.is_empty() {
                pieces.push(AlternatePiece::Unquoted(std::mem::take(&mut current)));
            }
        };
    }
    while index < chars.len() {
        let ch = chars[index];
        let dollar_quoted =
            ch == '$' && index + 1 < chars.len() && matches!(chars[index + 1], '\'' | '"');
        if ch == '"' || (ch == '\'' && !squotes_literal) || dollar_quoted {
            flush!();
            let start = index;
            let quote = if dollar_quoted {
                index += 1;
                chars[index]
            } else {
                ch
            };
            index += 1;
            while index < chars.len() {
                if chars[index] == '\\' && (quote != '\'' || dollar_quoted) {
                    index += 2;
                    continue;
                }
                // Inside a double-quoted span, `$(...)`, `${...}` and
                // backtick bodies are opaque exactly as in the Unquoted
                // scan below: a quote byte inside one does not close this
                // span. Without the skip, the inner `\"` of
                // `"$(printf '%s' "$@")"` closes the span early and the
                // `$@` falls into an Unquoted piece, where it is
                // list-expanded in the open (GNU: one field `AB`).
                if quote == '"'
                    && (chars[index] == '`'
                        || (chars[index] == '$'
                            && matches!(chars.get(index + 1), Some('(') | Some('{'))))
                {
                    index = balanced_alternate_span_end(&chars, index);
                    continue;
                }
                if chars[index] == quote {
                    index += 1;
                    break;
                }
                index += 1;
            }
            pieces.push(AlternatePiece::Quoted(
                chars[start..index.min(chars.len())].iter().collect(),
            ));
        } else if ch == '\\' {
            current.push(ch);
            if index + 1 < chars.len() {
                current.push(chars[index + 1]);
            }
            index += 2;
        } else if ch == '`' || (ch == '$' && matches!(chars.get(index + 1), Some('(') | Some('{')))
        {
            let end = balanced_alternate_span_end(&chars, index);
            for ch in &chars[index..end.min(chars.len())] {
                current.push(*ch);
            }
            index = end;
        } else {
            current.push(ch);
            index += 1;
        }
    }
    flush!();
    pieces
}

/// End offset of a `$(...)`, `${...}` or backtick span starting at index.
pub(super) fn balanced_alternate_span_end(chars: &[char], index: usize) -> usize {
    match chars[index] {
        '`' => skip_raw_backtick(chars, index + 1),
        '$' if chars.get(index + 1) == Some(&'(') => {
            skip_raw_command_substitution(chars, index + 2)
        }
        '$' if chars.get(index + 1) == Some(&'{') => skip_raw_braced_parameter(chars, index + 2),
        _ => index + 1,
    }
}

/// End offset of an unquoted list-expansion token starting at index
/// (`$@`, `$*`, `${@...}`, `${*...}`, `${name[@]}`, `${name[*]}`), or
/// None when the char does not start one.
pub(super) fn unquoted_list_token_end(chars: &[char], index: usize) -> Option<usize> {
    if chars[index] != '$' {
        return None;
    }
    match chars.get(index + 1) {
        Some('@') | Some('*') => Some(index + 2),
        Some('{') => {
            let end = skip_raw_braced_parameter(chars, index + 2);
            if end <= index + 2 {
                return None;
            }
            let inner: String = chars[index + 2..end - 1].iter().collect();
            if inner.starts_with('@') || inner.starts_with('*') {
                return Some(end);
            }
            for marker in ["[@]", "[*]"] {
                if let Some(pos) = inner.find(marker) {
                    if crate::executor::support_names::is_shell_name(&inner[..pos]) {
                        return Some(end);
                    }
                }
            }
            None
        }
        _ => None,
    }
}

/// Whether unquoted source text carries a list expansion (`$@`, `$*`,
/// `${name[@]}` ...) at its top level.
pub(super) fn unquoted_alternate_text_has_list(text: &str, squotes_literal: bool) -> bool {
    let chars: Vec<char> = text.chars().collect();
    let mut index = 0usize;
    while index < chars.len() {
        match chars[index] {
            '\\' => index += 2,
            '\'' => {
                if squotes_literal {
                    index += 1;
                } else {
                    index = skip_raw_quote(&chars, index + 1, '\'');
                }
            }
            '"' => index = skip_raw_quote(&chars, index + 1, '"'),
            '`' => index = skip_raw_backtick(&chars, index + 1),
            '$' if matches!(chars.get(index + 1), Some('\'') | Some('"')) => {
                index += 2;
            }
            '$' if chars.get(index + 1) == Some(&'(') => {
                index = skip_raw_command_substitution(&chars, index + 2);
            }
            '$' => {
                if unquoted_list_token_end(&chars, index).is_some() {
                    return true;
                } else if chars.get(index + 1) == Some(&'{') {
                    index = skip_raw_braced_parameter(&chars, index + 2);
                } else {
                    index += 1;
                }
            }
            _ => index += 1,
        }
    }
    false
}

/// Whether the body of a `"`-wrapped alternate fragment (the text
/// between the outer quotes) carries a `$@`/`$*`-class list reference at
/// its own top level. The body is double-quoted context: `'` is an
/// ordinary character and a nested `"` span's content scans with this
/// same rule, but `$(...)` and backtick bodies are opaque — a list token
/// inside a command substitution belongs to that sub-expansion and
/// expands correctly through the posix scalar shortcut. A `${...}` span
/// is checked for the list forms at its opener (`${@...}`,
/// `${name[@]}`) and its inner text is then scanned with the same rule,
/// so an alternate nested inside it still counts (`"${w-$@}"` is a list
/// alternate). Mirrors the span machinery of
/// `unquoted_alternate_text_has_list`.
pub(super) fn quoted_alternate_body_has_list(body: &str) -> bool {
    let chars: Vec<char> = body.chars().collect();
    let mut index = 0usize;
    while index < chars.len() {
        match chars[index] {
            '\\' => index += 2,
            '`' => index = skip_raw_backtick(&chars, index + 1),
            '$' if chars.get(index + 1) == Some(&'(') => {
                index = skip_raw_command_substitution(&chars, index + 2);
            }
            '$' => {
                if unquoted_list_token_end(&chars, index).is_some() {
                    return true;
                } else if chars.get(index + 1) == Some(&'{') {
                    let end = skip_raw_braced_parameter(&chars, index + 2);
                    if end > index + 2 {
                        let inner: String = chars[index + 2..end - 1].iter().collect();
                        if quoted_alternate_body_has_list(&inner) {
                            return true;
                        }
                    }
                    index = end;
                } else {
                    index += 1;
                }
            }
            _ => index += 1,
        }
    }
    false
}

/// Whether a fragment raw produces a list expansion GNU would flag
/// *qdollaratp — an unquoted list token, or one inside a double-quoted
/// piece (parameter_brace_expand_rhs, subst.c:8023-8027). Single-quoted
/// pieces stay literal — except under `squotes_literal` (the rhs sits
/// inside the enclosing `"${...}"`, where a `'` is an ordinary character
/// and `$` inside still expands: `"${u- x:'$@' }"` -> `x 'p:q' 'r s'` on
/// GNU 5.3.20), where their inner text scans like unquoted text.
pub(super) fn alternate_raw_has_list_expansion(raw: &str, squotes_literal: bool) -> bool {
    segment_alternate_raw(raw, squotes_literal)
        .iter()
        .any(|piece| match piece {
            AlternatePiece::Unquoted(text) => {
                unquoted_alternate_text_has_list(text, squotes_literal)
            }
            AlternatePiece::Quoted(text) => {
                text.starts_with('"')
                    && text.len() >= 2
                    && unquoted_alternate_text_has_list(&text[1..text.len() - 1], true)
            }
        })
}

/// Whether a token `unquoted_list_token_end` accepted is of the `$@`
/// class (`$@`, `${@...}`, `${name[@]}`) — the only forms that set GNU's
/// has_dollar_at and fire the deferred non-whitespace-IFS split under a
/// quoted outer word (subst.c:12098-12160). `$*`/`${name[*]}` join into
/// one field and do not split the literal affixes (measured GNU 5.3.20:
/// `"${u- x:'$*' }"` -> one field `x:'p:q:r s'`).
fn alternate_list_token_is_at(chars: &[char], index: usize, end: usize) -> bool {
    match chars.get(index + 1) {
        Some('@') => true,
        Some('*') => false,
        Some('{') => {
            let inner: String = chars[index + 2..end - 1].iter().collect();
            if inner.starts_with('@') {
                return true;
            }
            if inner.starts_with('*') {
                return false;
            }
            match inner.find("[@]") {
                Some(pos) => crate::executor::support_names::is_shell_name(&inner[..pos]),
                None => false,
            }
        }
        _ => false,
    }
}

/// Whether unquoted source text carries a `$@`-class list expansion at
/// its top level.
pub(super) fn unquoted_alternate_text_has_dollar_at(text: &str, squotes_literal: bool) -> bool {
    let chars: Vec<char> = text.chars().collect();
    let mut index = 0usize;
    while index < chars.len() {
        match chars[index] {
            '\\' => index += 2,
            '\'' => {
                if squotes_literal {
                    index += 1;
                } else {
                    index = skip_raw_quote(&chars, index + 1, '\'');
                }
            }
            '"' => index = skip_raw_quote(&chars, index + 1, '"'),
            '`' => index = skip_raw_backtick(&chars, index + 1),
            '$' if matches!(chars.get(index + 1), Some('\'') | Some('"')) => {
                index += 2;
            }
            '$' if chars.get(index + 1) == Some(&'(') => {
                index = skip_raw_command_substitution(&chars, index + 2);
            }
            '$' => {
                if let Some(end) = unquoted_list_token_end(&chars, index) {
                    if alternate_list_token_is_at(&chars, index, end) {
                        return true;
                    }
                    index = end;
                } else if chars.get(index + 1) == Some(&'{') {
                    index = skip_raw_braced_parameter(&chars, index + 2);
                } else {
                    index += 1;
                }
            }
            _ => index += 1,
        }
    }
    false
}

/// Whether a fragment raw contains a `$@`-class expansion — unquoted,
/// inside `"..."`, or inside `'...'` when `squotes_literal` (see
/// `alternate_raw_has_list_expansion`).
pub(in crate::executor) fn alternate_raw_has_dollar_at(raw: &str, squotes_literal: bool) -> bool {
    segment_alternate_raw(raw, squotes_literal)
        .iter()
        .any(|piece| match piece {
            AlternatePiece::Unquoted(text) => {
                unquoted_alternate_text_has_dollar_at(text, squotes_literal)
            }
            AlternatePiece::Quoted(text) => {
                text.starts_with('"')
                    && text.len() >= 2
                    && unquoted_alternate_text_has_dollar_at(&text[1..text.len() - 1], true)
            }
        })
}

/// Parse a `${name OP rhs}` inner body for the `-`/`+` alternate family
/// whose rhs carries a `$@`-class list source (GNU
/// parameter_brace_expand_rhs, subst.c:7960-8070 -> expand_string_for_rhs
/// subst.c:4462-4501): only that shape splices rhs fields into the
/// enclosing word. Returns (name, rhs, use_when_set, require_non_empty).
pub(in crate::executor) fn embedded_braced_list_default_parts(
    inner: &str,
) -> Option<(&str, &str, bool, bool)> {
    if inner.contains("$(") || inner.contains('`') {
        return None;
    }
    [":-", "-"]
        .into_iter()
        .filter_map(|op| {
            crate::executor::expand_braced_ops::split_once_outside_subscript_str(inner, op)
                .map(|(name, rhs)| (name, rhs, false, op.starts_with(':')))
        })
        .min_by_key(|(name, _, _, _)| name.len())
}

pub(in crate::executor) fn embedded_braced_alternate_parts(
    inner: &str,
) -> Option<(&str, &str, bool, bool)> {
    for op in [":-", "-", ":+", "+"] {
        if let Some((name, rhs)) =
            crate::executor::expand_braced_ops::split_once_outside_subscript_str(inner, op)
        {
            if is_shell_name(name) && !rhs.is_empty() && alternate_raw_has_dollar_at(rhs, true) {
                return Some((name, rhs, op.contains('+'), op.starts_with(':')));
            }
        }
    }
    None
}

/// Merge the emission stream into result fields (slot model: a
/// non-whitespace IFS delimiter closes and pushes the pending slot even
/// when empty, an IFS-whitespace boundary closes it only when it holds
/// text, a trailing empty slot is dropped — measured GNU 5.3.20).
pub(super) fn merge_alternate_emits(emits: Vec<AlternateEmit>) -> Vec<String> {
    let mut result: Vec<String> = Vec::new();
    let mut current: Option<String> = None;
    for emit in emits {
        match emit {
            AlternateEmit::Text(text) => {
                current.get_or_insert_with(String::new).push_str(&text);
            }
            AlternateEmit::WordBoundary => {
                if let Some(slot) = current.take() {
                    result.push(slot);
                }
            }
            AlternateEmit::DelimBoundary => {
                result.push(current.take().unwrap_or_default());
            }
        }
    }
    if let Some(slot) = current {
        result.push(slot);
    }
    result
}

/// Scan expansion-produced text of an unquoted alternate piece for
/// ambient-IFS chars: whitespace IFS chars collapse to a boundary,
/// non-whitespace ones delimit — the rhs expands under W_NOSPLIT2 so
/// add_ifs_character leaves expansion-produced bytes raw in the istring
/// for the caller's split (subst.c:4462-4501, :11950-11980,
/// :12098-12160). In-band carriers keep themselves plus their payload
/// byte opaque so an escaped or protected character cannot delimit.
fn emit_alternate_scanned_text(text: &str, ifs_chars: &str, emits: &mut Vec<AlternateEmit>) {
    let Some(raw_byte_sentinel) =
        char::from_u32(crate::executor::substitution_metadata::RAW_BYTE_MARKER_ESCAPE)
    else {
        emits.push(AlternateEmit::Text(text.to_string()));
        return;
    };
    let mut chunk = String::new();
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ('\u{1}'..='\u{1f}').contains(&ch) || ch == raw_byte_sentinel {
            // Carrier byte: keep the marker and its payload opaque.
            chunk.push(ch);
            if let Some(payload) = chars.next() {
                chunk.push(payload);
            }
        } else if (raw_byte_sentinel..='\u{F8FF}').contains(&ch) {
            // Registry-zone marker without a payload byte.
            chunk.push(ch);
        } else if ifs_chars.contains(ch) {
            if !chunk.is_empty() {
                emits.push(AlternateEmit::Text(std::mem::take(&mut chunk)));
            }
            emits.push(if ch.is_whitespace() {
                AlternateEmit::WordBoundary
            } else {
                AlternateEmit::DelimBoundary
            });
        } else {
            chunk.push(ch);
        }
    }
    if !chunk.is_empty() {
        emits.push(AlternateEmit::Text(chunk));
    }
}

/// Emit the expansion fields an unquoted alternate piece produced.
/// Under a set IFS the fields rejoin on the IFS first char like GNU's
/// string_list_dollar_at PF_ASSIGNRHS join (subst.c:3020-3072) — the
/// raw join bytes then split again with the same rules — and every
/// unprotected IFS char in the joined text delimits. Under an empty IFS
/// nothing splits, but the `$@`/`${a[@]}` element boundaries GNU marked
/// with CTLNUL remain hard delimiters (subst.c:12153-12160).
pub(super) fn emit_unquoted_alternate_fields(
    fields: Vec<String>,
    ifs_chars: &str,
    emits: &mut Vec<AlternateEmit>,
) {
    if ifs_chars.is_empty() {
        for (index, field) in fields.into_iter().enumerate() {
            if index > 0 {
                emits.push(AlternateEmit::DelimBoundary);
            }
            emits.push(AlternateEmit::Text(field));
        }
        return;
    }
    let Some(ifs_first) = ifs_chars.chars().next() else {
        return;
    };
    let ifs_first = ifs_first.to_string();
    emit_alternate_scanned_text(&fields.join(&ifs_first), ifs_chars, emits);
}
