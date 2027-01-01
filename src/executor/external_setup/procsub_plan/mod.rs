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
    // Inherit the prefix's live writer (including through a later dup)
    // instead of trying to append-open its virtual /dev/fd/N spelling.
    fn procsub_prefix_writer(&self, path: &std::path::Path) -> ProcsubSpawnFd {
        if let Some(fd) = path
            .to_str()
            .and_then(crate::executor::dev_fd_operands::dev_operand_fd)
        {
            return self.ambient_procsub_spawn_fd(fd);
        }
        ProcsubSpawnFd::CarrierWrite(path.to_owned())
    }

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
                        set(&mut plan, 1, self.procsub_prefix_writer(carrier));
                        set(&mut plan, 2, self.procsub_prefix_writer(carrier));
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
                        set(&mut plan, fd, self.procsub_prefix_writer(carrier));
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
}

mod ambient_and_bind;
