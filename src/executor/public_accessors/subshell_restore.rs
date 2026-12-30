use super::*;

impl Executor {
    pub(in crate::executor) fn restore_shell_env(
        &mut self,
        saved_env: crate::shell::var_table::VarTable,
    ) {
        self.resync_session_env(&saved_env);
        self.shell_state.env_vars = saved_env;
        // rubash#2130: the swap replaced the projection carriers
        // wholesale — re-derive the typed invocation state from the
        // restored table so the pair cannot split across a restore.
        self.sync_invocation_state_from_table();
    }

    /// Bring the session view from the live table back to `saved_env`. Both
    /// are borrowed: callers that install the saved table wholesale need no
    /// copy of either table's names or values.
    fn resync_session_env(&self, saved_env: &crate::shell::var_table::VarTable) {
        // rubash#4205: the resync targets THIS executor's session view,
        // whichever lineage the thread names (a no-op push inside its
        // own runs).
        let _session_env_guard = push_session_env(&self.session_env);
        for name in self.shell_state.env_vars.keys() {
            if !saved_env.contains_key(name) {
                // G-03: record the removal as this lineage's write.
                remove_session_env(name);
            }
        }

        for (name, value) in saved_env {
            // rubash#237 perf: every map mutation that reaches the session
            // view went through set_session_env/sync (they update both
            // stores), so a variable whose current map value already
            // equals the saved value never changed in the view either —
            // skip the write. A flat-subshell exit used to rewrite the
            // whole environ (dozens of locked libc setenv calls) per
            // pipeline stage, hundreds of thousands of times across
            // ifs-posix.
            if self.shell_state.env_vars.get(name) == Some(value) {
                continue;
            }
            if is_valid_process_env(name, value) {
                set_session_env(name, value);
            } else {
                remove_session_env(name);
            }
        }
    }

    /// GNU execute_cmd.c:1576 execute_in_subshell: a `( )` subshell's parent
    /// state is the pre-entry ShellState clone — restore it wholesale so
    /// every semantic field (aliases, functions, scopes, positional params,
    /// env-carried traps, job bookkeeping) returns to the parent value.
    /// The process env is a shared in-place resource, so it resyncs
    /// separately: restore_shell_env must run before the swap because it
    /// diffs the child's env_vars against the saved map. The cwd needs no
    /// separate resync since G-02: it is a ShellState field and rides the
    /// wholesale swap.
    /// rubash#2897: set the parent's child-process state aside for an
    /// in-place `( )` region (see SubshellProcessSave): the region
    /// starts with an empty child world — no parent handles to reap,
    /// no pending completions to apply — mirroring the fork, where
    /// the parent's children are simply not the child's. The caller
    /// clears the job table alongside (JobTable::clear_for_subshell,
    /// the delete_all_jobs(0) half of without_job_control,
    /// jobs.c:5363). `depth_outside` is the subshell_depth the region
    /// was entered from (the depth in the entry's saved state), which
    /// tags the save so restore_flat_subshell can recognize its own
    /// boundary among its other callers.
    pub(in crate::executor) fn push_subshell_process_save(&mut self, depth_outside: usize) {
        let save = super::SubshellProcessSave {
            depth: depth_outside,
            background_children: std::mem::take(&mut self.background_children),
            pending_job_completions: std::mem::take(&mut self.pending_job_completions),
            pending_coproc_retirements: std::mem::take(&mut self.pending_coproc_retirements),
            procsub_stream_children: std::mem::take(&mut self.procsub_stream_children),
            forked_procsub_children: std::mem::take(&mut self.forked_procsub_children),
        };
        self.subshell_process_saves.push(save);
    }

    pub(in crate::executor) fn restore_flat_subshell(
        &mut self,
        mut saved_state: crate::shell::ShellState,
    ) {
        // rubash#2897: the depth this restore returns to — an in-place
        // `( )` region's process save is tagged with exactly it.
        let saved_depth = saved_state.subshell_depth.get();
        // rubash#4442: the layer leaving at saved_depth+1 owned the
        // layer-addressed signal lane entries queued at its own depth. A
        // kill as the body's last command (or an unwind that skips the
        // remaining boundaries) leaves its delivery pending with no
        // boundary left to run it — GNU's addressed process would die (or
        // exit) in exactly that state and the action never runs. Drop the
        // exiting layer's entries so they cannot misfire at a LATER
        // sibling's boundary; entries of enclosing layers stay.
        crate::signals::mailbox::drop_layer_addressed_signals_at_depth(saved_depth + 1);
        // rubash#3387: pop the CloneBoundary baseline this boundary's
        // clone_for_child_save pushed — only when the stack top is
        // that boundary (same kind and depth). A restore whose save
        // came from a plain clone (no push) must not eat an outer
        // face's baseline.
        crate::executor::read_helpers::pop_times_baseline_if(
            crate::executor::read_helpers::TimesBaselineKind::CloneBoundary,
            saved_depth,
        );
        let process_save = if self
            .subshell_process_saves
            .last()
            .is_some_and(|save| save.depth == saved_depth)
        {
            self.subshell_process_saves.pop()
        } else {
            None
        };
        // Every caller is a fork boundary (flat `( )` regions and
        // command-substitution children): the region's descriptor copies
        // close here, so run the deferred bodies of the output process
        // substitutions the region opened before the parent's env (which
        // carries their registrations) is swapped back (rubash#1336).
        self.flush_region_owned_output_process_substitutions(&saved_state.env_vars);
        // The forked region shared fd 0: keep the position it reached.
        self.apply_comsub_stdin_writeback();
        // A region that bound a descriptor on fd 0 left the mirror where
        // it stood before the rebind: what it read until then is gone for
        // the caller too.
        let child_stdin = super::stdin_position::child_stdin_position(
            &saved_state.env_vars,
            &self.shell_state.env_vars,
        );
        // An in-place region journaled its writes: take the live stores back
        // to the boundary and hand them to the saved state. A full clone
        // already holds the parent's tables.
        match saved_state.env_vars.boundary_mark() {
            Some(mark) => {
                let _session_env_guard = push_session_env(&self.session_env);
                let mut env_vars = std::mem::take(&mut self.shell_state.env_vars);
                env_vars.roll_back(mark, |name, _, parent| match parent {
                    Some(value) if is_valid_process_env(name, value) => {
                        set_session_env(name, value)
                    }
                    _ => remove_session_env(name),
                });
                saved_state.env_vars = env_vars;
            }
            None => self.resync_session_env(&saved_state.env_vars),
        }
        if let Some(mark) = saved_state.variables.boundary_mark() {
            let mut variables = std::mem::take(&mut self.shell_state.variables);
            variables.roll_back(mark);
            saved_state.variables = variables;
        }
        // rubash#2836 slice 4: a job stopped inside the region is a
        // PARENT-visible job — GNU's parent wait_for registers the
        // stopped subshell in the parent's table (jobs.c), while the
        // region's own background jobs die with the forked child and
        // never reach it. The wholesale restore below would wipe the
        // stopped job the region's wait parked (and with it the %n /
        // jobs / kill resolution), so carry stopped jobs across the
        // boundary with their ids, entries, and current mark. Running
        // and Completed jobs started in the region stay wiped,
        // matching the fork; command-substitution and heredoc regions
        // never hold a stopped job, so this is a no-op for them.
        let stopped_jobs: Vec<crate::jobs::table::JobEntry> = self
            .shell_state
            .job_table
            .jobs
            .values()
            .filter(|job| job.state == crate::jobs::table::ProcessState::Stopped)
            .cloned()
            .collect();
        let stopped_current = self.shell_state.job_table.current_job();
        let stopped_pids: Vec<u32> = stopped_jobs
            .iter()
            .flat_map(|job| job.pids.iter().copied())
            .collect();
        // A stopped pipeline can hold members that already exited
        // before the stop; their recorded statuses live in
        // completed_statuses, which the restore would also wipe.
        let stopped_statuses: Vec<(u32, i32)> = stopped_jobs
            .iter()
            .flat_map(|job| job.pids.iter().copied())
            .filter_map(|pid| {
                self.shell_state
                    .job_table
                    .completed_statuses
                    .get(&pid)
                    .map(|status| (pid, *status))
            })
            .collect();
        // rubash#1907: the region ran against this same PROCESS, so a
        // `umask` inside it re-masked the process itself; GNU's fork
        // discards that with the child. Re-apply the mask the save
        // point snapshotted — LAST, so the deferred procsub bodies
        // flushed above still ran in the region's context. Idempotent:
        // callers that restore the same snapshot more than once (or a
        // snapshot whose region never touched the mask) re-apply the
        // same value.
        let fork_saved_process_umask = saved_state.fork_saved_process_umask;
        // rubash#2636: the region also ran its `ulimit` sets against
        // this same PROCESS (builtins/ulimit.rs drives the real
        // setrlimit on unix); GNU's fork discards them with the
        // child. Re-apply the save point's rlimit snapshot alongside
        // the umask, at the same LAST position.
        let fork_saved_process_rlimits = saved_state.fork_saved_process_rlimits.clone();
        self.shell_state = saved_state;
        if let Some(child) = child_stdin {
            super::stdin_position::adopt_child_stdin(&mut self.shell_state.env_vars, child);
        }
        if let Some(mask) = fork_saved_process_umask {
            crate::builtins::umask::apply_process_umask(mask);
        }
        if let Some(rlimits) = &fork_saved_process_rlimits {
            crate::builtins::ulimit::apply_process_rlimits(rlimits);
        }
        // Re-seat the stopped jobs into the restored table. The id
        // allocator takes highest-occupied-id + 1, so a re-inserted id
        // can never collide with a later registration.
        for job in stopped_jobs {
            let id = job.id;
            for pid in &job.pids {
                self.shell_state.job_table.pid_to_job.insert(*pid, id);
            }
            for pid in job.processes.keys() {
                self.shell_state.job_table.pid_to_job.insert(*pid, id);
            }
            self.shell_state.job_table.jobs.insert(id, job);
        }
        for (pid, status) in stopped_statuses {
            self.shell_state
                .job_table
                .completed_statuses
                .insert(pid, status);
        }
        if let Some(id) = stopped_current {
            if self.shell_state.job_table.jobs.contains_key(&id) {
                self.shell_state.job_table.set_current_job(id);
            }
        }
        // rubash#2897: hand back the child-process state an in-place
        // `( )` region set aside at its entry. The region's own
        // leftover state dies with the region, as the forked child's
        // jobs die with it: its pending completions, retirements and
        // stream-child marks are dropped, and its child handles drop
        // too — except the handles of the stopped jobs just carried
        // into the parent's table above, whose waits resume from the
        // parent's map.
        if let Some(save) = process_save {
            let mut restored_children = save.background_children;
            for pid in &stopped_pids {
                if let Some(child) = self.background_children.remove(pid) {
                    restored_children.insert(*pid, child);
                }
            }
            self.background_children = restored_children;
            self.pending_job_completions = save.pending_job_completions;
            self.pending_coproc_retirements = save.pending_coproc_retirements;
            self.procsub_stream_children = save.procsub_stream_children;
            self.forked_procsub_children = save.forked_procsub_children;
        }
    }
}
