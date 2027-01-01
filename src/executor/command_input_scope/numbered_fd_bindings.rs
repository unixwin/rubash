use super::*;
use crate::executor::redirection::{dup_bad_fd_name, dup_source_fd_open};

// A later redirect can change the direction of an earlier one on the
// same descriptor. Unwind by position, including a partially bound step.
#[derive(Default)]
struct DefinitionRedirectUndo {
    inputs: Vec<SavedNumberedFd>,
    outputs: Vec<SavedOutputFd>,
    stdin: Option<crate::executor::function_calls::FunctionCallStdinBinding>,
}

impl Executor {
    /// GNU execute_cmd.c:5395,854 and redir.c:237: a stored function body
    /// has its own redirect walk. Each substitution inherits the descriptor
    /// table at its position, and its child becomes $! at that point.
    pub(in crate::executor) fn with_function_definition_redirects<T: Default>(
        &mut self,
        cmd: &CommandNode,
        body: impl FnOnce(&mut Executor) -> Result<T, ExecuteError>,
    ) -> Result<T, ExecuteError> {
        use crate::parser::RedirectKind;

        // GNU execute_function sets line_number to the body line before
        // execute_command_internal expands the list (execute_cmd.c:5351).
        if let Some(line) = self.ambient_line.get() {
            self.set_current_line_value(line);
        }
        self.clear_command_expansion_memos();
        let bad_dup = self.compound_dup_bad_fd(cmd);
        let saves = self.compound_binder_saves_for(cmd);
        let mut slots = Vec::new();
        let mut undo = Vec::with_capacity(cmd.redirects.len());
        let mut heredocs = cmd.heredoc_redirects.iter();
        let bound = (|| {
            for (_, slot, _) in &saves {
                self.save_compound_numbered_input_fd(&mut slots, *slot)?;
            }
            for (i, redirect) in cmd.redirects.iter().enumerate() {
                if let Some((_, name, cannot_dup, emfile)) =
                    bad_dup.as_ref().filter(|(index, ..)| *index == i)
                {
                    // The prefix is already live. Replaying it here would
                    // reopen targets and run substitutions a second time.
                    return self.abandon_compound_for_dup_bad_fd(
                        cmd,
                        0,
                        name,
                        *cannot_dup,
                        *emfile,
                    );
                }
                undo.push(DefinitionRedirectUndo::default());
                let step = &mut undo[i];
                self.open_compound_numbered_input_redirects_in(
                    cmd,
                    i,
                    i + 1,
                    &mut step.inputs,
                    MoveSourceSave::GnuUndoable,
                    &saves,
                )?;
                if matches!(
                    redirect.kind,
                    RedirectKind::HereDoc | RedirectKind::HereString
                ) {
                    // Only an unnumbered here-string has no parallel
                    // heredoc record. Expand its own raw word, since the
                    // command mirror holds only the last one.
                    let text = if redirect.kind == RedirectKind::HereString
                        && redirect.fd.is_none()
                        && redirect.fd_var.is_none()
                    {
                        let mut text = self.expand_here_string_mut(&redirect.target_metadata.raw);
                        text.push('\n');
                        text
                    } else {
                        let Some(doc) = heredocs.next() else { continue };
                        if redirect.fd_var.is_some() {
                            continue;
                        }
                        self.expand_heredoc_redirect_text(doc)
                    };
                    let fd = redirect.fd.unwrap_or(0);
                    self.save_compound_numbered_input_fd(&mut step.inputs, fd)?;
                    self.set_fd_input_text(fd, text, fd != 0);
                    continue;
                }
                if redirect.fd_var.is_some() {
                    continue;
                }
                if redirect.fd.unwrap_or(0) == 0
                    && matches!(redirect.kind, RedirectKind::Input | RedirectKind::ReadWrite)
                {
                    let (text, _, binding) = self.function_file_stdin(redirect)?;
                    step.stdin = binding;
                    if let Some(text) = text {
                        self.save_compound_numbered_input_fd(&mut step.inputs, 0)?;
                        self.set_fd_input_text(0, text, false);
                    }
                } else if redirect.is_output_side()
                    && crate::executor::external_setup::redirect_target_span_is_recorded(redirect)
                {
                    if let Some(source) = redirect
                        .target
                        .strip_prefix(">(")
                        .and_then(|s| s.strip_suffix(')'))
                    {
                        let fd = redirect.fd.unwrap_or(1);
                        self.save_compound_output_fd(&mut step.outputs, fd)?;
                        let writer = self.spawn_live_output_process_substitution(
                            source,
                            self.ambient_line.get(),
                            &Default::default(),
                        )?;
                        self.set_fd_output_file_from_file(
                            fd,
                            redirect.target.clone(),
                            fd >= 10,
                            writer.into(),
                        )?;
                        if matches!(
                            redirect.kind,
                            RedirectKind::CombinedOutput | RedirectKind::CombinedAppend
                        ) {
                            self.save_compound_output_fd(&mut step.outputs, 2)?;
                            self.share_fd_output_file(fd, 2, &redirect.target, false);
                        }
                        continue;
                    }
                }
                self.open_compound_output_redirects_in(
                    cmd,
                    i,
                    i + 1,
                    &mut step.outputs,
                    MoveSourceSave::GnuUndoable,
                    &[],
                )?;
            }
            Ok(true)
        })();
        // redir.c:260 emits the error on the already-bound stderr before
        // execute_cmd.c:856 undoes the prefix. Do not replay that prefix.
        let result = match bound {
            Ok(true) => body(self),
            Ok(false) => Ok(T::default()), // bad dup already diagnosed
            Err(ExecuteError::IoError(error)) => {
                let prefix = self.error_prefix();
                let message = format!("{prefix}{}\n", crate::posix_errors::message(&error));
                self.exit_code = 1;
                self.write_redirect_diagnostic_routed_with_prefix(
                    &CommandNode::new(),
                    message.as_bytes(),
                    &prefix,
                )
                .map(|()| T::default())
            }
            Err(error) => Err(error),
        };
        for step in undo.into_iter().rev() {
            self.restore_compound_output_redirects(step.outputs);
            if let Some(binding) = step.stdin {
                self.restore_function_call_fd0(binding);
            }
            self.restore_compound_numbered_input_redirects(step.inputs);
        }
        self.restore_compound_numbered_input_redirects(slots);
        result
    }

    /// rubash#1867: bind a function CALL's numbered input redirections
    /// and heredoc/herestring entries for the body's duration (GNU
    /// execute_cmd.c:5606 do_redirections over the call, undone at
    /// return). The call machinery already covers fd 0
    /// (function_call_stdin) and the outputs
    /// (with_compound_output_redirects); the numbered inputs were
    /// never opened at all, so `f 3<file` / `f 3<<<word` left the body
    /// reading a bad fd.
    pub(crate) fn with_call_numbered_input_redirects<T>(
        &mut self,
        cmd: &CommandNode,
        body: impl FnOnce(&mut Executor) -> Result<T, ExecuteError>,
    ) -> Result<T, ExecuteError> {
        let saved_numbered = self.open_compound_numbered_input_redirects(cmd)?;
        let result = self.with_loop_fd_heredocs(cmd, body);
        self.restore_compound_numbered_input_redirects(saved_numbered);
        result
    }

    /// GNU redir.c:1169-1171 (`else if (dup2 (redir_fd, redirector) < 0)
    /// return (errno)`) with redir.c:149-176 redirection_error: a dup whose
    /// source fd is not open fails EBADF, reports `<fd>: Bad file
    /// descriptor`, and ABANDONS the compound without running the body —
    /// the element's status is 1 (WSL 5.3.0 probe: `{ printf X >&2; } 2>&3
    /// 3>&1 | cat` prints the diagnostic once, the pipe stays empty,
    /// PIPESTATUS[0] = 1). The open walks themselves
    /// (open_compound_numbered_input_redirects /
    /// open_compound_output_redirects_inner → fd_table dup) cannot express
    /// the abandonment, so the callers preflight the list
    /// (`compound_dup_bad_fd`) and route the failure here. The diagnostic
    /// goes through the fd 2 binding only the redirects BEFORE the failing
    /// dup installed (`{ :; } 2>/dev/null 2>&3` is silent), because
    /// do_redirections stops at the failing step. `cannot_duplicate` is
    /// the move-undo verdict compound_dup_bad_fd computed (rubash#4028):
    /// on an RX_UNDOABLE compound walk whose move redirector was open,
    /// redir.c:1171-1175's source-close save fails first and sys_errors
    /// `redirection error: cannot duplicate fd` ahead of the
    /// `N: Bad file descriptor` line.
    ///
    /// rubash#4043: `is_undo_save_emfile` is the saturation verdict the
    /// gate's `try_fd_walk_register_saves` computed — GNU's
    /// add_undo_redirect (redir.c:1303-1315) failed every candidate slot
    /// (fdbase+1 / SHELL_FD_BASE / 0) so the save `fcntl(F_DUPFD)` ran
    /// out of descriptors; the undo save's sys_error (redir.c:1310) then
    /// prints `redirection error: cannot duplicate fd: Too many open
    /// files` and the entry's own redirection_error (redir.c:149-158)
    /// prints `<target>: Too many open files` (errno EMFILE, not EBADF).
    pub(in crate::executor) fn abandon_compound_for_dup_bad_fd<T: Default>(
        &mut self,
        cmd: &CommandNode,
        index: usize,
        name: &str,
        cannot_duplicate: bool,
        is_undo_save_emfile: bool,
    ) -> Result<T, ExecuteError> {
        let mut stderr = Vec::new();
        let prefix = self.compound_redirect_error_prefix(cmd);
        if is_undo_save_emfile {
            writeln!(
                stderr,
                "{}redirection error: cannot duplicate fd: Too many open files",
                self.script_name_prefix()
            )?;
            writeln!(stderr, "{}{name}: Too many open files", prefix)?;
        } else {
            if cannot_duplicate {
                writeln!(
                    stderr,
                    "{}redirection error: cannot duplicate fd: Bad file descriptor",
                    self.script_name_prefix()
                )?;
            }
            writeln!(stderr, "{}{name}: Bad file descriptor", prefix)?;
        }
        let mut prefix_cmd = cmd.clone();
        prefix_cmd.redirects.truncate(index);
        self.write_redirect_diagnostic_routed_with_prefix(&prefix_cmd, &stderr, &prefix)?;
        self.exit_code = 1;
        // The compound command is terminated without running: its result is
        // the default (the same shape as the stdin open failure path in
        // with_command_input_redirects_inner).
        Ok(T::default())
    }

    /// Ordered preflight of a compound's dup redirects — both sides in ONE
    /// left-to-right walk, because GNU do_redirections applies the list in
    /// order and stops at the first failing step (redir.c:255-260): the
    /// first `M>&N`/`M<&N` (or `M>&N-`/`M<&N-` move) whose source fd N is
    /// not open — judged with the same opened/closed tracking as the
    /// simple-command preflight
    /// (`command_output_redirect_fails_with_preopened` /
    /// `dup_source_fd_open`) — returns `(index, diagnostic name)`. Pure:
    /// opens nothing, dups nothing.
    ///
    /// rubash#2030 (input side): a compound-level `<&N` whose source is
    /// unbound used to dup silently (`let _ = dup_input`) and the level
    /// fell back to the ambient descriptor — `{ while read x; …; done
    /// <&3; }` read the pipeline's stdin instead of dying. GNU redir.c
    /// do_redirection_internal (case r_duplicating_input, redir.c:1179
    /// `dup2 (redir_fd, redirector) < 0 → return (errno)`) fails EBADF and
    /// redirection_error (redir.c:149-158) names the SOURCE fd — WSL 5.3
    /// probe: `done <&3` and `done 5<&3` with fd 3 closed both print
    /// `3: Bad file descriptor`, the loop never runs, status 1.
    pub(in crate::executor) fn compound_dup_bad_fd(
        &self,
        cmd: &CommandNode,
    ) -> Option<(usize, String, bool, bool)> {
        let mut opened: HashMap<u32, bool> = HashMap::new();
        // rubash#4028: whether this compound's redirect list is applied
        // with GNU's RX_UNDOABLE saves — the only walks where
        // add_undo_redirect (redir.c:1296) runs and a move's
        // source-close save can sys_error `cannot duplicate fd`
        // (redir.c:1171-1175). rubash#4046: one shared verdict with the
        // simple-command output walk — Executor::move_walk_is_undoable.
        // A `( )` subshell head's own list is the fork child's RX_ACTIVE
        // pass (execute_cmd.c:1761), a respawned async payload root
        // (faces 1/4) replays that same child face, and the commands
        // INSIDE a respawned `( ... ) &` / procsub body (faces 2/3)
        // walk undoable exactly like the parent shell
        // (execute_cmd.c:854/4268/5606).
        let undoable_walk = self.move_walk_is_undoable(cmd);
        // rubash#3991: the undo saves a fixed entry earns are real
        // descriptors in GNU's walk (see fd_walk_register_saves), so
        // a dup naming a save slot is not a bad-fd dup. Mirror the
        // walk in the shared space and fold each entry's saves into
        // `opened` as the walk passes it — deferred by one entry,
        // like the gate in reject_invalid_redirects: an entry's own
        // dup check never sees its own saves, every later entry
        // sees them all.
        let mut walk_space = crate::executor::trap_exec::FdWalkSpace::new();
        let mut walk_occupied: std::collections::HashSet<u32> = std::collections::HashSet::new();
        let mut prev_fixed: Option<(usize, &Redirect)> = None;
        for (index, redirect) in cmd.redirects.iter().enumerate() {
            if let Some((prev_index, prev)) = prev_fixed.take() {
                let saves = if undoable_walk {
                    let Some(saves) =
                        self.try_fd_walk_register_saves(&mut walk_space, prev, &walk_occupied)
                    else {
                        let prev_target = self.expand_redirect_target(prev);
                        let err_name = self.undo_save_error_target_name(prev, &prev_target);
                        return Some((prev_index, err_name, false, true));
                    };
                    saves
                } else {
                    self.fd_walk_register_saves(&mut walk_space, prev, &walk_occupied)
                };
                for (slot, _source) in saves {
                    walk_occupied.insert(slot);
                    opened.insert(slot, true);
                }
                self.fd_walk_record_fixed_entry(&mut walk_space, prev);
            }
            if redirect.fd_var.is_some() {
                continue;
            }
            if let Some(fd) = redirect.fd {
                walk_occupied.insert(fd);
            }
            prev_fixed = Some((index, redirect));
            let fd = match redirect.kind {
                crate::parser::RedirectKind::Output
                | crate::parser::RedirectKind::Append
                | crate::parser::RedirectKind::ClobberOutput
                | crate::parser::RedirectKind::DuplicateOutput
                | crate::parser::RedirectKind::CloseOutput => redirect.fd.unwrap_or(1),
                crate::parser::RedirectKind::CombinedOutput
                | crate::parser::RedirectKind::CombinedAppend => 1,
                crate::parser::RedirectKind::Input
                | crate::parser::RedirectKind::ReadWrite
                | crate::parser::RedirectKind::DuplicateInput
                | crate::parser::RedirectKind::CloseInput
                | crate::parser::RedirectKind::HereDoc
                | crate::parser::RedirectKind::HereString => redirect.fd.unwrap_or(0),
                crate::parser::RedirectKind::Unknown => continue,
            };
            let target = self.expand_redirect_target(redirect);
            match redirect.kind {
                crate::parser::RedirectKind::CloseOutput
                | crate::parser::RedirectKind::CloseInput => {
                    opened.insert(fd, false);
                }
                crate::parser::RedirectKind::DuplicateInput
                | crate::parser::RedirectKind::DuplicateOutput => {
                    if is_closed_redirect_target(&target) {
                        opened.insert(fd, false);
                        continue;
                    }
                    // The raw word keeps its trailing dash:
                    // dup_bad_fd_name reads move-ness off it
                    // (make_cmd.c:704-716), the same signal the
                    // simple-command gate uses — and so does the
                    // move verdict here: a dash the expansion alone
                    // produced is not a move.
                    let raw_word = redirect.target_metadata.raw.trim_start_matches('&');
                    if let Some((source_fd, expanded_move)) = redirect_target_fd_and_move(&target) {
                        let move_source = expanded_move && raw_word.ends_with('-');
                        // Self-dup/self-move is a no-op that succeeds even
                        // for a closed fd (redir.c `redir_fd !=
                        // redirector` guard; rubash#1236) and leaves the
                        // opened bookkeeping unchanged.
                        if source_fd == fd {
                            continue;
                        }
                        if !dup_source_fd_open(&self.fd_table, source_fd, &opened) {
                            // redir.c:1171-1175: the move's source-close
                            // undo save — whose failed fcntl prints
                            // `cannot duplicate fd` — runs only on an
                            // RX_UNDOABLE walk whose redirector is open
                            // at this position.
                            let cannot_duplicate = move_source
                                && undoable_walk
                                && dup_source_fd_open(&self.fd_table, fd, &opened);
                            return Some((
                                index,
                                dup_bad_fd_name(raw_word, fd, source_fd),
                                cannot_duplicate,
                                false,
                            ));
                        }
                        let open = dup_source_fd_open(&self.fd_table, source_fd, &opened);
                        opened.insert(fd, open);
                        continue;
                    }
                    // `>&word` / `1>&word` (r_err_and_out) opens the word —
                    // the open walk reports its failures.
                    opened.insert(fd, true);
                }
                crate::parser::RedirectKind::CombinedOutput
                | crate::parser::RedirectKind::CombinedAppend => {
                    opened.insert(1, true);
                    opened.insert(2, true);
                }
                // Output | Append | ClobberOutput: a file open binds its
                // redirector; an fd-alias name (/dev/fd/N) dups the alias.
                // Input | ReadWrite | HereDoc | HereString: the same — a
                // file/alias open or staged stdin-body text binds the
                // redirector (the open walk reports its own failures), so
                // it counts as open for a later dup's source check.
                _ => {
                    if is_closed_redirect_target(&target) {
                        opened.insert(fd, false);
                    } else if let Some(source) =
                        crate::executor::execution_misc::dev_stdio_redirect_fd(&target)
                    {
                        let open = dup_source_fd_open(&self.fd_table, source, &opened);
                        opened.insert(fd, open);
                    } else {
                        opened.insert(fd, true);
                    }
                }
            }
        }
        if undoable_walk {
            if let Some((prev_index, prev)) = prev_fixed.take() {
                if self
                    .try_fd_walk_register_saves(&mut walk_space, prev, &walk_occupied)
                    .is_none()
                {
                    let prev_target = self.expand_redirect_target(prev);
                    let err_name = self.undo_save_error_target_name(prev, &prev_target);
                    return Some((prev_index, err_name, false, true));
                }
            }
        }
        None
    }
}
