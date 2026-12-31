use super::*;
#[cfg(unix)]
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;
#[cfg(unix)]
use std::sync::Arc;

impl Executor {
    pub(in crate::executor) fn execute_disown(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<i32, ExecuteError> {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let action = {
            let Some(row) = super::builtin_table::builtin_table_row("disown") else {
                return Ok(2);
            };
            let mut diag = super::builtin_diag::Diag::new(row, &mut stderr);
            let action = crate::builtins::disown::execute_with_io(
                row,
                &cmd.words[1..],
                &mut diag,
                &mut stdout,
            );
            diag.flush_with(|| self.diagnostic_prolog());
            action?
        };
        let status = match action {
            crate::builtins::disown::DisownAction::Complete(status) => status,
            crate::builtins::disown::DisownAction::All {
                nohup_only,
                running_only,
            } => {
                if nohup_only {
                    // GNU jobs.c:5111 nohup_all_jobs: mark, never
                    // delete. Its argument is the `-r` flag
                    // (builtins/jobs.def disown_builtin), and with it
                    // only running jobs take the mark (rubash#2496).
                    for job in self.shell_state.job_table.jobs.values_mut() {
                        if !running_only || job.state == crate::jobs::ProcessState::Running {
                            job.nohup = true;
                        }
                    }
                    0
                } else if running_only {
                    // GNU jobs.c:5066 delete_all_jobs (1): delete
                    // only JRUNNING jobs — stopped and completed jobs
                    // stay in the table (rubash#2496). A stopped job
                    // is never deleted here, so the DEL_WARNSTOPPED
                    // report cannot fire (rubash#2489). The teardown
                    // mirrors the full clear below, scoped to the
                    // deleted jobs: their pids keep nothing waitable
                    // (delete_job's DEL_NOBGPID — the same rule the
                    // All form follows per rubash#1304).
                    let doomed: Vec<u32> = self
                        .shell_state
                        .job_table
                        .jobs
                        .iter()
                        .filter(|(_, job)| job.state == crate::jobs::ProcessState::Running)
                        .map(|(job_id, _)| *job_id)
                        .collect();
                    for job_id in doomed {
                        let pids: Vec<u32> = self
                            .shell_state
                            .job_table
                            .jobs
                            .get(&job_id)
                            .map(|job| job.pids.clone())
                            .unwrap_or_default();
                        for pid in &pids {
                            self.release_disowned_child(*pid);
                            // rubash#2891: delete_job (jobs.c:1486)
                            // touches only the job slot — a disowned
                            // coproc's pipe fds are NOT disposed (they
                            // die only via coproc_dispose on reap,
                            // execute_cmd.c:2166, or coproc_closeall at
                            // shell exit), so no endpoint/fd teardown
                            // belongs on any disown path.
                        }
                        self.shell_state.job_table.remove_job(job_id);
                    }
                    // jobs.c:5078-5079: delete_all_jobs sets
                    // j_current/j_previous to NO_JOB on entry, and
                    // its own XXX comment notes they are never set
                    // appropriately for the running_only form — the
                    // +/- markers stay cleared even when this arm
                    // deleted nothing (rubash#2496).
                    self.shell_state.job_table.clear_current_markers();
                    0
                } else {
                    // GNU delete_all_jobs (jobs.c:5091) deletes with
                    // DEL_WARNSTOPPED: one report per stopped job, in
                    // slot order. The -r form deletes running jobs
                    // only, so a stopped job is never reported there
                    // (rubash#2489).
                    if !running_only {
                        let job_ids: Vec<u32> =
                            self.shell_state.job_table.jobs.keys().copied().collect();
                        for job_id in job_ids {
                            self.warn_deleting_stopped_job(job_id, &mut stderr)?;
                        }
                    }
                    let pids: Vec<u32> = self
                        .shell_state
                        .job_table
                        .jobs
                        .values()
                        .flat_map(|job| job.pids.iter().copied())
                        .chain(self.background_children.keys().copied())
                        .collect();
                    for pid in &pids {
                        self.release_disowned_child(*pid);
                    }
                    self.procsub_stream_children.clear();
                    self.forked_procsub_children.clear();
                    for _pid in &pids {
                        // rubash#1304: `disown -a` leaves nothing
                        // waitable (GNU: a later `wait <pid>` reports
                        // "not a child of this shell", 127) — unlike a
                        // single disown, no status is preserved here.
                        // rubash#2891: still no coproc endpoint/fd
                        // teardown — delete_job disposes nothing but
                        // the job slot (jobs.c:1486).
                    }
                    self.shell_state.job_table.clear_jobs();
                    0
                }
            }
            crate::builtins::disown::DisownAction::Current { nohup_only } => {
                let acted = if nohup_only {
                    self.nohup_current_job()
                } else {
                    // GNU disown with no spec deletes the current job
                    // through the same delete_job (job, DEL_WARNSTOPPED)
                    // as an explicit spec (builtins/jobs.def
                    // disown_builtin), so a stopped current job is
                    // reported before it leaves the table (rubash#2489).
                    // Resolve through the table's current marker, not
                    // last_background_pid: a ^Z-stopped foreground job
                    // is current but was never a background spawn
                    // (rubash#2886).
                    if let Some(job_id) = self.shell_state.job_table.current_job() {
                        self.warn_deleting_stopped_job(job_id, &mut stderr)?;
                    }
                    self.disown_current_job()
                };
                if acted {
                    0
                } else {
                    writeln!(
                        stderr,
                        "{}disown: current: no such job",
                        self.diagnostic_prefix()
                    )?;
                    1
                }
            }
            crate::builtins::disown::DisownAction::Jobs { specs, nohup_only } => {
                let mut status = 0;
                for job in specs {
                    match self.resolve_disown_job_operand(&job) {
                        JobOperandResolution::Ambiguous => {
                            // GNU jobs.def:287-291: DUP_JOB takes the
                            // INVALID_JOB arm — the get_job_by_name
                            // diagnostic prints, then sh_badjob too.
                            writeln!(
                                stderr,
                                "{}disown: {}: ambiguous job spec",
                                self.diagnostic_prefix(),
                                jobspec_match_name(&job)
                            )?;
                            writeln!(
                                stderr,
                                "{}disown: {job}: no such job",
                                self.diagnostic_prefix()
                            )?;
                            status = 1;
                        }
                        JobOperandResolution::NoMatch => {
                            // GNU jobs.def:283-289 disown_builtin: non-numeric
                            // operands go through get_job_spec, which warns when
                            // the spec lacks a leading `%` (common.c:705-710)
                            // before failing with "no such job".
                            if !job.starts_with('%') && job.parse::<u32>().is_err() {
                                writeln!(
                                    stderr,
                                    "{}disown: warning: {job}: job specification requires leading `%'",
                                    self.diagnostic_prefix()
                                )?;
                            }
                            writeln!(
                                stderr,
                                "{}disown: {job}: no such job",
                                self.diagnostic_prefix()
                            )?;
                            status = 1;
                        }
                        JobOperandResolution::Pid(pid) => {
                            if nohup_only {
                                // GNU jobs.c:1548 nohup_job: J_NOHUP mark
                                // only — the job stays in the table, so
                                // `jobs` still lists it and `wait %N` still
                                // finds it (rubash#1048).
                                if let Some(job_id) =
                                    self.shell_state.job_table.pid_to_job.get(&pid).copied()
                                {
                                    if let Some(entry) =
                                        self.shell_state.job_table.jobs.get_mut(&job_id)
                                    {
                                        entry.nohup = true;
                                    }
                                }
                            } else {
                                // GNU builtins/jobs.def disown_builtin:
                                // delete_job (job, DEL_WARNSTOPPED) —
                                // a stopped job is reported as it is
                                // deleted (jobs.c:1495, rubash#2489).
                                if let Some(job_id) =
                                    self.shell_state.job_table.pid_to_job.get(&pid).copied()
                                {
                                    self.warn_deleting_stopped_job(job_id, &mut stderr)?;
                                }
                                self.release_disowned_child(pid);
                                // rubash#2891: no coproc endpoint/fd
                                // teardown on disown (jobs.c:1486
                                // delete_job touches only the job slot).
                                self.disown_job_by_pid(pid);
                            }
                        }
                    }
                }
                status
            }
        };
        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
        Ok(status)
    }

    /// `disown -h` with no jobspec: mark the current job J_NOHUP
    /// (jobs.c nohup_job via get_job_spec(NULL)); the job stays live in
    /// the table (rubash#1048).
    fn nohup_current_job(&mut self) -> bool {
        let Some(job_id) = self.shell_state.job_table.current_job() else {
            return false;
        };
        match self.shell_state.job_table.jobs.get_mut(&job_id) {
            Some(entry) => {
                entry.nohup = true;
                true
            }
            None => false,
        }
    }

    fn disown_current_job(&mut self) -> bool {
        // rubash#2886: bare `disown` resolves the CURRENT job — GNU
        // builtins/jobs.def disown_builtin calls get_job_spec(list)
        // with an empty list, and builtins/common.c:691 returns
        // js.j_current for that. The previous code resolved through
        // last_background_pid, which is set only for `&` spawns, so a
        // ^Z-stopped FOREGROUND job — current in the table since
        // mark_stopped (table.rs) calls set_current_job, jobs.c:4225 —
        // reported "no such job".
        let Some(job_id) = self.shell_state.job_table.current_job() else {
            return false;
        };
        let Some(job) = self.shell_state.job_table.jobs.get(&job_id) else {
            return false;
        };
        let pids: Vec<u32> = job.pids.clone();
        for pid in &pids {
            self.release_disowned_child(*pid);
        }
        // rubash#2891: no coproc endpoint/fd teardown on disown
        // (jobs.c:1486 delete_job touches only the job slot).
        if let Some(first) = pids.first() {
            self.disown_job_by_pid(*first);
        }
        true
    }

    /// GNU jobs.c delete_job as driven by disown_builtin, with bgpids
    /// (jobs.c bgp_search) semantics for the survivors: the job leaves
    /// the table, but its pids stay waitable. A status already recorded
    /// for a terminated job survives the removal, and a still-running
    /// job's pids read as already-waited — `wait <pid>` after disown
    /// returns that status or 0, silently and repeatably, instead of
    /// 127 "not a child of this shell" (rubash#1304). (DisownAction::All
    /// is the exception: GNU `disown -a` leaves nothing waitable, which
    /// clear_jobs' purge of completed_statuses already models.)
    /// GNU jobs.c:1495-1496: delete_job's DEL_WARNSTOPPED report,
    /// `warning: deleting stopped job %d with process group %ld`,
    /// emitted when a job is deleted while stopped. Every disown
    /// deletion path carries the flag (builtins/jobs.def: delete_job
    /// (job, 1) per spec; jobs.c:5091 delete_all_jobs), and the report
    /// is gated on subshell_environment == 0 — a deletion inside a
    /// subshell or command substitution never warns. Plain shell exit
    /// is not a delete_job path and never warns (rubash#2489).
    fn warn_deleting_stopped_job(
        &self,
        job_id: u32,
        stderr: &mut Vec<u8>,
    ) -> Result<(), ExecuteError> {
        if self.shell_state.subshell_depth.get() != 0 {
            return Ok(());
        }
        if let Some(entry) = self.shell_state.job_table.jobs.get(&job_id) {
            if entry.state == crate::jobs::ProcessState::Stopped {
                writeln!(
                    stderr,
                    "{}warning: deleting stopped job {} with process group {}",
                    self.diagnostic_prefix(),
                    entry.id,
                    entry.pgrp
                )?;
            }
        }
        Ok(())
    }

    /// Drop the runtime handle of a disowned child but keep reaping it: GNU
    /// delete_job (jobs.c:1486) frees only the job slot, and the SIGCHLD
    /// handler (jobs.c:4035) still collects the child whenever it exits, even
    /// while the shell is blocked. A thread waiting for this one pid does the
    /// same without interrupting the shell's own system calls.
    fn release_disowned_child(&mut self, pid: u32) {
        if self.background_children.remove(&pid).is_some() {
            #[cfg(unix)]
            reap_when_exited(pid, self.disowned_exits.clone());
        }
    }

    /// Run the SIGCHLD trap for the disowned children reaped since the last
    /// call. No job or status is recorded (jobs.c:4170 find_process misses),
    /// but the trap still runs (jobs.c:4240-4271 children_exited).
    pub(in crate::executor) fn run_disowned_exit_traps(&mut self) -> Result<(), ExecuteError> {
        if self.disowned_exits.load(Ordering::Relaxed) == 0 {
            return Ok(());
        }
        for _ in 0..self.disowned_exits.swap(0, Ordering::Relaxed) {
            self.run_sigchld_trap_for_reaped_child()?;
        }
        Ok(())
    }

    fn disown_job_by_pid(&mut self, pid: u32) {
        let job_pids: Vec<u32> = self
            .shell_state
            .job_table
            .pid_to_job
            .get(&pid)
            .and_then(|job_id| self.shell_state.job_table.jobs.get(job_id))
            .map(|job| job.pids.clone())
            .unwrap_or_else(|| vec![pid]);
        self.shell_state
            .job_table
            .remove_job_by_pid_preserve_status(pid);
        for p in job_pids {
            self.shell_state
                .job_table
                .completed_statuses
                .entry(p)
                .or_insert(0);
        }
    }
}

/// Wait for one direct child on a helper thread and count its exit. The
/// thread starts with every signal blocked, so it never takes one that is
/// meant for the shell. If no thread can be started the child stays unreaped
/// until the shell exits.
#[cfg(unix)]
fn reap_when_exited(pid: u32, exits: Arc<AtomicUsize>) {
    // SAFETY: both sets are initialized before use, and the caller's mask is
    // restored right after the thread has inherited the full one.
    unsafe {
        let mut all: libc::sigset_t = std::mem::zeroed();
        let mut saved: libc::sigset_t = std::mem::zeroed();
        libc::sigfillset(&mut all);
        libc::pthread_sigmask(libc::SIG_SETMASK, &all, &mut saved);
        let _ = std::thread::Builder::new()
            .name("disown-reaper".into())
            .stack_size(64 * 1024)
            .spawn(move || {
                let mut status = 0;
                if libc::waitpid(pid as libc::pid_t, &mut status, 0) > 0 {
                    exits.fetch_add(1, Ordering::Relaxed);
                }
            });
        libc::pthread_sigmask(libc::SIG_SETMASK, &saved, std::ptr::null_mut());
    }
}
