use super::super::*;
use super::FunctionCallStdinBinding;

impl Executor {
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
        self.function_file_stdin(redirect)
    }

    pub(in crate::executor) fn function_file_stdin(
        &mut self,
        redirect: &Redirect,
    ) -> Result<(Option<String>, bool, Option<FunctionCallStdinBinding>), ExecuteError> {
        // A stored definition still carries the parser's substitution
        // span. GNU redir.c:298 -> subst.c:6362 forks its producer here,
        // before a filename lookup. A quoted lookalike remains a path.
        if let Some(source) = redirect
            .target
            .strip_prefix("<(")
            .and_then(|s| s.strip_suffix(')'))
            .filter(|_| crate::executor::external_setup::redirect_target_span_is_recorded(redirect))
        {
            let reader = self
                .spawn_input_process_substitution_child(
                    source,
                    self.ambient_line.get(),
                    &[],
                    0,
                    None,
                )
                .ok_or_else(|| {
                    std::io::Error::other("cannot make child for process substitution")
                })?;
            // Spawning may promote the caller's text stdin to a shared
            // file. Save that endpoint and its cursor after the promotion.
            let saved = self.fd_table.saved_entry(0)?;
            let env = [FUNCTION_STDIN, FUNCTION_STDIN_OFFSET]
                .into_iter()
                .map(|key| (key.to_string(), self.shell_state.env_vars.remove(key)))
                .collect();
            self.fd_table
                .open_input(0, FdReadEndpoint::File(reader), false);
            return Ok((
                None,
                false,
                Some(FunctionCallStdinBinding { entry: saved, env }),
            ));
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
}
