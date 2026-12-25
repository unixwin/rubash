use super::*;

mod alias_facts;
mod marks;

pub(in crate::executor) use marks::{
    fd0_mirror_binding_keeps_pipe_fact, fd0_stdin_redirect_winner,
    fd0_stdin_redirect_winner_redirect, FdFactMark,
};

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
}
