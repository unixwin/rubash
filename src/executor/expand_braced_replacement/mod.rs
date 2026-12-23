mod quote_scan;

use super::*;

// Private markers used by the patsub replacement pipeline. They survive
// expand_embedded_parameters untouched and are resolved by
// finish_patsub_replacement into the final replacement text.
//
// rubash#843: user replacement data may legally BE one of these codepoints
// (`${v/b/$'\uE312x'}` must substitute the U+E312 glyph, GNU prints it
// verbatim). The scan pass therefore E400-escapes every literal
// registry-zone char it copies (push_replacement_literal, the #735
// mechanism) and the ANSI-C span decoder escapes typed glyphs at body
// collection, so a bare E310-E313 in the marked text is always pipeline
// protocol and an escaped pair is always user data; finish_patsub_
// replacement consumes the former, copies the latter verbatim, and its
// leak probe (strip_escape_pairs) asserts only live markers.
const PATSUB_QUOTED_VALUE_START: char = crate::executor::markers::PATSUB_QUOTED_VALUE_START;
const PATSUB_QUOTED_VALUE_END: char = crate::executor::markers::PATSUB_QUOTED_VALUE_END;
const PATSUB_QUOTED_AMP: char = crate::executor::markers::PATSUB_QUOTED_AMP;
const PATSUB_QUOTED_BACKSLASH: char = crate::executor::markers::PATSUB_QUOTED_BACKSLASH;

// Mirrors GNU's expand_no_split_dollar_star (subst.c:237) for the `=`/`:=`
// operator context: when set, unquoted `$*` with null IFS joins with IFS[0]
// (string_list_dollar_star) instead of space (string_list_dollar_at).
// parameter_brace_expand_word sets this for op == '=' (subst.c:4487).
thread_local! {
    pub(in crate::executor) static ASSIGNMENT_RHS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

// The W_NOSPLIT2 / expand_string_for_pat arm of expand_no_split_dollar_star
// (subst.c:237, set at subst.c:4518-4523 for pattern expansion): in a
// no-split context an unquoted `$*` with a null IFS takes
// string_list_dollar_star (concatenating join, subst.c:3048) instead of the
// string_list_dollar_at ' '-join + W_SPLITSPACE marking
// (subst.c:10662-10668). Set by expand_parameter_pattern_word while the
// pattern text is being expanded (`${x#$*}` removes the concatenated
// prefix "ab", never the ' '-joined "a b").
thread_local! {
    pub(in crate::executor) static NO_SPLIT_DOLLAR_STAR: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Run `f` with [`ASSIGNMENT_RHS`] set (save/restore for nesting).
pub(in crate::executor) fn with_assignment_rhs<T>(f: impl FnOnce() -> T) -> T {
    let old = ASSIGNMENT_RHS.with(|flag| flag.get());
    ASSIGNMENT_RHS.with(|flag| flag.set(true));
    let result = f();
    ASSIGNMENT_RHS.with(|flag| flag.set(old));
    result
}

/// Run `f` with [`NO_SPLIT_DOLLAR_STAR`] set (save/restore for nesting).
pub(in crate::executor) fn with_no_split_dollar_star<T>(f: impl FnOnce() -> T) -> T {
    let old = NO_SPLIT_DOLLAR_STAR.with(|f| f.get());
    NO_SPLIT_DOLLAR_STAR.with(|f| f.set(true));
    let result = f();
    NO_SPLIT_DOLLAR_STAR.with(|f| f.set(old));
    result
}

/// Run `f` with [`NO_SPLIT_DOLLAR_STAR`] cleared (save/restore for nesting).
pub(in crate::executor) fn without_no_split_dollar_star<T>(f: impl FnOnce() -> T) -> T {
    let old = NO_SPLIT_DOLLAR_STAR.with(|f| f.get());
    NO_SPLIT_DOLLAR_STAR.with(|f| f.set(false));
    let result = f();
    NO_SPLIT_DOLLAR_STAR.with(|f| f.set(old));
    result
}

/// Scalar values of the single-char special parameters usable as pattern
/// substitution names (subst.c:9837-9852 VALID_SPECIAL_LENGTH_PARAM plus
/// `$`/`0`/`!`). `@`/`*` are handled by the positional-list arm above.
fn patsub_special_parameter_value(exec: &Executor, var_name: &str) -> Option<String> {
    match var_name {
        "#" => Some(exec.shell_state.positional_window().len().to_string()),
        "?" => Some(exec.dollar_question_status().to_string()),
        "-" => Some(exec.shell_option_flags()),
        "$" => Some(exec.shell_pid_value().to_string()),
        "0" => Some(exec.script_name_value()),
        "!" => Some(exec.parameter_operator_value("!").unwrap_or_default()),
        _ => None,
    }
}

fn is_plain_patsub_pattern(pattern: &str) -> bool {
    pattern.bytes().all(|b| {
        (b.is_ascii_graphic() || b == b' ')
            && !matches!(b, b'\'' | b'"' | b'$' | b'{' | b'}' | b'\\' | b'`' | b'~')
    })
}

fn is_plain_patsub_replacement(replacement: &str) -> bool {
    replacement.bytes().all(|b| {
        (b.is_ascii_graphic() || b == b' ')
            && !matches!(
                b,
                b'\'' | b'"' | b'$' | b'{' | b'}' | b'\\' | b'`' | b'~' | b'&'
            )
    })
}

impl Executor {
    pub(in crate::executor) fn expand_braced_replacement_parameter(
        &self,
        name: &str,
    ) -> Option<String> {
        let (var_name, pattern, replacement, global) = parse_parameter_replacement(name)?;
        let plain_pattern = is_plain_patsub_pattern(pattern);
        let plain_replacement = is_plain_patsub_replacement(replacement);
        // Fast path for plain set scalar variables with plain ASCII pattern and
        // replacement (no quotes, expansions, escapes, tilde, `&`, or internal
        // storage markers): skips pattern/replacement/value cloning and the 6x
        // `dequote_storage_marks` allocation passes.
        if plain_pattern && plain_replacement && is_shell_name(var_name) {
            if let Some(Some(value)) = self.plain_scalar_value_ref(var_name) {
                if !value
                    .bytes()
                    .any(|b| matches!(b, 0x14 | 0x17 | 0x18 | 0x1a | 0x1f | 0xEE))
                {
                    return Some(self.replace_patsub_pattern(value, pattern, replacement, global));
                }
            }
        }
        // GNU subst.c:9362-9367 parameter_brace_patsub: an unset parameter
        // word returns NULL before getpattern, so neither the pattern nor
        // the replacement is expanded (rubash#3501).
        if self.pattern_word_is_silent(var_name, false, false) {
            return Some(String::new());
        }
        // GNU subst.c match_upattern applies FNMATCH_IGNCASE when nocasematch
        // is set, so pattern substitution honors the shopt (bash 4.3+).
        let pattern: std::borrow::Cow<'_, str> = if plain_pattern {
            std::borrow::Cow::Borrowed(pattern)
        } else {
            let unescaped: std::borrow::Cow<'_, str> = if pattern.contains(r"\/")
                || pattern.contains([
                    crate::executor::markers::DATA_BACKSLASH,
                    crate::executor::markers::DATA_DQUOTE,
                ]) {
                std::borrow::Cow::Owned(pattern.replace(r"\/", "/").replace(
                    [
                        crate::executor::markers::DATA_BACKSLASH,
                        crate::executor::markers::DATA_DQUOTE,
                    ],
                    "/",
                ))
            } else {
                std::borrow::Cow::Borrowed(pattern)
            };
            std::borrow::Cow::Owned(self.expand_parameter_pattern_word(&unescaped))
        };
        let replacement: std::borrow::Cow<'_, str> = if plain_replacement {
            std::borrow::Cow::Borrowed(replacement)
        } else {
            std::borrow::Cow::Owned(self.expand_patsub_replacement_text(replacement))
        };
        if let Some(value) =
            self.indirect_replacement_parameter(var_name, &pattern, &replacement, global)
        {
            return Some(value);
        }
        self.apply_braced_replacement_to_target(var_name, &pattern, &replacement, global)
    }

    fn apply_braced_replacement_to_target(
        &self,
        var_name: &str,
        pattern: &str,
        replacement: &str,
        global: bool,
    ) -> Option<String> {
        if matches!(var_name, "@" | "*") {
            // GNU pos_params_pat_subst (subst.c:9322) ->
            // string_list_pos_params (subst.c:3030-3074): `*` joins through
            // string_list_dollar_star (IFS[0]) when
            // expand_no_split_dollar_star is set — expand_string_assignment
            // (subst.c:4365) raises it for the whole assignment RHS, so
            // `b=${*/a/x}` joins with `+` under IFS=+ (array20.sub). An
            // unquoted `*` with IFS unset/empty takes string_list_dollar_at
            // -> ' ' outside assignment RHS; inside it the MATCH_ASSIGNRHS
            // upgrade (subst.c:9340-9341) re-quotes to dollar_star, which
            // joins with IFS[0] — '' for `IFS=` (concat, `${c=${*/}}` ->
            // `12`, exp11.sub) and the default ' ' for unset IFS.
            // `@` always goes through string_list_dollar_at
            // (subst.c:3058-3072), whose separator is ' ' under
            // PF_ASSIGNRHS or null IFS and IFS[0] otherwise.
            //
            // expand_no_split_dollar_star has two RB carriers: the
            // `inside_assignment_rhs` field for expand_string_assignment
            // (whole `b=...` RHS, subst.c:4365) and the ASSIGNMENT_RHS
            // thread-local for the `=`/`:=` brace-op RHS (subst.c:4487).
            let assign_rhs =
                self.inside_assignment_rhs.get() || ASSIGNMENT_RHS.with(|flag| flag.get());
            let separator = match self.shell_state.env_vars.get("IFS").map(String::as_str) {
                // IFS set and non-empty: dollar_star -> IFS[0] for `*`,
                // dollar_at -> IFS[0] for `@` only outside assignment RHS.
                Some(ifs) if !ifs.is_empty() => {
                    if var_name == "*" || !assign_rhs {
                        ifs.chars().next().map(String::from).unwrap_or_default()
                    } else {
                        " ".to_string()
                    }
                }
                // IFS= (empty): `*` in assignment RHS concatenates through
                // the re-quoted dollar_star path; every other shape is ' '.
                Some(_) if var_name == "*" && assign_rhs => String::new(),
                _ => " ".to_string(),
            };
            let (nocase, patsub_replacement, extglob) =
                self.replace_patsub_flags(pattern, replacement);
            return Some(
                self.shell_state
                    .positional_window()
                    .iter()
                    .map(|value| {
                        replace_parameter_pattern(
                            value,
                            pattern,
                            replacement,
                            global,
                            nocase,
                            patsub_replacement,
                            extglob,
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(&separator),
            );
        }
        if let Ok(index) = var_name.parse::<usize>() {
            // GNU patsub_replacement (subst.c:9424-9428) looks the target up
            // by name first: `0` is the special parameter $0 (shell name),
            // not positional_window[0] — `${0/0/x}` rewrites the script
            // name, and `${!x/0/Q}` with x=0 does too.
            if index == 0 {
                return Some(self.replace_patsub_pattern(
                    &self.script_name_value(),
                    pattern,
                    replacement,
                    global,
                ));
            }
            return Some(
                self.shell_state
                    .positional_window()
                    .get(index.saturating_sub(1))
                    .map(|value| {
                        self.replace_patsub_pattern(
                            &value.replace(crate::executor::markers::QUOTED_WORD_PREFIX, ""),
                            pattern,
                            replacement,
                            global,
                        )
                    })
                    .unwrap_or_default(),
            );
        }
        if let Some(value) = patsub_special_parameter_value(self, var_name) {
            // subst.c:9837-9852: the single-char specials (`#`, `?`, `-`,
            // `@`, `*`, `$`, `0`, `!`) are valid pattern-substitution
            // names — `${#/x/y}` substitutes on $#.
            return Some(self.replace_patsub_pattern(&value, pattern, replacement, global));
        }
        if let Some(value) = self.array_element_parameter_value(var_name) {
            return Some(self.replace_patsub_pattern(&value, pattern, replacement, global));
        }
        if let Some(array_name) = var_name
            .strip_suffix("[@]")
            .or_else(|| var_name.strip_suffix("[*]"))
        {
            return Some(
                self.shell_state
                    .env_vars
                    .get(array_name)
                    .map(|value| {
                        let (nocase, patsub_replacement, extglob) =
                            self.replace_patsub_flags(pattern, replacement);
                        let values = array_values(value)
                            .into_iter()
                            .map(|value| {
                                replace_parameter_pattern(
                                    &value,
                                    pattern,
                                    replacement,
                                    global,
                                    nocase,
                                    patsub_replacement,
                                    extglob,
                                )
                            })
                            .collect::<Vec<_>>();
                        self.join_expanded_array_values(values, var_name)
                    })
                    .unwrap_or_default(),
            );
        }
        if is_shell_name(var_name) {
            // GNU variables.c get_string_value: a bare array name expands to
            // element [0], so pattern substitution must operate on that
            // element (${av/??/xx} -> "xxcd"), not the raw typed storage
            // (previously leaked `xx[0]="abcd"` fragments). This also keeps
            // the nameref chain resolution the old inline code performed.
            return Some(
                self.parameter_pattern_scalar_value(var_name)
                    .map(|value| self.replace_patsub_pattern(&value, pattern, replacement, global))
                    .unwrap_or_default(),
            );
        }
        None
    }

    /// One entry point for pattern substitution: reads nocasematch and the
    /// patsub_replacement shopt (default on in bash 5.2) and runs the single
    /// replacement pass in parameter_replace.rs.
    fn replace_patsub_flags(&self, pattern: &str, replacement: &str) -> (bool, bool, bool) {
        let nocase = pattern
            .bytes()
            .any(|b| b.is_ascii_alphabetic() || b >= 0x80)
            && self.nocasematch_enabled();
        let patsub_replacement = replacement.bytes().any(|b| matches!(b, b'&' | b'\\'))
            && crate::builtins::shopt::option_enabled(
                &self.shell_state.env_vars,
                "patsub_replacement",
            );
        let extglob = pattern.contains('(') && self.extglob_enabled();
        (nocase, patsub_replacement, extglob)
    }

    pub(in crate::executor) fn replace_patsub_pattern(
        &self,
        value: &str,
        pattern: &str,
        replacement: &str,
        global: bool,
    ) -> String {
        let (nocase, patsub_replacement, extglob) = self.replace_patsub_flags(pattern, replacement);
        replace_parameter_pattern(
            value,
            pattern,
            replacement,
            global,
            nocase,
            patsub_replacement,
            extglob,
        )
    }

    /// Expands the replacement side of a pat-substitution in one pass,
    /// mirroring GNU subst.c parameter_brace_patsub:9424-9444. The
    /// replacement is expanded with its own quote state intact
    /// (expand_string_for_patsub); a leading tilde is expanded
    /// (expand_string_for_pat); and quote_string_for_repl (subst.c:3891)
    /// turns quoted `&`/backslash into the `\&`/`\\` data consumed by the
    /// strcreplace pass in pat_subst.
    pub(in crate::executor) fn expand_patsub_replacement_text(&self, replacement: &str) -> String {
        if is_plain_patsub_replacement(replacement) {
            return replacement.to_string();
        }
        let patsub_replacement = crate::builtins::shopt::option_enabled(
            &self.shell_state.env_vars,
            "patsub_replacement",
        );
        let chars: Vec<char> = replacement.chars().collect();
        // rubash#1109 item 1: at compat <= 42 the replacement undergoes NO
        // quote removal (the pre-4.3 patsub behavior bash 4.3 gated behind
        // compat42): quote characters are literal data, expansions proceed
        // straight through them (`${v/b/'$y'}` -> 'Y'), a backslash quotes
        // only the quotable set and otherwise stays literal, and a leading
        // tilde is not expanded.
        if crate::builtins::shopt::compatibility_level(&self.shell_state.env_vars) <= 42 {
            let marked = Self::mark_patsub_replacement_quotes_compat42(&chars);
            let expanded = self.expand_embedded_parameters(&marked);
            return self.finish_patsub_replacement(&expanded, patsub_replacement);
        }
        // GNU expands a leading tilde in the replacement string regardless
        // of outer quoting and of the shopt state (new-exp16.sub P1/P2).
        if chars.first() == Some(&'~') && (replacement == "~" || replacement.starts_with("~/")) {
            if let Some(expanded) =
                tilde_expand::expand_word_prefix(replacement, &self.shell_state.env_vars)
            {
                let expanded = self.expand_embedded_parameters(&expanded);
                return self.finish_patsub_replacement(&expanded, patsub_replacement);
            }
        }
        let marked = Self::mark_patsub_replacement_quotes(&chars);
        let expanded = self.expand_embedded_parameters(&marked);
        self.finish_patsub_replacement(&expanded, patsub_replacement)
    }

    /// The compat <= 42 marking pass (rubash#1109 item 1): like
    /// mark_patsub_replacement_quotes, but quote characters are protected
    /// literal data (DATA_SQUOTE/DATA_DQUOTE) instead of span delimiters,
    /// so the expander walks straight through them and the finish pass
    /// restores them as literal quotes in the output.
    fn mark_patsub_replacement_quotes_compat42(chars: &[char]) -> String {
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
    fn mark_patsub_replacement_quotes(chars: &[char]) -> String {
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
    fn finish_patsub_replacement(&self, expanded: &str, patsub_replacement: bool) -> String {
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

    fn indirect_replacement_parameter(
        &self,
        var_name: &str,
        pattern: &str,
        replacement: &str,
        global: bool,
    ) -> Option<String> {
        let indirect_name = var_name.strip_prefix('!')?;
        if let Some(target_name) = self.nameref_target_name(indirect_name) {
            return Some(self.replace_patsub_pattern(&target_name, pattern, replacement, global));
        }

        // VALID_INDIR_PARAM specials and positional digits
        // (subst.c:7839-7881 parameter_brace_find_indir): t is the
        // parameter the source VALUE names and the patsub applies to
        // that parameter — `${!?/a/Q}` with $?=0 is `${0/a/Q}`. An env
        // lookup of `?` sees no cell, so the generic path below would
        // return NULL and render empty.
        if indirect_name.len() == 1 && matches!(indirect_name, "#" | "?" | "@" | "*")
            || !indirect_name.is_empty() && indirect_name.chars().all(|c| c.is_ascii_digit())
        {
            let Some(t) = self.indirect_holder_target_name(indirect_name) else {
                return Some(String::new());
            };
            if !Self::is_valid_indirect_target(&t) {
                return Some(String::new());
            }
            // rubash#4688: `pattern` and `replacement` are already expanded once
            // by `expand_braced_replacement_parameter`. Dispatch directly to the
            // target evaluator instead of re-formatting `{t}{rep}{pattern}/{replacement}`
            // and re-entering `expand_braced_replacement_parameter`, which
            // double-expanded both words and misread literal quote/slash chars
            // (e.g. `${!1//\'/\047}` -> `pattern="'"` -> spurious unclosed `'`).
            return self.apply_braced_replacement_to_target(&t, pattern, replacement, global);
        }

        let target_expr = self.shell_state.env_vars.get(indirect_name)?;
        let values = self.indirect_target_values(target_expr);
        if values.is_empty() {
            return Some(String::new());
        }

        let (nocase, patsub_replacement, extglob) = self.replace_patsub_flags(pattern, replacement);
        let values = values
            .into_iter()
            .map(|value| {
                replace_parameter_pattern(
                    &value,
                    pattern,
                    replacement,
                    global,
                    nocase,
                    patsub_replacement,
                    extglob,
                )
            })
            .collect::<Vec<_>>();
        Some(self.join_expanded_array_values(values, target_expr))
    }
}
