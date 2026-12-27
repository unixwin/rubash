use super::super::super::*;

impl Executor {
    pub(in crate::executor) fn apply_no_output_builtin_redirects(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<(), ExecuteError> {
        self.apply_no_output_builtin_redirects_with_status(cmd)
            .map(|_| ())
    }

    // clippy::if_same_then_else: the redirect dispatch chain uses
    // deliberately empty no-op arms (an fd_var carrier or a closed target
    // simply consume the redirect without writing).
    #[allow(clippy::if_same_then_else)]
    pub(in crate::executor) fn apply_no_output_builtin_redirects_with_status(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<bool, ExecuteError> {
        // `{var}` redirects (fd_var) are applied once per command by
        // Executor::apply_dynamic_fd_var_redirects — for simple commands at
        // the execute_command dispatch point (GNU redir.c do_redirections →
        // redir_varassign); the conditional and empty-words paths invoke it
        // before calling here. This helper only sees commands whose fd_var
        // redirects are already applied, so it must not re-apply them.
        //
        // GNU redir.c do_redirections (redir.c:260
        // do_redirection_internal) performs every redirect of a simple
        // command before the body runs, but the mirror fields below only
        // carry fds 0/1/2 — the fd>=3 entries in cmd.redirects never got
        // their open (rubash#1665: `true 3>f` created nothing and a bad
        // target failed silently). Run the same open walk the read /
        // external-file paths use, FIRST, so list order decides which
        // failure is fatal: an earlier entry's side effect stands and a
        // later entry is never opened. The walk's opens of the fd 0/1/2
        // entries are NOT repeated by the mirror code below when the
        // walk really opened the plain file (rubash#3828): the walk's
        // open IS the entry's one open, and a second open of a target
        // created without owner-write fails EACCES although the single
        // open succeeds — so the mirror skips its own open at every
        // recorded position and only re-opens the entries the walk
        // did not open (FIFO/net classes, whose mirror open
        // is the single pairing open; input entries, whose mirror
        // probe may resolve a different in-list binding). Redirect
        // targets are memoized per command, so no expansion runs
        // twice. The error is already path_error-shaped, so it joins
        // the IoError channel the mirror failures use and every caller
        // renders and marks it exactly like an fd 0/1/2 failure.
        let mut opened_positions = std::collections::HashSet::new();
        if let Some(error) =
            self.redirect_setup_open_error(cmd, None, Some(&mut opened_positions), false)?
        {
            return Err(ExecuteError::IoError(error));
        }
        let redirect_failed = false;

        if let Some(redirect) = &cmd.redirect_in {
            let target = self.expand_redirect_target(redirect);
            // subst.c:12663-12668 failglob: the diagnostic already
            // printed at the expansion; the null-command redirect pass
            // must not open the failed target either.
            if self.redirect_failglob_aborted() {
                return Err(ExecuteError::ExpansionFailure(1));
            }
            if redirect.fd_var.is_some() {
            } else if is_closed_redirect_target(&target) {
            } else if let Some(source_fd) = dup_spelling_source_fd(&target) {
                // `<&N`, the move form `<&N-` (make_cmd.c:704-718): the
                // builtin keeps reading its current stdin channel — the
                // dup is a no-op for the virtual input model, and the
                // reject_invalid_redirects gate already validated fd N is
                // open (redir.c:1115 dup2 EBADF). GNU r_duplicating_input
                // (redir.c:1152-1160) still runs the dup2 and fails EBADF
                // when fd N is closed, so a closed or untracked source must
                // fail the builtin with `N: Bad file descriptor' instead of
                // silently succeeding (modernish BUG_SCLOSEDFD probe
                // `command : <&8' — rubash#258). An fd-alias PATH spelling
                // (/dev/fd/N, /dev/stdin, /proc/self/fd/N) is NOT a dup
                // spelling: GNU opens it (redir_open), so it falls through
                // to the classified probes below, whose closed-alias answer
                // is the open's ENOENT (rubash#1963).
                self.validate_builtin_dup_source(
                    cmd,
                    self.redirect_list_position(cmd, redirect),
                    source_fd,
                )?;
            } else if redirect.append {
                // `<> word` on fd 0: the classified probe performs the
                // one O_RDWR open — registry classes first (net /
                // fd alias / synthetic /proc by write class), plain
                // files through the same raw open as before
                // (rubash#1935/#1963/#1964) — with the same
                // path_error shaping. Skipped when the walk above
                // already opened this plain-file position (rubash#3828).
                // rubash#3798: skipped too when the target is net and
                // the funnel's bind already connected it (fd 0 is in
                // dispatch_net_bound_fds) — the bind performed this
                // entry's one open (GNU redir.c do_redirections opens
                // each entry once, r_input_output included), and the
                // probe's classified open would connect a SECOND
                // socket and drop it (the #1950 hazard the input
                // probe already avoids). A refused connect was
                // already adjudicated by the bind, so skipping loses
                // no failure verdict.
                if !opened_positions.contains(&self.redirect_list_position(cmd, redirect))
                    && !(crate::special_paths::is_net_redirect_target(&target)
                        && self.dispatch_net_bound_fds.contains(&0))
                {
                    self.probe_input_redirect_readwrite(&target)
                        .map_err(|e| crate::posix_errors::path_error(&target, e))?;
                }
            } else if !self
                .input_open_already_probed(self.redirect_list_position(cmd, redirect), &target)
            {
                // rubash#2329: positional — a spelling target's
                // source may be bound by this command's own list.
                self.probe_input_redirect_positional(cmd, redirect, &target)?;
            }
        }

        if let Some(redirect) = &cmd.redirect_out {
            let target = self.expand_redirect_target(redirect);
            // subst.c:12663-12668 failglob: the diagnostic already
            // printed at the expansion; the null-command redirect pass
            // must not open the failed target either.
            if self.redirect_failglob_aborted() {
                return Err(ExecuteError::ExpansionFailure(1));
            }
            if redirect.fd_var.is_some() {
            } else if is_closed_redirect_target(&target) {
            } else if let Some(source_fd) = dup_spelling_source_fd(&target) {
                // `>&N` / `>&N-` dup (and move) forms: validated by the
                // reject_invalid_redirects gate; nothing to open here. GNU
                // redir.c:1152-1160 dup2 EBADF — closed source fails with
                // `N: Bad file descriptor' (rubash#258 SCLOSEDFD). An
                // fd-alias PATH spelling is an open, not a dup: it falls
                // through to create_redirect_output, whose registry arm
                // answers a closed alias with the open's ENOENT
                // (rubash#1963).
                self.validate_builtin_dup_source(
                    cmd,
                    self.redirect_list_position(cmd, redirect),
                    source_fd,
                )?;
            } else if redirect.fd.unwrap_or(1) == 1 && target.starts_with('&') {
                // GNU redir.c:832-838: >&WORD with a non-numeric WORD and
                // redirector 1 translates to r_err_and_out (>&file ==
                // >file 2>&1) - open WORD for output instead of treating
                // it as an unusable dup source.
                let path = target.strip_prefix('&').unwrap_or(&target);
                self.create_redirect_output_for(Some(redirect), path, redirect.clobber)?;
            } else {
                // Skipped when the walk above already opened this
                // plain-file position (rubash#3828), or when an
                // earlier walk of this command probed an inert class
                // whose mirror create is a discarded stand-in
                // (rubash#4325).
                let position = self.redirect_list_position(cmd, redirect);
                if !opened_positions.contains(&position)
                    && self.redirect_probe_verdict(position, &target)
                        != Some(RedirectProbeVerdict::ProbedInert)
                {
                    self.create_redirect_output_for(Some(redirect), &target, redirect.clobber)?;
                }
            }
        }

        if let Some(redirect) = &cmd.append {
            let target = self.expand_redirect_target(redirect);
            // subst.c:12663-12668 failglob: the diagnostic already
            // printed at the expansion; the null-command redirect pass
            // must not open the failed target either.
            if self.redirect_failglob_aborted() {
                return Err(ExecuteError::ExpansionFailure(1));
            }
            if redirect.fd_var.is_some() {
            } else if !is_closed_redirect_target(&target) && redirect_target_fd(&target).is_none() {
                // GNU redir.c redirection_error (redir.c:149-176) carries the
                // failed open's target word in the diagnostic
                // (`$FIX/b: No such file or directory`) — the append open's
                // error needs the same path_error shaping as the truncating
                // open, or the renderer's message-only text drops the word
                // (issue #518 background/append repro). The open itself
                // classifies through the registry (rubash#1964). Skipped
                // when the walk above already opened this plain-file
                // position (rubash#3828), or when an earlier walk of
                // this command probed an inert class (rubash#4325).
                let position = self.redirect_list_position(cmd, redirect);
                if !opened_positions.contains(&position)
                    && self.redirect_probe_verdict(position, &target)
                        != Some(RedirectProbeVerdict::ProbedInert)
                {
                    self.open_append_target_for(Some(redirect), &target)
                        .map_err(|e| crate::posix_errors::path_error(&target, e))?;
                }
            }
        }

        if let Some(redirect) = &cmd.redirect_err {
            let target = self.expand_redirect_target(redirect);
            // subst.c:12663-12668 failglob: the diagnostic already
            // printed at the expansion; the null-command redirect pass
            // must not open the failed target either.
            if self.redirect_failglob_aborted() {
                return Err(ExecuteError::ExpansionFailure(1));
            }
            if redirect.fd_var.is_some() {
            } else if !is_closed_redirect_target(&target)
                && !is_null_device(&target)
                && redirect_target_fd(&target).is_none()
            {
                // Skipped when the walk above already opened this
                // plain-file position (rubash#3828), or when an
                // earlier walk of this command probed an inert class
                // (rubash#4325).
                let position = self.redirect_list_position(cmd, redirect);
                if !opened_positions.contains(&position)
                    && self.redirect_probe_verdict(position, &target)
                        != Some(RedirectProbeVerdict::ProbedInert)
                {
                    self.create_redirect_output_for(Some(redirect), &target, redirect.clobber)?;
                }
            }
        }

        if let Some(redirect) = &cmd.redirect_err_append {
            let target = self.expand_redirect_target(redirect);
            // subst.c:12663-12668 failglob: the diagnostic already
            // printed at the expansion; the null-command redirect pass
            // must not open the failed target either.
            if self.redirect_failglob_aborted() {
                return Err(ExecuteError::ExpansionFailure(1));
            }
            if redirect.fd_var.is_some() {
            } else if !is_closed_redirect_target(&target) && redirect_target_fd(&target).is_none() {
                // Classified append open (rubash#1964), same
                // path_error shaping as the fd-1 arm above. Skipped
                // when the walk above already opened this plain-file
                // position (rubash#3828), or when an earlier walk of
                // this command probed an inert class (rubash#4325).
                let position = self.redirect_list_position(cmd, redirect);
                if !opened_positions.contains(&position)
                    && self.redirect_probe_verdict(position, &target)
                        != Some(RedirectProbeVerdict::ProbedInert)
                {
                    self.open_append_target_for(Some(redirect), &target)
                        .map_err(|e| crate::posix_errors::path_error(&target, e))?;
                }
            }
        }

        // rubash#1687: numbered redirects (`3>file`, `3<file`, `3>&1`)
        // live only in the ordered `cmd.redirects` list — the structured
        // fields above mirror just fds 0-2 (parser redirect_assign.rs).
        // GNU performs every redirection on the command node
        // (redir.c do_redirections), so a no-output builtin must still
        // create/truncate/validate its numbered targets even though it
        // writes nothing itself: `builtin 3>f` and `: 3>f` create f, a
        // bad target fails the builtin with status 1, and a dup from a
        // closed fd fails EBADF. `{var}` redirects were applied by
        // apply_dynamic_fd_var_redirects before this helper (see the
        // note at the top) and are skipped, as are close/heredoc forms
        // with no open to perform.
        for (index, redirect) in cmd.redirects.iter().enumerate() {
            if redirect.fd_var.is_some() {
                continue;
            }
            let Some(fd) = redirect.fd else {
                continue;
            };
            if fd < 3 {
                continue;
            }
            let target = self.expand_redirect_target(redirect);
            if self.redirect_failglob_aborted() {
                return Err(ExecuteError::ExpansionFailure(1));
            }
            match redirect.kind {
                crate::parser::RedirectKind::Output
                | crate::parser::RedirectKind::ClobberOutput
                | crate::parser::RedirectKind::CombinedOutput
                | crate::parser::RedirectKind::CombinedAppend => {
                    if is_closed_redirect_target(&target) {
                    } else if let Some(source_fd) = dup_spelling_source_fd(&target) {
                        self.validate_builtin_dup_source(cmd, index, source_fd)?;
                    } else if !target.starts_with("<(") && !target.starts_with(">(") {
                        // Skipped when the walk above already opened
                        // this plain-file position (rubash#3828), or
                        // when an earlier walk of this command probed
                        // an inert class (rubash#4325).
                        if !opened_positions.contains(&index)
                            && self.redirect_probe_verdict(index, &target)
                                != Some(RedirectProbeVerdict::ProbedInert)
                        {
                            self.create_redirect_output_for(
                                Some(redirect),
                                &target,
                                redirect.clobber,
                            )?;
                        }
                    }
                }
                crate::parser::RedirectKind::Append => {
                    if !is_closed_redirect_target(&target)
                        && redirect_target_fd(&target).is_none()
                        && !target.starts_with("<(")
                        && !target.starts_with(">(")
                    {
                        // Classified append open (rubash#1964); the
                        // session_path anchoring the fd-1 arm always
                        // had applies here too — the previous raw
                        // fallback opened against the process cwd.
                        // Skipped when the walk above already opened
                        // this plain-file position (rubash#3828), or
                        // when an earlier walk of this command probed
                        // an inert class (rubash#4325).
                        if !opened_positions.contains(&index)
                            && self.redirect_probe_verdict(index, &target)
                                != Some(RedirectProbeVerdict::ProbedInert)
                        {
                            self.open_append_target_for(Some(redirect), &target)
                                .map_err(|e| crate::posix_errors::path_error(&target, e))?;
                        }
                    }
                }
                crate::parser::RedirectKind::Input => {
                    if is_closed_redirect_target(&target) {
                    } else if let Some(source_fd) = dup_spelling_source_fd(&target) {
                        self.validate_builtin_dup_source(cmd, index, source_fd)?;
                    } else if !target.starts_with("<(")
                        && !target.starts_with(">(")
                        && !self.input_open_already_probed(index, &target)
                    {
                        // rubash#2329: positional — see
                        // probe_input_redirect_positional.
                        self.probe_input_redirect_positional(cmd, redirect, &target)?;
                    }
                }
                crate::parser::RedirectKind::ReadWrite => {
                    if !is_closed_redirect_target(&target)
                        && (redirect_target_fd(&target).is_none()
                            || crate::special_paths::fd_alias_target(&target).is_some())
                        && !target.starts_with("<(")
                        && !target.starts_with(">(")
                    {
                        // The classified probe performs the one
                        // O_RDWR open — fd-alias spellings included (a
                        // closed alias fails ENOENT here instead of
                        // being skipped silently) and synthetic /proc
                        // entries by their write class
                        // (rubash#1935/#1963). `&N` dup spellings stay
                        // excluded: they name no file to open.
                        // Skipped when the walk above already opened
                        // this plain-file position (rubash#3828).
                        // rubash#3798: skipped too when the target is
                        // net and the funnel's bind already connected
                        // it (this fd is in dispatch_net_bound_fds) —
                        // the bind performed this entry's one open
                        // (GNU redir.c do_redirections opens each
                        // entry once, r_input_output included), and
                        // the probe's classified open would connect a
                        // SECOND socket and drop it (the #1950 hazard
                        // the input probe already avoids). A refused
                        // connect was already adjudicated by the bind,
                        // so skipping loses no failure verdict.
                        if !opened_positions.contains(&index)
                            && !(crate::special_paths::is_net_redirect_target(&target)
                                && self.dispatch_net_bound_fds.contains(&fd))
                        {
                            self.probe_input_redirect_readwrite(&target)
                                .map_err(|e| crate::posix_errors::path_error(&target, e))?;
                        }
                    }
                }
                crate::parser::RedirectKind::DuplicateInput
                | crate::parser::RedirectKind::DuplicateOutput => {
                    if let Some((source_fd, _)) = redirect_target_fd_and_move(&target) {
                        self.validate_builtin_dup_source(cmd, index, source_fd)?;
                    }
                }
                _ => {}
            }
        }

        Ok(redirect_failed)
    }

    /// GNU redir.c: execute_cond_command applies the compound command's
    /// redirections to the real descriptors for the duration of the test
    /// and restores them afterwards (do_redirections/undo_redirections).
    /// fd 1 and fd 2 are the only descriptors `[[ ]]` can write; bind
    /// them in redirect order so `[[ ]] 2>f` captures the command's own
    /// diagnostics (invalid regex, syntax errors) and `2>&1`/`>&file`
    /// interact correctly with a following `>file`. File creation and
    /// validation already ran in apply_no_output_builtin_redirects; here
    /// each target becomes an fd-table endpoint.
    pub(in crate::executor) fn bind_conditional_stdio_redirects(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<(), ExecuteError> {
        use crate::parser::RedirectKind;
        for redirect in &cmd.redirects {
            if redirect.fd_var.is_some() {
                continue;
            }
            let fd = redirect.fd.unwrap_or(match redirect.kind {
                RedirectKind::Input
                | RedirectKind::ReadWrite
                | RedirectKind::DuplicateInput
                | RedirectKind::CloseInput
                | RedirectKind::HereDoc
                | RedirectKind::HereString => 0,
                _ => 1,
            });
            if fd != 1 && fd != 2 {
                continue;
            }
            let target = self.expand_redirect_target(redirect);
            match redirect.kind {
                RedirectKind::CloseInput | RedirectKind::CloseOutput => {
                    self.fd_table.close(fd);
                }
                RedirectKind::DuplicateInput | RedirectKind::DuplicateOutput => {
                    if let Some(source) = redirect_target_fd(&target) {
                        // GNU dup_redirects (redir.c:555-567) copies the
                        // descriptor wholesale; a closed/bad source was
                        // already diagnosed and leaves fd unchanged.
                        let _ = self.fd_table.dup_output(fd, source);
                    } else if fd == 1 && !is_closed_redirect_target(&target) {
                        // `>&word`/`&>word`-style dup with a non-numeric
                        // word on redirector 1 is r_err_and_out
                        // (redir.c:832-838): open once, bind both fds to
                        // the same open file description.
                        let path = target.strip_prefix('&').unwrap_or(&target);
                        // rubash#3372: `>&word`'s recorded spelling is
                        // the word's bytes (the stored `&` is operator
                        // syntax — see note_redirect_target_transport),
                        // so the node resolves the same filename the
                        // setup probe's create_redirect_output_for did.
                        let file = FileFd::open_write(
                            self.session_path(
                                self.redirect_target_filesystem_path_for(redirect, path),
                            ),
                            redirect.append,
                            false,
                        )
                        .map_err(|e| crate::posix_errors::path_error(path, e))?;
                        self.fd_table
                            .open_output(1, FdWriteEndpoint::File(file.clone()), false);
                        self.fd_table
                            .open_output(2, FdWriteEndpoint::File(file), false);
                    }
                }
                RedirectKind::Output
                | RedirectKind::Append
                | RedirectKind::ClobberOutput
                | RedirectKind::CombinedOutput
                | RedirectKind::CombinedAppend => {
                    if is_closed_redirect_target(&target) {
                        self.fd_table.close(fd);
                        continue;
                    }
                    if let Some(source) = redirect_target_fd(&target) {
                        // rubash#2276: a socket endpoint's
                        // spelling-open fails ENXIO (see
                        // fd_alias_spelling_open_error) — the dup
                        // below is the pipe rule, not the socket rule.
                        if let Some(error) = self.fd_alias_spelling_open_error(source) {
                            return Err(crate::posix_errors::path_error(&target, error).into());
                        }
                        // rubash#2256: a spelling target (`> /dev/fd/N`)
                        // on a regular-file endpoint binds a FRESH open
                        // of the target; every other endpoint keeps the
                        // dup. (A bare-fd target cannot reach this arm —
                        // that is the Duplicate kinds' shape above.)
                        if let Some(path) = self.fd_alias_reopen_path(source) {
                            let append = redirect.append
                                || matches!(
                                    redirect.kind,
                                    RedirectKind::Append | RedirectKind::CombinedAppend
                                );
                            if let Ok(fresh) = FileFd::open_write(path, append, false) {
                                self.fd_table
                                    .open_output(fd, FdWriteEndpoint::File(fresh), false);
                                continue;
                            }
                        }
                        // rubash#2385: a pipe read end has no write
                        // endpoint to dup — the spelling open attaches
                        // to the pipe's other end, so bind the
                        // complementary endpoint the resolver mints.
                        if self.fd_table.output_endpoint(source).is_none() {
                            if let Some(endpoint) =
                                self.fd_alias_complementary_write_endpoint(source)
                            {
                                self.fd_table.open_output(fd, endpoint, false);
                                continue;
                            }
                        }
                        let _ = self.fd_table.dup_output(fd, source);
                        continue;
                    }
                    let append = redirect.append
                        || matches!(
                            redirect.kind,
                            RedirectKind::Append | RedirectKind::CombinedAppend
                        );
                    // rubash#3372: resolve the node's recorded
                    // transport spelling like the setup probe did —
                    // the folded string would name the genuine-char
                    // sibling of a raw-byte target.
                    let file = FileFd::open_write(
                        self.session_path(
                            self.redirect_target_filesystem_path_for(redirect, &target),
                        ),
                        append,
                        false,
                    )
                    .map_err(|e| crate::posix_errors::path_error(&target, e))?;
                    self.fd_table
                        .open_output(fd, FdWriteEndpoint::File(file.clone()), false);
                    // `&>file`/`&>>file` (r_err_and_out): one open file
                    // description shared by fd 1 and fd 2 (redir.c:832-838).
                    if matches!(
                        redirect.kind,
                        RedirectKind::CombinedOutput | RedirectKind::CombinedAppend
                    ) {
                        let other = if fd == 1 { 2 } else { 1 };
                        self.fd_table
                            .open_output(other, FdWriteEndpoint::File(file), false);
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }
}
