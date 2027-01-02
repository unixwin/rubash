use super::*;

impl Executor {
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
    pub(super) fn procsub_plan_capture(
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
