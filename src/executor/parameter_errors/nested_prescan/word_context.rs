use super::*;

impl Executor {
    pub(in crate::executor::parameter_errors) fn parameter_expansion_error_in_word_context(
        &self,
        word: &str,
        quote_aware: bool,
    ) -> Option<(String, String, i32)> {
        self.parameter_expansion_error_in_word_context_with_raw(word, quote_aware, None)
    }

    pub(in crate::executor::parameter_errors) fn parameter_expansion_error_in_word_context_with_raw(
        &self,
        word: &str,
        quote_aware: bool,
        raw_ctx: Option<ScanRawContext<'_>>,
    ) -> Option<(String, String, i32)> {
        self.parameter_expansion_error_in_word_context_with_raw_and_defer(
            word,
            quote_aware,
            raw_ctx,
            false,
            true,
            true,
        )
        .0
    }

    /// Graft synthesis (rubash#4068 onto #4039): the raw-context scan
    /// core plus the defer verdict. When `defer_bad_subst` is set, a
    /// pure bad-substitution verdict is reported as `(None, true)` so
    /// the simple-command pre-scan yields and the real left-to-right
    /// expansion produces the diagnostic itself — after executing the
    /// comsubs that precede the bad fragment. Every other verdict
    /// class keeps the scan's immediate return.
    ///
    /// Graft synthesis (rubash#4001 onto #4068): `check_nounset` is
    /// the redirect-word gate — `reject_invalid_redirects` already
    /// ran the masked `nounset` check, so the redirect-word entry
    /// passes `false` and the unmasked nounset arm below is skipped
    /// while `:?`, bad substitution, and bad array subscript verdicts
    /// keep the scan's immediate return.
    ///
    /// rubash#4323: `record_arith_writes` gates the arithmetic-unit
    /// verdict in the fragment walk below. That verdict fully
    /// evaluates each `$((...))` body against a cloned evolved table
    /// (clone + evaluate + whole-table diff) purely to record the
    /// body's binds in the simulated table, where the only readers
    /// are later judgments of the SAME scan call: `${...}` fragment
    /// verdicts and — under `set -u` — the nounset arm's `$name`
    /// adjudication of later words. The simple-command pre-scan
    /// passes `false` when neither reader can occur for the command
    /// (nounset off and no `${` in any word or assignment value), so
    /// the common `$((...))`-only command skips the duplicate
    /// evaluation entirely; every other entry passes `true` and keeps
    /// the historical behavior byte for byte.
    pub(in crate::executor::parameter_errors) fn parameter_expansion_error_in_word_context_with_raw_and_defer(
        &self,
        word: &str,
        quote_aware: bool,
        raw_ctx: Option<ScanRawContext<'_>>,
        defer_bad_subst: bool,
        check_nounset: bool,
        record_arith_writes: bool,
    ) -> (Option<(String, String, i32)>, bool) {
        // perf6 admission: same necessary condition as
        // parameter_assignment_error_in_word — every arm (nounset `$ref`,
        // `${` spans, `${|`) needs an ASCII `$`; a `$`-free word cannot
        // produce a diagnostic. Heredoc bodies route here too (quotes are
        // literal data there, but the `$` requirement is unchanged).
        if !word.as_bytes().contains(&b'$') {
            return (None, false);
        }
        let word = word
            .strip_prefix(crate::executor::markers::QUOTED_WORD_PREFIX)
            .or_else(|| word.strip_prefix(STORAGE_WORD_PREFIX))
            .unwrap_or(word);
        // Preserve Rubash's nested current-shell extension; its `${| ... }`
        // marker disambiguates the legacy enclosing form from this Bash error.
        if word.contains("${|") {
            return (None, false);
        }
        // rubash#1597: a triggered `=`/`:=` on the all-elements
        // spelling errors in EVERY word position GNU expands (for-list
        // words, the case subject, [[ ]] operands reach this scan, not
        // the simple-command pre-scan). EX_BADUSAGE, like the readonly
        // assignment class.
        if let Some(name) = self.bad_array_subscript_assignment_in_word(word) {
            return (Some((name, "bad array subscript".to_string(), 2)), false);
        }
        if check_nounset && self.shell_state.env_vars.shell_option_enabled("nounset") {
            // niubash#993 §1: the nounset walk records each `:=`/`=`
            // bind it passes so a later `$name`/`${name}` fragment
            // adjudicates the evolved state. Its records are private
            // to this pass — the `${...}` walk below re-records every
            // fragment in order — so restore the incoming table before
            // that walk starts.
            let sim_snapshot = crate::executor::expand_braced_indices::scan_sim_snapshot();
            let unbound_hit = self.nounset_unbound_parameter(word);
            crate::executor::expand_braced_indices::scan_sim_restore(sim_snapshot);
            if let Some(name) = unbound_hit {
                // expr.c expr_streval raises FORCE_EOF for unbound vars
                // under set -u — fatal like `${x?}` (see command_execute).
                let (name, message) = self.nounset_unbound_diagnostic(name);
                return (
                    Some((name, message, Self::FATAL_PARAMETER_EXPANSION_STATUS)),
                    false,
                );
            }
        }
        let format_bad_sub = |ordinal: usize| -> String {
            if let Some(ctx) = raw_ctx {
                if let Some(dollar_offset) =
                    crate::executor::expand_word::nth_quoted_parameter_expansion_start(
                        ctx.scan_raw,
                        ordinal,
                        ctx.outer_double_quoted,
                    )
                {
                    // Captain graft synthesis (rubash#4029 × rubash#3543):
                    // the raw channel names WHICH word is cited (rebuilt
                    // with its quote delimiters and backslashes); the
                    // display decides how its comsub spans print — a
                    // parser word's spans canonicalize, runtime text
                    // (`!quote_aware`) stays raw.
                    let rendered =
                        crate::executor::expand_word::bad_substitution_diagnostic_word_from_raw(
                            ctx.display_raw,
                            dollar_offset,
                            ctx.outer_double_quoted,
                        );
                    return crate::executor::expand_word::bad_substitution_display(
                        &rendered,
                        !quote_aware,
                    );
                }
            }
            crate::executor::expand_word::bad_substitution_display(word, !quote_aware)
        };
        let mut rest = word;
        let mut frag_ordinal = 0usize;
        let mut scan_in_double = raw_ctx.is_some_and(|ctx| ctx.outer_double_quoted);
        loop {
            // P_ARITH units are opaque to this scan (rubash#533): GNU reads
            // a `$((...))`/`$[...]` body through parse_matched_pair (P_ARITH)
            // where a `$`-`{` is literal text, so a `${` inside belongs to
            // the arithmetic string, never to a parameter expansion of this
            // word. An unterminated unit consumes the rest of the word; the
            // arithmetic expansion family owns that diagnostic.
            if let Some(len) = Self::arithmetic_unit_prefix_span(rest) {
                // rubash#3563 rows 2-3: the nounset section above records
                // a `$((...))` body's assignments, then restores them away
                // so this walk re-records every fragment in order (the
                // `:?` ordering rule — a `:?` earlier in the list must
                // not see a later fragment's bind). The walk re-records
                // `:=` binds as it reaches them; it must re-record
                // arithmetic binds the same way, or a later word's `$k` /
                // `${h[k]}` is judged against a table that never saw the
                // bind (GNU binds as it expands, subst.c:11229). The
                // trap itself was already judged by the nounset section,
                // so only the write set is re-recorded here — against
                // the evolved state (scan_evolved_env_vars), so a unit
                // that READS an earlier unit's bind (`$(( j+=1 ))`
                // after `$(( j=2 ))`) still yields its write set
                // instead of a phantom trap skipping the re-record.
                if record_arith_writes && rest.starts_with("$((") {
                    let chars: Vec<char> = rest.chars().collect();
                    if let Some((body, _end)) =
                        arith_expansion_body_at(&chars, 1).filter(|(body, _)| {
                            !crate::executor::arithmetic::arith_expansion_char_present(body)
                        })
                    {
                        let overlaid = self.scan_evolved_env_vars();
                        let (trap, writes) =
                            crate::executor::arithmetic::arith_body_nounset_verdict(
                                &body, &overlaid,
                            );
                        if trap.is_none() {
                            for (name, value) in &writes {
                                self.scan_sim_record_arith_write(name, value, &overlaid);
                            }
                        }
                    }
                }
                scan_in_double = advance_scan_double_quote_state(&rest[..len], scan_in_double);
                rest = &rest[len..];
                continue;
            }
            let start = if quote_aware {
                next_quoted_parameter_expansion_start_in_context(rest, scan_in_double)
            } else {
                rest.find("${")
            };
            let Some(start) = start else {
                break;
            };
            let current_ordinal = frag_ordinal;
            frag_ordinal += 1;
            let after_start = &rest[start + 2..];
            // GNU subst.c:10775-10798 param_expand `case LBRACE`:
            // `${` + FUNSUB_CHAR (parser.h:85 — blank/newline/`|`)
            // routes to function_substitute (subst.c:6917) BEFORE
            // parameter_brace_expand ever runs, so the
            // valid_brace_expansion_word gate (subst.c:10053/7583)
            // and every operator arm below see command text, never a
            // parameter name — `${ cmd; }` bodies must not be judged
            // by braced_name_is_bad_substitution (rubash#3502
            // follow-up: the scan read ` case x in x) esac; ` as an
            // illegal name). Mirror the real path's admission —
            // expand_word.rs / embedded_parameters.rs run the same
            // three steps: funsub_introducer, extract_funsub_body,
            // funsub_body_is_terminated. An introducer-led span that
            // fails them is not a funsub and falls through to the
            // parameter checks unchanged.
            let mut funsub_chars = after_start.chars().peekable();
            if funsub_chars
                .peek()
                .copied()
                .and_then(crate::executor::command_substitution::funsub_introducer)
                .is_some()
            {
                if let Some((body, _)) =
                    crate::executor::command_substitution::extract_funsub_body(&mut funsub_chars)
                {
                    if crate::executor::command_substitution::funsub_body_is_terminated(&body) {
                        // The funsub extent is introducer + body + `}`;
                        // the `}` sits body.chars().count() + 1 chars
                        // into after_start (introducer at 0, body
                        // 1..=N, `}` at N+1) — the offset arithmetic
                        // current_shell_command_substitution_span
                        // (parameter_core.rs) already uses.
                        if let Some((close, _)) =
                            after_start.char_indices().nth(body.chars().count() + 1)
                        {
                            scan_in_double =
                                advance_scan_double_quote_state(&rest[..start], scan_in_double);
                            rest = &after_start[close + 1..];
                            continue;
                        }
                    }
                }
            }
            let Some(end) = matching_parameter_brace(after_start) else {
                return (
                    Some((
                        "${".to_string() + after_start + "}",
                        "unexpected EOF while looking for matching `}'".to_string(),
                        2,
                    )),
                    false,
                );
            };
            let inner = &after_start[..end];
            // GNU subst.c:10053 parameter_brace_expand -> valid_brace_expansion_word
            // (subst.c:7583): the reference must be all digits, a special
            // parameter, a valid identifier, or ONE well-formed non-empty
            // array subscript (valid_array_reference, arrayfunc.c:885). An
            // empty subscript (`${x[]}`) or a second subscript
            // (`${a[0][1]}`) is a bad substitution reported with the whole
            // WORD being expanded (subst.c:10278 report_error names the
            // expand_word_internal string — `a2:[${arr[0][0]}]`, not the
            // `${...}` span; the two coincide only when the word IS the
            // fragment, rubash#1483) — the read path used to expand
            // both silently empty (rubash#536). The check runs first
            // because GNU validates the reference before the operator
            // dispatch, and it covers the indirect/length prefixes (`${!x[]}`,
            // `${#x[]}`) whose reference obeys the same rule.
            if Self::malformed_braced_reference(inner) {
                if defer_bad_subst {
                    return (None, true);
                }
                return (
                    Some((
                        format_bad_sub(current_ordinal),
                        "bad substitution".to_string(),
                        1,
                    )),
                    false,
                );
            }
            // GNU rejects a parameter expansion nested inside another
            // parameter expansion inside an array subscript. Reject it
            // before the mutable whole-word expander can recurse indefinitely;
            // a single nested subscript such as `${A[${i}]}` remains valid.
            if inner.contains("[${${") {
                if defer_bad_subst {
                    return (None, true);
                }
                return (
                    Some((
                        format_bad_sub(current_ordinal),
                        "bad substitution".to_string(),
                        1,
                    )),
                    false,
                );
            }
            // GNU subst.c:10053 valid_brace_expansion_word: after ${, the
            // parameter name must be a valid name/special-var/subscripted
            // form. `${$(...` parses as special var $ followed by a (`
            // token, which is not a valid operator tail — bad substitution
            // (new-exp.tests `${c//${$(($#-1))}/x/}`).
            if inner.starts_with("$(") || inner.contains("${$(") {
                if defer_bad_subst {
                    return (None, true);
                }
                return (
                    Some((
                        format_bad_sub(current_ordinal),
                        "bad substitution".to_string(),
                        1,
                    )),
                    false,
                );
            }
            let raw_inner_info: Option<(&str, bool)> = raw_ctx.and_then(|ctx| {
                let (dollar_offset, in_double) =
                    crate::executor::expand_word::nth_quoted_parameter_expansion_start_and_quote_state(
                        ctx.scan_raw,
                        current_ordinal,
                        ctx.outer_double_quoted,
                    )?;
                let body = crate::executor::expand_word::raw_dollar_brace_body_slice(
                    ctx.display_raw,
                    dollar_offset,
                    in_double,
                )?;
                Some((body, in_double))
            });
            // rubash#2596: the subscript is expanded while the
            // parameter is fetched, before any operator, transform,
            // length or indirect adjudication (subst.c:9777
            // parameter_brace_expand; expand_subscript_string,
            // subst.c:11063) — a nested error inside it pre-empts
            // every arm below.
            if let Some(nested) =
                self.nested_subscript_word_error(inner, raw_inner_info, quote_aware)
            {
                return (Some(nested), false);
            }
            // GNU subst.c:8944-8951 parameter_brace_transform +
            // valid_parameter_transform (subst.c:8898): a `@xform` suffix on
            // a parameter name must be exactly one valid transform
            // character; `${x@C}`/`${x@}` are fatal bad substitutions.
            if let Some(base) = invalid_at_transform_base(inner) {
                // parameter_brace_transform (subst.c:8927) returns NULL for
                // an unset variable BEFORE validating the transform
                // character, so `${unset@C}`/`${unset@}` expand empty
                // without error; only a set variable reaches the fatal
                // valid_parameter_transform check at subst.c:8944.
                // rubash#2762: the set test is simulation-aware, so a
                // `:=` fragment earlier in the same walk already counts.
                let is_set = self.shell_state.env_vars.contains_key(base)
                    || match self.scan_error_value(base) {
                        ScanValue::Unset => false,
                        ScanValue::Set(_) | ScanValue::SetUnknown => true,
                        // Pure (pipeline-admission) mode never evaluates:
                        // an undecidable base counts as unset here, so the
                        // span is skipped and the stage scan adjudicates
                        // it for real.
                        ScanValue::Undecidable
                            if crate::executor::expand_braced_indices::scan_pure_mode() =>
                        {
                            false
                        }
                        ScanValue::Undecidable => self.parameter_error_value(base).is_some(),
                    };
                if is_set {
                    if defer_bad_subst {
                        return (None, true);
                    }
                    return (
                        Some((
                            format_bad_sub(current_ordinal),
                            "bad substitution".to_string(),
                            Self::FATAL_PARAMETER_EXPANSION_STATUS,
                        )),
                        false,
                    );
                }
            }
            // `${#X}` is the length form. X must be a valid parameter name
            // (special, shell name, numeric positional, or `arr[@]` index form).
            // Other suffixes such as `${#:}`, `${#/}`, `${#1xyz}` are bad
            // substitution in GNU Bash.
            if let Some(length_name) = inner.strip_prefix('#') {
                if !Self::is_valid_length_parameter_name(length_name) {
                    if defer_bad_subst {
                        return (None, true);
                    }
                    return (
                        Some((
                            format_bad_sub(current_ordinal),
                            "bad substitution".to_string(),
                            1,
                        )),
                        false,
                    );
                }
            }
            // Indirect expansions accept a simple parameter reference, an
            // array subscript form, or the prefix@ variable-name listing
            // form; anything else (e.g. a stray trailing '!' in ${!bad!})
            // is a bad substitution in GNU.
            if let Some(indirect) = self.indirect_parameter_body(inner) {
                let indirect_is_shell_name = !indirect.is_empty() && is_shell_name(indirect);
                if !indirect_is_shell_name && !Self::is_valid_indirect_expression(indirect) {
                    if defer_bad_subst {
                        return (None, true);
                    }
                    return (
                        Some((
                            format_bad_sub(current_ordinal),
                            "bad substitution".to_string(),
                            1,
                        )),
                        false,
                    );
                }
                // Value-dependent GNU diagnostics for the plain indirect
                // form ${!name} (subst.c parameter_brace_expand_indir): an
                // unset name reports "invalid indirect expansion" and aborts
                // the command; a set name whose value is not a valid
                // indirect target reports "invalid variable name". A set
                // name whose value is a valid identifier expands normally -
                // even when the target itself is unset (GNU probe:
                // x=validname with validname unset expands empty).
                //
                // "Unset" here means NO variable ENTRY: the nameref walk
                // find_variable_last_nameref (variables.c:2051) reports no
                // entry for an absent name and for a nameref chain that
                // stops on an empty cell (or cycles / exceeds depth) — both
                // keep the fatal (subst.c:7913 fires it exactly when the
                // walk found nothing and the body is a plain identifier).
                // A declared-unset non-nameref entry (bare `declare x` /
                // `local x`, the att_invisible port) IS found, so
                // parameter_brace_find_indir yields an unset value and the
                // whole expansion is empty — WSL 5.3.0:
                // `declare x; echo "[${!x}]"` prints `[]` and the script
                // continues (rubash#529).
                if indirect_is_shell_name {
                    let attrs = self.shell_state.env_vars.attr_of(indirect);
                    if !attrs.nameref {
                        match self.shell_state.env_vars.get(indirect) {
                            Some(raw) => {
                                if !attrs.array && !attrs.assoc && !is_array_storage(raw) {
                                    if !Self::is_valid_indirect_target(raw) {
                                        return (
                                            Some((
                                                raw.clone(),
                                                "invalid variable name".to_string(),
                                                1,
                                            )),
                                            false,
                                        );
                                    }
                                } else if let Some(t) = self.indirect_source_scalar_value(indirect)
                                {
                                    if !Self::is_valid_indirect_target(&t) {
                                        return (
                                            Some((t, "invalid variable name".to_string(), 1)),
                                            false,
                                        );
                                    }
                                }
                            }
                            None => {
                                let source_found = is_marked_var(
                                    &self.shell_state.env_vars,
                                    DECLARED_UNSET_VARS,
                                    indirect,
                                ) || self.pipestatus_cell_exists(indirect);
                                if !source_found {
                                    return (
                                        Some((
                                            indirect.to_string(),
                                            "invalid indirect expansion".to_string(),
                                            1,
                                        )),
                                        false,
                                    );
                                }
                            }
                        }
                    } else {
                        let source_found = match self.nameref_resolution(indirect) {
                            NamerefResolution::Target(_) => true,
                            NamerefResolution::NotNameref => {
                                self.shell_state.env_vars.contains_key(indirect)
                                    || is_marked_var(
                                        &self.shell_state.env_vars,
                                        DECLARED_UNSET_VARS,
                                        indirect,
                                    )
                                    || self.pipestatus_cell_exists(indirect)
                            }
                            NamerefResolution::Unresolved
                            | NamerefResolution::Circular
                            | NamerefResolution::MaxDepth => false,
                        };
                        match self.shell_state.env_vars.get(indirect) {
                            None if !source_found => {
                                return (
                                    Some((
                                        indirect.to_string(),
                                        "invalid indirect expansion".to_string(),
                                        1,
                                    )),
                                    false,
                                );
                            }
                            None => {
                                // Declared-unset entry: the expansion is empty,
                                // never a diagnostic (rubash#529).
                            }
                            Some(_) => {
                                // GNU validates t — the scalar-form value from
                                // parameter_brace_find_indir (array element 0
                                // / assoc key "0") — not the raw storage text
                                // (rubash#1147: `${!a}` with a=(p q) validated
                                // the marker-joined storage and leaked it).
                                if let Some(t) = self.indirect_source_scalar_value(indirect) {
                                    if !Self::is_valid_indirect_target(&t) {
                                        return (
                                            Some((t, "invalid variable name".to_string(), 1)),
                                            false,
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
                // GNU subst.c:7907-7910 parameter_brace_expand_indir: a
                // positional source skips the valid_identifier existence
                // check entirely — find_indir resolves it and an invalid
                // t (`${!0}` through $0's script name) reports
                // `<t>: invalid variable name`. An unset positional
                // yields no t and proceeds silently (`${!9}`).
                else if !indirect.is_empty() && indirect.bytes().all(|b| b.is_ascii_digit()) {
                    // GNU parameter_brace_find_indir resolves a positional
                    // source through the parameter itself:
                    // parameter_error_value reads it via get_dollar_var_value
                    // (subst.c:3707), so `${!0}`/`${!00}` read $0 and an
                    // invalid t (the script path) reports `<t>: invalid
                    // variable name` (rubash#3784).
                    if let Some(t) = self.parameter_error_value(indirect) {
                        if !Self::is_valid_indirect_target(&t) {
                            return (Some((t, "invalid variable name".to_string(), 1)), false);
                        }
                    }
                }
                // GNU subst.c:9978-10007 parameter_brace_expand:
                // `${!NAME*}` / `${!NAME@}` with a valid-name prefix is the
                // variable-name-prefix list form — handled before the indir
                // validation, so a trailing `@` or `*` is the list marker,
                // not an operator tail.
                else if indirect
                    .strip_suffix(['@', '*'])
                    .is_none_or(|prefix| prefix.is_empty() || !is_shell_name(prefix))
                {
                    // `${!name-op...}` indirect-with-operator form: GNU
                    // parameter_brace_expand_indir (subst.c:7911-7918) checks
                    // the indirect NAME before the operator tail is applied —
                    // a valid identifier that does not name a variable is an
                    // "invalid indirect expansion" error, aborting the command
                    // without evaluating the operator's rhs (nameref3.sub:29
                    // `recho "${!foo-unset}"` prints nothing).
                    //
                    // The source may also be a positional or special
                    // parameter (subst.c:7907-7910): a leading `#`/`?`/`@`
                    // `*` is a one-character head before the operator tail
                    // (`${!@:-d}`), while digits keep the alnum run
                    // (`${!1:-d}`).
                    let head_end = if matches!(indirect.chars().next(), Some('#' | '?' | '@' | '*'))
                    {
                        1
                    } else {
                        indirect
                            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                            .unwrap_or(indirect.len())
                    };
                    let (head, tail) = indirect.split_at(head_end);
                    if head_end > 0
                        && is_shell_name(head)
                        && !tail.starts_with('[')
                        && matches!(
                            tail.chars().next(),
                            Some(':' | '-' | '+' | '=' | '?' | '#' | '%' | '/' | '^' | ',' | '@')
                        )
                        && self.shell_state.env_vars.get(head).is_none()
                        && self.shell_state.variables.get(head).is_none()
                        && !self.pipestatus_cell_exists(head)
                    {
                        return (
                            Some((
                                head.to_string(),
                                "invalid indirect expansion".to_string(),
                                1,
                            )),
                            false,
                        );
                    }
                    // GNU subst.c:7924-7934 parameter_brace_expand_indir:
                    // for `${!name[sub]}` an unresolvable BASE variable is
                    // an error — array_variable_part reduces to
                    // find_variable(base), which follows namerefs, so a
                    // nameref whose target is unset reports
                    // `name[sub]: invalid indirect expansion` while a set
                    // scalar/array base expands silently even when the
                    // element itself is unset.
                    if head_end > 0 && is_shell_name(head) && tail.starts_with('[') {
                        // The subscript group may close mid-tail when an
                        // operator follows (`${!m[@]:-x}`): GNU reports
                        // the reference through the closing `]` (subst.c
                        // parameter_brace_expand_indir), so the diagnostic
                        // names `head + tail[..close]`, not the whole body
                        // (rubash#1147: unset m with `[@]:-` was silent).
                        if let Some(close) = Self::skip_indirect_array_subscript(tail) {
                            // The PURE keys form — the `[@]`/`[*]` group
                            // closes the body — never reaches
                            // parameter_brace_expand_indir at all: GNU
                            // parameter_brace_expand (subst.c:10016)
                            // dispatches it to array_keys first, which
                            // reports an absent variable's keys as the
                            // empty list, so there is no base-existence
                            // error to mirror (rubash#1566). An operator
                            // tail after the group (`${!m[@]:-x}`) is
                            // NOT the pure form and keeps the error.
                            let pure_keys_form =
                                close == tail.len() && matches!(&tail[1..close - 1], "@" | "*");
                            let base_exists = if !self.shell_state.env_vars.attr_of(head).nameref {
                                self.shell_state.env_vars.contains_key(head)
                                    || self.shell_state.variables.get(head).is_some()
                                    || self.pipestatus_cell_exists(head)
                            } else {
                                match self.nameref_resolution(head) {
                                    NamerefResolution::Target(target) => {
                                        let base =
                                            target.split('[').next().unwrap_or(target.as_str());
                                        self.shell_state.env_vars.contains_key(base)
                                            || self.shell_state.variables.get(base).is_some()
                                            || self.pipestatus_cell_exists(base)
                                    }
                                    NamerefResolution::NotNameref => {
                                        self.shell_state.env_vars.contains_key(head)
                                            || self.shell_state.variables.get(head).is_some()
                                            || self.pipestatus_cell_exists(head)
                                    }
                                    // Unresolved (empty/unresolvable cell), Circular,
                                    // and MaxDepth all mean find_variable returned
                                    // NULL for the base.
                                    _ => false,
                                }
                            };
                            if !base_exists && !pure_keys_form {
                                return (
                                    Some((
                                        format!("{}{}", head, &tail[..close]),
                                        "invalid indirect expansion".to_string(),
                                        1,
                                    )),
                                    false,
                                );
                            }
                            // The PLAIN subscripted form (the group closes
                            // the body) validates t too — here t is the
                            // ELEMENT value (subst.c:7955-7961): `${!v[0]}`
                            // with v="1bad" errors, while an unset element
                            // yields no t and proceeds silently. The
                            // trailing [@]/[*] KEYS form never validates
                            // (subst.c:7887 keys shortcut) — rubash#1147.
                            if close == tail.len() {
                                let subscript = &tail[1..close - 1];
                                if subscript != "@" && subscript != "*" {
                                    if let Some(element) =
                                        self.array_element_parameter_value(indirect)
                                    {
                                        if !Self::is_valid_indirect_target(&element) {
                                            return (
                                                Some((
                                                    element,
                                                    "invalid variable name".to_string(),
                                                    1,
                                                )),
                                                false,
                                            );
                                        }
                                    }
                                }
                            }
                        }
                    }
                    // GNU subst.c:7955-7961 parameter_brace_expand_indir:
                    // with an operator tail the form is indirection
                    // through t, the head's scalar-form value, and an
                    // invalid t reports `<t>: invalid variable name`
                    // BEFORE the operator applies — for scalar sources
                    // too (`${!v:-d}` with v="" or v="1bad"), not only
                    // for the `[@]` form (rubash#1147). A source with no
                    // scalar-form value proceeds silently; a nameref head
                    // names its target's value, adjudicated by the
                    // nameref arms.
                    //
                    // A positional or special source takes the same
                    // validation (subst.c:7907-7910 "an indirect reference
                    // to a positional parameter or a special parameter is
                    // ok"): t comes from parameter_brace_find_indir —
                    // `${!1:-${1}}` with $1=-3 reports
                    // `-3: invalid variable name` (errors6.sub), `${!0-d}`
                    // reports $0's text; an unset positional yields no t
                    // and proceeds silently.
                    let head_is_name = is_shell_name(head);
                    if head_end > 0
                        && (head_is_name
                            || head.bytes().all(|b| b.is_ascii_digit())
                            || matches!(head, "#" | "?" | "@" | "*"))
                        && !tail.starts_with('[')
                        && matches!(
                            tail.chars().next(),
                            Some(':' | '-' | '+' | '=' | '?' | '#' | '%' | '/' | '^' | ',' | '@')
                        )
                        && (!head_is_name || self.nameref_target_name(head).is_none())
                    {
                        let t = if head_is_name {
                            self.indirect_source_scalar_value(head)
                        } else {
                            self.parameter_error_value(head)
                        };
                        if let Some(t) = t {
                            if !Self::is_valid_indirect_target(&t) {
                                return (Some((t, "invalid variable name".to_string(), 1)), false);
                            }
                        }
                    }
                }
                // GNU subst.c:7883-7952 parameter_brace_expand_indir on a
                // SPECIAL source: `${!*}` / `${!@}` indirect through the
                // positional parameters themselves. find_indir expands
                // the source with PF_ASSIGNRHS + no-split dollar star
                // (subst.c:7847-7861): `*` joins with IFS[0], `@` joins
                // with a space. The joined text is then judged exactly
                // like any other t (subst.c:7947): non-empty and not a
                // valid brace-expansion word reports
                // `<t>: invalid variable name`; an empty join (no
                // positionals) proceeds silently (rubash#2649).
                if indirect == "*" || indirect == "@" {
                    let t = if indirect == "*" {
                        self.positional_params_star_joined()
                    } else {
                        self.shell_state.positional_window().join(" ")
                    };
                    if !t.is_empty() && !Self::is_valid_indirect_target(&t) {
                        return (Some((t, "invalid variable name".to_string(), 1)), false);
                    }
                }
                // Same adjudication for a special source WITH an operator
                // tail (subst.c:9844-9860 + parameter_brace_find_indir
                // subst.c:7839-7881): `${!@/a/Q}` resolves t = "a b" and
                // reports `a b: invalid variable name` before the operator
                // ever runs.
                if let Some(head) = indirect
                    .chars()
                    .next()
                    .filter(|c| matches!(c, '#' | '?' | '@' | '*'))
                    .filter(|_| indirect.len() > 1)
                {
                    if let Some(t) = self.parameter_error_value(&head.to_string()) {
                        if !t.is_empty() && !Self::is_valid_indirect_target(&t) {
                            return (Some((t, "invalid variable name".to_string(), 1)), false);
                        }
                    }
                }
                if Self::is_indirect_array_operator_expression(indirect) {
                    // GNU treats `${!name[@]<op>...}` as indirection through
                    // the VALUE of `name` re-expanded as a parameter
                    // (parameter_brace_expand_indir, subst.c:7941-7945), so a
                    // value that is not a valid indirect target reports
                    // "<value>: invalid variable name" (new-exp13.sub:56
                    // ${!VAR4[@]@Q}). The plain `${!name[@]}` form has no
                    // operator tail: it is the KEYS expansion and never
                    // validates the value here.
                    let open = indirect.find('[').unwrap_or(0);
                    let base = &indirect[..open];
                    if !base.is_empty() && is_shell_name(base) {
                        // The join adjudication below is GNU's rule for
                        // the `[@]`/`[*]` subscript ONLY: AV_ALLOWALL
                        // makes t the dollar_at join of every element.
                        // A general subscript names ONE element, and t
                        // is that element's value — the same fetch the
                        // plain form validates with above
                        // (array_element_parameter_value on the full
                        // reference, subst.c:7924-7945 + 7955-7961).
                        // Judging the join for every subscript made
                        // each multi-element array an "invalid variable
                        // name" under any operator tail
                        // (`${!holders[0]@a}` with holders=(arr zz)
                        // reported t="arr zz"; rubash#2608).
                        let close = Self::skip_indirect_array_subscript(&indirect[open..])
                            .unwrap_or(indirect.len() - open);
                        let subscript = &indirect[open + 1..open + close - 1];
                        if subscript != "@" && subscript != "*" {
                            if let Some(t) =
                                self.array_element_parameter_value(&indirect[..open + close])
                            {
                                if !Self::is_valid_indirect_target(&t) {
                                    return (
                                        Some((t, "invalid variable name".to_string(), 1)),
                                        false,
                                    );
                                }
                            }
                        } else {
                            // The PIPESTATUS array object lives in
                            // shell_state, not env_vars (rubash#1566): its
                            // storage render comes from
                            // parameter_array_storage, so the t-join
                            // adjudication below sees the same element
                            // values GNU joins.
                            let pipestatus_storage;
                            let base_value = match self.shell_state.env_vars.get(base) {
                                Some(value) => Some(value),
                                None if self.pipestatus_cell_exists(base) => {
                                    pipestatus_storage = self.parameter_array_storage(base);
                                    pipestatus_storage.as_ref()
                                }
                                None => None,
                            };
                            if let Some(value) = base_value {
                                // GNU's t here is the dollar_at join of the
                                // variable's ELEMENT VALUES (array_value with
                                // AV_ALLOWALL, arrayfunc.c:1563), and validity
                                // is judged on that join — not on the raw
                                // storage text, whose in-band separators made
                                // every multi-element array "invalid" and
                                // every empty assoc "invalid" too (rubash#1147:
                                // `${!assoc[@]:-d}` errored on an empty assoc
                                // whose t is NULL and proceeds silently, and on
                                // a one-element assoc whose value IS valid).
                                // An array with no elements yields no t at all;
                                // a scalar base yields its value as the sole
                                // element.
                                let element_values = if is_marked_var(
                                    &self.shell_state.env_vars,
                                    ASSOC_VARS,
                                    base,
                                ) {
                                    self.parameter_array_storage(base).map(|storage| {
                                        assoc_hash_ordered_values(
                                            &storage,
                                            assoc_nbuckets(&self.shell_state.env_vars, base),
                                        )
                                    })
                                } else if is_array_storage(value) {
                                    Some(array_values(value))
                                } else {
                                    None
                                };
                                let t = match element_values {
                                    Some(values) if !values.is_empty() => Some(values.join(" ")),
                                    Some(_) => None,
                                    None => Some(value.clone()),
                                };
                                if let Some(t) = t {
                                    if !Self::is_valid_indirect_target(&t) {
                                        return (
                                            Some((t, "invalid variable name".to_string(), 1)),
                                            false,
                                        );
                                    }
                                }
                            }
                        }
                    }
                }
            }
            // `${ command; }` is not Bash command substitution. Rubash also
            // supports the distinct `${| command; }` current-shell form, so
            // reject only the whitespace-led form as a bad substitution.
            if inner.chars().next().is_some_and(char::is_whitespace)
                && !word_contains_current_shell_command_substitution(word)
            {
                if defer_bad_subst {
                    return (None, true);
                }
                return (
                    Some((
                        format_bad_sub(current_ordinal),
                        "bad substitution".to_string(),
                        1,
                    )),
                    false,
                );
            }
            // GNU subst.c:10053 parameter_brace_expand ->
            // valid_brace_expansion_word (subst.c:7583): the extracted
            // parameter name must be all digits, a single special
            // parameter, a valid array reference, or an identifier —
            // anything else (`${-x}`, `${(M)y}`, `${1a}`) is the
            // subst.c:10276-10288 `bad substitution` default reported
            // with the whole word being expanded. The real expansion
            // applies the same gate (expand_word.rs
            // braced_name_is_bad_substitution); the scan needs it so a
            // bad substitution inside an operator word part surfaces as
            // the INNER error — GNU's expand_string longjmps out of
            // parameter_brace_expand_error (subst.c:8224-8228) before the
            // outer `name: word` report can run (rubash#3502:
            // `${v:?${-x}}` prints only `${-x}: bad substitution`,
            // never `v: `). The scan may only emit that verdict when it
            // coincides with the real expansion's — same name judgment,
            // same display word, same error class (rubash#3864); where
            // it cannot, the check defers and the real expansion reports
            // (see scan_bad_substitution_defers_to_expansion).
            if !self.scan_bad_substitution_defers_to_expansion(word, inner)
                && crate::executor::expand_word::braced_name_is_bad_substitution(inner)
            {
                if defer_bad_subst {
                    return (None, true);
                }
                return (
                    Some((
                        format_bad_sub(current_ordinal),
                        "bad substitution".to_string(),
                        1,
                    )),
                    false,
                );
            }
            if let Some((name, message, require_non_empty)) =
                parse_parameter_error_operator(inner, self.posix_mode_enabled())
            {
                // rubash#2595/#2762: the verdict comes from the scan's
                // in-order simulated walk (or the pure probe), not from
                // an evaluating fetch — a command substitution inside
                // the tested subscript must execute exactly once, in
                // the real expansion (subst.c:9777 single fetch).
                match self.scan_question_is_error(name, require_non_empty) {
                    QuestionOutcome::NoError => {}
                    QuestionOutcome::ProvisionalPending => {
                        // Pure (pipeline-admission) mode: count the
                        // span as pending without evaluating anything
                        // — not even its message word.
                        let message = if require_non_empty {
                            "parameter null or not set".to_string()
                        } else {
                            "parameter not set".to_string()
                        };
                        return (
                            Some((
                                parameter_error_display_name(name, quote_aware),
                                message,
                                Self::FATAL_PARAMETER_EXPANSION_STATUS,
                            )),
                            false,
                        );
                    }
                    QuestionOutcome::Error => {
                        // GNU subst.c:8216-8230 parameter_brace_expand_error
                        // expands the message word (expand_string) before it
                        // reports; a `:?` failure inside that word is itself
                        // fatal, pre-empts the outer report, and names the
                        // INNER variable (rubash#2343: `${a:?${b:?inner}}`
                        // reports `b: inner`, never `a: inner`).
                        if !message.is_empty() {
                            let op = if require_non_empty { ":?" } else { "?" };
                            let raw_msg_info = raw_inner_info.and_then(|(raw_body, in_double)| {
                                split_once_outside_subscript_str(raw_body, op)
                                    .map(|(_, raw_msg)| (raw_msg, in_double))
                            });
                            if let Some(nested) =
                                self.scan_nested_raw_word(message, raw_msg_info, quote_aware)
                            {
                                return (Some(nested), false);
                            }
                        }
                        let message = if message.is_empty() {
                            if require_non_empty {
                                "parameter null or not set".to_string()
                            } else {
                                "parameter not set".to_string()
                            }
                        } else {
                            // rubash#3260: the `:?` message is display text,
                            // not a value — GNU subst.c:8216
                            // parameter_brace_expand_error expands the word
                            // (expand_string, quote removal included) and
                            // reports the plain text. `expand_parameter_word`
                            // keeps quoted whitespace behind the IFS_GLUE
                            // carrier for field splitting, so the message
                            // must go through the sanctioned visible-text
                            // decoder before it is reported, or the carrier
                            // leaks into the diagnostic (`e\x1c f`).
                            crate::locale::decode_to_visible_text(
                                &self.expand_parameter_word(message),
                            )
                        };
                        // GNU subst.c:8221 parameter_brace_expand_error →
                        // expand_wdesc_fatal (FORCE_EOF): `${x?}`/`${x:?}` abort
                        // the whole noninteractive script; subshell, pipeline,
                        // and command-substitution boundaries contain it.
                        return (
                            Some((
                                parameter_error_display_name(name, quote_aware),
                                message,
                                Self::FATAL_PARAMETER_EXPANSION_STATUS,
                            )),
                            false,
                        );
                    }
                }
            }
            // GNU subst.c parameter_brace_expand: the word of a `-`/`+`/`=`
            // family operator is expanded (parameter_brace_expand_rhs)
            // exactly when the operator selects it, and a failure inside
            // that word — a nested `${inner:?msg}` above all — is fatal
            // and reported for the inner parameter (rubash#2343:
            // `${a:-${b:?inner}}` with a unset reports `b: inner` and
            // aborts; it never yields the message text as a value).
            if let Some(nested) =
                self.nested_operator_word_error(inner, raw_inner_info, quote_aware)
            {
                return (Some(nested), false);
            }
            // rubash#3225: the scan parse must not probe through the
            // reporting element fetch (parse_parameter_substring's NULL
            // probe printed `bad array subscript` twice here before the
            // real expansion printed it once) — the scan twin derives
            // NULL-ness from the non-evaluating pre-scan probe, exactly
            // like the verdict arm below already does.
            if let Some((name, offset, Some(length))) =
                self.parse_parameter_substring_for_scan(inner)
            {
                // GNU parameter_brace_find_indir (subst.c:7839-7881): a
                // `!src` operand resolves t = the parameter the source's
                // value names, and verify_substring_values runs on THAT
                // parameter's value and type — not on the raw `!src`
                // spelling (rubash#4447: the scan's fetch of `!src` itself
                // is always unset, so a negative length silently clamped
                // in the expansion; `${!y:1:-6}` with y=x must error
                // exactly like `${x:1:-6}`). An unresolvable or invalid
                // target (`a b c: invalid variable name` is that arm's own
                // diagnostic) never reaches the substring verdict.
                let verdict_name = match self.indirect_parameter_body(name) {
                    Some(body) if !body.is_empty() => self
                        .indirect_holder_target_name(body)
                        .filter(|target| Self::is_valid_indirect_target(target)),
                    _ => Some(name.to_string()),
                };
                // The parse's offset bounds check ran on the RAW name, so a
                // `!src` operand reaches the verdict with its offset
                // unnormalized. The offset precondition therefore rides
                // ONLY on the unconditional-error legs below, where the
                // bound comes from storage (positional/array element
                // counts, no evaluating fetch): an out-of-range offset
                // returns -1 BEFORE the length is examined (subst.c:8459;
                // `${!y: -9:-1}` on y="arr[@]" is empty, not an error).
                // Direct forms were already normalized to the
                // (0, Some(0)) sentinel by the parse, and the scalar legs
                // need no gate at all — parameter_substring_start's None
                // answer already keeps has_negative_result false out of
                // range. No fetch happens outside `length < 0`: a probe
                // that evaluates (and reports) for every parsed substring
                // would multiply the real expansion's single diagnostic
                // (rubash#3225).
                if let Some(verdict_name) = verdict_name {
                    if length < 0 {
                        // GNU subst.c:8395 verify_substring_values, reached from
                        // parameter_brace_substring (subst.c:9050) only when the
                        // parameter's value is non-NULL: a negative length is an
                        // unconditional error for VT_POSPARMS (@/*) and for
                        // VT_ARRAYVAR. The [@]/[*] spelling alone does NOT make
                        // the operand an array — get_var_and_type resolves a
                        // scalar base to VT_VARIABLE, so the length is adjusted
                        // by the string length and errors only when the adjusted
                        // end still precedes the start (rubash#1600). An unset
                        // base (either spelling) and an array with no elements
                        // take parameter_brace_substring's early NULL return and
                        // never error.
                        let is_invalid = if self.indirect_parameter_body(name).is_some() {
                            // rubash#4447 follow-up: a `!src` operand is
                            // adjudicated through the indirect scan — the
                            // source's nameref arm judges the TARGET NAME's
                            // length (GNU `${!r:0:-2}` on r->s errors against
                            // len("s")=1 because `${!r}` expands to the name
                            // `s`, subst.c:7883-7955), while plain holders
                            // recurse to the target's own value/type rules.
                            self.substring_negative_length_is_invalid(name, offset, length)
                        } else {
                            let array_form_base = verdict_name
                                .strip_suffix("[@]")
                                .or_else(|| verdict_name.strip_suffix("[*]"));
                            if matches!(verdict_name.as_str(), "@" | "*") {
                                !self.substring_offset_out_of_range(&verdict_name, offset)
                            } else if let Some(base) = array_form_base {
                                // GNU find_variable follows namerefs
                                // (rubash#4447): `declare -n r=x` judges the
                                // RESOLVED base's value/type, never the cell
                                // text — the cell text made `${r[@]:1:-1}`
                                // false-error against a scalar target.
                                let resolved_base = match self.nameref_resolution(base) {
                                    NamerefResolution::Target(target) => Some(target),
                                    NamerefResolution::NotNameref => Some(base.to_string()),
                                    // An unresolvable chain reads NULL:
                                    // parameter_brace_substring's early NULL
                                    // return never reaches the verdict.
                                    NamerefResolution::Unresolved
                                    | NamerefResolution::Circular
                                    | NamerefResolution::MaxDepth => None,
                                };
                                match resolved_base {
                                    None => false,
                                    Some(resolved_base) => {
                                        let resolved_name = format!(
                                            "{resolved_base}{}",
                                            &verdict_name[base.len()..]
                                        );
                                        if self.parameter_is_array_variable(&resolved_base) {
                                            // VT_ARRAYVAR: the offset must first
                                            // resolve in range (storage-count
                                            // bound, no evaluating fetch), then
                                            // the error fires exactly when the
                                            // array has elements (its operator
                                            // value is Some).
                                            !self.substring_offset_out_of_range(
                                                &resolved_name,
                                                offset,
                                            ) && self
                                                .parameter_operator_value(&resolved_name)
                                                .is_some()
                                        } else {
                                            // Scalar (or unset) base under [@]/[*]:
                                            // VT_VARIABLE rules over the base's own value.
                                            self.scan_substring_operand_value(&resolved_base)
                                                .and_then(|value| value)
                                                .is_some_and(|value| {
                                                    parameter_substring_has_negative_result(
                                                        value.chars().count(),
                                                        offset,
                                                        length,
                                                    )
                                                })
                                        }
                                    }
                                }
                            } else {
                                // rubash#2527: same single-fetch discipline as
                                // nested_operator_word_error — a subscripted
                                // element name is answered by the pure probe,
                                // never by an evaluating fetch the real
                                // expansion would repeat. rubash#2762: the
                                // probe is simulation-aware. rubash#4447: a
                                // nameref operand resolves through
                                // find_variable, so the verdict sees the
                                // target's value length, not the cell text.
                                self.scan_substring_operand_value(&verdict_name)
                                    .and_then(|value| value)
                                    .is_some_and(|value| {
                                        parameter_substring_has_negative_result(
                                            crate::executor::expand_braced_indices::parameter_char_length(
                                                &value,
                                            ),
                                            offset,
                                            length,
                                        )
                                    })
                            }
                        };
                        if is_invalid {
                            // GNU subst.c:8487/8502 reports the RAW length
                            // slice (text after the separator colon, verbatim)
                            // in this diagnostic, not the evaluated number:
                            // `${arr[@]: 1: -1}` reads ` -1: substring
                            // expression < 0` with the leading blank kept
                            // (rubash#2713). The evaluated value remains the
                            // fallback for any shape the raw split cannot see.
                            let display = Self::parameter_substring_raw_length_text(inner)
                                .map(str::to_string)
                                .unwrap_or_else(|| length.to_string());
                            return (
                                Some((display, "substring expression < 0".to_string(), 1)),
                                false,
                            );
                        }
                    }
                }
            }
            // rubash#2762: record a `:=` / `=` bind this fragment
            // applied, after its own arms (a nested `:?` inside the
            // operator word still sees the pre-bind value) — later
            // fragments of the same walk are adjudicated against the
            // evolved state.
            self.scan_record_assignment(inner);
            scan_in_double = advance_scan_double_quote_state(&rest[..start], scan_in_double);
            rest = &after_start[end + 1..];
        }
        (None, false)
    }
}
