use super::*;

impl Executor {
    ///
    /// `suppress_stdio_fds` names stdio slots (1/2) that a LATER, inner
    /// redirect layer — the function definition list — rebinds. Their legs
    /// must not be spliced here: the definition binding, applied to the fd
    /// table after this call, is the one the body must see. Splicing the
    /// call-site leg would re-apply it at every leaf AFTER that binding, so a
    /// definition `2>&1` (whose fd-2 endpoint is the live-stdout marker, not
    /// a File) would be clobbered by an injected `2>>e` from the call site
    /// (`f(){ echo ERR >&2; } 2>&1; f 2>e` must print ERR, not write e —
    /// rubash#726).
    ///
    /// Returns the files this walk opened, keyed by list position. GNU
    /// opens each entry once (redir.c:790 do_redirection_internal), so
    /// the scope that binds the list must adopt them: a second open fails
    /// on a file the umask created without owner-write.
    pub(in crate::executor) fn apply_function_call_redirects(
        &self,
        body: &mut [CommandNode],
        call_cmd: &CommandNode,
        suppress_stdio_fds: &[u32],
    ) -> Result<Vec<OpenedFunctionRedirect>, ExecuteError> {
        let mut opened = Vec::new();
        let suppress_stdout = suppress_stdio_fds.contains(&1);
        let suppress_stderr = suppress_stdio_fds.contains(&2);
        // GNU execute_cmd.c execute_function applies the call's redirections
        // to the shell's descriptors around the body (redir.c
        // do_redirections, undone on return), so `f &> out` routes BOTH
        // streams (command.h:32-35 r_err_and_out/r_append_err_and_out,
        // applied at redir.c:899-900/1030). Mirror
        // prepare_brace_group_redirects: propagate through the shared helpers
        // so each body command's ordered redirect list — not only the
        // convenience fields — carries the fd-2 leg. Setting
        // `redirect_err_append` alone created the target file but left the
        // ordered fd-state machine unaware of it, so `f 2>err` / `f &>f`
        // leaked the body's stderr to the console.
        // GNU redir.c do_redirections applies the call's redirects to the
        // descriptors named by each redirection, not to fd 1/2
        // unconditionally: `f 4>&-' closes fd 4 for the body's duration and
        // must not be replayed as a stdout append on every inner command
        // (redir7.sub `stuff 4>&-' re-serialized the injected `>>&-' into a
        // spawned `-c' child and failed to parse it).
        // GNU redir.c do_redirections applies the call's list LEFT TO
        // RIGHT, so when two entries bind the same descriptor the LATER
        // one wins: `f &>f1 2>f2` ends with fd 2 on f2, while
        // `f 2>f2 &>f1` ends with fd 2 on f1 (the `&>` fd-2 leg is a
        // dup of fd 1 taken at its position, redir.c:1030-1037). The
        // mirror fields lose that order (redirect_err and the synthetic
        // redirect_err_append of a combined entry are separate slots),
        // and injecting err-then-combined unconditionally made the
        // combined leg win both orders (rubash#1595). The injectors
        // themselves are first-come-first-served (a leaf keeps the
        // first injected leg), so walk the list once performing the
        // per-entry open side effects in order, remember only the LAST
        // write leg per descriptor, and inject those two legs at the
        // end.
        let mut last_stdout_leg: Option<Redirect> = None;
        let mut last_stderr_leg: Option<Redirect> = None;
        for (call_position, redirect) in call_cmd.redirects.iter().enumerate() {
            if redirect.fd_var.is_some() {
                continue;
            }
            // rubash#2031: a leg INJECTED by an enclosing compound's splice
            // (GROUP_REDIRECT_INJECTED_MARK) is not part of this call's own
            // redirect list in GNU terms — execute_cmd.c:5606 applies the
            // call's written list once, and an ancestor compound's binding
            // reaches the body through the descriptors themselves. Here that
            // binding is already realized on the fd table by the ancestor's
            // scope, and this call's own with_compound_output_redirects wrap
            // keeps it in force (skipping the re-bind via
            // injected_redirect_fd_is_bound) or lets the call's genuine legs
            // displace it. Re-splicing the injected leg into the body copies
            // it WITHOUT that context onto leaves that run after a nearer
            // scope rebinds the fd — e.g. the call's own `>&2` dup onto a
            // command-substitution capture (an Stdout endpoint, not the
            // File endpoint injected_redirect_fd_is_bound recognizes) — and
            // the leaf then re-opens the ancestor's target over the dup
            // binding, silently swallowing the output
            // (`$( ( a x >&2 ) 2>&1 >/dev/null )` lost the message).
            if crate::executor::support_names::is_injected_group_redirect(redirect) {
                continue;
            }
            if !suppress_stdout && is_stdout_write_redirect(redirect) {
                let target = self.expand_redirect_target(redirect);
                // A combined entry's fd-1 leg is the single open both
                // streams share (r_err_and_out); a plain fd-1 entry
                // opens its own target. fd-target entries (`> /dev/fd/N`
                // spellings aside, `>&N` dups are not write redirects
                // and never reach here) create nothing, and append
                // entries are not pre-created either (a truncating
                // create would eat the file's prior content — the
                // body's own append open creates it instead).
                // rubash#3372: the node form — the pre-create is a
                // truncating open, so a genuine leg must not read a
                // transport sibling's string record (e.g. an earlier
                // `>>"$a"` expansion would make `2>"$b"` truncate
                // the raw-byte file instead of creating the UTF-8 one).
                if !redirect.append
                    && redirect_target_fd(&target).is_none()
                    && !is_null_device(&target)
                {
                    // rubash#3875: an earlier walk of this call (a
                    // pipeline stage gate, the reject gate) may
                    // already have performed this entry's one open
                    // and parked it - the pre-create is then a second
                    // open of a file the umask may have created
                    // without owner-write, which fails EACCES. Adopt
                    // the parked handle and skip the create; the
                    // scope wrap's own walk adopts it for the bind.
                    if !self
                        .pending_preopened_redirects
                        .borrow()
                        .get(&call_position)
                        .is_some_and(|(recorded, _, _)| recorded == &target)
                    {
                        self.open_function_redirect_once(
                            call_position,
                            redirect,
                            &target,
                            &mut opened,
                        )?;
                    }
                }
                let mut append_redirect = redirect.clone();
                append_redirect.target = target;
                append_redirect.append = true;
                append_redirect.clobber = false;
                if matches!(
                    append_redirect.kind,
                    crate::parser::RedirectKind::CombinedOutput
                        | crate::parser::RedirectKind::CombinedAppend
                ) {
                    // The injected leg must carry ONLY the fd-1 half:
                    // a Combined-shaped entry replayed on a body leaf
                    // re-binds fd 2 as well (r_err_and_out), which would
                    // resurrect the combined target over a later genuine
                    // `2>` leg the walk already selected. The fd-2 half
                    // is represented by last_stderr_leg instead.
                    append_redirect.kind = crate::parser::RedirectKind::Append;
                    append_redirect.operator = ">>".to_string();
                    append_redirect.fd = Some(1);
                }
                last_stdout_leg = Some(append_redirect);
            }
            // A list entry's missing fd defaults by DIRECTION
            // (redir.c: an output redirection with no redirector binds
            // fd 1), so a plain `> file` entry never claims fd 2 —
            // is_stderr_write_redirect's unwrap_or(2) serves the FIELD
            // contexts (the redirect_err slot is fd-2 by construction)
            // and must not be applied to list entries raw: it classified
            // the call's plain `> cap` as a stderr leg too, and the
            // stderr applicator then pushed that clone into body leaves
            // AFTER their own `> file` entries, so the ordered walk
            // resolved fd 1 to the call's target and the leaf's own
            // output redirect lost its bytes (the ecosuite bats chain's
            // setup_file markers came out empty — rubash#1720 chain
            // layer). Only an explicit fd-2 entry, or a combined entry
            // whose fd-2 half is split out below, claims the leg.
            let claims_fd2 = redirect.fd == Some(2)
                || matches!(
                    redirect.kind,
                    crate::parser::RedirectKind::CombinedOutput
                        | crate::parser::RedirectKind::CombinedAppend
                );
            if suppress_stderr || !claims_fd2 || !is_stderr_write_redirect(redirect) {
                continue;
            }
            if matches!(
                redirect.kind,
                crate::parser::RedirectKind::CombinedOutput
                    | crate::parser::RedirectKind::CombinedAppend
            ) {
                // `&>`/`&>>` fd-2 leg: claims fd 2 only, as a dup of the
                // fd-1 open at this list position (redir.c:899-900
                // splits r_err_and_out into the fd-1 open plus the
                // fd-2 dup) — a body command's own `>other` must still
                // win fd 1. The target file was already created by the
                // fd-1 leg above.
                let mut append_redirect = redirect.clone();
                append_redirect.target = self.expand_redirect_target(redirect);
                append_redirect.kind = crate::parser::RedirectKind::Append;
                append_redirect.operator = "2>>".to_string();
                append_redirect.fd = Some(2);
                append_redirect.append = true;
                append_redirect.clobber = false;
                last_stderr_leg = Some(append_redirect);
            } else {
                let target = self.expand_redirect_target(redirect);
                // rubash#3372: the node form (see the fd-1 leg above).
                if !redirect.append
                    && redirect_target_fd(&target).is_none()
                    && !is_null_device(&target)
                {
                    // rubash#3875: same adoption as the fd-1 leg above.
                    if !self
                        .pending_preopened_redirects
                        .borrow()
                        .get(&call_position)
                        .is_some_and(|(recorded, _, _)| recorded == &target)
                    {
                        self.open_function_redirect_once(
                            call_position,
                            redirect,
                            &target,
                            &mut opened,
                        )?;
                    }
                }
                let mut append_redirect = redirect.clone();
                append_redirect.target = target;
                append_redirect.append = true;
                append_redirect.clobber = false;
                last_stderr_leg = Some(append_redirect);
            }
        }
        if let Some(leg) = &last_stdout_leg {
            apply_stdout_append_redirect(body, leg);
        }
        if let Some(leg) = &last_stderr_leg {
            apply_stderr_append_redirect(body, leg);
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

    pub(in crate::executor) fn restore_function_call_fd0(
        &mut self,
        binding: FunctionCallStdinBinding,
    ) {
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
/// the fd-0 env keys displaced by a read-write or process-substitution bind.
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
