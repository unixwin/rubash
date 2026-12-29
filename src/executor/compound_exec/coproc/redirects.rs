use super::fd_helpers::*;
use crate::executor::*;

impl Executor {
    /// Applies the coproc command's output redirects to the child
    /// in list order, on top of its stdin body / input redirect.
    /// Returns Proceed (carrying the displaced pipe writer, if any)
    /// to continue to spawn, or Declined when a redirect was
    /// refused after reporting its diagnostic through the fd-2
    /// binding in force at the failure point (rubash#4170: the
    /// caller then registers a stillborn coproc and the statement
    /// reports 0, per execute_cmd.c:2592).
    pub(super) fn apply_coproc_redirects(
        &mut self,
        cmd: &CommandNode,
        child: &mut Command,
        stdin_reader: std::io::PipeReader,
        stdout_writer: std::io::PipeWriter,
        stderr_forward: &Option<CoprocStderrForwardTarget>,
    ) -> Result<CoprocRedirectOutcome, ExecuteError> {
        // rubash#1651: a memory-backed stdin body (here-string,
        // heredoc) that wins fd 0 replaces the coproc pipe as the
        // child's stdin. GNU redir.c do_redirections binds fd 0
        // to the body before the child runs, so the coproc
        // consumes it and exits; the old code left the child on
        // the pipe and `coproc cat <<< hi` blocked forever. The
        // body rides a pre-filled pipe (writer thread: a body
        // larger than the pipe buffer must not block the spawn
        // waiting for a reader that does not exist yet; EPIPE
        // when the child exits early is ignored). Only
        // HereDoc/HereString winners take this path: `< file`
        // keeps the real-file path below, and `<&N` dups keep
        // the pipe — streaming a dup through a string buffer
        // would change blocking behavior. When the body wins,
        // it outranks redirect_in (GNU left-to-right order: the
        // last fd-0 redirect wins).
        let mut body_stdin: Option<std::process::Stdio> = None;
        if let Some(text) = self.coproc_stdin_body(cmd) {
            use std::io::Write as _;
            if let Ok((reader, mut writer)) = std::io::pipe() {
                std::thread::spawn(move || {
                    let _ = writer.write_all(text.as_bytes());
                });
                #[cfg(windows)]
                {
                    use std::os::windows::io::{FromRawHandle as _, IntoRawHandle as _};
                    let handle = reader.into_raw_handle();
                    body_stdin = Some(std::process::Stdio::from(unsafe {
                        std::fs::File::from_raw_handle(handle)
                    }));
                }
                #[cfg(unix)]
                {
                    use std::os::unix::io::{FromRawFd as _, IntoRawFd as _};
                    let fd = reader.into_raw_fd();
                    body_stdin = Some(std::process::Stdio::from(unsafe {
                        std::fs::File::from_raw_fd(fd)
                    }));
                }
            }
        }
        // rubash#4170: the fd-0 disposition the walk reaches —
        // a redirect_in binding recorded here and applied to the
        // child at the Proceed end (or handed to the stillborn
        // child on a Declined return), with the precedence
        // body > redirect_in > coproc pipe reader.
        let mut stdin_override: Option<Stdio> = None;
        if body_stdin.is_none() {
            if let Some(redirect) = &cmd.redirect_in {
                if redirect.fd.unwrap_or(0) == 0 {
                    // rubash#4099: same gate as the ordered loop
                    // below — an erroring input word must not reach
                    // the silent expander (see there). rubash#4170:
                    // the pre-pass runs before any list entry can
                    // rebind fd 2, so the diagnostic goes to the
                    // process stderr (GNU's child inherits the
                    // shell's fd 2 here) and an open failure takes
                    // the same Declined disposition as the loop's.
                    if let Some((name, message, _)) = self.redirect_word_expansion_error(redirect) {
                        eprintln!("{}{}: {}", self.error_prefix(), name, message);
                        return Ok(CoprocRedirectOutcome::Declined {
                            child_stdout: CoprocFdSpec::Pipe(stdout_writer).into_stdio(),
                            child_stdin: coproc_doomed_stdin(
                                body_stdin,
                                stdin_override,
                                stdin_reader,
                            ),
                            displaced_writer: None,
                        });
                    }
                    let target = self.expand_redirect_target(redirect);
                    if is_closed_redirect_target(&target) {
                        stdin_override = Some(Stdio::null());
                    } else if redirect_target_fd(&target).is_none() {
                        let file = match self.open_input_redirect(&target) {
                            Ok(file) => file,
                            Err(error) => {
                                eprintln!(
                                    "{}{}",
                                    self.error_prefix(),
                                    crate::posix_errors::message(&error)
                                );
                                return Ok(CoprocRedirectOutcome::Declined {
                                    child_stdout: CoprocFdSpec::Pipe(stdout_writer).into_stdio(),
                                    child_stdin: coproc_doomed_stdin(
                                        body_stdin,
                                        stdin_override,
                                        stdin_reader,
                                    ),
                                    displaced_writer: None,
                                });
                            }
                        };
                        stdin_override = Some(Stdio::from(file));
                    }
                }
            }
        }

        // rubash#1644/#1655 (transplanted from PR #1695 by
        // a-rookie-of-C-language): the coproc command's OUTPUT
        // redirects apply to the child in GNU's left-to-right order
        // — redir.c do_redirections runs in the forked child after
        // the coproc pipes are dup'd. The old code only handled the
        // single-field file redirects and dropped every dup (`>&2`
        // never reached the child: a simple command's output landed
        // in the coproc pipe instead of the shell's stderr, and a
        // named group's output sat in the pipe unread — lost
        // entirely). The ordered loop below replaces the field
        // blocks, which additionally misread `>file 2>&1` (the
        // `2>&1` arrived as a bogus Append field). Input kinds are
        // skipped here: stdin is handled above (redirect_in) and by
        // the stdin body.
        //
        // rubash#2200: numbered fds (>= 3) are bound during the
        // same walk into extra_bindings below. GNU's coproc child
        // applies do_redirections for ANY fd in the forked child
        // (execute_cmd.c:4244), so a construct-level `3>file` is
        // live in the body; rubash's spawn model has no fork, so
        // the bindings ride the __RUBASH_FD_* env channel to a
        // respawned child (init.rs restores them) and raw-fd pins
        // to a direct child — see the transport build after the
        // loop. The fd-1/2 spec paths are tracked alongside so a
        // dup FROM a spec can label its binding.
        //
        // rubash#1632/#4008 interplay: the fd-1 spec starts as the
        // coproc pipe writer; whenever a redirect replaces it,
        // replace_coproc_out_spec hands the writer back as the
        // displaced writer (held by the caller for the body's
        // redirect scope — GNU's save slot dies with the child, so
        // the caller drops it at apply-equivalent time or at the
        // child's exit) instead of dropping it here.
        let mut out_spec = CoprocFdSpec::Pipe(stdout_writer);
        let mut displaced_writer: Option<std::io::PipeWriter> = None;
        // The child's stderr target, for dup resolution only: the
        // caller has already set child.stderr (the direct endpoint
        // or the forwarder's pipe), so this spec mirrors where
        // stderr WOULD go; it is applied to the child only when an
        // err redirect touches fd 2.
        let mut err_spec = match stderr_forward {
            Some(CoprocStderrForwardTarget::Stdout) => {
                CoprocFdSpec::File(dup_coproc_process_fd(1)?)
            }
            Some(CoprocStderrForwardTarget::File(path)) => {
                // The forwarder itself append-opens this path per
                // chunk, so an append open here lands in the same
                // file with the same semantics.
                CoprocFdSpec::File(crate::fd::RedirectFile::from(open_redirect_append(path)?))
            }
            None => self.coproc_stderr_direct_spec()?,
        };
        let mut err_touched = false;
        // rubash#2200: session paths behind the fd-1/2 File specs
        // (labels for dup bindings), and the numbered-fd bindings.
        let mut out_path: Option<PathBuf> = None;
        let mut err_path: Option<PathBuf> = match &stderr_forward {
            Some(CoprocStderrForwardTarget::File(path)) => Some(path.clone()),
            _ => None,
        };
        let mut extra_bindings: std::collections::BTreeMap<u32, CoprocFdBinding> =
            std::collections::BTreeMap::new();
        // rubash#4518: GNU's coproc child is a fork (execute_cmd.c:2546), so
        // it inherits open ambient fds >= 3 from the parent shell's fd table
        // before applying the coproc's own redirections (which then override
        // or close any slot they touch). Skip walk save slots and other
        // coproc pipe endpoints (holding another coproc's pipe ends would
        // delay EOF).
        // rubash#4696: promote ambient fd >= 3 here-string/heredoc Text
        // endpoints to OS-backed FileFd in place so parent and coproc child
        // share one OS file offset.
        self.promote_ambient_text_fds();
        for (fd, entry) in &self.fd_table.entries {
            if *fd < 3 || entry.closed || self.fd_is_walk_save_slot(*fd) {
                continue;
            }
            let read_file = match &entry.read {
                Some(FdReadEndpoint::File(file)) => Some(file.clone()),
                Some(FdReadEndpoint::Text(_)) => self.materialize_ambient_text_fd(*fd),
                _ => None,
            };
            let write_file = match &entry.write {
                Some(FdWriteEndpoint::File(file)) => Some(file.clone()),
                _ => None,
            };
            match (read_file, write_file) {
                (Some(read), Some(write)) if Rc::ptr_eq(&read, &write) => {
                    extra_bindings.insert(
                        *fd,
                        CoprocFdBinding::File {
                            file: read,
                            read: true,
                            write: true,
                        },
                    );
                }
                (Some(read), None) => {
                    extra_bindings.insert(
                        *fd,
                        CoprocFdBinding::File {
                            file: read,
                            read: true,
                            write: false,
                        },
                    );
                }
                (None, Some(write)) => {
                    extra_bindings.insert(
                        *fd,
                        CoprocFdBinding::File {
                            file: write,
                            read: false,
                            write: true,
                        },
                    );
                }
                (Some(read), Some(_write)) => {
                    extra_bindings.insert(
                        *fd,
                        CoprocFdBinding::File {
                            file: read,
                            read: true,
                            write: false,
                        },
                    );
                }
                (None, None) => {}
            }
        }
        for redirect in &cmd.redirects {
            // rubash#4099: a redirect word carrying a parameter-
            // expansion error (nounset hit, `${x:?}`, bad
            // substitution) is adjudicated before the silent
            // expander can manufacture a bogus target from it (the
            // `:?` message text opened as a file, a nounset word's
            // empty expansion opened as the session directory).
            // GNU applies the coproc child's redirections in the
            // forked child (execute_cmd.c:2555 execute_in_subshell),
            // where the error is reported and only the child dies;
            // this parent walk's counterpart is the Declined
            // disposition the ambiguous-redirect arms below already
            // use: report the diagnostic once — through the fd-2
            // binding in force at this point in the list, as GNU's
            // child reports through its bound fd 2 (rubash#4170) —
            // and let the caller register a stillborn coproc.
            if let Some((name, message, _)) = self.redirect_word_expansion_error(redirect) {
                write_coproc_redirect_diagnostic(
                    &err_spec,
                    &format!("{}{}: {}\n", self.error_prefix(), name, message),
                );
                return Ok(CoprocRedirectOutcome::Declined {
                    child_stdout: out_spec.into_stdio(),
                    child_stdin: coproc_doomed_stdin(body_stdin, stdin_override, stdin_reader),
                    displaced_writer,
                });
            }
            let target = self.expand_redirect_target(redirect);
            match redirect.kind {
                crate::parser::RedirectKind::Output
                | crate::parser::RedirectKind::ClobberOutput => {
                    let Some(file) = coproc_open_or_report(
                        self.create_redirect_output_for(Some(redirect), &target, redirect.clobber),
                        &err_spec,
                        &self.error_prefix(),
                    ) else {
                        return Ok(CoprocRedirectOutcome::Declined {
                            child_stdout: out_spec.into_stdio(),
                            child_stdin: coproc_doomed_stdin(
                                body_stdin,
                                stdin_override,
                                stdin_reader,
                            ),
                            displaced_writer,
                        });
                    };
                    let fd = redirect.fd.unwrap_or(1);
                    match fd {
                        1 => {
                            replace_coproc_out_spec(
                                &mut out_spec,
                                CoprocFdSpec::File(file),
                                &mut displaced_writer,
                            );
                            out_path = Some(self.session_path(
                                crate::executor::path::shell_path_to_windows_for_write(
                                    &target,
                                    &self.shell_state.env_vars,
                                ),
                            ));
                        }
                        2 => {
                            err_spec = CoprocFdSpec::File(file);
                            err_touched = true;
                            err_path = Some(self.session_path(
                                crate::executor::path::shell_path_to_windows_for_write(
                                    &target,
                                    &self.shell_state.env_vars,
                                ),
                            ));
                        }
                        _ => {
                            // rubash#2200: the file was already
                            // created by the open above (as before);
                            // now the binding is kept for the child
                            // instead of being dropped.
                            extra_bindings.insert(
                                fd,
                                CoprocFdBinding::File {
                                    file: FileFd::from_redirect_file(
                                        file,
                                        self.session_path(
                                            crate::executor::path::shell_path_to_windows_for_write(
                                                &target,
                                                &self.shell_state.env_vars,
                                            ),
                                        ),
                                    ),
                                    read: false,
                                    write: true,
                                },
                            );
                        }
                    }
                }
                crate::parser::RedirectKind::Append => {
                    let session_target =
                        self.session_path(self.redirect_target_filesystem_path_for_write(&target));
                    let Some(file) = coproc_open_or_report(
                        open_redirect_append(&session_target).map(crate::fd::RedirectFile::from),
                        &err_spec,
                        &self.error_prefix(),
                    ) else {
                        return Ok(CoprocRedirectOutcome::Declined {
                            child_stdout: out_spec.into_stdio(),
                            child_stdin: coproc_doomed_stdin(
                                body_stdin,
                                stdin_override,
                                stdin_reader,
                            ),
                            displaced_writer,
                        });
                    };
                    let fd = redirect.fd.unwrap_or(1);
                    match fd {
                        1 => {
                            replace_coproc_out_spec(
                                &mut out_spec,
                                CoprocFdSpec::File(file),
                                &mut displaced_writer,
                            );
                            out_path = Some(session_target);
                        }
                        2 => {
                            err_spec = CoprocFdSpec::File(file);
                            err_touched = true;
                            err_path = Some(session_target);
                        }
                        _ => {
                            extra_bindings.insert(
                                fd,
                                CoprocFdBinding::File {
                                    file: FileFd::from_redirect_file(file, session_target),
                                    read: false,
                                    write: true,
                                },
                            );
                        }
                    }
                }
                crate::parser::RedirectKind::CombinedOutput => {
                    let Some(file) = coproc_open_or_report(
                        self.create_redirect_output_for(Some(redirect), &target, redirect.clobber),
                        &err_spec,
                        &self.error_prefix(),
                    ) else {
                        return Ok(CoprocRedirectOutcome::Declined {
                            child_stdout: out_spec.into_stdio(),
                            child_stdin: coproc_doomed_stdin(
                                body_stdin,
                                stdin_override,
                                stdin_reader,
                            ),
                            displaced_writer,
                        });
                    };
                    let shared = file.try_clone()?;
                    replace_coproc_out_spec(
                        &mut out_spec,
                        CoprocFdSpec::File(file),
                        &mut displaced_writer,
                    );
                    err_spec = CoprocFdSpec::File(shared);
                    err_touched = true;
                    let session_target =
                        self.session_path(self.redirect_target_filesystem_path(&target));
                    out_path = Some(session_target.clone());
                    err_path = Some(session_target);
                }
                crate::parser::RedirectKind::CombinedAppend => {
                    let session_target =
                        self.session_path(self.redirect_target_filesystem_path_for_write(&target));
                    let Some(file) = coproc_open_or_report(
                        open_redirect_append(&session_target).map(crate::fd::RedirectFile::from),
                        &err_spec,
                        &self.error_prefix(),
                    ) else {
                        return Ok(CoprocRedirectOutcome::Declined {
                            child_stdout: out_spec.into_stdio(),
                            child_stdin: coproc_doomed_stdin(
                                body_stdin,
                                stdin_override,
                                stdin_reader,
                            ),
                            displaced_writer,
                        });
                    };
                    let shared = file.try_clone()?;
                    replace_coproc_out_spec(
                        &mut out_spec,
                        CoprocFdSpec::File(file),
                        &mut displaced_writer,
                    );
                    err_spec = CoprocFdSpec::File(shared);
                    err_touched = true;
                    out_path = Some(session_target.clone());
                    err_path = Some(session_target);
                }
                crate::parser::RedirectKind::CloseOutput => {
                    let fd = redirect.fd.unwrap_or(1);
                    match fd {
                        1 => {
                            replace_coproc_out_spec(
                                &mut out_spec,
                                CoprocFdSpec::Null,
                                &mut displaced_writer,
                            );
                            out_path = None;
                        }
                        2 => {
                            err_spec = CoprocFdSpec::Null;
                            err_touched = true;
                            err_path = None;
                        }
                        _ => {
                            extra_bindings.insert(fd, CoprocFdBinding::Closed);
                        }
                    }
                }
                crate::parser::RedirectKind::DuplicateOutput => {
                    let fd = redirect.fd.unwrap_or(1);
                    if fd >= 3 {
                        // rubash#2200: a numbered target binds from
                        // the walk state (bindings, specs, fd
                        // table) instead of being dropped. A
                        // non-numeric, non-close target is an
                        // ambiguous redirect in GNU (the `>&word`
                        // shared-file form exists only for fd 1,
                        // redir.c r_err_and_out) — the same
                        // diagnostic and Declined disposition as
                        // the fd-2 word arm below.
                        if !is_closed_redirect_target(&target)
                            && redirect_target_fd_and_move(&target).is_none()
                        {
                            let raw_word = redirect
                                .target_metadata
                                .raw
                                .strip_prefix('&')
                                .unwrap_or(&redirect.target_metadata.raw);
                            write_coproc_redirect_diagnostic(
                                &err_spec,
                                &format!(
                                    "{}{}: ambiguous redirect\n",
                                    self.error_prefix(),
                                    raw_word
                                ),
                            );
                            return Ok(CoprocRedirectOutcome::Declined {
                                child_stdout: out_spec.into_stdio(),
                                child_stdin: coproc_doomed_stdin(
                                    body_stdin,
                                    stdin_override,
                                    stdin_reader,
                                ),
                                displaced_writer,
                            });
                        }
                        let outcome = coproc_numbered_dup_binding(
                            &self.fd_table,
                            &mut extra_bindings,
                            &out_spec,
                            &err_spec,
                            &out_path,
                            &err_path,
                            fd,
                            &target,
                            true,
                        );
                        if let CoprocDupBind::Bound(Some(source)) = outcome {
                            // Move form with an fd-1/2 source: the
                            // helper bound the target; the source
                            // spec still closes here.
                            if source == 1 {
                                replace_coproc_out_spec(
                                    &mut out_spec,
                                    CoprocFdSpec::Null,
                                    &mut displaced_writer,
                                );
                                out_path = None;
                            } else {
                                err_spec = CoprocFdSpec::Null;
                                err_touched = true;
                                err_path = None;
                            }
                        }
                        continue;
                    }
                    if fd != 1 && fd != 2 {
                        continue;
                    }
                    if is_closed_redirect_target(&target) {
                        match fd {
                            1 => {
                                replace_coproc_out_spec(
                                    &mut out_spec,
                                    CoprocFdSpec::Null,
                                    &mut displaced_writer,
                                );
                                out_path = None;
                            }
                            _ => {
                                err_spec = CoprocFdSpec::Null;
                                err_touched = true;
                                err_path = None;
                            }
                        }
                        continue;
                    }
                    if let Some((source_fd, move_source)) = redirect_target_fd_and_move(&target) {
                        // A dup of an fd onto itself is a no-op in
                        // GNU, and the move form's self-close is
                        // excepted (rubash#1236): leave both specs
                        // untouched.
                        if source_fd == fd {
                            continue;
                        }
                        // rubash#2200: a numbered SOURCE resolves
                        // through this walk's bindings and the
                        // parent fd table (coproc_source_spec);
                        // before, it hit the catch-all and the dup
                        // was dropped.
                        let (spec, source_path) = match source_fd {
                            1 => (out_spec.dup()?, out_path.clone()),
                            2 => (err_spec.dup()?, err_path.clone()),
                            _ => {
                                match coproc_source_spec(&self.fd_table, &extra_bindings, source_fd)
                                {
                                    Some(pair) => pair,
                                    None => continue,
                                }
                            }
                        };
                        match fd {
                            1 => {
                                replace_coproc_out_spec(&mut out_spec, spec, &mut displaced_writer);
                                out_path = source_path;
                            }
                            _ => {
                                err_spec = spec;
                                err_touched = true;
                                err_path = source_path;
                            }
                        }
                        // GNU `>&M-` moves: the source closes in
                        // the child after the dup — except a
                        // self-move, handled above (rubash#1236).
                        if move_source {
                            match source_fd {
                                1 => {
                                    replace_coproc_out_spec(
                                        &mut out_spec,
                                        CoprocFdSpec::Null,
                                        &mut displaced_writer,
                                    );
                                    out_path = None;
                                }
                                2 => {
                                    err_spec = CoprocFdSpec::Null;
                                    err_touched = true;
                                    err_path = None;
                                }
                                _ => {
                                    if extra_bindings.contains_key(&source_fd) {
                                        extra_bindings.insert(source_fd, CoprocFdBinding::Closed);
                                    }
                                }
                            }
                        }
                        continue;
                    }
                    // Non-numeric word target.
                    if fd == 1 {
                        // GNU redir.c:832-838 r_err_and_out:
                        // `>&word` / `1>&word` opens ONE file
                        // for both fds (shared description).
                        // The stored target still carries the
                        // operator's `&` (like the compound
                        // arms); strip it for the open.
                        let path = target.strip_prefix('&').unwrap_or(&target);
                        let Some(file) = coproc_open_or_report(
                            self.create_redirect_output_for(Some(redirect), path, redirect.clobber),
                            &err_spec,
                            &self.error_prefix(),
                        ) else {
                            return Ok(CoprocRedirectOutcome::Declined {
                                child_stdout: out_spec.into_stdio(),
                                child_stdin: coproc_doomed_stdin(
                                    body_stdin,
                                    stdin_override,
                                    stdin_reader,
                                ),
                                displaced_writer,
                            });
                        };
                        let shared = file.try_clone()?;
                        replace_coproc_out_spec(
                            &mut out_spec,
                            CoprocFdSpec::File(file),
                            &mut displaced_writer,
                        );
                        err_spec = CoprocFdSpec::File(shared);
                        err_touched = true;
                        let session_target = self.session_path(
                            crate::executor::path::shell_path_to_windows_for_write(
                                path,
                                &self.shell_state.env_vars,
                            ),
                        );
                        out_path = Some(session_target.clone());
                        err_path = Some(session_target);
                    } else {
                        // `2>&word` is an ambiguous redirect in
                        // GNU (and in rubash's plain commands):
                        // report it once and decline the spawn
                        // (Declined); an Err here would make the
                        // IoError reporter print the message a
                        // second time.
                        let raw_word = redirect
                            .target_metadata
                            .raw
                            .strip_prefix('&')
                            .unwrap_or(&redirect.target_metadata.raw);
                        write_coproc_redirect_diagnostic(
                            &err_spec,
                            &format!("{}{}: ambiguous redirect\n", self.error_prefix(), raw_word),
                        );
                        return Ok(CoprocRedirectOutcome::Declined {
                            child_stdout: out_spec.into_stdio(),
                            child_stdin: coproc_doomed_stdin(
                                body_stdin,
                                stdin_override,
                                stdin_reader,
                            ),
                            displaced_writer,
                        });
                    }
                }
                crate::parser::RedirectKind::DuplicateInput => {
                    let fd = redirect.fd.unwrap_or(0);
                    if fd >= 3 {
                        // rubash#2200: a dup INTO a numbered fd,
                        // resolved like the output dup's numbered
                        // target (coproc_numbered_dup_binding). A
                        // non-numeric, non-close target is an
                        // ambiguous redirect in GNU, as on the
                        // output side.
                        if !is_closed_redirect_target(&target)
                            && redirect_target_fd_and_move(&target).is_none()
                        {
                            let raw_word = redirect
                                .target_metadata
                                .raw
                                .strip_prefix('&')
                                .unwrap_or(&redirect.target_metadata.raw);
                            write_coproc_redirect_diagnostic(
                                &err_spec,
                                &format!(
                                    "{}{}: ambiguous redirect\n",
                                    self.error_prefix(),
                                    raw_word
                                ),
                            );
                            return Ok(CoprocRedirectOutcome::Declined {
                                child_stdout: out_spec.into_stdio(),
                                child_stdin: coproc_doomed_stdin(
                                    body_stdin,
                                    stdin_override,
                                    stdin_reader,
                                ),
                                displaced_writer,
                            });
                        }
                        let outcome = coproc_numbered_dup_binding(
                            &self.fd_table,
                            &mut extra_bindings,
                            &out_spec,
                            &err_spec,
                            &out_path,
                            &err_path,
                            fd,
                            &target,
                            false,
                        );
                        if let CoprocDupBind::Bound(Some(source)) = outcome {
                            // Move form with an fd-1/2 source: the
                            // helper bound the target; the source
                            // spec still closes here.
                            if source == 1 {
                                replace_coproc_out_spec(
                                    &mut out_spec,
                                    CoprocFdSpec::Null,
                                    &mut displaced_writer,
                                );
                                out_path = None;
                            } else {
                                err_spec = CoprocFdSpec::Null;
                                err_touched = true;
                                err_path = None;
                            }
                        }
                    } else if fd == 0 {
                        // rubash#4518: `coproc cmd <&N` / `coproc cmd <&N-` /
                        // `coproc cmd <&-` binds fd 0 in the child from the
                        // referenced descriptor (ambient fd >= 3 or an earlier
                        // redirect in this list). Previously fd 0 dups were
                        // skipped by both the redirect_in pre-pass and this
                        // loop, leaving `coproc cat <&4` reading the coproc
                        // pipe forever.
                        // rubash#4598: only the redirect that WINS
                        // fd 0 may claim stdin here. When a heredoc
                        // or here-string later in the list wins,
                        // coproc_stdin_body has already staged the
                        // body — an earlier dup or close must not
                        // stomp it (GNU applies redirects
                        // left-to-right; the last fd-0 redirect
                        // decides). With no winner recorded, keep
                        // the historical claim.
                        let dup_wins_fd0 =
                            match crate::executor::shell_options::fd0_stdin_redirect_winner_redirect(
                                cmd,
                            ) {
                                Some(winner) => std::ptr::eq(winner, redirect),
                                None => true,
                            };
                        if !dup_wins_fd0 {
                            // A later fd-0 redirect decides stdin;
                            // this dup binds nothing.
                        } else if is_closed_redirect_target(&target) {
                            stdin_override = Some(Stdio::null());
                            body_stdin = None;
                        } else if let Some((source_fd, move_source)) =
                            redirect_target_fd_and_move(&target)
                        {
                            if source_fd >= 3 {
                                // rubash#4598: a write-only source
                                // binds too — GNU's dup succeeds
                                // whatever the source's direction and
                                // the coproc starts; the child's reads
                                // fail in the child. Only a missing or
                                // closed source declines below.
                                let dup_stdio = match extra_bindings.get(&source_fd) {
                                    Some(CoprocFdBinding::File { file, .. }) => {
                                        crate::fd::duplicate_handle_inheritable(file.handle)
                                            .ok()
                                            .map(|dup| Stdio::from(crate::fd::handle_to_file(dup)))
                                    }
                                    _ => None,
                                };
                                if let Some(stdio) = dup_stdio {
                                    stdin_override = Some(stdio);
                                    body_stdin = None;
                                    if move_source {
                                        extra_bindings.insert(source_fd, CoprocFdBinding::Closed);
                                    }
                                } else {
                                    write_coproc_redirect_diagnostic(
                                        &err_spec,
                                        &format!(
                                            "{}{}: Bad file descriptor\n",
                                            self.error_prefix(),
                                            source_fd
                                        ),
                                    );
                                    return Ok(CoprocRedirectOutcome::Declined {
                                        child_stdout: out_spec.into_stdio(),
                                        child_stdin: coproc_doomed_stdin(
                                            body_stdin,
                                            stdin_override,
                                            stdin_reader,
                                        ),
                                        displaced_writer,
                                    });
                                }
                            }
                        }
                    }
                }
                crate::parser::RedirectKind::Input => {
                    let fd = redirect.fd.unwrap_or(0);
                    if fd >= 3 {
                        // rubash#2200: a numbered input redirect
                        // binds in the child; the file opens here,
                        // as the output arms' files do.
                        if is_closed_redirect_target(&target) {
                            extra_bindings.insert(fd, CoprocFdBinding::Closed);
                        } else if redirect_target_fd(&target).is_none() {
                            // /dev/fd-style alias targets keep the
                            // alias machinery (the fd-0 pre-pass
                            // makes the same distinction); plain
                            // paths open now.
                            let Some(file) = coproc_open_or_report(
                                self.open_input_redirect(&target),
                                &err_spec,
                                &self.error_prefix(),
                            ) else {
                                return Ok(CoprocRedirectOutcome::Declined {
                                    child_stdout: out_spec.into_stdio(),
                                    child_stdin: coproc_doomed_stdin(
                                        body_stdin,
                                        stdin_override,
                                        stdin_reader,
                                    ),
                                    displaced_writer,
                                });
                            };
                            extra_bindings.insert(
                                fd,
                                CoprocFdBinding::File {
                                    file: FileFd::from_redirect_file(
                                        file,
                                        self.session_path(shell_path_to_windows(
                                            &target,
                                            &self.shell_state.env_vars,
                                        )),
                                    ),
                                    read: true,
                                    write: false,
                                },
                            );
                        }
                    }
                }
                crate::parser::RedirectKind::ReadWrite => {
                    let fd = redirect.fd.unwrap_or(0);
                    if fd >= 3 {
                        // rubash#2200: a numbered read-write
                        // redirect binds both directions.
                        let session_target = self.session_path(
                            crate::executor::path::shell_path_to_windows_for_write(
                                &target,
                                &self.shell_state.env_vars,
                            ),
                        );
                        let Some(file) = coproc_open_or_report(
                            std::fs::OpenOptions::new()
                                .read(true)
                                .write(true)
                                .open(&session_target)
                                .map(crate::fd::RedirectFile::from),
                            &err_spec,
                            &self.error_prefix(),
                        ) else {
                            return Ok(CoprocRedirectOutcome::Declined {
                                child_stdout: out_spec.into_stdio(),
                                child_stdin: coproc_doomed_stdin(
                                    body_stdin,
                                    stdin_override,
                                    stdin_reader,
                                ),
                                displaced_writer,
                            });
                        };
                        extra_bindings.insert(
                            fd,
                            CoprocFdBinding::File {
                                file: FileFd::from_redirect_file(file, session_target),
                                read: true,
                                write: true,
                            },
                        );
                    }
                }
                crate::parser::RedirectKind::CloseInput => {
                    let fd = redirect.fd.unwrap_or(0);
                    if fd >= 3 {
                        extra_bindings.insert(fd, CoprocFdBinding::Closed);
                    }
                }
                _ => {}
            }
        }
        // rubash#2200: materialize the numbered-fd bindings. Each
        // File binding is duplicated to a fresh inheritable
        // handle; the binding crosses as __RUBASH_FD_* env pairs
        // (a respawned child's init restores them into its fd
        // table) and, for a direct-route child on unix, as a
        // (dup, fd) pin pair the caller registers in pre_exec.
        // Closed bindings need no transport: the child inherits
        // nothing at >= 3 except through this channel. Dups are
        // created only here, after the walk — the Declined and
        // Err exits above precede this point, so no dup can leak
        // on a refused spawn.
        let mut fd_dups: Vec<crate::fd::HANDLE> = Vec::new();
        let mut fd_env: Vec<(String, String)> = Vec::new();
        let mut fd_pins: Vec<(crate::fd::HANDLE, u32)> = Vec::new();
        for (fd, binding) in &extra_bindings {
            let CoprocFdBinding::File { file, read, write } = binding else {
                continue;
            };
            let Ok(dup) = crate::fd::duplicate_handle_inheritable(file.handle) else {
                continue;
            };
            if *read {
                fd_env.push((format!("__RUBASH_FD_HANDLE_{fd}"), format!("{dup:#x}")));
                fd_env.push((
                    format!("__RUBASH_FD_PATH_{fd}"),
                    file.path.to_string_lossy().into_owned(),
                ));
            }
            if *write {
                fd_env.push((format!("__RUBASH_FD_WHANDLE_{fd}"), format!("{dup:#x}")));
                fd_env.push((
                    format!("__RUBASH_FD_WPATH_{fd}"),
                    file.path.to_string_lossy().into_owned(),
                ));
            }
            fd_pins.push((dup, *fd));
            fd_dups.push(dup);
        }
        child.stdout(out_spec.into_stdio());
        if err_touched {
            child.stderr(err_spec.into_stdio());
        }

        // The fd-0 disposition tracked above: a memory body
        // outranks a redirect_in binding, which outranks the
        // coproc pipe reader handed over by the caller (the
        // parent's write end stays registered as ${COPROC[1]},
        // useless but present when a body took fd 0, like GNU's
        // rebound pipe end).
        if let Some(stdio) = body_stdin.or(stdin_override) {
            child.stdin(stdio);
        } else {
            child.stdin(stdin_reader);
        }

        Ok(CoprocRedirectOutcome::Proceed {
            displaced_writer,
            fd_dups,
            fd_env,
            fd_pins,
        })
    }

    /// rubash#1644: the fd-2 spec a coproc dup (`>&2`) must copy
    /// when the child's stderr was handed over directly at spawn
    /// (rubash#1882 CoprocStderrPlan::Direct): an owned dup of the
    /// same endpoint coproc_stderr_plan resolved from fd 2.
    fn coproc_stderr_direct_spec(&mut self) -> Result<CoprocFdSpec, ExecuteError> {
        if self.fd_table.is_closed(2) {
            // The plan hands the child /dev/null; the spec is Null.
            return Ok(CoprocFdSpec::Null);
        }
        Ok(match self.fd_table.write_endpoint(2) {
            None | Some(FdWriteEndpoint::Stderr) => CoprocFdSpec::File(dup_coproc_process_fd(2)?),
            Some(FdWriteEndpoint::Stdout) => CoprocFdSpec::File(dup_coproc_process_fd(1)?),
            Some(FdWriteEndpoint::File(file_fd)) => {
                CoprocFdSpec::File(crate::fd::handle_to_redirect_file(
                    crate::fd::duplicate_handle_inheritable(file_fd.handle)?,
                ))
            }
            Some(FdWriteEndpoint::ProcessSubstitution { path, .. }) => {
                // The plan always forwards this endpoint, so the
                // direct seed never serves it in practice; mirror
                // the forwarder's append-open if it ever did.
                CoprocFdSpec::File(crate::fd::RedirectFile::from(open_redirect_append(&path)?))
            }
            Some(FdWriteEndpoint::CoprocStdin { fd, .. }) => {
                CoprocFdSpec::File(crate::fd::handle_to_redirect_file(
                    crate::fd::duplicate_handle_inheritable(fd.handle)?,
                ))
            }
            // rubash#1898: mirrors the plan's /dev/full arm.
            Some(FdWriteEndpoint::FullDevice) => CoprocFdSpec::Null,
            // rubash#2042: mirrors the plan's synthetic-/proc arm —
            // the child's stderr writes absorb (Null), exactly like
            // the /dev/full binding's ENOSPC ceiling.
            Some(FdWriteEndpoint::ProcContentWrite) => CoprocFdSpec::Null,
            // rubash#2385: mirrors the plan's channel arm.
            Some(FdWriteEndpoint::PipeChannel(_)) => CoprocFdSpec::Null,
        })
    }
}
