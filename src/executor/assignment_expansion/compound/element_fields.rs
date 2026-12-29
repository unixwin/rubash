#[allow(unused_imports)]
use super::super::scan_helpers::*;
use super::super::*;

impl Executor {
    /// A guard token `${var<op>LIST}` whose used side is a quoted whole-list
    /// `"${arr[@]}"` / `"$@"`, expanded to one storage value per list member
    /// (GNU parameter_brace_expand_rhs sets *qdollaratp at subst.c:8023-8027
    /// when the rhs expands to a list, so the members keep their word
    /// boundaries in the compound element). `None` leaves the token on the
    /// general element paths.
    pub(super) fn compound_guard_list_values(
        &self,
        token_raw: &str,
        bare: bool,
    ) -> Option<Vec<String>> {
        if bare || !token_raw.as_bytes().contains(&b'{') {
            // The eval-argument flatten keeps element text verbatim for its
            // reparse; only the storage-form path re-quotes members. Every
            // guard shape is a braced `${...}` parameter.
            return None;
        }
        let core = crate::executor::markers::trim_bare_sentinel_suffix(
            token_raw.trim_start_matches(ASSIGN_DATA_DQUOTE),
            crate::executor::markers::ASSIGN_DATA_DQUOTE,
        );
        let body = core.strip_prefix(STORAGE_WORD_PREFIX).unwrap_or(core);
        if !body.starts_with("${") || !body.ends_with('}') {
            return None;
        }
        if !crate::executor::parameter_ops::braced_parameter_spans_whole_word(body) {
            return None;
        }
        let inner = &body[2..body.len() - 1];
        let (var_name, alternate, use_when_set, require_non_empty) =
            if let Some((var_name, alternate)) =
                super::expand_braced_ops::split_once_outside_subscript_str(inner, ":+")
            {
                (var_name, alternate, true, true)
            } else if let Some((var_name, alternate)) =
                super::expand_braced_ops::split_once_outside_subscript(inner, '+')
            {
                (var_name, alternate, true, false)
            } else if let Some((var_name, alternate)) =
                super::expand_braced_ops::split_once_outside_subscript_str(inner, ":-")
            {
                (var_name, alternate, false, true)
            } else if let Some((var_name, alternate)) =
                super::expand_braced_ops::split_once_outside_subscript(inner, '-')
            {
                (var_name, alternate, false, false)
            } else {
                return None;
            };
        // Only the quoted whole-list rhs carries the multi-word contract.
        let quoted = alternate.starts_with('"') && alternate.ends_with('"') && alternate.len() >= 2;
        let list_body = if quoted {
            &alternate[1..alternate.len() - 1]
        } else {
            alternate
        };
        let members: Vec<String> = if list_body == "$@" || list_body == "${@}" {
            self.shell_state.positional_window_cloned()
        } else {
            let array_name = whole_word_braced_parameter_body(list_body)
                .and_then(|name| name.strip_suffix("[@]"))
                .filter(|name| is_shell_name(name))?;
            self.parameter_array_storage(array_name)
                .map(|storage| array_values(&storage))
                .unwrap_or_default()
        };
        let value = self.parameter_operator_value(var_name);
        let word_used = if use_when_set {
            value.is_some() && (!require_non_empty || !value.unwrap_or_default().is_empty())
        } else {
            value.is_none() || (require_non_empty && value.unwrap_or_default().is_empty())
        };
        if word_used {
            return Some(members.into_iter().map(|m| quote_array_value(&m)).collect());
        }
        match (var_name, use_when_set) {
            // `+`/`:+` with the parameter unset or null: the guard expands
            // to nothing, so the element contributes zero members.
            (_, true) => Some(Vec::new()),
            // `-`/`:-` with the parameter set (non-null for `:-`): the used
            // side is the parameter itself. A list operand keeps per-member
            // boundaries (subst.c:9990-9993 list semantics); everything else
            // stays on the general element path.
            ("@", false) => Some(
                self.shell_state
                    .positional_window()
                    .iter()
                    .map(|m| quote_array_value(m))
                    .collect(),
            ),
            (name, false)
                if name.ends_with("[@]") && name.strip_suffix("[@]").is_some_and(is_shell_name) =>
            {
                Some(
                    self.parameter_array_storage(name.strip_suffix("[@]").unwrap_or(name))
                        .map(|storage| {
                            array_values(&storage)
                                .into_iter()
                                .map(|m| quote_array_value(&m))
                                .collect()
                        })
                        .unwrap_or_default(),
                )
            }
            _ => None,
        }
    }

    /// The catch-all element fallback: GNU arrayfunc.c:557
    /// expand_compound_array_assignment expands EVERY element word through
    /// the real expander — an element this pass does not specially recognize
    /// (a guard like `${arr[@]+"${arr[@]}"}` after a quoted element, a
    /// command substitution, an ordinary `${var:-word}`) must still expand,
    /// not freeze its raw text into the stored array (rubash#147: the guard
    /// literal leaked as an element whenever another element had already set
    /// `changed`). The compound walker's preserve-quotes contract keeps
    /// literal tokens byte-identical, so routing through it only differs
    /// where expansion actually applies.
    ///
    /// GNU splits the result per word, not per joined string:
    /// parse_string_to_word_list (arrayfunc.c:585) runs FIRST and gives each
    /// word its W_QUOTED flag (parse.y:5781 read_token_word sets W_QUOTED for
    /// any quoted segment; parse.y:5387 sets `quoted = 1` for any backslash
    /// escape), then expand_words_no_vars (arrayfunc.c:609) ->
    /// subst.c:13219 expand_word_list_internal: "Words with the W_QUOTED or
    /// W_NOSPLIT bits set, or for which no expansion is done, do not undergo
    /// word splitting" — every other word is field-split on the CURRENT IFS
    /// (isifs() tests the live IFS, subst.c:11397+). The old implementation
    /// pushed the walker's joined text and let the storage boundary
    /// (split_indexed_tagged_token) split at every U+E309-marked whitespace
    /// char regardless of IFS, so `R=( $v )` with v=$'a b\na c' under
    /// IFS=$'\n' stored four elements instead of GNU's two, an empty IFS
    /// still split, a quoted `"$v"` element split, and non-whitespace IFS
    /// chars never split (probes 2026-09-27, WSL GNU Bash 5.3.0).
    /// rubash#2417: a compound element word with a quoted list span
    /// GLUED to other text (`pre"${arr[@]}"post`, `pre"${!foo_@}"post`,
    /// `pre"$@"post`): GNU expand_word_internal returns a word LIST for
    /// the element (subst.c word expansion -> string_list_pos_params /
    /// array value list), so the span contributes one element per
    /// member with the adjacent text glued to the first/last member —
    /// the fan-out the whole-word arms above apply when the span is the
    /// entire token. The plain-element path below expands the token to
    /// ONE string (the quoted span joins its members), collapsing the
    /// element. Returns the storage-serialized fields, or None when the
    /// token holds no glued quoted list span.
    fn glued_quoted_list_element_fields(
        &self,
        token_raw: &str,
        changed: &mut bool,
    ) -> Option<Vec<String>> {
        // Fast reject: every glued list span (`$@`, `${arr[@]}`, `${!p@}`)
        // requires `$` and `@` (or `*`), plus a quote delimiter.
        if !token_raw.as_bytes().contains(&b'$')
            || !token_raw.bytes().any(|b| matches!(b, b'@' | b'*'))
            || (!token_raw.as_bytes().contains(&b'"')
                && !token_raw.contains(crate::executor::markers::ASSIGN_DATA_DQUOTE))
        {
            return None;
        }
        let chars: Vec<char> = token_raw.chars().collect();
        let mut fields: Vec<String> = Vec::new();
        let mut cur = String::new();
        let mut segment_start = 0usize;
        let mut found = false;
        while let Some(span) = find_glued_list_span(&chars, segment_start) {
            let prefix: String = chars[segment_start..span.prefix_end].iter().collect();
            cur.push_str(&self.expand_glued_compound_text(&prefix));
            let members = self.glued_list_span_members(&span.kind)?;
            found = true;
            match members.len() {
                0 => {}
                1 => cur.push_str(&members[0]),
                _ => {
                    cur.push_str(&members[0]);
                    fields.push(std::mem::take(&mut cur));
                    let last = members.len() - 1;
                    fields.extend(members[1..last].iter().cloned());
                    cur = members[last].clone();
                }
            }
            segment_start = span.resume;
        }
        if !found {
            return None;
        }
        let suffix: String = chars[segment_start..].iter().collect();
        cur.push_str(&self.expand_glued_compound_text(&suffix));
        fields.push(cur);
        *changed = true;
        Some(
            fields
                .into_iter()
                .map(|field| quote_array_value(&field))
                .collect(),
        )
    }

    /// Members of one glued quoted list span, from the same sources the
    /// whole-word fan-out arms use (array storage / dynamic stack view,
    /// array keys, the ${!prefix@} name list, positional parameters).
    fn glued_list_span_members(&self, kind: &GluedListKind) -> Option<Vec<String>> {
        match kind {
            GluedListKind::Positional => Some(self.shell_state.positional_window_cloned()),
            GluedListKind::ArrayAt(name) => {
                if !is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, name) {
                    if let Some(members) = self.dynamic_stack_array_values(name) {
                        return Some(members);
                    }
                }
                match self.parameter_array_storage(name) {
                    Some(storage) => Some(array_values(&storage)),
                    // An unset array contributes zero members; the glued
                    // text still forms one element.
                    None => Some(Vec::new()),
                }
            }
            GluedListKind::IndirectKeys(name) => {
                let values = self.indirect_compound_assignment_values(name, true)?;
                Some(
                    values
                        .iter()
                        .map(|value| unquote_storage_value(value))
                        .collect(),
                )
            }
            GluedListKind::IndirectNames(prefix) => {
                // GNU subst.c:9978-10007: all_variables_matching_prefix
                // in sort_variables (strcmp) order.
                let mut names: Vec<&str> = self
                    .shell_state
                    .env_vars
                    .keys()
                    .map(String::as_str)
                    .filter(|name| is_shell_name(name) && name.starts_with(prefix.as_str()))
                    .collect();
                names.sort_unstable();
                Some(names.iter().map(|name| name.to_string()).collect())
            }
        }
    }

    /// Expand one text segment between glued list spans with the same
    /// pipeline the plain-element path applies to a whole token
    /// (compound walker + element text + carrier decode), then drop the
    /// quote delimiters the walker preserved: inside a glued field the
    /// segment's quoting is syntax, its content is data. Bare E302
    /// carriers are the hoisted spelling of those delimiters (value
    /// data quotes travel as DATA_DQUOTE and were already restored to
    /// `"` by compound_element_expansion_text); raw `"` pairs toggle
    /// out the same way.
    fn expand_glued_compound_text(&self, segment: &str) -> String {
        if segment.is_empty() {
            return String::new();
        }
        // Provenance gate for the delimiter drop below: only quote
        // spellings the raw segment itself carried as syntax are
        // dropped from the expanded text; a quote spelling the segment
        // never had can only be expansion-result data.
        let had_hoisted_dquote = segment.contains(crate::executor::markers::ASSIGN_DATA_DQUOTE);
        let had_raw_dquote = segment.contains('"');
        let expanded = self.expand_embedded_parameters_compound(segment);
        let text = compound_element_expansion_text(&expanded);
        let text = decode_compound_expansion_carriers(
            &text.replace(crate::executor::markers::IFS_GLUE, ""),
        );
        let mut output = String::new();
        for ch in text.chars() {
            match ch {
                crate::executor::markers::ASSIGN_DATA_DQUOTE if had_hoisted_dquote => {}
                '"' if had_raw_dquote => {}
                _ => output.push(ch),
            }
        }
        output
    }

    pub(in super::super) fn compound_plain_element_value_fields(
        &self,
        token_raw: &str,
        bare: bool,
        changed: &mut bool,
        assoc: bool,
    ) -> Vec<String> {
        if bare {
            // Bare (eval-argument) flatten keeps the raw token verbatim.
            return vec![token_raw.to_string()];
        }
        // Whitelist fast path: printable ASCII without any expansion, quote,
        // escape, tilde, or transport-carrier byte cannot expand or raise a
        // diagnostic, so skip the glued-list scan and compound walker.
        if token_raw.bytes().all(|b| {
            (0x20..0x7f).contains(&b) && !matches!(b, b'$' | b'`' | b'\\' | b'"' | b'\'' | b'~')
        }) {
            return vec![token_raw.to_string()];
        }
        if let Some(fields) = self.glued_quoted_list_element_fields(token_raw, changed) {
            return fields;
        }
        // rubash#3500: install the element word (or the bare value for an
        // assoc element) as the pending diagnostic raw word, so a bad
        // substitution inside this element names the element/segment, not
        // the `${...}` fragment (GNU subst.c:10278).
        let expanded = match compound_element_diag_word(token_raw, assoc) {
            CompoundElementDiag::Element(word) | CompoundElementDiag::Value(word) => {
                crate::executor::expand_word::with_pending_diagnostic_raw(&word, false, || {
                    self.expand_embedded_parameters_compound(token_raw)
                })
            }
        };
        if expanded == token_raw {
            // No expansion ran: a literal element word never undergoes word
            // splitting (subst.c:13219 — "for which no expansion is done").
            return vec![token_raw.to_string()];
        }
        *changed = true;
        let text = compound_element_expansion_text(&expanded);
        if compound_element_word_is_quoted(token_raw) {
            // W_QUOTED (any quote or backslash escape in the word,
            // parse.y:5781/5387): one element, never split (probe
            // 2026-09-27: `R=( a"$v"b )` with v='x:y', IFS=: stores
            // [ax:yb], GNU 5.3.0). A raw-quoted element's delimiters were
            // preserved by the walker — drop the one outer pair. The
            // IFS_GLUE sentinel is field-splitting state (posixexp2 37): a
            // quoted element never splits, so it strips here like GNU's
            // dequote drops CTLESC (subst.c:4807).
            // A word whose quoting still rides as the assignment hoist's
            // carriers (E307 single-quote spans, E302 double-quote spans,
            // E308 hoisted `\\`) had its quote removal happen inside
            // expand_word_internal already (parse.y:5419-5436
            // parse_matched_pair drops the `'` delimiters; subst.c:11881+
            // case '\''), and GNU set_word_flags (subst.c:12177) marks
            // only WHOLLY quoted words W_QUOTED — this MIXED word still
            // field-splits on IFS characters outside the spans
            // (word_list_split -> list_string), while span content and
            // quoted-expansion output (unmarked by the walker's E302
            // state) stay glued like CTLESC-protected bytes. Splitting it
            // as one never-split element stored the expansion adjacent to
            // LIVE quote delimiters (rubash#295: `Y=($W'Q')` with
            // W='a b\tc' kept one element instead of [a][b\tcQ]).
            if token_has_hoisted_quote_carriers(token_raw) {
                // A word wrapped in ONE hoisted double-quote span and
                // nothing else is WHOLLY quoted: GNU parse_string_to_word_list
                // (arrayfunc.c:581) sets W_QUOTED on the whole word and
                // expand_words_no_vars (arrayfunc.c:610 -> subst.c:13219
                // expand_word_list_internal) never field-splits it, however
                // much IFS whitespace its expansion produced. The mixed-word
                // splitter below cannot see this case: compound_element_
                // expansion_text already removed the whole-token E302 wrap
                // (its documented whole-wrap rule), so the text it hands
                // over carries no span delimiters at all and the splitter
                // would cut the bare expansion text on every IFS character
                // (rubash#1504: `a=("a $v")` with v='b c' stored a/b/c
                // instead of one `a b c` element). Detect the whole wrap on
                // token_raw — exactly one bare E302 at each end and no bare
                // E302 inside (an interior bare E302 means adjacent spans
                // or span-plus-tail, which stay on the splitter path) — and
                // store the visible text as the single element it is.
                let dq = crate::executor::markers::ASSIGN_DATA_DQUOTE;
                let wholly_dquoted = token_raw.starts_with(dq)
                    && crate::executor::markers::ends_with_bare_sentinel(token_raw, dq)
                    && token_raw.chars().count() >= 2
                    && !crate::executor::markers::contains_bare_sentinel(
                        &token_raw[dq.len_utf8()..token_raw.len() - dq.len_utf8()],
                        dq,
                    );
                if wholly_dquoted {
                    let text =
                        decode_compound_expansion_carriers(&dequote_compound_dquote_interior(
                            &text.replace(crate::executor::markers::IFS_GLUE, ""),
                        ));
                    return vec![quote_array_value(&text)];
                }
                // The splitter re-serializes each field as STORAGE SYNTAX —
                // span content re-wrapped in `'...'` (literal data, the
                // CTLESC-protected bytes of add_quoted_string), expansion
                // and literal text left bare so pathname expansion still
                // globs it (GNU probes 2026-09-29: `Y=($X'Q2')` with
                // X='a*b' stores the match aZZbQ2; `("$D"/*.txt)` stores
                // the directory's files — issue #148).
                return split_requoted_hoisted_compound_word(
                    &text,
                    self.shell_state.env_vars.get("IFS").map(String::as_str),
                );
            }
            let text = if token_raw.starts_with('"')
                && token_raw.ends_with('"')
                && text.starts_with('"')
                && text.ends_with('"')
                && text.len() > 1
            {
                dequote_compound_dquote_interior(&text[1..text.len() - 1])
            } else if text.contains('"') || text.contains('\'') {
                // A PARTIALLY quoted word (brace products like `"$A"/x.bash`
                // from brace_expand_compound_body_words): keep the walker's
                // balanced quote syntax as the storage token. Storage's own
                // passes honor it — glob.rs compound_element_glob_pattern
                // re-encodes quoted characters as CTLESC-protected data
                // while an unquoted `*` suffix pathname-expands (GNU
                // arrayfunc.c:574+610: `arr=("dir"/*.txt)` stores the
                // matches) and unquote_storage_value removes the quote
                // delimiters from the final element. Dequoting and
                // rewrapping here instead quote-protected the unquoted glob
                // suffix, so rubash#251's `_omb_util_glob_expand` products
                // stored a literal `*`. The walker's preserve mode keeps
                // quote delimiters paired (embedded_parameters.rs `"`
                // arm), so the token stays one storage word.
                return vec![text.replace(crate::executor::markers::IFS_GLUE, "")];
            } else {
                text
            };
            let text = decode_compound_expansion_carriers(
                &text.replace(crate::executor::markers::IFS_GLUE, ""),
            );
            return vec![quote_array_value(&text)];
        }
        // Fully unquoted word WITH an expansion: GNU field-splits the whole
        // expansion string on the current IFS — literal IFS chars of the
        // word participate too (probe 2026-09-27: `R=( x$v )` with
        // v=$'a b\na c' under IFS=$'\n' stores [xa b][a c]). The fields ride
        // as ONE glued storage word (compound_field_split_transport,
        // U+E309-tagged separators) so an associative consumer keeps the
        // word unsplit (arrayfunc.c:630 assign_assoc_from_kvlist — assoc
        // keys/values never field-split) while indexed storage re-splits
        // per field and pathname-expands each one (arrays.rs
        // append_array_value marker arm — GNU expand_word_list_internal
        // globs each field after splitting).
        // An expansion that produces nothing contributes NO field
        // (subst.c:13219): `set --; A=($1)` stores 0 elements — the
        // non-whitespace-IFS split of "" would otherwise yield one empty
        // field (rubash#298).
        if text.is_empty() {
            return Vec::new();
        }
        compound_field_split_transport(
            &text,
            field_split_values_with_ifs(
                &crate::executor::markers::ansi_c_ifs_guard_to_ifs_glue(&text),
                self.shell_state.env_vars.get("IFS").map(String::as_str),
            )
            .into_iter()
            // The walker protected expansion-result data (backslash/$/
            // backtick) with the E30D/E30A/E30B carriers (GNU
            // subst.c:11862 add_quoted_string); decode to visible data
            // before the transport serializes the final field. A decoded
            // field may no longer be a verbatim substring of `text` — the
            // transport then falls back to synthetic separators.
            .map(|field| decode_compound_expansion_carriers(&field))
            .collect::<Vec<_>>(),
            &self.ifs_first_char_separator(),
        )
    }

    pub(super) fn compound_plain_element_value(
        &self,
        token_raw: &str,
        bare: bool,
        changed: &mut bool,
        assoc: bool,
    ) -> String {
        if bare {
            return token_raw.to_string();
        }
        // rubash#3500: same element-word install as
        // compound_plain_element_value_fields (see there).
        let expanded = match compound_element_diag_word(token_raw, assoc) {
            CompoundElementDiag::Element(word) | CompoundElementDiag::Value(word) => {
                crate::executor::expand_word::with_pending_diagnostic_raw(&word, false, || {
                    self.expand_embedded_parameters_compound(token_raw)
                })
            }
        };
        if expanded != token_raw {
            *changed = true;
        }
        expanded
    }
}

#[path = "element_fields_indirect.rs"]
mod element_fields_indirect;
