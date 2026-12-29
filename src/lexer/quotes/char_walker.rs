use super::*;

pub(super) fn remove_double_quoted_into(
    out: &mut String,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    preserve_backticks: bool,
    posix: bool,
) -> bool {
    // Unbraced `$name` inside double quotes keeps collecting name characters
    // up to the closing quote (bash: `"$xb"` reads the variable `xb`); the
    // closing quote must therefore emit PARAM_NAME_END_MARKER so the
    // expansion stage stops the name there instead of swallowing the
    // following literal text.
    let mut pending_name = false;
    // rubash#2227: a `$[...]` span cut by this segment's closing quote
    // must let the caller re-emit the opening `"` (see
    // reopen_doomed_segment).
    let mut segment_cut = false;
    while let Some(quoted) = chars.next() {
        if quoted == '$' && chars.peek() == Some(&'(') {
            pending_name = false;
            copy_dollar_paren_substitution(out, chars);
            continue;
        }
        if quoted == '$' && chars.peek() == Some(&'{') {
            pending_name = false;
            super::copy_braced_parameter_after_dollar(out, chars, posix);
            continue;
        }
        if quoted == '$' && chars.peek() == Some(&'[') {
            pending_name = false;
            segment_cut |= copy_dollar_bracket_arithmetic(out, chars);
            continue;
        }
        if quoted == '$'
            && matches!(
                chars.peek().copied(),
                Some('?' | '$' | '!' | '#' | '-' | '@' | '*' | '0'..='9')
            )
        {
            pending_name = false;
            out.push('$');
            if let Some(param) = chars.next() {
                out.push(param);
            }
            continue;
        }
        match quoted {
            '"' => {
                if pending_name {
                    out.push(PARAM_NAME_END_MARKER);
                }
                break;
            }
            '`' if preserve_backticks => {
                pending_name = false;
                out.push(quoted);
                // Inside the double-quoted span the dq rule applies: GNU
                // consumed the escape while scanning the quotes
                // (subst.c:921-931 string_extract_double_quoted stripdq),
                // so `\"` reaches the backtick body as a bare `"`.
                copy_backtick_body_preserving_syntax_dq(out, chars, true);
            }
            '\\' => {
                pending_name = false;
                if let Some(escaped @ ('\\' | '"' | '$' | '`' | '\n')) = chars.peek().copied() {
                    chars.next();
                    if escaped != '\n' {
                        match escaped {
                            '$' => out.push(DATA_DOLLAR),
                            '`' => out.push(crate::executor::markers::DATA_BACKTICK),
                            '\\' => out.push(crate::executor::markers::DATA_BACKSLASH),
                            // A de-escaped `"` must travel as the walker's
                            // data-double-quote marker (same as `\"` outside
                            // quotes): downstream expansion scanners toggle
                            // quote state on a bare quote and would swallow
                            // it (`echo "a\"b"` printed `ab`, bash prints
                            // `a"b`).
                            '"' => out.push(crate::executor::markers::DATA_DQUOTE),
                            _ => out.push(escaped),
                        }
                    }
                } else {
                    out.push('\\');
                }
            }
            '\'' => {
                // GNU parse.y skip_double_quoted: only ", \, $ and ` are
                // special inside double quotes; a single quote is an ordinary
                // literal character. Carry it with the same protected-literal
                // marker as \' so the expansion stage keeps it as data instead
                // of re-reading it as a single-quote delimiter (which would
                // also suppress parameter expansion across the pseudo span).
                pending_name = false;
                out.push(crate::executor::markers::DATA_SQUOTE);
            }
            _ if matches!(quoted, '*' | '?' | '[' | ']' | '-' | '@' | '+' | '!') => {
                pending_name = false;
                out.push(crate::executor::markers::CTLESC);
                out.push(quoted);
            }
            _ => {
                if quoted == '$' {
                    if chars
                        .peek()
                        .is_some_and(|next| is_lexer_shell_name_start(*next))
                    {
                        pending_name = true;
                    } else {
                        // GNU parse.y skip_double_quoted: `$` not followed
                        // by a valid expansion start is a literal dollar
                        // (e.g. `"hello, $"world""` → `hello, $world`).
                        // Mark it as protected so the expansion walker
                        // does not re-interpret the following text as a
                        // variable reference.
                        pending_name = false;
                        out.push(DATA_DOLLAR);
                        continue;
                    }
                } else if !(pending_name && is_lexer_shell_name_char(quoted)) {
                    pending_name = false;
                }
                // rubash#3816: a literal control byte inside double
                // quotes is user data — tag it as a raw-byte marker pair
                // so no downstream decoder can claim it as the carrier
                // it collides with.
                crate::lexer::ansi::push_tagged_source_char(&mut *out, quoted);
            }
        }
    }
    segment_cut
}

fn copy_dollar_paren_substitution(
    out: &mut String,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) {
    out.push('$');
    if chars.peek() != Some(&'(') {
        chars.next();
        return;
    }
    // `$((` arithmetic expansion (skip.rs skip_arith_paren's contract):
    // copy through the closing `))' verbatim so a shift `<<` inside is
    // never read as a here-document operator (rubash#2930's guard).
    let mut probe = chars.clone();
    probe.next();
    if probe.next() == Some('(')
        && crate::lexer::skip::dollar_double_paren_is_arithmetic(&chars.clone().collect::<String>())
    {
        chars.next();
        out.push('(');
        chars.next();
        out.push('(');
        copy_arith_paren_body_raw(out, chars);
        return;
    }
    chars.next();
    out.push('(');
    copy_dollar_paren_body_raw(out, chars);
}

/// Char form of `copy_dollar_bracket_arithmetic_cursor` (chars just past
/// the `$` of a `$[...]` span); returns whether the span was cut by the
/// double-quote segment end (rubash#2227). See the cursor form for the
/// GNU anchors and the rubash#2217 rationale.
fn copy_dollar_bracket_arithmetic(
    out: &mut String,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) -> bool {
    out.push('$');
    if chars.next() != Some('[') {
        return false;
    }
    out.push('[');
    copy_dollar_bracket_body_raw(out, chars, true)
}

/// Char form of `copy_dollar_bracket_body_raw_cursor` (chars just past
/// the `$[`): copy through GNU's extraction end (subst.c:1361 — never
/// plain bracket counting; see the cursor form for the t_s3 boundary
/// failure), with the same `deescape_dq` rule, and — like the
/// cursor form — report whether the span was CUT by the double-quote
/// segment end (rubash#2227). In a double-quoted segment
/// (`deescape_dq`) the segment containment rule of the cursor form
/// applies (rubash#2441): the span is copied through its extraction end
/// only when that end lies inside the segment; otherwise the body is
/// copied up to the segment end plus the segment-closing quote (left
/// unconsumed so the enclosing cooker closes there), which makes the
/// expansion walker report the span unclosed, as GNU does.
fn copy_dollar_bracket_body_raw(
    out: &mut String,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    deescape_dq: bool,
) -> bool {
    if deescape_dq {
        let snapshot: Vec<char> = chars.clone().collect();
        let seg_end = dquote_segment_end_chars(&snapshot, 0);
        match dollar_bracket_body_end_chars(&snapshot, 0) {
            Some(end) if end <= seg_end => {
                let mut consumed = 0usize;
                while consumed < end {
                    let Some(ch) = chars.next() else {
                        break;
                    };
                    consumed += 1;
                    if ch == '\\' && consumed < end && matches!(chars.peek(), Some('"')) {
                        if let Some(escaped) = chars.next() {
                            out.push(escaped);
                        }
                        consumed += 1;
                        continue;
                    }
                    out.push(ch);
                }
                return false;
            }
            _ => {
                for _ in 0..seg_end {
                    match chars.next() {
                        Some(ch) => out.push(ch),
                        None => break,
                    }
                }
                if seg_end < snapshot.len() {
                    out.push('"');
                }
                // CUT (rubash#2227): see the cursor form.
                return true;
            }
        }
    }
    // Raw path (deescape_dq == false; the cooker path above always
    // returns): copy through GNU's extraction end, or to the end of
    // input when the span is unterminated (the EOF verdict machinery
    // owns that diagnostic). Same boundary rule as the cursor form.
    let snapshot: Vec<char> = chars.clone().collect();
    let end = dollar_bracket_body_end_chars(&snapshot, 0).unwrap_or(snapshot.len());
    for _ in 0..end {
        match chars.next() {
            Some(ch) => out.push(ch),
            None => break,
        }
    }
    false
}

fn copy_single_quoted_raw(out: &mut String, chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    for ch in chars.by_ref() {
        out.push(ch);
        if ch == '\'' {
            break;
        }
    }
}

fn copy_ansi_c_single_quoted_raw(
    out: &mut String,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) {
    let mut escaped = false;
    for ch in chars.by_ref() {
        out.push(ch);
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '\'' {
            break;
        }
    }
}

/// Gather and decode one `$'...'` ANSI-C span. `chars` is positioned just
/// after the opening `'`; the closing `'` is consumed. GNU
/// parse.y:5546-5558 read_token_word → parse_matched_pair (parse.y:3877)
/// with P_ALLOWESC: a `\` escapes the next byte (so `\'` never closes the
/// string) and everything inside — including backticks, which the grouping
/// arms of parse_matched_pair only nest when `open != close` — is string
/// data, never substitution syntax. The decoded bytes leave here through
/// `escape_decoded_ansi_c_quotes`, i.e. tagged with the walker's data
/// carriers so no later pass re-reads a quote, dollar, or backtick in the
/// value as live syntax (the CTLESC equivalent of GNU's ansiexpand +
/// sh_single_quote re-encoding at parse.y:5560-5575).
pub(in crate::lexer) fn decode_ansi_c_span(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) -> String {
    let mut quoted = String::new();
    let mut escaped = false;
    for quoted_ch in chars.by_ref() {
        if escaped {
            quoted.push('\\');
            quoted.push(quoted_ch);
            escaped = false;
            continue;
        }
        if quoted_ch == '\\' {
            escaped = true;
            continue;
        }
        if quoted_ch == '\'' {
            break;
        }
        quoted.push(quoted_ch);
    }
    if escaped {
        quoted.push('\\');
    }
    // GNU subst.c CTLESC-quotes every byte an ANSI-C string decodes to, so
    // quote characters in the decoded value are data for every later pass
    // (posixexp7: the escaped-quote ANSI-C word kept its literal quote;
    // unescaped, the expansion walker consumed the bare quote as a
    // delimiter). Rubash's walker expresses that with backslash escapes, so
    // escape the decode output with that convention, keeping
    // backslash-prefixed runs verbatim.
    escape_decoded_ansi_c_quotes(&decode_ansi_c_quoted(&quoted))
}

/// Mark quote characters in a decoded ANSI-C string with the walker's
/// data-quote markers so later expansion passes treat them as data (the
/// CTLESC equivalent; see the call site). The markers are the same ones the
/// lexer emits for backslash-escaped quotes in source words, so every
/// consumer already restores them. A decoded backtick additionally travels
/// as DATA_BACKTICK — the same carrier the single-quote arm uses — so
/// re-scans of assignment shell text (the executor's unclosed-`$(` gate,
/// has_unclosed_command_substitution) cannot mistake it for a live
/// command-substitution opener (rubash#215: `x=$'a`b$(echo z)'`).
pub(crate) fn escape_decoded_ansi_c_quotes(decoded: &str) -> String {
    escape_decoded_ansi_c_quotes_impl(decoded, true)
}

/// [`escape_decoded_ansi_c_quotes`] without the CTLESC glob protection for
/// `*`/`?`/`[` (and extglob introducers). The protection is only needed
/// when the decoded bytes are emitted into an UNQUOTED region, where the
/// glob engine would read them as pattern syntax. The preserve-quotes
/// caller wraps the result in the synthetic single-quoted span GNU's
/// `sh_single_quote` produces (parse.y:5564-5571), so the bytes are
/// already quoted data — prefixing them with CTLESC there leaves the
/// carrier inside the quoted span, where the escape pair is data, and it
/// leaked as a literal `\x11` into the stored element
/// (`A=([0]=$'\[a\]')`).
pub(crate) fn escape_decoded_ansi_c_quotes_unprotected(decoded: &str) -> String {
    escape_decoded_ansi_c_quotes_impl(decoded, false)
}

fn escape_decoded_ansi_c_quotes_impl(decoded: &str, protect_glob: bool) -> String {
    let chars: Vec<char> = decoded.chars().collect();
    let mut out = String::with_capacity(decoded.len());
    let mut index = 0usize;
    while index < chars.len() {
        let ch = chars[index];
        match ch {
            '\'' => out.push_str(ANSI_C_QUOTE_MARKER_STR),
            '"' => out.push_str(ANSI_C_DQUOTE_MARKER_STR),
            '$' => out.push_str(DATA_DOLLAR_STR),
            '`' => out.push_str(crate::executor::markers::DATA_BACKTICK_STR),
            // The same CTLESC-every-decoded-byte invariant (parse.y:5560-
            // 5575) makes a decoded blank LITERAL WORD DATA, never a field-
            // split separator (rubash#379): `A$((1+1))B$'\n'C$((2+2))D` is
            // one argument in GNU because read_token_word hands the decoded
            // bytes to the word as quoted characters and subst.c field
            // splitting only ever runs on EXPANSION RESULTS, never on
            // source-word bytes. The guard is a PUA codepoint outside
            // every dynamic marker range (see markers.rs) rather than the
            // C0 IFS_GLUE, so the comsub payload protection (which encodes
            // every C0 byte of `$(`/backtick-bearing words) cannot capture
            // it mid-transport; field-split call sites convert it to
            // IFS_GLUE and boundary strips drop it.
            ' ' | '\t' | '\n' => {
                out.push_str(crate::executor::markers::ANSI_C_IFS_GUARD_STR);
                out.push(ch);
            }
            // Decoded glob metacharacters are quoted data too: pathexp.c:57
            // unquoted_glob_pattern_p never sees them (CTLESC-protected in
            // GNU), so `echo $'a*b'` prints the literal text even when a
            // match exists. CTLESC (x11) is the glob engine's own
            // skip-pair carrier (glob.rs contains_glob_or_extglob), the
            // assignment boundary's dequote_ctlesc_pairs removes the pair
            // before storage, and materialize strips it at argv.
            '*' | '?' | '[' if protect_glob => {
                out.push_str(crate::executor::markers::CTLESC_STR);
                out.push(ch);
            }
            // Extglob introducers as decoded data must not open a group.
            '@' | '+' | '!' if protect_glob && chars.get(index + 1) == Some(&'(') => {
                out.push_str(crate::executor::markers::CTLESC_STR);
                out.push(ch);
            }
            _ => out.push(ch),
        }
        index += 1;
    }
    out
}

fn copy_double_quoted_raw(out: &mut String, chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    while let Some(ch) = chars.next() {
        out.push(ch);
        match ch {
            '"' => break,
            '\\' => {
                if let Some(escaped) = chars.next() {
                    out.push(escaped);
                }
            }
            '$' if chars.peek() == Some(&'(') => {
                chars.next();
                out.push('(');
                copy_dollar_paren_body_raw(out, chars);
            }
            '$' if chars.peek() == Some(&'[') => {
                chars.next();
                out.push('[');
                // Raw dquote walk (deescape_dq=false): never a segment cut.
                let _cut = copy_dollar_bracket_body_raw(out, chars, false);
            }
            _ => {}
        }
    }
}

fn copy_dollar_paren_body_raw(
    out: &mut String,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) {
    // GNU parse.y:4451 parse_comsub parses the `$(...)` body with the real
    // grammar (yyparse), so a case clause inside the body owns its pattern
    // `)` — the substitution closes at the LAST `)`, not the pattern's
    // (parse.y:3465-3468 special_case_tokens: `)` in a case pattern is the
    // pattern-list delimiter, never the comsub eof token). Mirror the same
    // word-boundary case-depth tracking skip_cmd_subst uses (skip.rs
    // update_command_substitution_case_depth) so the verbatim copy spans the
    // whole `case ... esac` (rubash#276: `w=$(case z in z) printf 'z\n' ;;
    // esac)` cooked its value as `... printf z\n ;; esac)` — the body was
    // cut at the pattern `)` and the following `'z\n'` went through ordinary
    // quote removal, so the re-parse swallowed the backslash and stored
    // `zn` where GNU stores `z`).
    let mut depth = 1usize;
    let mut case_depth = 0usize;
    let mut word = String::new();
    let mut word_boundary = true;
    let mut current_word_boundary = true;
    // `case WORD in' chain tracker (GNU special_case_tokens,
    // parse.y:3369-3386 + 3433-3441) — see skip.rs
    // update_command_substitution_case_depth (rubash#284).
    let mut case_in_stage = 0u8;
    let mut case_pattern_region = false;
    // rubash#380: previous significant char fed to the case word machine
    // (the `esac` previous-token witness, parse.y:3181/3183).
    let mut prev_sig: Option<char> = None;
    // GNU read_token (parse.y:3630-3643): `#` opens a comment only at a
    // token boundary — after whitespace, a separator, or the body start.
    // The comment runs to end of line; its text never participates in
    // token recognition, so a `)` inside it does not close the body
    // (issue #513). The verbatim copy still carries the comment bytes.
    let mut token_boundary = true;
    // rubash#3605: paren depth of a `$(` nested inside the case context
    // — arm-for-arm with copy_dollar_paren_body_raw_cursor and the
    // parser extractor (nested_case_subst).
    let mut nested_case_subst = 0usize;
    while let Some(ch) = chars.next() {
        out.push(ch);
        if ch == '\\' {
            // A backslash-quoted character is word text, never a reserved
            // word (`c\ase` is not `case`); push the same placeholder
            // skip_cmd_subst uses so the tracker does not see the raw bytes.
            if let Some(escaped) = chars.next() {
                out.push(escaped);
                word.push('\u{1}');
            }
            token_boundary = false;
            continue;
        }
        if ch == '#' && token_boundary {
            for comment in chars.by_ref() {
                out.push(comment);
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
        // pattern-list re-arm of parse.y:3710/3759); the peekable cursor
        // already points at it.
        let next = chars.peek().copied();
        crate::lexer::skip::update_command_substitution_case_depth(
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
        if crate::lexer::skip::esac_prev_token_char(ch) {
            prev_sig = Some(ch);
        }
        match ch {
            '$' if chars.peek() == Some(&'{') => {
                // rubash#4031 graft: bounded lookahead for the FUNSUB_CHAR
                // predicate (see embedded_parameters.rs) — no full collect
                // of the remaining input for ordinary `${...}`.
                let mut lookahead = chars.clone();
                let funsub_open = lookahead.next() == Some('{')
                    && lookahead
                        .next()
                        .is_some_and(|c| matches!(c, ' ' | '\t' | '\n' | '|'));
                if funsub_open {
                    let remaining: String = chars.clone().collect();
                    if let Some(len) =
                        crate::lexer::alias_stream::skip_funsub_body_byte_len(&remaining)
                    {
                        out.push_str(&remaining[..len]);
                        for _ in remaining[..len].chars() {
                            chars.next();
                        }
                        word.push('\u{1}');
                        word_boundary = false;
                        token_boundary = false;
                        continue;
                    }
                }
            }
            '$' if chars.peek() == Some(&'\'') => {
                chars.next();
                out.push('\'');
                copy_ansi_c_single_quoted_raw(out, chars);
                word.clear();
                word_boundary = false;
            }
            '$' if chars.peek() == Some(&'(') => {
                // `$((` arithmetic expansion — see the cursor form's arm.
                let mut probe = chars.clone();
                probe.next();
                if probe.next() == Some('(')
                    && crate::lexer::skip::dollar_double_paren_is_arithmetic(
                        &chars.clone().collect::<String>(),
                    )
                {
                    chars.next();
                    out.push('(');
                    chars.next();
                    out.push('(');
                    copy_arith_paren_body_raw(out, chars);
                } else {
                    chars.next();
                    out.push('(');
                    depth += 1;
                    if case_depth > 0 {
                        nested_case_subst += 1;
                    }
                    // rubash#3605: feed the skipped `(` to the case word
                    // machine — `(` ends a token, so `case` right after `$(`
                    // is a command-position keyword; otherwise `$(case` never
                    // armed the tracker and the pattern `)` closed the body
                    // one `)` early.
                    crate::lexer::skip::update_command_substitution_case_depth(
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
                    if crate::lexer::skip::esac_prev_token_char('(') {
                        prev_sig = Some('(');
                    }
                }
            }
            '\'' => {
                copy_single_quoted_raw(out, chars);
                word.clear();
                word_boundary = false;
            }
            '"' => {
                copy_double_quoted_raw(out, chars);
                word.clear();
                word_boundary = false;
            }
            '`' => {
                copy_backtick_raw(out, chars);
                word.clear();
                word_boundary = false;
            }
            '<' if chars.peek() == Some(&'<') => {
                // `<<`/`<<-` here-document — see the cursor form's arm.
                let mut probe = chars.clone();
                probe.next();
                if probe.next() != Some('<') {
                    let remaining: String = chars.clone().collect();
                    let (consumed, closes) = comsub_heredoc_skip(&remaining);
                    out.push_str(&remaining[..consumed]);
                    for _ in remaining[..consumed].chars() {
                        chars.next();
                    }
                    if closes {
                        break;
                    }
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

fn copy_backtick_raw(out: &mut String, chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    copy_backtick_body_preserving_syntax(out, chars);
}

pub(super) fn copy_backtick_body_preserving_syntax(
    out: &mut String,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) {
    copy_backtick_body_preserving_syntax_dq(out, chars, false);
}

/// `dq` mirrors `copy_backtick_body_cursor`'s dq flag: when the backtick
/// sits inside a double-quoted word, GNU has already folded `\"` to a bare
/// `"` while scanning the quotes (subst.c:921-931
/// string_extract_double_quoted stripdq arm; the same rule the cursor
/// variant documents for rubash#745). Outside quotes the body is copied
/// verbatim — `\` is preserved except before a newline it elides.
fn copy_backtick_body_preserving_syntax_dq(
    out: &mut String,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    dq: bool,
) {
    while let Some(ch) = chars.next() {
        if ch == '`' {
            out.push(ch);
            break;
        }
        if ch == '\\' {
            match chars.next() {
                Some('\n') => {}
                Some('\r') if chars.peek().copied() == Some('\n') => {
                    chars.next();
                }
                // DQ fold: the escape was already consumed by the double
                // quote scan, so the body sees a bare `"`. Only `"` is
                // folded — `\$`, `\\`, `\`` reach the same result either
                // way through the backtick decoder, and folding them here
                // would de-escape twice.
                Some('"') if dq => {
                    out.push('"');
                }
                Some(escaped) => {
                    out.push(ch);
                    out.push(escaped);
                }
                None => out.push(ch),
            }
            continue;
        }
        out.push(ch);
    }
}

// Source-mapped to subst.c::extract_dollar_brace_string: quote removal
// receives explicit outer-quote and POSIX context instead of conflating them.
pub(in crate::lexer) fn copy_braced_parameter_after_dollar(
    out: &mut String,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    posix: bool,
) {
    copy_braced_parameter_inner(out, chars, true, posix);
}

// Unquoted `${...}` units keep their body verbatim (GNU quote removal never
// strips quotes inside a parameter expansion; the expansion stage owns the
// quote state). Whole-word `${...}` tokens already bypass quote removal via
// the lexer's Variable path; this gives embedded occurrences the same shape.
pub(super) fn copy_braced_parameter_unquoted(
    out: &mut String,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
) {
    copy_braced_parameter_inner(out, chars, false, false);
}

/// Copy a `${...}` braced parameter verbatim for the expansion stage.
///
/// Normally `scan_braced_parameter` (dolbrace.rs) determines the span, but it
/// does not recognize `$'...'` ANSI-C quoting inside `${...}`: it treats `'`
/// as a regular single quote, so `\'` inside `$'\x5c\''` corrupts the brace
/// scan and extends the parameter past its real closing `}` (nquote2.sub
/// `${v/x/$'\x5c\''}`).  When the body contains `$'`, fall back to a local
/// scan that handles ANSI-C quoting with the same `\'` escape tracking.
fn copy_braced_parameter_inner(
    out: &mut String,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    outer_double_quote: bool,
    posix: bool,
) {
    // rubash#2772: same extquote-off rewrite as the cursor form (this
    // entry sits just past the `$`; rebuild the unit text to consult it).
    if outer_double_quote && !lex_extquote_enabled() && chars.peek() == Some(&'{') {
        let remaining: String = chars.clone().collect();
        let text = format!("${remaining}");
        if let Some((rewritten, byte_len)) = extquote_off_braced_rewrite(&text, true) {
            out.push_str(&rewritten);
            let consume = text[..byte_len].chars().count().saturating_sub(1);
            for _ in 0..consume {
                chars.next();
            }
            return;
        }
    }
    out.push('$');
    if chars.peek() != Some(&'{') {
        return;
    }
    let remaining: String = chars.clone().collect();
    // If the braced parameter body contains `$'` (ANSI-C quoting),
    // scan_braced_parameter would mishandle it: it treats `'` as a regular
    // single quote, so `\'` inside `$'\x5c\''` corrupts the brace scan and
    // extends the parameter past its real closing `}` (nquote2.sub).  Use a
    // local scan that tracks `\'` escapes inside `$'...'` instead.  Only
    // check within the brace body (up to the first `}` at depth 0) so `$'`
    // in later script text does not trigger the fallback.
    if braced_body_contains_ansi_c(&remaining) {
        copy_braced_parameter_with_ansi_c(out, chars, outer_double_quote, posix);
        return;
    }
    let mut wrapped = String::from("$");
    wrapped.push_str(&remaining);
    let context = BraceContext {
        outer_double_quote,
        posix,
        replacement_context: false,
        initial_state: DolbraceState::Param,
    };
    if let Some(scan) = scan_braced_parameter(&wrapped, context) {
        let consumed = wrapped[..scan.end].chars().count().saturating_sub(1);
        for _ in 0..consumed {
            if let Some(ch) = chars.next() {
                // Verbatim source copy: rubash#3816 owner-tagging (see the
                // cursor form).
                crate::lexer::ansi::push_tagged_source_char(out, ch);
            }
        }
        return;
    }
    // Fallback: copy character by character, tracking ${...} nesting.
    let Some(open) = chars.next() else {
        return;
    };
    out.push(open);
    let mut depth = 1usize;
    while let Some(ch) = chars.next() {
        crate::lexer::ansi::push_tagged_source_char(out, ch);
        if ch == '$' && chars.peek() == Some(&'{') {
            chars.next();
            out.push('{');
            depth += 1;
            continue;
        }
        if ch == '}' {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                break;
            }
        }
    }
}

/// Check whether the body of a `${...}` braced parameter contains `$'`
/// (ANSI-C quoting) before its real closing `}`.  Only scans up to the
/// first `}` at depth 0 so `$'` in later script text does not trigger the
/// fallback.
pub(super) fn braced_body_contains_ansi_c(remaining: &str) -> bool {
    let chars: Vec<char> = remaining.chars().collect();
    let mut index = 0usize;
    if chars.first() != Some(&'{') {
        return false;
    }
    index += 1;
    let mut depth = 1usize;
    let mut single = false;
    let mut double = false;
    while index < chars.len() {
        let ch = chars[index];
        if ch == '$' && index + 1 < chars.len() && chars[index + 1] == '\'' && !single && !double {
            return true;
        }
        if ch == '\\' && !single && index + 1 < chars.len() {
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
        if ch == '$' && index + 1 < chars.len() && chars[index + 1] == '{' && !single && !double {
            depth += 1;
            index += 2;
            continue;
        }
        if ch == '}' && !single && !double {
            depth -= 1;
            if depth == 0 {
                return false;
            }
            index += 1;
            continue;
        }
        index += 1;
    }
    false
}

/// Local `${...}` scanner that handles `$'...'` ANSI-C quoting inside the
/// body.  Tracks `\'` escapes so the closing `'` of the ANSI-C string is not
/// mistaken for a single-quote toggle, and the real closing `}` of the
/// braced parameter is found (nquote2.sub).
fn copy_braced_parameter_with_ansi_c(
    out: &mut String,
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    _outer_double_quote: bool,
    _posix: bool,
) {
    let Some(open) = chars.next() else {
        return;
    };
    out.push(open); // '{'
    let mut depth = 1usize;
    let mut single = false;
    let mut double = false;
    while let Some(ch) = chars.next() {
        // Verbatim source copy: rubash#3816 owner-tagging (see the cursor
        // form).
        crate::lexer::ansi::push_tagged_source_char(out, ch);
        // $'...' ANSI-C quoting: consume to the closing ' (handling \' escapes)
        if ch == '$' && chars.peek() == Some(&'\'') && !single && !double {
            chars.next();
            out.push('\'');
            let mut escaped = false;
            for quoted_ch in chars.by_ref() {
                crate::lexer::ansi::push_tagged_source_char(out, quoted_ch);
                if escaped {
                    escaped = false;
                    continue;
                }
                if quoted_ch == '\\' {
                    escaped = true;
                    continue;
                }
                if quoted_ch == '\'' {
                    break;
                }
            }
            continue;
        }
        // Backslash escaping (not in single quotes)
        if ch == '\\' && !single {
            if let Some(escaped) = chars.next() {
                crate::lexer::ansi::push_tagged_source_char(out, escaped);
            }
            continue;
        }
        // Single quote handling
        if ch == '\'' && !double {
            single = !single;
            continue;
        }
        // Double quote handling
        if ch == '"' && !single {
            double = !double;
            continue;
        }
        // Nested ${...}
        if ch == '$' && chars.peek() == Some(&'{') && !single && !double {
            chars.next();
            out.push('{');
            depth += 1;
            continue;
        }
        // Closing brace
        if ch == '}' && !single && !double {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                break;
            }
        }
    }
}
