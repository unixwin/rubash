use crate::executor::*;

/// rubash#2195: where one of a `>(...)` consumer's inherited fds
/// points when the consumer is spawned. GNU process_substitute
/// (subst.c:6362) forks the consumer while do_redirections
/// (redir.c:237) walks the owning command's redirect list in order —
/// each entry's word is expanded (redirection_expand, redir.c:298)
/// at its own turn — so the consumer inherits the fd table as the
/// entries BEFORE its own left it, not the shell's ambient table.
/// Rubash's deferred spawn (the consumer runs at command finish from
/// a temp carrier) captures that prefix state at materialization
/// time, before the command's redirects are applied and undone.
#[derive(Debug, Clone)]
pub(in crate::executor) enum ProcsubSpawnFd {
    /// Untouched by the prefix: inherit the shell's ambient state
    /// (stdio inherit for fds 1-2; nothing crosses for fds >= 3,
    /// matching the consumer spawn's existing transport).
    Inherit,
    /// A file a prefix redirect opened. The read/write slots hold the
    /// SAME open file descriptions the prefix walk opened (shared
    /// Rc), mirroring the description sharing of GNU's fork: a dup
    /// later in the prefix clones this whole value, so `> f 2>&1`
    /// leaves both consumer fds on one description.
    File {
        read: Option<Rc<FileFd>>,
        write: Option<Rc<FileFd>>,
    },
    /// A file a prefix redirect opened in TRUNCATE mode. GNU's
    /// consumer shares the open file description with the command
    /// child, so its writes continue at the description's offset —
    /// after the command's own writes. Rubash's deferred spawn
    /// cannot share that description (the command opens its own
    /// at application), so the spawn seeks this disposition's dup
    /// to end-of-file first: the closest faithful offset once the
    /// command has run. Append-mode captures use File (O_APPEND
    /// makes the offset moot).
    TruncatedFile(Rc<FileFd>),
    /// A prefix redirect bound this fd to an EARLIER output process
    /// substitution's carrier: the consumer's writes append to that
    /// carrier file (the deferred stand-in for GNU's pipe write end).
    CarrierWrite(PathBuf),
    /// A prefix redirect bound this fd to an input substitution's
    /// temp carrier: opened read-only at spawn.
    CarrierRead(PathBuf),
    /// The fd names the LIVE stdout capture scope: a dup2'd Stdout
    /// marker whose recorded generation (rubash#223) is the active
    /// capture — inside a pipeline stage, the stage's output stream
    /// itself. The consumer receives a duplicate of the capture
    /// scope's shared pipe write end (the BackgroundCapture pipe),
    /// and the scope's close drains it into the capture buffer —
    /// the one-open-description merge GNU's process_substitute fork
    /// gets from inheriting the stage pipe (subst.c:6362). The
    /// FileFd's handle is that write end; its path label mirrors
    /// the ambient standard backing's (rubash#2484).
    CaptureWrite(Rc<FileFd>),
    /// rubash#3149: the consumer's descriptor is a duplicate of the
    /// live capture stream's write end (the stage pipe) — NOT a
    /// BackgroundCapture writer. The consumer holds the stage pipe
    /// open until it exits; its bytes stream live to the downstream
    /// member (GNU subst.c:6362 process_substitute: the fork
    /// inherits the descriptor; execute_cmd.c:6373 do_piping: the
    /// pipe replaces fd 1). Never registered, never drained.
    StreamWrite(Rc<FileFd>),
    /// A prefix redirect closed this fd.
    Closed,
}

/// The prefix fd state for one output process substitution: a sparse
/// fd -> disposition map; fds absent from the map inherit.
/// rubash#3491: executor-visible, so the compound finish can carry
/// the same prefix plan to its in-process (persistent) consumers.
#[derive(Debug, Clone, Default)]
pub(in crate::executor) struct ProcsubSpawnPlan {
    pub(super) fds: Vec<(u32, ProcsubSpawnFd)>,
}

impl ProcsubSpawnPlan {
    pub(in crate::executor) fn get(&self, fd: u32) -> Option<&ProcsubSpawnFd> {
        self.fds
            .iter()
            .find(|(candidate, _)| *candidate == fd)
            .map(|(_, disposition)| disposition)
    }

    /// rubash#3491: the plan's (fd, disposition) entries, for
    /// consumers outside this module (the compound finish derives
    /// its writer-before-reader order from them).
    pub(in crate::executor) fn fds(&self) -> &[(u32, ProcsubSpawnFd)] {
        &self.fds
    }
}

/// rubash#3491: snapshot of one fd's table entry plus its per-fd
/// ledger keys, for a temporary spawn-plan bind (see
/// `with_procsub_spawn_plan`): the field set is the union
/// `SavedDynamicClose` carries, because a plan bind may touch the
/// entry, the alias generation, and the ledger keys in both
/// directions.
struct PlanFdSave {
    fd: u32,
    entry: Option<crate::executor::fd_table::FdEntry>,
    alias_generation: Option<Option<usize>>,
    fd_stdin: Option<String>,
    fd_stdin_offset: Option<String>,
    fd_dynamic: Option<String>,
    fd_output: Option<String>,
    fd_procsub: Option<String>,
    fd_closed: Option<String>,
}

/// How a prefix redirect's file open went, for the spawn-plan
/// walk (rubash#2195): Captured carries the opened description;
/// Declined means the target's shape is not capturable (the entry
/// is skipped and the walk continues); Failed means the open was
/// attempted and errored — GNU's do_redirections aborts at that
/// entry, so the walk stops there too.
enum ProcsubPlanCapture {
    Captured(Rc<FileFd>),
    Declined,
    Failed,
}

/// The open mode a prefix redirect uses, for plan capture.
#[derive(Clone, Copy)]
enum ProcsubPlanMode {
    Read,
    WriteTruncate,
    WriteAppend,
    ReadWrite,
}

impl Executor {
    /// rubash#2195: compute a redirect-derived `>(...)` consumer's
    /// spawn plan from the redirect entries preceding its own in
    /// the ordered list — the fd state do_redirections
    /// (redir.c:237) has established when process_substitute
    /// (subst.c:6362) forks the consumer at its entry's turn. File
    /// opens here mirror the opens GNU's command child performs
    /// before the fork (same descriptions, shared via Rc, so a dup
    /// later in the prefix clones the same description — `> f 2>&1`
    /// leaves both consumer fds on one description). An entry whose
    /// state cannot be captured faithfully is left Inherit (the
    /// pre-#2195 ambient behavior); an entry whose open fails stops
    /// the walk, matching do_redirections aborting at that entry.
    /// The plan never touches fd 0 for a `>(...)` consumer: GNU's
    /// process_substitute overrides the consumer's fd 0 with the
    /// substitution pipe. An input `<(...)` producer keeps its fd 0
    /// (only its fd 1 is overridden), so its faces pass
    /// `include_fd0` and fd 0 entries join the same prefix plan
    /// (rubash#4189); every pre-#4189 call site passes false and
    /// keeps the historical skips verbatim.
    /// rubash#3491: executor-visible — the compound materializer
    /// computes the same prefix plan for its persistent consumers.
    pub(in crate::executor) fn procsub_spawn_plan(
        &mut self,
        list: &[Redirect],
        position: usize,
        carrier_by_position: &std::collections::HashMap<usize, PathBuf>,
        input_carrier_by_position: &std::collections::HashMap<usize, PathBuf>,
        input_streamed_by_position: &std::collections::HashMap<usize, std::rc::Rc<FileFd>>,
        include_fd0: bool,
    ) -> ProcsubSpawnPlan {
        fn set(plan: &mut ProcsubSpawnPlan, fd: u32, disposition: ProcsubSpawnFd) {
            if let Some(slot) = plan.fds.iter_mut().find(|(candidate, _)| *candidate == fd) {
                slot.1 = disposition;
            } else {
                plan.fds.push((fd, disposition));
            }
        }
        // rubash#4696: promote ambient fd >= 3 here-string/heredoc Text
        // endpoints before capturing prefix dup plans (e.g. `5<&4 > >(...)`),
        // so prefix dups share the promoted OS file description instead of
        // materializing a separate private carrier.
        self.promote_ambient_text_fds();
        let mut plan = ProcsubSpawnPlan::default();
        for (index, redirect) in list.iter().enumerate().take(position) {
            if redirect.fd_var.is_some() {
                continue;
            }
            match redirect.kind {
                crate::parser::RedirectKind::CombinedOutput
                | crate::parser::RedirectKind::CombinedAppend => {
                    if let Some(carrier) = carrier_by_position.get(&index) {
                        set(&mut plan, 1, ProcsubSpawnFd::CarrierWrite(carrier.clone()));
                        set(&mut plan, 2, ProcsubSpawnFd::CarrierWrite(carrier.clone()));
                    } else {
                        let mode =
                            if matches!(redirect.kind, crate::parser::RedirectKind::CombinedAppend)
                            {
                                ProcsubPlanMode::WriteAppend
                            } else {
                                ProcsubPlanMode::WriteTruncate
                            };
                        match self.procsub_plan_capture(redirect, mode, index) {
                            ProcsubPlanCapture::Captured(file) => {
                                let first = match mode {
                                    ProcsubPlanMode::WriteTruncate => {
                                        ProcsubSpawnFd::TruncatedFile(file.clone())
                                    }
                                    _ => ProcsubSpawnFd::File {
                                        read: None,
                                        write: Some(file.clone()),
                                    },
                                };
                                let second = match mode {
                                    ProcsubPlanMode::WriteTruncate => {
                                        ProcsubSpawnFd::TruncatedFile(file)
                                    }
                                    _ => ProcsubSpawnFd::File {
                                        read: None,
                                        write: Some(file),
                                    },
                                };
                                set(&mut plan, 1, first);
                                set(&mut plan, 2, second);
                            }
                            ProcsubPlanCapture::Declined => {}
                            ProcsubPlanCapture::Failed => break,
                        }
                    }
                }
                crate::parser::RedirectKind::Output
                | crate::parser::RedirectKind::ClobberOutput
                | crate::parser::RedirectKind::Append => {
                    let fd = redirect.fd.unwrap_or(1);
                    if fd == 0 && !include_fd0 {
                        continue;
                    }
                    if let Some(carrier) = carrier_by_position.get(&index) {
                        set(&mut plan, fd, ProcsubSpawnFd::CarrierWrite(carrier.clone()));
                    } else {
                        let mode = if matches!(redirect.kind, crate::parser::RedirectKind::Append) {
                            ProcsubPlanMode::WriteAppend
                        } else {
                            ProcsubPlanMode::WriteTruncate
                        };
                        match self.procsub_plan_capture(redirect, mode, index) {
                            ProcsubPlanCapture::Captured(file) => {
                                let disposition = match mode {
                                    ProcsubPlanMode::WriteTruncate => {
                                        ProcsubSpawnFd::TruncatedFile(file)
                                    }
                                    _ => ProcsubSpawnFd::File {
                                        read: None,
                                        write: Some(file),
                                    },
                                };
                                set(&mut plan, fd, disposition);
                            }
                            ProcsubPlanCapture::Declined => {}
                            ProcsubPlanCapture::Failed => break,
                        }
                    }
                }
                crate::parser::RedirectKind::Input => {
                    let fd = redirect.fd.unwrap_or(0);
                    if fd == 0 && !include_fd0 {
                        continue;
                    }
                    // rubash#2235: a streamed prefix entry binds the
                    // consumer's fd to the producer's live pipe — the
                    // same description GNU's fork inherits.
                    if let Some(file) = input_streamed_by_position.get(&index) {
                        set(
                            &mut plan,
                            fd,
                            ProcsubSpawnFd::File {
                                read: Some(file.clone()),
                                write: None,
                            },
                        );
                    } else if let Some(carrier) = input_carrier_by_position.get(&index) {
                        set(&mut plan, fd, ProcsubSpawnFd::CarrierRead(carrier.clone()));
                    } else {
                        match self.procsub_plan_capture(redirect, ProcsubPlanMode::Read, index) {
                            ProcsubPlanCapture::Captured(file) => {
                                set(
                                    &mut plan,
                                    fd,
                                    ProcsubSpawnFd::File {
                                        read: Some(file),
                                        write: None,
                                    },
                                );
                            }
                            ProcsubPlanCapture::Declined => {}
                            ProcsubPlanCapture::Failed => break,
                        }
                    }
                }
                crate::parser::RedirectKind::ReadWrite => {
                    let fd = redirect.fd.unwrap_or(0);
                    if fd == 0 && !include_fd0 {
                        continue;
                    }
                    match self.procsub_plan_capture(redirect, ProcsubPlanMode::ReadWrite, index) {
                        ProcsubPlanCapture::Captured(file) => {
                            set(
                                &mut plan,
                                fd,
                                ProcsubSpawnFd::File {
                                    read: Some(file.clone()),
                                    write: Some(file),
                                },
                            );
                        }
                        ProcsubPlanCapture::Declined => {}
                        ProcsubPlanCapture::Failed => break,
                    }
                }
                crate::parser::RedirectKind::DuplicateOutput
                | crate::parser::RedirectKind::DuplicateInput => {
                    let fd = redirect
                        .fd
                        .unwrap_or(if redirect.is_input_side() { 0 } else { 1 });
                    if fd == 0 && !include_fd0 {
                        continue;
                    }
                    if is_closed_redirect_target(&redirect.target) {
                        set(&mut plan, fd, ProcsubSpawnFd::Closed);
                    } else if redirect_target_is_dup_spelling(&redirect.target) {
                        if let Some((source_fd, move_fd)) =
                            redirect_target_fd_and_move(&redirect.target)
                        {
                            if (source_fd != 0 || include_fd0) && source_fd != fd {
                                let disposition = plan
                                    .get(source_fd)
                                    .cloned()
                                    .unwrap_or_else(|| self.ambient_procsub_spawn_fd(source_fd));
                                set(&mut plan, fd, disposition);
                                if move_fd {
                                    set(&mut plan, source_fd, ProcsubSpawnFd::Closed);
                                }
                            }
                        }
                    }
                }
                crate::parser::RedirectKind::CloseOutput
                | crate::parser::RedirectKind::CloseInput => {
                    let fd = redirect
                        .fd
                        .unwrap_or(if redirect.is_input_side() { 0 } else { 1 });
                    if fd != 0 || include_fd0 {
                        set(&mut plan, fd, ProcsubSpawnFd::Closed);
                    }
                }
                _ => {}
            }
        }
        plan
    }

    /// rubash#2195: try to open the file a prefix redirect names,
    /// for a spawn plan (see procsub_spawn_plan). Only
    /// expansion-free plain targets are captured — the stored
    /// target text is used as-is, so any character whose meaning
    /// expansion, globbing, tilde, or alias resolution would
    /// change declines, as do net targets (a connect is a side
    /// effect beyond an open) and fifos (whose open can block —
    /// the validation-open machinery carves them out for the same
    /// reason). No expansion is performed here on purpose: the
    /// command's own application expands each target at its turn,
    /// and expanding twice would double any side effect the
    /// target carries.
    fn procsub_plan_capture(
        &mut self,
        redirect: &Redirect,
        mode: ProcsubPlanMode,
        position: usize,
    ) -> ProcsubPlanCapture {
        let target = redirect.target.as_str();
        // rubash#3875: an output capture is one of this entry's
        // opens - adopt a parked handle when an earlier walk of
        // this list already performed it, and park a fresh capture
        // so the spawn gate adopts it in turn (GNU opens the entry
        // once in do_redirections and forks the consumer off that
        // description, redir.c:237; the probe-then-bind residual of
        // rubash#3828 was this planner re-opening by path and the
        // gate opening a third time). Admitted targets are literal
        // (the decline screen below), so the raw target text is
        // the key every other walk records.
        if matches!(
            mode,
            ProcsubPlanMode::WriteTruncate | ProcsubPlanMode::WriteAppend
        ) {
            if let Some(file_fd) = self.take_pending_preopened(position, target) {
                return ProcsubPlanCapture::Captured(file_fd);
            }
        }
        if target.is_empty()
            || target.chars().any(|c| {
                matches!(
                    c,
                    '$' | '`'
                        | '\''
                        | '"'
                        | '\\'
                        | '*'
                        | '?'
                        | '['
                        | ']'
                        | '{'
                        | '}'
                        | '~'
                        | '#'
                        | ' '
                        | '\t'
                        | '<'
                        | '>'
                        | '&'
                        | '|'
                        | ';'
                        | '('
                        | ')'
                )
            })
            || crate::special_paths::is_net_redirect_target(target)
            || target.starts_with("/dev/fd/")
            || target.starts_with("/proc/self/fd/")
        {
            return ProcsubPlanCapture::Declined;
        }
        let session_target =
            self.session_path(shell_path_to_windows(target, &self.shell_state.env_vars));
        if super::shell_options::redirect_path_is_fifo(&session_target) {
            return ProcsubPlanCapture::Declined;
        }
        // rubash#3286: the joined-path check above misses from a
        // deleted cwd — a FIFO there declines the capture the same way
        // (the capture open would otherwise block the planner on the
        // rendezvous, rubash#1820).
        #[cfg(unix)]
        {
            let fs_operand = self.redirect_target_filesystem_path(target);
            if fs_operand.is_relative() && self.anchor_operand_is_fifo(&fs_operand) == Some(true) {
                return ProcsubPlanCapture::Declined;
            }
        }
        let captured = match mode {
            ProcsubPlanMode::Read => match FileFd::open_read(session_target) {
                Ok(file) => ProcsubPlanCapture::Captured(file),
                Err(_) => ProcsubPlanCapture::Failed,
            },
            ProcsubPlanMode::WriteAppend => match open_redirect_append(&session_target) {
                Ok(file) => ProcsubPlanCapture::Captured(FileFd::from_file(file, session_target)),
                Err(_) => ProcsubPlanCapture::Failed,
            },
            ProcsubPlanMode::WriteTruncate => {
                match self.create_redirect_output_for(Some(redirect), target, redirect.clobber) {
                    Ok(file) => ProcsubPlanCapture::Captured(FileFd::from_redirect_file(
                        file,
                        session_target,
                    )),
                    Err(_) => ProcsubPlanCapture::Failed,
                }
            }
            ProcsubPlanMode::ReadWrite => {
                match std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .open(&session_target)
                {
                    Ok(file) => {
                        ProcsubPlanCapture::Captured(FileFd::from_file(file, session_target))
                    }
                    Err(_) => ProcsubPlanCapture::Failed,
                }
            }
        };
        // rubash#3875: park a fresh output capture (see the adoption
        // at this function's head) - the spawn gate's walk adopts
        // the description instead of opening the path again.
        if matches!(
            mode,
            ProcsubPlanMode::WriteTruncate | ProcsubPlanMode::WriteAppend
        ) {
            if let ProcsubPlanCapture::Captured(file_fd) = &captured {
                self.store_pending_preopened(position, target, std::rc::Rc::clone(file_fd));
            }
        }
        captured
    }

    /// The plan value for an fd the prefix never bound, resolved
    /// from the shell's CURRENT fd table (rubash#2195): a dup in
    /// the prefix aimed at an ambient fd clones its endpoint the
    /// way GNU's fork would inherit it. Non-file endpoints (pipes,
    /// coproc streams, text inputs) cannot cross the consumer
    /// spawn's transport and stay Inherit.
    /// rubash#2484: when `fd`'s write endpoint is the Stdout marker
    /// and its dup record (rubash#223) names the LIVE stdout capture
    /// scope, the fd's object is that capture — resolve it to the
    /// scope's shared background-capture pipe write end, so a
    /// process-substitution consumer spawned under the scope writes
    /// into the capture the way GNU's forked consumer writes into
    /// the stage's pipe (subst.c:6362; the bats_tee shape: a stage
    /// function's `exec 3<&1` makes fd 3 name the inter-stage pipe).
    /// Records naming the process stdout (a dup made with no capture
    /// active) keep the ambient standard backing, as do records
    /// naming a PARKED scope — the shared-pipe contract covers the
    /// live scope only, the same stale-generation decline the
    /// external spawn face makes (external_redirects.rs). An fd
    /// with no record was bound directly rather than dup2'd, so it
    /// names the executor's current stdout object: the live capture
    /// when one is active.
    /// The shared preamble of the two capture-bound routes: a
    /// capture frame is active and fd's recorded stdout-alias
    /// generation (rubash#223) is the active one. Extracted so
    /// both routes adjudicate identically.
    fn capture_stdout_generation_matches(&self, fd: u32) -> bool {
        if !crate::executor::shell_options::stdout_capture_active() {
            return false;
        }
        match self.fd_table.stdout_alias_generation.get(&fd) {
            Some(Some(generation))
                if *generation == crate::executor::shell_options::stdout_capture_generation() => {}
            Some(_) => return false,
            None => {}
        }
        true
    }

    /// rubash#3149: when the live capture frame streams to a
    /// pipeline pipe, the consumer's fd gets a duplicate of the
    /// stream's write end itself (the stage pipe), not the
    /// BG_CAPTURE ordering pipe. Returns None unless the stream
    /// is armed (no stream under plain $(...) capture).
    pub(in crate::executor) fn capture_bound_stream_write_end(
        &self,
        fd: u32,
    ) -> Option<Rc<FileFd>> {
        if !self.capture_stdout_generation_matches(fd) {
            return None;
        }
        let stream = crate::executor::shell_options::active_capture_stream()?;
        let handle = crate::fd::duplicate_handle_cloexec(stream).ok()?;
        Some(Rc::new(crate::executor::fd_table::FileFd {
            handle,
            closed: std::cell::Cell::new(false),
            adopted: false,
            path: PathBuf::from("ambient:stdout"),
            is_socket: crate::fd::is_socket_handle(handle),
            datagram_buf: Default::default(),
        }))
    }

    pub(in crate::executor) fn capture_bound_stdout_write_end(
        &self,
        fd: u32,
    ) -> Option<Rc<FileFd>> {
        if !self.capture_stdout_generation_matches(fd) {
            return None;
        }
        let file = crate::executor::shell_options::background_capture_write_end()?;
        Some(crate::executor::fd_table::FileFd::from_file(
            file,
            PathBuf::from("ambient:stdout"),
        ))
    }

    /// rubash#4518: materialize an ambient `FdReadEndpoint::Text(_)`
    /// (here-string / heredoc on fd >= 3) into a temp carrier file wrapped in
    /// a `FileFd` so process substitutions (`<(...)`, `>(...)`), background
    /// jobs (`&`), and `coproc` children inherit a real readable descriptor
    /// matching GNU's fork of `here_document_to_fd`.
    /// rubash#4696: promote every ambient `FdReadEndpoint::Text(_)` on fd >= 3
    /// (excluding walk-save slots) in place to an OS-backed
    /// `FdReadEndpoint::File(Rc<FileFd>)` positioned at its current read offset,
    /// mirroring GNU's `here_document_to_fd` (redir.c:423). Replacing every slot
    /// sharing the same `Rc<RefCell<TextInput>>` ensures that parent, dup'd fds
    /// (`exec 5<&4`), and spawned children (`&`, `<(...)`, `>(...)`, `coproc`)
    /// share one OS open-file description and advance the same read position.
    pub(in crate::executor) fn promote_ambient_text_fds(&mut self) {
        use std::io::{Seek as _, SeekFrom, Write as _};
        let text_fds: Vec<u32> = self
            .fd_table
            .entries
            .iter()
            .filter_map(|(&fd, entry)| {
                if fd >= 3
                    && !entry.closed
                    && !self.fd_is_walk_save_slot(fd)
                    && matches!(entry.read.as_ref(), Some(FdReadEndpoint::Text(_)))
                {
                    Some(fd)
                } else {
                    None
                }
            })
            .collect();
        for fd in text_fds {
            let Some(FdReadEndpoint::Text(text_rc)) = self
                .fd_table
                .entries
                .get(&fd)
                .filter(|entry| !entry.closed)
                .and_then(|entry| entry.read.clone())
            else {
                continue;
            };
            if let Some(existing) = text_rc.borrow().promoted.clone() {
                let installed = existing.duplicate().unwrap_or(existing);
                for entry in self.fd_table.entries.values_mut() {
                    if matches!(&entry.read, Some(FdReadEndpoint::Text(other)) if Rc::ptr_eq(&text_rc, other))
                    {
                        entry.read = Some(FdReadEndpoint::File(installed.clone()));
                    }
                }
                continue;
            }
            let Some((bytes, offset)) = self.fd_table.input_snapshot_bytes(fd) else {
                continue;
            };
            let Ok(path) = self.process_substitution_temp_path() else {
                continue;
            };
            let mut options = std::fs::OpenOptions::new();
            options.read(true).write(true).create(true).truncate(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt as _;
                options.mode(0o600);
            }
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt as _;
                // FILE_FLAG_DELETE_ON_CLOSE so the carrier disappears when the
                // last shared handle (parent + children) closes.
                options.custom_flags(0x0400_0000);
            }
            let Ok(mut scratch) = options.open(&path) else {
                continue;
            };
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                let _ = scratch.set_permissions(std::fs::Permissions::from_mode(0o600));
            }
            if scratch.write_all(&bytes).is_err() {
                #[cfg(unix)]
                let _ = std::fs::remove_file(&path);
                continue;
            }
            let Ok(mut file) = std::fs::File::open(&path) else {
                #[cfg(unix)]
                let _ = std::fs::remove_file(&path);
                continue;
            };
            #[cfg(unix)]
            let _ = std::fs::remove_file(&path);
            let clamped = offset.min(bytes.len()) as u64;
            if clamped > 0 && file.seek(SeekFrom::Start(clamped)).is_err() {
                continue;
            }
            let handle = crate::fd::into_handle(file);
            let file_fd = Rc::new(crate::executor::fd_table::FileFd {
                handle,
                closed: std::cell::Cell::new(false),
                adopted: false,
                path,
                is_socket: false,
                datagram_buf: Default::default(),
            });
            // Keep a duplicated handle on TextInput::promoted so a child's
            // `exec 4<&-` retires only the child's own FileFd while parent and
            // sibling tables keep reading from the same open file description.
            let promoted_anchor = file_fd.duplicate().unwrap_or_else(|_| file_fd.clone());
            text_rc.borrow_mut().promoted = Some(promoted_anchor);
            for entry in self.fd_table.entries.values_mut() {
                if matches!(&entry.read, Some(FdReadEndpoint::Text(other)) if Rc::ptr_eq(&text_rc, other))
                {
                    entry.read = Some(FdReadEndpoint::File(file_fd.clone()));
                }
            }
        }
    }

    pub(in crate::executor) fn materialize_ambient_text_fd(
        &self,
        fd: u32,
    ) -> Option<Rc<crate::executor::fd_table::FileFd>> {
        if !matches!(
            self.fd_table.read_endpoint(fd),
            Some(FdReadEndpoint::Text(_))
        ) {
            return None;
        }
        // rubash#4598: carry the endpoint's RAW remaining bytes.
        // The old body went through input_snapshot, whose
        // bytes_to_shell_text round-trip handed the child the
        // marker encoding of any non-UTF-8 byte instead of the
        // byte itself; GNU's here_document_to_fd carrier holds
        // the raw body.
        let (bytes, offset) = self.fd_table.input_snapshot_bytes(fd)?;
        let body = bytes.get(offset.min(bytes.len())..).unwrap_or(&[]);
        let carrier = self.write_process_substitution_temp_bytes(body).ok()?;
        self.shell_state
            .procsub_adhoc_carriers
            .borrow_mut()
            .push(carrier.clone());
        let file = std::fs::File::open(&carrier).ok()?;
        let handle = crate::fd::into_handle(file);
        let file_fd = Rc::new(crate::executor::fd_table::FileFd {
            handle,
            closed: std::cell::Cell::new(false),
            adopted: false,
            path: carrier,
            is_socket: false,
            datagram_buf: Default::default(),
        });
        // rubash#4729: hand-out must NOT consume the parent's
        // cursor. GNU's forked consumer shares the description's
        // offset, which moves only when the consumer actually
        // reads; the rubash#4720 item-4 drain at this spot emptied
        // the parent's stream even when the child never read
        // (rubash#4729). Record the hand-out instead: the
        // carrier's shared kernel position is that offset, and
        // FdTable::sync_text_handout folds the child's real
        // consumption back at the parent's next consultation — a
        // child that reads to EOF still consumes the stream for
        // the next delivery (rubash#4598 item 4), a child that
        // reads nothing consumes nothing.
        self.fd_table
            .record_text_handout(fd, file_fd.clone(), offset);
        Some(file_fd)
    }

    pub(in crate::executor) fn ambient_procsub_spawn_fd(&self, fd: u32) -> ProcsubSpawnFd {
        let read = match self.fd_table.read_endpoint(fd) {
            Some(FdReadEndpoint::File(file)) => Some(file),
            Some(FdReadEndpoint::Text(_)) if fd >= 3 && !self.fd_is_walk_save_slot(fd) => {
                self.materialize_ambient_text_fd(fd)
            }
            // rubash#2212: a standard-stream endpoint (an `N<&0` dup)
            // has no FileFd of its own; the process standard handle
            // backs it for delivery (see FdReadEndpoint::standard_backing).
            Some(endpoint) => endpoint.standard_backing().and_then(|(handle, label)| {
                // The synthesized FileFd owns its handle (FileFd's
                // Drop closes it) — wrap a DUPLICATE, never the raw
                // standard handle itself: dropping the verdict must
                // not close the shell's own stdin. Keep FD_CLOEXEC
                // set (duplicate_handle_cloexec, rubash#4252) so the
                // staging copy never leaks across exec; child wiring
                // re-duplicates it explicitly as inheritable/stdio.
                crate::fd::duplicate_handle_cloexec(handle).ok().map(|dup| {
                    Rc::new(crate::executor::fd_table::FileFd {
                        handle: dup,
                        closed: std::cell::Cell::new(false),
                        adopted: false,
                        path: PathBuf::from(label),
                        is_socket: crate::fd::is_socket_handle(dup),
                        datagram_buf: Default::default(),
                    })
                })
            }),
            _ => None,
        };
        let write = match self.fd_table.write_endpoint(fd) {
            Some(FdWriteEndpoint::File(file)) => Some(file),
            Some(FdWriteEndpoint::ProcessSubstitution { path, .. }) => {
                return ProcsubSpawnFd::CarrierWrite(path);
            }
            // rubash#2484: a Stdout marker naming the LIVE capture
            // scope is the capture's own stream, not the process
            // stdout — hand the consumer the capture scope's shared
            // pipe write end (the CaptureWrite variant) so its bytes
            // merge into the stage output. Checked ahead of the
            // ambient backing below, which stays the answer for
            // records naming the process stdout or a parked scope.
            Some(FdWriteEndpoint::Stdout) => {
                // rubash#3149: when the live capture frame streams to
                // a pipeline pipe, the consumer's descriptor is a
                // duplicate of the stream's write end itself (the
                // stage pipe) — GNU subst.c:6362 / execute_cmd.c:6373.
                // Only then fall back to the BG_CAPTURE ordering pipe
                // (rubash#2484).
                if let Some(file) = self.capture_bound_stream_write_end(fd) {
                    return ProcsubSpawnFd::StreamWrite(file);
                }
                if let Some(file) = self.capture_bound_stdout_write_end(fd) {
                    return ProcsubSpawnFd::CaptureWrite(file);
                }
                FdWriteEndpoint::Stdout
                    .standard_backing()
                    .and_then(|(handle, label)| {
                        crate::fd::duplicate_handle_cloexec(handle).ok().map(|dup| {
                            Rc::new(crate::executor::fd_table::FileFd {
                                handle: dup,
                                closed: std::cell::Cell::new(false),
                                adopted: false,
                                path: PathBuf::from(label),
                                is_socket: crate::fd::is_socket_handle(dup),
                                datagram_buf: Default::default(),
                            })
                        })
                    })
            }
            // rubash#2212: same standard backing on the write side —
            // bats_tee's `exec 3<&1` binds fd 3 to the Stdout endpoint,
            // and the `>(cat >&3)` consumer fork (subst.c:6362)
            // inherits the descriptor under GNU.
            Some(endpoint) => endpoint.standard_backing().and_then(|(handle, label)| {
                // Duplicate before wrapping (see the read arm):
                // FileFd's Drop closes its handle, and the raw
                // standard handle is the shell's own stdout/stderr.
                // Keep FD_CLOEXEC set (rubash#4252) so staging
                // duplicates never leak onto fd >= 10 in children.
                crate::fd::duplicate_handle_cloexec(handle).ok().map(|dup| {
                    Rc::new(crate::executor::fd_table::FileFd {
                        handle: dup,
                        closed: std::cell::Cell::new(false),
                        adopted: false,
                        path: PathBuf::from(label),
                        is_socket: crate::fd::is_socket_handle(dup),
                        datagram_buf: Default::default(),
                    })
                })
            }),
            _ => None,
        };
        if read.is_none() && write.is_none() {
            ProcsubSpawnFd::Inherit
        } else {
            ProcsubSpawnFd::File { read, write }
        }
    }

    /// Resolve one stdio slot (fd 1 or 2) of a `>(...)` consumer
    /// spawn from its plan (rubash#2195). File dispositions dup the
    /// plan's handle inheritable (the coproc_stderr_plan
    /// precedent); carriers open at spawn (append for a write
    /// binding, read for an input carrier); Closed maps to the
    /// null device — the same approximation the coproc stderr
    /// plan uses for a closed fd 2. Any resolution failure falls
    /// back to inherit rather than failing the spawn.
    pub(in crate::executor) fn procsub_plan_stdio(
        &self,
        disposition: Option<&ProcsubSpawnFd>,
    ) -> Stdio {
        match disposition {
            None | Some(ProcsubSpawnFd::Inherit) => Stdio::inherit(),
            Some(ProcsubSpawnFd::File { read, write }) => {
                let file = write.as_ref().or(read.as_ref());
                match file.and_then(|file| crate::fd::duplicate_handle_for_stdio(file.handle).ok())
                {
                    Some(handle) => Stdio::from(crate::fd::handle_to_file(handle)),
                    None => Stdio::inherit(),
                }
            }
            Some(ProcsubSpawnFd::TruncatedFile(file)) => {
                match crate::fd::duplicate_handle_for_stdio(file.handle).ok() {
                    Some(handle) => {
                        let mut file = crate::fd::handle_to_file(handle);
                        // See the variant: continue where the
                        // command's writes ended.
                        use std::io::Seek as _;
                        let _ = file.seek(std::io::SeekFrom::End(0));
                        Stdio::from(file)
                    }
                    None => Stdio::inherit(),
                }
            }
            Some(ProcsubSpawnFd::CarrierWrite(path)) => {
                match crate::executor::execution_misc::open_redirect_append_existing(path) {
                    Ok(file) => Stdio::from(file),
                    Err(_) => Stdio::inherit(),
                }
            }
            Some(ProcsubSpawnFd::CarrierRead(path)) => match std::fs::File::open(path) {
                Ok(file) => Stdio::from(file),
                Err(_) => Stdio::inherit(),
            },
            // rubash#2484: the consumer's own fd 1/2 bound to the
            // live capture scope rides the scope's pipe write end
            // directly as its stdio.
            Some(ProcsubSpawnFd::CaptureWrite(file)) => {
                match crate::fd::duplicate_handle_for_stdio(file.handle).ok() {
                    Some(handle) => Stdio::from(crate::fd::handle_to_file(handle)),
                    None => Stdio::inherit(),
                }
            }
            // rubash#3149: same delivery as CaptureWrite — the
            // disposition already names the stage pipe's write end.
            Some(ProcsubSpawnFd::StreamWrite(file)) => {
                match crate::fd::duplicate_handle_for_stdio(file.handle).ok() {
                    Some(handle) => Stdio::from(crate::fd::handle_to_file(handle)),
                    None => Stdio::inherit(),
                }
            }
            Some(ProcsubSpawnFd::Closed) => Stdio::null(),
        }
    }

    /// rubash#3491: bind one spawn-plan disposition into the fd
    /// table for the duration of an in-process (persistent) consumer
    /// run, so the body sees the fd state GNU's process_substitute
    /// fork would have inherited (subst.c:6362: the consumer is
    /// forked mid-do_redirections, redir.c:237, with the prefix
    /// entries already applied). The spawned-child form needs no
    /// twin: it carries the same plan through the `__RUBASH_FD_*`
    /// env channel instead. Returns the pre-bind snapshot for
    /// `restore_procsub_spawn_plan_fd`. A disposition that cannot be
    /// materialized (an unopenable carrier, a failed dup of the NEW
    /// endpoint) leaves the fd untouched — the ambient behavior, not
    /// a spawn failure. (A failed dup of the SAVED entry is different:
    /// see the #3732 note below — it fails the bind.)
    ///
    /// rubash#3732 (same hazard as #3706): the pre-bind snapshot
    /// is a kernel dup (`FdTable::saved_entry`), never a bare Rc
    /// clone — every bind arm below retires the displaced descriptor
    /// (`FdTable::close` retires both arms; `set_fd_input_file` /
    /// `open_output` retire the arm they replace, rubash#3213), so
    /// a cloned save would restore a dead entry and the next spawn's
    /// pin pass would dup2 whatever recycled that kernel number.
    /// GNU's undo save IS that kernel dup (`fcntl (fd, F_DUPFD,
    /// SHELL_FD_BASE)`, redir.c:965/1082/1144; compound groups run
    /// `do_redirections (..., RX_ACTIVE|RX_UNDOABLE)`,
    /// execute_cmd.c:854). A dup failure fails the bind (GNU
    /// REDIRECTION_ERROR) before anything is mutated, so the caller
    /// can unwind the bindings already made.
    fn bind_procsub_spawn_plan_fd(
        &mut self,
        fd: u32,
        disposition: &ProcsubSpawnFd,
    ) -> Result<PlanFdSave, ExecuteError> {
        let saved = PlanFdSave {
            fd,
            entry: self.fd_table.saved_entry(fd)?,
            alias_generation: self.fd_table.stdout_alias_generation.get(&fd).cloned(),
            fd_stdin: self.shell_state.env_vars.get(&fd_stdin_key(fd)).cloned(),
            fd_stdin_offset: self
                .shell_state
                .env_vars
                .get(&fd_stdin_offset_key(fd))
                .cloned(),
            fd_dynamic: self
                .shell_state
                .env_vars
                .get(&fd_dynamic_input_key(fd))
                .cloned(),
            fd_output: self.shell_state.env_vars.get(&fd_output_key(fd)).cloned(),
            fd_procsub: self
                .shell_state
                .env_vars
                .get(&fd_output_process_substitution_key(fd))
                .cloned(),
            fd_closed: self.shell_state.env_vars.get(&fd_closed_key(fd)).cloned(),
        };
        match disposition {
            ProcsubSpawnFd::Inherit => {}
            ProcsubSpawnFd::Closed => {
                // GNU's close closes the whole descriptor (both
                // directions share it), not one side.
                self.fd_table.close(fd);
                self.shell_state
                    .env_vars
                    .insert(fd_closed_key(fd), "1".to_string());
            }
            ProcsubSpawnFd::File { read, write } => {
                // rubash#3655: when both arms are present they are
                // ONE description — a single open_readwrite install,
                // not an input bind followed by an output bind (the
                // second would retire the first). Either arm alone
                // keeps its single-direction install.
                match (read, write) {
                    (Some(read), Some(write)) => {
                        self.fd_table.open_readwrite(
                            fd,
                            // rubash#3655 fix: the enclosing match binds
                            // by reference (match ergonomics), so both
                            // arms need `.clone()` — the write side had
                            // it, the read side did not (E0308, CI run
                            // 43824819839).
                            FdReadEndpoint::File(read.clone()),
                            FdWriteEndpoint::File(write.clone()),
                            false,
                        );
                        self.shell_state.env_vars.remove(&fd_closed_key(fd));
                        self.shell_state.env_vars.remove(&fd_stdin_key(fd));
                        self.shell_state.env_vars.remove(&fd_stdin_offset_key(fd));
                        self.shell_state.env_vars.remove(&fd_dynamic_input_key(fd));
                        self.shell_state
                            .env_vars
                            .insert(fd_output_key(fd), write.path.to_string_lossy().into_owned());
                        self.shell_state
                            .env_vars
                            .remove(&fd_output_process_substitution_key(fd));
                    }
                    (Some(file), None) => {
                        self.set_fd_input_file(fd, file.clone(), false);
                    }
                    (None, Some(file)) => {
                        self.fd_table
                            .open_output(fd, FdWriteEndpoint::File(file.clone()), false);
                        self.shell_state.env_vars.remove(&fd_closed_key(fd));
                        self.shell_state
                            .env_vars
                            .insert(fd_output_key(fd), file.path.to_string_lossy().into_owned());
                        self.shell_state
                            .env_vars
                            .remove(&fd_output_process_substitution_key(fd));
                    }
                    (None, None) => {}
                }
            }
            ProcsubSpawnFd::TruncatedFile(file) => {
                if let Ok(dup) = crate::fd::duplicate_handle_inheritable(file.handle) {
                    // See the variant's offset note: continue where
                    // the command's writes ended.
                    let mut seeked = crate::fd::handle_to_file(dup);
                    use std::io::Seek as _;
                    let _ = seeked.seek(std::io::SeekFrom::End(0));
                    let handle = crate::fd::into_handle(seeked);
                    let bound = std::rc::Rc::new(crate::executor::fd_table::FileFd {
                        handle,
                        closed: std::cell::Cell::new(false),
                        adopted: false,
                        path: file.path.clone(),
                        is_socket: file.is_socket,
                        datagram_buf: Default::default(),
                    });
                    self.fd_table
                        .open_output(fd, FdWriteEndpoint::File(bound), false);
                    self.shell_state.env_vars.remove(&fd_closed_key(fd));
                    self.shell_state
                        .env_vars
                        .insert(fd_output_key(fd), file.path.to_string_lossy().into_owned());
                    self.shell_state
                        .env_vars
                        .remove(&fd_output_process_substitution_key(fd));
                }
            }
            ProcsubSpawnFd::CarrierWrite(path) => {
                if let Ok(file) =
                    crate::executor::execution_misc::open_redirect_append_existing(path)
                {
                    let bound = crate::executor::fd_table::FileFd::from_file(file, path.clone());
                    self.fd_table
                        .open_output(fd, FdWriteEndpoint::File(bound), false);
                    self.shell_state.env_vars.remove(&fd_closed_key(fd));
                    self.shell_state
                        .env_vars
                        .insert(fd_output_key(fd), path.to_string_lossy().into_owned());
                    self.shell_state
                        .env_vars
                        .remove(&fd_output_process_substitution_key(fd));
                }
            }
            ProcsubSpawnFd::CarrierRead(path) => {
                if let Ok(file) = std::fs::File::open(path) {
                    let bound = crate::executor::fd_table::FileFd::from_file(file, path.clone());
                    self.set_fd_input_file(fd, bound, false);
                }
            }
            // rubash#2484/#3149: the capture scope's shared pipe
            // write end (or the stage pipe's) crosses as a plain
            // File endpoint — the bytes land in the pipe, and the
            // dup closes at restore, so no writer registration is
            // owed (there is no child pid to register).
            ProcsubSpawnFd::CaptureWrite(file) | ProcsubSpawnFd::StreamWrite(file) => {
                if let Ok(dup) = crate::fd::duplicate_handle_inheritable(file.handle) {
                    let bound = std::rc::Rc::new(crate::executor::fd_table::FileFd {
                        handle: dup,
                        closed: std::cell::Cell::new(false),
                        adopted: false,
                        path: file.path.clone(),
                        is_socket: file.is_socket,
                        datagram_buf: Default::default(),
                    });
                    self.fd_table
                        .open_output(fd, FdWriteEndpoint::File(bound), false);
                    self.shell_state.env_vars.remove(&fd_closed_key(fd));
                    self.shell_state
                        .env_vars
                        .insert(fd_output_key(fd), file.path.to_string_lossy().into_owned());
                    self.shell_state
                        .env_vars
                        .remove(&fd_output_process_substitution_key(fd));
                }
            }
        }
        Ok(saved)
    }

    fn restore_procsub_spawn_plan_fd(&mut self, saved: PlanFdSave) {
        match saved.entry {
            Some(entry) => {
                self.fd_table.entries.insert(saved.fd, entry);
            }
            None => {
                self.fd_table.entries.remove(&saved.fd);
            }
        }
        match saved.alias_generation {
            Some(record) => {
                self.fd_table
                    .stdout_alias_generation
                    .insert(saved.fd, record);
            }
            None => {
                self.fd_table.stdout_alias_generation.remove(&saved.fd);
            }
        }
        restore_optional_env_var(
            &mut self.shell_state.env_vars,
            &fd_stdin_key(saved.fd),
            saved.fd_stdin,
        );
        restore_optional_env_var(
            &mut self.shell_state.env_vars,
            &fd_stdin_offset_key(saved.fd),
            saved.fd_stdin_offset,
        );
        restore_optional_env_var(
            &mut self.shell_state.env_vars,
            &fd_dynamic_input_key(saved.fd),
            saved.fd_dynamic,
        );
        restore_optional_env_var(
            &mut self.shell_state.env_vars,
            &fd_output_key(saved.fd),
            saved.fd_output,
        );
        restore_optional_env_var(
            &mut self.shell_state.env_vars,
            &fd_output_process_substitution_key(saved.fd),
            saved.fd_procsub,
        );
        restore_optional_env_var(
            &mut self.shell_state.env_vars,
            &fd_closed_key(saved.fd),
            saved.fd_closed,
        );
    }

    /// rubash#3491: run `run` with every fd of `plan` bound as
    /// `bind_procsub_spawn_plan_fd` binds it; every binding is
    /// restored afterwards, even when `run` errors. Plan fds absent
    /// from the map inherit the ambient table — the in-process
    /// consumer already sees it, unlike a spawned child, which
    /// needs the ambient fds transported (see the #2212 loop in
    /// `spawn_output_process_substitution_child`). A dup failure
    /// while saving one fd's pre-bind snapshot (rubash#3732) fails
    /// the whole run before `run` starts — the bindings already made
    /// are restored in reverse first, the same unwind a redirect
    /// apply failure performs (GNU `undo_partial_redirects`).
    pub(in crate::executor) fn with_procsub_spawn_plan<T>(
        &mut self,
        plan: &ProcsubSpawnPlan,
        run: impl FnOnce(&mut Self) -> T,
    ) -> Result<T, ExecuteError> {
        let mut saved = Vec::new();
        for (fd, disposition) in &plan.fds {
            match self.bind_procsub_spawn_plan_fd(*fd, disposition) {
                Ok(save) => saved.push(save),
                Err(error) => {
                    for save in saved.into_iter().rev() {
                        self.restore_procsub_spawn_plan_fd(save);
                    }
                    return Err(error);
                }
            }
        }
        let result = run(self);
        for save in saved.into_iter().rev() {
            self.restore_procsub_spawn_plan_fd(save);
        }
        Ok(result)
    }
}
