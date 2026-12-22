use super::*;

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

mod pin_and_anchor;
pub(in crate::executor) use pin_and_anchor::{cd_target_via_cwd_anchor, CpRoot};
#[cfg(unix)]
pub(in crate::executor) use pin_and_anchor::{
    pin_ambient_fds_and_close_carriers, pin_ambient_fds_in_child,
};
