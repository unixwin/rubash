mod direct_plan;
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
