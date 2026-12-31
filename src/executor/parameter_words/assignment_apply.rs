use super::*;

impl Executor {
    /// Expand a `=`/`:=` alternate for assignment. Outside double quotes the
    /// alternate is fully quote-removed (`a\ b` -> `a b`, posixexp2 case 35).
    /// Inside double quotes `\` only escapes $, `, ", \, and newline; any
    /// other `\X` is literal data and survives into the assigned value
    /// (`"${v=a\ b}"` assigns `a\ b`, posixexp2 case 36). Inside double
    /// quotes single quotes are data, not delimiters, so `$var` inside
    /// `'...'` is expanded (`"${fox='$foo'}"` assigns `'bar'`,
    /// more-exp.tests:112). Double quotes in the alternate are removed
    /// by `decode_double_quotes_in_quoted_parameter_word` (matching the
    /// `+`/`-` operator path), so `"${und="foo"}"` assigns `foo`
    /// (new-exp.tests:33).
    fn expand_assignment_alternate_mut(&mut self, value: &str, double_quoted: bool) -> String {
        // GNU parameter_brace_expand_word sets expand_no_split_dollar_star
        // for op == '=' (subst.c:4487), which includes `:=`. This makes
        // unquoted $* with null IFS join with IFS[0] inside the value
        // (exp11.sub ${c=${*/}}).
        let old = super::expand_braced_replacement::ASSIGNMENT_RHS.with(|f| f.get());
        super::expand_braced_replacement::ASSIGNMENT_RHS.with(|f| f.set(true));
        let result = self.expand_assignment_alternate_mut_inner(value, double_quoted);
        super::expand_braced_replacement::ASSIGNMENT_RHS.with(|f| f.set(old));
        // The `=`/`:=` rhs never carries a quoted null. GNU emits CTLNUL
        // only when (W_NOSPLIT|W_EXPANDRHS|W_ASSIGNRHS) == W_EXPANDRHS
        // (subst.c:11843, subst.c:11905); the `=` word flags include
        // W_ASSIGNRHS (subst.c:4495), so the gate fails and the empty
        // ""'' span is discarded by the NOSPLIT2 branch (subst.c:11853,
        // subst.c:11921). A quoted null spliced in from a nested
        // `${x- ""}` dies in list_string's remove_quoted_nulls
        // (subst.c:3181-3192), and dequote_string runs on the remainder
        // (subst.c:8085). Net: the assigned and substituted value is
        // CTLNUL-free, so `${v= "$x" }` field-splits to zero words where
        // the `-`/`+` alternates anchor one empty field.
        // E400-aware (rubash#2882): a typed `$''` is user data.
        crate::executor::markers::restore_bare_sentinels(
            &result,
            &[(crate::executor::markers::QUOTED_NULL_MARKER, "")],
        )
    }

    fn expand_assignment_alternate_mut_inner(
        &mut self,
        value: &str,
        double_quoted: bool,
    ) -> String {
        if !double_quoted {
            // GNU subst.c:4807 dequote_word on the stored value: the CTLESC
            // carriers expand_parameter_word_mut puts in front of escaped
            // glob metacharacters are dropped (an assignment never undergoes
            // pathname expansion), and the IFS_GLUE sentinel is data-less
            // once the value no longer field-splits.
            return self.expand_parameter_word_mut(value).replace(
                [
                    crate::executor::markers::CTLESC,
                    crate::executor::markers::IFS_GLUE,
                ],
                "",
            );
        }
        // 0x0e is unused by every other sentinel layer (the lexer's
        // PARAM_NAME_END_MARKER is 0x13); protect/restore is local to this
        // function, so the two never interact.
        const PROTECTED_LITERAL_BACKSLASH: char =
            crate::executor::markers::PARAM_WORD_BACKSLASH_GUARD;
        let chars: Vec<char> = value.chars().collect();
        let mut protected = String::with_capacity(value.len());
        let mut index = 0usize;
        while index < chars.len() {
            if chars[index] == '\\' {
                if let Some(next) = chars.get(index + 1).copied() {
                    if !matches!(next, '$' | '`' | '"' | '\\' | '\n') {
                        protected.push(PROTECTED_LITERAL_BACKSLASH);
                        protected.push(next);
                        index += 2;
                        continue;
                    }
                }
            }
            protected.push(chars[index]);
            index += 1;
        }
        // Remove double quotes from the alternate (matching the `+`/`-`
        // operator path which calls decode_double_quotes_in_quoted_parameter_word).
        let decoded = self.decode_operator_word_for_context(
            &protected,
            SubstitutionQuoteContext::DoubleQuoted,
            '=',
        );
        // Use DoubleQuoted context so single quotes are treated as data
        // (not quote delimiters), matching GNU's expand_string_for_rhs
        // behavior inside double quotes. Use unescape_parameter_operator_result
        // (not decode_parameter_word_quotes) so single quotes survive as data.
        // rubash#3088: the walk defers its backslash restores so the
        // unescape below cannot fold expansion data as source escapes;
        // restore after the pass (see expand_operator_rhs_for_context).
        let expanded = self.expand_embedded_parameters_mut_with_context_no_restore(
            &decoded,
            SubstitutionQuoteContext::DoubleQuoted,
        );
        let unescaped = unescape_parameter_operator_result(
            &expanded,
            SubstitutionQuoteContext::DoubleQuoted,
            self.shell_state.env_vars.get("IFS").map(String::as_str),
        );
        restore_deferred_operator_backslashes(&unescaped).replace(PROTECTED_LITERAL_BACKSLASH, "\\")
    }

    pub(in crate::executor) fn apply_parameter_assignment_expansions_in_word(
        &mut self,
        word: &str,
    ) {
        // Admission (rubash#117 whitelist discipline, same shape as the
        // parameter_errors perf6 gate): both applied arms below split their
        // `${...}` body on `=` / `:=`, so a word carrying no `=` anywhere
        // can never fire one — the early-out only skips provably-inert
        // work. Plain words (`payload line`, `-lt`, `2000`) and plain
        // parameter expansions (`${a#alpha}`, `${a%%:*}`) reach this scan
        // on EVERY command word / assignment RHS; one scan-and-quit beats
        // the per-fragment quote-state walk that finds nothing.
        let Some(last_equal) = word.rfind('=') else {
            return;
        };
        // Assignment alternates are quote-removed with the quote rules of
        // the region their `${...}` sits in: inside double quotes `\` only
        // escapes $, `, ", \, and newline, so `"${v=a\ b}"` assigns `a\ b`
        // (posixexp2 case 36), while an unquoted `${v=a\ b}` assigns `a b`
        // and then field-splits (case 35). Parameter bodies inside a
        // command substitution span do NOT inherit the surrounding word's
        // quote context — they are applied later, when the inner command's
        // own words expand (`"x $(printf '%s ' ${v=a\ b})"` assigns `a b`).
        let mut quotes = WordPrefixScanner::new(word.starts_with(STORAGE_WORD_PREFIX));
        // When this word IS the `${}` fragment currently being evaluated
        // (a `${name}` body re-entered through expand_word_mut), its single
        // `${` occurrence inherits the enclosing fragment's site rather
        // than re-keying on the synthetic string (SUB_RES_XPASS docs).
        let inherit_site = braced_parameter_spans_whole_word(word)
            && crate::executor::expand_braced_indices::sub_site_active();
        // The quote cursor is independent of consumed: even a skipped child
        // body must contribute to the next fragment's quoting context.
        let mut consumed = 0usize;
        // Top-level `${` ordinal — the same fragments in the same order as
        // the expansion walker's `${` arms see them (command-substitution
        // bodies do not reach either scan's arm).
        let mut frag_index = 0usize;
        // Earlier top-level fragments (body text, ordinal), for the
        // rubash#1169 freeze below.
        let mut earlier_fragments: Vec<(&str, usize)> = Vec::new();
        while let Some(rel) = word[consumed..].find("${") {
            let start = consumed + rel;
            let (in_double, inside_cs) = quotes.scan(&word[..start]);
            let body_start = start + 2;
            let Some(end) = matching_parameter_brace(&word[body_start..]) else {
                break;
            };
            if inside_cs {
                // Skip the whole body; the inner expansion applies it.
                consumed = body_start + end + 1;
                continue;
            }
            let inner = &word[body_start..body_start + end];
            let this_frag = frag_index;
            // Parse eager spans once. Freezing and binding must use the
            // same spans, but the first fragment has nothing to freeze.
            let secondary = secondary_assignment_texts(inner);
            if !inherit_site && !earlier_fragments.is_empty() && inner.contains('=') {
                // rubash#1169: GNU evaluates a word's fragments strictly
                // left-to-right, but this pre-scan applies a `:=`/`=`
                // fragment's assignment before the real pass evaluates
                // ANY fragment — so an earlier fragment reading the
                // assigned variable would see the new value. Freeze each
                // earlier pure fragment that reads the target at its
                // current (pre-assignment) value, keyed by its site; the
                // real pass consults the frozen map first.
                // rubash#1588: targets bound through the fragment's
                // eager secondary texts (subscript / substring / pattern
                // spans) are applied by this same pre-scan, so the
                // freeze covers them exactly like a top-level target.
                for target in parameter_assignment_target(inner)
                    .into_iter()
                    .chain(secondary_assignment_targets(&secondary))
                {
                    for (prev_inner, prev_index) in &earlier_fragments {
                        if !fragment_is_pure(prev_inner)
                            || !(fragment_references_var(prev_inner, target)
                                || (target == "IFS" && fragment_depends_on_ifs(prev_inner)))
                        {
                            continue;
                        }
                        let _freeze_guard =
                            crate::executor::expand_braced_indices::SubSiteGuard::new(*prev_index);
                        if let Some(key) =
                            crate::executor::expand_braced_indices::sub_site_key(prev_inner)
                        {
                            if crate::executor::expand_braced_indices::frozen_fragment_lookup(&key)
                                .is_none()
                            {
                                let synthetic = format!("${{{prev_inner}}}");
                                let value =
                                    self.expand_braced_parameter_word(&synthetic, prev_inner);
                                crate::executor::expand_braced_indices::frozen_fragment_store(
                                    key, value,
                                );
                            }
                        }
                    }
                }
            }
            let _site_guard = (!inherit_site).then(|| {
                let guard = crate::executor::expand_braced_indices::SubSiteGuard::new(frag_index);
                frag_index += 1;
                guard
            });
            // rubash#1588: the fragment's eager secondary texts
            // (subscript, substring offset/length, pattern spans)
            // evaluate before its own operator — apply any
            // `${name:=word}` nested in them first.
            for text in secondary {
                self.apply_assignment_expansions_in_text(text, in_double);
            }
            self.apply_parameter_assignment_expansion_with_context(inner, in_double);
            consumed = body_start + end + 1;
            // A later freeze needs another '=' inside a subsequent body.
            // Avoid allocating a history for a single bind with a suffix.
            if !inherit_site && consumed < last_equal {
                earlier_fragments.push((inner, this_frag));
            }
        }
    }

    /// rubash#2676: apply ONE top-level `${...}` fragment's assignment
    /// operators at the moment an in-order walk reaches the fragment —
    /// the same per-fragment sequence the whole-word pre-scan above
    /// performs (the fragment's eager secondary texts first, then its
    /// own operator), but scheduled by document position instead of
    /// hoisted ahead of the whole word.
    ///
    /// GNU anchor: redir.c:374 heredoc_expand expands a heredoc body
    /// through subst.c's expand_string_internal — the same single
    /// left-to-right pass as ordinary words — so in
    /// `${a:-X} ${a:=1} ${a:-Y}` the `:-` fragments render against the
    /// environment as it stands when the pass reaches them (`X 1 1`),
    /// and only the fragments after the `:=` see the binding. The
    /// pre-scan's hoisting made every fragment see the final value
    /// (`1 1 1`). The caller (the ordered pass's `${` arm) has already
    /// installed this fragment's SubSiteGuard, so the applied-value
    /// memo the render arm consults (assign_applied_lookup) keys
    /// exactly as it did for the pre-scan's application.
    ///
    /// `frag_start` is the fragment's `$` offset in `word`; the quote
    /// state is derived from the word prefix with the same scanner the
    /// pre-scan uses, so the application sees identical inputs.
    pub(in crate::executor) fn apply_fragment_assignment_in_order(
        &mut self,
        inner: &str,
        word: &str,
        frag_start: usize,
    ) {
        let quoted_word = word.starts_with(STORAGE_WORD_PREFIX);
        let (in_double, inside_cs) = scan_word_prefix_quote_state(&word[..frag_start], quoted_word);
        if inside_cs {
            // The fragment sits inside a command substitution span of
            // the walked word; the inner expansion applies it (the
            // pre-scan skips these for the same reason).
            return;
        }
        self.apply_secondary_assignment_expansions(inner, in_double);
        self.apply_parameter_assignment_expansion_with_context(inner, in_double);
    }

    /// Latch a failed `${var:=word}`/`${var=word}` bind (subst.c
    /// parameter_brace_expand_rhs: bind_variable fails, then EX_BADUSAGE
    /// is written and bash_variable_assignment_error jumps DISCARD).
    /// `prev_status` is `$?` as it stood before the bind attempts — GNU
    /// prints the diagnostic from inside bind_variable (err_readonly ->
    /// error.c report_error) BEFORE the EX_BADUSAGE write, and
    /// report_error's errexit branch exit_shells with that earlier value
    /// (rubash#1542), so the consumer needs it snapshotted here.
    fn latch_parameter_assignment_failure(&self, prev_status: i32) {
        if !self.parameter_assignment_failure.replace(true) {
            self.parameter_assignment_failure_prev_status
                .set(Some(prev_status));
        }
    }

    /// rubash#1597: a triggered `=`/`:=` bind through the all-elements
    /// spelling (`name[@]` / `name[*]`) on a non-associative base has
    /// no element to bind — GNU parameter_brace_expand's `case '='`
    /// (subst.c:10346) routes the still-subscripted name to
    /// parameter_brace_expand_rhs (subst.c:8096) and the bind fails
    /// with `name[@]: bad array subscript`, EX_BADUSAGE. An associative
    /// base is the one legal case (the literal "@" / "*" text is a
    /// key); apply_array_element_parameter_assignment has already
    /// claimed it by the time this runs. Contexts the textual pre-scan
    /// (parameter_assignment_error_in_word) covers never reach the
    /// apply path — the command is discarded first — so reporting here
    /// cannot double-print.
    fn reject_bad_array_subscript_assignment(&mut self, name: &str, prev_status: i32) -> bool {
        let Some(base) = name
            .strip_suffix("[@]")
            .or_else(|| name.strip_suffix("[*]"))
        else {
            return false;
        };
        let resolved_base = self
            .nameref_target_name(base)
            .unwrap_or_else(|| base.to_string());
        if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &resolved_base) {
            return false;
        }
        eprintln!("{}{}: bad array subscript", self.error_prefix(), name);
        self.latch_parameter_assignment_failure(prev_status);
        true
    }

    /// rubash#1588: apply the `${name:=word}` / `${name=word}` binds
    /// nested in a fragment's EAGER secondary texts (see
    /// secondary_assignment_texts). GNU parameter_brace_expand
    /// (subst.c:9777) evaluates the operand — subscript, substring
    /// arithmetic, pattern texts — through the regular expansion
    /// machinery, so a nested assignment operator binds exactly as if
    /// it stood alone; rubash's value paths read those texts through
    /// &self expanders (expand_subscript_string,
    /// eval_parameter_substring_offset, the pattern expanders), which
    /// produced the right VALUE but silently dropped the bind. The
    /// pre-scan is the one &mut pass over the word, so it applies the
    /// nested binds here, in textual order, before the fragment's own
    /// operator. Operator WORDS are not descended into (rubash#1564).
    fn apply_secondary_assignment_expansions(&mut self, inner: &str, double_quoted: bool) {
        for text in secondary_assignment_texts(inner) {
            self.apply_assignment_expansions_in_text(text, double_quoted);
        }
    }

    /// Apply every top-level `${...}` fragment found in an eager
    /// secondary text, recursively (a fragment's own secondary texts
    /// before its own operator, matching evaluation order).
    fn apply_assignment_expansions_in_text(&mut self, text: &str, double_quoted: bool) {
        let mut rest = text;
        while let Some(start) = rest.find("${") {
            let after = &rest[start + 2..];
            let Some(end) = matching_parameter_brace(after) else {
                break;
            };
            let nested = &after[..end];
            self.apply_secondary_assignment_expansions(nested, double_quoted);
            self.apply_parameter_assignment_expansion_with_context(nested, double_quoted);
            rest = &after[end + 1..];
        }
    }

    fn apply_parameter_assignment_expansion_with_context(
        &mut self,
        inner: &str,
        double_quoted: bool,
    ) {
        // GNU subst.c: a failed := assignment is an expand_word_error that
        // aborts the whole word expansion (DISCARD at top level), so once a
        // failure is latched the remaining expansions are skipped — this also
        // prevents the duplicate diagnostic when the word is re-expanded.
        if self.parameter_assignment_failure.get() {
            return;
        }
        // GNU subst.c param_expand: `=`/`:=` are parameter operators only at
        // the top level of the `${...}` body; inside `[...]` they belong to
        // the array subscript's arithmetic (nameref10.sub:
        // `${x[i=0$(...)]}` expands element i=0 -- it does not assign
        // through `x[i` and does not expand the subscript text as the
        // operator word, which would run the embedded $(...) twice).
        // rubash#1953: the `:=` split names an assignment only when its
        // left-hand side is an assignment target; otherwise the `:=`
        // sits inside another operator's word and the split's "value"
        // is that word's text, which must not be expanded here (see
        // parameter_assignment_target_form). rubash#1960: a rejected
        // `:=` split must not swallow the fragment either — GNU
        // parameter_brace_expand (subst.c:9777) extracts the parameter
        // name first and dispatches on the FIRST operator character,
        // so in `${v=x:=y}` the operator is the earlier `=` and the
        // `:=` is word text. The filter leaves such a body unclaimed
        // here so the `=` arm below binds `v` to `x:=y`.
        if let Some((name, value)) =
            super::expand_braced_ops::split_once_outside_subscript_str(inner, ":=")
                .filter(|(name, _)| parameter_assignment_target_form(name))
        {
            if self
                .parameter_operator_value(name)
                .is_some_and(|value| !value.is_empty())
            {
                return;
            }
            // GNU evaluates the `:=` operator once per `${}` occurrence
            // (subst.c:9777 parameter_brace_expand -> subst.c:10346
            // `case '='` with check_nullness -> parameter_brace_expand_rhs).
            // A NULL-resolving alternate fails the non-empty set-check in
            // every layered pass, re-executing the alternate each time; the
            // applied fragment is memoized under the cross-pass site key so
            // later passes (walker pre-scan, real operator arm) reuse the
            // resolved value instead of re-expanding.
            let assign_site = crate::executor::expand_braced_indices::sub_site_key(inner);
            if let Some(key) = &assign_site {
                if crate::executor::expand_braced_indices::assign_applied_lookup(key).is_some() {
                    return;
                }
            }
            let value = self.expand_assignment_alternate_mut(value, double_quoted);
            if let Some(key) = &assign_site {
                crate::executor::expand_braced_indices::assign_applied_store(
                    key.clone(),
                    value.clone(),
                );
            }
            // GNU subst.c:8096 parameter_brace_expand_rhs: for op '=' (and
            // ':=', which only adds check_nullness) the value BOUND to the
            // parameter is `t1 = dequote_string (temp)` (subst.c:8151
            // bind_variable, subst.c:8145 assign_array_element) — fully
            // dequoted. The CTLESC protection expand_string_for_rhs gave the
            // quoted whitespace (posixexp2 37) belongs to the CURRENT word's
            // field splitting only; the expansion result is re-derived from
            // the quote context (subst.c:8196 quote_string(t1)). The IFS_GLUE
            // pairs unescape_parameter_operator_result added for the
            // double-quoted context are that CTLESC port, so they must be
            // decoded out of the stored value — otherwise the variable's
            // whitespace stays un-splittable forever (rubash#428: after
            // `: "${W:=u s p}"`, `set -- $W` yielded one word where GNU
            // yields three). dequote_string also removes the CTLNUL a
            // quoted-empty rhs span left behind (subst.c:11853 NOSPLIT2
            // keeps it out of ASSIGNRHS results entirely), so a variable
            // cell never holds the marker — `recho $v` after
            // `recho ${v= ''}` must print nothing, not the raw sentinel
            // (dollar-star10 family).
            let bound = dequote_stored_parameter_value(
                crate::executor::command_substitution_values::decode_protected_ifs_chars(&value),
            );
            // GNU parameter_brace_assign resolves the subscript AGAIN for
            // the assignment target (array_expand_index on the
            // assign_array_element path), distinct from the set-test's
            // array_variable_part evaluation — so `${b[i++]:=z}` stores
            // at the SECOND index. The marker path keeps this evaluation
            // out of the set-test's cross-pass memo.
            let _assign_site =
                crate::executor::expand_braced_indices::SubSiteGuard::new(usize::MAX);
            // rubash#1542: `$?` before the bind attempts — the value
            // error.c report_error would exit_shell with under errexit
            // (the diagnostic prints inside the bind, before subst.c
            // writes EX_BADUSAGE over it).
            let prev_status = self.exit_code;
            if let Some(stored) = self.apply_array_element_parameter_assignment(name, bound.clone())
            {
                // subst.c:8172 parameter_brace_expand_rhs substitutes the
                // transformed element without evaluating its subscript again.
                if stored != bound
                    && crate::builtins::shopt::compatibility_level(&self.shell_state.env_vars) > 51
                {
                    if let Some(key) = assign_site {
                        crate::executor::expand_braced_indices::assign_applied_store(key, stored);
                    }
                }
                return;
            }
            if self.reject_bad_array_subscript_assignment(name, prev_status) {
                return;
            }
            if self.apply_indirect_parameter_assignment(name, bound.clone(), prev_status) {
                return;
            }
            // GNU subst.c:8153 (parameter_brace_expand_rhs): the bind
            // was attempted (the set-test above failed) and the target
            // is att_noassign — ASSIGN_DISALLOWED refuses it with no
            // diagnostic and the expansion fails (EX_BADUSAGE DISCARD),
            // unlike the plain-statement bind, which the funnel
            // swallows silently with status 0 (rubash#2369).
            if self.assignment_target_is_noassign(name) {
                self.latch_parameter_assignment_failure(prev_status);
                return;
            }
            if !is_shell_name(name) {
                return;
            }
            if !self.apply_shell_assignment(name, bound, None) {
                self.latch_parameter_assignment_failure(prev_status);
            }
            return;
        }

        if let Some((name, value)) =
            super::expand_braced_ops::split_once_outside_subscript(inner, '=')
        {
            // rubash#1953: same target-form gate as the `:=` arm above —
            // an `=` inside another operator's word (`${a:-x=...}`) is
            // word text, not this fragment's assignment operator.
            if !parameter_assignment_target_form(name) {
                return;
            }
            if self.parameter_operator_value(name).is_some() {
                return;
            }
            // Mirror the `:=` arm above (GNU subst.c:9777 -> subst.c:10346
            // `case '='` -> parameter_brace_expand_rhs): memoize the resolved
            // alternate under the cross-pass site key so later passes reuse it
            // instead of re-expanding when AEPV_MEMO still holds pre-bind None
            // for an array-element target.
            let assign_site = crate::executor::expand_braced_indices::sub_site_key(inner);
            if let Some(key) = &assign_site {
                if crate::executor::expand_braced_indices::assign_applied_lookup(key).is_some() {
                    return;
                }
            }
            let value = self.expand_assignment_alternate_mut(value, double_quoted);
            if let Some(key) = &assign_site {
                crate::executor::expand_braced_indices::assign_applied_store(
                    key.clone(),
                    value.clone(),
                );
            }
            // Same bind-side dequote as the `:=` arm above (GNU subst.c:8096
            // dequote_string -> subst.c:8151 bind_variable): the double-quoted
            // context's IFS_GLUE whitespace protection is word-local and must
            // not be baked into the stored value (rubash#428); the quoted-null
            // sentinel comes out of the stored cell the same way
            // (dollar-star10 `recho $v` family).
            let bound = dequote_stored_parameter_value(
                crate::executor::command_substitution_values::decode_protected_ifs_chars(&value),
            );
            // Same assign-target re-evaluation as `:=` above.
            let _assign_site =
                crate::executor::expand_braced_indices::SubSiteGuard::new(usize::MAX);
            // rubash#1542: same pre-bind `$?` snapshot as the `:=` arm.
            let prev_status = self.exit_code;
            if let Some(stored) = self.apply_array_element_parameter_assignment(name, bound.clone())
            {
                // subst.c:8172 parameter_brace_expand_rhs substitutes the
                // transformed element without evaluating its subscript again.
                if stored != bound
                    && crate::builtins::shopt::compatibility_level(&self.shell_state.env_vars) > 51
                {
                    if let Some(key) = assign_site {
                        crate::executor::expand_braced_indices::assign_applied_store(key, stored);
                    }
                }
                return;
            }
            if self.reject_bad_array_subscript_assignment(name, prev_status) {
                return;
            }
            if self.apply_indirect_parameter_assignment(name, bound.clone(), prev_status) {
                return;
            }
            // GNU subst.c:8153: same att_noassign refusal as the `:=`
            // arm above (rubash#2369).
            if self.assignment_target_is_noassign(name) {
                self.latch_parameter_assignment_failure(prev_status);
                return;
            }
            if !is_shell_name(name) {
                return;
            }
            if !self.apply_shell_assignment(name, bound, None) {
                self.latch_parameter_assignment_failure(prev_status);
            }
        }
    }

    fn apply_indirect_parameter_assignment(
        &mut self,
        name: &str,
        value: String,
        prev_status: i32,
    ) -> bool {
        let Some(indirect_name) = name.strip_prefix('!') else {
            return false;
        };
        if self.nameref_target_name(indirect_name).is_some() {
            return false;
        }
        let Some(target_name) = (match self.shell_state.env_vars.get(indirect_name) {
            Some(target_name) => Some(target_name.clone()),
            // GNU parameter_brace_find_indir (subst.c:7839-7881): a
            // positional/special source resolves to the parameter NAME
            // its value holds, so `${!0:=d}` binds $0's target
            // (rubash#3784).
            None if !is_shell_name(indirect_name) => {
                self.indirect_holder_target_name(indirect_name)
            }
            None => None,
        }) else {
            return false;
        };
        if self
            .apply_array_element_parameter_assignment(&target_name, value.clone())
            .is_some()
        {
            return true;
        }
        if !is_shell_name(&target_name) {
            return false;
        }
        // GNU subst.c:8153: an indirect target carrying att_noassign
        // refuses the bind the same way (rubash#2369).
        if self.assignment_target_is_noassign(&target_name) {
            self.latch_parameter_assignment_failure(prev_status);
            return true;
        }
        self.apply_shell_assignment(&target_name, value, None);
        true
    }
}
