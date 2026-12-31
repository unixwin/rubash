use super::super::*;

impl Executor {
    /// True when cat's stdin source is a CLOSED fd 0 (rubash#1102): the
    /// command's own `<&-`/`0<&-`, or an `exec <&-` earlier in the stage
    /// left a closed entry in the fd table. Heredocs/here-strings are
    /// bodies, not descriptors, and never count as closed.
    pub(super) fn cat_stdin_closed(&self, cmd: &CommandNode) -> bool {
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
    pub(super) fn cat_stdin_write_only_dup_source(&self, cmd: &CommandNode) -> Option<u32> {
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
    pub(super) fn report_cat_write_only_dup_stdin(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<(), ExecuteError> {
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
    pub(super) fn report_cat_closed_stdin(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<(), ExecuteError> {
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
    pub(super) fn cat_stdin_operand_bytes(&mut self, cmd: &CommandNode) -> Vec<u8> {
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
            self.fd_table.read_error = Some(fd_table::FdReadError::BadDescriptor);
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
    pub(super) fn cat_stdin_is_real_process_stdin(&self, cmd: &CommandNode) -> bool {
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
        if self.shell_state.env_vars.contains_key(FUNCTION_STDIN) {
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
    pub(super) fn stream_cat_stdin_operand(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<(), ExecuteError> {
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
                Some(file) => crate::fd::write_redirect_for_fd(1, file, &buffer[..count])?,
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
    pub(super) fn stream_cat_file_operand(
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
                Some(sink_file) => crate::fd::write_redirect_for_fd(1, sink_file, &chunk)?,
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
                    Some(file) => crate::fd::write_redirect_for_fd(1, file, &chunk)?,
                    None => self.write_cat_output(cmd, &chunk)?,
                }
            }
            if verdict {
                break;
            }
        }
        Ok(())
    }

    pub(super) fn stream_inherited_cat(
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
                Some(file) => crate::fd::write_redirect_for_fd(1, file, &buffer[..count])?,
                None => self.write_cat_output(cmd, &buffer[..count])?,
            }
        }
        if !wrote_any && sink.is_none() {
            self.write_cat_output(cmd, &[])?;
        }
        self.exit_code = 0;
        Ok(true)
    }

    pub(in super::super) fn external_sed(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<bool, ExecuteError> {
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

    pub(in super::super) fn external_mkfifo(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<bool, ExecuteError> {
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
