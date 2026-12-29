use super::super::*;
use std::hash::BuildHasher;

impl Executor {
    pub(in crate::executor) fn execute_cd(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<i32, ExecuteError> {
        // GNU execute_cmd.c:4400+ executes a builtin's redirections in the
        // current shell (do_redirections/undo_redirection around the builtin,
        // no fork), so builtins/cd.def:136-175 bindpwd() updates PWD/OLDPWD
        // in the live shell for every redirect shape (`cd dir > f`, `>>f`,
        // `2>f`, ...), exactly as for the unredirected form. Every branch
        // must therefore funnel through the one sync point below.
        let outcome = self.execute_cd_redirect_bound(cmd)?;
        self.sync_cd_variables();
        // rubash#3198: warm the cwd inode anchor at the moment the
        // directory is entered, so a later unlink of the directory
        // cannot strand every spawn on a path that no longer resolves
        // (see stamp_spawn_cwd in external_inner.rs).
        //
        // rubash#3421 / rubash#4089: the gate is whether the effective
        // `chdir` adopted a namespace path (`builtins/cd.def:522`
        // `change_to_directory`), not `cwd != cwd_before`, the exit
        // status, or chdir success alone:
        // - a readonly-bind failure still leaves the chdir standing
        //   (cd.def bindpwd runs after chdir);
        // - logical `cd` by path — including bare logical `cd .` whose
        //   make_absolute base is the stored logical cwd — can re-enter a
        //   directory recreated at the same string and MUST refresh;
        // - a relative dot-only effective operand (`cd -P .`, or the
        //   logical verbatim/poisoned-entry form) re-selects the current
        //   cwd inode itself. It does not enter the recreated ghost even
        //   though chdir succeeds, so refreshing by path would cross over.
        if outcome.path_adopting_move {
            self.refresh_cwd_anchor();
        }
        Ok(outcome.status)
    }

    fn execute_cd_redirect_bound(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<crate::builtins::cd::CdOutcome, ExecuteError> {
        use std::io::Write as _;
        // GNU redir.c do_redirections applies EVERY redirect of the simple
        // command in the current shell before the builtin runs and undoes
        // them afterwards (execute_cmd.c execute_simple_command builtin
        // path — no fork). The old first-match-wins binding dropped every
        // redirect after the first: `cd nosuch >f 2>g` wrote the diagnostic
        // to real stderr and never created g, and `cd - >&2` created a junk
        // file named "&2". Both channels are resolved here (fd 1 from
        // redirect_out/append, fd 2 from redirect_err/redirect_err_append)
        // and fd-dup targets are dispatched after the builtin returns.
        let out_target = cmd
            .redirect_out
            .as_deref()
            .filter(|redirect| redirect.fd_var.is_none())
            .map(|redirect| self.expand_redirect_target(redirect));
        let append_target = cmd
            .append
            .as_deref()
            .filter(|redirect| redirect.fd_var.is_none())
            .map(|redirect| self.expand_redirect_target(redirect));
        let err_target = cmd
            .redirect_err
            .as_deref()
            .filter(|redirect| redirect.fd_var.is_none())
            .map(|redirect| self.expand_redirect_target(redirect));
        let err_append_target = cmd
            .redirect_err_append
            .as_deref()
            .filter(|redirect| redirect.fd_var.is_none())
            .map(|redirect| self.expand_redirect_target(redirect));

        // ---- fd 1 (stdout): `>`, `>>`, `>&N`, `>&word`, `>/dev/null` ----
        let mut stdout_file: Option<File> = None;
        let mut stdout_dup: Option<String> = None;
        let mut stdout_null = false;
        let stdout_target = out_target.clone().or(append_target.clone());
        if let Some(target) = stdout_target.as_deref() {
            if is_null_device(target) || is_closed_redirect_target(target) {
                stdout_null = true;
            } else if redirect_target_fd(target).is_some() {
                stdout_dup = Some(target.to_string());
            } else {
                let append_mode = append_target.is_some();
                let file = open_cd_redirect_file(
                    target.strip_prefix('&').unwrap_or(target),
                    append_mode,
                    &self.shell_state.env_vars,
                    &self.shell_state.cwd,
                )?;
                stdout_file = Some(file);
            }
        }

        // ---- fd 2 (stderr): `2>`, `2>>`, `2>&N`, `2>/dev/null` ----
        // GNU redir.c:832-838: `>&word` with a non-numeric word on
        // redirector 1 is r_err_and_out — fd 2 also binds to word unless
        // an explicit fd 2 redirect came with the command.
        let mut stderr_file: Option<File> = None;
        let mut stderr_dup: Option<String> = None;
        let mut stderr_null = false;
        let stderr_target = err_target.clone().or(err_append_target.clone());
        let err_and_out_peer = stderr_target.is_none()
            && out_target
                .as_deref()
                .is_some_and(|target| target.starts_with('&'));
        if let Some(target) = stderr_target.clone() {
            let append_mode = err_append_target.is_some();
            if is_null_device(&target) || is_closed_redirect_target(&target) {
                stderr_null = true;
            } else if redirect_target_fd(&target).is_some() {
                stderr_dup = Some(target);
            } else {
                let file = open_cd_redirect_file(
                    &target,
                    append_mode,
                    &self.shell_state.env_vars,
                    &self.shell_state.cwd,
                )?;
                stderr_file = Some(file);
            }
        } else if err_and_out_peer {
            if let Some(file) = stdout_file.as_ref() {
                stderr_file = Some(file.try_clone()?);
            }
        }

        let (outcome, stdout_buffer, stderr_buffer) = {
            let mut stdout_default: Vec<u8> = Vec::new();
            let mut stderr_default: Vec<u8> = Vec::new();
            let mut stdout_sink = match (&mut stdout_file, &stdout_dup, stdout_null) {
                (Some(file), _, _) => CdOutSink::File(file),
                (None, Some(_), _) => CdOutSink::Dup(Vec::new()),
                (None, None, true) => CdOutSink::Null,
                (None, None, false) => CdOutSink::Default(&mut stdout_default),
            };
            let mut stderr_sink = match (&mut stderr_file, &stderr_dup, stderr_null) {
                (Some(file), _, _) => CdErrSink::File(file),
                (None, Some(_), _) => CdErrSink::Dup(Vec::new()),
                (None, None, true) => CdErrSink::Null,
                (None, None, false) => CdErrSink::Default(&mut stderr_default),
            };
            // rubash#3268: lend the cd builtin the cwd anchor for
            // its verbatim fallback (change_to_directory's tail).
            // The closure borrows only the anchor cell plus a cwd
            // snapshot — disjoint from the &mut borrows of the env
            // table and the cwd slot passed alongside it.
            let anchor_cwd = self.shell_state.cwd.clone();
            let anchor_cell = &self.shell_state.cwd_anchor;
            let anchor_resolver = |operand: &std::path::Path| {
                #[cfg(unix)]
                {
                    super::external_inner::cd_target_via_cwd_anchor(
                        anchor_cell,
                        &anchor_cwd,
                        operand,
                    )
                }
                #[cfg(not(unix))]
                {
                    let _ = (operand, anchor_cell, &anchor_cwd);
                    None
                }
            };
            let outcome = crate::builtins::cd::execute_with_io_outcome(
                cmd.words[1..].iter().map(String::as_str),
                &mut self.shell_state.env_vars,
                &mut self.shell_state.cwd,
                Some(&anchor_resolver),
                &mut self.shell_state.logical_cwd,
                &mut stdout_sink,
                &mut stderr_sink,
            )?;
            let stdout_buffer = match stdout_sink {
                CdOutSink::Dup(buffer) => Some(buffer),
                _ => None,
            };
            let stderr_buffer = match stderr_sink {
                CdErrSink::Dup(buffer) => Some(buffer),
                _ => None,
            };
            // A channel with no command-level redirect (Default) still must
            // honour an ENCLOSING compound's binding — `( cd /no_such ) 2>&1`
            // / `if ...; then cd ...; fi 2>&1` route fd 2 through the group's
            // dup2. When the group's fd 2 is the LIVE fd-1 alias (`2>&1`),
            // the bytes belong at the same live destination fd 1 writes —
            // the pipeline stage capture, or the real stdout — exactly like
            // OutputTarget::Stdout in the ordered walk. Routing the frozen
            // dup2-generation snapshot instead sent them to the wrong capture
            // (rubash#699 R1.4). File/Stderr/other bindings go through the
            // same ordered machinery every other buffered builtin uses.
            if !stdout_default.is_empty() {
                if self.route_builtin_buffered_output(cmd, &stdout_default, &[])? {
                    // Routed through the command's ordered redirect state.
                } else {
                    // The walk declines only when the command carries no
                    // output redirect (external_redirects'
                    // write_external_captured_streams runs the same
                    // fallback). write_default_stdout resolves the fd
                    // table — Stdout, an `exec >file` File binding, a
                    // `2>&1` fd-1 alias, or Closed — exactly where the
                    // ordered walk would have put the bytes. The old
                    // endpoint==Stdout shortcut covered only that one
                    // shape and let an `exec >file` binding drop the
                    // output on the floor.
                    self.write_builtin_default_stdout(cmd, &stdout_default)?;
                }
            }
            if !stderr_default.is_empty() {
                if self.route_builtin_buffered_output(cmd, &[], &stderr_default)? {
                    // Routed through the command's ordered redirect state.
                } else {
                    // Same contract as the stdout arm above. Without the
                    // fallback an unredirected `cd a b` / `cd nosuch` lost
                    // its diagnostic entirely: the walk declines (no
                    // output redirect on the command), the old
                    // `let _ =` swallowed the false return, and the bytes
                    // never reached fd 2 (rubash#705 R7.4's branding probe
                    // found `cd` printing nothing at all, rc 2).
                    self.write_default_stderr(&stderr_default)?;
                }
            }
            (outcome, stdout_buffer, stderr_buffer)
        };

        // Dispatch fd-dup buffers. GNU dup2 shares the open file
        // description, so a dup of a channel this command rebound follows
        // the rebound destination: `>f 2>&1` puts stderr in f, and `2>g
        // >&2` puts stdout in g (redir.c do_redirections order).
        if let (Some(buffer), Some(target)) = (stdout_buffer, stdout_dup.as_deref()) {
            if redirect_target_fd(target) == Some(2) {
                if let Some(file) = stderr_file.as_mut() {
                    file.write_all(&buffer)?;
                } else if let Some(peer) = stderr_dup.as_deref() {
                    self.write_output_fd_redirect(peer, &buffer)?;
                } else {
                    self.write_output_fd_redirect(target, &buffer)?;
                }
            } else {
                self.write_output_fd_redirect(target, &buffer)?;
            }
        }
        if let (Some(buffer), Some(target)) = (stderr_buffer, stderr_dup.as_deref()) {
            if redirect_target_fd(target) == Some(1) {
                if let Some(file) = stdout_file.as_mut() {
                    file.write_all(&buffer)?;
                } else if let Some(peer) = stdout_dup.as_deref() {
                    self.write_output_fd_redirect(peer, &buffer)?;
                } else {
                    self.write_output_fd_redirect(target, &buffer)?;
                }
            } else {
                self.write_output_fd_redirect(target, &buffer)?;
            }
        }

        Ok(outcome)
    }

    pub(in crate::executor) fn sync_cd_variables(&mut self) {
        for name in ["PWD", "OLDPWD"] {
            let Some(value) = self.shell_state.env_vars.get(name).cloned() else {
                continue;
            };
            if let Some(variable) = self.shell_state.variables.get_mut(name) {
                variable.value = crate::shell::ShellValue::Scalar(value);
            }
        }
    }
}

/// One bound output channel for the `cd` builtin's composed redirection
/// (see `execute_cd_redirect_bound`). `Dup` buffers the writes of an
/// fd-dup target (`>&N` / `2>&N`) so they can be dispatched to the
/// channel's rebound destination after the builtin returns.
enum CdOutSink<'a> {
    Default(&'a mut Vec<u8>),
    Null,
    File(&'a mut File),
    Dup(Vec<u8>),
}

impl std::io::Write for CdOutSink<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            CdOutSink::Default(buffer) => {
                buffer.extend_from_slice(buf);
                Ok(buf.len())
            }
            CdOutSink::Null => Ok(buf.len()),
            CdOutSink::File(file) => file.write(buf),
            CdOutSink::Dup(buffer) => {
                buffer.extend_from_slice(buf);
                Ok(buf.len())
            }
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            CdOutSink::File(file) => file.flush(),
            _ => Ok(()),
        }
    }
}

enum CdErrSink<'a> {
    Default(&'a mut Vec<u8>),
    Null,
    File(&'a mut File),
    Dup(Vec<u8>),
}

impl std::io::Write for CdErrSink<'_> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            CdErrSink::Default(buffer) => {
                buffer.extend_from_slice(buf);
                Ok(buf.len())
            }
            CdErrSink::Null => Ok(buf.len()),
            CdErrSink::File(file) => file.write(buf),
            CdErrSink::Dup(buffer) => {
                buffer.extend_from_slice(buf);
                Ok(buf.len())
            }
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            CdErrSink::File(file) => file.flush(),
            _ => Ok(()),
        }
    }
}

fn open_cd_redirect_file<S: BuildHasher>(
    target: &str,
    append: bool,
    env_vars: &std::collections::HashMap<String, String, S>,
    cwd: &std::path::Path,
) -> std::io::Result<File> {
    // G-02: relative targets anchor at the session cwd.
    let path = shell_path_to_windows(target, env_vars);
    let path = if path.is_absolute() {
        path
    } else {
        cwd.join(path)
    };
    if append {
        open_redirect_append(&path)
    } else {
        File::create(path)
    }
}
