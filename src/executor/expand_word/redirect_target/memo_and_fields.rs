use super::*;

impl Executor {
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
    pub(super) fn redirect_target_field_memo_key(
        redirect: &crate::parser::Redirect,
        single: bool,
    ) -> String {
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
    pub(super) fn expand_redirect_operand_fields(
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
