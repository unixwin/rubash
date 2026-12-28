use super::super::*;
use super::*;

/// Split the body of one double-quoted span around its unescaped `$@` /
/// `${@}` occurrences. Returns None when the body has no positional-at token
/// (the caller leaves the span as ordinary text) or when the body contains
/// anything this narrow path must not guess at: other `${...}` operator
/// forms, backticks, or backslash escapes.
pub(super) fn quoted_body_positional_at_segments<S: BuildHasher>(
    body: &[char],
    env_vars: &std::collections::HashMap<String, String, S>,
    nameref_target: &dyn Fn(&str) -> Option<String>,
    indirect_target: &dyn Fn(&str) -> Option<String>,
) -> Option<Vec<QuotedPositionalAtSegment>> {
    // rubash#4273: a quoted `$*` is claimed as a PositionalStar segment
    // only under a null IFS — the one cell where the plain walk
    // diverges from GNU (it takes the unquoted interp-888 dispatch and
    // joins with spaces). Under a non-null or unset IFS the plain
    // expansion already joins with IFS[0] into the single quoted word,
    // so the `$*` stays in its literal piece and expands there.
    let ifs_is_null = env_vars.get("IFS").is_some_and(|ifs| ifs.is_empty());
    let mut segments = Vec::new();
    let mut piece_start = 0usize;
    let mut index = 0usize;
    let mut saw_positional_at = false;

    while index < body.len() {
        match body[index] {
            '`' => return None,
            // GNU parse.y skip_double_quoted: inside `"..."` a backslash
            // only escapes `$`, `"`, `\`, `` ` `` and newline — a `\$` must
            // not be read as an expansion start; before any other
            // character the backslash is literal data and the next byte is
            // scanned normally.
            '\\' => match body.get(index + 1) {
                Some('$' | '"' | '\\' | '`' | '\n') => index += 2,
                _ => index += 1,
            },
            '$' if body.get(index + 1) == Some(&'{') => {
                if ifs_is_null
                    && body.get(index + 2) == Some(&'*')
                    && body.get(index + 3) == Some(&'}')
                {
                    push_body_piece(&mut segments, &body[piece_start..index], true)?;
                    segments.push(QuotedPositionalAtSegment::PositionalStar);
                    saw_positional_at = true;
                    index += 4;
                    piece_start = index;
                } else if body.get(index + 2) == Some(&'@') && body.get(index + 3) == Some(&'}') {
                    push_body_piece(&mut segments, &body[piece_start..index], true)?;
                    segments.push(QuotedPositionalAtSegment::PositionalAt(true));
                    saw_positional_at = true;
                    index += 4;
                    piece_start = index;
                } else {
                    let close = body[index + 2..].iter().position(|ch| *ch == '}')?;
                    // `${name[@]}` word-list source inside a larger quoted
                    // body (GNU subst.c: the `[@]` subscript produces one
                    // word per element inside double quotes).
                    let token = &body[index + 2..index + 2 + close];
                    if token.first() == Some(&'!') {
                        let ind_name: String = token[1..].iter().collect();
                        let is_plain_key_list = ind_name
                            .strip_suffix("[@]")
                            .or_else(|| ind_name.strip_suffix("[*]"))
                            .is_some_and(is_shell_name);
                        if let Some(target) = (!is_plain_key_list)
                            .then(|| indirect_list_target(indirect_target, &ind_name))
                            .flatten()
                        {
                            let segment = match target {
                                IndirectListTarget::ArrayAt(base) => {
                                    Some(QuotedPositionalAtSegment::ArrayAt(base, true))
                                }
                                IndirectListTarget::ArrayStar(base) => {
                                    Some(QuotedPositionalAtSegment::ArrayStar(base, true))
                                }
                                IndirectListTarget::PositionalAt => {
                                    Some(QuotedPositionalAtSegment::PositionalAt(true))
                                }
                                IndirectListTarget::PositionalStar if ifs_is_null => {
                                    Some(QuotedPositionalAtSegment::PositionalStar)
                                }
                                IndirectListTarget::PositionalStar => None,
                            };
                            if let Some(segment) = segment {
                                push_body_piece(&mut segments, &body[piece_start..index], true)?;
                                segments.push(segment);
                                saw_positional_at = true;
                                index += 2 + close + 1;
                                piece_start = index;
                                continue;
                            }
                        }
                    }
                    if token.len() > 3 && token[token.len() - 3..] == ['[', '@', ']'] {
                        let name: String = token[..token.len() - 3].iter().collect();
                        if is_shell_name(&name) {
                            push_body_piece(&mut segments, &body[piece_start..index], true)?;
                            segments.push(QuotedPositionalAtSegment::ArrayAt(name, true));

                            saw_positional_at = true;
                            index += 2 + close + 1;
                            piece_start = index;
                            continue;
                        }
                    }
                    // GNU subst.c:11730-11808 (expand_word_internal, the
                    // double-quote case): the whole quoted span is one
                    // recursively-expanded unit in which `$@`/`${@}` is the
                    // word-list split point and every other `${name...}`
                    // parameter is ordinary affix text around it — it stays
                    // part of the current literal piece and the segment
                    // expander expands it. Skip the unit brace-aware so a
                    // `$@` inside an operator word (`${a:-$@}`) belongs to
                    // that expansion, never to the top-level split
                    // (rubash#258 QRK_EMPTPPWRD: `"${v}$@${v}"` is 0 fields
                    // with no positional parameters and one word per
                    // parameter otherwise).
                    let rest: String = body[index + 2..].iter().collect();
                    {
                        let end_byte = super::parameter_ops::matching_parameter_brace(&rest)?;
                        // `@`-slice word-list source inside the quoted
                        // body (`"A|${a[@]:1:2}|B"`, rubash#1011): the
                        // brace-aware true inner keeps the @-list
                        // boundaries (subst.c:9050
                        // parameter_brace_substring), so affixes attach
                        // to the first/last element word. The naive `}`
                        // above may sit inside a nested expansion in the
                        // offset (`${a[@]:${i}}`), hence the re-scan —
                        // the shape gate below runs on the true span.
                        let true_inner = &rest[..end_byte];
                        if let Some(target) = at_slice_segment_body(true_inner, indirect_target) {
                            push_body_piece(&mut segments, &body[piece_start..index], true)?;
                            segments.push(match target {
                                AtSliceTarget::Array => QuotedPositionalAtSegment::ArrayAtSlice(
                                    true_inner.to_string(),
                                    true,
                                ),
                                AtSliceTarget::Positional => {
                                    QuotedPositionalAtSegment::PositionalAtSlice(
                                        true_inner.to_string(),
                                        true,
                                    )
                                }
                            });
                            saw_positional_at = true;
                            index += 2 + rest[..=end_byte].chars().count();
                            piece_start = index;
                            continue;
                        }
                        // Per-element-operator word-list source
                        // inside the quoted body
                        // (`"pre${arr[@]%.txt}"`, rubash#1456): same
                        // brace-aware true inner, same chk_atstar
                        // anchor as the slice gate above.
                        if at_modified_segment_body(true_inner, indirect_target) {
                            push_body_piece(&mut segments, &body[piece_start..index], true)?;
                            segments.push(QuotedPositionalAtSegment::AtModified(
                                true_inner.to_string(),
                                true,
                            ));
                            saw_positional_at = true;
                            index += 2 + rest[..=end_byte].chars().count();
                            piece_start = index;
                            continue;
                        }
                        // Embedded alternate rhs word-list source
                        // (`"pre${v- x:"$@" }post"`, rubash#3605):
                        // parameter_brace_expand_rhs splices the rhs
                        // fields into the enclosing quoted word.
                        let list_default =
                            super::command_prepare::embedded_braced_list_default_parts(true_inner)
                                .is_some_and(|(lhs, _, _, _)| {
                                    lhs == "@"
                                        || lhs.strip_suffix("[@]").is_some_and(is_shell_name)
                                        || lhs.strip_prefix('!').is_some_and(|holder| {
                                            matches!(
                                                indirect_list_target(indirect_target, holder),
                                                Some(
                                                    IndirectListTarget::ArrayAt(_)
                                                        | IndirectListTarget::PositionalAt
                                                )
                                            )
                                        })
                                });
                        if list_default
                            || super::command_prepare::embedded_braced_alternate_parts(true_inner)
                                .is_some()
                        {
                            push_body_piece(&mut segments, &body[piece_start..index], true)?;
                            segments.push(QuotedPositionalAtSegment::BracedAlternate(
                                true_inner.to_string(),
                                true,
                            ));
                            saw_positional_at = true;
                            index += 2 + rest[..=end_byte].chars().count();
                            piece_start = index;
                            continue;
                        }
                        index += 2 + rest[..=end_byte].chars().count();
                    }
                }
            }
            '$' if body.get(index + 1) == Some(&'(') => {
                // GNU subst.c: a `$@`/`${@}` inside `$(...)`/`$((...))`
                // belongs to the inner substitution's own expansion, not a
                // top-level positional word-list source — `"A=$(( $@ ))"`
                // expands the arith in place (array17.sub).
                index = crate::lexer::skip_parenthesized_unit_corrected(body, index + 1)
                    .unwrap_or(body.len());
            }
            '$' if body
                .get(index + 1)
                .is_some_and(|ch| is_shell_name_start(*ch)) =>
            {
                // `"$ref"` inside a larger quoted body: a nameref cell of
                // `arr[@]`/`arr[*]` is still a word-list source.
                let mut end = index + 1;
                while end < body.len() && is_shell_name_char(body[end]) {
                    end += 1;
                }
                let name: String = body[index + 1..end].iter().collect();
                if let Some((base, star)) = nameref_array_target(nameref_target, &name) {
                    push_body_piece(&mut segments, &body[piece_start..index], true)?;
                    segments.push(if star {
                        QuotedPositionalAtSegment::ArrayStar(base, true)
                    } else {
                        QuotedPositionalAtSegment::ArrayAt(base, true)
                    });
                    saw_positional_at = true;
                    index = end;
                    piece_start = index;
                    continue;
                }
                index += 1;
            }
            '$' if body.get(index + 1) == Some(&'@') => {
                push_body_piece(&mut segments, &body[piece_start..index], true)?;
                segments.push(QuotedPositionalAtSegment::PositionalAt(true));
                saw_positional_at = true;
                index += 2;
                piece_start = index;
            }
            // A quoted `$*` is a word-list-source sibling of `$@` for
            // segment purposes: it terminates the current literal piece
            // so the expander can splice the dollar_star join between
            // the affixes (rubash#4273).
            '$' if ifs_is_null && body.get(index + 1) == Some(&'*') => {
                push_body_piece(&mut segments, &body[piece_start..index], true)?;
                segments.push(QuotedPositionalAtSegment::PositionalStar);
                saw_positional_at = true;
                index += 2;
                piece_start = index;
            }
            _ => index += 1,
        }
    }

    if !saw_positional_at {
        return None;
    }
    push_body_piece(&mut segments, &body[piece_start..], true)?;
    Some(segments)
}

/// Emit a plain double-quoted span (no word-list source inside) as a
/// quoted literal segment, flushing the pending unquoted literal run
/// first — the segment-level carrier of the quoted-site verdict,
/// mirroring what push_body_piece does for pieces inside a quoted body
/// (rubash#2759). The segment expander IFS-protects a quoted literal's
/// whole expansion result; leaving the span inside the unquoted run
/// cooked it into unquoted text and the junction split landed inside
/// it. Returns false — leaving the span in the run — when a piece declines.
pub(super) fn push_quoted_span_segment(
    segments: &mut Vec<QuotedPositionalAtSegment>,
    run: &[char],
    body: &[char],
) -> bool {
    if push_quoted_positional_literal_segment(segments, run, false).is_none() {
        return false;
    }
    if push_body_piece(segments, body, false).is_none() {
        return false;
    }
    true
}

/// Emit the unquoted escape at `chars[index]` (a `\\` with a character after
/// it) as a verbatim quoted segment and return the index after it. The
/// spelling follows `remove_shell_quotes`, including the rubash#2919 rule
/// that a backslash before a path-segment byte is itself literal.
pub(super) fn push_escaped_char_segment(
    segments: &mut Vec<QuotedPositionalAtSegment>,
    chars: &[char],
    index: usize,
) -> usize {
    let is_path_byte = |ch: &char| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.');
    let escaped = chars[index + 1];
    let text = if escaped == '\n' {
        return index + 2;
    } else if is_path_byte(&escaped) {
        format!("\\{escaped}")
    } else if escaped == '\\' && index == 0 && chars.get(2).is_some_and(is_path_byte) {
        "\\\\".to_string()
    } else {
        escaped.to_string()
    };
    segments.push(QuotedPositionalAtSegment::VerbatimQuoted(text));
    index + 2
}

/// Emit a `'...'` / `$'...'` span as a verbatim quoted segment,
/// flushing the pending unquoted literal run first — the
/// single-quote twin of push_quoted_span_segment (rubash#3192). The
/// body needs no admissibility decline of its own: unlike a
/// double-quoted body it never reaches an expansion pass, so `$`,
/// backtick and backslash inside it are inert data. If the RUN
/// declines, the span stays in it.
pub(super) fn push_verbatim_quoted_span_segment(
    segments: &mut Vec<QuotedPositionalAtSegment>,
    run: &[char],
    body: &[char],
    ansi_c: bool,
) -> bool {
    if push_quoted_positional_literal_segment(segments, run, false).is_none() {
        return false;
    }
    let raw: String = body.iter().collect();
    let text = if ansi_c {
        crate::lexer::decode_ansi_c_quoted(&raw)
    } else {
        raw
    };
    segments.push(QuotedPositionalAtSegment::VerbatimQuoted(text));
    true
}

fn push_body_piece(
    segments: &mut Vec<QuotedPositionalAtSegment>,
    chars: &[char],
    in_at_span: bool,
) -> Option<()> {
    if chars.is_empty() {
        return Some(());
    }
    // The at-span scanner does not track backtick bodies.
    if in_at_span && chars.contains(&'`') {
        return None;
    }
    let raw = chars.iter().collect::<String>();
    // The piece sits inside a `"..."` body, so cook it with the same
    // double-quote walker the lexer runs on that context
    // (remove_double_quoted_into_cursor): `\` escapes only before
    // `$"/`` ` ``\`/newline and stays literal otherwise, `'` travels
    // as DATA_SQUOTE, and `$(`/`${`/`$name` keep their expansion
    // spelling for the expander. remove_shell_quotes would wrongly
    // strip literal `''` pairs (`"''$@"` -> `''a`, not `a`).
    let mut text = String::with_capacity(raw.len());
    let (rest, segment_cut) =
        crate::lexer::remove_double_quoted_into_cursor(&mut text, &raw, !in_at_span, false);
    if segment_cut || !rest.is_empty() {
        return None;
    }
    segments.push(if in_at_span {
        QuotedPositionalAtSegment::LiteralInAtSpan { text }
    } else {
        QuotedPositionalAtSegment::Literal { text, quoted: true }
    });
    Some(())
}

pub(super) fn push_quoted_positional_literal_segment(
    segments: &mut Vec<QuotedPositionalAtSegment>,
    chars: &[char],
    quoted: bool,
) -> Option<()> {
    if chars.is_empty() {
        return Some(());
    }
    let raw = chars.iter().collect::<String>();
    // Escapes are their own segments, so only a dangling `\` is left.
    if raw.ends_with('\\') {
        return None;
    }
    segments.push(QuotedPositionalAtSegment::Literal {
        text: crate::lexer::remove_shell_quotes(&raw),
        quoted,
    });
    Some(())
}

/// Mark every IFS character in `text` with the `\x1c` protection carrier so
/// field splitting treats it as data — the `\x1c` carrier stands in for the
/// CTLESC protection GNU gives quoted expansion text (subst.c:12273+ word
/// splitting skips quoted separators). Existing `\x1c` pairs pass through.
pub(in crate::executor) fn protect_ifs_field_chars(text: &str, ifs: Option<&str>) -> String {
    let ifs = ifs.unwrap_or(" \t\n");
    if ifs.is_empty() || !text.contains(|ch| ifs.contains(ch)) {
        return text.to_string();
    }
    let mut output = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch == crate::executor::markers::IFS_GLUE {
            output.push(ch);
            if let Some(next) = chars.next() {
                output.push(next);
            }
            continue;
        }
        if ifs.contains(ch) {
            output.push(crate::executor::markers::IFS_GLUE);
        }
        output.push(ch);
    }
    output
}

/// IFS protection plus glob protection for one piece of QUOTED data:
/// quoted text is literal for pathname expansion as well as for field
/// splitting, so when a sibling segment makes the assembled word
/// glob-active the quoted characters must carry the CTLESC mark too
/// (the list-form twin of the scalar quoted-site closes in
/// embedded_parameters.rs / embedded_mutations.rs; rubash#4452). The
/// IFS pass runs first, matching the scalar order.
fn protect_quoted_field_chars(text: &str, ifs: Option<&str>) -> String {
    crate::executor::markers::protect_glob_chars(&protect_ifs_field_chars(text, ifs))
}

/// Decode `\x1c` protection pairs back to their literal characters for the
/// no-splitting case (IFS explicitly empty).
pub(in crate::executor) fn decode_protected_ifs_chars(text: &str) -> String {
    if !text.contains(crate::executor::markers::IFS_GLUE) {
        return text.to_string();
    }
    let mut output = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch == crate::executor::markers::IFS_GLUE {
            if let Some(next) = chars.next() {
                output.push(next);
            }
        } else {
            output.push(ch);
        }
    }
    output
}

pub(in super::super) fn expand_quoted_positional_at_segments<F, R>(
    segments: &[QuotedPositionalAtSegment],
    ifs: Option<&str>,

    resolve_list: R,
    expand_literal: F,
) -> Vec<String>
where
    F: Fn(&str) -> String,
    R: Fn(&QuotedPositionalAtSegment) -> Vec<String>,
{
    // Each produced word carries a keep-empty flag: GNU drops empty fields
    // from unquoted expansion but keeps an empty word that a quoted part
    // contributed (had_quoted_null, subst.c:12026-12035).
    let mut words: Vec<(String, bool)> = Vec::new();
    let mut current = String::new();
    let mut current_present = false;
    let mut current_has_quoted = false;
    let mut saw_positional_at = false;
    let mut saw_non_empty_expansion = false;

    for (segment_index, segment) in segments.iter().enumerate() {
        match segment {
            QuotedPositionalAtSegment::VerbatimQuoted(text) => {
                // Verbatim quoted data (rubash#3192): no expansion pass —
                // the stored text IS the expansion result — but the same
                // IFS protection and quoted-null presence as a quoted
                // literal, so a trailing quoted space survives the
                // junction exactly as GNU's add_quoted_string data does.
                if !text.is_empty() {
                    saw_non_empty_expansion = true;
                }
                current_has_quoted = true;
                current.push_str(&protect_quoted_field_chars(text, ifs));
                current_present = true;
            }
            QuotedPositionalAtSegment::Literal { text, quoted } => {
                // GNU word splitting (subst.c:10649+ word_split) applies to
                // expansion-produced text only — literal characters in the
                // word are never split. Protecting the IFS characters of the
                // RAW literal before expansion keeps e.g. `+"$@"` literal
                // under IFS='+' while expansion-produced separators inside
                // the literal's own `$v` text still split (more-exp
                // `recho + "$@"` / `+"$@"` -> `+`). Expansion spans are
                // source, not literal text: a mark inside `$(echo k)`
                // would become part of the command (subst.c:7143
                // command_substitute parses the body verbatim).
                let expanded = if *quoted {
                    expand_literal(text)
                } else {
                    expand_literal(&crate::executor::command_prepare::mark_literal_ifs_chars(
                        text,
                        ifs.unwrap_or(" \t\n"),
                    ))
                };
                if !expanded.is_empty() {
                    saw_non_empty_expansion = true;
                }
                if *quoted {
                    // Quoted literal affixes are data: their IFS characters
                    // attach verbatim and never field-split (GNU: `"  $@  "`
                    // keeps its spaces on the first/last positional word).
                    current_has_quoted = true;
                    current.push_str(&protect_quoted_field_chars(&expanded, ifs));
                } else if segment_index > 0
                    && matches!(
                        segments.get(segment_index - 1),
                        Some(QuotedPositionalAtSegment::PositionalAt(_))
                            | Some(QuotedPositionalAtSegment::ArrayAt(..))
                            | Some(QuotedPositionalAtSegment::ArrayAtSlice(..))
                            | Some(QuotedPositionalAtSegment::PositionalAtSlice(..))
                            | Some(QuotedPositionalAtSegment::AtModified(..))
                            | Some(QuotedPositionalAtSegment::BracedAlternate(..))
                    )
                {
                    // Only an unquoted literal directly after $@ emulates the
                    // GNU unquoted-suffix rule where trailing IFS whitespace
                    // terminates the field instead of joining the next one
                    // (e.g. `"$@"$space`).
                    current.push_str(expanded.trim_end_matches([' ', '\t', '\n']));
                } else {
                    current.push_str(&expanded);
                }
                current_present = true;
            }
            QuotedPositionalAtSegment::LiteralInAtSpan { text } => {
                // The piece sits inside a span that also carries a
                // word-list source: GNU expands the whole span in one
                // inner pass (subst.c:11686-11713). A non-empty piece
                // affixes like any quoted literal (literal `''`/`\` data
                // survives via the double-quote cooked spelling); an
                // empty one is folded into the span's NULL-with-dollar_at
                // verdict (subst.c:11744-11749) and contributes nothing.
                let expanded = expand_literal(text);
                if !expanded.is_empty() {
                    saw_non_empty_expansion = true;
                    current_has_quoted = true;
                    current.push_str(&protect_quoted_field_chars(&expanded, ifs));
                    current_present = true;
                }
            }
            QuotedPositionalAtSegment::PositionalStar => {
                // GNU string_list_dollar_star: a quoted `$*` contributes
                // exactly ONE word — the parameters joined with IFS[0] —
                // never a word list. The word is quoted data: its IFS
                // characters are protected, and it survives empty (zero
                // parameters join to one empty word, unlike a bare
                // `"$@"`, which vanishes).
                saw_positional_at = true;
                let values = resolve_list(segment);
                let value = values.into_iter().next().unwrap_or_default();
                if !value.is_empty() {
                    saw_non_empty_expansion = true;
                }
                current_has_quoted = true;
                current.push_str(&protect_quoted_field_chars(&value, ifs));
                current_present = true;
            }
            QuotedPositionalAtSegment::PositionalAt(quoted)
            | QuotedPositionalAtSegment::ArrayAt(_, quoted)
            | QuotedPositionalAtSegment::ArrayAtSlice(_, quoted)
            | QuotedPositionalAtSegment::PositionalAtSlice(_, quoted)
            | QuotedPositionalAtSegment::AtModified(_, quoted)
            | QuotedPositionalAtSegment::BracedAlternate(_, quoted)
            | QuotedPositionalAtSegment::ArrayStar(_, quoted) => {
                saw_positional_at = true;
                let mut values = resolve_list(segment);

                if values.is_empty() {
                    continue;
                }
                saw_non_empty_expansion = true;
                current_has_quoted |= *quoted;
                if *quoted {
                    for value in &mut values {
                        *value = protect_quoted_field_chars(value, ifs);
                    }
                } else if !ifs.is_some_and(|ifs| ifs.is_empty()) {
                    // GNU string_list_dollar_at (subst.c:2957): an UNQUOTED
                    // $@/${arr[@]} does not splice one word per element —
                    // the elements join with the first IFS character (a
                    // space when IFS is unset) into the word's single
                    // expansion string, and word_split runs over the whole
                    // string, so junction empties count exactly like a
                    // scalar split (rubash#1714: a delimiter-only element
                    // contributes two empty fields, an empty element one).
                    // Splicing per element and splitting each produced
                    // word separately loses precisely those junction
                    // fields (`x${arr[@]}y`, `for x in ${arr[@]}`). A null
                    // IFS keeps the per-element splice below: no joining
                    // and no splitting happen there.
                    let separator = match ifs {
                        Some(ifs) => ifs
                            .chars()
                            .next()
                            .map(|ch| ch.to_string())
                            .unwrap_or_default(),
                        None => " ".to_string(),
                    };
                    current.push_str(&values.join(&separator));
                    current_present = true;
                    continue;
                }

                current.push_str(&values[0]);
                current_present = true;

                if values.len() > 1 {
                    let keep = current_has_quoted;
                    words.push((std::mem::take(&mut current), keep));
                    current_has_quoted = *quoted;
                    for value in &values[1..values.len() - 1] {
                        words.push((value.clone(), *quoted));
                    }
                    current.push_str(&values[values.len() - 1]);
                }
            }
        }
    }

    if current_present {
        // GNU expand_word_internal (subst.c:12026-12048): when the whole
        // expansion is empty the had_quoted_null check runs FIRST — "the
        // exception appears to be that quoted null strings result in null
        // arguments" — so a quoted segment that expanded empty ("$(true)",
        // `""`, `"$e"`) keeps ONE empty word even when quoted_dollar_at is
        // set (`"$(true)""$@"` is one arg, not zero). The quoted_dollar_at
        // discard (subst.c:12045-12046) only fires when nothing quoted
        // contributed a null: a bare `"$@"` still vanishes, but here that
        // means no quoted segment participated at all (a PositionalAt
        // segment's own `quoted` flag sets current_has_quoted only after a
        // non-empty resolve, so it cannot keep the word by itself).
        if saw_positional_at && !saw_non_empty_expansion && !current_has_quoted {
            return Vec::new();
        }
        words.push((current, current_has_quoted));
    }

    // GNU subst.c word splitting: the unquoted portions of each produced
    // word field-split on IFS; \x1c-marked (quoted-sourced) IFS characters
    // stay data. `$@$@` splits `def ghi` while `$@"$@"` keeps `ca b`
    // (exp9.sub).
    words
        .into_iter()
        .flat_map(|(word, keep_empty)| {
            if word.is_empty() {
                return if keep_empty { vec![word] } else { Vec::new() };
            }
            if ifs.is_some_and(|ifs| ifs.is_empty())
                && !crate::executor::markers::contains_split_on_spaces_sentinel(&word)
            {
                return vec![decode_protected_ifs_chars(&word)];
            }
            field_split_values_with_ifs(&word, ifs)
        })
        .collect()
}

pub(super) fn skip_double_quote(chars: &[char], mut index: usize) -> Option<usize> {
    while index < chars.len() {
        match chars[index] {
            '"' => return Some(index),
            '\\' => index += 2,
            '$' if chars.get(index + 1) == Some(&'{') => {
                // GNU parse_matched_pair (parse.y:3877): a `${...}` inside
                // double quotes nests its own quoting — a `"` inside the
                // expansion word does not close the outer span
                // (`"${1-"$@"}"`).
                let sub: String = chars[index + 2..].iter().collect();
                {
                    let end_byte = matching_parameter_brace(&sub)?;
                    index += 2 + sub[..end_byte].chars().count() + 1;
                }
            }
            '$' if chars.get(index + 1) == Some(&'(') => {
                // `$(...)`/`$((...))` nests its own quoting as well: a `"`
                // inside the substitution body does not close the outer
                // span (parse.y parse_comsub).
                index = crate::lexer::skip_parenthesized_unit_corrected(chars, index + 1)
                    .unwrap_or(chars.len());
            }
            '`' => index = skip_backtick(chars, index + 1)?,
            _ => index += 1,
        }
    }
    None
}

/// Index after the backtick that closes the body starting at `index`.
pub(super) fn skip_backtick(chars: &[char], mut index: usize) -> Option<usize> {
    while *chars.get(index)? != '`' {
        index += if chars[index] == '\\' { 2 } else { 1 };
    }
    Some(index + 1)
}

pub(super) fn skip_single_quote(chars: &[char], mut index: usize) -> Option<usize> {
    while index < chars.len() {
        if chars[index] == '\'' {
            return Some(index + 1);
        }
        index += 1;
    }
    None
}
