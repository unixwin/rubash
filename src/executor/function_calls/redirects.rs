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
    pub(in crate::executor) fn apply_function_call_redirects(
        &self,
        body: &mut [CommandNode],
        call_cmd: &CommandNode,
        suppress_stdio_fds: &[u32],
    ) -> Result<(), ExecuteError> {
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
                if !redirect.append && redirect_target_fd(&target).is_none() {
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
                        self.create_redirect_output_prepared_for(
                            Some(redirect),
                            &target,
                            redirect.clobber,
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
                        self.create_redirect_output_prepared_for(
                            Some(redirect),
                            &target,
                            redirect.clobber,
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

        Ok(())
    }

    /// Returns the call's stdin plus whether it was carved from the caller's
    /// FUNCTION_STDIN remainder. GNU execute_function inherits fd 0
    /// unchanged: the function and its caller share one input cursor, so a
    /// carved call must fold the child's final offset back onto the parent's
    /// cursor on return rather than drain to EOF.
    pub(in crate::executor) fn function_call_stdin(
        &mut self,
        call_cmd: &CommandNode,
    ) -> Result<(Option<String>, bool, Option<FunctionCallStdinBinding>), ExecuteError> {
        self.apply_comsub_stdin_writeback();
        if call_cmd.redirect_in.is_none()
            && call_cmd.heredoc.is_none()
            && call_cmd.heredoc_body.is_none()
            && call_cmd.here_string.is_none()
            && call_cmd.here_string_carrier.is_none()
            && call_cmd.heredoc_redirects.is_empty()
            && call_cmd.redirects.is_empty()
            && !self.shell_state.env_vars.contains_key(FUNCTION_STDIN)
            && self.virtual_fd_stdin_remaining(0).is_none()
        {
            return Ok((None, false, None));
        }
        let carves_parent_stdin = call_cmd.redirect_in.is_none()
            && call_cmd.heredoc.is_none()
            && call_cmd.here_string.is_none()
            && self.virtual_fd_stdin_remaining(0).is_none()
            && self.shell_state.env_vars.contains_key(FUNCTION_STDIN);
        let Some(redirect) = &call_cmd.redirect_in else {
            // rubash#1703: when fd 0 is a live File endpoint (a compound
            // command's `< file` binding), a call without its own stdin
            // redirection inherits that descriptor unchanged — GNU
            // execute_function (execute_cmd.c:5181, body run at :5395)
            // executes the body in-process on the caller's descriptors,
            // and only a call's own redirections rebind fd 0, via
            // do_redirections RX_UNDOABLE (execute_cmd.c:854), undone on
            // return. Snapshotting the endpoint through
            // stdin_string_for_command read_to_end's the shared-offset
            // dup to EOF, and the staged text is then shadowed by the
            // fd-table endpoint for every body reader — so the bytes are
            // consumed AND discarded, and a `while read …; do f; done
            // < file` loop ends after the line on which f was first
            // called. Stage no text: the body reads the shared cursor
            // through the fd table.
            // The "call carries a stdin body of its own" judgment is
            // made over the same stores stdin_string_for_command_mut
            // consults — the fd-0 winner over `redirects`, with the
            // legacy fields and the parallel `heredoc_redirects` store
            // as fallback (the shape apply_external_stdin_redirect
            // already uses) — so this guard and the consumer below can
            // never disagree about whether the call brought a body.
            // The two decisions that use it are the early return here
            // (no body: stage nothing) and the fd-0 binding further
            // down (body present: bind it, do not just stage it).
            let call_has_own_stdin_body =
                match crate::executor::shell_options::fd0_stdin_redirect_winner(call_cmd) {
                    Some(kind) => matches!(
                        kind,
                        crate::parser::RedirectKind::HereDoc
                            | crate::parser::RedirectKind::HereString
                    ),
                    None => {
                        call_cmd.heredoc.is_some()
                            || call_cmd.here_string.is_some()
                            || call_cmd
                                .heredoc_redirects
                                .iter()
                                // rubash#3894: a `{var}<<` twin binds an
                                // allocated fd, never fd 0 — it is not
                                // an fd-0 stdin body of the call.
                                .any(|redirect| {
                                    redirect.fd_var.is_none()
                                        && (redirect.fd.is_none() || redirect.fd == Some(0))
                                })
                    }
                };
            if !call_has_own_stdin_body
                && matches!(
                    self.fd_table.read_endpoint(0),
                    Some(FdReadEndpoint::File(_))
                )
            {
                return Ok((None, false, None));
            }
            if let Some(input) = self.stdin_string_for_command_mut(call_cmd) {
                // A call's own heredoc/here-string body is normally
                // staged as FUNCTION_STDIN text, but a live fd-0
                // endpoint shadows the mirror for every body reader:
                // read_input_for_command_inner serves a non-null File
                // endpoint first because its cursor is the persistent
                // one, and a Text/ProcessSubstitution endpoint (an
                // enclosing call's bound body, a loop's staged input)
                // is served before the mirror as well — so the body
                // would read the caller's stream instead of its
                // heredoc. GNU do_redirections (redir.c:854,
                // RX_UNDOABLE, applied by execute_function) rebinds
                // fd 0 itself for the body's duration — do the same:
                // park the body on fd 0 as a text endpoint and let the
                // caller's binding restore reinstate the caller's
                // endpoint, shared cursor untouched, when the body
                // returns. The null device is exempt: the read path
                // falls through it to the mirror, so text staging
                // already works there.
                let fd0_endpoint_shadows_mirror = match self.fd_table.read_endpoint(0) {
                    Some(FdReadEndpoint::File(ref file)) => {
                        !crate::executor::is_null_device(&file.path.to_string_lossy())
                    }
                    Some(
                        FdReadEndpoint::Text(_)
                        | FdReadEndpoint::ProcessSubstitution(_)
                        | FdReadEndpoint::CoprocStdout { .. },
                    ) => true,
                    _ => false,
                };
                if call_has_own_stdin_body && fd0_endpoint_shadows_mirror {
                    // rubash#3727: kernel-dup save, not a bare Rc clone -- the bind below retires fd 0's displaced descriptor (FdTable::saved_entry).
                    let saved = self.fd_table.saved_entry(0)?;
                    self.fd_table
                        .open_input(0, FdReadEndpoint::text(input), false);
                    return Ok((
                        None,
                        false,
                        Some(FunctionCallStdinBinding {
                            entry: saved,
                            env: Vec::new(),
                        }),
                    ));
                }
                return Ok((Some(input), carves_parent_stdin, None));
            }
            // A shell script read through `< file` still has the unread
            // portion of that virtual stdin available to commands it invokes.
            // The nested shell must consume it instead of the host process
            // stdin (for example, input-line.sh/input-line.sub).
            if let Some(input) = self.shell_state.env_vars.get(FUNCTION_STDIN) {
                let offset = self
                    .shell_state
                    .env_vars
                    .get(FUNCTION_STDIN_OFFSET)
                    .and_then(|value| value.parse::<usize>().ok())
                    .unwrap_or(0);
                return Ok((
                    Some(input.get(offset..).unwrap_or_default().to_string()),
                    true,
                    None,
                ));
            }
            return Ok((self.virtual_fd_stdin_remaining(0), false, None));
        };
        if redirect.fd.unwrap_or(0) != 0 {
            return Ok((None, false, None));
        }
        let target = self.expand_redirect_target(redirect);
        if is_closed_redirect_target(&target) {
            return Ok((None, false, None));
        }
        // rubash#2249: a `<>` call redirect is GNU's r_input_output
        // (make_cmd.c:682-683 — the redirect's flags are O_RDWR|O_CREAT;
        // redir.c:725 redir_open performs the open): ONE descriptor open
        // for reading AND writing. The binds below must therefore
        // install a write endpoint alongside the read endpoint on fd 0,
        // or a body write like `echo x >&0` fails Bad file descriptor —
        // only the read half was modelled. set_fd_readwrite_file is the
        // category face every other `<>` site routes through; this path
        // keeps its own #2240 operand ladder but mirrors that face's
        // endpoint pair (FileFd::open_readwrite_pair — one open file
        // description, shared offset) and its env bookkeeping.
        let readwrite = redirect.kind == crate::parser::RedirectKind::ReadWrite;
        // GNU execute_cmd.c:5269-5278 (execute_function) applies the call's
        // redirections to real descriptors for the body's duration
        // (redir.c do_redirections, unwound on return). Endpoints with no
        // EOF — CON via /dev/tty, a fifo, an fd alias — cannot be slurped
        // into FUNCTION_STDIN: read_to_string blocks forever waiting for a
        // console EOF that never comes (test.tests `t -t 0 < /dev/tty`
        // hung). Bind fd 0 to the live endpoint instead so the body's
        // readers reach it through fd_table.
        if let Some(source_fd) = redirect_target_fd(&target) {
            if self.fd_table.is_open_for_read(source_fd)
                || self.fd_table.read_endpoint(source_fd).is_some()
            {
                // rubash#3727: kernel-dup save, not a bare Rc clone -- the bind below retires fd 0's displaced descriptor (FdTable::saved_entry).
                let saved = self.fd_table.saved_entry(0)?;
                // rubash#2256: a spelling target (`< /dev/fd/N`, not the
                // `<&N` dup instruction) on a regular-file endpoint
                // binds a FRESH open of the target for the call's
                // duration — the source fd's offset does not move.
                if !readwrite
                    && !matches!(redirect.kind, crate::parser::RedirectKind::DuplicateInput)
                    && self.bind_fd0_fresh_alias(source_fd)
                {
                    return Ok((
                        None,
                        false,
                        Some(FunctionCallStdinBinding {
                            entry: saved,
                            env: Vec::new(),
                        }),
                    ));
                }
                if self.fd_table.dup_input(0, source_fd).is_ok() {
                    return Ok((
                        None,
                        false,
                        Some(FunctionCallStdinBinding {
                            entry: saved,
                            env: Vec::new(),
                        }),
                    ));
                }
            }
            return Ok((None, false, None));
        }
        // rubash#2124: a /dev/tcp|udp call target is not a filesystem
        // object — the metadata classification below fell through to
        // the non-regular arm and FileFd::open_read reported it
        // ENOENT. GNU redir.c do_redirections connects it (redir_open
        // -> netopen) and binds it on fd 0 for the body's duration.
        // open_net_redirect's error already carries the path-shaped
        // message (the connect pre-line was emitted by the connect).
        if crate::special_paths::is_net_redirect_target(&target) {
            let file = self.open_net_redirect(&target)?;
            // rubash#3727: kernel-dup save, not a bare Rc clone -- the bind below retires fd 0's displaced descriptor (FdTable::saved_entry).
            let saved = self.fd_table.saved_entry(0)?;
            // rubash#2249: a connected socket is one descriptor in both
            // directions (redir.c netopen), so a `<>` net call binds
            // the same FileFd as fd 0's write endpoint too.
            let file_fd = FileFd::from_redirect_file(file, target.clone().into());
            let env = if readwrite {
                // rubash#3655: one O_RDWR description — a single
                // open_readwrite install, not an input bind followed
                // by an output bind (the second would retire the
                // first).
                self.fd_table.open_readwrite(
                    0,
                    FdReadEndpoint::File(file_fd.clone()),
                    FdWriteEndpoint::File(file_fd),
                    false,
                );
                self.save_and_apply_fd0_readwrite_env(&target)
            } else {
                self.fd_table
                    .open_input(0, FdReadEndpoint::File(file_fd), false);
                Vec::new()
            };
            return Ok((
                None,
                false,
                Some(FunctionCallStdinBinding { entry: saved, env }),
            ));
        }
        // rubash#2240: resolve the operand with the same ladder every
        // other input face uses (open_input_redirect,
        // open_compound_numbered_input_redirects): map the spelling,
        // apply the virtual-root .exe resolution, then anchor a
        // relative result at the SESSION cwd. GNU keeps exactly one
        // cwd — cd moves the process's (builtins/cd.def
        // change_to_directory -> chdir) and execute_function's
        // do_redirections opens the expanded word with redir_open's
        // plain open — so a relative operand lands in the directory
        // the shell most recently cd'd to. Under G-02 the process cwd
        // never moves after startup, so the bare mapped path this
        // replaces resolved against the STARTUP directory: a function
        // call's `< file` missed files sitting in the current
        // directory after any cd (the #2211 disease, on the
        // function-call path #2211's fix did not cover). The empty
        // word stays un-joined: it names nothing in any directory,
        // and joining it would manufacture the session directory
        // itself (the #2211 empty-operand rule).
        let path = if target.is_empty() {
            shell_path_to_windows(&target, &self.shell_state.env_vars)
        } else {
            self.session_path(crate::executor::path::windows_operand_file_path(
                shell_path_to_windows(&target, &self.shell_state.env_vars),
                &self.shell_state.env_vars,
            ))
        };
        if !std::fs::metadata(&path)
            .map(|m| m.is_file())
            .unwrap_or(false)
        {
            // GNU redir.c redirection_error prints the failing target
            // (`script: line N: /path: No such file or directory`), so the
            // open error travels with its target (issue #250 message shape).
            if readwrite {
                // rubash#2249: devices and fifos under `<>` take the
                // read-write pair (GNU redir_open with O_RDWR: a fifo
                // opens without waiting for a peer, /dev/tty takes the
                // CON split inside open_readwrite_pair); a directory
                // fails the pair open just as GNU's O_RDWR open fails.
                let (read_file, write_file) = FileFd::open_readwrite_pair(path.clone())
                    .map_err(|error| crate::posix_errors::path_error(&target, error))?;
                // rubash#3727: kernel-dup save, not a bare Rc clone -- the bind below retires fd 0's displaced descriptor (FdTable::saved_entry).
                let saved = self.fd_table.saved_entry(0)?;
                // rubash#3655: one description, one install.
                self.fd_table.open_readwrite(
                    0,
                    FdReadEndpoint::File(read_file),
                    FdWriteEndpoint::File(write_file),
                    false,
                );
                let env = self.save_and_apply_fd0_readwrite_env(&target);
                return Ok((
                    None,
                    false,
                    Some(FunctionCallStdinBinding { entry: saved, env }),
                ));
            }
            let file = FileFd::open_read(path.clone())
                .map_err(|error| crate::posix_errors::path_error(&target, error))?;
            // rubash#3727: kernel-dup save, not a bare Rc clone -- the bind below retires fd 0's displaced descriptor (FdTable::saved_entry).
            let saved = self.fd_table.saved_entry(0)?;
            self.fd_table
                .open_input(0, FdReadEndpoint::File(file), false);
            return Ok((
                None,
                false,
                Some(FunctionCallStdinBinding {
                    entry: saved,
                    env: Vec::new(),
                }),
            ));
        }
        // A `<(cmd)` temp path is a draining stream, not a replayable
        // file — serve the shared remainder (subst.c:7143). Ordinary files
        // stay as real descriptors so a child inherits the open file
        // description and its shared offset (redir.c:1169-1170).
        if let Some(bytes) = self.procsub_stream_take(&path) {
            return Ok((
                Some(crate::executor::substitution_metadata::bytes_to_shell_text(
                    &bytes,
                )),
                false,
                None,
            ));
        }
        if readwrite {
            // rubash#2249: a regular file under `<>` binds the
            // read-write pair on ONE open file description, so a body
            // read and a body write share one offset exactly like
            // GNU's single descriptor (oracle probe: read 2 bytes via
            // head, then a write lands at offset 2, not at 0).
            let (read_file, write_file) = FileFd::open_readwrite_pair(path)
                .map_err(|error| crate::posix_errors::path_error(&target, error))?;
            // rubash#3727: kernel-dup save, not a bare Rc clone -- the bind below retires fd 0's displaced descriptor (FdTable::saved_entry).
            let saved = self.fd_table.saved_entry(0)?;
            // rubash#3655: one description, one install.
            self.fd_table.open_readwrite(
                0,
                FdReadEndpoint::File(read_file),
                FdWriteEndpoint::File(write_file),
                false,
            );
            let env = self.save_and_apply_fd0_readwrite_env(&target);
            return Ok((
                None,
                false,
                Some(FunctionCallStdinBinding { entry: saved, env }),
            ));
        }
        let file = FileFd::open_read(path)
            .map_err(|error| crate::posix_errors::path_error(&target, error))?;
        // rubash#3727: kernel-dup save, not a bare Rc clone -- the bind below retires fd 0's displaced descriptor (FdTable::saved_entry).
        let saved = self.fd_table.saved_entry(0)?;
        self.fd_table
            .open_input(0, FdReadEndpoint::File(file), false);
        Ok((
            None,
            false,
            Some(FunctionCallStdinBinding {
                entry: saved,
                env: Vec::new(),
            }),
        ))
    }

    /// rubash#2249: env bookkeeping for a function call's `<>` fd-0
    /// bind, mirroring set_fd_readwrite_file: fd 0's output-channel
    /// keys must name the bound target for the body's duration.
    /// Returns the displaced values so restore_function_call_fd0 can
    /// reinstate them — the env half of the undo contract, which the
    /// saved table entry alone does not carry.
    fn save_and_apply_fd0_readwrite_env(&mut self, target: &str) -> Vec<(String, Option<String>)> {
        let keys = [
            fd_output_key(0),
            fd_closed_key(0),
            fd_output_process_substitution_key(0),
        ];
        let saved: Vec<(String, Option<String>)> = keys
            .iter()
            .map(|key| (key.clone(), self.shell_state.env_vars.get(key).cloned()))
            .collect();
        self.shell_state.env_vars.remove(&fd_closed_key(0));
        self.shell_state
            .env_vars
            .remove(&fd_output_process_substitution_key(0));
        self.shell_state
            .env_vars
            .insert(fd_output_key(0), target.to_string());
        saved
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
