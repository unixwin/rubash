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
        mut stdin: DevOperandStdin,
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
                        DevOperandStdin::OwnStream => None,
                        DevOperandStdin::Spooled(path) => {
                            // The spawn site created the spool outside
                            // any materialization record; adopt it so
                            // it is removed with the other operand
                            // temps. Several fd-0 operands share the
                            // one spool (they name the one stream), so
                            // the adoption happens once.
                            if !m.temps.contains(path) {
                                m.temps.push(path.clone());
                            }
                            Some(path.to_string_lossy().into_owned())
                        }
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
}
