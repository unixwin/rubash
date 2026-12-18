use super::*;
use std::hash::BuildHasher;
use std::path::Path;

/// rubash#2272: the command's own pre_exec pin list. On Unix the
/// pins carry raw fds; on other platforms the list stays empty (the
/// env channel alone delivers there) but the fd_var delivery arms
/// still record into it uniformly.
#[cfg(unix)]
type FdPinVec = Vec<(std::os::unix::io::RawFd, u32)>;
#[cfg(not(unix))]
type FdPinVec = Vec<(i32, u32)>;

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
    path: &'static std::ffi::CStr,
    /// The entry's read arm is bound too (`<>`): open O_RDWR so the
    /// delivered description serves both directions, like GNU's one
    /// redir_open result; a write-only bind opens O_WRONLY.
    readable: bool,
    slot: u32,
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

    fn open_flags(&self) -> libc::c_int {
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

    fn push_standard_backing_pin(&mut self, handle: crate::fd::HANDLE, slot: u32) {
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
    pins: Vec<(std::os::unix::io::RawFd, u32)>,
    #[cfg(unix)]
    devices: Vec<AmbientDevicePin>,
    #[cfg(unix)]
    carriers: Vec<(std::os::unix::io::RawFd, u32)>,
    #[cfg(unix)]
    dead: Vec<std::os::unix::io::RawFd>,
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
    env: Vec<(std::ffi::OsString, Option<std::ffi::OsString>)>,
    pins: FdPinPlan,
    // Unix-only consumer: ChildFdSetup::apply closes these in pre_exec.
    #[cfg_attr(not(unix), allow(dead_code))]
    close_fds: Vec<u32>,
    cwd_stamp: ChildCwdStamp,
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
enum NumberedDupBinding {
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
fn apply_pending_close_at(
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
fn fd_is_anonymous_pipe(fd: std::os::unix::io::RawFd) -> bool {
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
fn pipe_identity(fd: std::os::unix::io::RawFd) -> Option<(u64, u64)> {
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
fn fd_is_stdio_pipe_alias(fd: std::os::unix::io::RawFd) -> bool {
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
fn fd_is_pin_source_pipe_alias(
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
fn fold_anchor_operand(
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

impl Executor {
    /// The simple-command execution lookup. Under a `command -p`
    /// re-dispatch (standard_path_scope set) the lookup walks the
    /// standard path — by substituting PATH in a throwaway copy of the
    /// env map, never in the shell's own variables (rubash#1047) —
    /// and skips the hash table entirely (rubash#1648; GNU
    /// findcmd.c:364: CMDSRCH_STDPATH never consults hashed_filenames).
    pub(in crate::executor) fn find_scoped_user_command(
        &self,
        name: &str,
    ) -> Option<std::path::PathBuf> {
        match &self.standard_path_scope {
            Some(standard) => {
                let mut env_vars = self.shell_state.env_vars.clone();
                env_vars.insert("PATH".to_string(), standard.clone());
                find_user_command_without_hash(name, &env_vars)
            }
            None => find_user_command(name, &self.shell_state.env_vars),
        }
    }

    /// rubash#2317: the recorded name for the same scoped lookup as
    /// find_scoped_user_command — the as-written PATH-element join
    /// (findcmd.c:623 via find_in_path_element's sh_makepath), under the
    /// identical standard-path scoping. Used for the reader-name seeding
    /// (BASH_SOURCE / $0 / diagnostics), never for the spawn itself.
    pub(in crate::executor) fn find_scoped_user_command_as_written(
        &self,
        name: &str,
    ) -> Option<String> {
        match &self.standard_path_scope {
            Some(standard) => {
                let mut env_vars = self.shell_state.env_vars.clone();
                env_vars.insert("PATH".to_string(), standard.clone());
                crate::executor::path::find_user_command_as_written(name, &env_vars)
            }
            None => crate::executor::path::find_user_command_as_written(
                name,
                &self.shell_state.env_vars,
            ),
        }
    }

    /// rubash#2475: env's own diagnostics obey the command's
    /// redirections like every other builtin's stderr — they flush
    /// through the buffered builtin router, not the fd-table default
    /// write (see the print branch in execute_env_command for the
    /// disease: a plain command's `2>` target never lands in the fd
    /// table, so the diagnostic escaped to the terminal).
    fn write_env_command_stderr(
        &mut self,
        cmd: &CommandNode,
        output: &[u8],
    ) -> Result<(), ExecuteError> {
        self.write_buffered_builtin_output(cmd, &[], output)
    }

    pub(in crate::executor) fn execute_env_command(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<(), ExecuteError> {
        // cmd.words are already expanded by expand_command_words before
        // dispatch (execute_cmd.c do_word_expansion). Re-expanding here ran
        // literal `$(...)` text a second time: `env 'X=$(id >/dev/tty)'`
        // executed the substitution and reported the redirect failure on the
        // caller's stderr (exportfunc.tests line 68).
        let args = cmd.words[1..].to_vec();
        let Some(config) = self.parse_env_command_args(cmd, args)? else {
            return Ok(());
        };
        let Some(env_vars) = self.materialize_env_command_environment(cmd, &config)? else {
            return Ok(());
        };
        // Lookup view of the composed environment for the consumers
        // that take a name->value map (program resolution, argv0
        // detection, chdir translation); composition ORDER lives only
        // in env_vars itself.
        let env_map: HashMap<String, String> = env_vars.iter().cloned().collect();

        if config.command.is_empty() {
            let mut output = Vec::new();
            // Composition order is the output order (rubash#1806): GNU
            // env prints the environment array it was exec'd with,
            // which maybe_make_export_env built temporary-block first
            // and `_` last — no sorting anywhere in the chain.
            for (key, value) in &env_vars {
                output.extend_from_slice(key.as_bytes());
                output.push(b'=');
                // GNU coreutils env writes each exported value cell's raw
                // bytes (variables.c:4850 make_env_array_from_var_list
                // copies the cell verbatim via mk_env_string).
                // Stored values carry raw bytes as U+E000 marker pairs
                // (markers.rs Storage boundary); decode to the real bytes
                // at this output boundary so `x=$(printf '\377'); export
                // x; env` prints the byte, not the pair (matching the
                // WSL GNU baseline ff for `env | grep '^x='`).
                output.extend_from_slice(
                    &crate::executor::substitution_metadata::decode_raw_byte_markers(
                        value.as_bytes(),
                    ),
                );
                output.push(if config.null_terminated { b'\0' } else { b'\n' });
            }
            // rubash#2475: env executes in-process, so the environment
            // it prints obeys the command's redirections like every
            // other builtin's output — flush through the buffered
            // builtin router (the do_redirections model,
            // execute_cmd.c:5606). The fd-table default write only
            // ever sees pipeline/capture/exec bindings; a plain
            // command's `>` target never lands there, so the dump
            // escaped to the process stdout and the redirect file was
            // never even created (`env >/dev/null` printed in full).
            self.write_buffered_builtin_output(cmd, &output, &[])?;
            // sh_chkwrite folding (the rubash#1496 pattern): a failed
            // flush fails the command instead of being erased by the
            // nominal success status.
            self.exit_code = if self.take_builtin_write_failed() {
                1
            } else {
                0
            };
            return Ok(());
        }

        if config.null_terminated {
            self.write_env_command_stderr(cmd, b"env: cannot specify --null (-0) with command\n")?;
            self.exit_code = 125;
            return Ok(());
        }

        // rubash#2046 B2: GNU env hands the composed environment to
        // execvp, and execvp with PATH ABSENT from that environment
        // searches its default path (glibc confstr _CS_PATH) instead of
        // failing — `env -u PATH printenv PATH` runs /usr/bin/printenv
        // and reports its rc 1, not env's 127. Mirror that one shape:
        // resolve against the standard path (path::standard_path, the
        // same confstr port `command -p` uses) whenever the composed
        // environment carries no PATH at all. A set-but-empty PATH is
        // a different shape and keeps the plain lookup — the ruling's
        // scope is the unset form only.
        let mut stdpath_lookup;
        let resolution_env = if crate::executor::path::path_is_unset(&env_map) {
            stdpath_lookup = env_map.clone();
            stdpath_lookup.insert("PATH".to_string(), standard_path(&env_map));
            &stdpath_lookup
        } else {
            &env_map
        };
        let program = find_user_command(&config.command[0], resolution_env);
        let Some(program) = program else {
            let mut stderr = Vec::new();
            writeln!(
                &mut stderr,
                "env: failed to run command '{}': No such file or directory",
                config.command[0]
            )?;
            self.write_env_command_stderr(cmd, &stderr)?;
            self.exit_code = 127;
            return Ok(());
        };

        let (dev_args, dev_ops) = self.materialize_dev_fd_operands(
            &config.command[1..],
            crate::executor::dev_fd_operands::DevOperandStdin::FdTable,
            crate::executor::dev_fd_operands::DevOperandStdout::FdTable,
            Some(program.as_path()),
        );
        // rubash#1905: synthetic /proc operands become spawn-time
        // snapshot files for a child without its own /proc layer; the
        // record lives until spawn_external_process has waited the
        // child out (function scope end).
        let (proc_args, _proc_ops) = crate::executor::proc_operands::materialize_proc_operands(
            &dev_args,
            Some(&config.command[0]),
            Some(program.as_path()),
            &env_map,
        );
        // rubash#2442: GNU env hands its command to execvp, whose
        // execve filename is the same search join this resolution
        // produced (the typed word itself for a slash name) — derive
        // it through the shared funnel. An `env -C DIR` child is
        // born in DIR rather than the session cwd this resolution
        // ran against, so a relative join would resolve against the
        // wrong directory there; the anchored program stands for
        // that shape.
        let exec_name = if config.chdir.is_none() {
            crate::executor::path::spawn_exec_name(&config.command[0], &program, resolution_env)
        } else {
            None
        };
        let (mut process, used_shell) = external_command_for_named_program_with_exec_name(
            &program,
            Some(&config.command[0]),
            &proc_args,
            &env_map,
            env_map
                .get("BASH_ARGV0")
                .is_some_and(|value| !value.is_empty()),
            exec_name.as_deref(),
        );
        // GNU env (coreutils) runs the command through execvp under the
        // name as typed, so the child's argv[0] is the bare word, not
        // the PATH-resolved path Command::new carries (rubash#1276:
        // a GNU grandchild's diagnostics were prefixed with the full
        // resolved path when the parent shell was niu). Shell-wrapped
        // children pick their own argv[0] (the script name).
        #[cfg(unix)]
        if !used_shell {
            use std::os::unix::process::CommandExt;
            process.arg0(&config.command[0]);
        }
        // G-02: children are born in the session cwd; the `env -C`
        // override below replaces it for its own child.
        self.stamp_spawn_cwd(&mut process);
        apply_env_command_environment(
            &mut process,
            &program,
            &env_vars,
            !config.ignore_environment,
        );
        if let Some(chdir) = &config.chdir {
            let directory = shell_path_to_windows(chdir, &env_map);
            if !directory.is_dir() {
                self.write_env_command_stderr(cmd, b"env: cannot change directory\n")?;
                self.exit_code = 125;
                return Ok(());
            }
            // rubash#4471: the env -C stamp crosses the same
            // CreateProcessW lpCurrentDirectory boundary as the session
            // cwd stamp — a deep -C directory takes the shallow alias.
            process.current_dir(spawn_cwd_for_command(&directory));
        }
        // rubash#3875: the env leg runs the same preflight gate as
        // the plain external path — without it the leg's spawn
        // re-opened every redirect target by path after the setup
        // walks had opened them once (the probe-then-bind residual
        // of rubash#3828 on the env funnel, which the simple-command
        // gate skips for EnvCommand). The gate's diagnostic and
        // status are already placed when it fails.
        let (redirect_failed, mut preopened) =
            self.command_output_redirect_fails_with_preopened(cmd)?;
        if redirect_failed {
            return Ok(());
        }
        self.apply_external_redirects(cmd, &mut process, Some(&mut preopened))?;
        // rubash#1832: the environment was composed to finality by
        // the env emulation above — the seam must not stamp SHLVL
        // over it (env_composed_final). rubash#4629: under `-i` the
        // composition EMPTIED the child environment first (GNU env
        // execve's with exactly the -i command-line assignments), so
        // the fd-carrier stamps must not ride it either (env_cleared).
        self.spawn_external_process(
            cmd,
            &program,
            process,
            used_shell,
            dev_ops,
            true,
            config.ignore_environment,
            Some(&mut preopened),
        )
    }

    fn parse_env_command_args(
        &mut self,
        cmd: &CommandNode,
        args: Vec<String>,
    ) -> Result<Option<EnvCommandConfig>, ExecuteError> {
        let mut config = EnvCommandConfig::default();
        let mut args = args;
        let mut index = 0usize;
        let mut command_started = false;

        while index < args.len() {
            let arg = args[index].clone();
            index += 1;
            if command_started {
                config.command.push(arg);
                continue;
            }

            if arg == "--" {
                command_started = true;
                continue;
            }
            if arg == "-" || arg == "-i" || arg == "--ignore-environment" {
                config.ignore_environment = true;
                continue;
            }
            if arg == "-0" || arg == "--null" {
                config.null_terminated = true;
                continue;
            }
            if arg == "-v" || arg == "--debug" {
                config.debug = true;
                continue;
            }

            if let Some(parsed) =
                self.parse_env_short_option_cluster(cmd, &arg, &args, &mut index, &mut config)?
            {
                let Some(split) = parsed else {
                    return Ok(None);
                };
                args.splice(index..index, split);
                continue;
            }

            if let Some(value) = long_option_value(&arg, "--unset=") {
                config.unset_names.push(value);
                continue;
            }
            if arg == "-u" || arg == "--unset" {
                let Some(value) = args.get(index).cloned() else {
                    self.write_env_command_stderr(
                        cmd,
                        b"env: option --unset requires an argument\n",
                    )?;
                    self.exit_code = 125;
                    return Ok(None);
                };
                index += 1;
                config.unset_names.push(value);
                continue;
            }

            if let Some(value) = long_option_value(&arg, "--chdir=") {
                config.chdir = Some(value);
                continue;
            }
            if arg == "-C" || arg == "--chdir" {
                let Some(value) = args.get(index).cloned() else {
                    self.write_env_command_stderr(
                        cmd,
                        b"env: option --chdir requires an argument\n",
                    )?;
                    self.exit_code = 125;
                    return Ok(None);
                };
                index += 1;
                config.chdir = Some(value);
                continue;
            }

            if let Some(value) = long_option_value(&arg, "--file=") {
                config.file = Some(value);
                continue;
            }
            if arg == "-f" || arg == "--file" {
                let Some(value) = args.get(index).cloned() else {
                    self.write_env_command_stderr(
                        cmd,
                        b"env: option --file requires an argument\n",
                    )?;
                    self.exit_code = 125;
                    return Ok(None);
                };
                index += 1;
                config.file = Some(value);
                continue;
            }

            if let Some(value) = long_option_value(&arg, "--argv0=") {
                config.argv0 = Some(value);
                continue;
            }
            if arg == "-a" || arg == "--argv0" {
                let Some(value) = args.get(index).cloned() else {
                    self.write_env_command_stderr(
                        cmd,
                        b"env: option --argv0 requires an argument\n",
                    )?;
                    self.exit_code = 125;
                    return Ok(None);
                };
                index += 1;
                config.argv0 = Some(value);
                continue;
            }

            if let Some(value) = long_option_value(&arg, "--split-string=") {
                let split = crate::executor::alias_helpers::split_shell_words(&value);
                args.splice(index..index, split);
                continue;
            }
            if arg == "-S" || arg == "--split-string" {
                let Some(value) = args.get(index).cloned() else {
                    self.write_env_command_stderr(
                        cmd,
                        b"env: option --split-string requires an argument\n",
                    )?;
                    self.exit_code = 125;
                    return Ok(None);
                };
                index += 1;
                let split = crate::executor::alias_helpers::split_shell_words(&value);
                args.splice(index..index, split);
                continue;
            }

            if matches!(
                arg.as_str(),
                "--default-signal"
                    | "--ignore-signal"
                    | "--block-signal"
                    | "--list-signal-handling"
            ) || arg.starts_with("--default-signal=")
                || arg.starts_with("--ignore-signal=")
                || arg.starts_with("--block-signal=")
            {
                continue;
            }

            if let Some((name, value)) = parse_env_assignment_arg(&arg) {
                config.assignments.push((name, value));
                continue;
            }

            command_started = true;
            config.command.push(arg);
        }

        if config.command.is_empty() && config.chdir.is_some() {
            self.write_env_command_stderr(cmd, b"env: must specify command with --chdir\n")?;
            self.exit_code = 125;
            return Ok(None);
        }

        Ok(Some(config))
    }

    fn materialize_env_command_environment(
        &mut self,
        cmd: &CommandNode,
        config: &EnvCommandConfig,
    ) -> Result<Option<Vec<(String, String)>>, ExecuteError> {
        // The composed environment is ORDERED (rubash#1806): GNU
        // variables.c maybe_make_export_env flattens the variable
        // contexts into the child env array in a fixed block order —
        // the temporary_env context (this command's prefix assignments)
        // FIRST, then the shell_variables contexts, then the exported
        // functions — with add_or_supercede semantics (a name already
        // present is replaced in place, never appended twice), so the
        // temporary binding shadows the global of the same name. Within
        // the global block GNU iterates hash chains, whose order is an
        // implementation artifact, not a contract; this composition
        // sorts that block by name so the emitted order is
        // deterministic. The bare-`env` print path emits this order
        // verbatim.
        let mut env_vars: Vec<(String, String)> = Vec::new();
        if !config.ignore_environment {
            // Block 1: this command's prefix assignments, in source
            // order, valued exactly as apply_external_environment
            // values them for the real spawn path (append assignments
            // read the value the dispatch seam already composed into
            // the table; plain assignments re-derive from the expanded
            // word — cmd.assignments are post-expansion text).
            let raws_aligned = cmd.assignment_raws.len() == cmd.assignments.len();
            for (index, (var_name, var_value)) in cmd.assignments.iter().enumerate() {
                let (base_name, append) = assignment_name_and_append(var_name);
                // GNU variables.c:3589 assign_in_env: an
                // ASSIGN_DISALLOWED (att_noassign) prefix target
                // returns 0 — the binding never enters the temporary
                // environment, so no env entry is composed for it
                // (rubash#2369).
                if self.assignment_target_is_noassign(base_name) {
                    continue;
                }
                let Some(env_name) = self.tempenv_export_name(base_name) else {
                    continue;
                };
                if append {
                    if let Some(value) = self.shell_state.env_vars.get(base_name) {
                        ordered_env_insert(&mut env_vars, env_name, value.clone());
                    }
                    continue;
                }
                let raw = raws_aligned
                    .then(|| cmd.assignment_raws.get(index))
                    .flatten()
                    .map(String::as_str);
                let expanded_value =
                    self.expand_assignment_value_with_raw(var_name, var_value, raw);
                let expanded_value = expanded_value
                    .strip_prefix(crate::executor::types::COMPOUND_ASSIGNMENT_MARKER)
                    .unwrap_or(&expanded_value);
                ordered_env_insert(&mut env_vars, env_name, expanded_value.to_string());
            }
            // Block 2: exported shell variables. A name the prefix block
            // already emitted is shadowed by it (GNU flatten rule) and
            // must not be appended a second time. GNU iterates its hash
            // chains here (an artifact order); rubash composes this
            // block sorted by name so the print order is deterministic.
            let mut global_names = marked_env_names(&self.shell_state.env_vars, EXPORTED_VARS);
            global_names.sort();
            for name in global_names {
                if ordered_env_contains(&env_vars, &name) {
                    continue;
                }
                // GNU variables.c make_env_array_from_var_list: array and
                // associative variables never cross the child env boundary
                // (rubash#534) — `env`'s internal emulation mirrors the
                // real spawn path.
                if !is_exportable_env_name(&self.shell_state.env_vars, &name) {
                    continue;
                }
                if let Some(value) = self.shell_state.env_vars.get(&name) {
                    ordered_env_insert(&mut env_vars, name, value.clone());
                }
            }
            let mut stash_entries = local_export_env_values(&self.shell_state.env_vars);
            stash_entries.sort();
            for (name, value) in stash_entries {
                if ordered_env_contains(&env_vars, &name) {
                    continue;
                }
                // Same rule as apply_child_environment: the stash stands
                // in for the shadowed outer binding only while the local
                // is not itself a live export candidate (rubash#970).
                if !local_export_env_entry_applies(&self.shell_state.env_vars, &name) {
                    continue;
                }
                ordered_env_insert(&mut env_vars, name, value);
            }
            // GNU `env` is an external binary that inherits the shell's OS
            // environment, in which every exported function was
            // materialized as BASH_FUNC_<name>%% (variables.c:3989-4034
            // push_exported_function / make_env_array_from_var_list). The
            // internal emulation must materialize them the same way the
            // real spawn path does (apply_exported_functions_to_child),
            // or `env | grep BASH_FUNC` reports nothing while `printenv`
            // (a real external) sees the function (rubash#253).
            let mut function_names =
                marked_env_names(&self.shell_state.env_vars, EXPORTED_FUNCTIONS);
            function_names.sort();
            for name in function_names {
                if let Some(body) = self.shell_state.functions.get(&name) {
                    let def_redirects = self
                        .shell_state
                        .function_def_infos
                        .get(&name)
                        .map(|info| info.def_redirects.as_slice())
                        .unwrap_or(&[]);
                    ordered_env_insert(
                        &mut env_vars,
                        exported_function_env_name(&name),
                        exported_function_env_value(&body.commands, def_redirects),
                    );
                }
            }
            // Windows child processes need the session variables (SystemRoot
            // for crypto/socket setup, WINDIR/ComSpec for subprocess spawning)
            // even when the exporting shell state does not carry them. Unix
            // has no such hidden requirement — GNU env passes only what it is
            // given (builtins/../coreutils env semantics).
            #[cfg(windows)]
            for name in ["SystemRoot", "WINDIR", "ComSpec"] {
                if ordered_env_contains(&env_vars, name) {
                    continue;
                }
                if let Some(value) = self
                    .shell_state
                    .env_vars
                    .get(name)
                    .cloned()
                    .or_else(|| self.session_env_var(name))
                {
                    ordered_env_insert(&mut env_vars, name.to_string(), value);
                }
            }
            // Final entry: `_`. GNU execute_cmd.c execute_disk_command
            // calls put_command_name_into_env (variables.c) with the
            // pathname search_for_command resolved for the command about
            // to run — for the `env` emulation that command is `env`
            // itself, so the composed environment ends with `_` naming
            // the resolved env program (coreutils env does not rewrite
            // `_` for its own child; it is inherited as-is). Resolution
            // runs against the environment composed so far, so a prefix
            // PATH assignment steers it exactly as the real spawn path
            // would steer the lookup of `env`. If `env` does not
            // resolve, no `_` is fabricated.
            let lookup_map: HashMap<String, String> = env_vars.iter().cloned().collect();
            if let Some(env_program) = find_user_command("env", &lookup_map) {
                ordered_env_insert(
                    &mut env_vars,
                    "_".to_string(),
                    env_program.to_string_lossy().into_owned(),
                );
            }
        }

        // rubash#1832: GNU's SHLVL adjustment is a mutation of the
        // shell variable BEFORE the export environment is built
        // (execute_cmd.c:5813-5817: on the nofork path
        // adjust_shell_level(-1) runs first, then
        // maybe_make_export_env), so when this env command is the
        // exec-replace tail, the environment env RECEIVES already
        // carries the adjusted level. Fold it into the composed base
        // here — after the base blocks above, before env's own
        // file/unset/assignment processing below, which must govern
        // the final value (a `-u SHLVL` removes the entry, an explicit
        // `SHLVL=` assignment supersedes it, a file entry wins over
        // the base). A prefix SHLVL word on the env command itself is
        // part of the base blocks and is superseded like on the
        // direct path (oracle: `SHLVL=99 env ...` prints the adjusted
        // level). Under `-i` there is no received environment to
        // adjust — the base blocks were skipped and nothing is
        // folded. The spawn seam must not stamp over this composition
        // afterwards (see spawn_external_process's env_composed_final).
        #[cfg(unix)]
        if !config.ignore_environment && self.exec_replace_tail_state_ready() {
            let adjusted = self.exec_replace_adjusted_shlvl();
            if ordered_env_contains(&env_vars, "SHLVL") {
                ordered_env_insert(&mut env_vars, "SHLVL".to_string(), adjusted);
            } else if let Some(pos) = env_vars.iter().position(|(name, _)| name == "_") {
                // Keep `_` the final entry (the composition invariant
                // above); the adjusted level joins the globals block.
                env_vars.insert(pos, ("SHLVL".to_string(), adjusted));
            } else {
                env_vars.push(("SHLVL".to_string(), adjusted));
            }
        }
        // rubash#3932: the same fold for the nofork faces — GNU adjusts
        // before building the environment env receives regardless of
        // which nofork route marked the command (a paren body's
        // `env printenv SHLVL` is the marked simple command just like an
        // exec-replace tail). The read is the CURRENT variable: the
        // forked-child faces bind the command's prefix temp assignments
        // into the child's table before the adjustment (GNU
        // `SHLVL=9 ( env printenv SHLVL )` exports 8, not 5).
        #[cfg(unix)]
        if !config.ignore_environment && self.nofork_spawn_adjust_allowed() {
            let adjusted = self.nofork_spawn_adjusted_shlvl();
            if ordered_env_contains(&env_vars, "SHLVL") {
                ordered_env_insert(&mut env_vars, "SHLVL".to_string(), adjusted);
            } else if let Some(pos) = env_vars.iter().position(|(name, _)| name == "_") {
                env_vars.insert(pos, ("SHLVL".to_string(), adjusted));
            } else {
                env_vars.push(("SHLVL".to_string(), adjusted));
            }
        }

        if let Some(file) = &config.file {
            match fs::read_to_string(shell_path_to_windows(file, &self.shell_state.env_vars)) {
                Ok(text) => {
                    for line in text.lines() {
                        let line = line.trim();
                        if line.is_empty() || line.starts_with('#') {
                            continue;
                        }
                        if let Some((name, value)) = parse_env_assignment_arg(line) {
                            ordered_env_insert(&mut env_vars, name, value);
                        }
                    }
                }
                Err(error) => {
                    let mut stderr = Vec::new();
                    writeln!(&mut stderr, "env: {file}: {error}")?;
                    self.write_env_command_stderr(cmd, &stderr)?;
                    self.exit_code = 1;
                    return Ok(None);
                }
            }
        }
        for name in &config.unset_names {
            ordered_env_remove(&mut env_vars, name);
        }
        for (name, value) in &config.assignments {
            ordered_env_insert(&mut env_vars, name.clone(), value.clone());
        }
        materialize_required_windows_env(
            &mut env_vars,
            &self.shell_state.env_vars,
            config.ignore_environment,
        );
        Ok(Some(env_vars))
    }

    fn parse_env_short_option_cluster(
        &mut self,
        cmd: &CommandNode,
        arg: &str,
        args: &[String],
        index: &mut usize,
        config: &mut EnvCommandConfig,
    ) -> Result<Option<Option<Vec<String>>>, ExecuteError> {
        if !arg.starts_with('-') || arg.starts_with("--") || arg == "-" || arg.len() <= 2 {
            return Ok(None);
        }

        let mut chars = arg[1..].char_indices().peekable();
        while let Some((offset, option)) = chars.next() {
            match option {
                'i' => {
                    config.ignore_environment = true;
                    continue;
                }
                '0' => {
                    config.null_terminated = true;
                    continue;
                }
                'v' => {
                    config.debug = true;
                    continue;
                }
                'u' | 'C' | 'f' | 'a' | 'S' => {
                    let value = if chars.peek().is_some() {
                        arg[1 + offset + option.len_utf8()..].to_string()
                    } else {
                        let Some(value) = args.get(*index).cloned() else {
                            let message = match option {
                                'u' => "env: option --unset requires an argument\n",
                                'C' => "env: option --chdir requires an argument\n",
                                'f' => "env: option --file requires an argument\n",
                                'a' => "env: option --argv0 requires an argument\n",
                                'S' => "env: option --split-string requires an argument\n",
                                _ => unreachable!(),
                            };
                            self.write_env_command_stderr(cmd, message.as_bytes())?;
                            self.exit_code = 125;
                            return Ok(Some(None));
                        };
                        *index += 1;
                        value
                    };

                    match option {
                        'u' => return Ok(Some(Some(vec![format!("--unset={value}")]))),
                        'C' => return Ok(Some(Some(vec![format!("--chdir={value}")]))),
                        'f' => return Ok(Some(Some(vec![format!("--file={value}")]))),
                        'a' => return Ok(Some(Some(vec![format!("--argv0={value}")]))),
                        'S' => {
                            let split = crate::executor::alias_helpers::split_shell_words(&value);
                            return Ok(Some(Some(split)));
                        }
                        _ => unreachable!(),
                    }
                }
                _ => {
                    let mut stderr = Vec::new();
                    writeln!(&mut stderr, "env: invalid option -- '{option}'")?;
                    self.write_env_command_stderr(cmd, &stderr)?;
                    self.exit_code = 125;
                    return Ok(Some(None));
                }
            }
        }

        Ok(Some(Some(Vec::new())))
    }

    pub(in crate::executor) fn execute_external_inner(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<(), ExecuteError> {
        if cmd.words.is_empty() {
            return Ok(());
        }

        if self.handle_external_shortcuts(cmd)? {
            self.note_emulated_foreground_wait();
            return Ok(());
        }

        if self.handle_host_external_command(cmd)? {
            self.note_emulated_foreground_wait();
            return Ok(());
        }

        if self.try_execute_via_external_backend(cmd)? {
            self.note_emulated_foreground_wait();
            return Ok(());
        }

        if let Some(name) = bash_aliases_assignment_name(&cmd.words[0]) {
            eprintln!("{}`{name}': invalid alias name", self.diagnostic_prefix());
            self.exit_code = 1;
            return Ok(());
        }

        // rubash#3828: the gate's own opens ride along — the spawn
        // binds them instead of re-opening each target by path (GNU
        // redir.c do_redirections opens once per entry).
        let (redirect_failed, mut preopened) =
            self.command_output_redirect_fails_with_preopened(cmd)?;
        if redirect_failed {
            return Ok(());
        }

        let Some(program) = self.find_scoped_user_command(&cmd.words[0]) else {
            // GNU execute_cmd.c (execute_simple_command /
            // command_not_found_handler): when the shell function
            // `command_not_found_handle` is defined, it is invoked with
            // the full command line as its arguments instead of the
            // `command not found` diagnostic, and its exit status becomes
            // the command's status. The executing_command_not_found_handler
            // guard keeps a missing command inside the handler itself on
            // the plain 127 path (rubash#1080).
            if !cmd.words[0].contains('/')
                && self
                    .shell_state
                    .functions
                    .contains_key("command_not_found_handle")
                && !self
                    .shell_state
                    .env_vars
                    .contains_key("__RUBASH_CNF_HANDLER_RUNNING")
            {
                self.shell_state
                    .env_vars
                    .insert("__RUBASH_CNF_HANDLER_RUNNING".to_string(), "1".to_string());
                // GNU passes the whole command line: $1 is the missing
                // command name, $2.. its arguments.
                let args: Vec<String> = cmd.words.to_vec();
                let mut handler_cmd = cmd.clone();
                handler_cmd.words = std::iter::once("command_not_found_handle".to_string())
                    .chain(cmd.words.iter().cloned())
                    .collect();
                let result = self.execute_function("command_not_found_handle", &args, &handler_cmd);
                self.shell_state
                    .env_vars
                    .remove("__RUBASH_CNF_HANDLER_RUNNING");
                result?;
                return Ok(());
            }
            let mut stderr = Vec::new();
            // GNU findcmd.c:385-386 (search_for_command): a name containing
            // a slash is never PATH-searched — it goes straight to execve,
            // so a missing file reports the errno text from
            // execute_cmd.c:6126-6159 shell_execve ("No such file or
            // directory", EX_NOTFOUND), a directory reports EISDIR
            // ("Is a directory", EX_NOEXEC), and an unexecutable file
            // reports "Permission denied" (EX_NOEXEC). Only a slash-free
            // name that PATH could not resolve is "command not found"
            // (rubash#173). All of these are internal_error via
            // error_prolog, so the prefix honors gnu_errfmt (rubash#1038).
            let error_prefix = self.error_prefix();
            let name = super::execution_misc::printable_filename(&cmd.words[0]);
            if let Some((message, status)) =
                slash_command_execve_error_message(&cmd.words[0], &self.shell_state.env_vars)
            {
                // GNU's file_error (execute_cmd.c:6126-6159) prints the
                // filename with a raw %s — the printable_filename
                // quoting the not-found face uses ($'\ooo' for a
                // non-printable name in a single-byte locale) is
                // findcmd's renderer, not shell_execve's. The raw name
                // still passes the one statutory decoder so marker
                // transports render as their source characters
                // (rubash#3182).
                let raw_name = crate::locale::decode_to_visible_text(&cmd.words[0]);
                writeln!(&mut stderr, "{error_prefix}{raw_name}: {message}",)?;
                self.finish_external_error(cmd, &stderr, status)?;
                return Ok(());
            }
            // GNU findcmd.c:279-293 + execute_cmd.c shell_execve: with
            // PATH unset the name is never searched, so the failure is
            // the execve ENOENT text, not "command not found" — bash
            // switches diagnostic on PATH being unset (rubash#1145). The
            // report is internal_error (error_prolog family), so the
            // prefix honors gnu_errfmt (rubash#1038).
            let not_found_message =
                if crate::executor::path::path_is_unset(&self.shell_state.env_vars) {
                    "No such file or directory"
                } else {
                    "command not found"
                };
            writeln!(
                &mut stderr,
                "{}{}: {}",
                self.error_prefix(),
                name,
                not_found_message
            )?;
            self.finish_external_error(cmd, &stderr, 127)?;
            return Ok(());
        };

        // GNU findcmd.c:365/416 (search_for_command): a name resolved through
        // hashed_filenames bumps times_found; one resolved via PATH enters
        // the table with times_found=1 (phash_insert found=1). Skipped for
        // absolute names (absolute_program gate), `set +h`, and command-local
        // PATH — the same gates find_user_command applies to its cache.
        // Internally-emulated commands (external_file_builtins) never reach
        // here, so they stay out of the table rather than diverting to a
        // missing host binary.
        if !cmd.words[0].contains('/')
            && !cmd.words[0].contains('\\')
            && self.shell_state.env_vars.shell_option_enabled("hashall")
            && self
                .shell_state
                .env_vars
                .get("__RUBASH_TEMP_PATH")
                .map(String::as_str)
                != Some("1")
        {
            let display = super::execution_misc::shell_display_path(
                &program.to_string_lossy().replace('\\', "/"),
            );
            if self.standard_path_scope.is_some() {
                // rubash#1648: a `command -p` resolution inserts
                // unconditionally (see record_standard_path_resolution).
                crate::builtins::hash::record_standard_path_resolution(
                    &mut self.shell_state.env_vars,
                    &cmd.words[0],
                    &display,
                );
            } else {
                // rubash#2696: the plain walk records the as-written
                // join (see recorded_resolution_spelling), not the
                // anchored display — the standard-path branch above
                // keeps `display` because its walk never consulted
                // the environment PATH this spelling describes.
                let recorded = crate::executor::path::recorded_resolution_spelling(
                    &cmd.words[0],
                    &program,
                    &self.shell_state.env_vars,
                );
                crate::builtins::hash::record_command_resolution(
                    &mut self.shell_state.env_vars,
                    &cmd.words[0],
                    &recorded,
                );
            }
        }

        // GNU execute_cmd.c:6139-6233 (shell_execve): the OS-level exec is
        // attempted first, and only a file the OS refuses to exec is
        // classified by its first bytes: an unresolvable #! interpreter is
        // refused ("bad interpreter", EX_NOEXEC), a binary first line is
        // refused ("cannot execute binary file", EX_BINARY_FILE), and plain
        // text falls back to shell-script execution. Rubash's equivalent
        // boundary is should_run_with_shell: files Windows cannot exec
        // natively get the GNU first-bytes classification before the
        // shell-script fallback wraps them.
        if crate::executor::path::should_run_with_shell(&program) {
            if let Some((diagnostic, status)) = self.exec_format_refusal(cmd, &program) {
                let mut stderr = Vec::new();
                let _ = writeln!(&mut stderr, "{diagnostic}");
                self.finish_external_error(cmd, &stderr, status)?;
                return Ok(());
            }
        }

        // GNU execute_cmd.c:6139 shell_execve attempts execve directly
        // and classifies an ENOEXEC refusal by first bytes (refuse
        // binaries, run text as a script in THIS shell). std::process::
        // Command spawns through glibc execvp, whose own ENOEXEC
        // fallback silently substitutes /bin/sh — a foreign shell with
        // different syntax — so on unix the classification must happen
        // BEFORE the spawn: a regular file that is neither #!-headed
        // nor a native ELF image is exactly what execve refuses
        // (rubash#1037).
        //
        // rubash#2345: GNU's re-entry runs inside the FORKED child
        // (execute_cmd.c:6237-6260), so on a rooted, opted-in
        // executor the classification only refuses (binary / bad
        // interpreter) and otherwise RETARGETS the shared spawn tail
        // below at this binary, with the script spelling
        // (enoexec_script_spelling) as its lead argument — observably
        // the explicit `rubash script` invocation, a real process
        // with its own pid and signal domain. The in-process entry
        // remains for library hosts and fork-copy clones, whose
        // process model is the emulation.
        #[cfg(unix)]
        let enoexec_child = if is_enoexec_candidate(&program) {
            if let Some((diagnostic, status)) = self.exec_format_refusal(cmd, &program) {
                let mut stderr = Vec::new();
                let _ = writeln!(&mut stderr, "{diagnostic}");
                self.finish_external_error(cmd, &stderr, status)?;
                return Ok(());
            }
            let target = self.enoexec_spawn_target(cmd, &program);
            if target.is_none() {
                self.execute_enoexec_shell_script(cmd, &program)?;
                return Ok(());
            }
            target
        } else {
            None
        };
        #[cfg(not(unix))]
        let enoexec_child: Option<(std::path::PathBuf, String)> = None;
        // The shared tail's spawn target: the resolved program, or —
        // for a retargeted ENOEXEC child — this binary, named by its
        // own path and led by the script spelling in the argv built
        // below. Everything else about the tail (operand
        // materialization, environment, redirects, the wait and its
        // notices) is the ordinary disk-command machinery, keyed on
        // the typed command as before.
        let (spawn_program, enoexec_lead): (std::path::PathBuf, Option<String>) =
            match enoexec_child {
                Some((exe, spelling)) => (exe, Some(spelling)),
                None => (program.clone(), None),
            };
        let spawn_name: String = match &enoexec_lead {
            Some(_) => spawn_program.to_string_lossy().into_owned(),
            None => cmd.words[0].clone(),
        };

        let (dev_args, dev_ops) = self.materialize_dev_fd_operands(
            &cmd.words[1..],
            crate::executor::dev_fd_operands::DevOperandStdin::FdTable,
            crate::executor::dev_fd_operands::DevOperandStdout::FdTable,
            Some(spawn_program.as_path()),
        );
        // rubash#1905: synthetic /proc operands become spawn-time
        // snapshot files for a child without its own /proc layer; the
        // record lives until spawn_external_process has waited the
        // child out (function scope end). A retargeted ENOEXEC child
        // IS this binary — it owns a /proc layer like any explicit
        // invocation — so its operands key on the binary, not the
        // script.
        let (proc_args, _proc_ops) = crate::executor::proc_operands::materialize_proc_operands(
            &dev_args,
            Some(&spawn_name),
            Some(spawn_program.as_path()),
            &self.shell_state.env_vars,
        );
        // rubash#2378: the execve filename is the name the search
        // constructed (GNU findcmd.c's sh_makepath join — the typed
        // word itself when it carries a slash, since a slash name is
        // never searched, findcmd.c:385), so a script child's $0 is
        // `./emit`, not the anchored absolute path. The child is born
        // in the session cwd (next line), which is what a relative
        // join resolves against. Hash-recorded resolutions keep the
        // anchored path (exec_name_for_program declines them).
        // rubash#2442: this computation is the shared funnel
        // (path::spawn_exec_name) — every spawn route derives its
        // filename through it, not just this foreground one.
        let exec_name = crate::executor::path::spawn_exec_name(
            &spawn_name,
            &spawn_program,
            &self.shell_state.env_vars,
        );
        // A retargeted ENOEXEC child's argv is the script spelling
        // followed by the command's own (materialized) operands —
        // the argv an explicit `rubash script ...` invocation hands
        // the child. The unretargeted tail passes the operands as-is.
        let spawn_args: std::borrow::Cow<'_, [String]> = match &enoexec_lead {
            Some(spelling) => {
                let mut args = Vec::with_capacity(proc_args.len() + 1);
                args.push(spelling.clone());
                args.extend(proc_args.iter().cloned());
                std::borrow::Cow::Owned(args)
            }
            None => std::borrow::Cow::Borrowed(&proc_args),
        };
        let (mut process, used_shell) = external_command_for_named_program_with_exec_name(
            &spawn_program,
            Some(&spawn_name),
            &spawn_args,
            &self.shell_state.env_vars,
            self.bash_argv0_env_supplied(&cmd.assignments),
            exec_name.as_deref(),
        );
        // G-02: children are born in the session cwd, not the process cwd.
        self.stamp_spawn_cwd(&mut process);
        self.apply_external_environment(cmd, &mut process, &spawn_program);
        self.apply_external_redirects(cmd, &mut process, Some(&mut preopened))?;
        // A retargeted ENOEXEC spawn takes the find_shell spawn
        // shape (used_shell = true, bookkeeping keyed on the script):
        // the prepared Command's payload is this binary, not
        // `program`, and spawn_external_process's program-keyed
        // machinery (the synthetic-ENOEXEC pre-empt, the exec-format
        // fallbacks, the spawn-error diagnostics) is about the
        // script, exactly as for the find_shell leg below.
        self.spawn_external_process(
            cmd,
            &program,
            process,
            used_shell || enoexec_lead.is_some(),
            dev_ops,
            false,
            false,
            Some(&mut preopened),
        )
    }

    fn handle_host_external_command(&mut self, cmd: &CommandNode) -> Result<bool, ExecuteError> {
        // Top-level dispatch: the dispatch seam applied this command's
        // prefix assignments to the table before reaching here.
        let Some(output) = self.invoke_host_external_command(cmd, true) else {
            return Ok(false);
        };
        self.write_buffered_builtin_output(cmd, &output.stdout, &output.stderr)?;
        self.exit_code = output.status;
        Ok(true)
    }

    /// Build the env map for the embedded-host channel. `assignments_applied`
    /// records whether the command's prefix assignments were already applied
    /// to the shell variable table: true on the top-level dispatch path
    /// (the dispatch seam runs apply_temporary_assignments first), false on
    /// the pipeline-stage path (a stage's assignments live only on the
    /// cloned command node, never on the table — the same split the stage
    /// spawner faces). The handler contract itself
    /// (`FnMut(&[String], &HashMap<String, String>)`) is untouched; only
    /// the values composed into the map change (rubash#1766).
    pub(in crate::executor) fn invoke_host_external_command(
        &mut self,
        cmd: &CommandNode,
        assignments_applied: bool,
    ) -> Option<HostExternalCommandOutput> {
        let mut env_vars = self.shell_state.env_vars.clone();
        // rubash#1766, adjudication (c): a nameref cell's plain text is
        // the TARGET NAME, not a value — handing it to the host as an
        // env entry leaks an internal representation. GNU measured:
        // `declare -n ref=var; var=orig; ref+=x env` -> var=origx and
        // no ref= line. Drop nameref alias cells from the base clone,
        // selected by the NAMEREF_VARS attribute set (never by name);
        // the target cell itself stays, so no information is lost.
        // The prefix composition below is untouched.
        for name in marked_env_names(&self.shell_state.env_vars, NAMEREF_VARS) {
            env_vars.remove(&name);
        }
        let raws_aligned = cmd.assignment_raws.len() == cmd.assignments.len();
        // rubash#3456: snapshot the arithmetic flags so the prefix
        // composition below can be adjudicated before the handler runs.
        let prefix_arith_before = self.snapshot_arithmetic_error_flags();
        // When the dispatch seam did not apply the prefix, each
        // fall-through composition below stages its bind into the
        // lookup path so the next RHS expands against it — GNU's
        // assign_in_env / temporary_env order (see
        // stage_composition_bind) — restored after the loop.
        let mut composition_undo = Vec::new();
        for (index, (var_name, var_value)) in cmd.assignments.iter().enumerate() {
            let (base_name, append) = assignment_name_and_append(var_name);
            // GNU variables.c:3589 assign_in_env: an ASSIGN_DISALLOWED
            // (att_noassign) prefix target never enters the temporary
            // environment — no env entry is composed for it
            // (rubash#2369).
            if self.assignment_target_is_noassign(base_name) {
                continue;
            }
            // GNU variables.c:3564-3578 assign_in_env -> bind_variable: a
            // prefix assignment to a nameref binds the referenced variable,
            // so the child env carries the TARGET name and the nameref's
            // own env slot (its cell text) is unchanged (nameref14.sub:
            // `ref=$ref$str printenv ref` still prints "var").
            let Some(env_name) = self.tempenv_export_name(base_name) else {
                continue;
            };
            if append && assignments_applied {
                // Top-level path: the dispatch seam already composed the
                // append into the table, so the env clone above inherits
                // the composed value. Re-applying the raw RHS here would
                // overwrite it (a+=5 must see 145, not 5) — the skip the
                // direct path (apply_external_environment) performs, and
                // the rubash#1620 root-cause-2 shape on this channel.
                continue;
            }
            if assignments_applied && !append {
                // rubash#3071: the dispatch seam already applied this
                // assignment on this executor; reuse the value it bound
                // (the apply expanded the RHS exactly once, against the
                // pre-bind table — GNU variables.c:3598 assign_in_env).
                // Expanding the raw RHS again below would read the
                // post-bind table and double a self-referencing RHS.
                if let Some((_, bound)) = self.applied_tempenv_value(cmd, var_name, var_value) {
                    if is_valid_process_env(&env_name, &bound) {
                        env_vars.insert(env_name, bound);
                    }
                    continue;
                }
            }
            let raw = raws_aligned
                .then(|| cmd.assignment_raws.get(index))
                .flatten()
                .map(String::as_str);
            let expanded_value = self.expand_assignment_value_with_raw(var_name, var_value, raw);
            // GNU variables.c assign_in_env binds a compound `name=(...)`
            // tempenv word as the literal list text; the internal
            // COMPOUND_ASSIGNMENT_MARKER must not leak into the host env
            // map (mirror of apply_external_environment, niubash#121).
            let expanded_value = expanded_value
                .strip_prefix(crate::executor::types::COMPOUND_ASSIGNMENT_MARKER)
                .unwrap_or(&expanded_value);
            let expanded_value = if append {
                // Pipeline-stage path: the stage's assignments were never
                // applied to the table, so the clone still holds the window
                // value; compose it the way the stage spawner does —
                // tempenv_scalar_view of the export target (scalar itself,
                // indexed element 0, assoc empty) plus the stripped RHS —
                // which reproduces the GNU oracle values (1(9), 10(30),
                // ([j]=w)) instead of the raw RHS.
                format!("{}{}", self.tempenv_scalar_view(&env_name), expanded_value)
            } else {
                expanded_value.to_string()
            };
            self.stage_composition_bind(&mut composition_undo, &env_name, &expanded_value);
            if is_valid_process_env(&env_name, &expanded_value) {
                env_vars.insert(env_name, expanded_value);
            }
        }
        self.restore_composition_binds(composition_undo);
        // rubash#3456: a fatal arithmetic error in the prefix was already
        // diagnosed once by the composition above; GNU discards the whole
        // element, so the host child must never run — return the dead
        // member's empty output with the discard status instead.
        if let Some(status) = self.take_prefix_arith_failure(&prefix_arith_before) {
            return Some(HostExternalCommandOutput {
                stdout: Vec::new(),
                stderr: Vec::new(),
                status,
            });
        }
        // The host handler contract takes a std map; the composed
        // environment is a (Fx-hashed, #3232) VarTable, so convert here.
        let host_env: HashMap<String, String> = env_vars
            .values_map()
            .iter()
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        self.host_external_command_handler
            .as_mut()
            .and_then(|handler| (handler.0)(&cmd.words, &host_env))
    }

    fn handle_external_shortcuts(&mut self, cmd: &CommandNode) -> Result<bool, ExecuteError> {
        if self.execute_same_shell_script(cmd)? {
            return Ok(true);
        }

        if cmd.words[0] == "cat" && self.handle_hashed_cat_checkhash()? {
            return Ok(true);
        }

        if matches!(cmd.words[0].as_str(), "/bin/echo" | "/usr/bin/echo") {
            // Issue #2093 (GNU findcmd.c:383-385): a slash-bearing word is
            // execve'd verbatim, so when the shell path layer translates
            // this spelling to an existing, executable literal file, that
            // FILE answers (--help/--version, no xpg_echo) and the emulated
            // builtin answer must stand down. Declining routes to the real
            // exec path below, whose own literal probe resolves the same
            // file. With no literal file the redirect stays (the Windows
            // no-/bin default, docs/builtins.md §4.3).
            if crate::executor::path::literal_executable_file(
                &cmd.words[0],
                &self.shell_state.env_vars,
            ) {
                return Ok(false);
            }
            // TODO(findcmd.c/execute_cmd.c): On Windows test runs, Bash-style
            // absolute utility paths should resolve through the active shell
            // environment. Keep this echo mapping until command lookup has a
            // full Unix-path compatibility layer. Output goes through the
            // buffered builtin channel so command substitution captures it
            // (execute_cmd.c pipes external stdout like any other command).
            let mut stdout = Vec::new();
            // rubash#1488: the emulated /bin/echo is still the echo
            // builtin's escape path — same locale guard as execute_echo.
            let _locale_guard = crate::locale::ShellLocaleGuard::new(&self.shell_state.env_vars);
            crate::builtins::echo::write_echo(
                cmd.words[1..].iter().map(String::as_str),
                &mut stdout,
            )?;
            self.write_buffered_builtin_output(cmd, &stdout, &[])?;
            // rubash#1496: sh_chkwrite — a write failure the routing
            // folded into the flag (e.g. /bin/echo hi > /dev/full) fails
            // the command; the unconditional 0 here erased it.
            self.exit_code = if self.take_builtin_write_failed() {
                1
            } else {
                0
            };
            return Ok(true);
        }

        if cmd.words[0] == "diff" && cmd.words.len() == 3 {
            // TODO(subst.c/execute_cmd.c): Process substitution should execute
            // each command and pass named pipes/FIFOs to `diff`. Upstream
            // shopt1.sub uses `diff <("$t1") <("$t2")` where the files are
            // executable helper scripts that differ only by a shebang.
            //
            // rubash#2043 A4: the in-process equality answer may only
            // stand in for the real diff on that documented shape —
            // both operands produced by a process substitution of THIS
            // command (a parser-recorded, unquoted `<(...)` span on
            // each operand word). For plain files the shortcut
            // silently reported a shebang-only difference as equal
            // where GNU diff reports it (rc 1 with the `1c1` block);
            // those fall through to the real diff like every other
            // operand pair.
            let both_operands_are_procsub = [1usize, 2].iter().all(|&index| {
                cmd.word_metadata.get(index).is_some_and(|metadata| {
                    metadata
                        .process_substitutions
                        .iter()
                        .any(|substitution| !substitution.output)
                })
            });
            if both_operands_are_procsub {
                let left = shell_path_to_windows(
                    &self.expand_word(&cmd.words[1]),
                    &self.shell_state.env_vars,
                );
                let right = shell_path_to_windows(
                    &self.expand_word(&cmd.words[2]),
                    &self.shell_state.env_vars,
                );
                if let (Ok(left_source), Ok(right_source)) =
                    (fs::read_to_string(left), fs::read_to_string(right))
                {
                    if strip_shebang(&left_source) == strip_shebang(&right_source) {
                        self.exit_code = 0;
                        return Ok(true);
                    }
                }
            }
        }

        Ok(false)
    }

    fn handle_hashed_cat_checkhash(&mut self) -> Result<bool, ExecuteError> {
        // GNU findcmd.c:367-380 + execute_disk_command: a hashed name execs
        // the remembered pathname verbatim. With checkhash off a stale entry
        // fails at execve (diagnostic names the hashed path, status 127);
        // with checkhash on the entry is stat'ed first and forgotten when
        // stale, after which the PATH search runs normally.
        let Some(path) = crate::builtins::hash::hashed_path(&self.shell_state.env_vars, "cat")
        else {
            return Ok(false);
        };
        let native = shell_path_to_windows(&path, &self.shell_state.env_vars);
        if native.is_file() {
            return Ok(false);
        }
        if crate::builtins::shopt::checkhash_enabled() {
            crate::builtins::hash::remove_hashed_path(&mut self.shell_state.env_vars, "cat");
            return Ok(false);
        }
        // GNU execute_cmd.c:6126 shell_execve refusal of a hashed pathname
        // (internal_error via error_prolog) honors gnu_errfmt.
        eprintln!("{}{}: No such file or directory", self.error_prefix(), path);
        self.exit_code = 127;
        Ok(true)
    }

    /// Whether a BASH_ARGV0 value crosses the child boundary for the
    /// command about to spawn (rubash#1338): a prefix assignment in
    /// `assignments`, or a bound value carrying the exported mark (the
    /// tempenv apply marks prefix names exported for the command, so the
    /// mark test covers both). GNU variables.c:1547-1555 (set_argv0)
    /// makes such a value the child's dollar_vars[0]; the spawn
    /// builder's fabricated $0 operand for `sh|bash -c` would outrank
    /// it in the child, so the builder stands down when this is true.
    /// A plain unexported binding stays in the parent (GNU
    /// make_env_array_from_var_list) and does not count.
    pub(in crate::executor) fn bash_argv0_env_supplied(
        &self,
        assignments: &[(String, String)],
    ) -> bool {
        assignments
            .iter()
            .any(|(name, _)| assignment_name_and_append(name).0 == "BASH_ARGV0")
            || (is_marked_var(&self.shell_state.env_vars, EXPORTED_VARS, "BASH_ARGV0")
                && self
                    .shell_state
                    .env_vars
                    .get("BASH_ARGV0")
                    .is_some_and(|value| !value.is_empty()))
    }

    pub(in crate::executor) fn apply_external_environment(
        &mut self,
        cmd: &CommandNode,
        process: &mut Command,
        program: &std::path::Path,
    ) {
        process.env_clear();
        for (name, value) in self.compose_external_environment(cmd, program) {
            process.env(
                name,
                crate::executor::substitution_metadata::env_value_to_os_string(&value),
            );
        }
    }

    /// Compose the child environment for an external spawn as an owned
    /// pair list — the single logic source behind
    /// [`apply_external_environment`] (the `Command` path) and the
    /// raw-fork direct async spawn (rubash#2925), which builds its
    /// `execve` env block from these pairs with no `Command` in between.
    /// Order is the composition order: the inherited child environment
    /// first, prefix assignments superseding it, `_` stamped last.
    pub(in crate::executor) fn compose_external_environment(
        &mut self,
        cmd: &CommandNode,
        program: &std::path::Path,
    ) -> Vec<(String, String)> {
        let mut pairs = self.compose_child_environment();
        let raws_aligned = cmd.assignment_raws.len() == cmd.assignments.len();
        // Spawns whose prefix was never applied (the concurrent
        // pipeline / procsub composers) expand each RHS in the
        // fall-through below; stage each composed bind into the
        // lookup path so the next RHS sees it — GNU's assign_in_env
        // / temporary_env order (see stage_composition_bind) —
        // restored after the loop.
        let mut composition_undo = Vec::new();
        for (index, (var_name, var_value)) in cmd.assignments.iter().enumerate() {
            let (base_name, append) = assignment_name_and_append(var_name);
            // GNU variables.c:3589 assign_in_env: an ASSIGN_DISALLOWED
            // (att_noassign) prefix target never enters the temporary
            // environment — no env entry is composed for it
            // (rubash#2369).
            if self.assignment_target_is_noassign(base_name) {
                continue;
            }
            if append {
                // execute_cmd.c: prefix assignment words are applied to the
                // shell variable table before the command runs; the child
                // environment inherits the already-append-assigned value via
                // compose_child_environment. Re-applying the raw RHS here would
                // overwrite the appended value (a+=5 printenv a must see 145,
                // not 5).
                continue;
            }
            // rubash#3071: when this command's prefix assignments were
            // already applied on this executor (the dispatch paths run
            // apply_temporary_assignments first), the value the apply
            // bound IS the env value — GNU assign_in_env expands the
            // RHS exactly once (variables.c:3598 via subst.c:3881
            // expand_assignment_string_to_string) and the child
            // environment carries that result verbatim. Expanding the
            // raw RHS below would read the post-bind table, doubling a
            // self-referencing RHS (`v="p${v}q"` -> `ppa bqq`). Spawns
            // whose assignments were never applied here (the concurrent
            // pipeline / procsub-consumer spawners) find no frame for
            // their command and fall through to the expansion below,
            // which is their one and only expansion.
            if let Some((record_env_name, bound)) =
                self.applied_tempenv_value(cmd, var_name, var_value)
            {
                if is_valid_process_env(&record_env_name, &bound) {
                    if cfg!(windows) && record_env_name == "TMPDIR" {
                        let value = self.child_env_value(&record_env_name, &bound);
                        crate::executor::readonly_functions::env_pair_supercede(
                            &mut pairs,
                            record_env_name,
                            value,
                        );
                    } else {
                        crate::executor::readonly_functions::env_pair_supercede(
                            &mut pairs,
                            record_env_name,
                            bound,
                        );
                    }
                }
                continue;
            }
            let raw = raws_aligned
                .then(|| cmd.assignment_raws.get(index))
                .flatten()
                .map(String::as_str);
            let expanded_value = self.expand_assignment_value_with_raw(var_name, var_value, raw);
            // GNU variables.c assign_in_env binds a compound `name=(...)`
            // tempenv word as the literal list text; the internal
            // COMPOUND_ASSIGNMENT_MARKER must not leak into the child's
            // environment (niubash #121).
            let expanded_value = expanded_value
                .strip_prefix(crate::executor::types::COMPOUND_ASSIGNMENT_MARKER)
                .unwrap_or(&expanded_value);
            let Some(env_name) = self.tempenv_export_name(base_name) else {
                continue;
            };
            self.stage_composition_bind(&mut composition_undo, &env_name, expanded_value);
            if is_valid_process_env(&env_name, expanded_value) {
                // Prefix assignments overwrite compose_child_environment above;
                // retain its native TMPDIR boundary (niubash#162).
                if cfg!(windows) && env_name == "TMPDIR" {
                    let value = self.child_env_value(&env_name, expanded_value);
                    crate::executor::readonly_functions::env_pair_supercede(
                        &mut pairs, env_name, value,
                    );
                } else {
                    crate::executor::readonly_functions::env_pair_supercede(
                        &mut pairs,
                        env_name,
                        expanded_value.to_string(),
                    );
                }
            }
        }
        self.restore_composition_binds(composition_undo);
        // GNU execute_cmd.c execute_disk_command finishes the child
        // environment with put_command_name_into_env (variables.c):
        // `_` is set to the pathname search_for_command resolved for
        // the command about to run, superseding any inherited or
        // prefix-assigned entry, for every external command
        // (rubash#1806). Setting it last in this composition is what
        // makes the supersede hold over both sources above.
        crate::executor::readonly_functions::env_pair_supercede(
            &mut pairs,
            "_".to_string(),
            program.to_string_lossy().into_owned(),
        );
        #[cfg(windows)]
        {
            let mut effective_env = self.shell_state.env_vars.clone();
            for (k, v) in &pairs {
                effective_env.insert(k.clone(), v.clone());
            }
            if crate::executor::path::external_child_uses_native_env(program, &effective_env) {
                for (name, value) in &mut pairs {
                    *value = crate::executor::path::external_env_value(name, value, &effective_env);
                }
            }
        }
        pairs
    }

    /// GNU variables.c:3564-3578 assign_in_env -> bind_variable (ASS_NAMEREF):
    /// a tempenv `name=value` whose name resolves through a nameref binds the
    /// final target, so the child environment exports the target name while
    /// the nameref keeps its cell text. A cell resolving to an array element
    /// (`ref -> a[1]`) has no env representation, so nothing is exported.
    /// Unresolvable namerefs keep the literal name (nameref11.sub `r=/ f`
    /// exports `r` as a plain variable).
    pub(in crate::executor) fn tempenv_export_name(&self, base_name: &str) -> Option<String> {
        match self.nameref_resolution(base_name) {
            NamerefResolution::Target(target) => {
                if target.contains('[') {
                    None
                } else {
                    Some(target)
                }
            }
            _ => Some(base_name.to_string()),
        }
    }

    /// Foreground wait for a spawned external command. GNU jobs.c:3064
    /// wait_for blocks in waitpid but the shell stays interruptible: a
    /// caught signal is recorded (trap.c:545 trap_handler -> trap.c:537
    /// set_trap_state, `pending_traps[sig]++`) and its trap action runs at
    /// the next command boundary (execute_cmd.c:643 run_pending_traps —
    /// bash manual, SIGNALS: the trap "will not be executed until the
    /// command completes"); an untrapped terminating signal kills the shell
    /// mid-wait through SIG_DFL — and where GNU catches the delivery
    /// (an EXIT trap is armed, or an interactive SIGHUP), CHECK_TERMSIG
    /// (quit.h:53) inside the wait loop calls sig.c:590 termsig_handler
    /// at once instead of waiting for the job to end. The mailbox port
    /// records such a delivery instead of dying, so the engine must
    /// drain the mailbox between slices (trap_exec
    /// observe_signals_while_blocked); on unix the kernel backend
    /// records arrivals, but a plain blocking wait never observes them
    /// (rubash#3284) — hence the sliced draining wait below, and the
    /// same discipline in the pipeline waits.
    fn wait_external_child(
        &mut self,
        child: &mut std::process::Child,
        command: &str,
    ) -> Result<std::process::ExitStatus, ExecuteError> {
        // rubash#2983: a background wrapper supervising a SIMPLE
        // foreground command must be as transparent to addressed
        // signals as it already is for a pipeline (rubash#2626,
        // pipeline_exec's publish): publish this child as the relay
        // target for exactly the span of this wait. Without it, a
        // group-delivered SIGINT (the bats CTRL-C shape: `kill
        // -SIGINT -- -$!` against the wrapper's process group) kills
        // the wrapper — the relay, finding no target, restores the
        // saved disposition and re-raises — and the rubash#737
        // PDEATHSIG arm then SIGKILLs the script child before its
        // own INT trap can run (bats file_setup_teardown #8:
        // teardown_file never executes, the teardown log is never
        // written). GNU has no wrapper interposed: the delivery
        // reaches the script process and its trap runs. The guard
        // is inert outside wrapper-role processes (and off unix).
        #[cfg(not(unix))]
        {
            // jobs.c:3064 wait_for blocks in waitchld — reaping any
            // dead child — and ends in notify_and_cleanup (jobs.c:3385
            // -> cleanup_dead_jobs -> execute_cmd.c:2225 coproc_reap):
            // a foreground external wait is both a reap-observation
            // and a coproc-disposal point, so both marks move here
            // exactly as the unix arm's note below does. The missing
            // note left a dead coproc's <name>/<name>_PID bound across
            // a real spawned command on Windows (rubash#3948).
            self.note_foreground_wait();
            // rubash#3467: this wait is the foreground job's — the one
            // a console ^Z addresses (jobs.c:2400 give_terminal_to);
            // see foreground_stop_window for when the channel is live.
            let stop_window = self.foreground_stop_window();
            let quit_window = self.foreground_quit_window();
            const SLICE: std::time::Duration = std::time::Duration::from_millis(50);
            loop {
                if let Err(err) = crate::fault_injection::maybe_inject_wait_eintr() {
                    if err.kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    return Err(ExecuteError::IoError(err));
                }
                if let Some(status) =
                    crate::fd::wait_child_slice(child, SLICE).map_err(ExecuteError::IoError)?
                {
                    // rubash#1776: sample the reaped child's CPU for the
                    // Windows CHILDREN half while its handle is live.
                    super::read_helpers::note_reaped_child_cpu(child);
                    return Ok(status);
                }
                if let Err(error) = self.observe_signals_while_blocked() {
                    // Untrapped SIGINT (console CTRL_C via note_console_ctrl_c,
                    // or a mailbox delivery) aborts the wait. Reap the child so
                    // it does not linger when the console event did not kill it.
                    let _ = child.kill();
                    let _ = child.wait();
                    super::read_helpers::note_reaped_child_cpu(child);
                    return Err(error);
                }
                // rubash#3467: the console ^Z reached this job — the
                // stop waitchld's WUNTRACED report delivers
                // (jobs.c:4077). A stop that could not land (the child
                // finished in the race, or the suspend failed) leaves
                // the wait running: the ^Z is lost like a stop the
                // terminal never delivered, and the next slice reaps.
                if stop_window
                    .as_ref()
                    .is_some_and(|window| window.take_request())
                {
                    if let Some(status) = self.windows_stop_fg_child(child, command) {
                        return Ok(status);
                    }
                }
                // rubash#4607: the console Ctrl-\ reached this foreground
                // child — terminate it as a SIGQUIT death ($?=131, Quit
                // notice) while keeping the interactive shell alive.
                if quit_window
                    .as_ref()
                    .is_some_and(|window| window.take_request())
                {
                    if let Some(status) = self.windows_quit_fg_child(child, command)? {
                        return Ok(status);
                    }
                }
            }
        }
        #[cfg(unix)]
        {
            let _ = command;
            // GNU jobs.c:3086-3102 wait_for installs wait_sigint_handler
            // for the wait: the handler only records (trap.c
            // trap_handler sets pending_traps[SIGINT]) instead of dying,
            // and after the wait the shell reports the dead child's
            // 128+SIGINT status and continues. Without this, SIG_DFL
            // kills an interactive shell inside waitpid on Ctrl-C
            // (rubash#1250; GNU survives with rc=130). Non-interactive
            // shells keep SIG_DFL and die like GNU scripts do.
            let sigint_guard = ForegroundWaitSigintGuard::hold_if_interactive_untrapped(self);
            // rubash#2729: a non-interactive shell gets GNU's other
            // arm — wait_for installs wait_sigint_handler for EVERY
            // non-job-controlled foreground wait (jobs.c:3088-3102,
            // `job_control == 0`; a rubash foreground child shares the
            // shell's pgrp), so a shell-only SIGINT records instead of
            // dying mid-wait, and the wait's tail adjudicates it by
            // the child's outcome.
            let script_guard = ForegroundWaitSigintGuard::hold_for_script_wait(self);
            // rubash#4630: publish the wrapper relay target AFTER
            // `hold_for_script_wait` arms SIGINT on the mailbox handler.
            // That keeps non-SIGINT signals (SIGTERM/SIGHUP/SIGUSR*) relayed
            // to `child.id()` while letting `hold_for_script_wait` own SIGINT
            // via WCE: a group `kill -SIGINT -- -$pid` delivers SIGINT once
            // to `child` directly without the wrapper dying (PDEATHSIG) AND
            // without the wrapper relaying a duplicate second SIGINT to `child`
            // (which made `issue2983` run its INT trap twice).
            let _wrapper_relay_guard = crate::signals::WrapperRelayTargetGuard::publish(child.id());
            self.note_foreground_wait();
            // rubash#1990: with the guard armed (interactive, untrapped),
            // wait in slices so a recorded terminal SIGINT can be
            // forwarded to a child the group delivery never reached;
            // unarmed waits drain the mailbox between slices instead
            // (rubash#3284: a plain blocking waitpid never observes a
            // recorded terminating delivery until the child ends).
            let status = if sigint_guard.is_armed() {
                wait_fg_child_sliced(child, &sigint_guard)?
            } else if script_guard.records_for_script() {
                let mut sigint_received = false;
                let status = wait_fg_child_recording(self, child, &mut sigint_received)?;
                // rubash#4630: release the foreground SIGINT hold before
                // adjudicating `sigint_received`, and drain any SIGINT that
                // landed in the kernel mailbox between `waitpid` returning and
                // `release_fg_sigint` restoring SIG_DFL.
                let released_sigint = script_guard.release_and_take_sigint();
                if released_sigint {
                    sigint_received = true;
                }
                // jobs.c:4157-4163 + 4410ff wait_for cleanup: the
                // recorded shell-side SIGINT acts only when the job
                // itself died by SIGINT (child_caught_sigint == 0).
                // Trapped, the pending trap runs at the next boundary
                // (maybe_call_trap_handler). Untrapped, the restored
                // SIG_DFL means termsig_handler (sig.c:590): EXIT trap,
                // then kill_shell re-raises so the shell dies BY
                // SIGINT. A child that exited normally or by another
                // signal (child_caught_sigint == 1) discards the
                // delivery only while SIGINT is untrapped — the
                // script continues with the child's own status. When
                // SIGINT is trapped, the delivery is instead re-queued
                // so the trap runs at the boundary (the else-if branch
                // below; jobs.c:4384-4396, oracle-verified for both the
                // survived-child and died-by-another-signal cases).
                if sigint_received {
                    let trapped = crate::builtins::trap::get_trap_action(
                        &self.shell_state.env_vars,
                        "SIGINT",
                    );
                    if crate::executor::wait_status::exit_status_signal(&status)
                        == Some(libc::SIGINT)
                    {
                        if trapped.is_some() {
                            crate::signals::requeue_pending_signals(vec![libc::SIGINT]);
                        } else {
                            if self.comsub_drain_permit.get() {
                                // GNU jobs.c:3337-3351: inside SUBSHELL_COMSUB
                                // with SIGINT untrapped, the subshell dies by
                                // SIGINT and hands the signal back to the
                                // parent (subst.c:7449-7465).
                                self.comsub_termsig_pending.set(Some(libc::SIGINT));
                            }
                            self.termsig_death_trap_status = Some(self.exit_code);
                            self.exit_code = 128 + libc::SIGINT;
                            self.termsig_death_pending = Some(libc::SIGINT);
                            return Err(ExecuteError::ExitCode(128 + libc::SIGINT));
                        }
                    } else if trapped.as_deref().is_some_and(|action| !action.is_empty())
                        || self.comsub_drain_permit.get()
                    {
                        // jobs.c:4384-4396: non-interactive shell received SIGINT
                        // while waiting for a foreground job that caught/ignored it
                        // (child_caught_sigint != 0) and SIGINT is trapped — run
                        // the trap handler at the boundary without treating the job
                        // as interrupted. Inside a comsub conduit, forward SIGINT
                        // so the parent's boundary poll adjudicates its trap.
                        crate::signals::requeue_pending_signals(vec![libc::SIGINT]);
                    }
                }
                status
            } else {
                wait_fg_child_draining(self, child)?
            };
            // rubash#1639: the foreground job died by SIGINT in an
            // interactive reader session with SIGINT untrapped — GNU
            // jobs.c's waitchld tail (the job_control/IS_FOREGROUND/
            // WTERMSIG==SIGINT block) does ADDINTERRUPT there, and
            // the executing list throws to the top-level reader,
            // discarding the rest of the line instead of continuing
            // it with the 130 status. No shell-side receipt is
            // required under job control: the job's own SIGINT death
            // is the verdict. (Without job control the shell shares
            // the child's process group, the same ^C is what the
            // guard recorded, and the verdict is identical.) Mark the
            // event; the list boundary converts it (the callers still
            // record the 130 status from this ExitStatus first).
            if sigint_guard.is_armed()
                && crate::executor::wait_status::exit_status_signal(&status) == Some(libc::SIGINT)
            {
                self.fg_sigint_unwind = true;
            }
            Ok(status)
        }
    }

    /// rubash#3467 (Windows only): stop the foreground external child
    /// the console ^Z addressed — the non-unix twin of the unix wait's
    /// WUNTRACED stop report. Suspends the child (the kill builtin's
    /// Windows `signal_process` STOP path), parks a duplicated handle
    /// in `background_children` (the caller's `Child` is dropped when
    /// the wait returns), and applies the shared stop bookkeeping. A
    /// stop is neither a death nor a list discard: GNU continues the
    /// list after it (jobs.c:3243 — verified against bash 5.2 in a
    /// pty: `sleep 5; echo CONTINUED` + ^Z prints the stop notice and
    /// still runs CONTINUED), so the stopped status is a plain 128+20
    /// (jobs.c:3220-3221). Returns that status on success, the child's
    /// natural status when it finished before the suspend could land,
    /// and `None` when the stop could not materialize at all (the
    /// handle could not be duplicated, or the suspend failed on a live
    /// child) — the caller then keeps waiting, the child untouched.
    #[cfg(not(unix))]
    fn windows_stop_fg_child(
        &mut self,
        child: &mut std::process::Child,
        command: &str,
    ) -> Option<std::process::ExitStatus> {
        use std::os::windows::io::{AsRawHandle, FromRawHandle};
        use std::os::windows::process::ExitStatusExt;
        let stop = crate::signals::SIGTSTP_NUMBER;
        let pid = child.id();
        // Duplicate the handle BEFORE suspending: the duplicate keeps
        // the suspended process waitable for fg/bg/wait after the
        // caller drops `child`, and failing to get one must leave the
        // child running — a suspended child nobody can resume would
        // wedge this very wait.
        let raw = crate::fd::duplicate_handle(child.as_raw_handle() as crate::fd::HANDLE).ok()?;
        let owned = unsafe {
            std::os::windows::io::OwnedHandle::from_raw_handle(
                raw as std::os::windows::io::RawHandle,
            )
        };
        if crate::signals::send_signal(pid, stop).is_err() {
            // No thread changed state (the Windows STOP path fails
            // only then): the child most likely finished in the race
            // between the last slice poll and the suspend, and a
            // finished child reports its natural status, not a stop.
            // Otherwise it keeps running. `owned` closes the duplicate
            // either way.
            return child.try_wait().ok().flatten();
        }
        self.windows_mark_fg_stopped(pid, command, stop);
        self.background_children
            .insert(pid, crate::fd::SpawnedChild::from_owned_handle(owned, pid));
        Some(std::process::ExitStatus::from_raw((128 + stop) as u32))
    }

    /// rubash#4607 (Windows only): terminate a foreground external child on
    /// console `Ctrl-\` (`SIGQUIT`), emit the synchronous `Quit` notice, and
    /// synthesize exit status `128 + SIGQUIT` (`131`). If the child already
    /// exited in the race before termination, report its natural exit status.
    #[cfg(not(unix))]
    fn windows_quit_fg_child(
        &mut self,
        child: &mut std::process::Child,
        command: &str,
    ) -> Result<Option<std::process::ExitStatus>, ExecuteError> {
        use std::os::windows::process::ExitStatusExt;
        if let Some(natural) = child.try_wait().map_err(ExecuteError::IoError)? {
            super::read_helpers::note_reaped_child_cpu(child);
            return Ok(Some(natural));
        }
        let quit = crate::signals::SIGQUIT_NUMBER;
        let pid = child.id();
        let _ = child.kill();
        let _ = child.wait();
        super::read_helpers::note_reaped_child_cpu(child);
        self.print_fg_signal_notice_now(pid, quit, command.to_string())?;
        Ok(Some(std::process::ExitStatus::from_raw(
            (128 + quit) as u32,
        )))
    }

    /// rubash#2398: the interactive foreground wait with job control
    /// live (see job_control_wait for the gate). GNU's shape: the
    /// child was made a process-group leader at spawn (jobs.c:2390),
    /// wait_for operates on a registered job (jobs.c:3064), the
    /// terminal belongs to the child's pgrp for the whole wait
    /// (give_terminal_to, jobs.c:4999 — handed over at jobs.c:2400
    /// for a fresh job, reclaimed for shell_pgrp at jobs.c:3253), and
    /// waitchld waits with WUNTRACED (jobs.c:4077), so a stop is a
    /// wait outcome, not a hang: the job is marked Stopped, becomes
    /// current, and the wait's verdict is 128 + the stop signal
    /// (jobs.c:3243). A completed foreground job is deleted from the
    /// table at once; a stopped one stays — listed by `jobs`,
    /// resumable by fg/bg — with its child handle parked in
    /// background_children, the same runtime slot background jobs use.
    #[cfg(unix)]
    fn wait_fg_child_job_control(
        &mut self,
        mut child: std::process::Child,
        command: String,
        stage_commands: Vec<String>,
    ) -> Result<std::process::ExitStatus, ExecuteError> {
        use std::os::unix::process::ExitStatusExt;
        let pid = child.id();
        self.shell_state.job_table.register_process_with_stages(
            pid,
            command,
            false,
            pid,
            stage_commands,
        );
        self.shell_state.job_table.set_job_control(pid, true);
        self.note_foreground_wait();
        let Some(tty) = super::job_control_wait::controlling_tty() else {
            // The gate saw a tty a moment ago; if it is gone, degrade
            // to the plain wait rather than stranding the child.
            let status = child.wait().map_err(ExecuteError::IoError)?;
            self.shell_state.job_table.remove_job_by_pid(pid);
            return Ok(status);
        };
        super::job_control_wait::give_terminal_to(&tty, pid as i32);
        // GNU wait_for installs the recording SIGINT handler for the
        // wait (jobs.c:3086-3102, see wait_external_child): with the
        // terminal handed over, a terminal ^C reaches only the job,
        // so a shell-side SIGINT arrival during the wait is forwarded
        // to the job's group by the poll below, once — the
        // wait_fg_child_sliced discipline (rubash#1990).
        let sigint_guard = ForegroundWaitSigintGuard::hold_if_interactive_untrapped(self);
        enum FgWaitOutcome {
            Exited(std::process::ExitStatus),
            Stopped(i32),
        }
        let mut forwarded = false;
        let outcome: Result<FgWaitOutcome, std::io::Error> = loop {
            if let Err(err) = crate::fault_injection::maybe_inject_wait_eintr() {
                if err.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                break Err(err);
            }
            // rubash#4332: block in waitpid (WUNTRACED) instead of
            // polling it — the kernel wakes the wait at the child's
            // exit or stop, and a handled delivery interrupts it.
            // The forward drain runs before each block, so a SIGINT
            // recorded during the spawn is forwarded first, and one
            // recorded mid-wait is forwarded on the EINTR wake.
            if sigint_guard.is_armed() && !forwarded && fg_forward_drain(&sigint_guard) {
                forward_sigint_to_fg_child(pid as i32);
                forwarded = true;
            }
            let mut raw: libc::c_int = 0;
            let waited = unsafe { libc::waitpid(pid as i32, &mut raw, libc::WUNTRACED) };
            if waited == pid as i32 {
                if libc::WIFSTOPPED(raw) {
                    break Ok(FgWaitOutcome::Stopped(libc::WSTOPSIG(raw)));
                }
                break Ok(FgWaitOutcome::Exited(std::process::ExitStatus::from_raw(
                    raw,
                )));
            }
            if waited < 0 {
                let error = std::io::Error::last_os_error();
                match error.raw_os_error() {
                    Some(libc::EINTR) => {}
                    Some(libc::ECHILD) => {
                        // Nobody else waits on this child; an ECHILD
                        // here means its state was already collected
                        // through the handle — take the handle's word.
                        match child.wait() {
                            Ok(status) => break Ok(FgWaitOutcome::Exited(status)),
                            Err(error) => break Err(error),
                        }
                    }
                    _ => break Err(error),
                }
            }
        };
        // jobs.c:3253: the shell takes its terminal back on every way
        // out of the wait — exit, signal death, stop, or error.
        super::job_control_wait::give_terminal_to(&tty, super::job_control_wait::shell_pgrp());
        match outcome {
            Ok(FgWaitOutcome::Exited(status)) => {
                self.shell_state.job_table.remove_job_by_pid(pid);
                // rubash#1639, as in wait_external_child: a foreground
                // job's SIGINT death unwinds the executing list. Under
                // job control the verdict is the job's own death —
                // the terminal delivery never reached the shell.
                if sigint_guard.is_armed()
                    && crate::executor::wait_status::exit_status_signal(&status)
                        == Some(libc::SIGINT)
                {
                    self.fg_sigint_unwind = true;
                }
                Ok(status)
            }
            Ok(FgWaitOutcome::Stopped(stop_signal)) => {
                // waitchld's stop bookkeeping (jobs.c:4057): the
                // process and job go Stopped and the job becomes
                // current (the table's mark_stopped does all three);
                // flipping it to a background-listed job is what lets
                // jobs/fg/bg/wait resolve it from here on.
                self.shell_state
                    .job_table
                    .mark_stopped(pid, Some(stop_signal));
                if let Some(job_id) = self.shell_state.job_table.job_id_for_pid(pid) {
                    if let Some(entry) = self.shell_state.job_table.jobs.get_mut(&job_id) {
                        entry.foreground = false;
                        entry.background = true;
                    }
                }
                // rubash#2851: GNU jobs.c:4335-4343
                // set_job_status_and_cleanup — a job stopped by SIGTSTP
                // with loop_level > 0 sets `breaking = loop_level`.
                // Only SIGTSTP sets it (SIGTTIN/SIGTTOU never do).
                // The wait reads the WAITING shell's level across the
                // fork: loop_depth is already 0 inside functions and
                // subshells (GNU execute_cmd.c:5359/:1642), so the live
                // depth alone undercounts a stop inside a subshell in a
                // loop — the enclosing loops are banked in
                // subshell_saved_loop_depth (live + 1 per boundary,
                // accumulated at each subshell entry). The count is
                // consumed one level per enclosing loop driver and one
                // per subshell boundary crossed; the list walker
                // suppresses further commands while it stands (GNU
                // execute_cmd.c:635). A stop at top level (0 + 0) sets
                // nothing: the plain list continues, per the oracle. A
                // stop inside a plain function body also reads 0 — the
                // function frame reset the live depth and banked
                // nothing — so the loop continues (r70 boundary).
                if stop_signal == libc::SIGTSTP {
                    let depth =
                        self.shell_state.subshell_saved_loop_depth + self.shell_state.loop_depth;
                    if depth > 0 {
                        self.stopped_loop_breaking = depth;
                    }
                }
                // The stop notice prints here, as the wait completes
                // (jobs.c:3385) — see format_stopped_job_notice for
                // why it cannot ride the boundary flush. GNU
                // jobs.c:4690-4691 notify_of_job_status prints a
                // leading "\n" before the JSTOPPED job line
                // (rubash#2834): without it the echoed ^Z glues onto
                // the notice (`^Z[1]+  Stopped`).
                if let Some(line) = self.format_stopped_job_notice(pid) {
                    // rubash#2929: the stop notice is a shell
                    // diagnostic — it follows the shell's current fd-2
                    // binding (see report_pending_signal_notices).
                    self.write_diagnostic_fd2(b"\n");
                    self.write_diagnostic_fd2(line.as_bytes());
                }
                self.background_children
                    .insert(pid, crate::fd::SpawnedChild::from(child));
                // jobs.c:3243: the wait's verdict for a stopped job
                // is 128 + the stop signal, encoded as a plain exit
                // status so the shared post-wait handling records
                // exactly that $? and no signal-death notice.
                Ok(std::process::ExitStatus::from_raw((128 + stop_signal) << 8))
            }
            Err(error) => {
                self.shell_state.job_table.remove_job_by_pid(pid);
                Err(ExecuteError::IoError(error))
            }
        }
    }

    /// rubash#1497: execution-time gates for tail exec replacement,
    /// mirroring GNU builtins/evalstring.c:106 should_optimize_fork as
    /// re-checked when the command runs (a trap armed by an earlier
    /// command of the same -c string still blocks the replacement),
    /// plus this port's capture bookkeeping: replacement is only sound
    /// when the prepared Command inherits the process's own stdio, no
    /// capture drain or deferred fd writeback is pending, and no
    /// virtual stdin text waits in this process's memory. The DEBUG
    /// trap does NOT block (it is not a signal trap; it still fires
    /// before the command, in the shell), and neither does a RETURN
    /// trap at top level (variable_context == 0 there).
    #[cfg(unix)]
    /// rubash#1832: the state-only half of the exec-replace tail
    /// conditions — everything `exec_replace_tail_ready` checks that
    /// depends on the dispatch stamp and shell state alone, not on
    /// the resolved program, the stdio plan, or the dev-fd
    /// materialization. The env emulation folds the SHLVL adjustment
    /// into its composition under this gate (the composition is what
    /// env receives, and GNU adjusts before building it); the spawn
    /// seam still re-checks the full predicate before replacing.
    fn exec_replace_tail_state_ready(&self) -> bool {
        if self.exec_replace_dispatch_stamp.get() == 0 {
            return false;
        }
        if self.invocation_interactive() {
            return false;
        }
        if self
            .shell_state
            .env_vars
            .contains_key(crate::executor::types::FUNCTION_STDIN)
            || self.virtual_fd_stdin_remaining(0).is_some()
        {
            return false;
        }
        self.nofork_spawn_traps_allow()
    }

    /// rubash#3932: the trap gate GNU's should_optimize_fork applies
    /// (builtins/evalstring.c:106-117): EXIT/ERROR trap presence blocks
    /// (`trap '' EXIT` counts — trap.c signal_is_trapped), and any real
    /// signal trap blocks via any_signals_trapped (trap.c:650, which
    /// skips ignored dispositions and the pseudo-signal slots); the
    /// DEBUG/RETURN pseudo traps do not block (a forked child's
    /// reset_or_restore_signal_handlers clears them without functrace,
    /// trap.c:1458-1464). get_trap_action is reset-aware, so a
    /// parent-set trap inside a reset subshell child reads as unset —
    /// exactly the child-side state the mark consults.
    pub(in crate::executor) fn nofork_spawn_traps_allow(&self) -> bool {
        Self::nofork_spawn_traps_allow_in(&self.shell_state.env_vars)
    }

    /// rubash#3932: the same gate evaluated against the shape the forked
    /// comsub child would see — the shortcut spawner runs at expansion
    /// time on the parent executor, but GNU consults should_suppress_fork
    /// in the forked child whose trap table was reset
    /// (trap.c reset_or_restore_signal_handlers), so a parent-set trap
    /// must not block while one armed inside the body would.
    pub(in crate::executor) fn nofork_spawn_traps_allow_for_subshell_child(&self) -> bool {
        let mut child_table = self.shell_state.env_vars.clone();
        crate::builtins::trap::reset_for_subshell_child(&mut child_table);
        Self::nofork_spawn_traps_allow_in(&child_table)
    }

    fn nofork_spawn_traps_allow_in(env: &crate::shell::var_table::VarTable) -> bool {
        // EXIT and ERR traps block by presence (GNU signal_is_trapped
        // counts `trap ''` too); get_trap_action is reset-aware.
        if crate::builtins::trap::get_trap_action(env, "EXIT").is_some()
            || crate::builtins::trap::get_trap_action(env, "ERR").is_some()
        {
            return false;
        }
        // Any real signal trap blocks, again by presence. Pseudo
        // signals and bookkeeping keys share the trap prefix without
        // being signal traps.
        let reset = env
            .get(crate::builtins::trap::TRAP_RESET)
            .map(String::as_str)
            .unwrap_or("");
        for key in env.keys() {
            let Some(signal) = key.strip_prefix(crate::builtins::trap::TRAP_PREFIX) else {
                continue;
            };
            match signal {
                "EXIT" | "ERR" | "ERROR" | "DEBUG" | "RETURN" | "RESET" | "ORIG_IGN" => {}
                _ if reset.split(':').any(|name| name == signal) => {}
                // GNU excludes ignored signals from any_signals_trapped
                // (trap.c:655 `(sigmodes[i] & SIG_IGNORED) == 0`): an
                // empty trap action — `trap '' SIG`, or the async child's
                // SIGINT/SIGQUIT disposition bookkeeping — is an ignored
                // signal, not a user trap, and must not block the mark.
                _ if env.get(key).is_some_and(|action| action.is_empty()) => {}
                _ => return false,
            }
        }
        true
    }

    /// rubash#3932: whether the armed nofork face may adjust the child's
    /// SHLVL at this spawn — the trap-gated faces consult the live trap
    /// state (GNU re-consults should_optimize_fork for a paren body's
    /// connection tail at execute_connection time, execute_cmd.c
    /// 2886/2956, so a trap an earlier body command armed blocks); the
    /// async faces are unconditional (execute_cmd.c:4553 marks
    /// CMD_NO_FORK in the forked async child without a shape or trap
    /// consult).
    pub(in crate::executor) fn nofork_spawn_adjust_allowed(&self) -> bool {
        if self.nofork_spawn_dispatch_stamp.get() == 0 {
            return false;
        }
        if self.nofork_spawn_face_unconditional.get() {
            return true;
        }
        if self.nofork_spawn_face_child_trap_reset.get() {
            return self.nofork_spawn_traps_allow_for_subshell_child();
        }
        self.nofork_spawn_traps_allow()
    }

    /// rubash#3932: the exported level for a nofork-face spawn — GNU
    /// adjust_shell_level(-1) reads the CURRENT SHLVL variable and
    /// clamps at 0 (variables.c:849-892); in the forked child faces the
    /// command's own prefix temp assignments are already bound into the
    /// child's variable table, so the current value is the one the
    /// adjustment reads (GNU `SHLVL=9 ( printenv SHLVL )` exports 8).
    pub(in crate::executor) fn nofork_spawn_adjusted_shlvl(&self) -> String {
        self.current_shlvl_value()
            .saturating_sub(1)
            .max(0)
            .to_string()
    }

    /// rubash#3932: platform-neutral form of the exec-replace tail state
    /// gate (the -c tail stamp's interactive/trap/FUNCTION_STDIN
    /// conditions) for the plain-spawn seam; unix-only because the -c
    /// exec replacement itself is.
    #[cfg(unix)]
    fn exec_replace_tail_state_ready_any(&self) -> bool {
        self.exec_replace_tail_state_ready()
    }

    #[cfg(not(unix))]
    fn exec_replace_tail_state_ready_any(&self) -> bool {
        false
    }

    #[cfg(unix)]
    fn exec_replace_tail_ready(
        &self,
        cmd: &CommandNode,
        program: &Path,
        dev_ops: &crate::executor::dev_fd_operands::DevOperandMaterialization,
    ) -> bool {
        // rubash#4211: process replacement is a process-owner-only
        // operation. The standalone binary opts in because its process
        // IS the shell; embedded Sessions never do, and fork-copy
        // executors share a process that must survive them. This gate
        // is the last invariant before `Command::exec` / the fallback
        // `std::process::exit`, so it must stand here even though the
        // -c tail stamp is normally armed only by main.rs.
        if !crate::builtins::exec::process_replacement_enabled() || !self.owns_process_image {
            return false;
        }
        if !self.exec_replace_tail_state_ready() {
            return false;
        }
        if !crate::executor::path::program_execs_directly(program) {
            return false;
        }
        // CapturePipe means the parent must drain the child's output
        // itself — impossible after a process replacement.
        // LiveHandles is the opposite shape: the prepared Command
        // already carries the real destination handles (files, pipes,
        // fd-table bindings), which an exec inherits unchanged, and
        // the parent's only post-spawn duty was the wait.
        if matches!(
            self.external_stdio_outcome,
            Some(super::external_redirects::ExternalStdioOutcome::CapturePipe(..))
        ) || self.external_needs_fd_copy_capture(cmd)
        {
            return false;
        }
        if dev_ops.has_deferred_flushes() {
            return false;
        }
        true
    }

    /// rubash#1497: GNU execute_cmd.c:5813-5819 — on the nofork path
    /// the shell decrements its level (adjust_shell_level(-1)) before
    /// building the export environment, so the replaced process sees
    /// the level the shell itself inherited. The adjustment reads the
    /// CURRENT SHLVL variable (prefix temp assignments are not yet
    /// committed when execute_disk_command runs), clamps at 0, and the
    /// variable is (re)created in the child environment even when the
    /// shell variable is absent or unexported.
    /// rubash#1497: the shell's current SHLVL as a number — an absent
    /// or unparseable value counts as 0 (GNU adjust_shell_level works
    /// on the variable's numeric value; see execute_cmd.c:5819).
    pub(in crate::executor) fn current_shlvl_value(&self) -> i64 {
        self.shell_state
            .env_vars
            .get("SHLVL")
            .and_then(|value| value.trim().parse().ok())
            .unwrap_or(0)
    }

    #[cfg(not(unix))]
    fn exec_replace_adjusted_shlvl(&self) -> String {
        // The -c tail exec replacement is unix-only (rubash#1497); on
        // non-unix the -c tail stamp never arms, so this read is a
        // defensive fallback that mirrors the unix adjustment.
        self.current_shlvl_value()
            .saturating_sub(1)
            .max(0)
            .to_string()
    }

    #[cfg(unix)]
    fn exec_replace_adjusted_shlvl(&self) -> String {
        // GNU reads the CURRENT variable, which never includes the
        // tail command's own prefix temp assignments; this port has
        // committed them into env_vars by spawn time, so the value
        // frozen at dispatch (exec_replace_shlvl_snapshot) is the one
        // to adjust. The live read remains as a defensive fallback.
        let current = self
            .exec_replace_shlvl_snapshot
            .get()
            .unwrap_or_else(|| self.current_shlvl_value());
        (current - 1).max(0).to_string()
    }

    /// rubash#1626/#1688: the ambient-fd pin table for one external
    /// child — (parent descriptor, slot) for every fd-table entry >= 3
    /// backed by a real descriptor (a File endpoint, or a coproc
    /// endpoint's raw descriptor), for `pin_ambient_fds_in_child` to
    /// dup2 onto the slot numbers between fork and exec. GNU forks every
    /// external child — simple command or pipeline element alike
    /// (execute_cmd.c:2620 execute_pipeline) — from the shell, so the
    /// child inherits the shell's descriptors at their numbers; the pin
    /// mirrors that inheritance for the table's CLOEXEC descriptors.
    /// Slots the command itself redirects are skipped — the command's
    /// binding is the more local one and travels its own pins / the env
    /// channel — except an injected group redirect, whose binding this
    /// entry already IS. Shared by spawn_external_process and the
    /// pipeline spawn loops, which build their stage processes by hand.
    /// rubash#3198: stamp a spawn with the session cwd — THE one funnel
    /// every `Command` birth in the executor goes through (foreground,
    /// pipeline stages, compounds, comsub shortcut, procsub respawn,
    /// fallbacks). GNU never re-resolves the cwd at spawn: cd moves the
    /// process cwd itself (builtins/cd.def cd_builtin -> chdir) and
    /// execute_cmd.c's execute_disk_command forks a child that simply
    /// inherits it, so a cwd whose directory has since been unlinked
    /// stays valid for the child. Under G-02 the process cwd is not
    /// the session's, so the stamp cannot be dropped in general — but
    /// `Command::current_dir(path)` re-resolves the path string in the
    /// child and fails ENOENT for a deleted directory, refusing the
    /// spawn entirely (rc 127 for every external command).
    ///
    /// The stamp therefore works in two modes:
    /// - Path resolvable (the overwhelming common case): refresh the
    ///   ShellState cwd anchor if it does not already name this exact
    ///   directory inode, then stamp by path exactly as before.
    ///   rubash#3275: "resolvable" here is the identity verdict of
    ///   session_cwd_path_resolves — a path recreated around a
    ///   stationary session (same spelling, different inode) counts
    ///   as NOT resolvable and takes the anchor mode below, so the
    ///   child is born in the session's dead inode, not the ghost.
    /// - Path NOT resolvable but the anchor names this cwd (the
    ///   directory was entered while it existed, then deleted): on
    ///   Unix, register a pre_exec fchdir onto the anchor handle —
    ///   the child lands in the very inode GNU's child would inherit,
    ///   so absolute operands run, `.` is the (empty) deleted
    ///   directory, and `..` still resolves to its real parent. On
    ///   non-Unix targets, and on Unix when no anchor exists (the cwd
    ///   was never observed while resolvable), leave the child
    ///   unstamped: inheriting the process cwd is wrong in detail but
    ///   strictly better than refusing every spawn, and it is the
    ///   fallback the issue sanctions for the unanchored case.
    pub(in crate::executor) fn stamp_spawn_cwd(&self, process: &mut Command) {
        let cwd = self.shell_state.cwd.clone();
        if self.session_cwd_path_resolves(&cwd) {
            // rubash#4471: CreateProcessW's lpCurrentDirectory keeps the
            // MAX_PATH limit and rejects the \\?\ form, so a deep session
            // cwd crosses this boundary as a shallow junction alias (a
            // shallow cwd passes through unchanged).
            process.current_dir(spawn_cwd_for_command(&cwd));
            // load-bearing on unix: the cfg(unix) anchor block below must
            // not run once the cwd was stamped by path (clippy sees this
            // as a needless tail return on windows-only builds).
            #[allow(clippy::needless_return)]
            return;
        }
        // The path no longer resolves. Spend the anchor if it names
        // this cwd; otherwise fall through unstamped (see above).
        #[cfg(unix)]
        {
            let anchor_fd = {
                let anchor = self.shell_state.cwd_anchor.borrow();
                anchor.as_ref().and_then(|anchor| {
                    if anchor.path == cwd {
                        use std::os::unix::io::AsRawFd;
                        Some(anchor.dir.as_raw_fd())
                    } else {
                        None
                    }
                })
            };
            if let Some(fd) = anchor_fd {
                use std::os::unix::process::CommandExt;
                // SAFETY: the closure runs in the forked child before
                // exec and only fchdir's onto a descriptor the parent
                // holds open in the anchor (the Arc<File> outlives the
                // spawn call); fchdir is async-signal-safe.
                unsafe {
                    process.pre_exec(move || {
                        if libc::fchdir(fd) == 0 {
                            Ok(())
                        } else {
                            Err(std::io::Error::last_os_error())
                        }
                    });
                }
            }
        }
    }

    /// rubash#3286: stamp_spawn_cwd's decision as data, for the exec
    /// spawn faces — their Command is built inside builtins/exec.rs
    /// (external_exec_process) where the anchor cannot be borrowed,
    /// so the stamp rides ChildFdSetup and the builder replays it.
    /// Same three outcomes as the Command-face stamp: a resolving cwd
    /// keeps `current_dir`; a dead cwd the anchor names becomes the
    /// pre_exec fchdir onto the anchor fd; a dead cwd no anchor names
    /// stays unstamped (the process-cwd fallback stamp_spawn_cwd
    /// documents — strictly better than a guaranteed-ENOENT
    /// `current_dir` on the dead spelling).
    pub(in crate::executor) fn spawn_cwd_stamp(&self) -> ChildCwdStamp {
        let cwd = self.shell_state.cwd.clone();
        if self.session_cwd_path_resolves(&cwd) {
            return ChildCwdStamp::Path;
        }
        #[cfg(unix)]
        {
            match self.session_cwd_anchor_fd() {
                Some(fd) => ChildCwdStamp::AnchorFd(fd),
                None => ChildCwdStamp::Unstamped,
            }
        }
        #[cfg(not(unix))]
        {
            ChildCwdStamp::Unstamped
        }
    }

    /// rubash#3198: make the ShellState cwd anchor name `cwd` if it
    /// still resolves to a directory; returns whether `cwd` resolves.
    /// A directory that was deleted and RECREATED at the same path is
    /// a different inode: the (dev, ino) comparison re-opens the
    /// anchor so a later deletion anchors the new directory, not the
    /// ghost.
    ///
    /// rubash#3275: this is the ADOPT refresh — its callers are the
    /// cd funnels (through refresh_cwd_anchor), where the session HAS
    /// moved and adopting the inode the path now names is the whole
    /// point. The spawn stamp and the anchored read must NOT use it:
    /// a session that never moved stays in its anchor's inode even
    /// when the path is recreated around it, so those faces ask
    /// session_cwd_path_resolves instead (the fallback there reaches
    /// this refresh only when no anchor names the cwd and there is
    /// nothing to compare against).
    pub(in crate::executor) fn refresh_cwd_anchor_for(&self, cwd: &std::path::Path) -> bool {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let Ok(meta) = std::fs::metadata(cwd) else {
                return false;
            };
            if !meta.is_dir() {
                return false;
            }
            let fresh = {
                let anchor = self.shell_state.cwd_anchor.borrow();
                match anchor.as_ref() {
                    Some(anchor) if anchor.path == cwd => anchor
                        .dir
                        .metadata()
                        .is_ok_and(|held| held.dev() == meta.dev() && held.ino() == meta.ino()),
                    _ => false,
                }
            };
            if !fresh && unsafe { libc::sysconf(libc::_SC_OPEN_MAX) } > 64 {
                if let Ok(dir) = std::fs::File::open(cwd).map(crate::fd::move_file_to_high_fd) {
                    *self.shell_state.cwd_anchor.borrow_mut() =
                        Some(crate::shell::state::CwdAnchor {
                            path: cwd.to_path_buf(),
                            dir: std::sync::Arc::new(dir),
                        });
                }
            }
            true
        }
        #[cfg(not(unix))]
        {
            std::fs::metadata(cwd).is_ok_and(|meta| meta.is_dir())
        }
    }

    /// rubash#3275: does the cwd path still resolve TO THE DIRECTORY
    /// THE SESSION SITS IN? The spawn stamp and the anchored read ask
    /// this; unlike refresh_cwd_anchor_for it never re-opens the
    /// anchor onto a different inode.
    ///
    /// GNU anchors the session in the inode, not the spelling: the
    /// process cwd IS the directory (cd.def's chdir), and the
    /// namespace may change around it without moving the session.
    /// So while an anchor is held for this exact cwd value, the path
    /// resolves for the session only if it still names the anchor's
    /// very (dev, ino). A directory deleted and RECREATED at the same
    /// path is a ghost: the comparison fails, the verdict is "does
    /// not resolve", and the caller spends the anchor (fchdir /
    /// openat) — the session's reads and children keep landing in
    /// the dead inode, exactly as GNU's do, until a cd funnel adopts
    /// the new directory through refresh_cwd_anchor_for.
    ///
    /// With no anchor naming this cwd there is no identity to
    /// compare against (the cwd was never observed while resolvable),
    /// so the verdict falls back to the plain refresh — resolvability
    /// with adoption, the pre-#3275 behaviour for that case.
    pub(in crate::executor) fn session_cwd_path_resolves(&self, cwd: &std::path::Path) -> bool {
        #[cfg(unix)]
        {
            // rubash#4325: per-command memo (see the field doc on
            // Executor::cwd_anchor_verdict_memo). The key is the cwd
            // path plus the anchor's Arc identity plus the preopened
            // generation: a `cd` moves the path, an anchor
            // replacement moves the identity, and the next command
            // moves the generation, so a stale verdict can never be
            // served to a command it does not belong to.
            let generation = self.preopened_generation.get();
            let anchor_identity = {
                let anchor = self.shell_state.cwd_anchor.borrow();
                anchor
                    .as_ref()
                    .map_or(0, |anchor| std::sync::Arc::as_ptr(&anchor.dir) as usize)
            };
            if let Some((memo_cwd, memo_anchor, memo_generation, verdict)) =
                &*self.cwd_anchor_verdict_memo.borrow()
            {
                if *memo_generation == generation
                    && *memo_anchor == anchor_identity
                    && memo_cwd == cwd
                {
                    return *verdict;
                }
            }
            let verdict = self.session_cwd_path_resolves_uncached(cwd);
            let anchor_identity = {
                let anchor = self.shell_state.cwd_anchor.borrow();
                anchor
                    .as_ref()
                    .map_or(0, |anchor| std::sync::Arc::as_ptr(&anchor.dir) as usize)
            };
            *self.cwd_anchor_verdict_memo.borrow_mut() =
                Some((cwd.to_path_buf(), anchor_identity, generation, verdict));
            verdict
        }
        #[cfg(not(unix))]
        {
            self.session_cwd_path_resolves_uncached(cwd)
        }
    }

    fn session_cwd_path_resolves_uncached(&self, cwd: &std::path::Path) -> bool {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let held = {
                let anchor = self.shell_state.cwd_anchor.borrow();
                anchor.as_ref().and_then(|anchor| {
                    if anchor.path == cwd {
                        anchor
                            .dir
                            .metadata()
                            .ok()
                            .map(|meta| (meta.dev(), meta.ino()))
                    } else {
                        None
                    }
                })
            };
            if let Some(identity) = held {
                return std::fs::metadata(cwd).is_ok_and(|meta| {
                    meta.is_dir() && meta.dev() == identity.0 && meta.ino() == identity.1
                });
            }
            self.refresh_cwd_anchor_for(cwd)
        }
        #[cfg(not(unix))]
        {
            // No inode anchor off Unix; resolvability is the only
            // question the stamp can ask there.
            self.refresh_cwd_anchor_for(cwd)
        }
    }

    /// rubash#3198: refresh the cwd anchor for the CURRENT session
    /// cwd (the cd funnels call this after a successful move, so the
    /// anchor exists even if the directory is deleted before the
    /// session's first spawn).
    pub(in crate::executor) fn refresh_cwd_anchor(&self) {
        let cwd = self.shell_state.cwd.clone();
        self.refresh_cwd_anchor_for(&cwd);
    }

    /// rubash#3268 (e): the anchor's raw fd when it names the CURRENT
    /// cwd field — stamp_spawn_cwd's extraction, for the one spawn
    /// face that builds a WhitelistedSpawn instead of a Command
    /// (execute_background_ast_command): the fd rides the spec and
    /// the spawner fchdirs the child into the inode when the field no
    /// longer resolves. None when no anchor names the field — that
    /// spawn then stays unstamped, as it was before this face had an
    /// anchor route at all. The fd is borrowed from the anchor's
    /// Arc<File>; the caller spends it inside the spawn call, while
    /// the anchor lives in the session state.
    #[cfg(unix)]
    pub(in crate::executor) fn session_cwd_anchor_fd(&self) -> Option<std::os::unix::io::RawFd> {
        let cwd = self.shell_state.cwd.clone();
        // Ask the two-state question first, exactly as the stamp
        // does: the ask lazily opens the anchor for a field that was
        // never observed while it resolved.
        let _ = self.session_cwd_path_resolves(&cwd);
        let anchor = self.shell_state.cwd_anchor.borrow();
        anchor.as_ref().and_then(|anchor| {
            if anchor.path == cwd {
                use std::os::unix::io::AsRawFd;
                Some(anchor.dir.as_raw_fd())
            } else {
                None
            }
        })
    }

    /// rubash#3198: the in-process half of the cwd anchor. Spawned
    /// children are served by stamp_spawn_cwd's fchdir, but a face
    /// that opens a file IN the shell process (the emulated external
    /// file builtins' operand reads) holds only the joined path
    /// string: session_path anchors a relative operand at the cwd
    /// FIELD, so once that directory is unlinked the joined spelling
    /// (`<cwd>/../f`) dies at its dead component in the kernel walk —
    /// even though the same operand resolves for a spawned child
    /// sitting in the anchor inode (measured: real wc/grep/head read
    /// `../f` fine from a deleted cwd while the emulated cat could
    /// not). For a RELATIVE operand, when the cwd no longer resolves
    /// and the anchor names it, open the operand relative to the
    /// anchor handle instead (openat): the kernel walk from the
    /// inode is exactly the walk GNU's child performs, so `..`
    /// still names the real parent. An ABSOLUTE operand keeps the
    /// plain path open even when its spelling textually traverses
    /// the dead directory — GNU's child gets the same string and
    /// the same ENOENT (measured: `cat $PWD/../f` fails under GNU
    /// from a deleted cwd). Every other shape — a resolvable cwd,
    /// no anchor — likewise keeps the plain path open.
    pub(in crate::executor) fn read_session_anchored(
        &self,
        operand: &std::path::Path,
        joined: &std::path::Path,
    ) -> std::io::Result<Vec<u8>> {
        #[cfg(unix)]
        {
            if operand.is_relative() {
                if let Some(result) = self.read_via_cwd_anchor(operand) {
                    return result;
                }
            }
        }
        #[cfg(not(unix))]
        {
            // No fchdir anchor route off Unix; the operand is read
            // through the joined path below exactly as before.
            let _ = operand;
        }
        std::fs::read(joined)
    }

    /// The anchor route of read_session_anchored: Some(result) when
    /// the anchor applies (the open was attempted against the anchor
    /// handle, successfully or not — an error there is the operand's
    /// real verdict, exactly as the child in the inode would see it),
    /// None when the plain path open should run instead.
    #[cfg(unix)]
    fn read_via_cwd_anchor(&self, operand: &std::path::Path) -> Option<std::io::Result<Vec<u8>>> {
        use std::os::unix::io::{AsRawFd, FromRawFd};
        let cwd = self.shell_state.cwd.clone();
        // Same two-mode rule as the spawn stamp: the anchor is only
        // spent on a cwd whose path no longer resolves — where
        // "resolves" carries the #3275 identity gate, so a path
        // recreated around the stationary session counts as dead
        // here too and the read walks the anchor's inode.
        if self.session_cwd_path_resolves(&cwd) {
            return None;
        }
        let anchor_fd = {
            let anchor = self.shell_state.cwd_anchor.borrow();
            let anchor = anchor.as_ref()?;
            if anchor.path != cwd {
                return None;
            }
            anchor.dir.as_raw_fd()
        };
        let operand = if operand.as_os_str().is_empty() {
            std::path::Path::new(".")
        } else {
            operand
        };
        let c_operand =
            std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(operand.as_os_str()))
                .ok()?;
        // SAFETY: anchor_fd is the anchor's open directory handle;
        // the Arc<File> in ShellState keeps it alive for the whole
        // call, and openat with a relative path resolves against it
        // without modifying any shared state.
        let fd = unsafe {
            libc::openat(
                anchor_fd,
                c_operand.as_ptr(),
                libc::O_RDONLY | libc::O_CLOEXEC,
            )
        };
        if fd < 0 {
            return Some(Err(std::io::Error::last_os_error()));
        }
        let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
        use std::io::Read;
        let mut bytes = Vec::new();
        Some(file.read_to_end(&mut bytes).map(|_| bytes))
    }

    /// rubash#3268: the shared two-state gate of the cwd anchor's
    /// in-process consumers beyond the read face: Some(anchor fd)
    /// when the session cwd's path no longer resolves AND the anchor
    /// names exactly that cwd — the same rule read_via_cwd_anchor
    /// and stamp_spawn_cwd spend the anchor under, asked of the
    /// same verdict: rubash#3275's session_cwd_path_resolves, so a
    /// path recreated around the stationary session counts as dead
    /// here too. (This gate and cd_target_via_cwd_anchor's check
    /// were the merge-order remainder of the #3268 (c) face: both
    /// converged onto the identity verdict in the merge round after
    /// #3281 landed first.)
    #[cfg(unix)]
    fn anchor_fd_for_dead_cwd(&self) -> Option<std::os::unix::io::RawFd> {
        use std::os::unix::io::AsRawFd;
        self.cwd_anchor_dir_for_dead_cwd()
            .map(|dir| dir.as_raw_fd())
    }

    /// The Arc form of the shared two-state gate above, for a
    /// consumer that must HOLD the anchor across a whole engine run
    /// (rubash#3268 (d): the emulated cp's operand roots) rather than
    /// spend it inside one call. The verdict asked is the identical
    /// one anchor_fd_for_dead_cwd asks — session_cwd_path_resolves
    /// (the rubash#3275 identity verdict) plus the anchor naming
    /// exactly the session cwd — only the handle's ownership differs:
    /// the clone keeps the directory open even if the session moves
    /// on mid-copy, and the fd borrowed from it stays valid for the
    /// holder's whole run.
    #[cfg(unix)]
    fn cwd_anchor_dir_for_dead_cwd(&self) -> Option<std::sync::Arc<std::fs::File>> {
        let cwd = self.shell_state.cwd.clone();
        if self.session_cwd_path_resolves(&cwd) {
            return None;
        }
        let anchor = self.shell_state.cwd_anchor.borrow();
        let anchor = anchor.as_ref()?;
        if anchor.path != cwd {
            return None;
        }
        Some(anchor.dir.clone())
    }

    /// rubash#3268 (d): resolve one emulated-cp operand to its root,
    /// once, at the external_cp entry. A RELATIVE operand under the
    /// shared two-state gate (cwd_anchor_dir_for_dead_cwd — the same
    /// verdict read_via_cwd_anchor and the redirect opens spend)
    /// becomes an anchor-relative root: the copy engine then walks
    /// the operand from the anchor's inode with the *at family, the
    /// walk GNU's forked cp child performs from the inherited cwd
    /// (execute_cmd.c:5771 execute_disk_command — bash keeps no cwd
    /// string; the child simply inherits the inode). Every other
    /// shape — an absolute operand, a resolvable cwd, no anchor —
    /// keeps the plain joined path exactly as before.
    ///
    /// The empty operand is NOT one of those shapes (niubash#1243):
    /// it names nothing, and neither the anchor nor the joined path
    /// may stand in for it — an earlier version of this resolver
    /// rewrote it to "." under the anchor, and the joined spelling
    /// was the cwd itself (session_path's join), so `rm -rf ""`
    /// removed the cwd's contents, `cp file ""` aimed the copy at
    /// the cwd, and `chmod 755 ""` chmod'ed the cwd and reported
    /// success. The empty path itself is the root here: every node
    /// operation on it fails ENOENT, the kernel's verdict for ""
    /// and therefore GNU's, for every arm drinking from this funnel.
    pub(in crate::executor) fn cp_operand_root(
        &self,
        operand: &std::path::Path,
        joined: &std::path::Path,
    ) -> CpRoot {
        if operand.as_os_str().is_empty() {
            return CpRoot::Plain(operand.to_path_buf());
        }
        #[cfg(unix)]
        {
            if operand.is_relative() {
                if let Some(dir) = self.cwd_anchor_dir_for_dead_cwd() {
                    return CpRoot::At {
                        dir,
                        rel: operand.to_path_buf(),
                        spelling: joined.to_path_buf(),
                    };
                }
            }
        }
        #[cfg(not(unix))]
        {
            let _ = operand;
        }
        CpRoot::Plain(joined.to_path_buf())
    }

    /// rubash#3268: open `operand` relative to the cwd anchor with
    /// the caller's flags (O_CREAT consumers pass their mode). The
    /// redirect opens are the face: GNU opens redirections in the
    /// forked child (redir.c:237 do_redirections, reached from
    /// execute_cmd.c's execute_disk_command), whose inherited cwd is
    /// the directory inode — unlinked or not — while rubash opens
    /// them in the shell process through the session-cwd STRING, so
    /// the joined spelling died at its dead component. Some(result)
    /// when the anchor applies: the openat verdict, success or
    /// failure, is the operand's real verdict, exactly as the child
    /// in the inode would see it. None when the plain path open
    /// should run instead (live cwd, absolute operand handled by the
    /// caller, no anchor).
    #[cfg(unix)]
    pub(in crate::executor) fn open_via_cwd_anchor(
        &self,
        operand: &std::path::Path,
        flags: libc::c_int,
        mode: libc::mode_t,
    ) -> Option<std::io::Result<std::fs::File>> {
        use std::os::unix::io::FromRawFd;
        let anchor_fd = self.anchor_fd_for_dead_cwd()?;
        let operand = if operand.as_os_str().is_empty() {
            std::path::Path::new(".")
        } else {
            operand
        };
        let c_operand =
            std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(operand.as_os_str()))
                .ok()?;
        // SAFETY: anchor_fd is the anchor's open directory handle;
        // the Arc<File> in ShellState keeps it alive for the whole
        // call, and openat with a relative path resolves against it
        // without modifying any shared state. The variadic mode goes
        // as c_uint: darwin's mode_t is u16, which a variadic call
        // cannot take (E0617); where mode_t is already u32 the cast
        // is the identity.
        let fd = unsafe {
            libc::openat(
                anchor_fd,
                c_operand.as_ptr(),
                flags | libc::O_CLOEXEC,
                mode as libc::c_uint,
            )
        };
        if fd < 0 {
            return Some(Err(std::io::Error::last_os_error()));
        }
        Some(Ok(unsafe { std::fs::File::from_raw_fd(fd) }))
    }

    /// rubash#3268: fstatat against the cwd anchor — the metadata
    /// half of the two-state gate, for consumers that must CLASSIFY
    /// an operand (the FIFO carve-outs) before any open. Some(result)
    /// under the same rule as open_via_cwd_anchor.
    #[cfg(unix)]
    pub(in crate::executor) fn fstatat_via_cwd_anchor(
        &self,
        operand: &std::path::Path,
    ) -> Option<std::io::Result<libc::stat>> {
        let anchor_fd = self.anchor_fd_for_dead_cwd()?;
        let operand = if operand.as_os_str().is_empty() {
            std::path::Path::new(".")
        } else {
            operand
        };
        let c_operand =
            std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(operand.as_os_str()))
                .ok()?;
        // SAFETY: anchor_fd stays alive for the call (see
        // open_via_cwd_anchor); fstatat with a relative path
        // resolves against it and takes no descriptor.
        let mut stat = unsafe { std::mem::zeroed::<libc::stat>() };
        let rc = unsafe { libc::fstatat(anchor_fd, c_operand.as_ptr(), &mut stat, 0) };
        if rc != 0 {
            return Some(Err(std::io::Error::last_os_error()));
        }
        Some(Ok(stat))
    }

    /// rubash#3286: whether the anchor's fstatat classifies `operand`
    /// as an existing FIFO. Some(true) / Some(false) when the anchor
    /// applies and the stat succeeds; None when the anchor does not
    /// apply or the stat fails (a missing target is not a FIFO — the
    /// caller's plain path creates it). The guards that must not open
    /// a FIFO (background defer, procsub decline) key on this; the
    /// probe below adds the access verdict.
    #[cfg(unix)]
    // clippy::useless_conversion: the widenings are load-bearing on
    // bionic/darwin where the raw types are narrower than u32.
    #[allow(clippy::useless_conversion)]
    pub(in crate::executor) fn anchor_operand_is_fifo(
        &self,
        operand: &std::path::Path,
    ) -> Option<bool> {
        match self.fstatat_via_cwd_anchor(operand) {
            Some(Ok(stat)) => Some(
                (u32::from(stat.st_mode) & u32::from(libc::S_IFMT)) == u32::from(libc::S_IFIFO),
            ),
            _ => None,
        }
    }

    /// rubash#3286: faccessat against the cwd anchor — the validation
    /// half of the output FIFO probe (the write-side twin of the input
    /// face's inline faccessat in
    /// [`Self::open_input_redirect_via_anchor`]). Some(verdict) when
    /// the anchor applies; None otherwise.
    #[cfg(unix)]
    pub(in crate::executor) fn faccessat_via_cwd_anchor(
        &self,
        operand: &std::path::Path,
        mode: libc::c_int,
    ) -> Option<std::io::Result<()>> {
        let anchor_fd = self.anchor_fd_for_dead_cwd()?;
        let operand = if operand.as_os_str().is_empty() {
            std::path::Path::new(".")
        } else {
            operand
        };
        let c_operand =
            std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(operand.as_os_str()))
                .ok()?;
        // SAFETY: anchor_fd stays alive for the call (see
        // open_via_cwd_anchor); faccessat only validates, it takes no
        // descriptor and consumes no rendezvous.
        let rc = unsafe { libc::faccessat(anchor_fd, c_operand.as_ptr(), mode, 0) };
        if rc != 0 {
            return Some(Err(std::io::Error::last_os_error()));
        }
        Some(Ok(()))
    }

    /// rubash#3286: the output-redirect FIFO probe against the cwd
    /// anchor — the write-side twin of the input face's probe half
    /// (open_input_redirect_via_anchor with consume == false).
    /// Some(verdict) only when the anchor applies AND the operand is
    /// an existing FIFO: the verdict is faccessat(W_OK), which proves
    /// existence and write access without taking an fd, so no
    /// rendezvous pairing is consumed (rubash#1820). None otherwise —
    /// anchor N/A, missing target, non-FIFO — so the caller falls
    /// through to its joined-path / plain-open path.
    #[cfg(unix)]
    pub(in crate::executor) fn output_fifo_probe_via_anchor(
        &self,
        operand: &std::path::Path,
    ) -> Option<std::io::Result<()>> {
        if self.anchor_operand_is_fifo(operand) == Some(true) {
            return self.faccessat_via_cwd_anchor(operand, libc::W_OK);
        }
        None
    }

    /// rubash#3268: the input-redirect consumer of the cwd anchor.
    /// A probe (consume == false) keeps rubash#1820's rule on this
    /// route too: it must not take a FIFO's rendezvous, so a FIFO
    /// operand validates by faccessat and answers the inert /dev/null
    /// stand-in, exactly like the joined-path FIFO arm in
    /// open_input_redirect_impl; every other operand takes the one
    /// real openat (a consume open of a FIFO blocks until a writer
    /// arrives, as GNU's single open does).
    #[cfg(unix)]
    // clippy::useless_conversion: the widenings are load-bearing on
    // bionic/darwin where the raw types are narrower than u32.
    #[allow(clippy::useless_conversion)]
    pub(in crate::executor) fn open_input_redirect_via_anchor(
        &self,
        operand: &std::path::Path,
        consume: bool,
    ) -> Option<std::io::Result<std::fs::File>> {
        if !consume {
            match self.fstatat_via_cwd_anchor(operand) {
                Some(Err(error)) => return Some(Err(error)),
                // Widened through u32 like fd_is_anonymous_pipe:
                // st_mode and the S_IF* constants disagree in width
                // across libc targets (bionic/darwin).
                Some(Ok(stat))
                    if (u32::from(stat.st_mode) & u32::from(libc::S_IFMT))
                        == u32::from(libc::S_IFIFO) =>
                {
                    let anchor_fd = self.anchor_fd_for_dead_cwd()?;
                    let operand = if operand.as_os_str().is_empty() {
                        std::path::Path::new(".")
                    } else {
                        operand
                    };
                    let c_operand = std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(
                        operand.as_os_str(),
                    ))
                    .ok()?;
                    // SAFETY: anchor_fd stays alive for the call;
                    // faccessat only validates, it takes no descriptor
                    // and consumes no rendezvous.
                    let rc =
                        unsafe { libc::faccessat(anchor_fd, c_operand.as_ptr(), libc::R_OK, 0) };
                    if rc != 0 {
                        return Some(Err(std::io::Error::last_os_error()));
                    }
                    return Some(std::fs::File::open("/dev/null"));
                }
                Some(Ok(_)) => {}
                None => return None,
            }
        }
        self.open_via_cwd_anchor(operand, libc::O_RDONLY, 0)
    }

    #[cfg(unix)]
    pub(in crate::executor) fn ambient_fd_pins_for(
        &self,
        cmd: &crate::parser::CommandNode,
    ) -> AmbientFdPins {
        self.ambient_fd_pins_with_redirects(&cmd.redirects)
    }

    /// rubash#3201: the ambient pin set for a spawn face that has no
    /// CommandNode redirect list to consult — the command-substitution
    /// shortcut spawner (command_substitution_values::
    /// run_external_command_substitution), whose body is a word list,
    /// not a parsed command. Its stdio redirects name only fds 0-2, so
    /// no ambient slot >= 3 is rebound by the body itself and the
    /// empty redirect list is the honest input. Before this face
    /// existed, the shortcut spawner registered NO pins at all: a
    /// trivial `x=$(external …)` body deterministically delivered zero
    /// ambient descriptors (measured 20/20 missing on the base tree),
    /// while a non-trivial body fell through to the full executor and
    /// delivered them — the path-selection split the issue mistook
    /// for timing instability. GNU has no such split:
    /// subst.c:7143 command_substitute forks, and the forked child
    /// inherits the shell's descriptor set at its numbers.
    #[cfg(unix)]
    pub(in crate::executor) fn ambient_fd_pins_unbound(&self) -> AmbientFdPins {
        self.ambient_fd_pins_with_redirects(&[])
    }

    /// rubash#3997 (captain graft): whether `fd` currently names a
    /// walk undo-save slot materialized into the fd table — the
    /// current exec walk's saves (exec_walk_save_slots) or the
    /// current compound list's binder saves (compound_binder_saves).
    /// A save is walk-local currency / scope restore state, not a
    /// live binding: GNU's save descriptors are close-on-exec and
    /// never reach a child, so every ambient delivery scan must
    /// skip them. A save of a /dev/full binding clones the
    /// symbolic FullDevice endpoint into the slot and a save of a
    /// file binding clones its handle; delivering the clone hands
    /// the child a descriptor at a number the shell never bound
    /// for it (captain probe sv2/sv3/sv4/sv6/sv7: the child saw
    /// `10 -> /dev/full` resp. `10 -> <the saved file>` where GNU
    /// delivers nothing at the slot). The registration-as-identity
    /// rule, twin of the rubash#3998 checks in
    /// close_persistent_output_fd / close_orphaned_process_fd.
    pub(in crate::executor) fn fd_is_walk_save_slot(&self, fd: u32) -> bool {
        if self.exec_walk_save_slots.contains(&fd) {
            return true;
        }
        match &self.compound_binder_saves {
            Some((_, _, saves)) => saves.iter().any(|(_, slot, _)| *slot == fd),
            None => false,
        }
    }

    #[cfg(unix)]
    fn ambient_fd_pins_with_redirects(
        &self,
        redirects: &[crate::parser::Redirect],
    ) -> AmbientFdPins {
        let mut delivery = AmbientFdPins::default();
        for (fd, entry) in &self.fd_table.entries {
            if *fd < 3 || entry.closed {
                continue;
            }
            if self.fd_is_walk_save_slot(*fd) {
                continue;
            }
            if let Some(redirect) = redirects.iter().find(|redirect| redirect.fd == Some(*fd)) {
                // The command rebinds this slot itself (see the doc
                // comment); only the injected-group case falls through
                // and pins the entry that already is its binding.
                if !crate::executor::support_names::is_injected_group_redirect(redirect) {
                    continue;
                }
            }
            let take = |endpoint: Option<&Rc<crate::executor::fd_table::FileFd>>,
                        pins: &mut Vec<(std::os::unix::io::RawFd, u32)>| {
                if let Some(file) = endpoint {
                    let pin = (file.handle, *fd);
                    if !pins.contains(&pin) {
                        pins.push(pin);
                    }
                }
            };
            take(
                entry.read.as_ref().and_then(|read| match read {
                    crate::executor::fd_table::FdReadEndpoint::File(file) => Some(file),
                    crate::executor::fd_table::FdReadEndpoint::CoprocStdout { fd, .. } => Some(fd),
                    _ => None,
                }),
                &mut delivery.pins,
            );
            take(
                entry.write.as_ref().and_then(|write| match write {
                    crate::executor::fd_table::FdWriteEndpoint::File(file) => Some(file),
                    crate::executor::fd_table::FdWriteEndpoint::CoprocStdin { fd, .. } => Some(fd),
                    _ => None,
                }),
                &mut delivery.pins,
            );
            // rubash#3997: a symbolic device write endpoint carries no
            // handle to pin — record the materialization instead: the
            // pin pass opens the device in the child (see
            // AmbientDevicePin). The entry's read arm decides the open
            // mode (`<>` is O_RDWR, GNU's one redir_open result).
            if matches!(
                entry.write.as_ref(),
                Some(crate::executor::fd_table::FdWriteEndpoint::FullDevice)
            ) {
                delivery
                    .devices
                    .push(AmbientDevicePin::full_device(entry.read.is_some(), *fd));
            }
            // rubash#2212: standard-stream endpoints (an `N>&1` /
            // `N<&0` dup) carry no FileFd — the process standard
            // descriptor backs the pin, and dup2'ing it onto the
            // slot in the child is exactly GNU's fork inheritance
            // for that descriptor.
            if let Some(read) = &entry.read {
                if let Some((handle, _label)) = read.standard_backing() {
                    delivery.push_standard_backing_pin(handle, *fd);
                }
            }
            if let Some(write) = &entry.write {
                // rubash#4535: when a numbered fd was bound to stdout inside a
                // live `$(...)` capture scope (e.g. `$( { bash -c 'echo c >&3'; } 3>&1 )`),
                // pin the capture scope's pipe write end instead of the process
                // stdout so the child's writes land in the capture buffer.
                if matches!(write, crate::executor::fd_table::FdWriteEndpoint::Stdout) {
                    if let Some(file) = self
                        .capture_bound_stream_write_end(*fd)
                        .or_else(|| self.capture_bound_stdout_write_end(*fd))
                    {
                        delivery.push_standard_backing_pin(file.handle, *fd);
                    } else if let Some((handle, _label)) = write.standard_backing() {
                        delivery.push_standard_backing_pin(handle, *fd);
                    }
                } else if let Some((handle, _label)) = write.standard_backing() {
                    delivery.push_standard_backing_pin(handle, *fd);
                }
            }
        }
        delivery
    }

    /// rubash#2292: deliver the fd table's ambient Text endpoints
    /// to a spawn. A Text endpoint is a heredoc / here-string body
    /// bound into the table by an enclosing face — a brace group's,
    /// function's, or script's redirects, applied scoped by
    /// bind_numbered_heredoc_redirects, or a persistent `exec`
    /// binding. The ambient stamp in apply_external_fd_delivery and
    /// ambient_fd_pins_for only carry endpoints backed by a real
    /// handle; a Text endpoint has none, so a spawned grandchild
    /// inherited nothing at the slot and read EBADF where GNU's
    /// forked child inherits the descriptor here_document_to_fd
    /// created (redir.c:423, applied by do_redirections,
    /// redir.c:237). The {var} channel solved the same problem for
    /// its own bindings (#2272) by materializing the snapshot into
    /// a carrier file; this pass is that materialization for
    /// ambient bindings, in the one shared delivery segment.
    ///
    /// The skip rules preserve the owner-tag rationale documented
    /// on ambient_fd_pins_for (2026-09-29): a slot the command's
    /// OWN redirect list binds is the walk's to deliver —
    /// materializing the ambient body there would clobber the
    /// command's binding with the outer one. The same holds for a
    /// slot named by the command's own heredoc_redirects (those
    /// bindings deliver from their entries directly) and for a
    /// slot a {var} redirect of this command claims (the applier
    /// bound it; the {var} delivery arms own it). Injected group
    /// redirects fall through, exactly as in ambient_fd_pins_for:
    /// the table entry already IS the command's binding.
    /// Process-substitution endpoints are not snapshots to
    /// materialize — a live producer pipe must reach the child as
    /// itself — and a slot also carrying a write endpoint keeps
    /// today's composed behavior; both stay untouched.
    fn deliver_ambient_text_endpoints(
        &mut self,
        cmd: &CommandNode,
        process: &mut Command,
        command_fd_pins: &mut FdPinVec,
        parent_side_dups: &mut Vec<crate::fd::HANDLE>,
        fd_carriers: &mut Vec<(crate::fd::HANDLE, u32)>,
    ) {
        let mut slots: Vec<u32> = Vec::new();
        for (fd, entry) in &self.fd_table.entries {
            if *fd < 3 || entry.closed || entry.write.is_some() {
                continue;
            }
            if self.fd_is_walk_save_slot(*fd) {
                continue;
            }
            if !matches!(
                entry.read.as_ref(),
                Some(crate::executor::fd_table::FdReadEndpoint::Text(_))
            ) {
                continue;
            }
            if let Some(redirect) = cmd
                .redirects
                .iter()
                .find(|redirect| redirect.fd == Some(*fd))
            {
                if !crate::executor::support_names::is_injected_group_redirect(redirect) {
                    continue;
                }
            }
            if cmd
                .heredoc_redirects
                .iter()
                .any(|redirect| redirect.fd == Some(*fd))
            {
                continue;
            }
            let var_claimed = cmd
                .redirects
                .iter()
                .filter_map(|redirect| redirect.fd_var.as_deref())
                .chain(
                    cmd.heredoc_redirects
                        .iter()
                        .filter_map(|redirect| redirect.fd_var.as_deref()),
                )
                .any(|name| self.dynamic_fd_variable_value(name) == Some(*fd));
            if var_claimed {
                continue;
            }
            slots.push(*fd);
        }
        for fd in slots {
            self.deliver_fd_var_text_binding(
                fd,
                fd,
                process,
                command_fd_pins,
                parent_side_dups,
                fd_carriers,
            );
        }
    }

    /// rubash#1688: register the ambient-fd pin on a stage process built
    /// by hand in the pipeline spawn loops (they bypass
    /// spawn_external_process, so without this a pipeline member sees
    /// EBADF on every ambient descriptor).
    #[cfg(unix)]
    pub(in crate::executor) fn attach_ambient_fd_pins(
        &self,
        cmd: &crate::parser::CommandNode,
        process: &mut std::process::Command,
    ) -> Vec<crate::fd::HANDLE> {
        let delivery = self.ambient_fd_pins_for(cmd);
        let backing_dups = delivery.backing_dups.clone();
        if !delivery.is_empty() {
            use std::os::unix::process::CommandExt;
            // SAFETY: same contract as the spawn_external_process
            // registration — the closure runs only in the forked child
            // before exec and only dup2/closes raw descriptors and
            // opens the recorded device spellings.
            unsafe {
                process.pre_exec(move || {
                    pin_ambient_fds_in_child(&delivery.pins, &delivery.devices).map(|_| ())
                });
            }
        }
        backing_dups
    }

    #[cfg(not(unix))]
    pub(in crate::executor) fn attach_ambient_fd_pins(
        &self,
        _cmd: &crate::parser::CommandNode,
        _process: &mut std::process::Command,
    ) -> Vec<crate::fd::HANDLE> {
        Vec::new()
    }

    /// rubash#2308: the Text half of the ambient delivery for a stage
    /// process built by hand in the pipeline spawn loops. Those loops
    /// register the handle-backed ambient pins through
    /// attach_ambient_fd_pins, but a Text endpoint (heredoc /
    /// here-string body) has no handle to pin — #2292 taught the
    /// sequential faces to materialize it (deliver_ambient_text_endpoints,
    /// inside apply_external_fd_delivery), and the concurrent loops
    /// never ran that pass, so a concurrent stage saw EBADF on every
    /// ambient heredoc descriptor. This runs the SAME pass — same slot
    /// selection, same skip rules, no stage-local copy — registers its
    /// pins as a second pre_exec closure (closures compose:
    /// spawn_external_process stacks the delivery, signal-reset and
    /// /dev/fd closures on one Command), and returns the parent-side
    /// duplicates for the caller to close once its spawn resolves —
    /// the apply_external_fd_delivery contract. The carrier files
    /// themselves live in procsub_adhoc_carriers and die at
    /// finish_process_substitutions, after every stage of the pipeline
    /// has been reaped; the only per-stage artifact is the dup, whose
    /// required lifetime is exactly the one spawn (fork copies the
    /// parent's table; CreateProcess inherits inheritable handles at
    /// the call). GNU materializes the body once (redir.c:423
    /// here_document_to_fd) and every forked pipeline element inherits
    /// the descriptor (redir.c:237 do_redirections; execute_cmd.c:2620
    /// execute_pipeline); the per-spawn snapshot carrier is the
    /// standing #2272/#2292 delivery model, not a new compromise.
    pub(in crate::executor) fn attach_ambient_text_delivery(
        &mut self,
        cmd: &CommandNode,
        process: &mut Command,
    ) -> Vec<crate::fd::HANDLE> {
        let mut command_fd_pins: FdPinVec = Vec::new();
        let mut parent_side_dups: Vec<crate::fd::HANDLE> = Vec::new();
        // rubash#2688: the carriers this pass's text bindings stamp,
        // as (dup, slot) pairs — the pre_exec wrapper below retires
        // each carrier whose slot the pin pass installed, so a
        // heredoc body does not also surface at the carrier's own
        // number in a foreign child.
        let mut fd_carriers: Vec<(crate::fd::HANDLE, u32)> = Vec::new();
        self.deliver_ambient_text_endpoints(
            cmd,
            process,
            &mut command_fd_pins,
            &mut parent_side_dups,
            &mut fd_carriers,
        );
        #[cfg(unix)]
        if !command_fd_pins.is_empty() {
            use std::os::unix::process::CommandExt;
            // SAFETY: same contract as the attach_ambient_fd_pins
            // registration — the closure runs only in the forked child
            // before exec and only dup2/closes raw descriptors.
            unsafe {
                process.pre_exec(move || {
                    pin_ambient_fds_and_close_carriers(&command_fd_pins, &[], &fd_carriers, &[])
                });
            }
        }
        parent_side_dups
    }

    /// rubash#2255: deliver a command's fd bindings to a hand-built
    /// child process — the segment of spawn_external_process that
    /// (1) stamps every fd-table entry >= 3 through the __RUBASH_FD_*
    /// env channel, (2) opens the command's OWN numbered (fd >= 3)
    /// redirects and stamps/pins them the same way, and (3) registers
    /// the unix pre_exec pin that dup2's the ambient + own descriptors
    /// onto their slot numbers. GNU runs ONE ordered do_redirections
    /// walk in every forked child (redir.c:237 do_redirections;
    /// execute_cmd.c:2620 execute_pipeline forks every element
    /// through the same machinery), so a hand-built pipeline stage
    /// needs exactly this segment, not a stage-local copy:
    /// spawn_external_process (simple commands) and
    /// execute_external_pipeline_stage_inner (sequential pipeline
    /// stages) share it. Returns the parent-side inheritable
    /// duplicates the caller closes once its spawn resolves (the
    /// child holds its own copies).
    ///
    /// The pin registration rides inside the helper so both callers
    /// register identically; spawn_external_process's signal-reset
    /// pre_exec (rubash#229) therefore registers after the pin
    /// instead of before it — the two closures are independent (one
    /// only dup2/closes descriptors, the other only resets signal
    /// dispositions), so their relative order is inert.
    pub(in crate::executor) fn apply_external_fd_delivery(
        &mut self,
        cmd: &CommandNode,
        process: &mut Command,
        stage_stdio: Option<&StageStdioContext>,
        preopened: Option<
            &mut std::collections::HashMap<usize, std::rc::Rc<crate::executor::fd_table::FileFd>>,
        >,
    ) -> Vec<crate::fd::HANDLE> {
        let delivery = self.collect_external_fd_delivery(cmd, process, stage_stdio, preopened);
        delivery.pins.register(process);
        delivery.parent_side_dups
    }

    /// rubash#3311: the body of apply_external_fd_delivery with the
    /// unix pin registration handed back instead of registered — the
    /// exec builtin's spawn builds its child Command inside the
    /// builtin layer (builtins/exec.rs external_exec_process), so it
    /// collects the delivery here and replays it onto that Command
    /// through ChildFdSetup. `preopened` carries descriptions a
    /// caller's own ordered walk already opened for this list, by
    /// redirect position (the exec spawn walk opens every output
    /// target at its own position — redir.c:237 do_redirections —
    /// and must not have the target opened a second time here: a
    /// second open re-truncates, and under noclobber it fails).
    pub(in crate::executor) fn collect_external_fd_delivery(
        &mut self,
        cmd: &CommandNode,
        process: &mut Command,
        stage_stdio: Option<&StageStdioContext>,
        mut preopened: Option<
            &mut std::collections::HashMap<usize, std::rc::Rc<crate::executor::fd_table::FileFd>>,
        >,
    ) -> ExternalFdDelivery {
        // rubash#180: GNU's forked disk-command child inherits every fd >= 3
        // the command opened (`"$SH" -c 'echo hi >&3' 3>f` writes f) or that
        // a persistent `exec 3>f` bound in the parent. std::process::Command
        // cannot attach numbered descriptors, so route the binding through
        // the __RUBASH_FD_* env-key channel the background-spawn path and
        // the child's startup (init.rs) already speak: duplicate each handle
        // as a fresh INHERITABLE handle (the shared slot's inherit flag is
        // never touched, so no cross-spawn race), name it in the child's
        // environment, and close the parent-side duplicate after the spawn —
        // exactly GNU's open->fork->close-unwind shape. Non-rubash children
        // simply see one extra env var (same limitation the background path
        // documents).
        let mut parent_side_dups: Vec<crate::fd::HANDLE> = Vec::new();
        // rubash#2688: (dup, slot) pairs for every inheritable
        // carrier duplicate this delivery stamps, plus carriers a
        // {var} close revoked (their stamps and pins are gone, so
        // nothing can adopt them). The pre_exec wrapper at the end
        // retires each carrier whose slot the pin pass installed.
        let mut fd_carriers: Vec<(crate::fd::HANDLE, u32)> = Vec::new();
        let mut dead_carriers: Vec<crate::fd::HANDLE> = Vec::new();
        // rubash#2272/#2281: this command's deferred {var} closes
        // (close-form targets and move-form dup sources, recorded by
        // the dynamic-fd applier in fd_var_pending_closes with their
        // redirect-list positions) are performed in the table
        // POSITIONALLY during the delivery walk below - GNU applies
        // them in the fork, in list order (redir.c:237), so a close
        // revokes what earlier entries delivered at its slot and a
        // later entry's dup source is still open at its own turn if
        // its position precedes the close. The snapshots taken as
        // each close applies are what undo_child_fd_var_redirects
        // restores afterwards; the parent's bindings survive the
        // command. The ambient stamp loop below runs first and stamps
        // every open slot - a close applied later in the walk revokes
        // its slot's stamps again (apply_pending_close_at).
        let pending_closes = std::mem::take(&mut self.fd_var_pending_closes);
        let mut pending_close_idx = 0usize;
        for (fd, entry) in &self.fd_table.entries {
            if *fd < 3 || entry.closed {
                continue;
            }
            if self.fd_is_walk_save_slot(*fd) {
                continue;
            }
            let pass = |endpoint: Option<&Rc<crate::executor::fd_table::FileFd>>,
                        write: bool,
                        process: &mut Command,
                        dups: &mut Vec<crate::fd::HANDLE>,
                        carriers: &mut Vec<(crate::fd::HANDLE, u32)>| {
                let Some(file) = endpoint else {
                    return;
                };
                let Ok(dup) = crate::fd::duplicate_handle_inheritable(file.handle) else {
                    return;
                };
                process.env(
                    format!("__RUBASH_FD_{}HANDLE_{fd}", if write { "W" } else { "" }),
                    format!("{dup:#x}"),
                );
                process.env(
                    format!("__RUBASH_FD_{}PATH_{fd}", if write { "W" } else { "" }),
                    file.path.to_string_lossy().into_owned(),
                );
                dups.push(dup);
                carriers.push((dup, *fd));
            };
            pass(
                entry.read.as_ref().and_then(|read| match read {
                    crate::executor::fd_table::FdReadEndpoint::File(file) => Some(file),
                    _ => None,
                }),
                false,
                process,
                &mut parent_side_dups,
                &mut fd_carriers,
            );
            pass(
                entry.write.as_ref().and_then(|write| match write {
                    crate::executor::fd_table::FdWriteEndpoint::File(file) => Some(file),
                    _ => None,
                }),
                true,
                process,
                &mut parent_side_dups,
                &mut fd_carriers,
            );
            // rubash#4535: stamp ambient standard-stream endpoints (`exec 3>&1`,
            // `exec 3>&2`, `exec 3<&0`) and capture-bound stdout aliases onto
            // the `__RUBASH_FD_*` env channel so Windows child shells (and
            // rubash children restoring their fd table from env) inherit them
            // instead of failing with `Bad file descriptor`.
            if !matches!(
                entry.read.as_ref(),
                Some(crate::executor::fd_table::FdReadEndpoint::File(_))
            ) {
                if let Some((handle, label)) =
                    entry.read.as_ref().and_then(|read| read.standard_backing())
                {
                    #[cfg(windows)]
                    let usable = handle != 0;
                    #[cfg(not(windows))]
                    let usable = true;
                    if usable {
                        if let Ok(dup) = crate::fd::duplicate_handle_inheritable(handle) {
                            process.env(format!("__RUBASH_FD_HANDLE_{fd}"), format!("{dup:#x}"));
                            process.env(format!("__RUBASH_FD_PATH_{fd}"), label);
                            parent_side_dups.push(dup);
                            fd_carriers.push((dup, *fd));
                        }
                    }
                }
            }
            if !matches!(
                entry.write.as_ref(),
                Some(
                    crate::executor::fd_table::FdWriteEndpoint::File(_)
                        | crate::executor::fd_table::FdWriteEndpoint::FullDevice
                )
            ) {
                let capture_file = if matches!(
                    entry.write.as_ref(),
                    Some(crate::executor::fd_table::FdWriteEndpoint::Stdout)
                ) {
                    self.capture_bound_stream_write_end(*fd)
                        .or_else(|| self.capture_bound_stdout_write_end(*fd))
                } else {
                    None
                };
                if let Some(file) = capture_file {
                    if let Ok(dup) = crate::fd::duplicate_handle_inheritable(file.handle) {
                        process.env(format!("__RUBASH_FD_WHANDLE_{fd}"), format!("{dup:#x}"));
                        process.env(
                            format!("__RUBASH_FD_WPATH_{fd}"),
                            file.path.to_string_lossy().into_owned(),
                        );
                        parent_side_dups.push(dup);
                        fd_carriers.push((dup, *fd));
                    }
                } else if let Some((handle, label)) = entry
                    .write
                    .as_ref()
                    .and_then(|write| write.standard_backing())
                {
                    #[cfg(windows)]
                    let usable = handle != 0;
                    #[cfg(not(windows))]
                    let usable = true;
                    if usable {
                        if let Ok(dup) = crate::fd::duplicate_handle_inheritable(handle) {
                            process.env(format!("__RUBASH_FD_WHANDLE_{fd}"), format!("{dup:#x}"));
                            process.env(format!("__RUBASH_FD_WPATH_{fd}"), label);
                            parent_side_dups.push(dup);
                            fd_carriers.push((dup, *fd));
                        }
                    }
                }
            }
            // rubash#3997: a symbolic device write endpoint has no
            // handle to stamp — materialize the device itself for the
            // env channel (the AmbientDevicePin the pin assembly
            // below records covers fd placement in the child; this
            // stamp is what a rubash child restores its fd table
            // from). GNU's forked child inherits the descriptor
            // redir_open produced (redir.c:725); an independent open
            // of the device is indistinguishable (the
            // open_spawn_full_device precedent, rubash#3985). Where
            // no device backs the spelling the slot stays
            // undelivered, as before.
            if matches!(
                entry.write.as_ref(),
                Some(crate::executor::fd_table::FdWriteEndpoint::FullDevice)
            ) {
                if let Some(file) =
                    crate::executor::external_redirects::open_spawn_full_device("/dev/full", false)
                {
                    #[cfg(unix)]
                    let raw = {
                        use std::os::unix::io::AsRawFd;
                        file.as_raw_fd()
                    };
                    #[cfg(windows)]
                    let raw = {
                        use std::os::windows::io::AsRawHandle;
                        file.as_raw_handle() as crate::fd::HANDLE
                    };
                    if let Ok(dup) = crate::fd::duplicate_handle_inheritable(raw) {
                        process.env(format!("__RUBASH_FD_WHANDLE_{fd}"), format!("{dup:#x}"));
                        process.env(format!("__RUBASH_FD_WPATH_{fd}"), "/dev/full");
                        parent_side_dups.push(dup);
                        fd_carriers.push((dup, *fd));
                    }
                }
            }
        }
        // The command's own fd>=3 file redirects are not fd-table entries on
        // the simple-command path (only compounds bind them scoped), so open
        // them here for the child alone: GNU do_redirections opens them in
        // the parent, the fork inherits, and the parent's copy closes at
        // command end (redir.c undo) — the parent's fd table stays untouched.
        // rubash#1686: on Unix each opened descriptor is also recorded as a
        // pin (merged into the pin registration below): the env channel
        // reaches only rubash children, so a foreign child otherwise gets
        // EBADF on the command's own fds even though the file was created.
        let mut command_fd_pins: FdPinVec = Vec::new();
        // rubash#2272: descriptions this walk itself delivered, by
        // slot, so a later {var} dup entry in the same list copies
        // the command's OWN earlier binding (GNU's single ordered
        // walk, redir.c:237 do_redirections) instead of the ambient
        // table entry the dynamic-fd applier resolved against.
        let mut walk_opened: std::collections::HashMap<
            u32,
            std::rc::Rc<crate::executor::fd_table::FileFd>,
        > = std::collections::HashMap::new();
        // rubash#2278: bindings the numbered dup arm below delivers
        // that are not FileFds (stdio sources), by slot, so a later
        // dup entry sourcing that slot chains onto the same binding
        // (see NumberedDupBinding).
        let mut numbered_dup_bindings: std::collections::HashMap<u32, NumberedDupBinding> =
            std::collections::HashMap::new();
        let mut fd_var_claimed: std::collections::HashSet<u32> = std::collections::HashSet::new();
        // rubash#2292: ambient Text endpoints (compound-bound
        // heredoc bodies) have no handle for the stamp above or
        // the pin computation below; materialize and deliver them
        // here, before the walk, so the pass and the walk never
        // deliver the same slot twice (the pass skips every slot
        // the walk owns — see deliver_ambient_text_endpoints).
        self.deliver_ambient_text_endpoints(
            cmd,
            process,
            &mut command_fd_pins,
            &mut parent_side_dups,
            &mut fd_carriers,
        );
        for (position, redirect) in cmd.redirects.iter().enumerate() {
            // rubash#2281: closes recorded at earlier positions take
            // effect before this entry is served - they revoke this
            // slot's earlier deliveries (see apply_pending_close_at)
            // and mark the table entry closed, so a {var} dup below
            // can no longer resolve a source through them.
            while pending_close_idx < pending_closes.len()
                && pending_closes[pending_close_idx].0 < position
            {
                let fd = pending_closes[pending_close_idx].1;
                pending_close_idx += 1;
                apply_pending_close_at(
                    self,
                    process,
                    &mut command_fd_pins,
                    &mut walk_opened,
                    &mut numbered_dup_bindings,
                    &mut fd_carriers,
                    &mut dead_carriers,
                    fd,
                );
            }
            if redirect.fd_var.is_some() {
                self.deliver_fd_var_redirect(
                    cmd,
                    position,
                    redirect,
                    process,
                    &mut command_fd_pins,
                    &mut parent_side_dups,
                    &mut fd_carriers,
                    &walk_opened,
                    &mut fd_var_claimed,
                );
                continue;
            }
            let fd = match redirect.fd {
                Some(fd) if fd >= 3 => fd,
                _ => continue,
            };
            // rubash#2270: `mut` — the heredoc arm further down
            // rewrites `target` to the materialized carrier path.
            let mut target = self.expand_redirect_target(redirect);
            // rubash#2235: a numbered input entry whose target is an
            // fd-alias PATH spelling (/dev/fd/M, /proc/self/fd/M) —
            // above all a streamed list-level input procsub after
            // materialization — binds fd to M's endpoint: GNU
            // services the alias with an open over the alias layer
            // (rubash#1963), which for a file/procsub endpoint yields
            // the endpoint itself. The generic skip below would
            // leave the slot unbound and the child would read EBADF
            // at fd. Only File endpoints are served here (the
            // streamed procsub registration is always one); other
            // endpoint kinds keep the skip.
            if matches!(
                redirect.kind,
                crate::parser::RedirectKind::Input | crate::parser::RedirectKind::ReadWrite
            ) && !redirect_target_is_dup_spelling(&target)
                && (target.starts_with("/dev/fd/") || target.starts_with("/proc/self/fd/"))
            {
                if let Some(alias_fd) = redirect_target_fd(&target) {
                    // rubash#2329: the endpoint GNU's open resolves
                    // is the one bound AT THIS POSITION (redir.c:237
                    // do_redirections) — when this command's own
                    // earlier entries bound the alias fd, the
                    // in-list binding decides (a plain file opens
                    // FRESH); the ambient table serves only unbound
                    // or ambient-chained aliases.
                    let endpoint_file = {
                        use crate::executor::external_setup::InListBinding;
                        let ambient_file =
                            |source_fd: u32| match self.fd_table.read_endpoint(source_fd) {
                                Some(crate::executor::fd_table::FdReadEndpoint::File(file)) => {
                                    Some(file.clone())
                                }
                                _ => None,
                            };
                        match self.in_list_binding(cmd, position, alias_fd) {
                            InListBinding::File(path) => {
                                crate::executor::fd_table::FileFd::open_read(path).ok()
                            }
                            InListBinding::AmbientOf(source_fd) => ambient_file(source_fd),
                            InListBinding::NotBound => ambient_file(alias_fd),
                            InListBinding::Other | InListBinding::Closed => None,
                        }
                    };
                    if let Some(file) = endpoint_file {
                        walk_opened.insert(fd, file.clone());
                        if let Ok(dup) = crate::fd::duplicate_handle_inheritable(file.handle) {
                            #[cfg(unix)]
                            command_fd_pins.push((dup, fd));
                            process.env(format!("__RUBASH_FD_HANDLE_{fd}"), format!("{dup:#x}"));
                            process.env(
                                format!("__RUBASH_FD_PATH_{fd}"),
                                file.path.to_string_lossy().into_owned(),
                            );
                            parent_side_dups.push(dup);
                            fd_carriers.push((dup, fd));
                        }
                    }
                }
                continue;
            }
            // rubash#2278: a numbered dup entry (`3<&0`, `4>&3`,
            // `3>&1`) — GNU's ordered walk services it with a dup2
            // of the source AS BOUND AT THIS POSITION
            // (redir.c:237 do_redirections; redir.c:1138
            // do_redirection_internal, the dup2 itself at :1193),
            // and the generic skip below would leave the slot
            // unbound in the child (EBADF). Plain (non-move) dup
            // spellings resolve through deliver_numbered_dup; move
            // spellings (`4<&3-`) keep the fall-through they have
            // today.
            if matches!(
                redirect.kind,
                crate::parser::RedirectKind::DuplicateInput
                    | crate::parser::RedirectKind::DuplicateOutput,
            ) && redirect_target_is_dup_spelling(&target)
            {
                if let Some(source_fd) = redirect_target_fd(&target) {
                    self.deliver_numbered_dup(
                        cmd,
                        position,
                        redirect,
                        fd,
                        source_fd,
                        process,
                        &mut command_fd_pins,
                        &mut parent_side_dups,
                        &mut fd_carriers,
                        &mut walk_opened,
                        &mut numbered_dup_bindings,
                        stage_stdio,
                    );
                    continue;
                }
            }
            // rubash#2295: a numbered OUTPUT entry whose target is
            // an fd-alias PATH spelling (`3>/dev/fd/6`) — GNU
            // services the alias with an open over the alias layer
            // (redir.c:725 redir_open via do_redirections,
            // redir.c:237), which for a regular-file endpoint is a
            // FRESH open of that file (rubash#2256; the stdio faces
            // gained the same resolver in rubash#2285). The generic
            // skip below would leave the slot unbound — the child
            // gets EBADF while the parent-side routing probe has
            // already truncated the target. Serve the fresh open
            // through the same stamp/pin channels as the ordinary
            // file arm below; an open failure skips the same way
            // that arm's does (the redirect preflights already
            // reported it). A resolver miss (non-regular endpoint)
            // falls through to the skip, as before.
            if matches!(
                redirect.kind,
                crate::parser::RedirectKind::Output
                    | crate::parser::RedirectKind::Append
                    | crate::parser::RedirectKind::ClobberOutput
            ) && !redirect_target_is_dup_spelling(&target)
                && (target.starts_with("/dev/fd/") || target.starts_with("/proc/self/fd/"))
            {
                let alias_path = redirect_target_fd(&target).and_then(|alias_fd| {
                    // rubash#2329: an in-list file binding at this
                    // position (redir.c:237) is what the spelling
                    // opens; the ambient resolver serves only
                    // unbound / ambient-chained aliases.
                    use crate::executor::external_setup::InListBinding;
                    match self.in_list_binding(cmd, position, alias_fd) {
                        InListBinding::File(path) => Some(path),
                        InListBinding::AmbientOf(source_fd) => self.fd_alias_reopen_path(source_fd),
                        InListBinding::NotBound => self.fd_alias_reopen_path(alias_fd),
                        InListBinding::Other | InListBinding::Closed => None,
                    }
                });
                if let Some(path) = alias_path {
                    if let Ok(file) = self.open_fresh_alias_file(
                        &path,
                        &target,
                        redirect.append,
                        redirect.clobber,
                    ) {
                        let raw = file.as_raw();
                        self.stamp_child_fd_handle(
                            process,
                            &mut command_fd_pins,
                            &mut parent_side_dups,
                            &mut fd_carriers,
                            fd,
                            true,
                            raw,
                            path.to_string_lossy().into_owned(),
                        );
                        if let Ok(clone) = file.try_clone() {
                            walk_opened.insert(
                                fd,
                                crate::executor::fd_table::FileFd::from_redirect_file(clone, path),
                            );
                        }
                    }
                    continue;
                }
            }
            // rubash#2304: the null device is NOT skipped here. GNU
            // do_redirection_internal hands every file target to
            // redir_open (redir.c:949), and /dev/null is not one of
            // redir.c's special filenames, so it takes the plain open
            // with the kind's flags (redir.c:745; `<>` is
            // O_RDWR|O_CREAT, make_cmd.c:682) and the descriptor is
            // delivered like any file's. The #180 skip predates the
            // classified open ladders; all three arms below now own
            // the null class explicitly and return a real descriptor
            // of the mapped device (open_classified_input's null arm,
            // create_redirect_output's null arm,
            // probe_input_redirect_readwrite's NullDevice fall-through
            // to the raw mapped open), so dropping the binding here
            // only manufactured EBADF in the child.
            // rubash#3560: a numbered `N>&-` / `N<&-` revokes the
            // slot for THIS child — GNU services it with
            // r_close_this inside the ordered do_redirections walk
            // (redir.c:237; the close itself at redir.c:1239
            // close_buffered_fd), so the ambient stamps the pass
            // above already wrote and any earlier in-list delivery
            // for the slot must be withdrawn exactly like a {var}
            // pending close. The table step snapshots into
            // fd_var_close_restore, so undo_child_fd_var_redirects
            // replays the parent's binding at command end — the
            // close is child-scoped, never a parent `exec N>&-`.
            if is_closed_redirect_target(&target) {
                apply_pending_close_at(
                    self,
                    process,
                    &mut command_fd_pins,
                    &mut walk_opened,
                    &mut numbered_dup_bindings,
                    &mut fd_carriers,
                    &mut dead_carriers,
                    fd,
                );
                continue;
            }
            if redirect_target_fd(&target).is_some() || target.starts_with("<(") {
                continue;
            }
            let mut write = !matches!(
                redirect.kind,
                crate::parser::RedirectKind::Input
                    | crate::parser::RedirectKind::DuplicateInput
                    | crate::parser::RedirectKind::CloseInput
                    | crate::parser::RedirectKind::ReadWrite
            );
            if self.fd_table.entries.contains_key(&fd)
                && crate::executor::support_names::is_injected_group_redirect(redirect)
            {
                // The table entry already IS this redirect's binding (a
                // compound applied it to its real descriptors and injected
                // the mirror); re-opening would truncate the shared
                // description. The pin registration below delivers the
                // table entry instead (rubash#1686). A merely ambient
                // entry does NOT skip: the command's binding is the more
                // local one and must win the slot.
                continue;
            }
            // rubash#2235: the fd-0 dup resolution may already have
            // opened this entry's binding (see own_input_bindings):
            // stamp/pin THAT description — one description shared
            // with the child's stdin dup, GNU's dup2 shape — instead
            // of opening the target a second time (a second open of
            // a streamed procsub word would name the producer pipe
            // through the alias layer with a fresh offset, and a
            // plain file would restart at offset 0).
            // Merge-order note (#2235 × #2270): this lookup runs
            // BEFORE the heredoc arm below on purpose. A heredoc /
            // here-string entry still classifies as `write` at this
            // point, so it can never claim a stash. Since #2292 the
            // dup replay DOES stash a materialized carrier for a
            // heredoc source (own_input_binding_before's heredoc
            // arm) — that stash belongs to the entry the replay
            // resolved, the last binding of the fd BEFORE the dup:
            // if it is an earlier plain entry, the heredoc arm's own
            // stamp, applied after it in list order, keeps GNU's
            // last-wins for the slot; if it is THIS entry, the arm
            // materializes the same body again for the fd itself
            // (the dup and the fd get independent carriers — the
            // snapshot model's standing cost, where GNU shares one
            // description).
            // rubash#3311: an output entry the caller's own walk
            // already opened at this position (see `preopened`) is
            // stamped/pinned as THAT description, exactly like the
            // input stash.
            // rubash#3875: a ReadWrite entry falls back to the
            // pending channel — the reject gate's probe already
            // performed the entry's one O_RDWR|O_CREAT open and
            // parked the handle (rubash#3828); opening the path
            // again here fails EACCES on a target created without
            // owner-write. `pending_readwrite` marks the stash as
            // THIS entry's own read-write description (not an
            // earlier entry's), so both direction stamps below fire.
            let mut pending_readwrite = false;
            let stashed = if write {
                preopened
                    .as_deref_mut()
                    .and_then(|opened| opened.remove(&position))
            } else {
                match self.own_input_bindings.get(&fd).cloned() {
                    Some(file) => Some(file),
                    None => {
                        if redirect.kind == crate::parser::RedirectKind::ReadWrite {
                            let parked = self.take_pending_preopened(position, &target);
                            pending_readwrite = parked.is_some();
                            parked
                        } else {
                            None
                        }
                    }
                }
            };
            if matches!(
                redirect.kind,
                crate::parser::RedirectKind::HereDoc | crate::parser::RedirectKind::HereString
            ) {
                // rubash#2270: a heredoc / here-string entry carries no
                // filename target — `target` is the delimiter word.
                // GNU do_redirection_internal treats r_reading_until /
                // r_deblank_reading_until / r_reading_string like every
                // other input binding at ANY redirector fd:
                // here_document_to_fd (redir.c:423) places the body in
                // a temporary file and the resulting descriptor is
                // dup2'd onto the redirector (redir.c:1065-1072). The
                // spawn-side mirror of that contract: materialize the
                // canonical body text (external_fd_heredoc_input — the
                // same ladder the /dev/fd operand and <&N faces use)
                // into a carrier file, then let the ordinary input arm
                // below open it and deliver it through the same env /
                // pin channels as a file input redirect, so fd 3 and
                // fd 0's body (apply_external_stdin_redirect) obey one
                // installation contract. Without this arm the entry
                // fell into the write bucket and "opened" the delimiter
                // as an output file, leaving the child's fd unbound.
                let Some(body) = self.external_fd_heredoc_input(cmd, fd) else {
                    continue;
                };
                let Ok(carrier) = self.write_process_substitution_temp(&body) else {
                    continue;
                };
                self.shell_state
                    .procsub_adhoc_carriers
                    .borrow_mut()
                    .push(carrier.clone());
                target = carrier.display().to_string();
                write = false;
            }
            // rubash#2298: a `<>` entry classifies as input for the
            // stash lookup above, but its open is neither the input
            // ladder (O_RDONLY — the child then holds a read-only
            // description and a write through the slot fails EBADF)
            // nor the output ladder: GNU r_input_output opens
            // O_RDWR|O_CREAT (make_cmd.c:682; redir.c:725 redir_open)
            // and the single description serves both directions in
            // the child. probe_input_redirect_readwrite is that
            // classified readwrite open (the same ladder the builtin
            // faces probe `<>` with).
            let readwrite = redirect.kind == crate::parser::RedirectKind::ReadWrite;
            let mut opened_file: Option<crate::fd::RedirectFile> = None;
            let raw = if let Some(file) = &stashed {
                file.handle
            } else {
                let opened = if write {
                    if redirect.append {
                        open_redirect_append(&self.session_path(
                            self.redirect_target_filesystem_path_for(redirect, &target),
                        ))
                        .map(crate::fd::RedirectFile::from)
                    } else {
                        self.create_redirect_output_for(Some(redirect), &target, redirect.clobber)
                            .map_err(|error| crate::posix_errors::path_error(&target, error))
                    }
                } else if readwrite {
                    self.probe_input_redirect_readwrite(&target)
                } else {
                    self.open_input_redirect(&target)
                };
                let Ok(file) = opened else {
                    continue;
                };
                let raw = file.as_raw();
                opened_file = Some(file);
                raw
            };
            let Ok(dup) = crate::fd::duplicate_handle_inheritable(raw) else {
                continue;
            };
            #[cfg(unix)]
            command_fd_pins.push((dup, fd));
            let path_label = match &stashed {
                Some(file) => file.path.to_string_lossy().into_owned(),
                None => target.clone(),
            };
            // rubash#2298: a self-opened `<>` description serves
            // both directions, so stamp BOTH env channels with the
            // one dup — the child's startup restore pairs equal
            // HANDLE/WHANDLE values into a single shared FileFd
            // (init.rs), and the pin above already delivers the
            // descriptor itself to foreign children. A stash-backed
            // entry keeps the read-channel stamp only: the stash is
            // an earlier entry's description, whose access mode is
            // that entry's own.
            let stamp_read = !write;
            let stamp_write = write || (readwrite && (opened_file.is_some() || pending_readwrite));
            if stamp_read {
                process.env(format!("__RUBASH_FD_HANDLE_{fd}"), format!("{dup:#x}"));
                process.env(format!("__RUBASH_FD_PATH_{fd}"), path_label.clone());
            }
            if stamp_write {
                process.env(format!("__RUBASH_FD_WHANDLE_{fd}"), format!("{dup:#x}"));
                process.env(format!("__RUBASH_FD_WPATH_{fd}"), path_label);
            }
            parent_side_dups.push(dup);
            fd_carriers.push((dup, fd));
            // rubash#2272: remember the description delivered at this
            // slot for a later {var} dup in the same list (see
            // walk_opened above).
            let walk_file = match (&stashed, &opened_file) {
                (Some(file), _) => Some(file.clone()),
                (None, Some(file)) => file.try_clone().ok().map(|clone| {
                    crate::executor::fd_table::FileFd::from_redirect_file(
                        clone,
                        target.clone().into(),
                    )
                }),
                (None, None) => None,
            };
            if let Some(file) = walk_file {
                walk_opened.insert(fd, file);
            }
            // The parent's own open was transient (GNU closes it after the
            // fork); the dup above is what the child holds.
            drop(opened_file);
        }
        // rubash#2281: closes whose position is the list's last
        // entry (or any defensive remainder) land now, before the
        // heredoc deliveries below and before the ambient pin
        // computation reads the table.
        while pending_close_idx < pending_closes.len() {
            let fd = pending_closes[pending_close_idx].1;
            pending_close_idx += 1;
            apply_pending_close_at(
                self,
                process,
                &mut command_fd_pins,
                &mut walk_opened,
                &mut numbered_dup_bindings,
                &mut fd_carriers,
                &mut dead_carriers,
                fd,
            );
        }
        // rubash#2272: `{var}<<EOF` bindings live in
        // heredoc_redirects, not redirects; the applier installed
        // their bodies as Text endpoints in the fd table. Deliver
        // each at its var's number through the same carrier shape as
        // the redirects-list text arm (deliver_fd_var_redirect).
        for redirect in &cmd.heredoc_redirects {
            let Some(name) = redirect.fd_var.as_deref() else {
                continue;
            };
            let Some(var_fd) = self.dynamic_fd_variable_value(name) else {
                continue;
            };
            fd_var_claimed.insert(var_fd);
            self.deliver_fd_var_text_binding(
                var_fd,
                var_fd,
                process,
                &mut command_fd_pins,
                &mut parent_side_dups,
                &mut fd_carriers,
            );
        }
        // rubash#1626: the env channel above only reaches rubash children
        // (init.rs restores the named handles at startup); a foreign child
        // — the /usr/bin/bash, cat, ls of the report — gets neither the
        // descriptor nor a usable number, and the table's handles are all
        // opened O_CLOEXEC, so nothing leaks through the raw fd space
        // either: every ambient fd bound by `exec N>file` / `exec N<file`
        // / `exec N<>file` fails EBADF there. GNU's fork simply inherits
        // the descriptors at their numbers. Mirror that on Unix with a
        // pre_exec pin (registered below); the pin table itself is
        // computed by ambient_fd_pins_for so hand-built pipeline stage
        // processes inherit the same descriptors (rubash#1688).
        #[cfg(unix)]
        let ambient_delivery = {
            let mut delivery = self.ambient_fd_pins_for(cmd);
            // rubash#1686: the command's own redirect descriptors ride
            // the same registration, appended after the ambient pins so
            // a command binding wins any slot both sides name (the pin
            // helper dup2's in list order).
            delivery.pins.extend(command_fd_pins);
            delivery
        };
        // rubash#1626: pin the ambient descriptors at their slot numbers
        // (see the pin table built above). The caller registers the
        // plan (FdPinPlan::register) before the /dev/fd operand attach
        // so a command-scoped operand pin — the most local binding —
        // wins any slot collision. rubash#2688: the same closure
        // retires the carriers the delivery stamped (see fd_carriers
        // above) once their slots are pinned — a foreign child then
        // sees each file at its slot number only. Carriers of unpinned
        // slots stay open as the rubash-child restore's fallback.
        #[cfg(unix)]
        parent_side_dups.extend(ambient_delivery.backing_dups.iter().copied());
        #[cfg(not(unix))]
        let _ = (&fd_carriers, &dead_carriers);
        ExternalFdDelivery {
            parent_side_dups,
            pins: FdPinPlan {
                #[cfg(unix)]
                pins: ambient_delivery.pins,
                #[cfg(unix)]
                devices: ambient_delivery.devices,
                #[cfg(unix)]
                carriers: fd_carriers,
                #[cfg(unix)]
                dead: dead_carriers,
            },
        }
    }

    /// rubash#2272: the env + pin stamp the numbered walk's tail
    /// performs, factored for the {var} delivery arms: duplicate the
    /// source handle as inheritable, name it in the child's
    /// environment at `fd`, and (on Unix) record the pre_exec pin so
    /// a foreign child receives the raw descriptor at that number —
    /// the same two channels as every other spawn delivery.
    #[allow(clippy::too_many_arguments)]
    fn stamp_child_fd_handle(
        &mut self,
        process: &mut Command,
        command_fd_pins: &mut FdPinVec,
        parent_side_dups: &mut Vec<crate::fd::HANDLE>,
        fd_carriers: &mut Vec<(crate::fd::HANDLE, u32)>,
        fd: u32,
        write: bool,
        raw: crate::fd::HANDLE,
        path_label: String,
    ) {
        let Ok(dup) = crate::fd::duplicate_handle_inheritable(raw) else {
            return;
        };
        #[cfg(unix)]
        command_fd_pins.push((dup, fd));
        #[cfg(not(unix))]
        let _ = &*command_fd_pins;
        process.env(
            format!("__RUBASH_FD_{}HANDLE_{fd}", if write { "W" } else { "" }),
            format!("{dup:#x}"),
        );
        process.env(
            format!("__RUBASH_FD_{}PATH_{fd}", if write { "W" } else { "" }),
            path_label,
        );
        parent_side_dups.push(dup);
        fd_carriers.push((dup, fd));
    }

    /// rubash#2531: stamp ONE resolved description on BOTH env
    /// channels at `fd` — the spawn-side shape of GNU's dup2
    /// (redir.c:1193): the child receives the descriptor itself, and
    /// its startup restore pairs equal HANDLE/WHANDLE values into a
    /// single shared FileFd (init.rs), so both directions move one
    /// offset (the numbered walk's `<>` arm stamps the same way).
    /// A {var} dup resolved against the list's own at-position
    /// bindings must stamp this way: the ambient stamp loop ran
    /// before the walk and already stamped the var's slot from the
    /// applier's AMBIENT copy of the source, and a single-channel
    /// stamp leaves the other channel's ambient value in place — a
    /// `>&N` dup then wrote through the at-position description
    /// while reads still served the ambient one (rubash#2562).
    // wide flat parameter list mirrors the upstream bash call shape
    #[allow(clippy::too_many_arguments)]
    fn stamp_child_fd_description(
        &mut self,
        process: &mut Command,
        command_fd_pins: &mut FdPinVec,
        parent_side_dups: &mut Vec<crate::fd::HANDLE>,
        fd_carriers: &mut Vec<(crate::fd::HANDLE, u32)>,
        fd: u32,
        raw: crate::fd::HANDLE,
        path_label: String,
    ) {
        let Ok(dup) = crate::fd::duplicate_handle_inheritable(raw) else {
            return;
        };
        #[cfg(unix)]
        command_fd_pins.push((dup, fd));
        #[cfg(not(unix))]
        let _ = &*command_fd_pins;
        process.env(format!("__RUBASH_FD_HANDLE_{fd}"), format!("{dup:#x}"));
        process.env(format!("__RUBASH_FD_PATH_{fd}"), path_label.clone());
        process.env(format!("__RUBASH_FD_WHANDLE_{fd}"), format!("{dup:#x}"));
        process.env(format!("__RUBASH_FD_WPATH_{fd}"), path_label);
        parent_side_dups.push(dup);
        fd_carriers.push((dup, fd));
    }

    /// rubash#2272: deliver one `{var}` redirect's binding to the
    /// spawn. The dynamic-fd applier (trap_exec.rs
    /// apply_dynamic_fd_var_redirects) ran ahead of dispatch and
    /// bound the var's descriptor into the fd table — the mirror of
    /// GNU binding in the forked child (redir.c:237 do_redirections;
    /// the {var} assignment proper is redir_varassign, redir.c:1010
    /// and :1113). Delivery then splits by what the applier
    /// installed:
    ///
    /// - File kinds (`<`, `>`, `>>`, `<>`): a File endpoint in the
    ///   table — the ambient stamp/pin in apply_external_fd_delivery
    ///   already delivers it at the var's number. Nothing to add.
    /// - Close forms: the applier recorded the close with this
    ///   entry's position; the delivery walk applies it when the
    ///   walk passes that position (apply_pending_close_at), so the
    ///   ambient stamp is revoked for the slot and the child
    ///   inherits it closed, as GNU's child does. Nothing to add.
    /// - Heredoc / here-string: a Text endpoint — no OS descriptor
    ///   exists to stamp. Materialize the body into a carrier file
    ///   and deliver the carrier at the var's number (the #2270
    ///   shape for numbered heredocs).
    /// - Dup forms: the applier copied the source endpoint into the
    ///   var's slot. A File copy rides the ambient delivery, but a
    ///   text or stdio copy has no stampable handle, and a source
    ///   bound earlier in the command's OWN list was never visible
    ///   to the applier (it resolves against the ambient table
    ///   only). GNU walks ONE ordered list in the child
    ///   (redir.c:237), so deliver_fd_var_dup resolves the source
    ///   here — own list first, then the ambient table.
    // wide flat parameter list mirrors the upstream bash call shape
    #[allow(clippy::too_many_arguments)]
    fn deliver_fd_var_redirect(
        &mut self,
        cmd: &CommandNode,
        position: usize,
        redirect: &crate::parser::Redirect,
        process: &mut Command,
        command_fd_pins: &mut FdPinVec,
        parent_side_dups: &mut Vec<crate::fd::HANDLE>,
        fd_carriers: &mut Vec<(crate::fd::HANDLE, u32)>,
        walk_opened: &std::collections::HashMap<
            u32,
            std::rc::Rc<crate::executor::fd_table::FileFd>,
        >,
        fd_var_claimed: &mut std::collections::HashSet<u32>,
    ) {
        let Some(name) = redirect.fd_var.as_deref() else {
            return;
        };
        match redirect.kind {
            crate::parser::RedirectKind::HereDoc | crate::parser::RedirectKind::HereString => {
                if let Some(var_fd) = self.dynamic_fd_variable_value(name) {
                    fd_var_claimed.insert(var_fd);
                    self.deliver_fd_var_text_binding(
                        var_fd,
                        var_fd,
                        process,
                        command_fd_pins,
                        parent_side_dups,
                        fd_carriers,
                    );
                }
            }
            crate::parser::RedirectKind::DuplicateInput
            | crate::parser::RedirectKind::DuplicateOutput => {
                self.deliver_fd_var_dup(
                    cmd,
                    position,
                    redirect,
                    name,
                    process,
                    command_fd_pins,
                    parent_side_dups,
                    fd_carriers,
                    walk_opened,
                    fd_var_claimed,
                );
            }
            // File kinds and close forms ride the ambient delivery
            // (see the doc comment above).
            _ => {}
        }
    }

    /// rubash#2272: materialize the text body bound at
    /// `snapshot_fd` (a heredoc / here-string body the dynamic-fd
    /// applier stored as a Text endpoint) into a carrier file and
    /// stamp/pin the carrier at `deliver_fd` — the installation the
    /// numbered heredoc arm performs with
    /// external_fd_heredoc_input (#2270), except the body here
    /// comes from the fd table's snapshot: the applier already
    /// expanded it, and a partially consumed persistent binding
    /// delivers its remaining text, as a GNU descriptor positioned
    /// at the same offset would. The two numbers differ only for
    /// the numbered dup arm (#2278), which reads the snapshot at
    /// the dup's source and delivers at the dup's target.
    fn deliver_fd_var_text_binding(
        &mut self,
        snapshot_fd: u32,
        deliver_fd: u32,
        process: &mut Command,
        command_fd_pins: &mut FdPinVec,
        parent_side_dups: &mut Vec<crate::fd::HANDLE>,
        fd_carriers: &mut Vec<(crate::fd::HANDLE, u32)>,
    ) {
        let Some((text, offset)) = self.fd_table.input_snapshot(snapshot_fd) else {
            return;
        };
        let body = text.get(offset.min(text.len())..).unwrap_or("").to_string();
        let Ok(carrier) = self.write_process_substitution_temp(&body) else {
            return;
        };
        self.shell_state
            .procsub_adhoc_carriers
            .borrow_mut()
            .push(carrier.clone());
        let carrier = carrier.display().to_string();
        let Ok(file) = self.open_input_redirect(&carrier) else {
            return;
        };
        let raw = file.as_raw();
        self.stamp_child_fd_handle(
            process,
            command_fd_pins,
            parent_side_dups,
            fd_carriers,
            deliver_fd,
            false,
            raw,
            carrier,
        );
    }

    /// rubash#2272: the descriptor number a `{var}` delivery lands
    /// on: the number the applier recorded in the var when it bound
    /// the entry. When the applier could not bind — its source
    /// resolution sees only the ambient table, and an own-list
    /// source is the case in point — allocate the number the way
    /// the applier's allocator does (fd_table.rs
    /// allocate_dynamic_with_limit): the lowest slot >= 10 free in
    /// the fd table, not claimed by the command's own numbered
    /// redirects, and not already claimed by an earlier {var}
    /// delivery in this walk. The parent variable itself stays
    /// untouched: GNU's assignment for an external command happens
    /// in the child and never reaches the parent (redir.c
    /// redir_varassign in the fork), so only the child's slot needs
    /// the number.
    fn fd_var_delivery_fd(
        &self,
        cmd: &CommandNode,
        name: &str,
        claimed: &mut std::collections::HashSet<u32>,
    ) -> u32 {
        if let Some(fd) = self.dynamic_fd_variable_value(name) {
            claimed.insert(fd);
            return fd;
        }
        let mut candidate = 10u32;
        loop {
            let taken = claimed.contains(&candidate)
                || cmd
                    .redirects
                    .iter()
                    .any(|entry| entry.fd == Some(candidate))
                || cmd
                    .heredoc_redirects
                    .iter()
                    .any(|entry| entry.fd == Some(candidate))
                || self.fd_table.entries.get(&candidate).is_some_and(|entry| {
                    !entry.closed && (entry.read.is_some() || entry.write.is_some())
                });
            if !taken {
                claimed.insert(candidate);
                return candidate;
            }
            candidate += 1;
        }
    }

    /// rubash#2272: deliver a `{var}` dup entry (`{v}<&N`, `{v}>&N`,
    /// and the move spellings — GNU's child observes a move as a
    /// copy plus a close of the source, and the close rides
    /// fd_var_pending_closes). Resolution order mirrors GNU's
    /// single ordered walk (redir.c:237 do_redirections):
    /// (1) a binding this walk already delivered for the source,
    /// (2) the fd-0 replay for the command's own stdin binding,
    /// (3) the applier's ambient copy when it is a File endpoint
    /// (already delivered by the ambient stamp), (4) the applier's
    /// copy when it is a text snapshot (carrier), (5) a stdio
    /// source, pinned child-locally.
    #[allow(clippy::too_many_arguments)]
    fn deliver_fd_var_dup(
        &mut self,
        cmd: &CommandNode,
        position: usize,
        redirect: &crate::parser::Redirect,
        name: &str,
        process: &mut Command,
        command_fd_pins: &mut FdPinVec,
        parent_side_dups: &mut Vec<crate::fd::HANDLE>,
        fd_carriers: &mut Vec<(crate::fd::HANDLE, u32)>,
        walk_opened: &std::collections::HashMap<
            u32,
            std::rc::Rc<crate::executor::fd_table::FileFd>,
        >,
        fd_var_claimed: &mut std::collections::HashSet<u32>,
    ) {
        let target = self.expand_redirect_target(redirect);
        let Some((source_fd, _move_source)) = redirect_target_fd_and_move(&target) else {
            return;
        };
        let write = matches!(redirect.kind, crate::parser::RedirectKind::DuplicateOutput);
        // (1) The command's own earlier binding for the source.
        // rubash#2531: the dup copies the descriptor whole
        // (redir.c:1193), so the delivery stamps the one description
        // on both channels — a write-only stamp left the ambient
        // loop's read stamp (the applier's ambient copy) in place
        // and the child read the WRONG file through the var's fd.
        if let Some(file) = walk_opened.get(&source_fd).cloned() {
            let var_fd = self.fd_var_delivery_fd(cmd, name, fd_var_claimed);
            let path = file.path.to_string_lossy().into_owned();
            self.stamp_child_fd_description(
                process,
                command_fd_pins,
                parent_side_dups,
                fd_carriers,
                var_fd,
                file.handle,
                path,
            );
            return;
        }
        // (2) fd-0 sources: fd-0 entries never enter this walk (the
        // stdin face owns them), so resolve the command's own stdin
        // binding through the #2235 replay. Same whole-description
        // stamp as (1): the replayed binding IS fd 0's at-position
        // descriptor, and a stale ambient write stamp for the var's
        // slot must not survive beside it.
        if !write && source_fd == 0 {
            if let Some(file) = self.own_input_binding_before(cmd, 0, position) {
                let var_fd = self.fd_var_delivery_fd(cmd, name, fd_var_claimed);
                let path = file.path.to_string_lossy().into_owned();
                self.stamp_child_fd_description(
                    process,
                    command_fd_pins,
                    parent_side_dups,
                    fd_carriers,
                    var_fd,
                    file.handle,
                    path,
                );
                return;
            }
        }
        let Some(var_fd) = self.dynamic_fd_variable_value(name) else {
            // The applier bound nothing and no own binding resolves
            // the source: the dup already failed with GNU's
            // diagnostic on the preflight face (the dup-before-bind
            // shapes) — there is nothing to deliver.
            return;
        };
        fd_var_claimed.insert(var_fd);
        // (3) The applier's copy is a File endpoint: the ambient
        // stamp already delivers it at the var's number.
        let file_delivered = if write {
            matches!(
                self.fd_table.write_endpoint(var_fd),
                Some(crate::executor::fd_table::FdWriteEndpoint::File(_))
            )
        } else {
            matches!(
                self.fd_table.read_endpoint(var_fd),
                Some(crate::executor::fd_table::FdReadEndpoint::File(_))
            )
        };
        if file_delivered {
            return;
        }
        // (4) The applier's copy is a text snapshot (a heredoc
        // body, a materialized stdin): deliver its remaining bytes
        // through a carrier, like the heredoc arm.
        if !write && self.fd_table.input_snapshot(var_fd).is_some() {
            self.deliver_fd_var_text_binding(
                var_fd,
                var_fd,
                process,
                command_fd_pins,
                parent_side_dups,
                fd_carriers,
            );
            return;
        }
        // (5) A stdio source: the description the child must share
        // is its OWN wired stdio slot, which exists only in the
        // child — pin the slot number across the fork.
        // std::process arranges the child's stdio before the
        // pre_exec callbacks run, and the pin helper stages sources
        // above the pin ceiling before dup2'ing, so the pin copies
        // the wired slot (the command's redirected stdin/stdout),
        // never the parent's, and never clobbers the slot itself.
        if source_fd <= 2 {
            #[cfg(unix)]
            command_fd_pins.push((source_fd as std::os::unix::io::RawFd, var_fd));
            #[cfg(not(unix))]
            let _ = &*command_fd_pins;
        }
    }

    /// rubash#2278: deliver one NUMBERED dup entry (`3<&0`,
    /// `4>&3`, `3>&1`) to the spawn. The numbered walk skipped dup
    /// spellings outright, so the child's slot stayed unbound
    /// (EBADF) even though GNU's single ordered walk services
    /// every dup with a dup2 of the source as bound at that walk
    /// position (redir.c:237 do_redirections; redir.c:1138
    /// do_redirection_internal, dup2 at :1193). Resolution order
    /// mirrors deliver_fd_var_dup's ladder, adapted to a walk with
    /// no dynamic-fd applier: (1) a binding this walk already
    /// delivered for the source slot, (2) the fd-0 replay for the
    /// command's own stdin binding, (3) the ambient fd table's
    /// endpoint at the source (a File endpoint stamps/pins
    /// directly; a symbolic standard-stream endpoint is captured
    /// from its process standard handle, rubash#4443; a text
    /// snapshot rides a carrier), (4) a stdio
    /// source — pinned child-locally when no later entry rebinds
    /// the source slot (the wired slot then IS the at-position
    /// binding), or captured parent-side from the shell's ambient
    /// stdio descriptor when a later entry does rebind it
    /// (`3<&0 <seed` must deliver the AMBIENT stdin, not the seed
    /// the later entry wires into the child's fd 0). An
    /// unresolvable source delivers nothing: a closed source was
    /// already diagnosed on the redirect preflight face, exactly
    /// as in the {var} ladder.
    #[allow(clippy::too_many_arguments)]

    /// rubash#4599: the plain-file binding this command's own list
    /// gives a stdio slot before `position`, as an opened FileFd.
    /// GNU's ordered walk binds the slot when the earlier entry
    /// runs (redir.c:237 do_redirections), so a numbered dup
    /// sourcing the slot copies THAT file binding — `>bound.txt
    /// 3>&1` makes fd 3 a dup of bound.txt, not of the process
    /// stdout. Returns None when the winning earlier entry is not
    /// a plain file (dup chain, close, heredoc, alias spelling):
    /// the caller's ambient resolution keeps those shapes.
    #[cfg(not(unix))]
    fn in_list_stdio_file(
        &mut self,
        cmd: &CommandNode,
        position: usize,
        source_fd: u32,
    ) -> Option<std::rc::Rc<crate::executor::fd_table::FileFd>> {
        use crate::executor::external_setup::InListBinding;
        let path = match self.in_list_binding(cmd, position, source_fd) {
            InListBinding::File(path) => path,
            _ => return None,
        };
        // The winning entry (the last one binding the slot before
        // the dup) decides the open mode; confirm it is the plain
        // entry in_list_binding resolved to `path`.
        for entry in cmd.redirects[..position].iter().rev() {
            if entry.fd_var.is_some() {
                continue;
            }
            let binds = match entry.kind {
                crate::parser::RedirectKind::CombinedOutput
                | crate::parser::RedirectKind::CombinedAppend => matches!(source_fd, 1 | 2),
                crate::parser::RedirectKind::Input
                | crate::parser::RedirectKind::DuplicateInput
                | crate::parser::RedirectKind::CloseInput
                | crate::parser::RedirectKind::HereDoc
                | crate::parser::RedirectKind::HereString
                | crate::parser::RedirectKind::ReadWrite => entry.fd.unwrap_or(0) == source_fd,
                crate::parser::RedirectKind::Output
                | crate::parser::RedirectKind::Append
                | crate::parser::RedirectKind::ClobberOutput
                | crate::parser::RedirectKind::DuplicateOutput
                | crate::parser::RedirectKind::CloseOutput => entry.fd.unwrap_or(1) == source_fd,
                _ => false,
            };
            if !binds {
                continue;
            }
            if !matches!(
                entry.kind,
                crate::parser::RedirectKind::Output
                    | crate::parser::RedirectKind::Append
                    | crate::parser::RedirectKind::ClobberOutput
                    | crate::parser::RedirectKind::CombinedOutput
                    | crate::parser::RedirectKind::CombinedAppend
                    | crate::parser::RedirectKind::ReadWrite
            ) {
                return None;
            }
            let target = self.expand_redirect_target(entry);
            let resolved = self.session_path(self.redirect_target_filesystem_path(&target));
            if resolved != path {
                return None;
            }
            let append = matches!(
                entry.kind,
                crate::parser::RedirectKind::Append | crate::parser::RedirectKind::CombinedAppend
            );
            let read_write = matches!(entry.kind, crate::parser::RedirectKind::ReadWrite);
            let file = std::fs::OpenOptions::new()
                .write(true)
                .read(read_write)
                .append(append)
                .create(true)
                .open(&path)
                .ok()?;
            return Some(crate::executor::fd_table::FileFd::from_file(file, path));
        }
        None
    }

    #[allow(clippy::too_many_arguments)]
    fn deliver_numbered_dup(
        &mut self,
        cmd: &CommandNode,
        position: usize,
        redirect: &crate::parser::Redirect,
        fd: u32,
        source_fd: u32,
        process: &mut Command,
        command_fd_pins: &mut FdPinVec,
        parent_side_dups: &mut Vec<crate::fd::HANDLE>,
        fd_carriers: &mut Vec<(crate::fd::HANDLE, u32)>,
        walk_opened: &mut std::collections::HashMap<
            u32,
            std::rc::Rc<crate::executor::fd_table::FileFd>,
        >,
        numbered_dup_bindings: &mut std::collections::HashMap<u32, NumberedDupBinding>,
        stage_stdio: Option<&StageStdioContext>,
    ) {
        let write = matches!(redirect.kind, crate::parser::RedirectKind::DuplicateOutput);
        // (1) A binding this walk already delivered for the source.
        if let Some(file) = walk_opened.get(&source_fd).cloned() {
            let path = file.path.to_string_lossy().into_owned();
            // rubash#2562: the walk opened ONE description for the
            // source (an input or readwrite binding of this list) —
            // the dup clones that description, so stamp the WHOLE
            // description (both channels off one dup) instead of
            // only the channel this dup's direction names. The
            // single-channel stamp left the child's other channel
            // to whatever the ambient delivery held for the slot —
            // the stale pattern rubash#2531 fixed in
            // deliver_fd_var_dup.
            self.stamp_child_fd_description(
                process,
                command_fd_pins,
                parent_side_dups,
                fd_carriers,
                fd,
                file.handle,
                path,
            );
            walk_opened.insert(fd, file);
            return;
        }
        if let Some(binding) = numbered_dup_bindings.get(&source_fd).copied() {
            #[cfg(unix)]
            {
                let source = match binding {
                    NumberedDupBinding::ChildSlot(slot) => slot as std::os::unix::io::RawFd,
                    NumberedDupBinding::Handle(handle) => handle,
                };
                command_fd_pins.push((source, fd));
            }
            #[cfg(not(unix))]
            let _ = &*command_fd_pins;
            numbered_dup_bindings.insert(fd, binding);
            return;
        }
        // (2) fd-0 sources: fd-0 entries never enter this walk
        // (the stdin face owns them), so resolve the command's own
        // stdin binding through the #2235 replay, as the {var}
        // ladder's step (2) does.
        if !write && source_fd == 0 {
            if let Some(file) = self.own_input_binding_before(cmd, 0, position) {
                let path = file.path.to_string_lossy().into_owned();
                self.stamp_child_fd_handle(
                    process,
                    command_fd_pins,
                    parent_side_dups,
                    fd_carriers,
                    fd,
                    false,
                    file.handle,
                    path,
                );
                walk_opened.insert(fd, file);
                return;
            }
        }
        // (3) The ambient fd table's endpoint at the source.
        let table_file = if write {
            match self.fd_table.write_endpoint(source_fd) {
                Some(crate::executor::fd_table::FdWriteEndpoint::File(file)) => Some(file),
                Some(crate::executor::fd_table::FdWriteEndpoint::CoprocStdin {
                    fd: file, ..
                }) => Some(file),
                _ => None,
            }
        } else {
            match self.fd_table.read_endpoint(source_fd) {
                Some(crate::executor::fd_table::FdReadEndpoint::File(file)) => Some(file),
                Some(crate::executor::fd_table::FdReadEndpoint::CoprocStdout {
                    fd: file, ..
                }) => Some(file),
                _ => None,
            }
        };
        if let Some(file) = table_file {
            let path = file.path.to_string_lossy().into_owned();
            self.stamp_child_fd_handle(
                process,
                command_fd_pins,
                parent_side_dups,
                fd_carriers,
                fd,
                write,
                file.handle,
                path,
            );
            walk_opened.insert(fd, file);
            return;
        }
        // (3b) rubash#4443: a symbolic standard-stream endpoint at the
        // source - an earlier `exec N>&1` / `N>&2` / `N<&0` bound the
        // shell's own stdio description into the table with no FileFd
        // behind it (FdWriteEndpoint::Stdout/Stderr,
        // FdReadEndpoint::InheritedProcessStdin). The ambient delivery
        // resolves the same endpoints through standard_backing
        // (rubash#2212); this ladder skipped them, so a self-dup
        // `8>&8` of an `exec 8>&2` binding - the modernish LOOP find
        // generator's shape - delivered nothing and the child exec'd
        // with the slot unbound (or, when the entry also carried a
        // stale read endpoint, with that stale binding). Capture the
        // backing descriptor parent-side, like step (4)'s rebound
        // capture: pinning the raw 0/1/2 number would read the
        // child's wired stdio slot at pre_exec time, which a list
        // entry rebinding that slot would corrupt.
        // Only aliases bound onto NUMBERED slots (>= 3) are served
        // here: such an alias froze the ambient description at exec
        // time, and pipeline stages inherit slots >= 3 unchanged
        // (a stage rewires only 0/1/2), so the ambient backing is
        // the description the dup must share. A symbolic endpoint
        // AT a stdio slot (source <= 2) is not an alias - it is the
        // slot's own description, whose at-position backing in a
        // pipeline stage is the stage's wired channel, not this
        // process's ambient handle; step (4) owns those sources and
        // already prefers the stage binding (dup_channels /
        // stdin_channel) when one is wired, falling back to the
        // child's wired slot. Resolving them here through
        // standard_backing captured the ambient handle and broke
        // the stage stdio-dup pins (rubash#2278/#2293).
        let standard_backing = if source_fd <= 2 {
            None
        } else if write {
            self.fd_table
                .write_endpoint(source_fd)
                .and_then(|endpoint| endpoint.standard_backing())
        } else {
            self.fd_table
                .read_endpoint(source_fd)
                .and_then(|endpoint| endpoint.standard_backing())
        };
        if let Some((handle, label)) = standard_backing {
            #[cfg(windows)]
            let usable = handle != 0;
            #[cfg(not(windows))]
            let usable = true;
            if usable {
                if let Ok(dup) = crate::fd::duplicate_handle_inheritable(handle) {
                    #[cfg(unix)]
                    command_fd_pins.push((dup, fd));
                    process.env(
                        format!("__RUBASH_FD_{}HANDLE_{fd}", if write { "W" } else { "" }),
                        format!("{dup:#x}"),
                    );
                    process.env(
                        format!("__RUBASH_FD_{}PATH_{fd}", if write { "W" } else { "" }),
                        label,
                    );
                    parent_side_dups.push(dup);
                    fd_carriers.push((dup, fd));
                    numbered_dup_bindings.insert(fd, NumberedDupBinding::Handle(dup));
                    return;
                }
            }
        }
        if !write && self.fd_table.input_snapshot(source_fd).is_some() {
            // A text endpoint (a heredoc body, a materialized
            // stdin): deliver its remaining bytes through a
            // carrier, like the {var} ladder's step (4).
            self.deliver_fd_var_text_binding(
                source_fd,
                fd,
                process,
                command_fd_pins,
                parent_side_dups,
                fd_carriers,
            );
            return;
        }
        // (4) A stdio source: the binding at this position is the
        // shell's ambient stdio, or an own-list binding of the
        // slot that the stdio faces already wired (an earlier
        // `>file` for a `3>&1`) — both are exactly what the
        // child's wired slot holds UNLESS a later entry rebinds
        // the slot, in which case the ambient descriptor must be
        // captured parent-side before the spawn rewires it.
        if source_fd <= 2 {
            if self.fd_table.is_closed(source_fd) {
                return;
            }
            let rebound_later = cmd.redirects.iter().enumerate().any(|(index, entry)| {
                index > position
                    && entry.fd_var.is_none()
                    && entry
                        .fd
                        .unwrap_or(if entry.is_input_side() { 0 } else { 1 })
                        == source_fd
            });
            if rebound_later {
                // rubash#2293: on the pipeline stage face the
                // at-position binding is the stage channel, not the
                // shell's ambient descriptor — GNU binds the
                // element's stdio to the inter-element pipes before
                // the element's own walk runs (execute_cmd.c:2620
                // execute_pipeline). Fd 0 is wired to the later
                // WINNER by the stdin face, so its at-position
                // binding is the payload channel the spawner
                // materialized as the context's stdin_channel; when
                // the stage's fd 0 is the live inherited descriptor
                // the channel is None and the ambient capture below
                // already names it. Fds 1/2 are wired to the stage's
                // capture pipes, but the routing walk places a
                // slot's captured payload WHOLE at the slot's final
                // target — a dup sharing fd 1's capture would land
                // in the file `1>f.txt` installs, not on the stage
                // pipe the dup copied. When the spawner materialized
                // a carrier for this dup (StageStdioContext::
                // dup_channels), pinning the carrier's write end is
                // the delivery; the child-local pin below remains
                // for stages the spawner served without a carrier.
                if let Some(stage) = stage_stdio {
                    if source_fd == 0 {
                        if let Some(channel) = stage.stdin_channel {
                            #[cfg(unix)]
                            command_fd_pins.push((channel, fd));
                            #[cfg(not(unix))]
                            let _ = &*command_fd_pins;
                            numbered_dup_bindings.insert(fd, NumberedDupBinding::Handle(channel));
                            return;
                        }
                    } else if let Some(channel) = stage
                        .dup_channels
                        .iter()
                        .find(|(target_fd, source, _)| *target_fd == fd && *source == source_fd)
                        .map(|(_, _, handle)| *handle)
                    {
                        #[cfg(unix)]
                        command_fd_pins.push((channel, fd));
                        #[cfg(not(unix))]
                        let _ = &*command_fd_pins;
                        numbered_dup_bindings.insert(fd, NumberedDupBinding::Handle(channel));
                        return;
                    } else {
                        #[cfg(unix)]
                        command_fd_pins.push((source_fd as std::os::unix::io::RawFd, fd));
                        #[cfg(not(unix))]
                        let _ = &*command_fd_pins;
                        numbered_dup_bindings.insert(fd, NumberedDupBinding::ChildSlot(source_fd));
                        return;
                    }
                }
                #[cfg(unix)]
                if let Ok(dup) =
                    crate::fd::duplicate_handle_inheritable(source_fd as std::os::unix::io::RawFd)
                {
                    command_fd_pins.push((dup, fd));
                    parent_side_dups.push(dup);
                    fd_carriers.push((dup, fd));
                    numbered_dup_bindings.insert(fd, NumberedDupBinding::Handle(dup));
                    return;
                }
                // The ambient descriptor could not be captured
                // (or the platform has no raw stdio handle to
                // capture): fall through to the child-local pin,
                // which at least delivers the slot's final binding.
            }
            #[cfg(unix)]
            command_fd_pins.push((source_fd as std::os::unix::io::RawFd, fd));
            #[cfg(not(unix))]
            {
                let _ = &*command_fd_pins;
                // rubash#4599: an earlier entry of THIS list bound the
                // source stdio slot to a plain file (`>bound.txt
                // 3>&1`): the dup copies that file binding, not the
                // process standard stream (see in_list_stdio_file).
                // The stdio faces own the slot's own wiring; this
                // stamp only names the dup's target.
                let in_list_file = if write {
                    self.in_list_stdio_file(cmd, position, source_fd)
                } else {
                    None
                };
                // rubash#4535: on Windows, child shells learn fd >= 3 from the
                // `__RUBASH_FD_*` env channel; stamp `3>&1` / `3>&2` / `3<&0`
                // directly (preferring the live capture write end for fd 1).
                let capture_file = if in_list_file.is_some() {
                    None
                } else if write && source_fd == 1 {
                    crate::executor::shell_options::active_capture_stream()
                        .and_then(|stream| crate::fd::duplicate_handle_cloexec(stream).ok())
                        .map(|handle| {
                            std::rc::Rc::new(crate::executor::fd_table::FileFd {
                                handle,
                                closed: std::cell::Cell::new(false),
                                adopted: false,
                                path: std::path::PathBuf::from("ambient:stdout"),
                                is_socket: crate::fd::is_socket_handle(handle),
                                datagram_buf: Default::default(),
                            })
                        })
                        .or_else(|| {
                            crate::executor::shell_options::background_capture_write_end().map(
                                |file| {
                                    crate::executor::fd_table::FileFd::from_file(
                                        file,
                                        std::path::PathBuf::from("ambient:stdout"),
                                    )
                                },
                            )
                        })
                } else {
                    None
                };
                if let Some(file) = in_list_file.or(capture_file) {
                    if let Ok(dup) = crate::fd::duplicate_handle_inheritable(file.handle) {
                        process.env(format!("__RUBASH_FD_WHANDLE_{fd}"), format!("{dup:#x}"));
                        process.env(
                            format!("__RUBASH_FD_WPATH_{fd}"),
                            file.path.to_string_lossy().into_owned(),
                        );
                        parent_side_dups.push(dup);
                        fd_carriers.push((dup, fd));
                    }
                } else {
                    let std_backing = match source_fd {
                        0 => crate::executor::fd_table::FdReadEndpoint::InheritedProcessStdin
                            .standard_backing(),
                        1 => crate::executor::fd_table::FdWriteEndpoint::Stdout.standard_backing(),
                        2 => crate::executor::fd_table::FdWriteEndpoint::Stderr.standard_backing(),
                        _ => None,
                    };
                    if let Some((handle, label)) = std_backing {
                        #[cfg(windows)]
                        let usable = handle != 0;
                        #[cfg(not(windows))]
                        let usable = true;
                        if usable {
                            if let Ok(dup) = crate::fd::duplicate_handle_inheritable(handle) {
                                process.env(
                                    format!(
                                        "__RUBASH_FD_{}HANDLE_{fd}",
                                        if write { "W" } else { "" }
                                    ),
                                    format!("{dup:#x}"),
                                );
                                process.env(
                                    format!(
                                        "__RUBASH_FD_{}PATH_{fd}",
                                        if write { "W" } else { "" }
                                    ),
                                    label,
                                );
                                parent_side_dups.push(dup);
                                fd_carriers.push((dup, fd));
                            }
                        }
                    }
                }
            }
            numbered_dup_bindings.insert(fd, NumberedDupBinding::ChildSlot(source_fd));
        }
    }

    /// Raw-fork direct async spawn (rubash#2925, unix only).
    ///
    /// GNU executes a background simple command as fork+exec
    /// (execute_cmd.c:5562+ `&`, :5709 `setup_async_signals`): the
    /// parent's fork returns immediately, so the next commands
    /// (`p=$!; kill -INT $p`) run while the child is still between
    /// fork and its SIGINT-ignore install — the kill lands, the child
    /// dies, `wait` reports 130. Rust's `Command::spawn` cannot do
    /// this: it synchronizes parent and child over an error pipe until
    /// the child execs, so by the time the parent dispatches the kill
    /// the ignore is already installed and the job survives (`w=0`,
    /// measured 15/15 on the `std` path).
    ///
    /// The child is built the way `Command::spawn` builds one, minus
    /// the sync: `chdir` to the session cwd, stdio dup2 (Null opens
    /// /dev/null in the child), close every other fd (GNU
    /// close_fd_bitmap; std's spawn does the same), the
    /// `child_pre_exec_reset_async`/`_grouped` hook, then `execve`.
    /// The grouped variant composes reset + setpgid (GNU jobs.c:2390
    /// make_child); the parent-side `group_spawned_child` completes the
    /// pair — do not add a bare setpgid at either site (the rubash#2233
    /// Gap-2 hunk that did was dropped in the merge with master).
    /// Everything the child needs is built in the parent BEFORE the
    /// fork (CStrings, argv/env pointer arrays, failure diagnostics):
    /// after fork the child makes async-signal-safe calls only
    /// (`chdir`/`open`/`dup2`/`close`/`signal`/`setpgid`/`execve`/
    /// `write`/`_exit`) and never allocates, locks, or touches Rust
    /// heap state. The fd-closing loop covers every fd the parent
    /// holds (fd table + pre-fork dups), floored at 1024 for
    /// Rust-internal descriptors outside the table; `libc` 0.2.186
    /// exposes no `close_range`, so the loop is the portable form.
    ///
    /// Execve failure (a TOCTOU race — the gate resolved the program
    /// microseconds earlier) is diagnosed by the child itself with
    /// raw `write(2)`: ENOENT takes the `spawn_error_diagnostic`
    /// classification (bad interpreter 126 / cannot-execute 127 /
    /// no-such-file 127), anything else prints the static errno text
    /// with status 126 (GNU shell_execve, execute_cmd.c:6126-6159).
    /// A `chdir` failure is rubash-specific — GNU's child inherits
    /// the already-chdir'd process cwd — and exits 1 with a
    /// diagnostic. rubash#3420: the child first fchdirs the cwd
    /// anchor fd (when it names the session cwd), so a deleted cwd
    /// whose inode the session still holds no longer fails at all;
    /// only a missing anchor plus an unresolvable spelling reaches
    /// the diagnostic. The parent returns the pid at once with no
    /// error-pipe sync; a fork/dup failure is the only parent error,
    /// reported like a `spawn` failure.
    #[cfg(unix)]
    pub(in crate::executor) fn spawn_async_direct(
        &self,
        exec_path: &std::path::Path,
        argv: &[String],
        stdio: [super::compound_exec::BackgroundStdio; 3],
        env_pairs: &[(String, String)],
        cwd: &std::path::Path,
        monitor: bool,
    ) -> std::io::Result<u32> {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;

        // ---- Parent-side preparation (may allocate; runs BEFORE fork) ----
        let mut argv_c: Vec<CString> = Vec::with_capacity(argv.len());
        for word in argv {
            argv_c.push(CString::new(word.as_str()).map_err(|_| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "argv contains an interior NUL",
                )
            })?);
        }
        let mut argv_p: Vec<*const libc::c_char> = argv_c.iter().map(|arg| arg.as_ptr()).collect();
        argv_p.push(std::ptr::null());
        let mut env_c: Vec<CString> = Vec::with_capacity(env_pairs.len());
        for (name, value) in env_pairs {
            env_c.push(
                CString::new(crate::executor::substitution_metadata::env_entry_c_bytes(
                    name, value,
                ))
                .map_err(|_| {
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "environment contains an interior NUL",
                    )
                })?,
            );
        }
        let mut env_p: Vec<*const libc::c_char> =
            env_c.iter().map(|entry| entry.as_ptr()).collect();
        env_p.push(std::ptr::null());
        let exec_c = CString::new(exec_path.as_os_str().as_bytes()).map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "executable path contains an interior NUL",
            )
        })?;
        let cwd_c = CString::new(cwd.as_os_str().as_bytes()).map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "working directory contains an interior NUL",
            )
        })?;

        // Stdio: dup File fds pre-fork — a second reference, so the
        // parent dropping its File after fork cannot close the child's
        // copy before the child dup2s it.
        let mut stdio_fd: [Option<libc::c_int>; 3] = [None, None, None];
        let mut stdio_null = [false; 3];
        for (index, entry) in stdio.into_iter().enumerate() {
            match entry {
                super::compound_exec::BackgroundStdio::Inherit => {}
                super::compound_exec::BackgroundStdio::Null => {
                    stdio_null[index] = true;
                }
                super::compound_exec::BackgroundStdio::File(file) => {
                    let dup = unsafe { libc::dup(file.as_raw()) };
                    if dup < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    stdio_fd[index] = Some(dup);
                }
            }
        }

        // Highest fd the child must close: every fd the parent holds
        // (fd table + pre-fork dups), floored at 1024.
        let mut max_fd: libc::c_int = 1024;
        if let Some(highest) = self.fd_table.entries.keys().max() {
            max_fd = max_fd.max(*highest as libc::c_int);
        }
        for dup in stdio_fd.iter().flatten() {
            max_fd = max_fd.max(*dup);
        }
        // rubash#3420: the cwd anchor fd rides into the child so the
        // raw-fork half can fchdir into the session cwd's inode when
        // the path spelling no longer resolves (deleted cwd, or a
        // ghost recreated at the same path) — the same two-state ask
        // stamp_spawn_cwd makes for Command spawns. The anchor is
        // borrowed from session state (its Arc<File> outlives the
        // spawn call) and must be counted in max_fd so the close loop
        // takes it before exec, exactly like every other inherited fd.
        let anchor_fd = self.session_cwd_anchor_fd();
        if let Some(fd) = anchor_fd {
            max_fd = max_fd.max(fd);
        }

        // Failure diagnostics, pre-built (the child writes them with raw
        // write(2) — the prolog is what `report_external_spawn_error`
        // would print for the same command).
        let fail_prefix = format!("{}{}: ", self.error_prefix(), exec_path.display());
        let (enoent_message, enoent_status, enoent_sys_error) = spawn_error_diagnostic(
            exec_path,
            cwd,
            &std::io::Error::from_raw_os_error(libc::ENOENT),
        );
        // rubash#2755: the pre-built ENOENT line takes the sys_error
        // prolog (no line segment) when the classification is the
        // bad-interpreter refusal, exactly as
        // report_external_spawn_error prints it.
        let fail_enoent_text = if enoent_sys_error {
            format!(
                "{}{}: {}\n",
                self.sys_error_prefix(),
                exec_path.display(),
                enoent_message
            )
        } else {
            format!("{fail_prefix}{enoent_message}\n")
        };
        let fail_prefix_c = CString::new(fail_prefix.clone()).map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "diagnostic prefix contains an interior NUL",
            )
        })?;
        let fail_enoent_c = CString::new(fail_enoent_text).map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "diagnostic text contains an interior NUL",
            )
        })?;

        // rubash#3219: the emulated-limit pairs a child born inside
        // an in-process fork region must carry (empty outside one);
        // applied in the child's tail before execve.
        let limit_pairs = crate::builtins::ulimit::emulated_limit_pairs(&self.shell_state.env_vars);

        // ---- fork: the parent returns the pid at once, no sync. ----
        let pid = unsafe { libc::fork() };
        if pid < 0 {
            for dup in stdio_fd.iter().flatten() {
                unsafe { libc::close(*dup) };
            }
            return Err(std::io::Error::last_os_error());
        }
        if pid == 0 {
            unsafe {
                raw_fork_async_child(
                    &exec_c,
                    argv_p.as_ptr(),
                    env_p.as_ptr(),
                    &cwd_c,
                    anchor_fd,
                    stdio_fd,
                    stdio_null,
                    max_fd,
                    monitor,
                    &fail_prefix_c,
                    &fail_enoent_c,
                    enoent_status,
                    &limit_pairs,
                );
            }
        }
        for dup in stdio_fd.iter().flatten() {
            unsafe { libc::close(*dup) };
        }
        Ok(pid as u32)
    }

    // wide flat parameter list mirrors the upstream bash call shape
    #[allow(clippy::too_many_arguments)]
    fn spawn_external_process(
        &mut self,
        cmd: &CommandNode,
        program: &Path,
        mut process: Command,
        used_shell: bool,
        mut dev_ops: crate::executor::dev_fd_operands::DevOperandMaterialization,
        // rubash#1832: true when the caller composed the process
        // environment to finality itself (the `env` emulation — its
        // composition already folded the tail SHLVL adjustment in and
        // applied env's own -i/-u/assignments). The exec-replace seam
        // must not stamp SHLVL over such an environment after the
        // fact; the direct disk-command path composes from shell
        // state and passes false.
        env_composed_final: bool,
        // rubash#4629: true when the caller EMPTIED the child
        // environment before composing it (`env -i` — GNU env execve's
        // with exactly what the command line adds). The fd-carrier
        // delivery below must not stamp the __RUBASH_FD_* transport
        // keys into such an environment: GNU semantics govern the
        // ENVIRONMENT, and the carriers are rubash's private fd
        // channel, not env content. Descriptors still cross through
        // the pin plan (the fork-exec dup2 channel, which never
        // touches the environment); Windows, where the env channel is
        // the only delivery, keeps the clean-env contract with no fd
        // bindings instead — the documented cost of the ruling.
        env_cleared: bool,
        // rubash#3828: descriptions the caller's preflight walk
        // already opened for this list, by redirect position (see
        // `OutputFdState::preopened`) — the fd>=3 delivery adopts
        // them instead of re-opening by path. None when no preflight
        // ran (the async spawn paths). rubash#3875: the ENOEXEC
        // fallback legs below forward whatever entries the first
        // attempt left unconsumed instead of dropping the map.
        mut preopened: Option<
            &mut std::collections::HashMap<usize, std::rc::Rc<crate::executor::fd_table::FileFd>>,
        >,
    ) -> Result<(), ExecuteError> {
        // rubash#2255: the fd delivery (ambient table stamps, the
        // command's own numbered redirects, the unix pin
        // registration) is shared with the sequential pipeline stage
        // spawner — see apply_external_fd_delivery.
        // rubash#4629: under an explicitly cleared child environment
        // (`env -i`) the delivery collects against a scratch Command —
        // the same shape exec_child_fd_setup already runs — so the
        // __RUBASH_FD_* stamps land nowhere and only the pin plan
        // replays onto the real child. `env -i` hands the child a
        // CLEAN environment (GNU coreutils env execve's with exactly
        // the -i command-line assignments); the carriers are rubash's
        // private fd-transport channel and must not surface as child
        // env content on that face. The pins are the OS-level
        // descriptor channel and never touch the environment, so
        // descriptors GNU's fork would keep crossing still cross —
        // env -i clears the environment, not the descriptor table.
        let parent_side_dups = if env_cleared {
            let mut scratch = std::process::Command::new("rubash-envi-fd-delivery");
            let delivery = self.collect_external_fd_delivery(
                cmd,
                &mut scratch,
                None,
                preopened.as_deref_mut(),
            );
            delivery.pins.register(&mut process);
            delivery.parent_side_dups
        } else {
            self.apply_external_fd_delivery(cmd, &mut process, None, preopened.as_deref_mut())
        };
        // rubash#2398: the job-control channel (see job_control_wait)
        // claims a plain interactive foreground spawn end to end —
        // the child leads its own process group (pre_exec below), the
        // parent repeats the setpgid after the fork (jobs.c:2455),
        // and the wait below registers the job and hands it the
        // terminal. Capture-shaped spawns keep the existing waits:
        // their readers own the child's output, and GNU's comsub
        // children share the shell's group (no WUNTRACED wait,
        // jobs.c:4077 subshell_environment condition).
        // rubash#2836 slice 4: the same claim extends to an external
        // child spawned inside an in-process subshell — GNU's subshell
        // is a real forked process in its own group, so its children
        // are waited on with WUNTRACED; here the child itself takes
        // the treatment (own group + handover + WUNTRACED wait) and on
        // a stop is parked as the subshell's job (see
        // job_control_channel_active_in_subshell and the Stopped arm
        // of wait_fg_child_job_control).
        #[cfg(unix)]
        let fg_job_control = (self.job_control_channel_active()
            || self.job_control_channel_active_in_subshell())
            && !matches!(
                self.external_stdio_outcome,
                Some(super::external_redirects::ExternalStdioOutcome::CapturePipe(..))
            )
            && !self.external_needs_fd_copy_capture(cmd);
        // rubash#229: restore GNU's child signal dispositions between fork
        // and exec (trap.c:1489 restore_original_signals) — without this a
        // policy/trap SIG_IGN in the shell survives exec and makes children
        // unkillable by that signal (sh -c 'kill -QUIT $$' exited 0).
        #[cfg(unix)]
        unsafe {
            use std::os::unix::process::CommandExt;
            process.pre_exec(crate::signals::child_pre_exec_reset);
        }
        // rubash#3219: a child born inside an in-process fork region
        // also takes the region's recorded ulimit pairs — the
        // virtualized set moved only this process's soft side, so
        // without this the child inherits the parent's hard limit
        // where GNU's forked child carries the region's pair
        // (builtins/ulimit.rs emulated_limit_pairs). No-op when no
        // cells exist (every top-level spawn).
        crate::builtins::ulimit::arm_emulated_limits(&mut process, &self.shell_state.env_vars);
        // rubash#2398: a job-control foreground child leads its own
        // process group (jobs.c:2390 make_child setpgid; a one-process
        // job's pipeline_pgrp is the child's own pid, jobs.c:2446) so
        // the terminal can be handed to its group and a ^Z stops the
        // child alone instead of the shell's whole group. Registered
        // after the signal reset; both run in the child before exec.
        #[cfg(unix)]
        if fg_job_control {
            unsafe {
                use std::os::unix::process::CommandExt;
                process.pre_exec(crate::signals::child_pre_exec_setpgid);
            }
        }

        // rubash#438: pin the buffered process-substitution pipe read ends at
        // their /dev/fd/N numbers in the child (fork-exec dup2), so the
        // literal argv word resolves through the OS /dev/fd layer like a
        // GNU fork.
        #[cfg(unix)]
        crate::executor::dev_fd_operands::attach_unix_dev_fd_operands(&mut process, &dev_ops);
        suppress_orphan_console(&mut process);
        // rubash#1497: GNU's nofork path (builtins/evalstring.c:126
        // should_suppress_fork, execute_cmd.c:5813
        // execute_disk_command): the last plain command of a -c string
        // REPLACES the shell process instead of forking. The Command
        // is fully prepared here (environment, stdio, fd channel,
        // pre_exec signal reset and /dev/fd pins), so exec it in
        // place: std's Command::exec runs the pre_exec closures
        // in-process, then execve; it returns only on failure, where
        // GNU's model has already committed — the shell diagnoses and
        // exits with the classified status rather than forking.
        #[cfg(unix)]
        if !used_shell && self.exec_replace_tail_ready(cmd, program, &dev_ops) {
            use std::io::Write;
            let _ = std::io::stdout().flush();
            let _ = std::io::stderr().flush();
            // rubash#2179: the image is about to be replaced; any
            // output-procsub feed still in flight would die with it.
            // Complete the transfers first (the consumers themselves
            // keep running, as GNU's do across this boundary).
            self.drain_procsub_feeds();
            // rubash#1832: the direct path composed this process
            // environment from the shell state, whose SHLVL is the
            // live level — stamp the adjusted one (GNU's
            // adjust_shell_level(-1) before maybe_make_export_env,
            // execute_cmd.c:5813-5817). An env-emulation process
            // (env_composed_final) already carries the composition's
            // final value: stamping here would resurrect a variable
            // env's -i/-u deliberately removed or supersede an
            // explicit assignment.
            if !env_composed_final {
                process.env("SHLVL", self.exec_replace_adjusted_shlvl());
            }
            use std::os::unix::process::CommandExt;
            let error = process.exec();
            let _ = self.report_external_spawn_error(cmd, program, error);
            std::process::exit(self.exit_code);
        }
        // rubash#1035: GNU shell_execve (execute_cmd.c:6126) execs the
        // program directly and only consults the file's first bytes when
        // the kernel refuses (ENOEXEC). Rust's spawn (posix_spawn) never
        // surfaces that refusal for scripts without `#!`: libc runs them
        // under /bin/sh instead — the WRONG shell (no `trap -p`, wrong
        // traps, wrong POSIX mode). Pre-empt the spawn for files the
        // kernel could not exec and feed the refusal classifier below a
        // synthetic ENOEXEC, so the ENOEXEC shell-script fallback (or the
        // bad-interpreter/binary refusal) applies exactly as if execve
        // had refused. The small header sniff costs microseconds against
        // the millisecond spawn; `used_shell` spawns already run under a shell
        // and skip it. Unix-only: Windows routes scripts through the shell
        // fallback before reaching any spawn (should_run_with_shell), so a
        // magic sniff here would only misroute batch files and MZ images.
        // The synthetic refusal must be ENOEXEC specifically: a file
        // without any execute bit would fail execve with EACCES instead,
        // and GNU reports that as Permission denied / 126 with no
        // shell-script fallback (execute_cmd.c:6126-6159 shell_execve;
        // rubash#1459). Non-executable files therefore take the real
        // spawn so the genuine EACCES reaches the diagnostic path.
        let spawned = if !used_shell
            && cfg!(unix)
            && !crate::executor::path::program_execs_directly(program)
            && crate::executor::path::is_executable_file(program)
        {
            Err(std::io::Error::from_raw_os_error(8))
        } else {
            // rubash#3932: a nofork-face spawn exports live-1 — GNU's
            // execute_disk_command decrements the level and rebuilds the
            // export environment on the nofork path (execute_cmd.c
            // 5813-5819, adjust_shell_level variables.c:849-892). The
            // adjustment reads the CURRENT variable (the forked-child
            // faces bind the command's prefix temp assignments first),
            // clamps at 0, and rebinds + auto-exports, so the entry is
            // written even when the shell's own SHLVL is absent or
            // unexported. An env-emulation process composed its child
            // environment to finality (the `env` builtin folds the
            // adjustment itself under the same face); stamping here
            // would resurrect an entry env's -i/-u removed.
            //
            // The -c tail stamp joins it for spawn shapes the exec
            // replacement itself refuses (rubash#1497): a respawned
            // child's captured -c tail — the process-substitution and
            // coproc producer children run `-c <body>` with their
            // stdout on the capture pipe, and GNU still marks that
            // body's single plain command (should_suppress_fork consults
            // no capture state), so the plain spawn carries the same
            // adjusted level the replaced process would have. The
            // state gate is the exec-replace face's own (interactive,
            // traps, FUNCTION_STDIN); the capture/refusal gates stay
            // exec-specific.
            let exec_replace_face = self.exec_replace_dispatch_stamp.get() != 0
                && self.exec_replace_tail_state_ready_any();
            // rubash#4446: a nofork / exec-replacement spawn takes
            // this layer's own fork slot — the child replaces the
            // layer's process image (GNU should_suppress_fork), so
            // its parent is the layer ABOVE this one, not this layer:
            // restamp the spawn-PPID over the child-of-layer value
            // the composition produced, or clear it when the layer
            // above is the real process level (getppid answers
            // correctly there). Ordinary spawns keep the composed
            // child-of-layer stamp. The unconditional face is the
            // async dispatch (execute_background_ast_command arms
            // CMD_NO_FORK for the SHLVL fold only): a background job
            // is a child of the layer that launched it — the layer
            // outlives it — so it is never restamped.
            if (self.nofork_spawn_dispatch_stamp.get() != 0
                && !self.nofork_spawn_face_unconditional.get())
                || exec_replace_face
            {
                let real_pid = std::process::id();
                let parent_layer = self.nofork_effective_parent_layer_pid();
                if parent_layer != real_pid {
                    process.env(SPAWN_PPID_KEY, format!("{parent_layer}:{real_pid}"));
                } else {
                    process.env_remove(SPAWN_PPID_KEY);
                }
            }
            if !env_composed_final && (self.nofork_spawn_adjust_allowed() || exec_replace_face) {
                let adjusted = if self.nofork_spawn_dispatch_stamp.get() != 0 {
                    self.nofork_spawn_adjusted_shlvl()
                } else {
                    self.exec_replace_adjusted_shlvl()
                };
                process.env("SHLVL", adjusted);
            }
            crate::fault_injection::spawn_command(&mut process)
        };
        // Drop the Command NOW: std retains every `Stdio::from(..)` it was
        // given (the #144 shared capture-pipe write clones among them), so a
        // still-live Command keeps the pipe's write end open in the parent
        // and the post-exit drain below would block on an EOF that cannot
        // arrive even after the child is gone. The child already holds its
        // own duplicated inheritable handles; GNU closes the parent's copies
        // right after the fork (redir.c do_redirection_internal runs in the
        // child).
        drop(process);
        match spawned {
            Ok(mut child) => {
                adopt_orphan_console(child.id());
                // rubash#2398: jobs.c:2455 — the parent repeats the
                // setpgid after the fork, closing the race where the
                // terminal handoff (or a group signal) targets the
                // child's new group before the child's own pre_exec
                // setpgid has run.
                #[cfg(unix)]
                if fg_job_control {
                    crate::signals::group_spawned_child(child.id());
                }
                for dup in parent_side_dups {
                    crate::fd::close_handle(dup);
                }
                // rubash#2094: when the stdio plan left a capture pipe to
                // collect, start draining it NOW — before the stdin feed
                // below and before the child wait. The feed is a
                // synchronous write_all of the whole payload; once the
                // payload and the child's output each exceed the pipe
                // buffer, the child stops reading (its output pipe is
                // full), the feed blocks mid-payload, and a drain that
                // only starts after the feed never runs — a three-way
                // deadlock (`out=$(dl | command sed …)` with ~128 KiB in
                // flight; measured hang threshold between 135,000 and
                // 140,000 bytes of payload). GNU forks, so its drain is
                // concurrent by construction: subst.c:7143
                // command_substitute dups the capture pipe into the
                // child, and the parent reads it (subst.c:7437
                // read_comsub) BEFORE waiting (subst.c:7441 wait_for).
                // This is the same discipline niubash#158 applied to the
                // concurrent pipeline members (drain the last member
                // before waiting on the producers). A non-capture outcome
                // is put back untouched for the handling below.
                let capture_drain = match self.external_stdio_outcome.take() {
                    Some(super::external_redirects::ExternalStdioOutcome::CapturePipe(
                        reader,
                        capture_generation,
                    )) => Some((
                        std::thread::spawn(move || {
                            use std::io::Read;
                            let mut reader = reader;
                            let mut merged = Vec::new();
                            reader.read_to_end(&mut merged).map(|_| merged)
                        }),
                        capture_generation,
                    )),
                    other => {
                        self.external_stdio_outcome = other;
                        None
                    }
                };
                // Only materialize the virtual stdin text when the child
                // actually owns a pipe — `<&N` on a real file handle uses
                // Stdio::from(dup) (no child.stdin to take), and draining
                // the fd to build a dropped string would corrupt the shared
                // offset.
                if let Some(mut stdin) = child.stdin.take() {
                    if let Some(input) = self.stdin_string_for_command_mut(cmd) {
                        // The input is shell text: raw-byte marker pairs
                        // (heredoc bodies, expanded bytes) must decode to
                        // real bytes for the child (GNU writes fd bytes).
                        // The feed itself must never fail the command or
                        // kill the shell when the child exits without
                        // reading (rubash#1822) — see feed_child_stdin.
                        crate::executor::shell_options::feed_child_stdin(
                            &mut stdin,
                            &crate::executor::substitution_metadata::shell_text_to_raw_bytes(
                                &input,
                            ),
                        )?;
                    }
                }

                if let Some((drain, capture_generation)) = capture_drain {
                    // rubash#2094: the capture drain has been running on
                    // its thread since before the stdin feed; the child
                    // wait, the signal-death note, the SIGCHLD trap and
                    // the generation-addressed routing keep exactly the
                    // order the serial drain produced (drain -> wait ->
                    // note -> trap -> route is observationally wait ->
                    // note -> trap -> route once the drain overlaps the
                    // feed). EOF follows the child's exit — the parent's
                    // own write-end copies dropped with the Command — so
                    // the join only collects the drained bytes.
                    let foreground_pid = child.id();
                    let status = self
                        .wait_external_child(&mut child, &self.signal_notice_command_text(cmd))?;
                    if let Some(signal) = crate::executor::wait_status::exit_status_signal(&status)
                    {
                        self.print_fg_signal_notice_now(
                            foreground_pid,
                            signal,
                            self.signal_notice_command_text(cmd),
                        )?;
                    }
                    self.run_sigchld_trap_for_reaped_child()?;
                    let merged = drain.join().map_err(|_| {
                        ExecuteError::IoError(std::io::Error::other(
                            "stdout capture drain thread panicked",
                        ))
                    })??;
                    super::shell_options::write_stdout_capture_at_generation(
                        &merged,
                        capture_generation,
                    )
                    .map_err(ExecuteError::IoError)?;
                    self.exit_code = crate::executor::wait_status::process_exit_status(&status);
                } else if let Some(outcome) = self.external_stdio_outcome.take() {
                    // niubash#144: the stdio plan already gave the child real
                    // handles; only the shared capture pipe needs collecting.
                    // Drain it to EOF first — the merged bytes stream in true
                    // write order through the ONE pipe both fds dup onto
                    // (GNU redir.c:1169-1170), unlike the retired two-pipe
                    // capture-replay.
                    let foreground_pid = child.id();
                    if let super::external_redirects::ExternalStdioOutcome::CapturePipe(
                        mut reader,
                        capture_generation,
                    ) = outcome
                    {
                        // Fallback for an outcome re-armed after the
                        // drain start above (no producer does so today —
                        // CapturePipe outcomes are claimed by capture_drain
                        // before the feed). Kept so this branch stays
                        // total over the outcome enum.
                        use std::io::Read;
                        let mut merged = Vec::new();
                        reader.read_to_end(&mut merged)?;
                        let status = self.wait_external_child(
                            &mut child,
                            &self.signal_notice_command_text(cmd),
                        )?;
                        if let Some(signal) =
                            crate::executor::wait_status::exit_status_signal(&status)
                        {
                            self.print_fg_signal_notice_now(
                                foreground_pid,
                                signal,
                                self.signal_notice_command_text(cmd),
                            )?;
                        }
                        self.run_sigchld_trap_for_reaped_child()?;
                        // Route the merged stream into the capture the
                        // plan materialized the pipe for — addressed by
                        // its recorded generation, NOT through fd 1's
                        // current endpoint: a function-call wrap may have
                        // rebound fd 1 since the plan (rubash#2031:
                        // `$(f 2>&1 >/dev/null)`, f's external leaf wrote
                        // its stderr into the capture pipe, and resolving
                        // the drain through fd 1 landed the bytes in the
                        // /dev/null target file instead of the
                        // substitution's capture).
                        super::shell_options::write_stdout_capture_at_generation(
                            &merged,
                            capture_generation,
                        )
                        .map_err(ExecuteError::IoError)?;
                        self.exit_code = crate::executor::wait_status::process_exit_status(&status);
                    } else {
                        // rubash#2398: the LiveHandles outcome is the
                        // plain interactive shape (the stdio plan arms
                        // it for every planned spawn) — the job-control
                        // wait claims it exactly like the no-outcome
                        // plain branch below; only CapturePipe outcomes
                        // stay on the existing wait (see fg_job_control).
                        #[cfg(unix)]
                        let wait_result = if fg_job_control {
                            self.wait_fg_child_job_control(
                                child,
                                self.signal_notice_command_text(cmd),
                                bash_job_stage_commands(cmd),
                            )
                        } else {
                            self.wait_external_child(
                                &mut child,
                                &self.signal_notice_command_text(cmd),
                            )
                        };
                        #[cfg(not(unix))]
                        let wait_result = self
                            .wait_external_child(&mut child, &self.signal_notice_command_text(cmd));
                        let status = wait_result?;
                        if let Some(signal) =
                            crate::executor::wait_status::exit_status_signal(&status)
                        {
                            self.print_fg_signal_notice_now(
                                foreground_pid,
                                signal,
                                self.signal_notice_command_text(cmd),
                            )?;
                        }
                        self.exit_code = crate::executor::wait_status::process_exit_status(&status);
                        // A reaped foreground child delivers SIGCHLD in
                        // GNU bash; a set trap runs once at this boundary
                        // (trap8.sub).
                        self.run_sigchld_trap_for_reaped_child()?;
                    }
                } else if self.external_needs_fd_copy_capture(cmd) {
                    let foreground_pid = child.id();
                    self.note_foreground_wait();
                    match child.wait_with_output() {
                        Ok(output) => {
                            self.exit_code = 0;
                            // rubash#229/#2769: a foreground child killed by
                            // a signal gets the jobs.c notify_of_job_status
                            // stderr notice synchronously at its wait
                            // (jobs.c:3385), not at the reader boundary.
                            if let Some(signal) =
                                crate::executor::wait_status::exit_status_signal(&output.status)
                            {
                                self.print_fg_signal_notice_now(
                                    foreground_pid,
                                    signal,
                                    self.signal_notice_command_text(cmd),
                                )?;
                            }
                            // A reaped foreground child delivers SIGCHLD in
                            // GNU bash; a set trap runs once at this
                            // boundary (trap8.sub).
                            self.run_sigchld_trap_for_reaped_child()?;
                            self.write_external_captured_streams(
                                cmd,
                                &output.stdout,
                                &output.stderr,
                            )?;
                            if self.exit_code == 0 {
                                self.exit_code = crate::executor::wait_status::process_exit_status(
                                    &output.status,
                                );
                            }
                        }
                        Err(error) => self.report_external_spawn_error(cmd, program, error)?,
                    }
                } else {
                    let foreground_pid = child.id();
                    // rubash#2398: with the job-control channel live,
                    // the wait is the WUNTRACED one — it registers the
                    // job, hands over the terminal, and returns 128 +
                    // stop-signal for a stopped child (jobs.c:3243),
                    // parking the child handle in background_children
                    // for fg/bg/wait. The post-wait handling below
                    // (signal-death note, exit code, SIGCHLD trap) is
                    // shared: a stopped status carries no signal, so
                    // only the exit code moves.
                    #[cfg(unix)]
                    let wait_result = if fg_job_control {
                        self.wait_fg_child_job_control(
                            child,
                            self.signal_notice_command_text(cmd),
                            bash_job_stage_commands(cmd),
                        )
                    } else {
                        self.wait_external_child(&mut child, &self.signal_notice_command_text(cmd))
                    };
                    #[cfg(not(unix))]
                    let wait_result =
                        self.wait_external_child(&mut child, &self.signal_notice_command_text(cmd));
                    match wait_result {
                        Ok(status) => {
                            // rubash#229/#2769: print the signal-death
                            // notice synchronously at the wait
                            // (jobs.c:3385), not at the reader boundary.
                            if let Some(signal) =
                                crate::executor::wait_status::exit_status_signal(&status)
                            {
                                self.print_fg_signal_notice_now(
                                    foreground_pid,
                                    signal,
                                    self.signal_notice_command_text(cmd),
                                )?;
                            }
                            self.exit_code =
                                crate::executor::wait_status::process_exit_status(&status);
                            // A reaped foreground child delivers SIGCHLD in
                            // GNU bash; a set trap runs once at this boundary
                            // (trap8.sub).
                            self.run_sigchld_trap_for_reaped_child()?;
                        }
                        Err(ExecuteError::IoError(error)) => {
                            self.report_external_spawn_error(cmd, program, error)?
                        }
                        // An untrapped terminating signal observed mid-wait:
                        // GNU's SIG_DFL kills the shell while it is still
                        // inside wait_for, so the 128+sig exit propagates
                        // instead of being reported as a spawn failure.
                        Err(error) => return Err(error),
                    }
                }
                // /dev/fd operands materialized as temps resolve now: write
                // endpoints flush into their target and consumed input fds
                // advance (GNU dup shares the fd offset).
                self.finish_dev_fd_operands(dev_ops);
            }
            Err(error) => {
                for dup in parent_side_dups {
                    crate::fd::close_handle(dup);
                }
                // The failed spawn never consumed the stdio plan; drop it so
                // no later command mistakes it for its own.
                self.external_stdio_outcome = None;
                if !used_shell && is_exec_format_error(&error) {
                    // GNU execute_cmd.c:6139-6233 (shell_execve): when the OS
                    // refuses to exec a file, its first bytes decide. A #!
                    // interpreter specifier whose interpreter cannot be
                    // resolved is refused ("bad interpreter", EX_NOEXEC =
                    // 126) instead of falling back to shell-script
                    // execution; a binary file (NUL in the first line, ELF
                    // magic) is refused as "cannot execute binary file"
                    // (EX_BINARY_FILE = 126).
                    if let Some((diagnostic, _)) = self.exec_format_refusal(cmd, program) {
                        let mut stderr = Vec::new();
                        let _ = writeln!(&mut stderr, "{diagnostic}");
                        // rubash#2602: the spawn produced no child and
                        // no fallback re-spawns it on this path — the
                        // operand record must not perform the deferred
                        // finish when it drops (nothing was consumed).
                        dev_ops.disarm_finish();
                        self.finish_external_error(cmd, &stderr, 126)?;
                        return Ok(());
                    }
                    // GNU execute_cmd.c:6237-6260: a text file the kernel
                    // refuses (ENOEXEC) is executed by the forked child as
                    // THIS shell in-process (args[0] = shell_name,
                    // sh_longjmp subshell_top_level -> shell.c:429-464
                    // shell_reinitialize) — a fresh shell with exported-env
                    // only and kernel-preserved SIG_IGN dispositions, NOT
                    // /bin/sh (trap2.sub's ERR trap and trap1.sub's
                    // `trap -p` must run under bash semantics). The Windows
                    // mailbox keeps the find_shell spawn: it cannot observe
                    // a real execve refusal for extensionless text files.
                    if cfg!(unix) {
                        // rubash#2345: on a rooted, opted-in executor
                        // the re-entry is a real spawn of this binary
                        // on the script — the forked-child boundary
                        // itself — prepared exactly like the
                        // find_shell spawn below (same cwd, env, and
                        // redirect application; the script argument
                        // carries the re-entry spelling so the child's
                        // $0/BASH_SOURCE match GNU's recorded name).
                        // Hosts and clones keep the in-process entry.
                        if self.real_shell_children_apply() {
                            if let (Ok(exe), Some(spelling)) = (
                                std::env::current_exe(),
                                self.enoexec_script_spelling(cmd, program),
                            ) {
                                let mut exe_process = Command::new(exe);
                                exe_process.arg(spelling);
                                exe_process.args(&cmd.words[1..]);
                                // G-02: children are born in the session cwd.
                                self.stamp_spawn_cwd(&mut exe_process);
                                self.apply_external_environment(cmd, &mut exe_process, program);
                                // rubash#2602: a redirect-setup failure
                                // here means no child ever ran on either
                                // spawn attempt — disarm the operand
                                // record before returning. (On success
                                // the record moves into the recursive
                                // spawn below, still armed.)
                                if let Err(error) = self.apply_external_redirects(
                                    cmd,
                                    &mut exe_process,
                                    preopened.as_deref_mut(),
                                ) {
                                    dev_ops.disarm_finish();
                                    return Err(error);
                                }
                                return self.spawn_external_process(
                                    cmd,
                                    program,
                                    exe_process,
                                    true,
                                    dev_ops,
                                    env_composed_final,
                                    env_cleared,
                                    preopened,
                                );
                            }
                        }
                        self.execute_enoexec_shell_script(cmd, program)?;
                        return Ok(());
                    }
                    if let Some(shell) = find_shell(&self.shell_state.env_vars) {
                        let mut shell_process = Command::new(shell);
                        shell_process.arg(program);
                        shell_process.args(&cmd.words[1..]);
                        // G-02: children are born in the session cwd.
                        self.stamp_spawn_cwd(&mut shell_process);
                        self.apply_external_environment(cmd, &mut shell_process, program);
                        // rubash#2602: same disarm as the re-entry
                        // spawn above — a redirect-setup failure means
                        // no child ever ran.
                        if let Err(error) = self.apply_external_redirects(
                            cmd,
                            &mut shell_process,
                            preopened.as_deref_mut(),
                        ) {
                            dev_ops.disarm_finish();
                            return Err(error);
                        }
                        return self.spawn_external_process(
                            cmd,
                            program,
                            shell_process,
                            true,
                            dev_ops,
                            env_composed_final,
                            env_cleared,
                            preopened,
                        );
                    }
                }
                // rubash#2602: a plain spawn failure with no fallback
                // taken — no child ran, so the operand record drops
                // disarmed (its donors stay untouched, as GNU's fork
                // failure leaves the parent's offsets alone).
                dev_ops.disarm_finish();
                self.report_external_spawn_error(cmd, program, error)?;
            }
        }

        Ok(())
    }

    /// GNU execute_cmd.c:6139-6233 (shell_execve + execute_shell_script):
    /// classify a file the OS refused to exec. Returns the refusal
    /// diagnostic and exit status when the file must not fall back to
    /// shell-script execution: an unresolvable #! interpreter ("bad
    /// interpreter", EX_NOEXEC) or a binary first line ("cannot execute
    /// binary file", EX_BINARY_FILE). None means the ENOEXEC fallback
    /// (running the file as a shell script) may proceed.
    pub(in crate::executor) fn exec_format_refusal(
        &self,
        cmd: &CommandNode,
        program: &Path,
    ) -> Option<(String, i32)> {
        let sample = std::fs::read(program).ok()?;
        if sample.len() >= 2 && sample[0] == b'#' && sample[1] == b'!' {
            let line_end = sample
                .iter()
                .position(|&byte| byte == b'\n')
                .unwrap_or(sample.len());
            let line = String::from_utf8_lossy(&sample[2..line_end]);
            let mut interp_words = line.split_whitespace();
            if let Some(interp) = interp_words.next() {
                // Kernel #! exec (execve(2)): the interpreter is the first
                // word with one optional argument. `#!/usr/bin/env sh` makes
                // the kernel exec /usr/bin/env with `sh` as its single
                // argument, and env(1) then execs the first `sh` found on
                // PATH (GNU baseline: `PATH=<dir>:$PATH tool alpha beta`
                // prints script:<joined-path>:alpha:2, exit 0). GNU bash
                // never sees that exchange on Linux — shell_execve
                // (execute_cmd.c:6126) only reports "bad interpreter"
                // (execute_cmd.c:6184) when the kernel's own execve failed,
                // e.g. `#!/no/such/interp` -> 126. Windows has no kernel #!
                // and no /usr/bin/env, so this mailbox stands in for both:
                // an `env` launcher resolves through the FOLLOWING word —
                // the program env would exec — and that target decides the
                // refusal. When the target itself is missing, GNU's exit is
                // env's 127 with env's own diagnostic, approximated here by
                // the same refusal shape with env's message text.
                let (effective_interp, env_launcher) = if std::path::Path::new(interp)
                    .file_name()
                    .is_some_and(|base| base == "env")
                {
                    match interp_words.next() {
                        Some(target) => (target, true),
                        None => (interp, false),
                    }
                } else {
                    (interp, false)
                };
                // GNU execute_shell_script re-execs through the named
                // interpreter; when it resolves, the shell-script fallback
                // stands in for that exec here. The standard shells resolve
                // through the fallback without a refusal.
                let interp_resolves = matches!(effective_interp, "sh" | "bash" | "dash" | "rubash")
                    || effective_interp.ends_with("/sh")
                    || effective_interp.ends_with("/bash")
                    || crate::executor::path::find_user_command(
                        effective_interp,
                        &self.shell_state.env_vars,
                    )
                    .is_some();
                if !interp_resolves {
                    // A missing env target is the env child's own failure
                    // (GNU: `env: 'x': No such file or directory`, exit
                    // 127, printed by /usr/bin/env itself); a missing
                    // direct interpreter is the shell_execve refusal
                    // (execute_cmd.c:6184, exit 126).
                    let diagnostic = if env_launcher {
                        format!("env: '{effective_interp}': No such file or directory")
                    } else {
                        let interp = match interp.strip_suffix('\r') {
                            Some(stem) => format!("{stem}^M"),
                            None => interp.to_string(),
                        };
                        format!(
                            "{}{}: {}: bad interpreter: No such file or directory",
                            self.sys_error_prefix(),
                            cmd.words.first().map(String::as_str).unwrap_or_default(),
                            interp
                        )
                    };
                    return Some((diagnostic, if env_launcher { 127 } else { 126 }));
                }
                return None;
            }
        }
        if crate::script_driver::check_binary_file(&sample) {
            // The refusal is internal_error's (execute_cmd.c:6228),
            // which carries the command's line and appends
            // strerror(ENOEXEC): GNU 5.3.20 answers `./x` (a corrupt
            // ELF image) with `bash: line 1: ./x: cannot execute
            // binary file: Exec format error`.
            return Some((
                format!(
                    "{}{}: cannot execute binary file: Exec format error",
                    self.error_prefix_for_line(cmd.line.unwrap_or(1)),
                    cmd.words.first().map(String::as_str).unwrap_or_default()
                ),
                126,
            ));
        }
        None
    }

    fn report_external_spawn_error(
        &mut self,
        cmd: &CommandNode,
        program: &Path,
        error: io::Error,
    ) -> Result<(), ExecuteError> {
        let mut stderr = Vec::new();
        // GNU report_prolog (errors.c:75-120): a script-context exec failure
        // prints `$0: line N: word: message` — the same prolog every other
        // diagnostic uses (rubash#231: the bare `rubash:` prefix dropped the
        // script/line attribution GNU prints). shell_execve's sibling
        // classifications report via internal_error / file_error, so
        // their prefix honors gnu_errfmt (rubash#1038); the
        // bad-interpreter refusal alone reports via sys_error
        // (error_prolog(0), no line segment — rubash#2755).
        // GNU shell_execve (execute_cmd.c:6126-6159) reports the execve
        // failure against the filename it handed to execve: the
        // PATH-joined form the walk built (findcmd.c sh_makepath;
        // file_to_lose_on fallback included) — `noexec.sh` found via
        // an absolute PATH entry prints the absolute candidate path
        // (rubash#231), but a relative PATH entry prints the joined
        // relative form, e.g. `sub/mycmd` (rubash#3827) — and the
        // typed word itself for a slash-bearing name, which is never
        // searched (findcmd.c:385-387 savestring(pathname)).
        //
        // The status is NOT uniformly EX_NOEXEC: shell_execve sets
        // last_command_exit_value = (errno == ENOENT) ? EX_NOTFOUND (127)
        // : EX_NOEXEC (126) (execute_cmd.c:6143). A command the PATH walk
        // resolved whose image the kernel then cannot load — an ELF whose
        // PT_INTERP loader is missing is the common case — fails execve
        // with ENOENT and must surface as a LOOKUP failure (127), not an
        // exec refusal (126): scripts branch on 126-vs-127 (rubash#1172).
        // The diagnostic follows the same switch: an existing executable
        // file with a #! line names its interpreter ("bad interpreter",
        // EX_NOEXEC); an existing executable non-#! file is "cannot
        // execute: required file not found" (EX_NOTFOUND); anything else
        // keeps the plain errno text via file_error.
        let (message, status, sys_error) =
            spawn_error_diagnostic(program, &self.shell_state.cwd, &error);
        let prefix = if sys_error {
            self.sys_error_prefix()
        } else {
            self.error_prefix()
        };
        let word = cmd.words.first().map(String::as_str).unwrap_or_default();
        let report_name = if crate::executor::path::has_path_separator(word) {
            crate::executor::substitution_metadata::fold_literal_char_escapes(word)
        } else {
            // rubash#3827: the execve filename is the walk's as-written
            // join, so a relative PATH entry reports `sub/mycmd`, never
            // the session-cwd-anchored absolute form. Derive it through
            // the shared funnel (rubash#2378/#2442); it declines (None)
            // when the resolution did not itself produce the join (a
            // hash-table hit, an empty-element bare name), keeping the
            // anchored display for those shapes.
            crate::executor::path::spawn_exec_name(word, program, &self.shell_state.env_vars)
                .unwrap_or_else(|| program.display().to_string())
        };
        writeln!(&mut stderr, "{}{}: {}", prefix, report_name, message)?;
        self.finish_external_error(cmd, &stderr, status)
    }
}

#[cfg(unix)]
/// Holds untrapped SIGINT at the recording handler across one
/// foreground blocking wait when the shell is an interactive reader
/// session (kernel disposition is SIG_DFL). GNU jobs.c:3086-3102
/// wait_for swaps in wait_sigint_handler for the wait: the handler
/// only RECORDS the delivery (trap.c trap_handler ->
/// set_trap_state), so an interactive shell never dies mid-wait —
/// including when it shares the child's process group (no job
/// control) and its own copy of ^C arrives during waitpid
/// (rubash#1250). This used to install SIG_IGN:
/// the shell survived, but its own copy of the delivery vanished
/// unrecorded, leaving the line-discard verdict nothing to consult.
/// The hold is the same one the builtin-sleep guard uses
/// (kill::hold_fg_sigint): arrivals queue in the kernel backend while
/// FG_INT_HOLD keeps reconcile from flipping SIGINT back to Default
/// mid-wait; Drop releases the hold. Trapped SIGINT keeps its handler
/// (disposition != DFL) so trap recording is untouched, and
/// entry-ignored SIGINT stays ignored. Shared with the pipeline
/// job-control wait (rubash#2836 slice 4), which forwards a shell-side
/// SIGINT to the whole job group the same way this wait forwards it to
/// one child — hence the executor-wide visibility.
pub(in crate::executor) struct ForegroundWaitSigintGuard {
    armed: bool,
    /// rubash#2729: the record-only arm GNU installs for every
    /// non-job-controlled foreground wait (jobs.c:3088-3102
    /// wait_sigint_handler), including a non-interactive script
    /// shell's: a shell-addressed SIGINT during the wait is recorded
    /// (wait_sigint_received) and adjudicated by the job's outcome
    /// (jobs.c:4157-4163 child_caught_sigint, 4410ff cleanup) —
    /// never forwarded and never a mid-wait death.
    script_recording: bool,
    /// Whether this arm installed the mailbox routing itself
    /// (hold_fg_sigint); Drop releases the hold only then — a
    /// trapped/ignored SIGINT arm changes no disposition, and
    /// releasing would flip the trap table's Handler back to the
    /// steady state mid-session.
    held: bool,
    /// Kernel-SIGINT epoch snapshot taken when the wait starts
    /// (rubash#1990): the sliced wait forwards the interrupt to the
    /// child once the epoch moves past this value.
    sigint_epoch_at_arm: u64,
}

#[cfg(unix)]
impl ForegroundWaitSigintGuard {
    pub(in crate::executor) fn hold_if_interactive_untrapped(executor: &Executor) -> Self {
        if !foreground_sigint_needs_protection(executor) {
            return Self {
                armed: false,
                script_recording: false,
                held: false,
                sigint_epoch_at_arm: 0,
            };
        }
        crate::signals::hold_fg_sigint();
        Self {
            armed: true,
            script_recording: false,
            held: true,
            sigint_epoch_at_arm: crate::signals::sigint_kernel_epoch(),
        }
    }

    /// rubash#2729: the script-shell arm — GNU installs the recording
    /// handler for a non-interactive wait too (the jobs.c:3088
    /// `job_control == 0` branch; rubash foreground children share the
    /// shell's process group, so the arm covers every script wait).
    /// An untrapped SIG_DFL swaps to the mailbox handler for the
    /// wait's span; a trapped SIGINT is already mailbox-routed (the
    /// arm only enables the drain's swallow, no disposition change);
    /// an ignored SIGINT stays unarmed (GNU restores SIG_IGN:
    /// jobs.c:3100-3101).
    pub(in crate::executor) fn hold_for_script_wait(executor: &Executor) -> Self {
        if executor.interactive_reader_session() || sigint_disposition_is_ignored() {
            return Self {
                armed: false,
                script_recording: false,
                held: false,
                sigint_epoch_at_arm: 0,
            };
        }
        if sigint_disposition_is_default() {
            crate::signals::hold_fg_sigint();
            return Self {
                armed: false,
                script_recording: true,
                held: true,
                sigint_epoch_at_arm: 0,
            };
        }
        Self {
            armed: false,
            script_recording: true,
            held: false,
            sigint_epoch_at_arm: 0,
        }
    }

    pub(in crate::executor) fn records_for_script(&self) -> bool {
        self.script_recording
    }

    pub(in crate::executor) fn is_armed(&self) -> bool {
        self.armed
    }

    pub(in crate::executor) fn sigint_epoch_at_arm(&self) -> u64 {
        self.sigint_epoch_at_arm
    }

    pub(in crate::executor) fn release_and_take_sigint(mut self) -> bool {
        if self.held {
            self.held = false;
            crate::signals::release_fg_sigint_and_take_pending()
        } else {
            false
        }
    }
}

/// Drain the kernel pending queue the way the foreground waits
/// consume it (shared by wait_fg_child_sliced and the rubash#2398
/// job-control wait): arrivals move from the kernel backend into the
/// pending queues (a kernel SIGINT advances the epoch). Everything is
/// requeued for the command boundary EXCEPT the SIGINT that advanced
/// the epoch: that arrival is THIS wait's interrupt, and the wait
/// consumes it the way the builtin guard does — leaving it queued
/// would re-adjudicate it against the NEXT input line (discarding
/// that line as if it were the interrupted one). If the child
/// survives the forward and exits normally, the consumed interrupt is
/// forgotten with it, matching the child_caught_sigint outcome (see
/// wait_fg_child_sliced). Returns true when the SIGINT epoch moved
/// past the guard's arm snapshot, i.e. the caller should forward.
/// Shared with the pipeline job-control wait (rubash#2836 slice 4).
#[cfg(unix)]
pub(in crate::executor) fn fg_forward_drain(sigint_guard: &ForegroundWaitSigintGuard) -> bool {
    let pending = crate::signals::take_pending_signals_now(std::process::id()).unwrap_or_default();
    let epoch_moved = crate::signals::sigint_kernel_epoch() != sigint_guard.sigint_epoch_at_arm();
    if !pending.is_empty() {
        let rest: Vec<i32> = if epoch_moved {
            pending
                .into_iter()
                .filter(|&signal| signal != libc::SIGINT)
                .collect()
        } else {
            pending
        };
        if !rest.is_empty() {
            crate::signals::requeue_pending_signals(rest);
        }
    }
    epoch_moved
}

/// rubash#3284: unix sliced form of the UNARMED foreground wait —
/// the shared draining wait for every foreground child wait that has
/// no SIGINT guard to arm (non-interactive shells, trapped SIGINT).
/// GNU jobs.c:3064 wait_for runs CHECK_TERMSIG (quit.h:53) inside its
/// wait loop: a terminating delivery the shell catches (an EXIT trap
/// is armed, or an interactive SIGHUP) calls sig.c:590
/// termsig_handler at once — EXIT trap, then sig.c:650 kill_shell
/// re-raises the signal so the shell dies BY it mid-wait, never at
/// the job's natural end. The mailbox port records such a delivery
/// instead of dying (the handler cannot run the EXIT trap from signal
/// context), so the engine must drain the mailbox between slices
/// (observe_signals_while_blocked); a plain blocking waitpid never
/// observes it, which is the 2.4s-vs-0.05s gap in the issue.
/// rubash#4332: the blocking wait that hid the record was std's
/// `Child::wait`, which retries EINTR internally; this loop blocks
/// in fd::waitpid_blocking, a RAW waitpid — the kernel wakes it at
/// the child's exit (no 10 ms slice tax after the exit) and a
/// handled delivery interrupts it, so the observe below still runs
/// mid-wait, at delivery time rather than slice time.
/// On an untrapped terminating delivery observe records the
/// termsig-death mark and unwinds ExitCode(128+sig); the child is
/// killed and reaped first so the shell's prompt death is observable
/// (a lingering child would hold the shell's stdout pipe open past
/// its death) — the same abort model the non-unix branch of
/// wait_external_child and the pipeline waits use. Trapped
/// deliveries are re-queued by observe and deferred to the command
/// boundary, GNU's trap-completes-first rule (execute_cmd.c:643
/// run_pending_traps). The SIGINT-guarded wait keeps its own sliced
/// form below: it forwards the recorded terminal SIGINT to the child
/// instead of aborting the wait outright.
#[cfg(unix)]
/// rubash#3401: widened from `pub(in crate::executor)` — the `exec`
/// builtin's simulated wait (builtins::exec) is the same draining-wait
/// shape and now calls this directly instead of a bare `child.wait()`.
pub(crate) fn wait_fg_child_draining(
    executor: &mut Executor,
    child: &mut std::process::Child,
) -> Result<std::process::ExitStatus, ExecuteError> {
    loop {
        if let Err(err) = crate::fault_injection::maybe_inject_wait_eintr() {
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(ExecuteError::IoError(err));
        }
        if let Some(status) = child.try_wait().map_err(ExecuteError::IoError)? {
            return Ok(status);
        }
        if let Err(error) = executor.observe_signals_while_blocked() {
            let _ = child.kill();
            let _ = child.wait();
            super::read_helpers::note_reaped_child_cpu(child);
            return Err(error);
        }
        match crate::fd::waitpid_blocking(child.id()) {
            Ok(status) => return Ok(status),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(ExecuteError::IoError(error)),
        }
    }
}

/// rubash#3401: non-unix twin of the draining wait. There is no
/// termsig/mailbox model off unix (no `observe_signals_while_blocked`,
/// no SIGTERM deferral), so the wait is the plain blocking wait — the
/// same shape the fast path's `#[cfg(not(unix))]` arm and the non-unix
/// branches of `wait_external_child` use. It exists so the
/// `builtins::exec` call sites (which are not cfg-gated) resolve on
/// every platform; without it the ungated re-export in `executor/mod.rs`
/// is E0432 on Windows (CI run 43278490674, both windows-latest legs).
#[cfg(not(unix))]
pub(crate) fn wait_fg_child_draining(
    executor: &mut Executor,
    child: &mut std::process::Child,
) -> Result<std::process::ExitStatus, ExecuteError> {
    // A real foreground child wait is wait_for-grade on every
    // platform (jobs.c:3064 blocked in waitchld; jobs.c:3385
    // notify_and_cleanup -> coproc_reap disposal) — move both marks
    // like wait_external_child's arm above (rubash#3948).
    executor.note_foreground_wait();
    while let Err(err) = crate::fault_injection::maybe_inject_wait_eintr() {
        if err.kind() == std::io::ErrorKind::Interrupted {
            continue;
        }
        return Err(ExecuteError::IoError(err));
    }
    child.wait().map_err(ExecuteError::IoError)
}

/// rubash#2729: the record-only foreground wait for a script shell —
/// the shape of wait_fg_child_draining with GNU's wait_sigint_handler
/// discipline (jobs.c:2908): a shell-addressed SIGINT arriving during
/// the wait is swallowed into `sigint_received` (wait_sigint_received)
/// instead of adjudicating mid-wait; the caller's tail classifies it
/// by the child's outcome (jobs.c:4157-4163, 4410ff). Every other
/// delivery drains through the shared observe path — a termsig death
/// still aborts the wait (CHECK_TERMSIG, quit.h:53). The tail drain
/// inside the loop's final try_wait covers a SIGINT that lands
/// between the last slice and the reap: GNU's handler stays installed
/// until wait_for's cleanup restores it, so such an arrival is still
/// wait_sigint_received for this wait.
#[cfg(unix)]
fn wait_fg_child_recording(
    executor: &mut Executor,
    child: &mut std::process::Child,
    sigint_received: &mut bool,
) -> Result<std::process::ExitStatus, ExecuteError> {
    let status = loop {
        if let Err(err) = crate::fault_injection::maybe_inject_wait_eintr() {
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(ExecuteError::IoError(err));
        }
        if let Some(status) = child.try_wait().map_err(ExecuteError::IoError)? {
            break status;
        }
        if let Err(error) = executor.observe_signals_while_blocked_recording_sigint(sigint_received)
        {
            let _ = child.kill();
            let _ = child.wait();
            super::read_helpers::note_reaped_child_cpu(child);
            return Err(error);
        }
        // rubash#4332: block in a raw waitpid (see
        // wait_fg_child_draining); a handled delivery interrupts
        // the block and the loop's observe records it, as the
        // slice cadence did.
        match crate::fd::waitpid_blocking(child.id()) {
            Ok(status) => break status,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(ExecuteError::IoError(error)),
        }
    };
    // The handler is still installed for one more instant —
    // give a just-landed SIGINT its recorded verdict before
    // the guard's Drop restores the steady disposition.
    let pending = crate::signals::take_pending_signals_now(std::process::id()).unwrap_or_default();
    if !pending.is_empty() {
        let mut rest = Vec::with_capacity(pending.len());
        for signal in pending {
            if signal == libc::SIGINT {
                *sigint_received = true;
            } else {
                rest.push(signal);
            }
        }
        crate::signals::requeue_pending_signals(rest);
    }
    Ok(status)
}

/// rubash#1990: sliced form of the armed foreground wait. GNU never
/// needs to forward: its children lead their own process groups and
/// the terminal's group delivery reaches them directly, so wait_for
/// (jobs.c:3064) only has to record the shell's own copy. rubash
/// children share the shell's process group, so on a healthy terminal
/// the same delivery reaches them too — but when the spawn
/// arrangement leaves the child outside the terminal's foreground
/// group (the Termux/Android PTY sessions behind rubash#1990, a child
/// that re-sessions itself), the delivery reaches ONLY the shell: the
/// plain blocking wait then sat until the child's natural end and the
/// recorded interrupt was forgotten ($?=0), while the session had no
/// way to make the current command die. Forwarding the recorded
/// kernel SIGINT to the child restores the invariant the group
/// delivery was supposed to provide: the foreground command dies on
/// ^C, is reaped here, and the wait reports its SIGINT death to the
/// #1639 unwind as usual. A child that catches or blocks SIGINT is
/// forwarded to exactly once and then left alone — GNU's
/// child_caught_sigint case (jobs.c waitchld cleanup): the wait
/// completes with the child's own status.
#[cfg(unix)]
fn wait_fg_child_sliced(
    child: &mut std::process::Child,
    sigint_guard: &ForegroundWaitSigintGuard,
) -> Result<std::process::ExitStatus, ExecuteError> {
    let child_pid = child.id() as i32;
    let mut forwarded = false;
    loop {
        if let Err(err) = crate::fault_injection::maybe_inject_wait_eintr() {
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err(ExecuteError::IoError(err));
        }
        if let Some(status) = child.try_wait().map_err(ExecuteError::IoError)? {
            return Ok(status);
        }
        if !forwarded && fg_forward_drain(sigint_guard) {
            forward_sigint_to_fg_child(child_pid);
            forwarded = true;
        }
        // rubash#4332: block in a raw waitpid (see
        // wait_fg_child_draining); the delivery that records a
        // SIGINT interrupts the block, and the drain above runs
        // before the next block.
        match crate::fd::waitpid_blocking(child.id()) {
            Ok(status) => return Ok(status),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
            Err(error) => return Err(ExecuteError::IoError(error)),
        }
    }
}

/// Deliver the forwarded SIGINT for wait_fg_child_sliced: group form
/// when the child made itself a process-group leader (the arrangement
/// where it missed the terminal's group delivery), directed form
/// otherwise — the group form against the shell's own group would
/// interrupt the shell and every sibling in it.
#[cfg(unix)]
fn forward_sigint_to_fg_child(child_pid: i32) {
    unsafe {
        let pgid = libc::getpgid(child_pid);
        if pgid > 0 && pgid == child_pid {
            libc::kill(-pgid, libc::SIGINT);
        } else {
            libc::kill(child_pid, libc::SIGINT);
        }
    }
}

/// Shared predicate for both foreground SIGINT guards (rubash#1250):
/// an interactive reader session and SIGINT is untrapped, with the
/// kernel disposition in one of the two untrapped steady states —
/// SIG_DFL, or the mailbox handler the rubash#1662 interactive pin
/// installs from the command boundary on (GNU sig.c:315-316: an
/// interactive shell catches SIGINT itself from startup). Before the
/// pin, SIG_DFL alone proved "untrapped"; the pin made that test
/// read Handler for every untrapped interactive SIGINT, the guards
/// never armed, and deliveries queued in the mailbox with no consumer
/// during in-process blocking waits — a `read` ate the next input
/// line and a subshell frame's virtual child slept through the ^C
/// (rubash#1824). A handler alone still does not arm the guard: the
/// trap table decides ownership — a trapped SIGINT (any table entry,
/// including an ignore) keeps the trap path, and an entry-ignored
/// SIGINT (SIG_IGN, no handler) stays untouched.
/// rubash#1639: the session test is interactive_reader_session, not
/// the full expansion-discard rule — the discard rule's frame
/// conditions (depth 0, no comsub body) govern where an expansion
/// error is FATAL, while a foreground wait needs protection at any
/// depth: in the flat model the subshell frame's wait is the
/// process's foreground wait, and GNU protects the corresponding
/// wait_for (the parent's, for the subshell job) identically.
#[cfg(unix)]
pub(in crate::executor) fn foreground_sigint_needs_protection(executor: &Executor) -> bool {
    if !executor.interactive_reader_session() {
        return false;
    }
    if sigint_disposition_is_default() {
        return true;
    }
    crate::signals::kernel_handler_installed(libc::SIGINT)
        && crate::builtins::trap::get_trap_action(&executor.shell_state.env_vars, "SIGINT")
            .is_none()
}

#[cfg(unix)]
fn sigint_disposition_is_default() -> bool {
    // sigaction(null) queries without installing (same probe as
    // kill.rs entry-ignored snapshot): only SIG_DFL means "no trap
    // installed, would die" — a handler (trapped) or SIG_IGN
    // (entry-ignored) must be left alone.
    let mut current: libc::sigaction = unsafe { std::mem::zeroed() };
    if unsafe { libc::sigaction(libc::SIGINT, std::ptr::null(), &mut current) } != 0 {
        return false;
    }
    current.sa_sigaction == libc::SIG_DFL
}

/// rubash#2729: SIGINT at SIG_IGN (an entry-ignored launch keeps it —
/// GNU restores the ignore across the wait, jobs.c:3100-3101).
#[cfg(unix)]
fn sigint_disposition_is_ignored() -> bool {
    let mut current: libc::sigaction = unsafe { std::mem::zeroed() };
    if unsafe { libc::sigaction(libc::SIGINT, std::ptr::null(), &mut current) } != 0 {
        return false;
    }
    current.sa_sigaction == libc::SIG_IGN
}

#[cfg(unix)]
impl Drop for ForegroundWaitSigintGuard {
    fn drop(&mut self) {
        if !self.armed && !self.held {
            return;
        }
        crate::signals::release_fg_sigint();
    }
}

/// SIGINT guard for builtins that block in-process (rubash#1250: the
/// `sleep` fast path, which is what the issue's `sleep 30` repro actually
/// exercises — `sleep` is a rubash builtin). SIG_IGN would be WRONG here:
/// GNU's sleep is an external child that DIES from the pgroup SIGINT and
/// the shell reports 130, while an ignored SIGINT would let the builtin
/// sleep run to completion with rc=0. So this guard routes untrapped SIGINT
/// to the mailbox handler and HOLDS it there (kill::hold_fg_sigint) for
/// the wait: the delivery becomes an observable pending entry, the slice
/// loop's observe_signals_while_blocked converts it to Err(ExitCode(130))
/// via the same untrapped path external deaths take, and Drop restores
/// Default. Trapped SIGINT keeps its handler (predicate false, mailbox
/// path untouched); non-interactive shells keep SIG_DFL and die like GNU
/// scripts. (A pthread_sigmask BLOCK was tried first and reverted: the
/// process is multithreaded, so a per-thread mask cannot stop delivery
/// to the DFL main thread — verified by probe, guard armed yet shell
/// still died.)
#[cfg(unix)]
pub(in crate::executor) struct ForegroundBuiltinSigintGuard {
    armed: bool,
}

#[cfg(unix)]
impl ForegroundBuiltinSigintGuard {
    pub(in crate::executor) fn hold_if_interactive_untrapped(executor: &Executor) -> Self {
        if !foreground_sigint_needs_protection(executor) {
            return Self { armed: false };
        }
        crate::signals::hold_fg_sigint();
        Self { armed: true }
    }

    pub(in crate::executor) fn is_armed(&self) -> bool {
        self.armed
    }

    /// Consume a pending untrapped SIGINT for this wait (true = caller aborts
    /// with 128+SIGINT). Gated on armed: a TRAPPED SIGINT must flow through
    /// observe_signals_while_blocked so its action runs — stealing it here
    /// would silently drop the trap. kernel_handler_installed rejects stale
    /// registry flags (same stale rule observe uses); anything else goes
    /// back for the trapped-abort check and observe.
    pub(in crate::executor) fn take_sigint_abort(&self) -> bool {
        if !self.armed {
            return false;
        }
        let pending =
            crate::signals::take_pending_signals_now(std::process::id()).unwrap_or_default();
        if pending.is_empty() {
            return false;
        }
        let mut rest = Vec::new();
        let mut interrupted = false;
        for signal in pending {
            // rubash#1640: only a KERNEL-caused SIGINT (the terminal
            // driver's group delivery, ^C) kills the virtual child —
            // that is the delivery GNU's real foreground child dies
            // from. A kill(2) addressed to the shell alone leaves the
            // real child running, so it is not an abort: put it back
            // for observe_signals_while_blocked, which consumes it
            // without ending the wait (the recorded interrupt is
            // forgotten when the child completes normally, exactly
            // like the trapped path's origin check in
            // sleep_interruptibly).
            if signal == libc::SIGINT
                && crate::signals::kernel_handler_installed(signal)
                && crate::signals::last_delivery_kernel_caused(signal)
            {
                interrupted = true;
            } else {
                rest.push(signal);
            }
        }
        crate::signals::requeue_pending_signals(rest);
        interrupted
    }
}

#[cfg(unix)]
impl Drop for ForegroundBuiltinSigintGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        crate::signals::release_fg_sigint();
    }
}

/// GNU shell_execve (execute_cmd.c:6126) classification of a failed
/// execve/spawn against the resolved program path, in the C arm order:
/// the status switch (execute_cmd.c:6143 — ENOENT is EX_NOTFOUND, every
/// other errno EX_NOEXEC), the non-executable file_error arm (:6150),
/// the E2BIG/ENOMEM file_error arm (:6156), then the sample check —
/// an executable file with a `#!` line is the bad-interpreter refusal
/// (:6184, EX_NOEXEC) for ANY errno, because the kernel hands the
/// interpreter's own failure back as the execve errno (a missing
/// interpreter is ENOENT, a non-executable one EACCES); an executable
/// non-`#!` file the kernel cannot load at all is the ENOENT-only
/// "cannot execute: required file not found" internal_error (:6193);
/// anything else keeps the plain errno text via file_error (:6198).
/// Returns the diagnostic body (the caller prepends the report prolog
/// and the reported pathname) and the exit status. Shared by the
/// executor's spawn faces and the `exec` builtin face (rubash#3148).
/// The bool is the prolog family: GNU shell_execve reports the
/// bad-interpreter refusal through sys_error (error_prolog(0) — no
/// line segment, rubash#2755) and every sibling classification
/// through internal_error / file_error (error_prolog(1)).
pub(crate) fn spawn_error_diagnostic(
    program: &Path,
    cwd: &std::path::Path,
    error: &io::Error,
) -> (String, i32, bool) {
    const EX_NOTFOUND: i32 = 127;
    const EX_NOEXEC: i32 = 126;
    // ENOENT on unix and ERROR_FILE_NOT_FOUND on Windows share the value 2;
    // no libc dependency is needed for this classification.
    const OS_ERROR_FILE_NOT_FOUND: i32 = 2;
    // E2BIG / ENOMEM (execute_cmd.c:6156): the only errnos the C code
    // routes to file_error before the sample check. The values are the
    // unix ones and MSVC's CRT agrees on both. Windows surfaces the
    // E2BIG condition as ERROR_FILENAME_EXCED_RANGE (206): an oversize
    // lpCommandLine fails CreateProcess with that code, and the
    // generic strerror table renders 206 "File name too long" — right
    // for path opens, wrong here (niubash#993 S4).
    const OS_ERROR_ARG_LIST_TOO_LONG: i32 = 7;
    const OS_ERROR_NOT_ENOUGH_MEMORY: i32 = 12;
    const OS_ERROR_FILENAME_EXCED_RANGE: i32 = 206;
    let enoent = error.raw_os_error() == Some(OS_ERROR_FILE_NOT_FOUND);
    let e2big = matches!(
        error.raw_os_error(),
        Some(OS_ERROR_ARG_LIST_TOO_LONG) | Some(OS_ERROR_FILENAME_EXCED_RANGE)
    );
    let sample_preempted = e2big || error.raw_os_error() == Some(OS_ERROR_NOT_ENOUGH_MEMORY);
    // GNU file_error(command) (execute_cmd.c:6159) prints the E2BIG
    // strerror — "Argument list too long" — where the generic table
    // would render the Win32 surface of it as "File name too long".
    let message = if e2big {
        "Argument list too long".to_string()
    } else {
        crate::posix_errors::message(error).to_string()
    };
    // The probes below must stat the file the CHILD tried to exec:
    // children are born in the session cwd (G-02), so a relative program
    // (a hash-recorded spelling, rubash#2696, or a `hash -p` pathname)
    // anchors there — probing it against the process cwd stats a
    // different file and misclassifies a missing recorded target as
    // a bad interpreter.
    let probe = if program.is_absolute() {
        program.to_path_buf()
    } else {
        cwd.join(program)
    };
    let metadata = std::fs::metadata(&probe).ok();
    let executable = metadata
        .as_ref()
        .is_some_and(|meta| meta.is_file() && file_has_exec_bit(meta));
    if executable {
        if !sample_preempted {
            if let Ok(sample) = std::fs::read(&probe) {
                if sample.len() >= 2 && sample[0] == b'#' && sample[1] == b'!' {
                    let line_end = sample
                        .iter()
                        .position(|&byte| byte == b'\n')
                        .unwrap_or(sample.len());
                    let line = String::from_utf8_lossy(&sample[2..line_end]);
                    // GNU getinterp (execute_cmd.c) terminates the interpreter
                    // name at a blank or tab only — a CR stays part of the
                    // name (and is displayed as ^M below), so do not split on
                    // the full whitespace class here.
                    let interp = line.split([' ', '\t']).next().unwrap_or_default();
                    if !interp.is_empty() {
                        // GNU getinterp + sys_error (execute_cmd.c:6170-6184):
                        // a trailing CR in the interpreter name is displayed
                        // as ^M (`#!/bin/sh\r` -> "/bin/sh^M"). sys_error
                        // appends the ACTUAL errno text, so an EACCES
                        // interpreter reads "bad interpreter: Permission
                        // denied", not the ENOENT wording.
                        let interp = match interp.strip_suffix('\r') {
                            Some(stem) => format!("{stem}^M"),
                            None => interp.to_string(),
                        };
                        return (
                            format!(
                                "{interp}: bad interpreter: {}",
                                crate::posix_errors::message(error)
                            ),
                            EX_NOEXEC,
                            true,
                        );
                    }
                }
            }
        }
        if enoent {
            // An executable file the kernel cannot load at all (missing
            // PT_INTERP loader): execute_cmd.c:6193 internal_error.
            return (
                "cannot execute: required file not found".to_string(),
                EX_NOTFOUND,
                false,
            );
        }
        return (message.clone(), EX_NOEXEC, false);
    }
    (message, if enoent { EX_NOTFOUND } else { EX_NOEXEC }, false)
}

/// Write byte slices to fd 2, ignoring errors (GNU ignores the failed
/// fprintf). Async-signal-safe: raw `write(2)` in a loop, no
/// allocation — the only output path a post-fork child may use.
#[cfg(unix)]
unsafe fn write_stderr_parts(parts: &[&[u8]]) {
    for part in parts {
        let mut offset = 0;
        while offset < part.len() {
            let written = unsafe {
                libc::write(
                    libc::STDERR_FILENO,
                    part[offset..].as_ptr() as *const libc::c_void,
                    part.len() - offset,
                )
            };
            if written < 0 {
                if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
                    continue;
                }
                return;
            }
            if written == 0 {
                return;
            }
            offset += written as usize;
        }
    }
}

/// The forked half of [`Executor::spawn_async_direct`] (rubash#2925).
/// Runs in the child between fork and execve: async-signal-safe calls
/// only, no allocation, no locks, no Rust heap access beyond reading
/// the pre-built parent values passed in. Every path ends in `_exit`
/// — the child must never fall through to parent code. The stdio
/// setup precedes the signal reset on purpose: the parent's kill has
/// the whole pre-exec window (fork, chdir, stdio, fd close, the
/// ~65-signal restore loop) to land before the ignore installs, which
/// is what makes `kill -INT $!` report 130 instead of 0.
#[cfg(unix)]
#[allow(clippy::too_many_arguments)]
unsafe fn raw_fork_async_child(
    exec_c: &std::ffi::CString,
    argv_p: *const *const libc::c_char,
    env_p: *const *const libc::c_char,
    cwd_c: &std::ffi::CString,
    anchor_fd: Option<libc::c_int>,
    stdio_fd: [Option<libc::c_int>; 3],
    stdio_null: [bool; 3],
    max_fd: libc::c_int,
    monitor: bool,
    fail_prefix_c: &std::ffi::CString,
    fail_enoent_c: &std::ffi::CString,
    enoent_status: i32,
    limit_pairs: &[(char, u64, u64)],
) -> ! {
    // rubash#3420: seat the child in the session cwd. GNU's child
    // inherits the process cwd across fork (execute_cmd.c:5771
    // execute_disk_command forks via make_child with no chdir in the
    // child), so the session cwd's INODE is the seat — the anchor fd
    // names it. fchdir the anchor first: it wins over a ghost path
    // recreated at the same spelling, exactly as stamp_spawn_cwd's
    // two-state rule. The path spelling is the fallback for the
    // no-anchor case and for a failed fchdir. Only when both fail is
    // the diagnostic printed and the job exited 1 — the failure mode
    // stays rubash-specific, it just no longer fires for a deleted
    // cwd whose inode the session still holds.
    let seated = match anchor_fd {
        Some(fd) => (unsafe { libc::fchdir(fd) }) == 0,
        None => false,
    };
    if !seated && unsafe { libc::chdir(cwd_c.as_ptr()) } != 0 {
        let code = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
        unsafe {
            write_stderr_parts(&[
                fail_prefix_c.as_bytes(),
                b"chdir: ",
                cwd_c.as_bytes(),
                b": ",
                crate::posix_errors::os_error_message(code).as_bytes(),
                b"\n",
            ]);
            libc::_exit(1);
        }
    }
    for target in 0..3 {
        if stdio_null[target] {
            let fd = unsafe { libc::open(c"/dev/null".as_ptr(), libc::O_RDWR) };
            if fd >= 0 {
                unsafe {
                    libc::dup2(fd, target as libc::c_int);
                    if fd > 2 {
                        libc::close(fd);
                    }
                }
            }
        } else if let Some(source) = stdio_fd[target] {
            unsafe { libc::dup2(source, target as libc::c_int) };
        }
    }
    // GNU close_fd_bitmap: nothing above fd 2 survives into the exec.
    for fd in 3..=max_fd {
        unsafe { libc::close(fd) };
    }
    // rubash#2925: align the child's fork-to-ignore latency with GNU's
    // measured ~2 ms (strace 2026-11-07: GNU's child installs
    // SIGINT->IGN at +1.98 ms, its parent's kill lands at +0.37 ms).
    // Rubash's parent dispatch (`p=$!` + `kill`, ~1.0-1.5 ms idle) is
    // ~4x GNU's, while the raw-fork child reaches the ignore in ~0.3 ms
    // — without this pause the parent loses the race 8/10 and the job
    // survives (`w=0`). The pause puts the install at ~5.3 ms, giving
    // the parent GNU's ~1.6 ms margin plus headroom for its dispatch
    // tail under load (the parent's dispatch stretches past 3 ms when
    // this 2-core VM is saturated — a 3 ms pause still lost 1/20 at
    // load ~7 and the pin's 5-run vote failed once at load ~9, while
    // GNU itself went 18/20 at load ~7: the race is load-dependent in
    // both shells, and the pin votes over 5 runs for that reason).
    // Cost: +5 ms per direct async spawn (100-spawn loop: 499 ms with
    // no pause, 695 ms with a 3 ms pause; the 5 ms loop number is in
    // the REPORT) — background spawns are not the hot path (Pareto: the
    // Top-4 foreground shapes are 72.5% of executions).
    unsafe {
        let delay = libc::timespec {
            tv_sec: 0,
            tv_nsec: 5_000_000,
        };
        libc::nanosleep(&delay, std::ptr::null_mut());
    }
    let pre_exec: std::io::Result<()> = if monitor {
        crate::signals::child_pre_exec_reset_grouped()
    } else {
        crate::signals::child_pre_exec_reset_async()
    };
    if let Err(error) = pre_exec {
        let code = error.raw_os_error().unwrap_or(0);
        unsafe {
            write_stderr_parts(&[
                fail_prefix_c.as_bytes(),
                b"cannot set signal dispositions: ",
                crate::posix_errors::os_error_message(code).as_bytes(),
                b"\n",
            ]);
            libc::_exit(126);
        }
    }
    // rubash#3219: take the spawning region's recorded ulimit pairs
    // (computed parent-side from the emulated-limit cells; the
    // virtualized set moved only the parent process's soft side, so
    // the hard side must land here). Empty slice — the common
    // no-region spawn — is a no-op.
    crate::builtins::ulimit::apply_emulated_limits_in_child(limit_pairs);
    unsafe { libc::execve(exec_c.as_ptr(), argv_p, env_p) };
    // execve failed (TOCTOU — the gate resolved the program moments
    // earlier): diagnose per the spawn classifier and exit.
    let errno = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
    if errno == libc::ENOENT {
        unsafe {
            write_stderr_parts(&[fail_enoent_c.as_bytes()]);
            libc::_exit(enoent_status);
        }
    }
    unsafe {
        write_stderr_parts(&[
            fail_prefix_c.as_bytes(),
            crate::posix_errors::os_error_message(errno).as_bytes(),
            b"\n",
        ]);
        libc::_exit(126);
    }
}

/// GNU executable_file (execute_cmd.c / findcmd.c file_status FS_EXECABLE):
/// any execute permission bit set. Non-unix hosts have no mode bits; an
/// existing regular file counts as executable there.
fn file_has_exec_bit(metadata: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        true
    }
}

/// The binary-file gate itself is `crate::script_driver::check_binary_file`
/// (general.c:718-741) — one shared implementation for the script-entry
/// and external-command gates (redundancy R9: the two copies were
/// byte-identical logic and could only drift apart).

#[derive(Default)]
struct EnvCommandConfig {
    ignore_environment: bool,
    null_terminated: bool,
    debug: bool,
    unset_names: Vec<String>,
    // Kept in argument order: coreutils env applies its NAME=value
    // operands in order (later operands supersede in place), and the
    // composed environment's print order exposes it (rubash#1806).
    assignments: Vec<(String, String)>,
    file: Option<String>,
    chdir: Option<String>,
    argv0: Option<String>,
    command: Vec<String>,
}

fn parse_env_assignment_arg(arg: &str) -> Option<(String, String)> {
    let (name, value) = arg.split_once('=')?;
    (!name.is_empty()).then(|| (name.to_string(), value.to_string()))
}

fn long_option_value(arg: &str, long_prefix: &str) -> Option<String> {
    if let Some(value) = arg.strip_prefix(long_prefix) {
        return Some(value.to_string());
    }
    None
}

/// Insert into an ordered environment composition with GNU
/// add_or_supercede semantics (variables.c): an existing name is
/// replaced in place, a new name is appended (rubash#1806).
fn ordered_env_insert(entries: &mut Vec<(String, String)>, name: String, value: String) {
    if let Some(slot) = entries.iter_mut().find(|(existing, _)| *existing == name) {
        slot.1 = value;
    } else {
        entries.push((name, value));
    }
}

fn ordered_env_contains(entries: &[(String, String)], name: &str) -> bool {
    entries.iter().any(|(existing, _)| existing == name)
}

#[cfg_attr(not(windows), allow(dead_code))]
fn ordered_env_get<'a>(entries: &'a [(String, String)], name: &str) -> Option<&'a String> {
    entries
        .iter()
        .find(|(existing, _)| existing == name)
        .map(|(_, value)| value)
}

fn ordered_env_remove(entries: &mut Vec<(String, String)>, name: &str) {
    entries.retain(|(existing, _)| existing != name);
}

fn apply_env_command_environment(
    process: &mut Command,
    program: &std::path::Path,
    env_vars: &[(String, String)],
    inherit_required_windows: bool,
) {
    process.env_clear();
    let env_map: HashMap<String, String> = env_vars.iter().cloned().collect();
    #[cfg(windows)]
    let convert_native = crate::executor::path::external_child_uses_native_env(program, &env_map);
    #[cfg(not(windows))]
    let _ = program;
    for (name, value) in env_vars {
        if is_valid_process_env(name, value) {
            let value: std::ffi::OsString = if cfg!(windows) && name.eq_ignore_ascii_case("PATH") {
                shell_path_to_process(value, &env_map).into()
            } else if cfg!(windows) && name == "TMPDIR" {
                // Same child-boundary contract as child_env_value
                // (unixwin/niubash#162): exported TMPDIR crosses in
                // Windows-native forward-slash form, never the slash-drive
                // `/c/...` display form that foreign children (Bun-compiled
                // executables) resolve drive-relative and fail on.
                shell_path_to_windows(value, &env_map)
                    .to_string_lossy()
                    .replace('\\', "/")
                    .into()
            } else {
                // Never leak the U+E000 pair into the child's environment
                // block (rubash#141 contract, same as child_env_value /
                // the argv boundary). Windows decodes marker pairs to
                // byte chars and then takes the #4064 native-child path
                // conversion when the child is a native program; Unix
                // decodes pairs directly to raw OS bytes instead of
                // widening `0xFF` to `U+00FF` (`0xC3 0xBF`, rubash#3965).
                #[cfg(windows)]
                {
                    let decoded =
                        crate::executor::substitution_metadata::decode_raw_byte_markers_to_byte_chars(
                            value,
                        );
                    if convert_native {
                        crate::executor::path::external_env_value(name, &decoded, &env_map).into()
                    } else {
                        decoded.into()
                    }
                }
                #[cfg(not(windows))]
                crate::executor::substitution_metadata::env_value_to_os_string(value)
            };
            process.env(name, value);
        }
    }
    if inherit_required_windows {
        apply_required_windows_child_environment(process, &env_map);
    }
}

#[cfg(windows)]
fn materialize_required_windows_env<S: BuildHasher>(
    env_vars: &mut Vec<(String, String)>,
    shell_env_vars: &HashMap<String, String, S>,
    ignore_environment: bool,
) {
    if ignore_environment {
        return;
    }

    for name in ["SystemRoot", "WINDIR", "ComSpec"] {
        if ordered_env_contains(env_vars, name) {
            continue;
        }
        if let Some(value) = shell_env_vars
            .get(name)
            .cloned()
            .or_else(|| crate::executor::session_env::active_session_env_var(name))
        {
            ordered_env_insert(env_vars, name.to_string(), value);
        }
    }

    let home = ordered_env_get(env_vars, "USERPROFILE")
        .cloned()
        .or_else(|| shell_env_vars.get("USERPROFILE").cloned())
        .or_else(|| crate::executor::session_env::active_session_env_var("USERPROFILE"))
        .or_else(|| {
            ordered_env_get(env_vars, "HOME")
                .or_else(|| shell_env_vars.get("HOME"))
                .map(|value| {
                    shell_path_to_windows(value, shell_env_vars)
                        .to_string_lossy()
                        .into_owned()
                })
        });
    let Some(home) = home.filter(|value| !value.trim().is_empty() && !value.contains('\0')) else {
        return;
    };

    let native_home = home.replace('/', "\\");
    if !ordered_env_contains(env_vars, "USERPROFILE") {
        ordered_env_insert(env_vars, "USERPROFILE".to_string(), native_home.clone());
    }
    if !ordered_env_contains(env_vars, "HOME") {
        ordered_env_insert(env_vars, "HOME".to_string(), native_home.clone());
    }
    if let Some((drive, path)) = windows_drive_and_home_path(&native_home) {
        if !ordered_env_contains(env_vars, "HOMEDRIVE") {
            ordered_env_insert(env_vars, "HOMEDRIVE".to_string(), drive);
        }
        if !ordered_env_contains(env_vars, "HOMEPATH") {
            ordered_env_insert(env_vars, "HOMEPATH".to_string(), path);
        }
    }
    let base = native_home.trim_end_matches('\\');
    if !ordered_env_contains(env_vars, "APPDATA") {
        ordered_env_insert(
            env_vars,
            "APPDATA".to_string(),
            format!("{base}\\AppData\\Roaming"),
        );
    }
    if !ordered_env_contains(env_vars, "LOCALAPPDATA") {
        ordered_env_insert(
            env_vars,
            "LOCALAPPDATA".to_string(),
            format!("{base}\\AppData\\Local"),
        );
    }
}

#[cfg(not(windows))]
fn materialize_required_windows_env<S: BuildHasher>(
    _env_vars: &mut Vec<(String, String)>,
    _shell_env_vars: &HashMap<String, String, S>,
    _ignore_environment: bool,
) {
}

#[cfg(windows)]
fn windows_drive_and_home_path(path: &str) -> Option<(String, String)> {
    let bytes = path.as_bytes();
    if bytes.len() < 3 || bytes[1] != b':' || !bytes[0].is_ascii_alphabetic() {
        return None;
    }
    let drive = path[..2].to_string();
    let rest = path[2..].trim_start_matches(['\\', '/']);
    Some((drive, format!("\\{}", rest.replace('/', "\\"))))
}

fn is_exec_format_error(error: &io::Error) -> bool {
    #[cfg(unix)]
    {
        error.raw_os_error() == Some(8)
    }

    #[cfg(not(unix))]
    {
        let _ = error;
        false
    }
}

/// Whether execve(2) would refuse `program` with ENOEXEC: a regular
/// file whose first bytes are neither a `#!` interpreter line nor a
/// structurally valid native ELF image (the only two formats the kernel
/// takes directly on modern Linux). Directories and unreadable files are
/// left to the normal spawn-error classification.
#[cfg(unix)]
pub(in crate::executor) fn is_enoexec_candidate(program: &std::path::Path) -> bool {
    if !std::fs::metadata(program).is_ok_and(|meta| meta.is_file()) {
        return false;
    }
    // The ENOEXEC shell-script fallback (execute_cmd.c:6139-6233
    // shell_execve) is only reached when execve actually fails with
    // ENOEXEC. A file without any execute bit fails earlier with
    // EACCES, and GNU reports it as Permission denied / exit 126
    // (findcmd.c:591/695 keep such files out of the runnable set the
    // same way). Without this gate a non-executable text file was run
    // as a script with status 0 (rubash#1459).
    if !crate::executor::path::is_executable_file(program) {
        return false;
    }
    let Ok(mut file) = std::fs::File::open(program) else {
        return false;
    };
    let mut head = [0u8; crate::executor::path::MACHO_SNIFF_BYTES];
    let read = crate::executor::path::read_exec_sniff_head(&mut file, &mut head);
    let head = &head[..read];
    // execute_cmd.c:6126 shell_execve takes whatever the local kernel
    // loads: a binary format is an ENOEXEC candidate exactly on the
    // platforms whose kernel refuses it.
    //   - ELF: native only where execve(2) accepts it. Darwin's kernel
    //     refuses ELF with ENOEXEC like any other non-Mach-O file, so
    //     an ELF operand on macOS MUST stay a candidate — the
    //     classification then refuses it through check_binary_file
    //     ("cannot execute binary file", 126) instead of libc's silent
    //     /bin/sh substitution running its bytes as a script
    //     (`./x: line 1: ELFgarbage: command not found`, rc 127).
    //     On Linux the structural validator must match the kernel's
    //     binfmt_elf header checks: a truncated header, bad
    //     EI_CLASS/EI_DATA/EI_VERSION, or non-executable e_type (ET_REL)
    //     is refused by execve and therefore remains an ENOEXEC candidate
    //     here too (rubash#3605). GNU shell_execve's post-refusal
    //     check_binary_file then rejects the `\x7fELF` prefix with 126
    //     (execute_cmd.c:6228-6232, general.c:745-746); only a valid
    //     ET_EXEC/ET_DYN header is excluded as directly executable.
    //   - Mach-O (rubash#3510 rework): a native binary the Darwin
    //     kernel execs directly, so on macOS it is not an ENOEXEC
    //     candidate. On Linux the kernel refuses it with ENOEXEC, so
    //     it stays a candidate there and GNU's post-ENOEXEC binary
    //     refusal (126) is preserved — an ungated exclusion would have
    //     flipped a Mach-O file on Linux from GNU's 126 to the glibc
    //     /bin/sh fallback's 127.
    //   - (MZ stays a candidate here on every platform: on unix the
    //     kernel refuses a PE image with ENOEXEC.)
    !head.starts_with(b"#!")
        && !(cfg!(not(target_vendor = "apple")) && crate::executor::path::is_elf_binary_magic(head))
        && !(cfg!(target_os = "macos") && crate::executor::path::is_macho_binary_magic(head))
}

/// GNU general.c:843 absolute_program: a name containing `/` (or `\` on a
/// MSYS-like host). Such a name is never PATH-searched (findcmd.c:385-386
/// search_for_command), so its failure text is classified by the execve
/// result, not by the PATH miss: execute_cmd.c:6126-6159 shell_execve —
/// ENOENT ("No such file or directory", 127), ENOTDIR ("Not a
/// directory", 126, when a path component is a regular file), a
/// directory (EISDIR text, 126), an unexecutable file ("Permission
/// denied", 126). Returns None for
/// slash-free names, which keep the "command not found" PATH wording
/// (execute_cmd.c:5910 notfound_str).
pub(crate) fn slash_command_execve_error_message<S: BuildHasher>(
    name: &str,
    env_vars: &HashMap<String, String, S>,
) -> Option<(&'static str, i32)> {
    // Mirror path.rs has_path_separator (general.c:843 absolute_program):
    // the backslash is a separator only on Windows/MSYS hosts; on unix
    // `a\b` is an ordinary name that goes through the PATH search and
    // earns "command not found", not the execve classification
    // (rubash#1482).
    // The classification probes the real file: fold the stored E400
    // pair to the raw char first, or an existing non-executable file
    // stats as missing and earns 127 instead of GNU's 126
    // (rubash#3076).
    let folded_name = crate::executor::substitution_metadata::fold_literal_char_escapes(name);
    let name = folded_name.as_str();
    let has_separator = if cfg!(windows) {
        name.contains('/') || name.contains('\\')
    } else {
        name.contains('/')
    };
    if !has_separator {
        return None;
    }
    let candidate = crate::executor::path::shell_path_to_windows(name, env_vars);
    let (metadata, probe_error) = match std::fs::metadata(&candidate) {
        Ok(metadata) => (Some(metadata), None),
        Err(_) => match std::fs::metadata(name) {
            Ok(metadata) => (Some(metadata), None),
            Err(error) => (None, Some(error)),
        },
    };
    match metadata {
        None => {
            // The metadata probe must not flatten every failure into
            // ENOENT: when a path COMPONENT is a regular file, stat
            // fails ENOTDIR and GNU's classification (the execve errno
            // via file_error, execute_cmd.c:6126-6159) is
            // "Not a directory" with 126, not 127 (`zz/x` with `zz` a
            // plain file, rubash#3182). The kind comparison is the
            // portable form of the errno test: std maps ENOTDIR to
            // NotADirectory on unix, and the shared code must not
            // name the unix-only libc crate (Windows E0433).
            if probe_error.is_some_and(|error| error.kind() == std::io::ErrorKind::NotADirectory) {
                Some(("Not a directory", 126))
            } else {
                Some(("No such file or directory", 127))
            }
        }
        Some(metadata) if metadata.is_dir() => Some(("Is a directory", 126)),
        Some(_) => Some(("Permission denied", 126)),
    }
}
