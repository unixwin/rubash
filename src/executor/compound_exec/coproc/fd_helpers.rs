use crate::executor::*;

/// Pipe + forwarder targets (rubash#1882): only endpoints that could
/// not be handed to the child as a descriptor — the process
/// substitution carrier path, plus the dup-failure fallbacks for the
/// process-stdout and file endpoints.
pub(super) enum CoprocStderrForwardTarget {
    Stdout,
    File(PathBuf),
}

/// How a coproc child's fd 2 is provided at spawn (rubash#1882).
pub(super) enum CoprocStderrPlan {
    /// The child holds the resolved endpoint itself (GNU fork model):
    /// its diagnostics survive this shell's exit.
    Direct(std::process::Stdio),
    /// Pipe + forwarder transport, kept for endpoints with no portable
    /// child handle (process-substitution carrier) and dup failures.
    Forward(CoprocStderrForwardTarget),
}

/// Duplicate one of this process's std descriptors (0/1/2) into an
/// inheritable file a spawned child can hold as its own stdio.
pub(super) fn dup_process_std_handle(fd: u32) -> Option<std::fs::File> {
    let handle = crate::fd::process_std_handle(fd);
    crate::fd::duplicate_handle_inheritable(handle)
        .ok()
        .map(crate::fd::handle_to_file)
}

/// One side of a coproc child's stdio while the ordered output
/// redirects are applied (rubash#1644, transplanted from PR #1695):
/// a dup copies the current spec, so it must be cloneable without
/// consuming it.
pub(super) enum CoprocFdSpec {
    Null,
    Pipe(std::io::PipeWriter),
    File(crate::fd::RedirectFile),
}

impl CoprocFdSpec {
    pub(super) fn dup(&self) -> std::io::Result<Self> {
        Ok(match self {
            CoprocFdSpec::Null => CoprocFdSpec::Null,
            CoprocFdSpec::Pipe(writer) => CoprocFdSpec::Pipe(writer.try_clone()?),
            CoprocFdSpec::File(file) => CoprocFdSpec::File(file.try_clone()?),
        })
    }

    pub(super) fn into_stdio(self) -> Stdio {
        match self {
            CoprocFdSpec::Null => Stdio::null(),
            CoprocFdSpec::Pipe(writer) => Stdio::from(writer),
            CoprocFdSpec::File(file) => file.into_stdio(),
        }
    }
}

/// rubash#4170: report a coproc redirect diagnostic through the
/// walk's current fd-2 binding. GNU's coproc child reports a
/// do_redirections failure through fd 2 as bound by the list's
/// earlier entries (redir.c:135 redirection_error), so a
/// `2>diag.txt` earlier in the list captures the diagnostic, a
/// closed fd 2 loses it, and a `2>&1` onto the coproc pipe
/// delivers it to the parent's read end. A failed write loses
/// the diagnostic like GNU's builtin_error — never a second one.
pub(super) fn write_coproc_redirect_diagnostic(spec: &CoprocFdSpec, text: &str) {
    use std::io::Write as _;
    match spec {
        CoprocFdSpec::File(file) => {
            if let Ok(dup) = file.try_clone() {
                let _ = crate::fd::write_redirect_file_all(&dup, text.as_bytes());
            }
        }
        CoprocFdSpec::Pipe(writer) => {
            if let Ok(mut dup) = writer.try_clone() {
                let _ = dup.write_all(text.as_bytes());
            }
        }
        CoprocFdSpec::Null => {}
    }
}

/// rubash#4170: the fd-0 disposition a Declined walk hands to
/// the stillborn child — the memory body outranks a redirect_in
/// binding, which outranks the coproc pipe reader (the same
/// precedence the Proceed path applies to the real child).
pub(super) fn coproc_doomed_stdin(
    body_stdin: Option<std::process::Stdio>,
    stdin_override: Option<std::process::Stdio>,
    stdin_reader: std::io::PipeReader,
) -> std::process::Stdio {
    body_stdin
        .or(stdin_override)
        .unwrap_or_else(|| std::process::Stdio::from(stdin_reader))
}

/// rubash#4170: a coproc list entry's open failure is a
/// do_redirections failure in GNU's child, not a parent-side
/// spawn error: report it through the current fd-2 binding (the
/// `{target}: {message}` text the IoError reporter composes for
/// the same error) and hand back None so the caller returns the
/// walk's Declined outcome.
pub(super) fn coproc_open_or_report(
    result: std::io::Result<crate::fd::RedirectFile>,
    err_spec: &CoprocFdSpec,
    prefix: &str,
) -> Option<crate::fd::RedirectFile> {
    match result {
        Ok(file) => Some(file),
        Err(error) => {
            write_coproc_redirect_diagnostic(
                err_spec,
                &format!("{}{}\n", prefix, crate::posix_errors::message(&error)),
            );
            None
        }
    }
}

/// Seed for a coproc dup target (rubash#1644): a fresh owned handle
/// duplicating the parent's process fd 1/2, so a `>&2` child stdout
/// writes where the parent's stderr writes. Unlike
/// dup_process_std_handle this reports failure (and maps a missing
/// std handle to /dev/null / NUL) because the seed feeds the ordered
/// redirect application, whose errors already have a reporting path.
pub(super) fn dup_coproc_process_fd(fd: u32) -> std::io::Result<crate::fd::RedirectFile> {
    let handle = crate::fd::process_std_handle(fd);
    if handle == 0 || handle == -1 {
        return if cfg!(windows) {
            std::fs::OpenOptions::new()
                .write(true)
                .open("NUL")
                .map(crate::fd::RedirectFile::from)
        } else {
            std::fs::File::create("/dev/null").map(crate::fd::RedirectFile::from)
        };
    }
    let dup = crate::fd::duplicate_handle(handle)?;
    Ok(crate::fd::handle_to_redirect_file(dup))
}

/// rubash#1632 save-slot hand-back under the ordered redirect pass
/// (rubash#1644): replacing the fd-1 spec must not drop the coproc
/// pipe writer while the coproc lives — when the spec still holds
/// it, the writer moves to the displaced slot (the caller keeps it
/// alive for the coproc's lifetime) instead of closing here.
pub(super) fn replace_coproc_out_spec(
    spec: &mut CoprocFdSpec,
    replacement: CoprocFdSpec,
    displaced: &mut Option<std::io::PipeWriter>,
) {
    let old = std::mem::replace(spec, replacement);
    if let CoprocFdSpec::Pipe(writer) = old {
        *displaced = Some(writer);
    }
}

/// rubash#2200: a construct-level binding for a numbered fd
/// (>= 3), resolved during apply_coproc_redirects' ordered walk —
/// the state GNU's coproc child holds after do_redirections
/// (execute_cmd.c:4244 execute_in_subshell). File carries the
/// opened description plus the access the binding was created
/// with (the __RUBASH_FD_* env channel names read and write
/// handles separately).
#[derive(Clone)]
pub(super) enum CoprocFdBinding {
    File {
        file: Rc<FileFd>,
        read: bool,
        write: bool,
    },
    Closed,
}

/// How a numbered-fd dup in the coproc redirect walk resolved
/// (rubash#2200).
pub(super) enum CoprocDupBind {
    /// Nothing bound (the source has no transportable
    /// description, or the dup is a self-dup).
    Unbound,
    /// Bound. If Some, it carries the fd-1/2 source of a move
    /// (`>&N-`) whose spec the caller must still close — the
    /// helper cannot touch the specs from behind the borrow.
    Bound(Option<u32>),
}

/// The File binding a coproc fd-1/2 spec contributes to a
/// numbered-fd dup (rubash#2200): a fresh owned copy of the
/// spec's description. Spec files are write descriptions, so
/// the binding is write-only; a Null spec binds Closed; the
/// coproc pipe writer clones like any other description (a
/// `3>&1` on the construct gives the body a second handle on
/// its own output pipe, as GNU's fork leaves it).
pub(super) fn coproc_spec_binding(
    spec: &CoprocFdSpec,
    path: &Option<PathBuf>,
) -> Option<CoprocFdBinding> {
    match spec {
        CoprocFdSpec::File(file) => {
            let cloned = file.try_clone().ok()?;
            Some(CoprocFdBinding::File {
                file: FileFd::from_redirect_file(cloned, path.clone().unwrap_or_default()),
                read: false,
                write: true,
            })
        }
        CoprocFdSpec::Null => Some(CoprocFdBinding::Closed),
        CoprocFdSpec::Pipe(writer) => {
            let cloned = writer.try_clone().ok()?;
            let handle = crate::fd::into_handle(cloned);
            Some(CoprocFdBinding::File {
                file: Rc::new(FileFd {
                    handle,
                    closed: std::cell::Cell::new(false),
                    adopted: false,
                    path: PathBuf::from("coproc:pipe"),
                    is_socket: false,
                    datagram_buf: Default::default(),
                }),
                read: false,
                write: true,
            })
        }
    }
}

/// Resolve a `N>&M` / `N<&M` dup whose TARGET fd is >= 3 in the
/// coproc redirect walk (rubash#2200): GNU's child dups whatever
/// description the source fd holds at that point in the sequence
/// — a binding established earlier in this walk, an fd-1/2 spec,
/// or the parent shell's fd-table endpoint.
#[allow(clippy::too_many_arguments)]
pub(super) fn coproc_numbered_dup_binding(
    fd_table: &FdTable,
    bindings: &mut std::collections::BTreeMap<u32, CoprocFdBinding>,
    out_spec: &CoprocFdSpec,
    err_spec: &CoprocFdSpec,
    out_path: &Option<PathBuf>,
    err_path: &Option<PathBuf>,
    fd: u32,
    target: &str,
    write_side: bool,
) -> CoprocDupBind {
    if is_closed_redirect_target(target) {
        bindings.insert(fd, CoprocFdBinding::Closed);
        return CoprocDupBind::Bound(None);
    }
    let Some((source_fd, move_source)) = redirect_target_fd_and_move(target) else {
        // Non-numeric word target: the `>&word` shared-file form
        // is an fd-1/2 shape in GNU (redir.c r_err_and_out); a
        // numbered target with a word source binds nothing here.
        return CoprocDupBind::Unbound;
    };
    if source_fd == fd {
        // A dup of an fd onto itself is a no-op in GNU, and the
        // move form's self-close is excepted (rubash#1236).
        return CoprocDupBind::Unbound;
    }
    let binding = if let Some(binding) = bindings.get(&source_fd) {
        Some(binding.clone())
    } else {
        match source_fd {
            1 => coproc_spec_binding(out_spec, out_path),
            2 => coproc_spec_binding(err_spec, err_path),
            _ => {
                let read_file = match fd_table.read_endpoint(source_fd) {
                    Some(FdReadEndpoint::File(file)) => Some(file),
                    Some(FdReadEndpoint::CoprocStdout { fd, .. }) => Some(fd),
                    _ => None,
                };
                let write_file = match fd_table.write_endpoint(source_fd) {
                    Some(FdWriteEndpoint::File(file)) => Some(file),
                    Some(FdWriteEndpoint::CoprocStdin { fd, .. }) => Some(fd),
                    _ => None,
                };
                match (read_file, write_file) {
                    (Some(read), Some(write)) if Rc::ptr_eq(&read, &write) => {
                        Some(CoprocFdBinding::File {
                            file: read,
                            read: true,
                            write: true,
                        })
                    }
                    (read, write) => {
                        let preferred = if write_side {
                            write
                                .map(|file| (file, false, true))
                                .or_else(|| read.map(|file| (file, true, false)))
                        } else {
                            read.map(|file| (file, true, false))
                                .or_else(|| write.map(|file| (file, false, true)))
                        };
                        preferred.map(|(file, read, write)| CoprocFdBinding::File {
                            file,
                            read,
                            write,
                        })
                    }
                }
            }
        }
    };
    let Some(binding) = binding else {
        return CoprocDupBind::Unbound;
    };
    bindings.insert(fd, binding);
    if move_source {
        if source_fd >= 3 {
            bindings.insert(source_fd, CoprocFdBinding::Closed);
        } else {
            return CoprocDupBind::Bound(Some(source_fd));
        }
    }
    CoprocDupBind::Bound(None)
}

/// The fd-1/2 spec a numbered SOURCE fd contributes to a coproc
/// dup (rubash#2200), with its path label: a binding from this
/// walk first, then the parent fd table's File endpoint. The
/// spec owns a fresh dup of the description.
pub(super) fn coproc_source_spec(
    fd_table: &FdTable,
    bindings: &std::collections::BTreeMap<u32, CoprocFdBinding>,
    source_fd: u32,
) -> Option<(CoprocFdSpec, Option<PathBuf>)> {
    if let Some(binding) = bindings.get(&source_fd) {
        return match binding {
            CoprocFdBinding::File { file, .. } => {
                let dup = crate::fd::duplicate_handle_inheritable(file.handle).ok()?;
                Some((
                    CoprocFdSpec::File(crate::fd::handle_to_redirect_file(dup)),
                    Some(file.path.clone()),
                ))
            }
            CoprocFdBinding::Closed => Some((CoprocFdSpec::Null, None)),
        };
    }
    let file = match fd_table.write_endpoint(source_fd) {
        Some(FdWriteEndpoint::File(file)) => Some(file),
        Some(FdWriteEndpoint::CoprocStdin { fd, .. }) => Some(fd),
        _ => match fd_table.read_endpoint(source_fd) {
            Some(FdReadEndpoint::File(file)) => Some(file),
            Some(FdReadEndpoint::CoprocStdout { fd, .. }) => Some(fd),
            _ => None,
        },
    }?;
    let dup = crate::fd::duplicate_handle_inheritable(file.handle).ok()?;
    Some((
        CoprocFdSpec::File(crate::fd::handle_to_redirect_file(dup)),
        Some(file.path.clone()),
    ))
}

/// Outcome of applying a coproc command's own redirects at spawn.
pub(super) enum CoprocRedirectOutcome {
    /// Spawn proceeds; carries the coproc pipe writer when an fd-1
    /// redirect displaced it from the child's stdout (rubash#1632:
    /// GNU's redirect save slot in the forked child; the caller holds
    /// it for the body's redirect scope — dropped at spawn for bodies
    /// GNU applies non-undoably, dropped at the child's exit for
    /// group/compound bodies, rubash#4008), plus the rubash#2200
    /// numbered-fd transport: the parent-side inheritable dups
    /// backing the child's fd>=3 bindings (the caller closes them
    /// once the spawn settles), the env pairs naming them for a
    /// respawned child, and the (dup, fd) pairs a direct-route
    /// caller pins onto the child's raw fds.
    Proceed {
        displaced_writer: Option<std::io::PipeWriter>,
        fd_dups: Vec<crate::fd::HANDLE>,
        fd_env: Vec<(String, String)>,
        fd_pins: Vec<(crate::fd::HANDLE, u32)>,
    },
    /// A redirect was declined after its diagnostic was reported
    /// (rubash#1644 `2>&word`; rubash#4170 for the disposition).
    /// GNU applies a coproc's redirects in the forked child
    /// (execute_cmd.c:2546 execute_coproc -> execute_in_subshell),
    /// so a do_redirections failure kills only the child: the
    /// parent registers the coproc and execute_coproc returns
    /// EXECUTION_SUCCESS once the fork succeeds
    /// (execute_cmd.c:2592). The caller mirrors that with a
    /// stillborn child carrying `child_stdout` — the fd-1 binding
    /// as it stood when the walk stopped (the coproc pipe writer
    /// unless an earlier fd-1 redirect displaced it) — plus the
    /// `displaced_writer` the Proceed path would have carried,
    /// and `child_stdin`: the fd-0 disposition the walk had
    /// reached (a memory body, then a redirect_in binding, then
    /// the coproc pipe reader), so the pipe's read end lives
    /// exactly as long as GNU's failing child does.
    Declined {
        child_stdout: std::process::Stdio,
        child_stdin: std::process::Stdio,
        displaced_writer: Option<std::io::PipeWriter>,
    },
}

pub(super) fn forward_coproc_stderr(
    mut stderr: std::process::ChildStderr,
    mut target: CoprocStderrForwardTarget,
) -> Result<(), std::io::Error> {
    // Forwarding into a closed stdout/stderr pipe must end this thread
    // with an io error, not kill the shell (SIGPIPE is SIG_DFL
    // process-wide since rubash#1333).
    #[cfg(unix)]
    crate::signals::block_sigpipe_on_this_thread();
    let mut buffer = [0_u8; 8192];
    loop {
        let count = stderr.read(&mut buffer)?;
        if count == 0 {
            return Ok(());
        }
        match &mut target {
            CoprocStderrForwardTarget::Stdout => {
                std::io::stdout().write_all(&buffer[..count])?;
                std::io::stdout().flush()?;
            }
            CoprocStderrForwardTarget::File(path) => {
                let mut file = open_redirect_append(path)?;
                file.write_all(&buffer[..count])?;
            }
        }
    }
}
