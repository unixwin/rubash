use super::*;
use std::io::Write;

/// Result of waiting for one background pid. `Interrupted` carries the
/// 128+signal status GNU's wait_intr_flag longjmp produces
/// (wait.def:181-191): the job stays live and the signal is re-queued so
/// the trap action still runs at the next command boundary.
enum WaitPidOutcome {
    NotFound,
    Status(i32),
    Interrupted(i32),
    /// The job is already known to be stopped. GNU's wait never blocks
    /// on a stopped job (jobs.c wait_for_background_pids /
    /// wait_for_job); the caller renders the form-specific warning and
    /// status (rubash#1246).
    Stopped {
        job_id: u32,
        stop_signal: i32,
    },
}

/// GNU jobs.c:1969 printable_job_status -> j_strsignal: the
/// strsignal(3) description of the recorded stop signal, used only by
/// the `jobs -l` long format. SIGTSTP's description is plain `Stopped`
/// (the caller's fallback), so it has no entry here.
fn stopped_long_text(stop_signal: Option<i32>) -> Option<&'static str> {
    let _ = stop_signal;
    #[cfg(unix)]
    {
        match stop_signal {
            Some(sig) if sig == libc::SIGSTOP as i32 => return Some("Stopped (signal)"),
            Some(sig) if sig == libc::SIGTTIN as i32 => return Some("Stopped (tty input)"),
            Some(sig) if sig == libc::SIGTTOU as i32 => return Some("Stopped (tty output)"),
            _ => {}
        }
    }
    None
}

/// `resolve_background_job` with GNU's three-way get_job_spec result
/// kept: `Ambiguous` is DUP_JOB (jobs.h:207, builtins/common.c:672-679)
/// — a name spec matched more than once, and the builtin reports
/// `{name}: ambiguous job spec` instead of "no such job".
pub(in crate::executor) enum JobOperandResolution {
    Pid(u32),
    Ambiguous,
    NoMatch,
}

/// The name GNU prints in `{builtin}: {name}: ambiguous job spec` —
/// get_job_by_name (builtins/common.c:673) sees the spec stripped of
/// its `%` marker and of `?` for the substring form.
pub(in crate::executor) fn jobspec_match_name(spec: &str) -> &str {
    let body = spec.strip_prefix('%').unwrap_or(spec);
    body.strip_prefix('?').unwrap_or(body)
}

impl Executor {
    pub(in crate::executor) fn execute_times(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<i32, ExecuteError> {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let status = {
            let row = super::builtin_table::builtin_table_row("times")
                .expect("times row in BUILTIN_TABLE");
            let mut diag = super::builtin_diag::Diag::new(row, &mut stderr);
            let status = crate::builtins::times::execute_with_io(
                row,
                &cmd.words[1..],
                &mut diag,
                &mut stdout,
            );
            diag.flush_with(|| self.diagnostic_prolog());
            status?
        };
        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
        Ok(status)
    }

    pub(in crate::executor) fn execute_caller(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<i32, ExecuteError> {
        // GNU caller.def reads the FUNCNAME array, whose bottom frame is the
        // synthetic "main" (variables.c make_funcname_visible / execute_intern_function),
        // so `caller 0` inside a function called from the script reports
        // FUNCNAME[1]="main" (dbg-support.tests: "85 main ./dbg-support.tests").
        let funcname = self.indexed_array_stack("FUNCNAME");
        let lineno = self.indexed_array_stack("BASH_LINENO");
        // The executor uses `main` as the synthetic source name for function
        // calls made from an inline command string.  Bash's `caller` builtin
        // reports that frame as `environment`, while BASH_SOURCE itself keeps
        // the internal synthetic name for compatibility with the shell API.
        let source: Vec<String> = self
            .indexed_array_stack("BASH_SOURCE")
            .into_iter()
            .map(|name| {
                if name == "main" {
                    "environment".to_string()
                } else {
                    name
                }
            })
            .collect();
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let status = crate::builtins::caller::execute_with_io(
            &cmd.words[1..],
            &funcname,
            &lineno,
            &source,
            &self.diagnostic_prefix(),
            &mut stdout,
            &mut stderr,
        )?;
        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
        Ok(status)
    }

    pub(in crate::executor) fn execute_jobs(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<i32, ExecuteError> {
        self.refresh_background_jobs()?;
        // GNU's jobs listing disposes dead coprocs before printing
        // (jobs.c list_all_jobs/list_one_job call cleanup_dead_jobs,
        // which reaps coprocs) — the same disposal point as the wait
        // family (rubash#2053). Only coproc completions are applied
        // here (rubash#2769): the listing records no new background
        // death, so a non-coproc completion stays stashed until a
        // GNU observation point applies it.
        let _ = self.apply_pending_coproc_completions();
        self.flush_pending_coproc_retirements();
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let action = {
            let row =
                super::builtin_table::builtin_table_row("jobs").expect("jobs row in BUILTIN_TABLE");
            let mut diag = super::builtin_diag::Diag::new(row, &mut stderr);
            let action = crate::builtins::jobs::execute_with_io(
                row,
                &cmd.words[1..],
                &mut diag,
                &mut stdout,
            );
            diag.flush_with(|| self.diagnostic_prolog());
            action?
        };
        match action {
            crate::builtins::jobs::JobsAction::Complete(status) => {
                self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                Ok(status)
            }
            crate::builtins::jobs::JobsAction::List { options, jobs } => {
                let (stdout, status) = self.background_jobs_output(options, &jobs, &mut stderr)?;
                self.write_buffered_builtin_output(cmd, stdout.as_bytes(), &stderr)?;
                Ok(status)
            }
            crate::builtins::jobs::JobsAction::Execute(words) => {
                if !stderr.is_empty() {
                    self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                    return Ok(1);
                }
                // GNU builtins/jobs.def execute_list_with_replacements: every
                // leading-`%` word is replaced with `itos (j->pgrp)` — the
                // process-GROUP ID (jobs.c:649), not the job pid — and a bad
                // spec is NOT an error: it passes through unchanged and the
                // command still runs (rubash#1096).
                let words = self.expand_jobs_x_words(words, &mut stderr)?;
                self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                let mut command = cmd.clone();
                command.words = words;
                self.execute_command(&command)?;
                Ok(self.exit_code)
            }
        }
    }

    /// GNU's `interactive` gate for the exit path (shell.c: the C
    /// global is 1 only for a reader-phase interactive shell),
    /// projected onto the engine's established faces — the same
    /// condition set as the exit banner echo (printf_path_builtins):
    /// the session is invocation-interactive, the host's
    /// not-really-interactive flag is off, no startup/sourced file is
    /// running (GNU reads interactive == 0 while startup files run),
    /// and this is not a `( )` subshell environment (rubash#2397).
    pub(in crate::executor) fn exit_job_check_applies(&self) -> bool {
        self.invocation_interactive()
            && self.get_env("__RUBASH_INTERACTIVE_FLAG_OFF").is_none()
            && self.get_env("__RUBASH_IN_SOURCE").is_none()
            && self.shell_state.subshell_depth.get() == 0
    }

    /// builtins/exit.def `exit_or_logout`'s `exit_immediate_okay`:
    /// the exit proceeds without a job scan when the previously
    /// dispatched builtin was exit, logout or jobs (the roll at this
    /// dispatch has already moved that class into last_builtin_class).
    pub(in crate::executor) fn exit_is_immediate(&self) -> bool {
        matches!(
            self.shell_state.last_builtin_class,
            crate::shell::BuiltinDispatchClass::Exit
                | crate::shell::BuiltinDispatchClass::Logout
                | crate::shell::BuiltinDispatchClass::Jobs
        )
    }

    /// The job scan of builtins/exit.def `exit_or_logout`: any STOPPED
    /// job blocks (whether or not checkjobs is set); otherwise, with
    /// checkjobs set, any RUNNING job blocks. Returns the message
    /// noun ("stopped" / "running") when the exit must defer. The
    /// table is refreshed first — the engine's reap-observation point,
    /// the same one the `jobs` builtin uses (GNU's table is kept
    /// current by waitchld at reader/notification points).
    pub(in crate::executor) fn jobs_exit_block(
        &mut self,
    ) -> Result<Option<&'static str>, ExecuteError> {
        self.refresh_background_jobs()?;
        let mut any_running = false;
        for job in self.shell_state.job_table.jobs.values() {
            match job.state {
                crate::jobs::ProcessState::Stopped => return Ok(Some("stopped")),
                crate::jobs::ProcessState::Running => any_running = true,
                crate::jobs::ProcessState::Completed => {}
            }
        }
        if any_running
            && crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "checkjobs")
        {
            return Ok(Some("running"));
        }
        Ok(None)
    }

    /// The `list_all_jobs (JLIST_STANDARD)` half of the deferral:
    /// rendered only when checkjobs is set (exit.def: the listing is
    /// gated on check_jobs_at_exit even for the stopped message).
    fn jobs_exit_listing(&mut self) -> Result<String, ExecuteError> {
        if !crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "checkjobs") {
            return Ok(String::new());
        }
        let mut listing_stderr = Vec::new();
        let (listing, _status) = self.background_jobs_output(
            crate::builtins::jobs::JobsListOptions::default(),
            &[],
            &mut listing_stderr,
        )?;
        Ok(listing)
    }

    /// The typed `exit`/`logout` deferral (builtins/exit.def
    /// exit_or_logout): on block, print the banner (the caller passes
    /// the same text execute_exit's echo would print; exit.def prints
    /// it before the check), the `There are ... jobs.` line to stderr
    /// and the job listing to stdout — all through the command's
    /// buffered-output route so its redirections apply — then pin
    /// this/last to the current builtin's class (exit.def pins
    /// exit_builtin) so the NEXT exit is immediate, and report the
    /// deferral. The exit argument is never parsed and no exit trap
    /// runs; the caller leaves exit_code = 1.
    pub(in crate::executor) fn defer_exit_for_jobs(
        &mut self,
        cmd: &CommandNode,
        class: crate::shell::BuiltinDispatchClass,
        banner: Option<&str>,
    ) -> Result<bool, ExecuteError> {
        if !self.exit_job_check_applies() || self.exit_is_immediate() {
            return Ok(false);
        }
        let Some(kind) = self.jobs_exit_block()? else {
            return Ok(false);
        };
        let listing = self.jobs_exit_listing()?;
        let mut stderr = Vec::new();
        if let Some(banner) = banner {
            writeln!(stderr, "{banner}")?;
        }
        writeln!(stderr, "There are {kind} jobs.")?;
        self.write_buffered_builtin_output(cmd, listing.as_bytes(), &stderr)?;
        self.shell_state.last_builtin_class = class;
        self.shell_state.this_builtin_class = class;
        Ok(true)
    }

    /// The reader-EOF deferral: parse.y `handle_eof_input_unit` rolls
    /// this/last with exit_builtin and runs the same exit_builtin, so
    /// an interactive EOF can be deferred by the same job check. The
    /// driver has already printed the banner echo; on block this
    /// prints the message (stderr) and the listing (stdout) directly
    /// and returns true — the driver then keeps reading, and the next
    /// EOF is immediate because the deferral pins this = Exit. The
    /// shell's exit status is untouched (an EOF deferral does not set
    /// last_command_exit_value in GNU).
    pub(crate) fn defer_interactive_eof_for_jobs(&mut self) -> bool {
        self.shell_state.last_builtin_class = std::mem::replace(
            &mut self.shell_state.this_builtin_class,
            crate::shell::BuiltinDispatchClass::Exit,
        );
        if !self.exit_job_check_applies() || self.exit_is_immediate() {
            return false;
        }
        let Ok(Some(kind)) = self.jobs_exit_block() else {
            return false;
        };
        eprintln!("There are {kind} jobs.");
        if let Ok(listing) = self.jobs_exit_listing() {
            if !listing.is_empty() {
                print!("{listing}");
                let _ = std::io::stdout().flush();
            }
        }
        self.shell_state.last_builtin_class = crate::shell::BuiltinDispatchClass::Exit;
        self.shell_state.this_builtin_class = crate::shell::BuiltinDispatchClass::Exit;
        true
    }

    fn expand_jobs_x_words(
        &self,
        words: Vec<String>,
        stderr: &mut Vec<u8>,
    ) -> Result<Vec<String>, ExecuteError> {
        let mut expanded = Vec::with_capacity(words.len());
        for word in words {
            if !word.starts_with('%') {
                expanded.push(word);
                continue;
            }
            // GNU only resolves live jobs here (get_job_by_jid over the
            // jobs array — no bgpids/completed-status fallback, which is
            // a wait-only path). INVALID_JOB passes through unchanged —
            // and DUP_JOB still reports the get_job_by_name diagnostic
            // (builtins/common.c:673, this_shell_builtin is `jobs`).
            match self.resolve_background_pgrp(&word) {
                Ok(pgrp) => expanded.push(pgrp.to_string()),
                Err(JobOperandResolution::Ambiguous) => {
                    writeln!(
                        stderr,
                        "{}jobs: {}: ambiguous job spec",
                        self.diagnostic_prefix(),
                        jobspec_match_name(&word)
                    )?;
                    expanded.push(word);
                }
                Err(_) => expanded.push(word),
            }
        }
        Ok(expanded)
    }

    /// Resolve a `%`-spec to its job's recorded process-group ID
    /// (jobs.c:649 j->pgrp), the value `jobs -x` substitutes.
    fn resolve_background_pgrp(&self, spec: &str) -> Result<u32, JobOperandResolution> {
        let job_id = match self.shell_state.job_table.resolve_jobspec(spec) {
            crate::jobs::table::JobspecMatch::Job(job_id) => job_id,
            crate::jobs::table::JobspecMatch::Ambiguous => {
                return Err(JobOperandResolution::Ambiguous);
            }
            crate::jobs::table::JobspecMatch::NoMatch => {
                return Err(JobOperandResolution::NoMatch);
            }
        };
        self.shell_state
            .job_table
            .jobs
            .get(&job_id)
            .map(|entry| entry.pgrp)
            .ok_or(JobOperandResolution::NoMatch)
    }

    pub(in crate::executor) fn execute_wait(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<i32, ExecuteError> {
        // GNU jobs.c wait_for: a job reaped BY the wait itself has its
        // signal-death notice pretty-printed while wait still owns the
        // command's descriptors — `wait $p 2>/dev/null` silences the
        // "Killed" notice. Notices queued BEFORE this wait (reaped at
        // an earlier boundary) keep the boundary route: the raw-stderr
        // flush in report_pending_signal_notices — EXCEPT for the jobs
        // this wait resolved through the completed arm (rubash#3637):
        // GNU jobs.c:3385 wait_for's notify_and_cleanup(job) prints
        // the waited job's notice inside the wait, so a pre-queued
        // notice for a waited pid has no later notify point in a
        // single-list `-c` string and would otherwise be dropped at
        // stream end. So: snapshot the queue length, run the wait,
        // then drain the notices this wait produced PLUS the pre-queued
        // notices for exactly the pids it resolved, and route them
        // through the wait command's own fd-2 binding instead of
        // leaving them for the raw flush (rubash#1303).
        let notice_mark = self.pending_signal_notices.borrow().len();
        self.wait_notice_pids.clear();
        let result = self.execute_wait_inner(cmd);
        let drained: Vec<(u32, i32, String, bool)> = {
            let mut queue = self.pending_signal_notices.borrow_mut();
            let mark = notice_mark.min(queue.len());
            let produced: Vec<(u32, i32, String, bool)> = queue.drain(mark..).collect();
            // Pre-queued notices for the pids this wait resolved
            // (completed arm): take them out of the pre-mark region,
            // oldest first, leaving every other job's notice queued
            // for the boundary route.
            let mut prequeued = Vec::new();
            let mut index = 0;
            while index < queue.len() {
                if self.wait_notice_pids.contains(&queue[index].0) {
                    prequeued.push(queue.remove(index));
                } else {
                    index += 1;
                }
            }
            prequeued.extend(produced);
            prequeued
        };
        if !drained.is_empty() {
            let (text, printed_pids) = self.format_signal_notices(drained);
            // rubash#2698: a notice printed through the wait's own
            // fd 2 is still a notification (jobs.c:4625) — mark the
            // jobs it named (the waited job is also marked by the
            // wait's own bookkeeping; the mark is idempotent).
            for pid in printed_pids {
                self.shell_state.job_table.mark_job_notified_by_pid(pid);
            }
            if !text.is_empty() {
                if result.is_ok() {
                    self.write_buffered_builtin_output(cmd, &[], text.as_bytes())?;
                } else {
                    let _ = self.write_buffered_builtin_output(cmd, &[], text.as_bytes());
                }
            }
        }
        result
    }

    fn execute_wait_inner(&mut self, cmd: &CommandNode) -> Result<i32, ExecuteError> {
        // rubash#2539: the wait's entry refresh runs under the
        // recorded-state gate (jobs.c:3064) — a job recorded STOPPED
        // keeps that answer for this wait even if SIGCONT/death
        // reports are already pending.
        self.refresh_background_jobs_observed_for_wait()?;
        // GNU wait.def wait_builtin() internal_getopt "fnp:"
        // (wait.def:126-152): ONE scan decides the whole option
        // layer — scan errors (invalid option, dangling `-p`,
        // rubash#1156) and `--help` are reported HERE, before `-p`
        // validation and before the pending-trap check, which is
        // the GNU order. The last `-p` wins (rubash#2933).
        let row =
            super::builtin_table::builtin_table_row("wait").expect("wait row in BUILTIN_TABLE");
        let words: &[String] = &cmd.words[1..];
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let (force, wait_any, assign_var, assign_var_index, help, operands, scan_status) = {
            let mut diag = super::builtin_diag::Diag::new(row, &mut stderr);
            let (force, wait_any, assign_var, assign_var_index, help, operands) = {
                let mut opt = super::builtin_opt::BuiltinOpt::new(row, words, &mut diag, false);
                let mut force = false;
                let mut wait_any = false;
                let mut assign_var: Option<String> = None;
                let mut assign_var_index: Option<usize> = None;
                let mut help = false;
                loop {
                    match opt.next() {
                        super::builtin_opt::OptEvent::Opt(b'f') => force = true,
                        super::builtin_opt::OptEvent::Opt(b'n') => wait_any = true,
                        super::builtin_opt::OptEvent::OptArg(b'p', name) => {
                            // Last `-p` wins: overwrite on each event.
                            // The name word is the word the scan just
                            // consumed — `operands()` right after the
                            // event starts one past it, in both the
                            // joined and the separate form.
                            let name_index = words.len() - opt.operands().len() - 1;
                            assign_var = Some(
                                crate::builtins::arrayref::take_arrayref_flag(name)
                                    .1
                                    .to_string(),
                            );
                            assign_var_index = Some(name_index);
                        }
                        super::builtin_opt::OptEvent::Help => {
                            help = true;
                            break;
                        }
                        super::builtin_opt::OptEvent::End => break,
                        super::builtin_opt::OptEvent::Opt(_)
                        | super::builtin_opt::OptEvent::OptArg(_, _) => {
                            unreachable!("wait spec is \"fnp:\"")
                        }
                    }
                }
                let operands = opt.operands().to_vec();
                (
                    force,
                    wait_any,
                    assign_var,
                    assign_var_index,
                    help,
                    operands,
                )
            };
            if !help && diag.status() != 0 {
                diag.usage();
            }
            let scan_status = diag.status();
            diag.flush_with(|| self.diagnostic_prolog());
            (
                force,
                wait_any,
                assign_var,
                assign_var_index,
                help,
                operands,
                scan_status,
            )
        };
        if help {
            crate::builtins::help::print_builtin_help(row.name, &mut stdout)?;
            self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
            return Ok(super::builtin_diag::EX_USAGE);
        }
        if scan_status != 0 {
            self.write_buffered_builtin_output(cmd, &[], &stderr)?;
            return Ok(scan_status);
        }
        // Operands with the in-band W_ARRAYREF flag stripped, for the
        // job-table sites (resolve + wait_for + the `%` fallback
        // loop); the final pure-builtin fallback below keeps the raw
        // operands, as builtins/wait.rs did.
        let bg_operands: Vec<String> = operands
            .iter()
            .map(|word| {
                crate::builtins::arrayref::take_arrayref_flag(word)
                    .1
                    .to_string()
            })
            .collect();
        // GNU wait.def:139-152: a `-p name` option is validated and the
        // variable unbound before any waiting happens, in every wait form —
        // an invalid identifier or a readonly name fails immediately, and a
        // name that never gets bound stays unset.

        if let Some((name, name_index)) = assign_var.clone().zip(assign_var_index) {
            let expand_once = crate::builtins::shopt::option_enabled(
                &self.shell_state.env_vars,
                "array_expand_once",
            );
            // GNU wait.def:156 SET_VFLAGS (builtins/common.h:279): the -p
            // operand's arrayflags are VA_NOEXPAND when array_expand_once
            // is on, plus VA_ONEWORD only when the option is on AND the
            // operand word itself was a syntactic array reference
            // (W_ARRAYREF; execute_cmd.c:4370 fix_arrayref_words on the
            // raw token). A joined `-pNAME` word can never carry it (the
            // raw `-pA[k]` is not a valid reference).
            let w_arrayref = cmd
                .word_metadata
                .iter()
                .find(|metadata| metadata.word_index == name_index + 1)
                .is_some_and(|metadata| {
                    crate::executor::subscript_expansion::valid_array_reference_env(
                        &metadata.raw,
                        false,
                        false,
                        &self.shell_state.env_vars,
                    )
                });
            // wait.def:157: valid_identifier OR valid_array_reference under
            // the flag set — `A[$rkey]` (`A[]]` verbatim) is legal.
            if !is_shell_name(&name)
                && !crate::executor::subscript_expansion::valid_array_reference_env(
                    &name,
                    expand_once,
                    expand_once && w_arrayref,
                    &self.shell_state.env_vars,
                )
            {
                let mut stderr = Vec::new();
                writeln!(
                    stderr,
                    "{}wait: `{name}': not a valid identifier",
                    self.diagnostic_prefix()
                )?;
                self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                return Ok(1);
            }
            // GNU builtins/common.c:1021 builtin_unbind_variable: the
            // operand is looked up with find_variable (variables.c:2363),
            // which resolves the nameref chain — the readonly and
            // non-unsettable gates test the REFERENT while the diagnostics
            // still name the operand. A chain that resolves to nothing
            // (missing or element-form cell, circular, depth overflow) is
            // v == 0: both gates are skipped and unbind_variable
            // (variables.c:3788) makunbounds the operand itself. A
            // bracketed operand is a literal name at this layer —
            // makunbound("A[k]") never matches a stored cell, so no
            // element is unbound and a readonly array cannot fail here
            // (unlike `unset A[k]`, which parses the subscript).
            let found = match self.nameref_resolution(&name) {
                NamerefResolution::Target(target)
                    if is_shell_name(&target) && self.variable_cell_exists(&target) =>
                {
                    Some(target)
                }
                NamerefResolution::NotNameref => {
                    self.variable_cell_exists(&name).then(|| name.clone())
                }
                _ => None,
            };
            if let Some(var_name) = found.as_deref() {
                if is_marked_var(&self.shell_state.env_vars, READONLY_VARS, var_name) {
                    let mut stderr = Vec::new();
                    writeln!(
                        stderr,
                        "{}wait: {name}: cannot unset: readonly variable",
                        self.diagnostic_prefix()
                    )?;
                    self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                    return Ok(1);
                }
                // GNU variables.h:161 non_unsettable_p: the att_nounset
                // dynamic variables (variables.c:1889-1893) refuse
                // unbinding outright.
                if matches!(
                    var_name,
                    "BASH_ARGC" | "BASH_ARGV" | "BASH_SOURCE" | "BASH_LINENO"
                ) && !is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, var_name)
                {
                    let mut stderr = Vec::new();
                    writeln!(
                        stderr,
                        "{}wait: {name}: cannot unset",
                        self.diagnostic_prefix()
                    )?;
                    self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                    return Ok(1);
                }
            }
            // GNU variables.c:3959 makunbound: the binding is disposed as
            // a whole — mirror entry, typed cell, attribute bits — and the
            // name leaves the export environment unconditionally
            // (variables.c:3839). Dropping only the mirror entry leaves
            // the inherited process-env copy to resurrect through
            // session_env_var_exact, nounset boundness, and the spawn env
            // base — the #943 residue class (#971). A local binding takes
            // makunbound's invisible-mark branch (variables.c:3984-4005)
            // instead of disappearing outright.
            let unbind_name = found.unwrap_or(name);
            if !self.unset_outer_local_variable(&unbind_name) {
                self.shell_state.env_vars.remove(&unbind_name);
                self.shell_state.variables.remove(&unbind_name);
                crate::executor::local_helpers::unset_session_env(&unbind_name);
                self.shell_state.env_vars.remove_unset_marks(&unbind_name);
                // GNU: an unbound dynamic variable stays unbound for the
                // shell's lifetime (the unset builtin's UNSET_DYNAMIC_VARS
                // record). The two dynamic assoc variables are not served
                // by dynamic_parameter_is_set (owner-table-backed, not
                // scalar-registry) but unbind the same way (rubash#3573).
                if self.dynamic_parameter_is_set(&unbind_name)
                    || matches!(unbind_name.as_ref(), "BASH_ALIASES" | "BASH_CMDS")
                {
                    mark_env_name(
                        &mut self.shell_state.env_vars,
                        UNSET_DYNAMIC_VARS,
                        &unbind_name,
                    );
                }
            }
        }
        // GNU wait.def:193-206 first_pending_trap: a trapped signal already
        // pending makes `wait` return 128+sig without waiting at all (the
        // trap action runs at the next command boundary).
        if let Some(interrupt) = self.wait_pending_signal_status()? {
            self.write_buffered_builtin_output(cmd, &[], &[])?;
            return Ok(interrupt);
        }
        // rubash#2579: `wait -f` (JWAIT_FORCE, wait.def:134-136) threads
        // through every wait form below.
        let wait_force = force;
        if wait_any {
            // GNU builtins/wait.def:209-246 + jobs.c:3456 wait_for_any_job:
            // `wait -n` returns the first unnotified dead job in slot order,
            // restricted to the operand waitlist when operands are given
            // (set_waitlist, wait.def:352-399 — invalid operands diagnose but
            // valid ones still wait), and -p binds the reaped job's last
            // pid. Numeric operands consult saved reaped statuses first
            // (check_nonjobs/bgpids, wait.def:423+), which completed_statuses
            // already models.
            let mut stderr = Vec::new();
            let mut candidates: Vec<u32> = Vec::new();
            for operand in &operands {
                match self.resolve_background_job_operand(operand) {
                    JobOperandResolution::Pid(pid) => {
                        if !candidates.contains(&pid) {
                            candidates.push(pid);
                        }
                    }
                    JobOperandResolution::Ambiguous => {
                        // GNU wait.def:368-377 set_waitlist: DUP_JOB is
                        // INVALID_JOB — the get_job_by_name diagnostic
                        // prints, then sh_badjob reports the spec.
                        writeln!(
                            stderr,
                            "{}wait: {}: ambiguous job spec",
                            self.diagnostic_prefix(),
                            jobspec_match_name(operand)
                        )?;
                        writeln!(
                            stderr,
                            "{}wait: {operand}: no such job",
                            self.diagnostic_prefix()
                        )?;
                    }
                    JobOperandResolution::NoMatch => {
                        // rubash#2898: set_waitlist (wait.def:352+)
                        // routes a digit operand that cannot be a pid
                        // (outside pid_t range) through get_job_spec,
                        // which warns about the missing `%' before
                        // sh_badpid reports it — an in-range pid takes
                        // check_nonjobs instead and warns never.
                        if let crate::builtins::wait::WaitPidClass::BadPid =
                            crate::builtins::wait::classify_wait_pid_operand(operand)
                        {
                            writeln!(
                                stderr,
                                "{}wait: warning: {operand}: job specification requires leading `%'",
                                self.diagnostic_prefix()
                            )?;
                        }
                        write_wait_operand_error(
                            operand,
                            true,
                            &self.diagnostic_prefix(),
                            &self.error_prefix(),
                            &mut stderr,
                        )?;
                    }
                }
            }
            if !operands.is_empty() && candidates.is_empty() {
                // set_waitlist counted no waitable jobs: every operand
                // failed and wait -n returns 127.
                self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                return Ok(127);
            }

            loop {
                self.refresh_background_jobs_observed()?;
                // wait.def:328-331: the -n wait loop is interruptible by a
                // trapped signal just like the operand form.
                if let Some(interrupt) = self.wait_pending_signal_status()? {
                    self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                    return Ok(interrupt);
                }
                if let Some((pid, status)) = self.first_completed_wait_candidate(&candidates) {
                    self.join_coproc_stderr_forwarder(pid)?;
                    // wait -n consumes the job (delete_job); the status stays
                    // in completed_statuses as the bgpids equivalent so a
                    // later operand-addressed `wait -n $pid` still reports it.
                    self.shell_state
                        .job_table
                        .remove_job_by_pid_preserve_status(pid);
                    self.forget_background_runtime(pid);
                    if let Some(wait_var) = &assign_var {
                        let arrayref = self.wait_var_arrayref();
                        self.bind_wait_variable(wait_var, pid.to_string(), arrayref);
                    }
                    self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                    return Ok(status);
                }
                // Any candidate still running? GNU blocks in wait_for
                // (ANY_PID) until a child exits; we poll the Child handles.
                let alive = if candidates.is_empty() {
                    self.shell_state.job_table.jobs.values().any(|job| {
                        job.background
                            && job
                                .pids
                                .iter()
                                .any(|pid| self.background_children.contains_key(pid))
                    })
                } else {
                    candidates
                        .iter()
                        .any(|pid| self.background_children.contains_key(pid))
                };
                if !alive {
                    // wait_for_any_job returns -1 with nothing left to wait
                    // for; wait.def:243-245 maps that to 127 and leaves -p's
                    // variable unset.
                    self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                    return Ok(127);
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }

        if (cmd.words.len() == 1 || (wait_force && operands.is_empty()))
            && self
                .shell_state
                .job_table
                .jobs
                .values()
                .any(|job| job.background)
        {
            let pids = self
                .shell_state
                .job_table
                .jobs
                .values()
                .filter(|job| job.background)
                .flat_map(|job| job.pids.iter().copied())
                .collect::<Vec<_>>();
            let mut wait_stderr: Vec<u8> = Vec::new();
            for pid in pids {
                // GNU's bare wait is a scan/wait loop (jobs.c:2796-2867
                // wait_for_background_pids): waitchld, driven from
                // wait_for's blocking loop, records EVERY exited child,
                // so a job whose death landed while an earlier job was
                // being waited is seen DEAD when the scan reaches it and
                // is never passed to wait_for_single_pid — the notified
                // mark at jobs.c:3434-3437 belongs only to jobs the
                // wait actually blocked on. The poll model's recording
                // point is the observed refresh, so run it at the head
                // of every pass iteration: a death the sweep records
                // takes the completed arm of wait_for_background_pid
                // (no wait-mark), while without the sweep it falls into
                // the live arm as an instant reap and is marked there,
                // consuming the last-asynchronous-pid job that
                // mark_dead_jobs_as_notified exempts from the bare
                // wait's force-mark (jobs.c:5196) and that
                // settle_bare_wait exists to keep (rubash#2340).
                self.refresh_background_jobs_observed()?;
                // wait.def:238-245 wait_for_any_job + :328-331: a trapped
                // signal interrupts the no-operand wait too, returning
                // 128+sig.
                match self.wait_for_background_pid(pid, false, wait_force)? {
                    WaitPidOutcome::Interrupted(interrupt) => {
                        self.write_buffered_builtin_output(cmd, &[], &wait_stderr)?;
                        return Ok(interrupt);
                    }
                    WaitPidOutcome::Stopped { job_id, .. } => {
                        // GNU jobs.c:2818 wait_for_background_pids: a
                        // stopped job is reported, never waited for
                        // (rubash#1246).
                        writeln!(
                            wait_stderr,
                            "{}wait: warning: job {}[{}] stopped",
                            self.diagnostic_prefix(),
                            job_id,
                            pid
                        )?;
                    }
                    _ => {}
                }
            }
            // rubash#2560: GNU wait_for_background_pids' procsub
            // step (jobs.c:2853-2858, no WAIT_WAITS_FOR_ALL_PROCSUBS
            // in the oracle build): procsub_waitpid on the last
            // procsub child when it is $! — this BLOCKS for a live
            // consumer/producer, which the placeholder sweep below
            // never does (a real `>(...)` consumer lives in
            // background_children, not in the placeholder set).
            if let Some(interrupt) = self.wait_last_procsub_if_last_async()? {
                self.write_buffered_builtin_output(cmd, &[], &wait_stderr)?;
                return Ok(interrupt);
            }
            // rubash#1022: GNU's no-operand wait also reaps finished
            // process substitutions (jobs.c waits the last procsub when it
            // is $!). Completed placeholders are already dead, so the
            // non-blocking sweep only drops their kernel shells — a later
            // `kill -0 $!` then reports ESRCH like GNU's reaped procsub.
            // Pending placeholders (still-open persistent `>(...)`) are
            // left alone: GNU would block, but an unkillable block here
            // could hang the shell, so they stay signallable instead.
            self.sweep_procsub_placeholders();
            // rubash#2340: GNU wait_for_background_pids' tail
            // (jobs.c:2863-2864): mark_dead_jobs_as_notified(1) +
            // cleanup_dead_jobs — every dead job is discarded except,
            // non-interactively, the $! job (jobs.c:5197), whose entry
            // stays listed until the next notification point. Jobs this
            // wait reaped live were already marked by their per-pid pass,
            // so the cleanup here collects them too.
            let force_all = self.invocation_interactive();
            self.shell_state
                .job_table
                .settle_bare_wait(self.shell_state.last_background_pid, force_all);
            self.write_buffered_builtin_output(cmd, &[], &wait_stderr)?;
            // Bash's no-operand wait reports success after waiting for all
            // current jobs; individual statuses require an explicit operand.
            return Ok(0);
        }

        if !bg_operands.is_empty()
            && bg_operands.iter().any(|operand| {
                // rubash#2777: a retired `%N` (job already notified
                // and cleaned up, status saved in `completed_statuses`)
                // counts as resolvable for the operand-wait route —
                // the live-table check alone would drop it to the
                // single-word fallback below, which can only answer
                // 127. The retired link is consulted only here and
                // inside `wait_for_background_operands`, never by
                // kill/fg/bg.
                self.resolve_background_job(operand).is_some()
                    || self.retired_job_pid_for_wait_operand(operand).is_some()
            })
        {
            // GNU wait.def:338-339: -p binds the pid of the LAST operand
            // waited for (pstat.pid; NO_PID when the last operand
            // failed, leaving the pre-unbound variable unset).
            let wait_var = assign_var
                .clone()
                .map(|name| (name, self.wait_var_arrayref()));

            let status = self.wait_for_background_operands(
                &bg_operands,
                cmd,
                wait_var.as_ref(),
                wait_force,
            )?;
            return Ok(status);
        }

        if cmd.words.len() == 2 {
            match self.resolve_background_job_operand(&cmd.words[1]) {
                JobOperandResolution::Pid(pid) => {
                    match self.wait_for_background_pid(pid, true, wait_force)? {
                        WaitPidOutcome::Status(status) | WaitPidOutcome::Interrupted(status) => {
                            self.write_buffered_builtin_output(cmd, &[], &[])?;
                            return Ok(status);
                        }
                        WaitPidOutcome::Stopped {
                            job_id,
                            stop_signal,
                        } => {
                            // GNU's stopped report rides only the jobspec
                            // path: builtins/wait.def:316 sends `%...`
                            // operands to wait_for_job (jobs.c:3409-3410
                            // warns when the job is stopped), while a
                            // numeric pid goes to wait_for_single_pid
                            // (wait.def:277; jobs.c:2729), which returns
                            // the stop status silently (rubash#2488).
                            let mut stderr = Vec::new();
                            if cmd.words[1].starts_with('%') {
                                writeln!(
                                    stderr,
                                    "{}warning: wait_for_job: job {} is stopped",
                                    self.diagnostic_prefix(),
                                    job_id
                                )?;
                            }
                            self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                            return Ok(128 + stop_signal);
                        }
                        WaitPidOutcome::NotFound => {}
                    }
                }
                JobOperandResolution::Ambiguous => {
                    // GNU wait.def:300-311: a DUP_JOB jobspec is
                    // INVALID_JOB — the get_job_by_name diagnostic is the
                    // whole report (no sh_badjob), status 127.
                    let mut stderr = Vec::new();
                    writeln!(
                        stderr,
                        "{}wait: {}: ambiguous job spec",
                        self.diagnostic_prefix(),
                        jobspec_match_name(&cmd.words[1])
                    )?;
                    self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                    return Ok(127);
                }
                JobOperandResolution::NoMatch => {
                    if let Ok(pid) = cmd.words[1].parse::<u32>() {
                        match self.wait_for_background_pid(pid, true, wait_force)? {
                            WaitPidOutcome::Status(status)
                            | WaitPidOutcome::Interrupted(status) => {
                                self.write_buffered_builtin_output(cmd, &[], &[])?;
                                return Ok(status);
                            }
                            WaitPidOutcome::Stopped { stop_signal, .. } => {
                                // A numeric pid reaches this arm only via
                                // the wait_for_single_pid path
                                // (builtins/wait.def:277): GNU returns the
                                // stop status with no wait_for_job warning
                                // (rubash#2488).
                                self.write_buffered_builtin_output(cmd, &[], &[])?;
                                return Ok(128 + stop_signal);
                            }
                            WaitPidOutcome::NotFound => {}
                        }
                    }
                }
            }
        }

        // Reaching the pure-builtin fallback means no operand resolved.
        // That path cannot see the job table, so ambiguous `%`-specs are
        // diagnosed here — in operand order, mirroring builtins/wait.rs —
        // before it reports the rest (wait.def:294-311 per-operand).
        if bg_operands.iter().any(|operand| operand.starts_with('%')) {
            let mut stderr = Vec::new();
            let mut status = 0;
            for operand in &bg_operands {
                status = match self.resolve_background_job_operand(operand) {
                    JobOperandResolution::Ambiguous => {
                        writeln!(
                            stderr,
                            "{}wait: {}: ambiguous job spec",
                            self.diagnostic_prefix(),
                            jobspec_match_name(operand)
                        )?;
                        127
                    }
                    JobOperandResolution::Pid(_) | JobOperandResolution::NoMatch => {
                        write_wait_operand_error(
                            operand,
                            false,
                            &self.diagnostic_prefix(),
                            &self.error_prefix(),
                            &mut stderr,
                        )?
                    }
                };
                // rubash#2898: wait.def:285-291 WAIT_RETURNs on a
                // digit operand outside pid_t range — later
                // operands are never diagnosed.
                if let crate::builtins::wait::WaitPidClass::BadPid =
                    crate::builtins::wait::classify_wait_pid_operand(operand)
                {
                    break;
                }
            }
            self.write_buffered_builtin_output(cmd, &[], &stderr)?;
            return Ok(status);
        }

        // rubash#2560: a bare wait that reached here (no background
        // jobs to wait for) still runs wait_for_background_pids'
        // procsub step (jobs.c:2853-2858) — settle the last procsub
        // child when it is $! — followed by the delete_procsubs
        // sweep, before the empty wait reports success.
        if cmd.words.len() == 1 {
            if let Some(interrupt) = self.wait_last_procsub_if_last_async()? {
                return Ok(interrupt);
            }
            self.sweep_procsub_placeholders();
            // rubash#2896: bgp_clear (jobs.c:2866) is part of
            // wait_for_background_pids' tail even when the job table
            // is already empty — the main bare-wait arm above only
            // fires while a background entry remains (a preceding
            // line boundary may have retired the waited job's entry),
            // so the clear runs here too, or a status saved by an
            // earlier explicit wait would survive this bare wait.
            self.shell_state.job_table.clear_completed_statuses();
        }

        // The pure-builtin fallback: no operand resolved, so the
        // operands are diagnosed in order, exactly as
        // builtins/wait.rs did — the raw scan operands (a `%` operand
        // was already handled above, so only the pid/badpid arms can
        // fire here, plus the empty-operand success).
        let mut stderr = Vec::new();
        let mut status = 0;
        for operand in &operands {
            status = write_wait_operand_error(
                operand,
                false,
                &self.diagnostic_prefix(),
                &self.error_prefix(),
                &mut stderr,
            )?;
            // rubash#2898: wait.def:285-291 WAIT_RETURNs on a digit
            // operand outside pid_t range — later operands are never
            // diagnosed.
            if let crate::builtins::wait::WaitPidClass::BadPid =
                crate::builtins::wait::classify_wait_pid_operand(operand)
            {
                break;
            }
        }
        self.write_buffered_builtin_output(cmd, &[], &stderr)?;
        Ok(status)
    }

    /// GNU wait.def:156 SET_VFLAGS for the `-p` operand:
    /// VA_NOEXPAND|VA_ONEWORD when array_expand_once is on OR the operand
    /// word itself was a syntactic array reference (W_ARRAYREF;
    /// execute_cmd.c:4370). `name_index` is the operand's index inside
    /// `cmd.words[1..]`; a joined `-pNAME` word can never carry W_ARRAYREF
    /// because `-pA[k]` is not a valid reference.
    /// GNU wait.def:156 SET_VFLAGS bindflags: the element subscript binds
    /// verbatim when ASS_NOEXPAND is set, which follows array_expand_once
    /// alone (VA_ONEWORD from W_ARRAYREF only widens the subscript close
    /// to the last `]`; it does not make the bind verbatim).
    fn wait_var_arrayref(&self) -> bool {
        crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "array_expand_once")
    }

    /// GNU builtin_bind_var_to_int: an element name binds that element with
    /// the operand's flag set (verbatim under VA_NOEXPAND|VA_ONEWORD, else
    /// the deferred expand_subscript_string pass); a scalar name binds the
    /// variable. An undeclared `A[k]` auto-creates the array like
    /// bind_array_element does (assoc for a non-numeric key).
    fn bind_wait_variable(&mut self, name: &str, value: String, arrayref: bool) {
        let Some((base, subscript)) = parse_array_subscript(name) else {
            self.apply_shell_assignment_command("wait", name, value, None);
            return;
        };
        let base = base.to_string();
        let source = if arrayref {
            SubscriptSource::Protected(subscript)
        } else {
            SubscriptSource::ExpandedOnce(subscript)
        };
        let current = self
            .shell_state
            .env_vars
            .get(&base)
            .cloned()
            .unwrap_or_default();
        if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &base)
            || (!is_marked_array_var(&self.shell_state.env_vars, &base)
                && !is_array_storage(&current)
                && !matches!(
                    self.eval_indexed_subscript(source),
                    IndexedSubscript::Index(_)
                ))
        {
            // A nounset trap must abandon, not fall through and write the
            // assoc entry (rubash#639).
            if self.raise_nounset_subscript_abort() {
                return;
            }
            let mut entries = assoc_entries(&current);
            let key = self.resolve_array_subscript(source);
            if let Some(slot) = entries.iter_mut().find(|(entry_key, _)| *entry_key == key) {
                slot.1 = value;
            } else {
                entries.push((key, value));
            }
            self.shell_state
                .env_vars
                .insert(base.clone(), format_assoc_storage(entries));
            if !is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, &base) {
                mark_env_name(&mut self.shell_state.env_vars, ASSOC_VARS, &base);
            }
            return;
        }
        match self.eval_indexed_subscript(source) {
            IndexedSubscript::Index(index) => {
                let mut entries = indexed_array_entries(&current);
                entries.insert(index as usize, value);
                crate::executor::arrays::sync_typed_indexed_array(
                    &mut self.shell_state.variables,
                    base.as_str(),
                    &entries,
                );
                self.shell_state
                    .env_vars
                    .insert(base.clone(), format_indexed_array_storage(entries));
                self.shell_state.env_vars.clear_array_cells_dirty();
                if !is_marked_array_var(&self.shell_state.env_vars, &base) {
                    mark_env_name(&mut self.shell_state.env_vars, ARRAY_VARS, &base);
                }
            }
            _ => {
                // A nounset trap must abandon, not write the scalar fallback
                // (rubash#639).
                if self.raise_nounset_subscript_abort() {
                    return;
                }
                self.apply_shell_assignment_command("wait", name, value, None);
            }
        }
    }

    fn wait_for_background_operands(
        &mut self,
        operands: &[String],
        cmd: &CommandNode,
        wait_var: Option<&(String, bool)>,
        force: bool,
    ) -> Result<i32, ExecuteError> {
        let resolved = operands
            .iter()
            .map(|operand| {
                (
                    operand.clone(),
                    self.resolve_background_job_operand(operand),
                )
            })
            .collect::<Vec<_>>();
        let mut stderr = Vec::new();
        let mut status = 0;
        let mut last_pid = None;

        for (operand, resolution) in resolved {
            // rubash#2898: GNU wait.def:285-291 — a digit operand
            // outside pid_t range is sh_badpid + WAIT_RETURN
            // (EXECUTION_FAILURE) the moment its turn comes: earlier
            // operands have already waited (above), later ones are
            // never looked at.
            if let crate::builtins::wait::WaitPidClass::BadPid =
                crate::builtins::wait::classify_wait_pid_operand(&operand)
            {
                write_wait_operand_error(
                    &operand,
                    false,
                    &self.diagnostic_prefix(),
                    &self.error_prefix(),
                    &mut stderr,
                )?;
                self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                return Ok(1);
            }
            let pid = match resolution {
                JobOperandResolution::Pid(pid) => pid,
                JobOperandResolution::Ambiguous => {
                    // GNU wait.def:300-311: DUP_JOB is INVALID_JOB — the
                    // get_job_by_name diagnostic is the whole report,
                    // status 127 (POSIX 4.70.2).
                    writeln!(
                        stderr,
                        "{}wait: {}: ambiguous job spec",
                        self.diagnostic_prefix(),
                        jobspec_match_name(&operand)
                    )?;
                    status = 127;
                    last_pid = None;
                    continue;
                }
                JobOperandResolution::NoMatch => {
                    // rubash#2777: a numeric `%N` whose job already
                    // left the live table at notification cleanup
                    // falls back to the retained link — see
                    // `retired_job_pid_for_wait_operand`. A pid
                    // recovered this way still flows through
                    // `wait_for_background_pid`, so a wiped saved
                    // status lands in its NotFound arm (127) exactly
                    // where GNU has no record.
                    match self.retired_job_pid_for_wait_operand(&operand) {
                        Some(pid) => {
                            // rubash#2777 R2: an operand wait that
                            // reaches the saved status through the
                            // retired link consumes it, matching GNU
                            // wait_for_job (jobs.c:3434-3437 marks the
                            // slot J_NOTIFIED after answering) — a
                            // second `wait %N` must answer 127.
                            if let Some(job_id) = operand
                                .strip_prefix('%')
                                .and_then(|body| body.parse::<u32>().ok())
                            {
                                self.shell_state
                                    .job_table
                                    .completed_job_pids
                                    .remove(&job_id);
                            }
                            pid
                        }
                        None => {
                            status = write_wait_operand_error(
                                &operand,
                                false,
                                &self.diagnostic_prefix(),
                                &self.error_prefix(),
                                &mut stderr,
                            )?;
                            last_pid = None;
                            continue;
                        }
                    }
                }
            };
            match self.wait_for_background_pid(pid, true, force)? {
                WaitPidOutcome::Interrupted(interrupt_status) => {
                    self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                    return Ok(interrupt_status);
                }
                WaitPidOutcome::Stopped {
                    job_id,
                    stop_signal,
                } => {
                    // GNU reports a stopped job only for `%...`
                    // operands: wait.def:316 routes them to
                    // wait_for_job (jobs.c:3409-3410 warns), while a
                    // numeric pid takes wait_for_single_pid
                    // (wait.def:277), which returns the stop status
                    // 128+sig silently and without blocking
                    // (rubash#1246, rubash#2488).
                    if operand.starts_with('%') {
                        writeln!(
                            stderr,
                            "{}warning: wait_for_job: job {} is stopped",
                            self.diagnostic_prefix(),
                            job_id
                        )?;
                    }
                    status = 128 + stop_signal;
                    last_pid = Some(pid);
                }
                WaitPidOutcome::Status(wait_status) => {
                    status = wait_status;
                    last_pid = Some(pid);
                }
                WaitPidOutcome::NotFound => {
                    status = write_wait_operand_error(
                        &operand,
                        false,
                        &self.diagnostic_prefix(),
                        &self.error_prefix(),
                        &mut stderr,
                    )?;
                    last_pid = None;
                }
            }
        }

        if let (Some((wait_var, arrayref)), Some(pid)) = (wait_var, last_pid) {
            self.bind_wait_variable(wait_var, pid.to_string(), *arrayref);
        }
        self.write_buffered_builtin_output(cmd, &[], &stderr)?;
        Ok(status)
    }

    /// First completed job among the `wait -n` candidates, in job-table
    /// order (GNU jobs.c:3456 wait_for_any_job scans slots, not the operand
    /// list). An empty candidate list means "any background job".
    fn first_completed_wait_candidate(&self, candidates: &[u32]) -> Option<(u32, i32)> {
        for job in self.shell_state.job_table.jobs.values() {
            if !job.background {
                continue;
            }
            let Some(pid) = job.pids.last().copied() else {
                continue;
            };
            if !candidates.is_empty() && !candidates.contains(&pid) {
                continue;
            }
            if let Some(status) = self.shell_state.job_table.completed_statuses.get(&pid) {
                return Some((pid, *status));
            }
        }
        // Numeric operands may name a saved reaped pid whose job entry is
        // already gone (bgpids; wait.def check_nonjobs).
        for pid in candidates {
            if let Some(status) = self.shell_state.job_table.completed_statuses.get(pid) {
                return Some((*pid, *status));
            }
        }
        // GNU jobs.c wait_for_any_job scans the jobs table first and the
        // procsubs list second: an operand-less `wait -n` also reports a
        // finished process substitution (rubash#1022: `echo x > >(exit 9);
        // wait -n` returns 9 on GNU). Oldest first — pids grow
        // monotonically, so the minimum is the earliest-registered
        // still-completed placeholder.
        if candidates.is_empty() {
            if let Some(pid) = self
                .shell_state
                .job_table
                .procsub_placeholders
                .iter()
                .copied()
                .filter(|pid| {
                    self.shell_state
                        .job_table
                        .completed_statuses
                        .contains_key(pid)
                })
                .min()
            {
                if let Some(status) = self.shell_state.job_table.completed_statuses.get(&pid) {
                    return Some((pid, *status));
                }
            }
        }
        None
    }

    /// GNU execute_cmd.c:2975-2983 REAP(): after each loop body the shell
    /// silently reaps dead jobs when it is non-interactive or job control is
    /// off — `for/while/until/select/(( ;; ))` iterations call this.
    pub(in crate::executor) fn reap_dead_jobs_after_loop_body(&mut self) {
        // GNU execute_cmd.c:3267 REAP() runs once per loop iteration; an
        // empty table makes the scan plus cleanup below no-ops, so skip the
        // consults too. Any `&` spawn restores the full path next iteration.
        let interactive = self.invocation_interactive();
        let job_control =
            crate::builtins::set::shell_option_enabled(&self.shell_state.env_vars, "monitor");
        if interactive && job_control {
            return;
        }
        if !self.shell_state.job_table.jobs.is_empty() {
            self.shell_state
                .job_table
                .reap_dead_jobs(self.shell_state.last_background_pid);
        }
        // rubash#2053: GNU's reap_dead_jobs disposes dead coprocs in
        // the same motion (jobs.c cleanup_dead_jobs -> coproc_reap),
        // so a loop iteration is a coproc disposal point too: a death
        // recorded by the sweep is retired here, before the next
        // iteration's commands expand. Without this arm a dead
        // coproc's vars survived an entire builtin-only loop, where
        // GNU tears them down per iteration (execute_cmd.c REAP() at
        // :3105/:3267/:3606/:3838).
        if !self.shell_state.coproc_names.is_empty() || !self.pending_coproc_retirements.is_empty()
        {
            let _ = self.refresh_background_jobs();
            let _ = self.apply_pending_job_completions(true, false);
            self.flush_pending_coproc_retirements();
        }
    }

    /// Reap one forked procsub placeholder (rubash#1022). Returns true when
    /// the pid is no longer a live placeholder (reaped now, or already gone
    /// — ECHILD). Non-placeholder pids are never touched.
    pub(in crate::executor) fn reap_procsub_placeholder(&mut self, pid: u32, block: bool) -> bool {
        if !self
            .shell_state
            .job_table
            .procsub_placeholders
            .contains(&pid)
        {
            return false;
        }
        #[cfg(unix)]
        {
            let mut status = 0;
            let flags = if block { 0 } else { libc::WNOHANG };
            // SAFETY: waitpid on a direct-child pid is async-signal-safe;
            // the status word is a stack local. Only the placeholder set's
            // pids are ever passed, so no foreign or runtime-owned child
            // (background_children handles) can be reaped here.
            let reaped = unsafe { libc::waitpid(pid as libc::pid_t, &mut status, flags) };
            if reaped == pid as libc::pid_t
                || (reaped < 0
                    && std::io::Error::last_os_error().raw_os_error() == Some(libc::ECHILD))
            {
                self.shell_state.job_table.procsub_placeholders.remove(&pid);
                return true;
            }
            return false;
        }
        #[cfg(not(unix))]
        {
            let _ = block;
            // Placeholders are only forked on unix; drop the stale entry so
            // a cross-platform state clone never sticks.
            self.shell_state.job_table.procsub_placeholders.remove(&pid);
            true
        }
    }

    /// Reap completed procsub placeholders (rubash#1022). Only the bare
    /// `wait` uses this: GNU's no-operand wait reaps finished process
    /// substitutions too (jobs.c waits the last procsub when it is `$!`),
    /// so afterwards `kill -0` reports ESRCH like GNU's reaped procsub.
    /// Pending placeholders (no recorded status — a still-open persistent
    /// `>(...)`) are never swept: the forked zombie is the only liveness
    /// proof until close completes them, mirroring GNU's live tee. The
    /// per-command refresh deliberately does NOT sweep: with /dev/fd pipes
    /// GNU's output-procsub children outlive the creating command, so an
    /// older `$!` stays signallable until a wait consumes it.
    pub(in crate::executor) fn sweep_procsub_placeholders(&mut self) {
        if self.shell_state.job_table.procsub_placeholders.is_empty() {
            return;
        }
        let candidates: Vec<u32> = self
            .shell_state
            .job_table
            .procsub_placeholders
            .iter()
            .copied()
            .filter(|pid| {
                self.shell_state
                    .job_table
                    .completed_statuses
                    .contains_key(pid)
            })
            .collect();
        for pid in candidates {
            self.reap_procsub_placeholder(pid, false);
        }
    }

    /// rubash#2560: the bare wait's procsub step — GNU
    /// wait_for_background_pids (jobs.c:2853-2858): without
    /// WAIT_WAITS_FOR_ALL_PROCSUBS (the oracle build does not
    /// define it), only the LAST procsub child is waited, and only
    /// when it is also the last asynchronous pid ($!):
    /// procsub_waitpid (jobs.c:1131) blocks in wait_for for it.
    /// Returns Some(status) when a trapped signal interrupted the
    /// block, mirroring the per-job pass's interrupt arm.
    fn wait_last_procsub_if_last_async(&mut self) -> Result<Option<i32>, ExecuteError> {
        let Some(procsub_pid) = self.shell_state.last_procsub_pid else {
            return Ok(None);
        };
        if self.shell_state.last_background_pid != Some(procsub_pid) {
            return Ok(None);
        }
        if !self.background_children.contains_key(&procsub_pid) {
            // Already reaped and recorded, or a fork placeholder
            // whose recorded status the placeholder sweep settles:
            // procsub_waitpid returns the recorded status at once.
            return Ok(None);
        }
        match self.wait_for_background_pid(procsub_pid, false, false)? {
            WaitPidOutcome::Interrupted(status) => Ok(Some(status)),
            _ => Ok(None),
        }
    }

    /// Queue the stderr notice for a child that died by a signal
    /// (rubash#229). The notice itself prints at the next reader
    /// boundary (report_pending_signal_notices), mirroring GNU
    /// parse.y shell_getc -> notify_and_cleanup -> jobs.c:4543
    /// notify_of_job_status.
    pub(crate) fn note_child_signal_death(
        &self,
        pid: u32,
        signal: i32,
        command: String,
        foreground: bool,
    ) {
        if signal <= 0 {
            return;
        }
        self.pending_signal_notices
            .borrow_mut()
            .push((pid, signal, command, foreground));
    }

    /// Print a foreground child's signal-death notice synchronously
    /// at its wait (rubash#2769): GNU's wait_for calls
    /// notify_and_cleanup for the dead foreground job before returning
    /// (jobs.c:3385), so the notice is stamped with the line the reader
    /// is on at the wait — the dying command's own line, or its
    /// enclosing compound's end line (the ambient line) — and prints
    /// before the next command's output. Queueing it for the reader
    /// boundary instead stamped it with the next command's line and
    /// printed it after that command ran. The notice goes through the
    /// shared emit core (format + mark notified + cleanup + fd-2
    /// write), so a later boundary flush never re-prints it.
    pub(crate) fn print_fg_signal_notice_now(
        &mut self,
        pid: u32,
        signal: i32,
        command: String,
    ) -> Result<(), ExecuteError> {
        if signal <= 0 {
            return Ok(());
        }
        let Some(line) = self.ambient_line.get() else {
            return self.emit_signal_notices(vec![(pid, signal, command, true)]);
        };
        let previous = self
            .shell_state
            .env_vars
            .get("__RUBASH_CURRENT_LINE")
            .cloned();
        self.set_current_line_value(line);
        let result = self.emit_signal_notices(vec![(pid, signal, command, true)]);
        match previous {
            Some(value) => {
                self.shell_state
                    .env_vars
                    .insert("__RUBASH_CURRENT_LINE".to_string(), value);
            }
            None => {
                self.shell_state.env_vars.remove("__RUBASH_CURRENT_LINE");
            }
        }
        result
    }

    /// Command text for a foreground child's signal-death notice
    /// (rubash#229). GNU prints the dying process's own job-table command —
    /// `print_pipeline`'s `p->command` (jobs.c:2115) via `pretty_print_job`
    /// (jobs.c:2172) — not a re-quoted argv. Whose command that is depends
    /// on which job table owns the process: a member killed inside a
    /// foreground subshell is a plain job of the SUBSHELL's table, whose
    /// command is the member's own printed text (execute_cmd.c:2777
    /// append_process); the subshell PROCESS itself (the `exec` form, or a
    /// killed background subshell job) is a job of the PARENT's table, whose
    /// command is the whole `( ... )` text (execute_cmd.c:701 make_child
    /// stores `make_command_string(command)`). Rubash runs subshells flat,
    /// so both shapes reach this one accessor; it must NOT wrap a member's
    /// text in parens — that fabricates the parent's view for the inner
    /// shell's job (rubash#2697).
    /// __RUBASH_LAST_COMMAND already holds the right source for both: the
    /// member's own text for a member death, the whole subshell source for a
    /// layer death (the layer-death caller reaches this after the state
    /// restore, where the stored text is the enclosing `( ... )`). The
    /// expanded `cmd`'s words no longer match their WordMetadata (the
    /// raw-vs-value filter fails and every word falls into the single-quote
    /// fallback), so prefer the stored text and keep
    /// bash_command_source_text as the shape-preserving fallback.
    ///
    /// The fork-optimization split (execute_cmd.c:1799-1806): when the
    /// enclosing user `( )` body is a single simple command, GNU runs it in
    /// the subshell process itself, so the dying process is the PARENT's
    /// job and its command text is the whole `( ... )`
    /// (execute_cmd.c:701 make_child) — wrap the member text the flat
    /// emulation carries (rubash#2236). A multi-command body forks its
    /// members into the subshell's own table, whose jobs carry the bare
    /// member text (execute_cmd.c:2777 append_process — rubash#2697), so
    /// the flag stays clear and no wrap is added. A layer death passes the
    /// `( ... )` node itself and its stored text is already the whole job
    /// command, so it is never re-wrapped.
    pub(crate) fn signal_notice_command_text(&self, cmd: &CommandNode) -> String {
        let text = if let Some(text) = self
            .shell_state
            .env_vars
            .get("__RUBASH_LAST_COMMAND")
            .filter(|text| !text.is_empty())
        {
            text.clone()
        } else {
            bash_command_source_text(cmd)
        };
        if self.shell_state.subshell_body_no_fork.get() && cmd.subshell_command.is_none() {
            format!("( {text} )")
        } else {
            text
        }
    }

    /// Print queued signal-death notices to stderr (GNU jobs.c:4625-4652
    /// notify_of_job_status JDEAD handling, driven at the reader boundary by
    /// parse.y shell_getc — the notify fires when the reader pulls the
    /// next list, never between the commands of one list).
    /// Shapes, with config-top.h defining
    /// both DONT_REPORT_SIGPIPE and DONT_REPORT_SIGTERM:
    /// - untrapped, not INT/TERM/PIPE (branch 1): `name: line N: ` +
    ///   pretty_print_job(JLIST_NONINTERACTIVE) -> `%5ld pid`, one space,
    ///   signal description padded to LONGEST_SIGNAL_DESC (jobs.h:43 = 27),
    ///   command;
    /// - otherwise, FOREGROUND jobs (branch 2): print_pipeline
    ///   JLIST_STANDARD -> description padded to 27, command (this is where
    ///   a foreground TERM death lands);
    /// - background TERM/INT/PIPE or trapped deaths: silent.
    pub(crate) fn report_pending_signal_notices(&mut self) -> Result<(), ExecuteError> {
        let notices = std::mem::take(&mut *self.pending_signal_notices.borrow_mut());
        self.emit_signal_notices(notices)
    }

    /// Reader-boundary variant (rubash#4288): a notice printed at the
    /// reader pull retires its job outright. GNU's pull-driven
    /// notify_and_cleanup (parse.y shell_getc) deletes the row in the
    /// same pass, so a `wait %N` in the list being read finds no
    /// record and answers 127 — oracle-verified for
    /// `kill -KILL %1; sleep 0.3; wait %1`, where the death was
    /// observed by the intervening foreground wait and the notice
    /// prints at the wait's own pull. The #2777 retained link must
    /// therefore NOT be populated by this pass; it remains in place
    /// for retirements driven mid-list (the `jobs` builtin's notify,
    /// a wait's own tail cleanup), where a following wait in the
    /// same list is the reap's peer.
    pub(crate) fn report_pending_signal_notices_no_link(&mut self) -> Result<(), ExecuteError> {
        let notices = std::mem::take(&mut *self.pending_signal_notices.borrow_mut());
        self.emit_signal_notices_with_link(notices, false)
    }

    /// Shared print/mark/cleanup/write core of the notice reports:
    /// format, mark exactly the printed pids J_NOTIFIED (rubash#2698),
    /// retire notified dead jobs (rubash#2896 — only a pass that
    /// actually printed retires), and write through the shell's
    /// current fd-2 binding (rubash#2929).
    fn emit_signal_notices(
        &mut self,
        notices: Vec<(u32, i32, String, bool)>,
    ) -> Result<(), ExecuteError> {
        self.emit_signal_notices_with_link(notices, true)
    }

    fn emit_signal_notices_with_link(
        &mut self,
        notices: Vec<(u32, i32, String, bool)>,
        retain_link: bool,
    ) -> Result<(), ExecuteError> {
        // rubash#3637: GNU jobs.c:4570 notify_of_job_status prints only
        // when IS_NOTIFIED (job) == 0 — a job `jobs` (or an earlier
        // notify point) already reported is never announced again. Drop
        // such notices here, on the boundary / stream-end / `jobs`
        // flush path. The wait drain routes through
        // format_signal_notices directly and deliberately bypasses
        // this filter: wait IS the notify point (jobs.c:3385), and its
        // own bookkeeping marks the waited job notified before the
        // drain runs. A pid with no job entry still prints (foreground
        // notices carry the shell's own pid, not a job-table pid).
        let notices: Vec<(u32, i32, String, bool)> = notices
            .into_iter()
            .filter(|(pid, _, _, _)| {
                !self
                    .shell_state
                    .job_table
                    .pid_to_job
                    .get(pid)
                    .and_then(|job_id| self.shell_state.job_table.jobs.get(job_id))
                    .is_some_and(|job| job.notified)
            })
            .collect();
        let (out, printed_pids) = self.format_signal_notices(notices);
        // rubash#2698: record the notification on the job table —
        // notify_of_job_status marks J_NOTIFIED as it prints, and
        // cleanup_dead_jobs (including the pass inside a following
        // `jobs` listing) retires a dead+notified entry. Without the
        // mark the entry survived its own notice and `jobs` listed
        // the death a second time.
        for pid in &printed_pids {
            self.shell_state.job_table.mark_job_notified_by_pid(*pid);
        }
        // rubash#2896: the cleanup rides ONLY a pass that actually
        // printed a notice. GNU's notify_and_cleanup is driven by
        // read_command — once per freshly read LIST (parse.y shell_getc) —
        // never between the commands of one list, so a job a `wait`
        // just consumed (marked J_NOTIFIED by wait_for_job,
        // jobs.c:3434-3437) survives the rest of the list and a
        // repeated `wait %1` in the same list still resolves it; its
        // entry is deleted inside the NEXT wait's own tail cleanup
        // (jobs.c:3385) or at the next list boundary.
        if !printed_pids.is_empty() {
            if retain_link {
                self.shell_state.job_table.cleanup_dead_jobs();
            } else {
                self.shell_state.job_table.cleanup_dead_jobs_no_link();
            }
        }
        if !out.is_empty() {
            // rubash#2929: the notice is a SHELL diagnostic, not a
            // command's output — it goes through the shell's current
            // fd-2 binding (an `exec 2> file` redirect, `2>&1`, or a
            // closed stderr), the way GNU's dup2'd process fd 2
            // carries it. The previous raw-fd write bypassed the fd
            // table and escaped every `exec 2>` redirect. Errors are
            // swallowed (GNU ignores the failed fprintf).
            self.write_diagnostic_fd2(out.as_bytes());
        }
        Ok(())
    }

    /// Print queued signal-death notices stamped with `line`
    /// (rubash#2928): GNU's notify fires when the reader pulls the
    /// next list, so the stamp is the line being read, not the line
    /// that just finished. The current line is swapped for the flush
    /// and restored after, so no later command sees the read line.
    /// A no-op on an empty queue (no line churn).
    pub(crate) fn report_pending_signal_notices_at_line(
        &mut self,
        line: usize,
    ) -> Result<(), ExecuteError> {
        if self.pending_signal_notices.borrow().is_empty() {
            return Ok(());
        }
        let previous = self
            .shell_state
            .env_vars
            .get("__RUBASH_CURRENT_LINE")
            .cloned();
        self.set_current_line_value(line);
        let result = self.report_pending_signal_notices_no_link();
        match previous {
            Some(value) => {
                self.shell_state
                    .env_vars
                    .insert("__RUBASH_CURRENT_LINE".to_string(), value);
            }
            None => {
                self.shell_state.env_vars.remove("__RUBASH_CURRENT_LINE");
            }
        }
        result
    }

    /// Take only the queued notices matching `foreground`, leaving the
    /// rest queued (rubash#2928 stream-end stamp split: a foreground
    /// death is stamped with the last command's line, a background
    /// death with the EOF pull's line, one past it).
    pub(crate) fn report_pending_signal_notices_foreground(
        &mut self,
        foreground: bool,
    ) -> Result<(), ExecuteError> {
        let matching: Vec<(u32, i32, String, bool)> = {
            let mut queue = self.pending_signal_notices.borrow_mut();
            let mut matching = Vec::new();
            let mut index = 0;
            while index < queue.len() {
                if queue[index].3 == foreground {
                    matching.push(queue.remove(index));
                } else {
                    index += 1;
                }
            }
            matching
        };
        self.emit_signal_notices(matching)
    }

    /// Stamped + foreground-filtered report (rubash#2928): the
    /// stream-end flush prints foreground notices at `line` and
    /// background notices at `line + 1`. A no-op when no notice of
    /// that face is queued.
    pub(crate) fn report_pending_signal_notices_at_line_foreground(
        &mut self,
        line: usize,
        foreground: bool,
    ) -> Result<(), ExecuteError> {
        if !self
            .pending_signal_notices
            .borrow()
            .iter()
            .any(|notice| notice.3 == foreground)
        {
            return Ok(());
        }
        let previous = self
            .shell_state
            .env_vars
            .get("__RUBASH_CURRENT_LINE")
            .cloned();
        self.set_current_line_value(line);
        let result = self.report_pending_signal_notices_foreground(foreground);
        match previous {
            Some(value) => {
                self.shell_state
                    .env_vars
                    .insert("__RUBASH_CURRENT_LINE".to_string(), value);
            }
            None => {
                self.shell_state.env_vars.remove("__RUBASH_CURRENT_LINE");
            }
        }
        result
    }

    /// Drop queued BACKGROUND signal-death notices (rubash#2928): a
    /// `-c` string has no second read after its last list, so GNU
    /// never prints them (parse.y shell_getc has no next pull).
    /// Foreground notices stay: GNU reports those synchronously from
    /// wait_for (jobs.c:3385). Called by the binary's `-c` driver
    /// before finish_shell; library `Session::run` callers keep the
    /// notices for the host's next read.
    pub fn drop_pending_background_signal_notices(&mut self) {
        self.pending_signal_notices
            .borrow_mut()
            .retain(|notice| notice.3);
    }

    /// Render the stop notice for a job the job-control wait just
    /// observed stopping (rubash#2398), in the shape GNU's
    /// notify_of_job_status uses for a freshly stopped job — the
    /// `jobs` short line (jobs.c:2207 pretty_print_job: `[%d]%c `,
    /// state padded to LONGEST_SIGNAL_DESC 27):
    /// `[1]+  Stopped                  sleep 30`. The waits print it
    /// synchronously, where GNU's wait_for reports the foreground
    /// job's stop as the wait completes (jobs.c:3385's
    /// notify_and_cleanup inside wait_for) — the command-boundary
    /// flush above runs a command later than the prompt this notice
    /// precedes. None when the job is no longer stopped.
    pub(in crate::executor) fn format_stopped_job_notice(&self, pid: u32) -> Option<String> {
        let job = self
            .shell_state
            .job_table
            .pid_to_job
            .get(&pid)
            .and_then(|job_id| self.shell_state.job_table.jobs.get(job_id))?;
        if job.state != crate::jobs::ProcessState::Stopped {
            return None;
        }
        let marker = if self.shell_state.job_table.current_job() == Some(job.id) {
            '+'
        } else if self.shell_state.job_table.previous_job() == Some(job.id) {
            '-'
        } else {
            ' '
        };
        Some(format!(
            "[{}]{}  {:<27}{}\n",
            job.id, marker, "Stopped", job.command
        ))
    }

    /// End-of-stream notification step (rubash#1853). The reader-level
    /// flush only runs when a NEXT list is pulled, so a signal death in
    /// the stream's LAST command — a foreground child, or a background
    /// child reaped during that command's foreground wait — never reached
    /// stderr before the shell exited. GNU prints it without a following
    /// command: wait_for calls notify_and_cleanup for the dead foreground
    /// job as the wait completes (jobs.c:3385), and
    /// maybe_print_job_notifications prints whenever the shell is not
    /// interactive (jobs.c:4723-4728), background deaths included.
    /// The drivers' shared finish path therefore replays the reap +
    /// report half of the boundary step once at stream end, before
    /// the EXIT trap runs (GNU's notice precedes run_exit_trap).
    /// rubash#2928: the two faces carry different stamps — a foreground
    /// death is stamped with the last command's line (the wait's own
    /// line), a background death with the EOF pull's line, one past it
    /// (parse.y shell_getc). The `-c` shape drops its background
    /// entries before finish_shell (no second pull exists there).
    /// Order caveat: foreground notices print before background ones
    /// here, so an interleaved multi-notice queue loses its
    /// chronological order at stream end (unpinned corner).
    pub(crate) fn flush_job_notifications_at_stream_end(&mut self) -> Result<(), ExecuteError> {
        self.refresh_background_jobs()?;
        // Stream end is the final disposal point (GNU coproc_flush
        // disposes unconditionally at shell exit): retire whatever
        // completions were recorded but never reached a disposal
        // point during the stream.
        self.flush_pending_coproc_retirements();
        let line = self
            .shell_state
            .env_vars
            .get("__RUBASH_CURRENT_LINE")
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(1);
        self.report_pending_signal_notices_at_line_foreground(line, true)?;
        self.report_pending_signal_notices_at_line_foreground(line + 1, false)?;
        Ok(())
    }

    /// Format queued signal-death notices exactly as
    /// report_pending_signal_notices prints them at the command
    /// boundary. Split out so execute_wait can route the notices ITS
    /// reap produced through the wait command's own fd-2 binding
    /// (rubash#1303). Also returns the pids whose notice was actually
    /// printed: printing a job's death notice IS its notification
    /// (jobs.c:4625-4652 notify_of_job_status marks J_NOTIFIED as it
    /// prints), and the callers record that mark so the next
    /// cleanup_dead_jobs retires the entry (rubash#2698 — a killed
    /// job whose notice had printed was still listed by `jobs`,
    /// because the queue's print never reached the job table).
    fn format_signal_notices(&self, notices: Vec<(u32, i32, String, bool)>) -> (String, Vec<u32>) {
        // Signal numbers are the invariant Linux/MSVC values (libc is a
        // unix-only dependency, and job_builtins.rs compiles on both).
        const SIGINT: i32 = 2;
        const SIGPIPE: i32 = 13;
        const SIGTERM: i32 = 15;
        let mut out = String::new();
        let mut printed_pids = Vec::new();
        for (pid, signal, command, foreground) in notices {
            // jobs.c:4628-4638: INT is never reported; PIPE via
            // DONT_REPORT_SIGPIPE (config-top.h:46).
            if signal == SIGINT || signal == SIGPIPE {
                continue;
            }
            let trapped = super::trap_exec::signal_trap_name(signal).is_some_and(|name| {
                crate::builtins::trap::active_trap_action_ref(&self.shell_state.env_vars, &name)
                    .is_some()
            });
            let description = crate::signals::signal_death_description(signal);
            let padding = 27usize.saturating_sub(description.chars().count());
            if !trapped && signal != SIGTERM {
                // Branch 1 (jobs.c:4625-4641): the "name: line N: PID desc
                // cmd" shape. The stamp is GNU's line_number at the
                // moment the notice prints: the ambient line for a
                // foreground death (wait_for's notify, jobs.c:3385 —
                // the dying command's own line, or its enclosing
                // compound's end line), the next command's line for a
                // background death (the boundary pull, parse.y:2533).
                // The two faces are stamped by their own callers
                // (print_fg_signal_notice_now / the at_line reports);
                // this formatter only renders the swapped-in line.
                out.push_str(&self.diagnostic_prefix());
                out.push_str(&format!("{pid} {description}"));
                out.push_str(&" ".repeat(padding));
                out.push_str(&command);
                out.push('\n');
                printed_pids.push(pid);
            } else if foreground {
                // Branch 2 (jobs.c:4640-4651): bare description + command.
                out.push_str(&description);
                out.push_str(&" ".repeat(padding));
                out.push_str(&command);
                out.push('\n');
                printed_pids.push(pid);
            }
            // Background TERM/trapped deaths print nothing — and are
            // NOT notified: their job stays listed until a listing or
            // a wait reports it, exactly as in GNU.
        }
        (out, printed_pids)
    }

    /// Per-command boundary reap of background children (GNU's
    /// notify_and_cleanup -> cleanup_dead_jobs cadence, jobs.c:3642 ->
    /// :1303): every finished child is marked completed, and a finished
    /// coproc is disposed the way coproc_reap disposes it — vars unbound,
    /// endpoints closed (execute_cmd.c:2166 coproc_dispose, :2450
    /// coproc_unsetvars). rubash#1023: GNU consults nothing about the next
    /// command's redirects, so a dead coproc's `name`/`name_PID` are gone
    /// before that command expands.
    pub(in crate::executor) fn refresh_background_jobs(&mut self) -> Result<(), ExecuteError> {
        self.refresh_background_jobs_impl(false, false)
    }

    /// The wait/fg form: an explicit wait observes reap state
    /// unconditionally (GNU wait_for blocks in waitchld for its
    /// operands), so deferred completions apply at once.
    pub(in crate::executor) fn refresh_background_jobs_observed(
        &mut self,
    ) -> Result<(), ExecuteError> {
        self.refresh_background_jobs_impl(true, false)
    }

    /// The operand-wait form (rubash#2539): like the observed
    /// refresh, but under GNU wait_for's recorded-state gate
    /// (jobs.c:3064 wait_for): waitchld is consulted only for
    /// children/jobs recorded RUNNING, so for a job recorded STOPPED
    /// neither a pending SIGCONT publication nor a pending death
    /// completion may land during the wait's own refresh — the wait
    /// answers 128+WSTOPSIG from the recorded state (jobs.c:3255)
    /// and prints no death notice. The held state lands at the next
    /// ordinary notification point instead.
    ///
    /// The gate is scoped to NON-interactive invocation (GNU
    /// 5.3.20 probes, 2026-11-02): in a script, a stopped job that
    /// is CONT+KILLed or plain KILLed on an earlier line still
    /// answers 147 to the next line's wait — script lines give
    /// waitchld no recording opportunity before wait_for's gate
    /// evaluates. An interactive shell blocks in the reader
    /// between commands and its SIGCHLD handler records every
    /// pending change there, so the same lines interactively
    /// answer 137 (the death is already recorded when the wait
    /// runs) — interactively the ungated observed refresh is the
    /// faithful emulation of that recording point. A foreground
    /// wait between the kill and the wait is a recording point in
    /// both modes and is unaffected (the state lands at that
    /// refresh, before the wait's own).
    pub(in crate::executor) fn refresh_background_jobs_observed_for_wait(
        &mut self,
    ) -> Result<(), ExecuteError> {
        self.refresh_background_jobs_impl(true, !self.invocation_interactive())
    }

    /// Record that this executor blocked in wait() for a foreground
    /// external process — one of GNU's reap observation points
    /// (wait_for reaps background children while it blocks,
    /// jobs.c:3064) AND one of its coproc disposal points (the
    /// notify_and_cleanup inside wait_for, jobs.c:3385): both marks
    /// move.
    pub(in crate::executor) fn note_foreground_wait(&self) {
        self.foreground_wait_count
            .set(self.foreground_wait_count.get() + 1);
        self.disposal_wait_count
            .set(self.disposal_wait_count.get() + 1);
    }

    /// Record that a blocking builtin (a `read` whose descriptor is
    /// a pipe) handed the SIGCHLD handler a synchronous window: the
    /// reap RECORDS collected in that window publish at the next
    /// boundary refresh, exactly as after a foreground wait — but
    /// GNU disposal does NOT follow a builtin (rubash#2053: a
    /// blocking `read` is not a wait_for, and cleanup_dead_jobs runs
    /// from wait_for/stop_pipeline/REAP points, never from a
    /// builtin's return). Only the publication mark moves; the
    /// disposal mark does not, so the boundary refresh records the
    /// deaths without retiring any coproc over them.
    pub(in crate::executor) fn note_blocking_read(&self) {
        self.foreground_wait_count
            .set(self.foreground_wait_count.get() + 1);
    }

    /// A whole-command emulation (external file builtins, host
    /// handler, same-shell script, /bin/echo stand-in) just ran a
    /// command GNU executes as a forked child: its completion is the
    /// same reap/disposal observation point as that child's wait_for
    /// (jobs.c:3064/3385), exactly like the emulated sleep fast path
    /// in command_dispatch_primary. Without the mark, a coproc death
    /// during an emulated `cat` would never reach a disposal point
    /// (rubash#2053).
    pub(in crate::executor) fn note_emulated_foreground_wait(&self) {
        self.note_foreground_wait();
    }

    fn refresh_background_jobs_impl(
        &mut self,
        force_observe: bool,
        wait_gate: bool,
    ) -> Result<(), ExecuteError> {
        // part_036 (jobs.c waitchld lag): a reap becomes VISIBLE in the
        // job table only at a GNU observation point — the shell blocked
        // in wait() for a foreground process (wait_for's waitchld,
        // jobs.c:3064), an explicit wait/fg, or job control live on a
        // terminal. A bare reader advance is NOT one: GNU 5.3.20 lists
        // a jobspec-killed job as Running after `kill` + `echo` + `jobs`
        // with no foreground wait in between, and prints no death
        // notice for it either (rubash#2769 oracle probes) — the death
        // is recorded only when waitchld runs or the SIGCHLD handler
        // happens to fire, which in a script is a race, not a boundary.
        // Between observation points (a stretch of builtins inside one
        // read) `jobs` keeps showing the pre-death state, and a death
        // reaped there is stashed, not applied — it becomes visible at
        // the next observation point, or once the SIGCHLD-delivery
        // aging below has elapsed (see apply_pending_job_completions).
        let mark = (
            self.execute_generation.get(),
            self.reader_command_line.get(),
            self.foreground_wait_count.get(),
        );
        let prev_mark = self.reap_prev_mark.get();
        // rubash#2529: the reader-boundary cleanup below keys on the
        // run/line components only — GNU's read_command boundary is
        // per freshly read list, never between one list's elements.
        let line_advanced = mark.0 != prev_mark.0 || mark.1 != prev_mark.1;
        // rubash#1607/#1612/#2769: publication of the shell's own kill
        // state marks and visibility of reaped completions use ONE
        // event set — a mere reader-line advance publishes neither
        // (kill -STOP, one intervening builtin, then `jobs` still shows
        // Running — #1607; kill -KILL, `echo`, then `jobs` still shows
        // Running and prints no notice — #2769). The events that
        // publish are an explicit wait/fg (force_observe), the shell
        // having blocked on a foreground process since the last refresh
        // (foreground_wait_count moved), or job control live on a
        // terminal (under a pty GNU publishes on the very next command
        // — #1612). One predicate, computed here at the notification
        // point, feeds both the state marks and (via `observe`) the
        // reap side.
        let foreground_blocked = mark.2 != self.reap_prev_mark.get().2;
        self.reap_prev_mark.set(mark);
        let disposal_blocked = self.disposal_wait_count.get() != self.disposal_prev_mark.get();
        self.disposal_prev_mark.set(self.disposal_wait_count.get());
        let state_observe = force_observe
            || foreground_blocked
            || (crate::builtins::set::shell_option_enabled(&self.shell_state.env_vars, "monitor")
                && self.stdin_source_is_terminal());
        let observe = state_observe;
        let pipe_read_disposal = line_advanced && !self.pipe_read_drained_coprocs.is_empty();
        // rubash#1494: apply the ripe kill state marks at the same
        // per-command boundary that reaps finished children.
        self.shell_state
            .job_table
            .apply_deferred_state_marks(state_observe, wait_gate);
        self.apply_pending_job_completions(observe, wait_gate)?;
        let mut finished = Vec::new();
        for (pid, child) in &mut self.background_children {
            let mut reaped = child.try_wait()?;
            if reaped.is_none() {
                // rubash#1952: a streamed procsub producer closes its
                // pipe during exit teardown, so an in-process consumer
                // can observe EOF a hair before the producer becomes
                // reapable; GNU wins the same race because wait_for
                // (jobs.c:3064) reaps while blocked on the foreground
                // process. Give a streamed producer one bounded grace
                // wait (5 ms) at the first boundary that finds it
                // unreaped, so `$!` liveness (`kill -0`) is
                // deterministic for a producer that already delivered
                // EOF. A genuinely live producer pays the grace once
                // and stays registered.
                let grace = (foreground_blocked
                    && matches!(self.procsub_stream_children.get(pid), Some(false)))
                    || (line_advanced
                        && self.pipe_read_drained_coprocs.contains(pid)
                        && self.shell_state.coproc_names.contains_key(pid));
                if grace {
                    if self.procsub_stream_children.contains_key(pid) {
                        self.procsub_stream_children.insert(*pid, true);
                    }
                    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(5);
                    loop {
                        match child.try_wait() {
                            Ok(Some(done)) => {
                                reaped = Some(done);
                                break;
                            }
                            Ok(None) if std::time::Instant::now() < deadline => {
                                std::thread::sleep(std::time::Duration::from_micros(100));
                            }
                            _ => break,
                        }
                    }
                }
            }
            if let Some(status) = reaped {
                // rubash#1776: sample the reaped child's CPU for the
                // Windows CHILDREN half while its handle is live.
                super::read_helpers::note_reaped_child_cpu(child);
                // rubash#1528: stamp the reap instant for a timed
                // coproc — its deferred report must measure to the
                // death, not to whenever the completion is applied.
                if self
                    .pending_timed_coproc_reports
                    .iter()
                    .any(|(pending_pid, _, _)| pending_pid == pid)
                {
                    self.timed_coproc_death_instants
                        .insert(*pid, std::time::Instant::now());
                }
                finished.push((
                    *pid,
                    crate::executor::wait_status::process_exit_status(&status),
                    crate::executor::wait_status::exit_status_signal(&status),
                ));
            }
        }

        for (pid, status, term_signal) in finished {
            self.background_children.remove(&pid);
            self.procsub_stream_children.remove(&pid);
            // rubash#169: the reaped child no longer holds a capture pipe
            // write end — retire it from the writer set (drain when last).
            let drained = crate::executor::shell_options::retire_background_capture_writer(pid);
            if !drained.is_empty() {
                // Same buffer-priority as write_fd_endpoint's Stdout arm.
                if crate::executor::shell_options::stdout_capture_active() {
                    let _ = crate::executor::shell_options::stdout_capture_write(&drained);
                } else if let Some(buffer) = self.stdout_capture.as_mut() {
                    buffer.extend_from_slice(&drained);
                }
            }
            self.join_coproc_stderr_forwarder(pid)?;
            // At an observation point a completion applies at once;
            // anything else is stashed until the next observation
            // point (see the waitchld-lag note above). Coproc
            // completions follow the SAME gate (rubash#2053/#2057):
            // GNU keeps the reap and the disposal in separate hands —
            // waitchld records the status (execute_cmd.c:2326
            // coproc_setstatus saves c_status; jobs.c bgpids for job
            // children) and coproc_reap disposes only an already-reaped
            // coproc, from cleanup points (jobs.c:1342
            // cleanup_dead_jobs). A sweep that discovers a coproc death
            // with its own try_wait and applies it in the same motion
            // runs BEFORE the next command expands, so the recorded
            // completion can steal that command's operand: `wait
            // $C_PID` then meets a half-retired coproc, and `exec
            // {C[1]}>&-` loses the array and reports an ambiguous
            // redirect. The retirement half is therefore deferred
            // separately (pending_coproc_retirements): it runs only
            // at disposal points — a refresh that observed a
            // foreground wait, or stream end. The earlier #1023
            // contract (a dead coproc's vars are gone before the next
            // command expands) is about deaths OBSERVED at a blocking
            // point — the reader's foreground wait that preceded the
            // boundary: that wait's refresh carries the foreground
            // mark, so the retirement still lands before that next
            // expansion.
            //
            // rubash#1604: one exception to "applies at once" — a job
            // the shell's OWN kill fatally signalled during this same
            // reader command. GNU's wait_for reaps such a job itself
            // when a `wait` follows, and a waited-for job's death
            // notice is suppressed (jobs.c wait_for/notify); if this
            // incidental sweep applies the completion first, the
            // notice is queued outside the wait and escapes raw —
            // even past `wait $p 2>/dev/null` — whenever the zombie
            // happens to be ready this early (~1/6 of runs). Stash
            // it instead; a wait/fg observed refresh (force_observe)
            // still applies it inside the wait, where the notice
            // drains through the wait's own fd 2.
            // rubash#2769: the same holds for a refresh that observed
            // a foreground wait (foreground_blocked): wait_for's
            // waitchld recorded the death during that wait, so the
            // notice cannot escape past a later `wait` — and at stream
            // end this refresh is the last chance to print it at all
            // (a completion stashed here is never applied again, so
            // the EOF notice was lost outright).
            let fresh_fatal = !force_observe
                && !foreground_blocked
                && term_signal.is_some()
                && !self.shell_state.coproc_names.contains_key(&pid)
                && self.shell_state.job_table.take_fresh_fatal(pid);
            // rubash#2539: under the operand wait's recorded-state
            // gate a completion for a job recorded STOPPED is held
            // like an unobserved one — wait_for (jobs.c:3064) never
            // reaps it during this wait, so the wait must not see
            // the death (nor queue its notice). It applies at the
            // next ordinary notification point.
            let stopped_recorded =
                wait_gate && self.shell_state.job_table.job_recorded_stopped(pid);
            if !fresh_fatal && observe && !stopped_recorded {
                self.apply_job_completion(pid, status, term_signal)?;
            } else {
                // rubash#2769: record when the sweep first reaped the
                // child — the aging arm of apply_pending_job_completions
                // measures from here.
                self.pending_job_completions.push((
                    pid,
                    status,
                    term_signal,
                    std::time::Instant::now(),
                ));
            }
        }
        // rubash#2053/#2057: a refresh that observed a wait_for-grade
        // foreground wait is one of GNU's coproc disposal points (the
        // notify_and_cleanup inside wait_for, jobs.c:3385) — retire
        // the coprocs whose completions have been recorded, including
        // any recorded by this very refresh. The gate is the DISPOSAL
        // mark, not the publication mark: a blocking builtin `read`
        // publishes the records from its SIGCHLD window
        // (foreground_blocked) but is not, by itself, a disposal
        // point. A pipe read becomes a selective coproc-disposal
        // boundary only after that same read observed EOF on the
        // coproc's own output pipe; then only the drained coproc may
        // retire. This preserves the named-coproc fd race invariant:
        // `read <&${A[0]}; read <&${B[0]}` cannot retire B merely
        // because B's child died during the first read, and cannot
        // retire A while unread bytes still sit in A's pipe. A
        // refresh that observed nothing (bare boundary) likewise
        // leaves retirements pending, so the next command still
        // expands <name>/<name>_PID and {name[i]}.
        if force_observe || disposal_blocked {
            self.pipe_read_drained_coprocs.clear();
            self.flush_pending_coproc_retirements();
        } else if pipe_read_disposal {
            let drained = std::mem::take(&mut self.pipe_read_drained_coprocs);
            self.flush_pending_coproc_retirements_for(&drained);
        }
        // GNU parse.y:2533 read_command -> notify_and_cleanup
        // (jobs.c:3642-3652): once per freshly read command list,
        // after the reap/notify half, cleanup_dead_jobs (jobs.c:1303)
        // deletes the DEADJOB && IS_NOTIFIED entries. An entry an
        // operand wait consumed on an earlier line (the wait marked
        // it notified, jobs.c:3434/2776) is therefore gone before
        // this line's operands resolve: `kill %n` answers "no such
        // job" instead of silently succeeding against the corpse,
        // and a repeated `wait %n` on a later line reports 127
        // (rubash#2529). Gated on the reader line advancing so no
        // cleanup runs between the `;` elements of one list, where
        // GNU retains the entry.
        if line_advanced {
            self.shell_state.job_table.cleanup_dead_jobs();
        }
        Ok(())
    }

    /// Apply stashed reap results once an observation point arrives.
    /// Under the operand wait's recorded-state gate (rubash#2539)
    /// a stashed completion for a job recorded STOPPED stays
    /// stashed: wait_for (jobs.c:3064) answers that wait from the
    /// recorded stop state, not from a death waitchld has not
    /// recorded for it.
    /// rubash#2769: a stashed completion also applies once the
    /// SIGCHLD-delivery aging has elapsed — GNU's handler records a
    /// death opportunistically during builtin stretches, so a death
    /// first reaped several milliseconds ago is recorded by the time
    /// the next boundary runs (oracle: a kill followed by a ~15 ms
    /// builtin loop prints the notice 8/10, by ~50 ms 10/10, while a
    /// microsecond gap prints it ~1/5). The threshold mirrors the
    /// deferred-state-mark publication rule (apply_deferred_state_marks,
    /// 5 ms): the same delivery latency, the same constant.
    fn apply_pending_job_completions(
        &mut self,
        observe: bool,
        wait_gate: bool,
    ) -> Result<(), ExecuteError> {
        if self.pending_job_completions.is_empty() {
            return Ok(());
        }
        const AGED: std::time::Duration = std::time::Duration::from_millis(5);
        let pending = std::mem::take(&mut self.pending_job_completions);
        for (pid, status, term_signal, stashed_at) in pending {
            if wait_gate && self.shell_state.job_table.job_recorded_stopped(pid) {
                self.pending_job_completions
                    .push((pid, status, term_signal, stashed_at));
                continue;
            }
            if observe || stashed_at.elapsed() >= AGED {
                self.apply_job_completion(pid, status, term_signal)?;
            } else {
                self.pending_job_completions
                    .push((pid, status, term_signal, stashed_at));
            }
        }
        Ok(())
    }

    /// Apply only the stashed completions for coprocesses (rubash#2769):
    /// GNU's `jobs` listing disposes dead coprocs (jobs.c
    /// cleanup_dead_jobs -> coproc_reap) but records no new background
    /// deaths — the listing shows the job table as waitchld/the handler
    /// recorded it, and the `jobs` builtin itself calls only
    /// notify_and_cleanup (builtins/jobs.def:172), never waitchld.
    /// Force-applying every stashed completion here made `jobs` list a
    /// job as Killed (and queue its notice) that GNU still shows
    /// Running when no foreground wait has recorded the death.
    fn apply_pending_coproc_completions(&mut self) -> Result<(), ExecuteError> {
        if self.pending_job_completions.is_empty() {
            return Ok(());
        }
        let pending = std::mem::take(&mut self.pending_job_completions);
        for (pid, status, term_signal, stashed_at) in pending {
            if self.shell_state.coproc_names.contains_key(&pid) {
                self.apply_job_completion(pid, status, term_signal)?;
            } else {
                self.pending_job_completions
                    .push((pid, status, term_signal, stashed_at));
            }
        }
        Ok(())
    }

    /// rubash#1528: emit a deferred `time` report when the timed
    /// coproc's completion becomes visible. GNU measures the job's
    /// lifetime, so the metrics are only taken now — TimeCommandMetrics
    /// ::from_start turns the saved stamp into the spawn-to-completion
    /// interval (RUSAGE_CHILDREN already includes the reaped child).
    pub(in crate::executor) fn flush_timed_coproc_report(&mut self, pid: u32) {
        if let Some(position) = self
            .pending_timed_coproc_reports
            .iter()
            .position(|(pending_pid, _, _)| *pending_pid == pid)
        {
            let (_, started, posix_format) = self.pending_timed_coproc_reports.remove(position);
            // End the interval at the recorded reap instant when the
            // boundary sweep observed the death; the blocking wait
            // path reaps and flushes in one motion, so `now` is the
            // reap instant there.
            let end = self
                .timed_coproc_death_instants
                .remove(&pid)
                .unwrap_or_else(std::time::Instant::now);
            self.print_time_shell_at(posix_format, started, end);
        }
    }

    /// Make one reaped child's completion visible in the job table:
    /// the term-signal record, the jobs.c:4625 death notice, the
    /// completion mark, the CHLD trap, coproc retirement.
    /// rubash#3802: the signal to attribute at a completion from the
    /// shell's own `kill` delivery record.
    ///
    /// The owner of "did this process die by that signal?" is the wait
    /// status — GNU's `WIFSIGNALED`/`WTERMSIG`, the only arm of
    /// `printable_job_status (jobs.c:1969-2015)` that prints
    /// `j_strsignal`. Unix wait statuses carry it (`exit_status_signal`),
    /// so the record is merely consumed there and can never override a
    /// `WIFEXITED` status: a trapped/ignored SIGTERM that ends in
    /// `exit 143` is indistinguishable from a SIGTERM death by code
    /// alone, and GNU renders `Exit 143`. Windows `ExitStatus` has no
    /// signal bit — rubash's own `kill` encodes the delivery as
    /// `TerminateProcess(128+signal)` (builtins/kill.rs
    /// signal_process) — so the record supplies the signal, but only
    /// when the reaped code is exactly that signal's `128+signal`.
    fn delivered_term_signal(&mut self, pid: u32, status: i32) -> Option<i32> {
        #[cfg(unix)]
        {
            let _ = status;
            self.shell_state.job_table.discard_delivered_signal(pid);
            None
        }
        #[cfg(not(unix))]
        {
            self.shell_state
                .job_table
                .take_delivered_signal(pid, status)
        }
    }

    fn apply_job_completion(
        &mut self,
        pid: u32,
        status: i32,
        term_signal: Option<i32>,
    ) -> Result<(), ExecuteError> {
        // The raw wait status knows whether the child died by a
        // signal; the flattened status does not. Record it so the
        // jobs listing prints the signal description (rubash#1256).
        //
        // rubash#3802: Windows wait statuses never carry WIFSIGNALED —
        // this shell's own `kill` encodes the death as
        // `TerminateProcess (128 + signal)` (builtins/kill.rs
        // signal_process), so 137/143 alone cannot be told from a
        // plain `exit 137`. The delivery record fills the gap so
        // printable_job_status (jobs.c:1969-1985, `j_strsignal
        // (WTERMSIG (p->status))`) renders `Killed` / `Terminated`;
        // a job that simply exited keeps `Exit 137`.
        //
        // The delivery record only supplies the signal when the reaped
        // status IS that signal's 128+signal death: GNU's WIFSIGNALED
        // arm is decided by the wait status, so a process that
        // ignored/trapped the delivered signal and exited on its own
        // keeps `Exit <code>` (rubash#3802). The record is consumed
        // unconditionally so a recycled pid cannot borrow it.
        let delivered = self.delivered_term_signal(pid, status);
        let term_signal = term_signal.or(delivered);
        if let Some(signal) = term_signal {
            self.shell_state.job_table.note_term_signal(pid, signal);
        }
        // rubash#229: a background child killed by a signal gets the
        // jobs.c:4625 notify_of_job_status notice at the reader
        // boundary; the command text is read from the job entry (a job
        // disowned while its completion was deferred has no entry
        // left and gets no notice, as in GNU).
        if status > 128 {
            if let Some(command) = self
                .shell_state
                .job_table
                .pid_to_job
                .get(&pid)
                .and_then(|job_id| self.shell_state.job_table.jobs.get(job_id))
                .map(|job| job.command.clone())
            {
                self.note_child_signal_death(pid, status - 128, command, false);
            }
        }
        self.shell_state.job_table.mark_completed(pid, status);
        self.flush_timed_coproc_report(pid);
        self.run_sigchld_trap_for_reaped_child()?;
        // rubash#2053/#2057: the completion is now visible (status
        // recorded), but the coproc's retirement is a separate step
        // on GNU's disposal cadence — see pending_coproc_retirements
        // in mod.rs. flush_pending_coproc_retirements performs it at
        // the next disposal point.
        if self.shell_state.coproc_names.contains_key(&pid)
            && !self.pending_coproc_retirements.contains(&pid)
        {
            self.pending_coproc_retirements.push(pid);
        }
        Ok(())
    }

    /// Perform deferred coproc retirements (GNU coproc_reap via
    /// cleanup_dead_jobs: vars unbound, endpoints closed). Called at
    /// disposal points only: a refresh that observed a wait_for-grade
    /// foreground wait (force_observe, or disposal_wait_count moved),
    /// and at stream end.
    fn flush_pending_coproc_retirements(&mut self) {
        if self.pending_coproc_retirements.is_empty() {
            return;
        }
        let pending = std::mem::take(&mut self.pending_coproc_retirements);
        for pid in pending {
            self.retire_completed_coproc(pid);
        }
    }

    /// Perform deferred retirements only for coprocs whose output pipe
    /// EOF was observed by the blocking read being accounted at this
    /// reader boundary. A coproc whose child died while bytes still sit
    /// unread in its pipe stays pending: retiring it here would close the
    /// read end and unbind the array before the next line can consume
    /// those bytes (the named-coproc fd race, rubash#2053/#4088).
    fn flush_pending_coproc_retirements_for(&mut self, drained_pids: &[u32]) {
        if self.pending_coproc_retirements.is_empty() {
            return;
        }
        let pending = std::mem::take(&mut self.pending_coproc_retirements);
        for pid in pending {
            if drained_pids.contains(&pid) {
                self.retire_completed_coproc(pid);
            } else {
                self.pending_coproc_retirements.push(pid);
            }
        }
    }

    fn join_coproc_stderr_forwarder(&mut self, pid: u32) -> Result<(), ExecuteError> {
        let Some(forwarder) = self.coproc_stderr_forwarders.remove(&pid) else {
            return Ok(());
        };
        let result = forwarder.join().map_err(|_| {
            ExecuteError::IoError(std::io::Error::other("coprocess stderr forwarder panicked"))
        })?;
        result.map_err(ExecuteError::IoError)
    }

    /// GNU variables.c:3959 makunbound's cell-existence test, read as
    /// "find_variable returned a SHELL_VAR": a value in either store, or
    /// any attribute bits (a valueless `declare -r x` cell still counts).
    /// Local-scope cells are live in the env_vars mirror while their scope
    /// is active.
    fn variable_cell_exists(&self, name: &str) -> bool {
        self.shell_state.env_vars.contains_key(name)
            || self.shell_state.variables.get(name).is_some()
            || !self.shell_state.env_vars.attr_of(name).is_empty()
    }

    /// GNU execute_cmd.c:2450 coproc_unsetvars: unbind_variable_noref
    /// removes <c_name>_PID literally (no nameref follow, no readonly gate),
    /// then check_unbind_variable resolves c_name through namerefs and
    /// refuses readonly targets with `name: cannot unset: readonly
    /// variable`. Runs for every coproc name recorded at spawn, including
    /// names whose coproc_bind failed (invalid identifier, readonly).
    /// Each makunbound drops the whole SHELL_VAR — mirror entry, typed
    /// cell, every attribute bit (dispose_variable, variables.c:3973-4019)
    /// — and the export-environment copy with it (variables.c:3839);
    /// leaving the inherited process-env name behind lets the table-miss
    /// fallbacks resurrect it (the #943 residue class, #971).
    fn coproc_unset_vars(&mut self, pid: u32) {
        let Some(name) = self.shell_state.coproc_names.remove(&pid) else {
            return;
        };
        let pid_name = format!("{name}_PID");
        self.shell_state.env_vars.remove(&pid_name);
        self.shell_state.variables.remove(&pid_name);
        crate::executor::local_helpers::unset_session_env(&pid_name);
        self.shell_state.env_vars.remove_unset_marks(&pid_name);
        // The __RUBASH_COPROC_{STDIN,STDOUT}_<pid> bookkeeping keys written
        // at bind are this coproc's fd-channel state — same drop rule.
        for key in [
            format!("__RUBASH_COPROC_STDIN_{pid}"),
            format!("__RUBASH_COPROC_STDOUT_{pid}"),
        ] {
            self.shell_state.env_vars.remove(&key);
            crate::executor::local_helpers::unset_session_env(&key);
        }
        let unbind_name = self
            .resolved_variable_name(&name)
            .unwrap_or_else(|| name.clone());
        if is_marked_var(&self.shell_state.env_vars, READONLY_VARS, &unbind_name) {
            eprintln!(
                "{}{}: cannot unset: readonly variable",
                self.diagnostic_prefix(),
                unbind_name
            );
            return;
        }
        self.shell_state.env_vars.remove(&unbind_name);
        self.shell_state.variables.remove(&unbind_name);
        crate::executor::local_helpers::unset_session_env(&unbind_name);
        self.shell_state.env_vars.remove_unset_marks(&unbind_name);
    }

    fn retire_completed_coproc(&mut self, pid: u32) {
        // GNU coproc_reap (execute_cmd.c) finds the dying child on the
        // coproc list and runs coproc_unsetvars for it; the fd table's
        // current contents play no part. Keying recognition on live
        // fd_table endpoints alone leaked the whole family whenever both
        // endpoints had already left the table before the reap — the
        // write end closed by `exec {NAME[1]}>&-` and the read end closed
        // by an EOF read — so the array and <name>_PID survived forever
        // (rubash#1624). coproc_names is the spawn-time registry
        // coproc_unset_vars itself consumes; it is the authoritative
        // test, with the endpoint scan kept for endpoints that outlived
        // their registry entry.
        let is_coproc = self.shell_state.coproc_names.contains_key(&pid)
            || self.fd_table.entries.values().any(|entry| {
                matches!(
                    entry.read.as_ref(),
                    Some(FdReadEndpoint::CoprocStdout { pid: endpoint_pid, .. }) if *endpoint_pid == pid
                ) || matches!(
                    entry.write.as_ref(),
                    Some(FdWriteEndpoint::CoprocStdin { pid: endpoint_pid, .. }) if *endpoint_pid == pid
                )
            });
        if !is_coproc {
            return;
        }

        // rubash#4008: the displaced stdout writer's lifetime already
        // ended with the child — it rode a save-slot fd into the child
        // (Unix) or a detached waiter dropped it at the child's exit
        // (other hosts), matching GNU's child-held save fd. Nothing to
        // settle here.
        self.close_coproc_endpoints(pid);

        let endpoint_fds = self
            .fd_table
            .entries
            .iter()
            .filter_map(|(fd, entry)| {
                let matches_read = matches!(
                    entry.read.as_ref(),
                    Some(FdReadEndpoint::CoprocStdout { pid: endpoint_pid, .. }) if *endpoint_pid == pid
                );
                let matches_write = matches!(
                    entry.write.as_ref(),
                    Some(FdWriteEndpoint::CoprocStdin { pid: endpoint_pid, .. }) if *endpoint_pid == pid
                );
                (matches_read || matches_write).then_some(*fd)
            })
            .collect::<Vec<_>>();
        for fd in endpoint_fds {
            self.fd_table.close(fd);
            // The fd bookkeeping keys are __RUBASH_-prefixed, so a parent
            // mirror write can leave an inherited process-env copy behind;
            // drop it with the table entry (#971).
            for key in [
                fd_stdin_key(fd),
                fd_stdin_offset_key(fd),
                fd_dynamic_input_key(fd),
                fd_output_key(fd),
                fd_output_process_substitution_key(fd),
            ] {
                self.shell_state.env_vars.remove(&key);
                crate::executor::local_helpers::unset_session_env(&key);
            }
            self.shell_state
                .env_vars
                .insert(fd_closed_key(fd), "1".to_string());
        }
        self.coproc_unset_vars(pid);

        let coproc_prefix = format!("{FD_COPROC_STDIN_TARGET_PREFIX}{pid}");
        self.shell_state.env_vars.retain(|key, value| {
            let dropped = (key.starts_with(FD_STDIN_PREFIX) || key.starts_with(FD_OUTPUT_PREFIX))
                && value == &coproc_prefix;
            if dropped {
                crate::executor::local_helpers::unset_session_env(key);
            }
            !dropped
        });
    }

    fn forget_background_runtime(&mut self, pid: u32) {
        // rubash#1022: wait paths land here after consuming a status — reap
        // a placeholder's zombie without blocking (it is already dead; the
        // WNOHANG reap only drops the kernel shell).
        self.reap_procsub_placeholder(pid, false);
        self.background_children.remove(&pid);
        // rubash#169: a background child spawned under a capture scope holds
        // a duplicate of the scope's capture pipe; reaping it (wait paths)
        // must retire it from the writer set and, when it was the last one,
        // fold whatever it wrote into the capture buffer now — the same
        // point GNU's kernel pipe delivered those bytes. Field capture
        // (substitution stdout) is the byte-order authority; a stage-local
        // thread capture takes them otherwise.
        let drained = crate::executor::shell_options::retire_background_capture_writer(pid);
        if !drained.is_empty() {
            // Byte-order authority is wherever in-process writes land
            // (write_fd_endpoint's Stdout arm): thread-local capture first,
            // executor field capture second.
            if crate::executor::shell_options::stdout_capture_active() {
                let _ = crate::executor::shell_options::stdout_capture_write(&drained);
            } else if let Some(buffer) = self.stdout_capture.as_mut() {
                buffer.extend_from_slice(&drained);
            }
        }
        // Close the coproc endpoint fds for this pid before dropping the
        // pipe maps, mirroring retire_completed_coproc's fd cleanup so the
        // high fds 63/60 become reusable for the next coproc (coproc.tests
        // expects 63 60 for each of the three coprocs after wait).
        let endpoint_fds = self
            .fd_table
            .entries
            .iter()
            .filter_map(|(fd, entry)| {
                let matches_read = matches!(
                    entry.read.as_ref(),
                    Some(FdReadEndpoint::CoprocStdout { pid: endpoint_pid, .. }) if *endpoint_pid == pid
                );
                let matches_write = matches!(
                    entry.write.as_ref(),
                    Some(FdWriteEndpoint::CoprocStdin { pid: endpoint_pid, .. }) if *endpoint_pid == pid
                );
                (matches_read || matches_write).then_some(*fd)
            })
            .collect::<Vec<_>>();
        for fd in endpoint_fds {
            self.fd_table.close(fd);
        }
        self.close_coproc_endpoints(pid);
        self.fd_table.close(pid);
        // GNU reaps dead coprocs through wait_for too; coproc_unsetvars runs
        // there, not only on the background-refresh path.
        self.coproc_unset_vars(pid);
    }

    fn wait_for_background_pid(
        &mut self,
        pid: u32,
        retain_for_explicit_wait: bool,
        force: bool,
    ) -> Result<WaitPidOutcome, ExecuteError> {
        self.wait_for_background_pid_inner(pid, retain_for_explicit_wait, force, None)
    }

    /// The body of [`Self::wait_for_background_pid`]. `stop_window` is
    /// set only by the Windows `fg` wait (rubash#3467): fg's wait_for
    /// runs with the job holding the terminal (jobs.c:3917-3918
    /// start_job, then jobs.c:3938 wait_for), so it is the one wait a
    /// console ^Z addresses, and the WUNTRACED report of the re-stop
    /// (jobs.c:4077) is a wait outcome. The `wait` builtin's job is in
    /// the background — the ^Z goes to the shell itself there, which
    /// ignores it — so its waits pass `None`, as unix always does (its
    /// fg wait under job control is wait_for_fg_job_control).
    fn wait_for_background_pid_inner(
        &mut self,
        pid: u32,
        retain_for_explicit_wait: bool,
        force: bool,
        stop_window: Option<&crate::signals::console_stop::ForegroundStopWindow<'_>>,
    ) -> Result<WaitPidOutcome, ExecuteError> {
        #[cfg(unix)]
        let _ = stop_window;
        // GNU trap.c:604-611: a trapped signal arriving while the wait
        // builtin blocks longjmps out of the wait FROM THE SIGNAL HANDLER --
        // the signal wins over the child's exit even when both are pending
        // (the killer child sends before it exits, so the delivery always
        // precedes the exit in wall time). Poll-loop equivalent: drain the
        // pending queue BEFORE consulting the completed-status cache and
        // before try_wait, so the signal's earlier arrival is observed
        // first (rubash#228).
        if let Some(interrupt) = self.wait_pending_signal_status()? {
            return Ok(WaitPidOutcome::Interrupted(interrupt));
        }
        // GNU jobs.c wait_for_background_pids (bare wait) and
        // wait_for_job (explicit wait): a job the shell already knows
        // is stopped is never blocked on — a stopped child never exits,
        // so the poll loop below would hang forever (rubash#1246,
        // verified GNU 5.3.20: bare wait warns and returns 0, an
        // explicit wait warns and returns 128+stopsig). The caller
        // renders the form-specific warning.
        // rubash#2579: with JWAIT_FORCE (wait -f; jobs.c:3423
        // wait_for_job / jobs.c:2764 wait_for_single_pid) the recorded
        // stop is NOT a return point — the wait loops until the job is
        // JDEAD, so skip the stopped short-circuit and let the poll loop
        // below block on the child handle until it actually terminates
        // (a stopped child's try_wait simply keeps returning None).
        if !force {
            if let Some((job_id, stop_signal)) = self
                .shell_state
                .job_table
                .pid_to_job
                .get(&pid)
                .and_then(|job_id| self.shell_state.job_table.jobs.get(job_id))
                .filter(|job| job.state == crate::jobs::ProcessState::Stopped)
                .map(|job| (job.id, job.stop_signal.unwrap_or(19)))
            {
                return Ok(WaitPidOutcome::Stopped {
                    job_id,
                    stop_signal,
                });
            }
        }
        if let Some(status) = self
            .shell_state
            .job_table
            .completed_statuses
            .get(&pid)
            .copied()
        {
            self.join_coproc_stderr_forwarder(pid)?;
            // rubash#1022: reap the fork placeholder (born zombie, so the
            // blocking waitpid returns at once) — a later `kill -0` then
            // reports ESRCH like GNU's reaped procsub. The recorded status
            // stays in completed_statuses for repeat waits (bgpids parity).
            self.reap_procsub_placeholder(pid, true);
            // rubash#2340: waiting does NOT consume the jobs-table entry.
            // The cleanup inside wait_for's notify_and_cleanup
            // (jobs.c:3385 -> 3642) runs first, so a dead job that was
            // already notified before this wait dies here; the waited job
            // itself is then only MARKED notified for an explicit
            // (operand) wait — wait_for_job, jobs.c:3434-3437 — and its
            // entry leaves at the next cleanup point. A bare wait's
            // per-pid pass marks nothing (wait_for_single_pid via
            // wait_for_background_pids reports an already-dead job
            // without consuming it); the bare-wait endgame
            // (settle_bare_wait) owns the marking there.
            self.shell_state.job_table.cleanup_dead_jobs();
            if retain_for_explicit_wait {
                self.shell_state.job_table.mark_job_waited_by_pid(pid);
            }
            // rubash#3637: this wait resolved an already-completed job,
            // so its death notice — queued when an earlier boundary
            // reaped it — is not produced by this wait. Record the pid
            // so execute_wait drains that pre-queued notice for it
            // (GNU jobs.c:3385 wait_for's notify_and_cleanup(job)).
            self.wait_notice_pids.push(pid);
            self.forget_background_runtime(pid);
            return Ok(WaitPidOutcome::Status(status));
        }
        let Some(mut child) = self.background_children.remove(&pid) else {
            return Ok(WaitPidOutcome::NotFound);
        };
        self.procsub_stream_children.remove(&pid);
        // GNU jobs.c:3064 wait_for + wait.def:178-191 wait_intr_flag: the
        // blocking waitpid is interruptible — a trapped signal longjmps out
        // and wait returns 128+sig while the job stays live. The mailbox
        // emulation cannot interrupt WaitForSingleObject, so poll the child
        // and drain pending signals between polls; on interruption put the
        // handle back so the job remains waitable and reportable.
        let status = loop {
            // Signal queue first (see trap.c:604-611 note above): a trap
            // delivered before the child exited must win the race.
            match self.wait_pending_signal_status() {
                Ok(Some(interrupt)) => {
                    self.background_children.insert(pid, child);
                    return Ok(WaitPidOutcome::Interrupted(interrupt));
                }
                Ok(None) => {}
                Err(error) => {
                    // An untrapped signal aborts the wait with
                    // ExitCode(128+sig): put the handle back before
                    // propagating, like the trapped branch above, so
                    // the job remains waitable and reportable — the
                    // child may still be alive.
                    self.background_children.insert(pid, child);
                    return Err(error);
                }
            }
            if let Some(done) = child.try_wait()? {
                // rubash#1776: sample the reaped child's CPU for the
                // Windows CHILDREN half while its handle is live.
                super::read_helpers::note_reaped_child_cpu(&child);
                // rubash#229: queue the signal-death notice (the job entry
                // still exists here, so its command text is available).
                // rubash#3803: on Windows `exit_status_signal` is always
                // None (no WTERMSIG), so fall back to the 128+signal
                // exit-code decode — the same convention the boundary
                // reap already uses. Without it the wait's own reap
                // never queues the notice and the immediate-wait face
                // (`kill -9 %1; wait %1`) prints nothing.
                if let Some(signal) = crate::executor::wait_status::exit_status_signal(&done)
                    .or_else(|| crate::executor::wait_status::exit_code_signal(&done))
                {
                    let command = self
                        .shell_state
                        .job_table
                        .pid_to_job
                        .get(&pid)
                        .and_then(|job_id| self.shell_state.job_table.jobs.get(job_id))
                        .map(|job| job.command.clone())
                        .unwrap_or_default();
                    self.note_child_signal_death(pid, signal, command, false);
                }
                break crate::executor::wait_status::process_exit_status(&done);
            }
            // rubash#3467 (Windows): the console ^Z reached fg's job —
            // the re-stop. A stop that could not land (the member
            // finished in the race) leaves the wait running; the next
            // poll reaps it.
            #[cfg(not(unix))]
            if stop_window.is_some_and(|window| window.take_request()) {
                if let Some(stopped) = self.windows_restop_fg_job(pid) {
                    self.background_children.insert(pid, child);
                    return Ok(stopped);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        self.join_coproc_stderr_forwarder(pid)?;
        self.shell_state.job_table.mark_completed(pid, status);
        self.flush_timed_coproc_report(pid);
        self.run_sigchld_trap_for_reaped_child()?;
        // rubash#2340: this wait reaped the child itself, so it follows
        // the wait_for cadence exactly: the notify_and_cleanup cleanup
        // pass (jobs.c:3385) collects dead jobs notified earlier, then
        // the waited job is marked notified — wait_for_single_pid
        // (jobs.c:2776-2779) and wait_for_job (jobs.c:3434-3437) both end
        // with the mark, never a deletion — and its entry leaves at the
        // next cleanup point. The exit status stays in
        // completed_statuses for repeated explicit PID waits.
        self.shell_state.job_table.cleanup_dead_jobs();
        self.shell_state.job_table.mark_job_waited_by_pid(pid);
        self.forget_background_runtime(pid);
        Ok(WaitPidOutcome::Status(status))
    }

    /// rubash#3467 (Windows only): fg's re-stop — the console ^Z
    /// reached the job fg resumed and is waiting on, the stop GNU's
    /// waitchld reports under WUNTRACED (jobs.c:4077) and
    /// set_job_status_and_cleanup records (jobs.c:4336-4343). The
    /// terminal's SIGTSTP stops the job's whole process group, so
    /// every live member is suspended — the waited one (`pid`, whose
    /// handle the caller holds and parks again) and each other member
    /// still parked in `background_children` — through the kill
    /// builtin's Windows STOP path, and each suspended member goes
    /// Stopped. The job then settles exactly like a first stop
    /// (`windows_settle_stopped_job`: current, background-listed,
    /// SIGTSTP loop breaking), and the caller's Stopped arm prints the
    /// notice into fg's output and ends fg at 128+20 (jobs.c:3220-3221,
    /// the unix fg arm's shape). `None` when the waited member could
    /// not be suspended — it finished in the race — so there is no
    /// stop to report. Owed: grandchildren a member spawned are not
    /// recorded pids and are not suspended (Windows has no process
    /// group; the resume side, deliver_job_sigcont, is per-pid too).
    #[cfg(not(unix))]
    fn windows_restop_fg_job(&mut self, pid: u32) -> Option<WaitPidOutcome> {
        let stop_signal = crate::builtins::kill::SIGTSTP_NUMBER;
        if crate::builtins::kill::send_signal(pid, stop_signal).is_err() {
            return None;
        }
        let job_id = self.shell_state.job_table.job_id_for_pid(pid);
        let other_live_members: Vec<u32> = job_id
            .and_then(|job_id| self.shell_state.job_table.jobs.get(&job_id))
            .map(|entry| {
                entry
                    .pids
                    .iter()
                    .copied()
                    .filter(|member| {
                        *member != pid
                            && entry.processes.get(member).is_some_and(|process| {
                                process.state != crate::jobs::ProcessState::Completed
                            })
                    })
                    .collect()
            })
            .unwrap_or_default();
        for member in other_live_members {
            if self.background_children.contains_key(&member)
                && crate::builtins::kill::send_signal(member, stop_signal).is_ok()
            {
                self.shell_state
                    .job_table
                    .mark_stopped(member, Some(stop_signal));
            }
        }
        self.windows_settle_stopped_job(pid, stop_signal);
        Some(WaitPidOutcome::Stopped {
            job_id: job_id.unwrap_or(0),
            stop_signal,
        })
    }

    /// rubash#2398: fg's wait while the job-control channel is live —
    /// the twin of wait_for_background_pid with GNU wait_for's
    /// WUNTRACED semantics (jobs.c:3064 via waitchld, jobs.c:4077).
    /// The caller (execute_fg_jobs) already handed the terminal to
    /// the job's pgrp and SIGCONT'd it, so the wait needs no signal
    /// forwarding: terminal signals address the job's group alone, and
    /// a signal delivered to the SHELL surfaces as an EINTR / pending-
    /// signal drain (trap.c:604-611 — the signal wins the race, the job
    /// stays live and waitable), adjudicated through the same
    /// pending-signal drain wait_for_background_pid uses. A re-stop is
    /// a first-class outcome: the job goes back to Stopped in the
    /// table, its handles return to background_children, and the
    /// caller prints the stop notice and maps the outcome to
    /// 128 + stop-signal.
    ///
    /// rubash#2836 slice 4: the wait is generalized from one pid to the
    /// job's whole pid list (GNU jobs.c:3064 wait_for waits for every
    /// member of the job, and fg's status is the last element's). The
    /// pid list comes from the job table via `job_id_for_pid`; a pid
    /// with no job entry (a recorded completion, a procsub placeholder,
    /// ...) falls back to the single-pid path exactly as before.
    /// Members already Completed when fg starts (their handle was
    /// dropped when they were reaped) contribute their recorded status
    /// and are never waitpid'd again. Members still Running or Stopped
    /// are polled with `waitpid(WNOHANG|WUNTRACED)` until every member
    /// is exited-or-stopped (GNU wait_for); on a re-stop every live
    /// handle is parked back in `background_children` and the job
    /// flips to background, exactly as the single-pid path did for its
    /// one member.
    #[cfg(unix)]
    fn wait_for_fg_job_control(&mut self, pid: u32) -> Result<WaitPidOutcome, ExecuteError> {
        use std::os::unix::process::ExitStatusExt;
        if let Some(interrupt) = self.wait_pending_signal_status()? {
            return Ok(WaitPidOutcome::Interrupted(interrupt));
        }
        let job_id = self.shell_state.job_table.job_id_for_pid(pid);
        let (pids, job_command): (Vec<u32>, String) = job_id
            .and_then(|job_id| self.shell_state.job_table.jobs.get(&job_id))
            .map(|entry| (entry.pids.clone(), entry.command.clone()))
            .unwrap_or_else(|| (vec![pid], String::new()));
        // No live handle for the only member (a recorded completion, a
        // procsub placeholder, ...): the poll-based wait owns those
        // shapes exactly as before.
        if pids.len() == 1 && !self.background_children.contains_key(&pids[0]) {
            return self.wait_for_background_pid(pids[0], false, false);
        }
        self.procsub_stream_children.remove(&pid);
        // Per-member state. `statuses` holds the exit status once known
        // (recorded for members already Completed, reaped for the rest);
        // `stopped` the stop signal of a member that re-stopped;
        // `death_signals` the killing signal of a member this wait
        // reaped (for the signal-death notice, deferred until the wait
        // completes like the single-pid path); `reaped` whether this
        // wait reaped the member (pre-recorded completions need no reap
        // bookkeeping — it ran when they were reaped).
        let mut statuses: Vec<Option<i32>> = vec![None; pids.len()];
        let mut stopped: Vec<Option<i32>> = vec![None; pids.len()];
        let mut death_signals: Vec<Option<i32>> = vec![None; pids.len()];
        let mut reaped: Vec<bool> = vec![false; pids.len()];
        let mut handles: std::collections::HashMap<u32, crate::fd::SpawnedChild> =
            std::collections::HashMap::new();
        for (index, member) in pids.iter().enumerate() {
            // A member already Completed contributes its recorded
            // status. The process state (not just completed_statuses)
            // is the authority — a stale completed_statuses entry for
            // a pid the table still shows Running must not short-
            // circuit the wait.
            let process_completed = job_id
                .and_then(|job_id| self.shell_state.job_table.jobs.get(&job_id))
                .and_then(|entry| entry.processes.get(member))
                .map(|process| process.state == crate::jobs::ProcessState::Completed)
                .unwrap_or(false);
            if process_completed {
                let status = self
                    .shell_state
                    .job_table
                    .completed_statuses
                    .get(member)
                    .copied()
                    .or_else(|| {
                        job_id
                            .and_then(|job_id| self.shell_state.job_table.jobs.get(&job_id))
                            .and_then(|entry| entry.processes.get(member))
                            .and_then(|process| process.exit_status)
                    })
                    .unwrap_or(0);
                statuses[index] = Some(status);
                continue;
            }
            if let Some(child) = self.background_children.remove(member) {
                handles.insert(*member, child);
            }
        }
        let mut reaped_any = false;
        let poll_error: Option<std::io::Error> = 'poll: loop {
            // A pending-signal interrupt aborts the wait (the single-pid
            // path checks it in the EINTR arm of the blocking wait).
            // Park every live handle back before reporting it.
            let interrupt = match self.wait_pending_signal_status() {
                Ok(interrupt) => interrupt,
                Err(error) => {
                    for (member, child) in handles {
                        self.background_children.insert(member, child);
                    }
                    return Err(error);
                }
            };
            if let Some(interrupt) = interrupt {
                for (member, child) in handles {
                    self.background_children.insert(member, child);
                }
                return Ok(WaitPidOutcome::Interrupted(interrupt));
            }
            for (index, member) in pids.iter().enumerate() {
                if statuses[index].is_some() || stopped[index].is_some() {
                    continue;
                }
                let mut raw: libc::c_int = 0;
                let waited = unsafe {
                    libc::waitpid(*member as i32, &mut raw, libc::WNOHANG | libc::WUNTRACED)
                };
                if waited == *member as i32 {
                    if libc::WIFSTOPPED(raw) {
                        stopped[index] = Some(libc::WSTOPSIG(raw));
                    } else {
                        let status = std::process::ExitStatus::from_raw(raw);
                        death_signals[index] =
                            crate::executor::wait_status::exit_status_signal(&status);
                        statuses[index] =
                            Some(crate::executor::wait_status::process_exit_status(&status));
                        handles.remove(member);
                        reaped[index] = true;
                        reaped_any = true;
                    }
                } else if waited < 0 {
                    let error = std::io::Error::last_os_error();
                    match error.raw_os_error() {
                        Some(libc::EINTR) => {}
                        Some(libc::ECHILD) => {
                            // Take the handle's word when there is one
                            // (the single-pid arm); without one the
                            // member is gone and fg has nothing to wait
                            // for. The handle is taken out and put back
                            // when the member is still running, so the
                            // borrow never crosses the move.
                            match handles.remove(member) {
                                Some(mut child) => match child.try_wait() {
                                    Ok(Some(done)) => {
                                        death_signals[index] =
                                            crate::executor::wait_status::exit_status_signal(&done);
                                        statuses[index] = Some(
                                            crate::executor::wait_status::process_exit_status(
                                                &done,
                                            ),
                                        );
                                        reaped[index] = true;
                                        reaped_any = true;
                                    }
                                    Ok(None) => {
                                        handles.insert(*member, child);
                                    }
                                    Err(error) => {
                                        handles.insert(*member, child);
                                        break 'poll Some(error);
                                    }
                                },
                                None => {
                                    for (member, child) in handles {
                                        self.background_children.insert(member, child);
                                    }
                                    return Ok(WaitPidOutcome::NotFound);
                                }
                            }
                        }
                        _ => break 'poll Some(error),
                    }
                }
            }
            if (0..pids.len()).all(|i| statuses[i].is_some() || stopped[i].is_some()) {
                break None;
            }
            crate::fd::sleep_wait_slice(std::time::Duration::from_millis(10));
        };
        if let Some(error) = poll_error {
            for (member, child) in handles {
                self.background_children.insert(member, child);
            }
            return Err(ExecuteError::IoError(error));
        }
        let any_stopped = stopped.iter().any(|signal| signal.is_some());
        // The reap bookkeeping mirrors wait_for_background_pid's tail
        // (and the single-pid path above): signal-death notice while
        // the job entry still exists, then completion, for every member
        // this wait reaped. Pre-recorded completions need none of it.
        for (index, member) in pids.iter().enumerate() {
            if !reaped[index] {
                continue;
            }
            if let Some(signal) = death_signals[index] {
                self.note_child_signal_death(*member, signal, job_command.clone(), false);
            }
            if let Some(status) = statuses[index] {
                self.shell_state.job_table.mark_completed(*member, status);
            }
            self.join_coproc_stderr_forwarder(*member)?;
            self.flush_timed_coproc_report(*member);
            self.forget_background_runtime(*member);
        }
        if reaped_any {
            self.run_sigchld_trap_for_reaped_child()?;
        }
        if any_stopped {
            let stop_signal = stopped
                .iter()
                .flatten()
                .next()
                .copied()
                .unwrap_or(libc::SIGTSTP);
            for (index, member) in pids.iter().enumerate() {
                if let Some(signal) = stopped[index] {
                    self.shell_state
                        .job_table
                        .mark_stopped(*member, Some(signal));
                }
            }
            if let Some(job_id) = job_id {
                if let Some(entry) = self.shell_state.job_table.jobs.get_mut(&job_id) {
                    entry.foreground = false;
                    entry.background = true;
                }
            }
            for (member, child) in handles {
                self.background_children.insert(member, child);
            }
            return Ok(WaitPidOutcome::Stopped {
                job_id: job_id.unwrap_or(0),
                stop_signal,
            });
        }
        // All members exited: GNU fg's status is the last element's.
        let status = statuses.last().copied().flatten().unwrap_or(0);
        // fg drives a foreground wait, not the wait builtin: a job fg
        // consumed leaves the table with the wait (the caller also
        // removes it on Status — the second call is a no-op).
        self.shell_state
            .job_table
            .remove_job_by_pid_preserve_status(pid);
        Ok(WaitPidOutcome::Status(status))
    }

    /// GNU wait.def:193-206 + :328-331: drain this process's pending-signal
    /// mailbox while waiting. An untrapped non-SIGCHLD signal aborts the
    /// wait with 128+sig (ExecuteError::ExitCode, classified discard vs
    /// exit exactly like the boundary dispatch's untrapped branch —
    /// rubash#1825); a trapped signal makes `wait` return 128+sig
    /// immediately — SIGCHLD is exempt outside posix mode
    /// (wait.def:195-199). Everything drained on the non-aborting paths
    /// is re-queued so the command boundary's run_pending_signal_traps
    /// still runs the trap actions after wait returns ("the trap
    /// associated with that signal shall be taken").
    fn wait_pending_signal_status(&mut self) -> Result<Option<i32>, ExecuteError> {
        let signals =
            crate::signals::take_pending_signals_now(std::process::id()).unwrap_or_default();
        if signals.is_empty() {
            return Ok(None);
        }
        let posixly =
            crate::builtins::set::shell_option_enabled(&self.shell_state.env_vars, "posix");
        let mut interrupt = None;
        for &signal in &signals {
            // SIGCHLD only breaks out of `wait` under posixly_correct.
            // SIGCHLD follows the target numbering (17 Linux / 20 Darwin)
            // via kill::SIGCHLD_NUMBER; the non-unix mailbox wire format
            // keeps Linux numbering by contract.
            if signal == crate::signals::SIGCHLD_NUMBER && !posixly {
                continue;
            }
            let Some(name) = super::trap_exec::signal_trap_name(signal) else {
                continue;
            };
            match crate::builtins::trap::get_trap_action(&self.shell_state.env_vars, &name) {
                Some(action) if !action.is_empty() => {
                    interrupt = Some(signal);
                    break;
                }
                // Explicitly ignored (trap '' USR1) or SIGCHLD under posix:
                // not fatal, not interrupting.
                Some(_) => continue,
                // jobs.c:4949-4957: an interactive shell ignores the
                // stop class for itself — a SIGTSTP addressed to the
                // shell neither stops nor interrupts its `wait`
                // (rubash#3467, see interactive_shell_ignores_stop_signal).
                None if self.interactive_shell_ignores_stop_signal(signal) => continue,
                None => {
                    // rubash#2233/#2346: an untrapped terminating
                    // signal GNU catches, interrupting the wait, is the
                    // termsig death, not the discard below (see the
                    // boundary dispatch's untrapped branch).
                    if self.note_untrapped_termsig(signal) {
                        return Err(ExecuteError::ExitCode(128 + signal));
                    }
                    // rubash#1825: the same classification the boundary
                    // dispatch's untrapped branch makes
                    // (run_pending_signal_traps): record the status and,
                    // in an interactive shell, mark the unit for
                    // DISCARD — GNU jobs.c:3315-3316 (ADDINTERRUPT)
                    // throws the interrupted wait to the top level as a
                    // discard, so the session survives with $?=128+sig
                    // instead of ending. A bare ExitCode here was read
                    // by the source driver as an exit jump and killed
                    // the whole interactive session at the wait.
                    // Non-interactive shells keep the exit
                    // classification, and the drained signals are not
                    // re-queued on this path: this delivery IS the
                    // wait's verdict.
                    self.exit_code = 128 + signal;
                    if self.invocation_interactive() {
                        self.signal_discard_pending = true;
                    }
                    return Err(ExecuteError::ExitCode(128 + signal));
                } // signals delivered but never named (signal_trap_name
                  // gives None for out-of-range) are dropped with the rest.
            }
        }
        crate::signals::requeue_pending_signals(signals);
        Ok(interrupt.map(|signal| 128 + signal))
    }

    fn background_jobs_output(
        &mut self,
        options: crate::builtins::jobs::JobsListOptions,
        requested_jobs: &[String],
        stderr: &mut Vec<u8>,
    ) -> Result<(String, i32), ExecuteError> {
        let jobs = if requested_jobs.is_empty() {
            // GNU builtins/jobs.def + jobs.c list_*_jobs: every listing form
            // calls cleanup_dead_jobs first, so dead jobs already notified
            // are gone before a line is printed.
            self.shell_state.job_table.cleanup_dead_jobs();
            self.ordered_background_jobs()
        } else {
            let mut selected = Vec::new();
            // GNU jobs.def jobs_builtin: each operand goes through
            // get_job_spec; a bad spec is sh_badjob'd and counted in
            // any_failed, and the builtin returns
            // `any_failed ? EXECUTION_FAILURE : EXECUTION_SUCCESS`
            // (jobs.def:174). The rubash#549 leniency is only about the
            // MESSAGE/resolution (a bare operand warns about the missing
            // `%' and is then resolved as if it had one), not the status:
            // GNU 5.3.20 probes give rc=1 for `jobs %99`, `jobs 99`,
            // `jobs foo` and `jobs %99 %1`, rc=0 when every operand
            // resolves (rubash#1123).
            let mut any_failed = false;
            for job in requested_jobs {
                let (spec, report) = if job.starts_with('%') {
                    (job.clone(), job.clone())
                } else {
                    writeln!(
                        stderr,
                        "{}jobs: warning: {job}: job specification requires leading `%'",
                        self.diagnostic_prefix()
                    )?;
                    (format!("%{job}"), job.clone())
                };
                match self.resolve_background_job_operand(&spec) {
                    JobOperandResolution::Pid(pid) => {
                        if let Some(job_id) =
                            self.shell_state.job_table.pid_to_job.get(&pid).copied()
                        {
                            if let Some(entry) = self.shell_state.job_table.jobs.get(&job_id) {
                                selected.push((
                                    self.background_job_number(pid),
                                    pid,
                                    entry.command.clone(),
                                ));
                            }
                        }
                    }
                    JobOperandResolution::Ambiguous => {
                        // GNU jobs.def:158-164: DUP_JOB is INVALID_JOB —
                        // the get_job_by_name diagnostic prints, then
                        // sh_badjob reports the spec itself.
                        any_failed = true;
                        writeln!(
                            stderr,
                            "{}jobs: {}: ambiguous job spec",
                            self.diagnostic_prefix(),
                            jobspec_match_name(&spec)
                        )?;
                        writeln!(
                            stderr,
                            "{}jobs: {report}: no such job",
                            self.diagnostic_prefix()
                        )?;
                    }
                    JobOperandResolution::NoMatch => {
                        any_failed = true;
                        writeln!(
                            stderr,
                            "{}jobs: {report}: no such job",
                            self.diagnostic_prefix()
                        )?;
                    }
                }
            }
            let output = self.render_background_jobs(options, selected);
            // jobs.def:172 list_one_job branch: notify after the
            // listing — a death the listing just reported prints its
            // stderr notice here (marking it J_NOTIFIED), and the
            // cleanup below retires it. Without the print the mark
            // never lands and the entry survives for the next listing
            // (rubash#2928: the per-command boundary flush that used
            // to do this is gone — the notify now rides the read).
            let _ = self.report_pending_signal_notices();
            // jobs.c:2231 list_one_job: explicit jobspec listing is followed
            // by cleanup_dead_jobs — a listed dead job leaves the table.
            self.shell_state.job_table.cleanup_dead_jobs();
            return Ok((output, i32::from(any_failed)));
        };
        let output = self.render_background_jobs(options, jobs);
        // jobs.def:137-141 JSTATE_ANY (plain `jobs`, `-l`, `-p`, `-n`): after
        // the listing, notify_and_cleanup removes the terminated jobs just
        // reported — the next `jobs`/`disown` must not see them. `-r`/`-s`
        // (JSTATE_RUNNING/JSTATE_STOPPED) skip this second cleanup.
        // The notify prints first (rubash#2928): its J_NOTIFIED mark is
        // what the cleanup below retires.
        if !options.running_only && !options.stopped_only {
            let _ = self.report_pending_signal_notices();
            self.shell_state.job_table.cleanup_dead_jobs();
        }
        Ok((output, 0))
    }

    fn ordered_background_jobs(&self) -> Vec<(usize, u32, String)> {
        // GNU jobs.c: the printed job number is the job's slot index
        // (alloc_job_entry), stable across removals — holes stay open, so
        // with jobs %1 and %3 the list shows `[1] [3]`, never a renumbered
        // `[1] [2]`.
        self.shell_state
            .job_table
            .jobs
            .values()
            .filter(|job| job.background)
            .filter_map(|job| {
                job.pids
                    .last()
                    .copied()
                    .map(|pid| (job.id as usize, pid, job.command.clone()))
            })
            .collect()
    }

    fn render_background_jobs(
        &mut self,
        options: crate::builtins::jobs::JobsListOptions,
        jobs: Vec<(usize, u32, String)>,
    ) -> String {
        let mut output = String::new();
        for (job_number, pid, source) in jobs {
            let state_text_opt = self
                .shell_state
                .job_table
                .pid_to_job
                .get(&pid)
                .and_then(|job_id| self.shell_state.job_table.jobs.get(job_id))
                .map(|job| match job.state {
                    crate::jobs::ProcessState::Running => "Running".to_string(),
                    crate::jobs::ProcessState::Stopped => "Stopped".to_string(),
                    // GNU jobs.c pretty_print_job: a job killed by a
                    // signal lists the signal description (Terminated,
                    // Killed, ...), not the flattened 128+signal status
                    // (rubash#1256).
                    crate::jobs::ProcessState::Completed => match job.term_signal {
                        Some(signal) => crate::signals::signal_death_description(signal),
                        None => match job.exit_status.unwrap_or(1) {
                            0 => "Done".to_string(),
                            status => format!("Exit {status}"),
                        },
                    },
                });
            // Apply state-based filters
            if options.running_only {
                if !state_text_opt.as_ref().map_or(false, |s| s == "Running") {
                    continue;
                }
            }
            if options.stopped_only {
                if !state_text_opt.as_ref().map_or(false, |s| s == "Stopped") {
                    continue;
                }
            }
            let job_id = self.shell_state.job_table.pid_to_job.get(&pid).copied();
            // GNU jobs.c J_NOTIFIED is a per-job flag, not a positional
            // index — job numbers shift as earlier jobs are removed.
            if options.changed_only
                && job_id
                    .and_then(|id| self.shell_state.job_table.jobs.get(&id))
                    .is_some_and(|entry| entry.notified)
            {
                continue;
            }
            let state_text = state_text_opt.unwrap_or_else(|| "Unknown".to_string());

            // GNU jobs.c:1969 printable_job_status: in the LONG format a
            // stopped job renders the stop signal's strsignal text —
            // SIGSTOP `Stopped (signal)`, SIGTTIN `Stopped (tty input)`,
            // SIGTTOU `Stopped (tty output)` (SIGTSTP's description is
            // plain `Stopped`). The short format and the notification
            // lines always use the plain state text (rubash#1246,
            // verified against GNU 5.3.20 in a pty).
            let display_text = if options.long && state_text == "Stopped" {
                let stop_signal = job_id
                    .and_then(|id| self.shell_state.job_table.jobs.get(&id))
                    .and_then(|job| job.stop_signal);
                stopped_long_text(stop_signal).unwrap_or(&state_text)
            } else {
                &state_text
            };

            // GNU jobs.c:2118-2120 pretty_print_pipeline: the trailing ` &`
            // is printed only while the job is RUNNING and not foreground —
            // the stored command text never contains it.
            let job_background = job_id
                .and_then(|id| self.shell_state.job_table.jobs.get(&id))
                .is_some_and(|entry| entry.background);
            let async_suffix = if state_text == "Running" && job_background {
                " &"
            } else {
                ""
            };

            // GNU jobs.c:2207 pretty_print_job: the job flag column is `+`
            // for the current job, `-` for the previous job, and a space
            // otherwise; a second space follows for the standard format and
            // the state field pads to LONGEST_SIGNAL_DESC (27, jobs.h:43).
            let marker = match self.shell_state.job_table.pid_to_job.get(&pid) {
                Some(job_id) if self.shell_state.job_table.current_job() == Some(*job_id) => '+',
                Some(job_id) if self.shell_state.job_table.previous_job() == Some(*job_id) => '-',
                _ => ' ',
            };

            if options.pids_only {
                output.push_str(&format!(
                    "{pid}
"
                ));
            } else if options.long {
                // jobs.c:2207 pretty_print_job prints `[%d]%c ` (one space
                // after the flag), then jobs.c:2065 print_pipeline formats
                // the pid with `%5ld` followed by one space — a 3-digit pid
                // gets `[1]-   492` (flag + 4 spaces), a 5-digit pid
                // `[1]+ 17063` (rubash#233: the old `{marker}  {pid}` shape
                // printed a fixed two spaces with a left-aligned pid).
                output.push_str(&format!(
                    "[{job_number}]{marker} {pid:>5} {display_text:<27}{source}{async_suffix}\n"
                ));
            } else {
                output.push_str(&format!(
                    "[{job_number}]{marker}  {state_text:<27}{source}{async_suffix}
"
                ));
            }
            // jobs.c:2219 pretty_print_job — printing a job's status IS
            // the notification, for every listing mode (plain `jobs`,
            // `-l`, `-n`); the flag is cleared on the next state change.
            if let Some(entry) = job_id.and_then(|id| self.shell_state.job_table.jobs.get_mut(&id))
            {
                entry.notified = true;
            }
        }
        output
    }

    pub(in crate::executor) fn execute_disown(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<i32, ExecuteError> {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let action = {
            let row = super::builtin_table::builtin_table_row("disown")
                .expect("disown row in BUILTIN_TABLE");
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
                            self.background_children.remove(pid);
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
                    self.background_children.clear();
                    self.procsub_stream_children.clear();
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
                                self.background_children.remove(&pid);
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
            self.background_children.remove(pid);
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

    /// GNU wait.def:294-311 / kill.def:226 / fg_bg.def:143 — the jobspec
    /// operand funnels through get_job_spec; `Ambiguous` (DUP_JOB)
    /// keeps its identity so callers can print
    /// `{name}: ambiguous job spec` rather than "no such job".
    pub(in crate::executor) fn resolve_background_job_operand(
        &self,
        job: &str,
    ) -> JobOperandResolution {
        if job.starts_with('%') {
            return match self.shell_state.job_table.resolve_jobspec(job) {
                crate::jobs::table::JobspecMatch::Job(job_id) => self
                    .shell_state
                    .job_table
                    .jobs
                    .get(&job_id)
                    .and_then(|entry| entry.pids.last().copied())
                    .map_or(JobOperandResolution::NoMatch, JobOperandResolution::Pid),
                crate::jobs::table::JobspecMatch::Ambiguous => JobOperandResolution::Ambiguous,
                crate::jobs::table::JobspecMatch::NoMatch => JobOperandResolution::NoMatch,
            };
        }
        let Some(pid) = job.parse::<u32>().ok() else {
            return JobOperandResolution::NoMatch;
        };
        // rubash#1022: pending procsub placeholders (a still-open persistent
        // `>(...)` — no recorded status yet) resolve like completed ones so
        // `kill -0`/`kill` reach the forked child; `wait` on one still
        // reports "not a child" (127) instead of blocking forever.
        if self.shell_state.job_table.pid_to_job.contains_key(&pid)
            || self
                .shell_state
                .job_table
                .completed_statuses
                .contains_key(&pid)
            || self
                .shell_state
                .job_table
                .procsub_placeholders
                .contains(&pid)
        {
            JobOperandResolution::Pid(pid)
        } else {
            JobOperandResolution::NoMatch
        }
    }

    /// rubash#2777: the last pid of a job retired by
    /// `cleanup_dead_jobs` (notification cleanup), for an explicit
    /// operand `wait %N` only. GNU `wait_for_job` (jobs.c:3401) reads
    /// the job's slot, which survives until the wait consumes it; a
    /// rubash job whose death notice already printed lost its slot,
    /// so a numeric `%N` with no live match falls back to the
    /// retained link and `wait_for_background_pid` answers from
    /// `completed_statuses` (the bgpids equivalent) — 137 for the
    /// killed job — instead of 127. A spec that is not a plain
    /// `%<digits>` has no retained link (GNU's current/previous
    /// markers reset on deletion, jobs.c:1535-1543), and a link whose
    /// saved status was wiped (bare-`wait` bgp_clear, jobs.c:2866)
    /// still lands in `wait_for_background_pid`'s NotFound arm, so
    /// 127 survives exactly where GNU has no record.
    fn retired_job_pid_for_wait_operand(&self, operand: &str) -> Option<u32> {
        let body = operand.strip_prefix('%')?;
        if body.is_empty() || !body.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let job_id: u32 = body.parse().ok()?;
        self.shell_state
            .job_table
            .completed_job_pids
            .get(&job_id)
            .copied()
    }

    pub(in crate::executor) fn resolve_background_job(&self, job: &str) -> Option<u32> {
        if job.starts_with('%') {
            return match self.resolve_background_job_operand(job) {
                JobOperandResolution::Pid(pid) => Some(pid),
                JobOperandResolution::Ambiguous | JobOperandResolution::NoMatch => None,
            };
        }
        match self.resolve_background_job_operand(job) {
            JobOperandResolution::Pid(pid) => Some(pid),
            JobOperandResolution::Ambiguous | JobOperandResolution::NoMatch => None,
        }
    }

    /// GNU jobs.def:283-289 disown_builtin: a numeric operand resolves by
    /// PID through get_job_by_pid -> jobs.c:1916 -> jobs.c:1878 find_job,
    /// which scans the LIVE jobs table only — bgpids (saved exit statuses)
    /// are NOT consulted. A dead job that a `jobs` listing already removed
    /// (POSIX cleanup, jobs.def:138-139 notify_and_cleanup) or a `wait`
    /// consumed (jobs.c:3438 wait_for_job J_NOTIFIED + delete) is therefore
    /// "no such job" for disown (rc 1). Contrast wait_for_single_pid
    /// (jobs.c:2741), which DOES fall back to bgp_search — the wait path
    /// keeps resolve_background_job's completed_statuses arm. The
    /// DUP_JOB (ambiguous) arm is kept too — jobs.def:287-291 reports
    /// the ambiguous diagnostic AND `sh_badjob` for it.
    fn resolve_disown_job_operand(&self, job: &str) -> JobOperandResolution {
        if job.starts_with('%') {
            return self.resolve_background_job_operand(job);
        }
        let Some(pid) = job.parse::<u32>().ok() else {
            return JobOperandResolution::NoMatch;
        };
        if self.shell_state.job_table.pid_to_job.contains_key(&pid) {
            JobOperandResolution::Pid(pid)
        } else {
            JobOperandResolution::NoMatch
        }
    }

    fn background_job_number(&self, pid: u32) -> usize {
        // Same slot-index numbering as ordered_background_jobs — the
        // printed `%N` must resolve to the same job `wait %N` sees.
        self.shell_state
            .job_table
            .pid_to_job
            .get(&pid)
            .map(|job_id| *job_id as usize)
            .unwrap_or(1)
    }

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
            let row = super::builtin_table::builtin_table_row(row_name)
                .expect("fg/bg row in BUILTIN_TABLE");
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
        let has_job_control =
            crate::builtins::set::shell_option_enabled(&self.shell_state.env_vars, "monitor");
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
            self.wait_for_background_pid_inner(pid, false, false, stop_window.as_ref())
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
        let posixly =
            crate::builtins::set::shell_option_enabled(&self.shell_state.env_vars, "posix");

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
            let row = super::builtin_table::builtin_table_row("suspend")
                .expect("suspend row in BUILTIN_TABLE");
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

    pub(in crate::executor) fn execute_history(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<i32, ExecuteError> {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let args = &cmd.words[1..];
        // builtins/history.def: The history builtin works for file I/O
        // (-r/-w/-a/-n) and listing even without `set -o history`.
        // remember_on_history only controls automatic recording. Create
        // a session history on demand so the builtin can read/list —
        // but only when no host provider is installed: an installed
        // provider IS the history list (the host owns interactive
        // history), so an auto-created empty session must not shadow
        // it (Executor::ensure_session_history owns the rule).
        self.ensure_session_history();
        if let Some(session) = self.shell_state.session_history.clone() {
            // The shell's own session history (scripts that ran
            // "set -o history") takes precedence over the host provider.
            let status = super::history_exec::execute_history_session(
                self,
                args,
                session,
                &mut stdout,
                &mut stderr,
            )?;
            self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
            return Ok(status);
        }
        let provider = self.history_provider.as_ref().cloned();
        if let Some(provider) = provider {
            // rubash#2007: the display base is host list state (readline
            // history.c:113 history_base; a stifled store advances it like
            // stifle_history/add_history, history.c:389-404,675-698), so the
            // provider contract carries it — the trait default is the
            // unstifled 1. Both the display numbering and the positive
            // `history -d' operands (history.def:203-216,243-260) are
            // history_base-based.
            let provider_history_base = provider.borrow_mut().history_base();
            // Detect history file I/O modes (-a/-n/-r/-w) and optional -c.
            let mut has_io = false;
            let mut do_append = false;
            let mut do_read_new = false;
            let mut do_read = false;
            let mut do_write = false;
            let mut do_clear = false;
            let mut file_arg: Option<String> = None;
            {
                let mut idx = 0;
                while let Some(arg) = args.get(idx) {
                    if arg == "--" {
                        idx += 1;
                        break;
                    }
                    if !arg.starts_with('-') || arg == "-" {
                        break;
                    }
                    for option in arg[1..].chars() {
                        match option {
                            'a' => {
                                has_io = true;
                                do_append = true;
                            }
                            'n' => {
                                has_io = true;
                                do_read_new = true;
                            }
                            'r' => {
                                has_io = true;
                                do_read = true;
                            }
                            'w' => {
                                has_io = true;
                                do_write = true;
                            }
                            'c' => {
                                do_clear = true;
                            }
                            _ => {}
                        }
                    }
                    idx += 1;
                }
                if has_io {
                    file_arg = args.get(idx).cloned();
                }
                // GNU history.def:145: only one of -anrw may be given.
                let io_flags = [do_append, do_read_new, do_read, do_write]
                    .iter()
                    .filter(|flag| **flag)
                    .count();
                if io_flags > 1 {
                    writeln!(
                        stderr,
                        "{}history: cannot use more than one of -anrw",
                        self.diagnostic_prefix()
                    )?;
                    self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                    return Ok(1);
                }
            }

            if has_io {
                let from_histfile = file_arg.is_none();
                // builtins/history.def history_builtin: the
                // null-filename block prints its diagnostic and returns
                // `interactive ? EXECUTION_SUCCESS : EXECUTION_FAILURE'
                // (shell.c:143 `interactive'; rubash#1830) — the
                // engine's interactive_reader_session predicate.
                let null_filename_status = if self.interactive_reader_session() {
                    0
                } else {
                    1
                };
                let Some(file) = file_arg.or_else(|| self.get_env("HISTFILE").map(String::from))
                else {
                    // builtins/history.def history_builtin file branch:
                    // no operand and $HISTFILE unset is the `parameter
                    // null or not set' diagnostic (rubash#1633).
                    writeln!(
                        stderr,
                        "{}history: HISTFILE: parameter null or not set",
                        self.diagnostic_prefix()
                    )?;
                    self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                    return Ok(null_filename_status);
                };
                if file.is_empty() {
                    // builtins/history.def: a null $HISTFILE and an
                    // explicitly empty operand are distinct diagnostics
                    // (rubash#1289 B3, rubash#1633).
                    writeln!(
                        stderr,
                        "{}history: {}",
                        self.diagnostic_prefix(),
                        if from_histfile {
                            "HISTFILE: parameter null or not set"
                        } else {
                            "empty filename"
                        }
                    )?;
                    self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                    return Ok(null_filename_status);
                }
                // The resolved filename names a real file: fold a
                // stored E400 pair to the raw char before every
                // provider call and diagnostic below (rubash#3076;
                // twin of the history_exec.rs resolution point).
                let file = crate::executor::substitution_metadata::fold_literal_char_escapes(&file);
                // niubash#646: sv_histtimefmt (variables.c:6168-6177) arms
                // the file faces whenever HISTTIMEFORMAT exists as a
                // variable (`history_write_timestamps = (v != 0)`), and
                // the effective stamps come from the host's
                // entry_timestamps channel or the engine's dispatch-time
                // ledger. Fetched before the scoped borrows below — and
                // after a `-c` clears the list, so a stamp slice never
                // outlives the list it ran parallel to.
                if do_clear {
                    provider.borrow_mut().clear()?;
                    // `-c` empties entries and timestamps together
                    // (builtins/history.def:185); the ledger follows.
                    self.sync_provider_stamp_ledger();
                    let _ = std::fs::write(&file, "");
                }
                let write_ts = self.get_env("HISTTIMEFORMAT").is_some();
                let io_stamps = if write_ts {
                    self.provider_history_stamps().unwrap_or_default()
                } else {
                    Vec::new()
                };
                // The file modes report through the builtin's own
                // diagnostic surface, exactly like the session path in
                // history_exec.rs: an io failure is a builtin outcome
                // with status 1, never an executor error leaking the
                // bare io text out of the builtin (rubash#1830 —
                // `history -a <missing-dir>/f` through a host provider
                // surfaced as just `No such file or directory`).
                if do_append {
                    // histfile.c:815 history_append: with
                    // history_write_timestamps a stamped entry is two file
                    // lines (`#<epoch>` then the command). The plain call
                    // below is the unarmed legacy path — byte-identical
                    // to the trait default.
                    let outcome = if write_ts {
                        provider
                            .borrow_mut()
                            .append_history_timestamped(&file, &io_stamps)
                    } else {
                        provider.borrow_mut().append_history(&file)
                    };
                    if let Err(err) = outcome {
                        // bashhist.c:450 maybe_append_history: the
                        // `cannot create' line belongs to the branch
                        // where the target does not exist (stat ->
                        // ENOENT, the pre-create open fails); every
                        // other append failure stays silent. The
                        // portable form of that condition is the
                        // error's NotFound kind.
                        if err.kind() == std::io::ErrorKind::NotFound {
                            writeln!(
                                stderr,
                                "{}history: {file}: cannot create: {}",
                                self.diagnostic_prefix(),
                                crate::posix_errors::message(&err)
                            )?;
                        }
                        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                        return Ok(1);
                    }
                }
                if do_read_new {
                    let outcome = provider.borrow_mut().read_new_history(&file);
                    if outcome.is_err() {
                        // GNU read failures are silent: the
                        // read-error report in builtins/history.def
                        // is wrapped in `#if 0' in both the RFLAG
                        // branch (history.def:303) and the NFLAG
                        // branch (history.def:322), so -r/-n return
                        // EXECUTION_FAILURE with no diagnostic
                        // (rubash#1852).
                        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                        return Ok(1);
                    }
                    // The list grew by the file's new entries; the ledger
                    // fills their read-time stamps (histfile.c add_history
                    // → hist_inittime; per-entry file stamp parsing through
                    // a provider is the host's niubash#622 read face).
                    self.sync_provider_stamp_ledger();
                }
                if do_read {
                    let outcome = provider.borrow_mut().read_history(&file);
                    if outcome.is_err() {
                        // Silent, like -n above (rubash#1852).
                        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                        return Ok(1);
                    }
                    self.sync_provider_stamp_ledger();
                }
                if do_write {
                    // histfile.c:738 history_write_slow: with
                    // history_write_timestamps each entry that HAS a stamp
                    // is preceded by its `#<epoch>` line; HISTFILESIZE
                    // still counts command lines (histfile.c:633). The
                    // plain call is the unarmed legacy path — a store that
                    // has not opted into the stamp channel must not find
                    // `#<epoch>` side lines its reader would swallow as
                    // entries (the niubash#646 file-face blocker).
                    let outcome = if write_ts {
                        provider
                            .borrow_mut()
                            .write_history_timestamped(&file, &io_stamps)
                    } else {
                        provider.borrow_mut().write_history(&file)
                    };
                    if outcome.is_err() {
                        // GNU write_history failures are silent
                        // (histfile.c history_do_write returns the
                        // errno unreported).
                        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                        return Ok(1);
                    }
                }
                self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                return Ok(0);
            }

            let clear = do_clear || args.iter().any(|arg| arg == "-c" || arg == "-pc");
            let save = args.iter().position(|arg| arg == "-s" || arg == "-ps");
            let delete = args.iter().position(|arg| arg == "-d");
            // niubash#646: display_history renders the entry stamps only
            // when HISTTIMEFORMAT is set AND non-empty
            // (builtins/history.def:400 `histtimefmt && *histtimefmt`),
            // while sv_histtimefmt arms the file faces on the variable's
            // bare existence (variables.c:6168-6177) — the same split the
            // session path keeps in history_exec.rs.
            let time_format = self
                .get_env("HISTTIMEFORMAT")
                .filter(|format| !format.is_empty())
                .map(str::to_string);
            let entries = if clear {
                provider.borrow_mut().clear()?;
                // builtins/history.def:185: -c clears entries and
                // timestamps together; the ledger follows.
                self.sync_provider_stamp_ledger();
                Vec::new()
            } else if let Some(index) = save {
                let command = args[index + 1..].join(" ");
                if !command.is_empty() {
                    provider.borrow_mut().append(command)?;
                    // The -s push is an add_history: its stamp is the add
                    // time (readline/history.c hist_inittime).
                    self.sync_provider_stamp_ledger();
                }
                Vec::new()
            } else if let Some(index) = delete {
                let mut entries = provider.borrow_mut().entries()?;
                // GNU 5.3 history.def:190-222: `history -d start-end`
                // deletes the INCLUSIVE range. The separator scan starts
                // after a leading '-' (so `-2-4` is start -2, end 4);
                // negative numbers count back from the end of the list
                // (-1 is the last entry), positive numbers are the
                // displayed numbers (offset by history_base = 1).
                // remove_history_range (lib/readline/history.c) silently
                // refuses first > last and out-of-range positions.
                let history_number = |text: &str| -> Option<i128> {
                    let value: i128 = text.parse().ok()?;
                    let length = entries.len() as i128;
                    if text.starts_with('-') && value < 0 {
                        Some(value + length)
                    } else if value > 0 {
                        // Positive operands are display numbers, offset by
                        // history_base (history.def:243-260) — the provider
                        // base, not a hard-wired 1 (rubash#2007).
                        Some(value - provider_history_base as i128)
                    } else {
                        Some(0)
                    }
                };
                if let Some(arg) = args.get(index + 1) {
                    let search_from = if arg.starts_with('-') { 1 } else { 0 };
                    let range_pos = arg[search_from..].find('-').map(|pos| pos + search_from);
                    if let Some(pos) = range_pos {
                        let (start_text, end_text) = (&arg[..pos], &arg[pos + 1..]);
                        match (history_number(start_text), history_number(end_text)) {
                            (Some(start), Some(end))
                                if start >= 0
                                    && end >= 0
                                    && (start as usize) < entries.len()
                                    && (end as usize) < entries.len()
                                    && start <= end =>
                            {
                                entries.drain(start as usize..=end as usize);
                                // The stamp ledger mirrors the exact index
                                // surgery: remove_history_range moves the
                                // HIST_ENTRY structs with their timestamp
                                // fields intact (lib/readline/history.c),
                                // so survivors keep their own stamps.
                                {
                                    let mut ledger = self.provider_stamp_ledger.borrow_mut();
                                    if (start as usize) < ledger.len() {
                                        let last = (end as usize).min(ledger.len() - 1);
                                        ledger.drain(start as usize..=last);
                                    }
                                }
                                provider.borrow_mut().replace(entries.clone())?;
                                self.sync_provider_stamp_ledger();
                            }
                            _ => {
                                writeln!(
                                    stderr,
                                    "{}history: {arg}: history position out of range",
                                    self.diagnostic_prefix()
                                )?;
                                self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                                return Ok(1);
                            }
                        }
                    } else if let Some(value) = history_number(arg) {
                        if value >= 0 && (value as usize) < entries.len() {
                            entries.remove(value as usize);
                            // Ledger mirror: the removed entry's stamp goes
                            // with it; the survivors' stamps travel with
                            // their entries (remove_history_range keeps the
                            // timestamp fields attached).
                            {
                                let mut ledger = self.provider_stamp_ledger.borrow_mut();
                                if (value as usize) < ledger.len() {
                                    ledger.remove(value as usize);
                                }
                            }
                            provider.borrow_mut().replace(entries.clone())?;
                            self.sync_provider_stamp_ledger();
                        } else {
                            writeln!(
                                stderr,
                                "{}history: {arg}: history position out of range",
                                self.diagnostic_prefix()
                            )?;
                            self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                            return Ok(1);
                        }
                    }
                }
                Vec::new()
            } else {
                provider.borrow_mut().entries()?
            };
            let mut surplus = false;
            // niubash#646: the stamps behind the listing come from the
            // host's entry_timestamps channel (niubash#622) or, when that
            // is not carrying stamps, the engine's dispatch-time ledger —
            // synced here so entries the engine never observed (loaded
            // before the first dispatch) still carry their read-time
            // stamps, the histfile.c add_history shape, instead of
            // rendering stamp-less (`??`).
            let stamps = if time_format.is_some() {
                self.provider_history_stamps().unwrap_or_default()
            } else {
                Vec::new()
            };
            let status = crate::builtins::history::execute_with_history(
                args,
                &self.diagnostic_prefix(),
                &entries,
                provider_history_base,
                time_format.as_deref(),
                &stamps,
                &self.shell_state.env_vars,
                &mut stdout,
                &mut stderr,
                &mut surplus,
            )?;
            if surplus {
                // rubash#1660: no_args DISCARD (see history_exec.rs).
                self.raise_evalerror_abort();
                self.evalerror_exit_toomany_pending.set(true);
            }
            self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
            return Ok(status);
        }
        let (status, surplus) = crate::builtins::history::execute_with_io(
            args,
            &self.diagnostic_prefix(),
            &mut stderr,
        )?;
        if surplus {
            // rubash#1660: no_args DISCARD (see history_exec.rs).
            self.raise_evalerror_abort();
            self.evalerror_exit_toomany_pending.set(true);
        }
        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
        Ok(status)
    }

    pub(in crate::executor) fn execute_fc(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<i32, ExecuteError> {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let posix_mode = self
            .get_env("__RUBASH_POSIX_MODE")
            .map(|v| v == "1")
            .unwrap_or(false);
        let session = self.shell_state.session_history.clone();
        let result = if let Some(session) = session.as_ref() {
            let (entries, base, last_added) = {
                let shell = session.borrow();
                (shell.entries.clone(), shell.base, shell.last_line_added)
            };
            // fc.def:334: rh = remember_on_history (the `history` set -o
            // option; on for interactive shells).
            let remember =
                crate::builtins::set::shell_option_enabled(&self.shell_state.env_vars, "history");
            crate::builtins::fc::execute_with_history(
                &cmd.words[1..],
                &self.diagnostic_prefix(),
                entries,
                base,
                last_added,
                remember,
                posix_mode,
                &mut stdout,
                &mut stderr,
            )?
        } else {
            // fc.def:328-335 over the host store: the provider path
            // mirrors the interactive shapes the formula was written for.
            // rh (remember_on_history) is ON — the bridge replaces the
            // engine's interactive recording, which init_interactive arms
            // unconditionally (shell.c:1830-1842 `remember_on_history =
            // enable_history_list`, default 1); the host recorded the
            // submitted line before dispatch (the contract's
            // save-at-accept shape), so whether the in-flight line is
            // actually IN the list comes from the provider's
            // last_line_added channel (bashhist.c:174, set by
            // really_add_history:957-964) instead of a hard-wired false —
            // that hard-wiring is what let `fc -l` list the fc line
            // itself and the whole history (rubash#2006). history_base is
            // host list state (rubash#2007). Both trait channels default
            // to the GNU C initializers, so providers predating the
            // contract keep compiling and behave as before.
            let (provider_entries, provider_base, provider_last_added) =
                match self.history_provider.as_ref() {
                    Some(provider) => {
                        let mut p = provider.borrow_mut();
                        let entries = p.entries()?;
                        (entries, p.history_base(), p.last_line_added())
                    }
                    None => (Vec::new(), 1, false),
                };
            crate::builtins::fc::execute_with_history(
                &cmd.words[1..],
                &self.diagnostic_prefix(),
                provider_entries,
                provider_base,
                provider_last_added,
                true,
                posix_mode,
                &mut stdout,
                &mut stderr,
            )?
        };
        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
        match result {
            crate::builtins::fc::FcResult::EditWith {
                editor,
                start,
                end,
                rev,
                drop_last_entry,
            } => {
                // fc.def edit_and_execute_command: write the selected
                // entries to a temp file, run the editor with inherited
                // stdio, read the result back, remember and execute it.
                // The fc-line deletion (fc.def:403-421) happens first:
                // EditWith indices address the post-deletion list. An
                // empty selection still runs the editor on an empty
                // file, exactly like GNU (#1117).
                if drop_last_entry {
                    if let Some(session) = session.as_ref() {
                        let mut shell = session.borrow_mut();
                        if !shell.entries.is_empty() {
                            shell.entries.pop();
                            shell.timestamps.pop();
                        }
                    } else {
                        // fc.def:403-405 bash_delete_last_history
                        // (bashhist.c:392-417) deletes from THE history
                        // list; with no engine session the provider IS
                        // that list (rubash#2006) — drop the fc line the
                        // same way the session path pops above.
                        self.history_provider_drop_last();
                    }
                }
                let indices: Vec<usize> = if rev {
                    (start..=end).rev().collect()
                } else {
                    (start..=end).collect()
                };
                let session_entries: Vec<String> = session
                    .as_ref()
                    .map(|s| s.borrow().entries.clone())
                    .unwrap_or_default();
                let selected: Vec<String> = indices
                    .iter()
                    .filter(|i| **i < session_entries.len())
                    .map(|i| session_entries[*i].clone())
                    .collect();
                let editor_name = editor
                    .or_else(|| self.get_env("FCEDIT").map(String::from))
                    .or_else(|| self.get_env("EDITOR").map(String::from))
                    .unwrap_or_else(|| String::from("vi"));
                // fc.def: sh_mktmpfp ("bash-fc", MT_USERANDOM|MT_USETMPDIR)
                // -- a six-character random suffix, created exclusively.
                let file_text = if selected.is_empty() {
                    String::new()
                } else {
                    selected.join("\n") + "\n"
                };
                let mut path = std::env::temp_dir();
                let mut rng_state = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos() as u64)
                    .unwrap_or(0x9e37_79b9_7f4a_7c15)
                    ^ (std::process::id() as u64).rotate_left(17)
                    | 1;
                let mut created = false;
                for _ in 0..16 {
                    let suffix: String = (0..6)
                        .map(|_| {
                            // xorshift64*; take a letter/digit like mkstemp.
                            rng_state ^= rng_state >> 12;
                            rng_state ^= rng_state << 25;
                            rng_state ^= rng_state >> 27;
                            let v = (rng_state.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 58) as u8;
                            match v % 62 {
                                0..=25 => char::from(b'a' + v % 62),
                                26..=51 => char::from(b'A' + v % 62 - 26),
                                _ => char::from(b'0' + v % 62 - 52),
                            }
                        })
                        .collect();
                    path.push(format!("bash-fc.{suffix}"));
                    match std::fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(&path)
                    {
                        Ok(mut file) => {
                            created = file.write_all(file_text.as_bytes()).is_ok();
                            break;
                        }
                        Err(_) => {
                            path.pop();
                        }
                    }
                }
                if !created {
                    writeln!(
                        stderr,
                        "{pfx}fc: cannot open temp file",
                        pfx = self.diagnostic_prefix(),
                    )?;
                    self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                    return Ok(1);
                }
                // fc.def edit_and_execute_command: the editor string is
                // a shell COMMAND LINE run through parse_and_execute with
                // the temp file appended (sprintf "%s %s", ename, fn) —
                // builtins, functions and multi-word editors all work
                // (`fc -e :`, `fc -e 'sed -i s/a/b/'`), and any failure
                // makes fc fail with EXECUTION_FAILURE (#1117).
                let editor_line = format!("{editor_name} {}", path.display());
                let editor_tokens = crate::lexer::tokenize(&editor_line);
                let mut editor_ast = crate::parser::parse_with_options(
                    &editor_tokens,
                    crate::parser::ParseLoopOptions {
                        stray_close_is_error: true,
                        diagnostic_text: None,
                        source_text: Some(editor_line.as_str().into()),
                        source_line_offset: 0,
                    },
                );
                self.apply_command_output_redirects(cmd, &mut editor_ast)?;
                let editor_result = self.with_compound_output_redirects(cmd, |executor| {
                    executor.execute_ast(&editor_ast)
                });
                let editor_status = self.exit_code;
                match editor_result {
                    Ok(()) if editor_status == 0 => {}
                    Ok(()) => {
                        let _ = std::fs::remove_file(&path);
                        self.exit_code = 1;
                        return Ok(1);
                    }
                    Err(ExecuteError::ExitCode(code)) => {
                        let _ = std::fs::remove_file(&path);
                        return Err(ExecuteError::ExitCode(code));
                    }
                    Err(_) => {
                        let _ = std::fs::remove_file(&path);
                        self.exit_code = 1;
                        return Ok(1);
                    }
                }
                let edited = std::fs::read_to_string(&path).unwrap_or_default();
                let _ = std::fs::remove_file(&path);
                let edited = edited.trim_end().to_string();
                if edited.is_empty() {
                    return Ok(0);
                }
                // fc.def:539: echo_input_at_read = 1 before fc_execute_file.
                // y.tab.c:5071-5075: each input line is echoed to stderr —
                // the COMMAND's stderr, so an `fc ... 2>file` redirect
                // captures the echo like any builtin diagnostic. The raw
                // eprintln! here bypassed the redirect entirely
                // (rubash#1211). The echo is written below, inside the
                // compound-redirect scope: that scope is what binds fd 2
                // to the command's redirect target, and writing before it
                // opens would lose the bytes to its truncation.
                let mut echo = Vec::new();
                for line in edited.lines() {
                    use std::io::Write as _;
                    let _ = writeln!(echo, "{line}");
                }
                if let Some(session) = session.as_ref() {
                    let control = self.get_env("HISTCONTROL").unwrap_or_default();
                    let ignore = self.get_env("HISTIGNORE").unwrap_or_default();
                    let histsize =
                        crate::history::SessionHistory::size_limit(self.get_env("HISTSIZE"));
                    // readline/history.c hist_inittime: the stamp an
                    // entry takes is armed by the first HISTTIMEFORMAT
                    // bind (rubash#3392).
                    let comment_char_armed = self.shell_state.history_comment_char_armed
                        || self.get_env("HISTTIMEFORMAT").is_some();
                    let mut shell = session.borrow_mut();
                    // The fc-line entry was already deleted above
                    // (fc.def:403-421); the executed text is remembered
                    // in its place (fc_execute_file with
                    // remember_on_history forced on, fc.def:530).
                    // fc.def:770-780 fc_replhist returns early on an
                    // empty command (`*command == '\0'`) — the empty
                    // guard lives at the fc caller, not in the shared
                    // record gate (rubash#3329).
                    let was_recorded = if edited.is_empty() {
                        false
                    } else {
                        shell.record(&edited, &control, &ignore, histsize, comment_char_armed)
                    };
                    shell.last_line_added = was_recorded;
                }
                let tokens = crate::lexer::tokenize(&edited);
                let mut ast = crate::parser::parse_with_options(
                    &tokens,
                    crate::parser::ParseLoopOptions {
                        stray_close_is_error: true,
                        diagnostic_text: None,
                        source_text: Some(edited.as_str().into()),
                        source_line_offset: 0,
                    },
                );
                self.apply_command_output_redirects(cmd, &mut ast)?;
                self.with_compound_output_redirects(cmd, |executor| {
                    // rubash#1211: the fc echo (built above) goes to fd 2
                    // as bound by this command's redirects, BEFORE the
                    // re-executed text runs — GNU's echo_input_at_read
                    // order (fc.def:539).
                    executor.write_default_stderr(&echo)?;
                    let saved_suppress = executor.suppress_debug_trap_verbose.replace(true);
                    let res = executor.execute_ast(&ast);
                    executor.suppress_debug_trap_verbose.set(saved_suppress);
                    res
                })?;
                Ok(self.exit_code)
            }
            crate::builtins::fc::FcResult::Status(status) => Ok(status),
            crate::builtins::fc::FcResult::Reexec { command } => {
                // fc -s: the substituted command is remembered (the C
                // parse_and_execute remembers it) and then executed.
                if let Some(session) = session.as_ref() {
                    let control = self.get_env("HISTCONTROL").unwrap_or_default();
                    let ignore = self.get_env("HISTIGNORE").unwrap_or_default();
                    let histsize =
                        crate::history::SessionHistory::size_limit(self.get_env("HISTSIZE"));
                    // readline/history.c hist_inittime: the stamp an
                    // entry takes is armed by the first HISTTIMEFORMAT
                    // bind (rubash#3392).
                    let comment_char_armed = self.shell_state.history_comment_char_armed
                        || self.get_env("HISTTIMEFORMAT").is_some();
                    let mut shell = session.borrow_mut();
                    // fc.def fc_replhist (766-780): for a non-empty
                    // command the executed command REPLACES the last
                    // entry — `bash_delete_last_history` runs
                    // UNCONDITIONALLY, then `maybe_add_history` adds
                    // the new command. The delete is NOT gated on
                    // `hist_last_line_added`: whenever the `fc -s`
                    // line itself was never recorded — e.g.
                    // interactively when HISTIGNORE filters it, or
                    // when the script driver takes the history-off
                    // branch (script_driver.rs:2301) — the gate left
                    // the previous entry in place and the new command
                    // was APPENDED (rubash#3391 face 2). The same
                    // unconditional delete is what GNU does interactively
                    // when HISTIGNORE filters the `fc` line itself: the
                    // previous real command is deleted and the new one
                    // takes its place (PTY probe vs GNU 5.3.20, clean
                    // HISTFILE, HISTIGNORE="fc *").
                    // `bash_delete_last_history` (bashhist.c:392) is a
                    // no-op on an empty list, hence the emptiness guard
                    // below. fc_replhist returns early on an empty command
                    // (fc.def:770-780 `*command == '\0'`) BEFORE the
                    // delete, so an empty command pops nothing and
                    // records nothing (rubash#3329).
                    let was_recorded = if command.is_empty() {
                        false
                    } else {
                        if !shell.entries.is_empty() {
                            shell.entries.pop();
                            shell.timestamps.pop();
                        }
                        shell.record(&command, &control, &ignore, histsize, comment_char_armed)
                    };
                    shell.last_line_added = was_recorded;
                }
                let tokens = crate::lexer::tokenize(&command);
                let mut ast = crate::parser::parse_with_options(
                    &tokens,
                    crate::parser::ParseLoopOptions {
                        stray_close_is_error: true,
                        diagnostic_text: None,
                        source_text: Some(command.as_str().into()),
                        source_line_offset: 0,
                    },
                );
                self.apply_command_output_redirects(cmd, &mut ast)?;
                self.with_compound_output_redirects(cmd, |executor| executor.execute_ast(&ast))?;
                Ok(self.exit_code)
            }
        }
    }
    pub(in crate::executor) fn execute_completion_builtin(
        &mut self,
        cmd: &CommandNode,
        builtin: crate::builtins::complete::CompletionBuiltin,
    ) -> Result<i32, ExecuteError> {
        let mut stdout: Vec<u8> = Vec::new();
        let mut stderr: Vec<u8> = Vec::new();
        let diagnostic_prefix = self.diagnostic_prefix();
        if matches!(
            builtin,
            crate::builtins::complete::CompletionBuiltin::Complete
        ) {
            let args = &cmd.words[1..];
            // complete_builtin (complete.def:386-489): parse the words once,
            // then -p print / -r remove / register per name against the
            // registry. Bare complete (no words) prints all specs.
            if args.is_empty() {
                for (name, cs) in self.shell_state.completion_specs.iter() {
                    crate::builtins::complete::print_compspec_line(name, cs, &mut stdout)?;
                }
                self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                return Ok(0);
            }
            let parsed = match crate::builtins::complete::parse_completion_options(
                builtin,
                args,
                &diagnostic_prefix,
                &mut stderr,
            )? {
                Err(status) => {
                    self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                    return Ok(status);
                }
                Ok(parsed) => parsed,
            };
            // -D overrides -E overrides -I (complete.def:417-424); the
            // pseudo names are the registry keys themselves.
            let pseudo: Option<&str> = if parsed.dflag {
                Some("-D")
            } else if parsed.eflag {
                Some("-E")
            } else if parsed.iflag {
                Some("-I")
            } else {
                None
            };
            // GNU names the pseudo compspecs by their pcomplete.h magic
            // names in diagnostics (`complete: _DefaultCmD_: no completion
            // specification`), while -p prints the -D/-E flag form
            // (rubash#1090).
            let pseudo_diag_name = pseudo.map(|flag| match flag {
                "-D" => "_DefaultCmD_",
                "-E" => "_EmptycmD_",
                _ => "_InitialWorD_",
            });
            if parsed.pflag {
                // -p overrides everything else (complete.def:426-441).
                let mut status = 0;
                if let Some(pseudo) = pseudo {
                    match self.shell_state.completion_specs.get(pseudo) {
                        Some(cs) => {
                            crate::builtins::complete::print_compspec_line(
                                pseudo,
                                cs,
                                &mut stdout,
                            )?;
                        }
                        None => {
                            writeln!(
                                stderr,
                                "{diagnostic_prefix}complete: {}: no completion specification",
                                pseudo_diag_name.unwrap_or(pseudo)
                            )?;
                            status = 1;
                        }
                    }
                } else if !parsed.operands.is_empty() {
                    // print_cmd_completions (complete.def:630-650): argument
                    // order, unknown names error and fail the builtin.
                    for target in &parsed.operands {
                        match self.shell_state.completion_specs.get(target.as_str()) {
                            Some(cs) => {
                                crate::builtins::complete::print_compspec_line(
                                    target,
                                    cs,
                                    &mut stdout,
                                )?;
                            }
                            None => {
                                writeln!(
                                    stderr,
                                    "{diagnostic_prefix}complete: {target}: no completion specification"
                                )?;
                                status = 1;
                            }
                        }
                    }
                } else {
                    for (name, cs) in self.shell_state.completion_specs.iter() {
                        crate::builtins::complete::print_compspec_line(name, cs, &mut stdout)?;
                    }
                }
                self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                return Ok(status);
            }
            if parsed.rflag {
                // -r next (complete.def:443-458); remove_cmd_completions
                // errors on unknown names, bare -r flushes the table.
                let mut status = 0;
                if let Some(pseudo) = pseudo {
                    if !self.shell_state.completion_specs.remove(pseudo) {
                        writeln!(
                            stderr,
                            "{diagnostic_prefix}complete: {}: no completion specification",
                            pseudo_diag_name.unwrap_or(pseudo)
                        )?;
                        status = 1;
                    }
                } else if !parsed.operands.is_empty() {
                    for target in &parsed.operands {
                        if !self.shell_state.completion_specs.remove(target) {
                            writeln!(
                                stderr,
                                "{diagnostic_prefix}complete: {target}: no completion specification"
                            )?;
                            status = 1;
                        }
                    }
                } else {
                    self.shell_state.completion_specs.flush();
                }
                self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                return Ok(status);
            }
            if parsed.operands.is_empty() && parsed.opt_given && pseudo.is_none() {
                // complete.def:460-464 `if (wl == 0 && list == 0 && opt_given)`:
                // options but no names and no -p/-r/-D/-E/-I print usage and
                // fail with EX_USAGE. The -D/-E/-I word list (wl, built at
                // complete.def:417-424 from DEFAULTCMD/EMPTYCMD/INITIALWORD)
                // counts as a name, so `complete -D -F fn` registers the
                // default-command compspec silently with status 0 —
                // bash_completion:3617's dynamic loader depends on it
                // (rubash#133).
                crate::builtins::complete::write_usage(builtin, &mut stderr)?;
                self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                return Ok(2); // EX_USAGE
            }
            // Register the compspec (complete.def:480-485): the loop
            // runs over `wl ? wl : list` — with -D/-E/-I present the
            // single pseudo word REPLACES the operand list, so the
            // operands never land in the regular table (rubash#2719).
            let spec = crate::builtins::complete::Compspec::from_parsed(&parsed);
            if let Some(pseudo) = pseudo {
                self.shell_state.completion_specs.insert(pseudo, spec);
            } else {
                for target in &parsed.operands {
                    self.shell_state
                        .completion_specs
                        .insert(target, spec.clone());
                }
            }
            self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
            return Ok(0);
        }
        if matches!(
            builtin,
            crate::builtins::complete::CompletionBuiltin::Compopt
        ) {
            // compopt_builtin (complete.def:817-917). The NAME forms need
            // the completion registry, so the executor arm owns them; the
            // registry-free bare form lives in complete.rs execute_compopt.
            let args = &cmd.words[1..];
            let parsed = match crate::builtins::complete::parse_compopt_options(
                args,
                &diagnostic_prefix,
                &mut stderr,
            )? {
                Err(status) => {
                    self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                    return Ok(status);
                }
                Ok(parsed) => parsed,
            };
            // complete.def:852-861: -D wins over -E wins over -I (the
            // if/else chain builds exactly one pseudo word). GNU's word is
            // the pcomplete.h:109-111 magic name; rubash's registry keys the
            // pseudo specs as "-D"/"-E"/"-I" (see the complete arm above), so
            // the lookup key and the reported name differ by design.
            let pseudo: Option<(&str, &str)> = if parsed.dflag {
                Some(("_DefaultCmD_", "-D"))
            } else if parsed.eflag {
                Some(("_EmptycmD_", "-E"))
            } else if parsed.iflag {
                Some(("_InitialWorD_", "-I"))
            } else {
                None
            };
            // complete.def:862-886: `list == 0 && wl == 0` is the
            // completion-state form. Inside a live completion attempt
            // (RL_STATE_COMPLETING set AND pcomp_curcs != NULL — the
            // ports are `line_completion_depth` / `pcomp_curcs`) it
            // operates on the governing compspec copy: bare prints the
            // compopts line, `-o/+o` sets the bits on the copy for the
            // rest of this attempt. Outside it always errors.
            if parsed.operands.is_empty() && pseudo.is_none() {
                if self.shell_state.line_completion_depth == 0
                    || self.shell_state.pcomp_curcs.borrow().is_none()
                {
                    writeln!(
                        stderr,
                        "{diagnostic_prefix}compopt: not currently executing completion function"
                    )?;
                    self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                    return Ok(1); // EXECUTION_FAILURE
                }
                let curcmd = self
                    .shell_state
                    .pcomp_curcmd
                    .borrow()
                    .clone()
                    .unwrap_or_default();
                if parsed.on_options == 0 && parsed.off_options == 0 {
                    // complete.def:870-874 print_compopts (pcomp_curcmd,
                    // cs, 1) → stdout.
                    if let Some(cs) = self.shell_state.pcomp_curcs.borrow().as_ref() {
                        crate::builtins::complete::print_compopts_line(&curcmd, cs, &mut stdout)?;
                    }
                } else {
                    // complete.def:876-884: set the -o bits, clear the +o
                    // bits on the copy. The mutated copy is NOT thrown
                    // away: completion_dynamic_for_line reads its options
                    // back into CompgenDynamic::options_override before
                    // restoring the saved spec (GNU *foundp |= cs->options
                    // after generation, pcomplete.c gen_progcomp_
                    // completions), so the fallback decisions and the
                    // insert policy see the mutated bits (rubash#2572).
                    if let Some(cs) = self.shell_state.pcomp_curcs.borrow_mut().as_mut() {
                        cs.options |= parsed.on_options;
                        cs.options &= !parsed.off_options;
                    }
                }
                self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                return Ok(0); // EXECUTION_SUCCESS
            }
            // complete.def:893-911: `for (l = wl ? wl : list; ...)` — the
            // pseudo word replaces the operand list when present.
            let mut status = 0;
            // (print name, diagnostic name, registry key): GNU compopt
            // prints the pseudo specs by their -D/-E flag form but names
            // the pcomplete.h magic names in diagnostics (rubash#1090).
            let operand_refs: Vec<(&str, &str, &str)> = parsed
                .operands
                .iter()
                .map(|name| (name.as_str(), name.as_str(), name.as_str()))
                .collect();
            let pseudo_ref: Vec<(&str, &str, &str)> = pseudo
                .into_iter()
                .map(|(magic, flag)| (flag, magic, flag))
                .collect();
            // `wl ? wl : list` (complete.def:893): with a pseudo flag
            // present the operands are NOT visited at all (rubash#2719).
            let targets: Vec<(&str, &str, &str)> = if pseudo_ref.is_empty() {
                operand_refs
            } else {
                pseudo_ref
            };
            for (report_name, diag_name, key) in targets {
                match self.shell_state.completion_specs.get_mut(key) {
                    None => {
                        // complete.def:896-898 progcomp_search miss.
                        writeln!(
                            stderr,
                            "{diagnostic_prefix}compopt: {diag_name}: no completion specification"
                        )?;
                        status = 1;
                    }
                    Some(cs) => {
                        if parsed.on_options == 0 && parsed.off_options == 0 {
                            // complete.def:870-874 print_compopts(cmd, cs, 1)
                            // writes to stdout.
                            crate::builtins::complete::print_compopts_line(
                                report_name,
                                cs,
                                &mut stdout,
                            )?;
                        } else {
                            // complete.def:901-909: set the -o bits and clear
                            // the +o bits on the existing compspec.
                            cs.options |= parsed.on_options;
                            cs.options &= !parsed.off_options;
                        }
                    }
                }
            }
            self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
            return Ok(status);
        }
        let function_names: Vec<String> = self.shell_state.functions.keys().cloned().collect();
        // GNU job completion names a job by its command name only (the
        // first word — `%sleep`, pcomplete.c it_jobs / jobs.c job names),
        // not the full command line (rubash#1052). The process state
        // rides along so the running/stopped action arms can filter
        // (rubash#2584).
        let job_names: Vec<crate::builtins::complete::JobCandidate> = self
            .shell_state
            .job_table
            .jobs
            .values()
            .filter(|job| job.background)
            .map(|job| crate::builtins::complete::JobCandidate {
                name: job
                    .command
                    .split_whitespace()
                    .next()
                    .unwrap_or_default()
                    .to_string(),
                state: job.state,
            })
            .collect();
        // compgen's dynamic inputs — complete.def:669 compgen_builtin drives
        // pcomplete.c:1251 gen_compspec_completions, which runs the -F
        // completion function with COMP_* bound (pcomplete.c:1046
        // gen_shell_function_matches + pcomplete.c:929
        // bind_compfunc_variables; compgen passes an empty line so
        // COMP_CWORD is cw-1 = -1), runs the -C command with $0..$3 set
        // (pcomplete.c:1140 gen_command_matches), and expands -W through
        // the full word expander (pcomplete.c:863 gen_wordlist_matches →
        // split_at_delims + expand_words_shellexp). All three need the
        // shell engine, so resolve them here before the builtin generates
        // candidates from the static actions.
        let mut dynamic: Option<crate::builtins::complete::CompgenDynamic> = None;
        // rubash#2587: a -W wordlist expansion failure aborts the whole
        // compgen (GNU gen_wordlist_matches jumps out of the generation);
        // recorded here and honored just before the execute call.
        let mut wordlist_error: Option<String> = None;
        // rubash#1798: the fd table saved while the compgen command's
        // own stdio redirects are bound as the resolution frame (see
        // the will_run branch below); restored after the final output.
        let mut framed_fd_table: Option<crate::executor::fd_table::FdTable> = None;
        if matches!(
            builtin,
            crate::builtins::complete::CompletionBuiltin::Compgen
        ) {
            match crate::builtins::complete::parse_completion_options(
                builtin,
                &cmd.words[1..],
                &diagnostic_prefix,
                &mut stderr,
            )? {
                Err(status) => {
                    // execute_compgen would re-parse and re-emit the same
                    // usage diagnostics; report once and stop here.
                    self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                    return Ok(status);
                }
                Ok(parsed) => {
                    if parsed.funcname.is_some() || parsed.command.is_some() {
                        // complete.def:693-696: builtin_error warning, no
                        // usage line. GNU's builtin_error reaches stderr
                        // BEFORE the -F function / -C command runs, so
                        // when one will actually execute, flush it through
                        // the buffered-output path (which honors this
                        // command's redirects) before it produces its own
                        // output (rubash#1090). A missing -F function has
                        // no run to order against — leave the warning
                        // buffered so it and the not-found diagnostic land
                        // in the SAME end-of-builtin flush; each buffered
                        // flush re-applies `>`/`2>` opens, and a second
                        // flush would truncate the first's content
                        // (rubash#1041).
                        let which = if parsed.funcname.is_some() { 'F' } else { 'C' };
                        writeln!(
                            stderr,
                            "{diagnostic_prefix}compgen: warning: -{which} option may not work as you expect"
                        )?;
                        let will_run = parsed.command.is_some()
                            || parsed
                                .funcname
                                .as_deref()
                                .is_some_and(|funcname| self.has_function(funcname));
                        if will_run && compgen_stdio_redirected(cmd) {
                            // rubash#1798: GNU installs a builtin's
                            // redirections before it runs (execute_cmd.c
                            // do_redirections), so everything the -F
                            // function / -C command writes to fd 1/2 —
                            // including a nested compopt's `not
                            // currently executing` diagnostic — travels
                            // through THIS command's redirect frame.
                            // Bind the frame into the fd table for the
                            // resolution and the final output, and write
                            // the warning through it now (its GNU
                            // position precedes the run). The buffered
                            // flush cannot be used while framed: it
                            // re-opens the targets, and the second open
                            // truncates what the frame already wrote
                            // (the #1090/#1041 hazard — it was already
                            // erasing this very warning on the will_run
                            // path).
                            framed_fd_table = Some(self.fd_table.saved_table());
                            if let Err(error) = self.bind_conditional_stdio_redirects(cmd) {
                                self.fd_table = framed_fd_table.take().unwrap();
                                return Err(error);
                            }
                            if let Err(error) = self.write_default_stderr(&stderr) {
                                self.fd_table = framed_fd_table.take().unwrap();
                                return Err(error);
                            }
                            stderr.clear();
                        } else if will_run {
                            self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                            stdout.clear();
                            stderr.clear();
                        }
                    }
                    let word = parsed.word().to_string();
                    let mut resolved = crate::builtins::complete::CompgenDynamic::default();
                    // niubash#1147: the globpat face enumerates the
                    // shell's own fd directory from the live table.
                    resolved.open_fds = self.open_fds();
                    // rubash#1799: -A variable lists PIPESTATUS only
                    // while its cell exists as a visible variable —
                    // materialized by a completed pipeline (LiveArray)
                    // or created by a scalar bind (Scalar); the
                    // valueless declare shapes stay att_invisible in
                    // GNU and an absent cell is no variable at all.
                    resolved.pipestatus = self.pipestatus_listing();
                    if let Some(funcname) = parsed.funcname.as_deref() {
                        // GNU pcomplete.c:1058-1066 gen_shell_function_matches:
                        // a missing -F function is internal_error
                        // (error_prolog family, so gnu_errfmt-gated) printed
                        // to the builtin's stderr — the command's redirects
                        // apply, and it follows the -F/-C warning in order.
                        let error_prefix = self.error_prefix();
                        resolved.function_candidates = self.run_compgen_completion_function(
                            funcname,
                            "compgen",
                            &word,
                            &error_prefix,
                            &mut stderr,
                        );
                    }
                    if let Some(command) = parsed.command.as_deref() {
                        resolved.command_candidates =
                            self.run_compgen_completion_command(command, "compgen", &word);
                    }
                    if parsed.words.is_some() {
                        match self.expand_compgen_wordlist(parsed.words.as_deref().unwrap_or("")) {
                            Ok(expanded) => resolved.expanded_wordlist = Some(expanded),
                            Err(error) => wordlist_error = Some(error),
                        }
                    }
                    dynamic = Some(resolved);
                }
            }
        }
        if let Some(error) = &wordlist_error {
            // The diagnostic travels through the builtin's own stderr
            // (its redirects apply); no candidates are produced and the
            // builtin fails, like the aborted GNU generation.
            let _ = writeln!(stderr, "{diagnostic_prefix}compgen: {error}");
        }
        let status = match if wordlist_error.is_some() {
            Ok(1)
        } else if matches!(
            builtin,
            crate::builtins::complete::CompletionBuiltin::Compgen
        ) {
            // rubash#1569: compgen -e/-v/-A candidates adjudicate
            // names bound by this command's own tempenv frame.
            let underlay = self.tempenv_listing_underlay();
            crate::builtins::complete::execute_compgen_with_dynamic(
                &cmd.words[1..],
                &self.shell_state.env_vars,
                &self.shell_state.aliases,
                &function_names,
                &job_names,
                &diagnostic_prefix,
                dynamic,
                &underlay,
                &mut stdout,
                &mut stderr,
            )
        } else {
            crate::builtins::complete::execute_with_io(
                builtin,
                &cmd.words[1..],
                &self.shell_state.env_vars,
                &self.shell_state.aliases,
                &function_names,
                &job_names,
                &diagnostic_prefix,
                &mut stdout,
                &mut stderr,
            )
        } {
            Ok(status) => status,
            Err(error) => {
                // rubash#1798: never leak a bound frame past this
                // builtin, whatever failed inside it.
                if let Some(saved) = framed_fd_table.take() {
                    self.fd_table = saved;
                }
                return Err(error.into());
            }
        };
        if matches!(
            builtin,
            crate::builtins::complete::CompletionBuiltin::Compgen
        ) {
            // compgen -V varname (complete.def:761-770): store the matches in
            // the indexed array VARNAME instead of printing them; the builtin
            // still fails (1) when nothing matched.
            if let Some(varname) = crate::builtins::complete::compgen_varname(&cmd.words[1..]) {
                if status == 0 {
                    let values = String::from_utf8_lossy(&stdout)
                        .lines()
                        .map(str::to_string)
                        .collect();
                    store_indexed_array_state(&mut self.shell_state, &varname, values);
                }
                stdout.clear();
            }
        }
        if let Some(saved) = framed_fd_table.take() {
            // rubash#1798: framed mode — the matches (and any residue)
            // go through the bound frame in order, then the frame is
            // restored. The buffered flush would re-open the targets
            // and truncate the resolution's own writes.
            let mut result: Result<(), ExecuteError> = Ok(());
            if !stdout.is_empty() {
                result = self.write_default_stdout(&stdout);
            }
            if result.is_ok() && !stderr.is_empty() {
                result = self.write_default_stderr(&stderr);
            }
            self.fd_table = saved;
            result?;
        } else {
            self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
        }
        Ok(status)
    }

    /// pcomplete.c:1046 gen_shell_function_matches specialized to compgen:
    /// bind the COMP_* variables the completion function expects
    /// (pcomplete.c:929 bind_compfunc_variables — compgen passes an empty
    /// line and `pcomp_ind - start == 0`, so `command_line_to_word_list`
    /// yields nw=cw=0 and COMP_CWORD is bound to cw-1 = -1), run the
    /// function with build_arg_list's argument shape (pcomplete.c:1004:
    /// $1 = command name, $2 = word being completed, $3 = previous word —
    /// empty here because the word list is empty), then return COMPREPLY
    /// and unbind COMP_* and COMPREPLY (pcomplete.c:985, 976-989
    /// unbind_compfunc_variables + unbind_variable_noref("COMPREPLY")).
    fn run_compgen_completion_function(
        &mut self,
        funcname: &str,
        cmd: &str,
        word: &str,
        error_prefix: &str,
        stderr: &mut Vec<u8>,
    ) -> Vec<String> {
        if !self.has_function(funcname) {
            // pcomplete.c:1058-1066: internal_error, no candidates. Route
            // through the caller's stderr buffer (not eprintln!): GNU runs
            // the compgen builtin under its redirects, so the diagnostic
            // lands in `2>file` with the warning, in order (rubash#1041).
            let _ = writeln!(
                stderr,
                "{error_prefix}completion: function `{funcname}' not found",
            );
            return Vec::new();
        }
        self.bind_compfunc_variables("", 0, &[], -1, false);
        let args = [cmd.to_string(), word.to_string(), String::new()];
        let _ = self.call_function(funcname, args);
        let reply = self
            .array_at_word_values("${COMPREPLY[@]}")
            .unwrap_or_default();
        self.unbind_compfunc_variables();
        reply
    }

    /// pcomplete.c:1140 gen_command_matches: the -C command string runs
    /// with $0 = the command itself and $1/$2/$3 = command name, word being
    /// completed, previous word (all sh_single_quoted and appended), under
    /// command substitution with the COMP_* variables exported
    /// (bind_compfunc_variables' exported=1 arm); the output splits at
    /// newlines with backslash-newline continuation (pcomplete.c:1226-1234).
    fn run_compgen_completion_command(
        &mut self,
        command: &str,
        cmd: &str,
        word: &str,
    ) -> Vec<String> {
        self.bind_compfunc_variables("", 0, &[], 0, true);
        let result = self.run_completion_command_line(command, cmd, word, "");
        self.unbind_compfunc_variables();
        result
    }

    /// The -C execution core shared by the compgen shape above and the
    /// live-completion shape below: the caller owns the COMP_* binding.
    fn run_completion_command_line(
        &mut self,
        command: &str,
        cmd: &str,
        word: &str,
        prev: &str,
    ) -> Vec<String> {
        let quoted = [cmd, word, prev]
            .iter()
            .map(|arg| {
                // lib/sh/shquote.c sh_single_quote: wrap in single quotes,
                // rendering each embedded quote as '\''.
                let mut quoted = String::with_capacity(arg.len() + 2);
                quoted.push('\'');
                for ch in arg.chars() {
                    if ch == '\'' {
                        quoted.push_str("'\\''");
                    } else {
                        quoted.push(ch);
                    }
                }
                quoted.push('\'');
                quoted
            })
            .collect::<Vec<_>>()
            .join(" ");
        let command_line = format!("{command} {quoted}");
        let output = self
            .expand_command_substitution_mut_typed_with_context(
                command_line.as_str(),
                crate::executor::substitution_metadata::SubstitutionQuoteContext::Unquoted,
            )
            .assignment_text();
        if output.is_empty() {
            return Vec::new();
        }
        let mut words = Vec::new();
        let mut current = String::new();
        let mut chars = output.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '\\' && chars.peek() == Some(&'\n') {
                chars.next();
                continue;
            }
            if ch == '\n' {
                words.push(std::mem::take(&mut current));
            } else {
                current.push(ch);
            }
        }
        words.push(current);
        words
    }

    /// niubash#520: resolve the dynamic inputs for a LIVE completion
    /// (`Executor::complete_line`). The compspec governing the line
    /// (bashline.c attempt_shell_completion: the command's own, else the
    /// `-D` default; on an empty line the `-E` compspec, else `-D`) runs
    /// its -F function / -C command with the real completion context
    /// bound, and its -W wordlist is expanded, mirroring the compgen
    /// resolution in `execute_compgen` but over the actual word list.
    /// Returns None when no compspec governs or it carries no dynamic
    /// action. For the empty line GNU passes the placeholder command name
    /// `_EmptycmD_` with an empty COMP_WORDS and COMP_CWORD -1 (probed on
    /// GNU bash 5.3.20).
    pub(in crate::executor) fn completion_dynamic_for_line(
        &mut self,
        line: &str,
        cursor: usize,
    ) -> Option<crate::builtins::complete::CompgenDynamic> {
        let split = crate::builtins::complete::split_for_completion(
            line,
            cursor,
            &crate::builtins::complete::comp_wordbreaks(&self.shell_state.env_vars),
        );
        let (words, cur_idx, cur_word) =
            (split.words.clone(), split.cur_idx, split.cur_word.clone());
        let wordbreaks = crate::builtins::complete::comp_wordbreaks(&self.shell_state.env_vars);
        let (spec, rebuilt) = crate::builtins::complete::resolve_compspec_with_rebuild(
            &self.shell_state.completion_specs,
            &words,
            cur_idx,
            &self.shell_state.aliases,
            crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "progcomp_alias"),
            &split.segment_line,
            split.segment_point,
            &wordbreaks,
        )?;
        let spec = spec.clone();
        if spec.funcname.is_none() && spec.command.is_none() && spec.words.is_none() {
            return None;
        }
        // rubash#2610: when an alias hop governed, GNU restarts the
        // lookup on the rebuilt line, so the generators bind the
        // REBUILT word list (build_arg_list's $1/$3 come from it) and
        // the rebuilt line text/point (bind_compfunc_variables).
        let (cmd_name, prev_word, bind_words, cword, bind_line, bind_point): (
            String,
            String,
            Vec<String>,
            i64,
            String,
            usize,
        ) = if words.is_empty() {
            (
                "_EmptycmD_".to_string(),
                String::new(),
                Vec::new(),
                -1,
                split.segment_line.clone(),
                split.segment_point,
            )
        } else if let Some(rebuilt) = rebuilt {
            let new_cword = cur_idx + (rebuilt.words.len() - words.len());
            let prev = if new_cword >= 1 {
                rebuilt
                    .words
                    .get(new_cword - 1)
                    .cloned()
                    .unwrap_or_default()
            } else {
                String::new()
            };
            (
                rebuilt.words.first().cloned().unwrap_or_default(),
                prev,
                rebuilt.words,
                new_cword as i64,
                rebuilt.line,
                rebuilt.point,
            )
        } else {
            let prev = if cur_idx >= 1 {
                words.get(cur_idx - 1).cloned().unwrap_or_default()
            } else {
                String::new()
            };
            (
                words.first().cloned().unwrap_or_default(),
                prev,
                words.clone(),
                cur_idx as i64,
                split.segment_line.clone(),
                split.segment_point,
            )
        };
        let mut dynamic = crate::builtins::complete::CompgenDynamic::default();
        // pcomplete.c:1520-1531 gen_progcomp_completions: the governing
        // compspec's COPY becomes `pcomp_curcs` (with `pcomp_curcmd` =
        // the original command name) for the duration of
        // gen_compspec_completions — the window in which the -F function,
        // -C command, and -W expansion run — and the previous values are
        // restored afterwards (nesting-safe). A `compopt` executed by the
        // completion function reads and mutates this copy
        // (complete.def:866-886).
        let saved_curcs = self.shell_state.pcomp_curcs.borrow_mut().take();
        let saved_curcmd = self.shell_state.pcomp_curcmd.borrow_mut().take();
        *self.shell_state.pcomp_curcs.borrow_mut() = Some(spec.clone());
        *self.shell_state.pcomp_curcmd.borrow_mut() = Some(cmd_name.clone());
        // rubash#1799: same PIPESTATUS cell rule as the compgen arm.
        dynamic.pipestatus = self.pipestatus_listing();
        // niubash#1147: same fd feed as the compgen arm.
        dynamic.open_fds = self.open_fds();
        if let Some(funcname) = spec.funcname.as_deref() {
            dynamic.function_candidates = self.run_completion_function_live(
                funcname,
                &bind_line,
                bind_point,
                &bind_words,
                cword,
                &cmd_name,
                &cur_word,
                &prev_word,
            );
        }
        if let Some(command) = spec.command.as_deref() {
            dynamic.command_candidates = self.run_completion_command_live(
                command,
                &bind_line,
                bind_point,
                &bind_words,
                cword,
                &cmd_name,
                &cur_word,
                &prev_word,
            );
        }
        if let Some(wordlist) = spec.words.as_deref() {
            match self.expand_compgen_wordlist(wordlist) {
                Ok(expanded) => dynamic.expanded_wordlist = Some(expanded),
                Err(_) => {
                    // rubash#2587: GNU aborts this spec's whole
                    // generation when the wordlist expansion fails
                    // (gen_wordlist_matches jumps out) — the -F/-C
                    // results gathered above are discarded with it.
                    // The host channel carries no diagnostic; the
                    // failure surfaces as no candidates from this
                    // spec. Some(vec![]) (not None): None would fall
                    // back to literal splitting and leak the unexpanded
                    // wordlist text as candidates.
                    dynamic.expanded_wordlist = Some(Vec::new());
                    dynamic.function_candidates = Vec::new();
                    dynamic.command_candidates = Vec::new();
                }
            }
        }
        // rubash#2572: read the (possibly compopt-mutated) governing
        // copy's options back into the dynamic result BEFORE the
        // restore discards it — GNU's `*foundp |= cs->options` fold.
        // The registry spec itself is never mutated by a live
        // completion (the mutation lives on the per-attempt copy).
        if let Some(current) = self.shell_state.pcomp_curcs.borrow().as_ref() {
            dynamic.options_override = Some(current.options);
        }
        // pcomplete.c:1530-1531: restore the enclosing completion context.
        *self.shell_state.pcomp_curcs.borrow_mut() = saved_curcs;
        *self.shell_state.pcomp_curcmd.borrow_mut() = saved_curcmd;
        Some(dynamic)
    }

    /// pcomplete.c:1046 gen_shell_function_matches for a live completion:
    /// the same COMP_* binding and COMPREPLY capture as the compgen shape
    /// (`run_compgen_completion_function`), but over the real line and
    /// word list, with build_arg_list's arguments (pcomplete.c:1004:
    /// $1 = command name, $2 = word being completed, $3 = previous word).
    #[allow(clippy::too_many_arguments)]
    fn run_completion_function_live(
        &mut self,
        funcname: &str,
        line: &str,
        point: usize,
        words: &[String],
        cword: i64,
        cmd_name: &str,
        cur_word: &str,
        prev_word: &str,
    ) -> Vec<String> {
        if !self.has_function(funcname) {
            // GNU writes internal_error to the completion's stderr; the
            // host completion channel carries no stderr — no candidates.
            return Vec::new();
        }
        self.bind_compfunc_variables_live(line, point, words, cword);
        let args = [
            cmd_name.to_string(),
            cur_word.to_string(),
            prev_word.to_string(),
        ];
        let _ = self.call_function(funcname, args);
        let reply = self
            .array_at_word_values("${COMPREPLY[@]}")
            .unwrap_or_default();
        self.unbind_compfunc_variables();
        reply
    }

    /// pcomplete.c:1140 gen_command_matches for a live completion: the -C
    /// command runs under command substitution with the live COMP_*
    /// context bound and build_arg_list's arguments appended.
    #[allow(clippy::too_many_arguments)]
    fn run_completion_command_live(
        &mut self,
        command: &str,
        line: &str,
        point: usize,
        words: &[String],
        cword: i64,
        cmd_name: &str,
        cur_word: &str,
        prev_word: &str,
    ) -> Vec<String> {
        self.bind_compfunc_variables_live(line, point, words, cword);
        let result = self.run_completion_command_line(command, cmd_name, cur_word, prev_word);
        self.unbind_compfunc_variables();
        result
    }

    /// pcomplete.c:929 bind_compfunc_variables with the live completion's
    /// own line and word list: unlike the compgen shape, COMP_WORDS is the
    /// actual list being completed — GNU rebuilds it from the readline
    /// word list on every completion attempt, so a caller-set COMP_WORDS
    /// is overwritten here rather than inherited (the rubash#1088
    /// pass-through applies only outside a live completion).
    fn bind_compfunc_variables_live(
        &mut self,
        line: &str,
        point: usize,
        words: &[String],
        cword: i64,
    ) {
        self.set_env("COMP_LINE", line);
        self.set_env("COMP_POINT", &point.to_string());
        self.set_env("COMP_TYPE", "0");
        self.set_env("COMP_KEY", "0");
        store_indexed_array_state(&mut self.shell_state, "COMP_WORDS", words.to_vec());
        self.shell_state.variables.remove("COMP_WORDS");
        self.set_env("COMP_CWORD", &cword.to_string());
    }

    /// pcomplete.c:863 gen_wordlist_matches: split the -W wordlist with
    /// split_at_delims (subst.c:2616) at the CURRENT $IFS (quotes group
    /// and are retained in the pieces), then expand each word with the
    /// shellexp rules: a quoted word keeps one field per array element
    /// and never glob-splits; an unquoted word goes through the
    /// shellexp expander (brace/tilde/parameter expansion and field
    /// splitting — WEXP_SHELLEXP has no WEXP_PATHEXP, subst.c:12575,
    /// so pathname expansion NEVER runs on wordlist elements; the
    /// for-list expander this used to call globbed them and, under
    /// failglob, failed the element into an `Err` that
    /// `unwrap_or_default` silently swallowed — rubash#2587). An
    /// expansion failure aborts the whole wordlist generation, like
    /// the jump out of gen_wordlist_matches in GNU, instead of
    /// dropping one element and returning a truncated success.
    fn expand_compgen_wordlist(&mut self, wordlist: &str) -> Result<Vec<String>, String> {
        // subst.c:2630: with delims == NULL the splitter reads
        // ifs_value — the shell's current IFS (this command's tempenv
        // frame included), or the default " \t\n" while IFS is unset.
        // An empty IFS splits nowhere.
        let ifs = self
            .shell_state
            .env_vars
            .get("IFS")
            .cloned()
            .unwrap_or_else(|| " \t\n".to_string());
        let mut values = Vec::new();
        for (word, quoted) in split_compgen_wordlist(wordlist, &ifs) {
            if quoted {
                // expand_words_shellexp keeps W_QUOTED words whole; a word
                // that IS an array reference yields one field per element
                // ("${toks[@]}" — pcomplete.c:877-880 comment).
                if let Some(elements) = self.array_at_word_values(&word) {
                    values.extend(elements);
                } else {
                    values.push(self.expand_word(&word));
                }
            } else {
                values.extend(self.expand_shellexp_word_values_result(&word)?);
                // rubash#3969: a brace product's unclosed backquote is the
                // same expand_word_error that abandons
                // gen_wordlist_matches' expansion in GNU — the diagnostic
                // already printed and the rest of the command list is
                // DISCARDed (`compgen -W "{a..A}x"; echo after` never
                // runs `echo`), not a truncated success. Consume the
                // latch and arm the reader-level abort so it cannot leak
                // into the next command.
                if self.shell_state.parameter_bad_substitution.replace(false) {
                    self.shell_state.bad_substitution_reported.set(false);
                    self.shell_state.bad_substitution_discard_only.set(false);
                    self.raise_evalerror_abort();
                    self.command_expansion_failed.set(true);
                    self.exit_code = 1;
                    return Ok(Vec::new());
                }
            }
        }
        Ok(values)
    }

    /// rubash#1799: the PIPESTATUS cell facts for the -A variable /
    /// -A arrayvar listings, read from the cell shape the status writer
    /// maintains: a completed pipeline (or array bind) leaves a
    /// LiveArray cell, a scalar bind a Scalar cell — both visible
    /// variables in GNU's table; the valueless declare shapes are
    /// att_invisible and an Absent shape is no cell at all.
    fn pipestatus_listing(&self) -> crate::builtins::complete::PipestatusListing {
        use crate::shell::state::PipestatusShape;
        crate::builtins::complete::PipestatusListing {
            cell_visible: matches!(
                self.shell_state.pipestatus_shape,
                PipestatusShape::LiveArray | PipestatusShape::Scalar
            ),
            live_array: self.shell_state.pipestatus_shape == PipestatusShape::LiveArray,
        }
    }

    /// pcomplete.c:929 bind_compfunc_variables with the compgen shape: an
    /// empty line and a zero index (COMP_LINE "", COMP_POINT 0,
    /// COMP_TYPE 0, COMP_KEY 0 — readline is not completing here), the
    /// COMP_WORDS array, and COMP_CWORD (cw - 1 for functions,
    /// pcomplete.c:1073-1074).
    ///
    /// The `exported` arm is the -C shape (pcomplete.c:1156
    /// gen_command_matches passes exported=1): only the four scalar
    /// variables are bound — COMP_WORDS and COMP_CWORD are bound solely
    /// in the exported==0 (function) arm, so a -C command observes them
    /// exactly as the caller left them (unset in a fresh shell,
    /// rubash#1796). unbind_compfunc_variables removes all six either
    /// way (pcomplete.c:976), matching GNU.
    fn bind_compfunc_variables(
        &mut self,
        line: &str,
        point: usize,
        words: &[String],
        cword: i64,
        exported: bool,
    ) {
        self.set_env("COMP_LINE", line);
        self.set_env("COMP_POINT", &point.to_string());
        self.set_env("COMP_TYPE", "0");
        self.set_env("COMP_KEY", "0");
        if exported {
            return;
        }
        // GNU compgen passes the caller's COMP_WORDS through to the -F
        // function: outside a live completion there is no word list to
        // bind, so a COMP_WORDS the script already set stays visible
        // (only an unset one is bound, to the empty list) (rubash#1088).
        if !self.shell_state.env_vars.contains_key("COMP_WORDS")
            && self.shell_state.variables.get("COMP_WORDS").is_none()
        {
            store_indexed_array_state(&mut self.shell_state, "COMP_WORDS", words.to_vec());
            self.shell_state.variables.remove("COMP_WORDS");
        }
        self.set_env("COMP_CWORD", &cword.to_string());
    }

    /// pcomplete.c:976-989 unbind_compfunc_variables + the COMPREPLY
    /// unbind at pcomplete.c:1133-1136: all six COMP_* variables and
    /// COMPREPLY are removed outright.
    fn unbind_compfunc_variables(&mut self) {
        for name in [
            "COMP_WORDS",
            "COMP_CWORD",
            "COMP_LINE",
            "COMP_POINT",
            "COMP_TYPE",
            "COMP_KEY",
            "COMPREPLY",
        ] {
            self.shell_state.env_vars.remove(name);
            self.shell_state.variables.remove(name);
            // G-03: journal the completion-state cleanup removal.
            crate::executor::local_helpers::remove_session_env(name);
        }
    }
}

fn write_wait_operand_error<E>(
    operand: &str,
    wait_any: bool,
    diagnostic_prefix: &str,
    error_prefix: &str,
    stderr: &mut E,
) -> Result<i32, ExecuteError>
where
    E: Write,
{
    if operand.starts_with('%') {
        writeln!(stderr, "{diagnostic_prefix}wait: {operand}: no such job")?;
        return Ok(127);
    }

    if !operand.is_empty() && operand.chars().all(|ch| ch.is_ascii_digit()) {
        // rubash#2898: GNU wait.def:272-291 classifies a digit-leading
        // operand as a pid only when the value fits pid_t; an
        // out-of-range digit string takes sh_badpid with
        // EXECUTION_FAILURE (and the caller returns at once), while an
        // in-range value is reported by its parsed pid, never the raw
        // word (`wait 007` -> `pid 7`).
        let pid_class = crate::builtins::wait::classify_wait_pid_operand(operand);
        if wait_any {
            // GNU builtins/wait.def set_waitlist: under `-n' operands are
            // validated against the JOB TABLE, so a pid that is not a
            // current job takes sh_badpid (builtins/common.c:234),
            // not the wait_for_single_pid report (deep-audit B6-F4).
            writeln!(
                stderr,
                "{diagnostic_prefix}wait: `{operand}': not a pid or valid job spec"
            )?;
            return Ok(127);
        }
        if let crate::builtins::wait::WaitPidClass::BadPid = pid_class {
            writeln!(
                stderr,
                "{diagnostic_prefix}wait: `{operand}': not a pid or valid job spec"
            )?;
            return Ok(1);
        }
        let pid = match pid_class {
            crate::builtins::wait::WaitPidClass::Pid(pid) => pid,
            _ => unreachable!("all-digit operand classified NotPid"),
        };
        // GNU jobs.c:2753-2754 wait_for_single_pid JWAIT_PERROR: the
        // pid-not-a-child report is internal_error (error_prolog family),
        // so it honors gnu_errfmt while the sibling builtin_error lines
        // keep `line N:`.
        writeln!(
            stderr,
            "{error_prefix}wait: pid {pid} is not a child of this shell"
        )?;
        return Ok(127);
    }

    writeln!(
        stderr,
        "{diagnostic_prefix}wait: `{operand}': not a pid or valid job spec"
    )?;
    Ok(1)
}

/// subst.c:2616 split_at_delims with delims == NULL, as driven by
/// pcomplete.c:863 gen_wordlist_matches for the -W wordlist: the
/// delimiter set is the current $IFS; a maximal run of delimiter
/// characters separates two fields and leading/trailing runs vanish,
/// so no empty fields are ever produced (with delims == NULL the d2
/// empty-field branch of split_at_delims never fires). Grouping
/// follows subst.c:2199 skip_to_delim: a backslash quotes the next
/// character before any delimiter test, and single/double quotes,
/// backquotes, $'...', $(...) and ${...} spans group — delimiter
/// characters inside a span are field content. Pieces keep their
/// quote characters for the shellexp expansion arms; a piece is
/// reported quoted when it carries top-level quoting (a quote, an
/// escape, or a $'...' span), which is what keeps its expansion
/// unsplit (rubash#1797).
fn split_compgen_wordlist(wordlist: &str, ifs: &str) -> Vec<(String, bool)> {
    CompgenWordlistScanner {
        chars: wordlist.chars().collect(),
        ifs,
        pos: 0,
    }
    .split()
}

struct CompgenWordlistScanner<'a> {
    chars: Vec<char>,
    ifs: &'a str,
    pos: usize,
}

impl CompgenWordlistScanner<'_> {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn peek_next(&self) -> Option<char> {
        self.chars.get(self.pos + 1).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += 1;
        Some(c)
    }

    fn is_delim(&self, c: char) -> bool {
        self.ifs.contains(c)
    }

    fn split(mut self) -> Vec<(String, bool)> {
        let mut words = Vec::new();
        loop {
            // A delimiter run is one separator; leading runs vanish.
            while matches!(self.peek(), Some(c) if self.is_delim(c)) {
                self.pos += 1;
            }
            if self.peek().is_none() {
                break;
            }
            let (piece, quoted) = self.field();
            if !piece.is_empty() {
                words.push((piece, quoted));
            }
        }
        words
    }

    /// One field: consume until an unquoted delimiter or end of input.
    /// The test order mirrors skip_to_delim: backslash and backquote
    /// are recognized before the delimiter test; quotes and dollar
    /// spans after it.
    fn field(&mut self) -> (String, bool) {
        let mut piece = String::new();
        let mut quoted = false;
        while let Some(c) = self.peek() {
            match c {
                '\\' => {
                    // A top-level escape quotes the field. The escaped
                    // character is decoded with the same carrier
                    // encoding the alias_helpers splitter produces, so
                    // the shellexp arms see the piece in the form they
                    // already handle (a raw backslash would survive
                    // expand_word verbatim: `a\ b` must yield `a b`).
                    quoted = true;
                    self.bump();
                    match self.bump() {
                        None => piece.push('\\'),
                        Some('\n') => {}
                        Some('\\') => piece.push(crate::executor::markers::DATA_BACKSLASH),
                        Some('$') => piece.push(crate::executor::markers::DATA_DOLLAR),
                        Some('`') => piece.push(crate::executor::markers::DATA_BACKTICK),
                        Some('\'') => piece.push(crate::executor::markers::DATA_SQUOTE),
                        Some('"') => piece.push(crate::executor::markers::DATA_DQUOTE),
                        Some(other) => piece.push(other),
                    }
                }
                '`' => self.backquote_span(&mut piece),
                _ if self.is_delim(c) => break,
                '\'' => {
                    quoted = true;
                    self.squote_span(&mut piece);
                }
                '"' => {
                    quoted = true;
                    self.dquote_span(&mut piece);
                }
                '$' if self.peek_next() == Some('\'') => {
                    quoted = true;
                    self.ansi_c_span(&mut piece);
                }
                '$' if self.peek_next() == Some('"') => {
                    quoted = true;
                    piece.push(self.bump().unwrap());
                    self.dquote_span(&mut piece);
                }
                '$' if self.peek_next() == Some('(') => self.dollar_paren_span(&mut piece),
                '$' if self.peek_next() == Some('{') => self.dollar_brace_span(&mut piece),
                _ => piece.push(self.bump().unwrap()),
            }
        }
        (piece, quoted)
    }

    fn squote_span(&mut self, piece: &mut String) {
        piece.push(self.bump().unwrap_or('\''));
        while let Some(c) = self.peek() {
            piece.push(self.bump().unwrap());
            if c == '\'' {
                break;
            }
        }
    }

    fn ansi_c_span(&mut self, piece: &mut String) {
        piece.push(self.bump().unwrap_or('$'));
        piece.push(self.bump().unwrap_or('\''));
        while let Some(c) = self.peek() {
            if c == '\\' {
                piece.push(self.bump().unwrap());
                if let Some(escaped) = self.bump() {
                    piece.push(escaped);
                }
                continue;
            }
            piece.push(self.bump().unwrap());
            if c == '\'' {
                break;
            }
        }
    }

    fn dquote_span(&mut self, piece: &mut String) {
        piece.push(self.bump().unwrap_or('"'));
        while let Some(c) = self.peek() {
            match c {
                '"' => {
                    piece.push(self.bump().unwrap());
                    break;
                }
                '\\' => {
                    piece.push(self.bump().unwrap());
                    // Inside double quotes a backslash quotes only
                    // $, `, ", \ and newline (skip_double_quoted).
                    if matches!(self.peek(), Some('$' | '`' | '"' | '\\' | '\n')) {
                        piece.push(self.bump().unwrap());
                    }
                }
                '`' => self.backquote_span(piece),
                '$' if self.peek_next() == Some('(') => self.dollar_paren_span(piece),
                '$' if self.peek_next() == Some('{') => self.dollar_brace_span(piece),
                _ => piece.push(self.bump().unwrap()),
            }
        }
    }

    fn backquote_span(&mut self, piece: &mut String) {
        piece.push(self.bump().unwrap_or('`'));
        while let Some(c) = self.peek() {
            if c == '\\' {
                piece.push(self.bump().unwrap());
                if let Some(escaped) = self.bump() {
                    piece.push(escaped);
                }
                continue;
            }
            piece.push(self.bump().unwrap());
            if c == '`' {
                break;
            }
        }
    }

    fn dollar_paren_span(&mut self, piece: &mut String) {
        piece.push(self.bump().unwrap_or('$'));
        piece.push(self.bump().unwrap_or('('));
        let mut depth = 1usize;
        while depth > 0 {
            let Some(c) = self.peek() else { break };
            match c {
                '\\' => {
                    piece.push(self.bump().unwrap());
                    if let Some(escaped) = self.bump() {
                        piece.push(escaped);
                    }
                }
                '\'' => self.squote_span(piece),
                '"' => self.dquote_span(piece),
                '`' => self.backquote_span(piece),
                '$' if self.peek_next() == Some('\'') => self.ansi_c_span(piece),
                '$' if self.peek_next() == Some('(') => {
                    piece.push(self.bump().unwrap());
                    piece.push(self.bump().unwrap());
                    depth += 1;
                }
                '$' if self.peek_next() == Some('{') => self.dollar_brace_span(piece),
                '(' => {
                    piece.push(self.bump().unwrap());
                    depth += 1;
                }
                ')' => {
                    piece.push(self.bump().unwrap());
                    depth -= 1;
                }
                _ => piece.push(self.bump().unwrap()),
            }
        }
    }

    fn dollar_brace_span(&mut self, piece: &mut String) {
        piece.push(self.bump().unwrap_or('$'));
        piece.push(self.bump().unwrap_or('{'));
        let mut depth = 1usize;
        while depth > 0 {
            let Some(c) = self.peek() else { break };
            match c {
                '\\' => {
                    piece.push(self.bump().unwrap());
                    if let Some(escaped) = self.bump() {
                        piece.push(escaped);
                    }
                }
                '\'' => self.squote_span(piece),
                '"' => self.dquote_span(piece),
                '`' => self.backquote_span(piece),
                '$' if self.peek_next() == Some('\'') => self.ansi_c_span(piece),
                '$' if self.peek_next() == Some('(') => self.dollar_paren_span(piece),
                '$' if self.peek_next() == Some('{') => {
                    piece.push(self.bump().unwrap());
                    piece.push(self.bump().unwrap());
                    depth += 1;
                }
                '{' => {
                    piece.push(self.bump().unwrap());
                    depth += 1;
                }
                '}' => {
                    piece.push(self.bump().unwrap());
                    depth -= 1;
                }
                _ => piece.push(self.bump().unwrap()),
            }
        }
    }
}

/// Whether a command node carries its own fd 1 / fd 2 output
/// redirection (an ordered `redirects` entry with an output kind
/// naming fd 1 or 2, or defaulting to fd 1) — the trigger for running
/// compgen's dynamic resolution under a bound fd frame
/// (rubash#1798). fd_var entries bind a fresh descriptor, never
/// fd 1/2, and input-side kinds name fd 0; neither installs a stdio
/// frame in GNU either (do_redirections binds exactly the listed
/// descriptors).
fn compgen_stdio_redirected(cmd: &CommandNode) -> bool {
    use crate::parser::RedirectKind;
    cmd.redirects.iter().any(|redirect| {
        if redirect.fd_var.is_some() {
            return false;
        }
        match redirect.kind {
            RedirectKind::Output
            | RedirectKind::Append
            | RedirectKind::ClobberOutput
            | RedirectKind::CombinedOutput
            | RedirectKind::CombinedAppend
            | RedirectKind::DuplicateOutput
            | RedirectKind::CloseOutput => matches!(redirect.fd, None | Some(1) | Some(2)),
            _ => false,
        }
    })
}
