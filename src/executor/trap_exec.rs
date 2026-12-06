use super::*;
/// The stderr destination for an `exec` spawn's diagnostics — and, on
/// the execute_with_io arms, for the child's own piped stderr
/// (rubash#2395). GNU has exactly one fd 2: execute_cmd.c:4244/4268
/// performs the command's redirections, then exec_builtin
/// (builtins/exec.def:231) hands the image the shell's descriptors as
/// bound. When the executing executor's fd-2 stream is being collected
/// (a pipeline stage's or substitution's clone arms `stderr_capture`
/// so the driver can route the bytes through the stage's own
/// redirections), bytes written straight to the process stderr bypass
/// both the capture and that routing — `printf '' | exec bash -c
/// 'echo e >&2' 2>/dev/null` printed `e` to the terminal. With no
/// capture armed this is the process stderr, the historical
/// destination, unchanged.
enum ExecDiagStderr<'a> {
    Capture(&'a mut Vec<u8>),
    Process(std::io::Stderr),
}

impl std::io::Write for ExecDiagStderr<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            ExecDiagStderr::Capture(capture) => capture.write(buf),
            ExecDiagStderr::Process(stderr) => stderr.write(buf),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            ExecDiagStderr::Capture(capture) => capture.flush(),
            ExecDiagStderr::Process(stderr) => stderr.flush(),
        }
    }
}

/// One std fd's binding for the exec spawn's ordered redirect walk
/// (rubash#2821): the composition the walk — or, for slots the walk
/// never touched, the ambient fd table — leaves for shell_execve.
#[derive(Debug, Clone)]
enum ExecSpawnBinding {
    /// The object the fd held before the walk (process stdio, an
    /// active capture, or a symbolic fd-table endpoint), resolved
    /// at spawn time through the fd table.
    Ambient(u32),
    /// A file opened for this spawn (by the walk, or a dup of an
    /// fd-table File endpoint's handle); clones share one open
    /// file description. The path is the shell-level target
    /// spelling for the /dev/stdout operand materializer.
    File(std::rc::Rc<std::fs::File>, Option<String>),
    /// Closed at this walk position (`>&-` / `N>&-`).
    Closed,
}

/// rubash#2612: one slot of the descriptor space a redirect list's
/// ordered walk has evolved to at the current walk position — the
/// space GNU's do_redirections (redir.c:237) resolves every entry
/// against. The pre-#2612 applier iterated only the list's `{var}`
/// entries and resolved their dup sources against the AMBIENT
/// (persistent) fd table, so any same-list entry that rebound or
/// closed the source first was invisible to the copy: `f 9>o1.txt
/// {v}>&9` copied fd 9's ambient endpoint instead of o1.txt's
/// (#2607, and its input-arm / close-reopen siblings). The walk
/// space restores the single-space model inside rubash's split
/// architecture: the applier records every entry's effect here as
/// the walk passes it, while the entries' real application stays
/// with its existing owners (the builtin/function routing layers,
/// the compound scope binders, the spawn delivery walk) — nothing
/// is opened or bound twice, but a `{var}` entry now resolves
/// exactly what a `{var}` entry of the earlier entry's own shape
/// would have bound at that position.
#[derive(Debug, Clone)]
pub(in crate::executor) enum FdWalkBinding {
    /// Bound by an earlier entry of this list to a file-shaped
    /// endpoint (plain open kinds; process-substitution and fd-alias
    /// targets included — the stored entry is the exact replay
    /// form). A copy materializes it by applying the stored entry
    /// as a `{var}` entry, through the same arms that bind `{var}`
    /// file entries, so endpoint construction has one owner.
    File(Box<crate::parser::Redirect>),
    /// Bound by an earlier entry to the binding the persistent fd
    /// table holds at this slot: an ambient slot the list never
    /// rebound, or a `{var}` slot bound earlier in this same walk
    /// (`{var}` entries bind into the table as the walk passes
    /// them). Copies resolve through the table's own dup machinery.
    TableSlot(u32),
    /// Closed by an earlier entry of this list at this position.
    Closed,
    /// Bound by an earlier entry whose endpoint this walk does not
    /// model (a heredoc body carried outside the plain list, an
    /// unparseable dup target). A copy from it takes the
    /// closed-source path, like a copy from a descriptor the
    /// ambient table never had open.
    Unmodelled,
}

/// The evolving descriptor space of one redirect list's walk
/// (see FdWalkBinding). Slots the list has not touched are absent:
/// they resolve against the ambient fd table, as before.
pub(in crate::executor) type FdWalkSpace = std::collections::HashMap<u32, FdWalkBinding>;

/// rubash#2629: one recorded apply_dynamic_fd_var_redirects result
/// (see the fd_var_apply_snapshot field): the fingerprint of the
/// redirect list it belongs to — per entry, the same tuple the
/// redirect-target memo keys on, plus the entry's `{var}` name and
/// the heredoc entries' names — and the binds it produced, in apply
/// order: (variable, descriptor, fd-table entry the apply left
/// standing). A helper walk over the same list replays these binds
/// verbatim (replay_dynamic_fd_var_snapshot) instead of running the
/// applier again, so the list's target words evaluate exactly once
/// per command — GNU's single do_redirections pass (redir.c:237).
#[derive(Debug, Clone)]
pub(in crate::executor) struct FdVarApplySnapshot {
    fingerprint: Vec<String>,
    binds: Vec<(String, u32, super::fd_table::FdEntry)>,
}

impl FdVarApplySnapshot {
    /// The list identity a snapshot (or a replay request) is keyed
    /// on: every entry of the plain list and of the heredoc split,
    /// in order. Two executions of the same list in different shell
    /// states share a fingerprint, which is safe because every real
    /// apply replaces the record — a replay is only ever offered
    /// the binds of the most recent apply of that exact list on
    /// this executor, and any intervening apply of any other list
    /// (a loop body's own commands included) replaces it first.
    fn fingerprint_of(cmd: &CommandNode) -> Vec<String> {
        let mut fingerprint: Vec<String> = cmd
            .redirects
            .iter()
            .map(|redirect| {
                format!(
                    "{:?}\x1f{}\x1f{:?}\x1f{}\x1f{}",
                    redirect.kind,
                    redirect.operator,
                    redirect.fd,
                    redirect.target,
                    redirect.fd_var.as_deref().unwrap_or_default()
                )
            })
            .collect();
        for redirect in &cmd.heredoc_redirects {
            fingerprint.push(format!(
                "heredoc\x1f{}\x1f{}",
                redirect.fd_var.as_deref().unwrap_or_default(),
                redirect.delimiter
            ));
        }
        fingerprint
    }
}

/// rubash#2612: a `{var}` dup entry's source resolution against
/// the walk space (see Executor::fd_walk_dup_action).
#[derive(Debug, Clone)]
pub(in crate::executor) enum FdWalkDupAction {
    /// The source is closed (or unbindable) at this walk position:
    /// the copy fails the way a copy from a closed descriptor
    /// fails — the variable stays unbound.
    FailClosed,
    /// The source was bound by an earlier entry of this list to a
    /// file-shaped endpoint: materialize the copy by applying this
    /// stored entry as a `{var}` entry.
    Replay(crate::parser::Redirect),
    /// Copy the source from this slot of the persistent fd table.
    CopyFrom(u32),
}

impl Executor {
    pub(crate) fn apply_command_output_redirects(
        &mut self,
        cmd: &CommandNode,
        ast: &mut Ast,
    ) -> Result<(), ExecuteError> {
        self.apply_command_output_redirects_inner(cmd, ast, true)
    }

    pub(crate) fn apply_inherited_command_output_redirects(
        &mut self,
        cmd: &CommandNode,
        ast: &mut Ast,
    ) -> Result<(), ExecuteError> {
        self.apply_command_output_redirects_inner(cmd, ast, false)
    }

    /// GNU execute_cmd.c applies a compound command's redirections in the
    /// parent context before the body runs: a `cd` inside `( ... ) > f`
    /// cannot relocate `f`. The body commands here re-open the injected
    /// redirect target at their own execution time, so a relative target
    /// must be anchored to the current directory now (niubash#118).
    pub(in crate::executor) fn anchor_compound_redirect_target(&self, target: &str) -> String {
        if is_closed_redirect_target(target)
            || redirect_target_fd(target).is_some()
            || is_null_device(target)
            || target.starts_with('&')
        {
            return target.to_string();
        }
        let path = shell_path_to_windows(target, &self.shell_state.env_vars);
        if path.is_absolute() {
            return target.to_string();
        }
        // G-02: relative redirect targets display-resolve against the
        // session cwd, not the process cwd.
        shell_display_path(&self.shell_state.cwd.join(&path).to_string_lossy())
    }

    fn apply_command_output_redirects_inner(
        &mut self,
        cmd: &CommandNode,
        ast: &mut Ast,
        prepare_targets: bool,
    ) -> Result<(), ExecuteError> {
        // The stdio mirror fields are fd-blind parser conveniences:
        // `3>&1`/`2>&1` also land in `redirect_out`. Only an fd-1 (or
        // default) entry is a stdout redirect; numbered entries propagate
        // through splice_numbered_output_redirects_in_order below instead.
        //
        // rubash#940: the stdio arms run in PARSE ORDER (their position in
        // `command.redirects`), matching GNU do_redirection_internal
        // (redir.c:767-955) and the brace path's prepare_brace_group_redirects
        // — `( :; ) 2>cap.txt > /missing` must perform the `2>` open
        // (truncate/create side effect) BEFORE the `>` open fails, and the
        // failure report must see the binding it established. The old
        // field-order arms ran `>` first, so the earlier `2>` side effects
        // never happened.
        for arm in compound_stdio_arms_in_parse_order(cmd) {
            match arm {
                CompoundStdioArm::Out => self.apply_compound_out_arm(cmd, ast, prepare_targets)?,
                CompoundStdioArm::Append => {
                    self.apply_compound_append_arm(cmd, ast, prepare_targets)?
                }
                CompoundStdioArm::Err => self.apply_compound_err_arm(cmd, ast, prepare_targets)?,
                CompoundStdioArm::ErrAppend => {
                    self.apply_compound_err_append_arm(cmd, ast, prepare_targets)?
                }
            }
        }

        // Numbered (fd-prefixed) output redirects — `3>&1`, `10>f` — bind
        // real fd-table entries for the body's duration through
        // open_compound_output_redirects (with_command_input_redirects /
        // with_compound_output_redirects), matching GNU
        // do_redirection_internal which dups/opens the group's descriptors
        // before the body runs (redir.c:767-955). Leaves then resolve
        // `1>&3` against the group's binding rather than a spliced-in
        // re-dup of their own fd 1 (which mis-binds inside pipelines).

        Ok(())
    }

    /// rubash#2246: the entry half of a compound command's stdio
    /// redirections, WITHOUT the per-leaf splice. GNU runs
    /// do_redirections ONCE at compound entry (execute_cmd.c:854-883 —
    /// save_redirects (854), REDIRECTIONS saved per command (866), the
    /// do_redirections call itself (883); dispose at 1762,
    /// dispose_command_redirects): the body then executes against the
    /// bound fd table and no leaf ever re-opens the target. The fd-table
    /// binding half of that model already lives in
    /// with_command_input_redirects (open_compound_output_redirects
    /// walks cmd.redirects in list order and binds each target once);
    /// what the splice arms additionally performed, and what this pass
    /// preserves verbatim, is the parse-order ENTRY side effects that
    /// must land before the binder and the body run:
    ///
    /// * target expansion in parse order (each arm's expansion can
    ///   consume state — command substitutions, arithmetic — that a
    ///   later arm or the body observes), including the failglob abort
    ///   (subst.c:12663-12668);
    /// * the ONE create/truncate of each non-append file target
    ///   (create_redirect_output_prepared), which also records the
    ///   noclobber prepared target the binder consumes instead of
    ///   re-creating — including the rubash#940 ordering where an
    ///   earlier arm's create precedes a later arm's failure.
    ///
    /// Every consumer of the old injected entries already treated them
    /// as "realized by the fd-table binding — skip" (the ordered walk
    /// in redirection.rs, plan_external_stdio, the builtin setup walk),
    /// and command_output_fd_state seeds from the fd table, so dropping
    /// the splice changes no leaf's visible endpoint — only who pays
    /// for it: one entry binding instead of a deep clone of the whole
    /// compound subtree plus one splice walk per wrapper call.
    ///
    /// Error contract is the apply pass's: an IoError from a create
    /// propagates to the wrapper, which adjudicates it through
    /// note_compound_redirect_failure (rubash#846) exactly as before.
    pub(in crate::executor) fn prepare_compound_output_redirects(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<(), ExecuteError> {
        for arm in compound_stdio_arms_in_parse_order(cmd) {
            match arm {
                CompoundStdioArm::Out => self.prepare_compound_out_arm(cmd)?,
                CompoundStdioArm::Append => self.prepare_compound_append_arm(cmd)?,
                CompoundStdioArm::Err => self.prepare_compound_err_arm(cmd)?,
                CompoundStdioArm::ErrAppend => self.prepare_compound_err_append_arm(cmd)?,
            }
        }
        Ok(())
    }

    fn prepare_compound_out_arm(&mut self, cmd: &CommandNode) -> Result<(), ExecuteError> {
        if let Some(redirect) = cmd
            .redirect_out
            .as_deref()
            .filter(|r| r.fd.unwrap_or(1) == 1)
        {
            // The expansion reports the word as written, exactly as in
            // apply_compound_out_arm; the binder re-expands the same
            // word when it opens the target (the prepared-target record
            // below is what keeps the create itself single).
            let expanded = self.expand_redirect_target(redirect);
            // subst.c:12663-12668 failglob: abort before creating.
            if self.redirect_failglob_aborted() {
                return Err(ExecuteError::ExpansionFailure(1));
            }
            // rubash#4303: an arithmetic error inside this redirect
            // word was already reported at expansion time (see
            // redirect_target_arithmetic_error); GNU redir.c stops
            // there — the failed word never reaches the open below,
            // and the failure is the current command's only.
            if let Some(error) = self.redirect_target_arithmetic_error_as_execute_error(redirect) {
                return Err(error);
            }
            // Mirror of the apply arm's prepare step: `>&1`-style dup
            // targets are entry-bound already (never created), and
            // closed targets (`>&-`) create nothing.
            if !is_closed_redirect_target(&expanded) && redirect_target_fd(&expanded).is_none() {
                self.create_redirect_output_prepared_for(
                    Some(redirect),
                    &expanded,
                    redirect.clobber,
                )?;
            }
        }
        Ok(())
    }

    fn prepare_compound_append_arm(&mut self, cmd: &CommandNode) -> Result<(), ExecuteError> {
        if let Some(redirect) = cmd.append.as_deref().filter(|r| r.fd.unwrap_or(1) == 1) {
            let _expanded = self.expand_redirect_target(redirect);
            // subst.c:12663-12668 failglob: abort before binding.
            if self.redirect_failglob_aborted() {
                return Err(ExecuteError::ExpansionFailure(1));
            }
            // rubash#4303: an arithmetic error inside this redirect
            // word was already reported at expansion time (see
            // redirect_target_arithmetic_error); GNU redir.c stops
            // there — the failed word never reaches the open below,
            // and the failure is the current command's only.
            if let Some(error) = self.redirect_target_arithmetic_error_as_execute_error(redirect) {
                return Err(error);
            }
            // The apply arm creates nothing for appends (the binder's
            // own open creates on demand); the expansion above is the
            // arm's only entry side effect.
        }
        Ok(())
    }

    fn prepare_compound_err_arm(&mut self, cmd: &CommandNode) -> Result<(), ExecuteError> {
        if let Some(redirect) = cmd
            .redirect_err
            .as_deref()
            .filter(|r| r.fd.unwrap_or(2) == 2)
        {
            let expanded = self.expand_redirect_target(redirect);
            // subst.c:12663-12668 failglob: abort before creating.
            if self.redirect_failglob_aborted() {
                return Err(ExecuteError::ExpansionFailure(1));
            }
            // rubash#4303: an arithmetic error inside this redirect
            // word was already reported at expansion time (see
            // redirect_target_arithmetic_error); GNU redir.c stops
            // there — the failed word never reaches the open below,
            // and the failure is the current command's only.
            if let Some(error) = self.redirect_target_arithmetic_error_as_execute_error(redirect) {
                return Err(error);
            }
            // Mirror of the apply arm's prepare step, including the
            // /dev/null and closed-target carve-outs.
            if redirect_target_fd(&expanded).is_none()
                && !is_closed_redirect_target(&expanded)
                && !is_null_device(&expanded)
            {
                self.create_redirect_output_prepared_for(
                    Some(redirect),
                    &expanded,
                    redirect.clobber,
                )?;
            }
        }
        Ok(())
    }

    fn prepare_compound_err_append_arm(&mut self, cmd: &CommandNode) -> Result<(), ExecuteError> {
        if let Some(redirect) = cmd
            .redirect_err_append
            .as_deref()
            .filter(|r| r.fd.unwrap_or(2) == 2)
        {
            let _expanded = self.expand_redirect_target(redirect);
            // subst.c:12663-12668 failglob: abort before binding.
            if self.redirect_failglob_aborted() {
                return Err(ExecuteError::ExpansionFailure(1));
            }
            // rubash#4303: an arithmetic error inside this redirect
            // word was already reported at expansion time (see
            // redirect_target_arithmetic_error); GNU redir.c stops
            // there — the failed word never reaches the open below,
            // and the failure is the current command's only.
            if let Some(error) = self.redirect_target_arithmetic_error_as_execute_error(redirect) {
                return Err(error);
            }
        }
        Ok(())
    }

    fn apply_compound_out_arm(
        &mut self,
        cmd: &CommandNode,
        ast: &mut Ast,
        prepare_targets: bool,
    ) -> Result<(), ExecuteError> {
        if let Some(redirect) = cmd
            .redirect_out
            .as_deref()
            .filter(|r| r.fd.unwrap_or(1) == 1)
        {
            // GNU do_redirections opens the expanded word once, relative to
            // the cwd in force when the compound command starts; the
            // diagnostic reports that word (redir.c report_error on
            // redirectee.filename->word). The anchored spelling is only for
            // the propagated per-leaf redirect, which opens later and must
            // survive a `cd` inside the body (niubash#118).
            let expanded = self.expand_redirect_target(redirect);
            // subst.c:12663-12668 failglob: abort before the target is
            // created/anchored and spliced into the body leaves.
            if self.redirect_failglob_aborted() {
                return Err(ExecuteError::ExpansionFailure(1));
            }
            // fd-dup targets (`>&1`) are entry-time dup2s — see the
            // redirect_err guard above (rubash#170).
            if redirect_target_fd(&expanded).is_none() {
                if prepare_targets
                    && !is_closed_redirect_target(&expanded)
                    && redirect_target_fd(&expanded).is_none()
                {
                    self.create_redirect_output_prepared_for(
                        Some(redirect),
                        &expanded,
                        redirect.clobber,
                    )?;
                }
                let target = self.anchor_compound_redirect_target(&expanded);
                let append_redirect = Redirect {
                    fd: redirect.fd,
                    fd_var: redirect.fd_var.clone(),
                    operator: ">>".to_string(),
                    operator_metadata: Box::new(crate::parser::WordMetadata::new(
                        0,
                        ">>".to_string(),
                        ">>".to_string(),
                    )),
                    kind: crate::parser::RedirectKind::Append,
                    target_metadata: Box::new(crate::parser::WordMetadata::new(
                        0,
                        target.clone(),
                        target.clone(),
                    )),
                    target,
                    target_start_position: None,
                    append: true,
                    clobber: false,
                };
                apply_stdout_append_redirect(&mut ast.commands, &append_redirect);
            }
        }
        Ok(())
    }

    fn apply_compound_append_arm(
        &mut self,
        cmd: &CommandNode,
        ast: &mut Ast,
        _prepare_targets: bool,
    ) -> Result<(), ExecuteError> {
        if let Some(redirect) = cmd.append.as_deref().filter(|r| r.fd.unwrap_or(1) == 1) {
            let expanded = self.expand_redirect_target(redirect);
            // subst.c:12663-12668 failglob: abort before anchoring.
            if self.redirect_failglob_aborted() {
                return Err(ExecuteError::ExpansionFailure(1));
            }
            let target = self.anchor_compound_redirect_target(&expanded);
            let append_redirect = Redirect {
                fd: redirect.fd,
                fd_var: redirect.fd_var.clone(),
                operator: redirect.operator.clone(),
                operator_metadata: redirect.operator_metadata.clone(),
                kind: redirect.kind.clone(),
                target_metadata: Box::new(crate::parser::WordMetadata::new(
                    0,
                    target.clone(),
                    target.clone(),
                )),
                target,
                target_start_position: None,
                append: true,
                clobber: false,
            };
            apply_stdout_append_redirect(&mut ast.commands, &append_redirect);
        }
        Ok(())
    }

    fn apply_compound_err_arm(
        &mut self,
        cmd: &CommandNode,
        ast: &mut Ast,
        prepare_targets: bool,
    ) -> Result<(), ExecuteError> {
        if let Some(redirect) = cmd
            .redirect_err
            .as_deref()
            .filter(|r| r.fd.unwrap_or(2) == 2)
        {
            let expanded = self.expand_redirect_target(redirect);
            // subst.c:12663-12668 failglob: abort before the target is
            // created/anchored (see the redirect_out arm above).
            if self.redirect_failglob_aborted() {
                return Err(ExecuteError::ExpansionFailure(1));
            }
            // An fd-dup target (`2>&1`) is a dup2 GNU applies ONCE at
            // compound entry (redir.c do_redirection_internal), snapshotted
            // by open_compound_output_redirects' scoped fd-table binding.
            // Splicing a per-leaf re-dup instead re-evaluates fd 1 at every
            // leaf — after the body's own `exec > f` rebound it, `>&2`
            // writes land in f while GNU keeps them on the original stdout
            // (rubash#170 nest4). Same guard on every stdio mirror branch
            // below.
            if redirect_target_fd(&expanded).is_none() {
                if prepare_targets
                    && !is_closed_redirect_target(&expanded)
                    && redirect_target_fd(&expanded).is_none()
                    && !is_null_device(&expanded)
                {
                    self.create_redirect_output_prepared_for(
                        Some(redirect),
                        &expanded,
                        redirect.clobber,
                    )?;
                }
                let target = self.anchor_compound_redirect_target(&expanded);
                let append_redirect = Redirect {
                    fd: redirect.fd,
                    fd_var: redirect.fd_var.clone(),
                    operator: "2>>".to_string(),
                    operator_metadata: Box::new(crate::parser::WordMetadata::new(
                        0,
                        "2>>".to_string(),
                        "2>>".to_string(),
                    )),
                    kind: crate::parser::RedirectKind::Append,
                    target_metadata: Box::new(crate::parser::WordMetadata::new(
                        0,
                        target.clone(),
                        target.clone(),
                    )),
                    target,
                    target_start_position: None,
                    append: true,
                    clobber: false,
                };
                apply_stderr_append_redirect(&mut ast.commands, &append_redirect);
            }
        }
        Ok(())
    }

    fn apply_compound_err_append_arm(
        &mut self,
        cmd: &CommandNode,
        ast: &mut Ast,
        _prepare_targets: bool,
    ) -> Result<(), ExecuteError> {
        if let Some(redirect) = cmd
            .redirect_err_append
            .as_deref()
            .filter(|r| r.fd.unwrap_or(2) == 2)
        {
            let expanded = self.expand_redirect_target(redirect);
            // subst.c:12663-12668 failglob: abort before anchoring.
            if self.redirect_failglob_aborted() {
                return Err(ExecuteError::ExpansionFailure(1));
            }
            // fd-dup targets (`2>>&1` is still a dup2 in GNU — the append
            // marker on an fd target is ignored) bind at entry; see the
            // redirect_err guard above (rubash#170).
            if redirect_target_fd(&expanded).is_none() {
                let target = self.anchor_compound_redirect_target(&expanded);
                let append_redirect = Redirect {
                    fd: redirect.fd,
                    fd_var: redirect.fd_var.clone(),
                    operator: redirect.operator.clone(),
                    operator_metadata: redirect.operator_metadata.clone(),
                    kind: redirect.kind.clone(),
                    target_metadata: Box::new(crate::parser::WordMetadata::new(
                        0,
                        target.clone(),
                        target.clone(),
                    )),
                    target,
                    target_start_position: None,
                    append: true,
                    clobber: false,
                };
                apply_stderr_append_redirect(&mut ast.commands, &append_redirect);
            }
        }
        Ok(())
    }

    pub(in crate::executor) fn execute_exec(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<i32, ExecuteError> {
        if exec_has_only_redirects(cmd) {
            if let Some(status) = self.execute_stdio_only_exec_redirect_scoped(cmd)? {
                return Ok(status);
            }
        }

        // GNU applies the redirections to a temporary undo scope while
        // `exec` parses its options (redir.c do_redirections with
        // REDIRECTIONS_UNDOABLE for a builtin that may fail): the option
        // diagnostics land in the redirected targets, but when option
        // parsing fails (EX_BADUSAGE) the redirections are undone and the
        // shell keeps its original stdout/stderr (rubash#1230). Only a
        // bare `exec` whose options parse cleanly (the redirects-only
        // branch above) makes them permanent. Snapshot both persistence
        // stores and roll back on EX_BADUSAGE.
        if self.exec_has_no_command_operand_after_expansion(cmd) {
            let saved_env_vars = self.shell_state.env_vars.clone();
            let saved_fd_table = self.fd_table.saved_table();
            // rubash#3917 (PR #3930 review): when the walk would arm
            // kernel placement (the true persistent scope), run it
            // directly and hold the placement undo open across
            // execute_with_io — the scoped entry settles (commits)
            // its placements when the walk returns, which would
            // close the saved displaced occupants before the
            // option-parse verdict is known. GNU keeps the exec
            // undo list until the parse outcome is fixed (redir.c
            // exec_redirection_undo_list): EX_BADUSAGE rolls the
            // redirections — kernel placements included — back; a
            // clean parse commits them.
            let placement_mark =
                if self.builtin_wrapper_depth == 0 && self.owns_process_fd_mutations() {
                    let mark = self.fd_table.placement_mark();
                    self.execute_stdio_only_exec_redirect(cmd, true)?;
                    Some(mark)
                } else {
                    self.execute_stdio_only_exec_redirect_scoped(cmd)?;
                    None
                };
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            // rubash#3401 (face 3): the simulated-exec wait takes the
            // executor, so the env/cwd borrows are cloned locals — the
            // `&mut self` executor arg cannot share the call with
            // `&self.shell_state.*` borrows.
            let exec_env_vars = self.shell_state.env_vars.clone();
            let exec_cwd = self.shell_state.cwd.clone();
            let status = match crate::builtins::exec::execute_with_io(
                Some(&mut *self),
                &cmd.words[1..],
                &exec_env_vars,
                &exec_cwd,
                &mut stdout,
                &mut stderr,
                // No spawn happens on this path (a bare `exec` with
                // redirects only reports option diagnostics); inherit is
                // the no-op value.
                Stdio::inherit(),
                &crate::executor::ChildFdSetup::default(),
            ) {
                Ok(status) => status,
                Err(err) => {
                    // An internal failure must not leave the
                    // process's descriptors placed behind a table
                    // the caller is about to abandon.
                    if let Some(mark) = placement_mark {
                        self.fd_table.rollback_placements(mark);
                    }
                    return Err(err);
                }
            };
            // GNU exec.def reports option errors through builtin_error,
            // which carries the script:line context prefix
            // (redir.tests:53: "./redir.tests: line 53: exec: -1: invalid
            // option"). The builtin face derives that prefix from the
            // same carriers through the shared chain
            // (builtins::diagnostic over builtins::prefix, rubash#3256),
            // so the buffered text already carries the executor's own
            // prefix shape; the literal-"rubash: " rewrite that used to
            // bridge the builtin layer's old hard-coded fallback is
            // gone with the fallback itself.
            // Route the buffered output while the temporary redirections
            // are still in effect (the diagnostics belong in the redirect
            // targets), then undo them if the exec failed.
            self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
            if status == 2 {
                // Roll the kernel placements back BEFORE the
                // snapshot table replaces the live one: the
                // snapshot knows nothing of the dup2s, so without
                // this the process's descriptor stays redirected
                // behind the restored table (the fd_redirects CLI
                // cell: `exec $fd>file` with fd=-1 must keep the
                // shell's original stdout).
                if let Some(mark) = placement_mark {
                    self.fd_table.rollback_placements(mark);
                }
                self.shell_state.env_vars = saved_env_vars;
                self.fd_table = saved_fd_table;
            } else if let Some(mark) = placement_mark {
                self.fd_table.commit_placements(mark);
            }
            return Ok(status);
        }

        // GNU redir.c do_redirections → redir_varassign: `exec cmd {var}>f`
        // still allocates the descriptor and assigns var persistently
        // before running the operand. The stdio-only paths above already
        // covered the no-operand forms; apply the fd_var redirects here so
        // a real operand sees them (and they persist after it exits).
        if self.apply_dynamic_fd_var_redirects(cmd, false, true)? {
            // rubash#2125: a `{var}` apply failure is a do_redirections
            // failure (redir_varassign), reached BEFORE exec_builtin's
            // search/execve — so in POSIX mode it takes the
            // execute_cmd.c:4865-4875 EX_REDIRFAIL jump like every
            // other special-builtin redirect failure, and outside
            // POSIX mode the command simply completes at status 1.
            // It must NOT flow into finish_exec_replacement as a bare
            // status: that path is exec.def's failed_exec, which
            // covers only the search/execve failure and would exit a
            // non-POSIX shell (and wrongly defer to `execfail` in
            // POSIX mode). The mark tells execute_exec_command to
            // complete at status 1 without the replacement finish.
            if self.posix_special_redirect_failure_exits(cmd) {
                return Err(ExecuteError::ExitCode(1));
            }
            self.exec_do_redirections_failed.set(true);
            return Ok(1);
        }

        // GNU redir.c do_redirection_internal applies the command's fd-0
        // input redirections (`exec cat < f`, here-strings, heredocs,
        // `<&N` dups) BEFORE execve, and subst.c command_substitute keeps
        // the shell's fd 0 open inside command substitutions — the exec'd
        // image reads exactly the descriptor the shell carried. rubash#575:
        // the exec builtin's spawn sites never set a child stdin, and std's
        // Command::output() defaults stdin to Stdio::null(), so a
        // `$(exec cat)` read EOF where WSL bash 5.3.0 reads the outer
        // stdin. Bind the node's input redirects for the spawn's duration —
        // the same primitives with_command_input_redirects uses for
        // compound bodies — resolve the child handle from the bound state
        // (see exec_inherited_stdin), then unwind the shell's fd 0.
        if let Some(message) = self.compound_stdin_open_failure(cmd) {
            let mut stderr = Vec::new();
            writeln!(&mut stderr, "{message}")?;
            self.write_redirected_command_stderr(cmd, &stderr)?;
            self.exit_code = 1;
            return Ok(1);
        }
        // rubash#2030: the same dup preflight the compound wrappers run —
        // an `exec` whose `<&N` source is unbound fails EBADF (`N: Bad
        // file descriptor`, redir.c:1179 dup2 + redir.c:149-158
        // redirection_error), the command is not exec'd, and the shell
        // continues at status 1 (GNU exec.def exec_builtin: a failed
        // do_redirections returns before the execve).
        if let Some((index, name, cannot_duplicate, is_undo_save_emfile)) =
            self.compound_dup_bad_fd(cmd)
        {
            self.abandon_compound_for_dup_bad_fd::<()>(
                cmd,
                index,
                &name,
                cannot_duplicate,
                is_undo_save_emfile,
            )?;
            return Ok(1);
        }
        // `<&N` dups and numbered input redirects are real descriptor
        // operations on the spawn's fd table (the numbered path already
        // applies them for compounds; open_compound_numbered_input_redirects
        // deliberately covers fd-0 dups).
        let saved_numbered = self.open_compound_numbered_input_redirects(cmd)?;
        let guard = self.bind_command_fd0_input(cmd)?;
        let status = self.execute_exec_spawn(cmd);
        if let Some(guard) = guard {
            self.restore_command_fd0_input(guard);
        }
        self.restore_compound_numbered_input_redirects(saved_numbered);
        // rubash#1493: an `exec`ed command that died by a signal inside a
        // subshell — GNU's forked subshell was replaced by the command,
        // and the PARENT shell's waitchld reports the job's death at the
        // next notification point (jobs.c:4625 notify_of_job_status:
        // `<pid> File size limit exceeded ( <subshell text> )`). The exec
        // spawn helpers flatten the wait status to 128+signal, so the
        // death is handed back through the builtin's record. At the top
        // level there is nothing to report (GNU's shell is gone — it WAS
        // the exec'd process), hence the subshell gate. The notice text
        // is the WHOLE subshell command recorded at subshell entry
        // (shell_state.subshell_source_text) — GNU's dead job IS the
        // parens command, so pretty_print_job renders all of it. The
        // last-member convention of signal_notice_command_text remains
        // as the fallback for entries that recorded no text (respawned
        // child executors).
        if let Some((pid, signal)) = crate::builtins::exec::take_last_exec_signal_death() {
            if self.shell_state.subshell_depth.get() > 0 {
                let text = self
                    .shell_state
                    .subshell_source_text
                    .clone()
                    .unwrap_or_else(|| self.signal_notice_command_text(cmd));
                self.note_child_signal_death(pid, signal, text, true);
            }
        }
        status
    }

    /// rubash#1175: the gates for a true execve at the tail arm of
    /// execute_exec_spawn. Every condition is an invariant the new
    /// image depends on; any failure keeps the spawn-and-wait
    /// simulation, whose observable behavior is already GNU-shaped
    /// apart from the PID itself:
    /// - the host binary opted in (a library host's process is not
    ///   the shell's to replace);
    /// - this executor owns the process image — fork-copy clones
    ///   (comsub / pipeline stage / read) share the real shell's
    ///   process and must never execve it away;
    /// - no flat-subshell frame is live on this executor
    ///   (subshell_depth > 0): `( exec ... )` runs in-process here,
    ///   while GNU's forked subshell is what gets replaced;
    /// - fds 0/1/2 are exactly the process's own inherited descriptors
    ///   and no other modeled fd is open: a modeled redirect, capture,
    ///   or numbered fd has no real descriptor to hand the new image.
    ///   (The command's own output redirects are handled by the
    ///   earlier arms of execute_exec_spawn and never reach here; its
    ///   fd-0 input redirects were bound by execute_exec's guard and
    ///   show up in the fd table, failing the fd-0 check.)
    /// - no /dev/fd or /dev/std* word operands: those name modeled
    ///   descriptors the materializer below resolves per-spawn.
    #[cfg(unix)]
    fn exec_image_replacement_applies(&self, cmd: &CommandNode) -> bool {
        crate::builtins::exec::process_replacement_enabled()
            && self.owns_process_image
            && self.shell_state.subshell_depth.get() == 0
            && self.stdout_capture.is_none()
            && self.stderr_capture.is_none()
            && !crate::executor::shell_options::stdout_capture_active()
            && matches!(
                self.fd_table.write_endpoint(1),
                Some(FdWriteEndpoint::Stdout) | Some(FdWriteEndpoint::File(_))
            )
            && matches!(
                self.fd_table.write_endpoint(2),
                Some(FdWriteEndpoint::Stderr) | Some(FdWriteEndpoint::File(_))
            )
            && !self.fd_table.is_closed(0)
            && !self.fd_table.is_closed(1)
            && !self.fd_table.is_closed(2)
            && match self.fd_table.entries.get(&0) {
                Some(entry) => {
                    !entry.closed
                        && matches!(
                            entry.read,
                            Some(FdReadEndpoint::InheritedProcessStdin)
                                | Some(FdReadEndpoint::File(_))
                        )
                }
                None => true,
            }
            && self
                .fd_table
                .entries
                .iter()
                .all(|(fd, entry)| *fd <= 2 || entry.closed)
            && !cmd.words[1..].iter().any(|word| {
                word.starts_with("/dev/fd/")
                    || matches!(word.as_str(), "/dev/stdin" | "/dev/stdout" | "/dev/stderr")
            })
    }

    /// rubash#1175: attempt a true image replacement for an exec whose
    /// own stdio redirects were just resolved by a spawn arm (the arm
    /// opened the target file itself). `stdout`/`stderr` carry the arm's
    /// binding for that descriptor; the other descriptors resolve from
    /// the live fd table exactly like the tail arm. None keeps the
    /// arm's spawn-and-wait simulation.
    #[cfg(unix)]
    fn try_exec_image_replacement_with_stdio(
        &mut self,
        cmd: &CommandNode,
        stdout: Option<Stdio>,
        stderr: Option<Stdio>,
        setup: &crate::executor::ChildFdSetup,
    ) -> Option<Result<i32, ExecuteError>> {
        if !self.exec_image_replacement_applies(cmd) {
            return None;
        }
        let stdin = self.exec_inherited_stdin().ok()?;
        let stdout = match stdout {
            Some(stdio) => stdio,
            None => self.exec_inherited_stdio(1).ok()?,
        };
        let stderr = match stderr {
            Some(stdio) => stdio,
            None => self.exec_inherited_stdio(2).ok()?,
        };
        // rubash#2179: a successful replacement ends this process
        // lifetime; complete any outstanding output-procsub feeds
        // first. (A decline inside replace_process_image leaves the
        // shell running with the payloads already delivered — the
        // state GNU is in at this point by construction.)
        self.drain_procsub_feeds();
        let status = crate::builtins::exec::replace_process_image(
            &cmd.words[1..],
            &self.shell_state.env_vars,
            &self.shell_state.cwd,
            Some((stdin, stdout, stderr)),
            setup,
        )?;
        Some(match status {
            Ok(status) => Ok(status),
            Err(error) => Err(ExecuteError::from(error)),
        })
    }

    /// The spawn arms of execute_exec, run with the command's fd-0 input
    /// redirects already bound (see the guard in execute_exec). Every arm
    /// passes the child stdin resolved by exec_inherited_stdin explicitly —
    /// none of the spawn helpers may rely on std's defaults.
    fn execute_exec_spawn(&mut self, cmd: &CommandNode) -> Result<i32, ExecuteError> {
        // GNU redir.c do_redirection_internal (redir.c:767+) walks the
        // command's WHOLE redirect list in parse order before
        // exec_builtin (builtins/exec.def:231) hands the bound
        // descriptors to shell_execve (execute_cmd.c:6126): every
        // output target opens at its own list position, and each fd's
        // binding is whatever the walk last assigned it — a dup
        // resolves against the bindings the walk has already made,
        // and an fd >= 3 target is created even though no stdio slot
        // consumes it. The pre-#2821 spawn consulted only the scalar
        // mirror fields (redirect_out / append / redirect_err /
        // redirect_err_append) and returned from the first matching
        // arm, so at most one redirection ever applied (rubash#2821),
        // and a `>&fd` / `>&-` mirror target was opened as a literal
        // file name (rubash#2803: TRANSLATE_REDIRECT at redir.c:803-870
        // classifies the word — digits are r_duplicating_output, `-`
        // is r_close_this, a non-numeric word at redirector 1 is
        // r_err_and_out). Input-side entries were bound by
        // execute_exec's guards before this walk.
        let mut bindings: std::collections::HashMap<u32, ExecSpawnBinding> =
            std::collections::HashMap::new();
        bindings.insert(1, self.exec_spawn_table_binding(1));
        bindings.insert(2, self.exec_spawn_table_binding(2));
        // rubash#3311: fd >= 3 output targets this walk opened, by list
        // position — the shared fd delivery below stamps/pins THESE
        // descriptions for the child instead of opening them again.
        let mut preopened: std::collections::HashMap<usize, Rc<FileFd>> =
            std::collections::HashMap::new();
        for (position, redirect) in cmd.redirects.iter().enumerate() {
            if redirect.fd_var.is_some()
                || crate::executor::support_names::is_injected_group_redirect(redirect)
            {
                continue;
            }
            let target = self.expand_redirect_target(redirect);
            match redirect.kind {
                crate::parser::RedirectKind::Output
                | crate::parser::RedirectKind::Append
                | crate::parser::RedirectKind::ClobberOutput => {
                    let fd = redirect.fd.unwrap_or(1);
                    if is_closed_redirect_target(&target) {
                        bindings.insert(fd, ExecSpawnBinding::Closed);
                        continue;
                    }
                    // rubash#3104: the append open is a name-
                    // consumption boundary — master's scalar append
                    // arms folded raw-byte pairs via
                    // redirect_target_filesystem_path; the walk keeps
                    // that conversion (exec_spawn_open_output).
                    let file = self.exec_spawn_open_output(
                        redirect,
                        &target,
                        matches!(redirect.kind, crate::parser::RedirectKind::Append),
                    )?;
                    // rubash#2635: the open above is GNU's redir_open
                    // (the target now exists); the dup2 onto a
                    // redirector at/above the soft limit fails EBADF.
                    if self.redirect_fd_over_limit(fd) {
                        return self.exec_spawn_limit_failure(fd);
                    }
                    if fd >= 3 {
                        preopened.insert(
                            position,
                            FileFd::from_file(file.try_clone()?, target.clone().into()),
                        );
                    }
                    bindings.insert(
                        fd,
                        ExecSpawnBinding::File(std::rc::Rc::new(file), Some(target)),
                    );
                }
                crate::parser::RedirectKind::CombinedOutput
                | crate::parser::RedirectKind::CombinedAppend => {
                    if is_closed_redirect_target(&target) {
                        continue;
                    }
                    let file = self.exec_spawn_open_output(
                        redirect,
                        &target,
                        matches!(redirect.kind, crate::parser::RedirectKind::CombinedAppend),
                    )?;
                    let binding = ExecSpawnBinding::File(std::rc::Rc::new(file), Some(target));
                    bindings.insert(1, binding.clone());
                    bindings.insert(2, binding);
                }
                crate::parser::RedirectKind::DuplicateOutput => {
                    let fd = redirect.fd.unwrap_or(1);
                    if is_closed_redirect_target(&target) {
                        bindings.insert(fd, ExecSpawnBinding::Closed);
                        continue;
                    }
                    if let Some((source_fd, move_source)) = redirect_target_fd_and_move(&target) {
                        if source_fd == fd {
                            continue;
                        }
                        if self.redirect_fd_over_limit(fd) {
                            return self.exec_spawn_limit_failure(source_fd);
                        }
                        let binding = match bindings.get(&source_fd) {
                            Some(binding) => binding.clone(),
                            None => self.exec_spawn_table_binding(source_fd),
                        };
                        bindings.insert(fd, binding);
                        if move_source {
                            bindings.insert(source_fd, ExecSpawnBinding::Closed);
                        }
                        continue;
                    }
                    // TRANSLATE_REDIRECT (redir.c:832-838): a
                    // non-numeric WORD at redirector 1 is
                    // r_err_and_out — one open, both std fds share it.
                    if fd == 1 {
                        let path = target.strip_prefix('&').unwrap_or(&target).to_string();
                        let file = self.exec_spawn_open_output(redirect, &path, redirect.append)?;
                        let binding = ExecSpawnBinding::File(std::rc::Rc::new(file), Some(path));
                        bindings.insert(1, binding.clone());
                        bindings.insert(2, binding);
                    }
                    // Other non-numeric dup targets are
                    // AMBIGUOUS_REDIRECT, reported by the prechecks.
                }
                crate::parser::RedirectKind::CloseOutput => {
                    let fd = redirect.fd.unwrap_or(1);
                    bindings.insert(fd, ExecSpawnBinding::Closed);
                }
                _ => {}
            }
        }
        let fd1 = bindings
            .get(&1)
            .cloned()
            .unwrap_or(ExecSpawnBinding::Ambient(1));
        let fd2 = bindings
            .get(&2)
            .cloned()
            .unwrap_or(ExecSpawnBinding::Ambient(2));
        let (setup, parent_side_dups) = self.exec_child_fd_setup(cmd, preopened);
        // Pure-ambient: neither std fd was rebound by the walk or
        // resolved to a file/closed fd-table endpoint — the
        // historical tail (image replacement, capture routing)
        // applies verbatim.
        let status = if matches!(fd1, ExecSpawnBinding::Ambient(1))
            && matches!(fd2, ExecSpawnBinding::Ambient(2))
        {
            self.execute_exec_spawn_tail(cmd, &setup)
        } else {
            self.execute_exec_spawn_bound(cmd, fd1, fd2, &setup)
        };
        // The child holds its own copies (GNU's open -> exec; the
        // simulation's spawn resolved above).
        for dup in parent_side_dups {
            crate::fd::close_handle(dup);
        }
        status
    }

    /// rubash#3311/#3313: the descriptor set the exec'd image
    /// inherits beyond the std slots the spawn arms compose. GNU
    /// exec_builtin (builtins/exec.def:231) calls shell_execve on the
    /// shell's own table after execute_builtin_or_function ran
    /// do_redirections (execute_cmd.c:5606, made permanent for exec at
    /// execute_cmd.c:5624): every fd >= 3 the command opened (redir.c:949
    /// redir_open) or an earlier `exec N>f` bound survives at its
    /// number, and a `<&-` slot (redir.c:1239 r_close_this) is simply
    /// closed. This is the plain disk command's delivery
    /// (collect_external_fd_delivery — env transport for rubash
    /// children, unix pins for foreign ones) collected for the
    /// builtin's own Command, with `preopened` handing it the walk's
    /// fd >= 3 descriptions; fd 0 joins `close_fds` when the table
    /// holds it closed (exec_stdin_closed). Returns the parent-side
    /// duplicates the caller closes after the spawn.
    fn exec_child_fd_setup(
        &mut self,
        cmd: &CommandNode,
        mut preopened: std::collections::HashMap<usize, Rc<FileFd>>,
    ) -> (crate::executor::ChildFdSetup, Vec<crate::fd::HANDLE>) {
        // The scratch Command is never spawned: it only records the
        // delivery's env stamps, read back below.
        let mut scratch = std::process::Command::new("rubash-exec-fd-delivery");
        let delivery =
            self.collect_external_fd_delivery(cmd, &mut scratch, None, Some(&mut preopened));
        let env = scratch
            .get_envs()
            .map(|(key, value)| (key.to_os_string(), value.map(|value| value.to_os_string())))
            .collect();
        let mut close_fds = Vec::new();
        if cfg!(unix) && self.exec_stdin_closed() {
            close_fds.push(0);
        }
        // rubash#3286: the exec faces' Command is built inside
        // builtins/exec.rs where stamp_spawn_cwd cannot reach — the
        // cwd stamp rides the setup so external_exec_process replays
        // the same three outcomes (path / anchor fchdir / unstamped).
        let cwd_stamp = self.spawn_cwd_stamp();
        (
            crate::executor::ChildFdSetup::new(env, delivery.pins, close_fds, cwd_stamp),
            delivery.parent_side_dups,
        )
    }

    /// One output open of the exec spawn walk at its list position
    /// (GNU redir.c:949 redir_open): a `/dev/full` target opens the
    /// device where the platform has it (open_spawn_full_device —
    /// rubash#3312: the #1898 stand-in sink absorbed the image's
    /// writes, so `exec /bin/echo hi >/dev/full` exited 0 silently);
    /// append forms open O_APPEND through the filesystem-path fold
    /// (rubash#3104); everything else takes the noclobber-aware
    /// create.
    fn exec_spawn_open_output(
        &self,
        redirect: &crate::parser::Redirect,
        target: &str,
        append: bool,
    ) -> Result<std::fs::File, ExecuteError> {
        if let Some(file) =
            crate::executor::external_redirects::open_spawn_full_device(target, append)
        {
            return Ok(file);
        }
        if append {
            // rubash#3286: the append open is a classified open, not
            // a raw mapped-path open — the raw open_redirect_append
            // bypassed the registry (rubash#1964) and the cwd anchor,
            // so an append to an existing FIFO from a deleted cwd died
            // ENOENT at the dead string path instead of rendezvousing
            // through the anchor (open_append_target_for's Filesystem
            // arm opens via the anchor; GNU redir.c:725 redir_open).
            // The redirect-aware form resolves the node's own recorded
            // transport spelling (rubash#3372).
            return Ok(self.open_append_target_for(Some(redirect), target)?);
        }
        Ok(self.create_redirect_output_for(Some(redirect), target, redirect.clobber)?)
    }

    /// One fd's spawn binding resolved from the fd table (see
    /// ExecSpawnBinding): a File endpoint materializes as a dup of
    /// its handle, a FullDevice endpoint as the opened device where
    /// the platform has one, a closed entry as Closed, anything
    /// else stays Ambient.
    fn exec_spawn_table_binding(&self, fd: u32) -> ExecSpawnBinding {
        match self.fd_table.write_endpoint(fd) {
            Some(FdWriteEndpoint::File(file_fd)) => {
                match crate::fd::duplicate_handle_inheritable(file_fd.handle) {
                    Ok(dup) => ExecSpawnBinding::File(
                        std::rc::Rc::new(crate::fd::handle_to_file(dup)),
                        Some(file_fd.path.to_string_lossy().into_owned()),
                    ),
                    Err(_) => ExecSpawnBinding::Ambient(fd),
                }
            }
            // rubash#3985: a /dev/full table binding materializes as
            // the opened device (the #2550 full_device_stdio_slot
            // precedent in the external planner): GNU's image
            // inherits the descriptor do_redirections bound
            // (redir.c:237), so the exec'd child's own write fails
            // ENOSPC. Ambient here would hand the child the
            // process's own descriptor at this number — an unrelated
            // transient — and the payload leaked there with status
            // 0. Where no device backs the spelling the binding
            // stays Ambient, as before.
            Some(FdWriteEndpoint::FullDevice) => {
                match crate::executor::external_redirects::open_spawn_full_device(
                    "/dev/full",
                    false,
                ) {
                    Some(file) => ExecSpawnBinding::File(
                        std::rc::Rc::new(file),
                        Some("/dev/full".to_string()),
                    ),
                    None => ExecSpawnBinding::Ambient(fd),
                }
            }
            _ if self.fd_table.has_entry(fd) && !self.fd_table.is_open_for_write(fd) => {
                ExecSpawnBinding::Closed
            }
            _ => ExecSpawnBinding::Ambient(fd),
        }
    }

    /// rubash#2635: a redirector-limit failure in the spawn walk —
    /// the exec does not spawn and the shell continues at status 1,
    /// so the failure joins the ExecuteError::IoError channel (the
    /// same channel a failed redir_open takes from this walk): the
    /// top-level handler renders `{name_fd}: Bad file descriptor`
    /// (redirection_error, redir.c:149-176; file arms name the
    /// redirector, dup arms the source) and routes it through the
    /// fd-2 binding the entries BEFORE the failing one established
    /// (write_redirect_diagnostic_routed locates this failure by its
    /// fd number). Returning a plain status instead would read as
    /// "the exec'd program ran and exited 1" and end the shell.
    fn exec_spawn_limit_failure(&mut self, name_fd: u32) -> Result<i32, ExecuteError> {
        self.exit_code = 1;
        Err(ExecuteError::IoError(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("{name_fd}: Bad file descriptor"),
        )))
    }

    /// Resolve one spawn binding to a concrete child Stdio for
    /// `slot`. An Ambient binding naming a DIFFERENT fd is a dup of
    /// that fd's object (GNU's dup2 snapshot): Stdio::inherit() is
    /// slot-relative and would hand the child this slot's own
    /// process descriptor instead, so cross-slot ambients resolve
    /// through the source's endpoint — a real dup of the process
    /// descriptor for the standard markers (the external spawn's
    /// dup_process_handle mechanism, rubash#279).
    fn exec_spawn_stdio(
        &self,
        slot: u32,
        binding: &ExecSpawnBinding,
    ) -> Result<Stdio, ExecuteError> {
        match binding {
            ExecSpawnBinding::File(file, _) => Ok(Stdio::from(file.as_ref().try_clone()?)),
            ExecSpawnBinding::Closed => Ok(Stdio::null()),
            ExecSpawnBinding::Ambient(fd) if *fd == slot => self.exec_inherited_stdio(*fd),
            ExecSpawnBinding::Ambient(fd) => {
                let fd = *fd;
                match self.fd_table.write_endpoint(fd) {
                    Some(FdWriteEndpoint::File(file_fd)) => {
                        let dup = crate::fd::duplicate_handle_inheritable(file_fd.handle)?;
                        Ok(Stdio::from(crate::fd::handle_to_file(dup)))
                    }
                    Some(FdWriteEndpoint::Stderr) => Ok(Stdio::from(
                        crate::executor::external_redirects::dup_process_handle(2)?,
                    )),
                    Some(FdWriteEndpoint::Stdout) if slot == 1 => self.exec_inherited_stdio(1),
                    Some(FdWriteEndpoint::Stdout) => Ok(Stdio::from(
                        crate::executor::external_redirects::dup_process_handle(1)?,
                    )),
                    _ => Ok(Stdio::from(
                        crate::executor::external_redirects::dup_process_handle(fd)?,
                    )),
                }
            }
        }
    }

    /// The exec spawn for a command whose walk (or the ambient fd
    /// table) bound at least one std fd to a file or a closed
    /// descriptor: compose the child's stdio from the bindings —
    /// GNU's image inherits exactly the descriptors do_redirections
    /// left bound (execute_cmd.c:6126 shell_execve).
    fn execute_exec_spawn_bound(
        &mut self,
        cmd: &CommandNode,
        fd1: ExecSpawnBinding,
        fd2: ExecSpawnBinding,
        setup: &crate::executor::ChildFdSetup,
    ) -> Result<i32, ExecuteError> {
        // rubash#1175: with both std fds resolving to real
        // descriptors, attempt the true image replacement first (the
        // helper's gates decline captured or otherwise unfit
        // contexts, keeping the simulation below).
        #[cfg(unix)]
        if !matches!(fd1, ExecSpawnBinding::Closed) && !matches!(fd2, ExecSpawnBinding::Closed) {
            if let (Ok(stdout), Ok(stderr)) = (
                self.exec_spawn_stdio(1, &fd1),
                self.exec_spawn_stdio(2, &fd2),
            ) {
                if let Some(result) = self.try_exec_image_replacement_with_stdio(
                    cmd,
                    Some(stdout),
                    Some(stderr),
                    setup,
                ) {
                    return result;
                }
            }
        }
        let fd1_path = match &fd1 {
            ExecSpawnBinding::File(_, path) => path.clone(),
            _ => None,
        };
        let (exec_args, dev_ops, _proc_ops) = self.materialize_exec_operands(
            cmd,
            &cmd.words[1..],
            crate::executor::dev_fd_operands::DevOperandStdin::FdTable,
            match &fd1_path {
                Some(path) => crate::executor::dev_fd_operands::DevOperandStdout::Path(
                    shell_path_to_windows(path, &self.shell_state.env_vars),
                ),
                None => crate::executor::dev_fd_operands::DevOperandStdout::FdTable,
            },
        );
        let child_stdin = self.exec_inherited_stdin()?;
        // rubash#3401 (face 3): the simulated-exec wait takes the
        // executor, so the env/cwd borrows are cloned locals — the
        // `&mut self` executor arg cannot share the call with
        // `&self.shell_state.*` borrows.
        let exec_env_vars = self.shell_state.env_vars.clone();
        let exec_cwd = self.shell_state.cwd.clone();
        let status = if matches!(fd1, ExecSpawnBinding::Ambient(1))
            && self.fd_table.write_endpoint(1) == Some(FdWriteEndpoint::Stdout)
            && (self.stdout_capture.is_some()
                || crate::executor::shell_options::stdout_capture_active())
        {
            // fd 1 is the surrounding capture pipe (a pipeline stage
            // or command substitution): the child runs piped, its
            // stdout folds into the capture, and fd 2 keeps its own
            // binding — rubash#2395: a stage that pre-bound fd 2 to a
            // file (its own `2>file`, claimed pre-wired so the driver
            // never routes captured bytes there) must see the bytes
            // land in that file, not in the stage's stderr capture.
            match &fd2 {
                ExecSpawnBinding::File(file, _) => {
                    let mut diag = file.as_ref().try_clone()?;
                    crate::builtins::exec::execute_with_io(
                        Some(&mut *self),
                        &exec_args,
                        &exec_env_vars,
                        &exec_cwd,
                        &mut crate::executor::GlobalStdout,
                        &mut diag,
                        child_stdin,
                        setup,
                    )?
                }
                ExecSpawnBinding::Ambient(1) => crate::builtins::exec::execute_with_io(
                    Some(&mut *self),
                    &exec_args,
                    &exec_env_vars,
                    &exec_cwd,
                    &mut crate::executor::GlobalStdout,
                    &mut crate::executor::GlobalStdout,
                    child_stdin,
                    setup,
                )?,
                ExecSpawnBinding::Closed => crate::builtins::exec::execute_with_io(
                    Some(&mut *self),
                    &exec_args,
                    &exec_env_vars,
                    &exec_cwd,
                    &mut crate::executor::GlobalStdout,
                    &mut std::io::sink(),
                    child_stdin,
                    setup,
                )?,
                _ => {
                    // rubash#3401 (face 3): the diag-capture helper's
                    // closure cannot carry the `&mut self` executor arg
                    // while `self.stderr_capture` is mutably borrowed,
                    // so the take/restore is inlined here.
                    let mut capture = self.stderr_capture.take();
                    // The slot is restored BEFORE the error propagates —
                    // the old helper guaranteed this (a failed spawn must
                    // not orphan the capture); a `?` inside the block
                    // would skip the restore.
                    let result = {
                        let mut target = match capture.as_mut() {
                            Some(buffer) => ExecDiagStderr::Capture(buffer),
                            None => ExecDiagStderr::Process(std::io::stderr()),
                        };
                        crate::builtins::exec::execute_with_io(
                            Some(&mut *self),
                            &exec_args,
                            &exec_env_vars,
                            &exec_cwd,
                            &mut crate::executor::GlobalStdout,
                            &mut target,
                            child_stdin,
                            setup,
                        )
                    };
                    self.stderr_capture = capture;
                    result?
                }
            }
        } else {
            // Direct composition: both std fds resolve to concrete
            // descriptors (files, ambient objects, or genuinely
            // closed slots via the spawner's pre_exec close).
            let child_stdout = self.exec_spawn_stdio(1, &fd1)?;
            let child_stderr = self.exec_spawn_stdio(2, &fd2)?;
            let mut close_fds: Vec<u32> = Vec::new();
            if matches!(fd1, ExecSpawnBinding::Closed) {
                close_fds.push(1);
            }
            if matches!(fd2, ExecSpawnBinding::Closed) {
                close_fds.push(2);
            }
            // The builtin's own stdout writer (printenv / help
            // faces) follows fd 1's binding.
            let mut stdout_file;
            let mut stdout_sink;
            let mut stdout_err;
            let mut stdout_writer: &mut dyn std::io::Write = match &fd1 {
                ExecSpawnBinding::File(file, _) => {
                    stdout_file = file.as_ref().try_clone()?;
                    &mut stdout_file
                }
                ExecSpawnBinding::Closed => {
                    stdout_sink = std::io::sink();
                    &mut stdout_sink
                }
                // fd 1 dup'd the process stderr object (`exec ... 1>&2`
                // running a builtin operand): the builtin's own writes
                // follow it there, not to the stdout channel.
                ExecSpawnBinding::Ambient(src)
                    if matches!(
                        self.fd_table.write_endpoint(*src),
                        Some(FdWriteEndpoint::Stderr)
                    ) || (self.fd_table.write_endpoint(*src).is_none() && *src == 2) =>
                {
                    stdout_err = std::io::stderr();
                    &mut stdout_err
                }
                _ => &mut crate::executor::GlobalStdout,
            };
            // The diagnostic writer follows fd 2's binding.
            match &fd2 {
                ExecSpawnBinding::File(file, _) => {
                    let mut diag = file.as_ref().try_clone()?;
                    crate::builtins::exec::execute_with_child_stdio_closing(
                        Some(&mut *self),
                        &exec_args,
                        &exec_env_vars,
                        &exec_cwd,
                        &mut stdout_writer,
                        &mut diag,
                        child_stdout,
                        child_stderr,
                        child_stdin,
                        &close_fds,
                        setup,
                    )?
                }
                ExecSpawnBinding::Closed => {
                    crate::builtins::exec::execute_with_child_stdio_closing(
                        Some(&mut *self),
                        &exec_args,
                        &exec_env_vars,
                        &exec_cwd,
                        &mut stdout_writer,
                        &mut std::io::sink(),
                        child_stdout,
                        child_stderr,
                        child_stdin,
                        &close_fds,
                        setup,
                    )?
                }
                ExecSpawnBinding::Ambient(1) => {
                    // fd 2 dup'd fd 1's ambient object: the
                    // diagnostic writer is that object (a bound
                    // file's clone, or the process stdout channel).
                    match self.fd_table.write_endpoint(1) {
                        Some(FdWriteEndpoint::File(file_fd)) => {
                            let dup = crate::fd::duplicate_handle_inheritable(file_fd.handle)?;
                            let mut diag = crate::fd::handle_to_file(dup);
                            crate::builtins::exec::execute_with_child_stdio_closing(
                                Some(&mut *self),
                                &exec_args,
                                &exec_env_vars,
                                &exec_cwd,
                                &mut stdout_writer,
                                &mut diag,
                                child_stdout,
                                child_stderr,
                                child_stdin,
                                &close_fds,
                                setup,
                            )?
                        }
                        _ => crate::builtins::exec::execute_with_child_stdio_closing(
                            Some(&mut *self),
                            &exec_args,
                            &exec_env_vars,
                            &exec_cwd,
                            &mut stdout_writer,
                            &mut crate::executor::GlobalStdout,
                            child_stdout,
                            child_stderr,
                            child_stdin,
                            &close_fds,
                            setup,
                        )?,
                    }
                }
                _ => {
                    // rubash#3401 (face 3): the diag-capture helper's
                    // closure cannot carry the `&mut self` executor arg,
                    // so the take/restore is inlined here. The slot is
                    // restored BEFORE the error propagates — a `?` inside
                    // the block would orphan the capture on a failed spawn.
                    let mut capture = self.stderr_capture.take();
                    let result = {
                        let mut target = match capture.as_mut() {
                            Some(buffer) => ExecDiagStderr::Capture(buffer),
                            None => ExecDiagStderr::Process(std::io::stderr()),
                        };
                        crate::builtins::exec::execute_with_child_stdio_closing(
                            Some(&mut *self),
                            &exec_args,
                            &exec_env_vars,
                            &exec_cwd,
                            &mut stdout_writer,
                            &mut target,
                            child_stdout,
                            child_stderr,
                            child_stdin,
                            &close_fds,
                            setup,
                        )
                    };
                    self.stderr_capture = capture;
                    result?
                }
            }
        };
        self.finish_dev_fd_operands(dev_ops);
        Ok(status)
    }

    /// The historical tail of the exec spawn, kept for the
    /// pure-ambient case (the walk rebound neither std fd and the fd
    /// table holds no file/closed endpoint for them): image
    /// replacement plus the capture-aware spawn, unchanged. The
    /// ordered walk in execute_exec_spawn has already opened every
    /// numbered output entry, so the apply_no_output pass the tail
    /// used to need no longer runs here.
    fn execute_exec_spawn_tail(
        &mut self,
        cmd: &CommandNode,
        setup: &crate::executor::ChildFdSetup,
    ) -> Result<i32, ExecuteError> {
        // rubash#1175: with every gate in exec_image_replacement_applies
        // satisfied, replace this process's image for real (GNU
        // shell_execve) instead of simulating it with a child whose PID
        // differs from the shell's. A None result keeps the simulation
        // below for the shapes replace_process_image declines.
        #[cfg(unix)]
        if self.exec_image_replacement_applies(cmd) {
            // rubash#1175 redirected forms: hand the new image the fd
            // table's live bindings resolved to real descriptors (an
            // ambient `exec >log` or a group redirect bound fd 1 to a
            // File endpoint — GNU's image inherits exactly that file).
            let stdio = match (
                self.exec_inherited_stdin(),
                self.exec_inherited_stdio(1),
                self.exec_inherited_stdio(2),
            ) {
                (Ok(stdin), Ok(stdout), Ok(stderr)) => Some((stdin, stdout, stderr)),
                _ => None,
            };
            // If a live binding could not be resolved to a real
            // descriptor, keep the simulation rather than replacing
            // with the wrong (inherited) descriptors.
            if let Some(stdio) = stdio {
                // rubash#2179: complete outstanding output-procsub
                // feeds before a replacement ends this process
                // lifetime (see try_exec_image_replacement_with_stdio).
                self.drain_procsub_feeds();
                if let Some(status) = crate::builtins::exec::replace_process_image(
                    &cmd.words[1..],
                    &self.shell_state.env_vars,
                    &self.shell_state.cwd,
                    Some(stdio),
                    setup,
                ) {
                    return Ok(status?);
                }
            }
        }
        // GNU exec.def exec_builtin -> shell_execve (execute_cmd.c:6126):
        // the exec'd program inherits the shell's fd 1 — inside a command
        // substitution that descriptor IS the capture pipe (subst.c:7143
        // command_substitute dup2'd it before the body ran), so
        // `exec prog` at the end of a script captured via `$(script)` feeds
        // the capture, not the console (rubash#193: rbenv's
        // `exec rbenv---version`). An fd-1 Stdout endpoint with an active
        // in-process capture has no inheritable OS handle, so run the child
        // piped and forward its bytes through the capture-aware sink — the
        // same shape run_external_command_substitution uses for external
        // comsub bodies.
        let fd1_lands_in_capture = self.fd_table.write_endpoint(1) == Some(FdWriteEndpoint::Stdout)
            && (self.stdout_capture.is_some()
                || crate::executor::shell_options::stdout_capture_active());
        let (exec_args, dev_ops, _proc_ops) = self.materialize_exec_operands(
            cmd,
            &cmd.words[1..],
            crate::executor::dev_fd_operands::DevOperandStdin::FdTable,
            crate::executor::dev_fd_operands::DevOperandStdout::FdTable,
        );
        // rubash#3401 (face 3): same executor-threading borrow split as
        // execute_exec_spawn above — the env/cwd borrows are cloned
        // locals for the `&mut self` executor arg.
        let exec_env_vars = self.shell_state.env_vars.clone();
        let exec_cwd = self.shell_state.cwd.clone();
        let status = if fd1_lands_in_capture {
            // `exec cmd 2>&1` inside the substitution resolves fd 2 to the
            // same Stdout endpoint — its diagnostics join the capture too;
            // a plain fd 2 stays the terminal stream.
            if self.fd_table.write_endpoint(2) == Some(FdWriteEndpoint::Stdout) {
                // The stdin resolve is hoisted out of the call's argument
                // list: `Some(&mut *self)` activates its mutable reborrow
                // at once (no two-phase borrow through `Some`), so a later
                // `self.exec_inherited_stdin()?` argument would be E0502
                // — the else branch below hoists it the same way.
                let child_stdin = self.exec_inherited_stdin()?;
                crate::builtins::exec::execute_with_io(
                    Some(&mut *self),
                    &exec_args,
                    &exec_env_vars,
                    &exec_cwd,
                    &mut crate::executor::GlobalStdout,
                    &mut crate::executor::GlobalStdout,
                    child_stdin,
                    setup,
                )?
            } else {
                // rubash#2395: the child's piped stderr belongs to the
                // executor's fd-2 stream — under an armed stderr
                // capture that is the capture, not the process stderr
                // (the pipeline driver's redirect application owns
                // those bytes; writing them to the terminal dropped
                // the stage's `2>/dev/null` on the floor).
                let child_stdin = self.exec_inherited_stdin()?;
                // rubash#3401 (face 3): the diag-capture helper's
                // closure cannot carry the `&mut self` executor arg, so
                // the take/restore is inlined here; the slot is restored
                // BEFORE the error propagates (a `?` inside the block
                // would orphan the capture on a failed spawn).
                let mut capture = self.stderr_capture.take();
                let result = {
                    let mut target = match capture.as_mut() {
                        Some(buffer) => ExecDiagStderr::Capture(buffer),
                        None => ExecDiagStderr::Process(std::io::stderr()),
                    };
                    crate::builtins::exec::execute_with_io(
                        Some(&mut *self),
                        &exec_args,
                        &exec_env_vars,
                        &exec_cwd,
                        &mut crate::executor::GlobalStdout,
                        &mut target,
                        child_stdin,
                        setup,
                    )
                };
                self.stderr_capture = capture;
                result?
            }
        } else {
            // GNU exec.def: `exec cmd` runs cmd in the shell's current fd
            // context — a group/ambient redirect already bound on the fd
            // table (`${THIS_SH} script >file`, `{ exec cmd; } >file`) must
            // reach the spawned child. Inheriting raw process stdio
            // bypasses the bound file and leaks the child's output to the
            // console while leaving the redirect target empty (niubash
            // run-test gate).
            let child_stdout = self.exec_inherited_stdio(1)?;
            let child_stderr = self.exec_inherited_stdio(2)?;
            let child_stdin = self.exec_inherited_stdin()?;
            // rubash#3401 (face 3): the diag-capture helper's closure
            // cannot carry the `&mut self` executor arg, so the
            // take/restore is inlined here; the slot is restored BEFORE
            // the error propagates (a `?` inside the block would orphan
            // the capture on a failed spawn).
            let mut capture = self.stderr_capture.take();
            let result = {
                let mut target = match capture.as_mut() {
                    Some(buffer) => ExecDiagStderr::Capture(buffer),
                    None => ExecDiagStderr::Process(std::io::stderr()),
                };
                crate::builtins::exec::execute_with_child_stdio(
                    Some(&mut *self),
                    &exec_args,
                    &exec_env_vars,
                    &exec_cwd,
                    &mut crate::executor::GlobalStdout,
                    &mut target,
                    child_stdout,
                    child_stderr,
                    child_stdin,
                    setup,
                )
            };
            self.stderr_capture = capture;
            result?
        };
        self.finish_dev_fd_operands(dev_ops);
        Ok(status)
    }

    /// Resolve the concrete child stdio for an `exec`'d fd from the fd
    /// table. GNU's fork-exec model inherits whatever the group's
    /// redirections already dup2'd onto the descriptor (redir.c
    /// do_redirections runs before exec_builtin), so a bound file endpoint
    /// or an `N>&M` dup chain must be realized as the child's real std
    /// handle. `M` dup targets are resolved transitively (`2>&1` follows
    /// fd 1's endpoint, sharing its open file description).
    fn exec_inherited_stdio(&self, fd: u32) -> Result<Stdio, ExecuteError> {
        self.exec_stdio_for_endpoint(fd, 0)
    }

    /// Resolve the concrete child stdin for an `exec`'d program from the
    /// fd table's endpoint 0 — the read-side twin of
    /// exec_inherited_stdio(1)/(2). GNU exec.def exec_builtin ->
    /// shell_execve replaces the shell image in place, so the exec'd
    /// program keeps fd 0 exactly as do_redirections bound it (redir.c),
    /// and subst.c command_substitute dups ONLY fd 1 for the capture pipe,
    /// leaving fd 0 inherited — a `$(exec cat)` therefore reads the outer
    /// stdin (WSL bash 5.3.0 matrix: pipe, file and read-then-exec shapes
    /// all feed the child; rubash#575). std's Command::output() defaults
    /// stdin to Stdio::null() unless .stdin() is set, so this channel must
    /// be resolved and passed explicitly at every exec spawn site.
    fn exec_inherited_stdin(&self) -> Result<Stdio, ExecuteError> {
        // rubash#3046: a live fd-table File endpoint on slot 0 outranks
        // the FUNCTION_STDIN mirror. GNU runs the element's own
        // do_redirections AFTER do_piping (execute_cmd.c:5520-5522
        // execute_subshell_builtin_or_function: do_piping, then
        // do_redirections (redirects, RX_ACTIVE)), so the element's
        // own `< file` / `< /dev/char` replaces the pipe on fd 0, and
        // redir.c redir_open opens the target uniformly — the file
        // TYPE of the stdin target is never consulted. rubash's text
        // channel deliberately declines character devices
        // (shell_options.rs stdin_string_for_command: a device has no
        // EOF to slurp, "the caller binds the live fd instead"), and
        // execute_exec's bind_command_fd0_input does bind that live
        // FileFd — but this function used to consult the mirror first,
        // so a stage-0 mirror (empty: no producer) handed the child
        // Stdio::null() (0 bytes), and a later stage's mirror handed
        // it the upstream pipe bytes (`echo hi | exec dd </dev/urandom`
        // read "hi\n"), in both cases shadowing the redirect the
        // shell had just bound. The mirror is fd 0's binding only
        // while fd 0 itself is unbound — the same precedence the
        // codebase already states in function_stdin_is_command_source
        // (shell_options.rs) and in stdin_string_for_command's tail
        // ("an exec-installed fd 0 in the fd table shadows the
        // ambient FUNCTION_STDIN buffer"). The bind's text branch
        // removes the fd-table entry when it stages text
        // (heredoc / here-string / procsub), so no stale File
        // endpoint can coexist with a text mirror installed by the
        // same bind; a File endpoint found here is the command's own
        // redirect (or an enclosing scope's bind the command did not
        // supersede, which GNU likewise leaves in place).
        if let Some(FdReadEndpoint::File(file))
        | Some(FdReadEndpoint::CoprocStdout { fd: file, .. }) = self.fd_table.read_endpoint(0)
        {
            let dup = crate::fd::duplicate_handle_inheritable(file.handle)?;
            return Ok(Stdio::from(crate::fd::handle_to_file(dup)));
        }
        // FUNCTION_STDIN stages bound virtual text (command_input_scope's
        // bind_command_fd0_input, pipeline staging); the unread remainder
        // is what the exec'd image would read off fd 0. background_stdio
        // materializes it the same way for async subshells.
        if let Some(remaining) = self.function_stdin_remaining() {
            let bytes = crate::executor::substitution_metadata::shell_text_to_raw_bytes(&remaining);
            let file = self.materialize_exec_stdin_bytes(&bytes)?;
            return Ok(file.map(Stdio::from).unwrap_or(Stdio::null()));
        }
        match self.fd_table.read_endpoint(0) {
            // rubash#3046 (rework): the File / CoprocStdout arms are
            // required for exhaustiveness (E0004) and bind the live fd
            // exactly as the early return above does
            // (open_fd_read_endpoint_stream, shell_options.rs:1182/1194:
            // a File or coproc-pipe read end is handle-backed; duplicate
            // the handle and hand the child the live fd). They are
            // unreachable while the early return stands, but they keep
            // the match total — and semantically identical — if that
            // return is ever restructured. Never collapse these into a
            // wildcard: the live fd must win over the mirror, not fall
            // through to Stdio::null().
            Some(FdReadEndpoint::File(file))
            | Some(FdReadEndpoint::CoprocStdout { fd: file, .. }) => {
                let dup = crate::fd::duplicate_handle_inheritable(file.handle)?;
                Ok(Stdio::from(crate::fd::handle_to_file(dup)))
            }
            // Virtual descriptors have no OS handle: materialize the unread
            // remainder on a temp file — the shared-open-file-description
            // shape GNU's dup2 hands the image.
            Some(FdReadEndpoint::Text(_)) | Some(FdReadEndpoint::ProcessSubstitution(_)) => {
                match self.fd_table.input_snapshot_bytes(0) {
                    Some((data, offset)) => {
                        let file =
                            self.materialize_exec_stdin_bytes(&data[offset.min(data.len())..])?;
                        Ok(file.map(Stdio::from).unwrap_or(Stdio::null()))
                    }
                    None => Ok(Stdio::null()),
                }
            }
            Some(FdReadEndpoint::InheritedProcessStdin) => Ok(Stdio::inherit()),
            // rubash#1937: a directory endpoint has no handle to
            // hand the image; the null device is the closest
            // spawnable state (cross-boundary residual).
            Some(FdReadEndpoint::Directory) => Ok(Stdio::null()),
            // fd 0 closed (`exec cat <&-`, an earlier `exec 0<&-`):
            // GNU's image starts with fd 0 CLOSED (redir.c:1239
            // r_close_this; exec.def:231 shell_execve) and its reads
            // fail EBADF. On unix the slot is inherited here and closed
            // in the child by the setup's pre_exec close
            // (exec_child_fd_setup, rubash#3313 — the null device
            // stand-in read EOF and the image succeeded). Elsewhere
            // the null device stays the closest spawnable state.
            None if self.fd_table.has_entry(0) => {
                if cfg!(unix) && self.exec_stdin_closed() {
                    Ok(Stdio::inherit())
                } else {
                    Ok(Stdio::null())
                }
            }
            None => Ok(Stdio::inherit()),
        }
    }

    /// rubash#3313: whether the exec'd image's fd 0 is a closed slot —
    /// the closed arm of exec_inherited_stdin (no FUNCTION_STDIN
    /// remainder, no fd-0 read endpoint, and the slot's read side
    /// closed by a redirect walk). The close evidence is read-side:
    /// the entry's `closed` flag is a both-arms flag, and a slot can
    /// legitimately carry a write arm beside the read arm — the
    /// rubash#2530 birth adoption installs a File write arm on fd 0
    /// when the process is born with fd 0 open read-write (an RDWR
    /// /dev/null, a terminal, a `<>` spawn delivery) — so a `<&-`
    /// that took the read arm (close_input) leaves the flag unset
    /// while GNU's descriptor is simply closed (redir.c:1239
    /// r_close_this). The walk's fd-closed marker is the other
    /// record of the same close (the stdio-only `exec 0<&-` walk
    /// sets both). A write-only fd 0 the walks never closed (a
    /// `0>file` binding: no marker, flag unset, read endpoint
    /// already absent) is an OPEN descriptor in GNU and is not
    /// this shape.
    fn exec_stdin_closed(&self) -> bool {
        self.function_stdin_remaining().is_none()
            && self.fd_table.read_endpoint(0).is_none()
            && self.fd_table.has_entry(0)
            && (self.fd_table.is_closed(0)
                || self
                    .shell_state
                    .env_vars
                    .get(&super::command_text::fd_closed_key(0))
                    .is_some())
    }

    /// Write `bytes` to a fresh temp file and open it for the child.
    /// process_substitution_temp_path names are unique per call. An empty
    /// payload spawns nothing — Stdio::null() yields the same EOF.
    ///
    /// rubash#2395: the carrier must not outlive the descriptor that
    /// owns it. The write-then-open form left the named file in $TMPDIR
    /// forever — no exec arm knows the path, so nobody could reap it,
    /// and every `exec` over a virtual fd 0 (pipeline-stage text,
    /// heredoc, here-string) leaked one. The carrier is therefore
    /// anonymous from birth, the same shape as GNU's here-document
    /// temp (redir.c:423 here_document_to_fd, an unnamed fd): on Unix
    /// the name is unlinked while the descriptor is open; on Windows
    /// the handle carries FILE_FLAG_DELETE_ON_CLOSE (the
    /// synthetic_proc_write_sink discipline, shell_options.rs). The
    /// file dies with the last descriptor — the spawn's wait, or the
    /// replacement image's own lifetime.
    fn materialize_exec_stdin_bytes(
        &self,
        bytes: &[u8],
    ) -> Result<Option<std::fs::File>, ExecuteError> {
        if bytes.is_empty() {
            return Ok(None);
        }
        let path = self.process_substitution_temp_path()?;
        let mut options = std::fs::OpenOptions::new();
        options.read(true).write(true).create(true).truncate(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt as _;
            // FILE_FLAG_DELETE_ON_CLOSE.
            options.custom_flags(0x0400_0000);
        }
        let mut file = options.open(&path).map_err(ExecuteError::IoError)?;
        #[cfg(unix)]
        {
            // The descriptor stays valid after the name is unlinked.
            let _ = std::fs::remove_file(&path);
        }
        use std::io::{Seek as _, SeekFrom, Write as _};
        file.write_all(bytes).map_err(ExecuteError::IoError)?;
        file.seek(SeekFrom::Start(0))
            .map_err(ExecuteError::IoError)?;
        Ok(Some(file))
    }

    fn exec_stdio_for_endpoint(&self, fd: u32, depth: u32) -> Result<Stdio, ExecuteError> {
        if depth > 4 {
            return Ok(Stdio::inherit());
        }
        if self.fd_table.has_entry(fd) && !self.fd_table.is_open_for_write(fd) {
            return Ok(Stdio::null());
        }
        match self.fd_table.write_endpoint(fd) {
            Some(FdWriteEndpoint::File(file_fd)) => {
                let dup = crate::fd::duplicate_handle_inheritable(file_fd.handle)?;
                Ok(Stdio::from(crate::fd::handle_to_file(dup)))
            }
            Some(FdWriteEndpoint::Stdout) if fd != 1 => self.exec_stdio_for_endpoint(1, depth + 1),
            // A Stderr endpoint on fd != 2 is a dup2 snapshot of the
            // ORIGINAL stderr object (rubash#279): resolving through the
            // live fd 2 would send a child's `>&3` output into the group's
            // later `2>/dev/null`. Stdio::inherit() passes the process's
            // real stderr handle, which is exactly the object the dup
            // copied (a bound fd 2 clones its File entry instead of
            // carrying the Stderr marker, so the marker really means the
            // implicit process stderr).
            Some(FdWriteEndpoint::Stderr) if fd != 2 => Ok(Stdio::inherit()),
            _ => Ok(Stdio::inherit()),
        }
    }

    /// rubash#4135/#4189: adjudicate one stdio fd (0 or 2) of the
    /// `<(...)` producer spawn. The plain verdict is the ambient
    /// table's (ambient_procsub_spawn_fd, rubash#2212). GNU forks
    /// the producer at its redirect entry's own turn —
    /// do_redirections (redir.c:237) walks the list in order,
    /// expanding each entry's word at its turn
    /// (redirection_expand, redir.c:298; process_substitute,
    /// subst.c:6362) — so the producer sees the fd state the
    /// entries BEFORE its own leave behind, never the whole list's
    /// effect and never the bare pre-list state. Two entry-time
    /// corrections layer over the ambient verdict, in order:
    ///
    /// 1. A spawn plan (simple commands): the #2195 prefix plan
    ///    computed for the producer's own list position names the
    ///    fd's entry-time disposition directly.
    /// 2. Binder saves (compound lists): `binder_saves` carries the
    ///    list's undo saves grouped by the entry that earns them,
    ///    and a save slot holds the state just BEFORE its entry
    ///    applied. The state of `fd` at the spawn entry's turn is
    ///    therefore the first save of `fd` earned at or after
    ///    `spawn_index` (no entry between the turn and that save
    ///    touches the fd, so the saved pre-state IS the turn
    ///    state); when no later entry rebinds the fd, its current
    ///    table entry is the turn state. #4135 took the earliest
    ///    save unconditionally — the pre-list state — which agrees
    ///    with the turn state only when the spawn entry precedes
    ///    every save of the fd (its pitfall shapes: `while ...;
    ///    done < <(echo e >&2) 2>/dev/null` still prints `e`); a
    ///    list that rebinds the fd BEFORE the spawn entry
    ///    (`done 2>/dev/null < <(...)`, rubash#4189) must let that
    ///    earlier entry apply. A save slot the binder pass has not
    ///    materialized yet needs no override: the walk has not
    ///    reached the entry that earns it, so the fd's current
    ///    entry still IS the turn state and the plain adjudication
    ///    reads it.
    fn procsub_producer_stdio_disposition(
        &self,
        fd: u32,
        binder_saves: &[(usize, u32, u32)],
        spawn_index: usize,
        spawn_plan: Option<&super::external_setup::ProcsubSpawnPlan>,
    ) -> super::external_setup::ProcsubSpawnFd {
        if let Some(disposition) = spawn_plan.and_then(|plan| plan.get(fd)) {
            return disposition.clone();
        }
        if let Some((_, slot, _)) = binder_saves
            .iter()
            .filter(|(index, _, source)| *source == fd && *index >= spawn_index)
            .min_by_key(|(index, _, _)| *index)
        {
            if self
                .fd_table
                .entries
                .get(slot)
                .is_some_and(|entry| !entry.closed)
            {
                return self.ambient_procsub_spawn_fd(*slot);
            }
        }
        self.ambient_procsub_spawn_fd(fd)
    }

    /// rubash#1021 helper: spawn a `<(source)` body as a child shell
    /// writing to a pipe, the way GNU process_substitute forks instead
    /// of collecting output first (subst.c:6362). The child gets the
    /// coproc spawn's environment treatment (shell vars plus the full
    /// function table as BASH_FUNC entries), is registered for
    /// reaping, and becomes `$!`. Returns the pipe's read end, or None
    /// when the spawn could not be set up; callers then fall back to
    /// synchronous collection.
    pub(in crate::executor) fn spawn_input_process_substitution_child(
        &mut self,
        source: &str,
        line: Option<usize>,
        binder_saves: &[(usize, u32, u32)],
        spawn_index: usize,
        spawn_plan: Option<&super::external_setup::ProcsubSpawnPlan>,
    ) -> Option<Rc<FileFd>> {
        use std::process::Command;
        let exe = test_rubash_binary_from_env()
            .or_else(test_rubash_binary_from_current_exe)
            .or_else(|| std::env::current_exe().ok())
            .unwrap_or_else(|| "rubash".into());
        let Ok((reader, writer)) = std::io::pipe() else {
            return None;
        };
        // rubash#3300: mint the respawn proof FIRST, before any
        // carrier dup is created (the ambient loop below takes the
        // lowest free fds; the mint's F_DUPFD_CLOEXEC >= 100 can never
        // collide with them). A mint failure is fail-open (None):
        // the spawn proceeds without proof keys, i.e. today's
        // behavior.
        #[cfg(unix)]
        let respawn_proof =
            crate::fd::mint_respawn_proof(&crate::signals::new_background_wrapper_nonce());
        let mut child = Command::new(&exe);
        child.arg("-c").arg(source);
        // rubash#2356: gather the respawn environment into a Vec
        // first (a Command's env cannot be read back), so the
        // state-channel spill can move oversized entries onto the
        // state-file transport before anything is applied — the
        // fork-context stamp scales with the function table and a
        // single entry past MAX_ARG_STRLEN fails the execve. Entry
        // order is preserved exactly; spill + apply happen just
        // before the spawn below.
        let mut env_entries: Vec<(String, String)> = Vec::new();
        // rubash#2486: the snapshot materializes the attribute markers the
        // write-behind live table no longer carries; the process-substitute
        // fork (subst.c:6362) inherits the parent's attributes whole.
        for (key, value) in self.env_vars_snapshot() {
            if !key.starts_with("__RUBASH_")
                || super::compound_exec::rubash_spawn_inherited_state(&key)
            {
                env_entries.push((key, value));
            }
        }
        for (name, body) in &self.shell_state.functions {
            if !is_exportable_function_name(name) {
                continue;
            }
            let def_redirects = self
                .shell_state
                .function_def_infos
                .get(name)
                .map(|info| info.def_redirects.as_slice())
                .unwrap_or(&[]);
            env_entries.push((
                exported_function_env_name(name),
                exported_function_env_value(&body.commands, def_redirects),
            ));
        }
        // rubash#1184 f4: seed the child's line frame from the
        // constructing `exec` command's line, the `&` respawn's protocol
        // — GNU's process_substitute fork (subst.c:6362) inherits the
        // parent's script name and line_number, so a body diagnostic
        // (`3: Bad file descriptor` for a redirect failing inside the
        // body) attributes to the construction line, not line 1. The
        // body here is the raw `-c` source (functions ride BASH_FUNC
        // entries, no prelude), so the offset is exactly line - 1.
        // __RUBASH_SHELL_PID marks the spawn as an internal respawn —
        // the marker the child init requires before it keeps
        // __RUBASH_SCRIPT_NAME at all (init.rs), the same stamp the
        // output-substitution spawn carries.
        env_entries.push(("__RUBASH_SHELL_PID".to_string(), self.shell_pid.to_string()));
        // rubash#2136: the provenance stamp the child's init validates
        // against its actual parent (init.rs).
        env_entries.push((
            super::RESPAWN_SPAWNER_PID_KEY.to_string(),
            super::spawner_stamp_value(),
        ));
        // rubash#3932: the producer is GNU's forked process_substitute
        // child (subst.c:6362) — its -c body's single plain command takes
        // the fork-suppression mark with the PROCSUB redirect relaxation
        // (evalstring.c:106-117) and exports live-1 (execute_cmd.c
        // 5816-5817). Consumed by the child's init under the provenance
        // gate.
        env_entries.push((
            crate::signals::BACKGROUND_WRAPPER_PAYLOAD_FACE_KEY.to_string(),
            "procsub".to_string(),
        ));
        // rubash#3300: the per-spawn proof pair (fd number + nonce).
        // Per-spawn, never forwarded — NOT in FORK_TRANSPORT_KEYS /
        // rubash_spawn_inherited_state. Never appended to
        // ambient_pins: the proof fd is NOT a carrier fd, and the
        // pin pass skips anonymous pipes by design (it would drop
        // the proof's own fd).
        #[cfg(unix)]
        if let Some((proof_fd, proof_nonce)) = &respawn_proof {
            env_entries.push((
                super::RESPAWN_PROOF_FD_KEY.to_string(),
                proof_fd.to_string(),
            ));
            env_entries.push((super::RESPAWN_PROOF_KEY.to_string(), proof_nonce.clone()));
        }
        // subst.c:6362 process_substitute: the producer is a forked
        // child one subshell level deeper than its parent, like the
        // consumer form (external_setup.rs) — this builder never
        // stamped the depth, so the child's $BASH_SUBSHELL read 0
        // where GNU reads parent + 1.
        env_entries.push((
            "__RUBASH_SUBSHELL_DEPTH".to_string(),
            (self.shell_state.subshell_depth.get() + 1).to_string(),
        ));
        // rubash#1582: the same fork makes the producer's own pid the
        // pid of the seeded level (variables.c:1511 get_bashpid =
        // getpid), so the BASHPID origin base rides with the depth —
        // the consumer form (external_setup.rs) stamps the pair, and
        // without the base this child's $BASHPID read its real pid + 1
        // while its own children observed the real pid as $PPID.
        env_entries.push((
            "__RUBASH_BG_BASHPID_BASE".to_string(),
            (self.shell_state.subshell_depth.get() + 1).to_string(),
        ));
        // rubash#2032: process_substitute's producer is a forked child
        // (subst.c:6362), so it inherits the parent's positional
        // parameters (POSITIONAL_PARAMS_TRANSPORT). Before this stamp
        // the body saw $# = 0 and `"$@"` collapsed to one empty word —
        // the bats zero-test-execution regression.
        env_entries.push((
            super::compound_exec::POSITIONAL_PARAMS_TRANSPORT.to_string(),
            self.positional_params_transport_value(),
        ));
        // rubash#2058: the fork-context stamp (call-stack views,
        // PIPESTATUS cell, ARGV bottom state) — same fork, same
        // transport set (see fork_context_transport_entries).
        for (key, value) in self.fork_context_transport_entries() {
            env_entries.push((key, value));
        }
        // rubash#2456: process_substitute's fork (subst.c:6412-6445)
        // never resets login_shell — the reset sites are
        // execute_cmd.c:1636-1637 and 5474-5475, neither on this
        // path — so the child inherits the parent's CURRENT login
        // global: the effective state the logout gate reads
        // (invocation_login && !subshell_login_cleared), which is why
        // a procsub constructed inside a `( )` region is born
        // non-login while one at the top of a login shell (or inside
        // a command substitution, subst.c:7143) keeps login-ness.
        if self.invocation_login() && !self.shell_state.subshell_login_cleared.get() {
            env_entries.push((
                super::compound_exec::FORK_LOGIN_SHELL_TRANSPORT.to_string(),
                "1".to_string(),
            ));
        }
        if let Some(script_name) = self.shell_state.env_vars.get("__RUBASH_SCRIPT_NAME") {
            env_entries.push(("__RUBASH_SCRIPT_NAME".to_string(), script_name.clone()));
        }
        if let Some(line) = line {
            env_entries.push(("__RUBASH_CURRENT_LINE".to_string(), line.to_string()));
            env_entries.push((
                "__RUBASH_LINE_OFFSET".to_string(),
                line.saturating_sub(1).to_string(),
            ));
        }
        // rubash#2212: GNU's process_substitute fork (subst.c:6362,
        // make_child at 6412) inherits the shell's WHOLE ambient fd
        // table. The output form's spawn adjudicates it through
        // ambient_procsub_spawn_fd; the input form must too — an
        // `exec 3>file` / `exec 3<&1` fd opened by an earlier command
        // reaches a `<(...)` body that writes `>&3`, and (rubash#2492)
        // an `exec 8<&0` fd reaches a body that reads `<&8` —
        // ambient_procsub_spawn_fd materializes that std-stream
        // endpoint into a dup'd FileFd, so it rides this pass like
        // any File. Cross-platform: this spawn is a plain
        // Command::spawn. On Unix the pins below dup2 each dup onto
        // its slot in pre_exec; on Windows std's spawn passes no
        // PROC_THREAD_ATTRIBUTE_HANDLE_LIST (verified in the rustc
        // 1.99 toolchain source — STARTF_USESTDHANDLES with
        // bInheritHandles=TRUE), so the inheritable dups cross at
        // their own values, which is exactly what the child's init
        // trusts verbatim (init.rs, "Windows handle values transfer
        // verbatim across CreateProcess inheritance") — the same
        // transport the output form's plain spawn already uses.
        // Parent-side dups close once the spawn lands.
        let mut ambient_fd_dups: Vec<crate::fd::HANDLE> = Vec::new();
        // rubash#2484: set when any forwarded fd carries the live
        // capture scope's shared pipe write end — the producer then
        // registers as a writer of that scope (see the output form).
        let mut used_capture_write_end = false;
        #[cfg(unix)]
        let mut ambient_pins: Vec<(std::os::unix::io::RawFd, u32)> = Vec::new();
        for (fd, entry) in &self.fd_table.entries {
            if *fd < 3 || entry.closed {
                continue;
            }
            if self.fd_is_walk_save_slot(*fd) {
                continue;
            }
            match self.ambient_procsub_spawn_fd(*fd) {
                super::external_setup::ProcsubSpawnFd::File { read, write } => {
                    if let Some(file) = &read {
                        if let Ok(dup) = crate::fd::duplicate_handle_inheritable(file.handle) {
                            env_entries
                                .push((format!("__RUBASH_FD_HANDLE_{fd}"), format!("{dup:#x}")));
                            env_entries.push((
                                format!("__RUBASH_FD_PATH_{fd}"),
                                file.path.to_string_lossy().into_owned(),
                            ));
                            ambient_fd_dups.push(dup);
                            #[cfg(unix)]
                            ambient_pins.push((dup, *fd));
                        }
                    }
                    if let Some(file) = &write {
                        if let Ok(dup) = crate::fd::duplicate_handle_inheritable(file.handle) {
                            env_entries
                                .push((format!("__RUBASH_FD_WHANDLE_{fd}"), format!("{dup:#x}")));
                            env_entries.push((
                                format!("__RUBASH_FD_WPATH_{fd}"),
                                file.path.to_string_lossy().into_owned(),
                            ));
                            ambient_fd_dups.push(dup);
                            #[cfg(unix)]
                            ambient_pins.push((dup, *fd));
                        }
                    }
                }
                super::external_setup::ProcsubSpawnFd::CarrierWrite(path) => {
                    if let Ok(file) = std::fs::OpenOptions::new().append(true).open(&path) {
                        let handle = crate::fd::into_handle(file);
                        if let Ok(dup) = crate::fd::duplicate_handle_inheritable(handle) {
                            env_entries
                                .push((format!("__RUBASH_FD_WHANDLE_{fd}"), format!("{dup:#x}")));
                            env_entries.push((
                                format!("__RUBASH_FD_WPATH_{fd}"),
                                path.to_string_lossy().into_owned(),
                            ));
                            ambient_fd_dups.push(dup);
                            #[cfg(unix)]
                            ambient_pins.push((dup, *fd));
                        }
                        crate::fd::close_handle(handle);
                    }
                }
                // rubash#2484: the capture scope's shared pipe write
                // end forwards like a file write handle (see the
                // output form in external_setup.rs).
                super::external_setup::ProcsubSpawnFd::CaptureWrite(file) => {
                    if let Ok(dup) = crate::fd::duplicate_handle_inheritable(file.handle) {
                        env_entries
                            .push((format!("__RUBASH_FD_WHANDLE_{fd}"), format!("{dup:#x}")));
                        env_entries.push((
                            format!("__RUBASH_FD_WPATH_{fd}"),
                            file.path.to_string_lossy().into_owned(),
                        ));
                        ambient_fd_dups.push(dup);
                        #[cfg(unix)]
                        ambient_pins.push((dup, *fd));
                        used_capture_write_end = true;
                    }
                }
                // rubash#3149: the stage pipe's write end forwards
                // like a file write handle; NOT a BackgroundCapture
                // writer, so used_capture_write_end stays clear.
                super::external_setup::ProcsubSpawnFd::StreamWrite(file) => {
                    if let Ok(dup) = crate::fd::duplicate_handle_inheritable(file.handle) {
                        env_entries
                            .push((format!("__RUBASH_FD_WHANDLE_{fd}"), format!("{dup:#x}")));
                        env_entries.push((
                            format!("__RUBASH_FD_WPATH_{fd}"),
                            file.path.to_string_lossy().into_owned(),
                        ));
                        ambient_fd_dups.push(dup);
                        #[cfg(unix)]
                        ambient_pins.push((dup, *fd));
                    }
                }
                // rubash#3997: a symbolic device write endpoint has no
                // handle for ambient_procsub_spawn_fd to return — it
                // resolves Inherit and the slot would drop. Materialize
                // the device for the respawned child exactly like the
                // File arms: env transport for a rubash child, the
                // inheritable dup's pin for a foreign one (the
                // exec_spawn_table_binding FullDevice precedent,
                // rubash#3985).
                _ => {
                    if matches!(
                        self.fd_table.write_endpoint(*fd),
                        Some(FdWriteEndpoint::FullDevice)
                    ) {
                        if let Some(file) =
                            crate::executor::external_redirects::open_spawn_full_device(
                                "/dev/full",
                                false,
                            )
                        {
                            let handle = crate::fd::into_handle(file);
                            if let Ok(dup) = crate::fd::duplicate_handle_inheritable(handle) {
                                env_entries.push((
                                    format!("__RUBASH_FD_WHANDLE_{fd}"),
                                    format!("{dup:#x}"),
                                ));
                                env_entries.push((
                                    format!("__RUBASH_FD_WPATH_{fd}"),
                                    "/dev/full".to_string(),
                                ));
                                ambient_fd_dups.push(dup);
                                #[cfg(unix)]
                                ambient_pins.push((dup, *fd));
                            }
                            crate::fd::close_handle(handle);
                        }
                    }
                }
            }
        }
        // rubash#3300: the parent's proof copy closes with the other
        // ambient dups after the spawn attempt (both arms below).
        #[cfg(unix)]
        if let Some((proof_fd, _)) = respawn_proof {
            ambient_fd_dups.push(proof_fd);
        }
        // rubash#2356: spill + apply the gathered environment (see
        // the gather above).
        let argv_bytes = exe.as_os_str().len() + source.len() + 8;
        let (env_entries, state_temp) = self.spill_respawn_env_entries(env_entries, argv_bytes);
        // rubash#4205: the entries layer over this session's environment
        // view, not over the inherited process block (see
        // apply_session_env_base).
        self.apply_session_env_base(&mut child);
        for (key, value) in env_entries {
            child.env(key, value);
        }
        // rubash#4135: GNU's process_substitute fork (subst.c:6412
        // make_child) inherits the expansion-time descriptor table
        // and replaces only fd 1 with the pipe (subst.c:6557) — the
        // producer's fd 0 / fd 2 are the AMBIENT bindings of those
        // fds (an enclosing group's or function's redirection, a
        // live capture scope, an `exec 2>`), not the process
        // standard handles `Stdio::inherit()` delivers. Resolve
        // them through the same adjudication the consumer's
        // plan-untouched fds use (ambient_procsub_spawn_fd,
        // rubash#2212 / rubash#4129) and the same stdio conversion
        // (procsub_plan_stdio); an Inherit verdict keeps
        // Stdio::inherit(), so here-string / heredoc / pipe
        // endpoints on the enclosing fd 0 / fd 2 behave exactly as
        // before. A CaptureWrite verdict on fd 2 registers the
        // producer as a writer of the capture scope (rubash#2484),
        // like the fd >= 3 transport above; StreamWrite needs no
        // registration (rubash#3149).
        let stdin_disposition =
            self.procsub_producer_stdio_disposition(0, binder_saves, spawn_index, spawn_plan);
        let stderr_disposition =
            self.procsub_producer_stdio_disposition(2, binder_saves, spawn_index, spawn_plan);
        if matches!(
            stderr_disposition,
            super::external_setup::ProcsubSpawnFd::CaptureWrite(_)
        ) {
            used_capture_write_end = true;
        }
        child.stdin(self.procsub_plan_stdio(Some(&stdin_disposition)));
        child.stdout(writer);
        child.stderr(self.procsub_plan_stdio(Some(&stderr_disposition)));
        self.stamp_spawn_cwd(&mut child);
        // A foreign child ignores the __RUBASH_FD_* env stamps: it
        // needs the descriptors themselves at their slot numbers
        // (rubash#1626's pin transport, reused). The pins are the
        // inheritable dups above; dup2 in pre_exec lands each on its
        // slot after stdio setup, just before exec.
        #[cfg(unix)]
        if !ambient_pins.is_empty() {
            use std::os::unix::process::CommandExt;
            let pins = ambient_pins;
            unsafe {
                child.pre_exec(move || {
                    super::external_inner::pin_ambient_fds_in_child(&pins, &[]).map(|_| ())
                });
            }
        }
        // rubash#3300: a SEPARATE pre_exec closure for the proof —
        // never appended to ambient_pins (the pin pass skips
        // anonymous pipes, so the proof would be dropped there). The
        // mint already cleared CLOEXEC; re-clear here so the fd
        // survives exec at its number.
        #[cfg(unix)]
        if let Some((proof_fd, _)) = respawn_proof {
            use std::os::unix::process::CommandExt;
            unsafe {
                child.pre_exec(move || {
                    let flags = libc::fcntl(proof_fd, libc::F_GETFD);
                    if flags >= 0 {
                        libc::fcntl(proof_fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC);
                    }
                    Ok(())
                });
            }
        }
        match crate::fault_injection::spawn_command(&mut child) {
            Ok(child_proc) => {
                for dup in &ambient_fd_dups {
                    crate::fd::close_handle(*dup);
                }
                let pid = child_proc.id();
                // rubash#2484: a producer holding the capture
                // scope's pipe write end registers as its writer
                // (see the output form in external_setup.rs).
                if used_capture_write_end {
                    super::shell_options::register_background_capture_writer(pid);
                }
                self.background_children
                    .insert(pid, crate::fd::SpawnedChild::from(child_proc));
                // rubash#1952: mark the pid as a streamed procsub
                // producer so the boundary reap can spend its one
                // bounded grace wait on it (job_builtins.rs).
                self.procsub_stream_children.insert(pid, false);
                // GNU process_substitute records the child in $!
                // (subst.c assigns last_made_pid).
                self.shell_state.last_background_pid = Some(pid);
                // rubash#2560: ... and as last_procsub_child
                // (subst.c procsub_add), which a bare `wait`
                // settles when it is still $!.
                self.shell_state.last_procsub_pid = Some(pid);
                let file = crate::fd::handle_to_file(crate::fd::into_handle(reader));
                Some(FileFd::from_file(file, format!("<({source})").into()))
            }
            Err(_) => {
                for dup in &ambient_fd_dups {
                    crate::fd::close_handle(*dup);
                }
                if let Some(path) = &state_temp {
                    let _ = std::fs::remove_file(path);
                }
                None
            }
        }
    }

    /// rubash#1021: bind the read end of a spawned `<(source)` body on
    /// `fd` (see spawn_input_process_substitution_child). Returns false
    /// when the spawn could not be set up; the caller then falls back
    /// to synchronous collection.
    pub(in crate::executor) fn bind_input_process_substitution_child(
        &mut self,
        fd: u32,
        source: &str,
        line: Option<usize>,
    ) -> bool {
        let Some(file_fd) = self.spawn_input_process_substitution_child(source, line, &[], 0, None)
        else {
            return false;
        };
        self.set_fd_input_file(fd, file_fd, fd != 0);
        true
    }

    /// The no-operand exec forms (redirects only, or operands that expand
    /// to nothing) with the `builtin`-wrapper scoping of rubash#1412:
    /// plain `exec >f` persists its redirections, but `builtin exec >f`
    /// applies them for that command only — the target file is still
    /// created/truncated, yet the shell's fd state afterwards is the
    /// pre-command one (GNU: `builtin exec >f; echo x` writes x to the
    /// original stdout and f stays empty). Snapshot the fd table plus
    /// the env-side fd records (the closed-fd keys and any `{var}`
    /// bindings) and restore them after the persistent path runs.
    fn execute_stdio_only_exec_redirect_scoped(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<Option<i32>, ExecuteError> {
        if self.builtin_wrapper_depth == 0 {
            // rubash#3917: the bare top-level `exec` persists its
            // redirects (execute_cmd.c exec_builtin) — place its
            // files onto their kernel descriptors. The installs
            // stand whether the walk reports a status or an error,
            // so settle the placement undo log either way: the
            // saved displaced occupants are closed here (GNU
            // disposes the exec undo list when the exec stands).
            let mark = self.fd_table.placement_mark();
            let result = self.execute_stdio_only_exec_redirect(cmd, true);
            self.fd_table.commit_placements(mark);
            return result;
        }
        let saved_fd_table = self.fd_table.saved_table();
        let mut saved_env: Vec<(String, Option<String>)> = Vec::new();
        let mut fds: Vec<u32> = cmd
            .redirects
            .iter()
            .map(|r| {
                r.fd.unwrap_or(if r.operator.starts_with('<') { 0 } else { 1 })
            })
            .collect();
        fds.sort_unstable();
        fds.dedup();
        for fd in fds {
            let key = super::command_text::fd_closed_key(fd);
            let value = self.shell_state.env_vars.get(&key).cloned();
            saved_env.push((key, value));
        }
        let mut var_names: Vec<String> = cmd
            .redirects
            .iter()
            .filter_map(|r| r.fd_var.clone())
            .collect();
        var_names.extend(
            cmd.heredoc_redirects
                .iter()
                .filter_map(|r| r.fd_var.clone()),
        );
        var_names.sort();
        var_names.dedup();
        for name in var_names {
            let value = self.shell_state.env_vars.get(&name).cloned();
            saved_env.push((name, value));
        }
        // rubash#3917: the scoped walk undoes its installs by
        // restoring the saved table — it must NOT place files onto
        // kernel descriptors (a scoped dup2 would lose the foreign
        // occupant the restore cannot bring back).
        let result = self.execute_stdio_only_exec_redirect(cmd, false);
        self.fd_table = saved_fd_table;
        for (key, value) in saved_env {
            match value {
                Some(value) => {
                    self.shell_state.env_vars.insert(key, value);
                }
                None => {
                    self.shell_state.env_vars.remove(&key);
                }
            }
        }
        result
    }

    /// rubash#4225 / #1838 / #3917 / #4044: whether this executor owns
    /// the OS process's descriptor table at the current execution frame,
    /// so persistent `exec` placements/closes may mutate kernel
    /// descriptors directly (GNU redir.c:1017/:1120/:1190/:1239/:1267).
    ///
    /// False when:
    /// - the hosting binary is a library consumer
    ///   (`!process_replacement_enabled()`, e.g. `niubash` or an
    ///   in-process Rust test harness — `rubash#1838` / `#4225`, where
    ///   the host owns the process's original descriptors);
    /// - this executor is a fork-copy clone (`!self.owns_process_image`);
    /// - execution is inside an emulated child region
    ///   (`emulated_child_depth > 0`);
    /// - execution is inside an in-process subshell layer above the
    ///   level this process realized (`subshell_depth >
    ///   bashpid_origin_depth`);
    /// - execution is inside a compound command's redirect bracket whose
    ///   restore is table-only (`compound_redirect_scope_depth > 0`).
    fn owns_process_fd_mutations(&self) -> bool {
        crate::builtins::exec::process_replacement_enabled()
            && self.owns_process_image
            && self.emulated_child_depth.get() == 0
            && self.shell_state.subshell_depth.get() <= self.bashpid_origin_depth
            && self.compound_redirect_scope_depth == 0
    }

    fn execute_stdio_only_exec_redirect(
        &mut self,
        cmd: &CommandNode,
        place_persistent: bool,
    ) -> Result<Option<i32>, ExecuteError> {
        // rubash#3917: arm the persistent-placement flag for the
        // walk (see FdTable::kernel_place_persistent) and clear it
        // on every exit path — the inner body returns Result, so a
        // single wrapper covers all early returns. The flag is
        // restored to its previous value (never assumed false) so a
        // nested walk keeps the outer walk's arming. rubash#3930
        // (round 5): the persistent-close flag
        // (FdTable::kernel_close_persistent) is armed here with
        // the same gate — see close_adopted_process_fd.
        //
        // The arming is narrowed to the true persistent process-owning
        // scope (`owns_process_fd_mutations`, rubash#4225 / PR #3930):
        // GNU's dup2/close (redir.c:1017/:1239) mutate process state in
        // a process that IS the shell, whereas an embedded library
        // executor (`!process_replacement_enabled()`, rubash#1838) shares
        // its process with a host that owns the inherited descriptors,
        // and fork-copy clones / emulated children / subshells /
        // compound redirect brackets restore only the fd TABLE on exit.
        // Over-suppression is safe: an unplaced install or close stays
        // virtual in `FdTable`, preserving the host's descriptors while
        // keeping shell-visible semantics intact.
        let arm = place_persistent && self.owns_process_fd_mutations();
        let prev = std::mem::replace(&mut self.fd_table.kernel_place_persistent, arm);
        let prev_close = std::mem::replace(&mut self.fd_table.kernel_close_persistent, arm);
        let prev_save_slots = std::mem::take(&mut self.exec_walk_save_slots);
        // rubash#4044: a SCOPED walk (place_persistent=false —
        // `builtin exec`, compound-bracket or nested-context exec)
        // restores only the fd table on exit, so a kernel close
        // inside it would be irreversible — mark the span for
        // close_orphaned_process_fd's process-scope gate.
        if !place_persistent {
            self.exec_scoped_redirect_walk_depth += 1;
        }
        // rubash#3991: the saves the walk materializes (see the
        // inner walk) are disposed when the list stands, on every
        // exit path — GNU's exec undo list is disposed once the
        // exec's redirections stand (execute_cmd.c:5619), so a
        // save slot is not a descriptor the shell keeps.
        let mut inserted_saves: Vec<(u32, super::fd_table::FdEntry)> = Vec::new();
        let result = self.execute_stdio_only_exec_redirect_inner(cmd, &mut inserted_saves);
        for (slot, entry) in &inserted_saves {
            let untouched = self.fd_table.entries.get(slot).is_some_and(|current| {
                current.closed == entry.closed
                    && current.read == entry.read
                    && current.write == entry.write
            });
            if untouched {
                self.fd_table.entries.remove(slot);
            }
        }
        self.exec_walk_save_slots = prev_save_slots;
        self.fd_table.kernel_place_persistent = prev;
        self.fd_table.kernel_close_persistent = prev_close;
        if !place_persistent {
            self.exec_scoped_redirect_walk_depth -= 1;
        }
        result
    }

    fn execute_stdio_only_exec_redirect_inner(
        &mut self,
        cmd: &CommandNode,
        inserted_saves: &mut Vec<(u32, super::fd_table::FdEntry)>,
    ) -> Result<Option<i32>, ExecuteError> {
        // GNU redir.c: `exec` with only redirections applies every
        // redirection left to right (do_redirection_internal over the whole
        // redirect list, redir.c:767+), keeping each descriptor open
        // persistently and undoing nothing (RX_ACTIVE without undo). The
        // parser mirrors every stdio shortcut field into cmd.redirects, so
        // iterating that list in source order covers `exec >file 2>&1`,
        // `exec 1>&3 2>&4` (redir4.sub:54), `exec 4>&1 >&3 3>&-`
        // (redir7.sub:23), `exec 4>&- 5>&-` (redir.tests:88) and
        // single-redirect forms alike.
        let mut handled = false;
        // rubash#2282: running set of the numbered slots this walk has
        // bound so far — a {var} allocation counts them as occupied
        // (see apply_dynamic_fd_var_redirects).
        let mut occupied_slots: std::collections::HashSet<u32> = std::collections::HashSet::new();
        // rubash#3991: the descriptor space this walk evolves, in
        // the shared walk currency (see FdWalkSpace) — this walk
        // binds straight into the persistent table, so the space
        // only tracks the walk's own record for the undo-save
        // computation below.
        let mut walk_space = FdWalkSpace::new();
        // A compound command's redirect injected into cmd.redirects (see
        // GROUP_REDIRECT_INJECTED_MARK) is the ambient fd state GNU applies
        // before exec runs — it participates in `>&N` resolution but must
        // not be persisted, since exec only persists its own redirect list
        // (execute_cmd.c exec_builtin) and the group undoes its own
        // redirections (redir.c REDIRECTION_SAVEFD). Track those targets in
        // `ambient` instead of the persistent fd table (niubash#118:
        // `{ exec 10>&1; } >file` must not leave fd 1 pointing at file).
        let mut ambient: std::collections::BTreeMap<u32, String> =
            std::collections::BTreeMap::new();
        // rubash#3578: the parser mirrors every heredoc / numbered
        // here-string into BOTH `redirects` (its list position) and
        // `heredoc_redirects` (its body) in the same order — only an
        // unnumbered here-string has no twin (its fd-0 bind is the
        // `here_string` field below). Pair them in the walk so each
        // entry binds its body at its GNU do_redirections position.
        // rubash#3893: the heredoc_redirects twins this walk has
        // already bound at their list positions (see the fd_var
        // branch below) — the tail loop must not rebind them.
        let mut bound_fd_var_heredoc_twins: std::collections::HashSet<usize> =
            std::collections::HashSet::new();
        let mut heredoc_twins = cmd.heredoc_redirects.iter().enumerate();
        for (position, redirect) in cmd.redirects.iter().enumerate() {
            if let Some(fd) = redirect.fd {
                occupied_slots.insert(fd);
            }
            let target = self.expand_redirect_target(redirect);
            if crate::executor::support_names::is_injected_group_redirect(redirect) {
                let fd = redirect.fd.unwrap_or_else(|| match redirect.kind {
                    crate::parser::RedirectKind::Input
                    | crate::parser::RedirectKind::ReadWrite
                    | crate::parser::RedirectKind::DuplicateInput
                    | crate::parser::RedirectKind::CloseInput
                    | crate::parser::RedirectKind::HereString
                    | crate::parser::RedirectKind::HereDoc => 0,
                    _ => 1,
                });
                ambient.insert(fd, target);
                continue;
            }
            // rubash#3917 (round 4): consume the pregate probe's
            // retained preopened File for this position BEFORE the
            // application below opens the target again — otherwise
            // the probe's FileFd still names the target number when
            // the persistent placement dup2's onto it, and its later
            // Drop closes the placed descriptor (GNU opens each entry
            // once, redir.c:237 do_redirections; the probe + re-open
            // is already two opens — dropping the probe handle here
            // costs only a re-open, never a wrong bind, per the
            // #3828 clear invariant). Concretely `exec 3<>file` left
            // fd 3 closed when fd 3 started closed: the probe held
            // fd 3, the application opened fd 4, the placement
            // dup2'd 4 onto 3, and the probe FileFd's Drop closed 3.
            drop(self.take_pending_preopened(position, &target));
            // rubash#3991: GNU's exec walk is undoable while the
            // list applies (execute_cmd.c:5619), so an entry's undo
            // save is a real descriptor a later entry of THIS list
            // can dup from (`exec 9>o1.txt 1>&10` copies the save
            // of fd 9 at slot 10 into fd 1). Materialize the saves
            // this entry earns into the table before it binds — a
            // dup of the source's current table entry, taken at
            // this position. The wrapper disposes them when the
            // list stands; they are table-level clones, never
            // kernel-placed, so the placement commit and the
            // scoped table restore are unaffected.
            if redirect.fd_var.is_none() {
                let Some(saves) =
                    self.try_fd_walk_register_saves(&mut walk_space, redirect, &occupied_slots)
                else {
                    let err_name = self.undo_save_error_target_name(redirect, &target);
                    let mut stderr = Vec::new();
                    writeln!(
                        &mut stderr,
                        "{}redirection error: cannot duplicate fd: Too many open files",
                        self.script_name_prefix()
                    )?;
                    writeln!(
                        &mut stderr,
                        "{}{err_name}: Too many open files",
                        self.error_prefix()
                    )?;
                    self.write_default_stderr(&stderr)?;
                    self.exit_code = 1;
                    if self.posix_special_redirect_failure_exits(cmd) {
                        return Err(ExecuteError::ExitCode(1));
                    }
                    return Ok(Some(1));
                };
                for (slot, source) in saves {
                    occupied_slots.insert(slot);
                    let occupied_now = self.fd_table.entries.get(&slot).is_some_and(|current| {
                        !current.closed && (current.read.is_some() || current.write.is_some())
                    });
                    if !occupied_now {
                        // rubash#4024: the save is a REAL descriptor
                        // (FdTable::exec_walk_saved_entry) — a stdio
                        // marker cloned as the symbolic alias would die
                        // with the redirector's own close, and the
                        // dup-back would bind a dead endpoint.
                        match self.fd_table.exec_walk_saved_entry(
                            source,
                            self.stdout_marker_names_process(source),
                            self.stderr_capture.is_none(),
                        ) {
                            Ok(Some(entry)) => {
                                if !entry.closed && (entry.read.is_some() || entry.write.is_some())
                                {
                                    self.fd_table.entries.insert(slot, entry.clone());
                                    inserted_saves.push((slot, entry));
                                    if !self.exec_walk_save_slots.contains(&slot) {
                                        self.exec_walk_save_slots.push(slot);
                                    }
                                }
                            }
                            Ok(None) => {}
                            Err(_) => {
                                let err_name = self.undo_save_error_target_name(redirect, &target);
                                let mut stderr = Vec::new();
                                writeln!(
                                    &mut stderr,
                                    "{}redirection error: cannot duplicate fd: Too many open files",
                                    self.script_name_prefix()
                                )?;
                                writeln!(
                                    &mut stderr,
                                    "{}{err_name}: Too many open files",
                                    self.error_prefix()
                                )?;
                                self.write_default_stderr(&stderr)?;
                                self.exit_code = 1;
                                if self.posix_special_redirect_failure_exits(cmd) {
                                    return Err(ExecuteError::ExitCode(1));
                                }
                                return Ok(Some(1));
                            }
                        }
                    }
                }
                self.fd_walk_record_fixed_entry(&mut walk_space, redirect);
            }
            // Mark the redirect as handled before dispatching: every arm
            // below ends in a `continue`, which would otherwise bypass a
            // bottom-of-loop flag and make `exec >&file` fall through to
            // the legacy redirect_out shortcut with the raw `&word` target
            // (GNU redir.c do_redirection_internal applies the whole list;
            // exec with only redirections always ends with status 0 unless
            // a redirection itself fails).
            handled = true;
            // GNU redir.c do_redirection_internal → redir_varassign
            // (redir.c:1133-1166): `exec {var}>file` allocates a fresh
            // descriptor in list order and assigns it to var persistently
            // (exec redirections are never undone). A failed redirect stops
            // the list — do_redirections returns on the first error.
            if redirect.fd_var.is_some() {
                // rubash#3893: a `{var}<<` / `{var}<<<` entry binds
                // its heredoc at THIS walk position — GNU's single
                // ordered walk (redir.c:237 do_redirections) dups the
                // materialized body with F_DUPFD at the entry's own
                // position (redir.c:1082) and redir_varassign binds
                // the variable there (redir.c:1113) — so a later
                // entry's undo-save for an already-open redirector
                // claims the slot AFTER the var's (occupied_slots is
                // the walk prefix: only the entries before the
                // allocation point count, see
                // command_own_numbered_slots). The generic fd_var
                // applier below has no HereDoc/HereString arm (it is
                // a no-op for those kinds), so a twin that binds here
                // is recorded and the tail loop skips it; a twin that
                // cannot bind here (no twin, or a twin without
                // fd_var) falls through to the generic path and the
                // tail loop still owns it.
                let mut heredoc_error: Option<ExecuteError> = None;
                let mut heredoc_bound = false;
                if matches!(
                    redirect.kind,
                    crate::parser::RedirectKind::HereDoc | crate::parser::RedirectKind::HereString
                ) {
                    if let Some((twin_idx, info)) = heredoc_twins.next() {
                        match self.execute_dynamic_fd_var_heredoc(
                            info,
                            false,
                            &occupied_slots,
                            &FdWalkSpace::new(),
                        ) {
                            Ok(true) => {
                                bound_fd_var_heredoc_twins.insert(twin_idx);
                                heredoc_bound = true;
                            }
                            Ok(false) => {}
                            Err(error) => heredoc_error = Some(error),
                        }
                    }
                }
                if heredoc_bound {
                    continue;
                }
                let outcome = match heredoc_error {
                    Some(error) => Err(error),
                    None => self.execute_dynamic_fd_var_redirect(
                        redirect,
                        false,
                        false,
                        &occupied_slots,
                        &std::collections::HashSet::new(),
                        0,
                        // rubash#2612: this loop is itself GNU's ordered
                        // walk over the persistent table — fixed entries
                        // bind into the table in list order around this
                        // call — so the table IS the evolved descriptor
                        // space and the walk overlay stays empty.
                        &FdWalkSpace::new(),
                    ),
                };
                match outcome {
                    Ok(_) => {}
                    Err(ExecuteError::IoError(error)) => {
                        let mut stderr = Vec::new();
                        // GNU redir.c redirection_error (internal_error
                        // family) honors gnu_errfmt (rubash#1038).
                        writeln!(
                            &mut stderr,
                            "{}{}",
                            self.error_prefix(),
                            crate::posix_errors::message(&error)
                        )?;
                        self.write_default_stderr(&stderr)?;
                        self.exit_code = 1;
                        // rubash#2125: this inline arm is bare `exec`'s
                        // own do_redirections — a redir_varassign failure
                        // here is EX_REDIRFAIL (execute_cmd.c:5613), and
                        // `exec` is a special builtin, so a posixly_correct
                        // non-interactive shell takes the
                        // execute_cmd.c:4865-4875 jump at status 1 instead
                        // of completing the command. The diagnostic above
                        // is the redirection_error report GNU emits
                        // before the jump (redir.c:135).
                        if self.posix_special_redirect_failure_exits(cmd) {
                            return Err(ExecuteError::ExitCode(1));
                        }
                        return Ok(Some(1));
                    }
                    Err(error) => return Err(error),
                }
                continue;
            }
            // rubash#2615/#3991: this entry's undo save was claimed
            // and materialized at the top of this iteration (see
            // fd_walk_register_saves there): exec_builtin's list
            // carries a redirection_undo_list (execute_cmd.c:5619)
            // whose saves are live for the walk's duration — a
            // later entry can dup from a save slot and a later
            // `{var}` allocation counts the slots through
            // occupied_slots — and the wrapper disposes them once
            // the whole list stands.
            // rubash#2635: an explicit redirector at/above the
            // RLIMIT_NOFILE soft limit fails at THIS list position —
            // GNU's redir_open runs first (the target file is
            // created), then the dup2 onto the redirector fails
            // EBADF (redir.c r_output_direction / redir.c:1215) and
            // redirection_error stops the walk. Close forms are
            // exempt (r_close_this ignores the result) and a
            // self-dup is a no-op; a dup's diagnostic names the
            // source fd. The pre-open below mirrors each arm's own
            // validation open so the creation side effect stands
            // exactly as if the arm had run.
            {
                let gate_fd = redirect.fd.unwrap_or(match redirect.kind {
                    crate::parser::RedirectKind::Input
                    | crate::parser::RedirectKind::ReadWrite
                    | crate::parser::RedirectKind::DuplicateInput
                    | crate::parser::RedirectKind::CloseInput
                    | crate::parser::RedirectKind::HereDoc
                    | crate::parser::RedirectKind::HereString => 0,
                    _ => 1,
                });
                let gate_name = match redirect.kind {
                    crate::parser::RedirectKind::CloseOutput
                    | crate::parser::RedirectKind::CloseInput => None,
                    crate::parser::RedirectKind::DuplicateOutput
                    | crate::parser::RedirectKind::DuplicateInput => {
                        redirect_target_fd_and_move(&target).and_then(|(source_fd, _)| {
                            (source_fd != gate_fd && self.redirect_fd_over_limit(gate_fd))
                                .then_some(source_fd)
                        })
                    }
                    crate::parser::RedirectKind::Output
                    | crate::parser::RedirectKind::Append
                    | crate::parser::RedirectKind::ClobberOutput
                    | crate::parser::RedirectKind::CombinedOutput
                    | crate::parser::RedirectKind::CombinedAppend
                    | crate::parser::RedirectKind::Input
                    | crate::parser::RedirectKind::ReadWrite
                    // rubash#3195: a heredoc / here-string entry is
                    // materialized first (here_document_to_fd,
                    // redir.c:1072) and the dup2 onto its redirector
                    // fails the same way (redir.c:1120) — the gate
                    // names the redirector itself. There is no
                    // filesystem pre-open for the gate_fires probe
                    // below: the body materialization is the open.
                    | crate::parser::RedirectKind::HereDoc
                    | crate::parser::RedirectKind::HereString => {
                        self.redirect_fd_over_limit(gate_fd).then_some(gate_fd)
                    }
                    _ => None,
                };
                if let Some(name_fd) = gate_name {
                    let mut gate_fires = true;
                    match redirect.kind {
                        crate::parser::RedirectKind::Append
                        | crate::parser::RedirectKind::CombinedAppend => {
                            gate_fires =
                                self.open_append_target_for(Some(redirect), &target).is_ok();
                        }
                        crate::parser::RedirectKind::Output
                        | crate::parser::RedirectKind::ClobberOutput
                        | crate::parser::RedirectKind::CombinedOutput => {
                            crate::executor::shell_options::probe_output_redirect(
                                self,
                                Some(redirect),
                                &target,
                                redirect.clobber,
                            )?;
                        }
                        crate::parser::RedirectKind::ReadWrite => {
                            if is_null_device(&target) {
                                gate_fires = self.probe_input_redirect_readwrite(&target).is_ok();
                            } else if !target.starts_with("/dev/")
                                && !crate::special_paths::is_net_redirect_target(&target)
                            {
                                let path = self.session_path(shell_path_to_windows(
                                    &target,
                                    &self.shell_state.env_vars,
                                ));
                                gate_fires = FileFd::open_readwrite_pair(path).is_ok();
                            }
                        }
                        crate::parser::RedirectKind::Input => {
                            // GNU's open runs first: a target that
                            // cannot be opened reports its own errno
                            // from the arm below, never the limit's.
                            let path = self.session_path(shell_path_to_windows(
                                &target,
                                &self.shell_state.env_vars,
                            ));
                            gate_fires = FileFd::open_read(path).is_ok();
                        }
                        _ => {}
                    }
                    if gate_fires {
                        let mut stderr = Vec::new();
                        writeln!(
                            &mut stderr,
                            "{}{name_fd}: Bad file descriptor",
                            self.error_prefix()
                        )?;
                        self.write_default_stderr(&stderr)?;
                        self.exit_code = 1;
                        if self.posix_special_redirect_failure_exits(cmd) {
                            return Err(ExecuteError::ExitCode(1));
                        }
                        return Ok(Some(1));
                    }
                }
            }
            match redirect.kind {
                crate::parser::RedirectKind::Output
                | crate::parser::RedirectKind::Append
                | crate::parser::RedirectKind::ClobberOutput
                | crate::parser::RedirectKind::CombinedOutput
                | crate::parser::RedirectKind::CombinedAppend => {
                    let fd = redirect.fd.unwrap_or(1);
                    if is_closed_redirect_target(&target) {
                        if let Some(name) = redirect.fd_var.as_deref() {
                            self.close_dynamic_fd(name)?;
                        } else {
                            // GNU redir.c r_close_this: close(redirector)
                            // closes the descriptor wholesale — both
                            // directions die, whichever spelling (`>&-` or
                            // `<&-`) named it (rubash#1590).
                            self.close_persistent_fd(fd)?;
                            self.shell_state
                                .env_vars
                                .insert(fd_closed_key(fd), "1".to_string());
                        }
                        continue;
                    }
                    // rubash#2385: a PATH-spelled target naming a pipe
                    // READ end is an open, not a dup — the dup apply
                    // below would copy the read end's empty write side
                    // and strand every later write at EBADF, where
                    // GNU's open attaches to the pipe's other end.
                    // Only this shape diverts (a `&N` dup spelling and
                    // every other target keep the arms below).
                    if !super::execution_misc::redirect_target_is_dup_spelling(&target) {
                        if let Some(source_fd) =
                            super::execution_misc::dev_stdio_redirect_fd(&target)
                        {
                            if self.fd_table.output_endpoint(source_fd).is_none()
                                && self.fd_alias_complementary_write_available(source_fd)
                            {
                                if let Some(endpoint) =
                                    self.fd_alias_complementary_write_endpoint(source_fd)
                                {
                                    self.flush_persistent_output_process_substitution(fd)?;
                                    self.fd_table.open_output(fd, endpoint, fd >= 10);
                                    self.shell_state.env_vars.remove(&fd_closed_key(fd));
                                    self.record_output_fd_ledger(fd);
                                    continue;
                                }
                            }
                        }
                    }
                    // rubash#2690: an fd-alias PATH spelling is
                    // serviced by an OPEN, not a dup (the split
                    // execution_misc::redirect_target_is_dup_spelling
                    // documents, rubash#1963): GNU's open of the magic
                    // link over a regular-file description is a FRESH
                    // open of the underlying file (redir.c:725
                    // redir_open; the RF_DEVFD dup special case at
                    // redir.c:603-608 compiles only without
                    // HAVE_DEV_FD), so `exec >/dev/stdout` with fd 1
                    // bound to a file truncates it and takes its own
                    // offset instead of sharing fd 1's description.
                    // The dup arm below classifies the spelling by
                    // its fd number and would copy the endpoint —
                    // divert here, through the alias layer's reopen
                    // resolution, and bind the fresh open the way the
                    // plain-file arm binds: noclobber gate first
                    // (redir.c:676 noclobber_open rides the plain
                    // open), then the FileFd bind and ledger.
                    if !super::execution_misc::redirect_target_is_dup_spelling(&target) {
                        if let Some(source_fd) =
                            super::execution_misc::dev_stdio_redirect_fd(&target)
                        {
                            if let Some(path) = self.fd_alias_reopen_path(source_fd) {
                                let append = matches!(
                                    redirect.kind,
                                    crate::parser::RedirectKind::Append
                                        | crate::parser::RedirectKind::CombinedAppend
                                );
                                if !append
                                    && !redirect.clobber
                                    && crate::builtins::set::shell_option_enabled(
                                        &self.shell_state.env_vars,
                                        "noclobber",
                                    )
                                {
                                    return Err(ExecuteError::from(
                                        crate::posix_errors::path_error(
                                            &target,
                                            std::io::Error::new(
                                                std::io::ErrorKind::AlreadyExists,
                                                "cannot overwrite existing file",
                                            ),
                                        ),
                                    ));
                                }
                                self.flush_persistent_output_process_substitution(fd)?;
                                let file_fd = FileFd::open_write(path, append, false)
                                    .map_err(|e| crate::posix_errors::path_error(&target, e))?;
                                self.fd_table.open_output(
                                    fd,
                                    FdWriteEndpoint::File(file_fd),
                                    fd >= 10,
                                );
                                self.shell_state.env_vars.remove(&fd_closed_key(fd));
                                self.shell_state
                                    .env_vars
                                    .remove(&fd_output_process_substitution_key(fd));
                                self.shell_state
                                    .env_vars
                                    .insert(fd_output_key(fd), target.clone());
                                if matches!(
                                    redirect.kind,
                                    crate::parser::RedirectKind::CombinedOutput
                                        | crate::parser::RedirectKind::CombinedAppend
                                ) {
                                    self.flush_persistent_output_process_substitution(2)?;
                                    self.share_fd_output_file(fd, 2, &target, fd >= 10);
                                }
                                continue;
                            }
                        }
                    }
                    if let Some((source_fd, move_source)) = redirect_target_fd_and_move(&target) {
                        // GNU redir.c: the dup/move apply is guarded by
                        // `redir_fd != redirector` — a self-dup/self-move
                        // is a no-op even for a closed fd, and a self-move
                        // must not close the fd (rubash#1236).
                        if source_fd == fd {
                            continue;
                        }
                        // dup2 onto an fd holding a process substitution
                        // closes the old description first (rubash#1336).
                        self.flush_persistent_output_process_substitution(fd)?;
                        self.copy_exec_output_fd_resolving_ambient(fd, source_fd, &ambient);
                        if move_source {
                            // GNU redir.c dup/move case: a move closes the
                            // source descriptor wholesale (close(redir_fd)).
                            self.close_persistent_fd(source_fd)?;
                        }
                        continue;
                    }
                    // GNU redir.c:832-838: exec >&WORD with a non-numeric
                    // WORD and redirector 1 translates to r_err_and_out -
                    // both stdout and stderr go to WORD
                    // (redir4.sub: exec >&${TMPDIR}/err-and-out).
                    if redirect.fd.unwrap_or(1) == 1
                        && redirect.fd_var.is_none()
                        && target.starts_with('&')
                        && redirect_target_fd(&target).is_none()
                    {
                        let path = target.strip_prefix('&').unwrap_or(&target).to_string();
                        // rubash#3828: the probe's open IS the entry's
                        // one open (GNU redir.c do_redirection_internal
                        // / redir_open) — adopt its File as the bind
                        // instead of opening the target by path again
                        // (a target created with a mode lacking
                        // owner-write fails the second open EACCES). A
                        // FIFO / net / special target probes to None and
                        // keeps the plain bind below, whose open is its
                        // single pairing open (rubash#2880).
                        let probed = if !is_null_device(&path) {
                            crate::executor::shell_options::probe_output_redirect_file(
                                self,
                                Some(redirect),
                                &path,
                                redirect.clobber,
                            )?
                        } else {
                            None
                        };
                        self.flush_persistent_output_process_substitution(1)?;
                        match probed {
                            Some(file) => {
                                self.set_fd_output_file_from_file(1, path.clone(), false, file)?
                            }
                            None => self.set_fd_output_file(1, path.clone(), false, false)?,
                        }
                        self.flush_persistent_output_process_substitution(2)?;
                        self.share_fd_output_file(1, 2, &path, false);
                        continue;
                    }
                    // rubash#2385: a spelling target naming a pipe
                    // READ end binds the pipe's other end — GNU's open
                    // of the alias attaches there (redir.c redir_open),
                    // while the literal open below would bind the
                    // process's own same-numbered descriptor. Only the
                    // complementary case diverts: a regular-file
                    // endpoint keeps the fresh-open path below, a
                    // socket keeps its ENXIO failure, and a source
                    // WITH a write endpoint keeps the dup serve the
                    // fall-through reaches.
                    if let Some(source_fd) = super::execution_misc::dev_stdio_redirect_fd(&target) {
                        if let Some(error) = self.fd_alias_spelling_open_error(source_fd) {
                            return Err(ExecuteError::from(crate::posix_errors::path_error(
                                &target, error,
                            )));
                        }
                        if self.fd_alias_reopen_path(source_fd).is_none()
                            && self.fd_table.output_endpoint(source_fd).is_none()
                        {
                            if let Some(endpoint) =
                                self.fd_alias_complementary_write_endpoint(source_fd)
                            {
                                self.flush_persistent_output_process_substitution(fd)?;
                                self.fd_table.open_output(fd, endpoint, fd >= 10);
                                self.shell_state.env_vars.remove(&fd_closed_key(fd));
                                self.record_output_fd_ledger(fd);
                                continue;
                            }
                        }
                    }
                    // rubash#2090: a quoted ">(...)" target is a literal
                    // filename (subst.c:11365-11372), not a span — only a
                    // parser-recorded span may bind a substitution here.
                    if super::external_setup::redirect_target_span_is_recorded(redirect)
                        && self.open_persistent_output_process_substitution(fd, &target)?
                    {
                        continue;
                    }
                    let append = matches!(
                        redirect.kind,
                        crate::parser::RedirectKind::Append
                            | crate::parser::RedirectKind::CombinedAppend
                    );
                    // rubash#3828: the probe's open IS the entry's one
                    // open (GNU redir.c do_redirection_internal /
                    // redir_open: one open per redirect entry) — keep
                    // its File for the bind below instead of opening
                    // the target by path again (a target created with
                    // a mode lacking owner-write fails the second open
                    // EACCES). The probe still validates first: a FIFO
                    // opened here and dropped consumes the rendezvous
                    // pairing, the reader takes EOF in the zero-writer
                    // gap and exits, and the bind open below then blocks
                    // forever (rubash#2880 — the same consumption the
                    // rubash#1820 / #1868 carve-outs removed from the
                    // builtin faces), so FIFOs probe to None and the
                    // plain bind below is their single pairing open;
                    // net targets likewise resolve only (rubash#1967).
                    // The append arm skips the probe: its bind open in
                    // set_fd_output_file is already the single open.
                    let probed = if !is_null_device(&target) && !append {
                        crate::executor::shell_options::probe_output_redirect_file(
                            self,
                            Some(redirect),
                            &target,
                            redirect.clobber,
                        )?
                    } else {
                        None
                    };
                    // Rebinding closes the descriptor's previous
                    // description first in GNU; run a pending process
                    // substitution's deferred body (rubash#1336).
                    self.flush_persistent_output_process_substitution(fd)?;
                    match probed {
                        Some(file) => {
                            self.set_fd_output_file_from_file(fd, target.clone(), fd >= 10, file)?
                        }
                        None => self.set_fd_output_file(fd, target.clone(), fd >= 10, append)?,
                    }
                    if matches!(
                        redirect.kind,
                        crate::parser::RedirectKind::CombinedOutput
                            | crate::parser::RedirectKind::CombinedAppend
                    ) {
                        // &>file / &>>file: stderr follows stdout through
                        // the same open file description (redir.c
                        // r_err_and_out / r_append_err_and_out).
                        self.flush_persistent_output_process_substitution(2)?;
                        self.share_fd_output_file(fd, 2, &target, fd >= 10);
                    }
                }
                crate::parser::RedirectKind::DuplicateOutput => {
                    let fd = redirect.fd.unwrap_or(1);
                    if is_closed_redirect_target(&target) {
                        self.close_persistent_fd(fd)?;
                        self.shell_state
                            .env_vars
                            .insert(fd_closed_key(fd), "1".to_string());
                        continue;
                    }
                    if let Some((source_fd, move_source)) = redirect_target_fd_and_move(&target) {
                        // Self-dup/self-move: no-op (see the output arm
                        // above; rubash#1236).
                        if source_fd == fd {
                            continue;
                        }
                        self.flush_persistent_output_process_substitution(fd)?;
                        self.copy_exec_output_fd_resolving_ambient(fd, source_fd, &ambient);
                        if move_source {
                            self.close_persistent_fd(source_fd)?;
                        }
                        continue;
                    }
                    if redirect.fd.unwrap_or(1) == 1
                        && redirect.fd_var.is_none()
                        && target.starts_with('&')
                    {
                        // GNU redir.c:832-838 r_duplicating_output_word
                        // translation (see above).
                        let path = target.strip_prefix('&').unwrap_or(&target).to_string();
                        // rubash#3828: the probe's open IS the entry's
                        // one open — adopt its File as the bind (see the
                        // fixed-fd arm above); a FIFO / net / special
                        // target probes to None and keeps the plain bind.
                        let probed = if !is_null_device(&path) {
                            crate::executor::shell_options::probe_output_redirect_file(
                                self,
                                Some(redirect),
                                &path,
                                redirect.clobber,
                            )?
                        } else {
                            None
                        };
                        self.flush_persistent_output_process_substitution(1)?;
                        match probed {
                            Some(file) => {
                                self.set_fd_output_file_from_file(1, path.clone(), false, file)?
                            }
                            None => self.set_fd_output_file(1, path.clone(), false, false)?,
                        }
                        self.flush_persistent_output_process_substitution(2)?;
                        self.share_fd_output_file(1, 2, &path, false);
                        continue;
                    }
                    // Other non-numeric dup targets stay AMBIGUOUS_REDIRECT
                    // (redir.c:839-843); reject_ambiguous_redirects already
                    // reported them before exec ran.
                }
                crate::parser::RedirectKind::CloseOutput => {
                    let fd = redirect.fd.unwrap_or(1);
                    self.close_persistent_fd(fd)?;
                    self.shell_state
                        .env_vars
                        .insert(fd_closed_key(fd), "1".to_string());
                }
                crate::parser::RedirectKind::Input | crate::parser::RedirectKind::ReadWrite => {
                    let fd = redirect.fd.unwrap_or(0);
                    if is_closed_redirect_target(&target) {
                        self.close_persistent_fd(fd)?;
                        self.shell_state
                            .env_vars
                            .insert(fd_closed_key(fd), "1".to_string());
                        continue;
                    }
                    // rubash#3806: rebinding an fd that still holds an
                    // output process substitution closes the old write
                    // descriptor in GNU — dup2 onto the redirector
                    // replaces it wholesale (redir.c
                    // do_redirection_internal), so the substitution
                    // reader sees EOF and its body finishes. Run the
                    // deferred body BEFORE the input bind below
                    // retires the write arm and clears the
                    // registration, or `exec 2> >(cat > f);
                    // exec 2<input; exec 2>&-` loses the body entirely.
                    self.flush_persistent_output_process_substitution(fd)?;
                    // rubash#2385: a ReadWrite PATH spelling naming a
                    // pipe read end is ONE O_RDWR open in GNU — the
                    // dup copy below would bind the read direction
                    // only and strand the write direction at EBADF.
                    // Copy the read side, then install the
                    // complementary write end. (A plain Input spelling
                    // keeps the copy alone: an input open of a read
                    // end IS the read end.)
                    if redirect.kind == crate::parser::RedirectKind::ReadWrite
                        && !super::execution_misc::redirect_target_is_dup_spelling(&target)
                    {
                        if let Some(source_fd) =
                            super::execution_misc::dev_stdio_redirect_fd(&target)
                        {
                            if self.fd_table.output_endpoint(source_fd).is_none()
                                && self.fd_alias_complementary_write_available(source_fd)
                            {
                                if let Some(endpoint) =
                                    self.fd_alias_complementary_write_endpoint(source_fd)
                                {
                                    self.copy_persistent_input_fd(fd, source_fd);
                                    // rubash#3655: the complementary write
                                    // endpoint joins the copied read arm on
                                    // ONE O_RDWR description — install the
                                    // pair, or the output bind would retire
                                    // the read arm (dup2 wholesale).
                                    if let Some(read) = self.fd_table.read_endpoint(fd) {
                                        self.fd_table.open_readwrite(fd, read, endpoint, fd >= 10);
                                    } else {
                                        self.fd_table.open_output(fd, endpoint, fd >= 10);
                                    }
                                    self.shell_state.env_vars.remove(&fd_closed_key(fd));
                                    self.record_output_fd_ledger(fd);
                                    continue;
                                }
                            }
                        }
                    }
                    // rubash#2479: an fd-alias PATH spelling (/dev/fd/N,
                    // /dev/std*, /proc/self/fd/N) is an OPEN, not a dup —
                    // the dup applies below answer for it only because
                    // redirect_target_fd_and_move falls back to the alias
                    // table for words without `&`. GNU's open of the alias
                    // (redir.c redir_open over the magic link) binds a
                    // FRESH description of a regular-file target (offset
                    // 0; the source fd does not move) and a dup of every
                    // other endpoint kind — the compound binder's dispatch
                    // (command_input_scope.rs, rubash#2256). An alias whose
                    // endpoint is absent falls through to the ladder below,
                    // keeping the dangling-alias outcome it has today.
                    if !super::execution_misc::redirect_target_is_dup_spelling(&target) {
                        if let Some(source_fd) =
                            super::execution_misc::dev_stdio_redirect_fd(&target)
                        {
                            if self.fd_table.read_endpoint(source_fd).is_some() {
                                if let Some(error) = self.fd_alias_spelling_open_error(source_fd) {
                                    return Err(ExecuteError::from(
                                        crate::posix_errors::path_error(&target, error),
                                    ));
                                }
                                if redirect.kind == crate::parser::RedirectKind::ReadWrite {
                                    self.set_fd_readwrite_file(fd, &target, fd != 0)
                                        .map_err(|e| crate::posix_errors::path_error(&target, e))?;
                                } else if let Some(path) = self.fd_alias_reopen_path(source_fd) {
                                    match FileFd::open_read(path) {
                                        Ok(fresh) => self.set_fd_input_file(fd, fresh, fd != 0),
                                        Err(_) => self.copy_persistent_input_fd(fd, source_fd),
                                    }
                                } else {
                                    self.copy_persistent_input_fd(fd, source_fd);
                                }
                                continue;
                            }
                        }
                    }
                    if let Some((source_fd, move_source)) = redirect_target_fd_and_move(&target) {
                        // Self-dup/self-move: no-op (rubash#1236).
                        if source_fd == fd {
                            continue;
                        }
                        self.copy_persistent_input_fd(fd, source_fd);
                        if move_source {
                            self.close_persistent_fd(source_fd)?;
                        }
                        continue;
                    }
                    if let Some(source_fd) = redirect_target_fd(&target) {
                        self.copy_persistent_input_fd(fd, source_fd);
                        continue;
                    }

                    if let Some(source) = target
                        .strip_prefix("<(")
                        .and_then(|target| target.strip_suffix(')'))
                        // rubash#2090: value-text shape alone does not
                        // admit the span — GNU expand_word_internal
                        // (subst.c:11365-11372) refuses a `<(` whose `<`
                        // was quoted (Q_DOUBLE_QUOTES), so only a
                        // parser-recorded (unquoted) span is live; a
                        // quoted target falls through to the literal
                        // open below. Same recorded-span admission as
                        // every other materialization arm (rubash#1931).
                        .filter(|_| {
                            super::external_setup::redirect_target_span_is_recorded(redirect)
                        })
                    {
                        // rubash#1021: GNU process_substitute (subst.c)
                        // forks the body and binds the pipe read end
                        // immediately; collecting its output first (the
                        // fallback below) blocks `exec` until the
                        // producer exits — forever for `tail -f`. Spawn
                        // the body as a child shell on a real pipe
                        // instead (same shape as the coproc spawn).
                        if self.bind_input_process_substitution_child(
                            fd,
                            source,
                            super::command_text::procsub_body_seed_line(
                                cmd,
                                self.ambient_line.get(),
                            ),
                        ) {
                            continue;
                        }
                        if let Some(input) = self.process_substitution_output(source) {
                            self.fd_table.open_input(
                                fd,
                                FdReadEndpoint::process_substitution(&input),
                                fd != 0,
                            );
                            self.set_fd_input_text(fd, input, fd != 0);
                            continue;
                        }
                    }

                    // The fd-0 spelling judgment is the registry's (issue
                    // rubash#1973): `fd_alias_target == Some(0)` carries
                    // exactly the canonical spellings the literal table
                    // matched — GNU rejects the leading-zero family on
                    // every face, so `exec 0</dev/fd/00` falls through to
                    // the filesystem open and fails ENOENT there.
                    if crate::special_paths::fd_alias_target(&target) == Some(0) {
                        self.fd_table.open_input(
                            fd,
                            FdReadEndpoint::InheritedProcessStdin,
                            fd != 0,
                        );
                        continue;
                    }

                    // The operator token keeps any numeric redirector prefix
                    // (`exec 6<>file` lexes as `6<>`), so match on the
                    // suffix (redir.tests: `exec 6<>$TMPDIR/bash-c` then
                    // `echo to c 1>&6`). Real handle on the slot: [N]<> is a
                    // single O_RDWR open file description (redir.c
                    // r_input_output) shared by both directions.
                    if redirect.operator.ends_with("<>") {
                        self.set_fd_readwrite_file(fd, &target, fd != 0)
                            .map_err(|e| crate::posix_errors::path_error(&target, e))?;
                    } else if crate::special_paths::is_net_redirect_target(&target) {
                        // rubash#1026: `N</dev/tcp/host/port` also
                        // connects (redir.c netopen serves both
                        // directions); the socket binds as the read end.
                        let file = self.open_net_redirect(&target)?;
                        let file_fd = FileFd::from_file(file, target.clone().into());
                        self.set_fd_input_file(fd, file_fd, fd != 0);
                    } else if crate::special_paths::is_zero_device(&target)
                        || crate::special_paths::is_full_device(&target)
                    {
                        // rubash#1898: the zero/full devices read as
                        // an unbounded zero stream — bind the
                        // pump-fed source handle (a real handle, so
                        // the descriptor behaves like the device).
                        let file = Self::zero_device_file(&target)
                            .map_err(|e| crate::posix_errors::path_error(&target, e))?;
                        let file_fd = FileFd::from_file(file, target.clone().into());
                        self.set_fd_input_file(fd, file_fd, fd != 0);
                    } else if crate::special_paths::is_random_device(&target) {
                        // niubash#758: the entropy devices read as
                        // an unbounded CSPRNG stream — the pump-fed
                        // random source, the zero arm's construction
                        // with a different byte source.
                        let file = Self::random_device_file(&target)
                            .map_err(|e| crate::posix_errors::path_error(&target, e))?;
                        let file_fd = FileFd::from_file(file, target.clone().into());
                        self.set_fd_input_file(fd, file_fd, fd != 0);
                    } else if let Some(bytes) =
                        crate::special_paths::synthetic_proc_content(&target)
                    {
                        // Registry first (rubash#1917 exec-fd face): a
                        // synthetic /proc file has no filesystem file
                        // behind the mapped path on Windows, so the
                        // plain open below reported it ENOENT and the
                        // descriptor never bound. Serve the generated
                        // snapshot bytes through the fd byte channel —
                        // procfs static-snapshot semantics, the same
                        // shape the process-substitution fallback above
                        // binds.
                        self.set_fd_input_bytes(fd, bytes, fd != 0);
                    } else if let Some(link) = {
                        let (cwd_forms, root_forms) = self.proc_link_forms();
                        crate::special_paths::synthetic_link_target(
                            &target,
                            Some(&cwd_forms),
                            Some(&root_forms),
                        )
                    } {
                        // SyntheticLink (rubash#1900): the open goes
                        // to the resolved native target (the session
                        // cwd answers for self/cwd), exactly as the
                        // open ladder binds it.
                        // rubash#1937: a DIRECTORY target (self/cwd)
                        // has no openable handle on Windows, but
                        // GNU's bind succeeds — only reads fail
                        // (EISDIR). Bind the directory endpoint
                        // instead of failing the whole redirect at
                        // open. (Off Windows proc_unary_facts is a
                        // stub and the real open below serves.)
                        if crate::proc_vfs::proc_unary_facts(&target)
                            .is_some_and(|facts| facts.is_link && facts.link_target_is_dir)
                        {
                            self.set_fd_input_directory(fd, fd != 0);
                        } else {
                            let file = FileFd::open_read(std::path::PathBuf::from(&link.native))
                                .map_err(|e| crate::posix_errors::path_error(&target, e))?;
                            self.set_fd_input_file(fd, file, fd != 0);
                        }
                    } else {
                        // G-02 session-cwd anchor (rubash#1887): see
                        // set_fd_readwrite_file — without it `exec
                        // 10<infile` after `cd` opens against the
                        // process cwd and reports ENOENT for a file in
                        // the shell's own cwd (redir8.sub's shape, once
                        // the session and process cwds diverge).
                        let path = self.session_path(shell_path_to_windows(
                            &target,
                            &self.shell_state.env_vars,
                        ));
                        let file = FileFd::open_read(path)
                            .map_err(|e| crate::posix_errors::path_error(&target, e))?;
                        self.set_fd_input_file(fd, file, fd != 0);
                    }
                }
                crate::parser::RedirectKind::CloseInput => {
                    let fd = redirect.fd.unwrap_or(0);
                    self.close_persistent_fd(fd)?;
                    self.shell_state
                        .env_vars
                        .insert(fd_closed_key(fd), "1".to_string());
                }
                crate::parser::RedirectKind::DuplicateInput => {
                    let fd = redirect.fd.unwrap_or(0);
                    if let Some((source_fd, move_source)) = redirect_target_fd_and_move(&target) {
                        // Self-dup/self-move: no-op, succeeds even when
                        // the fd is closed (rubash#1236) — judge it before
                        // the is_open check below.
                        if source_fd == fd {
                            continue;
                        }
                        if self.fd_table.is_open(source_fd) {
                            self.copy_persistent_input_fd(fd, source_fd);
                            if move_source {
                                // `N<&M-` moves the descriptor wholesale:
                                // both directions of M close (redir.c
                                // dup_redirects move case).
                                let _ = self.close_persistent_fd(source_fd);
                            }
                        } else {
                            self.shell_state
                                .env_vars
                                .insert(fd_closed_key(fd), "1".to_string());
                            // GNU redirection_error (redir.c:149-161): an
                            // EBADF from a dup/move redirection names the
                            // *source* fd (redirectee.dest), not the target.
                            let _ = self.write_default_stderr(
                                format!(
                                    "{}{}: Bad file descriptor
",
                                    self.error_prefix(),
                                    source_fd
                                )
                                .as_bytes(),
                            );
                            self.exit_code = 1;
                        }
                    }
                }
                crate::parser::RedirectKind::HereDoc | crate::parser::RedirectKind::HereString => {
                    // GNU redir.c here_document_to_fd (redir.c:423 +
                    // :1065-1072): the body materializes at this list
                    // position and dup2's onto the redirector — under a
                    // redirect-only exec the bind is persistent, and
                    // EVERY entry binds (rubash#3578: `exec 14<<A 15<<B`
                    // kept only fd 15). An unnumbered here-string has no
                    // heredoc_redirects twin; its fd-0 bind is the
                    // `here_string` path below.
                    let unnumbered_here_string =
                        matches!(redirect.kind, crate::parser::RedirectKind::HereString)
                            && redirect.fd.is_none();
                    if !unnumbered_here_string {
                        if let Some((_, info)) = heredoc_twins.next() {
                            if info.body.is_some() || info.body_carrier.is_some() {
                                let fd = redirect.fd.unwrap_or(0);
                                let input = self.expand_heredoc_redirect_text(info);
                                self.set_fd_input_text(fd, input, fd != 0);
                            }
                        }
                    }
                }
                _ => {}
            }
            handled = true;
        }

        // `{var}<<EOF` heredocs live in heredoc_redirects, not redirects.
        // GNU redir.c make_here_document writes the body to a temp file and
        // redir_varassign binds the fresh fd to var persistently under exec
        // (vredir1.sub: `exec {v}<<-EOF` leaves v holding a readable fd).
        // rubash#3893: only the twins the walk did NOT bind at their list
        // positions reach this loop (a store with no `redirects` twin) —
        // a twin the fd_var branch already bound is skipped, never rebound.
        for (twin_idx, redirect) in cmd.heredoc_redirects.iter().enumerate() {
            if bound_fd_var_heredoc_twins.contains(&twin_idx) {
                continue;
            }
            if redirect.fd_var.is_none() {
                continue;
            }
            handled = true;
            // rubash#2282: heredoc entries apply after the plain list
            // here too, so every numbered slot counts as occupied.
            occupied_slots.extend(command_own_numbered_slots(cmd));
            match self.execute_dynamic_fd_var_heredoc(
                redirect,
                false,
                &occupied_slots,
                &FdWalkSpace::new(),
            ) {
                Ok(_) => {}
                Err(ExecuteError::IoError(error)) => {
                    let mut stderr = Vec::new();
                    writeln!(
                        &mut stderr,
                        "{}{}",
                        self.error_prefix(),
                        crate::posix_errors::message(&error)
                    )?;
                    self.write_default_stderr(&stderr)?;
                    self.exit_code = 1;
                    return Ok(Some(1));
                }
                Err(error) => return Err(error),
            }
        }

        if cmd.here_string.is_some() || cmd.here_string_carrier.is_some() {
            // `exec <<<word`: a plain here-string lives in the command's
            // stdin mirror fields, not in heredoc_redirects
            // (parser/redirections.rs assign_here_string_redirect_raw), so
            // the heredoc path below never sees it. Materialize it exactly
            // like a command's staged stdin (command_input_redirect) and
            // bind it persistently to fd 0 (rubash#1413).
            let mut input = if cmd.here_string_carrier.is_some() {
                self.expand_here_string_mut_from_carrier(&cmd.here_string_carrier)
            } else {
                self.expand_here_string_mut(cmd.here_string.as_deref().unwrap_or_default())
            };
            input.push('\n');
            self.set_fd_input_text(0, input, false);
            return Ok(Some(0));
        }

        // Any heredoc entry the walk did not pair (a store with no
        // `redirects` twin) still binds at its tail position, the same
        // persistent-descriptor semantics the paired entries got.
        for (_, info) in heredoc_twins {
            if info.fd_var.is_none() && (info.body.is_some() || info.body_carrier.is_some()) {
                let fd = info.fd.unwrap_or(0);
                let input = self.expand_heredoc_redirect_text(info);
                self.set_fd_input_text(fd, input, fd != 0);
                handled = true;
            }
        }

        if handled {
            // GNU applys the redirections and keeps `exec` itself as a
            // no-op with status 0 (redir.c / builtins/exec.def: `exec`
            // with only redirections).
            return Ok(Some(0));
        }
        Ok(None)
    }

    /// `exec fd>&src` inside a redirected compound must resolve `src`
    /// against the ambient fd state the compound's own redirects created
    /// (GROUP_REDIRECT_INJECTED_MARK entries collect into `ambient`),
    /// without persisting those ambient writes. Follows alias chains and
    /// file targets; falls back to the persistent fd table when the source
    /// fd has no ambient entry (niubash#118).
    fn copy_exec_output_fd_resolving_ambient(
        &mut self,
        target_fd: u32,
        source_fd: u32,
        ambient: &std::collections::BTreeMap<u32, String>,
    ) {
        let mut seen = std::collections::BTreeSet::new();
        let mut current = source_fd;
        while let Some(target) = ambient.get(&current) {
            if !seen.insert(current) {
                break;
            }
            if is_closed_redirect_target(target) {
                let _ = self.close_persistent_fd(target_fd);
                self.shell_state
                    .env_vars
                    .insert(fd_closed_key(target_fd), "1".to_string());
                return;
            }
            if let Some((next_fd, _)) = redirect_target_fd_and_move(target) {
                current = next_fd;
                continue;
            }
            // dup semantics: point the fd at the same target without
            // re-opening/truncating — the compound's own open already
            // created and truncated the file (niubash#118: a fresh
            // create here erased earlier group output).
            if self.fd_table.dup_output(target_fd, current).is_err() {
                let path = shell_path_to_windows(target, &self.shell_state.env_vars);
                if let Ok(file) = FileFd::open_write(path, true, false) {
                    self.fd_table.open_output(
                        target_fd,
                        FdWriteEndpoint::File(file),
                        target_fd >= 10,
                    );
                    self.shell_state.env_vars.remove(&fd_closed_key(target_fd));
                    self.shell_state
                        .env_vars
                        .insert(fd_output_key(target_fd), target.clone());
                }
            }
            return;
        }
        self.copy_persistent_output_fd(target_fd, current);
    }

    /// Writes the `__RUBASH_FD_*` write-side ledger for `fd` from whatever
    /// write endpoint is installed (or clears it). Used after dup/open.
    pub(in crate::executor) fn record_output_fd_ledger(&mut self, target_fd: u32) {
        match self.fd_table.output_endpoint(target_fd) {
            Some(FdWriteEndpoint::Stdout) => {
                self.shell_state.env_vars.remove(&fd_closed_key(target_fd));
                self.shell_state
                    .env_vars
                    .insert(fd_output_key(target_fd), FD_STDOUT_TARGET.to_string());
                self.shell_state
                    .env_vars
                    .remove(&fd_output_process_substitution_key(target_fd));
            }
            Some(FdWriteEndpoint::Stderr) => {
                self.shell_state.env_vars.remove(&fd_closed_key(target_fd));
                self.shell_state
                    .env_vars
                    .insert(fd_output_key(target_fd), FD_STDERR_TARGET.to_string());
                self.shell_state
                    .env_vars
                    .remove(&fd_output_process_substitution_key(target_fd));
            }
            Some(FdWriteEndpoint::File(file_fd)) => {
                self.shell_state.env_vars.remove(&fd_closed_key(target_fd));
                self.shell_state.env_vars.insert(
                    fd_output_key(target_fd),
                    shell_display_path(&file_fd.path.to_string_lossy()),
                );
                self.shell_state
                    .env_vars
                    .remove(&fd_output_process_substitution_key(target_fd));
            }
            Some(FdWriteEndpoint::CoprocStdin { pid, .. }) => {
                self.shell_state.env_vars.remove(&fd_closed_key(target_fd));
                self.shell_state.env_vars.insert(
                    fd_output_key(target_fd),
                    format!("{FD_COPROC_STDIN_TARGET_PREFIX}{pid}"),
                );
                self.shell_state
                    .env_vars
                    .remove(&fd_output_process_substitution_key(target_fd));
            }
            Some(FdWriteEndpoint::ProcessSubstitution { path, command, .. }) => {
                self.shell_state.env_vars.remove(&fd_closed_key(target_fd));
                self.shell_state.env_vars.insert(
                    fd_output_key(target_fd),
                    shell_display_path(&path.to_string_lossy()),
                );
                self.shell_state
                    .env_vars
                    .insert(fd_output_process_substitution_key(target_fd), command);
            }
            Some(FdWriteEndpoint::FullDevice) => {
                // rubash#1898: the ledger records the device
                // spelling itself, so a respawned child re-derives
                // the class from the registry.
                self.shell_state.env_vars.remove(&fd_closed_key(target_fd));
                self.shell_state
                    .env_vars
                    .insert(fd_output_key(target_fd), "/dev/full".to_string());
                self.shell_state
                    .env_vars
                    .remove(&fd_output_process_substitution_key(target_fd));
            }
            Some(FdWriteEndpoint::ProcContentWrite) => {
                // rubash#2042: the ledger records a canonical 0644
                // spelling, so a respawned child re-derives the same
                // write class from the registry (the endpoint itself
                // carries no spelling — the class, not the pid, is
                // what travels; same device-spelling precedent as the
                // /dev/full arm above).
                self.shell_state.env_vars.remove(&fd_closed_key(target_fd));
                self.shell_state
                    .env_vars
                    .insert(fd_output_key(target_fd), "/proc/self/status".to_string());
                self.shell_state
                    .env_vars
                    .remove(&fd_output_process_substitution_key(target_fd));
            }
            Some(FdWriteEndpoint::PipeChannel(_)) => {
                // rubash#2385: a complementary channel end has no
                // respellable target — the in-memory queue cannot
                // travel into a respawned shell — so the ledger
                // clears, exactly the None arm's record; the fd's
                // spawn delivery (sink materialization) is the
                // boundary a child actually meets.
                self.shell_state.env_vars.remove(&fd_output_key(target_fd));
                self.shell_state
                    .env_vars
                    .remove(&fd_output_process_substitution_key(target_fd));
            }
            None => {
                self.shell_state.env_vars.remove(&fd_output_key(target_fd));
                self.shell_state
                    .env_vars
                    .remove(&fd_output_process_substitution_key(target_fd));
            }
        }
    }

    /// rubash#4024: whether an `FdWriteEndpoint::Stdout` marker bound
    /// at `source` resolves to the process stdout descriptor — the
    /// same answer write_fd_endpoint gives (shell_options.rs): a
    /// dup2-snapshot record of `None` froze the fd to the real stdout
    /// (rubash#368); an absent record is the live alias, which names
    /// the kernel descriptor only while no capture or pipeline stream
    /// holds it. When false the marker names a capture no descriptor
    /// dup can carry, and the exec walk's undo save keeps its
    /// symbolic form.
    fn stdout_marker_names_process(&self, source: u32) -> bool {
        if source == 1 && crate::executor::shell_options::active_capture_stream().is_some() {
            return false;
        }
        match self.fd_table.stdout_alias_generation.get(&source) {
            Some(record) => record.is_none(),
            None => {
                !crate::executor::shell_options::stdout_capture_active()
                    && self.stdout_capture.is_none()
            }
        }
    }

    fn copy_persistent_output_fd(&mut self, target_fd: u32, source_fd: u32) {
        // GNU dup2 semantics: `N>&M` copies the whole descriptor — a
        // read-only source (`exec 0>&3`) also installs the read side.
        if self.fd_table.is_open(source_fd) {
            let source_endpoint = self.fd_table.write_endpoint(source_fd);
            let target_endpoint = self.fd_table.write_endpoint(target_fd);
            if target_fd != source_fd
                && target_endpoint.as_ref().is_some_and(|endpoint| {
                    matches!(endpoint, FdWriteEndpoint::ProcessSubstitution { .. })
                })
                && target_endpoint != source_endpoint
            {
                let _ = self.close_persistent_output_fd(target_fd);
            }
            if self.fd_table.dup_output(target_fd, source_fd).is_ok() {
                self.record_output_fd_ledger(target_fd);
                self.record_input_fd_ledger(target_fd);
            } else {
                let _ = self.close_persistent_output_fd(target_fd);
                self.shell_state
                    .env_vars
                    .insert(fd_closed_key(target_fd), "1".to_string());
            }
            return;
        }
        if self
            .shell_state
            .env_vars
            .contains_key(&fd_closed_key(source_fd))
        {
            let _ = self.close_persistent_output_fd(target_fd);
            self.shell_state
                .env_vars
                .insert(fd_closed_key(target_fd), "1".to_string());
        } else if self.coproc_write_file(source_fd).is_some() {
            self.shell_state.env_vars.remove(&fd_closed_key(target_fd));
            self.shell_state.env_vars.insert(
                fd_output_key(target_fd),
                format!("{FD_COPROC_STDIN_TARGET_PREFIX}{source_fd}"),
            );
            self.shell_state
                .env_vars
                .remove(&fd_output_process_substitution_key(target_fd));
        } else if let Some(target) = self
            .shell_state
            .env_vars
            .get(&fd_output_key(source_fd))
            .cloned()
        {
            self.shell_state.env_vars.remove(&fd_closed_key(target_fd));
            self.shell_state
                .env_vars
                .insert(fd_output_key(target_fd), target);
            if let Some(source) = self
                .shell_state
                .env_vars
                .get(&fd_output_process_substitution_key(source_fd))
                .cloned()
            {
                self.shell_state
                    .env_vars
                    .insert(fd_output_process_substitution_key(target_fd), source);
            } else {
                self.shell_state
                    .env_vars
                    .remove(&fd_output_process_substitution_key(target_fd));
            }
        } else if let Some(target) = stdio_output_target(source_fd) {
            self.shell_state.env_vars.remove(&fd_closed_key(target_fd));
            self.shell_state
                .env_vars
                .insert(fd_output_key(target_fd), target.to_string());
            self.shell_state
                .env_vars
                .remove(&fd_output_process_substitution_key(target_fd));
        } else {
            let _ = self.close_persistent_output_fd(target_fd);
            self.shell_state.env_vars.remove(&fd_closed_key(target_fd));
        }
    }

    fn open_persistent_output_process_substitution(
        &mut self,
        fd: u32,
        target: &str,
    ) -> Result<bool, ExecuteError> {
        let Some(source) = target
            .strip_prefix(">(")
            .and_then(|target| target.strip_suffix(')'))
        else {
            return Ok(false);
        };

        let path = self.empty_process_substitution_temp()?;
        // rubash#1022: GNU subst.c:6362 forks the procsub at expansion, so
        // $! names it while the body runs. The persistent body only runs at
        // close; register the fork placeholder now (pending: no recorded
        // status yet) so `kill -0 $!`/`kill $!` reach the forked child in
        // the meantime. The status lands in completed_statuses when the fd
        // closes and the body runs (close_persistent_output_fd).
        // Rebinding an fd that still holds a process substitution closes
        // the old descriptor first in GNU (dup2 onto it): the old body
        // receives everything written so far. Run the deferred body via
        // the regular close instead of abandoning it (rubash#1336:
        // `exec > >(tee a); echo 1; exec > >(tee b)` lost "1" entirely).
        self.flush_persistent_output_process_substitution(fd)?;
        let previous =
            self.fd_table
                .entries
                .get(&fd)
                .and_then(|entry| match entry.write.as_ref() {
                    Some(FdWriteEndpoint::ProcessSubstitution { procsub_pid, .. }) => *procsub_pid,
                    _ => None,
                });
        if let Some(previous) = previous {
            // Defensive (unreachable after the flush above): reap an
            // orphaned placeholder so a rebinding loop cannot accumulate
            // one zombie per iteration.
            self.reap_procsub_placeholder(previous, true);
        }
        #[cfg(unix)]
        let procsub_pid = match Self::fork_procsub_placeholder(0) {
            Some(pid) => {
                self.shell_state.job_table.procsub_placeholders.insert(pid);
                self.shell_state.last_background_pid = Some(pid);
                // rubash#2560: most recent procsub child (GNU
                // last_procsub_child), placeholder form.
                self.shell_state.last_procsub_pid = Some(pid);
                Some(pid)
            }
            None => None,
        };
        #[cfg(not(unix))]
        let procsub_pid = None;
        self.fd_table.open_output(
            fd,
            FdWriteEndpoint::ProcessSubstitution {
                path: path.clone(),
                command: source.to_string(),
                procsub_pid,
            },
            fd >= 10,
        );
        self.shell_state.env_vars.remove(&fd_closed_key(fd));
        self.shell_state
            .env_vars
            .insert(fd_output_key(fd), path.to_string_lossy().into_owned());
        self.shell_state
            .env_vars
            .insert(fd_output_process_substitution_key(fd), source.to_string());
        Ok(true)
    }

    /// Run the deferred body of a persistent output process substitution
    /// bound to `fd`, if any (no-op for every other endpoint). GNU binds
    /// `>(...)` to a real pipe (subst.c process_substitute): rebinding or
    /// closing the descriptor delivers EOF and the substitution reader
    /// consumes everything written so far. rubash's deferred model buffers
    /// the bytes in a carrier file and runs the body at close
    /// (close_persistent_output_fd), so every persistent overwrite of the
    /// descriptor must close it first — the sites that silently overwrote
    /// the endpoint dropped the body and all buffered output (rubash#1336:
    /// `exec > >(tee log)` followed by any later rebind or by shell exit
    /// lost the whole stream).
    pub(in crate::executor) fn flush_persistent_output_process_substitution(
        &mut self,
        fd: u32,
    ) -> Result<(), ExecuteError> {
        let is_procsub = self.fd_table.entries.get(&fd).is_some_and(|entry| {
            !entry.closed
                && matches!(
                    entry.write.as_ref(),
                    Some(FdWriteEndpoint::ProcessSubstitution { .. })
                )
        });
        if is_procsub {
            self.close_persistent_output_fd(fd)?;
        }
        Ok(())
    }

    /// Shell-exit sweep (script_driver::finish_shell, after the EXIT trap):
    /// close every still-open persistent output process substitution so
    /// its deferred body runs with the accumulated input. GNU's exit path
    /// closes the shell's descriptors; each substitution reader sees EOF
    /// and finishes (subst.c process_substitute pipe semantics). Without
    /// the sweep, `exec > >(tee log)` at the top of a script — the standard
    /// logging idiom — silently discarded the entire stream when the
    /// script simply ran off its end (rubash#1336).
    ///
    /// rubash#4296: this sweep runs on the exiting thread, so its
    /// final closes must not run the bodies themselves — a body
    /// that blocks (or never ends) would freeze the exit with no
    /// bound (the niubash#1129 freeze). Final closes therefore use
    /// the detached delivery (close_persistent_output_fd_at_exit);
    /// mid-session closes keep the synchronous delivery.
    pub fn close_all_persistent_output_process_substitutions(&mut self) {
        let mut fds: Vec<u32> = self
            .fd_table
            .entries
            .iter()
            .filter(|(_, entry)| {
                !entry.closed
                    && matches!(
                        entry.write.as_ref(),
                        Some(FdWriteEndpoint::ProcessSubstitution { .. })
                    )
            })
            .map(|(fd, _)| *fd)
            .collect();
        // Descending: within one substitution's dup group the final
        // close must be the lowest fd, so that when fds 1/2 belong to
        // the group the deferred body is delivered from a close of
        // that very fd — synchronously its stdio-marker fixup gives
        // the body its stdout/stderr back (rubash#1336); detached
        // (rubash#4296) the child inherits the real stdio instead.
        fds.sort_unstable_by(|a, b| b.cmp(a));
        for fd in fds {
            let _ = self.close_persistent_output_fd_at_exit(fd);
        }
    }

    /// Fork-boundary sweep (called from restore_flat_subshell): close the
    /// persistent output process substitutions the closing region OPENED
    /// (or rebound) before the parent's state is restored. GNU's forked
    /// child owns copies of the parent's descriptors
    /// (execute_cmd.c:1576 execute_in_subshell; subst.c:7143
    /// command_substitute); at child exit the copies close, so a
    /// substitution created inside sees EOF and finishes, while an
    /// inherited one keeps streaming for the parent. Identity is the
    /// registration the open left in the env (carrier path + body source):
    /// an fd whose parent-env registration matches the live endpoint is
    /// inherited and left alone; anything else is region-owned
    /// (rubash#1336).
    pub(in crate::executor) fn flush_region_owned_output_process_substitutions(
        &mut self,
        parent_env: &crate::shell::var_table::VarTable,
    ) {
        let mut owned: Vec<u32> = self
            .fd_table
            .entries
            .iter()
            .filter(|(fd, entry)| {
                if entry.closed {
                    return false;
                }
                let Some(FdWriteEndpoint::ProcessSubstitution { path, command, .. }) =
                    entry.write.as_ref()
                else {
                    return false;
                };
                let path_text = path.to_string_lossy();
                parent_env
                    .get(&super::command_text::fd_output_process_substitution_key(
                        **fd,
                    ))
                    .map(String::as_str)
                    != Some(command.as_str())
                    || parent_env
                        .get(&super::command_text::fd_output_key(**fd))
                        .map(String::as_str)
                        != Some(path_text.as_ref())
            })
            .map(|(fd, _)| *fd)
            .collect();
        // Descending, same dup-group ordering as the exit sweep.
        owned.sort_unstable_by(|a, b| b.cmp(a));
        for fd in owned {
            let _ = self.close_persistent_output_fd(fd);
        }
    }

    pub(in crate::executor) fn close_persistent_output_fd(
        &mut self,
        fd: u32,
    ) -> Result<(), ExecuteError> {
        self.close_persistent_output_fd_delivering(fd, false)
    }

    /// rubash#4296: the shell-exit sweep's form of
    /// close_persistent_output_fd — identical close, ledger, and
    /// teardown, but at the final close the deferred body is handed
    /// to a detached child process instead of running on this
    /// thread, so the exit never waits for it (see
    /// spawn_detached_procsub_body).
    fn close_persistent_output_fd_at_exit(&mut self, fd: u32) -> Result<(), ExecuteError> {
        self.close_persistent_output_fd_delivering(fd, true)
    }

    fn close_persistent_output_fd_delivering(
        &mut self,
        fd: u32,
        detach_body: bool,
    ) -> Result<(), ExecuteError> {
        let coproc_pid = self
            .fd_table
            .entries
            .get(&fd)
            .filter(|entry| !entry.closed)
            .and_then(|entry| match entry.write.as_ref() {
                Some(FdWriteEndpoint::CoprocStdin { pid, .. }) => Some(*pid),
                _ => None,
            });
        // rubash#1022: complete the placeholder registered at open with the
        // body's status (close runs the deferred body); $! itself is left
        // alone — it has named this pid since the open.
        let pending_pid =
            self.fd_table
                .entries
                .get(&fd)
                .and_then(|entry| match entry.write.as_ref() {
                    Some(FdWriteEndpoint::ProcessSubstitution { procsub_pid, .. }) => *procsub_pid,
                    _ => None,
                });
        self.fd_table.close_output(fd);
        if let Some(pid) = coproc_pid {
            self.mark_coproc_array_endpoint_closed(pid, fd);
        }
        let target = self.shell_state.env_vars.remove(&fd_output_key(fd));
        let source = self
            .shell_state
            .env_vars
            .remove(&fd_output_process_substitution_key(fd));
        // GNU delivers EOF to the substitution reader only when the LAST
        // descriptor referring to the pipe closes: a dup'd copy (`N>&M`,
        // `exec >&$fd`) keeps the stream alive across an intermediate
        // close. While another open entry still references this
        // substitution (same carrier path + body source), this close
        // drops only this descriptor's registration — the deferred body
        // and the carrier teardown wait for the final close
        // (rubash#1336).
        if let (Some(target_text), Some(source_text)) = (&target, &source) {
            let carrier = shell_path_to_windows(target_text, &self.shell_state.env_vars);
            // rubash#3991: a walk-materialized undo save clones this
            // endpoint into the table at the save slot, but the save
            // is walk-local currency — the open/dup arms never wrote
            // a ledger registration for the save slot, and the walk
            // disposes / restores the slot silently when the list
            // stands, so counting it would defer this close forever
            // (the deferred body never runs). GNU's save descriptor
            // does hold the pipe, but GNU disposes it inside the
            // same do_redirections, before any subsequent close is
            // decided; this flush IS the close decision, so only
            // registered holders defer it — the same registration
            // identity the fork-boundary sweep consults (see
            // flush_region_owned_output_process_substitutions).
            let mut still_referenced = false;
            for (holder_fd, entry) in &self.fd_table.entries {
                if entry.closed {
                    continue;
                }
                let references = matches!(
                    entry.write.as_ref(),
                    Some(FdWriteEndpoint::ProcessSubstitution { path, command, .. })
                        if *path == carrier && command == source_text
                );
                if references
                    && self
                        .shell_state
                        .env_vars
                        .get(&fd_output_process_substitution_key(*holder_fd))
                        .map(String::as_str)
                        == Some(source_text.as_str())
                {
                    still_referenced = true;
                    break;
                }
            }
            if still_referenced {
                return Ok(());
            }
        }
        if let (Some(target), Some(source)) = (target, source) {
            let path = shell_path_to_windows(&target, &self.shell_state.env_vars);
            // rubash#4296: the exit sweep's final close hands the
            // deferred body to a detached child and returns at once —
            // the exiting thread never waits for arbitrary user code.
            // The placeholder reap stays here: it is bounded (the
            // placeholder exited at open), and the body's own status
            // is unobservable once detached, so no completed status
            // is recorded for it. A failed hand-off falls through to
            // the synchronous delivery below: losing the stream
            // (#1336) is worse than a slow exit, and a spawn that
            // cannot start is not a body that hangs.
            if detach_body && self.spawn_detached_procsub_body(&path, &source) {
                if let Some(pid) = pending_pid {
                    self.reap_procsub_placeholder(pid, true);
                }
                return Ok(());
            }
            let input = fs::read_to_string(&path).unwrap_or_default();
            // The deferred body runs as the substitution child GNU forked
            // at open time: its stdio is the shell's as of the fork. For
            // fds 1/2 that is the process stdout/stderr the binding
            // covered — but close_output just cleared the slot, so a body
            // writing to the same descriptor (tee's stdout copy on fd 1)
            // would be silently discarded. Reinstate the stdio marker
            // for the body's duration, then put the closed slot back
            // exactly as close_output left it (rubash#1336).
            // rubash#3729: snapshot via a kernel duplicate
            // (FdTable::saved_entry) -- a plain clone shares the
            // descriptor the stdio-marker bind's open_output retires
            // (retire_read_arm, rubash#3213), so the restore would
            // replay a dead entry; the duplicate keeps the saved
            // descriptor alive until the restore replays it, exactly
            // like GNU's `fcntl (fd, F_DUPFD, SHELL_FD_BASE)` save
            // (redir.c:965/1082/1144). A dup failure propagates
            // (GNU fails the redirect the same way, redir.c
            // REDIRECTION_ERROR on a failed F_DUPFD save).
            let saved_entry = self.fd_table.saved_entry(fd)?;
            if fd == 1 || fd == 2 {
                let marker = if fd == 1 {
                    FdWriteEndpoint::Stdout
                } else {
                    FdWriteEndpoint::Stderr
                };
                self.fd_table.open_output(fd, marker, false);
            }
            let result =
                self.execute_persistent_output_process_substitution(&source, input, pending_pid);
            match saved_entry {
                Some(entry) => {
                    self.fd_table.entries.insert(fd, entry);
                }
                None => {
                    self.fd_table.entries.remove(&fd);
                }
            }
            result?;
            let _ = fs::remove_file(path);
        }
        Ok(())
    }

    /// rubash#4296: hand one deferred procsub body to a detached
    /// re-exec of this binary (`--internal-procsub-body <carrier>
    /// <body-file>`), returning whether the hand-off happened. The
    /// child is wired with the carrier file as its stdin and the
    /// inherited (real) stdout/stderr, runs the body as its one
    /// command string, and removes the carrier and the body file
    /// when done; this process drops the child handle without
    /// waiting, so the body's lifetime is its own — GNU's reader
    /// child is likewise independent of the shell's exit (subst.c
    /// process_substitute). The body source travels in a sibling
    /// scratch file rather than argv: command lines have tight
    /// length limits (32K chars on Windows) and the source is
    /// arbitrary user text. Only a hosting binary that opted in
    /// (builtins::exec::enable_detached_procsub_finish — this
    /// process IS the shell) may detach: a library host's re-exec
    /// would land in the host application, not in an engine that
    /// speaks the internal flag, so its sweep keeps the synchronous
    /// delivery.
    fn spawn_detached_procsub_body(&self, carrier: &std::path::Path, source: &str) -> bool {
        if !crate::builtins::exec::detached_procsub_finish_enabled() {
            return false;
        }
        let body_path = {
            let mut text = carrier.as_os_str().to_os_string();
            text.push(".finish-body");
            std::path::PathBuf::from(text)
        };
        if fs::write(&body_path, source).is_err() {
            return false;
        }
        let spawned = (|| -> Option<std::process::Child> {
            let exe = std::env::current_exe().ok()?;
            let carrier_file = fs::File::open(carrier).ok()?;
            let mut command = std::process::Command::new(exe);
            // rubash#4205: the body runs in the block this session's
            // children inherit — its environment view (see
            // apply_session_env_base), which the process block used to
            // mirror.
            self.apply_session_env_base(&mut command);
            command
                .arg("--internal-procsub-body")
                .arg(carrier)
                .arg(&body_path)
                .stdin(std::process::Stdio::from(carrier_file))
                .stdout(std::process::Stdio::inherit())
                .stderr(std::process::Stdio::inherit())
                .spawn()
                .ok()
        })();
        match spawned {
            Some(child) => {
                drop(child);
                true
            }
            None => {
                let _ = fs::remove_file(&body_path);
                false
            }
        }
    }

    fn close_persistent_input_fd(&mut self, fd: u32) {
        let coproc_pid = self
            .fd_table
            .read_endpoint(fd)
            .and_then(|endpoint| match endpoint {
                FdReadEndpoint::CoprocStdout { pid, .. } => Some(pid),
                _ => None,
            });
        self.fd_table.close_input(fd);
        if let Some(pid) = coproc_pid {
            self.mark_coproc_array_endpoint_closed(pid, fd);
        }
        self.shell_state.env_vars.remove(&fd_stdin_key(fd));
        self.shell_state.env_vars.remove(&fd_stdin_offset_key(fd));
        self.shell_state.env_vars.remove(&fd_dynamic_input_key(fd));
    }

    fn mark_coproc_array_endpoint_closed(&mut self, pid: u32, fd: u32) {
        let names: Vec<String> = self
            .shell_state
            .env_vars
            .iter()
            .filter_map(|(name, value)| {
                (name.ends_with("_PID") && value.parse::<u32>().ok() == Some(pid))
                    .then(|| name.trim_end_matches("_PID").to_string())
            })
            .collect();
        for name in names {
            let Some(storage) = self.shell_state.env_vars.get(&name).cloned() else {
                continue;
            };
            let mut entries = indexed_array_entries(&storage);
            let mut changed = false;
            for value in entries.values_mut() {
                if value == &fd.to_string() {
                    *value = "-1".to_string();
                    changed = true;
                }
            }
            if changed {
                crate::executor::arrays::sync_typed_indexed_array(
                    &mut self.shell_state.variables,
                    name.as_str(),
                    &entries,
                );
                self.shell_state
                    .env_vars
                    .insert(name, format_indexed_array_storage(entries));
                self.shell_state.env_vars.clear_array_cells_dirty();
            }
        }
    }

    /// rubash#1646: close the descriptors recorded for `varredir_close`
    /// by the command that just completed, newest first (GNU closes a
    /// command's redirections in undo order). Watermark discipline: only
    /// records at or above `watermark` belong to the finishing command —
    /// records an enclosing command left pending stay for its own end.
    /// An entry an external command's undo already closed during
    /// dispatch is skipped, so a recycled descriptor number is never
    /// closed by mistake. Errors are swallowed like the shell-exit sweep
    /// (close_all_persistent_output_process_substitutions): a `>(...)`
    /// body's own status never fails the owning command.
    pub(in crate::executor) fn drain_deferred_varredir_closes(&mut self, watermark: usize) {
        while self.deferred_varredir_closes.len() > watermark {
            let Some(fd) = self.deferred_varredir_closes.pop() else {
                break;
            };
            let still_open = self
                .fd_table
                .entries
                .get(&fd)
                .is_some_and(|entry| !entry.closed);
            if still_open {
                let _ = self.close_persistent_fd(fd);
            }
        }
    }

    fn close_persistent_fd(&mut self, fd: u32) -> Result<(), ExecuteError> {
        // rubash#3930 (round 5): capture the adopted copy's fstat
        // identity BEFORE the entry is removed — the entry holds
        // the Rc, so the copy's handle is live here. Only when the
        // persistent-close flag is armed (the exec walk); otherwise
        // no fstat is spent and the identity stays None.
        let adopted_identity = if self.fd_table.kernel_close_persistent {
            self.adopted_close_identity(fd)
        } else {
            None
        };
        self.close_persistent_output_fd(fd)?;
        self.close_persistent_input_fd(fd);
        self.fd_table.close(fd);
        // GNU redir.c r_close_this: close(redirector) drops THE
        // descriptor at the redirector's number. A respawned child can
        // carry the table endpoint on a transport handle at a different
        // OS slot (the __RUBASH_FD_{,W}HANDLE dup restored at init), so
        // dropping the endpoint frees the dup while the process's real
        // descriptor `fd` stays open — an orphaned descriptor GNU's
        // close(fd) removes (a coproc child's `exec >&-` leaving the
        // c2p write end open, so the parent's `read` never sees EOF).
        // Close it only when it is genuinely orphaned: still open and
        // not the backing of another live table entry.
        self.close_orphaned_process_fd(fd);
        // rubash#3930 (round 5): land the persistent close on the
        // kernel for an adopted entry (see close_adopted_process_fd).
        self.close_adopted_process_fd(fd, adopted_identity);
        self.shell_state
            .env_vars
            .insert(fd_closed_key(fd), "1".to_string());
        Ok(())
    }

    #[cfg(unix)]
    fn close_orphaned_process_fd(&self, fd: u32) {
        // Only the stdio slots carry an identity between the table fd
        // and the process descriptor: spawn wires the child's real
        // fd 0/1/2 to the streams the endpoints describe, so a slot
        // close below 3 that left its OS twin behind is a leaked
        // descriptor. Slots ≥3 are virtual numbers — an open OS fd at
        // that number belongs to the runtime (self-pipes, inherited
        // handles), never to this table entry.
        if fd >= 3 {
            return;
        }
        // rubash#4044: the kernel descriptor belongs to this executor's
        // OWN process scope only. Inside a region whose boundary
        // restores the fd TABLE only — a flat `( )` layer above the
        // level this process realized (subshell_depth >
        // bashpid_origin_depth; execute_cmd.c:1576 execute_in_subshell
        // runs the body in a real fork), a fork-copy executor
        // (command_substitution_executor clones, !owns_process_image —
        // subst.c:7143 command_substitute forks too), an emulated child
        // region (in-process pipeline elements / ${THIS_SH} children,
        // emulated_child_depth), or a scoped exec walk
        // (exec_scoped_redirect_walk_depth — `builtin exec`, whose
        // redirects GNU undoes after the command) — a close(2) of the
        // shared number kills a descriptor the outer scope cannot
        // bring back: `( exec >&- )` left the parent's fd 1 dead and
        // `x=$(exec >&-; ...)` lost every later write, where GNU's
        // r_close_this (redir.c:1239/1267 close_buffered_fd) drops the
        // descriptor in the child's own space and dies with it. A
        // respawned process passes: its subshell_depth IS
        // bashpid_origin_depth, the level the spawn realized (a coproc
        // body's `exec >&-` must still close the real c2p writer,
        // rubash#3633).
        if !crate::builtins::exec::process_replacement_enabled()
            || !self.owns_process_image
            || self.emulated_child_depth.get() > 0
            || self.exec_scoped_redirect_walk_depth > 0
            || self.shell_state.subshell_depth.get() > self.bashpid_origin_depth
        {
            return;
        }
        let target = fd as crate::fd::HANDLE;
        // rubash#3998 (rework): an entry the current exec walk
        // materialized as an undo save is not a holder of the
        // descriptor it aliases — the wrapper disposes it when
        // the list stands (see execute_stdio_only_exec_redirect),
        // so the close is judged against the standing table, the
        // same registration-as-identity rule
        // close_persistent_output_fd applies to procsub carriers.
        // A save of fd 1 clones the symbolic Stdout endpoint,
        // whose OS identity is process descriptor 1 itself;
        // counting it would strand the real descriptor open for
        // the process's whole life (a coproc child's `exec >&-`
        // never delivering EOF).
        let referenced = self.fd_table.entries.iter().any(|(slot, entry)| {
            !self.exec_walk_save_slots.contains(slot)
                && !entry.closed
                && (entry
                    .read
                    .as_ref()
                    .and_then(read_endpoint_os_handle)
                    .is_some_and(|handle| handle == target)
                    || entry
                        .write
                        .as_ref()
                        .and_then(write_endpoint_os_handle)
                        .is_some_and(|handle| handle == target))
        });
        if referenced {
            return;
        }
        unsafe {
            if libc::fcntl(target, libc::F_GETFD) != -1 {
                libc::close(target);
            }
        }
    }

    #[cfg(not(unix))]
    fn close_orphaned_process_fd(&self, fd: u32) {
        let _ = fd;
    }

    /// rubash#3930 (round 5): the fstat identity of the adopted copy
    /// backing logical fd `fd` — (dev, ino, mtime, mtime_nsec) of
    /// the copy's handle, for close_adopted_process_fd to compare
    /// against kernel fd `fd`. None when the entry is not adopted,
    /// the copy is retired (its handle is dead — fstat would be
    /// untrustworthy, so the close is skipped rather than risked),
    /// or fstat fails. Computed BEFORE fd_table.close(fd) removes
    /// the entry; the entry holds the Rc, so the handle is live here.
    #[cfg(unix)]
    fn adopted_close_identity(&self, fd: u32) -> Option<(u64, u64, i64, i64)> {
        let file = self.fd_table.adopted_file(fd)?;
        if file.is_retired() {
            return None;
        }
        crate::fd::fd_stat_parts(file.handle)
    }

    #[cfg(not(unix))]
    fn adopted_close_identity(&self, _fd: u32) -> Option<(u64, u64, i64, i64)> {
        None
    }

    /// rubash#3930 (round 5): land a persistent `exec N<&-` /
    /// `N>&-` (or move-source) close on the kernel descriptor when
    /// the removed entry was an adopted copy of an inherited
    /// descriptor AND kernel fd N is that same description (fstat
    /// identity match — see adopted_close_identity). GNU
    /// redir.c:1239 case r_close_this, redir.c:1267
    /// close_buffered_fd (redirector): the close drops the
    /// descriptor at the redirector's number, not just the table
    /// entry. Without this the inherited descriptor survives the
    /// close, a respawned child re-adopts it, and the body's `>&N`
    /// succeeds after the parent's own `>&N` already failed.
    ///
    /// The gate is threefold, and each arm excludes a real
    /// mis-close: (1) fd >= 3 — the stdio slots are owned by
    /// close_orphaned_process_fd above, so the two kernel-close
    /// sites can never double-close the same number (a second
    /// close after the number was recycled would kill an
    /// unrelated file); (2) the persistent-close flag is armed —
    /// only the exec walk at true persistent scope (never the
    /// scoped walk, a subshell, or a compound bracket, where the
    /// scope restore replays only the table); (3) the fstat
    /// identity matches — a dup-shared adopted Rc names another
    /// fd's description, and a runtime pipe may sit on the number
    /// (both stay with #3938's dup-placement face). A defensive
    /// "no live entry still names kernel fd N" scan mirrors the
    /// orphan guard; adopted copies are named by their own
    /// handles, so it should never fire.
    #[cfg(unix)]
    fn close_adopted_process_fd(&self, fd: u32, adopted_identity: Option<(u64, u64, i64, i64)>) {
        if fd < 3 || !self.fd_table.kernel_close_persistent {
            return;
        }
        let Some((dev, ino, _, _)) = adopted_identity else {
            return;
        };
        let Some((kdev, kino, _, _)) = crate::fd::fd_stat_parts(fd as crate::fd::HANDLE) else {
            return;
        };
        if (kdev, kino) != (dev, ino) {
            return;
        }
        let target = fd as crate::fd::HANDLE;
        let referenced = self.fd_table.entries.values().any(|entry| {
            !entry.closed
                && (entry
                    .read
                    .as_ref()
                    .and_then(read_endpoint_os_handle)
                    .is_some_and(|handle| handle == target)
                    || entry
                        .write
                        .as_ref()
                        .and_then(write_endpoint_os_handle)
                        .is_some_and(|handle| handle == target))
        });
        if referenced {
            return;
        }
        unsafe {
            libc::close(target);
        }
    }

    #[cfg(not(unix))]
    fn close_adopted_process_fd(&self, fd: u32, _adopted_identity: Option<(u64, u64, i64, i64)>) {
        let _ = fd;
    }

    pub(in crate::executor) fn execute_persistent_output_process_substitution(
        &mut self,
        source: &str,
        input: String,
        pending_pid: Option<u32>,
    ) -> Result<(), ExecuteError> {
        // rubash#1024: bracket the inline body run with the enclosing
        // command's lines (same discipline as the non-persistent output
        // form in external_setup.rs) so body diagnostics report the
        // script line, not the body-local line 1.
        let old_current_line = self
            .shell_state
            .env_vars
            .get("__RUBASH_CURRENT_LINE")
            .cloned();
        let old_cmd_start_line = self
            .shell_state
            .env_vars
            .get("__RUBASH_CMD_START_LINE")
            .cloned();
        let ast = super::command_substitution::parse_procsub_body(self, source);
        let old_stdin = self.shell_state.env_vars.get(FUNCTION_STDIN).cloned();
        let old_offset = self
            .shell_state
            .env_vars
            .get(FUNCTION_STDIN_OFFSET)
            .cloned();
        // rubash#3731: snapshot fd 0 with a kernel dup (FdTable::saved_entry),
        // like #3723 — a bare Rc clone shares the descriptor the bind-time
        // retire closes, so the restore would re-insert a retired entry.
        let old_fd0 = self.fd_table.saved_entry(0)?;
        let fd0_key = fd_stdin_key(0);
        let fd0_offset_key = fd_stdin_offset_key(0);
        let fd0_dynamic_key = fd_dynamic_input_key(0);
        let fd0_closed_key = fd_closed_key(0);
        let old_fd0_stdin = self.shell_state.env_vars.get(&fd0_key).cloned();
        let old_fd0_offset = self.shell_state.env_vars.get(&fd0_offset_key).cloned();
        let old_fd0_dynamic = self.shell_state.env_vars.get(&fd0_dynamic_key).cloned();
        let old_fd0_closed = self.shell_state.env_vars.get(&fd0_closed_key).cloned();
        self.set_fd_input_text(0, input.clone(), false);
        self.shell_state
            .env_vars
            .insert(FUNCTION_STDIN.to_string(), input);
        self.shell_state
            .env_vars
            .insert(FUNCTION_STDIN_OFFSET.to_string(), "0".to_string());
        // rubash#3932: the input process-substitution body runs
        // parse_and_execute in GNU's forked child
        // (subst.c:6362 process_substitute), whose single plain command
        // takes the fork-suppression mark (evalstring.c:532
        // should_suppress_fork, with the PROCSUB bit relaxing the
        // redirect arm) and exports live-1 (execute_cmd.c:5816-5817).
        // This port runs the body in place on this executor, so the
        // seam's trap gate evaluates against the reset-child shape the
        // fork would see (nofork_spawn_face_child_trap_reset).
        self.nofork_spawn_face_allows_redirects.set(true);
        self.nofork_spawn_face_child_trap_reset.set(true);
        self.nofork_spawn_body_candidate_pending.set(
            crate::executor::Executor::nofork_spawn_body_tail_ok(&ast.commands, true),
        );
        let result = self.execute_ast(&ast);
        self.nofork_spawn_face_child_trap_reset.set(false);
        match old_fd0 {
            Some(entry) => {
                self.fd_table.entries.insert(0, entry);
            }
            None => {
                self.fd_table.entries.remove(&0);
            }
        }
        restore_optional_env_var(&mut self.shell_state.env_vars, &fd0_key, old_fd0_stdin);
        restore_optional_env_var(
            &mut self.shell_state.env_vars,
            &fd0_offset_key,
            old_fd0_offset,
        );
        restore_optional_env_var(
            &mut self.shell_state.env_vars,
            &fd0_dynamic_key,
            old_fd0_dynamic,
        );
        restore_optional_env_var(
            &mut self.shell_state.env_vars,
            &fd0_closed_key,
            old_fd0_closed,
        );
        restore_optional_env_var(&mut self.shell_state.env_vars, FUNCTION_STDIN, old_stdin);
        restore_optional_env_var(
            &mut self.shell_state.env_vars,
            FUNCTION_STDIN_OFFSET,
            old_offset,
        );
        restore_optional_env_var(
            &mut self.shell_state.env_vars,
            "__RUBASH_CURRENT_LINE",
            old_current_line,
        );
        restore_optional_env_var(
            &mut self.shell_state.env_vars,
            "__RUBASH_CMD_START_LINE",
            old_cmd_start_line,
        );
        // rubash#1022: record the deferred body's status the way the inline
        // forms do. A pending pid (registered at open) is only completed —
        // $! has named it since the open and stays put. Without one (a
        // same-command body: compound or assignment form) register fresh so
        // $! names the substitution and `wait $!` reports this status.
        let status = match &result {
            Ok(()) => self.exit_code,
            Err(ExecuteError::ExitCode(code))
            | Err(ExecuteError::ExpansionFailure(code))
            | Err(ExecuteError::Return(code)) => *code,
            _ => 1,
        };
        match pending_pid {
            Some(pid) => {
                self.shell_state
                    .job_table
                    .completed_statuses
                    .insert(pid, status);
                self.reap_procsub_placeholder(pid, true);
            }
            None => {
                self.register_process_substitution_status(status);
            }
        }
        result
    }

    /// rubash#2612: what a `{var}` dup entry's source resolves to
    /// against the walk space at the entry's position (see
    /// FdWalkBinding): copy from this table slot, replay this stored
    /// entry as a `{var}` entry to materialize the copy, or fail the
    /// copy the way a closed source fails it.
    pub(in crate::executor) fn fd_walk_dup_action(
        &self,
        walk: &FdWalkSpace,
        source_fd: u32,
    ) -> FdWalkDupAction {
        match walk.get(&source_fd) {
            Some(FdWalkBinding::Closed) | Some(FdWalkBinding::Unmodelled) => {
                FdWalkDupAction::FailClosed
            }
            Some(FdWalkBinding::File(replay)) => FdWalkDupAction::Replay((**replay).clone()),
            Some(FdWalkBinding::TableSlot(slot)) => FdWalkDupAction::CopyFrom(*slot),
            None => FdWalkDupAction::CopyFrom(source_fd),
        }
    }

    /// rubash#2612: the binding a descriptor holds at the current
    /// walk position when an entry copies it: the walk's own record
    /// if the list has touched the descriptor, the ambient table's
    /// binding (as a TableSlot) if it has not, and Unmodelled when
    /// the descriptor is open in neither space (a dup of it fails
    /// in GNU's walk too, redir.c do_redirection_internal's dup arm
    /// on a closed redir_fd).
    pub(in crate::executor) fn fd_walk_resolve(
        &self,
        walk: &FdWalkSpace,
        fd: u32,
    ) -> FdWalkBinding {
        if let Some(binding) = walk.get(&fd) {
            return binding.clone();
        }
        if self.fd_table.is_open(fd) {
            FdWalkBinding::TableSlot(fd)
        } else {
            FdWalkBinding::Unmodelled
        }
    }

    /// rubash#2612: record one FIXED (non-`{var}`) entry's effect on
    /// the walk space as the ordered walk passes it — the recording
    /// half of do_redirections' single pass (redir.c:237), shared
    /// by every applier loop so the loops cannot drift. The entry
    /// itself is NOT applied here: its owners (routing layers,
    /// compound binders, delivery) apply it as before. What is
    /// recorded is exactly the binding a `{var}` entry of the same
    /// kind and target would have produced at this position.
    pub(in crate::executor) fn fd_walk_record_fixed_entry(
        &self,
        walk: &mut FdWalkSpace,
        redirect: &Redirect,
    ) {
        let effective_fd = redirect
            .fd
            .unwrap_or(if redirect.is_input_side() { 0 } else { 1 });
        // Injected group redirects are the enclosing compound's
        // bindings, already materialized in the persistent table by
        // the compound's scoped bind before any body command runs:
        // they resolve through the table, never through a replay
        // (a replay would open the compound's file a second time).
        if crate::executor::support_names::is_injected_group_redirect(redirect) {
            walk.insert(effective_fd, FdWalkBinding::TableSlot(effective_fd));
            return;
        }
        match redirect.kind {
            crate::parser::RedirectKind::CloseInput | crate::parser::RedirectKind::CloseOutput => {
                walk.insert(effective_fd, FdWalkBinding::Closed);
            }
            crate::parser::RedirectKind::DuplicateInput
            | crate::parser::RedirectKind::DuplicateOutput => {
                let target = self.expand_redirect_target(redirect);
                match redirect_target_fd_and_move(&target) {
                    Some((source_fd, move_source)) => {
                        let binding = self.fd_walk_resolve(walk, source_fd);
                        walk.insert(effective_fd, binding);
                        if move_source {
                            walk.insert(source_fd, FdWalkBinding::Closed);
                        }
                    }
                    // A dup kind whose target is not a dup spelling
                    // binds nothing a `{var}` entry could copy (the
                    // `{var}` dup arm itself declines it identically).
                    None => {
                        walk.insert(effective_fd, FdWalkBinding::Unmodelled);
                    }
                }
            }
            crate::parser::RedirectKind::Input => {
                // An fd-alias target (/dev/fd/N and kin) is serviced
                // by an open over the alias layer, which hands back
                // the aliased descriptor's own binding (the `{var}`
                // Input arm's established treatment) — so the walk
                // records the aliased slot's at-position binding,
                // not a file replay.
                let target = self.expand_redirect_target(redirect);
                if let Some(alias_fd) = crate::special_paths::fd_alias_target(&target) {
                    let binding = self.fd_walk_resolve(walk, alias_fd);
                    walk.insert(effective_fd, binding);
                } else {
                    walk.insert(
                        effective_fd,
                        FdWalkBinding::File(Box::new(redirect.clone())),
                    );
                }
            }
            crate::parser::RedirectKind::Output
            | crate::parser::RedirectKind::Append
            | crate::parser::RedirectKind::ClobberOutput
            | crate::parser::RedirectKind::ReadWrite => {
                walk.insert(
                    effective_fd,
                    FdWalkBinding::File(Box::new(redirect.clone())),
                );
            }
            crate::parser::RedirectKind::CombinedOutput
            | crate::parser::RedirectKind::CombinedAppend => {
                // `>&word` / `&>word`: with a dup-spelling word the
                // redirector dups the source (r_err_and_out's numeric
                // form); with a file word it opens the file on the
                // redirector — recorded as the plain open replay for
                // the redirector's slot (the paired std slot the C
                // code also binds is not modelled; see the W20
                // report).
                let target = self.expand_redirect_target(redirect);
                if super::execution_misc::redirect_target_is_dup_spelling(&target) {
                    if let Some((source_fd, move_source)) = redirect_target_fd_and_move(&target) {
                        let binding = self.fd_walk_resolve(walk, source_fd);
                        walk.insert(effective_fd, binding);
                        if move_source {
                            walk.insert(source_fd, FdWalkBinding::Closed);
                        }
                        return;
                    }
                }
                let mut replay = redirect.clone();
                replay.kind = if redirect.kind == crate::parser::RedirectKind::CombinedOutput {
                    crate::parser::RedirectKind::Output
                } else {
                    crate::parser::RedirectKind::Append
                };
                walk.insert(effective_fd, FdWalkBinding::File(Box::new(replay)));
            }
            crate::parser::RedirectKind::HereDoc
            | crate::parser::RedirectKind::HereString
            | crate::parser::RedirectKind::Unknown => {
                walk.insert(effective_fd, FdWalkBinding::Unmodelled);
            }
        }
    }

    /// rubash#2615: the descriptor space the owning walk has evolved
    /// at its current position, as an occupied-slot set for F_DUPFD
    /// searches: the ambient table's occupied slots plus the slots
    /// the walk itself has bound or saved so far (`occupied_slots`),
    /// minus the slots the walk has CLOSED at this position — a
    /// close frees its descriptor for the walk's later allocations
    /// in GNU's single space (`exec 10>f` then `cmd 10>&- {v}>g`
    /// allocates v=10), even though the ambient table — which the
    /// funnel path never applies the fixed entries to — still holds
    /// it open.
    pub(in crate::executor) fn fd_walk_occupied_set(
        &self,
        occupied_slots: &std::collections::HashSet<u32>,
        walk: &FdWalkSpace,
    ) -> std::collections::HashSet<u32> {
        let mut occupied: std::collections::HashSet<u32> = self
            .fd_table
            .entries
            .iter()
            .filter(|(_, entry)| !entry.closed && (entry.read.is_some() || entry.write.is_some()))
            .map(|(fd, _)| *fd)
            .collect();
        occupied.extend(occupied_slots.iter().copied());
        for (fd, binding) in walk.iter() {
            if matches!(binding, FdWalkBinding::Closed) {
                occupied.remove(fd);
            }
        }
        occupied
    }

    /// The lowest descriptor >= `base` outside `occupied`, under the
    /// same soft-limit ceiling the fd table's own allocator applies
    /// (see FdTable::allocate_dynamic_with_limit).
    pub(in crate::executor) fn fd_walk_lowest_free(
        &self,
        base: u32,
        occupied: &std::collections::HashSet<u32>,
    ) -> Option<u32> {
        let limit = self.open_files_limit();
        let mut candidate = base;
        loop {
            if let Some(limit) = limit {
                if candidate >= limit {
                    return None;
                }
            }
            if !occupied.contains(&candidate) {
                return Some(candidate);
            }
            candidate += 1;
        }
    }

    /// rubash#2615: allocate a dynamic fd against the descriptor
    /// space the owning walk has evolved (see fd_walk_occupied_set):
    /// like allocate_dynamic_fd_avoiding, except a descriptor the
    /// walk has closed at this position is free even when the
    /// ambient table still holds it open.
    pub(in crate::executor) fn allocate_dynamic_fd_in_walk(
        &mut self,
        occupied_slots: &std::collections::HashSet<u32>,
        walk: &FdWalkSpace,
    ) -> Option<u32> {
        let occupied = self.fd_walk_occupied_set(occupied_slots, walk);
        self.fd_walk_lowest_free(10, &occupied)
    }

    /// The diagnostic name GNU's redirection_error (redir.c:149-158)
    /// reports for the entry whose undo save failed: a dup names its
    /// SOURCE fd (`3: Too many open files`), a close names fd 0, any
    /// other entry names its expanded target. rubash#4043.
    pub(in crate::executor) fn undo_save_error_target_name(
        &self,
        redirect: &Redirect,
        target: &str,
    ) -> String {
        match redirect.kind {
            crate::parser::RedirectKind::DuplicateInput
            | crate::parser::RedirectKind::DuplicateOutput => {
                if let Some((source_fd, _)) = redirect_target_fd_and_move(target) {
                    source_fd.to_string()
                } else {
                    target.strip_prefix('&').unwrap_or(target).to_string()
                }
            }
            crate::parser::RedirectKind::CloseInput | crate::parser::RedirectKind::CloseOutput => {
                "0".to_string()
            }
            _ => target.to_string(),
        }
    }

    /// rubash#2615: the undo-save slots GNU's do_redirections walk
    /// registers for ONE fixed (non-`{var}`) entry at its walk
    /// position, in registration order, each paired with the
    /// descriptor whose binding the save copies. When a command's
    /// redirections rebind a descriptor that is open at the entry's
    /// position, bash first dups it out of the way — add_undo_redirect
    /// (redir.c:1296) with F_DUPFD to the lowest free slot >=
    /// SHELL_FD_BASE (redir.c:86); for the dup arms the search starts
    /// above the dup source when the source is itself >= SHELL_FD_BASE
    /// (fdbase = redir_fd, passed at redir.c:1163, applied at
    /// redir.c:1303) — and the save stays open for the rest of the
    /// walk and for the command's whole duration, so every later
    /// REDIR_VARASSIGN allocation must count it. The gates, per arm:
    /// file/heredoc opens save an open redirector from SHELL_FD_BASE
    /// (redir.c:972/1091); a dup entry saves its open redirector from
    /// the fdbase above, unless source == redirector (a self-dup
    /// registers nothing, redir.c:1153's `redir_fd != redirector`);
    /// a move entry whose redirector is open earns a SECOND save, of
    /// its source, from SHELL_FD_BASE (redir.c:1175); a close entry
    /// saves its open redirector from SHELL_FD_BASE (redir.c:1253).
    /// An entry whose redirector is closed at its position registers
    /// only a close-undo (add_undo_close_redirect) and occupies
    /// nothing. `{var}` entries never reach here — a varassign's own
    /// undo is the varredir_close close record, never a save.
    ///
    /// rubash#4043: returns `None` when GNU's add_undo_redirect
    /// (redir.c:1303-1315) exhausts every candidate slot — the walk
    /// then fails EMFILE (`redirection error: cannot duplicate fd: Too
    /// many open files`) instead of silently dropping the save.
    pub(in crate::executor) fn try_fd_walk_undo_save_slots(
        &self,
        walk: &FdWalkSpace,
        redirect: &Redirect,
        occupied_slots: &std::collections::HashSet<u32>,
    ) -> Option<Vec<(u32, u32)>> {
        let effective_fd = redirect
            .fd
            .unwrap_or(if redirect.is_input_side() { 0 } else { 1 });
        if !matches!(
            self.fd_walk_resolve(walk, effective_fd),
            FdWalkBinding::TableSlot(_) | FdWalkBinding::File(_)
        ) {
            return Some(Vec::new());
        }
        let mut occupied = self.fd_walk_occupied_set(occupied_slots, walk);
        let mut saves: Vec<(u32, u32)> = Vec::new();
        let mut claim =
            |base: u32, source: u32, occupied: &mut std::collections::HashSet<u32>| -> bool {
                // GNU redir.c:1303-1315 add_undo_redirect:
                // try fdbase+1 / SHELL_FD_BASE, then SHELL_FD_BASE (10), then 0.
                let slot = self
                    .fd_walk_lowest_free(base, occupied)
                    .or_else(|| {
                        (base > 10)
                            .then(|| self.fd_walk_lowest_free(10, occupied))
                            .flatten()
                    })
                    .or_else(|| {
                        (base > 0)
                            .then(|| self.fd_walk_lowest_free(0, occupied))
                            .flatten()
                    });
                if let Some(slot) = slot {
                    occupied.insert(slot);
                    saves.push((slot, source));
                    true
                } else {
                    false
                }
            };
        match redirect.kind {
            crate::parser::RedirectKind::CloseInput | crate::parser::RedirectKind::CloseOutput => {
                if !claim(10, effective_fd, &mut occupied) {
                    return None;
                }
            }
            crate::parser::RedirectKind::DuplicateInput
            | crate::parser::RedirectKind::DuplicateOutput => {
                let target = self.expand_redirect_target(redirect);
                if let Some((source_fd, move_source)) = redirect_target_fd_and_move(&target) {
                    if source_fd != effective_fd {
                        let base = if source_fd >= 10 { source_fd + 1 } else { 10 };
                        if !claim(base, effective_fd, &mut occupied) {
                            return None;
                        }
                    }
                    if move_source && !claim(10, source_fd, &mut occupied) {
                        return None;
                    }
                }
            }
            crate::parser::RedirectKind::Input
            | crate::parser::RedirectKind::Output
            | crate::parser::RedirectKind::Append
            | crate::parser::RedirectKind::ClobberOutput
            | crate::parser::RedirectKind::ReadWrite
            | crate::parser::RedirectKind::HereDoc
            | crate::parser::RedirectKind::HereString
            | crate::parser::RedirectKind::CombinedOutput
            | crate::parser::RedirectKind::CombinedAppend => {
                // GNU redir.c:950/1072 opens the target fd BEFORE
                // add_undo_redirect (redir.c:983/1101), so if a slot is
                // available for the open it is occupied when the save
                // dup runs.
                if let Some(open_slot) = self.fd_walk_lowest_free(0, &occupied) {
                    occupied.insert(open_slot);
                }
                if !claim(10, effective_fd, &mut occupied) {
                    return None;
                }
            }
            crate::parser::RedirectKind::Unknown => {}
        }
        Some(saves)
    }

    /// rubash#3991: register one fixed entry's undo saves into the
    /// walk space itself, at the entry's position — GNU's saves are
    /// real descriptors in the walk's one descriptor space
    /// (add_undo_redirect, redir.c:1296), so a later entry of the
    /// same list can dup FROM a save slot (`echo W10 9>o1.txt
    /// 1>&10` after `exec 9>seed.txt` copies the save of fd 9 at
    /// slot 10 into fd 1). Before this registration the saves were
    /// computed (fd_walk_undo_save_slots) only as an occupied-slot
    /// set for `{var}` allocation, and no walk could resolve a
    /// descriptor at a save slot, so such a dup failed EBADF. The
    /// binding recorded at a save slot is the binding the save
    /// copies — the source's own at-position binding, resolved
    /// before the entry itself is recorded — in the walk space's
    /// own currency, exactly like a plain dup entry's record
    /// (fd_walk_record_fixed_entry). Returns the claimed
    /// (slot, source) pairs so callers keeping an occupancy ledger
    /// can fold the slots in.
    pub(in crate::executor) fn try_fd_walk_register_saves(
        &self,
        walk: &mut FdWalkSpace,
        redirect: &Redirect,
        occupied_slots: &std::collections::HashSet<u32>,
    ) -> Option<Vec<(u32, u32)>> {
        let saves = self.try_fd_walk_undo_save_slots(walk, redirect, occupied_slots)?;
        for (slot, source) in &saves {
            let binding = self.fd_walk_resolve(walk, *source);
            walk.insert(*slot, binding);
        }
        Some(saves)
    }

    pub(in crate::executor) fn fd_walk_register_saves(
        &self,
        walk: &mut FdWalkSpace,
        redirect: &Redirect,
        occupied_slots: &std::collections::HashSet<u32>,
    ) -> Vec<(u32, u32)> {
        self.try_fd_walk_register_saves(walk, redirect, occupied_slots)
            .unwrap_or_default()
    }

    /// rubash#3999: the descriptor space `cmd`'s own list evolves
    /// through position `before` — the walk in_list_save_open
    /// mirrors, factored out so the read builtin's serve and
    /// availability machinery resolves the same bindings (list
    /// entries AND the undo saves earlier entries earned through
    /// fd_walk_register_saves, the #3998 registry; GNU's saves are
    /// real descriptors in the one walk space, add_undo_redirect
    /// redir.c:1296). Slots the list never touched are absent:
    /// callers resolve those against the ambient fd table.
    fn in_list_walk_space(&self, cmd: &CommandNode, before: usize) -> FdWalkSpace {
        let mut walk = FdWalkSpace::new();
        let mut occupied_slots: std::collections::HashSet<u32> = std::collections::HashSet::new();
        for redirect in cmd.redirects.iter().take(before) {
            if let Some(entry_fd) = redirect.fd {
                occupied_slots.insert(entry_fd);
            }
            if redirect.fd_var.is_none() {
                for (slot, _source) in
                    self.fd_walk_register_saves(&mut walk, redirect, &occupied_slots)
                {
                    occupied_slots.insert(slot);
                }
                self.fd_walk_record_fixed_entry(&mut walk, redirect);
            }
        }
        walk
    }

    /// rubash#3999: the binding `fd` holds at list position `before`
    /// in `cmd`'s own redirect list, in the walk's currency — a save
    /// slot an earlier entry earned, or a binding an earlier entry
    /// recorded. None when no entry before `before` touches fd: the
    /// ambient fd table then governs. Same undoable-walk gate as
    /// in_list_save_open — a subshell head or a pipeline element is
    /// the fork child's RX_ACTIVE pass and earns no saves.
    pub(in crate::executor) fn in_list_walk_binding(
        &self,
        cmd: &CommandNode,
        before: usize,
        fd: u32,
    ) -> Option<FdWalkBinding> {
        if cmd.subshell_command.is_some() || cmd.pipe.is_some() || cmd.pipeline_command.is_some() {
            return None;
        }
        self.in_list_walk_space(cmd, before).get(&fd).cloned()
    }

    /// rubash#3991: whether `fd` names a live descriptor recorded
    /// in `cmd`'s walk at list position `before` — in particular an
    /// undo save earned by an entry before that position (see
    /// fd_walk_register_saves), which the fd table alone cannot
    /// see. Mirrors the walk over the prefix in the shared space;
    /// a slot the list itself rebound or closed after the save
    /// resolves to that later record, exactly like a plain
    /// descriptor. Undoable walks only: a subshell head or a
    /// pipeline element is the fork child's RX_ACTIVE pass and
    /// earns no saves.
    pub(in crate::executor) fn in_list_save_open(
        &self,
        cmd: &CommandNode,
        before: usize,
        fd: u32,
    ) -> bool {
        if cmd.subshell_command.is_some() || cmd.pipe.is_some() || cmd.pipeline_command.is_some() {
            return false;
        }
        matches!(
            self.in_list_walk_space(cmd, before).get(&fd),
            Some(FdWalkBinding::TableSlot(_) | FdWalkBinding::File(_))
        )
    }

    /// True when a non-`{var}` redirect entry at the current walk position
    /// fails its expansion, limit, dup, or open check. Used by
    /// `apply_dynamic_fd_var_redirects` to stop at the failing redirect
    /// frontier so `{var}` entries positioned after a failing redirect are
    /// never bound (while earlier `{var}` entries survive, matching GNU's
    /// left-to-right `do_redirections` + `undo_partial_redirects`).
    fn non_fd_var_redirect_fails_at(
        &mut self,
        redirect: &Redirect,
        list_closed: &std::collections::HashSet<u32>,
        walk_space: &FdWalkSpace,
    ) -> Result<bool, ExecuteError> {
        use crate::parser::RedirectKind;
        if crate::executor::support_names::is_injected_group_redirect(redirect) {
            return Ok(false);
        }
        if self.redirect_word_nounset_hit(redirect).is_some() {
            return Ok(true);
        }
        if matches!(
            redirect.kind,
            RedirectKind::HereDoc | RedirectKind::HereString
        ) {
            let gate_fd = redirect.fd.unwrap_or(0);
            return Ok(self.redirect_fd_over_limit(gate_fd));
        }
        {
            let target_word = redirect.target.as_str();
            if !((target_word.starts_with(">(") || target_word.starts_with("<("))
                && target_word.ends_with(')'))
            {
                let raw_target = (!redirect.target_metadata.raw.is_empty())
                    .then_some(redirect.target_metadata.raw.as_str());
                if self
                    .parameter_expansion_error_in_redirect_word_with_raw(target_word, raw_target)
                    .is_some()
                {
                    return Ok(true);
                }
            }
        }
        if matches!(
            redirect.kind,
            RedirectKind::CloseInput | RedirectKind::CloseOutput
        ) {
            return Ok(false);
        }
        let (target, deferred_subscript_error) =
            self.expand_redirect_target_deferring_subscript_error(redirect);
        if deferred_subscript_error {
            return Ok(true);
        }
        if self.shell_state.redirect_failglob_error.get() {
            return Ok(true);
        }
        let raw_word = redirect
            .target_metadata
            .raw
            .strip_prefix('&')
            .unwrap_or(&redirect.target_metadata.raw);
        let expanded_word = target.strip_prefix('&').unwrap_or(&target);
        let is_dup_kind = matches!(
            redirect.kind,
            RedirectKind::DuplicateInput | RedirectKind::DuplicateOutput
        );
        let mut dup_output_err_and_out = false;
        if is_dup_kind {
            let gate_fd = redirect
                .fd
                .unwrap_or(if redirect.kind == RedirectKind::DuplicateInput {
                    0
                } else {
                    1
                });
            if is_closed_redirect_target(&target) {
                return Ok(false);
            }
            if crate::parser::raw_word_has_unquoted_process_substitution(raw_word)
                && !(redirect.kind == RedirectKind::DuplicateOutput
                    && gate_fd == 1
                    && !raw_word.ends_with('-'))
            {
                return Ok(true);
            }
            if !target.starts_with('&') {
                return Ok(false);
            }
            if let Some((fd, _)) = redirect_target_fd_and_move(&target) {
                if fd == gate_fd {
                    return Ok(false);
                }
                if self.redirect_fd_over_limit(gate_fd) {
                    return Ok(true);
                }
                return Ok(list_closed.contains(&fd)
                    || matches!(
                        self.fd_walk_resolve(walk_space, fd),
                        FdWalkBinding::Closed | FdWalkBinding::Unmodelled
                    ));
            }
            if expanded_word.is_empty()
                && !super::execution_misc::raw_word_has_quoted_span(raw_word)
            {
                return Ok(true);
            }
            if expanded_word == "-" {
                return Ok(false);
            }
            if expanded_word.chars().all(|ch| ch.is_ascii_digit()) {
                return match expanded_word
                    .parse::<i64>()
                    .ok()
                    .and_then(|value| u32::try_from(value).ok())
                {
                    Some(fd) if fd == gate_fd => Ok(false),
                    Some(fd) => {
                        if self.redirect_fd_over_limit(gate_fd) {
                            Ok(true)
                        } else {
                            Ok(list_closed.contains(&fd)
                                || matches!(
                                    self.fd_walk_resolve(walk_space, fd),
                                    FdWalkBinding::Closed | FdWalkBinding::Unmodelled
                                ))
                        }
                    }
                    None => Ok(true),
                };
            }
            let move_word = raw_word.ends_with('-');
            dup_output_err_and_out =
                !move_word && redirect.kind == RedirectKind::DuplicateOutput && gate_fd == 1;
            if !dup_output_err_and_out {
                return Ok(true);
            }
        }
        let file_open_kind = dup_output_err_and_out
            || matches!(
                redirect.kind,
                RedirectKind::Input
                    | RedirectKind::ReadWrite
                    | RedirectKind::Output
                    | RedirectKind::Append
                    | RedirectKind::ClobberOutput
                    | RedirectKind::CombinedOutput
                    | RedirectKind::CombinedAppend
            );
        if !file_open_kind {
            return Ok(false);
        }
        let gate_fd = redirect.fd.unwrap_or(
            if matches!(redirect.kind, RedirectKind::Input | RedirectKind::ReadWrite) {
                0
            } else {
                1
            },
        );
        if self.redirect_fd_over_limit(gate_fd) {
            return Ok(true);
        }
        if expanded_word.is_empty()
            || self.redirect_operand_ambiguous(redirect, &redirect.target_metadata.raw, &target)
        {
            return Ok(true);
        }
        if (super::execution_misc::is_restricted_write_redirect(&redirect.kind)
            || dup_output_err_and_out)
            && crate::builtins::set::shell_option_enabled(&self.shell_state.env_vars, "restricted")
        {
            return Ok(true);
        }
        if let Some(fd) = crate::special_paths::fd_alias_target(&target) {
            if list_closed.contains(&fd)
                || matches!(
                    self.fd_walk_resolve(walk_space, fd),
                    FdWalkBinding::Closed | FdWalkBinding::Unmodelled
                )
            {
                return Ok(true);
            }
        }
        if redirect.kind == RedirectKind::Input
            && super::execution_misc::dev_stdio_redirect_fd(&target).is_none()
            && !crate::special_paths::is_net_redirect_target(&target)
            && !super::external_setup::redirect_target_span_is_recorded(redirect)
            && redirect_target_fd(&target).is_none()
            && crate::special_paths::synthetic_proc_content(&target).is_none()
            && !crate::special_paths::is_synthetic_link_path(&target)
            && !crate::special_paths::is_zero_device(&target)
            && !crate::special_paths::is_full_device(&target)
            && !crate::special_paths::is_random_device(&target)
        {
            let path = self.session_path(crate::executor::path::windows_operand_file_path(
                shell_path_to_windows(&target, &self.shell_state.env_vars),
                &self.shell_state.env_vars,
            ));
            let probe_verdict = match self.anchored_redirect_probe(&target, false) {
                Some(verdict) => verdict,
                None => super::shell_options::probe_input_redirect_gate(&path),
            };
            if probe_verdict.is_err() {
                return Ok(true);
            }
        } else if matches!(
            redirect.kind,
            RedirectKind::Output
                | RedirectKind::ClobberOutput
                | RedirectKind::CombinedOutput
                | RedirectKind::Append
                | RedirectKind::CombinedAppend
        ) && !is_closed_redirect_target(&target)
            && redirect_target_fd(&target).is_none()
            && super::execution_misc::dev_stdio_redirect_fd(&target).is_none()
            && !is_null_device(&target)
            && !target.starts_with("<(")
            && !target.starts_with(">(")
            && !crate::special_paths::is_net_redirect_target(&target)
        {
            let output_target = self.redirect_output_path_target(&target);
            let path = self
                .session_path(self.redirect_target_filesystem_path_for(redirect, &output_target));
            let existed = path.exists();
            let probe = if matches!(
                redirect.kind,
                RedirectKind::Append | RedirectKind::CombinedAppend
            ) {
                crate::executor::shell_options::probe_output_redirect_append_file(
                    self,
                    Some(redirect),
                    &target,
                )
            } else {
                crate::executor::shell_options::probe_output_redirect_file(
                    self,
                    Some(redirect),
                    &target,
                    redirect.clobber,
                )
            };
            if probe.is_err() {
                return Ok(true);
            }
            if !existed {
                if let Ok(meta) = std::fs::metadata(&path) {
                    if meta.is_file() && meta.len() == 0 {
                        let _ = std::fs::remove_file(&path);
                    }
                }
            }
        }
        Ok(false)
    }

    /// GNU redir.c do_redirections → redir_varassign (redir.c:1133-1166):
    /// every `{var}` redirection allocates a fresh descriptor and assigns
    /// the number to the variable — for builtins, functions and external
    /// commands alike — before the command runs. Applies all fd_var
    /// redirects of `cmd` in list order; returns whether any failed (the
    /// command then does not run, matching GNU's redirection-error
    /// abort). `auto_close` mirrors the caller's varredir_close handling
    /// (the option itself is checked inside execute_dynamic_fd_var_redirect).
    pub(in crate::executor) fn apply_dynamic_fd_var_redirects(
        &mut self,
        cmd: &CommandNode,
        auto_close: bool,
        undoable_walk: bool,
    ) -> Result<bool, ExecuteError> {
        // RESTRICTED_SHELL (#804 F1/N2): the refusal must precede
        // redir_varassign — GNU checks restricted before the varassign arm
        // opens or creates the target — and it speaks at the FIRST
        // restricted-write entry in the list (`> s1.txt {v}> s2.txt`
        // refuses `s1.txt`, never materializing either; `2>/dev/null
        // {v}> g.txt` refuses the /dev/null form itself, GNU 5.3), on
        // every applier path (simple-command preflight and the
        // exec-with-operand site alike).
        if self.reject_restricted_write_redirect_entry(cmd)? {
            // rubash#2629: a refused apply produced no binds; a stale
            // snapshot must not outlive it.
            self.fd_var_apply_snapshot = None;
            return Ok(true);
        }
        let mut redirect_failed = false;
        // rubash#2281: stamp this run's generation on the close records
        // it is about to produce, so a later gate can tell this
        // command's records from an enclosing command's (see the
        // fd_var_close_generation field doc).
        self.fd_var_close_generation += 1;
        self.fd_var_pending_close_generation = self.fd_var_close_generation;
        self.fd_var_external_undo.clear();
        self.fd_var_pending_closes.clear();
        self.fd_var_close_restore.clear();
        // rubash#2629: this run replaces the recorded apply result;
        // it is re-recorded at the end only if the whole list
        // applied (a failed apply's partial binds are not a replay
        // candidate — the command they belonged to never ran).
        self.fd_var_apply_snapshot = None;
        // rubash#2282: GNU's do_redirections is one ordered walk over
        // one descriptor space (redir.c:237): when a REDIR_VARASSIGN
        // allocation (redir.c:940 F_DUPFD) runs, the numbered entries
        // BEFORE it in the list already hold their slots, so
        // `cmd 10<f2 {v}<f1` allocates v=11 — while a numbered entry
        // AFTER the {var} entry does not count yet (`cmd {v}<f1 10<f2`
        // allocates v=10 and the later bind wins the slot; both shapes
        // oracle-verified against GNU 5.3.20). The numbered slots are
        // not fd-table entries on this path, so carry the running set
        // of slots bound so far in the walk and count them as occupied.
        let mut occupied_slots: std::collections::HashSet<u32> = std::collections::HashSet::new();
        // rubash#2322: descriptors an earlier entry of THIS list has
        // closed at the current walk position. GNU's do_redirections
        // is one ordered walk (redir.c:246): a close at position p
        // poisons its descriptor for every later entry, and a bind
        // after the close revives it. The deferred-close design only
        // RECORDS `{var}` closes (fd_var_pending_closes), so without
        // this overlay a later `{w}<&N` dup resolved its source
        // against the still-open ambient table, bound `w`, and left
        // the assignment (and a copied descriptor) behind when the
        // redirect gate rejected the command — GNU never binds the
        // variable of a dup whose own entry fails (redir.c
        // do_redirection_internal dup arm assigns only after the
        // dup succeeds), while an EARLIER entry's successful bind
        // survives the rejection. Folded incrementally below from
        // the pending-close records plus the list's fixed entries.
        let mut list_closed: std::collections::HashSet<u32> = std::collections::HashSet::new();
        // rubash#2612: the evolving descriptor space of this walk
        // (see FdWalkBinding). The overlays above track slot
        // occupancy and closes for the gates that consult them; the
        // walk space additionally records every entry's BINDING, so
        // a `{var}` entry resolves its dup sources and allocation
        // neighbours against the space GNU's do_redirections
        // (redir.c:237) would have evolved at its position — not
        // against the ambient table alone (#2607).
        let mut walk_space = FdWalkSpace::new();
        let mut folded_closes = 0usize;
        let mut heredoc_twins = cmd.heredoc_redirects.iter();
        let mut hit_failing_redirect = false;
        for (position, redirect) in cmd.redirects.iter().enumerate() {
            let has_heredoc_twin = matches!(redirect.kind, crate::parser::RedirectKind::HereDoc)
                || (matches!(redirect.kind, crate::parser::RedirectKind::HereString)
                    && (redirect.fd.is_some() || redirect.fd_var.is_some()));
            let heredoc_twin = if has_heredoc_twin {
                heredoc_twins.next()
            } else {
                None
            };
            if redirect.fd_var.is_none()
                && self.non_fd_var_redirect_fails_at(redirect, &list_closed, &walk_space)?
            {
                hit_failing_redirect = true;
                break;
            }
            if let Some(fd) = redirect.fd {
                occupied_slots.insert(fd);
            }
            let Some(name) = redirect.fd_var.as_deref() else {
                // rubash#2615: GNU registers this entry's undo save
                // before performing the entry (see
                // fd_walk_undo_save_slots); the save occupies its
                // slot for the rest of the walk, so fold it into the
                // running occupied set before recording the entry.
                // rubash#3991: the save is also registered INTO the
                // walk space (fd_walk_register_saves), so a later
                // entry can dup from the save slot itself. The saves
                // exist only in an UNDOABLE walk: redir.c's undo
                // machinery is gated on RX_UNDOABLE (redir.c:243),
                // and the fork-child walks (execute_disk_command,
                // execute_cmd.c:5522; the subshell list,
                // execute_cmd.c:1761) run RX_ACTIVE only, so a `{var}`
                // allocation there counts no saves — the caller
                // passes the walk's mode in `undoable_walk`.
                if undoable_walk {
                    for (slot, _source) in
                        self.fd_walk_register_saves(&mut walk_space, redirect, &occupied_slots)
                    {
                        occupied_slots.insert(slot);
                    }
                }
                // rubash#2612: a fixed entry moves the walk space
                // like any other entry of GNU's single pass — its
                // binding is what later entries resolve against.
                self.fd_walk_record_fixed_entry(&mut walk_space, redirect);
                // A fixed entry still moves the walk state: a close
                // poisons its descriptor, any other bind revives it.
                let effective_fd =
                    redirect
                        .fd
                        .unwrap_or(if redirect.is_input_side() { 0 } else { 1 });
                if matches!(
                    redirect.kind,
                    crate::parser::RedirectKind::CloseInput
                        | crate::parser::RedirectKind::CloseOutput
                ) {
                    list_closed.insert(effective_fd);
                } else if redirect.fd.is_some()
                    || matches!(
                        redirect.kind,
                        crate::parser::RedirectKind::Input
                            | crate::parser::RedirectKind::Output
                            | crate::parser::RedirectKind::Append
                            | crate::parser::RedirectKind::ClobberOutput
                            | crate::parser::RedirectKind::ReadWrite
                            | crate::parser::RedirectKind::DuplicateInput
                            | crate::parser::RedirectKind::DuplicateOutput
                            | crate::parser::RedirectKind::HereDoc
                            | crate::parser::RedirectKind::HereString
                    )
                {
                    list_closed.remove(&effective_fd);
                }
                continue;
            };
            // Record the variable's prior value so commands that fork
            // before do_redirections (external programs, forced-fork null
            // commands — execute_cmd.c:4216) can undo the binding. The
            // scalar store lives in both env_vars and the typed VariableStore
            // (temporary_assignments.rs apply_shell_assignment_inner), so the
            // snapshot covers both.
            let resolved = self
                .resolved_variable_name(name)
                .unwrap_or_else(|| name.to_string());
            let prior = self.shell_state.env_vars.get(&resolved).cloned();
            let prior_typed = self.shell_state.variables.get(&resolved).cloned();
            let outcome = if let Some(heredoc_redirect) = heredoc_twin {
                self.execute_dynamic_fd_var_heredoc(
                    heredoc_redirect,
                    auto_close,
                    &occupied_slots,
                    &walk_space,
                )
            } else {
                self.execute_dynamic_fd_var_redirect(
                    redirect,
                    auto_close,
                    true,
                    &occupied_slots,
                    &list_closed,
                    position,
                    &walk_space,
                )
            };
            // rubash#2322: fold the closes THIS entry recorded
            // (close forms and move-form dup sources, stamped with
            // their positions) into the walk overlay, and let a
            // descriptor this entry bound revive its slot.
            // rubash#2612: the same fold updates the walk space —
            // a descriptor this entry closed is Closed for every
            // later entry of the list.
            while folded_closes < self.fd_var_pending_closes.len()
                && self.fd_var_pending_closes[folded_closes].0 <= position
            {
                list_closed.insert(self.fd_var_pending_closes[folded_closes].1);
                walk_space.insert(
                    self.fd_var_pending_closes[folded_closes].1,
                    FdWalkBinding::Closed,
                );
                folded_closes += 1;
            }
            // rubash#2281: remember the descriptor THIS entry bound
            // (read back from the variable after a successful apply)
            // so the undo closes exactly that one. A pure close entry
            // binds nothing — the variable still names the caller's
            // own descriptor, and recording it here is what let the
            // old value-based undo close the parent's binding when a
            // gate-rejected command's closes were never delivered.
            let bound_fd = match &outcome {
                Ok(_)
                    if !matches!(
                        redirect.kind,
                        crate::parser::RedirectKind::CloseInput
                            | crate::parser::RedirectKind::CloseOutput
                    ) =>
                {
                    self.dynamic_fd_variable_value(&resolved)
                }
                _ => None,
            };
            // rubash#2322: a descriptor this entry bound is open
            // again for later entries (a same-list rebind after a
            // close revives the slot, redir.c:246 ordered walk).
            // rubash#2612: in the walk space the bound descriptor
            // resolves through the table slot the entry just bound
            // (`{var}` entries bind into the table as the walk
            // passes them), so a later entry can copy it — or copy
            // a fixed entry chained onto it — at its position. Only
            // a value the entry actually moved counts as a bind: a
            // failed dup leaves the variable naming its prior
            // descriptor, which this list never bound.
            if let Some(fd) = bound_fd {
                list_closed.remove(&fd);
                let prior_fd = prior
                    .as_deref()
                    .and_then(|value| value.trim().parse::<u32>().ok());
                if prior_fd != Some(fd) {
                    walk_space.insert(fd, FdWalkBinding::TableSlot(fd));
                }
            }
            self.fd_var_external_undo
                .push((resolved, prior, prior_typed, bound_fd));
            match outcome {
                Ok(_) => {}
                Err(ExecuteError::IoError(error)) => {
                    let mut stderr = Vec::new();
                    writeln!(
                        &mut stderr,
                        "{}{}",
                        self.error_prefix(),
                        crate::posix_errors::message(&error)
                    )?;
                    self.write_default_stderr(&stderr)?;
                    self.exit_code = 1;
                    redirect_failed = true;
                    break;
                }
                Err(error) => {
                    // rubash#4304: an arithmetic verdict stops the walk
                    // like the gate's rejection — but the gate never runs
                    // now, so the disk-command undo it would have done
                    // (command_dispatch.rs:252) must happen here, or
                    // earlier binds leak into the parent
                    // (`cat {v}>ok.txt {w}>$((8#8))` left v bound).
                    // Builtins and functions keep their binds, as GNU does.
                    if self
                        .redirect_target_arith_error
                        .borrow()
                        .contains_key(&Self::redirect_target_memo_key(redirect))
                    {
                        let in_process = cmd.words.first().is_some_and(|word| {
                            super::builtin_names::is_shell_builtin_name(word)
                                || self.function_name_for_command_word(word).is_some()
                        });
                        if !in_process {
                            self.undo_child_fd_var_redirects();
                        }
                    }
                    return Err(error);
                }
            }
        }
        // Any unpaired heredoc entry (a store with no `redirects` twin)
        // still binds at the tail unless an earlier redirect failed.
        if !hit_failing_redirect && !redirect_failed {
            occupied_slots.extend(command_own_numbered_slots(cmd));
            for redirect in heredoc_twins {
                let Some(name) = redirect.fd_var.as_deref() else {
                    continue;
                };
                let resolved = self
                    .resolved_variable_name(name)
                    .unwrap_or_else(|| name.to_string());
                let prior = self.shell_state.env_vars.get(&resolved).cloned();
                let prior_typed = self.shell_state.variables.get(&resolved).cloned();
                let outcome = self.execute_dynamic_fd_var_heredoc(
                    redirect,
                    auto_close,
                    &occupied_slots,
                    &walk_space,
                );
                let bound_fd = match &outcome {
                    Ok(_) => self.dynamic_fd_variable_value(&resolved),
                    _ => None,
                };
                self.fd_var_external_undo
                    .push((resolved, prior, prior_typed, bound_fd));
                match outcome {
                    Ok(_) => {}
                    Err(ExecuteError::IoError(error)) => {
                        let mut stderr = Vec::new();
                        writeln!(
                            &mut stderr,
                            "{}{}",
                            self.error_prefix(),
                            crate::posix_errors::message(&error)
                        )?;
                        self.write_default_stderr(&stderr)?;
                        self.exit_code = 1;
                        redirect_failed = true;
                        break;
                    }
                    Err(error) => return Err(error),
                }
            }
        }
        // rubash#2629: record this run's binds for a later helper
        // walk over the same list (see FdVarApplySnapshot). The
        // binds are read back from the undo records the run just
        // produced — exactly the descriptors it bound, in order —
        // with the fd-table entries still standing for them.
        if !redirect_failed {
            // rubash#2613: record the binds with their kernel-backed
            // endpoints DUPLICATED (the saved_entry form, rubash#3706),
            // not as plain Rc clones. A helper walk brackets its
            // judgement with apply -> undo, and the undo retires the
            // applier's own FileFd and closes its kernel handle
            // (retire_file); a snapshot holding that same Rc then
            // replays a descriptor whose handle is already closed,
            // and the routing walk's flush writes to it and fails
            // EBADF. The duplicate is an independent descriptor of
            // the same open file description (shared offset), so a
            // bracket undo cannot retire it, and the replay's own
            // undo retires it exactly once. A bind whose endpoints
            // cannot be duplicated keeps its plain entry, matching
            // saved_table's per-slot fallback.
            let binds: Vec<(String, u32, super::fd_table::FdEntry)> = self
                .fd_var_external_undo
                .iter()
                .filter_map(|(name, _prior, _prior_typed, bound_fd)| {
                    let fd = (*bound_fd)?;
                    let entry = self.fd_table.entries.get(&fd)?;
                    let entry = entry.dup_file_endpoints().unwrap_or_else(|_| entry.clone());
                    Some((name.clone(), fd, entry))
                })
                .collect();
            self.fd_var_apply_snapshot = Some(FdVarApplySnapshot {
                fingerprint: FdVarApplySnapshot::fingerprint_of(cmd),
                binds,
            });
        }
        // rubash#4310: a walk that failed on an open (the IoError arms
        // above are the only setters of redirect_failed) leaves the
        // command unexecuted — the applier's call site in
        // execute_command returns Ok(()) without dispatch, so the
        // dispatch-class undo (command_dispatch's rejected arm) never
        // runs and the binds this walk already made leak into the
        // parent (`cat {v}>ok.txt {w}>/missing` left v=10). GNU
        // applies a disk command's redirects in the forked child
        // (execute_cmd.c do_redirections after fork), so its binds
        // die with the child; undo them here, in the walk, for disk
        // commands only. In-process commands (builtins, functions,
        // exec, and the `[[ ]]` prepare walk) apply in the shell's
        // own process, where GNU's redir_varassign persists past a
        // later redirect's failure (verified against GNU 5.3.20).
        if redirect_failed {
            let in_process = cmd.words.first().is_some_and(|word| {
                is_shell_builtin_name(word)
                    || word.as_str() == "[["
                    || self.function_name_for_command_word(word).is_some()
            });
            if !in_process {
                self.undo_child_fd_var_redirects();
            }
        }
        Ok(redirect_failed)
    }

    /// rubash#2629: rebind the recorded result of the most recent
    /// successful apply_dynamic_fd_var_redirects run for THIS
    /// redirect list, without re-running the applier — no target
    /// word is expanded, no file is opened, no side effect of the
    /// list's words evaluates a second time. The replay performs
    /// the same bookkeeping a real apply leaves behind for its
    /// consumers: fresh undo records (priors read at replay time,
    /// so the caller's undo restores the state the replay found),
    /// the close-generation stamp, and the varredir_close deferred
    /// closes under the same gate the applier uses. Returns false
    /// when no usable record exists (no apply yet, a failed apply,
    /// or an intervening apply of a different list replaced it) —
    /// the caller then runs the real applier, exactly as before.
    pub(in crate::executor) fn replay_dynamic_fd_var_snapshot(
        &mut self,
        cmd: &CommandNode,
        auto_close: bool,
    ) -> bool {
        let Some(snapshot) = self.fd_var_apply_snapshot.clone() else {
            return false;
        };
        if snapshot.fingerprint != FdVarApplySnapshot::fingerprint_of(cmd) {
            return false;
        }
        self.fd_var_close_generation += 1;
        self.fd_var_pending_close_generation = self.fd_var_close_generation;
        self.fd_var_external_undo.clear();
        self.fd_var_pending_closes.clear();
        self.fd_var_close_restore.clear();
        let close_after_command = auto_close
            && crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "varredir_close");
        // One undo record per `{var}` entry of the list, in list
        // order, mirroring the applier's records: entries the
        // recorded apply bound carry their descriptor, the rest
        // (close forms, failed dups) carry None. A variable bound
        // by several entries (`{v}>a {v}>b`) consumes the recorded
        // binds in order, one per entry.
        let mut bound_queues: std::collections::HashMap<&str, std::collections::VecDeque<u32>> =
            std::collections::HashMap::new();
        for (name, fd, _entry) in &snapshot.binds {
            bound_queues
                .entry(name.as_str())
                .or_default()
                .push_back(*fd);
        }
        let entry_names: Vec<String> = cmd
            .redirects
            .iter()
            .filter_map(|redirect| redirect.fd_var.clone())
            .chain(
                cmd.heredoc_redirects
                    .iter()
                    .filter_map(|redirect| redirect.fd_var.clone()),
            )
            .collect();
        for name in &entry_names {
            let resolved = self
                .resolved_variable_name(name)
                .unwrap_or_else(|| name.clone());
            let prior = self.shell_state.env_vars.get(&resolved).cloned();
            let prior_typed = self.shell_state.variables.get(&resolved).cloned();
            let bound_fd = bound_queues
                .get_mut(resolved.as_str())
                .and_then(|queue| queue.pop_front());
            self.fd_var_external_undo
                .push((resolved, prior, prior_typed, bound_fd));
        }
        for (name, fd, entry) in &snapshot.binds {
            self.fd_table.entries.insert(*fd, entry.clone());
            let _ = self.set_dynamic_fd_variable(name, *fd);
            if close_after_command {
                self.deferred_varredir_closes.push(*fd);
            }
        }
        true
    }

    /// `{var}<<[-]EOF` / `{var}<<<word` — allocate a dynamic fd holding the
    /// heredoc/herestring body and bind it to var (redir.c make_here_document
    /// + redir_varassign).
    fn execute_dynamic_fd_var_heredoc(
        &mut self,
        redirect: &crate::parser::HereDocRedirect,
        auto_close: bool,
        // rubash#2282: the descriptor slots the ordered walk has
        // already bound, counted as occupied by the allocation (see
        // apply_dynamic_fd_var_redirects).
        occupied_slots: &std::collections::HashSet<u32>,
        // rubash#2615: the owning walk's evolved descriptor space
        // (see execute_dynamic_fd_var_redirect's `walk` parameter);
        // faces whose table IS the evolved space pass an empty one.
        walk: &FdWalkSpace,
    ) -> Result<bool, ExecuteError> {
        let Some(name) = redirect.fd_var.as_deref() else {
            return Ok(false);
        };
        if self.dynamic_fd_assignment_readonly(name) {
            let prefix = self.error_prefix();
            let payload =
                format!("{name}: readonly variable\n{prefix}{name}: cannot assign fd to variable");
            return Err(ExecuteError::IoError(std::io::Error::new(
                std::io::ErrorKind::Other,
                payload,
            )));
        }
        let close_after_command = auto_close
            && crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "varredir_close");
        // The canonical ladder (expand_heredoc_redirect_text): a
        // `{var}<<<word` dynamic fd holds the same bytes GNU's
        // here_document_to_fd produces — storage prefix decoded and
        // the here-string newline present (rubash#1867).
        let body = self.expand_heredoc_redirect_text(redirect);
        let Some(fd) = self.allocate_dynamic_fd_in_walk(occupied_slots, walk) else {
            // GNU exhausts {var} heredocs through the same REDIR_VARASSIGN
            // fcntl F_DUPFD path (probe: ulimit -Sn 6 then exec {v}<<E
            // prints "redirection error: cannot duplicate fd: ..." too), so
            // carry the identical errno-aware payload; GNU's own line-2
            // target word for heredocs is the internal doc pointer, the
            // variable name is the honest stand-in.
            return Err(ExecuteError::IoError(self.report_fd_dup_alloc_error(name)));
        };
        self.fd_table
            .open_input(fd, FdReadEndpoint::text(&body), true);
        if !self.set_dynamic_fd_variable(name, fd) {
            self.close_persistent_fd(fd)?;
            return Err(ExecuteError::IoError(std::io::Error::new(
                std::io::ErrorKind::Other,
                format!("{name}: cannot assign fd to variable"),
            )));
        }
        if close_after_command {
            // rubash#1646: defer to the owning command's completion like
            // the redirection form (see execute_dynamic_fd_var_redirect);
            // closing at application time EBADF'd the command's own
            // `<&$var` reads.
            self.deferred_varredir_closes.push(fd);
        }
        Ok(true)
    }

    /// GNU execute_cmd.c: an external command forks before do_redirections,
    /// so a `{var}` redirection binds only in the child — the parent's
    /// variable is untouched and the freshly allocated descriptor dies
    /// with the child. Undoes what apply_dynamic_fd_var_redirects recorded
    /// for the just-finished command.
    pub(in crate::executor) fn undo_child_fd_var_redirects(&mut self) {
        let undo = std::mem::take(&mut self.fd_var_external_undo);
        for (name, prior, prior_typed, bound_fd) in undo {
            // rubash#2281: close exactly the descriptor the applier
            // bound for this variable — never the descriptor the
            // variable merely NAMES. A pure close record ({v}<&-)
            // bound nothing: the variable still names the parent's
            // own descriptor (v=9 after `exec 9<file`), and the old
            // value-based close destroyed that parent binding
            // whenever no delivery consumed the record — a
            // gate-rejected external command
            // (`cmd {v}<&- {w}<&9`) left the parent with fd 9 gone,
            // where GNU's parent keeps it (the close ran only in
            // the forked child, execute_cmd.c do_redirections).
            if let Some(fd) = bound_fd {
                let _ = self.close_persistent_fd(fd);
            }
            match prior {
                Some(value) => {
                    self.shell_state.env_vars.insert(name.clone(), value);
                }
                None => {
                    self.shell_state.env_vars.remove(&name);
                }
            }
            match prior_typed {
                Some(variable) => {
                    let _ = self.shell_state.variables.set(name, variable);
                }
                None => {
                    let _ = self.shell_state.variables.remove(&name);
                }
            }
        }
        // rubash#2272: closes the finishing command recorded
        // (fd_var_pending_closes) were performed in the table by
        // apply_external_fd_delivery for the spawn; restore the
        // parent's bindings from its snapshots now that the command
        // has completed. Closes no delivery consumed (force-fork
        // null faces) are dropped unapplied — GNU scopes them to
        // the command as well. (In-process commands consume their
        // records at dispatch and restore their own snapshots,
        // rubash#2280.)
        self.fd_var_pending_closes.clear();
        let close_restore = std::mem::take(&mut self.fd_var_close_restore);
        self.restore_fd_var_close_snapshots(close_restore);
    }

    /// rubash#2310: the same-exe script face's ordered input binding.
    /// GNU applies a command's redirections as ONE ordered walk in
    /// the child (redir.c:237 do_redirections; each dup copies the
    /// descriptor as bound at its own position, redir.c:1138-1193,
    /// dup2 at :1193). rubash splits that walk: the dynamic-fd
    /// applier (apply_dynamic_fd_var_redirects) runs in the parent
    /// ahead of dispatch and resolves every `{var}` dup against the
    /// AMBIENT table, while the numbered input binds land only in
    /// execute_direct_shell_script — so a `{var}` dup whose source
    /// an earlier entry of the command's OWN list binds kept the
    /// ambient copy (`rubash obs.sh {v}<&- 9<f9 {w}<&9` delivered
    /// the parent's seed at the var's slot where GNU delivers f9),
    /// and the `{var}` closes the applier recorded were never
    /// performed for the in-process child at all. This binder
    /// restores the walk order for the input side: it binds the
    /// numbered inputs in segments split at each `{var}` entry and
    /// applies that entry's child-visible effect
    /// (apply_script_fd_var_entry) at its list position, so at each
    /// such entry the fd table holds exactly the bindings GNU's
    /// walk would have produced by then. rubash#2322: the numbered
    /// output binds ride the same segments (see the saved_outputs
    /// accumulator in the body); before, they landed in a later
    /// pass and the output side of the walk was never at-position.
    pub(in crate::executor) fn bind_script_numbered_inputs_and_fd_vars(
        &mut self,
        cmd: &CommandNode,
        heredoc_saved: &[(u32, Option<crate::executor::fd_table::FdEntry>)],
    ) -> Result<
        (
            Vec<super::command_input_scope::SavedNumberedFd>,
            Vec<super::command_input_scope::SavedOutputFd>,
        ),
        ExecuteError,
    > {
        // The applier's deferred-close records belong to THIS
        // command; the script face consumes them here (performed at
        // their positions below). The spawn delivery prologue is the
        // other consumer and never runs for a command the script
        // face takes; unperformed records are dropped by
        // undo_child_fd_var_redirects either way (see the
        // fd_var_pending_closes field comment in mod.rs).
        let mut pending_closes = std::mem::take(&mut self.fd_var_pending_closes);
        let mut performed_closes: std::collections::HashSet<u32> = std::collections::HashSet::new();
        let mut saved: Vec<super::command_input_scope::SavedNumberedFd> = Vec::new();
        // rubash#2322: the numbered OUTPUT binds join the same
        // segmented walk (they used to land in one later pass,
        // open_compound_output_redirects, after every `{var}` entry
        // was already serviced — so an output-side `{var}` dup kept
        // the applier's ambient copy and an output-side close was
        // silently overwritten by the later output bind:
        // `obs.sh 9>o1 {w}>&9 {v}>&-` gave the child fd 10 = the
        // ambient binding and fd 9 still open). Within one segment
        // inputs bind before outputs, as the passes were ordered
        // before; across segments the walk is exact.
        let mut saved_outputs: Vec<super::command_input_scope::SavedOutputFd> = Vec::new();
        // rubash#3733: GNU's do_redirections registers an undo save
        // per entry and undo_partial_redirects (execute_cmd.c:855)
        // replays them when a later entry fails, so a mid-walk
        // failure leaves the fd table exactly as the list found it.
        // Run the walk inside a closure whose Err arm restores every
        // slot this walk already touched — the numbered input/output
        // snapshots accumulated above and the `{var}` closes
        // apply_script_fd_var_entry performed — before the error
        // propagates, mirroring the in-shell scope's unwind order
        // (outputs, then inputs, then the dynamic close pass).
        let mut walk = |executor: &mut Self| -> Result<(), ExecuteError> {
            let mut start = 0usize;
            for position in 0..cmd.redirects.len() {
                if cmd.redirects[position].fd_var.is_none() {
                    continue;
                }
                // rubash#2612 (repair): this face's binds stand in for a
                // forked child's (see the fn's #2310 doc), so a fixed
                // move's source close must be restored with the rest of
                // the segment — MoveSourceSave::RestoreAlways, not the
                // in-shell undoable rule.
                executor.open_compound_numbered_input_redirects_in(
                    cmd,
                    start,
                    position,
                    &mut saved,
                    super::command_input_scope::MoveSourceSave::RestoreAlways,
                    &[],
                )?;
                executor.open_compound_output_redirects_in(
                    cmd,
                    start,
                    position,
                    &mut saved_outputs,
                    super::command_input_scope::MoveSourceSave::RestoreAlways,
                    &[],
                )?;
                executor.apply_script_fd_var_entry(
                    cmd,
                    position,
                    &mut pending_closes,
                    &mut performed_closes,
                    &saved,
                    &saved_outputs,
                    heredoc_saved,
                )?;
                start = position + 1;
            }
            executor.open_compound_numbered_input_redirects_in(
                cmd,
                start,
                cmd.redirects.len(),
                &mut saved,
                super::command_input_scope::MoveSourceSave::RestoreAlways,
                &[],
            )?;
            executor.open_compound_output_redirects_in(
                cmd,
                start,
                cmd.redirects.len(),
                &mut saved_outputs,
                super::command_input_scope::MoveSourceSave::RestoreAlways,
                &[],
            )?;
            Ok(())
        };
        if let Err(error) = walk(self) {
            self.restore_compound_output_redirects(std::mem::take(&mut saved_outputs));
            self.restore_compound_numbered_input_redirects(std::mem::take(&mut saved));
            let close_restore = std::mem::take(&mut self.fd_var_close_restore);
            self.restore_fd_var_close_snapshots(close_restore);
            return Err(error);
        }
        Ok((saved, saved_outputs))
    }

    /// rubash#2310: whether an entry of the command's OWN list
    /// before `position` binds `fd` (a numbered input, output,
    /// append, read-write or dup entry in either spelling, or a
    /// numbered heredoc) — i.e. whether the fd table's state for
    /// `fd` at that walk position is governed by the list rather
    /// than the ambient table. The test is direction-agnostic:
    /// GNU's walk holds one table entry per descriptor, so an
    /// input bind governs a later output-spelled dup and vice
    /// versa (`{v}<&- 9<f9 {w}>&9` reads the f9 binding through
    /// the `>&` dup). `{var}` entries do not count: the applier
    /// binds them into the same table in list order, so its own
    /// resolution already sees them at their positions. A CLOSE
    /// entry does not count either: it is not a bind — the close
    /// machinery (performed / pending closes) governs that state.
    /// Note the entry test uses `fd.unwrap_or(0)`: a bare `>file`
    /// entry defaults to fd 1, so it never governs a dup source
    /// >= 3 either way.
    fn script_own_binding_before(&self, cmd: &CommandNode, position: usize, fd: u32) -> bool {
        if cmd
            .heredoc_redirects
            .iter()
            .any(|entry| entry.fd == Some(fd))
        {
            return true;
        }
        cmd.redirects[..position].iter().any(|entry| {
            entry.fd_var.is_none()
                && entry.fd.unwrap_or(0) == fd
                && matches!(
                    entry.kind,
                    crate::parser::RedirectKind::Input
                        | crate::parser::RedirectKind::Output
                        | crate::parser::RedirectKind::Append
                        | crate::parser::RedirectKind::ClobberOutput
                        | crate::parser::RedirectKind::ReadWrite
                        | crate::parser::RedirectKind::DuplicateInput
                        | crate::parser::RedirectKind::DuplicateOutput
                )
        })
    }

    /// rubash#2310: perform one deferred `{var}` close for the
    /// in-process script child, mirroring the spawn delivery
    /// prologue's bookkeeping (apply_external_fd_delivery): snapshot
    /// the slot into fd_var_close_restore so
    /// undo_child_fd_var_redirects restores the parent's binding
    /// once the command completes, then flag the slot closed for
    /// the child's run (the endpoints stay in place; readers consult
    /// the closed flag). The snapshot must carry the PRE-COMMAND
    /// state of the slot: when an earlier own-list bind already
    /// snapshotted the slot (the numbered-input accumulator, or the
    /// heredoc saves), that snapshot is the pre-command state — the
    /// current entry is the child's own binding, and replaying it
    /// at undo time would leak the binding into the parent (the
    /// undo's variable loop closes the descriptor the close entry's
    /// variable names; only this replay puts the parent's binding
    /// back). `performed` guards against performing one descriptor
    /// twice (two entries can name the same fd), which would
    /// snapshot the already-closed state.
    fn perform_script_fd_var_close(
        &mut self,
        fd: u32,
        performed: &mut std::collections::HashSet<u32>,
        saved_inputs: &[super::command_input_scope::SavedNumberedFd],
        saved_outputs: &[super::command_input_scope::SavedOutputFd],
        heredoc_saved: &[(u32, Option<crate::executor::fd_table::FdEntry>)],
    ) {
        if !performed.insert(fd) {
            return;
        }
        // rubash#2322: a slot bound by an earlier output segment
        // (saved_outputs) holds its pre-command state there, like
        // an input-bound slot in saved_inputs — the current entry
        // is the child's own output binding, not the parent's.
        let output_saved = saved_outputs.iter().find(|saved| saved.fd() == fd);
        let (entry, marker) = match saved_inputs.iter().find(|saved| saved.fd() == fd) {
            Some(saved) => (
                saved.saved_entry().cloned(),
                saved.saved_fd_closed().cloned(),
            ),
            None => match heredoc_saved.iter().find(|(saved_fd, _)| *saved_fd == fd) {
                Some((_, saved_entry)) => (
                    saved_entry.clone(),
                    self.shell_state.env_vars.get(&fd_closed_key(fd)).cloned(),
                ),
                None => match output_saved {
                    Some(saved) => (
                        saved.saved_entry().cloned(),
                        saved.saved_fd_closed().cloned(),
                    ),
                    None => (
                        self.fd_table.entries.get(&fd).cloned(),
                        self.shell_state.env_vars.get(&fd_closed_key(fd)).cloned(),
                    ),
                },
            },
        };
        self.fd_var_close_restore.push((fd, entry, marker));
        if let Some(entry) = self.fd_table.entries.get_mut(&fd) {
            entry.closed = true;
        }
        self.shell_state
            .env_vars
            .insert(fd_closed_key(fd), "1".to_string());
    }

    /// rubash#2310: apply one `{var}` entry's child-visible effect
    /// at its list position during the script face's segmented
    /// input binding (bind_script_numbered_inputs_and_fd_vars). The
    /// dynamic-fd applier already ran in the parent: it bound the
    /// file kinds outright (an open installs the same binding at
    /// any position), copied dup sources from the AMBIENT table,
    /// and recorded closes instead of performing them. At the
    /// entry's segment point the fd table holds the command's own
    /// earlier binds, so:
    /// - a dup whose source an earlier own-list entry binds is
    ///   re-resolved against the table as of this position — the
    ///   same own-list-first correction the spawn face's
    ///   deliver_fd_var_dup makes at delivery time (GNU's one
    ///   ordered walk, redir.c:237);
    /// - a close is performed in the table (the spawn face
    ///   performs the same records in its delivery prologue).
    /// A dup whose source no earlier own-list entry binds keeps
    /// the applier's ambient copy — already the at-position
    /// binding.
    fn apply_script_fd_var_entry(
        &mut self,
        cmd: &CommandNode,
        position: usize,
        pending_closes: &mut Vec<(usize, u32)>,
        performed_closes: &mut std::collections::HashSet<u32>,
        saved_inputs: &[super::command_input_scope::SavedNumberedFd],
        saved_outputs: &[super::command_input_scope::SavedOutputFd],
        heredoc_saved: &[(u32, Option<crate::executor::fd_table::FdEntry>)],
    ) -> Result<(), ExecuteError> {
        let redirect = &cmd.redirects[position];
        let Some(name) = redirect.fd_var.as_deref() else {
            return Ok(());
        };
        match redirect.kind {
            crate::parser::RedirectKind::CloseInput | crate::parser::RedirectKind::CloseOutput => {
                // GNU redir.c:1239-1248 (r_close_this +
                // REDIR_VARASSIGN): the descriptor the variable
                // holds at this position closes for the child.
                if let Some(fd) = self.dynamic_fd_variable_value(name) {
                    self.perform_script_fd_var_close(
                        fd,
                        performed_closes,
                        saved_inputs,
                        saved_outputs,
                        heredoc_saved,
                    );
                    if let Some(index) = pending_closes.iter().position(|pending| pending.1 == fd) {
                        pending_closes.remove(index);
                    }
                }
                Ok(())
            }
            crate::parser::RedirectKind::DuplicateInput
            | crate::parser::RedirectKind::DuplicateOutput => {
                let target = self.expand_redirect_target(redirect);
                let Some((source_fd, move_source)) = redirect_target_fd_and_move(&target) else {
                    return Ok(());
                };
                let write = matches!(redirect.kind, crate::parser::RedirectKind::DuplicateOutput);
                if self.script_own_binding_before(cmd, position, source_fd) {
                    match self.dynamic_fd_variable_value(name) {
                        Some(var_fd) => {
                            // Replace the applier's ambient copy
                            // with a dup of the descriptor as bound
                            // at this position — one shared
                            // description, like dup2 (redir.c:1193).
                            if write {
                                self.copy_persistent_output_fd(var_fd, source_fd);
                            } else {
                                self.copy_persistent_input_fd(var_fd, source_fd);
                            }
                        }
                        None => {
                            // The applier bound nothing: it saw
                            // only the ambient table, where the
                            // source was closed, but an own-list
                            // entry opened it. Bind now, at this
                            // position — the allocator sees the
                            // command's own binds, so the number
                            // is the one GNU's walk assigns
                            // (redir.c:1144-1150 F_DUPFD).
                            if self.fd_table.is_open(source_fd) {
                                let Some(fd) = self.allocate_dynamic_fd() else {
                                    return Err(ExecuteError::IoError(
                                        self.report_fd_dup_alloc_error(&target),
                                    ));
                                };
                                if write {
                                    self.copy_persistent_output_fd(fd, source_fd);
                                } else {
                                    self.copy_persistent_input_fd(fd, source_fd);
                                }
                                if !self.set_dynamic_fd_variable(name, fd) {
                                    // GNU redir.c:1161-1166:
                                    // redir_varassign failure closes
                                    // the just-duplicated fd.
                                    self.close_persistent_fd(fd)?;
                                    return Err(ExecuteError::IoError(std::io::Error::new(
                                        std::io::ErrorKind::Other,
                                        format!("{name}: cannot assign fd to variable"),
                                    )));
                                }
                            }
                        }
                    }
                }
                if move_source {
                    // A move's source close takes effect at the
                    // dup's position for the child. The applier
                    // recorded it in fd_var_pending_closes when it
                    // serviced the dup; when it could not (the
                    // repair above just performed the dup), the
                    // move applies from that binding instead.
                    let recorded = pending_closes
                        .iter()
                        .position(|pending| pending.1 == source_fd)
                        .map(|index| pending_closes.remove(index));
                    if recorded.is_some() || self.dynamic_fd_variable_value(name).is_some() {
                        self.perform_script_fd_var_close(
                            source_fd,
                            performed_closes,
                            saved_inputs,
                            saved_outputs,
                            heredoc_saved,
                        );
                    }
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// rubash#2612: resolve one `{var}` dup entry's source against
    /// the walk space before the ambient copy body runs (see
    /// FdWalkBinding). Returns the table slot the body must copy
    /// from plus whether the body's list_closed gate still judges
    /// the copy, or None when the walk already settled the entry:
    /// the source is closed at this position (the variable stays
    /// unbound, exactly the ambient body's verdict for a closed
    /// source), or an earlier entry's file binding was replayed as
    /// a `{var}` entry and bound the variable. A move source's
    /// close is recorded (deferred faces) or performed (immediate
    /// faces) after a replay, mirroring the ambient body's own
    /// move handling.
    ///
    /// The list_closed gate judges only the untouched-source case:
    /// a source the walk resolved to a table slot carries a
    /// binding captured when the resolving entry bound it — GNU's
    /// dup2 copies are independent from that moment, so a later
    /// close of the ORIGINAL slot must not poison this copy
    /// (`8>&9 9>&- {v}<&8` still copies fd 8's seed binding).
    #[allow(clippy::too_many_arguments)]
    fn fd_walk_dup_prelude(
        &mut self,
        walk: &FdWalkSpace,
        name: &str,
        source_fd: u32,
        move_source: bool,
        auto_close: bool,
        defer_closes: bool,
        occupied_slots: &std::collections::HashSet<u32>,
        list_closed: &std::collections::HashSet<u32>,
        position: usize,
    ) -> Result<Option<(u32, bool)>, ExecuteError> {
        match self.fd_walk_dup_action(walk, source_fd) {
            FdWalkDupAction::FailClosed => Ok(None),
            FdWalkDupAction::CopyFrom(slot) => Ok(Some((slot, slot == source_fd))),
            FdWalkDupAction::Replay(mut replay) => {
                replay.fd = None;
                replay.fd_var = Some(name.to_string());
                self.execute_dynamic_fd_var_redirect(
                    &replay,
                    auto_close,
                    defer_closes,
                    occupied_slots,
                    list_closed,
                    position,
                    walk,
                )?;
                if move_source {
                    if defer_closes {
                        self.fd_var_pending_closes.push((position, source_fd));
                    } else {
                        self.close_persistent_fd(source_fd)?;
                    }
                }
                Ok(None)
            }
        }
    }

    pub(in crate::executor) fn execute_dynamic_fd_var_redirect(
        &mut self,
        redirect: &Redirect,
        auto_close: bool,
        // rubash#2272: when true (the simple-command funnel), the
        // closes a `{var}` entry asks for — close-form targets and
        // move-form dup sources — are only RECORDED in
        // fd_var_pending_closes, not performed in this table: GNU
        // scopes them to the command (in the fork for external
        // commands), and performing them here destroyed the parent's
        // bindings and made the ordered redirect preflight reject
        // the very dup the applier had just serviced. The exec face
        // and the compound scope path pass false: exec's closes are
        // persistent by definition, and the scope restores its own
        // snapshots.
        defer_closes: bool,
        // rubash#2282: the descriptor slots the ordered walk has
        // already bound, counted as occupied by every allocation
        // below (see apply_dynamic_fd_var_redirects).
        occupied_slots: &std::collections::HashSet<u32>,
        // rubash#2322: descriptors an earlier entry of the owning
        // list has closed at this walk position (see
        // apply_dynamic_fd_var_redirects). A dup whose source is in
        // this set fails at its own position, exactly like a source
        // the ambient table never had open — the variable stays
        // unbound. The immediate faces (defer_closes=false) perform
        // their closes in the table, so they pass an empty set.
        list_closed: &std::collections::HashSet<u32>,
        // rubash#2281: this entry's index in the owning command's
        // redirects list, stamped on every close record the entry
        // produces so consumers can apply the close at its walk
        // position. Meaningful only when defer_closes is set; the
        // immediate faces pass 0.
        position: usize,
        // rubash#2612: the owning walk's evolving descriptor space
        // (see FdWalkBinding): a dup entry resolves its source
        // against the space the entries BEFORE it evolved, exactly
        // as GNU's do_redirection_internal dup arm reads the live
        // descriptor the walk has bound at its position
        // (redir.c:790; the dup2 itself in the r_duplicating arm).
        // Faces whose own loop maintains the persistent table in
        // list order (exec's stdio walk) pass an empty space: for
        // them the table IS the evolved space.
        walk: &FdWalkSpace,
    ) -> Result<bool, ExecuteError> {
        let Some(name) = redirect.fd_var.as_deref() else {
            return Ok(false);
        };
        let target = self.expand_redirect_target(redirect);
        // rubash#4300: an arithmetic error inside this word was already
        // reported at expansion time; GNU redir.c stops the walk at
        // the first error — never open the failed (empty) target and
        // never report it a second time.
        // rubash#4304: the walk stops here, raising the gate's verdict
        // for the same error (ArithDiscard -> DISCARD, ArithFatal ->
        // FORCE_EOF) — the old `Ok(true)` skip let the walk continue
        // and bind later entries (`{w}>$((8#8)) {v}>ok.txt` bound v
        // and created ok.txt where GNU binds nothing).
        if let Some(verdict) = self.redirect_target_arithmetic_error(redirect) {
            return match verdict {
                super::redirection::RedirectRejection::ArithFatal => {
                    Err(ExecuteError::ExitCode(self.expansion_fatal_status()))
                }
                _ => Err(ExecuteError::ExpansionFailure(1)),
            };
        }
        let is_close = matches!(
            redirect.kind,
            crate::parser::RedirectKind::CloseInput | crate::parser::RedirectKind::CloseOutput
        );
        if !is_close && self.dynamic_fd_assignment_readonly(name) {
            // GNU sets up the redirection (creating output targets, opening
            // input files) before failing the assignment, and the command
            // itself never runs.
            match redirect.kind {
                crate::parser::RedirectKind::Output => {
                    self.create_redirect_output_for(Some(redirect), &target, redirect.clobber)?;
                }
                crate::parser::RedirectKind::Append => {
                    open_redirect_append(
                        &self.session_path(shell_path_to_windows(
                            &target,
                            &self.shell_state.env_vars,
                        )),
                    )?;
                }
                crate::parser::RedirectKind::ReadWrite => {
                    OpenOptions::new()
                        .create(true)
                        .read(true)
                        .write(true)
                        .open(shell_path_to_windows(&target, &self.shell_state.env_vars))?;
                }
                crate::parser::RedirectKind::Input => {
                    let _ = crate::executor::substitution_metadata::read_shell_input_file(
                        shell_path_to_windows(&target, &self.shell_state.env_vars),
                    )
                    .map_err(|io| crate::posix_errors::path_error(&target, io))?;
                }
                _ => {}
            }
            let prefix = self.error_prefix();
            let payload =
                format!("{name}: readonly variable\n{prefix}{name}: cannot assign fd to variable");
            return Err(ExecuteError::IoError(std::io::Error::new(
                std::io::ErrorKind::Other,
                payload,
            )));
        }
        let close_after_command = auto_close
            && crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "varredir_close");

        let close_after_success = |executor: &mut Self, fd: u32| -> Result<(), ExecuteError> {
            if close_after_command {
                // rubash#1646: record only — execute_command closes the
                // descriptor when the owning command completes (GNU
                // undo_redirections timing). Closing here, mid-application,
                // rejected the command's own `>&$var` writes with EBADF
                // and dropped a `>(...)` consumer's stream wholesale.
                executor.deferred_varredir_closes.push(fd);
            }
            Ok(())
        };

        match redirect.kind {
            crate::parser::RedirectKind::CloseInput => {
                // GNU redir.c:1219-1223 (r_close_this + REDIR_VARASSIGN):
                // the fd to close comes from redir_varvalue — an unset or
                // non-numeric variable is an ambiguous redirect.
                if self.dynamic_fd_variable_value(name).is_none() {
                    return Err(ExecuteError::IoError(std::io::Error::new(
                        std::io::ErrorKind::Other,
                        format!("{name}: ambiguous redirect"),
                    )));
                }
                // rubash#2272: on the funnel path the close is only
                // recorded (see the defer_closes parameter) — GNU
                // closes the descriptor in the command's own context,
                // and the parent's binding must survive the command.
                if defer_closes {
                    self.record_fd_var_pending_close(name, position);
                } else {
                    self.close_dynamic_input_fd(name);
                }
                return Ok(true);
            }
            crate::parser::RedirectKind::CloseOutput => {
                if self.dynamic_fd_variable_value(name).is_none() {
                    return Err(ExecuteError::IoError(std::io::Error::new(
                        std::io::ErrorKind::Other,
                        format!("{name}: ambiguous redirect"),
                    )));
                }
                if defer_closes {
                    self.record_fd_var_pending_close(name, position);
                } else {
                    self.close_dynamic_output_fd(name)?;
                }
                return Ok(true);
            }
            crate::parser::RedirectKind::DuplicateInput => {
                if let Some((source_fd, move_source)) = redirect_target_fd_and_move(&target) {
                    // rubash#2612: the source resolves against the
                    // walk space the earlier entries of this list
                    // evolved (fd_walk_dup_prelude) — a same-list
                    // bind or close decides the copy, not the
                    // ambient table alone (#2607's input arm).
                    let Some((source_fd, judge_list_closed)) = self.fd_walk_dup_prelude(
                        walk,
                        name,
                        source_fd,
                        move_source,
                        auto_close,
                        defer_closes,
                        occupied_slots,
                        list_closed,
                        position,
                    )?
                    else {
                        return Ok(true);
                    };
                    // GNU redir.c do_redirection_internal dup/move case:
                    // the descriptor is copied wholesale — the </> letter
                    // never gates on the source's direction, only on it
                    // being open at all (rubash#1591). rubash#2322:
                    // "open" is judged at this entry's walk position —
                    // a same-list close recorded earlier poisons the
                    // source even though the deferred close has not
                    // touched the table.
                    if !self.fd_table.is_open(source_fd)
                        || (judge_list_closed && list_closed.contains(&source_fd))
                    {
                        return Ok(true);
                    }
                    let Some(fd) = self.allocate_dynamic_fd_in_walk(occupied_slots, walk) else {
                        return Err(ExecuteError::IoError(
                            self.report_fd_dup_alloc_error(&target),
                        ));
                    };
                    self.copy_persistent_input_fd(fd, source_fd);
                    if !self.set_dynamic_fd_variable(name, fd) {
                        // GNU redir.c:1161-1166: redir_varassign failure
                        // closes the just-duplicated fd — no slot leak.
                        self.close_persistent_fd(fd)?;
                        return Err(ExecuteError::IoError(std::io::Error::new(
                            std::io::ErrorKind::Other,
                            format!("{name}: cannot assign fd to variable"),
                        )));
                    }
                    if move_source {
                        // rubash#2272: the move close is scoped to
                        // the command like every other close on the
                        // funnel path (see defer_closes).
                        if defer_closes {
                            self.fd_var_pending_closes.push((position, source_fd));
                        } else {
                            self.close_persistent_fd(source_fd)?;
                        }
                    }
                    close_after_success(self, fd)?;
                    return Ok(true);
                }
            }
            crate::parser::RedirectKind::DuplicateOutput => {
                if let Some((source_fd, move_source)) = redirect_target_fd_and_move(&target) {
                    // rubash#2612: at-position source resolution
                    // against the walk space, as in the
                    // DuplicateInput arm above (fd_walk_dup_prelude)
                    // — this is #2607's own shape (`{v}>&9` after a
                    // same-list `9>o1.txt`).
                    let Some((source_fd, judge_list_closed)) = self.fd_walk_dup_prelude(
                        walk,
                        name,
                        source_fd,
                        move_source,
                        auto_close,
                        defer_closes,
                        occupied_slots,
                        list_closed,
                        position,
                    )?
                    else {
                        return Ok(true);
                    };
                    // rubash#2322: at-position judgment, as in the
                    // DuplicateInput arm above.
                    if !self.fd_table.is_open(source_fd)
                        || (judge_list_closed && list_closed.contains(&source_fd))
                    {
                        return Ok(true);
                    }
                    let Some(fd) = self.allocate_dynamic_fd_in_walk(occupied_slots, walk) else {
                        return Err(ExecuteError::IoError(
                            self.report_fd_dup_alloc_error(&target),
                        ));
                    };
                    self.copy_persistent_output_fd(fd, source_fd);
                    if !self.set_dynamic_fd_variable(name, fd) {
                        self.close_persistent_fd(fd)?;
                        return Err(ExecuteError::IoError(std::io::Error::new(
                            std::io::ErrorKind::Other,
                            format!("{name}: cannot assign fd to variable"),
                        )));
                    }
                    if move_source {
                        if defer_closes {
                            self.fd_var_pending_closes.push((position, source_fd));
                        } else {
                            self.close_persistent_fd(source_fd)?;
                        }
                    }
                    close_after_success(self, fd)?;
                    return Ok(true);
                }
            }
            crate::parser::RedirectKind::Input | crate::parser::RedirectKind::ReadWrite => {
                if let Some(source) = target
                    .strip_prefix("<(")
                    .and_then(|target| target.strip_suffix(')'))
                    // rubash#2090: only a parser-recorded (unquoted) span
                    // is a live process substitution — GNU
                    // expand_word_internal (subst.c:11365-11372) refuses
                    // a quoted `<(`; the quoted form is a literal filename
                    // whose open the plain path below owns.
                    .filter(|_| super::external_setup::redirect_target_span_is_recorded(redirect))
                {
                    // rubash#1952: stream first, exactly like the plain
                    // exec arm — GNU process_substitute (subst.c:6362)
                    // forks the body and binds the pipe read end
                    // immediately; collecting the output first starves
                    // the consumer until the producer exits, forever
                    // for a non-terminating producer. The collected form
                    // below remains the fallback when the spawn could
                    // not be set up. (No constructing-command line is
                    // plumbed into this entry, so the child's diagnostic
                    // frame starts from the body's own text.)
                    let mut bound_fd = None;
                    if let Some(fd) = self.allocate_dynamic_fd_in_walk(occupied_slots, walk) {
                        if self.bind_input_process_substitution_child(fd, source, None) {
                            bound_fd = Some(fd);
                        }
                    }
                    if bound_fd.is_none() {
                        if let Some(input) = self.process_substitution_output(source) {
                            let Some(fd) = self.allocate_dynamic_fd_in_walk(occupied_slots, walk)
                            else {
                                return Err(ExecuteError::IoError(
                                    self.report_fd_dup_alloc_error(&target),
                                ));
                            };
                            self.fd_table.open_input(
                                fd,
                                FdReadEndpoint::process_substitution(&input),
                                true,
                            );
                            self.set_fd_input_text(fd, input, true);
                            bound_fd = Some(fd);
                        }
                    }
                    if let Some(fd) = bound_fd {
                        if redirect.kind == crate::parser::RedirectKind::ReadWrite {
                            // `<(...)` has no openable path; ledger-only
                            // companion is best-effort. rubash#3655: the
                            // output bind retires the procsub read arm
                            // (dup2 wholesale), so re-install the pair
                            // when the companion lands — the `{var}<>
                            // <(...)` slot keeps both directions.
                            let read = self.fd_table.read_endpoint(fd);
                            let _ = self.set_fd_output_file(fd, target.clone(), true, true);
                            if let (Some(read), Some(write)) =
                                (read, self.fd_table.write_endpoint(fd))
                            {
                                self.fd_table.open_readwrite(fd, read, write, true);
                                self.record_input_fd_ledger(fd);
                            }
                        }
                        if !self.set_dynamic_fd_variable(name, fd) {
                            self.close_persistent_fd(fd)?;
                            return Err(ExecuteError::IoError(std::io::Error::new(
                                std::io::ErrorKind::Other,
                                format!("{name}: cannot assign fd to variable"),
                            )));
                        }
                        close_after_success(self, fd)?;
                        return Ok(true);
                    }
                }

                // GNU redir.c redir_open: on Linux `/dev/stdin` is a symlink
                // to /proc/self/fd/N, so opening it hands back the LIVE
                // stream behind that fd (same pipe buffer, same terminal) —
                // never a fresh device. Windows has no such filesystem and
                // the host path translation maps /dev/stdin to the CONIN$
                // console device, which blocks forever on read. Recognize
                // the fd-alias spellings here and dup the referenced fd,
                // exactly like the `N<&M` branch above (niubash#118 fixed
                // the plain fd-0 read path the same way; bashdb's
                // `exec {fd}</dev/stdin` command-file reader hits this).
                if redirect.kind == crate::parser::RedirectKind::Input {
                    if let Some(source_fd) = redirect_target_fd(&target) {
                        // rubash#2612: the aliased descriptor
                        // resolves against the walk space like any
                        // dup source — a same-list file bind
                        // replays, a same-list table bind redirects
                        // the copy, a same-list close leaves the
                        // literal-path arm below to fail the open,
                        // as GNU's open of a closed /dev/fd/N does.
                        match self.fd_walk_dup_action(walk, source_fd) {
                            FdWalkDupAction::FailClosed => {}
                            FdWalkDupAction::Replay(mut replay) => {
                                replay.fd = None;
                                replay.fd_var = Some(name.to_string());
                                return self.execute_dynamic_fd_var_redirect(
                                    &replay,
                                    auto_close,
                                    defer_closes,
                                    occupied_slots,
                                    list_closed,
                                    position,
                                    walk,
                                );
                            }
                            FdWalkDupAction::CopyFrom(slot) => {
                                if self.fd_table.is_open_for_read(slot) {
                                    let Some(fd) =
                                        self.allocate_dynamic_fd_in_walk(occupied_slots, walk)
                                    else {
                                        return Err(ExecuteError::IoError(
                                            self.report_fd_dup_alloc_error(&target),
                                        ));
                                    };
                                    self.copy_persistent_input_fd(fd, slot);
                                    if !self.set_dynamic_fd_variable(name, fd) {
                                        self.close_persistent_fd(fd)?;
                                        return Err(ExecuteError::IoError(std::io::Error::new(
                                            std::io::ErrorKind::Other,
                                            format!("{name}: cannot assign fd to variable"),
                                        )));
                                    }
                                    close_after_success(self, fd)?;
                                    return Ok(true);
                                }
                            }
                        }
                    }
                }

                if redirect.kind == crate::parser::RedirectKind::ReadWrite
                    && (crate::special_paths::is_zero_device(&target)
                        || crate::special_paths::is_full_device(&target)
                        || crate::special_paths::is_random_device(&target))
                {
                    let Some(fd) = self.allocate_dynamic_fd_in_walk(occupied_slots, walk) else {
                        return Err(ExecuteError::IoError(
                            self.report_fd_dup_alloc_error(&target),
                        ));
                    };
                    self.set_fd_readwrite_file(fd, &target, true)
                        .map_err(|io| crate::posix_errors::path_error(&target, io))?;
                    if !self.set_dynamic_fd_variable(name, fd) {
                        self.close_persistent_fd(fd)?;
                        return Err(ExecuteError::IoError(std::io::Error::new(
                            std::io::ErrorKind::Other,
                            format!("{name}: cannot assign fd to variable"),
                        )));
                    }
                    close_after_success(self, fd)?;
                    return Ok(true);
                }

                // G-02 session-cwd anchor (rubash#1887): see
                // set_fd_readwrite_file.
                let path = self.session_path(self.redirect_target_filesystem_path(&target));
                let (read_file, write_file) =
                    if redirect.kind == crate::parser::RedirectKind::ReadWrite {
                        FileFd::open_readwrite_pair(path)
                            .map_err(|io| crate::posix_errors::path_error(&target, io))?
                    } else {
                        let file = FileFd::open_read(path)
                            .map_err(|io| crate::posix_errors::path_error(&target, io))?;
                        (file.clone(), file)
                    };
                let file = read_file;
                let Some(fd) = self.allocate_dynamic_fd_in_walk(occupied_slots, walk) else {
                    return Err(ExecuteError::IoError(
                        self.report_fd_dup_alloc_error(&target),
                    ));
                };
                if redirect.kind == crate::parser::RedirectKind::ReadWrite {
                    // rubash#3655: one O_RDWR description — a single
                    // open_readwrite install, not an input bind
                    // followed by an output bind (the second would
                    // retire the first). Non-ReadWrite must NOT
                    // install a write arm — read_file/write_file share
                    // the same Rc there.
                    self.fd_table.open_readwrite(
                        fd,
                        FdReadEndpoint::File(file),
                        FdWriteEndpoint::File(write_file),
                        true,
                    );
                    self.shell_state.env_vars.remove(&fd_closed_key(fd));
                    self.shell_state.env_vars.remove(&fd_stdin_key(fd));
                    self.shell_state.env_vars.remove(&fd_stdin_offset_key(fd));
                    self.shell_state
                        .env_vars
                        .insert(fd_dynamic_input_key(fd), "1".to_string());
                    self.shell_state
                        .env_vars
                        .insert(fd_output_key(fd), target.clone());
                } else {
                    self.set_fd_input_file(fd, file, true);
                }
                if !self.set_dynamic_fd_variable(name, fd) {
                    self.close_persistent_fd(fd)?;
                    return Err(ExecuteError::IoError(std::io::Error::new(
                        std::io::ErrorKind::Other,
                        format!("{name}: cannot assign fd to variable"),
                    )));
                }
                close_after_success(self, fd)?;
                return Ok(true);
            }
            crate::parser::RedirectKind::Output
            | crate::parser::RedirectKind::Append
            | crate::parser::RedirectKind::ClobberOutput => {
                let Some(fd) = self.allocate_dynamic_fd_in_walk(occupied_slots, walk) else {
                    return Err(ExecuteError::IoError(
                        self.report_fd_dup_alloc_error(&target),
                    ));
                };
                if let Some(source) = target
                    .strip_prefix(">(")
                    .and_then(|target| target.strip_suffix(')'))
                    // rubash#2090: recorded-span admission, as in the
                    // Input arm above — a quoted ">(...)" target is a
                    // literal filename (subst.c:11365-11372).
                    .filter(|_| super::external_setup::redirect_target_span_is_recorded(redirect))
                {
                    if self.open_persistent_output_process_substitution(fd, &target)? {
                        if !self.set_dynamic_fd_variable(name, fd) {
                            self.close_persistent_fd(fd)?;
                            return Err(ExecuteError::IoError(std::io::Error::new(
                                std::io::ErrorKind::Other,
                                format!("{name}: cannot assign fd to variable"),
                            )));
                        }
                        close_after_success(self, fd)?;
                        return Ok(true);
                    }
                    let _ = source;
                }
                // rubash#3828: the probe's open IS the entry's one
                // open — adopt its File as the bind (see the fixed-fd
                // exec arm); the append arm skips the probe and its
                // bind open is already the single open.
                let probed = if redirect.kind != crate::parser::RedirectKind::Append {
                    crate::executor::shell_options::probe_output_redirect_file(
                        self,
                        Some(redirect),
                        &target,
                        redirect.clobber,
                    )?
                } else {
                    None
                };
                match probed {
                    Some(file) => {
                        self.set_fd_output_file_from_file(fd, target.clone(), true, file)?
                    }
                    None => self.set_fd_output_file(
                        fd,
                        target,
                        true,
                        redirect.kind == crate::parser::RedirectKind::Append,
                    )?,
                }
                if !self.set_dynamic_fd_variable(name, fd) {
                    self.close_persistent_fd(fd)?;
                    return Err(ExecuteError::IoError(std::io::Error::new(
                        std::io::ErrorKind::Other,
                        format!("{name}: cannot assign fd to variable"),
                    )));
                }
                close_after_success(self, fd)?;
                return Ok(true);
            }
            _ => {}
        }

        Ok(true)
    }

    /// Writes the `__RUBASH_FD_*` read-side ledger for `fd` from whatever
    /// read endpoint is installed (or clears it). Used after dup/open.
    fn record_input_fd_ledger(&mut self, target_fd: u32) {
        match self
            .fd_table
            .entries
            .get(&target_fd)
            .and_then(|entry| entry.read.clone())
        {
            Some(FdReadEndpoint::InheritedProcessStdin) => {
                self.shell_state
                    .env_vars
                    .insert(fd_stdin_key(target_fd), FD_PROCESS_STDIN_TARGET.to_string());
                self.shell_state
                    .env_vars
                    .remove(&fd_stdin_offset_key(target_fd));
                self.shell_state
                    .env_vars
                    .remove(&fd_dynamic_input_key(target_fd));
            }
            Some(FdReadEndpoint::Text(_)) | Some(FdReadEndpoint::ProcessSubstitution(_)) => {
                if let Some((input, offset)) = self.fd_table.input_snapshot(target_fd) {
                    self.shell_state
                        .env_vars
                        .insert(fd_stdin_key(target_fd), input);
                    self.shell_state
                        .env_vars
                        .insert(fd_stdin_offset_key(target_fd), offset.to_string());
                    self.shell_state
                        .env_vars
                        .insert(fd_dynamic_input_key(target_fd), "1".to_string());
                }
            }
            Some(FdReadEndpoint::File(file_fd)) => {
                self.shell_state.env_vars.insert(
                    fd_stdin_key(target_fd),
                    shell_display_path(&file_fd.path.to_string_lossy()),
                );
                self.shell_state
                    .env_vars
                    .remove(&fd_stdin_offset_key(target_fd));
                self.shell_state
                    .env_vars
                    .remove(&fd_dynamic_input_key(target_fd));
            }
            Some(FdReadEndpoint::CoprocStdout { pid, .. }) => {
                self.shell_state.env_vars.insert(
                    fd_stdin_key(target_fd),
                    format!("{FD_COPROC_STDIN_TARGET_PREFIX}{pid}"),
                );
                self.shell_state
                    .env_vars
                    .remove(&fd_stdin_offset_key(target_fd));
                self.shell_state
                    .env_vars
                    .remove(&fd_dynamic_input_key(target_fd));
            }
            Some(FdReadEndpoint::Directory) => {
                // rubash#1937: the directory endpoint cannot cross
                // a respawn — clear the ledger like an unbound fd.
                self.shell_state.env_vars.remove(&fd_stdin_key(target_fd));
                self.shell_state
                    .env_vars
                    .remove(&fd_stdin_offset_key(target_fd));
                self.shell_state
                    .env_vars
                    .remove(&fd_dynamic_input_key(target_fd));
            }
            None => {
                self.shell_state.env_vars.remove(&fd_stdin_key(target_fd));
                self.shell_state
                    .env_vars
                    .remove(&fd_stdin_offset_key(target_fd));
                self.shell_state
                    .env_vars
                    .remove(&fd_dynamic_input_key(target_fd));
            }
        }
    }

    fn copy_persistent_input_fd(&mut self, target_fd: u32, source_fd: u32) {
        // GNU dup2 semantics (redir.c dup_redirects): `N<&M` copies the whole
        // descriptor — the `<`/`>` letter only picks the default fd number.
        // A write-only source (e.g. `exec 8<&1`) still installs fd 8's write
        // side, which is what makes `echo >&8` work.
        //
        // fd 0's input may live on the FUNCTION_STDIN text channel (an
        // in-process THIS_SH child's `< file` installs it there while
        // fd_table[0] stays InheritedProcessStdin). GNU dup2 of fd 0 copies
        // the redirected open file description, so materialize the channel
        // into a shared Text endpoint first — the Rc<RefCell<TextInput>>
        // then gives both slots one cursor (redir4.sub `exec 3<&0`).
        if source_fd == 0
            && matches!(
                self.fd_table.read_endpoint(0),
                Some(FdReadEndpoint::InheritedProcessStdin)
            )
        {
            // FUNCTION_STDIN keeps the full buffer and its offset cursor for
            // consumers that read it directly; the fd-table endpoint gets the
            // unread tail so both channels agree on what fd 0 serves next.
            if let Some(remaining) = self.function_stdin_remaining() {
                self.set_fd_input_bytes(
                    0,
                    crate::executor::substitution_metadata::shell_text_to_raw_bytes(&remaining),
                    false,
                );
            }
        }
        if self.fd_table.is_open(source_fd) {
            if self.fd_table.dup_input(target_fd, source_fd).is_ok() {
                self.record_input_fd_ledger(target_fd);
                self.record_output_fd_ledger(target_fd);
                self.shell_state.env_vars.remove(&fd_closed_key(target_fd));
            } else {
                self.close_persistent_input_fd(target_fd);
                self.shell_state
                    .env_vars
                    .insert(fd_closed_key(target_fd), "1".to_string());
            }
            return;
        }
        // A source that is absent from FdTable is closed. Do not resurrect
        // shell input from the legacy environment mirror.
        self.close_persistent_input_fd(target_fd);
    }

    /// The RLIMIT_NOFILE *soft* limit the {var} allocator must stay below
    /// (GNU redir.c:940 fcntl F_DUPFD semantics), or None for unlimited.
    ///
    /// On Unix the ulimit builtin drives the REAL setrlimit
    /// (builtins/ulimit.rs plat::set) and stores nothing, so the
    /// shell's current soft limit IS the process rlimit — read it
    /// back with getrlimit, the same source the builtin itself
    /// reports from. rubash#2532: this function used to consult only
    /// the env cell below, which is a Windows-only store, so on Unix
    /// a shell-set `ulimit -n 12` never reached the allocator and
    /// {var} allocations sailed past the limit the shell had just
    /// set (both the EMFILE ceiling and the below-base EINVAL).
    ///
    /// The Windows emulation stores the pair as `"<soft>:<hard>"` decimal
    /// under `__RUBASH_ULIMIT_N` (builtins/ulimit.rs plat::set; u64::MAX
    /// means unlimited) and forwards it to spawned children, so parse the
    /// soft side. An absent key is NOT unlimited: it is the default soft
    /// limit (10240 — the WSL GNU 5.3.0 oracle's RLIMIT_NOFILE soft, which
    /// is also what the emulation reports before any `ulimit` call).
    /// rubash#773: the old parser ran `parse::<u32>()` over the whole
    /// `"soft:hard"` cell, so it failed on every stored value and the
    /// allocator silently fell back to its 1024 hard cap.
    pub(in crate::executor) fn open_files_limit(&self) -> Option<u32> {
        let base = self.open_files_limit_raw();
        crate::fault_injection::clamp_open_files_limit(base)
    }

    fn open_files_limit_raw(&self) -> Option<u32> {
        // rubash#4325: within one preopened generation (one command
        // dispatch) the raw limit cannot move — its only writer is
        // the `ulimit` builtin, which is itself a command whose
        // dispatch advances the generation — so the first read of a
        // command serves every consultation of that command. The
        // fault-injection clamp in open_files_limit still runs per
        // consultation, on the snapshot, exactly as on a fresh read.
        let generation = self.preopened_generation.get();
        if let Some((stamped, limit)) = self.open_files_limit_snapshot.get() {
            if stamped == generation {
                return limit;
            }
        }
        let limit = self.open_files_limit_uncached();
        self.open_files_limit_snapshot
            .set(Some((generation, limit)));
        limit
    }

    fn open_files_limit_uncached(&self) -> Option<u32> {
        const UNLIMITED: u64 = u64::MAX;
        #[cfg(unix)]
        {
            let mut limit: libc::rlimit = unsafe { std::mem::zeroed() };
            if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } == 0 {
                if limit.rlim_cur == libc::RLIM_INFINITY {
                    return None;
                }
                return Some(u32::try_from(limit.rlim_cur as u64).unwrap_or(u32::MAX));
            }
        }
        let raw = self.shell_state.env_vars.get("__RUBASH_ULIMIT_N");
        let Some(value) = raw else {
            return Some(FdTable::DEFAULT_OPEN_FILES_SOFT_LIMIT);
        };
        let soft = value.split(':').next().unwrap_or(value);
        if soft == "unlimited" {
            return None;
        }
        match soft.parse::<u64>() {
            Ok(UNLIMITED) => None,
            Ok(soft) => Some(u32::try_from(soft).unwrap_or(u32::MAX)),
            Err(_) => Some(FdTable::DEFAULT_OPEN_FILES_SOFT_LIMIT),
        }
    }

    /// rubash#2635: whether an explicit redirector fd sits at/above
    /// the RLIMIT_NOFILE soft limit. GNU's do_redirection_internal
    /// opens the target and then fails the dup2 onto such a
    /// redirector with EBADF (redir.c r_output_direction: "dup2
    /// failed? must be fd limit issue"; the r_duplicating cases at
    /// redir.c:1215 share the call), so every walk that binds an
    /// explicit numbered fd consults this one predicate at the
    /// entry's own list position. `{var}` allocations never reach
    /// it — the allocator already stays below the limit.
    pub(in crate::executor) fn redirect_fd_over_limit(&self, fd: u32) -> bool {
        self.open_files_limit().is_some_and(|limit| fd >= limit)
    }

    pub(in crate::executor) fn allocate_dynamic_fd(&mut self) -> Option<u32> {
        let limit = self.open_files_limit();
        self.fd_table.allocate_dynamic_with_limit(limit)
    }
    /// GNU redir.c:940-946 (REDIR_VARASSIGN): a failed
    /// `fcntl(fd, F_DUPFD, SHELL_FD_BASE)` reports
    /// `sys_error("redirection error: cannot duplicate fd")` carrying the
    /// F_DUPFD errno. Which errno that is depends on where the limit bit
    /// the request (WSL GNU 5.3.0 probes, 2026-10-19): EMFILE — "Too many
    /// open files" — when the table is saturated below the soft limit
    /// (default 10240: exhaustion lands at ~10229 allocations); EINVAL —
    /// "Invalid argument" — when the base 10 itself sits at/above the soft
    /// limit (`ulimit -Sn 6`). rubash#773: report the same split instead of
    /// the hardcoded EINVAL text, which sent EMFILE scripts debugging the
    /// wrong layer.
    /// rubash#3605: emit the REDIR_VARASSIGN failure as GNU's TWO
    /// reporters emit it — the `sys_error` line goes to fd 2 NOW with
    /// the script-name-only prolog (error.c error_prolog(0): no line
    /// segment), and only the `file_error` line returns for the
    /// caller's line-stamped prefix. The old single-payload shape let
    /// the caller's `line N:` prefix leak onto the sys_error line —
    /// GNU prints `./vredir6.sub: redirection error: ...` with no line
    /// on line 1 and `./vredir6.sub: line 13: /dev/null: ...` on
    /// line 2.
    fn report_fd_dup_alloc_error(&mut self, target: &str) -> std::io::Error {
        let errno = match self.open_files_limit() {
            Some(limit) if limit <= 10 => "Invalid argument",
            _ => "Too many open files",
        };
        let line1 = format!(
            "{}redirection error: cannot duplicate fd: {errno}\n",
            self.script_name_prefix()
        );
        // A routed write that itself fails (closed fd 2) is lost like
        // GNU's fprintf(stderr) — never a second diagnostic.
        let _ = self.write_default_stderr(line1.as_bytes());
        std::io::Error::new(std::io::ErrorKind::Other, format!("{target}: {errno}"))
    }

    /// rubash#2272: record the descriptor a `{var}<&-` / `{var}>&-`
    /// entry closes — the number the var currently holds — in
    /// fd_var_pending_closes instead of closing it in this table
    /// (see the defer_closes parameter of
    /// execute_dynamic_fd_var_redirect). rubash#2281: the record
    /// carries the entry's position in the redirects list.
    fn record_fd_var_pending_close(&mut self, name: &str, position: usize) {
        if let Some(fd) = self.dynamic_fd_variable_value(name) {
            self.fd_var_pending_closes.push((position, fd));
        }
    }

    /// rubash#2281: perform one recorded pending close in the table —
    /// snapshot the entry and its fd-closed marker into
    /// fd_var_close_restore (undo_child_fd_var_redirects replays them
    /// at command completion), mark the entry closed, and set the
    /// marker. Only the closed flag changes: the endpoints stay in
    /// place so a {var} dup resolution can still read a source
    /// description from the slot.
    pub(in crate::executor) fn apply_fd_var_pending_close(&mut self, fd: u32) {
        let snapshot = self.perform_fd_var_pending_close(fd);
        self.fd_var_close_restore.push(snapshot);
    }

    /// The table step of a pending close, returning the restore
    /// snapshot instead of queueing it: the in-process application
    /// (rubash#2280) keeps its snapshots locally, because a command
    /// the body runs can clear the shared fd_var_close_restore list
    /// (the applier resets it on entry) before the owning command
    /// completes.
    pub(in crate::executor) fn perform_fd_var_pending_close(
        &mut self,
        fd: u32,
    ) -> (
        u32,
        Option<crate::executor::fd_table::FdEntry>,
        Option<String>,
    ) {
        let entry = self.fd_table.entries.get(&fd).cloned();
        let marker = self.shell_state.env_vars.get(&fd_closed_key(fd)).cloned();
        if let Some(entry) = self.fd_table.entries.get_mut(&fd) {
            entry.closed = true;
        }
        self.shell_state
            .env_vars
            .insert(fd_closed_key(fd), "1".to_string());
        (fd, entry, marker)
    }

    /// Replay close snapshots back into the table: reinsert each
    /// snapshotted entry (or remove the slot when the snapshot found
    /// none) and restore each fd-closed marker. The replay runs in
    /// REVERSE order — the snapshots are a stack: a descriptor a
    /// command closed twice must end at its oldest snapshot, the
    /// binding the parent held before the command.
    pub(in crate::executor) fn restore_fd_var_close_snapshots(
        &mut self,
        snapshots: Vec<(
            u32,
            Option<crate::executor::fd_table::FdEntry>,
            Option<String>,
        )>,
    ) {
        for (fd, entry, marker) in snapshots.into_iter().rev() {
            match entry {
                Some(entry) => {
                    self.fd_table.entries.insert(fd, entry);
                }
                None => {
                    self.fd_table.entries.remove(&fd);
                }
            }
            match marker {
                Some(value) => {
                    self.shell_state.env_vars.insert(fd_closed_key(fd), value);
                }
                None => {
                    self.shell_state.env_vars.remove(&fd_closed_key(fd));
                }
            }
        }
    }

    /// rubash#2280: for a command that will execute IN-PROCESS (a
    /// builtin or a function), perform its recorded pending closes
    /// in the table now and return the restore snapshots; the caller
    /// replays them (restore_fd_var_close_snapshots) when the
    /// command completes. GNU runs a builtin/function's
    /// do_redirections in the shell's own context
    /// (execute_cmd.c:5648 execute_builtin_or_function), so the
    /// close is visible for the whole execution — a body reading
    /// the just-closed descriptor fails — and undo_redirections
    /// restores the binding at command end. Before this, the
    /// records were only ever consumed by the spawn delivery, so an
    /// in-process command observed the descriptor still open (and
    /// the parent binding survived only by the records being
    /// dropped unapplied at undo). External commands pass
    /// in_process=false: their delivery consumes the records
    /// positionally instead (rubash#2281).
    pub(in crate::executor) fn apply_fd_var_closes_for_in_process(
        &mut self,
        in_process: bool,
    ) -> Vec<(
        u32,
        Option<crate::executor::fd_table::FdEntry>,
        Option<String>,
    )> {
        if !in_process
            || self.fd_var_pending_closes.is_empty()
            || self.fd_var_pending_close_generation != self.fd_var_close_generation
        {
            return Vec::new();
        }
        let pending = std::mem::take(&mut self.fd_var_pending_closes);
        pending
            .iter()
            .map(|&(_, fd)| self.perform_fd_var_pending_close(fd))
            .collect()
    }

    /// rubash#2281: the function fast path's variant of the close
    /// application above. GNU applies a function call's WHOLE
    /// redirect list in one ordered walk before the body runs
    /// (execute_cmd.c:5606 execute_builtin_or_function's
    /// do_redirections), so a close that FOLLOWS a bind of the same
    /// descriptor in the list (`f 3<f {v}<&-`, v=3) revokes the
    /// bind. The fast path's pre-application (the twin hook in
    /// execute_function_command_invocation) ran before
    /// execute_function installed the call's binds, so the bind
    /// landed after the close and the body read the descriptor
    /// open. Defer instead: move this command's records into
    /// fd_var_deferred_closes, and execute_function performs them
    /// (apply_deferred_fd_var_closes) once its redirect wraps have
    /// installed the call's binds.
    pub(in crate::executor) fn defer_fd_var_closes_for_function_call(&mut self) {
        if self.fd_var_pending_closes.is_empty()
            || self.fd_var_pending_close_generation != self.fd_var_close_generation
        {
            return;
        }
        self.fd_var_deferred_closes = std::mem::take(&mut self.fd_var_pending_closes);
    }

    /// Perform closes deferred by defer_fd_var_closes_for_function_call
    /// against the call's installed binds, honoring list order: a
    /// close is skipped when a LATER entry of the call's own list
    /// re-decides the descriptor (a numbered bind or heredoc bind —
    /// the walk applies it after the close, so it wins, and the
    /// close's effect on the pre-bind state is moot). Returns the
    /// restore snapshots; the caller replays them when the body
    /// finishes, BEFORE the redirect wraps unwind their own
    /// restores (the snapshots hold the call's bind entries, which
    /// the wraps' restores then displace with the ambient ones —
    /// GNU's undo stack order, redir.c undo_redirections).
    pub(in crate::executor) fn apply_deferred_fd_var_closes(
        &mut self,
        closes: &[(usize, u32)],
        call_cmd: &CommandNode,
    ) -> Vec<(
        u32,
        Option<crate::executor::fd_table::FdEntry>,
        Option<String>,
    )> {
        let mut snapshots = Vec::new();
        for &(position, fd) in closes {
            let later_entry_decides =
                call_cmd
                    .redirects
                    .iter()
                    .enumerate()
                    .any(|(index, redirect)| {
                        index > position && redirect.fd_var.is_none() && redirect.fd == Some(fd)
                    })
                    || call_cmd
                        .heredoc_redirects
                        .iter()
                        .any(|redirect| redirect.fd == Some(fd));
            if later_entry_decides {
                continue;
            }
            snapshots.push(self.perform_fd_var_pending_close(fd));
        }
        snapshots
    }

    pub(in crate::executor) fn close_dynamic_fd(&mut self, name: &str) -> Result<(), ExecuteError> {
        if let Some(fd) = self.dynamic_fd_variable_value(name) {
            self.close_persistent_fd(fd)?;
        }
        Ok(())
    }

    fn close_dynamic_input_fd(&mut self, name: &str) {
        if let Some(fd) = self.dynamic_fd_variable_value(name) {
            self.close_persistent_input_fd(fd);
            if !self.fd_table.is_open_for_write(fd) {
                self.fd_table.close(fd);
                self.shell_state
                    .env_vars
                    .insert(fd_closed_key(fd), "1".to_string());
            }
        }
    }

    fn close_dynamic_output_fd(&mut self, name: &str) -> Result<(), ExecuteError> {
        let Some(fd) = self.dynamic_fd_variable_value(name) else {
            return Ok(());
        };

        // A dynamic fd opened with `<>` is one shell descriptor.  Closing its
        // output side with `>&-` must release the descriptor completely;
        // otherwise its still-live input side prevents Bash's lowest-free fd
        // allocation from reusing the slot. Coprocess endpoints are modeled
        // as one-sided entries, so they retain the capability-specific path.
        if self.fd_table.read_endpoint(fd).is_some() {
            self.close_persistent_fd(fd)?;
            return Ok(());
        }

        // Coprocess input/output endpoints currently share the child PID as
        // their virtual descriptor. Close only the output capability so
        // `exec {COPROC[1]}>&-` does not invalidate `COPROC[0]` as well.
        self.close_persistent_output_fd(fd)?;
        if !self.fd_table.is_open_for_read(fd) {
            self.fd_table.close(fd);
            self.shell_state
                .env_vars
                .insert(fd_closed_key(fd), "1".to_string());
        }
        Ok(())
    }

    pub(in crate::executor) fn dynamic_fd_variable_value(&self, name: &str) -> Option<u32> {
        if let Some((array_name, index)) = parse_array_numeric_subscript(name) {
            return self
                .array_element_parameter_value(&format!("{array_name}[{index}]"))
                .and_then(|value| value.parse::<u32>().ok());
        }

        let storage_name = self.resolved_variable_name(name)?;
        self.shell_state
            .env_vars
            .get(&storage_name)
            .and_then(|value| value.parse::<u32>().ok())
    }

    fn dynamic_fd_assignment_readonly(&self, name: &str) -> bool {
        let base_name = parse_array_numeric_subscript(name)
            .map(|(array_name, _)| array_name)
            .unwrap_or(name);
        let resolved = self
            .resolved_variable_name(base_name)
            .unwrap_or_else(|| base_name.to_string());
        is_marked_var(&self.shell_state.env_vars, READONLY_VARS, &resolved)
    }

    /// GNU redir.c bind_dynamic_variable -> bind_variable: a `{var}` fd
    /// assignment is a real variable binding — nameref targets resolve, an
    /// empty-cell nameref stores the fd number as its cell and is validated
    /// (`exec {r}>f` on `declare -n r` reports `` `10': not a valid
    /// identifier `` under the command name and fails), and element-form
    /// names assign through assign_array_element. Returns false when the
    /// binding was rejected.
    fn set_dynamic_fd_variable(&mut self, name: &str, fd: u32) -> bool {
        // GNU redir.c:1477 (redir_varassign): ASSIGN_DISALLOWED refuses
        // the fd bind — for an att_noassign target with only the bare
        // "cannot assign fd to variable" diagnostic (no err_readonly
        // line), after the redirection target itself was set up. The
        // funnel swallows noassign binds as success, so the verdict is
        // taken here; every caller already turns a false into that
        // diagnostic (rubash#2369).
        if self.assignment_target_is_noassign(name) {
            return false;
        }
        self.apply_shell_assignment(name, fd.to_string(), None)
    }

    /// GNU exec.def hands shell_execve an environment built from the
    /// full export list, exported functions included (variables.c
    /// make_env_array_from_var_list renders them as BASH_FUNC_*%%
    /// entries). Rubash's exec spawn arms build the child environment
    /// from env_vars alone (builtins/exec.rs apply_exported_environment
    /// walks the EXPORTED_VARS marks), and env_vars never carries the
    /// function entries — plain spawns add them per-process in
    /// apply_exported_functions_to_child — so `exec` silently dropped
    /// every exported function (rubash#1274). Materialize them for the
    /// duration of the exec attempt; the caller restores the prior
    /// state, which matters when the exec fails and the shell continues
    /// (execfail / interactive). Returns (env key, prior value, prior
    /// exported mark) triples for restore.
    fn materialize_exported_functions_for_exec(&mut self) -> Vec<(String, Option<String>, bool)> {
        let mut saved = Vec::new();
        for name in marked_env_names(&self.shell_state.env_vars, EXPORTED_FUNCTIONS) {
            let Some(body) = self.shell_state.functions.get(&name) else {
                continue;
            };
            let def_redirects = self
                .shell_state
                .function_def_infos
                .get(&name)
                .map(|info| info.def_redirects.as_slice())
                .unwrap_or(&[])
                .to_vec();
            let env_name = exported_function_env_name(&name);
            let prior_value = self.shell_state.env_vars.get(&env_name).cloned();
            let prior_marked = marked_env_names(&self.shell_state.env_vars, EXPORTED_VARS)
                .iter()
                .any(|marked| marked == &env_name);
            saved.push((env_name.clone(), prior_value, prior_marked));
            let value = exported_function_env_value(&body.commands, &def_redirects);
            self.shell_state.env_vars.insert(env_name.clone(), value);
            mark_env_name(&mut self.shell_state.env_vars, EXPORTED_VARS, &env_name);
        }
        saved
    }

    fn restore_exported_functions_after_exec(
        &mut self,
        saved: Vec<(String, Option<String>, bool)>,
    ) {
        for (env_name, prior_value, prior_marked) in saved {
            match prior_value {
                Some(value) => {
                    self.shell_state.env_vars.insert(env_name.clone(), value);
                }
                None => {
                    self.shell_state.env_vars.remove(&env_name);
                }
            }
            if !prior_marked {
                unmark_env_name(&mut self.shell_state.env_vars, EXPORTED_VARS, &env_name);
            }
        }
    }

    pub(in crate::executor) fn execute_exec_command(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<(), ExecuteError> {
        // GNU builtins/exec.def:151 exec_builtin resolves the operand with
        // search_for_command and shell_execve's it — on POSIX `env` is the
        // external coreutils binary that consumes the VAR=value prefixes and
        // execs the target. Rubash ports the external `env` as an internally
        // emulated command (external_inner.rs execute_env_command) that a
        // plain `env VAR=x cmd` always dispatches to; `exec env VAR=x cmd`
        // must resolve the same way. The PATH-search fallback instead binds
        // to whatever `env`-named file comes first in PATH — on a Windows
        // profile that is the extensionless ~/.local/bin/env POSIX shim,
        // which ignores its operands and exits 0, so the whole exec chain
        // silently no-ops (rubash#172).
        let saved = self.materialize_exported_functions_for_exec();
        let status_result = match self.execute_exec_env_command(cmd) {
            Ok(Some(status)) => {
                self.exit_code = status;
                Ok(status)
            }
            Ok(None) => match self.execute_exec(cmd) {
                Ok(status) => {
                    // rubash#2117: GNU exec.def's option-parse failure
                    // returns EX_USAGE (258 > EX_SHERRBASE), which
                    // execute_cmd.c:4886-4888 marks
                    // special_builtin_failed. The builtin layer returns
                    // the converted EX_BADUSAGE for that face, and a
                    // command operand's own exit 2 is indistinguishable
                    // by value — the layer's own parse is the
                    // discriminator (builtins/exec.rs
                    // status_is_option_parse_failure).
                    if crate::builtins::exec::status_is_option_parse_failure(
                        &cmd.words[1..],
                        status,
                    ) {
                        self.special_builtin_failed.set(true);
                    }
                    self.exit_code = status;
                    Ok(status)
                }
                Err(error) => Err(error),
            },
            Err(error) => Err(error),
        };
        let result = match status_result {
            Ok(status) => {
                // rubash#2125: the status came from a do_redirections
                // failure inside execute_exec (the `{var}` apply) —
                // the command never reached the search/execve stage
                // finish_exec_replacement adjudicates, so complete at
                // status 1 with the shell alive (see the mark's doc).
                if self.exec_do_redirections_failed.replace(false) {
                    self.exit_code = status;
                    Ok(())
                } else {
                    self.finish_exec_replacement(cmd, status)
                }
            }
            Err(error) => Err(error),
        };
        self.restore_exported_functions_after_exec(saved);
        result
    }

    /// The exit contract of `exec_builtin` (exec.def:248-260): with a
    /// command operand exec replaces the shell, so the script terminates
    /// with the command's status instead of continuing past it.
    fn finish_exec_replacement(
        &mut self,
        cmd: &CommandNode,
        status: i32,
    ) -> Result<(), ExecuteError> {
        // GNU exec.def: a failed `exec command` exits a noninteractive
        // shell (EXECUTION_FAILURE). A `{var}` word that reached argv is a
        // spaced form — an ordinary operand — while the adjacent
        // `{var}redir` form was already consumed by the parser into
        // redirect.fd_var (parse.y:5821-5843 REDIR_WORD), so it never
        // appears here.
        if crate::builtins::exec::replaces_shell(&cmd.words[1..]) {
            // GNU exec.def failed_exec: `if (subshell_environment ||
            // (interactive == 0 && no_exit_on_failed_exec == 0))
            // exit_shell (exit_value)` — a subshell always dies, a
            // noninteractive shell dies unless the execfail shopt
            // (no_exit_on_failed_exec, shopt.def) is set, and an
            // interactive shell always continues. A SUCCESSFUL exec never
            // returns (execve replaced the process), so the exemption only
            // applies to failing statuses (rubash#347: `shopt -s execfail;
            // exec /no/such/cmd` prints the diagnostic and the script keeps
            // running, $? = 127).
            let execfail =
                crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "execfail");
            let interactive = self.invocation_interactive();
            if status == 0
                || self.shell_state.subshell_depth.get() > 0
                || (!interactive && !execfail)
            {
                // rubash#1012: only the pre-reset search failure keeps the
                // EXIT trap (sh_notfound -> failed_exec -> exit_shell with
                // SIG_TRAPPED still set). A resolved command — or any slash
                // operand, which bypasses search — passed
                // reset_signal_handlers before shell_execve, so the
                // replacement unwind must not run the trap.
                if self.exec_reached_post_reset(&cmd.words[1..]) {
                    self.exec_replaced = true;
                }
                return Err(ExecuteError::ExitCode(status));
            }
        }
        Ok(())
    }

    /// Whether GNU exec_builtin would have passed reset_signal_handlers
    /// (trap.c:1480) before attempting shell_execve — i.e. the command word
    /// resolved to a non-null `command` (builtins/exec.def:151-169). A slash
    /// anywhere in the name bypasses search_for_command (always post-reset);
    /// otherwise only a successful PATH search reaches the reset. The
    /// pre-reset search failure (sh_notfound -> failed_exec -> exit_shell)
    /// keeps the EXIT trap; everything post-reset does not (rubash#1012).
    fn exec_reached_post_reset(&self, args: &[String]) -> bool {
        let Some(index) = crate::builtins::exec::command_operand_index(args) else {
            return false;
        };
        let Some(command) = args.get(index) else {
            return false;
        };
        if command.contains('/') || command.contains('\\') {
            return true;
        }
        crate::executor::path::find_user_command(command, &self.shell_state.env_vars).is_some()
    }

    /// Run `exec env ...` through rubash's internal emulation of the
    /// external `env` command. Returns None when the operand shape is not
    /// the plain `exec env ...` form (exec's own options like `-c`/`-a`
    /// keep the execve semantics of the fallback path) or when the
    /// emulation is disabled.
    fn execute_exec_env_command(&mut self, cmd: &CommandNode) -> Result<Option<i32>, ExecuteError> {
        if cmd.words.get(1).map(String::as_str) != Some("env") {
            return Ok(None);
        }
        if crate::builtins::enable::is_disabled(&self.shell_state.env_vars, "env") {
            return Ok(None);
        }
        let mut env_cmd = cmd.clone();
        env_cmd.words = cmd.words[1..].to_vec();
        self.execute_env_command(&env_cmd)?;
        Ok(Some(self.exit_code))
    }

    fn exec_has_no_command_operand_after_expansion(&self, cmd: &CommandNode) -> bool {
        if cmd.words.len() <= 1 {
            return false;
        }

        let expanded_args: Vec<String> = cmd.words[1..]
            .iter()
            .map(|word| self.expand_word(word))
            .collect();
        !crate::builtins::exec::replaces_shell(&expanded_args)
            && (cmd.redirect_out.is_some()
                || cmd.append.is_some()
                || cmd.redirect_err.is_some()
                || cmd.redirect_err_append.is_some()
                || cmd.redirect_in.is_some()
                || !cmd.redirects.is_empty())
    }
}

/// rubash#2282: the full set of descriptor slots a command's own
/// numbered redirect entries (in `redirects` and `heredoc_redirects`)
/// will bind. The applier faces that walk the list in order carry a
/// running prefix of this set (only the entries before the allocation
/// point count — GNU's one ordered walk, redir.c:237); faces that
/// apply entries only after the whole plain list (the heredoc arms)
/// count the full set. The spawn-delivery helper (fd_var_delivery_fd)
/// likewise avoids the full set when it computes the child's
/// descriptor.
pub(in crate::executor) fn command_own_numbered_slots(
    cmd: &CommandNode,
) -> std::collections::HashSet<u32> {
    let mut slots: std::collections::HashSet<u32> = cmd
        .redirects
        .iter()
        .filter_map(|redirect| redirect.fd)
        .collect();
    slots.extend(
        cmd.heredoc_redirects
            .iter()
            .filter_map(|redirect| redirect.fd),
    );
    slots
}

fn exec_has_only_redirects(cmd: &CommandNode) -> bool {
    if cmd.words.len() == 1 {
        return true;
    }

    matches!(
        cmd.words.as_slice(),
        [command, fd_word]
            if command == "exec"
                && fd_word.chars().all(|ch| ch.is_ascii_digit())
                && cmd
                    .redirects
                    .iter()
                    .any(|redirect| redirect.fd.is_some_and(|fd| fd.to_string() == *fd_word))
    )
}

/// The process descriptor backing a read endpoint, when it carries one:
/// an owned FileFd handle, a coproc pipe end, or the process standard
/// descriptor a symbolic endpoint aliases (InheritedProcessStdin → fd 0).
/// Virtual endpoints (in-memory Text, ProcSub carriers, Directory) have
/// no descriptor behind them. Used to recognize the OS descriptor a
/// closed slot leaves orphaned (close_orphaned_process_fd).
#[cfg(unix)]
fn read_endpoint_os_handle(endpoint: &FdReadEndpoint) -> Option<crate::fd::HANDLE> {
    match endpoint {
        FdReadEndpoint::File(file) => Some(file.handle),
        FdReadEndpoint::CoprocStdout { fd, .. } => Some(fd.handle),
        other => other.standard_backing().map(|(handle, _)| handle),
    }
}

/// The write-side twin of `read_endpoint_os_handle` — FileFd and coproc
/// ends expose their handle; Stdout/Stderr resolve through
/// `standard_backing` to the process descriptors they alias.
#[cfg(unix)]
fn write_endpoint_os_handle(endpoint: &FdWriteEndpoint) -> Option<crate::fd::HANDLE> {
    match endpoint {
        FdWriteEndpoint::File(file) => Some(file.handle),
        FdWriteEndpoint::CoprocStdin { fd, .. } => Some(fd.handle),
        other => other.standard_backing().map(|(handle, _)| handle),
    }
}

/// The four stdio-slot redirect arms of a compound command, ordered by
/// their position in the command's parse-order redirect list (rubash#940 —
/// the same contract prepare_brace_group_redirects follows for `{ }`,
/// rubash#826). An arm whose mirror entry cannot be found in the list (a
/// synthesized desugar) keeps its field order after every matched arm, so
/// the sort is total and stable.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CompoundStdioArm {
    Out,
    Append,
    Err,
    ErrAppend,
}

fn compound_stdio_arms_in_parse_order(command: &CommandNode) -> Vec<CompoundStdioArm> {
    let candidates = [
        (
            command
                .redirect_out
                .as_deref()
                .filter(|r| r.fd.unwrap_or(1) == 1),
            CompoundStdioArm::Out,
        ),
        (
            command.append.as_deref().filter(|r| r.fd.unwrap_or(1) == 1),
            CompoundStdioArm::Append,
        ),
        (
            command
                .redirect_err
                .as_deref()
                .filter(|r| r.fd.unwrap_or(2) == 2),
            CompoundStdioArm::Err,
        ),
        (
            command
                .redirect_err_append
                .as_deref()
                .filter(|r| r.fd.unwrap_or(2) == 2),
            CompoundStdioArm::ErrAppend,
        ),
    ];
    let fallback = command.redirects.len();
    let mut order: Vec<(usize, CompoundStdioArm)> = candidates
        .iter()
        .enumerate()
        .filter_map(|(field_index, (redirect, arm))| {
            let redirect = (*redirect)?;
            let position = command
                .redirects
                .iter()
                .position(|entry| entry == redirect)
                .unwrap_or(fallback + field_index);
            Some((position, *arm))
        })
        .collect();
    order.sort_by_key(|(position, _)| *position);
    order.into_iter().map(|(_, arm)| arm).collect()
}
