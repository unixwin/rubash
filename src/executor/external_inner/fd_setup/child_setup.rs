use super::{Command, FdPinPlan};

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

    /// GNU builtins/exec.def:202 exec_builtin passes an empty environment
    /// for exec -c. On Unix the descriptor pins survive independently of
    /// the transport variables. Windows still needs its handle transport.
    pub(crate) fn apply(&self, process: &mut Command, clean_env: bool) {
        if !cfg!(unix) || !clean_env {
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
