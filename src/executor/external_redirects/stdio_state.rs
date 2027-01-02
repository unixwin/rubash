use super::*;

impl Executor {
    /// rubash#3875: duplicate-handle clone of a preopened map (see
    /// the planner handoff in apply_external_redirects) — None when
    /// any handle cannot be duplicated, so the caller falls back
    /// to lending the planner the original map.
    pub(super) fn clone_preopened_map(
        &self,
        map: &std::collections::HashMap<usize, std::rc::Rc<crate::executor::fd_table::FileFd>>,
    ) -> Option<std::collections::HashMap<usize, std::rc::Rc<crate::executor::fd_table::FileFd>>>
    {
        let mut clone = std::collections::HashMap::with_capacity(map.len());
        for (position, file_fd) in map {
            let file = file_fd.duplicate_redirect_file().ok()?;
            clone.insert(
                *position,
                crate::executor::fd_table::FileFd::from_redirect_file(file, file_fd.path.clone()),
            );
        }
        Some(clone)
    }

    /// rubash#3875: adopt the preflight gate's open for the entry at
    /// `position` as a stdio File — a dup of the gate's handle, so
    /// the child shares the gate's ONE open file description (GNU's
    /// fork+dup2 shape) instead of re-opening the path. None when
    /// the gate recorded no open for the position (the caller's
    /// by-path open is then the entry's one open).
    pub(super) fn take_preopened_stdio_file(
        &self,
        preopened: &mut Option<
            &mut std::collections::HashMap<usize, std::rc::Rc<crate::executor::fd_table::FileFd>>,
        >,
        position: usize,
    ) -> Option<crate::fd::RedirectFile> {
        // rubash#4719: borrow rather than remove so a later in-list numbered
        // dup (`>out.txt 3>&1`) can share this exact opened description.
        let file_fd = preopened.as_deref()?.get(&position)?;
        file_fd.duplicate_redirect_file().ok()
    }

    /// GNU redir.c r_close_this: `>&-` / `2>&-` (RedirectKind::CloseOutput,
    /// which also covers `>&N-`-with-N-closed via the parser's kind
    /// classification) leaves fd 1/2 CLOSED in the child, and an ambient
    /// fd-table close (`exec >&-`) has the same effect. True when either
    /// std fd of this command resolves closed.
    pub(super) fn external_output_fds_closed(&self, cmd: &CommandNode) -> bool {
        (1..=2).any(|fd| self.fd_table.has_entry(fd) && !self.fd_table.is_open_for_write(fd))
            || cmd.redirects.iter().any(|redirect| {
                // rubash#2522: a `{var}` entry has no static redirector
                // (`fd` is None; the name lives in `fd_var`), so it must
                // never fall into the defaulted-fd arm below, which
                // reads None as fd 1. varfd_close_hits_stdio judges
                // those entries by the descriptor the variable names.
                redirect.fd_var.is_none()
                    && redirect.fd.is_none_or(|fd| fd <= 2)
                    && matches!(redirect.kind, crate::parser::RedirectKind::CloseOutput)
            })
            || self.varfd_close_hits_stdio(cmd)
    }

    /// rubash#2522: whether the recorded `{var}` close at `position`
    /// in `cmd`'s list is an output-side close — its owning entry is
    /// a `{var}>&-` close or the move source of a `{var}>&N-` dup.
    pub(super) fn varfd_close_record_is_output_close(
        &self,
        cmd: &CommandNode,
        position: usize,
    ) -> bool {
        cmd.redirects.get(position).is_some_and(|entry| {
            matches!(
                entry.kind,
                crate::parser::RedirectKind::CloseOutput
                    | crate::parser::RedirectKind::DuplicateOutput
            )
        })
    }

    /// rubash#2522: whether any `{var}` output close in this
    /// command's list closes fd 1 or 2. GNU's walk closes the
    /// descriptor the variable's value names (do_redirection_internal,
    /// case r_close_this, redir.c:1239; the REDIR_VARASSIGN arm
    /// resolves `redirector = redir_varvalue(redirect)`,
    /// redir.c:1244), never a defaulted fd 1. The dynamic-fd applier
    /// records exactly those descriptors in fd_var_pending_closes
    /// (generation-guarded, the same records the redirect gate
    /// folds); where the spawn delivery has already consumed the
    /// records — the post-wait routing caller — the variable's
    /// current value is the same resolution the applier performed
    /// (dynamic_fd_variable_value).
    pub(super) fn varfd_close_hits_stdio(&self, cmd: &CommandNode) -> bool {
        if self.fd_var_pending_close_generation == self.fd_var_close_generation
            && self.fd_var_pending_closes.iter().any(|&(position, fd)| {
                fd <= 2 && self.varfd_close_record_is_output_close(cmd, position)
            })
        {
            return true;
        }
        cmd.redirects.iter().any(|redirect| {
            let Some(name) = redirect.fd_var.as_deref() else {
                return false;
            };
            matches!(redirect.kind, crate::parser::RedirectKind::CloseOutput)
                && self
                    .dynamic_fd_variable_value(name)
                    .is_some_and(|fd| fd <= 2)
        })
    }

    /// rubash#2522: whether the dup spelling `target` on std fd
    /// `fd` of this command duplicates a descriptor this command's
    /// own list binds before the dup's position. GNU's walk
    /// resolves the source AT the dup's position (redir.c:237
    /// do_redirections); the legacy stdio arms below resolve dup
    /// sources against the AMBIENT fd table only, so a list-bound
    /// source must take the piped drain, whose post-wait routing
    /// walk resolves the binding positionally — the division of
    /// labor the stdio planner's own decline names (rubash#2329:
    /// a list-bound spelling "declines to the legacy route, whose
    /// walks resolve the binding positionally"). Without this, the
    /// arm dup'd the ambient descriptor (`9>seed` in the parent
    /// beat the list's own `9>o1.txt` for a `2>&9`).
    pub(super) fn dup_source_bound_by_own_list(
        &self,
        cmd: &CommandNode,
        fd: u32,
        target: &str,
    ) -> bool {
        let Some((source, _)) = redirect_target_fd_and_move(target) else {
            return false;
        };
        // Self-dup is a no-op (redir.c redir_fd != redirector
        // guard; rubash#1236) and needs no drain.
        if source == fd {
            return false;
        }
        let position = cmd
            .redirects
            .iter()
            .rposition(|entry| {
                entry.fd_var.is_none()
                    && matches!(entry.kind, crate::parser::RedirectKind::DuplicateOutput)
                    && entry.fd.unwrap_or(1) == fd
                    && self.expand_redirect_target(entry) == target
            })
            .unwrap_or(cmd.redirects.len());
        !matches!(
            self.in_list_binding(cmd, position, source),
            crate::executor::external_setup::InListBinding::NotBound
        )
    }

    /// rubash#2522: fold this command's recorded `{var}` output
    /// closes with list position < `before` into `state`, in walk
    /// order (the positional fold the redirect gate performs,
    /// redirection.rs). `folded` counts the records consumed so far;
    /// the generation stamp confines the fold to this command's
    /// applier run.
    pub(super) fn fold_varfd_output_closes(
        &self,
        cmd: &CommandNode,
        state: &mut std::collections::HashMap<u32, bool>,
        folded: &mut usize,
        before: usize,
    ) {
        if self.fd_var_pending_close_generation != self.fd_var_close_generation {
            return;
        }
        while *folded < self.fd_var_pending_closes.len()
            && self.fd_var_pending_closes[*folded].0 < before
        {
            let (position, closed_fd) = self.fd_var_pending_closes[*folded];
            if self.varfd_close_record_is_output_close(cmd, position) {
                state.insert(closed_fd, true);
            }
            *folded += 1;
        }
    }

    /// Final closed state of fd 1/2 for `cmd`: the ambient fd-table
    /// state walked through the command's own redirects in order (GNU
    /// do_redirections applies them left to right and only the final
    /// binding reaches the child — a `>&-` an earlier `>file` reopens
    /// is not closed, and vice versa). Only the open/closed bit is
    /// tracked per fd; handle identity stays with the ordered routes.
    pub(super) fn external_final_closed_stdio(&self, cmd: &CommandNode) -> (bool, bool) {
        use crate::parser::RedirectKind;
        let mut state: std::collections::HashMap<u32, bool> = std::collections::HashMap::from([
            (
                1,
                self.fd_table.has_entry(1) && !self.fd_table.is_open_for_write(1),
            ),
            (
                2,
                self.fd_table.has_entry(2) && !self.fd_table.is_open_for_write(2),
            ),
        ]);
        // rubash#2522: `{var}` entries are skipped by the static
        // walk: a `{var}` bind allocates a fresh descriptor (never
        // fd 1/2), and a `{var}` close's effect is its recorded
        // (position, descriptor) pair, folded in at its list
        // position. Reading the entry's missing static fd as the
        // defaulted fd 1 (the pre-fix walk) marked fd 1 closed for
        // EVERY `{var}>&-` and let a `{var}>file` bind reopen it.
        let mut folded_closes = 0usize;
        for (index, redirect) in cmd.redirects.iter().enumerate() {
            self.fold_varfd_output_closes(cmd, &mut state, &mut folded_closes, index);
            if redirect.fd_var.is_some() {
                continue;
            }
            let fd = redirect.fd.unwrap_or(1);
            match redirect.kind {
                RedirectKind::CloseOutput => {
                    state.insert(fd, true);
                }
                RedirectKind::Output | RedirectKind::Append | RedirectKind::ClobberOutput => {
                    state.insert(fd, is_closed_redirect_target(&redirect.target));
                }
                RedirectKind::DuplicateOutput => {
                    if is_closed_redirect_target(&redirect.target) {
                        state.insert(fd, true);
                    } else if let Some((source, move_source)) =
                        redirect_target_fd_and_move(&redirect.target)
                    {
                        let source_closed = state.get(&source).copied().unwrap_or(false);
                        state.insert(fd, source_closed);
                        if move_source && source != fd {
                            state.insert(source, true);
                        }
                    } else {
                        // `>&word` opens the word: the fd ends open.
                        state.insert(fd, false);
                    }
                }
                _ => {}
            }
        }
        self.fold_varfd_output_closes(cmd, &mut state, &mut folded_closes, usize::MAX);
        (
            state.get(&1).copied().unwrap_or(false),
            state.get(&2).copied().unwrap_or(false),
        )
    }

    /// Does this external command's spawn need the parent to drain piped
    /// streams and route the bytes after exit? Only for shapes the stdio
    /// planner declined AND that carry an active capture (a child writing
    // the real stdout would leak past the capture, unixwin/niubash#93), a
    /// stream one of the per-fd fallback branches piped
    /// (external_stdio_piped_fallback), or a closed fd 1/2 whose write
    /// failure must be reported. A command the stdio plan owns never gets
    /// here (external_stdio_outcome is Some).
    pub(in crate::executor) fn external_needs_fd_copy_capture(&self, cmd: &CommandNode) -> bool {
        if self.external_stdio_outcome.is_some() {
            return false;
        }
        self.stdout_capture.is_some()
            || crate::executor::shell_options::stdout_capture_active()
            || self.external_stdio_piped_fallback
            || self.external_output_fds_closed(cmd)
    }

    /// Routes the drained stream pair of a piped-fallback external child.
    /// Every piped shape routes through the command's ordered redirect
    /// state (route_builtin_buffered_output / apply_ordered_output_
    /// redirects) so the bytes land where the command's `>&N` dups point —
    /// the fd table's live bindings — with the plain fd-1/fd-2 defaults
    /// only when the walk declines. The routing runs in foreign-drain
    /// mode: bytes bound for a closed target are discarded silently,
    /// because in GNU the child's write to that closed fd failed inside
    /// the child and the shell reports nothing (rubash#2378) — the
    /// sh_chkwrite `write error` verdict belongs to builtins, whose own
    /// buffered route keeps it.
    pub(in crate::executor) fn write_external_captured_streams(
        &mut self,
        cmd: &CommandNode,
        stdout: &[u8],
        stderr: &[u8],
    ) -> Result<(), ExecuteError> {
        if self.external_output_fds_closed(cmd) {
            let _ =
                self.route_builtin_buffered_output_resolve_only_numbered(cmd, stdout, stderr)?;
            return Ok(());
        }
        // rubash#370: the piped-fallback bytes belong wherever the command's
        // redirects point, NOT at fd 1/2's ambient aliases. GNU forks the
        // child with descriptors already dup2'd (redir.c:1170), so a
        // `cmd >&3` after `exec 3>&2` writes through fd 3's stderr object;
        // draining to write_default_stdout instead landed them on the real
        // stdout (the fd-1 alias). Route through the same ordered redirect
        // walk the builtin flush uses (apply_ordered_output_redirects
        // resolves `>&N` against the live fd table); when the walk declines
        // (no output redirects) the previous default routing stands. This
        // restores the drain contract ba69f0d9's deleted ordered-replay
        // family carried (its write_ordered_command_output call site).
        // The walk runs in resolve-only-numbered mode: the child held
        // real descriptors for its numbered bindings, so re-opening a
        // numbered target here would truncate what it wrote
        // (rubash#2368).
        if self.route_builtin_buffered_output_resolve_only_numbered(cmd, stdout, stderr)? {
            return Ok(());
        }
        if !stdout.is_empty() {
            self.write_default_stdout(stdout)?;
        }
        if !stderr.is_empty() {
            self.write_default_stderr(stderr)?;
        }
        Ok(())
    }
}
