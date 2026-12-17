use super::options_diag::*;
use super::*;
use crate::executor::markers::{DATA_DOLLAR, DATA_DOLLAR_STR};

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
                crate::fd::write_redirect_file_all(&file, &output)?;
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
                                        crate::fd::write_redirect_file_all(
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
                        Some(sink_file) => crate::fd::write_redirect_file_all(sink_file, &output)?,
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

    /// True when cat's stdin source is a CLOSED fd 0 (rubash#1102): the
    /// command's own `<&-`/`0<&-`, or an `exec <&-` earlier in the stage
    /// left a closed entry in the fd table. Heredocs/here-strings are
    /// bodies, not descriptors, and never count as closed.
    fn cat_stdin_closed(&self, cmd: &CommandNode) -> bool {
        if cmd.heredoc.is_some() || cmd.here_string.is_some() {
            return false;
        }
        if let Some(redirect) = &cmd.redirect_in {
            if redirect.fd.unwrap_or(0) != 0 {
                return false;
            }
            let target = self.expand_redirect_target(redirect);
            if is_closed_redirect_target(&target) {
                return true;
            }
            // rubash#2503: a dup winner whose SOURCE descriptor is
            // closed in the table reads a closed stdin too. The
            // redirect layer only lets the SELF-dup through (GNU
            // redir.c:1151 gates the dup2 on redir_fd != redirector;
            // a non-self dup of a closed fd fails the redirection
            // upstream and the emulation never runs), so a closed
            // source here is exactly that surviving self-dup.
            if let Some((source, _)) =
                crate::executor::execution_misc::redirect_target_fd_and_move(&target)
            {
                return self.fd_table.is_closed(source);
            }
            return false;
        }
        if matches!(
            super::shell_options::fd0_stdin_redirect_winner(cmd),
            Some(crate::parser::RedirectKind::CloseInput)
        ) {
            return true;
        }
        self.fd_table.is_closed(0)
    }

    /// rubash#3792: the fd-0 stdin winner is a `<&N` dup of a fd that is
    /// open WRITE-only (no read endpoint, but a live write endpoint —
    /// `exec 3>f`). GNU dup2'd that descriptor onto fd 0 (redir.c:1193),
    /// so cat's own reads fail EBADF. Only the dup SPELLING counts: an
    /// fd-alias path spelling (`< /dev/fd/N`) is an open over the alias
    /// layer (#1963) and reads the target fine. An in-list source
    /// (`cmd 3>f1 <&3`) is not covered — the ambient table holds no
    /// binding for it yet; see REPORT.
    fn cat_stdin_write_only_dup_source(&self, cmd: &CommandNode) -> Option<u32> {
        if let Some(winner) = super::shell_options::fd0_stdin_redirect_winner(cmd) {
            if !matches!(winner, crate::parser::RedirectKind::DuplicateInput) {
                return None;
            }
        }
        let redirect = cmd.redirect_in.as_ref()?;
        if redirect.fd.unwrap_or(0) != 0
            || !matches!(redirect.kind, crate::parser::RedirectKind::DuplicateInput)
        {
            return None;
        }
        let target = self.expand_redirect_target(redirect);
        if !target.starts_with('&') {
            return None;
        }
        let (source, _) = crate::executor::execution_misc::redirect_target_fd_and_move(&target)?;
        if self.fd_table.read_endpoint(source).is_some() {
            return None;
        }
        if self.fd_table.write_endpoint(source).is_some() {
            return Some(source);
        }
        None
    }

    /// GNU coreutils cat on a dup'd write-only stdin (cat.c): the read
    /// fails EBADF and cat reports exactly ONE line. The close of
    /// standard input succeeds on a write-only descriptor, unlike the
    /// closed-stdin face below, whose failing close earns a second
    /// line. The line is cat's OWN stderr, written bare (rubash#1596 /
    /// rubash#1309: no shell envelope).
    fn report_cat_write_only_dup_stdin(&mut self, cmd: &CommandNode) -> Result<(), ExecuteError> {
        let prog = cmd.words.first().map(String::as_str).unwrap_or("cat");
        let mut stderr = Vec::new();
        writeln!(&mut stderr, "{prog}: -: Bad file descriptor")?;
        self.write_buffered_builtin_output(cmd, &[], &stderr)?;
        Ok(())
    }

    /// GNU coreutils cat on a closed stdin (cat.c): the read fails and the
    /// close of standard input fails too — two diagnostics, and the caller
    /// sets exit status 1. The lines are cat's OWN stderr, written bare:
    /// an external command's diagnostics never carry the shell's
    /// `script: line N:` envelope (rubash#1596; the same convention
    /// rubash#1309 established for cat's operand errors).
    fn report_cat_closed_stdin(&mut self, cmd: &CommandNode) -> Result<(), ExecuteError> {
        // Same argv[0] rule as external_cat (rubash#3315).
        let prog = cmd.words.first().map(String::as_str).unwrap_or("cat");
        let mut stderr = Vec::new();
        writeln!(&mut stderr, "{prog}: -: Bad file descriptor")?;
        writeln!(
            &mut stderr,
            "{prog}: closing standard input: Bad file descriptor"
        )?;
        self.write_buffered_builtin_output(cmd, &[], &stderr)?;
        Ok(())
    }

    /// The `-' operand's bytes: the command's own stdin source (heredoc /
    /// captured stdin / fd 0 endpoint), drained once. Best-effort for the
    /// common shapes — a live inherited pipe is read to EOF.
    fn cat_stdin_operand_bytes(&mut self, cmd: &CommandNode) -> Vec<u8> {
        use std::io::Read;
        if let Some(input) = self.stdin_string_for_command_mut(cmd) {
            return crate::executor::substitution_metadata::shell_text_to_raw_bytes(&input);
        }
        // rubash#3792: the `-' operand's stdin is a `<&N` dup of a
        // write-only fd — the text channel declined above (the dup
        // serves no bytes; its reads fail EBADF), and fd 0 was never
        // rebound, so the fall-throughs below would hand back an
        // empty stream and exit 0. Record the hard read error the
        // #2101 face already reports for the `-' operand
        // (`{prog}: -: ...`, status 1); the caller takes it from
        // fd_table.read_error.
        if self.cat_stdin_write_only_dup_source(cmd).is_some() {
            self.fd_table.read_error = Some("Bad file descriptor".to_string());
            return Vec::new();
        }
        if !matches!(
            self.fd_table.read_endpoint(0),
            None | Some(FdReadEndpoint::InheritedProcessStdin)
        ) {
            if let Some(bytes) = self.fd_table.read_all_bytes(0) {
                return bytes;
            }
        }
        if cmd.redirect_in.is_none() && cmd.heredoc.is_none() && cmd.here_string.is_none() {
            // rubash#4149: a live console stdin is collected through
            // the canonical line discipline, like the streaming arms.
            if self.console_line_discipline_armed() {
                return self.disciplined_process_stdin_bytes().unwrap_or_default();
            }
            let mut stdin = std::io::stdin().lock();
            let mut bytes = Vec::new();
            let _ = stdin.read_to_end(&mut bytes);
            return bytes;
        }
        Vec::new()
    }

    /// True when the command's stdin is the real process stdin — the only
    /// `cat -' source whose buffered drain can block on a live cross-process
    /// writer (coproc pipes). Mirrors the last-resort arm of
    /// cat_stdin_operand_bytes.
    fn cat_stdin_is_real_process_stdin(&self, cmd: &CommandNode) -> bool {
        if cmd.redirect_in.is_some() || cmd.heredoc.is_some() || cmd.here_string.is_some() {
            return false;
        }
        // rubash#3995: classify from non-consuming facts only. The
        // earlier probe called stdin_string_for_command, whose
        // fd-table arm DRAINS a File endpoint's shared-offset stream
        // (read_fd_read_endpoint_bytes read_to_end): for a `cat -`
        // inside a compound whose redirect bound fd 0 in the table,
        // or after an exec rebind (the cat node itself carries no
        // redirect), the probe ate the bytes and the operand serve
        // in cat_stdin_operand_bytes then read an exhausted stream
        // -- the grouped `cat -` printed nothing. Every Some-arm of
        // that text ladder has a presence-level twin: an fd-0
        // redirect winner on the command (heredoc / here-string /
        // dup / file / close), a closed fd 0, a staged FUNCTION_STDIN
        // buffer, or an in-memory fd-0 endpoint (the Text /
        // ProcessSubstitution snapshot). What remains is settled by
        // the endpoint-class check below, exactly as before.
        if super::shell_options::fd0_stdin_redirect_winner(cmd).is_some() {
            return false;
        }
        if self.fd_table.is_closed(0) {
            return false;
        }
        if self.function_stdin_remaining().is_some() {
            return false;
        }
        if self.fd_table.input_snapshot_bytes(0).is_some() {
            return false;
        }
        matches!(
            self.fd_table.read_endpoint(0),
            None | Some(FdReadEndpoint::InheritedProcessStdin)
        )
    }

    /// The `-' operand's streaming copy: read a chunk, emit it, repeat —
    /// GNU cat.c's byte-copy loop. Identity options only (formatting needs
    /// whole-stream state).
    fn stream_cat_stdin_operand(&mut self, cmd: &CommandNode) -> Result<(), ExecuteError> {
        use std::io::Read;
        // The output target is opened ONCE for the whole copy: `write_cat_output`
        // recreates (truncates) it per call, so a per-8 KiB-chunk caller kept
        // only the last chunk (niubash#198).
        let mut sink = self.open_cat_output_sink(cmd)?;
        // rubash#4149: a live console stdin streams through the
        // canonical line discipline; every other source keeps the
        // raw chunk copy below.
        if self.console_line_discipline_armed() {
            return self.stream_disciplined_cat_stdin(cmd, &mut sink);
        }
        let mut stdin = std::io::stdin().lock();
        let mut buffer = [0_u8; 8192];
        let mut wrote_any = false;
        loop {
            let count = stdin.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            wrote_any = true;
            match sink.as_mut() {
                Some(file) => crate::fd::write_redirect_file_all(file, &buffer[..count])?,
                None => self.write_cat_output(cmd, &buffer[..count])?,
            }
        }
        if !wrote_any && sink.is_none() {
            self.write_cat_output(cmd, &[])?;
        }
        Ok(())
    }
    /// rubash#1952: stream a live fd-table File endpoint (a process
    /// substitution's pipe read end) to the cat output as bytes
    /// arrive, the way GNU cat.c copies the dup'd descriptor — the
    /// buffered operand serve drains the endpoint whole and starves
    /// on a non-terminating producer. The output target is opened
    /// ONCE for the whole copy (see stream_cat_stdin_operand).
    fn stream_cat_file_operand(
        &mut self,
        cmd: &CommandNode,
        file: &FileFd,
        sink: &mut Option<crate::fd::RedirectFile>,
    ) -> Result<(), ExecuteError> {
        loop {
            let chunk = crate::fd::read_some(file.handle, 8192).map_err(ExecuteError::IoError)?;
            if chunk.is_empty() {
                break;
            }
            match sink.as_mut() {
                Some(sink_file) => crate::fd::write_redirect_file_all(sink_file, &chunk)?,
                None => self.write_cat_output(cmd, &chunk)?,
            }
        }
        Ok(())
    }

    /// rubash#4149: whether the inherited process stdin is a Windows
    /// console in line-input mode — the one stdin source whose bytes
    /// need the canonical line discipline (read_helpers::
    /// ConsoleLineDiscipline). Pipes, files and Unix ttys already
    /// deliver the GNU stream (a Unix kernel applies the discipline
    /// itself), so their readers keep the raw copies below. The one
    /// armed gate for every inherited-stdin consumer — the streaming
    /// and buffered cat readers here, and the drain-style text
    /// consumer (read_inherited_process_stdin_to_string, rubash#4172).
    pub(in crate::executor) fn console_line_discipline_armed(&self) -> bool {
        cfg!(windows)
            && super::read_helpers::stdin_veof_armed(crate::fd::process_std_handle(0), false)
    }

    /// rubash#4149: collect the inherited process stdin through the
    /// canonical line discipline (console source only; see
    /// console_line_discipline_armed). Byte-wise reads like the read
    /// transports (read_helpers::read_stdin_until), so an EOF verdict
    /// stops the collection with the rest of the stream still queued
    /// for the next reader.
    pub(in crate::executor) fn disciplined_process_stdin_bytes(&self) -> std::io::Result<Vec<u8>> {
        let handle = crate::fd::process_std_handle(0);
        let mut discipline = super::read_helpers::ConsoleLineDiscipline::new();
        let mut out = Vec::new();
        loop {
            let buf = crate::fd::read_some(handle, 1)?;
            if buf.is_empty() {
                discipline.finish(&mut out);
                break;
            }
            if discipline.feed(buf[0], &mut out) {
                break;
            }
        }
        Ok(out)
    }

    /// rubash#4149: stream the inherited process stdin through the
    /// canonical line discipline into the cat output sink (console
    /// source only), emitting each line/flush as it becomes
    /// deliverable — GNU cat.c's byte-copy loop under a canonical
    /// tty, where a VEOF flush reaches the child before any newline.
    fn stream_disciplined_cat_stdin(
        &mut self,
        cmd: &CommandNode,
        sink: &mut Option<crate::fd::RedirectFile>,
    ) -> Result<(), ExecuteError> {
        let handle = crate::fd::process_std_handle(0);
        let mut discipline = super::read_helpers::ConsoleLineDiscipline::new();
        let mut out: Vec<u8> = Vec::new();
        loop {
            let buf = crate::fd::read_some(handle, 1).map_err(ExecuteError::IoError)?;
            let verdict = if buf.is_empty() {
                discipline.finish(&mut out);
                true
            } else {
                discipline.feed(buf[0], &mut out)
            };
            if !out.is_empty() {
                let chunk = std::mem::take(&mut out);
                match sink.as_mut() {
                    Some(file) => crate::fd::write_redirect_file_all(file, &chunk)?,
                    None => self.write_cat_output(cmd, &chunk)?,
                }
            }
            if verdict {
                break;
            }
        }
        Ok(())
    }

    fn stream_inherited_cat(
        &mut self,
        cmd: &CommandNode,
        options: &CatOptions,
    ) -> Result<bool, ExecuteError> {
        use std::io::Read;

        if !options.identity() {
            // The line filters (numbering, squeeze, $-ends) carry state
            // across the whole stream, so a formatting invocation reads to
            // EOF first (GNU streams; the in-process emulation buffers —
            // bounded by the input, like every other emulated reader).
            // rubash#4149: a live console stdin is collected through
            // the canonical line discipline instead of raw.
            if self.console_line_discipline_armed() {
                let input = self.disciplined_process_stdin_bytes()?;
                self.write_cat_output(cmd, &cat_format(&input, options))?;
                self.exit_code = 0;
                return Ok(true);
            }
            let mut stdin = std::io::stdin().lock();
            let mut input = Vec::new();
            stdin.read_to_end(&mut input)?;
            self.write_cat_output(cmd, &cat_format(&input, options))?;
            self.exit_code = 0;
            return Ok(true);
        }
        let mut sink = self.open_cat_output_sink(cmd)?;
        // rubash#4149: a live console stdin streams through the
        // canonical line discipline; every other source keeps the
        // raw chunk copy below.
        if self.console_line_discipline_armed() {
            self.stream_disciplined_cat_stdin(cmd, &mut sink)?;
            self.exit_code = 0;
            return Ok(true);
        }
        let mut stdin = std::io::stdin().lock();
        let mut buffer = [0_u8; 8192];
        let mut wrote_any = false;
        loop {
            let count = stdin.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            wrote_any = true;
            match sink.as_mut() {
                Some(file) => crate::fd::write_redirect_file_all(file, &buffer[..count])?,
                None => self.write_cat_output(cmd, &buffer[..count])?,
            }
        }
        if !wrote_any && sink.is_none() {
            self.write_cat_output(cmd, &[])?;
        }
        self.exit_code = 0;
        Ok(true)
    }

    pub(super) fn external_sed(&mut self, cmd: &CommandNode) -> Result<bool, ExecuteError> {
        // rubash#1903 residual census (S6, 2026-10-29): this arm can
        // never read a file operand — sed_script_args declines any
        // invocation carrying one — so there is no emulated-reader
        // face that could mistake a WinuxCmd fifo marker for a plain
        // file; operand shapes fall through to the spawned sed,
        // whose own side bridges the rendezvous. The pipeline sed
        // arm shares the same admission, and the only grep arm
        // (pipeline_exec::inline_grep_args) declines file operands
        // identically. cat, the one emulated reader that does take
        // operands, is bridged above (path_is_winuxcmd_fifo).
        //
        // cmd.words are the already-expanded argv (the simple-command
        // executor expanded each word once, execute_cmd.c
        // execute_disk_command -> expand_words). Re-running expand_word here
        // would be a second expansion pass: a quoted argument whose literal
        // text contains ` or $ (e.g. sed 's/\`x\`/y/' — single-quoted data,
        // parse.y:5416 read_token_word shellquote branch) gets its decoded
        // backticks re-scanned as live command substitution and executed
        // (rubash#177). Use the argv as-is.
        let args = cmd.words[1..].to_vec();
        if apply_simple_sed_args("", &args).is_none() {
            return Ok(false);
        }
        let Some(input) = self
            .stdin_string_for_command_mut(cmd)
            .or_else(|| self.read_function_stdin('\0', None, false, false, false))
            .or_else(|| self.read_inherited_process_stdin_to_string())
        else {
            return Ok(false);
        };
        let Some(output) = apply_simple_sed_args(&input, &args) else {
            return Ok(false);
        };
        self.write_cat_output(cmd, output.as_bytes())?;
        self.exit_code = 0;
        Ok(true)
    }

    pub(super) fn external_mkfifo(&mut self, cmd: &CommandNode) -> Result<bool, ExecuteError> {
        // rubash#1725 (2026-10-27 narrowing ruling): off Windows the
        // platform has a real fifo object, so the emulation must not
        // answer at all — decline and let the resolved PATH binary
        // create the fifo (dispatch reaches this handler only when the
        // name resolved, rubash#1545).
        //
        // rubash#1903 supersedes the Windows half of the #1725
        // refusal. That refusal's rationale was that creating a
        // regular file instead of a fifo "would silently change
        // semantics (a fifo's blocking open/read behavior would
        // become an instant regular-file EOF)". The premise is gone:
        // the shell now recognizes the WinuxCmd fifo marker and
        // bridges redirect opens of it to the named-pipe rendezvous
        // (crate::winuxcmd_fifo), so creating the marker in WinuxCmd's
        // on-disk format completes the semantics instead of faking
        // them — `mkfifo f; echo hi > f & cat f` works end to end,
        // and WinuxCmd tools bridge the same marker from their side.
        // GNU coreutils mkfifo reports per-operand failures and
        // exits 1 — the creation loop below keeps that shape.
        #[cfg(not(windows))]
        {
            let _ = cmd;
            Ok(false)
        }
        #[cfg(windows)]
        {
            // -m/--mode consumes a value; -Z/--context is accepted
            // and ignored (no SELinux context exists on Windows).
            // argv as-is — no second expand_word pass (issue
            // #555, see external_mkdir). Diagnostics are the emulated
            // command's own stderr and go through the command's
            // redirections (rubash#1372/#1725), never straight to the
            // terminal via the shell's default stderr.
            //
            // rubash#1945: the usage-error shapes are GNU's, not the
            // per-operand refusal — a missing -m value and a missing
            // operand are getopt/operand diagnostics with the Try
            // line, and an invocation with no operand at all must
            // not exit 0 in silence.
            let mut mode_pending: Option<bool> = None; // Some(true): --mode form
            let mut mode: Option<String> = None;
            let mut no_more_flags = false;
            let mut failed = false;
            let mut operands: Vec<&str> = Vec::new();
            let mut stderr: Vec<u8> = Vec::new();
            'words: for word in &cmd.words[1..] {
                let expanded = word.as_str();
                if mode_pending.is_some() {
                    mode = Some(expanded.to_string());
                    mode_pending = None;
                    continue;
                }
                if !no_more_flags && expanded == "--" {
                    no_more_flags = true;
                    continue;
                }
                if !no_more_flags && expanded.starts_with("--") {
                    let (typed, attached) = match expanded[2..].split_once('=') {
                        Some((name, value)) => (name, Some(value)),
                        None => (&expanded[2..], None),
                    };
                    match resolve_long_option(typed, MKFIFO_LONG_OPTIONS) {
                        LongResolution::Matched(entry) => {
                            if entry.arg == LongArg::NoArg && attached.is_some() {
                                diag_option_no_argument_allowed(&mut stderr, "mkfifo", entry.name);
                                failed = true;
                                break 'words;
                            }
                            if entry.name == "mode" {
                                match attached {
                                    Some(value) => mode = Some(value.to_string()),
                                    None => mode_pending = Some(true),
                                }
                            }
                        }
                        LongResolution::Unknown => {
                            diag_unrecognized_option(&mut stderr, "mkfifo", expanded);
                            failed = true;
                            break 'words;
                        }
                        LongResolution::Ambiguous(candidates) => {
                            diag_ambiguous_option(&mut stderr, "mkfifo", expanded, &candidates);
                            failed = true;
                            break 'words;
                        }
                        // No mkfifo table entry is no_abbrev.
                        LongResolution::Abbreviated(_) => {}
                    }
                    continue;
                }
                if !no_more_flags && expanded.starts_with('-') && expanded != "-" {
                    let cluster: Vec<char> = expanded[1..].chars().collect();
                    let mut position = 0;
                    while position < cluster.len() {
                        match cluster[position] {
                            // -m takes the rest of the cluster as
                            // its value, or the next word when it
                            // ends the cluster.
                            'm' => {
                                if position + 1 == cluster.len() {
                                    mode_pending = Some(false);
                                } else {
                                    mode = Some(cluster[position + 1..].iter().collect());
                                }
                                break;
                            }
                            'Z' => {}
                            bad => {
                                diag_invalid_short_option(&mut stderr, "mkfifo", bad);
                                failed = true;
                                break 'words;
                            }
                        }
                        position += 1;
                    }
                    continue;
                }
                operands.push(expanded);
            }
            if !failed {
                if let Some(long_form) = mode_pending {
                    if long_form {
                        diag_option_requires_argument(&mut stderr, "mkfifo", "mode");
                    } else {
                        diag_short_option_requires_argument(&mut stderr, "mkfifo", 'm');
                    }
                    failed = true;
                } else if operands.is_empty() {
                    let _ = writeln!(stderr, "mkfifo: missing operand");
                    diag_try_line(&mut stderr, "mkfifo");
                    failed = true;
                } else if let Some(mode) = &mode {
                    if mode.is_empty() || !mode.chars().all(|ch| ('0'..='7').contains(&ch)) {
                        let _ = writeln!(stderr, "mkfifo: invalid mode '{mode}'");
                        failed = true;
                    }
                }
            }
            if !failed {
                // WinuxCmd's readonly rule (mkfifo.cpp): an octal
                // mode without any write bit — no digit from 02367
                // anywhere — maps to the DOS readonly attribute.
                let readonly = mode.as_deref().is_some_and(|mode| {
                    !mode.is_empty()
                        && mode.chars().all(|ch| ('0'..='7').contains(&ch))
                        && !mode.contains(['0', '2', '3', '6', '7'])
                });
                for expanded in &operands {
                    let path = self
                        .session_path(shell_path_to_windows(expanded, &self.shell_state.env_vars));
                    // GNU coreutils reports per-operand failures and
                    // continues with the rest, exiting 1.
                    if std::fs::metadata(&path).is_ok() {
                        let _ = writeln!(
                            stderr,
                            "mkfifo: cannot create fifo '{expanded}': File exists"
                        );
                        failed = true;
                        continue;
                    }
                    if let Err(error) = crate::winuxcmd_fifo::create_winuxcmd_fifo(&path, readonly)
                    {
                        let _ = writeln!(
                            stderr,
                            "mkfifo: cannot create fifo '{expanded}': {}",
                            crate::posix_errors::message(&error)
                        );
                        failed = true;
                    }
                }
            }
            self.write_buffered_builtin_output(cmd, &[], &stderr)?;
            self.exit_code = if failed { 1 } else { 0 };
            Ok(true)
        }
    }
}
