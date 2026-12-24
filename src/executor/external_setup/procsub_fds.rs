use super::*;

impl Executor {
    /// rubash#2179: complete every outstanding output-procsub feed.
    /// Joining a feed thread blocks until its `write_all` returns —
    /// the payload is then in the consumer's stdin pipe (or the
    /// consumer closed it), which is the state GNU is in at the same
    /// boundary by construction: process_substitute (subst.c:6362)
    /// forks the consumer at materialization and the producer's own
    /// writes fill the pipe during the command. The consumer itself
    /// is NOT waited for — it keeps running detached, exactly like
    /// GNU's async child; only the shell's own transfer completes.
    /// Called at every end of this executor's process lifetime: Drop,
    /// and the image-replacement paths (the nofork tail exec and the
    /// `exec` builtin), where the process image is about to be
    /// replaced and a still-pending feed would die with it.
    pub(crate) fn drain_procsub_feeds(&mut self) {
        for handle in std::mem::take(&mut self.procsub_feed_handles) {
            let _ = handle.join();
        }
    }

    /// GNU subst.c:6362 process_substitute(): the substituted word is
    /// `/dev/fd/N` — the parent's end of the substitution pipe, moved to a
    /// high fd below 64 (move_to_high_fd, the same band the coproc fds
    /// 63/60 come from). Windows has no /dev/fd filesystem, but the
    /// shell's virtual fd table can carry the stream: every `/dev/fd/N`
    /// consumer already resolves through it — redirects via
    /// execution_misc::dev_stdio_redirect_fd -> open_fd_read_endpoint
    /// (FdReadEndpoint::ProcessSubstitution), external argv via
    /// dev_fd_operands::materialize_dev_fd_operands ->
    /// dev_fd_table_operand, in-shell reads via the endpoint itself
    /// (rubash#355: `case <(echo c) in /dev/fd/*` and `echo <(cmd)` are
    /// script-visible and GNU prints the /dev/fd form).
    ///
    /// The temp file stays the backing store for Windows child processes
    /// (registered in the stream table under its path and deleted by
    /// ProcessSubstitutionFiles::drop); the fd-table endpoint owns its own
    /// copy so the shared-offset drain semantics (procsub.tests
    /// count_lines 1,0,0,0,0) survive word-form changes. The fd stays
    /// registered for the shell's lifetime — GNU marks the real fd
    /// close-on-exec but keeps it in the parent, so a variable carrying
    /// `/dev/fd/N` remains resolvable later.
    fn register_process_substitution_fd(&mut self, output: &[u8]) -> u32 {
        let fd = self.allocate_process_substitution_word_fd();
        self.fd_table.open_input(
            fd,
            FdReadEndpoint::process_substitution_bytes(output.to_vec()),
            true,
        );
        fd
    }

    /// The fd a word-form input process substitution binds.
    /// move_to_high_fd (general.c:681) is dup2-backed in GNU — it scans
    /// downward from maxfd-1 via fcntl F_GETFD and dup2()s into the
    /// first free slot — a different mechanism from the fcntl F_DUPFD
    /// that backs {var} allocation (redir.c:942). The limit-aware
    /// fallback below is bounded by the same RLIMIT_NOFILE soft limit
    /// as every other dynamic allocation (rubash#773); its low-first
    /// pick order is a pre-existing simplification of GNU's high-side
    /// scan.
    fn allocate_process_substitution_word_fd(&mut self) -> u32 {
        let mut fd = 63u32;
        while fd > 3 && !self.fd_table_fd_free(fd) {
            fd -= 1;
        }
        if fd <= 3 {
            return self.allocate_dynamic_fd().unwrap_or(63);
        }
        fd
    }

    /// rubash#4189: register with the producer's entry-time spawn
    /// plan (see procsub_producer_stdio_disposition in trap_exec.rs).
    /// Returns `true` when an input `<(source)` body is a single simple
    /// finite builtin (`echo`, `printf`, `:`, `true`, `false`) with no
    /// pipelines, lists, subshells, command substitutions, redirections,
    /// background operators, `BASHPID` reference, shadowing function, active
    /// alias, or disabled builtin. Such a producer always terminates
    /// immediately with bounded output and can never starve an early-exit
    /// consumer (e.g. `read -r x < <(echo hi)`), so it can safely materialize
    /// in-process via `process_substitution_output_bytes_timed` instead of
    /// spawning an OS child process.
    pub(in crate::executor) fn procsub_source_is_finite_in_process(&self, source: &str) -> bool {
        let trimmed = source.trim();
        if trimmed.is_empty()
            || trimmed.contains("BASHPID")
            || trimmed.contains("$(")
            || trimmed.as_bytes().iter().any(|&b| {
                matches!(
                    b,
                    b'|' | b';' | b'&' | b'\n' | b'\r' | b'`' | b'<' | b'>' | b'(' | b')'
                )
            })
        {
            return false;
        }
        let head = trimmed
            .split(|c: char| c.is_ascii_whitespace())
            .next()
            .unwrap_or("");
        if !matches!(head, "echo" | "printf" | ":" | "true" | "false") {
            return false;
        }
        if self.shell_state.functions.contains_key(head) {
            return false;
        }
        if self.alias_expansion_enabled() && self.shell_state.aliases.contains_key(head) {
            return false;
        }
        if crate::builtins::enable::disabled_builtins(&self.shell_state.env_vars)
            .iter()
            .any(|name| name == head)
        {
            return false;
        }
        true
    }

    fn register_process_substitution_child_with_plan(
        &mut self,
        source: &str,
        line: Option<usize>,
        spawn_plan: Option<&ProcsubSpawnPlan>,
    ) -> Option<u32> {
        let file_fd =
            self.spawn_input_process_substitution_child(source, line, &[], 0, spawn_plan)?;
        let fd = self.allocate_process_substitution_word_fd();
        self.fd_table
            .open_input(fd, FdReadEndpoint::File(file_fd), true);
        self.command_scoped_procsub_input_fds.push(fd);
        Some(fd)
    }

    /// The word form of a streamed input process substitution:
    /// `/dev/fd/N` per GNU subst.c:6362, naming the pipe read end
    /// bound by register_process_substitution_child.
    pub(in crate::executor) fn process_substitution_child_fd_word(
        &mut self,
        source: &str,
        line: Option<usize>,
    ) -> Option<String> {
        self.process_substitution_child_fd_word_with_plan(source, line, None)
    }

    /// rubash#4189: the word form with the producer's entry-time
    /// spawn plan (see register_process_substitution_child_with_plan).
    pub(in crate::executor) fn process_substitution_child_fd_word_with_plan(
        &mut self,
        source: &str,
        line: Option<usize>,
        spawn_plan: Option<&ProcsubSpawnPlan>,
    ) -> Option<String> {
        self.register_process_substitution_child_with_plan(source, line, spawn_plan)
            .map(|fd| format!("/dev/fd/{fd}"))
    }

    fn fd_table_fd_free(&self, fd: u32) -> bool {
        match self.fd_table.entries.get(&fd) {
            // No entry = free (GNU move_to_high_fd skips only fds the
            // shell actually holds open).
            None => true,
            Some(entry) => entry.closed || (entry.read.is_none() && entry.write.is_none()),
        }
    }

    /// The word form of a materialized input process substitution:
    /// `/dev/fd/N` per GNU subst.c:6362, with the payload registered under
    /// that fd (see register_process_substitution_fd). rubash#545 (cell
    /// 2): the fd is command-scoped — execute_materialized_command closes
    /// every fd recorded here when the creating command finishes, matching
    /// GNU's reap (`a=(<(echo p9)); cat "${a[0]}"` reports `No such file`).
    pub(in crate::executor) fn process_substitution_fd_word(&mut self, output: &[u8]) -> String {
        self.process_substitution_fd_word_timed(output, None)
    }

    /// rubash#1141: `process_substitution_fd_word` with the substitution
    /// body's production schedule attached to the registered endpoint,
    /// so reads through the fd observe GNU's pipe arrival times.
    pub(in crate::executor) fn process_substitution_fd_word_timed(
        &mut self,
        output: &[u8],
        timing: Option<super::timed_input::SharedTimedInput>,
    ) -> String {
        let fd = self.register_process_substitution_fd(output);
        if let Some(timing) = timing {
            self.fd_table.set_input_timing(fd, timing);
        }
        self.command_scoped_procsub_input_fds.push(fd);
        format!("/dev/fd/{fd}")
    }

    /// rubash#545 (cell 2): close the input-procsub word fds the command
    /// created (every fd recorded at or after `base`). GNU closes a
    /// command's process-substitution fds and reaps its processes when the
    /// command ends (subst.c process_substitute bookkeeping), so a stored
    /// `/dev/fd/N` string names a dead path afterwards.
    pub(in crate::executor) fn close_command_scoped_procsub_input_fds_from(&mut self, base: usize) {
        for fd in self.command_scoped_procsub_input_fds.drain(base..) {
            self.fd_table.entries.remove(&fd);
        }
    }

    /// The word form of a materialized output process substitution
    /// (`>(cmd)`): `/dev/fd/N` naming an fd whose write side feeds the
    /// substitution's temp carrier (the finish path reads the temp by
    /// path and runs the body with it as stdin).
    pub(in crate::executor) fn process_substitution_output_fd_word(
        &mut self,
        temp: &std::path::Path,
    ) -> String {
        let mut fd = 63u32;
        while fd > 3 && !self.fd_table_fd_free(fd) {
            fd -= 1;
        }
        if fd <= 3 {
            return shell_display_path(&temp.to_string_lossy());
        }
        self.fd_table.open_output(
            fd,
            FdWriteEndpoint::ProcessSubstitution {
                path: temp.to_path_buf(),
                command: String::new(),
                procsub_pid: None,
            },
            true,
        );
        format!("/dev/fd/{fd}")
    }

    pub(in crate::executor) fn write_process_substitution_temp(
        &self,
        output: &str,
    ) -> Result<PathBuf, ExecuteError> {
        self.write_process_substitution_temp_bytes(output.as_bytes())
    }

    /// Fork the rubash#1022 `$!` placeholder: a child that exits at once
    /// with the already-recorded procsub status. Only async-signal-safe
    /// work happens post-fork (`_exit`), so forking a multithreaded shell
    /// is safe — the child never touches locks, allocators, or Rust
    /// destructors (the process ends via `_exit`, not return).
    #[cfg(unix)]
    pub(in crate::executor) fn fork_procsub_placeholder(status: i32) -> Option<u32> {
        // SAFETY: the child calls only `_exit`, which is async-signal-safe;
        // no heap or lock state is consulted between fork and exit.
        let pid = unsafe { libc::fork() };
        if pid < 0 {
            return None;
        }
        if pid == 0 {
            unsafe { libc::_exit(status) };
        }
        Some(pid as u32)
    }

    /// GNU subst.c:6362 process_substitute forks an asynchronous child for
    /// every process substitution; jobs.c adds that fork to the job list so
    /// `$!` expands to its pid (execute_cmd.c) and `wait $!` reports the
    /// child's exit status (procsub.tests: `cat <(exit 123); wait $!` ->
    /// 123). Rubash evaluates `<(...)` substitutions inline while
    /// materializing the containing command; the already-finished status is
    /// recorded under a forked placeholder pid (rubash#1022).
    ///
    /// The placeholder is a real child that exits at once with the recorded
    /// status: it is born a zombie, so `kill -0` and signal delivery behave
    /// exactly like GNU's just-exited procsub, while the recorded status
    /// (not the placeholder's own, though they agree) stays the source of
    /// truth for `wait` — immune to the fork/exit race. An explicit `wait`
    /// (or the bare `wait`) reaps it; output-form placeholders otherwise
    /// stay signallable across commands the way GNU's pipe-held procsub
    /// children outlive the creating command.
    pub(in crate::executor) fn register_process_substitution_status(&mut self, status: i32) -> u32 {
        const PROCSUB_SEQ_KEY: &str = "RUBASH_INTERNAL_PROCSUB_SEQ";
        let seq = self
            .shell_state
            .env_vars
            .get(PROCSUB_SEQ_KEY)
            .and_then(|value| value.parse::<u32>().ok())
            .unwrap_or(0);
        self.shell_state
            .env_vars
            .insert(PROCSUB_SEQ_KEY.to_string(), seq.wrapping_add(1).to_string());
        #[cfg(unix)]
        let pid = match Self::fork_procsub_placeholder(status) {
            Some(pid) => {
                self.shell_state.job_table.procsub_placeholders.insert(pid);
                pid
            }
            None => self.shell_pid.wrapping_add(0x4000_0000).wrapping_add(seq),
        };
        // Without fork (non-unix) or when the fork fails, keep the previous
        // synthetic pid in the dedicated high range that cannot collide with
        // a real OS child pid; it carries the status for `wait` exactly as
        // before, only without signal reachability.
        #[cfg(not(unix))]
        let pid = self.shell_pid.wrapping_add(0x4000_0000).wrapping_add(seq);
        self.shell_state
            .job_table
            .completed_statuses
            .insert(pid, status);
        self.shell_state.last_background_pid = Some(pid);
        // rubash#2560: a placeholder is still the most recent
        // procsub child (GNU last_procsub_child); its status is
        // already recorded, so the bare-wait tail finds nothing to
        // block on and the placeholder sweep settles it.
        self.shell_state.last_procsub_pid = Some(pid);
        pid
    }

    pub(in crate::executor) fn write_process_substitution_temp_bytes(
        &self,
        output: &[u8],
    ) -> Result<PathBuf, ExecuteError> {
        let path = self.process_substitution_temp_path()?;
        fs::write(&path, output)?;
        // rubash#3875: same carrier hygiene as
        // empty_process_substitution_temp - the shell's own
        // scratch keeps owner read/write regardless of umask.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
        // subst.c:7143 command_substitute — the `<(cmd)` word names a
        // pipe-like stream: every open shares one offset that drains on
        // read. The temp file is only the argv carrier for external
        // children; in-shell opens must consult the registered stream
        // instead (procsub.tests count_lines: `wc -l < $1` x5 ->
        // 1,0,0,0,0).
        self.shell_state.procsub_streams.borrow_mut().insert(
            path.clone(),
            Rc::new(RefCell::new(crate::shell::state::ProcSubStream {
                data: output.to_vec(),
                offset: 0,
                timing: None,
            })),
        );
        Ok(path)
    }

    /// rubash#4598: a registered stream's entry dies with its
    /// carrier file. The registry is the in-shell serving index
    /// for live carriers, not an archive — before this, entries
    /// (each pinning a full copy of the stream's bytes)
    /// accumulated for the life of the shell.
    pub(in crate::executor) fn forget_procsub_stream(&self, path: &std::path::Path) {
        self.shell_state.procsub_streams.borrow_mut().remove(path);
    }

    /// Serve the remaining bytes of a process-substitution stream opened
    /// through its temp-path carrier, advancing the shared offset to EOF
    /// (GNU: the word is a `/dev/fd/N` pipe dup — redir.c:1183
    /// open_redir_file hands every consumer the same draining stream).
    /// Returns `None` when `path` is not a registered substitution.
    fn procsub_stream_key(&self, path: &std::path::Path) -> Option<PathBuf> {
        let streams = self.shell_state.procsub_streams.borrow();
        // Every `read < file` asks: with nothing registered, resolving
        // the path could not match anything.
        if streams.is_empty() {
            return None;
        }
        if streams.contains_key(path) {
            return Some(path.to_path_buf());
        }
        let canon = path.canonicalize().ok()?;
        streams
            .keys()
            .find(|key| key.canonicalize().ok().as_deref() == Some(canon.as_path()))
            .cloned()
    }

    pub(in crate::executor) fn procsub_stream_take(
        &self,
        path: &std::path::Path,
    ) -> Option<Vec<u8>> {
        self.procsub_stream_take_timed(path)
            .map(|(rest, _timing, _base)| rest)
    }

    /// rubash#1141: `procsub_stream_take` plus the stream's production
    /// schedule and the offset the returned bytes start at, so a timed
    /// consumer can judge the records it serves from the drained bytes.
    pub(in crate::executor) fn procsub_stream_take_timed(
        &self,
        path: &std::path::Path,
    ) -> Option<(Vec<u8>, Option<super::timed_input::SharedTimedInput>, usize)> {
        let key = self.procsub_stream_key(path)?;
        let stream = self.shell_state.procsub_streams.borrow().get(&key)?.clone();
        let mut stream = stream.borrow_mut();
        let base = stream.offset;
        let rest = stream.data[stream.offset..].to_vec();
        stream.offset = stream.data.len();
        Some((rest, stream.timing.clone(), base))
    }

    /// rubash#1141: snapshot of a registered stream (bytes, shared
    /// offset, production schedule) without draining it — the fd-0
    /// binding for a compound `< <(...)` redirect serves the stream
    /// through an fd-table endpoint and writes the consumed offset
    /// back on restore.
    pub(in crate::executor) fn procsub_stream_lookup(
        &self,
        path: &std::path::Path,
    ) -> Option<(Vec<u8>, usize, Option<super::timed_input::SharedTimedInput>)> {
        let key = self.procsub_stream_key(path)?;
        let stream = self.shell_state.procsub_streams.borrow().get(&key)?.clone();
        let stream = stream.borrow();
        Some((stream.data.clone(), stream.offset, stream.timing.clone()))
    }

    /// rubash#1141: write back a stream's shared offset (fd-0 binding
    /// restore — see procsub_stream_lookup).
    pub(in crate::executor) fn procsub_stream_set_offset(
        &self,
        path: &std::path::Path,
        offset: usize,
    ) {
        if let Some(key) = self.procsub_stream_key(path) {
            if let Some(stream) = self.shell_state.procsub_streams.borrow().get(&key) {
                stream.borrow_mut().offset = offset;
            }
        }
    }

    /// rubash#1141: attach a substitution body's production schedule to
    /// its registered stream (the temp file is written before the
    /// schedule is attached — see materialize_process_substitution_word).
    pub(in crate::executor) fn procsub_stream_set_timing(
        &self,
        path: &std::path::Path,
        timing: Option<super::timed_input::SharedTimedInput>,
    ) {
        if let Some(key) = self.procsub_stream_key(path) {
            if let Some(stream) = self.shell_state.procsub_streams.borrow().get(&key) {
                stream.borrow_mut().timing = timing;
            }
        }
    }

    pub(in crate::executor) fn virtual_fd_stdin_remaining_bytes(&self, fd: u32) -> Option<Vec<u8>> {
        match self.fd_table.materialize_read_of(fd)? {
            MaterializedRead::Bytes(input) => Some(input),
            MaterializedRead::InheritedProcessStdin => None,
            _ => None,
        }
    }

    pub(in crate::executor) fn virtual_fd_stdin_remaining(&self, fd: u32) -> Option<String> {
        self.virtual_fd_stdin_remaining_bytes(fd)
            .map(|bytes| crate::executor::substitution_metadata::bytes_to_shell_text(&bytes))
    }

    pub(super) fn virtual_fd_stdin_len(&self, fd: u32) -> String {
        if let Some((input, _)) = self.fd_table.input_snapshot_bytes(fd) {
            return input.len().to_string();
        }
        "0".to_string()
    }

    pub(in crate::executor) fn external_fd_heredoc_input(
        &mut self,
        cmd: &CommandNode,
        fd: u32,
    ) -> Option<String> {
        let redirect = cmd
            .heredoc_redirects
            .iter()
            .rev()
            .find(|redirect| redirect.fd == Some(fd))?;
        if redirect.body_carrier.is_none() {
            redirect.body.as_ref()?;
        }
        Some(self.expand_heredoc_redirect_text(redirect))
    }
}

/// stdin for a child whose fd 0 is closed (rubash#1102): GNU leaves the
/// descriptor closed in the forked child, so its reads fail EBADF instead
/// of reporting EOF (coreutils: `cat: -: Bad file descriptor`, exit 1).
/// A write-only /dev/null reproduces that observable contract on Unix —
/// read(2) on a write-only descriptor fails EBADF. Elsewhere fall back to
/// the plain null device (EOF).
pub(in crate::executor) fn closed_stdin() -> Stdio {
    #[cfg(unix)]
    {
        if let Ok(file) = OpenOptions::new().write(true).open("/dev/null") {
            return Stdio::from(file);
        }
    }
    Stdio::null()
}

pub(super) fn sync_ordered_redirect_targets(command: &mut CommandNode) {
    for redirect in &mut command.redirects {
        if !redirect.target.starts_with(">(") {
            continue;
        }
        let source = if redirect.fd.unwrap_or(1) == 2 {
            command
                .redirect_err_append
                .as_deref()
                .or(command.redirect_err.as_deref())
        } else {
            command
                .redirect_out
                .as_deref()
                .or(command.append.as_deref())
        };
        if let Some(source) = source {
            redirect.target = source.target.clone();
            redirect.target_metadata = source.target_metadata.clone();
        }
    }
}

// The "raw word carries an unquoted process substitution" scan lives
// solely in the parser (crate::parser::
// raw_word_has_unquoted_process_substitution); this file used to carry a
// verbatim copy of the same DFA.

#[cfg(test)]
mod mapfile_drain_redirect_form_tests {
    use super::mapfile_drain_redirect_form;
    use std::collections::HashMap;

    fn words(list: &[&str]) -> Vec<String> {
        list.iter().map(|word| word.to_string()).collect()
    }

    fn drain(list: &[&str]) -> bool {
        mapfile_drain_redirect_form(&words(list), &HashMap::new())
    }

    #[test]
    fn plain_and_option_forms_drain() {
        assert!(drain(&["mapfile"]));
        assert!(drain(&["mapfile", "arr"]));
        assert!(drain(&["mapfile", "-t", "arr"]));
        assert!(drain(&["mapfile", "-t"]));
        assert!(drain(&["readarray", "-t", "arr"]));
        assert!(drain(&["mapfile", "-d", "x", "arr"]));
        assert!(drain(&["mapfile", "-s", "1", "-O", "1", "arr"]));
        assert!(drain(&["mapfile", "--", "arr"]));
        // The `-n` here is -d's delimiter argument, not a bound.
        assert!(drain(&["mapfile", "-d", "-n", "arr"]));
        assert!(drain(&["x=1", "mapfile", "arr"]));
        assert!(drain(&["builtin", "mapfile", "-t", "arr"]));
        assert!(drain(&["command", "mapfile", "arr"]));
    }

    #[test]
    fn zero_bound_and_fd0_forms_drain() {
        assert!(drain(&["mapfile", "-n", "0", "arr"]));
        assert!(drain(&["mapfile", "-n0", "arr"]));
        assert!(drain(&["mapfile", "-tn", "0", "arr"]));
        assert!(drain(&["mapfile", "-u", "0", "arr"]));
        assert!(drain(&["mapfile", "-u0", "arr"]));
    }

    #[test]
    fn bounded_and_foreign_forms_decline() {
        assert!(!drain(&["mapfile", "-n", "1", "arr"]));
        assert!(!drain(&["mapfile", "-n1", "arr"]));
        assert!(!drain(&["mapfile", "-n"]));
        assert!(!drain(&["mapfile", "-C", "cb", "arr"]));
        assert!(!drain(&["mapfile", "-C", "cb", "-c", "1", "arr"]));
        assert!(!drain(&["mapfile", "-c", "1", "arr"]));
        assert!(!drain(&["mapfile", "-u", "3", "arr"]));
        assert!(!drain(&["mapfile", "-x", "arr"]));
        assert!(!drain(&["cat"]));
        assert!(!drain(&["read", "x"]));
        assert!(!drain(&["builtin", "cat"]));
        assert!(!drain(&["x=1"]));
        assert!(!drain(&[]));
    }

    #[test]
    fn function_shadow_declines() {
        let mut functions = HashMap::new();
        functions.insert(
            "mapfile".to_string(),
            std::rc::Rc::new(crate::parser::Ast {
                commands: Vec::new(),
            }),
        );
        assert!(!mapfile_drain_redirect_form(
            &words(&["mapfile", "arr"]),
            &functions
        ));
    }
}

#[cfg(test)]
mod procsub_stream_registry_tests {
    /// rubash#4598: `write_process_substitution_temp_bytes` registers
    /// every carrier in `ShellState::procsub_streams`, and nothing
    /// ever removed an entry — a long-lived shell pinned a full copy
    /// of every process substitution's bytes forever. Entries must
    /// die with their carrier files at command finish.
    #[test]
    fn procsub_stream_entries_die_with_their_carriers() {
        let mut executor = crate::executor::Executor::new();
        let status = crate::script_driver::run_source(
            &mut executor,
            "read -r line < <(printf 'hi\\n')",
            false,
        );
        assert_eq!(status, 0);
        let streams = executor.shell_state.procsub_streams.borrow();
        assert!(
            streams.is_empty(),
            "procsub_streams leaked {} entr{} past command finish: {:?}",
            streams.len(),
            if streams.len() == 1 { "y" } else { "ies" },
            streams.keys().collect::<Vec<_>>()
        );
    }

    #[test]
    fn procsub_stream_entries_die_for_materialized_text_carriers() {
        let mut executor = crate::executor::Executor::new();
        let status = crate::script_driver::run_source(
            &mut executor,
            "exec 4<<< four\ncat <(cat <&4)",
            false,
        );
        assert_eq!(status, 0);
        let streams = executor.shell_state.procsub_streams.borrow();
        assert!(
            streams.is_empty(),
            "procsub_streams leaked {} entr{} past command finish: {:?}",
            streams.len(),
            if streams.len() == 1 { "y" } else { "ies" },
            streams.keys().collect::<Vec<_>>()
        );
    }

    #[test]
    fn procsub_inproc_fastpath_predicate_and_equivalence() {
        let exec = crate::executor::Executor::new();
        assert!(exec.procsub_source_is_finite_in_process("echo hello"));
        assert!(exec.procsub_source_is_finite_in_process("  printf '%s\\n' a b "));
        assert!(exec.procsub_source_is_finite_in_process(":"));
        assert!(exec.procsub_source_is_finite_in_process("true"));
        assert!(exec.procsub_source_is_finite_in_process("false"));
        assert!(!exec.procsub_source_is_finite_in_process(""));
        assert!(!exec.procsub_source_is_finite_in_process("cat /etc/hosts"));
        assert!(!exec.procsub_source_is_finite_in_process("echo a | cat"));
        assert!(!exec.procsub_source_is_finite_in_process("echo a; exit 7"));
        assert!(!exec.procsub_source_is_finite_in_process("echo $BASHPID"));
        assert!(!exec.procsub_source_is_finite_in_process("echo $(pwd)"));
        assert!(!exec.procsub_source_is_finite_in_process("echo hi >/dev/null"));

        let pairs = [
            (
                r#"read -r x < <(echo hello); printf '%s' "$x""#,
                r#"read -r x < <(echo hello; :); printf '%s' "$x""#,
            ),
            (
                r#"mapfile -t a < <(printf 'p\nq\n'); printf '%s,%s' "${a[0]}" "${a[1]}""#,
                r#"mapfile -t a < <(printf 'p\nq\n'; :); printf '%s,%s' "${a[0]}" "${a[1]}""#,
            ),
            (
                r#"read -r x < <(false); printf 'rc=%d' "$?""#,
                r#"read -r x < <(false; :); printf 'rc=%d' "$?""#,
            ),
        ];
        for (fast_src, slow_src) in pairs {
            let mut e_fast = crate::executor::Executor::new();
            let (out_fast, rc_fast) = crate::executor::shell_options::capture_stdout(|| {
                crate::script_driver::run_source(&mut e_fast, fast_src, false)
            });
            let mut e_slow = crate::executor::Executor::new();
            let (out_slow, rc_slow) = crate::executor::shell_options::capture_stdout(|| {
                crate::script_driver::run_source(&mut e_slow, slow_src, false)
            });
            assert_eq!(rc_fast, rc_slow, "rc mismatch for {fast_src}");
            assert_eq!(out_fast, out_slow, "stdout mismatch for {fast_src}");
        }
    }
}
