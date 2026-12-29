use super::*;

impl Executor {
    /// Create the call's (or definition's) output targets in list order,
    /// before the input side is staged. The binding itself is made once, on
    /// the fd table, by the scope wrapped around the body (GNU
    /// execute_cmd.c:5606 and :854 do_redirections), so the body's commands
    /// run as stored, like a brace group's (rubash#2246).
    ///
    /// `suppress_stdio_fds` names stdio slots (1/2) that the definition list
    /// rebinds; the call's entries for them are created by their own bind.
    ///
    /// Returns the files this walk opened, keyed by list position. GNU
    /// opens each entry once (redir.c:790 do_redirection_internal), so
    /// the scope that binds the list must adopt them: a second open fails
    /// on a file the umask created without owner-write.
    pub(in crate::executor) fn create_function_redirect_targets(
        &self,
        call_cmd: &CommandNode,
        suppress_stdio_fds: &[u32],
    ) -> Result<Vec<OpenedFunctionRedirect>, ExecuteError> {
        let mut opened = Vec::new();
        for (call_position, redirect) in call_cmd.redirects.iter().enumerate() {
            // rubash#2031: an entry injected by an enclosing compound is not
            // part of this call's own list; its scope already bound it.
            if redirect.fd_var.is_some()
                || crate::executor::support_names::is_injected_group_redirect(redirect)
            {
                continue;
            }
            // redir.c: an output redirection with no redirector binds fd 1,
            // so only an explicit `2>` claims fd 2 (rubash#1720). A combined
            // entry is one open shared by both streams (r_err_and_out).
            let fd = if is_stdout_write_redirect(redirect) {
                1
            } else if redirect.fd == Some(2) && is_stderr_write_redirect(redirect) {
                2
            } else {
                continue;
            };
            if suppress_stdio_fds.contains(&fd) {
                continue;
            }
            let target = self.expand_redirect_target(redirect);
            // An append entry is created by its bind: a truncating create
            // would eat the file's content.
            if redirect.append || redirect_target_fd(&target).is_some() || is_null_device(&target) {
                continue;
            }
            // rubash#3875: an earlier walk of this call may already have
            // performed this entry's one open and parked it for the bind.
            if self
                .pending_preopened_redirects
                .borrow()
                .get(&call_position)
                .is_some_and(|(recorded, _, _)| recorded == &target)
            {
                continue;
            }
            self.open_function_redirect_once(call_position, redirect, &target, &mut opened)?;
        }
        Ok(opened)
    }

    /// Perform one entry's open and keep the file for the binding scope.
    /// Net, FIFO and special targets yield nothing to keep: their bind
    /// performs the entry's open itself.
    fn open_function_redirect_once(
        &self,
        position: usize,
        redirect: &Redirect,
        target: &str,
        opened: &mut Vec<OpenedFunctionRedirect>,
    ) -> Result<(), ExecuteError> {
        let Some(file) = self.create_redirect_output_prepared_open_for(
            // rubash#3372: the node form, so the target's recorded spelling
            // resolves the same filename the bind uses.
            Some(redirect),
            target,
            redirect.clobber,
        )?
        else {
            return Ok(());
        };
        if matches!(
            crate::special_paths::classify_special_path(target),
            crate::special_paths::SpecialPathClass::Filesystem
        ) {
            // The bind adopts this file instead of consuming the
            // noclobber record (rubash#1025); left behind, the record
            // would let a later command overwrite the target.
            self.take_noclobber_prepared_target(target);
            opened.push(OpenedFunctionRedirect {
                position,
                target: target.to_string(),
                file: self.preopened_file_fd(Some(redirect), target, file),
            });
        }
        Ok(())
    }

    /// Hand opened files to the bind walk that runs next.
    pub(super) fn park_function_redirects(&self, opened: Vec<OpenedFunctionRedirect>) {
        for entry in opened {
            self.store_pending_preopened(entry.position, &entry.target, entry.file);
        }
    }

    pub(super) fn restore_function_call_fd0(&mut self, binding: FunctionCallStdinBinding) {
        match binding.entry {
            Some(entry) => {
                self.fd_table.entries.insert(0, entry);
            }
            None => {
                self.fd_table.entries.remove(&0);
            }
        }
        // rubash#2249: reinstate the env keys a `<>` bind displaced
        // (empty for plain `<` binds — nothing was touched there).
        for (key, value) in binding.env {
            restore_optional_env_var(&mut self.shell_state.env_vars, &key, value);
        }
    }
}

/// A file opened for one entry of a function's redirect list, waiting for
/// the scope that binds that list.
pub(in crate::executor) struct OpenedFunctionRedirect {
    pub(super) position: usize,
    target: String,
    file: std::rc::Rc<crate::executor::fd_table::FileFd>,
}

/// A live fd-0 binding installed for a function call whose `<` target is
/// not a slurpable file (device, fifo, fd alias), or whose `<>` target
/// binds a read-write endpoint pair (rubash#2249). `entry` is the
/// displaced table entry — `None` when fd 0 was unbound — restored after
/// the body finishes (GNU execute_cmd.c undo_redirections); `env` holds
/// the displaced fd-0 env keys a `<>` bind overwrote (empty otherwise).
pub(in crate::executor) struct FunctionCallStdinBinding {
    pub(in crate::executor) entry: Option<crate::executor::fd_table::FdEntry>,
    pub(in crate::executor) env: Vec<(String, Option<String>)>,
}

pub(super) fn function_redirects_affect_body(command: &CommandNode) -> bool {
    command.redirect_out.is_some()
        || command.append.is_some()
        || command.redirect_err.is_some()
        || command.redirect_err_append.is_some()
        || !command.redirects.is_empty()
}

#[path = "redirects_stdin.rs"]
mod redirects_stdin;
