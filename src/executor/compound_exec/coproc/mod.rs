mod exec;
mod fd_helpers;
mod redirects;

use crate::executor::*;
use fd_helpers::{dup_process_std_handle, CoprocStderrForwardTarget, CoprocStderrPlan};

impl Executor {
    /// Allocate a coproc pipe fd the way GNU exposes it: the parent keeps
    /// `rpipe[0]` and `wpipe[1]` from `sh_openpipe`, which moves the pipe
    /// ends to the highest free fds below 64 via `move_to_high_fd(maxfd 64)`.
    /// That yields rpipe 63/62 and wpipe 61/60, of which the parent retains
    /// 63 and 60 — the pair `${COPROC[@]}` prints as "63 60" for every
    /// coproc in coproc.tests. `slot` 0 requests the read end (63) and
    /// `slot` 1 the write end (60). Falls back to the low-first allocator
    /// when the preferred fd is already taken.
    /// Coproc pipe endpoints live in fd_table as handle-backed FileFd slots
    /// (governance 3.6 step 4 — bookkeeping migrated off the old
    /// coproc_*_writers/readers maps). These helpers resolve a coprocess pid
    /// to its pipe handle and retire a coprocess by closing its slots.
    pub(crate) fn coproc_read_file(&self, pid: u32) -> Option<Rc<FileFd>> {
        self.fd_table
            .entries
            .values()
            .find_map(|entry| match &entry.read {
                Some(FdReadEndpoint::CoprocStdout { pid: p, fd }) if *p == pid => Some(fd.clone()),
                _ => None,
            })
    }

    pub(crate) fn coproc_write_file(&self, pid: u32) -> Option<Rc<FileFd>> {
        self.fd_table
            .entries
            .values()
            .find_map(|entry| match &entry.write {
                Some(FdWriteEndpoint::CoprocStdin { pid: p, fd }) if *p == pid => Some(fd.clone()),
                _ => None,
            })
    }

    /// First open coproc read pipe — the `read <&COPROC` (fd 0) default.
    pub(crate) fn first_coproc_read(&self) -> Option<(u32, Rc<FileFd>)> {
        self.fd_table
            .entries
            .iter()
            .find_map(|(_, entry)| match &entry.read {
                Some(FdReadEndpoint::CoprocStdout { pid, fd }) if !entry.closed => {
                    Some((*pid, fd.clone()))
                }
                _ => None,
            })
    }

    pub(crate) fn coproc_has_endpoints(&self, pid: u32) -> bool {
        self.coproc_read_file(pid).is_some() || self.coproc_write_file(pid).is_some()
    }

    /// Close every fd slot carrying this coprocess's pipe ends. Dropping the
    /// last Rc<FileFd> closes the underlying HANDLE.
    pub(crate) fn close_coproc_endpoints(&mut self, pid: u32) {
        let fds: Vec<u32> = self
            .fd_table
            .entries
            .iter()
            .filter_map(|(fd, entry)| {
                let r = matches!(
                    entry.read.as_ref(),
                    Some(FdReadEndpoint::CoprocStdout { pid: p, .. }) if *p == pid
                );
                let w = matches!(
                    entry.write.as_ref(),
                    Some(FdWriteEndpoint::CoprocStdin { pid: p, .. }) if *p == pid
                );
                (r || w).then_some(*fd)
            })
            .collect();
        for fd in fds {
            self.fd_table.close(fd);
        }
    }

    fn allocate_coproc_fds(&mut self) -> (u32, u32) {
        // GNU sh_openpipe (execute_cmd.c/coproc) moves ALL FOUR pipe ends,
        // in rpipe[0], rpipe[1], wpipe[0], wpipe[1] order, to the highest
        // free fds below 64 (move_to_high_fd, general.c, maxfd 64). The
        // parent keeps rpipe[0] as its read end and wpipe[1] as its write
        // end; its copies of rpipe[1]/wpipe[0] are closed after the fork,
        // but they still consume high slots during allocation. So with an
        // empty table the pair is (63, 60); a second live coproc gets
        // (62, 58), a third (61, 56): the scan must step over the slots
        // the child ends of earlier coprocs consumed, not just the two
        // parent ends. Reserving all four slots against the current
        // fd_table reproduces that numbering exactly.
        let mut reserved: Vec<u32> = Vec::with_capacity(4);
        let mut candidate = 63u32;
        while reserved.len() < 4 && candidate >= 10 {
            let free = !reserved.contains(&candidate)
                && self
                    .fd_table
                    .entries
                    .get(&candidate)
                    .is_none_or(|e| e.closed || (e.read.is_none() && e.write.is_none()));
            if free {
                reserved.push(candidate);
            }
            candidate -= 1;
        }
        if reserved.len() == 4 {
            (reserved[0], reserved[3])
        } else {
            // High band exhausted: fall back to the limit-aware low-first
            // allocator (bounded by RLIMIT_NOFILE, rubash#773). GNU's
            // move_to_high_fd would keep scanning below 10; the fds there
            // are the shell's own stdio, so this only diverges when more
            // than ~13 coprocs/dynamic fds are already live.
            let read = self.allocate_dynamic_fd().unwrap_or(63);
            let write = self.allocate_dynamic_fd().unwrap_or(60);
            (read, write)
        }
    }

    /// rubash#1584: plan a direct spawn for a simple-command coproc
    /// whose GNU execution ends in execve of an external program.
    ///
    /// GNU execute_cmd.c:2525 execute_coproc make_child(FORK_ASYNC)
    /// forks once, and the child runs execute_in_subshell on the same
    /// parse tree: for a simple external command the forked child
    /// execs the program itself, so the coproc pid ($!, <NAME>_PID)
    /// IS the program's pid (ps shows comm=cat for `coproc cat`).
    /// Rubash's respawn route interposes a `rubash -c` wrapper, so $!
    /// named the wrapper and the program ran as a grandchild — kill
    /// $! hit the wrapper, and process inspection saw the wrong
    /// image. This planner admits the direct route only where the
    /// parent can reproduce the child's view exactly:
    ///
    /// * the body is a simple command with no prefix assignments
    ///   (tempenv binding is the child shell's work);
    /// * every word's expansion is context-free between parent and
    ///   coproc child: no command/process substitution and no
    ///   arithmetic expansion (the child evaluates those AFTER the
    ///   fork, asynchronously and in its own variable scope), no
    ///   process-identity dynamics (BASHPID/PPID/BASH_SUBSHELL —
    ///   the child's values name the coproc process itself), and no
    ///   RANDOM/SRANDOM draws (the child's sequence is a fork copy;
    ///   a parent draw would advance the wrong sequence);
    /// * error placement stays in the child: under `set -u` any
    ///   expansion at all, and under failglob any glob word, stands
    ///   down, because a parent-side expansion failure would report
    ///   (and, for -u, abort) in the parent where GNU's failure is
    ///   scoped to the coproc child;
    /// * the expanded head resolves the way the child's dispatch
    ///   would resolve it, minus the shell: a function, alias, or
    ///   builtin head stands down (GNU's child runs those AS a
    ///   shell, so the wrapper's shell image is the faithful one),
    ///   as does an unresolvable name (the child owns the 127);
    /// * the resolved file is a kernel-exec'able image (ELF, Mach-O,
    ///   or a `#!` script): an exec-format failure in GNU reruns
    ///   the file as a shell script inside the child, which only
    ///   the respawn route can reproduce.
    ///
    /// Every stand-down falls back to the respawn route unchanged,
    /// so a miss costs process-tree fidelity, never semantics. The
    /// route is Unix-only for now: the Windows spawn model (no
    /// fork/exec, handle stdio) keeps the respawn route until its
    /// own adjudication.
    fn plan_direct_coproc_command(
        &mut self,
        cmd: &CommandNode,
        coproc_cmd: &crate::parser::CoprocCommand,
    ) -> Option<(std::path::PathBuf, Vec<String>)> {
        #[cfg(not(unix))]
        return {
            let _ = (cmd, coproc_cmd);
            None
        };
        #[cfg(unix)]
        self.plan_direct_coproc_command_unix(cmd, coproc_cmd)
    }

    #[cfg(unix)]
    fn plan_direct_coproc_command_unix(
        &mut self,
        cmd: &CommandNode,
        coproc_cmd: &crate::parser::CoprocCommand,
    ) -> Option<(std::path::PathBuf, Vec<String>)> {
        {
            use std::os::unix::fs::PermissionsExt as _;
            if coproc_cmd.body.is_some()
                || coproc_cmd.body_kind != crate::parser::CoprocBodyKind::SimpleCommand
            {
                return None;
            }
            let words = &coproc_cmd.words;
            if words.is_empty() || words[0].starts_with('-') {
                return None;
            }
            // Prefix assignments (tempenv) bind in the child shell.
            // The first word that is not assignment-shaped is the
            // head; any assignment before it stands the route down,
            // as does an all-assignment body (no command at all).
            let mut head_index = 0;
            while head_index < words.len() {
                let word = &words[head_index];
                let raw = coproc_cmd
                    .word_metadata
                    .get(head_index)
                    .map(|meta| meta.raw.as_str())
                    .unwrap_or(word.as_str());
                let Some(eq) = raw.find('=') else { break };
                let name = raw[..eq].strip_suffix('+').unwrap_or(&raw[..eq]);
                if name.is_empty() || !is_shell_name(name) || !raw.starts_with(name) {
                    break;
                }
                head_index += 1;
            }
            if head_index > 0 {
                return None;
            }
            let nounset = self.shell_state.env_vars.shell_option_enabled("nounset");
            let failglob =
                crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "failglob");
            for (index, word) in words.iter().enumerate() {
                let meta = coproc_cmd.word_metadata.get(index);
                let value = meta.map(|meta| meta.value.as_str()).unwrap_or(word);
                let raw = meta.map(|meta| meta.raw.as_str()).unwrap_or(word);
                for text in [word.as_str(), value, raw] {
                    if text.contains("$(")
                        || text.contains('`')
                        || text.contains("<(")
                        || text.contains(">(")
                        || text.contains("BASHPID")
                        || text.contains("PPID")
                        || text.contains("BASH_SUBSHELL")
                        || text.contains("RANDOM")
                        || text.contains("SRANDOM")
                    {
                        return None;
                    }
                    if nounset && text.contains('$') {
                        return None;
                    }
                    if failglob && (text.contains('*') || text.contains('?') || text.contains('['))
                    {
                        return None;
                    }
                }
            }
            // Redirect targets are expanded by the parent on both
            // routes, but a process substitution among them is
            // created for the executing child; an {fd} allocation
            // binds in the parent shell. Both stay with the respawn.
            let mut redirect_texts: Vec<&str> = cmd
                .redirects
                .iter()
                .map(|redirect| redirect.target.as_str())
                .collect();
            if let Some(redirect_in) = &cmd.redirect_in {
                redirect_texts.push(redirect_in.target.as_str());
                if redirect_in.fd_var.is_some() {
                    return None;
                }
            }
            if cmd
                .redirects
                .iter()
                .any(|redirect| redirect.fd_var.is_some())
            {
                return None;
            }
            for text in redirect_texts {
                if text.contains("<(") || text.contains(">(") {
                    return None;
                }
            }
            // Expand in the parent with the ordinary simple-command
            // pipeline; the admitted word classes make this a pure
            // read of the same table the child's snapshot would hold.
            let mut scratch = CommandNode::new();
            scratch.line = cmd.line;
            scratch.logical_line = cmd.logical_line;
            scratch.words = words.clone();
            scratch.word_metadata = coproc_cmd.word_metadata.clone();
            let expanded = self.expand_command_words(&scratch).ok()?;
            if !expanded.assignments.is_empty() {
                return None;
            }
            let argv = expanded.words;
            let head = argv.first()?;
            if self.shell_state.functions.contains_key(head)
                || self.shell_state.aliases.contains_key(head)
                || is_shell_builtin_name(head)
                || is_shell_keyword(head)
            {
                return None;
            }
            let program = if head.contains('/') {
                let path = if std::path::Path::new(head).is_absolute() {
                    std::path::PathBuf::from(head)
                } else {
                    self.shell_state.cwd.join(head)
                };
                path
            } else {
                std::path::PathBuf::from(self.command_path_without_bridge(head, false)?)
            };
            let metadata = std::fs::metadata(&program).ok()?;
            if !metadata.is_file() || metadata.permissions().mode() & 0o111 == 0 {
                return None;
            }
            // Kernel-exec'able image check: ELF, Mach-O (either
            // endianness, thin or fat), or a `#!` interpreter script.
            // Anything else fails execve with ENOEXEC, which GNU
            // answers by running the file as a shell script in the
            // child — respawn-route territory.
            let mut magic = [0u8; 4];
            {
                use std::io::Read as _;
                let mut file = std::fs::File::open(&program).ok()?;
                let read = file.read(&mut magic).ok()?;
                if read < 2 {
                    return None;
                }
            }
            let execable = magic[..2] == *b"#!"
                || magic == [0x7f, b'E', b'L', b'F']
                || magic == [0xfe, 0xed, 0xfa, 0xce]
                || magic == [0xfe, 0xed, 0xfa, 0xcf]
                || magic == [0xce, 0xfa, 0xed, 0xfe]
                || magic == [0xcf, 0xfa, 0xed, 0xfe]
                || magic == [0xca, 0xfe, 0xba, 0xbe]
                || magic == [0xbe, 0xba, 0xfe, 0xca];
            if !execable {
                return None;
            }
            Some((program, argv))
        }
    }

    /// rubash#3267: spellings a fresh `-c` re-parse reads as non-words
    /// at command position — `!`, `{`, `}`, `[[`, `]]`, and the
    /// reserved-word set. The coproc simple-body respawn re-renders
    /// collected words back to source text, so an unquoted head word
    /// with one of these spellings regains keyword/operator status in
    /// the child (`coproc >x done` came back a DONE token and errored
    /// as a syntax error where GNU's forked child ran `done` and
    /// reported `done: command not found`). `time` is deliberately
    /// included even though GNU keeps it a timespec (parse.y:1416):
    /// the #1653 pins assert `time: command not found` and rewriting
    /// them to timespec output is a separate ledger.
    fn coproc_head_word_needs_quote(word: &str) -> bool {
        matches!(word, "!" | "{" | "}" | "[[" | "]]")
            || crate::executor::support_names::is_reserved_word(word)
    }

    /// rubash#1882: resolve the coproc child's fd 2 the way GNU's fork
    /// leaves it — a dup of the shell's current fd-2 endpoint, held by
    /// the child as a real descriptor (execute_cmd.c make_child applies
    /// the coproc's own redirections inside the child, on top of the
    /// inherited set). Handle-backed endpoints are handed over directly
    /// (`CoprocStderrPlan::Direct`), so a diagnostic the child writes
    /// after this shell has exited still lands; the pipe + forwarder
    /// transport survives only for the process-substitution carrier,
    /// whose endpoint is a rendezvous path with no portable child
    /// handle, and as a fallback when a dup fails.
    fn coproc_stderr_plan(&mut self) -> CoprocStderrPlan {
        if self.fd_table.is_closed(2) {
            // GNU's forked child inherits the closed fd; /dev/null is
            // the spawn-level equivalent — writes can neither block on
            // a dead reader nor kill the writer with SIGPIPE.
            return CoprocStderrPlan::Direct(Stdio::null());
        }

        match self.fd_table.write_endpoint(2) {
            None | Some(FdWriteEndpoint::Stderr) => CoprocStderrPlan::Direct(Stdio::inherit()),
            Some(FdWriteEndpoint::Stdout) => match dup_process_std_handle(1) {
                Some(file) => CoprocStderrPlan::Direct(Stdio::from(file)),
                None => CoprocStderrPlan::Forward(CoprocStderrForwardTarget::Stdout),
            },
            Some(FdWriteEndpoint::File(file_fd)) => {
                match crate::fd::duplicate_handle_inheritable(file_fd.handle) {
                    Ok(handle) => {
                        CoprocStderrPlan::Direct(Stdio::from(crate::fd::handle_to_file(handle)))
                    }
                    Err(_) => CoprocStderrPlan::Forward(CoprocStderrForwardTarget::File(
                        file_fd.path.clone(),
                    )),
                }
            }
            Some(FdWriteEndpoint::ProcessSubstitution { path, .. }) => {
                CoprocStderrPlan::Forward(CoprocStderrForwardTarget::File(path))
            }
            Some(FdWriteEndpoint::CoprocStdin { fd, .. }) => {
                match crate::fd::duplicate_handle_inheritable(fd.handle) {
                    Ok(handle) => {
                        CoprocStderrPlan::Direct(Stdio::from(crate::fd::handle_to_file(handle)))
                    }
                    // The pre-#1882 resolution fell through to inherit
                    // when this dup failed; keep that floor.
                    Err(_) => CoprocStderrPlan::Direct(Stdio::inherit()),
                }
            }
            // rubash#1898: fd 2 bound to /dev/full — the child's
            // stderr writes are absorbed (the ENOSPC profile cannot
            // cross the spawn boundary; the in-shell faces carry it).
            Some(FdWriteEndpoint::FullDevice) => CoprocStderrPlan::Direct(Stdio::null()),
            // rubash#2042: fd 2 bound to a 0644-class synthetic /proc
            // content entry — same boundary: the EINVAL write profile
            // cannot cross into the child's handle; writes absorb.
            Some(FdWriteEndpoint::ProcContentWrite) => CoprocStderrPlan::Direct(Stdio::null()),
            // rubash#2385: fd 2 bound to a complementary channel end
            // — same boundary: the in-memory queue cannot cross the
            // spawn boundary; the child's stderr writes absorb (the
            // in-shell fd-2 faces append to the queue exactly).
            Some(FdWriteEndpoint::PipeChannel(_)) => CoprocStderrPlan::Direct(Stdio::null()),
        }
    }
}
