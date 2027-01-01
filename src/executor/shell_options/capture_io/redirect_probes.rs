use super::*;

/// True when `path` names an existing FIFO. A FIFO open carries
/// rendezvous semantics — a blocking open returns only when the peer
/// side opens — so every throwaway probe/prepare open of a FIFO
/// consumes a pairing the one real open needs (GNU opens a redirect
/// target exactly once: redir.c do_redirection_internal). Windows has
/// no filesystem FIFO node type, but a WinuxCmd FIFO marker file
/// (rubash#1903) carries the same rendezvous contract through its
/// named-pipe bridge, so the marker answers true here and every
/// carve-out keyed on this predicate covers it.
pub(in crate::executor) fn redirect_path_is_fifo(path: &std::path::Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileTypeExt;
        std::fs::metadata(path)
            .map(|meta| meta.file_type().is_fifo())
            .unwrap_or(false)
    }
    #[cfg(windows)]
    {
        crate::winuxcmd_fifo::path_is_winuxcmd_fifo(path)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        false
    }
}

/// The reject gate's `< word` validity probe (rubash#1820): a plain
/// `File::open` is validation-pure for regular files, but on a FIFO the
/// throwaway O_RDONLY open consumes the rendezvous pairing (and blocks
/// until a writer appears), so an existing FIFO validates through
/// access(2) — the same existence/permission verdict, no fd taken.
pub(in crate::executor) fn probe_input_redirect_gate(
    path: &std::path::Path,
) -> std::io::Result<()> {
    #[cfg(unix)]
    if redirect_path_is_fifo(path) {
        if let Some(error) = redirect_fifo_access_error(path, false) {
            return Err(error);
        }
        return Ok(());
    }
    // rubash#3777: the bind ladder opens a directory target with the
    // FILE_FLAG_BACKUP_SEMANTICS retry (open_redirect_input_file) so
    // the read itself can fail with EISDIR (read.def:911); the gate
    // must validate with the same opener, or every directory redirect
    // dies here with EACCES before the builtin ever runs.
    open_redirect_input_file(path).map(|_| ())
}

/// `probe_input_redirect_gate` for a command whose reader adopts the
/// gate's open: a regular file comes back open, so that open is the
/// entry's only one (GNU redir.c:949 do_redirection_internal calls
/// redir_open once). Every other file type keeps the validation-only
/// probe and answers `None`; the reader then performs the open.
pub(in crate::executor) fn open_input_redirect_gate(
    path: &std::path::Path,
) -> std::io::Result<Option<std::fs::File>> {
    if std::fs::metadata(path).is_ok_and(|meta| meta.is_file()) && !redirect_path_is_marker(path) {
        return open_redirect_input_file(path).map(Some);
    }
    probe_input_redirect_gate(path).map(|()| None)
}

/// A WinuxCmd FIFO marker is a regular file that stands for a pipe
/// (rubash#1903), so it must not be opened as a file.
fn redirect_path_is_marker(path: &std::path::Path) -> bool {
    #[cfg(windows)]
    {
        crate::winuxcmd_fifo::path_is_winuxcmd_fifo(path)
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        false
    }
}

/// access(2) validation for a FIFO redirect target whose real open is
/// deferred to the bind phase (rubash#1820): proves existence and the
/// requested access without taking an fd, so no rendezvous pairing is
/// consumed. Returns the io error the corresponding open would have
/// surfaced, or None when access is granted.
#[cfg(unix)]
pub(in crate::executor) fn redirect_fifo_access_error(
    path: &std::path::Path,
    write: bool,
) -> Option<std::io::Error> {
    use std::os::unix::ffi::OsStrExt;
    let c_path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mode = if write { libc::W_OK } else { libc::R_OK };
    if unsafe { libc::access(c_path.as_ptr(), mode) } == 0 {
        None
    } else {
        Some(std::io::Error::last_os_error())
    }
}

/// Windows twin of the access(2) FIFO probe (rubash#1903): a marker
/// file validates by plain file opens, which never touch the named
/// pipe the rendezvous lives in.
#[cfg(windows)]
pub(in crate::executor) fn redirect_fifo_access_error(
    path: &std::path::Path,
    write: bool,
) -> Option<std::io::Error> {
    crate::winuxcmd_fifo::marker_access_error(path, write)
}

/// rubash#3286: anchor-backed FIFO validation for an output
/// redirect target, shared by the probe faces whose joined-path FIFO
/// check misses from a deleted cwd (probe_output_redirect and its
/// append twin, the compound prepared phase, the #1868 validation
/// walk). Some(verdict) only when the anchor applies and the operand
/// is an existing FIFO — the verdict is the anchor faccessat(W_OK),
/// which proves existence and write access without taking an fd, so
/// no rendezvous pairing is consumed (rubash#1820). None otherwise
/// (anchor N/A, missing target, non-FIFO, absolute operand), so the
/// caller falls through to its joined-path / plain-open path. The
/// verdict already carries the `<target>: <strerror>` path_error
/// shape. Available on all platforms; off Unix it is always None.
pub(in crate::executor) fn output_fifo_validation_via_anchor(
    executor: &Executor,
    redirect: Option<&crate::parser::Redirect>,
    target: &str,
) -> Option<std::io::Result<()>> {
    #[cfg(unix)]
    {
        let fs_operand = match redirect {
            Some(redirect) => executor.redirect_target_filesystem_path_for(redirect, target),
            None => executor.redirect_target_filesystem_path_for_write(target),
        };
        if !fs_operand.is_relative() {
            return None;
        }
        executor
            .output_fifo_probe_via_anchor(&fs_operand)
            .map(|verdict| verdict.map_err(|e| crate::posix_errors::path_error(target, e)))
    }
    #[cfg(not(unix))]
    {
        let _ = (executor, redirect, target);
        None
    }
}

/// The setup walk's output probe (create/truncate side effect plus
/// error surfacing) with the rubash#1820 FIFO carve-out: on a FIFO the
/// create is a no-op whose blocking open consumes the bind open's
/// rendezvous pairing, so validate write access only — the bind phase
/// performs the one real open GNU performs.
pub(in crate::executor) fn probe_output_redirect(
    executor: &Executor,
    redirect: Option<&crate::parser::Redirect>,
    target: &str,
    clobber: bool,
) -> std::io::Result<()> {
    probe_output_redirect_file(executor, redirect, target, clobber).map(|_| ())
}

/// rubash#3828: File-returning twin of [`probe_output_redirect`].
/// Returns the probe's open for plain filesystem targets — the caller
/// keeps it as the entry's one open instead of re-opening at bind
/// time (GNU opens each redirect target exactly once per entry,
/// redir.c do_redirection_internal / redir_open; a target created
/// with a mode lacking owner-write — umask masking 0200 — fails a
/// second open with EACCES although the kernel-level single open
/// succeeds). Returns None for the FIFO/net carve-outs and for every
/// other special class (null / zero / full / random / fd-alias /
/// synthetic /proc): those opens are stand-ins or sinks the bind
/// must NOT adopt as the fd — the probe still runs for its error
/// surfacing, and the bind re-opens the class as today.
///
/// `redirect` is the node being probed: with it, the FIFO stat, the
/// anchor validation and the create open resolve the node's own
/// recorded transport spelling instead of the folded-string record
/// (rubash#3372 — the same rule the append twin
/// [`probe_output_redirect_append_file`] already follows).
pub(in crate::executor) fn probe_output_redirect_file(
    executor: &Executor,
    redirect: Option<&crate::parser::Redirect>,
    target: &str,
    clobber: bool,
) -> std::io::Result<Option<crate::fd::RedirectFile>> {
    // rubash#1967: a net target's probe must not connect — the probe
    // connection is dropped unwritten while the bind's own open
    // connects again, so the peer sees two connections where GNU's
    // do_redirections (redir.c do_redirection_internal) opens one.
    // Validate by resolution; the one real open performs the
    // connect and surfaces a refusal with the same diagnostic.
    if crate::special_paths::is_net_redirect_target(target) {
        executor
            .validate_net_redirect_target(target)
            .map_err(|e| crate::posix_errors::path_error(target, e))?;
        return Ok(None);
    }
    // rubash#4325: classify ONCE, ahead of the FIFO battery. Only a
    // filesystem-node class can name a filesystem FIFO: the registry
    // device classes (null / zero / full / entropy) and the synthetic
    // /proc and link spellings are opened through their device faces
    // by create_redirect_output_for below, never as filesystem names,
    // and this probe discards its File for every non-Filesystem class
    // anyway (see the `!Filesystem` arm). GNU redir.c redir_open
    // (redir.c:949) stats nothing outside noclobber, so the statx this
    // walk spent per redirected command was pure overhead: `:
    // >/dev/null` issued one statx("/dev/null") per iteration that no
    // branch consumed. FdAlias keeps the battery — /dev/fd/N and
    // /proc/self/fd/N resolve to the named descriptor, whose st_mode
    // IS S_IFIFO for a pipe, so that stat is a real classification,
    // not a device probe. The gate is the class whitelist, not a new
    // symptom check: the same predicate the File-retention decision
    // below already asked, asked first and reused.
    let class = crate::special_paths::classify_special_path(target);
    let filesystem_node = matches!(
        class,
        crate::special_paths::SpecialPathClass::Filesystem
            | crate::special_paths::SpecialPathClass::FdAlias(_)
    );
    if filesystem_node {
        #[cfg(any(unix, windows))]
        {
            let output_target = executor.redirect_output_path_target(target);
            // rubash#3372: the FIFO stat resolves the node's own recorded
            // transport spelling, like the create open below
            // (create_redirect_output_for) — a same-string sibling must
            // not steer this entry onto the wrong file.
            let path = executor.session_path(match redirect {
                Some(redirect) => {
                    executor.redirect_target_filesystem_path_for(redirect, &output_target)
                }
                None => crate::executor::path::shell_path_to_windows_for_write(
                    &output_target,
                    &executor.shell_state.env_vars,
                ),
            });
            if redirect_path_is_fifo(&path) {
                if let Some(error) = redirect_fifo_access_error(&path, true) {
                    return Err(crate::posix_errors::path_error(target, error));
                }
                return Ok(None);
            }
        }
    }
    // rubash#3286: the joined-path FIFO check above misses from a
    // deleted cwd (the joined spelling is dead by construction) —
    // when the anchor applies and names an existing FIFO, the probe's
    // verdict is the anchor faccessat, never an open (rubash#1820).
    // Some(Ok) lifts to Ok(None): a confirmed FIFO keeps no File, the
    // bind performs the one real open (rubash#1820 rendezvous).
    if let Some(verdict) = output_fifo_validation_via_anchor(executor, redirect, target) {
        return verdict.map(|_| None);
    }
    if !matches!(class, crate::special_paths::SpecialPathClass::Filesystem) {
        // Special class: run the create for its error surfacing
        // (a 0444-class synthetic /proc still refuses EACCES here)
        // but keep no File — the bind re-opens the class itself.
        return executor
            .create_redirect_output_for(redirect, target, clobber)
            .map(|_| None);
    }
    executor
        .create_redirect_output_for(redirect, target, clobber)
        .map(Some)
}

/// rubash#3828: Append-arm twin of [`probe_output_redirect_file`]
/// — same contract: Some(File) only for plain filesystem targets;
/// None for the FIFO/net carve-outs and every other special class
/// (the probe still runs for its error surfacing; the bind
/// re-opens the class as today). The open classifies through the
/// registry (Executor::open_append_target, rubash#1964).
///
/// `redirect` is the node being probed: with it, both opens (the FIFO
/// stat and the append open) resolve the node's own recorded transport
/// spelling instead of the plain string funnel (rubash#3372).
pub(in crate::executor) fn probe_output_redirect_append_file(
    executor: &Executor,
    redirect: Option<&crate::parser::Redirect>,
    target: &str,
) -> std::io::Result<Option<crate::fd::RedirectFile>> {
    // rubash#1967: net arm of the same carve-out as probe_output_redirect.
    if crate::special_paths::is_net_redirect_target(target) {
        executor
            .validate_net_redirect_target(target)
            .map_err(|e| crate::posix_errors::path_error(target, e))?;
        return Ok(None);
    }
    // rubash#4325: the output probe's class gate (see the twin above) —
    // only a filesystem-node class can name a filesystem FIFO; device,
    // synthetic /proc and synthetic-link spellings carry no FIFO. The
    // append open below classifies through the registry either way, so
    // the stat this walk skipped is pure syscall removal.
    let class = crate::special_paths::classify_special_path(target);
    let filesystem_node = matches!(
        class,
        crate::special_paths::SpecialPathClass::Filesystem
            | crate::special_paths::SpecialPathClass::FdAlias(_)
    );
    if filesystem_node {
        #[cfg(any(unix, windows))]
        {
            let path = executor.session_path(match redirect {
                Some(redirect) => executor.redirect_target_filesystem_path_for(redirect, target),
                None => crate::executor::path::shell_path_to_windows_for_write(
                    target,
                    &executor.shell_state.env_vars,
                ),
            });
            if redirect_path_is_fifo(&path) {
                if let Some(error) = redirect_fifo_access_error(&path, true) {
                    return Err(crate::posix_errors::path_error(target, error));
                }
                return Ok(None);
            }
        }
    }
    // rubash#3286: same deleted-cwd miss as probe_output_redirect —
    // the anchor faccessat is the probe's verdict here too. Some(Ok)
    // lifts to Ok(None): a confirmed FIFO keeps no File (rubash#1820).
    if let Some(verdict) = output_fifo_validation_via_anchor(executor, redirect, target) {
        return verdict.map(|_| None);
    }
    if !matches!(class, crate::special_paths::SpecialPathClass::Filesystem) {
        return executor
            .open_append_target_for(redirect, target)
            .map(|_| None)
            .map_err(|e| crate::posix_errors::path_error(target, e));
    }
    executor
        .open_append_target_for(redirect, target)
        .map(Some)
        .map_err(|e| crate::posix_errors::path_error(target, e))
}

/// Feed a spawned child's stdin pipe with the shell's virtual-stdin
/// payload (heredoc / here-string / FUNCTION_STDIN text materialized by
/// the in-process model). GNU has no such post-spawn feed: the element's
/// fd 0 IS the pipe or file (execute_cmd.c:2620 execute_pipeline binds
/// the fildes; redirections are applied inside the child by
/// do_redirection_internal), so a consumer that exits without reading
/// simply leaves the bytes in the pipe and its own exit status governs.
/// The feed is therefore a transport detail of this port, and its two
/// failure faces must not leak into the command's result:
///
/// - a broken pipe means the child closed stdin (in practice it already
///   exited) — the feed just ends, exactly like the writer-thread feed
///   sites swallow it (pipeline member spawn, background spawn);
/// - SIGPIPE is SIG_DFL process-wide (rubash#1333), so an unguarded
///   feed on a non-pipeline executor thread would kill the SHELL when
///   the child wins the exit race (`cmd <<< x` with a fast-exiting
///   `cmd`) — hold the scoped block across the write so the race can
///   only ever surface as the swallowed EPIPE above.
///
/// Any other io error is a genuine environment failure and propagates
/// (rubash#1822).
pub(in crate::executor) fn feed_child_stdin(
    stdin: &mut impl std::io::Write,
    payload: &[u8],
) -> Result<(), ExecuteError> {
    #[cfg(unix)]
    let _sigpipe_block = crate::signals::sigpipe_block_guard();
    match stdin.write_all(payload) {
        Ok(()) => Ok(()),
        Err(error) if is_broken_pipe_error(&error) => Ok(()),
        Err(error) => Err(ExecuteError::IoError(error)),
    }
}

/// True when a write failed because the read end of the pipe is gone —
/// Windows ERROR_BROKEN_PIPE (109) or a POSIX EPIPE.
pub(in crate::executor) fn is_broken_pipe_error(error: &std::io::Error) -> bool {
    if error.kind() == std::io::ErrorKind::BrokenPipe {
        return true;
    }
    #[cfg(windows)]
    {
        const ERROR_BROKEN_PIPE: i32 = 109;
        const ERROR_NO_DATA: i32 = 232;
        if let Some(code) = error.raw_os_error() {
            return code == ERROR_BROKEN_PIPE || code == ERROR_NO_DATA;
        }
    }
    #[cfg(unix)]
    {
        if let Some(code) = error.raw_os_error() {
            return code == 32; // EPIPE
        }
    }
    false
}
