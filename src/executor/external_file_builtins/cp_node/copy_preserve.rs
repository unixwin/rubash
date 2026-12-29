use super::*;

/// The Err a cp_copy_* site returns once its diagnostic is already
/// written to the command's stderr buffer: callers only test is_err
/// (the tree walk continues with the remaining siblings, GNU copy.c
/// copy_dir's `ok &=` shape), so the payload is never rendered
/// (rubash#3635).
pub(in super::super) fn cp_diagnosed() -> io::Error {
    io::Error::other("cp: failure already diagnosed")
}

/// Copy one non-directory node, honoring --preserve=links: a source
/// inode already copied in this invocation links the new destination to
/// the first copy instead of duplicating the bytes (the two
/// destinations then share an inode, mode and times included —
/// exactly GNU's result). Failures are diagnosed at the node itself,
/// GNU copy.c copy_internal style, so a tree walk can continue with
/// the siblings (rubash#3635).
pub(in super::super) fn cp_copy_file(
    source: &CpNode,
    target: &CpNode,
    preserve: CpPreserve,
    link_map: &mut CpLinkMap,
    stderr: &mut Vec<u8>,
) -> io::Result<()> {
    // copy.c copy_internal's overwrite gate: a non-directory source
    // never lands on an existing directory. The destination is
    // lstat'd — a symlink (even to a directory) is not S_ISDIR there,
    // so it falls through to the create, whose open then fails
    // against the linked directory.
    if target
        .symlink_stat()
        .map(|stat| stat.is_dir)
        .unwrap_or(false)
    {
        let _ = writeln!(
            stderr,
            "cp: cannot overwrite directory '{}' with non-directory",
            target.display_path().display()
        );
        return Err(cp_diagnosed());
    }
    if preserve.links {
        if let Some(key) = source.inode_key() {
            if let Some(first) = link_map.get(&key) {
                return first.hard_link_to(target).map_err(|error| {
                    // copy.c create_hard_link: dst named first, then
                    // the source it links to.
                    let _ = writeln!(
                        stderr,
                        "cp: cannot create hard link '{}' to '{}': {}",
                        target.display_path().display(),
                        source.display_path().display(),
                        crate::posix_errors::message(&error)
                    );
                    cp_diagnosed()
                });
            }
            let copied = source.copy_bytes_to(target).map_err(|error| {
                let _ = writeln!(
                    stderr,
                    "cp: cannot create regular file '{}': {}",
                    target.display_path().display(),
                    crate::posix_errors::message(&error)
                );
                cp_diagnosed()
            });
            if copied.is_ok() {
                link_map.insert(key, target.clone());
            }
            return copied;
        }
    }
    source.copy_bytes_to(target).map_err(|error| {
        let _ = writeln!(
            stderr,
            "cp: cannot create regular file '{}': {}",
            target.display_path().display(),
            crate::posix_errors::message(&error)
        );
        cp_diagnosed()
    })
}

/// cp -r: directories are created and walked in sorted entry order so the
/// result is deterministic. Symlinks are followed, which is cp's default
/// (without -d); the depth cap turns a link cycle into an error instead of
/// a stack overflow.
///
/// Diagnostics are emitted at the failing node, GNU copy.c
/// copy_internal style — `cannot create regular file` /
/// `cannot create directory` naming THAT node — and a failed child
/// does not stop its siblings, copy_dir's `ok &=` loop shape
/// (rubash#3635). Every Err returned here has already been written
/// to `stderr`; callers test is_err only.
pub(in super::super) fn cp_copy_tree(
    source: &CpNode,
    target: &CpNode,
    depth: usize,
    preserve: CpPreserve,
    link_map: &mut CpLinkMap,
    stderr: &mut Vec<u8>,
) -> io::Result<()> {
    if depth > 40 {
        let _ = writeln!(
            stderr,
            "cp: cannot stat '{}': Too many levels of symbolic links",
            source.display_path().display()
        );
        return Err(cp_diagnosed());
    }
    let metadata = match source.symlink_stat() {
        Ok(metadata) => metadata,
        Err(error) => {
            let _ = writeln!(
                stderr,
                "cp: cannot stat '{}': {}",
                source.display_path().display(),
                crate::posix_errors::message(&error)
            );
            return Err(cp_diagnosed());
        }
    };
    if metadata.is_symlink {
        return match source.resolve_link() {
            Ok(resolved) => cp_copy_tree(&resolved, target, depth + 1, preserve, link_map, stderr),
            Err(error) => {
                let _ = writeln!(
                    stderr,
                    "cp: cannot stat '{}': {}",
                    source.display_path().display(),
                    crate::posix_errors::message(&error)
                );
                Err(cp_diagnosed())
            }
        };
    }
    if metadata.is_dir {
        // copy.c copy_internal's overwrite gate, lstat'd like dst_sb:
        // a directory source never lands on an existing
        // non-directory — a symlink counts as non-directory even
        // when it resolves to one.
        match target.symlink_stat() {
            Ok(stat) if !stat.is_dir => {
                let _ = writeln!(
                    stderr,
                    "cp: cannot overwrite non-directory '{}' with directory '{}'",
                    target.display_path().display(),
                    source.display_path().display()
                );
                return Err(cp_diagnosed());
            }
            // An existing directory takes the contents — the
            // `new_dst || !S_ISDIR(dst)` gate skips the mkdir.
            Ok(_) => {}
            Err(_) => {
                // mkdirat is single-level (copy.c): a missing
                // intermediate component is ENOENT, not a silent
                // create_dir_all.
                if let Err(error) = target.create_dir() {
                    let _ = writeln!(
                        stderr,
                        "cp: cannot create directory '{}': {}",
                        target.display_path().display(),
                        crate::posix_errors::message(&error)
                    );
                    return Err(cp_diagnosed());
                }
            }
        }
        let mut entries = match source.read_dir_nodes() {
            Ok(entries) => entries,
            Err(error) => {
                // copy_dir's savedir failure is `cannot access`.
                let _ = writeln!(
                    stderr,
                    "cp: cannot access '{}': {}",
                    source.display_path().display(),
                    crate::posix_errors::message(&error)
                );
                return Err(cp_diagnosed());
            }
        };
        entries.sort_by_key(|(name, _)| name.clone());
        let mut ok = true;
        for (name, child) in entries {
            if cp_copy_tree(
                &child,
                &target.child(&name),
                depth + 1,
                preserve,
                link_map,
                stderr,
            )
            .is_err()
            {
                ok = false;
            }
        }
        // GNU sets a copied directory's preserved attributes only after
        // its contents land, so child writes cannot clobber them.
        if preserve.mode || preserve.times {
            cp_apply_preserved(source, target, preserve.mode, preserve.times);
        }
        cp_apply_preserved_attributes(source, target, preserve);
        return if ok { Ok(()) } else { Err(cp_diagnosed()) };
    }
    cp_copy_file(source, target, preserve, link_map, stderr)?;
    if preserve.mode || preserve.times {
        cp_apply_preserved(source, target, preserve.mode, preserve.times);
    }
    cp_apply_preserved_attributes(source, target, preserve);
    Ok(())
}

/// One `--preserve`/`--no-preserve` attribute list (coreutils cp.c:
/// the bare --preserve means the default list
/// mode,ownership,timestamps; `all` names every attribute). Each
/// element resolves through argmatch — an element naming no
/// attribute, or an ambiguous prefix (the empty element above all),
/// is an error the caller reports with the measured diagnostic
/// (rubash#1941); nothing is silently dropped. Elements are NOT
/// trimmed (GNU's argmatch sees the space: `--preserve='mode,
/// timestamps'` fails on ' timestamps').
pub(in super::super) fn cp_apply_preserve_list(
    list: Option<&str>,
    preserve: &mut CpPreserve,
    value: bool,
) -> Result<(), CpBadAttribute> {
    let Some(list) = list else {
        preserve.mode = value;
        preserve.times = value;
        return Ok(());
    };
    for attr in list.split(',') {
        match argmatch(attr, CP_PRESERVE_VALUES) {
            ArgMatch::Matched(name, _) => match name {
                "mode" => preserve.mode = value,
                "timestamps" => preserve.times = value,
                "links" => preserve.links = value,
                "context" => preserve.context = value,
                "xattr" => preserve.xattr = value,
                // Ownership parses; an unprivileged GNU cp cannot
                // honor it either and skips it silently.
                "ownership" => {}
                "all" => preserve.set_all(value),
                _ => unreachable!("argmatch only returns table names"),
            },
            ArgMatch::Invalid => {
                return Err(CpBadAttribute {
                    text: attr.to_string(),
                    ambiguous: false,
                });
            }
            ArgMatch::Ambiguous => {
                return Err(CpBadAttribute {
                    text: attr.to_string(),
                    ambiguous: true,
                });
            }
        }
    }
    Ok(())
}

/// The xattr/context half of --preserve (rubash#1941): on unix the
/// attributes copy through the platform xattr store; Windows has no
/// xattr namespace and no SELinux context, so the flags are accepted
/// no-ops there (there is no GNU cp for Windows to diverge from).
pub(in super::super) fn cp_apply_preserved_attributes(
    source: &CpNode,
    target: &CpNode,
    preserve: CpPreserve,
) {
    #[cfg(unix)]
    {
        if source.is_plain() && target.is_plain() {
            if preserve.xattr {
                cp_copy_xattrs(&source.eff_path(), &target.eff_path(), false);
            }
            if preserve.context {
                cp_copy_xattrs(&source.eff_path(), &target.eff_path(), true);
            }
        } else {
            if preserve.xattr {
                cp_copy_xattrs_nodes(source, target, false);
            }
            if preserve.context {
                cp_copy_xattrs_nodes(source, target, true);
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (source, target, preserve);
    }
}

/// The fd forms of the xattr shims below, for a node pair involving
/// an At root (there is no path to name). macOS takes the extra
/// position/options arguments here too.
#[cfg(all(unix, target_os = "macos"))]
pub(in super::super) unsafe fn xattr_list_fd(
    fd: libc::c_int,
    buf: *mut libc::c_char,
    size: usize,
) -> isize {
    unsafe { libc::flistxattr(fd, buf, size, 0) }
}

#[cfg(all(unix, not(target_os = "macos")))]
pub(in super::super) unsafe fn xattr_list_fd(
    fd: libc::c_int,
    buf: *mut libc::c_char,
    size: usize,
) -> isize {
    unsafe { libc::flistxattr(fd, buf, size) }
}

#[cfg(all(unix, target_os = "macos"))]
pub(in super::super) unsafe fn xattr_get_fd(
    fd: libc::c_int,
    name: *const libc::c_char,
    value: *mut libc::c_void,
    size: usize,
) -> isize {
    unsafe { libc::fgetxattr(fd, name, value, size, 0, 0) }
}

#[cfg(all(unix, not(target_os = "macos")))]
pub(in super::super) unsafe fn xattr_get_fd(
    fd: libc::c_int,
    name: *const libc::c_char,
    value: *mut libc::c_void,
    size: usize,
) -> isize {
    unsafe { libc::fgetxattr(fd, name, value, size) }
}

#[cfg(all(unix, target_os = "macos"))]
pub(in super::super) unsafe fn xattr_set_fd(
    fd: libc::c_int,
    name: *const libc::c_char,
    value: *const libc::c_void,
    size: usize,
) -> libc::c_int {
    unsafe { libc::fsetxattr(fd, name, value, size, 0, 0) }
}

#[cfg(all(unix, not(target_os = "macos")))]
pub(in super::super) unsafe fn xattr_set_fd(
    fd: libc::c_int,
    name: *const libc::c_char,
    value: *const libc::c_void,
    size: usize,
) -> libc::c_int {
    unsafe { libc::fsetxattr(fd, name, value, size, 0) }
}

/// cp_copy_xattrs through the two nodes' handles — the same
/// best-effort walk, for a pair involving an At root.
#[cfg(unix)]
pub(in super::super) fn cp_copy_xattrs_nodes(source: &CpNode, target: &CpNode, context_only: bool) {
    use std::os::unix::io::AsRawFd;
    let Ok(source_file) = source.open_read() else {
        return;
    };
    let Ok(target_file) = target.open_read() else {
        return;
    };
    let source_fd = source_file.as_raw_fd();
    let target_fd = target_file.as_raw_fd();
    let size = unsafe { xattr_list_fd(source_fd, std::ptr::null_mut(), 0) };
    if size <= 0 {
        return;
    }
    let mut names = vec![0u8; size as usize];
    let size = unsafe {
        xattr_list_fd(
            source_fd,
            names.as_mut_ptr() as *mut libc::c_char,
            names.len(),
        )
    };
    if size <= 0 {
        return;
    }
    names.truncate(size as usize);
    for name in names.split(|byte| *byte == 0) {
        if name.is_empty() || (context_only && name != b"security.selinux") {
            continue;
        }
        let Ok(name_c) = std::ffi::CString::new(name) else {
            continue;
        };
        let value_size =
            unsafe { xattr_get_fd(source_fd, name_c.as_ptr(), std::ptr::null_mut(), 0) };
        if value_size < 0 {
            continue;
        }
        let mut value = vec![0u8; value_size as usize];
        let got = unsafe {
            xattr_get_fd(
                source_fd,
                name_c.as_ptr(),
                value.as_mut_ptr() as *mut libc::c_void,
                value.len(),
            )
        };
        if got < 0 {
            continue;
        }
        value.truncate(got as usize);
        unsafe {
            xattr_set_fd(
                target_fd,
                name_c.as_ptr(),
                value.as_ptr() as *const libc::c_void,
                value.len(),
            );
        }
    }
}

/// The xattr syscalls take extra position/options arguments on
/// macOS; these shims fold them to zero so the copy walk below is
/// shared across unix flavors.
#[cfg(all(unix, target_os = "macos"))]
pub(in super::super) unsafe fn xattr_list(
    path: *const libc::c_char,
    buf: *mut libc::c_char,
    size: usize,
) -> isize {
    unsafe { libc::listxattr(path, buf, size, 0) }
}

#[cfg(all(unix, not(target_os = "macos")))]
pub(in super::super) unsafe fn xattr_list(
    path: *const libc::c_char,
    buf: *mut libc::c_char,
    size: usize,
) -> isize {
    unsafe { libc::listxattr(path, buf, size) }
}

#[cfg(all(unix, target_os = "macos"))]
pub(in super::super) unsafe fn xattr_get(
    path: *const libc::c_char,
    name: *const libc::c_char,
    value: *mut libc::c_void,
    size: usize,
) -> isize {
    unsafe { libc::getxattr(path, name, value, size, 0, 0) }
}

#[cfg(all(unix, not(target_os = "macos")))]
pub(in super::super) unsafe fn xattr_get(
    path: *const libc::c_char,
    name: *const libc::c_char,
    value: *mut libc::c_void,
    size: usize,
) -> isize {
    unsafe { libc::getxattr(path, name, value, size) }
}

#[cfg(all(unix, target_os = "macos"))]
pub(in super::super) unsafe fn xattr_set(
    path: *const libc::c_char,
    name: *const libc::c_char,
    value: *const libc::c_void,
    size: usize,
) -> libc::c_int {
    unsafe { libc::setxattr(path, name, value, size, 0, 0) }
}

#[cfg(all(unix, not(target_os = "macos")))]
pub(in super::super) unsafe fn xattr_set(
    path: *const libc::c_char,
    name: *const libc::c_char,
    value: *const libc::c_void,
    size: usize,
) -> libc::c_int {
    unsafe { libc::setxattr(path, name, value, size, 0) }
}

/// Best-effort xattr copy (the same stance cp_apply_preserved takes
/// for mode/times: preservation failures do not fail the copy). With
/// CONTEXT_ONLY, only the SELinux context attribute moves — that is
/// what --preserve=context amounts to (lgetfilecon/lsetfilecon);
/// otherwise every listed attribute moves, security.selinux
/// included, as gnulib's xattr_copy does.
#[cfg(unix)]
pub(in super::super) fn cp_copy_xattrs(
    source: &std::path::Path,
    target: &std::path::Path,
    context_only: bool,
) {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let Ok(source_c) = CString::new(source.as_os_str().as_bytes()) else {
        return;
    };
    let Ok(target_c) = CString::new(target.as_os_str().as_bytes()) else {
        return;
    };
    let size = unsafe { xattr_list(source_c.as_ptr(), std::ptr::null_mut(), 0) };
    if size <= 0 {
        return;
    }
    let mut names = vec![0u8; size as usize];
    let size = unsafe {
        xattr_list(
            source_c.as_ptr(),
            names.as_mut_ptr() as *mut libc::c_char,
            names.len(),
        )
    };
    if size <= 0 {
        return;
    }
    names.truncate(size as usize);
    for name in names.split(|byte| *byte == 0) {
        if name.is_empty() || (context_only && name != b"security.selinux") {
            continue;
        }
        let Ok(name_c) = CString::new(name) else {
            continue;
        };
        let value_size =
            unsafe { xattr_get(source_c.as_ptr(), name_c.as_ptr(), std::ptr::null_mut(), 0) };
        if value_size < 0 {
            continue;
        }
        let mut value = vec![0u8; value_size as usize];
        let got = unsafe {
            xattr_get(
                source_c.as_ptr(),
                name_c.as_ptr(),
                value.as_mut_ptr() as *mut libc::c_void,
                value.len(),
            )
        };
        if got < 0 {
            continue;
        }
        value.truncate(got as usize);
        unsafe {
            xattr_set(
                target_c.as_ptr(),
                name_c.as_ptr(),
                value.as_ptr() as *const libc::c_void,
                value.len(),
            );
        }
    }
}

/// niubash#533: stamp a copy destination with the source's attributes
/// for `cp -p`/`-a`/`--preserve`. Times go on before the mode so a
/// restrictive preserved mode cannot block the timestamp write on
/// handle-based platforms; failures are ignored — preservation is
/// best-effort exactly where GNU's is (unprivileged ownership).
pub(in super::super) fn cp_apply_preserved(
    source: &CpNode,
    target: &CpNode,
    mode: bool,
    times: bool,
) {
    if source.is_plain() && target.is_plain() {
        cp_apply_preserved_paths(&source.eff_path(), &target.eff_path(), mode, times);
        // load-bearing on unix: the cfg(unix) metadata block below must
        // not also run for plain copies (clippy sees a needless tail
        // return on windows-only builds).
        #[allow(clippy::needless_return)]
        return;
    }
    #[cfg(unix)]
    {
        let Ok(st) = source.stat() else {
            return;
        };
        if times {
            let _ = target.set_file_times(st.accessed, st.modified);
        }
        if mode {
            target.set_mode_bits(st.mode);
        }
    }
}

pub(in super::super) fn cp_apply_preserved_paths(
    source: &std::path::Path,
    target: &std::path::Path,
    mode: bool,
    times: bool,
) {
    let Ok(meta) = fs::metadata(source) else {
        return;
    };
    if times {
        let file_times = std::fs::FileTimes::new()
            .set_accessed(meta.accessed().unwrap_or(SystemTime::UNIX_EPOCH))
            .set_modified(meta.modified().unwrap_or(SystemTime::UNIX_EPOCH));
        // SetFileTime needs a write-attributes handle on Windows while
        // futimens accepts a read-only one on Unix; try both shapes.
        let stamped = File::options()
            .write(true)
            .open(target)
            .and_then(|file| file.set_times(file_times))
            .is_ok()
            || File::open(target)
                .and_then(|file| file.set_times(file_times))
                .is_ok();
        let _ = stamped;
    }
    if mode {
        let _ = fs::set_permissions(target, meta.permissions());
    }
}
