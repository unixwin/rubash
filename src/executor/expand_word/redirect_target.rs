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
            with_pending_diagnostic_raw(&redirect.target_metadata.raw, false, || {
                self.expand_word(&redirect.target)
            })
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

    /// The memo key shared by `redirect_target_memo` and
    /// `redirect_target_single_glob_match`: one entry per redirect node
    /// per command execution span.
    pub(in crate::executor) fn redirect_target_memo_key(
        redirect: &crate::parser::Redirect,
    ) -> String {
        // rubash#4660: a synthesized fd-2 mirror (`> word 2>&1`, `&> word`,
        // `&>> word`) shares its source redirect's memo key so the target word
        // is expanded once rather than twice.
        let mut key = String::new();
        Self::push_redirect_target_memo_key(&mut key, redirect);
        key
    }

    /// Appends the memo key of `redirect_target_memo_key` to `key`,
    /// byte-for-byte the old `format!("{kind:?}\x1f{operator}\x1f{fd:?}\x1f{target}")`
    /// spelling (pinned by `memo_key_builder_matches_format_spelling`),
    /// without the `core::fmt` machinery: the key is rebuilt on every
    /// memo probe, several times per redirect per command.
    fn push_redirect_target_memo_key(key: &mut String, redirect: &crate::parser::Redirect) {
        let (kind, operator, fd) = match &redirect.memo_source {
            Some((kind, operator, fd)) => (kind, operator.as_str(), *fd),
            None => (&redirect.kind, redirect.operator.as_str(), redirect.fd),
        };
        let kind = kind.debug_name();
        key.reserve(kind.len() + operator.len() + redirect.target.len() + 20);
        key.push_str(kind);
        key.push('\x1f');
        key.push_str(operator);
        key.push('\x1f');
        match fd {
            Some(fd) => {
                key.push_str("Some(");
                // u32 Display without fmt: at most 10 digits.
                let mut digits = [0u8; 10];
                let mut n = fd;
                let mut at = digits.len();
                loop {
                    at -= 1;
                    digits[at] = b'0' + (n % 10) as u8;
                    n /= 10;
                    if n == 0 {
                        break;
                    }
                }
                // ASCII digits are always valid UTF-8.
                key.push_str(std::str::from_utf8(&digits[at..]).unwrap_or("0"));
                key.push(')');
            }
            None => key.push_str("None"),
        }
        key.push('\x1f');
        key.push_str(&redirect.target);
    }

    /// True when this redirect's expansion resolved through pathname
    /// expansion to exactly one match (see
    /// `expand_redirect_operand_fields`): one field by the
    /// redir.c:298/subst.c:12602 count, whatever whitespace its name
    /// contains. Consulted by the ambiguity gates; false when the target
    /// was never expanded through that arm (procsub carrier, memo state
    /// from another span) and the caller falls back to the textual gate.
    pub(in crate::executor) fn redirect_target_resolved_single_glob_match(
        &self,
        redirect: &crate::parser::Redirect,
    ) -> bool {
        self.redirect_target_single_glob_match
            .borrow()
            .contains(&Self::redirect_target_memo_key(redirect))
    }

    /// The derived memo key for a redirect target's field verdict
    /// (rubash#3089): prefixed so it can never collide with a plain
    /// target-memo key, which always begins with the Debug form of the
    /// redirect kind.
    fn redirect_target_field_memo_key(redirect: &crate::parser::Redirect, single: bool) -> String {
        let mut key = String::new();
        key.push_str(if single {
            "field-single\x1f"
        } else {
            "field-multi\x1f"
        });
        Self::push_redirect_target_memo_key(&mut key, redirect);
        key
    }

    /// True when this redirect's IFS-marked expansion field-split into
    /// exactly one field (see expand_redirect_target): one field by the
    /// redir.c:298/subst.c:12397 count, so a quoted segment's whitespace
    /// is filename data, not a split (rubash#3089). False when no
    /// verdict was recorded (glob/brace outcomes, unmarkable words,
    /// another span) and the caller falls back to its existing facts.
    pub(in crate::executor) fn redirect_target_resolved_single_field(
        &self,
        redirect: &crate::parser::Redirect,
    ) -> bool {
        self.redirect_target_memo
            .borrow()
            .contains_key(&Self::redirect_target_field_memo_key(redirect, true))
    }

    /// True when this redirect's IFS-marked expansion field-split into
    /// more than one field (rubash#3089): the AMBIGUOUS_REDIRECT
    /// condition even when the joined target carries no whitespace of
    /// its own (a split on a non-whitespace IFS character). Same
    /// fallback contract as the single-field verdict.
    pub(in crate::executor) fn redirect_target_resolved_multi_field(
        &self,
        redirect: &crate::parser::Redirect,
    ) -> bool {
        self.redirect_target_memo
            .borrow()
            .contains_key(&Self::redirect_target_field_memo_key(redirect, false))
    }

    /// Record the byte spelling of a redirect target's literal
    /// outcome (see `redirect_target_transport_spellings`): the
    /// spelling is computed HERE, from the pre-literal expansion,
    /// because the folded target string alone cannot tell a byte char
    /// (e.g. U+009C for byte 0x9C) from a genuine char of the same
    /// code point (rubash#3218). The word-position decode below
    /// mirrors redirect_operand_literal's own pre-fold steps, so the
    /// spelling describes exactly the literal it is keyed by. The
    /// record is stored under BOTH the folded literal (for consumers
    /// that only have the string) and the redirect node (for the
    /// redirect walks): two redirects in one command can fold to the
    /// same string with different transport verdicts, and both
    /// expansions are recorded before either open runs, so only the
    /// node key can give each open its own redirect's spelling
    /// (rubash#3218 face 2). (rubash#3104 p23, rubash#3218)
    fn note_redirect_target_transport(
        &self,
        redirect: &crate::parser::Redirect,
        literal: &str,
        expanded: &str,
    ) {
        if !crate::executor::markers::contains_decodable_transport(expanded) {
            return;
        }
        // The `>&`/`<&` stored operand carries a synthetic leading `&`
        // (parser/redirections.rs redirect_target /
        // input_redirect_target) that is operator syntax, never
        // filename content — GNU redir.c:832-838 opens `word` for
        // `>&word`. The recorded spelling is the filename's bytes,
        // so the `&` comes off before decoding; every `&`-stripping
        // consumer (and the node-aware opens) then resolves the same
        // name GNU opens. A literal `&` inside the word survives:
        // `>&"&$a"` stores `&&...` and loses only the synthetic one.
        let expanded = match redirect.kind {
            crate::parser::RedirectKind::DuplicateInput
            | crate::parser::RedirectKind::DuplicateOutput
            | crate::parser::RedirectKind::CloseInput
            | crate::parser::RedirectKind::CloseOutput => {
                expanded.strip_prefix('&').unwrap_or(expanded)
            }
            _ => expanded,
        };
        let decoded = redirect_operand_pre_fold_dequoted(expanded);
        let spelling =
            crate::executor::substitution_metadata::transport_name_spelling_bytes(&decoded);
        self.redirect_target_transport_spellings
            .borrow_mut()
            .insert(literal.to_string(), spelling.clone());
        self.redirect_target_node_spellings
            .borrow_mut()
            .insert(Self::redirect_target_memo_key(redirect), spelling);
    }

    /// GNU redir.c:298 redirection_expand → subst.c:12590
    /// expand_words_no_vars: a file-redirect operand goes through the same
    /// word-list pipeline as command arguments — brace expansion first (on
    /// the quoted raw word: braces.c find_first_valid_brace skips quoted
    /// spans, so `> "li{teral"` keeps its literal braces), then pathname
    /// expansion (glob_expand_word_list). A word list of zero or more than
    /// one field is the AMBIGUOUS_REDIRECT condition (redir.c:325-333
    /// returns NULL; redir.c:911-912 reports). The carrier here is a single
    /// String, so multiple fields are joined with ' ' — the representation
    /// field-split `$var` operands already use — and the ambiguity gate
    /// (`redirect_target_is_ambiguous`) recognizes them through the raw
    /// word's unquoted expansion introducers.
    ///
    /// The returned bool is the field-count fact the gate cannot recover
    /// from the joined String: true only when pathname expansion resolved
    /// to exactly one match. GNU redir.c:298 redirection_expand returns
    /// NULL exactly when the expanded word list has zero or more than one
    /// field, and subst.c:12602 glob_expand_word_list makes one list entry
    /// per match without word-splitting the matches — so one match is one
    /// field even when its name contains whitespace (rubash#1769). Every
    /// other arm returns false and leaves the gate's existing behavior
    /// untouched (an unquoted `$var` that word-splits stays ambiguous).
    ///
    /// The third return is the rubash#3089 field verdict derived from
    /// `field_count` (the IFS-marked expansion's split count, computed by
    /// expand_redirect_target): `Some(true)` for exactly one field,
    /// `Some(false)` for more than one, `None` when this call's outcome
    /// is not the marked expansion's literal word — glob matches are
    /// judged by the single-glob fact and the textual gate, brace
    /// alternatives by their own join, a brace-rewritten single branch
    /// by its re-expansion (the marked count described the un-rewritten
    /// word), and a zero-field count by the callers' anchored-empty
    /// rules — so those arms all report `None` and keep prior behavior.
    fn expand_redirect_operand_fields(
        &self,
        redirect: &crate::parser::Redirect,
        expanded: String,
        field_count: Option<usize>,
        zero_field_ambiguous: bool,
    ) -> (String, bool, Option<bool>) {
        use crate::parser::RedirectKind;
        if matches!(
            redirect.kind,
            RedirectKind::HereDoc | RedirectKind::HereString
        ) {
            return (expanded, false, None);
        }
        let raw = redirect.target_metadata.raw.as_str();
        // Pathname expansion obeys quoting exactly like an argument word
        // (pathexp.c unquoted_glob_pattern_p): a glob metachar inside
        // quotes is literal data (`> "a?b"` creates that literal file,
        // never a match). GNU redir.c:902-912 (do_redirection_internal)
        // additionally sets W_NOGLOB on the redirectee when
        // `posixly_correct && interactive_shell == 0': in POSIX mode a
        // non-interactive shell performs NO filename expansion on redirect
        // operands, even one that would expand to a single filename
        // (redir.tests 178-184: `set -o posix; cat < redir1.*' fails with
        // redir1.*: No such file or directory).
        let posix_noglob = self.posix_mode_enabled() && !self.invocation_interactive();
        let suppress_glob = posix_noglob
            || super::command_prepare::raw_word_suppresses_pathname_expansion(
                Some(raw),
                Some(&redirect.target_metadata),
            );
        let branches = if self.is_brace_expand_enabled() {
            super::command_prepare::expand_braces_with_optional_raw(&redirect.target, Some(raw))
        } else {
            vec![redirect.target.clone()]
        };
        if branches.len() > 1 {
            // Each brace alternative is one field of the operand word list;
            // more than one alternative is already the ambiguous condition
            // (`> a{b,c}` -> `ab ac`), so join for the gate exactly like a
            // field-split expansion.
            return (
                branches
                    .iter()
                    .map(|branch| self.expand_word(branch))
                    .collect::<Vec<_>>()
                    .join(" "),
                false,
                None,
            );
        }
        // A single branch that the brace machinery rewrote (`> out{1..1}`
        // -> `out1`) replaces the operand for the rest of the pipeline;
        // an unchanged word keeps the already-expanded string so word
        // substitution side effects still run exactly once. The marked
        // field count described the UN-rewritten word, so a rewritten
        // branch drops the verdict (conservative: the textual gate keeps
        // its prior say for those shapes).
        let branch_rewritten = branches.len() == 1 && branches[0] != redirect.target;
        let expanded = if branch_rewritten {
            self.expand_word(&branches[0])
        } else {
            expanded
        };
        let field_verdict = if branch_rewritten {
            None
        } else {
            match field_count {
                Some(0) if zero_field_ambiguous => Some(false),
                Some(1) => Some(true),
                Some(n) if n > 1 => Some(false),
                _ => None,
            }
        };
        // The operand becomes a FILENAME -- a value boundary: drop the
        // ANSI_C_IFS_GUARD pairs (decoded `$'...'` blanks) here, or the
        // guard byte reaches the ambiguity gate and the open() call
        // (rubash#379: `> $'out tab1.txt'` must write that literal name).
        // E400-aware: user U+E401 data (E400 E401) must survive (rubash#735).
        // IFS_GLUE pairs ride the same boundary: protect_ifs_field_chars
        // marks the IFS whitespace of a double-quoted `${var op word}`
        // result (parameter_words.rs unescape_parameter_operator_result,
        // subst.c:2673-2678) so word-list splitting keeps it glued, but a
        // redirect operand that reaches this point is already a single
        // field — the pair decodes to the literal character
        // (`> "g${W:-h i}"` opens `gh i`, not a name carrying \x1c;
        // rubash#4004). SPLIT_ON_SPACES_SENTINEL (U+E31C) is likewise a
        // word-level split directive and must never reach filenames
        // (rubash#4276).
        let expanded = crate::executor::markers::restore_bare_sentinels(
            &crate::executor::markers::strip_split_on_spaces_sentinel(
                &crate::executor::markers::strip_ansi_c_ifs_guard(
                    &crate::executor::command_substitution_values::decode_protected_ifs_chars(
                        &expanded,
                    ),
                ),
            ),
            &[(crate::executor::markers::QUOTED_NULL_MARKER, "")],
        );
        if suppress_glob {
            // GNU subst.c:12683-12688 (expand_words_no_vars else-branch): a
            // word that does not glob is still DEQUOTED before it becomes
            // the literal filename.
            let literal = redirect_operand_literal(&expanded);
            self.note_redirect_target_transport(redirect, &literal, &expanded);
            return (literal, false, field_verdict);
        }
        let glob_pattern =
            glob::source_literal_glob_pattern(raw).unwrap_or_else(|| expanded.clone());
        // The open-fd list only feeds `/dev/fd` style matching; a word
        // that cannot be a pattern is rejected before reading it, so
        // don't walk the whole fd table for it.
        let open_fds = if glob::pathname_word_may_glob(&glob_pattern) {
            self.open_fds()
        } else {
            Vec::new()
        };
        match glob::pathname_expand_word(
            &glob_pattern,
            &self.shell_state.env_vars,
            &self.shell_state.cwd,
            &open_fds,
        ) {
            // Multiple matches are multiple fields (`> $multi` where the
            // value globs to two files, or a literal `> amb*` with two
            // matches): joined for the ambiguity gate, GNU reports
            // AMBIGUOUS_REDIRECT and opens nothing.
            glob::PathnameExpansion::Matches(matches) if matches.len() > 1 => {
                (matches.join(" "), false, None)
            }
            // A single match is the resolved filename GNU opens
            // (`> amb1*` with one match opens amb1); an empty match list
            // (nullglob) is the zero-field ambiguous condition carried as
            // the empty string the gate already reports. Only this arm
            // reports a field count of one: the match is one field even
            // when its name contains whitespace (rubash#1769).
            glob::PathnameExpansion::Matches(matches) => {
                let single = matches.len() == 1;
                (matches.into_iter().next().unwrap_or_default(), single, None)
            }
            // NoMatch keeps the literal pattern (nullglob off, glob.c
            // returns the pattern itself) — DEQUOTED, because GNU replaces
            // the no-match word with dequote_string's output before
            // reusing it as the literal (subst.c:12645-12649: the word is
            // dequoted "in case we have to use it", then kept unchanged at
            // subst.c:12676). Rubash's expansion carries the quoting
            // protection in-band (markers.rs CTLESC / word-position data
            // carriers), so the retained literal must decode them at this
            // boundary — a `>"@(zz)q"` target opens `@(zz)q`, not a name
            // led by the CTLESC byte \x11 (rubash#424: Windows open()
            // failed ERROR_INVALID_NAME on the carrier byte).
            glob::PathnameExpansion::NoMatch => {
                let literal = redirect_operand_literal(&expanded);
                self.note_redirect_target_transport(redirect, &literal, &expanded);
                (literal, false, field_verdict)
            }
            // GNU subst.c:12663-12668 (fail_glob_expansion): report_error
            // `no match: WORD' (the dequoted word) and exp_jump_to_
            // top_level(DISCARD) — the redirection NEVER opens and the
            // command list aborts with status 1. The diagnostic prints
            // here, exactly once per expansion (expand_redirect_target's
            // memo); the flag aborts the command at the first expansion
            // site (redirect gate / compound binding), mirroring the
            // argument-word failglob port (command_prepare.rs).
            glob::PathnameExpansion::Fail(pattern) => {
                // The diagnostic names the operand being finalized as
                // a filename, so its E400 pairs fold like the literal
                // outcomes above (rubash#3040).
                let pattern =
                    crate::executor::substitution_metadata::fold_literal_char_escapes(&pattern);
                // GNU performs ONE do_redirections per command, so the
                // word expands (and reports) exactly once. Rubash's
                // multi-phase redirect pipeline can expand the same operand
                // again (splice pass, null-command pass); `seen' collapses
                // the repeat report — every consumer of the abort clears
                // both latches, so the NEXT command occurrence reports
                // again (`echo x >p; echo y >p' prints twice, like GNU).
                if !self.shell_state.redirect_failglob_seen.get() {
                    eprintln!("{}no match: {pattern}", self.diagnostic_prefix());
                }
                self.shell_state.redirect_failglob_error.set(true);
                self.shell_state.redirect_failglob_seen.set(true);
                (pattern, false, None)
            }
        }
    }
}

#[cfg(test)]
mod memo_key_builder_tests {
    use crate::executor::Executor;
    use crate::parser::{Redirect, RedirectKind, WordMetadata};

    fn entry(kind: RedirectKind, operator: &str, fd: Option<u32>, target: &str) -> Redirect {
        Redirect {
            kind,
            fd,
            fd_var: None,
            operator: operator.to_string(),
            operator_metadata: Box::new(WordMetadata::literal(0, String::new(), String::new())),
            target: target.to_string(),
            target_metadata: Box::new(WordMetadata::literal(0, String::new(), String::new())),
            target_start_position: None,
            append: false,
            clobber: false,
            memo_source: None,
        }
    }

    /// The pre-builder spelling, kept verbatim as the oracle.
    fn legacy_key(redirect: &Redirect) -> String {
        let (kind, operator, fd) = match &redirect.memo_source {
            Some((kind, operator, fd)) => (kind, operator.as_str(), *fd),
            None => (&redirect.kind, redirect.operator.as_str(), redirect.fd),
        };
        format!("{kind:?}\x1f{operator}\x1f{fd:?}\x1f{}", redirect.target)
    }

    #[test]
    fn memo_key_builder_matches_format_spelling() {
        let fds = [
            None,
            Some(0),
            Some(1),
            Some(9),
            Some(10),
            Some(255),
            Some(u32::MAX),
        ];
        let kinds = [
            RedirectKind::Input,
            RedirectKind::Output,
            RedirectKind::Append,
            RedirectKind::ReadWrite,
            RedirectKind::DuplicateInput,
            RedirectKind::DuplicateOutput,
            RedirectKind::CloseInput,
            RedirectKind::CloseOutput,
            RedirectKind::ClobberOutput,
            RedirectKind::CombinedOutput,
            RedirectKind::CombinedAppend,
            RedirectKind::HereString,
            RedirectKind::HereDoc,
            RedirectKind::Unknown,
        ];
        for kind in kinds {
            for fd in fds {
                for (operator, target) in [
                    (">", "/dev/null"),
                    ("2>&1", ""),
                    ("&>", "f\x1fg"),
                    ("<<<", "$x ${y}"),
                    ("", "ünïcode"),
                ] {
                    let plain = entry(kind.clone(), operator, fd, target);
                    assert_eq!(
                        Executor::redirect_target_memo_key(&plain),
                        legacy_key(&plain)
                    );
                    assert_eq!(
                        Executor::redirect_target_field_memo_key(&plain, true),
                        format!("field-single\x1f{}", legacy_key(&plain))
                    );
                    assert_eq!(
                        Executor::redirect_target_field_memo_key(&plain, false),
                        format!("field-multi\x1f{}", legacy_key(&plain))
                    );
                    let mut mirror = plain.clone();
                    mirror.memo_source = Some((RedirectKind::Output, ">".to_string(), fd));
                    assert_eq!(
                        Executor::redirect_target_memo_key(&mirror),
                        legacy_key(&mirror)
                    );
                }
            }
        }
    }
}
