//! Bash-observable job identity and completion state.
//!
//! Windows process handles and waiting primitives stay in the executor/backend.

use std::collections::{BTreeMap, HashMap, HashSet};

pub type JobId = u32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessState {
    Running,
    Stopped,
    Completed,
}

/// A job-state transition the shell has SENT (via its own `kill`) but
/// not yet LEARNED (rubash#1494/#1607/#1612). GNU's kill_pid is pure
/// signal delivery; the shell learns of the stop/continue only in
/// waitchld (jobs.c), which runs asynchronously from the SIGCHLD
/// handler and at notification points (parse.y read_command's
/// notify_and_cleanup, wait_for's blocking wait). There is no
/// per-command counter in GNU: the observable lag is signal-delivery
/// latency. In scripts a fast builtin-only sequence therefore still
/// shows the pre-signal state (and the old current/previous marks)
/// at the next command, while any real observation opportunity —
/// the shell blocking on a foreground process, job control active
/// on a terminal, or simply several milliseconds of wall time —
/// publishes the transition, including the stopped job's promotion
/// to current. Rubash has no waitchld/WUNTRACED poller for its own
/// kill, so the kill path records the transition here stamped with
/// the reader command sequence and the send instant, and the
/// per-command refresh applies it once one of those observation
/// events occurs (see apply_deferred_state_marks).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeferredJobState {
    Stopped(Option<i32>),
    Running,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessEntry {
    pub pid: u32,
    pub state: ProcessState,
    pub exit_status: Option<i32>,
    /// The signal that killed the process, when it died by one. GNU
    /// keeps WIFSIGNALED/WTERMSIG in the wait status, and the jobs
    /// listing prints the signal description ("Terminated") instead of
    /// `Exit 143` — the flattened 128+signal status alone cannot tell
    /// a signal death from a plain `exit 143` (rubash#1256).
    pub term_signal: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobEntry {
    pub id: JobId,
    pub pids: Vec<u32>,
    pub processes: BTreeMap<u32, ProcessEntry>,
    /// GNU jobs.c:649 `newjob->pgrp = pipeline_pgrp` — the process-group ID
    /// `jobs -x` substitutes (builtins/jobs.def execute_list_with_replacements
    /// `itos (j->pgrp)`). With job control it is the first pipeline pid;
    /// without job control every job shares the shell's own pgrp
    /// (jobs.c:2459-2461 `pipeline_pgrp = shell_pgrp`).
    pub pgrp: u32,
    pub command: String,
    /// GNU jobs.c: each PROCESS in `j->pipe` carries its own printed
    /// command text, and builtins/common.c:632 get_job_by_name matches
    /// `%name`/`%?name` against those per-stage strings — never against
    /// the joined `command`. For a pipeline `a | b` this is `["a", "b"]`;
    /// for a plain command it is `[command]` verbatim.
    pub stage_commands: Vec<String>,
    /// GNU jobs.c:658 stop_pipeline saves J_PIPEFAIL on the job.
    pub pipefail: bool,
    pub state: ProcessState,
    pub exit_status: Option<i32>,
    /// GNU jobs.c: the WSTOPSIG of the process whose stop report made
    /// the job JSTOPPED — `jobs -l` renders it through
    /// printable_job_status/j_strsignal (`Stopped (signal)` for
    /// SIGSTOP, `Stopped (tty input)` for SIGTTIN, ...; rubash#1246).
    /// Recorded by the kill path, the shell's only stop detector.
    pub stop_signal: Option<i32>,
    /// rubash#2777: an explicit operand `wait` already answered this
    /// job's status (GNU wait_for_job marks J_NOTIFIED at
    /// jobs.c:3434-3437 after answering). When the row later leaves
    /// through cleanup_dead_jobs it must NOT leave a jobspec link —
    /// GNU keeps no %N record for a wait-consumed row, so the next
    /// `wait %N` answers 127.
    pub wait_consumed: bool,
    /// Killing signal of the job's last process, mirroring
    /// ProcessEntry::term_signal at job granularity (rubash#1256).
    pub term_signal: Option<i32>,
    pub background: bool,
    pub foreground: bool,
    pub notified: bool,
    /// GNU jobs.h J_NOHUP: set by `disown -h` (jobs.c:1548 nohup_job) —
    /// the job stays in the table; the flag only suppresses the SIGHUP
    /// the shell would otherwise send when it receives one itself.
    pub nohup: bool,
    pub coproc_endpoints: Vec<u32>,
    /// GNU jobs.c J_JOBCONTROL: whether the job was started while job
    /// control (`set -m`) was active. fg/bg must refuse jobs without it
    /// (fg_bg.def:159 "job %d started without job control").
    pub job_control: bool,
}

/// GNU builtins/common.c:689 get_job_spec result, with jobs.h:206-208
/// mapped onto variants: `Job` is a valid slot, `Ambiguous` is DUP_JOB
/// (get_job_by_name counted more than one match — the caller reports
/// `{name}: ambiguous job spec`), `NoMatch` is NO_JOB/BAD_JOBSPEC
/// (the caller reports `{spec}: no such job`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobspecMatch {
    Job(JobId),
    Ambiguous,
    NoMatch,
}

#[derive(Debug, Default, Clone)]
pub struct JobTable {
    pub jobs: BTreeMap<JobId, JobEntry>,
    pub pid_to_job: HashMap<u32, JobId>,
    pub completed_statuses: HashMap<u32, i32>,
    /// rubash#2777: job ids retired by [`cleanup_dead_jobs`], mapped
    /// to the last pid of the removed job. GNU keeps a waited job's
    /// slot until `wait` consumes it (jobs.c:3401 `wait_for_job`
    /// reads the slot, then marks it J_NOTIFIED, jobs.c:3434-3437);
    /// rubash deletes the slot at notification cleanup but keeps the
    /// exit status in `completed_statuses` (the bgpids equivalent).
    /// The retained link lets an explicit operand `wait %N` reach
    /// that saved status instead of reporting 127 "no such job" for
    /// a job the shell already reaped and notified. Only the
    /// notification cleanup populates it — disown paths
    /// (`remove_job_by_pid_preserve_status`, `clear_jobs`) never do,
    /// so `wait %N` after a disown still answers 127 like GNU's
    /// `get_job_spec` on a deleted slot (wait.def:294-311) — and
    /// only the operand-`wait` path consults it, so `kill`/`fg`/`bg`
    /// keep live-table-only resolution.
    pub completed_job_pids: HashMap<JobId, u32>,
    /// rubash#1022: pids of forked process-substitution placeholders (real
    /// OS children, born zombies) whose recorded status lives in
    /// completed_statuses. Membership means "signallable but unreaped":
    /// kill -0 succeeds (the zombie exists), an explicit `wait` or the bare
    /// `wait` reaps it while the recorded status stays for repeat waits
    /// (bgpids parity). The per-command refresh deliberately does not reap:
    /// with /dev/fd pipes GNU's output-procsub children outlive the
    /// creating command, so older `$!` holders stay signallable until a
    /// wait consumes them. Synthetic fallback pids (non-unix / fork
    /// failure) never enter.
    pub procsub_placeholders: HashSet<u32>,
    current_job: Option<JobId>,
    previous_job: Option<JobId>,
    /// Monotonic count of top-level (reader) commands started; the
    /// executor bumps it once per command at depth 1 (rubash#1494).
    pub reader_command_seq: u64,
    /// Stop/continue transitions sent by the shell's own `kill`,
    /// stamped with `reader_command_seq` and the send instant,
    /// awaiting an observation event (rubash#1494, see
    /// [`DeferredJobState`]).
    pub deferred_state_marks: Vec<(u32, DeferredJobState, u64, std::time::Instant)>,
    /// Pids the shell's own `kill` sent a terminating signal to
    /// during the current reader command, stamped with
    /// `reader_command_seq` (rubash#1604): an incidental reap of one
    /// of these must not publish its death notice before a `wait`
    /// has had its chance to reap the job itself.
    pub fresh_fatal_marks: Vec<(u32, u64)>,
    /// Terminating signals this shell's own `kill` delivered to a
    /// background pid (rubash#3802), awaiting the completion that
    /// records the job's death. Windows `ExitStatus` carries no
    /// WIFSIGNALED bit — `signal_process` encodes a kill as
    /// `TerminateProcess (128 + signal)` — so the reap alone cannot
    /// tell a SIGKILL death (exit code 137) from a plain `exit 137`.
    /// GNU keeps WTERMSIG in the wait status and printable_job_status
    /// (jobs.c:1969-1985) prints `j_strsignal`, i.e. `Killed`; the
    /// delivery record supplies that signal. Consumed by
    /// [`Self::take_delivered_signal`] at completion, and dropped
    /// when a pid is re-registered, so a recycled pid cannot borrow
    /// an old delivery.
    pub delivered_signals: Vec<(u32, i32)>,
}

impl JobTable {
    pub fn register_process(
        &mut self,
        pid: u32,
        command: impl Into<String>,
        background: bool,
        pgrp: u32,
    ) -> JobId {
        let command = command.into();
        let stage_commands = vec![command.clone()];
        self.register_pipeline_stages(vec![pid], command, background, pgrp, stage_commands)
    }

    /// `register_process` plus the per-stage printed commands GNU records
    /// on `j->pipe` (builtins/common.c:632 get_job_by_name matches them).
    /// Pass the output of `bash_job_stage_commands`; a plain command
    /// contributes just its own text.
    pub fn register_process_with_stages(
        &mut self,
        pid: u32,
        command: impl Into<String>,
        background: bool,
        pgrp: u32,
        stage_commands: Vec<String>,
    ) -> JobId {
        self.register_pipeline_stages(vec![pid], command, background, pgrp, stage_commands)
    }

    pub fn register_pipeline(
        &mut self,
        pids: Vec<u32>,
        command: impl Into<String>,
        background: bool,
        pgrp: u32,
    ) -> JobId {
        let command = command.into();
        let stage_commands = vec![command.clone()];
        self.register_pipeline_stages(pids, command, background, pgrp, stage_commands)
    }

    pub fn register_pipeline_stages(
        &mut self,
        pids: Vec<u32>,
        command: impl Into<String>,
        background: bool,
        pgrp: u32,
        stage_commands: Vec<String>,
    ) -> JobId {
        // GNU jobs.c:572 (stop_pipeline, run for every pipeline launch
        // before alloc_job_entry): cleanup_dead_jobs first — a slot
        // whose job was consumed by an operand `wait` (marked
        // J_NOTIFIED by wait_for_job/wait_for_single_pid, jobs.c:3434 /
        // 2776) is collected here, so the new job reuses its number
        // instead of stacking on top of the corpse (rubash#2529:
        // `wait %1; sleep &` numbered the new job [2], and the
        // misnumbered %1 then missed the live job in `kill`).
        self.cleanup_dead_jobs();
        // GNU jobs.c:586-614 alloc_job_entry: a non-interactive shell scans
        // forward from js.j_lastj and takes the first free slot — the job
        // number is the slot index, which keeps holes open for jobs that
        // were reaped earlier and is only lowered again when the tail of
        // the table is freed (delete_job/cleanup_dead_jobs recompute
        // j_lastj, jobs.c:1270-1292). The next id is therefore
        // highest-occupied-id + 1, NOT a monotonic counter and NOT the
        // lowest free slot: with {1,3} live, the next job is %4; once %3
        // is removed the next is %2.
        let id = self
            .jobs
            .keys()
            .next_back()
            .map_or(1, |highest| highest.saturating_add(1));
        let processes = pids
            .iter()
            .copied()
            .map(|pid| {
                (
                    pid,
                    ProcessEntry {
                        pid,
                        state: ProcessState::Running,
                        exit_status: None,
                        term_signal: None,
                    },
                )
            })
            .collect();
        // rubash#3802: a delivery record belongs to the process that
        // occupied this pid; a re-registered pid starts clean.
        self.delivered_signals
            .retain(|(marked, _)| !pids.contains(marked));
        let command = command.into();
        // get_job_by_name needs one entry per pipeline stage (GNU's
        // j->pipe PROCESS list); a caller that cannot describe them keeps
        // the joined text so the list is never empty.
        let stage_commands = if stage_commands.is_empty() {
            vec![command.clone()]
        } else {
            stage_commands
        };
        let entry = JobEntry {
            id,
            pids: pids.clone(),
            // GNU jobs.c:649 `newjob->pgrp = pipeline_pgrp`, recorded at
            // fork time by the caller (first pipeline pid with job
            // control, else the shell's own pgrp).
            pgrp,
            processes,
            command,
            stage_commands,
            pipefail: false,
            state: ProcessState::Running,
            exit_status: None,
            stop_signal: None,
            wait_consumed: false,
            term_signal: None,
            background,
            foreground: !background,
            notified: false,
            nohup: false,
            coproc_endpoints: Vec::new(),
            job_control: false,
        };
        for pid in pids {
            self.pid_to_job.insert(pid, id);
        }
        // rubash#2777: a new job reusing this id must not inherit the
        // retired job's link — the live entry answers `%N` from here
        // on, and a stale link must not survive to outlive it.
        self.completed_job_pids.remove(&id);
        self.jobs.insert(id, entry);
        self.set_current_job(id);
        id
    }

    /// GNU builtins/common.c:689 get_job_spec. A name spec (`%name` /
    /// `%?name`) goes through get_job_by_name (common.c:632), which
    /// COUNTS matches and reports DUP_JOB (`Ambiguous` here) when more
    /// than one fires.
    pub fn resolve_jobspec(&self, spec: &str) -> JobspecMatch {
        // common.c:704-712: strip the leading `%` (a word without one
        // takes the same path after the caller's
        // "job specification requires leading `%'" warning).
        let body = spec.strip_prefix('%').unwrap_or(spec);
        // common.c:714-718: `DIGIT (*word) && all_digits (word)` — a
        // pure digit spec is a slot index; out-of-range or empty slots
        // are NO_JOB. The map-key check subsumes both tests.
        if !body.is_empty() && body.bytes().all(|b| b.is_ascii_digit()) {
            return match body.parse::<JobId>() {
                Ok(id) if self.jobs.contains_key(&id) => JobspecMatch::Job(id),
                _ => JobspecMatch::NoMatch,
            };
        }
        // common.c:720-738: the switch is on the FIRST byte, so `%+x`
        // is the current job and `%-x` the previous one.
        match body.chars().next() {
            // common.c:724-727: `%`, `%%`, `%+` (and the empty body of
            // a bare `%`) return js.j_current VERBATIM — GNU has no
            // newest-job fallback. The caller-side INVALID_JOB
            // (jobs.h:115) then rejects NO_JOB and any slot whose job
            // is already gone, so `wait %%` after the job table drains
            // reports "no such job" even while dead-but-unreaped
            // entries still occupy the table (rubash#3638). The
            // contains_key check is that slot validation folded into
            // the resolver: a marker can only ever name a live entry
            // or None, and a stale id must not resolve.
            None | Some('%') | Some('+') => self
                .current_job
                .filter(|id| self.jobs.contains_key(id))
                .map_or(JobspecMatch::NoMatch, JobspecMatch::Job),
            // common.c:729-730: `%-` returns js.j_previous through the
            // same INVALID_JOB gate.
            Some('-') => self
                .previous_job
                .filter(|id| self.jobs.contains_key(id))
                .map_or(JobspecMatch::NoMatch, JobspecMatch::Job),
            Some('?') => self.get_job_by_name(&body[1..], true),
            Some(_) => self.get_job_by_name(body, false),
        }
    }

    /// GNU builtins/common.c:632 get_job_by_name as get_job_spec drives
    /// it (never JM_FIRSTMATCH/JM_EXACT/JM_STOPPED). Jobs scan
    /// newest-first (`i = js.j_jobslots - 1; i >= 0; i--`); each job's
    /// PROCESS commands scan from `j->pipe`. The counting is quirky by
    /// construction: the matched `p` is NOT advanced before `job` is
    /// assigned, so a first match on any stage other than `j->pipe`
    /// (`index != 0`) loops back onto the same process and is
    /// ambiguous with itself, while a match on `j->pipe` counts one.
    /// `%?name` is strcasestr (case-insensitive); a bare `%name` is an
    /// STREQN prefix on the stage text.
    fn get_job_by_name(&self, name: &str, substring: bool) -> JobspecMatch {
        let mut job = None;
        let folded = name.to_ascii_lowercase();
        for (id, entry) in self.jobs.iter().rev() {
            for (index, command) in entry.stage_commands.iter().enumerate() {
                let matched = if substring {
                    command.to_ascii_lowercase().contains(&folded)
                } else {
                    command.starts_with(name)
                };
                if !matched {
                    continue;
                }
                if job.is_some() || index != 0 {
                    return JobspecMatch::Ambiguous;
                }
                job = Some(*id);
                break;
            }
        }
        job.map_or(JobspecMatch::NoMatch, JobspecMatch::Job)
    }

    pub fn current_job(&self) -> Option<JobId> {
        self.current_job
    }

    pub fn previous_job(&self) -> Option<JobId> {
        self.previous_job
    }

    /// GNU jobs.c:3668 most_recent_job_in_state: newest job with an id
    /// below `below` in the requested state.
    fn most_recent_in_state(&self, below: JobId, state: ProcessState) -> Option<JobId> {
        self.jobs
            .range(..below)
            .rev()
            .find(|(_, job)| job.state == state)
            .map(|(id, _)| *id)
    }

    /// GNU jobs.c:3705-3757 set_current_job: JOB becomes current; previous
    /// is (1) the old current if still a stopped job, (2) the newest
    /// stopped job older than current when current is stopped, (3) the
    /// newest running job older than current (or newest overall when
    /// current is stopped), (4) current itself when it is the only job.
    pub fn set_current_job(&mut self, id: JobId) {
        if self.current_job != Some(id) {
            self.previous_job = self.current_job;
            self.current_job = Some(id);
        }
        let Some(current) = self.current_job else {
            return;
        };
        if self.previous_job != Some(current)
            && self
                .previous_job
                .and_then(|prev| self.jobs.get(&prev))
                .is_some_and(|job| job.state == ProcessState::Stopped)
        {
            return;
        }
        let current_stopped = self
            .jobs
            .get(&current)
            .is_some_and(|job| job.state == ProcessState::Stopped);
        if current_stopped {
            if let Some(candidate) = self.most_recent_in_state(current, ProcessState::Stopped) {
                self.previous_job = Some(candidate);
                return;
            }
        }
        let running_candidate = if !current_stopped {
            self.most_recent_in_state(current, ProcessState::Running)
        } else {
            self.jobs
                .iter()
                .rev()
                .find(|(_, job)| job.state == ProcessState::Running)
                .map(|(id, _)| *id)
        };
        match running_candidate {
            Some(candidate) => self.previous_job = Some(candidate),
            None => self.previous_job = Some(current),
        }
    }

    /// GNU jobs.c:3759-3797 reset_current: recompute current/previous after
    /// jobs die or are deleted — current stays if it is a stopped job, else
    /// the stopped previous, else the newest stopped, else the newest
    /// running job; NO_JOB when the table is empty.
    pub fn reset_current(&mut self) {
        let current_stopped = self
            .current_job
            .and_then(|id| self.jobs.get(&id))
            .is_some_and(|job| job.state == ProcessState::Stopped);
        let candidate = if current_stopped {
            self.current_job
        } else {
            let previous_stopped = self
                .previous_job
                .and_then(|id| self.jobs.get(&id))
                .is_some_and(|job| job.state == ProcessState::Stopped);
            if previous_stopped {
                self.previous_job
            } else {
                self.most_recent_in_state(JobId::MAX, ProcessState::Stopped)
                    .or_else(|| self.most_recent_in_state(JobId::MAX, ProcessState::Running))
            }
        };
        match candidate {
            Some(id) => self.set_current_job(id),
            None => {
                self.current_job = None;
                self.previous_job = None;
            }
        }
    }

    pub fn mark_completed(&mut self, pid: u32, status: i32) {
        self.completed_statuses.insert(pid, status);
        let Some(job_id) = self.pid_to_job.get(&pid).copied() else {
            return;
        };
        let Some(job) = self.jobs.get_mut(&job_id) else {
            return;
        };
        if let Some(process) = job.processes.get_mut(&pid) {
            process.state = ProcessState::Completed;
            process.exit_status = Some(status);
        }
        // jobs.c:2219 contract — waitchld clears J_NOTIFIED on a state
        // change so the next `jobs -n` reports this job again.
        job.notified = false;
        self.recompute_job(job_id);
        // jobs.c:2990 raw_job_exit_status, 3214 wait_for. Preserve each
        // member's own status for jobs, but cache the job result under
        // its last pid for both immediate and already-reaped waits.
        let job = &self.jobs[&job_id];
        if job.pipefail && job.state == ProcessState::Completed {
            if let Some(last) = job.pids.last() {
                let result = job
                    .pids
                    .iter()
                    .rev()
                    .filter_map(|pid| job.processes[pid].exit_status)
                    .find(|status| *status != 0)
                    .unwrap_or(0);
                self.completed_statuses.insert(*last, result);
            }
        }
    }

    /// GNU jobs.c J_JOBCONTROL flag, recorded at spawn: fg/bg refuse jobs
    /// started without job control (fg_bg.def:159).
    pub fn set_job_control(&mut self, pid: u32, job_control: bool) {
        if let Some(job_id) = self.pid_to_job.get(&pid).copied() {
            if let Some(job) = self.jobs.get_mut(&job_id) {
                job.job_control = job_control;
            }
        }
    }

    pub fn job_control_for_pid(&self, pid: u32) -> bool {
        self.pid_to_job
            .get(&pid)
            .and_then(|job_id| self.jobs.get(job_id))
            .is_some_and(|job| job.job_control)
    }

    pub fn job_id_for_pid(&self, pid: u32) -> Option<JobId> {
        self.pid_to_job.get(&pid).copied()
    }

    /// The job recorded for `pid` currently sits in the Stopped
    /// state — GNU's `JOBSTATE (job) == JSTOPPED` as waitchld last
    /// recorded it, which is the state an operand `wait` answers
    /// from (jobs.c:3064, rubash#2539).
    pub fn job_recorded_stopped(&self, pid: u32) -> bool {
        self.pid_to_job
            .get(&pid)
            .and_then(|job_id| self.jobs.get(job_id))
            .is_some_and(|job| job.state == ProcessState::Stopped)
    }
}

mod lifecycle;

#[cfg(test)]
mod tests;
