#[allow(unused_imports)]
use super::*;

/// rubash#1626: pin the shell's ambient fd-table descriptors at their
/// slot numbers in a forked child, between fork and exec — GNU's child
/// inherits every descriptor `exec N>file` bound, at the same number.
/// Two-phase so a pin never clobbers a not-yet-moved source: first move
/// every source above every target with F_DUPFD_CLOEXEC, then dup2 the
/// staged copies onto their slots (dup2 clears CLOEXEC on the target,
/// so the descriptor survives exec). EVERY pin stages, including one
/// whose source already sits at its slot: list order is the precedence
/// contract (ambient pins first, the command's own pins appended —
/// rubash#1686), and a source==target pin "applied" during the staging
/// phase by merely clearing CLOEXEC is defenseless against an earlier
/// ambient pin for the same slot whose staged dup2 lands in phase two
/// (rubash#2599: in a respawned shell's sparse fd space the delivery
/// walk opens the command's `9>o1.txt` target at OS fd 10 — exactly
/// the {var} slot the ambient applier copy also claims — and the
/// ambient seed description, not o1, survived at the slot). Failures are ignored per
/// pin: the child then simply lacks that descriptor — the pre-fix
/// behavior — instead of failing the whole spawn. One target is never
/// clobbered: an anonymous pipe the spawn machinery itself parked at
/// that number in the child (its exec-error channel). It is
/// recognizable as an open FIFO at the target that is not one of the
/// pin sources; overwriting it would corrupt spawn error reporting.
/// Two FIFO shapes are NOT the error channel: a stdio pipe the spawn
/// machinery dup2'd onto its slot (0/1/2) and left open at its
/// original number until exec, and a carrier pipe one of the pins
/// itself draws from — the sibling end of a pin source, parked at
/// the target by the parent's fd allocation (a stage dup carrier's
/// read end can sit exactly on the dup's slot while its write end
/// is the pin source). A pipeline stage's own stdout pipe parks
/// like the first shape, and when its number collides with a pin's
/// target the pin is GNU's redirection for the element
/// (execute_cmd.c:2620 execute_pipeline runs redir.c:237
/// do_redirections in the forked child) and must win the slot
/// (rubash#2255). The shapes are told apart by identity: both ends
/// of one pipe share an inode, so a FIFO whose (dev, inode)
/// matches a stdio descriptor or a pin source is part of the
/// spawn's own fd arrangement, while the error channel is a pipe
/// of its own and never matches either.
/// rubash#2688: the carrier dups this stamps are inheritable, so a
/// foreign child inherits each carrier at its own (lowest-free)
/// number as well as at the pin's slot. pin_ambient_fds_in_child
/// returns the slots the pin pass installed, so the caller can
/// retire each carrier whose slot landed (see
/// pin_ambient_fds_and_close_carriers).
#[cfg(unix)]
pub(in crate::executor) fn pin_ambient_fds_in_child(
    pins: &[(std::os::unix::io::RawFd, u32)],
    devices: &[AmbientDevicePin],
) -> std::io::Result<Vec<u32>> {
    use std::os::unix::io::RawFd;
    let sources: Vec<RawFd> = pins.iter().map(|&(source, _)| source).collect();
    let ceiling = pins
        .iter()
        .map(|&(source, slot)| source.max(slot as RawFd))
        .max()
        .unwrap_or(2);
    let mut staged: Vec<(RawFd, RawFd)> = Vec::with_capacity(pins.len());
    let mut delivered: Vec<u32> = Vec::new();
    for &(source, slot) in pins {
        let target = slot as RawFd;
        // rubash#2599: a source already sitting at its slot stages like
        // every other pin — no CLOEXEC-clear shortcut. The shortcut
        // applied the pin at staging time, but precedence is list order
        // at dup2 time: a lower-precedence pin naming the same slot
        // (an ambient applier copy) still dup2's in phase two and
        // clobbers the slot the shortcut "delivered". Staged, the
        // source==target pin dup2's in its own list position and the
        // later (command) binding wins the slot, as the merged pin
        // list's order promises.
        let temp = stage_pin_source(source, ceiling, pins);
        if temp >= 0 {
            staged.push((temp, target));
        }
    }
    for (temp, target) in staged {
        if !sources.contains(&target)
            && fd_is_anonymous_pipe(target)
            && !fd_is_stdio_pipe_alias(target)
            && !fd_is_pin_source_pipe_alias(target, &sources)
        {
            unsafe { libc::close(temp) };
            continue;
        }
        if unsafe { libc::dup2(temp, target) } >= 0 {
            unsafe { libc::close(temp) };
            delivered.push(target as u32);
        }
    }
    // rubash#3997: device pins run AFTER every descriptor pin — a
    // `<>` entry's read File pin and its FullDevice write pin name
    // the same slot, and GNU's single O_RDWR redir_open result
    // (redir.c:725) is the device open itself, which serves both
    // directions. The child opens the recorded spelling here (an
    // independent open of the device is indistinguishable — it
    // keeps no offset or state), then dup2's it onto the slot under
    // the same anonymous-pipe guard the descriptor pins obey: never
    // clobber std's exec-error channel parked at the target. A
    // failed open or dup2 leaves the slot unbound — the pre-#3997
    // EBADF shape — instead of failing the spawn.
    for device in devices {
        let target = device.slot as RawFd;
        let source = unsafe { libc::open(device.path.as_ptr(), device.open_flags()) };
        if source < 0 {
            continue;
        }
        if !sources.contains(&target)
            && fd_is_anonymous_pipe(target)
            && !fd_is_stdio_pipe_alias(target)
            && !fd_is_pin_source_pipe_alias(target, &sources)
        {
            unsafe { libc::close(source) };
            continue;
        }
        // open(2) answers the lowest free number — it can BE the
        // slot: dup2(same, same) is a no-op success and the source
        // must then stay open (closing it would undo the delivery).
        let landed = source == target || unsafe { libc::dup2(source, target) } >= 0;
        if landed {
            delivered.push(target as u32);
        }
        if source != target {
            unsafe { libc::close(source) };
        }
    }
    Ok(delivered)
}

/// A CLOEXEC staging copy of `source` on a number that no pin targets:
/// above `ceiling` when the descriptor limit has room there. A low
/// `ulimit -n` leaves none (EINVAL); every pin was then dropped and the
/// child saw only the transport carriers, at the carriers' numbers, so
/// any free number that is not a target serves.
#[cfg(unix)]
fn stage_pin_source(
    source: std::os::unix::io::RawFd,
    ceiling: std::os::unix::io::RawFd,
    pins: &[(std::os::unix::io::RawFd, u32)],
) -> std::os::unix::io::RawFd {
    let temp = unsafe { libc::fcntl(source, libc::F_DUPFD_CLOEXEC, ceiling + 1) };
    if temp >= 0 {
        return temp;
    }
    let mut floor = 3;
    loop {
        let temp = unsafe { libc::fcntl(source, libc::F_DUPFD_CLOEXEC, floor) };
        if temp < 0 || !pins.iter().any(|&(_, slot)| slot == temp as u32) {
            return temp;
        }
        unsafe { libc::close(temp) };
        floor = temp + 1;
    }
}

/// rubash#2688: pin the ambient descriptors and retire the spawn
/// transport's carrier duplicates in the same pre_exec closure.
///
/// The delivery stamps every fd-table entry through the
/// `__RUBASH_FD_*` env channel as an inheritable duplicate of the
/// table handle (apply_external_fd_delivery, rubash#180) — the
/// transport a rubash child replays its fd table from (init.rs).
/// The duplicate is a plain `dup` at the lowest free number with
/// CLOEXEC cleared, so std's spawn also inherits it into EVERY
/// child: a foreign child saw the same open file description twice
/// (the slot number from the pin pass, plus the carrier's own
/// number). A carrier whose slot this pin pass installed is spent
/// — the descriptor now sits at its slot number — so close it here,
/// between fork and exec, before any exec can observe it. A carrier
/// whose slot was NOT installed (error-channel guard skip, dup2
/// failure) stays open: it is the rubash-child restore's fallback.
/// A carrier allocated exactly onto another slot's number was
/// already replaced by that slot's dup2, so it is never closed
/// twice. Descriptors 0-2 are never touched: std installs the
/// child's stdio after pre_exec.
#[cfg(unix)]
pub(in crate::executor) fn pin_ambient_fds_and_close_carriers(
    pins: &[(std::os::unix::io::RawFd, u32)],
    devices: &[AmbientDevicePin],
    carriers: &[(std::os::unix::io::RawFd, u32)],
    dead: &[std::os::unix::io::RawFd],
) -> std::io::Result<()> {
    let delivered = pin_ambient_fds_in_child(pins, devices)?;
    for &(dup, slot) in carriers {
        if dup < 3 {
            continue;
        }
        if delivered.contains(&slot) && !delivered.contains(&(dup as u32)) {
            unsafe { libc::close(dup) };
        }
    }
    // Revoked carriers (a {var} close removed their slot's stamps
    // and pins) name nothing any restore can adopt; close them
    // unless the pin pass installed a descriptor at their number.
    for &dup in dead {
        if dup < 3 {
            continue;
        }
        if !delivered.contains(&(dup as u32)) {
            unsafe { libc::close(dup) };
        }
    }
    Ok(())
}

/// Whether `fd` is currently open in this process as an anonymous pipe.
#[cfg(unix)]
// clippy::useless_conversion: the widenings are load-bearing on
// bionic/darwin where the raw types are narrower than u32.
#[allow(clippy::useless_conversion)]
pub(super) fn fd_is_anonymous_pipe(fd: std::os::unix::io::RawFd) -> bool {
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd, &mut stat) } != 0 {
        return false;
    }
    // Widened through u32 like the sibling checks in src/fd/unix.rs:
    // bionic (Android) types the S_IF* constants as u16 while st_mode
    // is u32, so the raw comparison does not compile there.
    (u32::from(stat.st_mode) & u32::from(libc::S_IFMT)) == u32::from(libc::S_IFIFO)
}

/// The (dev, inode) identity of the anonymous pipe `fd` names, if
/// it names one. Both ends of one pipe share the identity, which
/// is what lets the pin guard tell the spawn's own fd arrangement
/// apart from std's exec-error channel (a pipe of its own).
#[cfg(unix)]
// clippy::useless_conversion: see fd_is_anonymous_pipe above.
#[allow(clippy::useless_conversion)]
pub(super) fn pipe_identity(fd: std::os::unix::io::RawFd) -> Option<(u64, u64)> {
    let mut stat: libc::stat = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstat(fd, &mut stat) } != 0 {
        return None;
    }
    // Widened through u32 like fd_is_anonymous_pipe above (bionic).
    if (u32::from(stat.st_mode) & u32::from(libc::S_IFMT)) != u32::from(libc::S_IFIFO) {
        return None;
    }
    // Identity fields are widened to u64: the raw stat field types
    // and the dev_t/ino_t aliases disagree on 32-bit Android (u64
    // fields vs u32 aliases), and only equality is ever tested.
    Some((stat.st_dev as u64, stat.st_ino as u64))
}

/// Whether `fd` is the same anonymous pipe as one of the child's
/// arranged stdio descriptors (0/1/2) — the spawn machinery's stdio
/// leftover at its pre-dup2 number (see pin_ambient_fds_in_child).
/// std's exec-error channel is a separate pipe and never matches
/// a stdio descriptor, so it keeps the pin guard's protection.
#[cfg(unix)]
pub(super) fn fd_is_stdio_pipe_alias(fd: std::os::unix::io::RawFd) -> bool {
    let Some(identity) = pipe_identity(fd) else {
        return false;
    };
    [0, 1, 2]
        .iter()
        .any(|&stdio_fd| pipe_identity(stdio_fd) == Some(identity))
}

/// Whether `fd` is the sibling end of a pipe one of the pin
/// sources names — the occupant is then part of the spawn's own
/// fd arrangement (a carrier the delivery draws from its other
/// end, parked on the target by the parent's fd allocation), not
/// std's exec-error channel, whose pipe matches no source.
#[cfg(unix)]
pub(super) fn fd_is_pin_source_pipe_alias(
    fd: std::os::unix::io::RawFd,
    sources: &[std::os::unix::io::RawFd],
) -> bool {
    let Some(identity) = pipe_identity(fd) else {
        return false;
    };
    sources
        .iter()
        .any(|&source| pipe_identity(source) == Some(identity))
}

/// rubash#3268: the `cd` builtin's verbatim-fallback walk (GNU
/// builtins/cd.def change_to_directory's tail: when the
/// canonicalized chdir fails, cd chdirs the operand VERBATIM —
/// relative to the process cwd inode, which an unlink cannot
/// invalidate; step 9 of the POSIX cd algorithm). Under G-02 the
/// shell process's cwd is not the session's, so the builtin borrows
/// the session's cwd anchor for the walk: openat the operand against
/// the anchor handle with O_DIRECTORY and name the landed directory
/// physically. The two-state gate is the anchor family's own: the
/// session cwd's path must no longer resolve TO THE DIRECTORY THE
/// SESSION SITS IN (the family's identity verdict, below), and the
/// anchor must name exactly that cwd. Answers Some(Ok(path)) with the landed
/// directory's physical path, Some(Err) with the kernel's verdict
/// when the gate held but the walk failed (that verdict is the one
/// GNU's verbatim chdir reports), and None when the gate does not
/// hold — the caller's own probe error then stands.
///
/// Free-standing (over the anchor cell + a cwd snapshot) so the cd
/// call sites can lend it alongside the disjoint &mut borrows of the
/// session's env table and cwd slot that execute_with_io takes.
#[cfg(unix)]
pub(in crate::executor) fn cd_target_via_cwd_anchor(
    anchor: &std::cell::RefCell<Option<crate::shell::state::CwdAnchor>>,
    cwd: &std::path::Path,
    operand: &std::path::Path,
) -> Option<std::io::Result<std::path::PathBuf>> {
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::io::AsRawFd;
    let (anchor_fd, anchor_path, anchor_identity) = {
        let anchor = anchor.borrow();
        let anchor = anchor.as_ref()?;
        if anchor.path != cwd {
            return None;
        }
        // The identity the path must still name for the gate to stay
        // closed: the anchor handle's own (dev, ino).
        let identity = anchor
            .dir
            .metadata()
            .ok()
            .map(|meta| (meta.dev(), meta.ino()));
        (anchor.dir.as_raw_fd(), anchor.path.clone(), identity)
    };
    // The gate is the family's identity verdict — rubash#3275's
    // session_cwd_path_resolves, applied to this free-standing form
    // over the anchor cell (no &self to ask): the path must no
    // longer resolve to the very directory the session sits in. A
    // directory deleted and RECREATED at the same spelling is a
    // ghost: its metadata succeeds but the identity differs, and
    // the walk below must still run against the anchor's inode.
    // When the anchor's own identity is unreadable there is nothing
    // to compare against, so the verdict falls back to the plain
    // resolvability check — the same fallback the identity verdict
    // itself takes when no anchor names the cwd.
    let path_resolves = match anchor_identity {
        Some((dev, ino)) => std::fs::metadata(cwd)
            .is_ok_and(|meta| meta.is_dir() && meta.dev() == dev && meta.ino() == ino),
        None => std::fs::metadata(cwd).is_ok_and(|meta| meta.is_dir()),
    };
    if path_resolves {
        return None;
    }
    let operand = if operand.as_os_str().is_empty() {
        std::path::Path::new(".")
    } else {
        operand
    };
    let c_operand =
        std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(operand.as_os_str())).ok()?;
    // SAFETY: anchor_fd is the anchor's open directory handle; the
    // Arc<File> in ShellState keeps it alive for the whole call.
    let fd = unsafe {
        libc::openat(
            anchor_fd,
            c_operand.as_ptr(),
            libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC,
        )
    };
    if fd < 0 {
        return Some(Err(std::io::Error::last_os_error()));
    }
    // The landed directory's physical name: the /proc magic link
    // names it (with a " (deleted)" suffix when the landed directory
    // is itself the unlinked one — its path spelling is still the
    // session's name for it). Where the magic link cannot be read
    // (no /proc), fold the operand onto the anchor's recorded path
    // textually: a deleted directory holds no live names below it,
    // so the only walks that can land are `.`/`..` chains and names
    // in the surviving parent — exactly what the fold computes.
    let landed = match std::fs::read_link(format!("/proc/self/fd/{fd}")) {
        Ok(path) => {
            let text = path.to_string_lossy();
            match text.strip_suffix(" (deleted)") {
                Some(stripped) => std::path::PathBuf::from(stripped),
                None => path,
            }
        }
        Err(_) => fold_anchor_operand(&anchor_path, operand),
    };
    // SAFETY: fd came from the openat above and is closed nowhere else.
    unsafe {
        libc::close(fd);
    }
    Some(Ok(landed))
}

/// Textual `anchor_path + operand` fold for cd_target_via_cwd_anchor's
/// no-/proc fallback: `.` components drop, `..` pops one component,
/// plain names push. The operand is relative (the caller gates it).
#[cfg(unix)]
pub(super) fn fold_anchor_operand(
    anchor_path: &std::path::Path,
    operand: &std::path::Path,
) -> std::path::PathBuf {
    use std::path::Component;
    let mut out = anchor_path.to_path_buf();
    for component in operand.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(name) => out.push(name),
            Component::RootDir => out = std::path::PathBuf::from("/"),
            Component::Prefix(_) => {}
        }
    }
    out
}

/// rubash#3268 (d): the root one emulated-cp operand resolved to,
/// exactly once, at the external_cp entry (Executor::cp_operand_root
/// is the resolver). The copy engine walks CpNodes under a root; the
/// root is the ONLY place the session-cwd question is asked, so the
/// engine below a root never re-derives it. Plain is the pre-face
/// world — the joined path string, opened exactly as before. At
/// (unix only) is the anchor-relative root the two-state gate
/// produced: the operand's walk starts at the cwd anchor's inode
/// and the kernel resolves the relative spelling from there,
/// `..` included — the same walk GNU's forked cp child performs
/// from the inherited cwd inode, and the only form in which a
/// create aimed INTO the dead directory still fails (the kernel
/// refuses it there, as it does for GNU) while an escape to the
/// parent succeeds. Textual normalization of the operand was
/// measured and rejected for this face (design §6.2): the
/// root-itself operand (`.`) has no live spelling at all, a
/// recreated spelling names the ghost directory instead of the
/// session's inode, and /proc/self/fd readlink does not exist on
/// every supported target.
#[derive(Clone)]
pub(in crate::executor) enum CpRoot {
    Plain(std::path::PathBuf),
    #[cfg(unix)]
    At {
        /// The cwd anchor's open directory handle, cloned at
        /// resolution time so the engine's run holds the inode
        /// open independently of the session's later moves.
        dir: std::sync::Arc<std::fs::File>,
        /// The operand itself, relative to the anchor. (The empty
        /// operand never takes this form — cp_operand_root keeps it
        /// a Plain empty root; niubash#1243.)
        rel: std::path::PathBuf,
        /// The joined spelling session_path produced for this
        /// operand — diagnostics only. An At root has no honest
        /// openable path; the spelling is what the session would
        /// have printed for the operand, and nothing opens it.
        spelling: std::path::PathBuf,
    },
}
