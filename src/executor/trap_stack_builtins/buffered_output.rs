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
    pub(super) fn buffered_builtin_input_redirect_error(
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
    pub(super) fn write_buffered_stdout_block(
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
                self.write_default_stdout(stdout)?;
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
            self.write_default_stdout(stdout)?;
        }

        Ok(())
    }

    // clippy::if_same_then_else: see write_buffered_stdout_block — the
    // buffered-write dispatch chain uses deliberately empty no-op arms.
    #[allow(clippy::if_same_then_else)]
    pub(super) fn write_buffered_stderr_block(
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
}
