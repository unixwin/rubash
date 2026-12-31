use super::*;

impl Executor {
    pub(in crate::executor) fn reject_invalid_redirects(
        &mut self,
        cmd: &CommandNode,
        settle_superseded_net_outputs: bool,
        undoable_walk: bool,
    ) -> Result<Option<RedirectRejection>, ExecuteError> {
        self.reject_invalid_redirects_with_options(
            cmd,
            settle_superseded_net_outputs,
            undoable_walk,
            true,
        )
    }

    pub(in crate::executor) fn reject_invalid_redirects_with_options(
        &mut self,
        cmd: &CommandNode,
        settle_superseded_net_outputs: bool,
        undoable_walk: bool,
        probe_readwrite_open: bool,
    ) -> Result<Option<RedirectRejection>, ExecuteError> {
        // rubash#3828: this gate is an early redirect walk of the
        // command — retire pending preopened handles an earlier
        // command left behind, so a leftover can never bind this
        // command's list. Consumers verify the recorded target, so
        // an early retire can only cost a re-open, never a wrong
        // bind.
        // rubash#3875: the retirement is scoped by the channel's
        // generation (Executor::preopened_generation), not a blanket
        // clear: this command's own preparatory walks — a compound
        // prepare phase, a pipeline admission probe, a procsub
        // materialization — park their opens BEFORE this gate runs
        // and the bind walks after it must adopt those handles (a
        // re-open by path fails EACCES on a target the first open
        // created without owner-write, umask masking 0200). Those
        // walks all run inside the current generation, so only
        // handles stamped by an OLDER generation retire here; a
        // pipeline stage subshell's transferred entries (re-keyed,
        // stamped by the transfer) are additionally exempted once
        // via the one-shot flag, consumed here.
        if !self.preopened_pending_preserved_once.replace(false) {
            let generation = self.preopened_generation.get();
            self.pending_preopened_redirects
                .borrow_mut()
                .retain(|_, (_, _, parked_generation)| *parked_generation == generation);
        }
        let candidates = Self::redirect_gate_candidates(cmd);

        // GNU applies the list left to right (redir.c:246 do_redirections
        // for-loop); a dup only sees fds opened by redirects BEFORE it
        // (`cmd <&7 7<f` still fails — GNU opens in order). fd_table
        // carries the ambient state; `opened` overlays the fds this
        // command's earlier redirects opened/closed/duped for the scan.
        let mut opened: HashMap<u32, bool> = HashMap::new();
        // rubash#2316: the endpoint class each fd is bound to by the
        // entries BEFORE the current one in this list — true when that
        // binding is a connected socket. It overlays `opened` the same
        // way `opened` overlays the ambient table: every entry that
        // binds an fd records the class of what it bound (a net open
        // records socket; a file/text/heredoc bind records non-socket;
        // a dup records its source's class as resolved at the dup's
        // own position). The /dev/fd spelling judgment below reads
        // the endpoint the ordered walk would open AT the spelling's
        // position — GNU's single walk (redir.c:237) opens the
        // at-position binding, so a source rebound earlier in the
        // list is judged by its list binding, not the ambient table.
        let mut opened_socket: HashMap<u32, bool> = HashMap::new();
        // rubash#2281: how many of fd_var_pending_closes the scan has
        // folded into `opened` so far (the records are stored in walk
        // order; see the fold at the top of the candidate loop).
        let mut folded_closes = 0usize;
        // Filesystem paths targeted by an earlier output or read-write
        // redirect in this same list. A later `< path` probe must not
        // reject ENOENT before the earlier entry creates the file.
        let mut earlier_creating_targets: std::collections::HashSet<std::path::PathBuf> =
            std::collections::HashSet::new();

        // rubash#2098: for each candidate, whether a LATER candidate
        // also supplies fd 0 (the fd0_stdin_redirect_winner predicate:
        // fd 0 with an input-supplying kind). GNU's ordered walk opens
        // EVERY fd-0 redirect — a superseded entry's descriptor is
        // replaced by the winner's dup2, but its open already ran. The
        // #1950 winner-probe design validates net targets without
        // connecting and lets only the winner's bind connect, so a
        // losing net entry's open must be settled in this gate — the
        // one walk every funnel passes exactly once — while the winner
        // stays probe-pure (its bind performs the single connect).
        //
        // rubash#2121 generalizes the scan behind both settlements:
        // every candidate's BOUND fds (the redirector side its apply
        // binds — combined forms bind 1+2, every other file/dup/close
        // form its single redirector, a {var} form a fresh descriptor
        // that supersedes nothing) accumulate over the later
        // candidates into one map, and "fully superseded" is judged
        // against it. The fd-0 supplier set is the fd-0 slice of that
        // map; it also counts an output form spelled onto fd 0
        // (`0> file` binds fd 0 exactly like an input form does in
        // do_redirections), which the #2098 kind list missed.
        //
        // Only REAL list entries count as later binders. The mirror
        // fields appended after `cmd.redirects` are projections OF
        // those entries, not list members: a combined entry projects
        // to an fd-1 mirror and an fd-2 mirror with distinct semantic
        // keys, so counting mirrors would judge the entry superseded
        // by its own projection and settle a WINNER (an extra connect
        // the flush then repeats). When the list itself is empty the
        // mirrors are the only representation and do form the list.
        let real_redirect_count = cmd.redirects.len();
        // Only a network target needs a suffix query. Build one index on
        // its first query, after expansion. Ordinary redirects never scan
        // ahead or allocate any suffix sets (GNU redir.c:237-261).
        let mut last_binds = None;
        let mut bound_later = |index: usize, fd: u32| {
            last_binds
                .get_or_insert_with(|| last_redirect_binds(&candidates, real_redirect_count))
                .get(&fd)
                .is_some_and(|&last| last > index)
        };

        // rubash#3991: a shadow of the descriptor space the ordered
        // walk evolves (see FdWalkSpace in trap_exec.rs), advanced
        // one entry behind the scan. GNU's undo saves are real
        // descriptors in the walk's one space (add_undo_redirect,
        // redir.c:1296), so a dup whose source is an earlier entry's
        // save slot is open at its position even though neither the
        // ambient table nor this scan's `opened` overlay has the
        // slot — without the shadow the scan rejected
        // `echo W10 9>o1.txt 1>&10` (after `exec 9>seed.txt`) with
        // EBADF for a descriptor GNU's walk holds open. The previous
        // fixed entry's saves are registered at the top of the next
        // candidate (fd_walk_register_saves), after that candidate's
        // pending-close fold and before any of its checks — the
        // deferral mirrors this gate's own discipline (an entry's
        // effects are recorded only after its checks pass) and the
        // applier's position (a save is visible to every later
        // entry, never to its own entry's checks). Only real list
        // entries advance the shadow; the mirror fields appended
        // after cmd.redirects are projections of entries the shadow
        // already passed (when the list itself is empty, the
        // mirrors ARE the list and do advance it).
        let mut gate_walk = super::trap_exec::FdWalkSpace::new();
        let mut gate_occupied: std::collections::HashSet<u32> = std::collections::HashSet::new();
        let mut prev_fixed: Option<(usize, &Redirect)> = None;

        for (index, redirect) in candidates.iter().enumerate() {
            // rubash#2281: fold this command's recorded {var} closes
            // into the scan at their walk positions. The applier only
            // RECORDED a `{v}<&-` close (rubash#2272); without the
            // fold the entry is invisible here (the fd_var non-dup arm
            // below skips it), so a later dup of the closed descriptor
            // validated against the still-open ambient table entry —
            // `cmd {v}<&- {w}<&9` (v=9) delivered a dup GNU rejects
            // with EBADF (redir.c:237: the walk's close at position p
            // poisons every source check after p). Each record folds
            // exactly once, at the first candidate past its position,
            // so a same-list rebind of the descriptor after the close
            // still wins for later entries. The generation stamp
            // confines the fold to the records of THIS command's
            // applier run.
            if self.fd_var_pending_close_generation == self.fd_var_close_generation {
                while folded_closes < self.fd_var_pending_closes.len()
                    && self.fd_var_pending_closes[folded_closes].0 < index
                {
                    let closed_fd = self.fd_var_pending_closes[folded_closes].1;
                    opened.insert(closed_fd, false);
                    opened_socket.insert(closed_fd, false);
                    gate_walk.insert(closed_fd, super::trap_exec::FdWalkBinding::Closed);
                    folded_closes += 1;
                }
            }
            // rubash#3991: register the previous fixed entry's undo
            // saves into the scan (see the shadow's declaration
            // above): each save slot joins the open set, carrying
            // the endpoint class of the descriptor the save copies.
            if let Some((prev_index, prev)) = prev_fixed.take() {
                let saves = if undoable_walk {
                    let Some(saves) =
                        self.try_fd_walk_register_saves(&mut gate_walk, prev, &gate_occupied)
                    else {
                        let prev_target = self.expand_redirect_target(prev);
                        let err_name = self.undo_save_error_target_name(prev, &prev_target);
                        let mut stderr = Vec::new();
                        writeln!(
                            &mut stderr,
                            "{}redirection error: cannot duplicate fd: Too many open files",
                            self.script_name_prefix()
                        )?;
                        writeln!(
                            &mut stderr,
                            "{}{err_name}: Too many open files",
                            self.compound_redirect_error_prefix(cmd)
                        )?;
                        self.write_redirect_diagnostic_at(cmd, prev_index, &stderr)?;
                        self.exit_code = 1;
                        return Ok(Some(RedirectRejection::Command));
                    };
                    saves
                } else {
                    self.fd_walk_register_saves(&mut gate_walk, prev, &gate_occupied)
                };
                for (slot, source) in saves {
                    gate_occupied.insert(slot);
                    opened.insert(slot, true);
                    let socket = scan_endpoint_is_socket(self, source, &opened_socket);
                    opened_socket.insert(slot, socket);
                }
                self.fd_walk_record_fixed_entry(&mut gate_walk, prev);
            }
            if (index < real_redirect_count || real_redirect_count == 0)
                && redirect.fd_var.is_none()
            {
                if let Some(fd) = redirect.fd {
                    gate_occupied.insert(fd);
                }
                prev_fixed = Some((index, redirect));
            }
            if matches!(redirect.kind, crate::parser::RedirectKind::HereString) {
                // rubash#2292: a here-string DOES bind its redirector
                // for the ordered-effects scan — GNU stages the body
                // on a real descriptor at this list position
                // (here_document_to_fd, redir.c:423, reached for
                // r_reading_string at redir.c:1072), so a later
                // `<&N` dup in the same list copies it. The entry
                // otherwise needs no gate checks and keeps its skip.
                opened.insert(redirect.fd.unwrap_or(0), true);
                opened_socket.insert(redirect.fd.unwrap_or(0), false);
                continue;
            }
            // GNU redir.c:298 redirection_expand -> expand_words_no_vars:
            // the redirect word's expansion carries the nounset check, and
            // it fires when THAT redirect applies — before its own open and
            // before any later redirect (so the diagnostic routes through
            // the fd 2 bindings applied so far, like issue #250). The
            // report names the BARE variable (`nope: unbound variable`,
            // err_unboundvar without the sigil). The error is a fatal word
            // expansion error whose containment follows where
            // do_redirections runs — the main shell for builtin/function
            // targets, a forked child for external ones — so the walker
            // reports here and hands the fatal class back to the caller
            // (rubash#535).
            if let Some(name) = self.redirect_word_nounset_hit(redirect) {
                let mut stderr = Vec::new();
                // rubash#3406: a redirection_expand failure inside
                // the walk is the same do_redirections moment as
                // reject_redirect_at — same class prefix.
                writeln!(
                    &mut stderr,
                    "{}{name}: unbound variable",
                    self.compound_redirect_error_prefix(cmd)
                )?;
                self.write_redirect_diagnostic_at(cmd, index, &stderr)?;
                self.exit_code = 1;
                return Ok(Some(RedirectRejection::FatalNounset));
            }
            // GNU redir.c:298 redirection_expand -> expand_words_no_vars:
            // `:?`, bad substitution, and `:=` in a redirect word run at
            // the same ordered do_redirections expansion point as nounset
            // (routing diagnostics through earlier fd-2 redirects and
            // containing external-command fatals in the forked child).
            if redirect.kind != crate::parser::RedirectKind::HereDoc {
                let target_word = redirect.target.as_str();
                if !((target_word.starts_with(">(") || target_word.starts_with("<("))
                    && target_word.ends_with(')'))
                {
                    let raw_target = (!redirect.target_metadata.raw.is_empty())
                        .then_some(redirect.target_metadata.raw.as_str());
                    if let Some((name, message, status)) = self
                        .parameter_expansion_error_in_redirect_word_with_raw(
                            target_word,
                            raw_target,
                        )
                    {
                        let mut stderr = Vec::new();
                        writeln!(
                            &mut stderr,
                            "{}{}: {}",
                            self.compound_redirect_error_prefix(cmd),
                            name,
                            message
                        )?;
                        self.write_redirect_diagnostic_at(cmd, index, &stderr)?;
                        self.exit_code = status;
                        if status == Self::FATAL_PARAMETER_EXPANSION_STATUS {
                            return Ok(Some(RedirectRejection::FatalNounset));
                        }
                        return Ok(Some(RedirectRejection::Command));
                    }
                    self.apply_parameter_assignment_expansions_in_word(target_word);
                }
            }
            let was_evalerror_pending = self.evalerror_pending.get();
            let (target, captured_subscript_diags) =
                crate::executor::arithmetic::with_operand_subscript_diag_capture(|| {
                    self.expand_redirect_target(redirect)
                });
            if !captured_subscript_diags.is_empty() {
                let mut stderr = Vec::new();
                for line in &captured_subscript_diags {
                    let _ = writeln!(&mut stderr, "{line}");
                }
                self.write_redirect_diagnostic_at(cmd, index, &stderr)?;
                let nounset = self.shell_state.arithmetic_nounset_error.replace(false);
                self.shell_state.arithmetic_expansion_error.set(false);
                self.shell_state.arithmetic_fatal_error.set(false);
                if nounset {
                    if self.expansion_error_is_interactive_discard() {
                        self.note_unit_expansion_error_discard();
                        self.exit_code = 1;
                        self.command_expansion_failed.set(true);
                        return Err(ExecuteError::ExpansionFailure(1));
                    }
                    self.exit_code = 1;
                    return Ok(Some(RedirectRejection::FatalNounset));
                }
                self.exit_code = 1;
                if self.heredoc_error_command_runs_in_main_shell(cmd) {
                    self.persist_discard_output_redirect_prefix(cmd, index)?;
                    self.command_expansion_failed.set(true);
                    self.evalerror_arith_pending.set(true);
                    if self.posix_mode_enabled() && !self.invocation_interactive() {
                        return Ok(Some(RedirectRejection::ArithFatal));
                    }
                    return Err(ExecuteError::ExpansionFailure(1));
                }
                self.evalerror_pending.set(was_evalerror_pending);
                return Ok(Some(RedirectRejection::Command));
            }
            // GNU subst.c:12663-12668: failglob inside redirection_expand
            // prints `no match: WORD' (done, at the expansion) and DISCARDs
            // the command list with status 1 — the command never runs and
            // nothing opens. This gate is the FIRST expansion site of a
            // simple command's redirect list, so it owns the abort.
            if self.redirect_failglob_aborted() {
                return Err(ExecuteError::ExpansionFailure(1));
            }
            // rubash#4300: an arithmetic error inside this redirect
            // word was already reported at expansion time (see
            // redirect_target_arithmetic_error); GNU redir.c stops
            // there — the failed word never reaches the ambiguity
            // classification below, and the failure is the current
            // command's only (rc=1, the script continues).
            if let Some(verdict) = self.redirect_target_arithmetic_error(redirect) {
                self.exit_code = 1;
                return Ok(Some(verdict));
            }
            let raw_word = redirect
                .target_metadata
                .raw
                .strip_prefix('&')
                .unwrap_or(&redirect.target_metadata.raw);
            let expanded_word = target.strip_prefix('&').unwrap_or(&target);
            let file_open_kind = matches!(
                redirect.kind,
                crate::parser::RedirectKind::Input
                    | crate::parser::RedirectKind::ReadWrite
                    | crate::parser::RedirectKind::Output
                    | crate::parser::RedirectKind::Append
                    | crate::parser::RedirectKind::ClobberOutput
                    | crate::parser::RedirectKind::CombinedOutput
                    | crate::parser::RedirectKind::CombinedAppend
            );
            let is_dup_kind = matches!(
                redirect.kind,
                crate::parser::RedirectKind::DuplicateInput
                    | crate::parser::RedirectKind::DuplicateOutput
            );
            // fd_var ({var}<>) redirects allocate dynamically at apply time
            // (redir.c redir_varassign); only their DUP forms carry
            // gate-visible errors — `{v}>&word` (non-digit word) is
            // AMBIGUOUS_REDIRECT reported under the VARIABLE name
            // (redir.c:137-138: the REDIR_VARASSIGN && error<0 branch uses
            // the redirector word), and `{v}>&N` with N closed is the
            // plain EBADF shape. File-open {var} forms need no gate check —
            // except the RESTRICTED_SHELL one: `{v}> f` is still
            // r_output_direction for WRITE_REDIRECT (command.h:57 takes the
            // direction, not the redirector spelling), so it is refused
            // before the allocation like any other write form.
            if redirect.fd_var.is_some() && !is_dup_kind {
                if is_restricted_write_redirect(&redirect.kind)
                    && crate::builtins::set::shell_option_enabled(
                        &self.shell_state.env_vars,
                        "restricted",
                    )
                {
                    // One per-entry order for every refusal site: ambiguity
                    // (under the variable name, redir.c:137-138) resolves
                    // before the restricted refusal (redir.c:911-919).
                    let stderr = self.restricted_write_entry_diagnostic(redirect)?;
                    self.write_redirect_diagnostic_at(cmd, index, &stderr)?;
                    self.exit_code = 1;
                    return Ok(Some(RedirectRejection::Command));
                }
                continue;
            }
            let default_redirector = if redirect.kind == crate::parser::RedirectKind::DuplicateInput
            {
                0
            } else {
                1
            };
            let redirector = redirect.fd.unwrap_or(default_redirector);

            // ---- validation FIRST: a redirect never invalidates itself
            // (GNU applies the redirector's own dup2 before the move's
            // close, redir.c:1153-1166), so the ordered fd effects of THIS
            // entry are recorded only after its checks pass. ----
            // rubash#1396: `>&-` / `<&-` (CloseOutput/CloseInput) close the
            // fd. Mark it closed in `opened` so a later `2>&1` sees the
            // closed fd and fails with EBADF (GNU redir.c:798-803).
            if matches!(
                redirect.kind,
                crate::parser::RedirectKind::CloseOutput | crate::parser::RedirectKind::CloseInput
            ) {
                opened.insert(redirector, false);
                opened_socket.insert(redirector, false);
                continue;
            }
            if !(file_open_kind || is_dup_kind) {
                // rubash#2292: a heredoc entry DOES bind its
                // redirector for the scan — GNU's here_document_to_fd
                // (redir.c:423) places the body on a real descriptor
                // at this list position and do_redirections dup2's it
                // onto the redirector (redir.c:1065-1072), so a later
                // `<&N` dup in the same list copies that body
                // (`cat 3<<EOF <<EOF2 <&3` was rejected with EBADF
                // because the entry recorded no effect). Other
                // non-file, non-dup kinds carry no fd effects for
                // the scan.
                if matches!(redirect.kind, crate::parser::RedirectKind::HereDoc) {
                    opened.insert(redirect.fd.unwrap_or(0), true);
                    opened_socket.insert(redirect.fd.unwrap_or(0), false);
                }
                continue;
            }

            // ---- dup redirections: [N]<&WORD / [N]>&WORD ----------------
            if is_dup_kind {
                if is_closed_redirect_target(&target) {
                    opened.insert(redirector, false);
                    opened_socket.insert(redirector, false);
                    continue;
                }
                // {var}>&word: the varassign word rules (redir.c:784-843
                // with REDIR_VARASSIGN). A digit target still dups fd N
                // (the allocate-and-dup runs at redir_varassign); a
                // non-digit word never reaches the r_err_and_out arm
                // (redirector is a word, not dest 1) — AMBIGUOUS_REDIRECT
                // under the variable name.
                if let Some(name) = redirect.fd_var.as_deref() {
                    if let Some((fd, _move_fd)) = redirect_target_fd_and_move(&target) {
                        if !dup_source_fd_open(&self.fd_table, fd, &opened) {
                            // move_fd=true shape: the REDIR_VARASSIGN pre-dup
                            // (redir.c:1122-1127 fcntl F_DUPFD) sys_errors
                            // the same two-line diagnostic as the move undo.
                            return self
                                .reject_with_dup_bad_fd(cmd, index, fd, true, raw_word, redirector)
                                .map(|_| Some(RedirectRejection::Command));
                        }
                        continue;
                    }
                    if !expanded_word.chars().all(|ch| ch.is_ascii_digit())
                        || expanded_word
                            .parse::<i64>()
                            .ok()
                            .and_then(|value| u32::try_from(value).ok())
                            .is_none()
                    {
                        return self
                            .reject_redirect_at(cmd, index, &format!("{name}: ambiguous redirect"))
                            .map(|_| Some(RedirectRejection::Command));
                    }
                    continue;
                }
                // GNU redir.c:784-843 (do_redirection_internal,
                // TRANSLATE_REDIRECT): the dup-word operand of [N]<&WORD /
                // [N]>&WORD expands through redirection_expand
                // (redir.c:298) — a process-substitution word expands to
                // its substitution filename, which is a non-digit word, and
                // the final `else` returns AMBIGUOUS_REDIRECT; redirection_
                // error (redir.c:186-190) re-expands the word with
                // W_NOCOMSUB|W_NOPROCSUB for the message, so the diagnostic
                // carries the LITERAL `<(echo x)` text (rubash#340:
                // `cat <& <(echo x)` -> `<(echo x): ambiguous redirect`,
                // rc=1). The one exception is `>&WORD` with redirector 1
                // (r_err_and_out, redir.c:832-838): the expanded filename
                // opens for stdout+stderr and the command runs (GNU probe:
                // `cat >& <(echo x)` is rc=0, silent).
                if crate::parser::raw_word_has_unquoted_process_substitution(raw_word)
                    && !(redirect.kind == crate::parser::RedirectKind::DuplicateOutput
                        && redirector == 1
                        && !raw_word.ends_with('-'))
                {
                    return self
                        .reject_redirect_at(cmd, index, &format!("{raw_word}: ambiguous redirect"))
                        .map(|_| Some(RedirectRejection::Command));
                }
                // A dup-kind target WITHOUT the `&` marker is rubash's own
                // materialized form — command_with_process_substitution_
                // files rewrites an external command's `<&N` operand to the
                // temp file holding fd N's remaining bytes (the rewrite only
                // runs when fd N was open, so validation already happened).
                // GNU never sees such an operand; skip the word rules.
                if !target.starts_with('&') {
                    opened.insert(redirector, true);
                    opened_socket.insert(redirector, false);
                    continue;
                }
                // Digit forms `&N` / `&N-` (possibly via expansion).
                let dup_target = redirect_target_fd_and_move(&target);
                // Move-ness is a parse-time property of the RAW word
                // (make_cmd.c:704-716 strips a trailing '-' before the
                // word ever expands): a dash the expansion alone
                // produced (`8>&$x` with x=10-) leaves
                // r_duplicating_output_word, whose expanded `10-` fails
                // all_digits and is AMBIGUOUS_REDIRECT — it is not a
                // move and must fall through to the word-form rules.
                let raw_move = raw_word.ends_with('-');
                let expanded_move_only =
                    dup_target.is_some_and(|(_, expanded_move)| expanded_move) && !raw_move;
                if !expanded_move_only {
                    if let Some((fd, _expanded_move)) = dup_target {
                        let move_fd = raw_move;
                        // GNU redir.c do_redirection_internal guards the
                        // whole dup/move apply with `redir_fd != redirector`:
                        // a self-dup/self-move never reaches the dup2, so it
                        // succeeds even when the fd is closed, and a self-move
                        // does not close anything (rubash#1236). It also
                        // changes nothing, so the opened bookkeeping is left
                        // exactly as it was (a closed fd stays closed for a
                        // later dup in the same list).
                        if fd == redirector {
                            continue;
                        }
                        if !dup_source_fd_open(&self.fd_table, fd, &opened) {
                            // redir.c:1171-1175: the move's source-close
                            // undo save — whose failed fcntl prints the
                            // `cannot duplicate fd` line — runs only on an
                            // RX_UNDOABLE walk whose redirector is open at
                            // this position.
                            let cannot_duplicate = move_fd
                                && self.output_walk_is_undoable(cmd)
                                && dup_source_fd_open(&self.fd_table, redirector, &opened);
                            return self
                                .reject_with_dup_bad_fd(
                                    cmd,
                                    index,
                                    fd,
                                    cannot_duplicate,
                                    raw_word,
                                    redirector,
                                )
                                .map(|_| Some(RedirectRejection::Command));
                        }
                        // The dup itself succeeds (GNU dup2 at redir.c:1153);
                        // the command-scoped application sites own the binding
                        // and the move's close.
                        opened.insert(redirector, true);
                        opened_socket.insert(
                            redirector,
                            scan_endpoint_is_socket(self, fd, &opened_socket),
                        );
                        if move_fd {
                            opened.insert(fd, false);
                            opened_socket.insert(fd, false);
                        }
                        continue;
                    }
                }
                // Word forms (redir.c:784-843 TRANSLATE_REDIRECT).
                // Zero-field expansion → redirection_expand NULL →
                // AMBIGUOUS_REDIRECT reporting the RAW word.
                if expanded_word.is_empty() && !raw_word_has_quoted_span(raw_word) {
                    return self
                        .reject_redirect_at(cmd, index, &format!("{raw_word}: ambiguous redirect"))
                        .map(|_| Some(RedirectRejection::Command));
                }
                if expanded_word == "-" {
                    continue; // `>&$x` with x=- → close (redir.c:798-803)
                }
                if expanded_word.chars().all(|ch| ch.is_ascii_digit()) {
                    // all_digits("") is vacuously true (general.c:233) but
                    // valid_number("") fails (general.c:243) → dest -1 →
                    // dup2(-1) EBADF. A digit word that parses dups that fd.
                    match expanded_word
                        .parse::<i64>()
                        .ok()
                        .and_then(|value| u32::try_from(value).ok())
                    {
                        Some(fd) => {
                            // Self-dup/self-move: never rejected and the
                            // opened state is unchanged (see the digit-form
                            // branch above; redir.c's
                            // `redir_fd != redirector` guard).
                            if fd == redirector {
                                continue;
                            }
                            if !dup_source_fd_open(&self.fd_table, fd, &opened) {
                                return self
                                    .reject_with_dup_bad_fd(
                                        cmd, index, fd, false, raw_word, redirector,
                                    )
                                    .map(|_| Some(RedirectRejection::Command));
                            }
                            opened.insert(redirector, true);
                            opened_socket.insert(
                                redirector,
                                scan_endpoint_is_socket(self, fd, &opened_socket),
                            );
                        }
                        None => {
                            // dest -1: EBADF text per redir.c:149-176 — the
                            // raw word for redirector 0/1 dup-WORD
                            // instructions, the redirector number otherwise.
                            let name = dup_bad_fd_name(raw_word, redirector, redirector);
                            return self
                                .reject_redirect_at(
                                    cmd,
                                    index,
                                    &format!("{name}: Bad file descriptor"),
                                )
                                .map(|_| Some(RedirectRejection::Command));
                        }
                    }
                    continue;
                }
                // A source word ending in `-` never reaches the
                // r_err_and_out translation (that arm requires
                // r_duplicating_output_word, redir.c:832; the dash already
                // made make_redirection build r_move_output_word,
                // make_cmd.c:716) — a non-digit expansion is
                // AMBIGUOUS_REDIRECT reporting the expanded word with the
                // dash stripped (make_cmd.c:709-710 mutated the word).
                let move_word = raw_word.ends_with('-');
                // Non-digit, non-empty word: `>&word` with redirector 1 and
                // no varassign is r_err_and_out (redir.c:832-838) — a file
                // open, not a dup. Everything else is AMBIGUOUS_REDIRECT
                // reporting the EXPANDED word (redir.c:839-843 + :186-190).
                let dup_output_err_and_out = !move_word
                    && redirect.kind == crate::parser::RedirectKind::DuplicateOutput
                    && redirector == 1;
                if !dup_output_err_and_out {
                    let diagnostic_word = expanded_word
                        .strip_suffix('-')
                        .filter(|_| move_word)
                        .unwrap_or(expanded_word);
                    return self
                        .reject_redirect_at(
                            cmd,
                            index,
                            &format!("{diagnostic_word}: ambiguous redirect"),
                        )
                        .map(|_| Some(RedirectRejection::Command));
                }
                // RESTRICTED_SHELL (redir.c:919-924): the translated
                // r_err_and_out IS a WRITE_REDIRECT direction, so a
                // restricted shell refuses it here with the expanded
                // filename (redir.c:210) — `echo hi >& out.txt` used to slip
                // through because the raw kind is still DuplicateOutput.
                if crate::builtins::set::shell_option_enabled(
                    &self.shell_state.env_vars,
                    "restricted",
                ) {
                    return self
                        .reject_redirect_at(
                            cmd,
                            index,
                            &format!("{expanded_word}: restricted: cannot redirect output"),
                        )
                        .map(|_| Some(RedirectRejection::Command));
                }
                // r_err_and_out falls through to the file-open class with
                // the stripped word as filename.
            }

            // ---- file-open redirections --------------------------------
            if expanded_word.is_empty() {
                // Multi-field split or zero-field expansion: both are the
                // redirection_expand NULL condition (redir.c:325-333); an
                // anchored quoted-null single empty field is NOT.
                if self.redirect_operand_ambiguous(redirect, &redirect.target_metadata.raw, &target)
                    || !raw_word_has_quoted_span(raw_word)
                {
                    return self
                        .reject_redirect_at(cmd, index, &format!("{raw_word}: ambiguous redirect"))
                        .map(|_| Some(RedirectRejection::Command));
                }
                // One anchored empty field: the open itself fails —
                // open("") → ENOENT on every flag combination, so the
                // diagnostic is deterministic without touching the disk.
                return self
                    .reject_redirect_at(cmd, index, ": No such file or directory")
                    .map(|_| Some(RedirectRejection::Command));
            }
            if self.redirect_operand_ambiguous(redirect, &redirect.target_metadata.raw, &target) {
                return self
                    .reject_redirect_at(cmd, index, &format!("{raw_word}: ambiguous redirect"))
                    .map(|_| Some(RedirectRejection::Command));
            }
            // RESTRICTED_SHELL (vendored redir.c:919-924): after the
            // redirectee expands and passes the ambiguity checks, a
            // restricted shell refuses every WRITE_REDIRECT direction
            // (command.h:57 — `>` `>>` `<>` `&>` `&>>` `>|`, on ANY target,
            // slash-free ones and /dev/null included) with
            // "<filename>: restricted: cannot redirect output"
            // (redir.c:210) and skips the open — `<>` never creates, `>`
            // never truncates. Read-only input is NOT in WRITE_REDIRECT and
            // stays allowed (#804 gap 11/12: the old slash-in-target scan
            // inverted both cells).
            if is_restricted_write_redirect(&redirect.kind)
                && crate::builtins::set::shell_option_enabled(
                    &self.shell_state.env_vars,
                    "restricted",
                )
            {
                // redirection_error (redir.c:186-190) re-expands the word
                // with W_NOCOMSUB|W_NOPROCSUB for the message: a
                // command/process-substitution target reports the LITERAL
                // `$(echo f)` text (GNU probe), a plain `$v` target reports
                // the expansion.
                let message_word = if raw_word.contains("$(")
                    || raw_word.contains("<(")
                    || raw_word.contains(">(")
                {
                    raw_word
                } else {
                    &*target
                };
                return self
                    .reject_redirect_at(
                        cmd,
                        index,
                        &format!("{message_word}: restricted: cannot redirect output"),
                    )
                    .map(|_| Some(RedirectRejection::Command));
            }
            // rubash#1963: an fd-alias target under any file-open
            // kind whose fd is closed — GNU's redir_open over the
            // /dev/fd layer fails ENOENT, reported once through
            // redirection_error (redir.c:149-176). The judgment is a
            // pure fd-table lookup against the ordered effects
            // recorded so far in this list, so the gate delivers it
            // here, before any serving face can report it a second
            // time (the no-output mirror paired with the routing
            // walk) or not at all (a builtin that never reads stdin
            // silently ignored its failed input open). Open aliases
            // pass: their serving faces own the dup semantics.
            if matches!(
                redirect.kind,
                crate::parser::RedirectKind::Output
                    | crate::parser::RedirectKind::ClobberOutput
                    | crate::parser::RedirectKind::CombinedOutput
                    | crate::parser::RedirectKind::Append
                    | crate::parser::RedirectKind::CombinedAppend
                    | crate::parser::RedirectKind::Input
                    | crate::parser::RedirectKind::ReadWrite
            ) {
                if let Some(fd) = crate::special_paths::fd_alias_target(&target) {
                    if !dup_source_fd_open(&self.fd_table, fd, &opened) {
                        return self
                            .reject_redirect_at(
                                cmd,
                                index,
                                &format!("{target}: No such file or directory"),
                            )
                            .map(|_| Some(RedirectRejection::Command));
                    }
                    // rubash#2276: the alias is OPEN (the judgment
                    // above), but the spelling is an open() of the
                    // magic link (redir.c's r_input/r_output arms via
                    // redir_open), and a socket's magic link refuses
                    // the open with ENXIO — the dup faces the #1963
                    // judgment models are not this face, and the
                    // serve ladders that resolve the spelling per
                    // face (the text stdin channel, the stdio plan)
                    // cannot be relied on to refuse it.
                    // rubash#2316: the endpoint judged is the one
                    // the ordered walk would open AT THIS ENTRY —
                    // the binding the source fd carries at this list
                    // position. `opened_socket` records that binding
                    // (the last earlier entry to bind the fd wins: a
                    // net open or a dup of a socket records socket,
                    // a file/text/heredoc bind or a dup of one
                    // records non-socket, and a dup resolves its
                    // source's class at its own position, so chains
                    // compose). Only with no earlier binding does
                    // the ambient table entry judge.
                    let socket = scan_endpoint_is_socket(self, fd, &opened_socket);
                    if socket {
                        let message = crate::posix_errors::path_error(
                            &target,
                            super::shell_options::enxio_error(),
                        );
                        let text = crate::posix_errors::message(&message);
                        return self
                            .reject_redirect_at(cmd, index, &text)
                            .map(|_| Some(RedirectRejection::Command));
                    }
                }
            }
            // rubash#2098: a non-winning fd-0 NET redirect's open is
            // settled here — connect once and drop the descriptor,
            // mirroring GNU's open-then-superseded dup2 (redir.c
            // do_redirections applies the whole list in order; only
            // the last fd-0 binding survives). A connect failure is
            // the command's redirection failure, reported at this
            // entry through the fd-2 binding applied so far, exactly
            // like the file probes below (connect_net_stream already
            // printed its `connect:` pre-line). The winning entry is
            // NOT opened here: its bind performs the one connect.
            if redirect.fd.unwrap_or(0) == 0
                && matches!(
                    redirect.kind,
                    crate::parser::RedirectKind::Input | crate::parser::RedirectKind::ReadWrite
                )
                && crate::special_paths::is_net_redirect_target(&target)
                && bound_later(index, 0)
                // rubash#2121: an injected group redirect is the
                // compound apply's already-performed binding, not an
                // entry of this command's list — never settle it.
                && !crate::executor::support_names::is_injected_group_redirect(redirect)
            {
                if let Err(error) = self
                    .connect_net_stream(&target)
                    .map_err(|e| crate::posix_errors::path_error(&target, e))
                {
                    let text = crate::posix_errors::message(&error);
                    return self
                        .reject_redirect_at(cmd, index, &text)
                        .map(|_| Some(RedirectRejection::Command));
                }
            }
            // rubash#2121: the output-side twin of the #2098 settlement
            // above. The output walk is validate-only for net targets
            // (#1967) and its flush opens only the FINAL binding, so a
            // net output entry whose every bound fd is superseded by a
            // later entry never connects — GNU's do_redirections opens
            // it in order and the later dup2 merely replaces it. Settle
            // it here under the same rule (connect once, drop the
            // descriptor; a refusal fails the command at this entry,
            // routed through the bindings applied so far, so a failing
            // winner is never opened). Only PARTIALLY superseded
            // entries stay unsettled: a combined entry that loses fd 1
            // but keeps fd 2 is still a winner — its flush performs the
            // one connect. ReadWrite entries are not settled here:
            // their apply opens every entry already (their fd-0 face
            // is the block above). Whether this settlement runs at all
            // is the caller's funnel classification
            // (superseded_net_output_settlement_applies): funnels with
            // a real apply open these entries themselves.
            if settle_superseded_net_outputs
                && matches!(
                    redirect.kind,
                    crate::parser::RedirectKind::Output
                        | crate::parser::RedirectKind::Append
                        | crate::parser::RedirectKind::ClobberOutput
                        | crate::parser::RedirectKind::CombinedOutput
                        | crate::parser::RedirectKind::CombinedAppend
                )
                && crate::special_paths::is_net_redirect_target(&target)
                && {
                    // A {var} entry binds a fresh descriptor: its
                    // bound set is empty, the vacuous `all` must not
                    // read as "fully superseded".
                    let [first, second] = redirect_bound_fds(redirect);
                    first.is_some_and(|fd| bound_later(index, fd))
                        && second.is_none_or(|fd| bound_later(index, fd))
                }
                // rubash#2121: same injected-binding exclusion as the
                // fd-0 block above — a group's materialized stdio
                // bindings (`{ echo e >&2; } > net 2>&1` injects the
                // fd-1 binding as a plain Output entry the inner dup
                // then "supersedes") were already opened by the
                // compound apply; settling one connects a second time.
                && !crate::executor::support_names::is_injected_group_redirect(redirect)
            {
                if let Err(error) = self
                    .connect_net_stream(&target)
                    .map_err(|e| crate::posix_errors::path_error(&target, e))
                {
                    let text = crate::posix_errors::message(&error);
                    return self
                        .reject_redirect_at(cmd, index, &text)
                        .map(|_| Some(RedirectRejection::Command));
                }
            }
            // `<> word` opens O_RDWR|O_CREAT (make_cmd.c:682) — creating
            // the missing file is part of the redirection, not a consumer
            // side effect (rubash#264). Other open failures (bad
            // directory, permission) abort like GNU's redir_open.
            if probe_readwrite_open
                && redirect.kind == crate::parser::RedirectKind::ReadWrite
                && dev_stdio_redirect_fd(&target).is_none()
                && !crate::special_paths::is_net_redirect_target(&target)
                // rubash#1931: only a parser-recorded (unquoted) span
                // target is exempt from the open probe — a quoted
                // "<(...)" target is a literal filename whose failed
                // open must report here like any other.
                && !super::external_setup::redirect_target_span_is_recorded(redirect)
                // Registry classes (rubash#1917/#1900): a synthetic
                // /proc spelling's mapped path is not the file — the
                // class's own open face owns its outcome, so this
                // raw-path probe must not judge it (same skip class as
                // the Input probe below). The zero/full devices
                // (rubash#1898) are the same shape: their mapped name
                // is the /dev capability sentinel, and their own
                // classified probe owns the outcome.
                && crate::special_paths::synthetic_proc_content(&target).is_none()
                && !crate::special_paths::is_synthetic_link_path(&target)
                && !crate::special_paths::is_zero_device(&target)
                && !crate::special_paths::is_full_device(&target)
                && !crate::special_paths::is_random_device(&target)
            {
                // rubash#2240: anchor like the Input probe below —
                // this probe's open CREATES the file (the `<>` open
                // is part of the redirection, rubash#264), so the
                // bare mapped path planted a stray empty file in the
                // STARTUP directory after any cd (and passed its
                // verdict against that wrong file), while the real
                // bind opens at the session cwd. The empty word stays
                // un-joined (the #2211 empty-operand rule).
                let path = if target.is_empty() {
                    shell_path_to_windows(&target, &self.shell_state.env_vars)
                } else {
                    self.session_path(crate::executor::path::windows_operand_file_path(
                        shell_path_to_windows(&target, &self.shell_state.env_vars),
                        &self.shell_state.env_vars,
                    ))
                };
                // rubash#3875: an earlier walk of THIS command already
                // performed the entry's one open and parked the handle
                // (a pipeline stage's transfer keeps it across the
                // stage subshell's first gate — see the clear above);
                // re-probing would open the path a second time. The
                // parked entry stays for the bind walk to adopt.
                let already_parked = self
                    .pending_preopened_redirects
                    .borrow()
                    .get(&index)
                    .is_some_and(|(recorded, _, _)| recorded == &target);
                // rubash#3268: from a deleted cwd the joined spelling is
                // dead by construction — when the cwd anchor applies,
                // its O_RDWR|O_CREAT verdict replaces the joined-path
                // pair open's (see Executor::anchored_redirect_probe);
                // every other state keeps the pair open below.
                let probe_verdict = if already_parked {
                    Ok(())
                } else {
                    match self.anchored_redirect_probe(&target, true) {
                        Some(verdict) => verdict,
                        None => match FileFd::open_readwrite_pair(path) {
                            Ok((read_fd, _write_fd)) => {
                                // rubash#3828: this gate's O_RDWR|O_CREAT
                                // open IS the entry's one open (GNU
                                // redir.c r_input_output) — park the
                                // handle so the setup walk's probe and
                                // any later bind adopt it instead of
                                // re-opening a file created without
                                // owner-write (umask masking 0200), which
                                // fails EACCES.
                                if matches!(
                                    crate::special_paths::classify_special_path(&target),
                                    crate::special_paths::SpecialPathClass::Filesystem
                                ) {
                                    self.store_pending_preopened(index, &target, read_fd);
                                }
                                Ok(())
                            }
                            Err(error) => Err(error),
                        },
                    }
                };
                if let Err(error) = probe_verdict {
                    // posix_errors::path_error already renders the
                    // `{target}: {errno text}` shape — pass it through
                    // like the Input probe below instead of prefixing the
                    // target a second time (rubash#1237).
                    let message = crate::posix_errors::path_error(&target, error);
                    let text = crate::posix_errors::message(&message);
                    return self
                        .reject_redirect_at(cmd, index, &text)
                        .map(|_| Some(RedirectRejection::Command));
                }
            }
            // GNU applies `< word`'s open BEFORE the command runs
            // (redir.c do_redirections from execute_simple_command): a
            // failed open reports `{target}: {errno text}` through the
            // already-applied fd 2 and the command never executes —
            // in-process stdin resolution must not fall back to another
            // source on the unopenable target (rubash#525: a pipeline
            // member's `{ cat < /nonexistent; }` used to read the upstream
            // pipe and exit 0 silently). Plain Input opens have no side
            // effects, so the probe is validation-pure.
            if redirect.kind == crate::parser::RedirectKind::Input
                && dev_stdio_redirect_fd(&target).is_none()
                && !crate::special_paths::is_net_redirect_target(&target)
                // rubash#1931: recorded-span exemption only, as in the
                // ReadWrite probe above.
                && !super::external_setup::redirect_target_span_is_recorded(redirect)
                && redirect_target_fd(&target).is_none()
                // Registry classes (rubash#1917/#1900): synthetic /proc
                // content and links are validated by the open ladder
                // that serves them (probe_input_redirect on the shell
                // spelling). Their mapped Windows path never exists,
                // so this raw-path probe condemned every live /proc
                // target with a spurious ENOENT before the command
                // ran — the reject-gate face of the ladder-skip family
                // (cf. rubash#1904's comsub face).
                && crate::special_paths::synthetic_proc_content(&target).is_none()
                && !crate::special_paths::is_synthetic_link_path(&target)
                // The zero/full devices (rubash#1898): same skip —
                // the classified input ladder owns their outcome;
                // their mapped name is the /dev capability sentinel.
                // The entropy devices (niubash#758) are the same
                // shape and skip the same way.
                && !crate::special_paths::is_zero_device(&target)
                && !crate::special_paths::is_full_device(&target)
                && !crate::special_paths::is_random_device(&target)
            {
                let path = self.session_path(crate::executor::path::windows_operand_file_path(
                    shell_path_to_windows(&target, &self.shell_state.env_vars),
                    &self.shell_state.env_vars,
                ));
                // rubash#1820: an O_RDONLY probe open is NOT side-effect
                // free on a FIFO — it blocks until a writer appears and
                // consumes the rendezvous pairing, after which the real
                // open blocks forever (GNU opens the target exactly once,
                // redir.c do_redirections). An existing FIFO validates
                // through access(2) instead: ENOENT / EACCES surface with
                // the same errno the open would have produced.
                // rubash#3268: from a deleted cwd the joined spelling is
                // dead by construction — when the cwd anchor applies,
                // its verdict replaces the joined-path gate's (see
                // Executor::anchored_redirect_probe); every other state
                // keeps the gate below.
                let probe_verdict = match self.anchored_redirect_probe(&target, false) {
                    Some(verdict) => verdict,
                    None => super::shell_options::probe_input_redirect_gate(&path),
                };
                // The setup and mirror walks of this command reuse a
                // success instead of opening the file again.
                if probe_verdict.is_ok()
                    && matches!(
                        crate::special_paths::classify_special_path(&target),
                        crate::special_paths::SpecialPathClass::Filesystem
                    )
                {
                    self.record_redirect_probe_verdict(
                        index,
                        &target,
                        crate::executor::RedirectProbeVerdict::ProbedOther,
                    );
                }
                if let Err(error) = probe_verdict {
                    // An earlier output or `<>` redirect in this same list
                    // creates `path` before this `< path` opens it (GNU
                    // redir.c applies entries left to right). Defer ENOENT
                    // to the ordered apply instead of rejecting early.
                    let deferred_to_earlier_create = error.kind() == std::io::ErrorKind::NotFound
                        && earlier_creating_targets.contains(&path);
                    if !deferred_to_earlier_create {
                        // posix_errors::path_error already renders the
                        // `{target}: {errno text}` shape (same convention the
                        // ReadWrite probe above consumes).
                        let message = crate::posix_errors::path_error(&target, error);
                        let text = crate::posix_errors::message(&message);
                        return self
                            .reject_redirect_at(cmd, index, &text)
                            .map(|_| Some(RedirectRejection::Command));
                    }
                }
            }
            if matches!(
                redirect.kind,
                crate::parser::RedirectKind::Output
                    | crate::parser::RedirectKind::Append
                    | crate::parser::RedirectKind::ClobberOutput
                    | crate::parser::RedirectKind::CombinedOutput
                    | crate::parser::RedirectKind::CombinedAppend
                    | crate::parser::RedirectKind::ReadWrite
            ) && !target.is_empty()
                && !is_closed_redirect_target(&target)
                && dev_stdio_redirect_fd(&target).is_none()
                && !crate::special_paths::is_net_redirect_target(&target)
                && !super::external_setup::redirect_target_span_is_recorded(redirect)
                && crate::special_paths::synthetic_proc_content(&target).is_none()
                && !crate::special_paths::is_synthetic_link_path(&target)
                && !crate::special_paths::is_zero_device(&target)
                && !crate::special_paths::is_full_device(&target)
                && !crate::special_paths::is_random_device(&target)
            {
                let created_path =
                    self.session_path(crate::executor::path::windows_operand_file_path(
                        shell_path_to_windows(&target, &self.shell_state.env_vars),
                        &self.shell_state.env_vars,
                    ));
                earlier_creating_targets.insert(created_path);
            }
            // Checks passed — record this entry's ordered fd effect for
            // later dups in the same list: a plain file open binds its
            // redirector, an fd-alias name (redir.c /dev/fd resolution)
            // dups the aliased fd's state. The endpoint class follows
            // the same record (rubash#2316): a net open binds a
            // socket, an alias target binds its source's class at
            // this position, any other open binds a non-socket.
            if is_closed_redirect_target(&target) {
                opened.insert(redirector, false);
                opened_socket.insert(redirector, false);
            } else if let Some(source) = dev_stdio_redirect_fd(&target) {
                let open = dup_source_fd_open(&self.fd_table, source, &opened);
                opened.insert(redirector, open);
                opened_socket.insert(
                    redirector,
                    scan_endpoint_is_socket(self, source, &opened_socket),
                );
            } else {
                opened.insert(redirector, true);
                opened_socket.insert(
                    redirector,
                    crate::special_paths::is_net_redirect_target(&target),
                );
            }
        }

        if undoable_walk {
            if let Some((prev_index, prev)) = prev_fixed.take() {
                if self
                    .try_fd_walk_register_saves(&mut gate_walk, prev, &gate_occupied)
                    .is_none()
                {
                    let prev_target = self.expand_redirect_target(prev);
                    let err_name = self.undo_save_error_target_name(prev, &prev_target);
                    let mut stderr = Vec::new();
                    writeln!(
                        &mut stderr,
                        "{}redirection error: cannot duplicate fd: Too many open files",
                        self.script_name_prefix()
                    )?;
                    writeln!(
                        &mut stderr,
                        "{}{err_name}: Too many open files",
                        self.compound_redirect_error_prefix(cmd)
                    )?;
                    self.write_redirect_diagnostic_at(cmd, prev_index, &stderr)?;
                    self.exit_code = 1;
                    return Ok(Some(RedirectRejection::Command));
                }
            }
        }

        Ok(None)
    }
}
