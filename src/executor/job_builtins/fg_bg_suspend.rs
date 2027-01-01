use super::*;

impl Executor {
    pub(in crate::executor) fn execute_fg_bg(
        &mut self,
        cmd: &CommandNode,
        builtin: crate::builtins::fg_bg::JobControlBuiltin,
    ) -> Result<i32, ExecuteError> {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let action = {
            let row_name = match builtin {
                crate::builtins::fg_bg::JobControlBuiltin::Fg => "fg",
                crate::builtins::fg_bg::JobControlBuiltin::Bg => "bg",
            };
            let Some(row) = super::builtin_table::builtin_table_row(row_name) else {
                return Ok(2);
            };
            let mut diag = super::builtin_diag::Diag::new(row, &mut stderr);
            let action = crate::builtins::fg_bg::execute_with_io(
                row,
                &cmd.words[1..],
                &mut diag,
                &mut stdout,
            );
            diag.flush_with(|| self.diagnostic_prolog());
            action?
        };
        // GNU fg_bg.def:108-113 — `job_control == 0` (the monitor option,
        // off by default in non-interactive shells) reports "no job
        // control" before any operand processing, regardless of whether
        // background jobs exist. A background job table entry alone does
        // not imply job control.
        let has_job_control = self.shell_state.env_vars.shell_option_enabled("monitor");
        let status = match action {
            // `--help` bypasses the job-control gate (fg_bg.def
            // CHECK_HELPOPT runs before the `job_control == 0`
            // check).
            crate::builtins::fg_bg::FgBgAction::Help => super::builtin_diag::EX_USAGE,
            // Bash reports the non-interactive job-control failure before
            // validating fg/bg operands or options when no jobs exist.
            crate::builtins::fg_bg::FgBgAction::Complete(_status) if !has_job_control => {
                stderr.clear();
                crate::builtins::fg_bg::write_no_job_control(
                    builtin,
                    &self.diagnostic_prefix(),
                    &mut stderr,
                )?
            }
            crate::builtins::fg_bg::FgBgAction::Complete(status) => status,
            crate::builtins::fg_bg::FgBgAction::Jobs(jobs) => {
                if !has_job_control {
                    crate::builtins::fg_bg::write_no_job_control(
                        builtin,
                        &self.diagnostic_prefix(),
                        &mut stderr,
                    )?
                } else {
                    match builtin {
                        crate::builtins::fg_bg::JobControlBuiltin::Fg => {
                            self.execute_fg_jobs(jobs, &mut stdout, &mut stderr)?
                        }
                        crate::builtins::fg_bg::JobControlBuiltin::Bg => {
                            self.execute_bg_jobs(jobs, &mut stdout, &mut stderr)?
                        }
                    }
                }
            }
        };
        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
        Ok(status)
    }

    fn execute_fg_jobs(
        &mut self,
        jobs: Vec<String>,
        stdout: &mut Vec<u8>,
        stderr: &mut Vec<u8>,
    ) -> Result<i32, ExecuteError> {
        // fg blocks in wait_for for its job: an observation point, so
        // deferred reap state applies before the operand resolves.
        self.refresh_background_jobs_observed()?;
        let job = jobs.first().map(String::as_str);
        let pid = match self.resolve_fg_bg_operand("fg", job, stderr)? {
            JobOperandResolution::Pid(pid) => pid,
            JobOperandResolution::Ambiguous => {
                // GNU fg_bg.def:144-152: DUP_JOB skips sh_badjob — the
                // get_job_by_name diagnostic is the whole report.
                writeln!(
                    stderr,
                    "{}fg: {}: ambiguous job spec",
                    self.diagnostic_prefix(),
                    job.map_or("current", jobspec_match_name)
                )?;
                return Ok(1);
            }
            JobOperandResolution::NoMatch => {
                self.write_job_not_found("fg", job, stderr)?;
                return Ok(1);
            }
        };

        // GNU fg_bg.def:154-160 — a job started without job control
        // (J_JOBCONTROL unset, e.g. spawned before `set -m`) cannot be
        // foregrounded; refuse instead of waiting on it.
        if !self.shell_state.job_table.job_control_for_pid(pid) {
            let job_id = self.shell_state.job_table.job_id_for_pid(pid).unwrap_or(0);
            writeln!(
                stderr,
                "{}fg: job {} started without job control",
                self.diagnostic_prefix(),
                job_id
            )?;
            return Ok(1);
        }
        let Some(job_id) = self.shell_state.job_table.job_id_for_pid(pid) else {
            self.write_job_not_found("fg", job, stderr)?;
            return Ok(1);
        };
        // GNU jobs.c:3837-3843 start_job: a command substitution child
        // sharing the shell's process group cannot take terminal control —
        // fg/bg inside `$( )` reports "no current jobs". This gate precedes
        // the DEADJOB/live-child checks, just like GNU.
        if self.shell_state.in_command_substitution.get() {
            writeln!(stderr, "{}fg: no current jobs", self.diagnostic_prefix())?;
            return Ok(1);
        }

        // GNU jobs.c:3843 start_job rejects a job that finished before
        // fg claimed it. Leave the row and its status for jobs and wait.
        if self
            .shell_state
            .job_table
            .jobs
            .get(&job_id)
            .is_some_and(|job| job.state == crate::jobs::ProcessState::Completed)
        {
            writeln!(stderr, "{}fg: job has terminated", self.diagnostic_prefix())?;
            return Ok(1);
        }

        if !self.background_children.contains_key(&pid)
            && !self
                .shell_state
                .job_table
                .completed_statuses
                .contains_key(&pid)
        {
            self.write_job_not_found("fg", job, stderr)?;
            return Ok(1);
        }

        // GNU jobs.c:3826 start_job(foreground=1): the job becomes current
        // and foreground, its command text is printed (jobs.c:3880-3895),
        // SIGCONT resumes a stopped process group (jobs.c:3926-3928), then
        // wait_for blocks — interruptibly — on the last pid.
        self.shell_state.job_table.set_current_job(job_id);
        let (command, pids) = self
            .shell_state
            .job_table
            .jobs
            .get(&job_id)
            .map(|entry| (entry.command.clone(), entry.pids.clone()))
            .unwrap_or_default();
        writeln!(stdout, "{command}")?;
        // rubash#2398: GNU start_job hands the terminal to the job's
        // pgrp BEFORE the SIGCONT (jobs.c:3918 give_terminal_to, then
        // jobs.c:3926-3928), and wait_for reclaims it for the shell
        // when the wait ends (jobs.c:3253) — the reclaim below runs on
        // every wait outcome. Only with the job-control channel live;
        // otherwise fg keeps the shared-group delivery model.
        #[cfg(not(unix))]
        let fg_pgrp: Option<i32> = None;
        #[cfg(unix)]
        let (fg_tty, fg_pgrp) = if self.job_control_channel_active() {
            let pgrp = self
                .shell_state
                .job_table
                .jobs
                .get(&job_id)
                .map(|entry| entry.pgrp as i32)
                .unwrap_or(pid as i32);
            let tty = super::job_control_wait::controlling_tty();
            if let Some(tty) = &tty {
                super::job_control_wait::give_terminal_to(tty, pgrp);
            }
            (tty, Some(pgrp))
        } else {
            (None, None)
        };
        // rubash#2622: the resume SIGCONT rides the same channel
        // decision as the terminal handoff — group-addressed killpg to
        // the job's pgrp when the channel is live (jobs.c:3926-3928
        // continue_job), per-pid only in the shared-group fallback
        // model (see job_control_wait::deliver_job_sigcont).
        super::job_control_wait::deliver_job_sigcont(fg_pgrp, &pids);
        // rubash#2836 slice 4: fg resumes the WHOLE job, not just the
        // resolved (last) member — every still-Stopped member goes
        // Running before the wait (GNU start_job continues the whole
        // job). `mark_running` flips unconditionally and clears the
        // job's stop signal, so only Stopped members are marked; a
        // single-pid job reduces to exactly the old `mark_running(pid)`.
        let stopped_members: Vec<u32> = self
            .shell_state
            .job_table
            .jobs
            .get(&job_id)
            .map(|entry| {
                entry
                    .pids
                    .iter()
                    .copied()
                    .filter(|member| {
                        entry
                            .processes
                            .get(member)
                            .map(|process| process.state == crate::jobs::ProcessState::Stopped)
                            .unwrap_or(false)
                    })
                    .collect()
            })
            .unwrap_or_default();
        for member in stopped_members {
            self.shell_state.job_table.mark_running(member);
        }
        if let Some(entry) = self.shell_state.job_table.jobs.get_mut(&job_id) {
            entry.foreground = true;
            entry.background = false;
        }
        // rubash#1252: GNU jobs.c:3064 wait_for blocks with the shell's
        // own signal handling installed — the terminal's ^C is aimed at
        // the foreground JOB, and the shell survives it, returning
        // 128+SIGINT as fg's status. The emulated wait must therefore
        // hold the same foreground SIGINT guard as an external-child
        // wait; without it the shell process takes SIGINT at SIG_DFL
        // while fg blocks and dies outright (pty-verified). The wait's
        // untrapped-signal ExitCode(128+sig) is fg's ordinary status,
        // not a shell exit, so convert it back here.
        #[cfg(unix)]
        let _sigint_guard =
            super::external_inner::ForegroundBuiltinSigintGuard::hold_if_interactive_untrapped(
                self,
            );
        // rubash#2398: with the terminal handed over, the wait is the
        // WUNTRACED one (wait_for_fg_job_control) — a re-stop of the
        // job is a wait outcome, and the terminal ^C reaches the job's
        // group alone, so the wait needs no SIGINT forwarding. The
        // ExitCode conversion below is shared by both waits.
        #[cfg(unix)]
        let wait_result = if fg_tty.is_some() {
            self.wait_for_fg_job_control(pid)
        } else {
            self.wait_for_background_pid(pid, false, false)
        };
        // rubash#3467: on Windows fg's wait is the foreground job's —
        // the wait a console ^Z addresses — so it holds the
        // console-stop window, and a re-stop is a wait outcome
        // (WaitPidOutcome::Stopped below), the unix WUNTRACED arm's
        // twin.
        #[cfg(not(unix))]
        let wait_result = {
            let stop_window = self.foreground_stop_window();
            let quit_window = self.foreground_quit_window();
            self.wait_for_background_pid_inner(
                pid,
                false,
                false,
                stop_window.as_ref(),
                quit_window.as_ref(),
            )
        };
        // jobs.c:3253: the shell takes its terminal back on every way
        // out of the wait.
        #[cfg(unix)]
        if let Some(tty) = &fg_tty {
            super::job_control_wait::give_terminal_to(tty, super::job_control_wait::shell_pgrp());
        }
        let wait_outcome = match wait_result {
            Ok(outcome) => Ok(outcome),
            Err(ExecuteError::ExitCode(code)) if code > 128 => {
                Ok(WaitPidOutcome::Interrupted(code))
            }
            Err(error) => Err(error),
        };
        // fg drives a foreground wait (jobs.c start_job -> wait_for), not
        // the wait builtin: a job fg consumed leaves the table with the
        // wait, as it did before the background retention cadence
        // (rubash#2340) moved deletion out of wait_for_background_pid.
        if matches!(wait_outcome, Ok(WaitPidOutcome::Status(_))) {
            self.shell_state
                .job_table
                .remove_job_by_pid_preserve_status(pid);
        }
        match wait_outcome? {
            WaitPidOutcome::Status(status) | WaitPidOutcome::Interrupted(status) => Ok(status),
            // The job stopped again under fg's wait (reachable via
            // wait_for_fg_job_control, rubash#2398, and on Windows via
            // the console-stop re-stop arm, rubash#3467): GNU reports the
            // stop as fg's own output — the notice rides fg's stderr
            // so it lands after the command text printed above, in
            // the order wait_for's notify produces it. Same
            // jobs.c:4690-4691 leading "\n" as the foreground-wait
            // print (rubash#2834): the JSTOPPED arm prints it for
            // every stop notification, whichever wait observed it.
            WaitPidOutcome::Stopped { stop_signal, .. } => {
                if let Some(line) = self.format_stopped_job_notice(pid) {
                    let _ = stderr.write_all(b"\n");
                    let _ = stderr.write_all(line.as_bytes());
                }
                Ok(128 + stop_signal)
            }
            WaitPidOutcome::NotFound => {
                self.write_job_not_found("fg", job, stderr)?;
                Ok(1)
            }
        }
    }

    fn execute_bg_jobs(
        &mut self,
        jobs: Vec<String>,
        stdout: &mut Vec<u8>,
        stderr: &mut Vec<u8>,
    ) -> Result<i32, ExecuteError> {
        let requested = if jobs.is_empty() {
            vec![None]
        } else {
            jobs.iter()
                .map(|job| Some(job.as_str()))
                .collect::<Vec<_>>()
        };
        let posixly = self.shell_state.env_vars.shell_option_enabled("posix");

        let mut status = 0;
        for job in requested {
            match self.resolve_fg_bg_operand("bg", job, stderr)? {
                JobOperandResolution::Pid(pid) => {
                    if !self.shell_state.job_table.job_control_for_pid(pid) {
                        let job_id = self.shell_state.job_table.job_id_for_pid(pid).unwrap_or(0);
                        writeln!(
                            stderr,
                            "{}bg: job {} started without job control",
                            self.diagnostic_prefix(),
                            job_id
                        )?;
                        status = 1;
                        continue;
                    }
                    let Some(job_id) = self.shell_state.job_table.job_id_for_pid(pid) else {
                        self.write_job_not_found("bg", job, stderr)?;
                        status = 1;
                        continue;
                    };
                    // GNU jobs.c:3837-3843 start_job: same comsub gate as fg.
                    if self.shell_state.in_command_substitution.get() {
                        writeln!(stderr, "{}bg: no current jobs", self.diagnostic_prefix())?;
                        status = 1;
                        continue;
                    }
                    // GNU jobs.c:3849-3855 start_job: `bg` on an already-running
                    // job is a diagnostic but NOT an error under XPG6/SUSv3 —
                    // the message prints and status stays 0.
                    let already_running = self
                        .shell_state
                        .job_table
                        .jobs
                        .get(&job_id)
                        .is_some_and(|entry| entry.state == crate::jobs::ProcessState::Running);
                    if already_running {
                        writeln!(
                            stderr,
                            "{}bg: job {} already in background",
                            self.diagnostic_prefix(),
                            job_id
                        )?;
                        continue;
                    }
                    // GNU jobs.c:3826 start_job(foreground=0): print the
                    // "[N]± command &" line with the pre-reset +/− marker
                    // (jobs.c:3872-3899), SIGCONT the process group
                    // (jobs.c:3926-3928), then reset_current (jobs.c:3949).
                    let marker = if posixly {
                        " "
                    } else if self.shell_state.job_table.current_job() == Some(job_id) {
                        "+ "
                    } else if self.shell_state.job_table.previous_job() == Some(job_id) {
                        "- "
                    } else {
                        " "
                    };
                    let (command, pids) = self
                        .shell_state
                        .job_table
                        .jobs
                        .get(&job_id)
                        .map(|entry| (entry.command.clone(), entry.pids.clone()))
                        .unwrap_or_default();
                    writeln!(stdout, "[{job_id}]{marker}{command} &")?;
                    // rubash#2622: the resume SIGCONT is group-addressed
                    // killpg to the job's pgrp when the job-control
                    // channel is live (jobs.c:3926-3928 continue_job),
                    // per-pid only in the shared-group fallback model —
                    // see the fg twin above and
                    // job_control_wait::deliver_job_sigcont.
                    #[cfg(not(unix))]
                    let bg_pgrp: Option<i32> = None;
                    #[cfg(unix)]
                    let bg_pgrp = if self.job_control_channel_active() {
                        Some(
                            self.shell_state
                                .job_table
                                .jobs
                                .get(&job_id)
                                .map(|entry| entry.pgrp as i32)
                                .unwrap_or(pid as i32),
                        )
                    } else {
                        None
                    };
                    super::job_control_wait::deliver_job_sigcont(bg_pgrp, &pids);
                    self.shell_state.job_table.mark_running(pid);
                    if let Some(entry) = self.shell_state.job_table.jobs.get_mut(&job_id) {
                        entry.background = true;
                        entry.foreground = false;
                    }
                    self.shell_state.job_table.reset_current();
                }
                JobOperandResolution::Ambiguous => {
                    // GNU fg_bg.def:144-152: DUP_JOB skips sh_badjob —
                    // the get_job_by_name diagnostic is the whole report.
                    writeln!(
                        stderr,
                        "{}bg: {}: ambiguous job spec",
                        self.diagnostic_prefix(),
                        job.map_or("current", jobspec_match_name)
                    )?;
                    status = 1;
                }
                JobOperandResolution::NoMatch => {
                    self.write_job_not_found("bg", job, stderr)?;
                    status = 1;
                }
            }
        }
        Ok(status)
    }

    fn resolve_requested_background_job(&self, job: Option<&str>) -> JobOperandResolution {
        match job {
            Some(job) => self.resolve_background_job_operand(job),
            None => self
                .current_background_pid()
                .map_or(JobOperandResolution::NoMatch, JobOperandResolution::Pid),
        }
    }

    /// GNU fg_bg.def / jobs.c get_job_from_arg: an fg/bg operand that does
    /// not start with `%` is NOT read as a pid. Bash warns
    /// `job specification requires leading '%'` and then resolves the
    /// operand as a jobspec anyway — `bg 1` selects job 1, `bg sleep`
    /// matches by name, and a bare pid like 4788 matches nothing because
    /// no jobspec spells it. wait/disown/kill keep the pid reading of bare
    /// numbers; only fg and bg warn and reinterpret (rubash#1408,
    /// rubash#1409). The caller has already applied the no-job-control
    /// gate, which GNU reports before any operand processing.
    fn resolve_fg_bg_operand(
        &self,
        builtin: &str,
        job: Option<&str>,
        stderr: &mut Vec<u8>,
    ) -> Result<JobOperandResolution, ExecuteError> {
        let Some(job) = job else {
            return Ok(self.resolve_requested_background_job(None));
        };
        if job.starts_with('%') {
            return Ok(self.resolve_background_job_operand(job));
        }
        writeln!(
            stderr,
            "{}{builtin}: warning: {job}: job specification requires leading `%'",
            self.diagnostic_prefix()
        )?;
        Ok(self.resolve_background_job_operand(&format!("%{job}")))
    }

    fn current_background_pid(&self) -> Option<u32> {
        let job_id = self.shell_state.job_table.current_job()?;
        self.shell_state
            .job_table
            .jobs
            .get(&job_id)?
            .pids
            .last()
            .copied()
    }

    fn write_job_not_found(
        &self,
        builtin: &str,
        job: Option<&str>,
        stderr: &mut Vec<u8>,
    ) -> Result<(), ExecuteError> {
        let job = job.unwrap_or("current");
        writeln!(
            stderr,
            "{}{builtin}: {job}: no such job",
            self.diagnostic_prefix()
        )?;
        Ok(())
    }

    pub(in crate::executor) fn execute_suspend(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<i32, ExecuteError> {
        let mut stderr = Vec::new();
        // builtins/suspend.def:103 reads the job_control VARIABLE
        // (jobs.c:223), not the monitor flag: `set -m` feeds it
        // through flags.c:257's set_job_control call, and fork
        // boundaries erase it via without_job_control while the
        // flag letter stays in `$-` (rubash#2487). The login guard
        // reads the effective login state — the same
        // `invocation_login && !subshell_login_cleared` formula as
        // the exit/logout face (execute_cmd.c:1636-1637 resets
        // login_shell at a subshell boundary; the command-substitution
        // fork does not, subst.c:7143).
        let job_control = self.shell_state.job_control.get();
        let login_shell = self.invocation_login() && !self.shell_state.subshell_login_cleared.get();
        let mut stdout = Vec::new();
        let (status, too_many_arguments) = {
            let Some(row) = super::builtin_table::builtin_table_row("suspend") else {
                return Ok(2);
            };
            let mut diag = super::builtin_diag::Diag::new(row, &mut stderr);
            let status = crate::builtins::suspend::execute_with_io(
                row,
                &cmd.words[1..],
                &mut diag,
                &mut stdout,
                job_control,
                login_shell,
            );
            diag.flush_with(|| self.diagnostic_prolog());
            status?
        };
        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
        if too_many_arguments {
            // GNU builtins/common.c no_args (the `exit 1 2` class,
            // rubash#705): the diagnostic is out, $? is EX_BADUSAGE (2),
            // and a DISCARD jump abandons the rest of the current list —
            // script readers resume at the next line, a `-c` string is
            // abandoned whole and the shell exits 1 (shell.c:1477). An
            // `||` cannot rescue it (rubash#1331).
            self.exit_code = 2;
            self.raise_evalerror_abort();
            self.evalerror_exit_toomany_pending.set(true);
            return Ok(2);
        }
        Ok(status)
    }
}
