use super::super::super::super::*;

impl Executor {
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
            if self.injected_redirect_fd_is_bound(redirect, fd) {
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
