use super::*;

impl Executor {
    /// The compat <= 42 marking pass (rubash#1109 item 1): like
    /// mark_patsub_replacement_quotes, but quote characters are protected
    /// literal data (DATA_SQUOTE/DATA_DQUOTE) instead of span delimiters,
    /// so the expander walks straight through them and the finish pass
    /// restores them as literal quotes in the output.
    pub(super) fn mark_patsub_replacement_quotes_compat42(chars: &[char]) -> String {
        let mut marked = String::with_capacity(chars.len() + 8);
        let mut index = 0;
        while index < chars.len() {
            // rubash#1927: an existing literal-char escape pair is
            // already-escaped user data — copy it as a unit.
            if let Some(next) = quote_scan::push_existing_literal_pair(&mut marked, chars, index) {
                index = next;
                continue;
            }
            let ch = chars[index];
            match ch {
                '\'' | crate::executor::markers::DATA_SQUOTE => {
                    marked.push(crate::executor::markers::DATA_SQUOTE);
                    index += 1;
                }
                '"' | crate::executor::markers::DATA_DQUOTE => {
                    marked.push(crate::executor::markers::DATA_DQUOTE);
                    index += 1;
                }
                '\\' => {
                    index = quote_scan::push_unquoted_escape_compat42(&mut marked, chars, index);
                }
                crate::executor::markers::DATA_BACKSLASH => {
                    marked.push(PATSUB_QUOTED_BACKSLASH);
                    index += 1;
                }
                '$' => {
                    if chars.get(index + 1) == Some(&'\'') {
                        index = quote_scan::push_ansi_c_replacement_span(&mut marked, chars, index);
                    } else {
                        index =
                            quote_scan::push_replacement_dollar(&mut marked, chars, index, false);
                    }
                }
                '`' => {
                    let end = quote_scan::backtick_replacement_span_end(chars, index);
                    marked.extend(chars[index..end].iter());
                    index = end;
                }
                other => {
                    quote_scan::push_replacement_literal(&mut marked, other);
                    index += 1;
                }
            }
        }
        marked
    }

    /// Pre-expansion pass: remove the replacement's own quotes while
    /// recording which `&`/backslash characters were quoted (markers), and
    /// protect literal `$`/quote/backtick characters from the expander.
    pub(super) fn mark_patsub_replacement_quotes(chars: &[char]) -> String {
        let mut marked = String::with_capacity(chars.len() + 8);
        let mut index = 0;
        while index < chars.len() {
            // rubash#1927: an existing literal-char escape pair is
            // already-escaped user data — copy it as a unit.
            if let Some(next) = quote_scan::push_existing_literal_pair(&mut marked, chars, index) {
                index = next;
                continue;
            }
            let ch = chars[index];
            match ch {
                '\'' => {
                    // Single-quoted span: no expansions inside; `&` and `\`
                    // become quoted replacement data (CTLESC in GNU).
                    index += 1;
                    while index < chars.len() && chars[index] != '\'' {
                        // rubash#1927: keep an existing escape pair whole.
                        if let Some(next) =
                            quote_scan::push_existing_literal_pair(&mut marked, chars, index)
                        {
                            index = next;
                            continue;
                        }
                        quote_scan::push_single_quoted_replacement_char(
                            &mut marked,
                            chars[index],
                            false,
                        );
                        index += 1;
                    }
                    index += 1;
                }
                '"' => {
                    index += 1;
                    while index < chars.len() && chars[index] != '"' {
                        index = quote_scan::push_double_quoted_replacement_char(
                            &mut marked,
                            chars,
                            index,
                        );
                    }
                    index += 1;
                }
                '\\' => {
                    index = quote_scan::push_unquoted_escape(&mut marked, chars, index);
                }
                crate::executor::markers::DATA_BACKSLASH => {
                    // Lexer marker for an escaped backslash: one literal,
                    // quoted backslash.
                    marked.push(PATSUB_QUOTED_BACKSLASH);
                    index += 1;
                }
                crate::executor::markers::DATA_SQUOTE => {
                    marked.push(crate::executor::markers::DATA_SQUOTE);
                    index += 1;
                }
                crate::executor::markers::DATA_DQUOTE => {
                    marked.push(crate::executor::markers::DATA_DQUOTE);
                    index += 1;
                }
                '$' => {
                    // $'...' inside the ${...} body is ANSI-C quoting: the
                    // body is its own quoting context (GNU parameter_brace_patsub
                    // expands the replacement with its internal quote state).
                    // Decode it here into quoted replacement data.
                    if chars.get(index + 1) == Some(&'\'') {
                        index = quote_scan::push_ansi_c_replacement_span(&mut marked, chars, index);
                    } else {
                        index =
                            quote_scan::push_replacement_dollar(&mut marked, chars, index, false);
                    }
                }
                '`' => {
                    let end = quote_scan::backtick_replacement_span_end(chars, index);
                    marked.extend(chars[index..end].iter());
                    index = end;
                }
                other => {
                    quote_scan::push_replacement_literal(&mut marked, other);
                    index += 1;
                }
            }
        }
        marked
    }

    /// Resolve the pipeline markers into the final replacement text. With
    /// patsub_replacement on, quoted `&`/backslash become the `\&`/`\\`
    /// data consumed by strcreplace (quote_string_for_repl, subst.c:3921);
    /// with the shopt off, plain quote removal applies and `&` stays
    /// literal data.
    ///
    /// Escape pairs ride verbatim (rubash#843): the replacement carries
    /// user data that may legally be a registry-zone glyph (`${v/b/$'\uE312'}`
    /// is an E312 character for GNU, not a marker), so the scan pass
    /// E400-escapes every literal zone char and expansion results arrive
    /// pair-encoded from storage. A pair member must therefore never be
    /// read as a live PATSUB marker here — the E400/E000 lead arms copy
    /// lead + payload intact and the Output boundary decodes the escape
    /// exactly once.
    pub(super) fn finish_patsub_replacement(
        &self,
        expanded: &str,
        patsub_replacement: bool,
    ) -> String {
        let mut output = String::with_capacity(expanded.len());
        let mut in_quoted_value = false;
        let mut chars = expanded.chars();
        while let Some(ch) = chars.next() {
            match ch {
                crate::executor::markers::LITERAL_CHAR_ESCAPE => {
                    // E400 + c: literal-char escape (markers::push_literal_char)
                    // for user registry-zone data — copy the pair verbatim.
                    output.push(ch);
                    if let Some(next) = chars.next() {
                        output.push(next);
                    }
                }
                c if c as u32 == crate::executor::markers::RAW_BYTE_MARKER_ESCAPE => {
                    // E000 + payload: raw-byte marker pair (bytes that ride
                    // the owner-tagged transport, e.g. $'\x10' decoded from
                    // an ANSI-C replacement span, or a stored value's
                    // non-UTF-8 byte). Copy intact — a payload landing in
                    // E310..=E313 must not be eaten as a PATSUB marker.
                    output.push(c);
                    if let Some(next) = chars.next() {
                        output.push(next);
                    }
                }
                PATSUB_QUOTED_VALUE_START => in_quoted_value = true,
                PATSUB_QUOTED_VALUE_END => in_quoted_value = false,
                PATSUB_QUOTED_AMP => {
                    if patsub_replacement {
                        output.push_str("\\&");
                    } else {
                        output.push('&');
                    }
                }
                PATSUB_QUOTED_BACKSLASH => {
                    if patsub_replacement {
                        output.push_str("\\\\");
                    } else {
                        output.push('\\');
                    }
                }
                '&' | '\\' if in_quoted_value && patsub_replacement => {
                    // Expanded value characters inside a quoted region are
                    // quoted data for the strcreplace pass (CTLESC in GNU).
                    if ch == '&' {
                        output.push_str("\\&");
                    } else {
                        output.push_str("\\\\");
                    }
                }
                other => output.push(other),
            }
        }
        // Golden assertion (#838): live PATSUB markers must never leak to
        // patsub output. Escape pairs are excluded from the probe first
        // (strip_escape_pairs): since rubash#843 an E400-escaped marker
        // codepoint in the output is restored user data — `${v/b/$'\uE312'}`
        // must emit U+E312 — not a decode failure. The function-local PUA
        // markers (U+E310-E313) have no external boundary; if a BARE one
        // appears here, the decode pass failed.
        #[cfg(debug_assertions)]
        {
            let live = quote_scan::strip_escape_pairs(&output);
            debug_assert!(
                !live.contains(PATSUB_QUOTED_VALUE_START),
                "PATSUB_QUOTED_VALUE_START leaked to patsub output"
            );
            debug_assert!(
                !live.contains(PATSUB_QUOTED_VALUE_END),
                "PATSUB_QUOTED_VALUE_END leaked to patsub output"
            );
            debug_assert!(
                !live.contains(PATSUB_QUOTED_AMP),
                "PATSUB_QUOTED_AMP leaked to patsub output"
            );
            debug_assert!(
                !live.contains(PATSUB_QUOTED_BACKSLASH),
                "PATSUB_QUOTED_BACKSLASH leaked to patsub output"
            );
        }
        output
    }
}
