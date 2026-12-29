use super::*;

impl JobTable {
    /// Record that a new top-level reader command has started
    /// (rubash#1494's notification-lag clock).
    pub fn note_reader_command(&mut self) {
        self.reader_command_seq += 1;
        // rubash#1604: fatal-signal marks guard the reader command
        // that sent them AND the one that follows it. The incidental
        // reap that must not publish lands at the FOLLOWING command's
        // pre-execution refresh (ast_exec runs the boundary sweep
        // before a command executes, not after the previous one), and
        // that following command is typically the `wait` itself —
        // its redirects are not installed yet at sweep time, so
        // applying the completion there prints the notice to raw
        // stderr, past the wait's `2>/dev/null`. After the second
        // advance an incidental reap publishes normally again.
        self.fresh_fatal_marks
            .retain(|(_, seq)| *seq + 1 >= self.reader_command_seq);
    }

    /// Queue a stop/continue transition sent by the shell's own `kill`
    /// for application at a later notification point (rubash#1494).
    pub fn defer_state_mark(&mut self, pid: u32, state: DeferredJobState) {
        // A newer signal to the same pid supersedes an unapplied older
        // one (STOP then CONT inside the lag window nets to Running).
        self.deferred_state_marks
            .retain(|(marked_pid, _, _, _)| *marked_pid != pid);
        self.deferred_state_marks.push((
            pid,
            state,
            self.reader_command_seq,
            std::time::Instant::now(),
        ));
    }

    /// Record that the shell's own `kill` delivered a terminating
    /// signal to `pid` during the current reader command
    /// (rubash#1604).
    pub fn note_fatal_signal(&mut self, pid: u32) {
        if !self
            .fresh_fatal_marks
            .iter()
            .any(|(marked, _)| *marked == pid)
        {
            self.fresh_fatal_marks.push((pid, self.reader_command_seq));
        }
    }

    /// True when `pid` was fatally signalled by the shell's own
    /// `kill` during the current or the immediately preceding
    /// reader command (see note_reader_command for why the window
    /// spans the boundary). Peek form: does not consume the mark.
    pub fn fresh_fatal_live(&self, pid: u32) -> bool {
        let now = self.reader_command_seq;
        self.fresh_fatal_marks
            .iter()
            .any(|(marked, seq)| *marked == pid && *seq + 1 >= now)
    }

    /// True (once) when `pid` was fatally signalled by the shell's
    /// own `kill` during the current or the immediately preceding
    /// reader command (see note_reader_command for why the window
    /// spans the boundary); the mark is consumed so a later reap of
    /// a recycled pid cannot match it.
    pub fn take_fresh_fatal(&mut self, pid: u32) -> bool {
        let now = self.reader_command_seq;
        if let Some(position) = self
            .fresh_fatal_marks
            .iter()
            .position(|(marked, seq)| *marked == pid && *seq + 1 >= now)
        {
            self.fresh_fatal_marks.remove(position);
            true
        } else {
            false
        }
    }

    /// Remember the terminating signal the shell's own `kill` handed
    /// to `pid`, so the completion that reaps it can name the death
    /// the way GNU's wait status does (rubash#3802). A newer signal
    /// to the same pid supersedes the older one.
    pub fn note_delivered_signal(&mut self, pid: u32, signal: i32) {
        self.delivered_signals.retain(|(marked, _)| *marked != pid);
        self.delivered_signals.push((pid, signal));
    }

    /// Consume the delivery record for `pid` at its completion and
    /// return the signal ONLY when the reaped `status` is that
    /// signal's `128+signal` death (rubash#3802). GNU decides the
    /// jobs wording from the wait status itself: `printable_job_status`
    /// (jobs.c:1969-2015) calls `j_strsignal(WTERMSIG(p->status))`
    /// only in the `WIFSIGNALED` arm and renders `Exit %d` from
    /// `WEXITSTATUS` otherwise — so a process that survived the
    /// signal we delivered (ignored it, trapped it, or was already
    /// past it) keeps its real exit status. A mismatch therefore
    /// means the delivery did not end the process; the record is
    /// consumed either way so a recycled pid cannot borrow it.
    ///
    /// Only a platform whose wait status has NO `WIFSIGNALED` trace
    /// may call this: a normal `exit 143` is indistinguishable from
    /// a SIGTERM death by the code alone, so where the kernel status
    /// exists ([`Self::discard_delivered_signal`]) it is authoritative.
    pub fn take_delivered_signal(&mut self, pid: u32, status: i32) -> Option<i32> {
        let position = self
            .delivered_signals
            .iter()
            .position(|(marked, _)| *marked == pid)?;
        let (_, signal) = self.delivered_signals.remove(position);
        (status == 128 + signal).then_some(signal)
    }

    /// Drop the delivery record for `pid` at its completion without
    /// applying it (rubash#3802). Used where the kernel wait status is
    /// authoritative (`WIFSIGNALED`/`WTERMSIG` present): the record
    /// must not override it, and must not outlive the completion.
    pub fn discard_delivered_signal(&mut self, pid: u32) {
        self.delivered_signals.retain(|(marked, _)| *marked != pid);
    }

    /// Publish deferred marks at an observation event
    /// (rubash#1607/#1612). The caller passes `observe_event` when
    /// this refresh is itself a GNU notification point for state:
    /// a wait/fg observed refresh, the shell having blocked on a
    /// foreground process since the last refresh, or job control
    /// active on a terminal (under a pty GNU's cadence publishes on
    /// the very next command). Without such an event a mark
    /// publishes only once it is at least one reader command old
    /// AND several milliseconds of wall time have passed since the
    /// signal was sent — the SIGCHLD-delivery latency GNU exhibits
    /// across a busy stretch of builtins (a ~50ms builtin loop
    /// publishes; a microsecond `echo` between kill and `jobs`
    /// does not). The old `seq + 1 < now` counting rule published
    /// one command too early for that microsecond case (#1607) and
    /// never published at all where the reader's cadence differs
    /// (#1612).
    ///
    /// `hold_running_for_stopped` is the operand wait's gate
    /// (rubash#2539): GNU wait_for (jobs.c:3064) answers from the
    /// state waitchld last RECORDED — it calls waitchld only while
    /// the target child/job is recorded RUNNING, so a job recorded
    /// STOPPED keeps its stop answer (128+WSTOPSIG, jobs.c:3255-3257)
    /// even when a SIGCONT and a death are already pending. A
    /// `Running` mark for such a job is therefore held back for the
    /// wait's own refresh; it publishes at the next ordinary
    /// notification point, like the unreaped WCONTINUED report.
    pub fn apply_deferred_state_marks(
        &mut self,
        observe_event: bool,
        hold_running_for_stopped: bool,
    ) {
        const AGED: std::time::Duration = std::time::Duration::from_millis(5);
        let now = self.reader_command_seq;
        let mut pending = std::mem::take(&mut self.deferred_state_marks);
        let mut ready = Vec::new();
        pending.retain(|(pid, state, seq, sent)| {
            // The hold covers only the CONT+KILL shape: a fatal
            // signal from the shell's own `kill` is live in the
            // fresh-fatal window for this pid, so the recorded
            // STOPPED state must outrank both pending reports at
            // this wait. A LONE pending CONT (no fatal signal)
            // publishes normally — GNU records it and the wait
            // then blocks for the live job (oracle v7 probe;
            // the disown -r cleanup waits rely on it).
            if hold_running_for_stopped
                && *state == DeferredJobState::Running
                && self.job_recorded_stopped(*pid)
                && self.fresh_fatal_live(*pid)
            {
                return true;
            }
            if observe_event || (*seq < now && sent.elapsed() >= AGED) {
                ready.push((*pid, *state));
                false
            } else {
                true
            }
        });
        self.deferred_state_marks = pending;
        for (pid, state) in ready {
            match state {
                DeferredJobState::Stopped(signal) => self.mark_stopped(pid, signal),
                DeferredJobState::Running => self.mark_running(pid),
            }
        }
    }

    pub fn mark_stopped(&mut self, pid: u32, stop_signal: Option<i32>) {
        let Some(job_id) = self.pid_to_job.get(&pid).copied() else {
            return;
        };
        if let Some(job) = self.jobs.get_mut(&job_id) {
            if let Some(process) = job.processes.get_mut(&pid) {
                process.state = ProcessState::Stopped;
            }
            job.stop_signal = stop_signal;
            job.notified = false;
        }
        self.recompute_job(job_id);
        // GNU jobs.c waitchld: a job that has just stopped becomes the
        // current job.
        self.set_current_job(job_id);
    }

    pub fn mark_running(&mut self, pid: u32) {
        let Some(job_id) = self.pid_to_job.get(&pid).copied() else {
            return;
        };
        if let Some(job) = self.jobs.get_mut(&job_id) {
            if let Some(process) = job.processes.get_mut(&pid) {
                process.state = ProcessState::Running;
            }
            job.stop_signal = None;
        }
        // jobs.c start_job/set_job_running: a Running transition does not
        // pick the job as current. Callers decide: fg -> set_current_job,
        // bg -> reset_current.
        self.recompute_job(job_id);
    }

    pub(super) fn recompute_job(&mut self, job_id: JobId) {
        let Some(job) = self.jobs.get_mut(&job_id) else {
            return;
        };
        let any_running = job
            .processes
            .values()
            .any(|p| p.state == ProcessState::Running);
        let any_stopped = job
            .processes
            .values()
            .any(|p| p.state == ProcessState::Stopped);
        job.state = if any_running {
            ProcessState::Running
        } else if any_stopped {
            ProcessState::Stopped
        } else {
            ProcessState::Completed
        };
        job.exit_status = job
            .pids
            .last()
            .and_then(|pid| job.processes.get(pid))
            .and_then(|process| process.exit_status);
        job.term_signal = job
            .pids
            .last()
            .and_then(|pid| job.processes.get(pid))
            .and_then(|process| process.term_signal);
    }

    /// Record the signal that killed a process (taken from the raw
    /// wait status at a reap site), so the jobs listing can print the
    /// signal description for the job (rubash#1256).
    pub fn note_term_signal(&mut self, pid: u32, signal: i32) {
        let Some(job_id) = self.pid_to_job.get(&pid).copied() else {
            return;
        };
        let Some(job) = self.jobs.get_mut(&job_id) else {
            return;
        };
        if let Some(process) = job.processes.get_mut(&pid) {
            process.term_signal = Some(signal);
        }
        self.recompute_job(job_id);
    }

    /// jobs.c:1303 cleanup_dead_jobs — delete dead jobs the user was
    /// already notified about (POSIX: a terminated job leaves the list once
    /// `jobs` reports it). Completed statuses stay in `completed_statuses`
    /// (the bgpids equivalent) so a later operand-addressed `wait $pid`
    /// still reports the exit status.
    pub fn cleanup_dead_jobs(&mut self) {
        self.cleanup_dead_jobs_impl(true);
    }

    /// rubash#4288: the reader-boundary form — a job retired by the
    /// pull-driven notify pass leaves NO retained link. GNU's
    /// notify_and_cleanup at the reader pull (parse.y shell_getc)
    /// deletes the row outright; a `wait %N` in the list being read
    /// must find no record (127), even though the death was observed
    /// earlier by an intervening foreground wait. The link form
    /// above remains for mid-list retirements (rubash#2777).
    pub fn cleanup_dead_jobs_no_link(&mut self) {
        self.cleanup_dead_jobs_impl(false);
    }

    fn cleanup_dead_jobs_impl(&mut self, retain_link: bool) {
        // rubash#2777: links retired by an EARLIER cleanup round die
        // here. GNU's record only lives through the reap that noticed
        // the death — one intervening command line (another REAP() ->
        // cleanup_dead_jobs round) and `wait %N` must answer 127,
        // exactly like a notified job row GNU already deleted
        // (jobs.c:1303 cleanup_dead_jobs; REAP sites
        // execute_cmd.c:2979).
        self.completed_job_pids.clear();
        let dead_notified: Vec<JobId> = self
            .jobs
            .iter()
            .filter(|(_, job)| job.state == ProcessState::Completed && job.notified)
            .map(|(job_id, _)| *job_id)
            .collect();
        let mut removed_current_or_previous = false;
        for job_id in dead_notified {
            removed_current_or_previous |=
                Some(job_id) == self.current_job || Some(job_id) == self.previous_job;
            if let Some(job) = self.jobs.remove(&job_id) {
                // rubash#2777: keep the jobspec -> pid link for the
                // retired job (see `completed_job_pids`): the exit
                // status already lives in `completed_statuses`, so an
                // explicit `wait %N` issued after this cleanup can
                // still reach it. Only a pid with a recorded status
                // is retained — anything else still answers 127.
                if let Some(last_pid) = job.pids.last().copied() {
                    if retain_link
                        && !job.wait_consumed
                        && self.completed_statuses.contains_key(&last_pid)
                    {
                        self.completed_job_pids.insert(job_id, last_pid);
                    }
                }
                for pid in &job.pids {
                    self.pid_to_job.remove(pid);
                }
            }
        }
        // GNU delete_job (jobs.c:1535-1543): current/previous are reset only
        // when the deleted job held one of the markers; deleting any other
        // job leaves them alone.
        if removed_current_or_previous {
            self.reset_current();
        }
    }

    /// jobs.c:3434-3437 (wait_for_job) and jobs.c:2776-2779
    /// (wait_for_single_pid): a job whose wait just completed is marked
    /// notified but NOT deleted — POSIX.2 permits removing it, and bash
    /// instead keeps the entry until the next cleanup_dead_jobs pass
    /// (inside a later wait's notify_and_cleanup, a `jobs` listing, or a
    /// job creation). rubash#2340.
    pub fn mark_job_notified_by_pid(&mut self, pid: u32) {
        if let Some(job_id) = self.pid_to_job.get(&pid).copied() {
            if let Some(job) = self.jobs.get_mut(&job_id) {
                job.notified = true;
            }
        }
    }

    /// rubash#2777: the operand-`wait` mark — notified AND consumed
    /// (GNU wait_for_job, jobs.c:3434-3437). The consumed flag keeps
    /// cleanup_dead_jobs from leaving a jobspec link for a row GNU
    /// would no longer let `%N` reach.
    pub fn mark_job_waited_by_pid(&mut self, pid: u32) {
        if let Some(job_id) = self.pid_to_job.get(&pid).copied() {
            if let Some(job) = self.jobs.get_mut(&job_id) {
                job.notified = true;
                job.wait_consumed = true;
            }
        }
    }

    /// The bare-`wait` endgame: jobs.c:2863 wait_for_background_pids calls
    /// mark_dead_jobs_as_notified(1) and then cleanup_dead_jobs. The force
    /// pass (jobs.c:5192-5201) marks every dead job notified EXCEPT — in a
    /// non-interactive shell — the job whose last pid is
    /// last_asynchronous_pid ($!): that entry survives the wait and stays
    /// listed until the next notification point. Interactive shells mark
    /// all dead jobs (force_all). rubash#2340.
    pub fn settle_bare_wait(&mut self, last_asynchronous_pid: Option<u32>, force_all: bool) {
        let exempt = if force_all {
            None
        } else {
            last_asynchronous_pid
        };
        for job in self.jobs.values_mut() {
            if job.state != ProcessState::Completed {
                continue;
            }
            if exempt.is_some() && job.pids.last().copied() == exempt {
                continue;
            }
            job.notified = true;
        }
        self.cleanup_dead_jobs();
        // rubash#2896: wait_for_background_pids' tail is
        // mark_dead_jobs_as_notified(1); cleanup_dead_jobs(); and then
        // bgp_clear() (jobs.c:2863-2866) — the saved-status list is
        // wiped WHOLESALE, so a pid whose status an earlier explicit
        // wait saved is forgotten too and a later `wait <pid>` reports
        // "not a child of this shell" (127). cleanup_dead_jobs
        // deliberately preserves completed_statuses (the bgpids
        // equivalent) for its other callers, so the clear belongs
        // here, in the bare-wait endgame only. (GNU's bgp_clear also
        // drops the exempt $! job's saved status — its table entry
        // survives above, but with no status and no live child a
        // later wait on it reports not-a-child, matching the oracle.)
        self.clear_completed_statuses();
    }

    /// rubash#2896: bgp_clear (jobs.c) — wipe the saved-status list
    /// (the bgpids equivalent) wholesale. Only the bare `wait` does
    /// this, at wait_for_background_pids' tail (jobs.c:2866); it runs
    /// even when the job table is already empty (the statuses an
    /// earlier explicit wait saved are still forgotten), so the
    /// no-jobs bare-wait exit in execute_wait_inner calls it too.
    pub fn clear_completed_statuses(&mut self) {
        self.completed_statuses.clear();
        // rubash#2777: bgp_clear (jobs.c:2866) wipes the saved-status
        // list wholesale, so the retired-jobspec links go with it — a
        // later `wait %N` must answer 127, not resurrect a wiped
        // status through a stale link.
        self.completed_job_pids.clear();
    }

    /// jobs.c:3652 reap_dead_jobs — non-interactive shells (and shells
    /// without job control) remove dead jobs without printing:
    /// mark_dead_jobs_as_notified + cleanup_dead_jobs. GNU calls this via
    /// the REAP() macro after every loop body (execute_cmd.c:2979,
    /// for/select/while/until/arith-for) and from compact_jobs_list.
    ///
    /// jobs.c:5179-5230 mark_dead_jobs_as_notified keeps CHILD_MAX
    /// (DEFAULT_CHILD_MAX 4096, jobs.c:92) dead processes unnotified so
    /// `wait` can still report their statuses, and never marks the job
    /// holding last_asynchronous_pid ($!) — so REAP is a no-op for any
    /// realistic script unless a listing already reported the job.
    pub fn reap_dead_jobs(&mut self, last_asynchronous_pid: Option<u32>) {
        const CHILD_MAX: usize = 4096;
        let dead_processes: usize = self
            .jobs
            .values()
            .filter(|job| job.state == ProcessState::Completed)
            .map(|job| job.pids.len())
            .sum();
        if dead_processes > CHILD_MAX {
            let mut keep = dead_processes;
            for job in self.jobs.values_mut() {
                if job.state != ProcessState::Completed {
                    continue;
                }
                if keep <= CHILD_MAX {
                    break;
                }
                if job.pids.last().copied() == last_asynchronous_pid {
                    continue;
                }
                job.notified = true;
                keep = keep.saturating_sub(job.pids.len());
            }
        }
        self.cleanup_dead_jobs();
    }

    pub fn reap_finished<I>(&mut self, statuses: I)
    where
        I: IntoIterator<Item = (u32, i32)>,
    {
        for (pid, status) in statuses {
            self.mark_completed(pid, status);
        }
    }

    pub fn wait_pid(&mut self, pid: u32) -> Option<i32> {
        self.completed_statuses.remove(&pid).or_else(|| {
            let job_id = self.pid_to_job.get(&pid).copied()?;
            self.jobs.get(&job_id)?.exit_status
        })
    }

    pub fn wait_any(&mut self) -> Option<(u32, i32)> {
        let pid = self.completed_statuses.keys().next().copied()?;
        let status = self.completed_statuses.remove(&pid)?;
        Some((pid, status))
    }

    pub fn wait_all(&mut self) -> Vec<(u32, i32)> {
        let mut result: Vec<_> = self.completed_statuses.drain().collect();
        result.sort_by_key(|(pid, _)| *pid);
        result
    }

    pub fn remove_job(&mut self, job_id: JobId) -> bool {
        let Some(job) = self.jobs.remove(&job_id) else {
            return false;
        };
        for pid in &job.pids {
            self.pid_to_job.remove(pid);
            self.completed_statuses.remove(pid);
        }
        // jobs.c:1541-1543 delete_job: reset_current only when the removed
        // job held the current or previous marker.
        if Some(job_id) == self.current_job || Some(job_id) == self.previous_job {
            self.reset_current();
        }
        true
    }

    pub fn remove_job_by_pid(&mut self, pid: u32) -> bool {
        self.pid_to_job
            .get(&pid)
            .copied()
            .is_some_and(|job_id| self.remove_job(job_id))
    }

    pub fn remove_job_by_pid_preserve_status(&mut self, pid: u32) -> bool {
        let Some(job_id) = self.pid_to_job.get(&pid).copied() else {
            return false;
        };
        let Some(job) = self.jobs.remove(&job_id) else {
            return false;
        };
        for candidate in &job.pids {
            self.pid_to_job.remove(candidate);
        }
        if Some(job_id) == self.current_job || Some(job_id) == self.previous_job {
            self.reset_current();
        }
        true
    }

    pub fn clear_jobs(&mut self) {
        self.jobs.clear();
        self.pid_to_job.clear();
        self.completed_statuses.clear();
        // rubash#2777: disown -a / delete_all_jobs leaves nothing
        // waitable (see `clear_completed_statuses`).
        self.completed_job_pids.clear();
        self.current_job = None;
        self.previous_job = None;
    }

    /// rubash#2897: the job world a `( )` subshell starts with — GNU's
    /// execute_in_subshell reaches without_job_control (jobs.c:5356),
    /// whose delete_all_jobs(0) (jobs.c:5065) deletes every job AND
    /// clears the bgpids list, so the child sees no jobs, no saved
    /// statuses, and nothing waitable: `wait <pid>` for a parent job
    /// answers "not a child of this shell" and a bare `wait` is a
    /// no-op. The procsub placeholder set clears with the rest — the
    /// parent's placeholders are not the child's to reap either. The
    /// caller runs this on the live table at the region boundary; the
    /// boundary's saved-state restore brings the parent's table back
    /// wholesale, so nothing here leaks outward.
    pub fn clear_for_subshell(&mut self) {
        self.clear_jobs();
        self.procsub_placeholders.clear();
    }

    /// GNU jobs.c:5078-5079 delete_all_jobs: js.j_current and
    /// js.j_previous are set to NO_JOB on entry and never recomputed
    /// (the XXX comment in the source notes they should be set
    /// appropriately when running_only, but they aren't), so the
    /// +/- markers stay cleared after a `disown -r` even when no
    /// job was deleted (rubash#2496).
    pub fn clear_current_markers(&mut self) {
        self.current_job = None;
        self.previous_job = None;
    }

    pub fn attach_coproc_endpoint(&mut self, job_id: JobId, fd: u32) {
        if let Some(job) = self.jobs.get_mut(&job_id) {
            job.coproc_endpoints.push(fd);
        }
    }

    pub fn take_coproc_endpoint(&mut self, job_id: JobId, fd: u32) -> bool {
        self.jobs.get_mut(&job_id).is_some_and(|job| {
            let before = job.coproc_endpoints.len();
            job.coproc_endpoints.retain(|candidate| *candidate != fd);
            before != job.coproc_endpoints.len()
        })
    }
}
