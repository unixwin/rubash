mod helpers_and_sed_mkfifo;

use super::*;

impl Executor {
    pub(super) fn external_cat(&mut self, cmd: &CommandNode) -> Result<bool, ExecuteError> {
        // rubash#415: GNU cat parses its whole option surface (getopt_long
        // with argv permutation) before opening anything — a usage error
        // reports `cat: invalid option -- 'Z'' + the Try line and exits 1
        // with NO output, even when operands exist (`cat f -Z', WSL 9.4
        // probe perm.sh). --help/--version print the real binary's own
        // text, so they fall through to the PATH subprocess.
        let parsed = match parse_cat_argv(cmd) {
            CatParsed::HelpOrVersion => return Ok(false),
            CatParsed::Usage(message) => {
                let mut stderr = Vec::new();
                stderr.extend_from_slice(message.as_bytes());
                self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                self.exit_code = 1;
                return Ok(true);
            }
            CatParsed::Options { options, operands } => (options, operands),
        };
        let (options, operands) = parsed;
        // GNU shell_execve (execute_cmd.c) hands execve the command word
        // as typed for argv[0], and coreutils' program_name prints it —
        // `/bin/cat` diagnostics carry `/bin/cat:`, `cat` carries `cat:`
        // (rubash#3315).
        let prog = cmd.words.first().map(String::as_str).unwrap_or("cat");
        let filter = |data: &[u8]| -> Vec<u8> { cat_format(data, &options) };
        if let Some(redirect) = &cmd.redirect_in {
            if redirect.fd.unwrap_or(0) == 0 {
                let target = self.expand_redirect_target(redirect);
                if let Some(fd) = redirect_target_fd(&target) {
                    if let Some(FdReadEndpoint::CoprocStdout { fd: pipe, .. }) =
                        self.fd_table.read_endpoint(fd)
                    {
                        // Drain the coproc's stdout pipe through the slot's
                        // real HANDLE (BROKEN_PIPE maps to EOF in read_some).
                        let mut input = Vec::new();
                        loop {
                            match crate::fd::read_some(pipe.handle, 8192) {
                                Ok(buf) if buf.is_empty() => break,
                                Ok(buf) => input.extend_from_slice(&buf),
                                Err(_) => break,
                            }
                        }
                        self.fd_table.close_input(fd);
                        self.write_cat_output(cmd, &filter(&input))?;
                        self.exit_code = 0;
                        return Ok(true);
                    }
                }
            }
        }

        // rubash#4640: this arm is the stdin-ONLY face (no operands —
        // `cat <<E > out`). With file operands GNU cat reads them in
        // order and serves `-' from the heredoc at its position (the
        // autoconf shape `cat confdefs.h - <<_ACEOF >conftest.$ac_ext`),
        // so the command must fall through to the operand loop below:
        // handling a `>`/`>>` target here wrote the heredoc body alone
        // and dropped the operands — exit 0, silent data loss that broke
        // every autoconf configure check. GNU anchors: the heredoc is
        // bound to fd 0 like any input (redir.c:423
        // here_document_to_fd) and the command's own `> file` is opened
        // by its redirect list (redir.c:237 do_redirections); neither
        // changes coreutils cat.c's operand loop.
        if cmd.heredoc.is_some() && operands.is_empty() {
            let input = self.stdin_string_for_command_mut(cmd).unwrap_or_default();
            let output =
                filter(&crate::executor::substitution_metadata::shell_text_to_raw_bytes(&input));
            if let Some(redirect) = &cmd.append {
                if self.injected_redirect_fd_is_bound(redirect, 1) {
                    self.write_cat_output(cmd, &output)?;
                    self.exit_code = 0;
                    return Ok(true);
                }
                let target = self.expand_redirect_target(redirect);
                // /dev/std*, /dev/fd/N aliases resolve as a dup of the
                // aliased fd (write_dev_stdio_redirect_output) — reopening
                // the alias as a literal path hit CONOUT$ and failed with
                // Permission denied under a redirected stderr (rubash#216).
                if let Some(result) =
                    self.write_dev_stdio_redirect_output(&target, &output, true, true)
                {
                    result?;
                    self.exit_code = 0;
                    return Ok(true);
                }
                let mut file = open_redirect_append(
                    &self.session_path(self.redirect_target_filesystem_path_for_write(&target)),
                )?;
                if !output.is_empty() {
                    crate::fault_injection::maybe_inject_write_fault(Some(1))?;
                }
                file.write_all(&output)?;
                self.exit_code = 0;
                return Ok(true);
            }

            if let Some(redirect) = &cmd.redirect_out {
                // GNU redir.c: all `>` redirects open in order (each file
                // created/truncated); only the last receives output (rubash#1392).
                let mut seen_last = false;
                for r in cmd.redirects.iter().rev() {
                    if !matches!(
                        r.kind,
                        crate::parser::RedirectKind::Output
                            | crate::parser::RedirectKind::ClobberOutput
                    ) {
                        continue;
                    }
                    if r.fd.unwrap_or(1) != 1 {
                        continue;
                    }
                    if seen_last {
                        let t = self.expand_redirect_target(r);
                        if crate::executor::execution_misc::redirect_target_fd(&t).is_none()
                            && !t.starts_with("<(")
                            && !t.starts_with(">(")
                        {
                            let _ = self.create_redirect_output_for(Some(r), &t, r.clobber);
                        }
                    } else {
                        seen_last = true;
                    }
                }
                let target = self.expand_redirect_target(redirect);
                if self.injected_redirect_fd_is_bound(redirect, 1) {
                    self.write_cat_output(cmd, &output)?;
                    self.exit_code = 0;
                    return Ok(true);
                }
                if crate::executor::execution_misc::is_closed_redirect_target(&target) {
                    return Err(self.fail_cat_closed_stdout(cmd));
                }
                // rubash#3980: `>&N` dup2 face before the alias face —
                // see write_cat_dup_fd_output.
                if let Some(result) = self.write_cat_dup_fd_output(cmd, &target, &output) {
                    result?;
                    self.exit_code = 0;
                    return Ok(true);
                }
                if let Some(result) =
                    self.write_dev_stdio_redirect_output(&target, &output, false, redirect.clobber)
                {
                    result?;
                    self.exit_code = 0;
                    return Ok(true);
                }
                // rubash#4138: adopt the retained walk's parked open
                // for this entry before re-opening by path. The
                // emulation layer's retained walk already performed
                // the entry's one open (GNU redir.c do_redirections
                // opens each entry exactly once); under `set -C` the
                // path re-open's O_EXCL then judges the file that
                // very open created and refuses a target that did
                // not exist before the command (`cat <<EOF > new`
                // failed rc=1 and left the walk's empty file). The
                // sibling writers (write_cat_output, open_cat_
                // output_sink) already adopt through
                // take_parked_output_mirror; this heredoc arm kept
                // the pre-#3875 re-open shape.
                let file = match self.take_parked_output_mirror(cmd, &target) {
                    Some(file) => file,
                    None => {
                        self.create_redirect_output_for(Some(redirect), &target, redirect.clobber)?
                    }
                };
                crate::fd::write_redirect_for_fd(1, &file, &output)?;
                self.exit_code = 0;
                return Ok(true);
            }
        }

        // GNU cat: when file operands are present, read from them. Only fall
        // through to stdin when there are no file operands. This matters after
        // `exec 0</dev/null` which stores empty bytes in fd 0: without this
        // ordering, `cat file` would see the empty stdin and return early
        // instead of reading the file operand.
        if !operands.is_empty() {
            let mut output = Vec::new();
            // rubash#1371: operand diagnostics ACCUMULATE here and are
            // emitted together with the output at the end of the loop.
            // Flushing each diagnostic mid-loop through
            // write_buffered_builtin_output applied the command's
            // redirects once (creating `f` for `>f 2>&1` and landing the
            // text there), after which write_cat_output re-created /
            // truncated the same target for the (empty) stdout — the
            // diagnostic was silently lost. GNU opens the redirects
            // once, before cat runs; one combined emit reproduces that.
            let mut diagnostics: Vec<u8> = Vec::new();
            // GNU cat.c: operand failures (missing file, input==output)
            // print a diagnostic and set exit 1 but do NOT stop the loop —
            // later operands are still processed.
            let mut status = 0;
            // A `-' operand is stdin at that position; the first one
            // drains the source, later ones see EOF (GNU cat.c reads
            // stdin once — shared file offset).
            let mut stdin_remaining: Option<Vec<u8>> = None;
            // rubash#4640: whether a SUCCESSFUL drain has happened. GNU
            // reads fd 0 through one shared offset, so a later `-'
            // operand stands at EOF and serves nothing; only a read
            // FAILURE is per-operand (each `-' on a closed or EISDIR
            // fd 0 reports again, #1102/#2101 shapes). Tracked beside
            // stdin_remaining because the take() below consumes the
            // buffer — keying the re-drain on `stdin_remaining.is_none()`
            // re-served an in-memory source (a heredoc body printed once
            // per `-') instead of standing at EOF.
            let mut stdin_drained = false;
            // rubash#1952: a streamed procsub operand (see the dev-fd
            // arm below) writes through ONE output sink kept alive
            // until the finish emit — the finish must append the
            // accumulated remainder to the same sink instead of
            // re-creating (truncating) the target via write_cat_output.
            let operand_count = operands.len();
            let mut operand_index = 0usize;
            let mut procsub_sink: Option<crate::fd::RedirectFile> = None;
            let mut procsub_streamed = false;
            for word in operands {
                operand_index += 1;
                // cmd.words are the already-expanded argv: the simple-command
                // executor ran each word through expand_command_words once
                // (execute_cmd.c execute_disk_command -> expand_words), which
                // performs quote removal — a single-quoted/escaped operand
                // like '$FIX/c' or \$FIX/c arrives with its quotes gone and a
                // LIVE-looking `$`. Re-running expand_word here is a second
                // expansion pass that re-scans that literal text and silently
                // opens a different file (issue #511). Use the argv as-is;
                // same rule as external_sed (rubash#177).
                let target = word.as_str();
                if target == "-" {
                    if !stdin_drained {
                        if self.cat_stdin_closed(cmd) {
                            // rubash#1102: `cat -` on a closed fd 0 — the
                            // read fails EBADF (see fail text in
                            // report_cat_closed_stdin). A failed read is
                            // per-operand: stdin_drained stays false so a
                            // later `-' reports again (GNU cat.c reads and
                            // fails per operand on the shared fd).
                            self.report_cat_closed_stdin(cmd)?;
                            status = 1;
                            stdin_remaining = Some(Vec::new());
                        } else if options.identity() && self.cat_stdin_is_real_process_stdin(cmd) {
                            // rubash#415 (CI coproc.tests hang): GNU cat streams
                            // stdin as chunks arrive (cat.c byte-copy loop); a
                            // buffered drain deadlocks interactive producers —
                            // coproc.tests runs `coproc { cat - ; }`, writes,
                            // reads the echo back, and closes the writer much
                            // later. With identity options and the REAL process
                            // stdin, flush what earlier operands collected and
                            // stream; in-memory sources and formatting keep the
                            // buffered drain (bounded, no cross-process wait).
                            if !output.is_empty() {
                                self.write_cat_output(cmd, &filter(&output))?;
                                output.clear();
                            }
                            self.stream_cat_stdin_operand(cmd)?;
                            stdin_drained = true;
                            stdin_remaining = Some(Vec::new());
                        } else {
                            stdin_remaining = Some(self.cat_stdin_operand_bytes(cmd));
                            // rubash#2101: the operand drain recorded
                            // a hard read error — a directory bound to
                            // fd 0 reads EISDIR, and GNU's cat reports
                            // it for the `-` operand, sets status 1,
                            // and continues with the next operand
                            // (cat.c). Per-operand like the closed fd
                            // above: a later `-' re-reads (and re-reports).
                            if let Some(message) = self.fd_table.read_error.take() {
                                writeln!(&mut diagnostics, "{prog}: -: {message}")?;
                                status = 1;
                            } else {
                                // Clean drain: the shared offset stands
                                // at EOF — a later `-' serves nothing
                                // (rubash#4640).
                                stdin_drained = true;
                            }
                        }
                    }
                    if let Some(bytes) = stdin_remaining.take() {
                        output.extend(bytes);
                    }
                    continue;
                }
                // `/dev/std*`, `/dev/fd/N`, `/proc/self/fd/N`: for stream
                // endpoints GNU's open attaches to the descriptor — the
                // in-process equivalent reads the fd endpoint's remaining
                // bytes (shared offset); a regular-file endpoint re-opens
                // fresh and serves the whole file (rubash#2256, inside
                // dev_fd_operand_bytes / dev_fd_operand_live_file).
                if let Some(fd) = crate::executor::dev_fd_operands::dev_operand_fd(target) {
                    // rubash#1952: an identity cat over a live File
                    // endpoint (a process substitution's pipe, a FIFO)
                    // streams chunk-wise as bytes arrive — GNU cat.c's
                    // byte-copy loop over the dup'd descriptor. The
                    // buffered serve below drains the endpoint whole,
                    // which starves on a non-terminating producer.
                    // Formatting options keep the buffered serve (their
                    // state spans the whole stream — see
                    // stream_inherited_cat). The stream is taken only
                    // for the LAST operand with no diagnostics pending:
                    // earlier output flushes into the sink in order,
                    // and nothing buffered can follow the stream, so
                    // the finish emit stays a pure append.
                    if options.identity()
                        && fd >= 3
                        && operand_index == operand_count
                        && diagnostics.is_empty()
                    {
                        if let Some(file) = self.dev_fd_operand_live_file(cmd, fd) {
                            if procsub_sink.is_none() && !procsub_streamed {
                                procsub_sink = self.open_cat_output_sink(cmd)?;
                            }
                            if !output.is_empty() {
                                match procsub_sink.as_mut() {
                                    Some(sink_file) => {
                                        crate::fd::write_redirect_for_fd(
                                            1,
                                            sink_file,
                                            &filter(&output),
                                        )?;
                                    }
                                    None => {
                                        self.write_cat_output(cmd, &filter(&output))?;
                                    }
                                }
                                output.clear();
                            }
                            self.stream_cat_file_operand(cmd, &file, &mut procsub_sink)?;
                            procsub_streamed = true;
                            continue;
                        }
                    }
                    match self.dev_fd_operand_bytes_for_command(cmd, fd) {
                        Some(read) if read.stdout_file && !read.bytes.is_empty() => {
                            // GNU cat.c: input resolves to the file fd 1
                            // writes to — report and skip it. Bare, like
                            // every cat diagnostic (rubash#1596).
                            writeln!(
                                &mut diagnostics,
                                "{prog}: {}: input file is output file",
                                target
                            )?;
                            status = 1;
                            continue;
                        }
                        Some(read) => output.extend(read.bytes),
                        None => {
                            // GNU cat.c reports its own errors bare, with
                            // no shell diagnostic prefix (rubash#1309).
                            // rubash#2276: when the alias layer refuses
                            // the spelling-open (a socket endpoint), the
                            // reason is its ENXIO, not ENOENT.
                            let reason =
                                match crate::executor::dev_fd_operands::dev_operand_fd(target)
                                    .and_then(|fd| self.fd_alias_spelling_open_error(fd))
                                {
                                    Some(error) => crate::posix_errors::message(&error),
                                    None => "No such file or directory".to_string(),
                                };
                            writeln!(&mut diagnostics, "{prog}: {}: {}", target, reason)?;
                            status = 1;
                        }
                    }
                    continue;
                }
                // Q11 /proc P1 (docs/proc-vfs-plan.md hook B2): synthetic
                // files are served before the filesystem.
                if let Some(bytes) = crate::special_paths::synthetic_proc_content(target) {
                    output.extend(bytes);
                    continue;
                }
                // SyntheticLink (rubash#1900): exe/cwd operands read
                // through the resolved target (session cwd for
                // self/cwd, per the G-02 anchoring); errors keep the
                // bare GNU cat diagnostic shape used below.
                if let Some(link) = {
                    let (cwd_forms, root_forms) = self.proc_link_forms();
                    crate::special_paths::synthetic_link_target(
                        target,
                        Some(&cwd_forms),
                        Some(&root_forms),
                    )
                } {
                    match fs::read(&link.native) {
                        Ok(bytes) => output.extend(bytes),
                        Err(error) => {
                            // rubash#2027: the operand renders through GNU
                            // cat's quotef and the reason keeps the real
                            // errno mapping (including the Windows
                            // reserved-name to ENOENT inference).
                            writeln!(
                                &mut diagnostics,
                                "{prog}: {}: {}",
                                super::command_substitution::gnu_cat_quoted_operand(target),
                                crate::posix_errors::path_strerror(target, &error)
                            )?;
                            status = 1;
                        }
                    }
                    continue;
                }
                // niubash#177: resolve through the operand form so a
                // virtual-root file operand that exists only under its
                // `.exe` spelling (`/usr/bin/seq`) opens here exactly as it
                // would in a spawned cat.exe (same exists-first rule as the
                // argv funnel). `<(cmd)` carrier paths exist, so the
                // resolver keeps them byte-identical for procsub_stream_take.
                // G-02: cat is emulated in-process here (not spawned),
                // so a relative operand must anchor at the session cwd
                // itself; procsub carrier paths are absolute and pass
                // through unchanged.
                let native = crate::executor::path::windows_operand_file_path(
                    shell_path_to_windows(target, &self.shell_state.env_vars),
                    &self.shell_state.env_vars,
                );
                let win = self.session_path(native.clone());
                // rubash#1903: a WinuxCmd fifo marker operand is the
                // read side of the named-pipe rendezvous, not a file
                // holding the marker bytes — WinuxCmd's own cat
                // bridges its operand the same way (file_io), and the
                // issue's repro (`echo hi > f & cat f`) reads through
                // whichever cat the ecosystem resolves, so the
                // emulated reader must meet the writer here. Buffered
                // like this handler's other operand serves: the read
                // runs to the writer's EOF, which is the fifo's own
                // close semantics.
                #[cfg(windows)]
                if crate::winuxcmd_fifo::path_is_winuxcmd_fifo(&win) {
                    let read = crate::winuxcmd_fifo::open_winuxcmd_fifo_read(&win, &|| {
                        crate::winuxcmd_fifo::fifo_wait_interrupted(&self.shell_state.env_vars)
                    })
                    .and_then(|mut file| {
                        use std::io::Read;
                        let mut bytes = Vec::new();
                        file.read_to_end(&mut bytes).map(|_| bytes)
                    });
                    match read {
                        Ok(bytes) => output.extend(bytes),
                        Err(error) => {
                            writeln!(
                                &mut diagnostics,
                                "{prog}: {}: {}",
                                target,
                                crate::posix_errors::message(&error)
                            )?;
                            status = 1;
                        }
                    }
                    continue;
                }
                // rubash#4175: GNU cat.c — an operand naming the file
                // fd 1 writes to is refused, never served. This bites
                // hardest under an exec-persisted stdout: the serve
                // below reads the whole file and the finish emit
                // writes it back onto itself (the file doubles), where
                // a spawned cat fstats its inherited fd 1 and reports
                // the collision. The /dev/fd face above judges by
                // binding; plain operands judge by filesystem
                // identity (cat_operand_is_output_file). Bare, like
                // every cat diagnostic (rubash#1596).
                if self.cat_operand_is_output_file(cmd, &win) {
                    writeln!(
                        &mut diagnostics,
                        "{prog}: {}: input file is output file",
                        target
                    )?;
                    status = 1;
                    continue;
                }
                // `<(cmd)` carrier path: the word names a draining stream —
                // serve the shared remainder (subst.c:7143).
                // rubash#3198: the plain read goes through the cwd
                // anchor (read_session_anchored) — this face runs
                // in-process, so without it a relative operand that
                // escapes a DELETED session cwd via `..` dies on the
                // joined path string where a spawned cat (fchdir'd
                // onto the anchor inode) reads it fine.
                let read = match self.procsub_stream_take(&win) {
                    Some(bytes) => Ok(bytes),
                    None => self.read_session_anchored(&native, &win),
                };
                match read {
                    Ok(bytes) => output.extend(bytes),
                    Err(error) => {
                        // GNU cat.c: cat reports its own operand errors
                        // bare — `cat: <file>: <strerror>` with the REAL
                        // strerror and no shell diagnostic prefix. The
                        // discarded error flattened EACCES/EISDIR to a
                        // blanket ENOENT text behind the script prefix
                        // (rubash#1309). rubash#2027: the operand itself
                        // renders through GNU cat's quotef (coreutils
                        // `error (0, errno, "%s", quotef (name))`), so
                        // `cat '<(echo hi)'` reports
                        // `cat: '<(echo hi)': No such file or directory`,
                        // and the reason keeps the real-errno mapping —
                        // on Windows a name bearing the reserved `<`/`>`
                        // bytes can never exist, so the invalid-name
                        // rejection reads ENOENT exactly like the Unix
                        // lookup failure it stands in for.
                        writeln!(
                            &mut diagnostics,
                            "{prog}: {}: {}",
                            super::command_substitution::gnu_cat_quoted_operand(target),
                            crate::posix_errors::path_strerror(target, &error)
                        )?;
                        status = 1;
                    }
                }
            }
            let output = filter(&output);
            if diagnostics.is_empty() {
                if procsub_streamed {
                    // rubash#1952: the streamed operand already wrote
                    // through the sink; append the (normally empty)
                    // remainder there — write_cat_output would
                    // re-create and truncate the target.
                    match procsub_sink.as_mut() {
                        Some(sink_file) => crate::fd::write_redirect_for_fd(1, sink_file, &output)?,
                        None => self.write_cat_output(cmd, &output)?,
                    }
                } else {
                    self.write_cat_output(cmd, &output)?;
                }
            } else {
                // rubash#1371: ONE emit for both streams so the ordered
                // redirect walk opens each target exactly once — with
                // `>f 2>&1` the diagnostic lands in f alongside the
                // output instead of being truncated away by a second
                // open (see the accumulator note above).
                self.write_buffered_builtin_output(cmd, &output, &diagnostics)?;
            }
            self.exit_code = status;
            return Ok(true);
        }

        // rubash#1102: no operands and fd 0 is closed — GNU cat's read
        // fails EBADF (the string funnel models closed as empty, which
        // would silently exit 0).
        if self.cat_stdin_closed(cmd) {
            self.report_cat_closed_stdin(cmd)?;
            self.exit_code = 1;
            return Ok(true);
        }

        // rubash#3792: no operands and fd 0 is a `<&N` dup of a
        // write-only fd — GNU cat's read fails EBADF. The text
        // channel declined above (it serves no bytes for a dup of a
        // write-only description), and the plain-stdin fall-through
        // below would otherwise read the pipe/process stdin or
        // decline to a spawn that no longer exists on this path.
        // The check sits beside the closed-stdin check, before any
        // stdin serve, so a pipeline stage's FUNCTION_STDIN never
        // pre-empts it.
        if self.cat_stdin_write_only_dup_source(cmd).is_some() {
            self.report_cat_write_only_dup_stdin(cmd)?;
            self.exit_code = 1;
            return Ok(true);
        }

        if let Some(input) = self.stdin_string_for_command_mut(cmd) {
            self.write_cat_output(
                cmd,
                &filter(&crate::executor::substitution_metadata::shell_text_to_raw_bytes(&input)),
            )?;
            self.exit_code = 0;
            return Ok(true);
        }

        // No operands: plain stdin shapes (the operand loop above already
        // returned). This block keeps the original cascade order.
        {
            if let Some(input) = self.read_function_stdin('\0', None, false, false, false) {
                self.write_cat_output(
                    cmd,
                    &filter(
                        &crate::executor::substitution_metadata::shell_text_to_raw_bytes(&input),
                    ),
                )?;
                self.exit_code = 0;
                return Ok(true);
            }
            if cmd.redirect_in.is_none() && cmd.heredoc.is_none() && cmd.here_string.is_none() {
                // fd 0 may carry a real/virtual endpoint from a compound
                // redirect (`{ cat; } <&3`) — GNU reads fd 0 directly.
                if !matches!(
                    self.fd_table.read_endpoint(0),
                    None | Some(FdReadEndpoint::InheritedProcessStdin)
                ) {
                    if let Some(bytes) = self.fd_table.read_all_bytes(0) {
                        // rubash#2101: the drain recorded a hard read
                        // error (a directory bound to fd 0 reads
                        // EISDIR) — GNU's cat reports it for the
                        // implicit `-` and fails (cat.c), it does not
                        // exit 0 on the empty read.
                        if let Some(message) = self.fd_table.read_error.take() {
                            let mut stderr = Vec::new();
                            writeln!(&mut stderr, "{prog}: -: {message}")?;
                            self.write_buffered_builtin_output(cmd, &filter(&bytes), &stderr)?;
                            self.exit_code = 1;
                            return Ok(true);
                        }
                        self.write_cat_output(cmd, &filter(&bytes))?;
                        self.exit_code = 0;
                        return Ok(true);
                    }
                }
            }
            if cmd.redirect_in.is_none()
                && cmd.heredoc.is_none()
                && cmd.here_string.is_none()
                && self
                    .shell_state
                    .env_vars
                    .get(INHERIT_PROCESS_STDIN)
                    .map(String::as_str)
                    == Some("1")
            {
                return self.stream_inherited_cat(cmd, &options);
            }
            Ok(false)
        }
    }
}
