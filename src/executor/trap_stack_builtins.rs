use super::*;

/// Decode U+E000 raw-byte marker pairs in builtin output back to real
/// bytes (substitution_metadata.rs owner contract: this is an exact-once
/// consumer boundary). Slices that are not valid UTF-8 (already raw bytes)
/// or that contain no marker sentinel pass through unchanged, so the helper
/// is safe for every builtin caller.
pub(in crate::executor) fn decode_raw_byte_marker_bytes(
    bytes: &[u8],
) -> std::borrow::Cow<'_, [u8]> {
    // 0xEE leads the sentinel's UTF-8 form (0xEE 0x80 0x80); a slice without
    // it holds no marker and skips the UTF-8 scan and the allocation.
    if !bytes.contains(&0xee) {
        return std::borrow::Cow::Borrowed(bytes);
    }
    let Ok(text) = std::str::from_utf8(bytes) else {
        return std::borrow::Cow::Borrowed(bytes);
    };
    if !text
        .chars()
        .any(|ch| ch as u32 == crate::executor::substitution_metadata::RAW_BYTE_MARKER_ESCAPE)
    {
        return std::borrow::Cow::Borrowed(bytes);
    }
    std::borrow::Cow::Owned(crate::executor::substitution_metadata::shell_text_to_raw_bytes(text))
}

pub(in crate::executor) enum BufferedStdoutFastPath {
    DevNull,
    DupFile(std::rc::Rc<crate::executor::fd_table::FileFd>),
}

/// Ordered per-operand output log (rubash#2699): a builtin that emits
/// both stdout lines and stderr diagnostics must interleave them per
/// operand in a merged stream (GNU type.def describe loop writes
/// through the descriptors as it goes; builtin_error is unbuffered).
/// The shared buffered-output path collected the two streams into
/// separate Vec buffers and emitted all of stdout before any of
/// stderr, so the diagnostic for operand N landed after the output
/// for operand N+1. Each writer appends one chunk per `write` call,
/// so the log preserves the production order across both fds.
pub(in crate::executor) struct OrderedOutputLog {
    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    chunks: std::rc::Rc<std::cell::RefCell<Vec<(u8, Vec<u8>)>>>,
    // rubash#3921 (D1): printf's fd-1 chunks are FINAL bytes — its Text
    // segments already passed through `escape::raw_bytes`
    // (shell_text_to_raw_bytes) inside the builtin — so the direct flush
    // must NOT run the marker decode over them again (a literal U+E000
    // + payload pair would fold to a NUL byte on the second decode).
    // Every other log writer stores transport text and leaves this
    // false, so their chunks still decode exactly once. Stderr chunks
    // are transport text even for printf (diagnostics are written
    // verbatim) and always decode.
    stdout_final_bytes: bool,
}

impl OrderedOutputLog {
    pub(in crate::executor) fn new() -> Self {
        OrderedOutputLog {
            chunks: std::rc::Rc::new(std::cell::RefCell::new(Vec::new())),
            stdout_final_bytes: false,
        }
    }

    /// Mark this log's fd-1 chunks as final bytes (printf only).
    pub(in crate::executor) fn mark_stdout_final_bytes(&mut self) {
        self.stdout_final_bytes = true;
    }

    pub(in crate::executor) fn stdout_is_final_bytes(&self) -> bool {
        self.stdout_final_bytes
    }

    pub(in crate::executor) fn stdout_writer(&self) -> OrderedChunkWriter {
        OrderedChunkWriter {
            fd: 1,
            log: self.chunks.clone(),
        }
    }

    pub(in crate::executor) fn stderr_writer(&self) -> OrderedChunkWriter {
        OrderedChunkWriter {
            fd: 2,
            log: self.chunks.clone(),
        }
    }

    /// rubash#3453: a write on this channel appends a pass-boundary
    /// marker chunk (fd u8::MAX). GNU printf.def:819 checks
    /// `ferror (stdout)` at pass boundaries only, so the chunk route
    /// must know where one rendering pass ends to fold the abort into
    /// the buffered stream — same-pass diagnostics still print,
    /// later passes' renderings die.
    pub(in crate::executor) fn pass_boundary_writer(&self) -> OrderedChunkWriter {
        OrderedChunkWriter {
            fd: u8::MAX,
            log: self.chunks.clone(),
        }
    }

    pub(in crate::executor) fn is_empty(&self) -> bool {
        self.chunks.borrow().is_empty()
    }

    /// rubash#4445: cut the fd-1 channel at `keep` bytes total — the
    /// reader-less pipe capacity the dead-pipe verdict admits — and
    /// append `diagnostic` as the trailing fd-2 chunk (GNU sh_chkwrite
    /// prints once, after the last successful output). Pass-boundary
    /// markers survive; fd-1 chunks emptied by the cut are dropped.
    pub(in crate::executor) fn truncate_stdout_channel(&mut self, keep: usize, diagnostic: &[u8]) {
        let mut chunks = self.chunks.borrow_mut();
        let mut remaining = keep;
        let mut overflowed = false;
        for (fd, bytes) in chunks.iter_mut() {
            if *fd != 1 {
                continue;
            }
            if overflowed {
                bytes.clear();
                continue;
            }
            if bytes.len() > remaining {
                bytes.truncate(remaining);
                overflowed = true;
            } else {
                remaining -= bytes.len();
            }
        }
        chunks.retain(|(fd, bytes)| *fd == u8::MAX || !bytes.is_empty());
        if !diagnostic.is_empty() {
            chunks.push((2, diagnostic.to_vec()));
        }
    }

    pub(in crate::executor) fn chunks(&self) -> std::cell::Ref<'_, Vec<(u8, Vec<u8>)>> {
        self.chunks.borrow()
    }
}

pub(in crate::executor) struct OrderedChunkWriter {
    fd: u8,
    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    log: std::rc::Rc<std::cell::RefCell<Vec<(u8, Vec<u8>)>>>,
}

impl std::io::Write for OrderedChunkWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if !buf.is_empty() {
            self.log.borrow_mut().push((self.fd, buf.to_vec()));
        }
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Executor {
    /// Classify whether a buffered builtin's stdout can take a zero-HashMap
    /// fast path (`>/dev/null` discard or `>&N` direct write to an open
    /// non-socket `FileFd`). Returns `None` for any multi-redirect, input/err
    /// redirect, restricted shell (`set -r`), dynamic fd var, injected group
    /// redirect, or non-`FileFd` target so the full ordered router handles it.
    pub(in crate::executor) fn classify_buffered_stdout_fast_path(
        &self,
        cmd: &CommandNode,
    ) -> Option<BufferedStdoutFastPath> {
        use crate::executor::fd_table::FdWriteEndpoint;
        use crate::parser::RedirectKind;

        if self.shell_state.env_vars.shell_option_enabled("restricted")
            || cmd.redirect_in.is_some()
            || cmd.heredoc.is_some()
            || cmd.heredoc_body.is_some()
            || cmd.here_string.is_some()
            || cmd.here_string_carrier.is_some()
            || !cmd.heredoc_redirects.is_empty()
        {
            return None;
        }
        if cmd.redirects.is_empty() {
            if cmd.redirect_err.is_some() || cmd.redirect_err_append.is_some() {
                return None;
            }
            let is_plain_devnull = |r: &crate::parser::Redirect| {
                r.fd_var.is_none()
                    && !crate::executor::support_names::is_injected_group_redirect(r)
                    && (r.fd.is_none() || r.fd == Some(1))
                    && r.target == "/dev/null"
                    && r.target_metadata.raw == "/dev/null"
            };
            if (cmd.redirect_out.as_deref().is_some_and(is_plain_devnull) && cmd.append.is_none())
                || (cmd.append.as_deref().is_some_and(is_plain_devnull)
                    && cmd.redirect_out.is_none())
            {
                return Some(BufferedStdoutFastPath::DevNull);
            }
            return None;
        }
        if cmd.redirects.len() != 1 {
            return None;
        }
        let redirect = &cmd.redirects[0];
        if redirect.fd_var.is_some()
            || crate::executor::support_names::is_injected_group_redirect(redirect)
            || (redirect.fd.is_some() && redirect.fd != Some(1))
            || cmd
                .redirect_out
                .as_deref()
                .is_some_and(|r| r.target != redirect.target)
            || cmd
                .append
                .as_deref()
                .is_some_and(|r| r.target != redirect.target)
        {
            return None;
        }
        match redirect.kind {
            RedirectKind::Output | RedirectKind::Append | RedirectKind::ClobberOutput
                if cmd.redirect_err.is_none()
                    && cmd.redirect_err_append.is_none()
                    && redirect.target == "/dev/null"
                    && redirect.target_metadata.raw == "/dev/null" =>
            {
                Some(BufferedStdoutFastPath::DevNull)
            }
            RedirectKind::CombinedOutput | RedirectKind::CombinedAppend
                if redirect.target == "/dev/null"
                    && redirect.target_metadata.raw == "/dev/null"
                    && cmd
                        .redirect_err
                        .as_deref()
                        .is_none_or(|r| r.target == redirect.target)
                    && cmd
                        .redirect_err_append
                        .as_deref()
                        .is_none_or(|r| r.target == redirect.target) =>
            {
                Some(BufferedStdoutFastPath::DevNull)
            }
            RedirectKind::DuplicateOutput
                if cmd.redirect_err.is_none() && cmd.redirect_err_append.is_none() =>
            {
                // The fast path retries errors through the full router. A
                // one-shot write fault must reach that router exactly once.
                #[cfg(any(test, debug_assertions))]
                if crate::fault_injection::write_fault_armed() {
                    return None;
                }
                let fd_digits = redirect.target.strip_prefix('&')?;
                if fd_digits.is_empty()
                    || !fd_digits.bytes().all(|b| b.is_ascii_digit())
                    || (redirect.target_metadata.raw != redirect.target
                        && redirect.target_metadata.raw != fd_digits)
                {
                    return None;
                }
                let target_fd = fd_digits.parse::<u32>().ok()?;
                if target_fd < 3 {
                    return None;
                }
                let entry = self.fd_table.entries.get(&target_fd)?;
                if entry.closed {
                    return None;
                }
                let Some(FdWriteEndpoint::File(file_fd)) = &entry.write else {
                    return None;
                };
                if file_fd.closed.get() || file_fd.is_socket {
                    return None;
                }
                Some(BufferedStdoutFastPath::DupFile(std::rc::Rc::clone(file_fd)))
            }
            _ => None,
        }
    }

    pub(in crate::executor) fn write_buffered_builtin_output(
        &mut self,
        cmd: &CommandNode,
        stdout: &[u8],
        stderr: &[u8],
    ) -> Result<(), ExecuteError> {
        // rubash#3324: the old printf-only stderr-first variant is
        // gone — GNU line-buffers stdout (shell.c:1921-1922), so a
        // builtin's diagnostics interleave with its output in
        // production order, and printf routes its ordered log
        // (write_buffered_builtin_output_chunks) instead. The pair
        // route below keeps its plain stdout-then-stderr fallback
        // for builtins whose two buffers have no cross-stream order
        // to preserve.
        // Silent-builtin short-circuit (perf): `shift` and friends succeed
        // with empty stdout/stderr buffers on the hot path. GNU runs such a
        // builtin's writes through its redirected descriptors, but a zero-
        // byte write is a no-op on every sink (capture buffers, pipes,
        // files, closed fds — the fd-closed diagnostic in
        // route_builtin_buffered_output only fires on non-empty output).
        // With no per-command redirects there is no open/truncate side
        // effect to preserve either (GNU do_redirections opens before the
        // builtin runs; here there is nothing to open), so skip the full
        // pipeline (marker decode alloc + fd-table Hash seeding + ordered
        // redirect walk + 0-byte writes) outright. Any redirect present,
        // or any non-empty buffer, takes the slow path. Anything
        // semantically doubtful likewise stays on the slow path by
        // construction (this gate only fires on the provably empty case).
        if stdout.is_empty()
            && stderr.is_empty()
            && cmd.redirects.is_empty()
            && cmd.redirect_in.is_none()
            && cmd.redirect_out.is_none()
            && cmd.append.is_none()
            && cmd.redirect_err.is_none()
            && cmd.redirect_err_append.is_none()
            && cmd.heredoc.is_none()
            && cmd.heredoc_body.is_none()
            && cmd.here_string.is_none()
            && cmd.here_string_carrier.is_none()
            && cmd.heredoc_redirects.is_empty()
        {
            self.last_builtin_write_failed.set(false);
            return Ok(());
        }
        // Fast paths for single-redirect stdout discard (`>/dev/null`) and
        // direct fd dup (`>&N` to an open non-socket FileFd) when stderr is
        // empty and no other redirect or restricted-shell guard applies.
        if stderr.is_empty() {
            match self.classify_buffered_stdout_fast_path(cmd) {
                Some(BufferedStdoutFastPath::DevNull) => {
                    self.last_builtin_write_failed.set(false);
                    return Ok(());
                }
                Some(BufferedStdoutFastPath::DupFile(file_fd)) => {
                    let decoded = decode_raw_byte_marker_bytes(stdout);
                    if decoded.is_empty() || crate::fd::write_all(file_fd.handle, &decoded).is_ok()
                    {
                        self.last_builtin_write_failed.set(false);
                        return Ok(());
                    }
                    // Write failed: fall through to slow path so sh_chkwrite
                    // diagnostics and error status stay identical.
                }
                None => {}
            }
        }
        // rubash#1968: GNU runs do_redirections BEFORE the builtin
        // body (execute_cmd.c:5606 execute_builtin_or_function), so a
        // failed input open suppresses the builtin entirely — no
        // output, status 1, the redirection_error diagnostic. This
        // buffered route is where echo/printf-class builtins flush,
        // and it never validated input redirects: the ordered walk
        // below only routes fds 1/2, so `echo hi < /dev/fd/63` and
        // `echo hi <> /dev/fd/63` printed with status 0. The plain
        // filesystem face is already settled before execution (the
        // reject gate's Input probe and the setup walk), so this
        // pass owns exactly the registry classes those passes skip:
        // net targets (probed through the classified ladder — the
        // probe's netopen is the command's one open when no bind ran;
        // when the funnel's bind already connected the entry,
        // buffered_builtin_input_redirect_error skips it, rubash#3798),
        // fd aliases
        // (judged against the fd table, no drain), and synthetic
        // /proc targets (served by their ladder). A failure routes
        // its diagnostic through the command's fd-2 binding, drops
        // both buffers, and folds status 1 into the builtin's return
        // through the write-failure flag.
        if let Some(error) = self.buffered_builtin_input_redirect_error(cmd) {
            let mut line = Vec::new();
            let _ = writeln!(
                &mut line,
                "{}{}",
                self.error_prefix(),
                crate::posix_errors::message(&error)
            );
            let _ = self.write_redirect_diagnostic_routed(cmd, &line);
            self.exit_code = 1;
            self.last_builtin_write_failed.set(true);
            return Ok(());
        }
        // Exact-once consumer boundary for U+E000 raw-byte markers carried
        // in word data (ANSI-C \xHH / octal bytes >= 0x80, raw-byte
        // substitution payloads). Builtins write to the real byte sinks
        // here, so the markers must decode to their original bytes now;
        // marker-free and non-UTF-8 slices pass through untouched.
        let stdout = decode_raw_byte_marker_bytes(stdout);
        let stderr = decode_raw_byte_marker_bytes(stderr);
        if self.route_builtin_buffered_output_ordered(cmd, &stdout, &stderr, false)? {
            return Ok(());
        }
        self.write_buffered_stdout_block(cmd, &stdout)?;
        self.write_buffered_stderr_block(cmd, &stderr)
    }

    /// Chunk-ordered flush for the `OrderedOutputLog` (rubash#2699):
    /// the preamble is item-for-item the pair path's — the same
    /// empty-log short-circuit, the same input-redirect-error
    /// branch, the same per-chunk marker decode — then the chunks
    /// route in log order; a route that declines (apply walk
    /// refused and no closed-fd/coproc arm matched) falls back to
    /// the pair block write, stdout block then stderr block.
    pub(in crate::executor) fn write_buffered_builtin_output_chunks(
        &mut self,
        cmd: &CommandNode,
        log: &OrderedOutputLog,
    ) -> Result<(), ExecuteError> {
        if log.is_empty()
            && cmd.redirects.is_empty()
            && cmd.redirect_in.is_none()
            && cmd.redirect_out.is_none()
            && cmd.append.is_none()
            && cmd.redirect_err.is_none()
            && cmd.redirect_err_append.is_none()
            && cmd.heredoc.is_none()
            && cmd.heredoc_body.is_none()
            && cmd.here_string.is_none()
            && cmd.here_string_carrier.is_none()
            && cmd.heredoc_redirects.is_empty()
        {
            self.last_builtin_write_failed.set(false);
            return Ok(());
        }
        let has_stderr = log
            .chunks()
            .iter()
            .any(|(fd, bytes)| *fd != 1 && *fd != u8::MAX && !bytes.is_empty());
        if !has_stderr {
            match self.classify_buffered_stdout_fast_path(cmd) {
                Some(BufferedStdoutFastPath::DevNull) => {
                    self.last_builtin_write_failed.set(false);
                    return Ok(());
                }
                Some(BufferedStdoutFastPath::DupFile(file_fd)) => {
                    let chunks = log.chunks();
                    let mut single_stdout: Option<&[u8]> = None;
                    let mut multiple_stdout = false;
                    for (fd, bytes) in chunks.iter() {
                        if *fd == 1 && !bytes.is_empty() {
                            if single_stdout.is_some() {
                                multiple_stdout = true;
                                break;
                            }
                            single_stdout = Some(bytes.as_slice());
                        }
                    }
                    if !multiple_stdout {
                        let ok = match single_stdout {
                            None => true,
                            Some(bytes) => {
                                let payload = if log.stdout_is_final_bytes() {
                                    std::borrow::Cow::Borrowed(bytes)
                                } else {
                                    decode_raw_byte_marker_bytes(bytes)
                                };
                                crate::fd::write_all(file_fd.handle, &payload).is_ok()
                            }
                        };
                        if ok {
                            self.last_builtin_write_failed.set(false);
                            return Ok(());
                        }
                    }
                }
                None => {}
            }
        }
        if let Some(error) = self.buffered_builtin_input_redirect_error(cmd) {
            let mut line = Vec::new();
            let _ = writeln!(
                &mut line,
                "{}{}",
                self.error_prefix(),
                crate::posix_errors::message(&error)
            );
            let _ = self.write_redirect_diagnostic_routed(cmd, &line);
            self.exit_code = 1;
            self.last_builtin_write_failed.set(true);
            return Ok(());
        }
        let decoded: Vec<(u8, Vec<u8>)> = log
            .chunks()
            .iter()
            .map(|(fd, bytes)| {
                // rubash#3921 (D1): a log whose fd-1 chunks are already
                // final bytes (printf's Text segments) skips the decode
                // on fd 1 only — stderr chunks are transport text and
                // still decode exactly once.
                if *fd == 1 && log.stdout_is_final_bytes() {
                    (*fd, bytes.clone())
                } else {
                    (*fd, decode_raw_byte_marker_bytes(bytes).into_owned())
                }
            })
            .collect();
        if self.route_builtin_buffered_output_chunks(cmd, &decoded, false)? {
            return Ok(());
        }
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        for (fd, bytes) in &decoded {
            match *fd {
                1 => stdout.extend_from_slice(bytes),
                u8::MAX => {}
                _ => stderr.extend_from_slice(bytes),
            }
        }
        self.write_buffered_stdout_block(cmd, &stdout)?;
        self.write_buffered_stderr_block(cmd, &stderr)
    }

    /// The first failing input-side redirect of a buffered builtin,
    /// restricted to the special-path registry classes the earlier
    /// passes skip (rubash#1968; see the call site). The returned
    /// error already carries the `<target>: <strerror>` path_error
    /// shape. Plain filesystem, null-device and fd-alias targets
    /// return None — the reject gate and the setup walk settled
    /// those before the builtin ran (the gate settles dangling
    /// aliases since the #1963 gate fix), and re-probing them here
    /// could only repeat their verdict. Net and synthetic targets
    /// are the residue: the gate's Input/ReadWrite probes exempt
    /// every registry class, and nothing else on the buffered route
    /// ever attempts them — a refused /dev/tcp connect or an
    /// unservable synthetic name would otherwise let the builtin
    /// execute silently, where GNU suppresses it with status 1.
    fn buffered_builtin_input_redirect_error(
        &mut self,
        cmd: &CommandNode,
    ) -> Option<std::io::Error> {
        use crate::parser::RedirectKind;
        for redirect in &cmd.redirects {
            if redirect.fd_var.is_some()
                || crate::executor::support_names::is_injected_group_redirect(redirect)
            {
                continue;
            }
            if !matches!(redirect.kind, RedirectKind::Input | RedirectKind::ReadWrite) {
                continue;
            }
            let target = self.expand_redirect_target(redirect);
            if is_closed_redirect_target(&target) || target.starts_with("<(") {
                continue;
            }
            let write = redirect.kind == RedirectKind::ReadWrite;
            // rubash#3798: a net `<>` entry the funnel's bind already
            // connected (its fd is in dispatch_net_bound_fds) must not
            // be re-probed here — the bind performed this entry's one
            // open (GNU redir.c do_redirections opens each entry
            // once, r_input_output included), and the probe's
            // classified open would connect a SECOND socket and drop
            // it (the #1950 hazard the input probe already avoids).
            // A refused connect was already adjudicated by the bind,
            // so skipping loses no failure verdict. The skip is
            // net-only: synthetic /proc and link entries have no
            // bind, so their probe still runs.
            if write
                && matches!(
                    crate::special_paths::classify_special_path(&target),
                    crate::special_paths::SpecialPathClass::NetRedirect
                )
                && self
                    .dispatch_net_bound_fds
                    .contains(&redirect.fd.unwrap_or(0))
            {
                continue;
            }
            let result = match crate::special_paths::classify_special_path(&target) {
                crate::special_paths::SpecialPathClass::NetRedirect
                | crate::special_paths::SpecialPathClass::SyntheticProc
                | crate::special_paths::SpecialPathClass::SyntheticLink => {
                    if write {
                        self.probe_input_redirect_readwrite(&target)
                            .map(|_| ())
                            .map_err(|e| crate::posix_errors::path_error(&target, e))
                    } else {
                        self.probe_input_redirect(&target).map(|_| ())
                    }
                }
                _ => continue,
            };
            if let Err(error) = result {
                return Some(error);
            }
        }
        None
    }

    // clippy::if_same_then_else: the buffered-write dispatch chain uses
    // deliberately empty no-op arms (a closed target or an fd-redirect
    // arm that already wrote simply consume the stage).
    #[allow(clippy::if_same_then_else)]
    fn write_buffered_stdout_block(
        &mut self,
        cmd: &CommandNode,
        stdout: &[u8],
    ) -> Result<(), ExecuteError> {
        if let Some(redirect) = &cmd.redirect_out {
            let target = self.expand_redirect_target(redirect);
            if is_closed_redirect_target(&target) {
            } else if self.write_output_fd_redirect(&target, stdout)? {
            } else if redirect_target_fd(&target) == Some(2) {
                super::write_stderr_bytes(stdout)?;
            } else if redirect_target_fd(&target) == Some(1) {
                super::write_stdout_bytes(stdout)?;
            } else {
                let file =
                    self.create_redirect_output_for(Some(redirect), &target, redirect.clobber)?;
                file.write_all(stdout)?;
            }
        } else if let Some(redirect) = &cmd.append {
            // Injected group redirect already bound on fd 1: write through
            // the shared open file description (see
            // injected_redirect_fd_is_bound).
            if self.injected_redirect_fd_is_bound(redirect, 1) {
                self.write_builtin_default_stdout(cmd, stdout)?;
            } else {
                let target = self.expand_redirect_target(redirect);
                if is_closed_redirect_target(&target) {
                } else if self.write_output_fd_redirect(&target, stdout)? {
                } else if redirect_target_fd(&target) == Some(2) {
                    super::write_stderr_bytes(stdout)?;
                } else if redirect_target_fd(&target) == Some(1) {
                    super::write_stdout_bytes(stdout)?;
                } else {
                    let mut file =
                        open_redirect_append(&self.session_path(shell_path_to_windows(
                            &target,
                            &self.shell_state.env_vars,
                        )))?;
                    file.write_all(stdout)?;
                }
            }
        } else {
            self.write_builtin_default_stdout(cmd, stdout)?;
        }

        Ok(())
    }

    // clippy::if_same_then_else: see write_buffered_stdout_block — the
    // buffered-write dispatch chain uses deliberately empty no-op arms.
    #[allow(clippy::if_same_then_else)]
    fn write_buffered_stderr_block(
        &mut self,
        cmd: &CommandNode,
        stderr: &[u8],
    ) -> Result<(), ExecuteError> {
        if let Some(redirect) = &cmd.redirect_err {
            let target = self.expand_redirect_target(redirect);
            if is_closed_redirect_target(&target) {
            } else if self.write_output_fd_redirect(&target, stderr)? {
            } else if redirect_target_fd(&target) == Some(1) {
                if let Some(capture) = &mut self.stdout_capture {
                    capture.write_all(stderr)?;
                } else {
                    super::write_stdout_bytes(stderr)?;
                }
            } else if !is_null_device(&target) {
                let file =
                    self.create_redirect_output_for(Some(redirect), &target, redirect.clobber)?;
                file.write_all(stderr)?;
            }
        } else if let Some(redirect) = &cmd.redirect_err_append {
            // Injected group redirect already bound on fd 2: write through
            // the shared open file description.
            if self.injected_redirect_fd_is_bound(redirect, 2) {
                self.write_default_stderr(stderr)?;
            } else {
                let target = self.expand_redirect_target(redirect);
                if is_closed_redirect_target(&target) {
                } else if self.write_output_fd_redirect(&target, stderr)? {
                } else if redirect_target_fd(&target) == Some(1) {
                    if let Some(capture) = &mut self.stdout_capture {
                        capture.write_all(stderr)?;
                    } else {
                        super::write_stdout_bytes(stderr)?;
                    }
                } else {
                    let mut file =
                        open_redirect_append(&self.session_path(shell_path_to_windows(
                            &target,
                            &self.shell_state.env_vars,
                        )))?;
                    file.write_all(stderr)?;
                }
            }
        } else {
            self.write_default_stderr(stderr)?;
        }

        Ok(())
    }

    pub(in crate::executor) fn execute_trap(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<i32, ExecuteError> {
        // rubash#2638: GNU display_traps (builtins/trap.def:333) emits
        // each operand's listing or invalid-spec diagnostic in operand
        // order through the command's descriptors; the separate-Vec
        // flush emitted every listing before any diagnostic, so a
        // merged stream (2>&1) reordered them. The OrderedOutputLog
        // (rubash#2699) preserves the production order across both fds.
        let log = OrderedOutputLog::new();
        let status = crate::builtins::trap::execute_with_io_for_platform(
            &cmd.words[1..],
            &mut self.shell_state.env_vars,
            &mut log.stdout_writer(),
            &mut log.stderr_writer(),
            self.shell_state.platform,
        )?;
        self.write_buffered_builtin_output_chunks(cmd, &log)?;
        // GNU execute_cmd.c:4886-4888: a special builtin whose status
        // exceeds EX_SHERRBASE has it converted (EX_USAGE 258 ->
        // EX_BADUSAGE 2, EX_UTILERROR 263 -> EXECUTION_FAILURE 1) and
        // marks special_builtin_failed; the :1004-1017 check then exits
        // a non-interactive POSIX shell in an untested context. trap's
        // layer returns the RAW code only from the POSIX reset-by-name
        // face (builtins/trap.rs EX_USAGE_INTERNAL, `trap USR1`); its
        // other usage faces (invalid option, -p with -P, -P without a
        // signal, a single non-signal argument) return the converted
        // EX_USAGE (2) — and within trap's status vocabulary 2 is only
        // ever a usage face (bad signal specs are EXECUTION_FAILURE),
        // so both conventions mark the failure here.
        //
        // rubash#2117: the exit itself is adjudicated by the ONE gate
        // in execute_materialized_command. This wrapper previously
        // converted inline (an immediate ExitCode when posix +
        // non-interactive), which pre-empted the gate's tested-context
        // (execute_cmd.c:1004's ignore_return/invert), `command'-builtin
        // suppression (execute_cmd.c:4657-4666) and ERR-trap
        // adjudication: `trap USR1 || x`, `command trap USR1` and a
        // benign ERR trap all exited where GNU continues. Every
        // dispatch arm for `trap` (late slot, direct `builtin' route,
        // `command' re-dispatch) completes inside an enclosing simple
        // command whose gate — or, for `command', the re-dispatch's
        // flag clear — owns the verdict, so marking is sufficient.
        if status > 256 {
            self.special_builtin_failed.set(true);
            let converted = match status {
                258..=259 => 2, // EX_USAGE, EX_BADSYNTAX -> EX_BADUSAGE
                _ => 1,         // EX_UTILERROR etc. -> EXECUTION_FAILURE
            };
            return Ok(converted);
        }
        if status == crate::builtins::trap::EX_USAGE {
            self.special_builtin_failed.set(true);
        }
        Ok(status)
    }

    pub(in crate::executor) fn execute_help(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<i32, ExecuteError> {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        // help.def's listing reads COLUMNS through get_string_value
        // (general.c default_columns) and picks its column renderer by
        // the active locale's MB_CUR_MAX — both are session state, so
        // they travel from this variable table, not the process env.
        // Only the bare listing reads them, and it needs every argument
        // to be an option word; a topic operand never does.
        let listing_possible = cmd.words[1..]
            .iter()
            .all(|word| word.starts_with('-') && word != "-");
        let layout = if listing_possible {
            crate::builtins::help::HelpListingLayout {
                columns_var: self.shell_state.env_vars.get("COLUMNS").cloned(),
                multibyte: crate::locale::locale_name_selects_utf8(
                    &crate::locale::locale_name_from_vars(&self.shell_state.env_vars),
                ),
            }
        } else {
            crate::builtins::help::HelpListingLayout {
                columns_var: None,
                multibyte: false,
            }
        };
        let status = crate::builtins::help::execute_with_io_and_layout(
            &cmd.words[1..],
            &mut stdout,
            &mut stderr,
            &layout,
        )?;
        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
        Ok(status)
    }

    pub(in crate::executor) fn execute_stack_builtin(
        &mut self,
        cmd: &CommandNode,
        builtin: crate::builtins::pushd::StackBuiltin,
    ) -> Result<i32, ExecuteError> {
        let name = match builtin {
            crate::builtins::pushd::StackBuiltin::Pushd => "pushd",
            crate::builtins::pushd::StackBuiltin::Popd => "popd",
            crate::builtins::pushd::StackBuiltin::Dirs => "dirs",
        };
        let row = super::builtin_table::builtin_table_row(name)
            .unwrap_or_else(|| panic!("{name} row in BUILTIN_TABLE"));
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        // rubash#3336: pushd/popd move the session cwd exactly the way
        // cd does — every GNU route goes through cd_builtin
        // (builtins/pushd.def:298 the Dir operand, :265/:284 the
        // rotations via change_to_temp -> cd_to_string, :400 popd's
        // top via cd_to_string), and cd_builtin moves the PROCESS cwd
        // with chdir (builtins/cd.def:600 change_to_directory), so a
        // GNU child simply inherits it (execute_cmd.c:5771
        // execute_disk_command forks via make_child, no chdir). Under
        // G-02 the process never chdirs, so the spawn stamp can only
        // place a child in a deleted directory through the cwd-anchor
        // fd — and the anchor is warmed by the cd funnels only. A
        // pushd-entered directory therefore left the anchor naming the
        // pre-pushd directory; once the entered directory was deleted,
        // the stamp found no anchor for the session cwd and fell
        // through unstamped, running children in the process (startup)
        // cwd. Warm the anchor whenever the builtin moved the session
        // cwd, mirroring execute_cd — gated on the move, not the
        // status, because a readonly-bind failure still leaves the
        // chdir standing (pushd.rs G-02), and a no-move success
        // (pushd -n, dirs) needs no refresh.
        let cwd_before = self.shell_state.cwd.clone();
        let stack_top_before =
            crate::builtins::pushd::load_stack_carrier(&self.shell_state.env_vars)
                .into_iter()
                .next();
        let status = {
            let mut diag = super::builtin_diag::Diag::new(row, &mut stderr);
            let status = crate::builtins::pushd::execute_with_io(
                row,
                builtin,
                cmd.words[1..].iter().map(String::as_str),
                &mut self.shell_state.env_vars,
                &mut self.shell_state.cwd,
                &mut diag,
                &mut stdout,
            );
            diag.flush_with(|| self.diagnostic_prolog());
            status?
        };
        // GNU pushd.def:296-302 delegates the Dir operand to
        // cd_builtin, so pushd/popd are cd-family movers: a move must
        // maintain the same session cwd state cd maintains
        // (rubash#3335) — the stored logical cwd
        // (the_current_working_directory, builtins/common.c:589) and
        // the cwd inode anchor (rubash#3198). Without the anchor, a
        // later cd from a deleted cwd strands on the dead spelling
        // (`cd ..` rc 1 after a pushd entry); without the logical
        // value, the make_absolute base falls back to the physical
        // spelling (a symlinked pushd entry binds "$R/a/real/."
        // instead of "$R/link/."). -n moves nothing and dirs never
        // moves, so the update is gated on an actual move.
        //
        // rubash#3421: the gate is the MOVE, not the status, and the
        // value is the move's logical spelling, not the env PWD.
        // GNU updates tcwd in change_to_directory (builtins/cd.def
        // :600-619) before bindpwd runs, so a readonly-bind failure
        // (status 1, chdir standing) still leaves tcwd at the new
        // directory — and bindpwd reads that value, it does not
        // rewrite it. The env PWD is stale exactly then (the bind
        // never landed), so reading it would keep the stale value;
        // the stack carrier's element 0 is the move's logical
        // spelling on every move path (Dir/rotation/swap/popd-top:
        // pushd.rs saves it even on its bind-failure early
        // returns), so it is the value tcwd must follow. With the
        // stale value, a later `cd .` probed "$D/." (which
        // canonicalizes) instead of "$D/a/." (which does not), so the
        // deleted-dot arm never fired and the getcwd diagnostic was
        // lost; `pwd -L` likewise read the stale spelling.
        let moved = self.shell_state.cwd != cwd_before;
        let stack_top_after =
            crate::builtins::pushd::load_stack_carrier(&self.shell_state.env_vars)
                .into_iter()
                .next();
        let logical_moved = stack_top_after
            .as_ref()
            .is_some_and(|top| Some(top) != stack_top_before.as_ref());
        if moved || logical_moved {
            let logical = stack_top_after.or_else(|| self.shell_state.env_vars.get("PWD").cloned());
            if let Some(logical) = logical {
                self.shell_state.logical_cwd = Some(logical);
            }
        }
        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
        self.sync_cd_variables();
        // rubash#3198: warm the cwd inode anchor at the moment the
        // directory is entered, as execute_cd does, so a later unlink
        // of the directory cannot strand the verbatim fallback. The
        // gate is the move itself (rubash#3336), which subsumes the
        // status-0 case: a readonly-bind failure still leaves the
        // chdir standing.
        if self.shell_state.cwd != cwd_before {
            self.refresh_cwd_anchor();
        }
        Ok(status)
    }
}

#[cfg(test)]
mod redir_fastpath_tests {
    use super::*;
    use crate::lexer::tokenize;
    use crate::parser::{parse, CommandNode};

    /// Legacy pre-fastpath implementation retained for differential testing.
    fn write_buffered_builtin_output_legacy(
        executor: &mut Executor,
        cmd: &CommandNode,
        stdout: &[u8],
        stderr: &[u8],
    ) -> Result<(), ExecuteError> {
        if stdout.is_empty()
            && stderr.is_empty()
            && cmd.redirects.is_empty()
            && cmd.redirect_in.is_none()
            && cmd.redirect_out.is_none()
            && cmd.append.is_none()
            && cmd.redirect_err.is_none()
            && cmd.redirect_err_append.is_none()
            && cmd.heredoc.is_none()
            && cmd.heredoc_body.is_none()
            && cmd.here_string.is_none()
            && cmd.here_string_carrier.is_none()
            && cmd.heredoc_redirects.is_empty()
        {
            executor.last_builtin_write_failed.set(false);
            return Ok(());
        }
        if let Some(error) = executor.buffered_builtin_input_redirect_error(cmd) {
            let mut line = Vec::new();
            let _ = writeln!(
                &mut line,
                "{}{}",
                executor.error_prefix(),
                crate::posix_errors::message(&error)
            );
            let _ = executor.write_redirect_diagnostic_routed(cmd, &line);
            executor.exit_code = 1;
            executor.last_builtin_write_failed.set(true);
            return Ok(());
        }
        let stdout = decode_raw_byte_marker_bytes(stdout);
        let stderr = decode_raw_byte_marker_bytes(stderr);
        if executor.route_builtin_buffered_output_ordered(cmd, &stdout, &stderr, false)? {
            return Ok(());
        }
        executor.write_buffered_stdout_block(cmd, &stdout)?;
        executor.write_buffered_stderr_block(cmd, &stderr)
    }

    fn parse_single_cmd(script: &str) -> CommandNode {
        let tokens = tokenize(script);
        let ast = parse(&tokens);
        ast.commands
            .into_iter()
            .next()
            .expect("expected CommandNode")
    }

    #[test]
    fn fastpath_devnull_matches_legacy() {
        for script in [
            "echo hi >/dev/null",
            "echo hi >>/dev/null",
            "echo hi >|/dev/null",
            "echo hi 1>/dev/null",
            "echo hi &>/dev/null",
            "echo hi &>>/dev/null",
        ] {
            let cmd = parse_single_cmd(script);
            let mut fast = Executor::new();
            let mut legacy = Executor::new();
            assert!(
                matches!(
                    fast.classify_buffered_stdout_fast_path(&cmd),
                    Some(BufferedStdoutFastPath::DevNull)
                ),
                "expected DevNull fast path for `{script}`"
            );
            fast.write_buffered_builtin_output(&cmd, b"hello\n", b"")
                .unwrap();
            write_buffered_builtin_output_legacy(&mut legacy, &cmd, b"hello\n", b"").unwrap();
            assert_eq!(
                fast.last_builtin_write_failed.get(),
                legacy.last_builtin_write_failed.get()
            );
            assert_eq!(fast.exit_code, legacy.exit_code);
        }
    }

    #[test]
    fn fastpath_dup_fd_file_matches_legacy() {
        let dir = std::env::temp_dir();
        let pid = std::process::id();
        let p_fast = dir.join(format!("rubash_fastpath_dup_fast_{pid}.txt"));
        let p_legacy = dir.join(format!("rubash_fastpath_dup_legacy_{pid}.txt"));
        let _ = std::fs::remove_file(&p_fast);
        let _ = std::fs::remove_file(&p_legacy);

        let mut fast = Executor::new();
        let mut legacy = Executor::new();
        let f_fast =
            crate::executor::fd_table::FileFd::open_write(p_fast.clone(), false, false).unwrap();
        let f_legacy =
            crate::executor::fd_table::FileFd::open_write(p_legacy.clone(), false, false).unwrap();
        fast.fd_table.entries.insert(
            3,
            crate::executor::fd_table::FdEntry {
                read: None,
                write: Some(crate::executor::fd_table::FdWriteEndpoint::File(f_fast)),
                closed: false,
                dynamic: false,
            },
        );
        legacy.fd_table.entries.insert(
            3,
            crate::executor::fd_table::FdEntry {
                read: None,
                write: Some(crate::executor::fd_table::FdWriteEndpoint::File(f_legacy)),
                closed: false,
                dynamic: false,
            },
        );

        let cmd = parse_single_cmd("echo hi >&3");
        assert!(matches!(
            fast.classify_buffered_stdout_fast_path(&cmd),
            Some(BufferedStdoutFastPath::DupFile(_))
        ));

        for payload in [&b"alpha\n"[..], &b"beta\n"[..], &b""[..]] {
            fast.write_buffered_builtin_output(&cmd, payload, b"")
                .unwrap();
            write_buffered_builtin_output_legacy(&mut legacy, &cmd, payload, b"").unwrap();
            assert_eq!(
                fast.last_builtin_write_failed.get(),
                legacy.last_builtin_write_failed.get()
            );
        }

        // Also test chunks path (`printf` style).
        let mut log_fast = OrderedOutputLog::new();
        log_fast.mark_stdout_final_bytes();
        std::io::Write::write_all(&mut log_fast.stdout_writer(), b"gamma\n").unwrap();
        fast.write_buffered_builtin_output_chunks(&cmd, &log_fast)
            .unwrap();
        write_buffered_builtin_output_legacy(&mut legacy, &cmd, b"gamma\n", b"").unwrap();

        let fast_bytes = std::fs::read(&p_fast).unwrap();
        let legacy_bytes = std::fs::read(&p_legacy).unwrap();
        assert_eq!(fast_bytes, b"alpha\nbeta\ngamma\n");
        assert_eq!(fast_bytes, legacy_bytes);

        let _ = std::fs::remove_file(&p_fast);
        let _ = std::fs::remove_file(&p_legacy);
    }

    #[test]
    fn fastpath_declines_restricted_closed_and_move_close() {
        let mut restricted = Executor::new();
        restricted
            .shell_state
            .env_vars
            .insert("__RUBASH_SETOPT_restricted".to_string(), "1".to_string());
        let devnull_cmd = parse_single_cmd("echo hi >/dev/null");
        assert!(restricted
            .classify_buffered_stdout_fast_path(&devnull_cmd)
            .is_none());

        let normal = Executor::new();
        for script in [
            "echo hi >&9",
            "echo hi >&3-",
            "echo hi >/dev/null 2>&1",
            "echo hi >/dev/null </dev/null",
        ] {
            let cmd = parse_single_cmd(script);
            assert!(
                normal.classify_buffered_stdout_fast_path(&cmd).is_none(),
                "expected slow path for `{script}`"
            );
        }
    }
}
