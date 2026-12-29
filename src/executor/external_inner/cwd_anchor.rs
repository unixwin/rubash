use super::fd_setup::*;
use super::*;

impl Executor {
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
                            identity: Default::default(),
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
                        anchor.identity.get().copied().or_else(|| {
                            let meta = anchor.dir.metadata().ok()?;
                            Some(*anchor.identity.get_or_init(|| (meta.dev(), meta.ino())))
                        })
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
}
