//! Simple-command net-input bindings, no-output builtin redirects, and conditional stdio.

use super::super::*;

impl Executor {
    /// rubash#2124: does the simple-command dispatch bind apply to
    /// this command — i.e. will it execute in-process (builtin or
    /// function), so no spawn setup will bind its redirects? `exec`
    /// is excluded: its own machinery applies its redirects
    /// (including the net arms in trap_exec.rs) and makes them
    /// persistent. A `command`/`builtin` prefix routes by its operand
    /// word. Jobspecs are excluded (rewritten onto the job's own
    /// context). The class test is the same one the tempenv binding
    /// decision uses (is_shell_builtin_name / function lookup).
    fn simple_command_net_bind_applies(&self, cmd: &CommandNode) -> bool {
        let Some(word) = cmd.words.first() else {
            // A null command's redirections are performed by the
            // shell itself (redir.c do_redirections on the node).
            return true;
        };
        if word == "exec" || word.starts_with('%') {
            return false;
        }
        let mut effective: &str = word.as_str();
        if word == "command" || word == "builtin" {
            let mut operand: Option<&str> = None;
            for next in &cmd.words[1..] {
                if operand.is_none() && matches!(next.as_str(), "-p" | "-v" | "-V" | "--") {
                    continue;
                }
                operand = Some(next.as_str());
                break;
            }
            let Some(operand) = operand else {
                // Bare `command` / `builtin`: a null command again.
                return true;
            };
            effective = operand;
        }
        if crate::builtins::enable::is_disabled(&self.shell_state.env_vars, effective) {
            return false;
        }
        is_shell_builtin_name(effective) || self.function_name_for_command_word(effective).is_some()
    }

    /// rubash#2124: GNU redir.c do_redirections performs the open of
    /// EVERY redirection before the command body runs, for every
    /// command class — for a /dev/tcp|udp target the open IS the
    /// connect (redir.c redir_open -> netopen). rubash's in-process
    /// funnels only ever PROBE a winning net input (the #1950
    /// validate-by-resolution rule: a probe must not connect, the
    /// bind performs the one open), and the external spawn setup is
    /// the only bind most faces got — so a builtin's winning net
    /// input never connected at all: no connection, no data, and a
    /// refused connect silently rc 0. This is the in-process bind,
    /// run by the simple-command funnel for builtin/function/null
    /// routes: the fd-0 winner (fd-0 losers were already settled by
    /// the reject gate, rubash#2098) and every numbered (fd >= 3)
    /// net Input entry connect exactly once, in list order, and the
    /// surviving socket binds on its fd for the body's duration.
    /// ReadWrite (`<>`) survivors bind the one connected socket on
    /// both endpoints of their fd (redir.c r_input_output).
    /// On a connect failure the diagnostic is rendered through the
    /// command's fd-2 routing (connect_net_stream already emitted
    /// its pre-line), exit_code is set to 1, and Err(()) tells the
    /// funnel to skip the dispatch, like a gate rejection.
    pub(in crate::executor) fn bind_simple_command_net_inputs(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<Vec<(u32, Option<crate::executor::fd_table::FdEntry>)>, ()> {
        if !self.simple_command_net_bind_applies(cmd) {
            return Ok(Vec::new());
        }
        // (fd, target) connects to perform, in order: numbered
        // entries first as they appear, then the fd-0 winner — the
        // per-fd survivor binds; a numbered fd superseded by a
        // non-net entry drops out (that face's own machinery owns
        // the fd), exactly like do_redirections' ordered dup2s.
        // The bool marks a ReadWrite (`<>`) survivor: its socket
        // binds on both endpoints of the fd (redir.c r_input_output
        // is one O_RDWR descriptor).
        let mut numbered: std::collections::HashMap<u32, (crate::fd::RedirectFile, String, bool)> =
            std::collections::HashMap::new();
        for redirect in &cmd.redirects {
            if redirect.fd_var.is_some() {
                continue;
            }
            let Some(fd) = redirect.fd else { continue };
            if fd < 3 {
                continue;
            }
            match redirect.kind {
                crate::parser::RedirectKind::Input if !redirect.append => {
                    let target = self.expand_redirect_target(redirect);
                    if is_closed_redirect_target(&target) {
                        numbered.remove(&fd);
                    } else if crate::special_paths::is_net_redirect_target(&target) {
                        match self.open_net_redirect(&target) {
                            Ok(file) => {
                                numbered.insert(fd, (file, target, false));
                            }
                            Err(error) => {
                                self.net_input_bind_failure(cmd, &error);
                                return Err(());
                            }
                        }
                    } else {
                        numbered.remove(&fd);
                    }
                }
                crate::parser::RedirectKind::ReadWrite => {
                    let target = self.expand_redirect_target(redirect);
                    if is_closed_redirect_target(&target) {
                        numbered.remove(&fd);
                    } else if crate::special_paths::is_net_redirect_target(&target) {
                        match self.open_net_redirect(&target) {
                            Ok(file) => {
                                numbered.insert(fd, (file, target, true));
                            }
                            Err(error) => {
                                self.net_input_bind_failure(cmd, &error);
                                return Err(());
                            }
                        }
                    } else {
                        numbered.remove(&fd);
                    }
                }
                crate::parser::RedirectKind::DuplicateInput
                | crate::parser::RedirectKind::CloseInput => {
                    numbered.remove(&fd);
                }
                _ => {}
            }
        }
        // fd-0 winner, over the gate's candidate order (the ordered
        // list, then the mirror fields not already present in it).
        // This walk projects only redirect_in. A duplicate mirror must
        // not win over a later input in the ordered list.
        let input_mirror = cmd.redirect_in.as_deref().filter(|mirror| {
            !cmd.redirects
                .iter()
                .any(|entry| Self::same_redirect_gate_key(entry, mirror))
        });
        let winner = cmd
            .redirects
            .iter()
            .chain(input_mirror)
            .rev()
            .find(|redirect| {
                redirect.fd.unwrap_or(0) == 0
                    && matches!(
                        redirect.kind,
                        crate::parser::RedirectKind::Input
                            | crate::parser::RedirectKind::DuplicateInput
                            | crate::parser::RedirectKind::ReadWrite
                            | crate::parser::RedirectKind::CloseInput
                            | crate::parser::RedirectKind::HereDoc
                            | crate::parser::RedirectKind::HereString
                    )
            });
        let mut saved: Vec<(u32, Option<crate::executor::fd_table::FdEntry>)> = Vec::new();
        if let Some(redirect) = winner {
            // A `<>` winner arrives either as a ReadWrite entry or as
            // the Input mirror with the append flag set (the two
            // representations function_call_stdin also distinguishes).
            let readwrite = redirect.kind == crate::parser::RedirectKind::ReadWrite
                || (redirect.kind == crate::parser::RedirectKind::Input && redirect.append);
            let plain_input =
                redirect.kind == crate::parser::RedirectKind::Input && !redirect.append;
            if plain_input || readwrite {
                let target = self.expand_redirect_target(redirect);
                if crate::special_paths::is_net_redirect_target(&target) {
                    match self.open_net_redirect(&target) {
                        Ok(file) => {
                            // rubash#3728: a dup failure while saving
                            // the displaced fd unwinds like a connect
                            // failure (GNU REDIRECTION_ERROR on a
                            // failed F_DUPFD save, redir.c:965).
                            if let Err(error) =
                                self.bind_net_input_fd(&mut saved, 0, &target, file, readwrite)
                            {
                                self.restore_simple_command_net_inputs(saved);
                                self.net_input_bind_failure(cmd, &error);
                                return Err(());
                            }
                        }
                        Err(error) => {
                            self.restore_simple_command_net_inputs(saved);
                            self.net_input_bind_failure(cmd, &error);
                            return Err(());
                        }
                    }
                }
            }
        }
        for (fd, (file, target, readwrite)) in numbered {
            if let Err(error) = self.bind_net_input_fd(&mut saved, fd, &target, file, readwrite) {
                self.restore_simple_command_net_inputs(saved);
                self.net_input_bind_failure(cmd, &error);
                return Err(());
            }
        }
        Ok(saved)
    }

    fn bind_net_input_fd(
        &mut self,
        saved: &mut Vec<(u32, Option<crate::executor::fd_table::FdEntry>)>,
        fd: u32,
        target: &str,
        file: crate::fd::RedirectFile,
        readwrite: bool,
    ) -> Result<(), std::io::Error> {
        if !saved.iter().any(|(saved_fd, _)| *saved_fd == fd) {
            // rubash#3728: snapshot the displaced fd with a kernel
            // dup (saved_entry), not a bare Rc clone — the bind below
            // retires the displaced descriptor (rubash#3213), so a
            // cloned save would restore a dead entry (same hazard as
            // #3706). This is the live path for `read x < /dev/tcp/...`:
            // every in-process builtin dispatch binds its net inputs
            // here before the body runs, and the read builtin then
            // serves the already-bound endpoint.
            saved.push((fd, self.fd_table.saved_entry(fd)?));
        }
        let file_fd = FileFd::from_redirect_file(file, target.into());
        if readwrite {
            // redir.c r_input_output: ONE open file description
            // serves both directions of the slot — the same FileFd
            // backs the write endpoint too (the shape
            // set_fd_readwrite_file's net arm installs).
            // rubash#3655: one description, one install — the
            // sequential pair would end write-only (the output bind
            // retires the read arm).
            self.fd_table.open_readwrite(
                fd,
                FdReadEndpoint::File(file_fd.clone()),
                FdWriteEndpoint::File(file_fd),
                false,
            );
        } else {
            self.fd_table
                .open_input(fd, FdReadEndpoint::File(file_fd), false);
        }
        if !self.dispatch_net_bound_fds.contains(&fd) {
            self.dispatch_net_bound_fds.push(fd);
        }
        Ok(())
    }

    fn net_input_bind_failure(&mut self, cmd: &CommandNode, error: &std::io::Error) {
        let mut line = Vec::new();
        let _ = writeln!(
            &mut line,
            "{}{}",
            self.error_prefix(),
            crate::posix_errors::message(error)
        );
        let _ = self.write_redirect_diagnostic_routed(cmd, &line);
        self.exit_code = 1;
    }

    /// The unwind half of bind_simple_command_net_inputs: put back
    /// exactly the fd-table entries the bind displaced (GNU
    /// execute_cmd.c undo_redirections for the in-process classes).
    pub(in crate::executor) fn restore_simple_command_net_inputs(
        &mut self,
        saved: Vec<(u32, Option<crate::executor::fd_table::FdEntry>)>,
    ) {
        for (fd, entry) in saved {
            match entry {
                Some(entry) => {
                    self.fd_table.entries.insert(fd, entry);
                }
                None => {
                    self.fd_table.entries.remove(&fd);
                }
            }
            self.dispatch_net_bound_fds.retain(|bound| *bound != fd);
        }
    }

    pub(in crate::executor) fn write_builtin_not_found(
        &mut self,
        cmd: &CommandNode,
        name: &str,
    ) -> Result<(), ExecuteError> {
        let mut stderr = Vec::new();
        writeln!(
            &mut stderr,
            "{}builtin: {name}: not a shell builtin",
            self.diagnostic_prefix()
        )?;
        self.write_buffered_builtin_output(cmd, &[], &stderr)
    }
}

mod no_output_and_cond;
