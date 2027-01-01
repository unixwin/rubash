use super::*;

/// The literal a redirect operand becomes when pathname expansion does not
/// apply to it (no match, or globbing suppressed for the word). GNU runs
/// dequote_string on the word at that point (subst.c:12645-12649 for the
/// no-match retention, subst.c:12683-12688 for the no-glob branch), so the
/// retained filename is QUOTE-REMOVED data. Rubash's expansion carries
/// quote protection in-band (markers.rs: CTLESC \x11 prefixes a quoted glob
/// metachar; \u{17}..\u{1a} carry quoted `/` `"` `$` `` ` ``), so decode
/// them at this value boundary or the open() receives carrier bytes
/// (rubash#424: `>"@(zz)q"` failed open with ERROR_INVALID_NAME because the
/// CTLESC byte led the name).
pub(in crate::executor) fn redirect_operand_pre_fold_dequoted(expanded: &str) -> String {
    if !crate::executor::markers::contains_word_marker_bytes(expanded) {
        return expanded.to_string();
    }
    crate::executor::markers::strip_split_on_spaces_sentinel(
        &crate::executor::markers::decode_word_position_carriers(
            &expanded.replace(crate::executor::markers::CTLESC, ""),
        ),
    )
}

pub(in crate::executor) fn redirect_operand_literal(expanded: &str) -> String {
    let decoded = redirect_operand_pre_fold_dequoted(expanded);
    // The operand is now a FILENAME: GNU redir.c:298
    // redirection_expand returns the string do_redirection_internal
    // opens verbatim, so a stored value's E400 literal-char escape
    // pairs — transport for the raw chars — fold here through the
    // same boundary decoder the argv/env crossings use (rubash#2881,
    // rubash#3040); left in, the pair lands in the on-disk name.
    crate::executor::substitution_metadata::fold_literal_char_escapes(&decoded)
}

impl Executor {
    /// GNU redir.c:298 redirection_expand: a redirect word is expanded
    /// exactly once, inside do_redirections' left-to-right pass. Rubash
    /// resolves targets over several passes (ambiguity precheck, fd-scope
    /// binding, pipeline stream routing) and each pass may see a different
    /// Redirect object for the same source redirect (the ordered `redirects`
    /// list entry vs the legacy mirror fields vs materialized clones), so
    /// the memo keys on the redirect's semantic identity. Side effects
    /// (`$((n+=1))`, `$(cmd)`) in a target run once per command execution;
    /// the memo is cleared at each execute_command entry.
    /// Consume a pending redirect-target failglob (set by
    /// expand_redirect_operand_fields, GNU subst.c:12663-12668): the
    /// `no match: WORD' diagnostic has already printed; the caller aborts
    /// the command list with ExpansionFailure(1) so nothing opens,
    /// anchors, or splices the failed target (the compound appliers call
    /// this immediately after expand_redirect_target, before
    /// create/anchor).
    pub(in crate::executor) fn redirect_failglob_aborted(&mut self) -> bool {
        let aborted = self.shell_state.redirect_failglob_error.replace(false);
        self.shell_state.redirect_failglob_seen.set(false);
        if aborted {
            // rubash#753: GNU's redirect no-match is the same
            // exp_jump_to_top_level(DISCARD) as the argument-word failglob
            // — the whole logical line is abandoned (`{ echo x > nope*; };
            // echo after` prints neither side; oracle probe). Every
            // consumer of this gate is a failure observer (the Err sites
            // abort the command list, the redirect_failed site skips the
            // command), so arming here covers them all; the class flag
            // lets the eval/source boundary contain the discard when the
            // redirect sat inside their text.
            self.raise_evalerror_abort();
            self.evalerror_failglob_pending.set(true);
        }
        aborted
    }

    /// The file-redirect ambiguity gate with the POSIX-mode notes item 10
    /// rule: a non-interactive POSIX shell does not field-split redirect
    /// operands, so whitespace in the expanded target that came from the
    /// (suppressed) split is literal filename data — `f="two words";
    /// echo hi > $f` opens the single file `two words` (oracle probe E,
    /// rc=0) instead of reporting AMBIGUOUS_REDIRECT. Pathname expansion is
    /// already suppressed by the same mode gate (`posix_noglob`), and brace
    /// alternatives stay ambiguous: they are a multi-field word list from
    /// brace expansion, not a field split (`> a{b,c}` still fails).
    pub(in crate::executor) fn redirect_operand_ambiguous(
        &self,
        redirect: &crate::parser::Redirect,
        raw: &str,
        target: &str,
    ) -> bool {
        let extglob = crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "extglob");
        let posix_nosplit = self.posix_mode_enabled() && !self.invocation_interactive();
        // rubash#3089: the expansion's own field-count verdict (recorded
        // by expand_redirect_target from the IFS-marked expansion, the
        // #1769 single-glob fact's sibling) wins over the textual gate in
        // both directions: a quoted segment's whitespace is one field
        // however many unquoted introducers the raw word carries, and an
        // unquoted result that splits on a non-whitespace IFS character
        // is several fields however little whitespace the target shows.
        // POSIX mode suppresses the split itself (W_NOSPLIT), so the
        // verdict — computed with splitting — does not apply there.
        if !posix_nosplit {
            if self.redirect_target_resolved_single_field(redirect) {
                return false;
            }
            if self.redirect_target_resolved_multi_field(redirect) {
                return true;
            }
        }
        if !target.chars().any(char::is_whitespace) {
            return redirect_target_is_ambiguous(raw, target, extglob);
        }
        if posix_nosplit {
            let branched = self.is_brace_expand_enabled()
                && super::command_prepare::expand_braces_with_optional_raw(
                    &redirect.target,
                    Some(raw),
                )
                .len()
                    > 1;
            if !branched {
                return false;
            }
        }
        // rubash#1769: one glob match is one field (redir.c:298 count),
        // whatever whitespace its name contains — the textual gate below
        // cannot tell it from a multi-field join, so the expansion's own
        // field-count fact wins. Every other shape still falls through to
        // the textual gate (an unquoted `$var` that word-splits stays
        // ambiguous). The #1673 extglob introducer class (3rd arg) is
        // preserved, not replaced.
        if self.redirect_target_resolved_single_glob_match(redirect) {
            return false;
        }
        redirect_target_is_ambiguous(raw, target, extglob)
    }

    /// rubash#4197: the redirect-word counterpart of
    /// `expand_command_word`'s site-frame stamp. GNU parses the command
    /// substitution in the redirect word at the word's own physical
    /// position (parse.y:5305 read_token_word -> parse.y:4451
    /// parse_comsub; the heredoc gather warning is make_cmd.c:627
    /// make_here_document via parse.y:3120 gather_here_documents), so a
    /// compound command's trailing redirect must not inherit the legacy
    /// command-start seed merely because it never passes the command-word
    /// driver. The frame uses the same generation + element-slot identity
    /// as command words; the slot is the redirect target token's physical
    /// position, which is stable across the list/mirror clones of one
    /// redirect and distinct across two textual duplicates.
    fn comsub_site_frame_for_redirect(
        &self,
        redirect: &crate::parser::Redirect,
    ) -> Option<crate::executor::ComsubSiteFrame> {
        let (line, column) = redirect.target_start_position?;
        Some(crate::executor::ComsubSiteFrame {
            generation: self.preopened_generation.get(),
            slot: crate::executor::ComsubElementSlot::RedirectWord { line, column },
            line,
        })
    }

    /// Mutable-entry twin of the frame bracket in `expand_redirect_target`:
    /// here-string words expand through redir.c:348 heredoc_expand rather
    /// than redirection_expand, but their command substitutions are the
    /// same per-occurrence mechanism. The caller supplies the redirect
    /// metadata carrier for the here-string word it is expanding.
    pub(in crate::executor) fn with_redirect_comsub_site_frame_mut<T>(
        &mut self,
        redirect: Option<&crate::parser::Redirect>,
        expand: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let Some(frame) =
            redirect.and_then(|redirect| self.comsub_site_frame_for_redirect(redirect))
        else {
            return expand(self);
        };
        let saved_frame = self.comsub_site_frame.replace(Some(frame));
        let expanded = expand(self);
        self.comsub_site_frame.set(saved_frame);
        expanded
    }

    /// Expand a redirect target during preparatory scans (before
    /// `reject_invalid_redirects`), deferring any subscript arithmetic error
    /// so the gate evaluates, routes, and contains it in `do_redirections`
    /// order. Returns `(target, true)` when a subscript arithmetic error was
    /// deferred.
    pub(in crate::executor) fn expand_redirect_target_deferring_subscript_error(
        &self,
        redirect: &crate::parser::Redirect,
    ) -> (String, bool) {
        let saved_evalerror_pending = self.evalerror_pending.get();
        let saved_arith_err = self.shell_state.arithmetic_expansion_error.get();
        let saved_arith_fatal = self.shell_state.arithmetic_fatal_error.get();
        let saved_arith_nounset = self.shell_state.arithmetic_nounset_error.get();
        let (target, captured) =
            crate::executor::arithmetic::with_operand_subscript_diag_capture(|| {
                self.expand_redirect_target(redirect)
            });
        if !captured.is_empty() {
            self.evalerror_pending.set(saved_evalerror_pending);
            self.shell_state
                .arithmetic_expansion_error
                .set(saved_arith_err);
            self.shell_state
                .arithmetic_fatal_error
                .set(saved_arith_fatal);
            self.shell_state
                .arithmetic_nounset_error
                .set(saved_arith_nounset);
            self.redirect_target_memo
                .borrow_mut()
                .remove(&Self::redirect_target_memo_key(redirect));
            return (target, true);
        }
        (target, false)
    }

    pub(crate) fn expand_redirect_target(&self, redirect: &crate::parser::Redirect) -> String {
        let Some(frame) = self.comsub_site_frame_for_redirect(redirect) else {
            return self.expand_redirect_target_inner(redirect);
        };
        let saved_frame = self.comsub_site_frame.replace(Some(frame));
        let expanded = self.expand_redirect_target_inner(redirect);
        self.comsub_site_frame.set(saved_frame);
        expanded
    }

    fn expand_redirect_target_inner(&self, redirect: &crate::parser::Redirect) -> String {
        // A heredoc delimiter word is NEVER word-expanded (rubash#2686):
        // GNU make_cmd.c make_here_document stores `here_doc_eof =
        // string_quote_removal(word)` when the redirect is built, and
        // the executor consumes that dequoted string — the delimiter is
        // not a redirection_expand operand (redir.c:298 covers file
        // operands only), so a `$(...)` or backquote in the delimiter
        // word must not execute. The dequoted delimiter is the operand
        // value every consumer of this function means for a heredoc
        // entry (the parser computes the same value into
        // `command.heredoc_delimiter` for the fd-less case). Quote
        // removal runs on the RAW target word (kept on the target
        // metadata): the value's carrier transport collapses `\X` and
        // `\\X` to the same run, rubash#2919.
        if redirect.kind == crate::parser::RedirectKind::HereDoc {
            return crate::lexer::dequote_heredoc_delimiter(&redirect.target_metadata.raw);
        }
        // GNU redir.c:298 redirection_expand → expand_words_no_vars →
        // subst.c:11349-11378 (`expand_word_internal`, cases '<'/'>'): a
        // redirect word that IS a process substitution expands to the
        // substitution's /dev/fd filename — the body is extracted verbatim
        // (extract_process_subst, subst.c:1311) and forked
        // (process_substitute, subst.c:6362); generic word expansion never
        // sees the body. Rubash carries the substitution as the verbatim
        // `>(...)` target text (the persistent-fd owners — e.g.
        // open_persistent_output_process_substitution — execute the body
        // later), so return it unchanged. Running expand_word here would
        // strip the body's quoting and expand its parameters at redirect
        // time (`exec 9> >(printf 'a%sb\n' "$v")` mangled to `printf a%snb`
        // before the body ever ran).
        let operand_is_procsub =
            |text: &str| (text.starts_with(">(") || text.starts_with("<(")) && text.ends_with(')');
        // rubash#1223: after process-substitution materialization rewrites
        // redirect.target to the carrier temp path, target_metadata.raw
        // still holds the original `>({ cat; })` word. GNU's operand for
        // that word is ONE field — redir.c:298 redirection_expand ->
        // expand_word_internal's '<'/'>' cases (subst.c:11349-11378
        // extract_process_subst -> subst.c:6362 process_substitute) return
        // the substitution filename directly, and the `{ ...; }` body is
        // never a brace-expansion candidate. The fields pipeline below
        // re-expands the raw word through expand_braces_with_optional_raw,
        // where `{ cat; }` reads as a brace group and the whole raw word
        // comes back as the "expanded" operand — whitespace -> spurious
        // `ambiguous redirect`. When the raw operand is a substitution
        // word the carrier path IS the expansion; return it verbatim.
        if operand_is_procsub(&redirect.target) || operand_is_procsub(&redirect.target_metadata.raw)
        {
            // rubash#3808: a bare process-substitution operand expands to
            // exactly ONE field — GNU redir.c:296-333 redirection_expand
            // returns NULL (the AMBIGUOUS_REDIRECT condition) only for
            // zero or several fields, and expand_word_internal's `<`/`>`
            // cases (subst.c:11364-11391) extract the substitution whole
            // (extract_process_subst, subst.c:1311) and splice the single
            // /dev/fd/N filename in, so the body's characters are never
            // this word's expansion introducers: a `{ ...; }` group body's
            // `{` is a compound-command opener, not a brace-expansion
            // candidate. Record the single-field verdict here (the #3089
            // memo both ambiguity gates consult) so the textual gate
            // below never misreads the body's `{` as a multi-field
            // expansion — the subshell-list body passed only because it
            // carries no such character, while the group body was
            // rejected as ambiguous.
            self.redirect_target_memo.borrow_mut().insert(
                Self::redirect_target_field_memo_key(redirect, true),
                String::new(),
            );
            // rubash#394: while a compound command whose target IS a
            // process substitution is in scope, the substitution's carrier
            // path stands in for the text — the compound fd-table walk runs
            // on the ORIGINAL node (only the executor's clone got its
            // mirror slots rewritten) and must bind fd 1/2 to the carrier
            // like GNU's dup2 onto the pipe (redir.c:832-838), never open()
            // the literal `>(` text (Windows ERROR_INVALID_NAME).
            if let Some(carrier) = self.procsub_carrier_memo.borrow().get(&redirect.target) {
                return carrier.clone();
            }
            return redirect.target.clone();
        }
        let key = Self::redirect_target_memo_key(redirect);
        if let Some(hit) = self.redirect_target_memo.borrow().get(&key) {
            return hit.clone();
        }
        // An inert stdout operand has no IFS, brace, glob or transport
        // work. Keep the same per-command memo entry for later walks
        // and synthesized mirrors (GNU redir.c:932, :949).
        if super::command_execute::is_literal_stdout_redirect(redirect) {
            let literal = redirect.target.clone();
            self.redirect_target_memo
                .borrow_mut()
                .insert(key, literal.clone());
            return literal;
        }
        // rubash#3089: expand through the SAME IFS marking the argument
        // pipeline applies (command_prepare.rs expand_command_word):
        // GNU's walk CTLESC-protects quoted characters as it goes
        // (subst.c:4773 quote_string, via subst.c:11862 add_quoted_string),
        // so word_list_split (subst.c:12397) never splits inside a quoted
        // segment, while an unquoted expansion result splits on the live
        // IFS. The cooked redirect word has lost its quote positions, so
        // without the marking pass the ambiguity gate had only the joined
        // String and misread a quoted segment's space as a field split
        // whenever an unquoted suffix expansion stood next to it
        // (`> 'a b c'$(printf '')` reported ambiguous; GNU creates the
        // file). The marked expansion runs ONCE (side effects still run
        // exactly once); the field count the splitter reports on the
        // marked form rides the memo (below) as the gate's verdict, and
        // a trusted single field IS the filename (below).
        //
        // The verdict is trusted under either of two conditions. (a)
        // mark_quoted_ifs_from_raw_checked reports that its raw-to-cooked
        // simulation succeeded (`quoted_simulation_ok`): every quoted IFS
        // character and quoted expansion site in the word received its
        // protection marker, so the splitter saw quoted whitespace as data
        // (rubash#3263: checking for `IFS_GLUE` / `ANSI_C_IFS_GUARD` in
        // `marked_expanded` is not sound because `mark_literal_ifs_chars`
        // places `IFS_GLUE` on literal non-whitespace IFS chars even when
        // the quoted-IFS simulation bails out, leaving quoted IFS
        // whitespace unprotected). (b) The raw word carries nothing whose
        // protection depends on mark_quoted_ifs_from_raw's simulation
        // (raw_word_has_simulation_dependent_ifs): that pass protects
        // exactly the quoted IFS characters and the quoted expansion
        // sites it records, and only when its simulation reproduces the
        // cooked word — but when the raw word contains neither, a
        // simulation bail cannot leave an IFS character unprotected
        // (literal non-whitespace IFS characters are glued by
        // mark_literal_ifs_chars either way, and decoded/escaped blanks
        // ride their guard pairs), so the count is sound even when the
        // simulation bails. Every other shape keeps the textual gate's
        // behavior.
        let raw = redirect.target_metadata.raw.as_str();
        // rubash#4891: GNU redir.c:902-912 suppresses field splitting on
        // redirect operands in non-interactive POSIX mode (W_NOSPLIT), so
        // bypass the IFS-marking/splitting path when `posix_nosplit` holds
        // (matching `redirect_operand_ambiguous` and `posix_noglob`).
        let posix_nosplit = self.posix_mode_enabled() && !self.invocation_interactive();
        let needs_ifs_marking = !posix_nosplit
            && !redirect.target.starts_with(STORAGE_WORD_PREFIX)
            && !redirect
                .target
                .starts_with(crate::executor::markers::QUOTED_WORD_PREFIX)
            && (super::command_words::raw_word_has_unquoted_parameter_expansion(raw)
                || super::execution_misc::word_has_unquoted_command_substitution(raw));
        let mut field_count: Option<usize> = None;
        let mut zero_field_ambiguous = false;
        let segment_fields = if !raw.is_empty()
            && !redirect.target.starts_with(STORAGE_WORD_PREFIX)
            && !redirect
                .target
                .starts_with(crate::executor::markers::QUOTED_WORD_PREFIX)
        {
            self.quoted_positional_at_word_values_readonly_with_raw(raw)
        } else {
            None
        };
        let expanded = if let Some(fields) = segment_fields {
            // rubash#4276 (b): GNU redir.c:298 redirection_expand runs the
            // same word-list pipeline as command arguments (`subst.c:12590
            // expand_words_no_vars`), so quoted/mixed `$*`/`$@`/`${arr[@]}`
            // segments must keep their quote provenance and field count here
            // rather than falling back to cooked `expand_word` (which lost
            // quotes, space-joined `"[$*]"`, and leaked U+E31C).
            field_count = Some(fields.len());
            if fields.is_empty() {
                zero_field_ambiguous = true;
                String::new()
            } else if fields.len() == 1 {
                fields.into_iter().next().unwrap_or_default()
            } else {
                fields.join(" ")
            }
        } else if needs_ifs_marking {
            let ifs = self
                .shell_state
                .env_vars
                .get("IFS")
                .map(String::as_str)
                .unwrap_or(" \t\n");
            let marked = super::command_prepare::mark_literal_ifs_chars(&redirect.target, ifs);
            let (marked, quoted_simulation_ok) =
                super::command_prepare::mark_quoted_ifs_from_raw_checked(
                    raw,
                    &marked,
                    ifs,
                    self.posix_mode_enabled(),
                );
            let marked_expanded = if !raw.is_empty() {
                with_pending_diagnostic_raw(raw, false, || self.expand_word(&marked))
            } else {
                self.expand_word(&marked)
            };
            let split_input =
                crate::executor::markers::ansi_c_ifs_guard_to_ifs_glue(&marked_expanded);
            let ifs_opt = self.shell_state.env_vars.get("IFS").map(String::as_str);
            let fields = if crate::executor::markers::contains_bare_sentinel(
                &split_input,
                crate::executor::markers::QUOTED_NULL_MARKER,
            ) {
                super::command_prepare::field_split_values_with_quoted_nulls(&split_input, ifs_opt)
            } else {
                crate::executor::arrays::field_split_values_with_ifs(&split_input, ifs_opt)
            };
            let mut single_field: Option<String> = None;
            if quoted_simulation_ok || !raw_word_has_simulation_dependent_ifs(raw, ifs) {
                field_count = Some(fields.len());
                if fields.len() == 1 {
                    single_field = fields.into_iter().next();
                }
            }
            match single_field {
                // GNU's operand is the field itself (redir.c:298 takes
                // the one word of the expanded list): the splitter has
                // already consumed the IFS delimiters at the field's
                // edges, so an expansion result's leading/trailing IFS
                // whitespace is gone — the joined carrier-stripped
                // expansion would keep a trailing IFS blank and name a
                // file GNU never opens (`> 'a b'${V}`, V='x ', is the
                // single field `a bx`, not `a bx `).
                Some(field) => field,
                // No trusted single field: the filename stays the
                // joined marked expansion with its protection carriers
                // stripped, exactly as before (multi-field operands are
                // never opened; untrusted and zero-field shapes keep
                // the callers' existing rules).
                None => crate::executor::markers::restore_bare_sentinels(
                    &crate::executor::markers::strip_split_on_spaces_sentinel(
                        &crate::executor::markers::strip_ansi_c_ifs_guard(
                            &marked_expanded.replace(crate::executor::markers::IFS_GLUE, ""),
                        ),
                    ),
                    &[(crate::executor::markers::QUOTED_NULL_MARKER, "")],
                ),
            }
        } else if !redirect.target_metadata.raw.is_empty() {
            let needs_glob_site_marks = !redirect.target.starts_with(STORAGE_WORD_PREFIX)
                && !redirect
                    .target
                    .starts_with(crate::executor::markers::QUOTED_WORD_PREFIX)
                && raw.contains(['\'', '"', '\\'])
                && !super::command_prepare::raw_word_suppresses_pathname_expansion(
                    Some(raw),
                    Some(&redirect.target_metadata),
                );
            let marked;
            let expand_input = if needs_glob_site_marks {
                marked = super::command_prepare::mark_quoted_ifs_from_raw(
                    raw,
                    &redirect.target,
                    "",
                    self.posix_mode_enabled(),
                );
                marked.as_str()
            } else {
                redirect.target.as_str()
            };
            let expanded =
                with_pending_diagnostic_raw(&redirect.target_metadata.raw, false, || {
                    self.expand_word(expand_input)
                });
            if needs_glob_site_marks {
                crate::executor::markers::restore_bare_sentinels(
                    &expanded,
                    &[(crate::executor::markers::QUOTED_NULL_MARKER, "")],
                )
            } else {
                expanded
            }
        } else {
            self.expand_word(&redirect.target)
        };
        // GNU redir.c:905 do_redirection_internal resolves every file-redirect
        // operand through redirection_expand (redir.c:298), which runs the
        // full word-list pipeline (expand_words_no_vars): brace expansion,
        // the word expansion, then pathname expansion. Heredoc/herestring
        // operands do NOT (redir.c:396-397 heredoc_expand uses
        // expand_string_to_string — single string, no field list, no glob).
        let (expanded, single_glob_match, field_verdict) = self.expand_redirect_operand_fields(
            redirect,
            expanded,
            field_count,
            zero_field_ambiguous,
        );
        // The lexer's fully-quoted-word role marker (lexer/word.rs, the
        // STORAGE_WORD_PREFIX sentinel for words that are wholly quoted and
        // contain ${..}) is word-LEVEL role information — GNU's
        // redirection_expand output is a field list and never carries a
        // counterpart. Leaving it in the expanded operand corrupted dup-word
        // classification (`<&"${X[0]}"` with X set-empty classified as a
        // non-digit word instead of an anchored empty field) and leaked the
        // 0x1d byte into diagnostics (issue #518). A user-typed 0x1d byte is
        // pair-encoded at the lexer boundary, so a bare leading marker here
        // is always the role sentinel, never data.
        let expanded = match expanded.strip_prefix('&') {
            Some(rest) => {
                let rest = rest.strip_prefix(STORAGE_WORD_PREFIX).unwrap_or(rest);
                format!("&{rest}")
            }
            None => expanded
                .strip_prefix(STORAGE_WORD_PREFIX)
                .map(str::to_string)
                .unwrap_or(expanded),
        };
        self.redirect_target_memo
            .borrow_mut()
            .insert(key.clone(), expanded.clone());
        if single_glob_match {
            self.redirect_target_single_glob_match
                .borrow_mut()
                .insert(key);
        }
        // rubash#3089: record the field verdict under derived memo keys
        // (same span and clearing as the target memo itself). Only the
        // literal outcomes of expand_redirect_operand_fields carry one;
        // glob, brace and failglob outcomes leave the gate to its
        // existing facts, exactly like the single-glob set.
        if let Some(single) = field_verdict {
            self.redirect_target_memo.borrow_mut().insert(
                Self::redirect_target_field_memo_key(redirect, single),
                String::new(),
            );
        }
        expanded
    }
}

mod memo_and_fields;
