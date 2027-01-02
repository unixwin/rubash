use super::*;

/// glibc's x86-64 clone trampoline runs the callback on the supplied
/// downward-growing stack and passes its return value directly to SYS_exit.
/// SIGCHLD makes this a normal waitpid child (GNU subst.c:6362, jobs.c:1131).
#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
fn clone_exit_child(status: i32) -> Option<u32> {
    extern "C" fn exit_status(arg: *mut libc::c_void) -> i32 {
        // The argument carries an integer, never a pointer to shell state.
        arg as usize as i32
    }

    // Block even glibc's reserved signals while sharing the address space.
    // Linux x86-64's kernel sigset is 64 bits (unlike libc::sigset_t).
    let mut saved = 0u64;
    let mut stack = std::mem::MaybeUninit::<[u8; 4096]>::uninit();
    // SAFETY: both mask buffers cover the kernel sigset. CLONE_VFORK
    // suspends this thread until the child releases the shared VM, so its
    // private stack storage stays live and exclusive. No signal handler,
    // allocator, destructor or shell code can run in the child.
    unsafe {
        if libc::syscall(
            libc::SYS_rt_sigprocmask,
            libc::SIG_SETMASK,
            &u64::MAX,
            &mut saved,
            size_of::<u64>(),
        ) != 0
        {
            return None;
        }
        let pid = libc::clone(
            exit_status,
            stack.as_mut_ptr().add(1).cast(),
            libc::CLONE_VM | libc::CLONE_VFORK | libc::SIGCHLD,
            status as usize as *mut libc::c_void,
        );
        libc::syscall(
            libc::SYS_rt_sigprocmask,
            libc::SIG_SETMASK,
            &saved,
            std::ptr::null_mut::<u64>(),
            size_of::<u64>(),
        );
        (pid > 0).then_some(pid as u32)
    }
}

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

    /// Whether a finite in-process `source` also provably writes less
    /// than 4096 bytes, the smallest pipe buffer the supported platforms
    /// give. GNU forks every producer (subst.c:6362 process_substitute),
    /// and a reader that stops early (builtins/mapfile.def:213) closes
    /// the pipe under it: a producer with more than the pipe holds dies
    /// of SIGPIPE, which `wait $!` reports as 141. One whose whole
    /// output fits completes whatever the reader does.
    ///
    /// Whitelist: a short literal body. No expansion can grow it, and
    /// printf directives carry no width or precision (`%%` is literal). printf repeats its format
    /// per argument, so output is at most quadratic in the source length.
    pub(in crate::executor) fn procsub_source_fits_pipe_in_process(&self, source: &str) -> bool {
        source.len() <= 128
            && !source
                .bytes()
                .any(|byte| matches!(byte, b'$' | b'{' | b'*' | b'?' | b'[' | b'~'))
            && {
                // printf.def:415-437 printf_builtin handles %% before widths.
                // Quote removal can turn an unquoted %\99999d into %99999d,
                // so require a literal conversion letter immediately after %.
                let mut bytes = source.bytes();
                while bytes.any(|b| b == b'%') {
                    if !matches!(
                        bytes.next(),
                        Some(b'%' | b's' | b'b' | b'c' | b'd' | b'i' | b'u' | b'x' | b'q')
                    ) {
                        return false;
                    }
                }
                true
            }
            && self.procsub_source_is_finite_in_process(source)
    }

    /// The streamed word form (process_substitution_child_fd_word) for a
    /// body procsub_source_fits_pipe_in_process admits: the body runs in
    /// process and its output is parked in a real pipe, so the consumer
    /// reads the same kind of descriptor a spawned producer would give
    /// it, including through `/dev/stdin` or an inherited fd 0. Under
    /// xtrace the producer stays a child, because GNU traces the command
    /// before do_redirections forks the producer.
    pub(in crate::executor) fn process_substitution_prefilled_pipe_word(
        &mut self,
        source: &str,
    ) -> Option<String> {
        if self.xtrace_enabled() || !self.procsub_source_fits_pipe_in_process(source) {
            return None;
        }
        let (reader, mut writer) = std::io::pipe().ok()?;
        let (output, _) = self.process_substitution_output_bytes_timed(source)?;
        std::io::Write::write_all(&mut writer, &output).ok()?;
        drop(writer);
        let file = crate::fd::handle_to_file(crate::fd::into_handle(reader));
        let file_fd = FileFd::from_file(file, format!("<({source})").into());
        Some(self.bind_process_substitution_pipe(file_fd))
    }

    fn bind_process_substitution_pipe(&mut self, file_fd: std::rc::Rc<FileFd>) -> String {
        let fd = self.allocate_process_substitution_word_fd();
        self.fd_table
            .open_input(fd, FdReadEndpoint::File(file_fd), true);
        self.command_scoped_procsub_input_fds.push(fd);
        format!("/dev/fd/{fd}")
    }

    /// The word form of a streamed input process substitution:
    /// `/dev/fd/N` per GNU subst.c:6362, naming the pipe read end
    /// bound by bind_process_substitution_pipe.
    pub(in crate::executor) fn process_substitution_child_fd_word(
        &mut self,
        source: &str,
        line: Option<usize>,
    ) -> Option<String> {
        self.process_substitution_child_fd_word_with_plan(source, line, None)
    }

    /// rubash#4189: the word form with the producer's entry-time
    /// spawn plan (see spawn_input_process_substitution_child).
    pub(in crate::executor) fn process_substitution_child_fd_word_with_plan(
        &mut self,
        source: &str,
        line: Option<usize>,
        spawn_plan: Option<&ProcsubSpawnPlan>,
    ) -> Option<String> {
        let file_fd =
            self.spawn_input_process_substitution_child(source, line, &[], 0, spawn_plan)?;
        Some(self.bind_process_substitution_pipe(file_fd))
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

    /// An inline input producer has finished and its placeholder is reaped
    /// synchronously. On Linux avoid copying the shell's page tables for a
    /// child whose only work is to exit. Keep the regular fork fallback,
    /// including for output substitutions whose lifetime extends past open.
    pub(in crate::executor) fn register_input_procsub_status(&mut self, status: i32) -> u32 {
        #[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
        let child = clone_exit_child(status);
        #[cfg(not(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu")))]
        let child = None;
        self.record_procsub_status(status, child)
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
        self.record_procsub_status(status, None)
    }

    fn record_procsub_status(&mut self, status: i32, child: Option<u32>) -> u32 {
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
        let child = child.or_else(|| Self::fork_procsub_placeholder(status));
        let pid = match child {
            Some(pid) => {
                self.shell_state.job_table.procsub_placeholders.insert(pid);
                pid
            }
            None => self.shell_pid.wrapping_add(0x4000_0000).wrapping_add(seq),
        };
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
#[path = "procsub_fds_tests.rs"]
mod procsub_fds_tests;
