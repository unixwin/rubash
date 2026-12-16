use super::*;
use std::path::Path;


/// rubash#2272: the command's own pre_exec pin list. On Unix the
/// pins carry raw fds; on other platforms the list stays empty (the
/// env channel alone delivers there) but the fd_var delivery arms
/// still record into it uniformly.
#[cfg(unix)]
pub(super) type FdPinVec = Vec<(std::os::unix::io::RawFd, u32)>;
#[cfg(not(unix))]
pub(super) type FdPinVec = Vec<(i32, u32)>;

/// rubash#3997: one symbolic device endpoint the ambient fd>=3
/// delivery must materialize for a spawn — `FdWriteEndpoint::
/// FullDevice` carries no handle the pin pass can dup2, so the
/// child opens the device itself between fork and exec. GNU's
/// image inherits the descriptor redir_open produced (redir.c:725
/// redir_open; the special-name list does not include /dev/full),
/// and an independent open of the device is indistinguishable —
/// it keeps no offset or state (the open_spawn_full_device /
/// exec_spawn_table_binding precedent, rubash#3985).
#[cfg(unix)]
#[derive(Clone)]
pub(in crate::executor) struct AmbientDevicePin {
    /// NUL-terminated device spelling for the child's open(2).
    pub(super) path: &'static std::ffi::CStr,
    /// The entry's read arm is bound too (`<>`): open O_RDWR so the
    /// delivered description serves both directions, like GNU's one
    /// redir_open result; a write-only bind opens O_WRONLY.
    pub(super) readable: bool,
    pub(super) slot: u32,
}

#[cfg(unix)]
impl AmbientDevicePin {
    /// The `FdWriteEndpoint::FullDevice` materialization — the
    /// canonical /dev/full spelling, the same literal the fd ledger
    /// records (record_output_fd_ledger) and the exec spawn walk
    /// opens (exec_spawn_table_binding).
    pub(in crate::executor) fn full_device(readable: bool, slot: u32) -> Self {
        /// SAFETY: the byte string is NUL-terminated with no
        /// interior NUL.
        const PATH: &std::ffi::CStr = c"/dev/full";
        Self {
            path: PATH,
            readable,
            slot,
        }
    }

    pub(super) fn open_flags(&self) -> libc::c_int {
        if self.readable {
            libc::O_RDWR
        } else {
            libc::O_WRONLY
        }
    }
}

/// rubash#3997: the ambient fd>=3 delivery one spawn computed —
/// descriptor pins (sources already open in the parent) plus device
/// pins the child opens itself (symbolic endpoints carry no handle).
#[cfg(unix)]
#[derive(Default)]
pub(in crate::executor) struct AmbientFdPins {
    pub(in crate::executor) pins: Vec<(std::os::unix::io::RawFd, u32)>,
    pub(in crate::executor) devices: Vec<AmbientDevicePin>,
    /// Parent-side CLOEXEC duplicates of symbolic stdio backing descriptors.
    /// A pin cannot source fd 0/1/2 directly: std arranges the child's stdio
    /// before pre_exec runs, so the number may already name the child's wired
    /// stdio rather than the shell descriptor the endpoint copied. The caller
    /// closes these duplicates once the spawn resolves.
    pub(in crate::executor) backing_dups: Vec<crate::fd::HANDLE>,
}

#[cfg(unix)]
impl AmbientFdPins {
    pub(in crate::executor) fn is_empty(&self) -> bool {
        self.pins.is_empty() && self.devices.is_empty()
    }

    pub(super) fn push_standard_backing_pin(&mut self, handle: crate::fd::HANDLE, slot: u32) {
        // F_DUPFD_CLOEXEC: the duplicate is visible in the forked child's
        // pre_exec pass but cannot leak past exec at its transport number.
        // Keep it at or above the shell-fd base so the transport number does
        // not resurrect a low user slot in the child before the pin pass runs.
        let dup = unsafe { libc::fcntl(handle, libc::F_DUPFD_CLOEXEC, 10) };
        let source = if dup >= 0 {
            self.backing_dups.push(dup);
            dup
        } else {
            handle
        };
        let pin = (source, slot);
        if !self.pins.contains(&pin) {
            self.pins.push(pin);
        }
    }
}

/// rubash#3311: the unix pre_exec pin registration one fd delivery
/// computed (collect_external_fd_delivery): the ambient + own pins in
/// precedence order, the carrier duplicates the pin pass retires,
/// and the revoked carriers. Plain data, so a spawn face that builds
/// its Command elsewhere (the exec builtin) can replay it. Empty on
/// other platforms — the env channel alone delivers there.
#[derive(Clone, Default)]
pub(crate) struct FdPinPlan {
    #[cfg(unix)]
    pub(super) pins: Vec<(std::os::unix::io::RawFd, u32)>,
    #[cfg(unix)]
    pub(super) devices: Vec<AmbientDevicePin>,
    #[cfg(unix)]
    pub(super) carriers: Vec<(std::os::unix::io::RawFd, u32)>,
    #[cfg(unix)]
    pub(super) dead: Vec<std::os::unix::io::RawFd>,
}

impl FdPinPlan {
    /// Register the pin pass on `process` (one pre_exec closure;
    /// nothing when the plan has no work at all — the pre-#3311
    /// shape). rubash#3997 (captain graft): a plan whose only
    /// content is revoked carriers still has work — when the
    /// command closes the only stamped slot, pins and devices are
    /// both empty, but the dead carrier is an inheritable
    /// duplicate that std's spawn would otherwise hand to the
    /// child at the carrier's own number (captain probe: `exec
    /// 3>/dev/full` + `witness 3>&-` delivered /dev/full at fd
    /// 10, where GNU delivers nothing; the rubash#2688 retirement
    /// in pin_ambient_fds_and_close_carriers already closes dead
    /// carriers unconditionally once the closure runs).
    pub(crate) fn register(&self, process: &mut Command) {
        #[cfg(unix)]
        if !self.pins.is_empty() || !self.devices.is_empty() || !self.dead.is_empty() {
            use std::os::unix::process::CommandExt;
            let pins = self.pins.clone();
            let devices = self.devices.clone();
            let carriers = self.carriers.clone();
            let dead = self.dead.clone();
            // SAFETY: the closure runs only in the forked child before
            // exec and only dup2/closes raw descriptors and opens the
            // recorded device spellings.
            unsafe {
                process.pre_exec(move || {
                    pin_ambient_fds_and_close_carriers(&pins, &devices, &carriers, &dead)
                });
            }
        }
        #[cfg(not(unix))]
        let _ = process;
    }
}

/// rubash#3311: one collected fd delivery — the parent-side
/// inheritable duplicates the caller closes once its spawn resolves,
/// plus the pin plan to register on the child Command.
pub(in crate::executor) struct ExternalFdDelivery {
    pub(in crate::executor) parent_side_dups: Vec<crate::fd::HANDLE>,
    pub(in crate::executor) pins: FdPinPlan,
}

/// rubash#3286: how an exec spawn stamps the child's cwd. The exec
/// faces build their Command inside builtins/exec.rs
/// (external_exec_process), outside the Executor's stamp_spawn_cwd
/// reach, so the stamp decision rides ChildFdSetup as data and the
/// builder replays it. Mirrors stamp_spawn_cwd's three outcomes:
/// `Path` is `current_dir(cwd)`; `AnchorFd` is the pre_exec fchdir
/// onto the session anchor (the child is born in the dead inode,
/// exactly what GNU's inherited cwd is); `Unstamped` leaves the
/// child on the process cwd — stamp_spawn_cwd's documented fallback
/// for a dead cwd no anchor names, strictly better than a
/// guaranteed-ENOENT `current_dir` on the dead spelling.
#[derive(Clone, Copy, Default)]
pub(crate) enum ChildCwdStamp {
    #[default]
    Path,
    /// The session anchor's raw fd. Only ever constructed on Unix
    /// (Executor::spawn_cwd_stamp gates it); replayed as a pre_exec
    /// fchdir by external_exec_process.
    // Unix-only producer: Executor::spawn_cwd_stamp anchors a dead cwd.
    #[cfg_attr(not(unix), allow(dead_code))]
    AnchorFd(i32),
    Unstamped,
}

/// rubash#3311/#3313: the child-side descriptor setup the exec
/// builtin's spawn replays onto the Command it builds
/// (builtins/exec.rs external_exec_process). GNU exec_builtin
/// (builtins/exec.def:231) hands shell_execve the shell's OWN
/// descriptor table exactly as do_redirections (redir.c:237) left it
/// — every fd >= 3 the command or an earlier `exec N>f` bound, and a
/// closed slot stays closed (redir.c:1239 r_close_this). `env` is the
/// `__RUBASH_FD_*` transport the shared delivery stamps (rubash
/// children replay it at startup, init.rs); `pins` is that delivery's
/// unix pin plan; `close_fds` are std slots the image must start with
/// closed (inherit + pre_exec close: a null device would read EOF or
/// absorb writes the GNU image sees fail EBADF). `cwd_stamp` is the
/// rubash#3286 cwd decision external_exec_process replays instead of
/// its unconditional `current_dir(cwd)`.
#[derive(Clone, Default)]
pub(crate) struct ChildFdSetup {
    pub(super) env: Vec<(std::ffi::OsString, Option<std::ffi::OsString>)>,
    pub(super) pins: FdPinPlan,
    // Unix-only consumer: ChildFdSetup::apply closes these in pre_exec.
    #[cfg_attr(not(unix), allow(dead_code))]
    pub(super) close_fds: Vec<u32>,
    pub(super) cwd_stamp: ChildCwdStamp,
}

impl ChildFdSetup {
    pub(in crate::executor) fn new(
        env: Vec<(std::ffi::OsString, Option<std::ffi::OsString>)>,
        pins: FdPinPlan,
        close_fds: Vec<u32>,
        cwd_stamp: ChildCwdStamp,
    ) -> Self {
        Self {
            env,
            pins,
            close_fds,
            cwd_stamp,
        }
    }

    /// The cwd stamp the exec spawn replays (see ChildCwdStamp).
    pub(crate) fn cwd_stamp(&self) -> ChildCwdStamp {
        self.cwd_stamp
    }

    /// Replay the setup onto a fully composed child Command (after
    /// its env_clear / exported-environment pass, so the transport
    /// keys survive `exec -c` like the descriptors themselves do).
    pub(crate) fn apply(&self, process: &mut Command) {
        for (key, value) in &self.env {
            match value {
                Some(value) => {
                    process.env(key, value);
                }
                None => {
                    process.env_remove(key);
                }
            }
        }
        self.pins.register(process);
        #[cfg(unix)]
        if !self.close_fds.is_empty() {
            use std::os::unix::process::CommandExt;
            let fds: Vec<std::os::unix::io::RawFd> = self
                .close_fds
                .iter()
                .map(|fd| *fd as std::os::unix::io::RawFd)
                .collect();
            // SAFETY: runs in the forked child before exec; close(2)
            // only. std arranges the child's stdio first, so the close
            // lands on the arranged slot.
            unsafe {
                process.pre_exec(move || {
                    for fd in &fds {
                        libc::close(*fd);
                    }
                    Ok(())
                });
            }
        }
    }
}

/// rubash#2278: the binding a numbered dup entry delivered to its
/// slot, when that binding is not a FileFd the walk's walk_opened
/// map can hold — recorded so a LATER dup entry in the same list
/// sourcing that slot resolves to the same binding (GNU's single
/// ordered walk, redir.c:237 do_redirections, where every dup2
/// reads the descriptor as bound at its own position).
#[derive(Clone, Copy)]
pub(super) enum NumberedDupBinding {
    /// The child's own wired stdio slot carries the binding: the
    /// dup's source slot is not rebound by any later entry of the
    /// list, so the wired slot the spawn arranged IS the binding
    /// the dup saw at its position (the #2277 step-5 shape).
    // Unix-only consumer: numbered dup delivery pins this child slot.
    #[cfg_attr(not(unix), allow(dead_code))]
    ChildSlot(u32),
    /// A parent-side handle captured at the dup's position: a
    /// later entry rebinds the source slot, so the at-position
    /// binding is the captured one even though the child's wired
    /// slot will hold the later binding. On the simple-command
    /// face the handle duplicates the shell's ambient stdio
    /// descriptor; on the pipeline stage face it can instead be
    /// the stage's stdin channel carrier (see StageStdioContext).
    // Unix-only consumer: numbered dup delivery pins this captured handle.
    #[cfg_attr(not(unix), allow(dead_code))]
    Handle(crate::fd::HANDLE),
}

/// rubash#2293: the pipeline stage face's stdio context for the
/// shared fd delivery. GNU binds every pipeline element's fds
/// 0/1/2 to the inter-element pipes BEFORE the element's own
/// do_redirections walk runs (execute_cmd.c:2620
/// execute_pipeline), so a numbered dup of a stdio slot copies
/// the descriptor as bound at the dup's position — for a stage
/// that is the stage channel (the payload feeding fd 0, the
/// capture pipes on fds 1/2), never the shell's ambient
/// descriptor and never the binding a later list entry installs.
/// The stage spawner knows those channels; the simple-command
/// face passes None (its child's wired stdio is exactly what the
/// existing dup arms model).
pub(in crate::executor) struct StageStdioContext {
    /// Raw handle of the carrier read end holding the stage's
    /// stdin payload, when the spawner materialized one: fd 0's
    /// at-position binding for a dup that precedes the entry
    /// rebinding fd 0 (the stdin face wires the WINNER into the
    /// child's fd 0, so the payload channel exists only as this
    /// carrier). None when the stage's fd 0 is the live inherited
    /// descriptor — the ambient capture already names it.
    pub stdin_channel: Option<crate::fd::HANDLE>,
    /// Carrier write ends for numbered OUTPUT dups of fds 1/2 whose
    /// source slot a later list entry rebinds, as (dup target fd,
    /// source fd, write-end handle). The child shares ONE capture
    /// pipe per stdio slot, and the routing walk places that capture
    /// whole at the source slot's FINAL target — a dup pinned onto
    /// the wired slot would land its bytes there too, not on the
    /// stage channel the dup copied at its position. The spawner
    /// therefore wires such a dup onto its own carrier pipe; the
    /// drained payload is placed at the dup's own resolved target
    /// by route_pipeline_stage_streams.
    pub dup_channels: Vec<(u32, u32, crate::fd::HANDLE)>,
}

/// rubash#2281: apply one recorded {var} pending close during the
/// delivery walk (see apply_external_fd_delivery): perform the close
/// in the table (Executor::apply_fd_var_pending_close) and revoke
/// anything already delivered for that slot - the ambient env
/// stamps, a command pin, and the walk's own binding records - so
/// the child does not inherit the slot and a later entry can no
/// longer source it. The parent-side duplicate handles stay in the
/// caller's list and are closed after the spawn, as before: with
/// the env keys gone the child never learns them.
///
/// rubash#2688: the slot's carrier duplicates move to the dead
/// list (see the body) — with the stamps gone no restore can name
/// them, so the pre_exec close pass retires them outright.
#[allow(clippy::too_many_arguments)]
pub(super) fn apply_pending_close_at(
    executor: &mut Executor,
    process: &mut Command,
    command_fd_pins: &mut FdPinVec,
    walk_opened: &mut std::collections::HashMap<
        u32,
        std::rc::Rc<crate::executor::fd_table::FileFd>,
    >,
    numbered_dup_bindings: &mut std::collections::HashMap<u32, NumberedDupBinding>,
    fd_carriers: &mut Vec<(crate::fd::HANDLE, u32)>,
    dead_carriers: &mut Vec<crate::fd::HANDLE>,
    fd: u32,
) {
    executor.apply_fd_var_pending_close(fd);
    for key in [
        format!("__RUBASH_FD_HANDLE_{fd}"),
        format!("__RUBASH_FD_PATH_{fd}"),
        format!("__RUBASH_FD_WHANDLE_{fd}"),
        format!("__RUBASH_FD_WPATH_{fd}"),
    ] {
        process.env_remove(key);
    }
    command_fd_pins.retain(|&(_, target)| target != fd);
    // rubash#2688: the revoked slot's carrier duplicates are spent —
    // their env stamps are gone above, so no child restore can name
    // them; leaving them open would leak the closed slot's file into
    // the child at the carrier's own number. Move them to the dead
    // list the pre_exec close pass retires unconditionally.
    let (revoked, kept): (Vec<_>, Vec<_>) =
        fd_carriers.drain(..).partition(|&(_, slot)| slot == fd);
    *fd_carriers = kept;
    dead_carriers.extend(revoked.into_iter().map(|(dup, _)| dup));
    walk_opened.remove(&fd);
    numbered_dup_bindings.remove(&fd);
}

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
        let temp = unsafe { libc::fcntl(source, libc::F_DUPFD_CLOEXEC, ceiling + 1) };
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
