use super::CoprocFdSpec;
use crate::executor::*;

/// rubash#2200: a construct-level binding for a numbered fd
/// (>= 3), resolved during apply_coproc_redirects' ordered walk —
/// the state GNU's coproc child holds after do_redirections
/// (execute_cmd.c:4244 execute_in_subshell). File carries the
/// opened description plus the access the binding was created
/// with (the __RUBASH_FD_* env channel names read and write
/// handles separately).
#[derive(Clone)]
pub(in super::super) enum CoprocFdBinding {
    File {
        file: Rc<FileFd>,
        read: bool,
        write: bool,
    },
    Closed,
}

/// How a numbered-fd dup in the coproc redirect walk resolved
/// (rubash#2200).
pub(in super::super) enum CoprocDupBind {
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
pub(in super::super) fn coproc_spec_binding(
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
pub(in super::super) fn coproc_numbered_dup_binding(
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
pub(in super::super) fn coproc_source_spec(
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
