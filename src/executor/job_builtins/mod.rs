mod completion;
mod history_fc;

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
            Some(sig) if sig == libc::SIGSTOP => return Some("Stopped (signal)"),
            Some(sig) if sig == libc::SIGTTIN => return Some("Stopped (tty input)"),
            Some(sig) if sig == libc::SIGTTOU => return Some("Stopped (tty output)"),
            _ => {}
        }
    }
    None
}

/// GNU's three-way get_job_spec result: `Ambiguous` is DUP_JOB (jobs.h:207, builtins/common.c:672-679)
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
            let Some(row) = super::builtin_table::builtin_table_row("times") else {
                return Ok(2);
            };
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
            let Some(row) = super::builtin_table::builtin_table_row("jobs") else {
                return Ok(2);
            };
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
        let Some(row) = super::builtin_table::builtin_table_row("wait") else {
            return Ok(2);
        };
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
                match self.resolve_wait_operand(operand) {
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

            // Without operands, wait_for_any_job (jobs.c:3456) also returns
            // the first live process substitution to finish.
            let mut live_procsubs: Vec<u32> = if operands.is_empty() {
                self.background_children
                    .keys()
                    .copied()
                    .filter(|pid| self.is_live_procsub_child(*pid))
                    .collect()
            } else {
                Vec::new()
            };
            live_procsubs.sort_unstable();

            // An exit already woke this loop and the pass after it found no
            // finished candidate: sleep the slice instead of spinning.
            #[cfg(target_os = "linux")]
            let mut woken = false;
            loop {
                self.refresh_background_jobs_observed()?;
                // wait.def:328-331: the -n wait loop is interruptible by a
                // trapped signal just like the operand form.
                if let Some(interrupt) = self.wait_pending_signal_status()? {
                    self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                    return Ok(interrupt);
                }
                if let Some((pid, status)) =
                    self.first_completed_wait_candidate(&candidates, &live_procsubs)
                {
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
                // (ANY_PID) until a child exits; we poll the Child handles
                // and wake on an exit within the slice.
                let mut running: Vec<u32> = if candidates.is_empty() {
                    let jobs = self.shell_state.job_table.jobs.values();
                    jobs.filter(|job| job.background)
                        .flat_map(|job| job.pids.iter().copied())
                        .chain(live_procsubs.iter().copied())
                        .collect()
                } else {
                    candidates.clone()
                };
                running.retain(|pid| self.background_children.contains_key(pid));
                if running.is_empty() {
                    // wait_for_any_job returns -1 with nothing left to wait
                    // for; wait.def:243-245 maps that to 127 and leaves -p's
                    // variable unset.
                    self.write_buffered_builtin_output(cmd, &[], &stderr)?;
                    return Ok(127);
                }
                const SLICE_MS: u16 = 5;
                #[cfg(target_os = "linux")]
                {
                    let polled = if woken {
                        None
                    } else {
                        crate::fd::poll_child_exit(&running, SLICE_MS)
                    };
                    woken = polled == Some(true);
                    if polled.is_some() {
                        continue;
                    }
                }
                std::thread::sleep(std::time::Duration::from_millis(SLICE_MS.into()));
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
                !matches!(
                    self.resolve_wait_operand(operand),
                    JobOperandResolution::Ambiguous | JobOperandResolution::NoMatch
                ) || self.retired_job_pid_for_wait_operand(operand).is_some()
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
            // The last segment of a key is the live one.
            if let Some(slot) = entries
                .iter_mut()
                .rev()
                .find(|(entry_key, _)| *entry_key == key)
            {
                slot.1 = value;
            } else {
                entries.push((key, value));
            }
            crate::executor::arrays::sync_typed_assoc_array(
                &mut self.shell_state.variables,
                base.as_str(),
                &entries,
            );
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
            .map(|operand| (operand.clone(), self.resolve_wait_operand(operand)))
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
    /// `live_procsubs` are the process substitutions that were running when
    /// an operand-less wait started, oldest first.
    fn first_completed_wait_candidate(
        &self,
        candidates: &[u32],
        live_procsubs: &[u32],
    ) -> Option<(u32, i32)> {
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
        for pid in live_procsubs {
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
        let job_control = self.shell_state.env_vars.shell_option_enabled("monitor");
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
            false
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
    /// (rubash#229). GNU prints the dying process's own job-table command
    /// (jobs.c:2172 pretty_print_job -> jobs.c:2112-2113 print_pipeline). A
    /// member forked inside a multi-command `( )` is the subshell's own
    /// job and names the bare member text; only when the body runs in the
    /// parens process under CMD_NO_FORK (execute_cmd.c:1799-1806) is the
    /// death the parent table's whole-`( ... )` job. Rubash runs the
    /// region flat, so consult the entry-time classification instead of
    /// wrapping every open subshell (rubash#2697).
    /// __RUBASH_LAST_COMMAND holds the source text for the command
    /// currently executing (public_accessors set_current_command); the
    /// expanded `cmd`'s words no longer match their WordMetadata (the
    /// raw-vs-value filter fails and every word falls into the
    /// single-quote fallback), so prefer it and keep
    /// bash_command_source_text as the shape-preserving fallback.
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
        let pipe_read_saw_eof = self.pipe_read_saw_eof.replace(false);
        // rubash#4594: a retained jobspec link (completed_job_pids)
        // is pending state too — the line-advanced cleanup round
        // below is the only pass that expires it, so a link left
        // behind by a mid-list retirement must block this idle
        // bail-out even when every queue and the job table proper
        // are empty. Without it the link outlived pure idle lines
        // and a later `wait %N` answered the saved status where
        // GNU answers 127 (see the issue4594 pins).
        if self.background_children.is_empty()
            && self.pending_job_completions.is_empty()
            && self.pending_coproc_retirements.is_empty()
            && self.pipe_read_drained_coprocs.is_empty()
            && self.shell_state.job_table.jobs.is_empty()
            && self.shell_state.job_table.deferred_state_marks.is_empty()
            && self.shell_state.job_table.completed_job_pids.is_empty()
        {
            self.reap_prev_mark.set(mark);
            self.disposal_prev_mark.set(self.disposal_wait_count.get());
            return Ok(());
        }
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
            || (self.shell_state.env_vars.shell_option_enabled("monitor")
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
                // wait (5 ms) at the first such boundary that finds it
                // unreaped, so `$!` liveness (`kill -0`) is
                // deterministic for a producer that already delivered
                // EOF. A genuinely live producer pays the grace once
                // and stays registered.
                //
                // A `read` that stopped at its delimiter is not such a
                // boundary. GNU's read builtin never waits for a child;
                // only sigchld_handler (jobs.c:4035) can reap there, so
                // the producer normally still answers `kill -0 $!`.
                let grace = ((disposal_blocked || pipe_read_saw_eof)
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
            self.forked_procsub_children.remove(&pid);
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
        self.wait_for_background_pid_inner(pid, retain_for_explicit_wait, force, None, None)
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
        quit_window: Option<&crate::signals::console_quit::ForegroundQuitWindow<'_>>,
    ) -> Result<WaitPidOutcome, ExecuteError> {
        #[cfg(unix)]
        let _ = (stop_window, quit_window);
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
        self.forked_procsub_children.remove(&pid);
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
            // rubash#4607 (Windows): the console Ctrl-\ reached fg's job —
            // kill the foreground job as a SIGQUIT death ($?=131, Quit notice).
            #[cfg(not(unix))]
            if quit_window.is_some_and(|window| window.take_request()) {
                if let Some(status) = self.windows_quit_fg_job(pid, &mut child)? {
                    break status;
                }
            }
            // rubash#4599: a background capture writer blocked on a
            // full capture pipe can never exit, so this wait must
            // drain what has arrived into the capture buffer at
            // every poll — the same splice the retire path performs
            // at reap time (see
            // shell_options::drain_background_capture_available).
            // The thread-local capture drains itself inside
            // stdout_capture_write; the executor-field capture
            // takes the raw drain.
            if crate::executor::shell_options::stdout_capture_active() {
                let _ = crate::executor::shell_options::stdout_capture_write(&[]);
            } else if self.stdout_capture.is_some() {
                let drained = crate::executor::shell_options::drain_background_capture_available();
                if !drained.is_empty() {
                    if let Some(buffer) = self.stdout_capture.as_mut() {
                        buffer.extend_from_slice(&drained);
                    }
                }
            }
            // Wake on exit within the same capture/signal observation
            // slice. Keep the signal-first check and try_wait above as
            // the only path to consuming its status (jobs.c:3064).
            const SLICE_MS: u16 = 5;
            #[cfg(target_os = "linux")]
            if crate::fd::poll_child_exit(&[pid], SLICE_MS).is_some() {
                continue;
            }
            std::thread::sleep(std::time::Duration::from_millis(SLICE_MS.into()));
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

    /// rubash#4607 (Windows only): terminate the foreground job resumed by
    /// `fg` on console `Ctrl-\` (`SIGQUIT`), kill any other live members of
    /// that job, emit the synchronous `Quit` notice, and return `128 + 3`
    /// (`131`). If the waited member already exited in the race, report its
    /// natural exit status instead.
    #[cfg(not(unix))]
    fn windows_quit_fg_job(
        &mut self,
        pid: u32,
        child: &mut crate::fd::SpawnedChild,
    ) -> Result<Option<i32>, ExecuteError> {
        if let Some(done) = child.try_wait()? {
            super::read_helpers::note_reaped_child_cpu(child);
            return Ok(Some(crate::executor::wait_status::process_exit_status(
                &done,
            )));
        }
        let quit = crate::signals::SIGQUIT_NUMBER;
        let _ = child.kill();
        let _ = child.wait();
        super::read_helpers::note_reaped_child_cpu(child);
        let job_id = self.shell_state.job_table.job_id_for_pid(pid);
        let (command, other_live_members): (String, Vec<u32>) = job_id
            .and_then(|job_id| self.shell_state.job_table.jobs.get(&job_id))
            .map(|entry| {
                let members = entry
                    .pids
                    .iter()
                    .copied()
                    .filter(|member| {
                        *member != pid
                            && entry.processes.get(member).is_some_and(|process| {
                                process.state != crate::jobs::ProcessState::Completed
                            })
                    })
                    .collect();
                (entry.command.clone(), members)
            })
            .unwrap_or_default();
        for member in other_live_members {
            if let Some(mut member_child) = self.background_children.remove(&member) {
                let _ = member_child.kill();
                let _ = member_child.wait();
                super::read_helpers::note_reaped_child_cpu(&member_child);
                self.shell_state
                    .job_table
                    .mark_completed(member, 128 + quit);
            }
        }
        self.print_fg_signal_notice_now(pid, quit, command)?;
        Ok(Some(128 + quit))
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
        self.forked_procsub_children.remove(&pid);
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
        let posixly = self.shell_state.env_vars.shell_option_enabled("posix");
        let mut interrupt = None;
        let mut requeue = Vec::with_capacity(signals.len());
        let mut iter = signals.into_iter();
        while let Some(signal) = iter.next() {
            // SIGCHLD only breaks out of `wait` under posixly_correct.
            // SIGCHLD follows the target numbering (17 Linux / 20 Darwin)
            // via kill::SIGCHLD_NUMBER; the non-unix mailbox wire format
            // keeps Linux numbering by contract.
            if signal == crate::signals::SIGCHLD_NUMBER && !posixly {
                requeue.push(signal);
                continue;
            }
            let Some(name) = super::trap_exec::signal_trap_name(signal) else {
                requeue.push(signal);
                continue;
            };
            match crate::builtins::trap::get_trap_action(&self.shell_state.env_vars, &name) {
                Some(action) if !action.is_empty() => {
                    requeue.push(signal);
                    requeue.extend(iter);
                    interrupt = Some(signal);
                    break;
                }
                // Explicitly ignored (trap '' USR1) or SIGCHLD under posix:
                // not fatal, not interrupting.
                Some(_) => {
                    requeue.push(signal);
                    continue;
                }
                // POSIX / GNU: untrapped SIGCONT is non-fatal, does not
                // interrupt `wait`, and is consumed rather than requeued so
                // a trap installed later cannot fire on the stale delivery
                // (rubash#4725).
                None if signal == crate::signals::SIGCONT_NUMBER => continue,
                // jobs.c:4949-4957: an interactive shell ignores the
                // stop class for itself — a SIGTSTP addressed to the
                // shell neither stops nor interrupts its `wait`
                // (rubash#3467, see interactive_shell_ignores_stop_signal).
                None if self.interactive_shell_ignores_stop_signal(signal) => {
                    requeue.push(signal);
                    continue;
                }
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
        crate::signals::requeue_pending_signals(requeue);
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
            if options.running_only && !state_text_opt.as_ref().is_some_and(|s| s == "Running") {
                continue;
            }
            if options.stopped_only && !state_text_opt.as_ref().is_some_and(|s| s == "Stopped") {
                continue;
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

    /// A running `<( )` or `>( )` child. Like GNU's procsubs list
    /// (jobs.c:1049 procsub_add), these are children without a job entry.
    fn is_live_procsub_child(&self, pid: u32) -> bool {
        self.background_children.contains_key(&pid)
            && !self.shell_state.job_table.pid_to_job.contains_key(&pid)
            && !self.shell_state.coproc_names.contains_key(&pid)
            && !self.forked_procsub_children.contains(&pid)
    }

    pub(in crate::executor) fn child_pids(&self) -> std::collections::HashSet<u32> {
        self.background_children.keys().copied().collect()
    }

    /// Record that the children started since `before` belong to a process
    /// GNU forks (see `forked_procsub_children`).
    pub(in crate::executor) fn mark_children_of_fork(
        &mut self,
        before: &std::collections::HashSet<u32>,
    ) {
        let started = self.background_children.keys().copied();
        self.forked_procsub_children
            .extend(started.filter(|pid| !before.contains(pid)));
    }

    /// Resolve an operand of `wait`, which also accepts the pid of a running
    /// process substitution: wait.def set_waitlist consults procsub_search
    /// after the job table, and wait_for_single_pid (jobs.c:2729) finds the
    /// child through find_pipeline. fg, bg and disown accept jobs only, so
    /// this stays out of resolve_background_job_operand.
    fn resolve_wait_operand(&self, operand: &str) -> JobOperandResolution {
        match self.resolve_background_job_operand(operand) {
            JobOperandResolution::NoMatch => operand
                .parse::<u32>()
                .ok()
                .filter(|pid| self.is_live_procsub_child(*pid))
                .map_or(JobOperandResolution::NoMatch, JobOperandResolution::Pid),
            resolved => resolved,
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

    /// GNU jobs.def:283-289 disown_builtin: a numeric operand resolves by
    /// PID through get_job_by_pid -> jobs.c:1916 -> jobs.c:1878 find_job,
    /// which scans the LIVE jobs table only — bgpids (saved exit statuses)
    /// are NOT consulted. A dead job that a `jobs` listing already removed
    /// (POSIX cleanup, jobs.def:138-139 notify_and_cleanup) or a `wait`
    /// consumed (jobs.c:3438 wait_for_job J_NOTIFIED + delete) is therefore
    /// "no such job" for disown (rc 1). Contrast wait_for_single_pid
    /// (jobs.c:2741), which DOES fall back to bgp_search — the wait path
    /// keeps resolve_background_job_operand's completed_statuses arm. The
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

#[cfg(test)]
mod reaped_pid_is_not_a_descriptor {
    use crate::executor::Executor;

    /// A job's PID may equal the number of a descriptor the script holds
    /// open; reaping the job must leave that descriptor alone, and must
    /// not record the PID in the table (the async fork closes every number
    /// up to the highest key).
    #[test]
    fn reaping_a_job_leaves_the_descriptor_table_alone() {
        let mut executor = Executor::new();
        executor.fd_table.close(50);
        executor.fd_table.entries.get_mut(&50).unwrap().closed = false;
        let before: Vec<u32> = executor.fd_table.entries.keys().copied().collect();

        executor.forget_background_runtime(50);
        executor.forget_background_runtime(1_290_883);

        assert!(!executor.fd_table.entries[&50].closed);
        let after: Vec<u32> = executor.fd_table.entries.keys().copied().collect();
        assert_eq!(before, after);
    }
}
