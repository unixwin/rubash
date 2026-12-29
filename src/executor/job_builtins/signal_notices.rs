use super::*;

impl Executor {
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
    pub(super) fn format_signal_notices(
        &self,
        notices: Vec<(u32, i32, String, bool)>,
    ) -> (String, Vec<u32>) {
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
}
