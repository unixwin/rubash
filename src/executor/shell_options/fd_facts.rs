use super::*;

impl Executor {
    /// niubash#529: fd 0's `test -t` verdict (GNU test.c isatty). The
    /// inherited-process-stdin endpoint names the process stdin only while
    /// no virtual input buffer is bound: a pipeline element or redirected
    /// body reads FUNCTION_STDIN — pipe content in GNU terms
    /// (execute_cmd.c execute_pipeline binds the pipe to fd 0) — never the
    /// terminal, whatever the process stdin happens to be.
    // pub(in crate::executor): the jobs refresh (job_builtins.rs)
    // also consults it — job control live on a terminal is one of
    // GNU's state-publication events (rubash#1612).
    pub(in crate::executor) fn stdin_source_is_terminal(&self) -> bool {
        if self.shell_state.env_vars.contains_key(FUNCTION_STDIN) {
            return false;
        }
        crate::fd::is_console_handle(crate::fd::process_std_handle(0))
    }

    /// niubash#529: fd 1's `test -t` verdict. The Stdout endpoint resolves
    /// to the active capture while one is installed — the command
    /// substitution pipe (subst.c:7143 command_substitute: the child's
    /// stdout is the capture pipe, never the caller's fd 1) or a pipeline
    /// stage's staging buffer — and to the process stdout only when no
    /// capture owns it. Judging it by the process stdout answers Y inside
    /// `$( [ -t 1 ] )` on a terminal, where GNU answers N.
    fn stdout_sink_is_terminal(&self) -> bool {
        if self.stdout_capture.is_some() || stdout_capture_active() {
            return false;
        }
        crate::fd::is_console_handle(crate::fd::process_std_handle(1))
    }

    /// GNU test.c: `-t fd` answers isatty(fd) — whether the descriptor's
    /// current target is a terminal. The builtin only receives env_vars,
    /// so mirror the fd table plus the command's own (not yet bound)
    /// redirects into __RUBASH_FD_TERMINAL_<fd> right before it runs.
    /// Rewritten fresh each call so a stale mark can never outlive the
    /// binding it described.
    pub(in crate::executor) fn sync_fd_terminal_marks(&mut self, cmd: Option<&CommandNode>) {
        self.shell_state
            .env_vars
            .retain(|key, _| !key.starts_with(FD_TERMINAL_PREFIX));
        let mut marks: BTreeMap<u32, bool> = BTreeMap::new();
        for (fd, entry) in &self.fd_table.entries {
            if entry.closed {
                continue;
            }
            let read_tty = match &entry.read {
                Some(FdReadEndpoint::File(file)) => crate::fd::is_console_handle(file.handle),
                Some(FdReadEndpoint::InheritedProcessStdin) => self.stdin_source_is_terminal(),
                _ => false,
            };
            let write_tty = match &entry.write {
                Some(FdWriteEndpoint::File(file)) => crate::fd::is_console_handle(file.handle),
                Some(FdWriteEndpoint::Stdout) => self.stdout_sink_is_terminal(),
                Some(FdWriteEndpoint::Stderr) => {
                    crate::fd::is_console_handle(crate::fd::process_std_handle(2))
                }
                _ => false,
            };
            marks.insert(*fd, read_tty || write_tty);
        }
        if let Some(cmd) = cmd {
            // do_redirections would leave the dup'd target live while the
            // builtin runs; the virtual-stdin model never bound it, so
            // judge the redirect's effective endpoint directly.
            if let Some(redirect) = &cmd.redirect_in {
                let fd = redirect.fd.unwrap_or(0);
                let target = self.expand_redirect_target(redirect);
                if is_closed_redirect_target(&target) {
                    marks.insert(fd, false);
                } else if let Some(tty) = self.redirect_target_is_terminal(&target) {
                    marks.insert(fd, tty);
                }
            }
            for redirect in [
                &cmd.redirect_out,
                &cmd.append,
                &cmd.redirect_err,
                &cmd.redirect_err_append,
            ]
            .into_iter()
            .flatten()
            {
                let fd = redirect.fd.unwrap_or(1);
                let target = self.expand_redirect_target(redirect);
                if let Some(tty) = self.redirect_target_is_terminal(&target) {
                    marks.insert(fd, tty);
                }
            }
        }
        for (fd, tty) in marks {
            self.shell_state
                .env_vars
                .insert(fd_terminal_key(fd), if tty { "1" } else { "0" }.to_string());
        }
    }

    /// GNU test.c: a `/dev/fd/N` operand names the shell's OWN descriptor
    /// N (via the magic symlink). Process-substitution and coproc
    /// descriptors are virtual in this executor — stat() on the path
    /// would interrogate the host process's unrelated fd N — so mirror
    /// the pipe-like endpoints into __RUBASH_FD_PIPE_<fd> right before
    /// `test`/`[` runs (rubash#1467; the verdict matrix lives in
    /// builtins/test.rs fd_pipe_test, shared with the [[ ]] path).
    /// Rewritten fresh each call, like the terminal marks.
    pub(in crate::executor) fn sync_fd_pipe_marks(&mut self) {
        self.shell_state
            .env_vars
            .retain(|key, _| !key.starts_with(FD_PIPE_PREFIX));
        // rubash#2042: the file-backed marks answer the same lifecycle
        // (rewritten fresh each call), so they retire with the pipes.
        self.shell_state
            .env_vars
            .retain(|key, _| !key.starts_with(crate::executor::types::FD_FILE_PREFIX));
        for (fd, entry) in &self.fd_table.entries {
            if entry.closed {
                continue;
            }
            let read_pipe = matches!(
                entry.read,
                Some(
                    FdReadEndpoint::ProcessSubstitution(_)
                        | FdReadEndpoint::Text(_)
                        | FdReadEndpoint::CoprocStdout { .. }
                )
            ) || matches!(
                &entry.read,
                Some(FdReadEndpoint::File(file))
                    if crate::fd::is_pipe_handle(file.handle)
            );
            // A File endpoint can also back the slot with a real OS pipe
            // (`exec N< <(...)` stores the spawned child's pipe reader
            // as a File) — classify by the handle, not the variant, so
            // regular files stay unmarked (rubash#1467).
            let write_pipe = matches!(
                entry.write,
                Some(
                    FdWriteEndpoint::ProcessSubstitution { .. }
                        | FdWriteEndpoint::CoprocStdin { .. }
                )
            ) || matches!(
                &entry.write,
                Some(FdWriteEndpoint::File(file))
                    if crate::fd::is_pipe_handle(file.handle)
            );
            if read_pipe || write_pipe {
                self.shell_state
                    .env_vars
                    .insert(format!("{FD_PIPE_PREFIX}{fd}"), "1".to_string());
            }
            // rubash#2042: a file-backed descriptor carries the file
            // mark for the `test -r /proc/<pid>/fd/N` face. GNU's
            // sh_eaccess (test.c:553 -> lib/sh/eaccess.c:194) answers
            // -r TRUE for every live fd magic link regardless of the
            // fd's open mode — the class question is liveness, not
            // open mode (uid-1 procfs measurement recorded on
            // FD_FILE_PREFIX). Pipes and virtual endpoints stay on the
            // pipe mark only; a closed fd carries neither, so the
            // operand falls through to the filesystem face and fails
            // like the dangling magic link (ENOENT).
            let read_file = matches!(
                &entry.read,
                Some(FdReadEndpoint::File(file))
                    if !crate::fd::is_pipe_handle(file.handle)
            );
            let write_file = matches!(
                &entry.write,
                Some(FdWriteEndpoint::File(file))
                    if !crate::fd::is_pipe_handle(file.handle)
            );
            if read_file || write_file {
                self.shell_state.env_vars.insert(
                    format!("{}{fd}", crate::executor::types::FD_FILE_PREFIX),
                    "1".to_string(),
                );
            }
        }
    }

    /// rubash#1902: GNU's `/dev/stdin`, `/dev/stdout`, `/dev/stderr` and
    /// `/dev/fd/N` faces answer the fd FACT, never a name constant —
    /// sh_eaccess routes path_is_devfd operands (eaccess.c:63-77) through
    /// sh_stataccess (eaccess.c:116), whose sh_stat (eaccess.c:80) stats
    /// the currently bound descriptor and checks the mode bits of what it
    /// found: fd 0 bound to a writable file makes `test -w /dev/stdin`
    /// true, a 444 file makes it false. The builtin only receives
    /// env_vars, so mirror the fd table right before test/[[ runs —
    /// same channel as the terminal and pipe marks:
    /// - a File-bound fd carries its target path in __RUBASH_FD_TARGET_<fd>
    ///   and every file predicate answers from the referent (the procfs
    ///   symlink semantics);
    /// - every other open fd carries its device class and mode bits in
    ///   __RUBASH_FD_ACCESS_<fd>;
    /// - an entry the shell closed carries an empty value (the
    ///   /proc/self/fd/N ENOENT face). An fd with no entry at all was
    ///   never opened, where the marks are simply not consulted.
    ///   Rewritten fresh each call, like the other marks.
    ///   rubash#2132: the fd-alias fact of one of the process's own
    ///   stdio handles, classified by the handle itself — GNU's
    ///   sh_stataccess stats the descriptor the process actually holds
    ///   (eaccess.c:116), so an inherited /dev/null is a character
    ///   device, an inherited regular file answers from its referent,
    ///   and only a real pipe is a pipe. The judgments reuse the fd
    ///   layer's handle probes (console / pipe / socket / disk-file
    ///   path); on unix the char-device and directory faces resolve
    ///   through /proc/self/fd, and anything unclassifiable keeps the
    ///   historical pipe default (the common harness ambient).
    fn process_stdio_fact(&self, fd: u32) -> FdFactMark {
        let handle = crate::fd::process_std_handle(fd);
        if crate::fd::is_console_handle(handle) {
            return FdFactMark::Access("crw".to_string());
        }
        if crate::fd::is_pipe_handle(handle) {
            return FdFactMark::Access("prw".to_string());
        }
        if crate::fd::is_socket_handle(handle) {
            return FdFactMark::Access("srw".to_string());
        }
        if let Some(path) = crate::fd::disk_file_path(handle) {
            return FdFactMark::Target(path.to_string_lossy().into_owned());
        }
        #[cfg(unix)]
        {
            if crate::fd::is_char_device_handle(handle) {
                // /dev/null and kin carry the null-class inode
                // (crw-rw-rw-); any other char device answers with
                // the console class's mode shape.
                if let Ok(link) = std::fs::read_link(format!("/proc/self/fd/{fd}")) {
                    let name = link
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    if matches!(name.as_str(), "null" | "zero" | "full") {
                        return FdFactMark::Access("nrw".to_string());
                    }
                }
                return FdFactMark::Access("crw".to_string());
            }
            // A directory handed to the process: the referent path
            // answers, exactly like an opened directory bind.
            if let Ok(link) = std::fs::read_link(format!("/proc/self/fd/{fd}")) {
                if link.is_dir() {
                    return FdFactMark::Target(link.to_string_lossy().into_owned());
                }
            }
        }
        #[cfg(windows)]
        {
            if crate::fd::is_char_device_handle(handle) {
                // FILE_TYPE_CHAR beyond the console: the null-class
                // devices (NUL and kin) — a Windows directory handle
                // reports FILE_TYPE_DISK and took the target branch
                // above via GetFinalPathNameByHandleW.
                return FdFactMark::Access("nrw".to_string());
            }
        }
        FdFactMark::Access("prw".to_string())
    }

    pub(in crate::executor) fn sync_fd_alias_facts(&mut self, cmd: Option<&CommandNode>) {
        let redirects = cmd.map(|command| command.redirects.as_slice());
        self.sync_fd_alias_facts_scoped(cmd, redirects);
    }

    /// The sync above, with the evaluating command's redirection list
    /// supplied separately from the command node: `[[ ]]` binds only
    /// its fds 1/2 and evaluates through no CommandNode, so its caller
    /// stashes the list on the executor (rubash#2131). The list drives
    /// the own-redirect overlay at the end: a command's own
    /// redirections are applied by GNU before its builtin runs
    /// (execute_cmd.c + redir.c do_redirections precede the builtin
    /// call), but rubash's builtin paths stage their payloads without
    /// binding fd-table entries, so without the overlay the sync
    /// answers every self-redirected descriptor from the binding the
    /// command superseded.
    pub(in crate::executor) fn sync_fd_alias_facts_scoped(
        &mut self,
        cmd: Option<&CommandNode>,
        redirects: Option<&[crate::parser::Redirect]>,
    ) {
        self.shell_state.env_vars.retain(|key, _| {
            !key.starts_with(FD_TARGET_PREFIX)
                && !key.starts_with(FD_ACCESS_PREFIX)
                && !key.starts_with(FD_STAT_PREFIX)
        });
        for (fd, entry) in &self.fd_table.entries {
            if entry.closed {
                self.shell_state
                    .env_vars
                    .insert(format!("{FD_ACCESS_PREFIX}{fd}"), String::new());
                continue;
            }
            // Streaming pipeline tail (rubash#761): the consumer pipe is
            // the stage's descriptor 0 — GNU dup2's it on (execute_cmd.c),
            // and its fifo mode carries owner r+w. The fd table still
            // holds whatever `exec` bound earlier, so it must not answer
            // here; a stage command with its own `< file` re-dup2's first
            // (redir.c) and the table entry IS the truth again.
            if *fd == 0
                && self.pipeline_stdin_stream.is_some()
                && cmd
                    .and_then(|command| command.redirect_in.as_ref())
                    .is_none()
            {
                self.shell_state
                    .env_vars
                    .insert(format!("{FD_ACCESS_PREFIX}{fd}"), "prw".to_string());
                continue;
            }
            // The read endpoint wins when both ends are bound: GNU stats
            // one inode (a `<>` pair shares it), and the read side is the
            // one the stdio spellings name first.
            let mut class = 'f';
            let mut can_r = false;
            let mut can_w = false;

            let mut target: Option<String> = None;
            // A DOS device binding (NUL for /dev/null, CONIN$ for a
            // console stdin) has no stat-able path — the bind may store
            // the device name cwd-joined (a `< /dev/null` File endpoint
            // records `<cwd>\NUL`), so judge the FILE NAME and emit the
            // device class instead of a target the evaluator cannot
            // resolve (metadata() fails on it while open() succeeds
            // through the kernel's NUL magic — the two faces disagreed,
            // which is exactly what the marks must not do).
            let dos_device_class = |path: &std::path::Path| -> Option<char> {
                let name = path.file_name()?;
                if !crate::fd::is_dos_device_path(std::path::Path::new(name)) {
                    return None;
                }
                let upper = name.to_string_lossy().to_ascii_uppercase();
                if matches!(upper.as_str(), "CON" | "CONIN$" | "CONOUT$") {
                    Some('c')
                } else {
                    Some('n')
                }
            };
            // rubash#1902: a File endpoint whose stored path is the
            // `<(source)` carrier spelling is a process-substitution
            // pipe reader by construction —
            // spawn_input_process_substitution_child is the spelling's
            // only producer and its handle is the spawned body's pipe
            // (the same judgment initial_pipeline_input documents for
            // its stage-0 alias fold). The spelling is transport, not
            // a filesystem path: it must never become the fd target
            // (the evaluator would re-enter on it as a path and every
            // predicate would fail). The handle check is the ground
            // truth that the endpoint really is that pipe; a real path
            // (a named fifo included) keeps the target treatment.
            let procsub_pipe = |path: &std::path::Path, handle: crate::fd::HANDLE| -> bool {
                let spelling = path.to_string_lossy();
                crate::fd::is_pipe_handle(handle)
                    && spelling.starts_with("<(")
                    && spelling.ends_with(')')
            };
            match &entry.read {
                Some(FdReadEndpoint::File(file)) => {
                    if let Some(device) = dos_device_class(&file.path) {
                        class = device;
                        can_r = true;
                        can_w = true;
                    } else if procsub_pipe(&file.path, file.handle) {
                        class = 'p';
                        can_r = true;
                        can_w = true;
                    } else if !file.path.as_os_str().is_empty() {
                        target = Some(file.path.to_string_lossy().into_owned());
                    } else if crate::fd::is_pipe_handle(file.handle) {
                        class = 'p';
                        can_r = true;
                        can_w = true;
                    } else {
                        class = 'f';
                        can_r = true;
                    }
                }
                // rubash#2132: the inherited stdin is whatever the
                // parent handed the process — a console, a pipe, a
                // regular file, /dev/null, a directory, a socket —
                // and GNU's fstat answers from THAT inode. Classify
                // the real handle; the old console-or-pipe default
                // called a /dev/null stdin a pipe.
                Some(FdReadEndpoint::InheritedProcessStdin) => match self.process_stdio_fact(0) {
                    FdFactMark::Target(path) => {
                        target = Some(path);
                    }
                    FdFactMark::Access(mark) => {
                        let (fact_class, fact_r, fact_w) = access_mark_parts(&mark);
                        class = fact_class;
                        can_r = fact_r;
                        can_w = fact_w;
                    }
                    _ => {
                        class = 'p';
                        can_r = true;
                        can_w = true;
                    }
                },
                // TextInput pipes (text feeds, process substitution,
                // coproc stdout): fifo prw-r--r--.
                Some(
                    FdReadEndpoint::Text(_)
                    | FdReadEndpoint::ProcessSubstitution(_)
                    | FdReadEndpoint::CoprocStdout { .. },
                ) => {
                    class = 'p';
                    can_r = true;
                    can_w = true;
                }
                // The synthetic /proc/self/cwd bind (rubash#1937): GNU
                // opened the directory O_RDONLY — mode 755.
                Some(FdReadEndpoint::Directory) => {
                    class = 'd';
                    can_r = true;
                    can_w = true;
                }
                None => {}
            }
            match &entry.write {
                Some(FdWriteEndpoint::File(file)) => {
                    if target.is_none() {
                        if let Some(device) = dos_device_class(&file.path) {
                            class = device;
                            can_r = true;
                            can_w = true;
                        } else if procsub_pipe(&file.path, file.handle) {
                            class = 'p';
                            can_w = true;
                        } else if !file.path.as_os_str().is_empty() {
                            target = Some(file.path.to_string_lossy().into_owned());
                        } else if crate::fd::is_pipe_handle(file.handle) {
                            class = 'p';
                            can_w = true;
                        } else {
                            can_w = true;
                        }
                    }
                }
                Some(FdWriteEndpoint::Stdout) => {
                    // rubash#2132: same coarse default as the stdin
                    // arm — a non-terminal sink was called a pipe even
                    // when the process's stdout is a regular file.
                    // A live capture sink IS a pipe in GNU (the
                    // substitution child's fd 1); anything else is the
                    // process's own stdout handle, classified by it.
                    if self.stdout_capture.is_some() || stdout_capture_active() {
                        if class == 'f' {
                            class = 'p';
                        }
                    } else if entry.read.is_none() {
                        match self.process_stdio_fact(1) {
                            FdFactMark::Target(path) => {
                                if target.is_none() {
                                    target = Some(path);
                                }
                            }
                            FdFactMark::Access(mark) => {
                                let (fact_class, fact_r, _) = access_mark_parts(&mark);
                                class = fact_class;
                                can_r = fact_r;
                            }
                            _ => {}
                        }
                    } else if self.stdout_sink_is_terminal() {
                        class = 'c';
                    } else if class == 'f' {
                        class = 'p';
                    }
                    can_w = true;
                }
                Some(FdWriteEndpoint::Stderr) => {
                    // rubash#2132: the process's stderr handle,
                    // classified like the other ambient stdio ends
                    // (the console probe it replaces is the helper's
                    // first judgment already).
                    if entry.read.is_none() {
                        match self.process_stdio_fact(2) {
                            FdFactMark::Target(path) => {
                                if target.is_none() {
                                    target = Some(path);
                                }
                            }
                            FdFactMark::Access(mark) => {
                                let (fact_class, fact_r, _) = access_mark_parts(&mark);
                                class = fact_class;
                                can_r = fact_r;
                            }
                            _ => {}
                        }
                    } else if crate::fd::is_console_handle(crate::fd::process_std_handle(2)) {
                        class = 'c';
                    } else if class == 'f' {
                        class = 'p';
                    }
                    can_w = true;
                }
                Some(
                    FdWriteEndpoint::CoprocStdin { .. }
                    | FdWriteEndpoint::ProcessSubstitution { .. }
                    // rubash#2385: a complementary channel end is a
                    // pipe write end — class 'p', writable.
                    | FdWriteEndpoint::PipeChannel(_),
                ) => {
                    class = 'p';
                    can_w = true;
                }
                // rubash#1898: the bind is symbolic but the underlying
                // inode is the null device, crw-rw-rw-.
                Some(FdWriteEndpoint::FullDevice) => {
                    class = 'n';
                    can_r = true;
                    can_w = true;
                }
                // rubash#2042 (master face met at the #2088 takeover
                // merge): the bind is symbolic but the underlying inode
                // is a 0644-class synthetic /proc regular file — writes
                // fail EINVAL, but the fd's facts are the file's: the
                // generic-file class, readable by inode mode (the same
                // measurement FD_FILE_PREFIX carries). A class the read
                // side already settled (a <> pair shares one inode)
                // stands; only the default class gains the read bit.
                Some(FdWriteEndpoint::ProcContentWrite) => {
                    if class == 'f' {
                        can_r = true;
                    }
                    can_w = true;
                }
                None => {}
            }
            // rubash#3432 (unix): the kernel handle behind this entry,
            // when it has one — the identity/mtime source for the STAT
            // mark, minted beside the TARGET/ACCESS fact so both arms
            // carry it. The read endpoint wins: a `<>` pair shares one
            // inode. A File endpoint's handle is the bound file/pipe
            // itself (a procsub pipe included); CoprocStdout's is the
            // coproc pipe; the inherited-stdin handle is the process's
            // fd 0, and Stdout/Stderr are the process's fds 1/2. Text/
            // ProcessSubstitution snapshots, the synthetic Directory
            // bind, and symbolic write endpoints (FullDevice,
            // ProcContentWrite, PipeChannel) carry no kernel handle of
            // the referent — those keep the literal-stat fallback.
            #[cfg_attr(not(unix), allow(unused_variables))]
            let stat_handle: Option<crate::fd::HANDLE> = match &entry.read {
                Some(FdReadEndpoint::File(file)) => Some(file.handle),
                Some(FdReadEndpoint::CoprocStdout { fd, .. }) => Some(fd.handle),
                Some(FdReadEndpoint::InheritedProcessStdin) => {
                    Some(crate::fd::process_std_handle(0))
                }
                _ => match &entry.write {
                    Some(FdWriteEndpoint::File(file)) => Some(file.handle),
                    Some(FdWriteEndpoint::CoprocStdin { fd, .. }) => Some(fd.handle),
                    Some(FdWriteEndpoint::Stdout) => Some(crate::fd::process_std_handle(1)),
                    Some(FdWriteEndpoint::Stderr) => Some(crate::fd::process_std_handle(2)),
                    _ => None,
                },
            };
            #[cfg_attr(not(unix), allow(unused_variables))]
            let is_procsub_pipe = matches!(
                &entry.read,
                Some(FdReadEndpoint::File(file)) if procsub_pipe(&file.path, file.handle)
            ) || matches!(
                &entry.write,
                Some(FdWriteEndpoint::File(file)) if procsub_pipe(&file.path, file.handle)
            );
            #[cfg(unix)]
            if let Some(handle) = stat_handle {
                if let Some((dev, ino, sec, nsec)) = crate::fd::fd_stat_parts(handle) {
                    // rubash#4103: GNU's fork-based process_substitute
                    // creates consecutive procsub pipes within the same
                    // coarse kernel jiffy, giving them identical mtimes
                    // within the same second. Rubash spawns an external
                    // child per procsub, which crosses jiffy ticks and
                    // creates sub-second nsec differences. Truncate
                    // procsub pipe mtime to whole-second granularity so
                    // same-second procsub pipes compare equal under
                    // `-nt`/`-ot`.
                    let nsec = if is_procsub_pipe { 0 } else { nsec };
                    self.shell_state.env_vars.insert(
                        format!("{FD_STAT_PREFIX}{fd}"),
                        format!("{dev} {ino} {sec} {nsec}"),
                    );
                }
            } else if let Some(FdReadEndpoint::ProcessSubstitution(rc) | FdReadEndpoint::Text(rc)) =
                &entry.read
            {
                let ptr = std::rc::Rc::as_ptr(rc) as usize as u64;
                self.shell_state
                    .env_vars
                    .insert(format!("{FD_STAT_PREFIX}{fd}"), format!("0 {ptr} 0 0"));
            }
            if let Some(target) = target {
                self.shell_state
                    .env_vars
                    .insert(format!("{FD_TARGET_PREFIX}{fd}"), target);
                continue;
            }
            let can_x = class == 'd';
            let mut value = String::new();
            value.push(class);
            if can_r {
                value.push('r');
            }
            if can_w {
                value.push('w');
            }
            if can_x {
                value.push('x');
            }
            self.shell_state
                .env_vars
                .insert(format!("{FD_ACCESS_PREFIX}{fd}"), value);
        }
        // rubash#2131: two binding shapes install no fd-table row for
        // the loop above to classify. A staged FUNCTION_STDIN mirror
        // (a compound's text-channel rebind) recorded its source's
        // fact in FD0_MIRROR_FACT beside the mirror; state it over
        // the ambient entry it superseded. And the evaluating
        // command's own redirections — applied by GNU before the
        // builtin runs, staged as payloads here without binding —
        // state each redirected descriptor's fact from its winning
        // redirect, over everything above.
        self.apply_fd0_mirror_fact();
        if let Some(redirects) = redirects {
            self.apply_own_redirect_facts(redirects);
        }
        // rubash#1902 (stage face): a pipeline stage whose fd 0 is the
        // staged FUNCTION_STDIN mirror has NO fd-table row — the stage
        // funnels clear the slot so the mirror governs the stage's
        // reads — so the loop above wrote no fd-0 mark and the
        // evaluator would fall through to the shell's own descriptors.
        // The stage entry recorded the binding in FD0_STAGE_PIPE
        // (execute_pipeline_stage / execute_lastpipe_stage, beside the
        // mirror it stands for); turn it into the fd-0 access mark
        // here, in the same `prw` vocabulary as the
        // pipeline_stdin_stream special case above. Two guards, both
        // GNU's ordering (execute_cmd.c:2620 do_piping first, then the
        // element's own do_redirections): an fd-table entry that DID
        // speak for fd 0 (a binding installed inside the stage) wins
        // over the pipe, and a command carrying a descriptor-class
        // fd-0 redirect winner keeps that face's current treatment —
        // its binding is the redirect machinery's to state. Text-class
        // winners (heredoc / here-string) are pipes in GNU and keep
        // the mark.
        let fd0_marked = self
            .shell_state
            .env_vars
            .contains_key(&format!("{FD_TARGET_PREFIX}0"))
            || self
                .shell_state
                .env_vars
                .contains_key(&format!("{FD_ACCESS_PREFIX}0"));
        if !fd0_marked
            && self
                .shell_state
                .env_vars
                .get(FD0_STAGE_PIPE)
                .map(String::as_str)
                == Some("1")
            && !matches!(
                cmd.and_then(fd0_stdin_redirect_winner),
                Some(
                    crate::parser::RedirectKind::Input
                        | crate::parser::RedirectKind::DuplicateInput
                        | crate::parser::RedirectKind::ReadWrite
                        | crate::parser::RedirectKind::CloseInput
                )
            )
        {
            self.shell_state
                .env_vars
                .insert(format!("{FD_ACCESS_PREFIX}0"), "prw".to_string());
        }
    }

    /// Write one descriptor's fd-alias fact in the sync's mark
    /// vocabulary, superseding whatever mark the descriptor carried:
    /// a target mark and an access mark never coexist (the entries
    /// loop's own shape), and `Closed` is the empty-access tombstone.
    /// `DupOf` copies the source descriptor's marks as they stand at
    /// this point in the sync — GNU's dup2 hands over the source's
    /// open file description (redir.c r_duplicating_input/output) —
    /// and an unmarked source answers as closed.
    fn apply_fd_fact_mark(&mut self, fd: u32, mark: &FdFactMark) {
        self.shell_state
            .env_vars
            .remove(&format!("{FD_TARGET_PREFIX}{fd}"));
        self.shell_state
            .env_vars
            .remove(&format!("{FD_ACCESS_PREFIX}{fd}"));
        // rubash#3432: an overlay supersedes the entry's fact, so a
        // stale STAT mark must not survive it — the Target arm's
        // path fallback re-stats the new referent, and the Access/
        // Closed arms fall back to the literal path. Only DupOf
        // carries the source's STAT forward (below).
        self.shell_state
            .env_vars
            .remove(&format!("{FD_STAT_PREFIX}{fd}"));
        match mark {
            FdFactMark::Target(target) => {
                self.shell_state
                    .env_vars
                    .insert(format!("{FD_TARGET_PREFIX}{fd}"), target.clone());
            }
            FdFactMark::Access(access) => {
                self.shell_state
                    .env_vars
                    .insert(format!("{FD_ACCESS_PREFIX}{fd}"), access.clone());
            }
            FdFactMark::Closed => {
                self.shell_state
                    .env_vars
                    .insert(format!("{FD_ACCESS_PREFIX}{fd}"), String::new());
            }
            FdFactMark::DupOf(source) => {
                if *source == fd {
                    return;
                }
                // rubash#3432: a dup shares the source's open file
                // description (redir.c r_duplicating_input/output), so
                // its fstat identity/mtime travels with it.
                if let Some(stat) = self
                    .shell_state
                    .env_vars
                    .get(&format!("{FD_STAT_PREFIX}{source}"))
                    .cloned()
                {
                    self.shell_state
                        .env_vars
                        .insert(format!("{FD_STAT_PREFIX}{fd}"), stat);
                }
                let source_target = self
                    .shell_state
                    .env_vars
                    .get(&format!("{FD_TARGET_PREFIX}{source}"))
                    .cloned();
                let source_access = self
                    .shell_state
                    .env_vars
                    .get(&format!("{FD_ACCESS_PREFIX}{source}"))
                    .cloned();
                match (source_target, source_access) {
                    (Some(target), _) => {
                        self.shell_state
                            .env_vars
                            .insert(format!("{FD_TARGET_PREFIX}{fd}"), target);
                    }
                    (None, Some(access)) => {
                        self.shell_state
                            .env_vars
                            .insert(format!("{FD_ACCESS_PREFIX}{fd}"), access);
                    }
                    (None, None) => {
                        self.shell_state
                            .env_vars
                            .insert(format!("{FD_ACCESS_PREFIX}{fd}"), String::new());
                    }
                }
            }
            FdFactMark::Unchanged => {}
        }
    }

    /// The fd-alias fact one redirect will have installed once GNU's
    /// do_redirections applies it (redir.c:767-955
    /// do_redirection_internal), judged from the redirect itself with
    /// the same target constructions the bind paths use, so a stated
    /// fact can never disagree with the binding it describes
    /// (rubash#2131). Returns the (descriptor, fact) pairs the
    /// redirect speaks for — two for the `&>` family, whose single
    /// open file description lands on both stdio descriptors
    /// (redir.c:832-838 r_err_and_out).
    fn fd_fact_mark_for_redirect(
        &self,
        redirect: &crate::parser::Redirect,
    ) -> Vec<(u32, FdFactMark)> {
        use crate::parser::RedirectKind;
        let input_side = redirect.is_input_side();
        let fd = redirect.fd.unwrap_or(if input_side { 0 } else { 1 });
        let target = self.expand_redirect_target(redirect);
        let closed = is_closed_redirect_target(&target);
        let mark = match redirect.kind {
            RedirectKind::Unknown => return Vec::new(),
            RedirectKind::CloseInput | RedirectKind::CloseOutput => FdFactMark::Closed,
            RedirectKind::HereDoc | RedirectKind::HereString => {
                // GNU feeds both from a pipe (or a temp file with the
                // pipe's predicates); the binds state `prw` for them.
                FdFactMark::Access("prw".to_string())
            }
            RedirectKind::DuplicateInput => {
                if closed {
                    FdFactMark::Closed
                } else if let Some((source, _)) =
                    super::execution_misc::redirect_target_fd_and_move(&target)
                {
                    FdFactMark::DupOf(source)
                } else if let Some(source) = dev_stdio_redirect_fd(&target) {
                    FdFactMark::DupOf(source)
                } else {
                    FdFactMark::Unchanged
                }
            }
            RedirectKind::DuplicateOutput => {
                if closed {
                    FdFactMark::Closed
                } else if let Some((source, _)) =
                    super::execution_misc::redirect_target_fd_and_move(&target)
                {
                    FdFactMark::DupOf(source)
                } else if let Some(source) = dev_stdio_redirect_fd(&target) {
                    FdFactMark::DupOf(source)
                } else if target.starts_with('&') {
                    FdFactMark::Unchanged
                } else {
                    // `>&word` over a file word is r_err_and_out: the
                    // target is opened, not duplicated.
                    self.fd_fact_mark_for_file_target(&target, false)
                }
            }
            RedirectKind::Input | RedirectKind::ReadWrite => {
                if closed {
                    FdFactMark::Closed
                } else if let Some(source) = dev_stdio_redirect_fd(&target) {
                    FdFactMark::DupOf(source)
                } else {
                    self.fd_fact_mark_for_file_target(&target, true)
                }
            }
            RedirectKind::Output
            | RedirectKind::Append
            | RedirectKind::ClobberOutput
            | RedirectKind::CombinedOutput
            | RedirectKind::CombinedAppend => {
                if closed {
                    FdFactMark::Closed
                } else if let Some(source) = dev_stdio_redirect_fd(&target) {
                    FdFactMark::DupOf(source)
                } else {
                    self.fd_fact_mark_for_file_target(&target, false)
                }
            }
        };
        if matches!(
            redirect.kind,
            RedirectKind::CombinedOutput | RedirectKind::CombinedAppend
        ) && redirect.fd.is_none()
        {
            return vec![(1, mark.clone()), (2, mark)];
        }
        if redirect.kind == RedirectKind::DuplicateOutput
            && redirect.fd.is_none()
            && matches!(mark, FdFactMark::Target(_) | FdFactMark::Access(_))
        {
            // `>&file` with the redirector defaulted: fd 1 takes the
            // open, then fd 2 duplicates it (2>&1 follows the open).
            return vec![(1, mark), (2, FdFactMark::DupOf(1))];
        }
        vec![(fd, mark)]
    }

    /// The fact for a redirect target that names something to OPEN
    /// (never a dup word — the caller resolved those): the device and
    /// synthetic classes the binds themselves special-case, answered
    /// in the same marks, and otherwise the referent path — exactly
    /// what a FileFd bind stores as its endpoint path, which the
    /// evaluator stats (the procfs-symlink semantics).
    fn fd_fact_mark_for_file_target(&self, target: &str, input: bool) -> FdFactMark {
        if is_null_device(target)
            || crate::special_paths::is_zero_device(target)
            || crate::special_paths::is_full_device(target)
            || crate::special_paths::is_random_device(target)
        {
            // /dev/null classifies as a char device (crw-rw-rw-) on
            // every platform; the binds answer zero/full — and the
            // entropy devices (niubash#758) — with the same 'n' inode
            // (the DOS-device judgment, the symbolic FullDevice
            // endpoint, rubash#1898).
            return FdFactMark::Access("nrw".to_string());
        }
        if crate::special_paths::is_net_redirect_target(target) {
            // A connected socket has no class letter in the mark
            // vocabulary; leave the binding's own statement (the
            // #2124 bind's endpoint classification) standing.
            return FdFactMark::Unchanged;
        }
        if input && target.starts_with("<(") {
            return FdFactMark::Access("prw".to_string());
        }
        if !input && target.starts_with(">(") {
            return FdFactMark::Access("pw".to_string());
        }
        if crate::special_paths::synthetic_proc_content(target).is_some()
            || crate::special_paths::is_synthetic_link_path(target)
        {
            // The evaluator answers the spelling from the registry's
            // own facts — the same truth the classified bind serves.
            return FdFactMark::Target(target.to_string());
        }
        let native = if input {
            self.session_path(super::path::windows_operand_file_path(
                shell_path_to_windows(target, &self.shell_state.env_vars),
                &self.shell_state.env_vars,
            ))
        } else {
            self.session_path(crate::executor::path::shell_path_to_windows_for_write(
                target,
                &self.shell_state.env_vars,
            ))
        };
        FdFactMark::Target(native.to_string_lossy().into_owned())
    }

    /// rubash#2131: state each descriptor the evaluating command
    /// redirected from its winning redirect. GNU applies a command's
    /// redirections left to right before the builtin runs, the LAST
    /// redirect naming a descriptor being its binding for the
    /// command's duration; the marks are applied in list order so a
    /// dup copies the fact of the source's own winning redirect, not
    /// its superseded binding.
    fn apply_own_redirect_facts(&mut self, redirects: &[crate::parser::Redirect]) {
        let mut yields: Vec<(u32, FdFactMark)> = Vec::new();
        let mut last_yield: std::collections::HashMap<u32, usize> =
            std::collections::HashMap::new();
        for redirect in redirects {
            if redirect.fd_var.is_some() {
                // A {var} redirect binds whichever descriptor the
                // variable names at runtime; it speaks for no fixed
                // descriptor here.
                continue;
            }
            for (fd, mark) in self.fd_fact_mark_for_redirect(redirect) {
                last_yield.insert(fd, yields.len());
                yields.push((fd, mark));
            }
        }
        for (index, (fd, mark)) in yields.iter().enumerate() {
            if last_yield.get(fd) == Some(&index) {
                self.apply_fd_fact_mark(*fd, mark);
            }
        }
    }

    /// rubash#2131: while a staged FUNCTION_STDIN mirror governs
    /// fd 0, the mirror's source — not the ambient binding it
    /// superseded — is fd 0's fact; the staging site recorded that
    /// fact in FD0_MIRROR_FACT and its guard restores the key with
    /// the mirror, so the key's presence is the scope signal. Two
    /// bindings outrank it: a pipeline stage's own pipe
    /// (FD0_STAGE_PIPE — the stage funnel owns fd 0 then, and the
    /// post-pass below states its mark) and an entry that genuinely
    /// replaced the mirror's channel — the mirror only ever
    /// supersedes the ambient inherited entry or an absent slot, so
    /// any other entry at fd 0 means the mirror is shadowed and the
    /// entry's fact stands.
    fn apply_fd0_mirror_fact(&mut self) {
        let Some(fact) = self.shell_state.env_vars.get(FD0_MIRROR_FACT).cloned() else {
            return;
        };
        if !self.shell_state.env_vars.contains_key(FUNCTION_STDIN)
            || self
                .shell_state
                .env_vars
                .get(FD0_STAGE_PIPE)
                .map(String::as_str)
                == Some("1")
        {
            return;
        }
        if let Some(entry) = self.fd_table.entries.get(&0) {
            let mirror_supersedes =
                !entry.closed && matches!(entry.read, Some(FdReadEndpoint::InheritedProcessStdin));
            if !mirror_supersedes {
                return;
            }
        }
        if let Some(source) = fact.strip_prefix("D:") {
            if source == "0" {
                // A `<&0` mirror serves fd 0's own channel; the
                // entry's fact already states it.
                return;
            }
            if let Ok(source_fd) = source.parse::<u32>() {
                self.apply_fd_fact_mark(0, &FdFactMark::DupOf(source_fd));
                return;
            }
        }
        if let Some(target) = fact.strip_prefix("T:") {
            self.apply_fd_fact_mark(0, &FdFactMark::Target(target.to_string()));
        } else if let Some(access) = fact.strip_prefix("A:") {
            self.apply_fd_fact_mark(0, &FdFactMark::Access(access.to_string()));
        }
    }

    /// rubash#2131: the FD0_MIRROR_FACT value for a binding about to
    /// be staged as FUNCTION_STDIN text (bind_command_fd0_input's
    /// mirror branch, the flat-subshell region feed): the staged
    /// source's own fd-0 fact, judged by the same classifier the
    /// own-redirect overlay uses. None when the staged text is the
    /// ENCLOSING channel's remainder — the node carries no fd-0
    /// winner of its own — so the enclosing binding keeps its fact.
    pub(in crate::executor) fn fd0_mirror_fact_value(&self, cmd: &CommandNode) -> Option<String> {
        match fd0_stdin_redirect_winner_redirect(cmd) {
            Some(redirect) => self
                .fd_fact_mark_for_redirect(redirect)
                .into_iter()
                .find(|(fd, _)| *fd == 0)
                .and_then(|(_, mark)| encode_fd_fact_mark(&mark)),
            None => {
                if cmd.heredoc.is_some() || cmd.here_string.is_some() {
                    Some("A:prw".to_string())
                } else {
                    None
                }
            }
        }
    }

    /// isatty() verdict for an expanded redirect target: `&N` and the
    /// /dev/fd/N aliases consult fd N's bound endpoint; a path is probed
    /// read-only (no create/truncate side effect) and judged by
    /// GetConsoleMode — true for CON, false for NUL and disk files.
    fn redirect_target_is_terminal(&self, target: &str) -> Option<bool> {
        if let Some(source_fd) = redirect_target_fd(target) {
            return Some(match self.fd_table.read_endpoint(source_fd) {
                Some(FdReadEndpoint::File(file)) => crate::fd::is_console_handle(file.handle),
                Some(FdReadEndpoint::InheritedProcessStdin) => self.stdin_source_is_terminal(),
                Some(_) => false,
                None => match self.fd_table.output_endpoint(source_fd) {
                    Some(FdWriteEndpoint::File(file)) => crate::fd::is_console_handle(file.handle),
                    Some(FdWriteEndpoint::Stdout) => self.stdout_sink_is_terminal(),
                    Some(FdWriteEndpoint::Stderr) => {
                        crate::fd::is_console_handle(crate::fd::process_std_handle(2))
                    }
                    _ => false,
                },
            });
        }
        let path = shell_path_to_windows(target, &self.shell_state.env_vars);
        File::open(&path).ok().map(|file| {
            #[cfg(windows)]
            let raw = {
                use std::os::windows::io::AsRawHandle;
                file.as_raw_handle() as crate::fd::HANDLE
            };
            #[cfg(unix)]
            let raw = {
                use std::os::unix::io::AsRawFd;
                file.as_raw_fd() as crate::fd::HANDLE
            };
            crate::fd::is_console_handle(raw)
        })
    }
}

/// rubash#2131: one descriptor's fd-alias fact as the sync states
/// it — the same three shapes the entries loop writes (a referent
/// target, a device-class access mark, the closed tombstone), plus
/// the two judgments a not-yet-bound redirect can require: copy
/// another descriptor's fact (a dup — GNU's dup2 hands over the
/// source's open file description) and leave the standing fact alone
/// (shapes the mark vocabulary cannot express, e.g. a net socket).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::executor) enum FdFactMark {
    Target(String),
    Access(String),
    Closed,
    DupOf(u32),
    Unchanged,
}

/// Decompose an engine-minted access mark into the entries loop's
/// (class, can_r, can_w) variables. The mark's first byte is a class
/// letter the sync itself minted (the evaluator's alphabet
/// p/c/d/n/f/s — ASCII by construction); it is matched as a BYTE so
/// no byte->char widening is involved
/// (scripts/check-utf8-boundary-hygiene.sh). An empty or unknown
/// mark decomposes to the pipe default, the historical ambient
/// fallback.
fn access_mark_parts(mark: &str) -> (char, bool, bool) {
    let class = match mark.as_bytes().first() {
        Some(b'c') => 'c',
        Some(b'd') => 'd',
        Some(b'n') => 'n',
        Some(b's') => 's',
        Some(b'f') => 'f',
        _ => 'p',
    };
    (class, mark.contains('r'), mark.contains('w'))
}

/// The FD0_MIRROR_FACT encoding of a fact (`T:` target, `A:` access
/// mark — empty after the colon is the closed tombstone, `D:` dup
/// source); None for `Unchanged`, which records no key.
pub(in crate::executor) fn encode_fd_fact_mark(mark: &FdFactMark) -> Option<String> {
    match mark {
        FdFactMark::Target(target) => Some(format!("T:{target}")),
        FdFactMark::Access(access) => Some(format!("A:{access}")),
        FdFactMark::Closed => Some("A:".to_string()),
        FdFactMark::DupOf(source) => Some(format!("D:{source}")),
        FdFactMark::Unchanged => None,
    }
}

/// The fd-0 input redirect that wins under GNU left-to-right application
/// (redir.c do_redirections): the last cmd.redirects entry targeting fd 0
/// whose kind supplies stdin (`<`, `<&`, `<>`, `<&-`, `<<`, `<<<`).
/// Returns None when the command carries no ordered redirect info.
pub(in crate::executor) fn fd0_stdin_redirect_winner(
    cmd: &CommandNode,
) -> Option<crate::parser::RedirectKind> {
    cmd.redirects
        .iter()
        .rev()
        .find(|redirect| {
            // GNU redir.c:963-968 (REDIR_VARASSIGN): a `{var}` entry
            // binds a freshly allocated descriptor, never fd 0 — it
            // can never win the fd-0 stdin decision (rubash#3894).
            // Same exclusion the sibling
            // fd0_stdin_redirect_winner_redirect already carries (#2131).
            redirect.fd_var.is_none()
                && redirect.fd.unwrap_or(0) == 0
                && matches!(
                    redirect.kind,
                    crate::parser::RedirectKind::Input
                        | crate::parser::RedirectKind::DuplicateInput
                        | crate::parser::RedirectKind::ReadWrite
                        | crate::parser::RedirectKind::CloseInput
                        | crate::parser::RedirectKind::HereDoc
                        | crate::parser::RedirectKind::HereString
                )
        })
        .map(|redirect| redirect.kind.clone())
}

/// rubash#2131: the winning fd-0 input redirect itself (the redirect
/// `fd0_stdin_redirect_winner` selects), for callers that need its
/// target, not just its kind. A `{var}` redirect binds no fixed
/// descriptor and never wins here.
pub(in crate::executor) fn fd0_stdin_redirect_winner_redirect(
    cmd: &CommandNode,
) -> Option<&crate::parser::Redirect> {
    cmd.redirects.iter().rev().find(|redirect| {
        redirect.fd_var.is_none()
            && redirect.fd.unwrap_or(0) == 0
            && matches!(
                redirect.kind,
                crate::parser::RedirectKind::Input
                    | crate::parser::RedirectKind::DuplicateInput
                    | crate::parser::RedirectKind::ReadWrite
                    | crate::parser::RedirectKind::CloseInput
                    | crate::parser::RedirectKind::HereDoc
                    | crate::parser::RedirectKind::HereString
            )
    })
}

/// rubash#1902: whether an fd-0 binding that stages the FUNCTION_STDIN
/// mirror (bind_command_fd0_input's text branch, the flat-subshell
/// region feed in ast_exec) leaves the pipeline-stage pipe fact
/// (FD0_STAGE_PIPE) standing. The mirror rebinds fd 0 to the command's
/// OWN input source, superseding the inter-stage pipe the fact
/// describes — GNU applies the element's redirections after do_piping
/// (execute_cmd.c:2620). The fact survives only when that source is
/// itself a pipe in GNU: heredocs and here-strings are fed through
/// pipes (redir.c here_document_to_fd), and a process-substitution
/// target is a pipe whatever its transport (streamed endpoint or
/// collected text). No fd-0 winner in the redirects list means the
/// staged text came from the node's heredoc fields — pipes again.
pub(in crate::executor) fn fd0_mirror_binding_keeps_pipe_fact(cmd: &CommandNode) -> bool {
    let winner = cmd.redirects.iter().rev().find(|redirect| {
        redirect.fd.unwrap_or(0) == 0
            && matches!(
                redirect.kind,
                crate::parser::RedirectKind::Input
                    | crate::parser::RedirectKind::DuplicateInput
                    | crate::parser::RedirectKind::ReadWrite
                    | crate::parser::RedirectKind::CloseInput
                    | crate::parser::RedirectKind::HereDoc
                    | crate::parser::RedirectKind::HereString
            )
    });
    match winner {
        None => true,
        Some(redirect) => match redirect.kind {
            crate::parser::RedirectKind::HereDoc | crate::parser::RedirectKind::HereString => true,
            _ => redirect.target.starts_with("<("),
        },
    }
}
