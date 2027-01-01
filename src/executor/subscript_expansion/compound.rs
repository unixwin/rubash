//! Compound array assignment subscript rewriting and expansion helpers.

use super::*;

impl Executor {
    /// GNU arrayfunc.c:557-618 `expand_compound_array_assignment` +
    /// :700-836 `assign_compound_array_list`: resolve each `[sub]=` /
    /// `[sub]+=` element subscript inside a stored `( ... )` compound
    /// value and rewrite it to its final form, so the storage helpers see
    /// plain `[index]=value` / `[key]=value` tokens.
    ///
    /// Provenance differs by caller:
    ///
    ///   * `preexpanded == true` — `name=(...)` assignment words whose
    ///     value text already went through word expansion once. Indexed
    ///     subscripts are ExpandedOnce data (option gates the second
    ///     `expand_arith_string` pass inside `array_expand_index`);
    ///     associative subscripts are the already-expanded literal key
    ///     (`expand_subscript_string` at arrayfunc.c:817 runs on the
    ///     *unexpanded* GNU list, which corresponds to our stored text —
    ///     expansion products inside it stay literal, so a surviving
    ///     `$(...)` is data, not a command to run).
    ///   * `preexpanded == false` — `declare`/`local` `name=(...)` argument
    ///     text, which GNU expands inside `expand_compound_array_assignment`
    ///     (`expand_words_no_vars` for indexed, `expand_subscript_string`
    ///     for assoc). Indexed subscripts then pass through
    ///     `array_expand_index` which expands AGAIN (GNU 5.3.0 executes a
    ///     `$(...)` produced by the first pass here — verified empirically),
    ///     so two `expand_subscript_string` passes run unconditionally.
    ///
    /// Returns `None` after printing the GNU diagnostic when an indexed
    /// subscript fails evaluation ("operand expected") — the caller must
    /// abandon the whole assignment with status 1.
    /// Returns Err(partial) on an element failure: GNU
    /// assign_compound_array_list (arrayfunc.c:765-830) reports the error
    /// and BREAKS — elements already processed still bind and the array is
    /// materialized (`b=([k]=v [""]=x [k2]=v2)` leaves `b=([k]="v")`, rc=1).
    /// Callers must store the partial text instead of dropping the
    /// assignment wholesale.
    pub(in crate::executor) fn rewrite_compound_element_subscripts(
        &mut self,
        name: &str,
        value: &str,
        assoc: bool,
        preexpanded: bool,
    ) -> Result<String, String> {
        let Some(inner) = value
            .strip_prefix('(')
            .and_then(|value| value.strip_suffix(')'))
        else {
            return Ok(value.to_string());
        };
        if !preexpanded {
            return self.expand_declare_compound_elements(name, inner, assoc);
        }
        let mut out = String::with_capacity(inner.len());
        let mut index = 0usize;
        let mut token_start = true;
        // GNU assign_compound_array_list (arrayfunc.c:745-747) checks the
        // subscript form with `w[0] == '['` on the WORD only: a `[` inside a
        // quoted element value is data and never resolves. parse_string_to
        // word_list (arrayfunc.c:580) tokenizes with real quoting, so the
        // rewrite walk must track quote state — without it, a field-split
        // product (ARRAY_FIELD_SPLIT_MARKER + wrapped value, issue #198) or
        // a quoted `[k]=v` value (`a=([0]="x [p]=y")`) had every
        // whitespace-delimited `[..]=` span inside the value resolved as a
        // subscript. Escapes: `\x` is literal inside `"` and outside quotes;
        // `'` has no escapes.
        let mut in_single = false;
        let mut in_double = false;
        let mut escaped = false;
        while index < inner.len() {
            // GNU expand_compound_array_assignment (arrayfunc.c:557) hands the
            // stored list to parse_string_to_word_list (arrayfunc.c:580),
            // which copies element text verbatim as bytes — multibyte
            // characters and carrier bytes pass through untouched. Decode
            // whole chars here: `bytes[index] as char` latin-1-promoted every
            // UTF-8 byte, corrupting both non-ASCII elements (`x=(é)` stored
            // `Ã©`) and the PUA data-quote carriers (U+E010/U+E011 stand in
            // for the CTLESC protection GNU gives decoded $'...' quotes via
            // sh_single_quote at parse.y:5566-5575 — issue #109: `x=($'a"b')`
            // leaked the marker bytes as î\x80\x91).
            let Some(ch) = inner.get(index..).and_then(|rest| rest.chars().next()) else {
                break;
            };
            if escaped {
                escaped = false;
                out.push(ch);
                index += ch.len_utf8();
                continue;
            }
            match ch {
                '\\' if !in_single => escaped = true,
                '\'' if !in_double => in_single = !in_single,
                '"' if !in_single => in_double = !in_double,
                _ => {}
            }
            // A `[` at a token start may begin a `[sub]=value` element —
            // never inside quotes (see the tracking comment above).
            if ch == '[' && token_start && !in_single && !in_double {
                if let Some((sub_end, after)) = scan_compound_subscript(inner, index) {
                    let sub = &inner[index + 1..sub_end];
                    if after == CompoundSubscriptTail::Assignment {
                        if assoc {
                            let key = if preexpanded {
                                // The stored list already went through word
                                // expansion once: every `$`/`$(...)` still in
                                // the subscript text is a protected expansion
                                // product, so the deferred
                                // expand_subscript_string at arrayfunc.c:817
                                // yields the literal text in BOTH option
                                // modes (verified against GNU 5.3.0 —
                                // `A=([$k]=v)` never re-executes the
                                // substitution). Only quote removal is left
                                // to model.
                                dequote_compound_subscript(sub)
                            } else {
                                // Declare-path unexpanded list:
                                // expand_subscript_string at arrayfunc.c:817
                                // expands the stored subscript text, quotes
                                // included.
                                self.expand_subscript_string(sub)
                            };
                            if key.is_empty() {
                                // GNU err_badarraysub (arrayfunc.c:765-767
                                // assign_compound_array_list) prints the
                                // ELEMENT WORD as the parsed list carries it:
                                // the raw `[sub]=value` text with `$'...'`
                                // spans parse-cooked — `[$'']=1` reports
                                // `['']=1`, while the quotes and value ride
                                // verbatim (`[""]=1`, `[$u]=1`, `[]=1`). The
                                // declare operand path keeps the rebuilt
                                // `[key]='value'` form (its
                                // expand_compound_array_assignment rebuild is
                                // a different producer; pinned as parity).
                                self.report_bad_array_subscript(
                                    &crate::executor::arithmetic::requote_arith_span_token_text(
                                        compound_element_word(inner, index),
                                    ),
                                );
                                return Err(format!("({out})"));
                            }
                            out.push('[');
                            out.push_str(&encode_compound_assoc_key(&key));
                            out.push(']');
                            index = sub_end + 1;
                            token_start = false;
                            continue;
                        }
                        let resolved = if preexpanded {
                            // expand_words_no_vars already ran once; only
                            // quote removal on the subscript text is left.
                            let once = dequote_compound_subscript(sub);
                            self.resolve_array_subscript(SubscriptSource::ExpandedOnce(&once))
                        } else {
                            // GNU expand_words_no_vars expands the element
                            // word once, then array_expand_index expands
                            // the subscript text again (5.3.0: the second
                            // pass is not gated by array_expand_once on
                            // this path).
                            let once = self.expand_subscript_string(sub);
                            self.expand_subscript_string(&once)
                        };
                        if resolved.is_empty() {
                            // An element word that failed arithmetically
                            // already jumped DISCARD (arrayfunc.c:610);
                            // its empty subscript is never diagnosed.
                            if !self.shell_state.arithmetic_expansion_error.get() {
                                self.report_bad_array_subscript(&compound_element_diagnostic_word(
                                    inner, index, sub_end, &resolved, false,
                                ));
                            }
                            return Err(format!("({out})"));
                        }
                        // GNU arrayfunc.c:786-792 assign_compound_array_list:
                        // ALL_ELEMENT_SUB rejects [@]/[*] on indexed arrays
                        // before arithmetic eval, naming the whole element
                        // word (rubash#636). No abort, like the []= arm: Err
                        // carries GNU's break (partial store kept, eval
                        // contains it). Assoc keys never reach here (the
                        // assoc arm above returns first); match the resolved
                        // text exactly, so `[ @ ]` still takes the arith path.
                        if matches!(resolved.as_str(), "@" | "*") {
                            eprintln!(
                                "{}{}: cannot assign to non-numeric index",
                                self.diagnostic_prefix(),
                                compound_element_diagnostic_word(
                                    inner, index, sub_end, &resolved, false
                                )
                            );
                            use std::io::Write;
                            let _ = std::io::stderr().flush();
                            return Err(format!("({out})"));
                        }
                        let eval_text = strip_gnu_ctlesc_pairs(&resolved);
                        let Some(index_value) =
                            self.eval_indexed_subscript_expression(&eval_text, true)
                        else {
                            self.report_indexed_subscript_error_unless_nounset(&eval_text);
                            // A nounset trap aborts with the fatal status;
                            // the partial `out` still returns so written
                            // elements keep GNU's partial-store shape
                            // (rubash#639).
                            self.raise_nounset_subscript_abort();
                            return Err(format!("({out})"));
                        };
                        out.push('[');
                        out.push_str(&index_value.to_string());
                        out.push(']');
                        index = sub_end + 1;
                        token_start = false;
                        continue;
                    }
                }
            }
            out.push(ch);
            index += ch.len_utf8();
            // Token boundaries exist only outside quotes: whitespace inside
            // '...'/"..." is element data, not a word separator.
            token_start = ch.is_ascii_whitespace() && !in_single && !in_double;
        }
        Ok(format!("({out})"))
    }

    /// GNU arrayfunc.c:557-617 `expand_compound_array_assignment` +
    /// :623-665 `assign_assoc_from_kvlist` + :700-836
    /// `assign_compound_array_list` on the `declare`/`local`/`typeset`
    /// operand path (`preexpanded == false`): the compound body is still
    /// literal text here — word expansion deliberately leaves it alone — so
    /// each element word is parsed and expanded the way the builtin does
    /// it:
    ///
    ///   * indexed bare elements go through `expand_words_no_vars`
    ///     (subst.c:12590): full word expansion plus field splitting;
    ///   * indexed `[sub]=value` words expand once (their RHS keeps
    ///     W_ASSIGNMENT no-split semantics, subst.c:4357
    ///     expand_string_assignment), then `array_expand_index` re-evaluates
    ///     the subscript text — modeled by the existing two-pass
    ///     `expand_subscript_string` + `eval_indexed_subscript_expression`;
    ///   * assoc `[key]=value` words expand the key through
    ///     `expand_subscript_string` (arrayfunc.c:817/865) and the value
    ///     through `expand_assignment_string_to_string` (subst.c:3881) —
    ///     no field split;
    ///   * assoc kv-pair words alternate the same two expanders
    ///     (assign_assoc_from_kvlist arrayfunc.c:644-665).
    ///
    /// A `\x03` lead-in (DEFERRED_COMPOUND_BODY, token_actions.rs) marks a
    /// whole-single-quoted operand body whose carriers stand for the
    /// original syntax characters: `\x1f` decodes to a real `$`, `\x18` to
    /// a real `"`, etc. Without it the body already went through word
    /// expansion and a surviving `\x1f` is a protected literal `$` (data).
    fn expand_declare_compound_elements(
        &mut self,
        name: &str,
        inner: &str,
        assoc: bool,
    ) -> Result<String, String> {
        let body = match inner.strip_prefix(crate::executor::types::DEFERRED_COMPOUND_BODY) {
            Some(rest) => std::borrow::Cow::Owned(decode_deferred_compound_body(rest)),
            None => std::borrow::Cow::Borrowed(inner),
        };
        let tokens: Vec<String> =
            crate::executor::assignment_helpers::split_storage_words(&body).collect();
        // GNU arrayfunc.c:557-610 expand_compound_array_assignment ->
        // expand_words_no_vars -> subst.c:13250 brace_expand_word_list:
        // indexed compound-declare elements undergo brace expansion before
        // parameter/command/pathname expansion (assoc returns early at
        // arrayfunc.c:594-599 without expand_words_no_vars, rubash#3970).
        let tokens: Vec<String> = if !assoc
            && self
                .shell_state
                .env_vars
                .shell_option_enabled("braceexpand")
        {
            let mut expanded_tokens: Vec<String> = Vec::new();
            for token in tokens {
                if token.starts_with(ARRAY_FIELD_SPLIT_MARKER)
                    || token.starts_with(STORAGE_WORD_PREFIX)
                {
                    expanded_tokens.push(token);
                    continue;
                }
                for product in crate::expand::braces::expand_braces_tagged(&token) {
                    // rubash#3969, declare face: GNU's storage-side rescan
                    // (expand_words_no_vars -> expand_word_internal's `` ` ``
                    // case, subst.c:11568-11593) reaches the same verdict the
                    // command-word layer reports for plain compounds — a
                    // brace product carrying an unclosed backquote is an
                    // expand_word_error abandoning the whole assignment.
                    // The generic latch consumers for this command already
                    // ran (the verdict is raised inside the builtin), so
                    // consume the latch on the spot and arm the reader-level
                    // DISCARD, mirroring command_execute.rs's redirect
                    // pre-pass.
                    if let Some(index) =
                        crate::expand::braces::unclosed_backquote_index(&product.text)
                    {
                        self.report_brace_product_backquote_failure(&product.text[index..]);
                        self.shell_state.parameter_bad_substitution.set(false);
                        self.shell_state.bad_substitution_discard_only.set(false);
                        self.shell_state.bad_substitution_reported.set(false);
                        self.raise_evalerror_abort();
                        return Err("()".to_string());
                    }
                    if !product.text.is_empty() || product.sequence_null {
                        expanded_tokens.push(product.text);
                    }
                }
            }
            expanded_tokens
        } else {
            tokens
        };
        let mut elements: Vec<String> = Vec::new();
        // An arithmetic error in an element word jumps DISCARD out of
        // expand_words_no_vars (arrayfunc.c:610) with nothing bound and no
        // subscript diagnostic.
        let was_arith_error = self.shell_state.arithmetic_expansion_error.get();
        macro_rules! discard_on_arith_error {
            () => {
                if !was_arith_error && self.shell_state.arithmetic_expansion_error.get() {
                    if !self.shell_state.arithmetic_nounset_error.get() {
                        self.raise_evalerror_abort();
                    }
                    return Err("()".to_string());
                }
            };
        }

        if assoc {
            // GNU kvpair_assignment_p (arrayfunc.c:665): the FIRST word
            // decides — a `[`-led word selects the strict [key]=value loop,
            // anything else is alternating literal key/value pairs. A glued
            // word-expansion product (compound_field_split_transport) rides
            // behind the ARRAY_FIELD_SPLIT_MARKER prefix, so its `[` bytes
            // are data and it never selects strict mode (W_ASSIGNMENT is
            // parse-time only, parse.y:5786) — but the prefix is transport,
            // not key text, so it comes off before the expansion.
            let strict = tokens.first().is_some_and(|token| token.starts_with('['));
            fn strip_transport(token: &str) -> &str {
                token
                    .strip_prefix(ARRAY_FIELD_SPLIT_MARKER)
                    .unwrap_or(token)
            }
            if !strict {
                for pair in tokens.chunks(2) {
                    let key = self.expand_subscript_string(strip_transport(&pair[0]));
                    let value = pair
                        .get(1)
                        .map(|value| {
                            self.expand_compound_assignment_rhs(name, strip_transport(value))
                        })
                        .unwrap_or_default();
                    elements.push(quote_compound_field_value(&key));
                    elements.push(quote_compound_field_value(&value));
                }
                return Ok(format!("({})", elements.join(" ")));
            }
            for token in &tokens {
                let subscripted = token
                    .starts_with('[')
                    .then(|| scan_compound_subscript(token, 0))
                    .flatten()
                    .filter(|(_, tail)| *tail == CompoundSubscriptTail::Assignment);
                let Some((sub_end, _)) = subscripted else {
                    // A bare word in strict form draws "must use subscript"
                    // from assoc_bare_elements upstream; keep its text.
                    elements.push(token.clone());
                    continue;
                };
                let sub = &token[1..sub_end];
                // GNU arrayfunc.c:817/865: the assoc key takes one
                // expand_subscript_string pass on the stored text.
                let key = self.expand_subscript_string(sub);
                discard_on_arith_error!();
                if key.is_empty() {
                    self.report_bad_array_subscript(&compound_token_diagnostic_word(
                        token, sub_end, &key, true,
                    ));
                    return Err(format!("({})", elements.join(" ")));
                }
                let tail = &token[sub_end + 1..];
                let (op, raw_value) = tail
                    .strip_prefix("+=")
                    .map(|value| ("+=", value))
                    .unwrap_or_else(|| ("=", tail.strip_prefix('=').unwrap_or(tail)));
                let expanded_value = self.expand_compound_assignment_rhs(name, raw_value);
                elements.push(format!(
                    "[{}]{}{}",
                    encode_compound_assoc_key(&key),
                    op,
                    quote_compound_field_value(&expanded_value)
                ));
            }
            return Ok(format!("({})", elements.join(" ")));
        }

        for token in &tokens {
            // Field-split products pre-marked by word-stage expansion
            // (\x10) and rendered-array words (\x1d) are already final.
            if token.starts_with(ARRAY_FIELD_SPLIT_MARKER) || token.starts_with(STORAGE_WORD_PREFIX)
            {
                elements.push(token.clone());
                continue;
            }
            let subscripted = token
                .starts_with('[')
                .then(|| scan_compound_subscript(token, 0))
                .flatten()
                .filter(|(_, tail)| *tail == CompoundSubscriptTail::Assignment);
            if let Some((sub_end, _)) = subscripted {
                let sub = &token[1..sub_end];
                // GNU expand_words_no_vars expands the element word once,
                // then array_expand_index expands the subscript text again
                // (5.3.0: the second pass is not gated by array_expand_once
                // on this path).
                let once = self.expand_subscript_string(sub);
                let resolved = self.expand_subscript_string(&once);
                discard_on_arith_error!();
                if resolved.is_empty() {
                    self.report_bad_array_subscript(&compound_token_diagnostic_word(
                        token, sub_end, &resolved, false,
                    ));
                    return Err(format!("({})", elements.join(" ")));
                }
                // Same ALL_ELEMENT_SUB rejection as the rewrite path above
                // (GNU arrayfunc.c:786-792, rubash#636).
                if matches!(resolved.as_str(), "@" | "*") {
                    eprintln!(
                        "{}{}: cannot assign to non-numeric index",
                        self.diagnostic_prefix(),
                        compound_token_diagnostic_word(token, sub_end, &resolved, false)
                    );
                    use std::io::Write;
                    let _ = std::io::stderr().flush();
                    return Err(format!("({})", elements.join(" ")));
                }
                let eval_text = strip_gnu_ctlesc_pairs(&resolved);
                let Some(index_value) = self.eval_indexed_subscript_expression(&eval_text, true)
                else {
                    self.report_indexed_subscript_error_unless_nounset(&eval_text);
                    // Same nounset-abort routing as the rewrite path above
                    // (rubash#639).
                    self.raise_nounset_subscript_abort();
                    return Err(format!("({})", elements.join(" ")));
                };
                let tail = &token[sub_end + 1..];
                let (op, raw_value) = tail
                    .strip_prefix("+=")
                    .map(|value| ("+=", value))
                    .unwrap_or_else(|| ("=", tail.strip_prefix('=').unwrap_or(tail)));
                // W_ASSIGNMENT element: the RHS expands with assignment
                // semantics — no field splitting (array.tests:
                // declare -a b1='([1]=$v)' stores [1]="a b").
                let expanded_value = self.expand_compound_assignment_rhs(name, raw_value);
                elements.push(format!(
                    "[{index_value}]{op}{}",
                    quote_compound_field_value(&expanded_value)
                ));
                continue;
            }
            // Bare element: GNU expand_words_no_vars (arrayfunc.c:610) runs
            // the full word expansion on the element text — parameter and
            // command substitution, "${a[@]}" fan-out, field splitting and
            // pathname expansion included. Re-lexing the raw token through
            // the command-word expander reproduces all of it, including the
            // multi-word result of a quoted "${d[@]}" element.
            //
            // rubash#413: field splitting applies only to UNQUOTED
            // EXPANSION RESULTS (subst.c:13205 expand_word_list_internal —
            // list_string splits what `$`-expansion produced, never the
            // literal word bytes). The element word itself was already
            // assembled by the P_ARRAYSUB element-leading-`[` rule
            // (parse.y:5635-5651, #391): `[ empty ]` is ONE word whose
            // spaces are span data. A token with no unquoted `$`/backtick
            // trigger has nothing to expand, so the re-lex can only
            // field-split raw span spaces GNU keeps glued — handle such
            // words like the declare storage glob gate does
            // (compound_element_glob_pattern over the raw token, quote
            // removal on the stored value).
            if compound_element_word_has_no_expansion(token) {
                let glob_word = crate::executor::glob::compound_element_glob_pattern(token);
                match super::glob::pathname_expand_word(
                    &glob_word,
                    &self.shell_state.env_vars,
                    &self.shell_state.cwd,
                    &self.open_fds(),
                ) {
                    super::glob::PathnameExpansion::Matches(matches) => {
                        for value in matches {
                            elements.push(format!(
                                "{ARRAY_FIELD_SPLIT_MARKER}{}",
                                quote_compound_field_value(&value)
                            ));
                        }
                    }
                    super::glob::PathnameExpansion::NoMatch => {
                        // A whole-quote-wrapped token was never splittable
                        // (quoted words don't split, subst.c:13219
                        // W_QUOTED): pushing the dequoted-then-requoted
                        // form routes it into the dequote-then-glob arm
                        // downstream, which drops the quoting state
                        // (issue377: ("$x") with x='*' stored the
                        // matches). Serialize the quoting state INSIDE
                        // the quotes instead (CTLESC pairs, like the
                        // producer below): the downstream glob gate
                        // declines protected words, the tail stores them
                        // whole (the wrapper still suppresses the
                        // whitespace split) and dequoted. Unwrapped tokens
                        // keep the old form (their quotes, if any, are
                        // DATA); subscript detection downstream reads the
                        // dequoted text either way.
                        let wrapped = token.len() >= 2
                            && ((token.starts_with('"') && token.ends_with('"'))
                                || (token.starts_with('\'') && token.ends_with('\'')));
                        if wrapped {
                            // Every data character is CTLESC-prefixed here, so
                            // a bare `\'` is the unquoted pair of `'a'\''b'`;
                            // inside `"..."` its backslash would be data.
                            let glob_word = glob_word
                                .replace(r"\'", &format!("{}'", crate::executor::markers::CTLESC));
                            elements.push(format!("{ARRAY_FIELD_SPLIT_MARKER}\"{glob_word}\""));
                        } else {
                            elements.push(format!(
                                "{ARRAY_FIELD_SPLIT_MARKER}{}",
                                quote_compound_field_value(
                                    &super::arrays::dequote_compound_element_rhs(token)
                                )
                            ));
                        }
                    }
                    super::glob::PathnameExpansion::Fail(pattern) => {
                        self.report_failglob(&pattern);
                        // rubash#753: a failglob element is GNU's
                        // expand_words_no_vars DISCARD, not the
                        // partial-bind break the bad-subscript class takes
                        // — arm the abandon (and its class) so the declare
                        // caller fails the whole operand instead of binding
                        // the partial.
                        self.raise_evalerror_abort();
                        self.evalerror_failglob_pending.set(true);
                        return Err(format!("({})", elements.join(" ")));
                    }
                }
                continue;
            }
            for field in self.expand_indexed_element_fields(token) {
                let fields = match super::glob::pathname_expand_word(
                    &field,
                    &self.shell_state.env_vars,
                    &self.shell_state.cwd,
                    &self.open_fds(),
                ) {
                    super::glob::PathnameExpansion::Matches(matches) => matches,
                    super::glob::PathnameExpansion::NoMatch => vec![field],
                    super::glob::PathnameExpansion::Fail(pattern) => {
                        self.report_failglob(&pattern);
                        // rubash#753: same failglob-class arming as the
                        // alternate-word arm above — the declare caller
                        // must fail the operand, not bind the partial.
                        self.raise_evalerror_abort();
                        self.evalerror_failglob_pending.set(true);
                        return Err(format!("({})", elements.join(" ")));
                    }
                };
                for field in fields {
                    // \x10 marks the field as a word-expansion product so the
                    // storage layer stores it bare even when it looks like a
                    // [subscript]= assignment (GNU: the flag is parse-time only).
                    //
                    // A field that ended in a COMPOUND_EXPANSION_WS_TAG /
                    // IFS_GLUE pair was split AT that tagged whitespace (the
                    // word-stage transport for an unquoted substitution's
                    // field boundaries, embedded_mutations
                    // mark_expansion_whitespace). GNU discards the split
                    // boundary itself: subst.c field splitting (list_string,
                    // subst.c:9311-9400) drops the IFS characters that
                    // terminate a field, so the element value never keeps
                    // them. Leaving the tag in the field text made the
                    // storage-side split_indexed_tagged_token re-split the
                    // already-quoted element mid-word and store the orphan
                    // quote/marker bytes as data (`local -a w=( $(declare -F
                    // foo) )` stored [0]=`foo" \x10"1`). Bare PUA-zone marker
                    // chars are never user data here (literal zone chars
                    // travel E400-escaped), so stripping them is safe.
                    let field = crate::executor::markers::restore_bare_sentinels(
                        &field.replace(crate::executor::markers::IFS_GLUE, ""),
                        // E309 is registry-zone — a typed `$'\uE309'`
                        // arrives E400-escaped and is user data; strip
                        // only the BARE tag (rubash#840).
                        &[(crate::executor::markers::COMPOUND_EXPANSION_WS_TAG, "")],
                    );
                    // A field still carrying CTLESC (\x11) protection is a
                    // QUOTED element product — expand_command_word
                    // CTLESC-protects every character of a quoted word's
                    // result (GNU add_quoted_string, subst.c:11862), which
                    // is exactly why the glob above left it literal. It must
                    // KEEP the ARRAY_FIELD_SPLIT_MARKER (an expansion
                    // product is never re-read as a [subscript]= assignment
                    // — GNU's W_ASSIGNMENT is parse-time only, array19.sub:
                    // `declare -a foo=("$b")` with b='[0]=bar' stores the
                    // text at [0]) but its glob characters must stay
                    // protected through the storage boundary: serialize the
                    // CTLESC pairs INSIDE the double quotes (quote_array_
                    // value would strip them) so the storage marker arm's
                    // glob gate sees a fully protected word — GNU
                    // glob_expand_word_list globs the CTLESC-laden word and
                    // pathexp.c:120-122 skips every protected character —
                    // and dequote_string (subst.c:4807) strips the pairs
                    // only for the final stored value.
                    if field.contains(crate::executor::markers::CTLESC) {
                        elements.push(format!(
                            "{ARRAY_FIELD_SPLIT_MARKER}\"{}\"",
                            field
                                .replace('\\', "\\\\")
                                .replace('"', "\\\"")
                                .replace('$', "\\$")
                                .replace('\u{60}', "\\`")
                        ));
                    } else {
                        elements.push(format!(
                            "{ARRAY_FIELD_SPLIT_MARKER}{}",
                            quote_compound_field_value(&field)
                        ));
                    }
                }
            }
        }
        Ok(format!("({})", elements.join(" ")))
    }

    /// GNU arrayfunc.c:753/865: a `[sub]=value` (or assoc kv-pair value)
    /// element word carries W_ASSIGNMENT, so the value side expands through
    /// expand_assignment_string_to_string (subst.c:3881) — full expansion
    /// plus quote removal, no field splitting. The raw element text still
    /// holds real quote syntax here (`[1]=""`, `[2]="$v"`); re-lexing it as
    /// an assignment RHS turns those quotes into the carrier encoding
    /// expand_assignment_value expects, so syntax quotes are consumed and
    /// expansion-produced `"`s stay data.
    fn expand_compound_assignment_rhs(&mut self, name: &str, raw_value: &str) -> String {
        // The /E309 whitespace tags are CTLESC-style protection for the
        // following character (embedded_mutations expansion_ws_marked):
        // re-lexing raw text would treat the space after the tag as a word
        // delimiter and drop the rest of the value (assoc12.sub: a
        // `[k]=$bar` RHS `3 4 5` shrank to `3`). Rewriting tag+char as
        // backslash+char keeps it one literal character in the RHS.
        let mut escaped = String::with_capacity(raw_value.len());
        let mut chars = raw_value.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == crate::executor::markers::IFS_GLUE
                || ch == crate::executor::COMPOUND_EXPANSION_WS_TAG
            {
                if let Some(next) = chars.next() {
                    escaped.push('\\');
                    escaped.push(next);
                }
            } else {
                escaped.push(ch);
            }
        }
        let raw_value = &escaped;
        let probe = format!("__v={raw_value}");
        let rhs = crate::lexer::tokenize(&probe)
            .into_iter()
            .next()
            .and_then(|token| token.value.split_once('=').map(|(_, rhs)| rhs.to_string()));
        match rhs {
            Some(rhs) => super::assignment_expansion::decode_compound_expansion_carriers(
                &self.expand_assignment_value(name, &rhs),
            ),
            None => super::assignment_expansion::decode_compound_expansion_carriers(
                &self.expand_assignment_value(name, raw_value),
            ),
        }
    }
}
