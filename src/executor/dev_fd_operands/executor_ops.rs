use super::*;

impl Executor {
    /// Rewrite `/dev/std*`-family operand words in `args` to concrete paths.
    /// `stdin`/`stdout` describe how the caller wires the child's fd 0/1
    /// when the fd table does not own them (pipeline stages, capture
    /// pipes). `consumer_program` is the spawn site's RESOLVED program
    /// path (None when the site cannot offer one — internal pipeline
    /// stages, an unresolvable exec target): rubash#2225's gate chooses
    /// each procsub argv operand's delivery from the consumer's class.
    /// The returned record carries the deferred finish (rubash#2602):
    /// callers that need the capture bytes or an exact settle point
    /// call `finish_dev_fd_operands` after the child exits; any other
    /// exit path settles through the record's Drop. A spawn site whose
    /// child never ran disarms the record instead (`disarm_finish`).
    pub(in crate::executor) fn materialize_dev_fd_operands(
        &self,
        args: &[String],
        mut stdin: DevOperandStdin<'_>,
        stdout: DevOperandStdout,
        consumer_program: Option<&Path>,
    ) -> (Vec<String>, DevOperandMaterialization) {
        let mut m = DevOperandMaterialization::default();
        if !cfg!(windows) {
            // POSIX children resolve the literal `/dev/fd/N` word through
            // their own /dev/fd layer once descriptor N exists at exec time
            // (GNU execute_cmd.c passes argv to execve unchanged). rubash's
            // virtual fd table is not the child's descriptor table, though —
            // a buffered substitution endpoint has NO real descriptor, which
            // is why `diff <(echo a) <(echo a)` failed ENOENT (rubash#438).
            // Back each virtual read operand with a real anonymous pipe
            // carrying the endpoint's remaining bytes and pin the read end
            // at fd N in the child (attach_unix_dev_fd_operands, called by
            // the spawn paths with this record). File-backed endpoints keep
            // the literal word: the OS resolves it natively.
            // rubash#2484: every handle recorded for the child attach
            // is parked above the fd table's number range (see
            // park_attach_source) so the child's pin pass cannot
            // overwrite a source before the attach pass reads it.
            #[cfg(unix)]
            let attach_floor = self
                .fd_table
                .entries
                .keys()
                .max()
                .copied()
                .unwrap_or(0)
                .max(63) as libc::c_int
                + 1;
            #[cfg(unix)]
            for arg in args {
                let Some((_prefix, value)) = split_dev_operand(arg) else {
                    continue;
                };
                let Some(fd) = dev_operand_fd(value) else {
                    continue;
                };
                let Some(entry) = self.fd_table.entries.get(&fd).filter(|e| !e.closed) else {
                    continue;
                };
                // rubash#1952: a File read endpoint (a streamed
                // procsub's pipe, an exec-bound file) is a real
                // descriptor in THIS process only — the child does
                // not inherit it by default, so pin a dup at the
                // operand's number like the buffered arms below.
                // The descriptor is shared, not consumed: the child
                // reads advance the same offset, as under GNU.
                // rubash#2171: pin a DUPLICATE of the handle, never
                // the endpoint's own — the record owns what it
                // attaches and its Drop closes every recorded handle
                // once the child exits, so recording the parent's
                // live handle closed the parent's FileFd with the
                // record (a mere `ls -l /proc/self/fd/0` inspection
                // left the parent's fd dead; later reads failed
                // EBADF where GNU keeps the descriptor — EISDIR for
                // a directory binding). A dup shares the open file
                // description, offset included, so the child's view
                // is unchanged.
                let resolved_read = entry.read.as_ref().map(FdReadEndpoint::resolve_promoted);
                if let Some(FdReadEndpoint::File(file)) = &resolved_read {
                    if let Ok(dup) = crate::fd::duplicate_handle(file.handle) {
                        m.unix_fd_attach
                            .push((fd, park_attach_source(dup, attach_floor)));
                    }
                    continue;
                }
                let (buffered, consume) = match &resolved_read {
                    Some(FdReadEndpoint::Text(_) | FdReadEndpoint::ProcessSubstitution(_)) => {
                        // rubash#2589: a materialized copy that names a
                        // reopen origin (the stage-0 copy of a regular
                        // file, #2502's bytes_with_origin) stands in for
                        // that file — the spelled operand is a fresh
                        // open of the origin (redir.c:725 plain open of
                        // the magic link; the RF_DEVFD dup emulation at
                        // redir.c:601-603 compiles only without
                        // HAVE_DEV_FD), so the pipe carries the origin's
                        // whole bytes and the copy's cursor is NOT
                        // consumed: the same origin rule the redirect
                        // path and dev_fd_operand_bytes already apply.
                        // Without an origin the copy's own remainder is
                        // the stream serve and the consume record stands.
                        match self
                            .fd_alias_reopen_path(fd)
                            .and_then(|path| std::fs::read(path).ok())
                        {
                            Some(bytes) => (bytes, false),
                            None => (
                                self.fd_table
                                    .input_snapshot_bytes(fd)
                                    .map(|(data, offset)| data[offset..].to_vec())
                                    .unwrap_or_default(),
                                true,
                            ),
                        }
                    }
                    _ => {
                        // Output process-substitution endpoints
                        // (`>(...)` spelled as an operand word,
                        // rubash#1460): the endpoint is backed by a real
                        // temp file the shell feeds to the body after the
                        // command finishes, but the child only receives
                        // the `/dev/fd/N` spelling — with no descriptor N
                        // in the child, opening it fails ENOENT
                        // (`tee >(cat > out)` wrote nothing). Open the
                        // backing file here and pin it at fd N in the
                        // child through the same attach machinery as the
                        // read side; the child's opens of /dev/fd/N then
                        // land on the file and the post-command drain
                        // sees the bytes. GNU subst.c:6362
                        // process_substitute hands the child the real
                        // pipe write end under the same /dev/fd/N name.
                        if let Some(FdWriteEndpoint::ProcessSubstitution { path, .. }) =
                            &entry.write
                        {
                            if let Ok(file) = std::fs::OpenOptions::new().write(true).open(path) {
                                use std::os::unix::io::IntoRawFd;
                                let raw = file.into_raw_fd();
                                m.unix_fd_attach
                                    .push((fd, park_attach_source(raw, attach_floor)));
                            }
                        }
                        continue;
                    }
                };
                if consume {
                    if let Some(endpoint) = &entry.read {
                        m.record_consume(fd, endpoint);
                    }
                }
                let Ok((read_end, write_end)) = crate::fd::create_capture_pipe() else {
                    continue;
                };
                // The pipe kernel buffer is finite: feed the payload from a
                // thread so a large substitution cannot block the shell on a
                // reader that only exists after exec. An early child exit
                // surfaces as EPIPE in the thread and is ignored.
                std::thread::spawn(move || {
                    // EPIPE must stay a plain error in this thread (see
                    // the spawn comment); SIGPIPE is SIG_DFL process-wide
                    // since rubash#1333, so block it here.
                    #[cfg(unix)]
                    crate::signals::block_sigpipe_on_this_thread();
                    let _ = crate::fd::write_all(write_end, &buffered);
                    crate::fd::close_handle(write_end);
                });
                m.unix_fd_attach
                    .push((fd, park_attach_source(read_end, attach_floor)));
            }
            return (args.to_vec(), m);
        }
        let rewritten = args
            .iter()
            .map(|arg| {
                // niubash#1147: the fd directory itself as an operand
                // materializes as a snapshot directory (see
                // fd_dir_operand); the leaf split below cannot see it
                // — the registry's alias judgment names leaves, not
                // the directory.
                if let Some((prefix, _)) = split_fd_dir_operand(arg) {
                    return match self.fd_dir_operand(&mut m, consumer_program) {
                        Some(path) => format!("{prefix}{path}"),
                        None => arg.clone(),
                    };
                }
                let Some((prefix, value)) = split_dev_operand(arg) else {
                    return arg.clone();
                };
                let Some(fd) = dev_operand_fd(value) else {
                    return arg.clone();
                };
                let path = match fd {
                    0 => match &mut stdin {
                        DevOperandStdin::Payload(bytes) => {
                            dev_operand_temp(&std::mem::take(bytes), &mut m)
                        }
                        DevOperandStdin::Path(path) => Some(path.to_string_lossy().into_owned()),
                        DevOperandStdin::Reader(reader) => drain_reader_to_temp(*reader, &mut m),
                        DevOperandStdin::FdTable => {
                            self.dev_fd_table_operand(fd, &mut m, consumer_program)
                        }
                    },
                    1 => match &stdout {
                        DevOperandStdout::Path(path) => Some(path.to_string_lossy().into_owned()),
                        DevOperandStdout::PipeWriter(handle) => dev_operand_temp(&[], &mut m)
                            .inspect(|temp| {
                                m.flushes.push((
                                    PathBuf::from(temp),
                                    DevOperandFlush::OwnedHandle(*handle),
                                ));
                            }),
                        DevOperandStdout::Capture => {
                            dev_operand_temp(&[], &mut m).inspect(|temp| {
                                m.flushes
                                    .push((PathBuf::from(temp), DevOperandFlush::Capture));
                            })
                        }
                        DevOperandStdout::FdTable => {
                            self.dev_fd_table_operand(fd, &mut m, consumer_program)
                        }
                    },
                    _ => self.dev_fd_table_operand(fd, &mut m, consumer_program),
                };
                match path {
                    Some(path) => format!("{prefix}{path}"),
                    None => arg.clone(),
                }
            })
            .collect();
        (rewritten, m)
    }

    /// Materialize the fd DIRECTORY as an operand (niubash#1147): a
    /// snapshot directory holding one entry per open fd, so a child
    /// with no /proc layer of its own can list it (`ls /proc/$$/fd/`
    /// answered ENOENT while the builtin faces served the same
    /// directory). A file-backed fd's entry links to its target where
    /// the platform lets it; every other entry is an empty file — the
    /// listing is the contract at this face; leaf contents stay with
    /// the leaf serves. A child class that resolves the spelling
    /// through a layer of its own keeps the literal word, the
    /// proc-operand pass's class rule (`child_resolves_synthetic_proc`).
    fn fd_dir_operand(
        &self,
        m: &mut DevOperandMaterialization,
        consumer_program: Option<&Path>,
    ) -> Option<String> {
        if let Some(program) = consumer_program {
            if super::super::path::child_resolves_synthetic_proc(program) {
                return None;
            }
        }
        let dir = dev_operand_dir(m)?;
        for fd in self.open_fds() {
            let entry = dir.join(fd.to_string());
            let linked = self
                .fd_alias_reopen_path(fd)
                .is_some_and(|target| link_snapshot_entry(&target, &entry));
            if !linked {
                let _ = std::fs::write(&entry, b"");
            }
        }
        Some(dir.to_string_lossy().into_owned())
    }

    /// Resolve a `/dev/fd/N` operand through the fd table: read endpoints
    /// hand the child the fd's remaining input, write endpoints a real
    /// path or a temp file flushed into the endpoint after exit.
    /// `consumer_program` only steers the procsub argv-word delivery
    /// (rubash#2225's gate, see `procsub_operand_delivery`).
    fn dev_fd_table_operand(
        &self,
        fd: u32,
        m: &mut DevOperandMaterialization,
        #[cfg_attr(not(windows), allow(unused_variables))] consumer_program: Option<&Path>,
    ) -> Option<String> {
        let entry = self.fd_table.entries.get(&fd).filter(|e| !e.closed)?;
        if let Some(read) = entry.read.as_ref().map(FdReadEndpoint::resolve_promoted) {
            let read = &read;
            return match read {
                FdReadEndpoint::Text(_) | FdReadEndpoint::ProcessSubstitution(_) => {
                    // rubash#2589: the origin rule from the Unix
                    // materialize path above — a stage copy naming a
                    // reopen origin serves the origin file fresh
                    // (redir.c:725) and the copy is not consumed.
                    if let Some(bytes) = self
                        .fd_alias_reopen_path(fd)
                        .and_then(|path| std::fs::read(path).ok())
                    {
                        return dev_operand_temp(&bytes, m);
                    }
                    let bytes = self
                        .fd_table
                        .input_snapshot_bytes(fd)
                        .map(|(data, offset)| data[offset..].to_vec())
                        .unwrap_or_default();
                    m.record_consume(fd, read);
                    dev_operand_temp(&bytes, m)
                }
                FdReadEndpoint::File(file) => {
                    // A pipe-backed endpoint (a process substitution's
                    // read end, rubash#1952) carries only a display
                    // name, not a filesystem path. Real file endpoints
                    // keep handing over their path.
                    if file.path.to_string_lossy().starts_with("<(") {
                        // rubash#1959: deliver the live stream through
                        // the #1903 fifo-marker rendezvous — the child
                        // opens the marker path and its own runtime
                        // bridges to the live pipe, instead of the
                        // parent draining the producer to a temp file
                        // before spawn (GNU subst.c:6362
                        // process_substitute hands the child the pipe
                        // read end itself). Fall back to the drain
                        // when the rendezvous cannot be set up.
                        //
                        // rubash#2225: the rendezvous is sound only for
                        // a consumer known to bridge markers. A
                        // non-aware consumer opens the marker path
                        // plainly and reads the 7 marker bytes in place
                        // of the producer's stream (niu#720/#723:
                        // findstr.exe printing `!<fifo>`), so the
                        // marker delivery is gated on the consumer's
                        // class — every other consumer takes the drain
                        // below, exactly the pre-#2156 shape.
                        #[cfg(windows)]
                        {
                            if procsub_operand_delivery(
                                consumer_program,
                                &self.shell_state.env_vars,
                            ) == ProcsubOperandDelivery::FifoMarker
                            {
                                if let Some(path) = procsub_fifo_marker_operand(file, m) {
                                    // No consume record: the pump thread owns
                                    // the stream now, and the word fd is
                                    // command-scoped (removed at this very
                                    // command's end). A finish-time seek would
                                    // be dead semantics AND would serialize
                                    // against the pump's parked ReadFile on
                                    // the same pipe object — synchronous
                                    // handles allow one operation at a time,
                                    // so the shell would block until the
                                    // producer's next write (observed: the
                                    // whole producer lifetime).
                                    return Some(path);
                                }
                            }
                        }
                        m.record_consume(fd, read);
                        drain_handle_to_temp(file.handle, m)
                    } else {
                        // rubash#2256: the child opens the path itself,
                        // so a regular file re-opens fresh in the child
                        // and the parent must NOT record the consume
                        // that would seek this endpoint to EOF when the
                        // operands finish — under the fresh model fd
                        // N's offset never moves. Non-regular file
                        // endpoints (a named fifo's pipe handle) keep
                        // the consume record.
                        if !file.reopens_fresh() {
                            m.record_consume(fd, read);
                        }
                        Some(file.path.to_string_lossy().into_owned())
                    }
                }
                FdReadEndpoint::InheritedProcessStdin => {
                    // niubash#1147: never drain the process's live
                    // stdin for an operand. The drain reads the handle
                    // to EOF; a pipe whose writer stays open (an
                    // interactive harness, a parent shell) or a console
                    // never delivers EOF on demand, so the operand
                    // pass wedged before the child was created —
                    // `readlink /proc/$$/fd/0` froze the shell with no
                    // child in existence, and ble.sh's load died on
                    // the same face inside its fd setup. A regular-
                    // file stdin takes the fresh-open serve the
                    // resolver already models (rubash#2359: the alias
                    // open re-opens the file; the child opens the path
                    // itself, like a File endpoint). A pipe or console
                    // stdin has no reopen path: decline and keep the
                    // literal spelling — a child with a layer of its
                    // own answers it (MSYS2 prints `pipe:[0]`), and
                    // every other child fails loudly at open instead
                    // of hanging the shell.
                    self.fd_alias_reopen_path(fd)
                        .map(|path| path.to_string_lossy().into_owned())
                }
                FdReadEndpoint::CoprocStdout { fd: file, .. } => {
                    drain_handle_to_temp(file.handle, m)
                }
                // rubash#1937: a directory endpoint cannot be
                // materialized into an openable operand — decline
                // and let the caller keep the /dev/fd/N spelling
                // (on Unix the child opens the real directory and
                // its reads fail EISDIR natively).
                FdReadEndpoint::Directory => None,
            };
        }
        match entry.write.as_ref()? {
            FdWriteEndpoint::File(file) => Some(file.path.to_string_lossy().into_owned()),
            FdWriteEndpoint::Stdout => {
                let temp = dev_operand_temp(&[], m)?;
                m.flushes
                    .push((PathBuf::from(&temp), DevOperandFlush::Stdout));
                Some(temp)
            }
            FdWriteEndpoint::Stderr => {
                let temp = dev_operand_temp(&[], m)?;
                m.flushes
                    .push((PathBuf::from(&temp), DevOperandFlush::Stderr));
                Some(temp)
            }
            FdWriteEndpoint::CoprocStdin { fd: file, .. } => {
                let temp = dev_operand_temp(&[], m)?;
                m.flushes
                    .push((PathBuf::from(&temp), DevOperandFlush::Handle(file.handle)));
                Some(temp)
            }
            // rubash#1223: `tee >(body)` resolves /dev/fd/N to a write
            // endpoint backed by the substitution's temp carrier — an
            // ordinary file the external child can open and write, which
            // the consumer then reads when finish_process_substitutions
            // runs it. GNU redir.c: the fd is the write end of the procsub
            // pipe; the carrier file is rubash's stand-in for it.
            FdWriteEndpoint::ProcessSubstitution { path, .. } => {
                Some(path.to_string_lossy().into_owned())
            }
            // rubash#1898: an operand naming a /dev/full binding —
            // the child gets a throwaway temp whose contents are
            // never flushed anywhere (absorbed, like the device's
            // contract minus the ENOSPC the child would see from
            // the real device; the in-shell faces carry that shape).
            FdWriteEndpoint::FullDevice => dev_operand_temp(&[], m),
            // rubash#2042: an operand naming a 0644-class synthetic
            // /proc binding — same absorbed-temp treatment; the
            // EINVAL write profile the child would see from the real
            // procfs entry cannot cross the boundary (the in-shell
            // faces carry that shape).
            FdWriteEndpoint::ProcContentWrite => dev_operand_temp(&[], m),
            // rubash#2385: an operand naming a complementary channel
            // end — the child writes a temp, and finish appends its
            // bytes to the shared queue (the deferred-delivery shape
            // the Stdout/Stderr arms above use for their streams;
            // GNU's child writes the pipe itself).
            FdWriteEndpoint::PipeChannel(channel) => {
                let temp = dev_operand_temp(&[], m)?;
                m.flushes.push((
                    PathBuf::from(&temp),
                    DevOperandFlush::Channel(channel.clone()),
                ));
                Some(temp)
            }
        }
    }

    /// Apply deferred fd semantics once the child has exited: flush operand
    /// temps into their write endpoints, advance consumed read endpoints
    /// (GNU's dup shares the file offset), and let Drop remove the temps
    /// and close dup'd writers. Bytes collected for a `Capture` fd-1
    /// context are returned for the caller to append to captured output.
    ///
    /// rubash#2602: this is the explicit half of the RAII pair — it
    /// settles the record up front, so the record's Drop (at the end
    /// of this call) performs only temp/handle cleanup and cannot
    /// repeat the flush. Call sites that cannot use the return value
    /// or whose settle point is a scope end may simply drop the
    /// record instead.
    pub(in crate::executor) fn finish_dev_fd_operands(
        &mut self,
        mut m: DevOperandMaterialization,
    ) -> Vec<u8> {
        m.settled = true;
        let mut captured = Vec::new();
        for (temp, target) in &m.flushes {
            let Ok(bytes) = std::fs::read(temp) else {
                continue;
            };
            if bytes.is_empty() {
                continue;
            }
            match target {
                DevOperandFlush::Stdout => {
                    let _ = self.write_default_stdout(&bytes);
                }
                DevOperandFlush::Stderr => {
                    let _ = self.write_default_stderr(&bytes);
                }
                DevOperandFlush::Handle(handle) | DevOperandFlush::OwnedHandle(handle) => {
                    let _ = crate::fd::write_all(*handle, &bytes);
                }
                DevOperandFlush::Capture => captured.extend_from_slice(&bytes),
                // rubash#2385: the operand child's bytes join the
                // channel's stream at the tail.
                DevOperandFlush::Channel(channel) => channel.append(&bytes),
            }
        }
        for fd in &m.consume_fds {
            self.fd_table.consume_all_text(*fd);
        }
        captured
    }

    /// Resolve a `/dev/fd/N`-family operand the way command `cmd` would see
    /// descriptor `fd`: GNU applies the command's own redirections first
    /// (redir.c do_redirections — the descriptor space the child opens
    /// `/dev/fd/N` in already has them), so `cat /dev/fd/3 3<<<x` reads the
    /// here-string bound to fd 3. Unnumbered redirects (`<`, `>`,
    /// `<<<`) land in `cmd.redirects` with `fd: None` (the kind's default
    /// descriptor) and `2>` lives only in `redirect_err`, so the lookup
    /// consults both stores. Numbered `N<file`/`N<&M` chains resolve
    /// likewise before falling back to the shell fd table.
    pub(in crate::executor) fn dev_fd_operand_bytes_for_command(
        &mut self,
        cmd: &CommandNode,
        fd: u32,
    ) -> Option<DevFdOperandRead> {
        if let Some(input) = self.external_fd_heredoc_input(cmd, fd) {
            // The stored body may still carry the STORAGE_WORD_PREFIX
            // quoting marker; fd bytes are the dequoted content.
            let input = input
                .strip_prefix(crate::executor::markers::STORAGE_WORD_PREFIX)
                .unwrap_or(&input);
            return Some(DevFdOperandRead {
                bytes: crate::executor::substitution_metadata::shell_text_to_raw_bytes(input),
                stdout_file: false,
            });
        }
        let stdout_target = self.command_stdout_file_target(cmd);
        let mut fd = fd;
        let mut seen = vec![fd];
        while let Some(redirect) = command_redirect_for_fd(cmd, fd) {
            // The last redirect bound to this descriptor wins
            // (do_redirections runs them left to right).
            match redirect.kind {
                crate::parser::RedirectKind::DuplicateInput
                | crate::parser::RedirectKind::DuplicateOutput => {
                    let target = self.expand_redirect_target(redirect);
                    let source = redirect_target_fd(&target)?;
                    if seen.contains(&source) {
                        return None;
                    }
                    seen.push(source);
                    fd = source;
                }
                crate::parser::RedirectKind::CloseInput
                | crate::parser::RedirectKind::CloseOutput => return None,
                crate::parser::RedirectKind::HereDoc | crate::parser::RedirectKind::HereString => {
                    if fd == 0 {
                        // fd-0 here-strings/heredocs live in here_string/
                        // heredoc/heredoc_redirects (fd=None), not under
                        // Some(0) — resolve through the same last-wins
                        // stdin resolver the fd-0 binding itself uses
                        // (it appends the `<<<` newline, shell-input-file).
                        if let Some(input) = self.stdin_string_for_command_mut(cmd) {
                            return Some(DevFdOperandRead {
                                bytes: input.into_bytes(),
                                stdout_file: false,
                            });
                        }
                    }
                    break;
                }
                _ => {
                    // Input/Output/Append/ReadWrite and friends all leave fd
                    // bound to the target file — GNU's /dev/fd/N symlink
                    // reopens that file, so read it.
                    let target = self.expand_redirect_target(redirect);
                    if let Some(source) = redirect_target_fd(&target) {
                        // `2>&1`-style dup words stored under a file kind.
                        if seen.contains(&source) {
                            return None;
                        }
                        seen.push(source);
                        fd = source;
                        continue;
                    }
                    if is_closed_redirect_target(&target) {
                        return None;
                    }
                    let path =
                        crate::executor::shell_path_to_windows(&target, &self.shell_state.env_vars);
                    let stdout_file = stdout_target
                        .as_deref()
                        .is_some_and(|out| out == path.as_path());
                    return Some(DevFdOperandRead {
                        bytes: match std::fs::read(&path) {
                            Ok(bytes) => bytes,
                            // An output redirect has already created (or
                            // would create) its target — GNU reads an empty
                            // file rather than failing the lookup.
                            Err(_) if !redirect_input_kind(&redirect.kind) => Vec::new(),
                            Err(_) => return None,
                        },
                        stdout_file,
                    });
                }
            }
        }
        let bytes = self.dev_fd_operand_bytes(fd)?;
        // fd-table fallback: the operand lands on fd 1's File endpoint when
        // the descriptor space binds fd 1 there (e.g. `exec >file`).
        let stdout_file = stdout_target.is_some() && fd == 1;
        Some(DevFdOperandRead { bytes, stdout_file })
    }

    /// The file path the command's own redirections bind fd 1 to, or the
    /// fd table's fd-1 File endpoint when the command does not redirect
    /// stdout itself — GNU cat.c's "input file is output file" check needs
    /// it to compare an fd operand's resolved file against stdout.
    fn command_stdout_file_target(&mut self, cmd: &CommandNode) -> Option<PathBuf> {
        let mut fd = 1u32;
        let mut seen = vec![fd];
        while let Some(redirect) = command_redirect_for_fd(cmd, fd) {
            match redirect.kind {
                crate::parser::RedirectKind::DuplicateInput
                | crate::parser::RedirectKind::DuplicateOutput => {
                    let target = self.expand_redirect_target(redirect);
                    let source = redirect_target_fd(&target)?;
                    if seen.contains(&source) {
                        return None;
                    }
                    seen.push(source);
                    fd = source;
                }
                crate::parser::RedirectKind::HereDoc | crate::parser::RedirectKind::HereString => {
                    return None
                }
                _ => {
                    let target = self.expand_redirect_target(redirect);
                    if let Some(source) = redirect_target_fd(&target) {
                        if seen.contains(&source) {
                            return None;
                        }
                        seen.push(source);
                        fd = source;
                        continue;
                    }
                    if is_closed_redirect_target(&target) {
                        return None;
                    }
                    return Some(crate::executor::shell_path_to_windows(
                        &target,
                        &self.shell_state.env_vars,
                    ));
                }
            }
        }
        match self.fd_table.write_endpoint(fd)? {
            FdWriteEndpoint::File(file) => Some(file.path.clone()),
            // An inherited stdout/stderr bound to a disk file is still the
            // output FILE for cat.c's same-inode check — resolve the OS
            // handle's path so `niu ... >> seeded` reports like GNU.
            FdWriteEndpoint::Stdout => crate::fd::disk_file_path(crate::fd::process_std_handle(1)),
            FdWriteEndpoint::Stderr => crate::fd::disk_file_path(crate::fd::process_std_handle(2)),
            _ => None,
        }
    }

    /// Whether a plain path operand names the file the command's fd 1
    /// writes to — GNU cat.c's "input file is output file" judgment
    /// for the plain-operand serves of the emulated cat (rubash#4175).
    /// The /dev/fd face above judges by binding (the operand IS a
    /// descriptor); a plain operand needs the filesystem judgment
    /// cat.c makes with fstat — device+inode identity, which also
    /// catches the `./out`, symlink and hard-link spellings of the
    /// target. The target comes from command_stdout_file_target, so
    /// an exec-persisted stdout (`exec >file`, the fd-table fallback)
    /// is covered exactly like a command-level redirect. The operand
    /// must be a non-empty regular file: GNU serves an empty target
    /// silently (the same carve-out the /dev/fd face encodes as
    /// `!read.bytes.is_empty()`), a missing operand keeps its ENOENT
    /// face, and a directory keeps its EISDIR face.
    pub(in crate::executor) fn cat_operand_is_output_file(
        &mut self,
        cmd: &CommandNode,
        operand_path: &Path,
    ) -> bool {
        let Ok(operand_meta) = std::fs::metadata(operand_path) else {
            return false;
        };
        if !operand_meta.is_file() || operand_meta.len() == 0 {
            return false;
        }
        let Some(target) = self.command_stdout_file_target(cmd) else {
            return false;
        };
        paths_name_same_file(operand_path, &target)
    }

    /// Read a `/dev/fd/N`-family operand for an in-process file builtin
    /// (emulated cat/sed have no child descriptor table). For stream
    /// endpoints GNU hands the child a dup of the descriptor, so the
    /// in-process equivalent is the fd endpoint's remaining bytes,
    /// consuming the shared offset; a regular-file endpoint is the
    /// exception — the operand open re-opens it fresh (rubash#2256),
    /// served whole from offset 0 by the fs::read branch below, and
    /// the descriptor's own offset does not move.
    /// `None` for an unbound or write-only-pipe fd — callers report ENOENT.
    /// rubash#1952: the live File endpoint a `/dev/fd/N` operand
    /// names, when the command does not rebind that descriptor
    /// itself — a streaming consumer (the in-process cat) copies it
    /// chunk-wise as bytes arrive instead of draining it whole (GNU
    /// cat.c reads the dup'd descriptor in a byte-copy loop).
    /// Buffered endpoints and command-rebound descriptors keep the
    /// byte serve (dev_fd_operand_bytes_for_command), which stays
    /// authoritative for them.
    pub(in crate::executor) fn dev_fd_operand_live_file(
        &self,
        cmd: &CommandNode,
        fd: u32,
    ) -> Option<Rc<FileFd>> {
        if command_redirect_for_fd(cmd, fd).is_some() {
            return None;
        }
        match self.fd_table.read_endpoint(fd) {
            Some(FdReadEndpoint::File(file)) => {
                // rubash#2256: a regular-file endpoint streams from a
                // FRESH open (offset 0) and its own offset does not
                // move; other file endpoints (pipes) keep the live
                // endpoint itself.
                if file.reopens_fresh() {
                    if let Ok(fresh) = FileFd::open_read(file.path.clone()) {
                        return Some(fresh);
                    }
                }
                // rubash#2276: a socket endpoint's spelling-open
                // fails ENXIO in GNU — decline the live serve (the
                // byte serve below declines too, and the caller
                // reports the alias layer's ENXIO).
                if file.is_socket || crate::fd::is_socket_handle(file.handle) {
                    return None;
                }
                Some(file)
            }
            _ => None,
        }
    }

    pub(in crate::executor) fn dev_fd_operand_bytes(&mut self, fd: u32) -> Option<Vec<u8>> {
        // rubash#3964: fd 0's binding can be the FUNCTION_STDIN
        // channel (a function body's stdin, an in-process stage's
        // input) — the fd table then carries no fd-0 entry at all
        // and the serve below returned None, which callers report
        // as ENOENT (`cat /dev/stdin` inside a function on a pipe).
        // Presence of the channel is the binding (rubash#2111); it
        // is shadowed by a virtual fd-0 endpoint or a File endpoint
        // and never serves a closed fd 0 — the precedence
        // function_stdin_is_command_source judges for the text
        // consumers. The serve drains the channel: the offset
        // advances to the end, the accounting
        // stdin_string_for_command_mut applies to its own drain.
        if fd == 0
            && !self.fd_table.is_closed(0)
            && !matches!(
                self.fd_table.read_endpoint(0),
                Some(FdReadEndpoint::File(_))
            )
            && self.virtual_fd_stdin_remaining(0).is_none()
            && self.shell_state.env_vars.contains_key(FUNCTION_STDIN)
        {
            let text = self.function_stdin_remaining().unwrap_or_default();
            let end = self
                .shell_state
                .env_vars
                .get(FUNCTION_STDIN)
                .map(|input| input.len())
                .unwrap_or(0);
            self.shell_state
                .env_vars
                .insert(FUNCTION_STDIN_OFFSET.to_string(), end.to_string());
            return Some(crate::executor::substitution_metadata::shell_text_to_raw_bytes(&text));
        }
        let entry = self.fd_table.entries.get(&fd)?.clone();
        if entry.closed {
            return None;
        }
        // rubash#2276: a socket endpoint's spelling-open fails ENXIO
        // in GNU — never drain the stream for an operand. Callers
        // that report the failure consult fd_alias_spelling_open_error
        // for the reason.
        if self.fd_alias_spelling_open_error(fd).is_some() {
            return None;
        }
        if let Some(read) = &entry.read {
            // rubash#2256 (wave 2): fd 0 inherited from the process is
            // not exempt from the alias rule — when the process stdin
            // is a regular file, a child's open("/dev/fd/0") is fresh
            // (the kernel resolves the fd magic link to the file), so
            // the operand serves the whole file from offset 0 and the
            // process offset does not move. The resolver's fd-0 arm
            // names exactly that case (a regular-file endpoint is
            // covered by the File arm below as well); the drain of the
            // real fd 0 further down remains for pipes and terminals,
            // where GNU's open attaches to the same stream.
            if let Some(path) = self.fd_alias_reopen_path(fd) {
                if let Ok(bytes) = std::fs::read(path) {
                    return Some(bytes);
                }
            }
            // rubash#2256: a regular-file endpoint re-opens fresh for
            // an operand — the whole file from offset 0, and the
            // descriptor's own offset does not move (the stream serve
            // below would hand out only the remaining bytes and
            // consume them). A failed fresh read falls through to the
            // stream serve, as the alias open does.
            if let FdReadEndpoint::File(file) = read {
                if file.reopens_fresh() {
                    if let Ok(bytes) = std::fs::read(&file.path) {
                        return Some(bytes);
                    }
                }
            }
            if let Some(bytes) = self.fd_table.read_all_bytes(fd) {
                return Some(bytes);
            }
            // InheritedProcessStdin has no table-owned bytes: drain the
            // process's real fd 0 (GNU's dup shares it, so reading it here
            // advances the parent's offset the same way). Only stream
            // stdins reach this arm — a regular-file stdin was served
            // fresh by the resolver check above.
            return Some(match read {
                FdReadEndpoint::InheritedProcessStdin => {
                    let mut bytes = Vec::new();
                    let handle = crate::fd::process_std_handle(0);
                    loop {
                        match crate::fd::read_some(handle, 65536) {
                            Ok(chunk) if chunk.is_empty() => break,
                            Ok(chunk) => bytes.extend_from_slice(&chunk),
                            Err(_) => break,
                        }
                    }
                    bytes
                }
                _ => Vec::new(),
            });
        }
        match entry.write.as_ref()? {
            FdWriteEndpoint::File(file) => std::fs::read(&file.path).ok(),
            // GNU /dev/stdout is open("/proc/self/fd/1", O_RDONLY): a FRESH
            // open of the descriptor's target. When the inherited
            // stdout/stderr OS handle is a disk file, reopening reads its
            // bytes from offset 0. For pipes/consoles GNU's read blocks
            // (the reopened read end waits on the same pipe, or the tty
            // waits on the console) — empty keeps the operand
            // well-defined without hanging.
            FdWriteEndpoint::Stdout | FdWriteEndpoint::Stderr => {
                let os_fd = if matches!(entry.write, Some(FdWriteEndpoint::Stdout)) {
                    1
                } else {
                    2
                };
                match crate::fd::disk_file_path(crate::fd::process_std_handle(os_fd)) {
                    Some(path) => std::fs::read(path).ok(),
                    None => Some(Vec::new()),
                }
            }
            FdWriteEndpoint::CoprocStdin { .. }
            | FdWriteEndpoint::ProcessSubstitution { .. }
            // rubash#1898: a /dev/full write endpoint holds no
            // readable bytes.
            | FdWriteEndpoint::FullDevice
            // rubash#2042: neither does a 0644-class synthetic /proc
            // write binding (the entry's bytes ride the read side).
            | FdWriteEndpoint::ProcContentWrite
            // rubash#2385: neither does a complementary channel end
            // by itself — the queue's bytes ride the READ endpoint
            // the open paired it with (served by the read-side arms
            // above whenever the entry carries one).
            | FdWriteEndpoint::PipeChannel(_) => None,
        }
    }

    /// `&self` variant for command-substitution fast paths (the
    /// command_substitution chain is `&self` end to end): collects the
    /// `Capture` flush bytes for the caller to append to the child's
    /// captured stdout. fd-0 consumption is covered separately by the
    /// caller's FUNCTION_STDIN writeback, and temp/handle cleanup still
    /// runs through Drop.
    pub(in crate::executor) fn collect_dev_fd_capture(
        &self,
        m: &DevOperandMaterialization,
    ) -> Vec<u8> {
        let mut captured = Vec::new();
        for (temp, target) in &m.flushes {
            if !matches!(target, DevOperandFlush::Capture) {
                continue;
            }
            if let Ok(bytes) = std::fs::read(temp) {
                captured.extend_from_slice(&bytes);
            }
        }
        captured
    }
}
