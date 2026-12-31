//! `ShellState` snapshot/restore, `Clone`, pipestatus/posix encoding, and unit tests.

use super::*;

/// The shape of the PIPESTATUS variable cell (variables.c:6291
/// set_pipestatus_array's `array_p (v)` / `array_cell (v)` gate):
/// `LiveArray` cells hold a real ARRAY object the status writer
/// updates in place; `Scalar` cells hold a plain scalar value the
/// writer leaves alone; `Valueless` cells (att_invisible, from a
/// valueless `declare`/`readonly`/`export` operand) have neither a
/// value nor an array object, so the writer's inserts fail and the
/// variable reads as unset. `ValuelessArray` is the same frozen
/// cell created with att_array (`declare -a PIPESTATUS` before
/// materialization): still no ARRAY object for the writer, but
/// `declare -p` renders the `-a` flag. `Absent` is no cell at
/// all — the next status write materializes a fresh array
/// (make_new_array_variable).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PipestatusShape {
    Absent,
    LiveArray,
    Scalar,
    Valueless,
    ValuelessArray,
}

impl PipestatusShape {
    pub(crate) fn snapshot_name(self) -> &'static str {
        match self {
            PipestatusShape::Absent => "Absent",
            PipestatusShape::LiveArray => "LiveArray",
            PipestatusShape::Scalar => "Scalar",
            PipestatusShape::Valueless => "Valueless",
            PipestatusShape::ValuelessArray => "ValuelessArray",
        }
    }

    pub(crate) fn from_snapshot_name(name: &str) -> Option<Self> {
        match name {
            "Absent" => Some(PipestatusShape::Absent),
            "LiveArray" => Some(PipestatusShape::LiveArray),
            "Scalar" => Some(PipestatusShape::Scalar),
            "Valueless" => Some(PipestatusShape::Valueless),
            "ValuelessArray" => Some(PipestatusShape::ValuelessArray),
            _ => None,
        }
    }
}

/// Scope-snapshot key under which the PIPESTATUS shape note and
/// status vector ride through the two binding save/restore
/// mechanisms that restore the variable CELL but historically not
/// its shape (rubash#1525): the tempenv previous-list of
/// apply/restore_temporary_assignments and the frame local scopes
/// popped by restore_function_locals. GNU keeps shape and value in
/// the one SHELL_VAR object (variables.c pop_var_context /
/// dispose_temporary_env reinstall the saved object whole), so the
/// pair encoded by `encode_pipestatus_state` travels with the cell
/// snapshot and is reinstalled with it.
/// rubash#2588: the key value was misspelled `__RUBASH_PIPESSTATUS_STATE`
/// (PIPESSTATUS for PIPESTATUS). Internally consistent through this
/// const, but the `__RUBASH_*` prefix mirrors the key into child
/// environments and `set`/`env` dumps, making the typo user-visible.
pub(crate) const PIPESTATUS_STATE_SNAPSHOT_KEY: &str = "__RUBASH_PIPESTATUS_STATE";

/// Encode a (shape, status vector) pair for a scope snapshot:
/// `Shape|i0:v0,i1:v1,...` over the sparse (index, status) vector
/// (the vector segment is empty for no vector). Indices ride along
/// because the live vector is sparse (rubash#1364 R3): a snapshot
/// that densified it would resurrect unset elements on restore.
pub(crate) fn encode_pipestatus_state(shape: PipestatusShape, vector: &[(i64, i32)]) -> String {
    let mut out = shape.snapshot_name().to_string();
    out.push('|');
    for (position, (index, status)) in vector.iter().enumerate() {
        if position > 0 {
            out.push(',');
        }
        out.push_str(&index.to_string());
        out.push(':');
        out.push_str(&status.to_string());
    }
    out
}

pub(crate) fn decode_pipestatus_state(text: &str) -> Option<(PipestatusShape, Vec<(i64, i32)>)> {
    let (name, vector_text) = text.split_once('|')?;
    let shape = PipestatusShape::from_snapshot_name(name)?;
    let mut vector = Vec::new();
    if !vector_text.is_empty() {
        for part in vector_text.split(',') {
            let (index, status) = part.split_once(':')?;
            vector.push((index.parse::<i64>().ok()?, status.parse::<i32>().ok()?));
        }
    }
    Some((shape, vector))
}

/// The five options of GNU general.c's posix_vars table — the state
/// posix_initialize rewrites on a posix-mode flip (walked by
/// apply_posix_mode_walk in builtins/set/options.rs).
pub(crate) const POSIX_DERIVED_OPTIONS: [&str; 5] = [
    "interactive_comments",
    "sourcepath",
    "expand_aliases",
    "inherit_errexit",
    "shift_verbose",
];

/// Tempenv `previous`-list key carrying the pre-command snapshot of
/// POSIX_DERIVED_OPTIONS for a temporary POSIXLY_CORRECT bind
/// (rubash#4444). Same mechanism as PIPESTATUS_STATE_SNAPSHOT_KEY:
/// not a variable binding — the tempenv restore reinstalls it
/// directly, after the mode re-derivation.
pub(crate) const POSIX_TEMPENV_OPTIONS_SNAPSHOT_KEY: &str = "__RUBASH_POSIX_TEMPENV_OPTIONS";

/// Encode the five derived-option bits as `01011`-style text.
pub(crate) fn encode_posix_derived_options(values: &[bool; 5]) -> String {
    values
        .iter()
        .map(|enabled| if *enabled { '1' } else { '0' })
        .collect()
}

pub(crate) fn decode_posix_derived_options(text: &str) -> Option<[bool; 5]> {
    let mut values = [false; 5];
    let mut chars = text.chars();
    for slot in values.iter_mut() {
        *slot = match chars.next()? {
            '1' => true,
            '0' => false,
            _ => return None,
        };
    }
    if chars.next().is_some() {
        return None;
    }
    Some(values)
}

/// Buffered contents of one materialized `<(cmd)` output — see
/// `ShellState::procsub_streams`.
#[derive(Debug)]
pub(crate) struct ProcSubStream {
    pub(crate) data: Vec<u8>,
    pub(crate) offset: usize,
    /// rubash#1141: production schedule of the substitution body, so
    /// in-shell consumers of the stream observe GNU's pipe arrival
    /// times for read/select deadlines (see executor::timed_input).
    pub(crate) timing: Option<crate::executor::timed_input::SharedTimedInput>,
}

/// Typed snapshot of the interior-mutable slice of ShellState.
///
/// Word expansion holds `&Executor`, so an in-place command substitution
/// can only mutate state behind `Cell`/`RefCell` — plain fields are frozen
/// under `&self`. The subshell boundary for a shared-executor `$( )`
/// therefore only needs to save/restore this slice; every NEW interior-
/// mutable field added to ShellState MUST join this snapshot (the fork
/// path via `command_substitution_executor` covers it automatically
/// through `Clone`, but this path does not).
///
/// Deliberate exemption: `procsub_streams` is NOT snapshotted. GNU fork
/// shares the parent's open file descriptions, so a `<(cmd)` stream's
/// read offset stays shared across the `$( )` boundary — draining in the
/// child must drain the parent's stream too. A stream registered inside
/// the child leaves a dead map entry in the parent after restore, which
/// is harmless: its temp path is unique and already deleted.
#[derive(Debug)]
pub(crate) struct InteriorSnapshot {
    subshell_depth: usize,
    subshell_login_cleared: bool,
    subshell_body_no_fork: bool,
    in_command_substitution: bool,
    stdin_redir: bool,
    xtrace_suspended: usize,
    arithmetic_expansion_error: bool,
    arithmetic_nonfatal_error: bool,
    arithmetic_nonfatal_errexit: bool,
    arithmetic_fatal_error: bool,
    arithmetic_nounset_error: bool,
    arithmetic_readonly_error: bool,
    conditional_nounset_error: bool,
    arithmetic_last_error_category: Option<crate::executor::arithmetic::ArithmeticErrorCategory>,
    parameter_bad_substitution: bool,
    bad_substitution_discard_only: bool,
    bad_substitution_reported: bool,
    redirect_failglob_error: bool,
    redirect_failglob_seen: bool,
    this_command_name: Option<String>,
    expansion_command_name: Option<String>,
    debug_trap_command: Option<String>,
    xtrace_fd: i32,
    xtrace_fd_source: String,
    /// rubash#1907: the PROCESS umask at the command-substitution
    /// boundary. The body runs in this same process, so a `umask`
    /// inside `$( )` re-masks the process itself; GNU's substitution
    /// child (subst.c:7143 command_substitute) discards it at exit.
    /// Snapshotted/restored with the interior state so the leak
    /// cannot reach the parent (the `( )` boundary's twin fix rides
    /// `fork_saved_process_umask` on the full-state snapshot).
    process_umask: Option<u32>,
    /// rubash#2636: the PROCESS rlimit set at the command-
    /// substitution boundary — a `ulimit` inside `$( )` re-limits
    /// this same process (builtins/ulimit.def set_limit ->
    /// setrlimit), while GNU's substitution child discards its
    /// limits at exit. Twin of `process_umask` above; the `( )`
    /// boundary's version rides `fork_saved_process_rlimits`.
    process_rlimits: Option<crate::builtins::ulimit::RlimitMark>,
}

impl ShellState {
    pub(crate) fn record_comsub_alias_newlines(&mut self, records: Vec<(String, Vec<usize>)>) {
        for (body, marks) in records {
            if !marks.is_empty() {
                self.comsub_alias_newlines.insert(body, marks);
            }
        }
    }
    /// Live positional window (`shift`-visible `$1..$#`): the storage tail
    /// starting at `positional_offset`. GNU keeps the whole `list` and
    /// moves `loptend` (bash variables.c); every reader must go through
    /// this instead of the raw field so a shifted prefix stays invisible.
    pub(crate) fn positional_window(&self) -> &[String] {
        self.positional_params
            .get(self.positional_offset..)
            .unwrap_or(&[])
    }

    /// `$#` — the live window length, not the backing storage length.
    pub(crate) fn positional_len(&self) -> usize {
        self.positional_params
            .len()
            .saturating_sub(self.positional_offset)
    }

    /// Owned copy of the live window (what `$@` clones).
    pub(crate) fn positional_window_cloned(&self) -> Vec<String> {
        self.positional_window().to_vec()
    }

    /// subst.c:7143 command_substitute / execute_cmd.c:1576
    /// execute_in_subshell: a `$( )` body runs in a forked child, so none
    /// of its state mutations may reach the parent. Shared-executor fast
    /// paths can only touch interior-mutable fields, so saving this slice
    /// reproduces the fork boundary for exactly what they can write.
    pub(crate) fn snapshot_interior(&self) -> InteriorSnapshot {
        InteriorSnapshot {
            subshell_depth: self.subshell_depth.get(),
            subshell_login_cleared: self.subshell_login_cleared.get(),
            subshell_body_no_fork: self.subshell_body_no_fork.get(),
            in_command_substitution: self.in_command_substitution.get(),
            stdin_redir: self.stdin_redir.get(),
            xtrace_suspended: self.xtrace_suspended.get(),
            arithmetic_expansion_error: self.arithmetic_expansion_error.get(),
            arithmetic_nonfatal_error: self.arithmetic_nonfatal_error.get(),
            arithmetic_nonfatal_errexit: self.arithmetic_nonfatal_errexit.get(),
            arithmetic_fatal_error: self.arithmetic_fatal_error.get(),
            arithmetic_nounset_error: self.arithmetic_nounset_error.get(),
            arithmetic_readonly_error: self.arithmetic_readonly_error.get(),
            conditional_nounset_error: self.conditional_nounset_error.get(),
            arithmetic_last_error_category: self.arithmetic_last_error_category.get(),
            parameter_bad_substitution: self.parameter_bad_substitution.get(),
            bad_substitution_discard_only: self.bad_substitution_discard_only.get(),
            bad_substitution_reported: self.bad_substitution_reported.get(),
            redirect_failglob_error: self.redirect_failglob_error.get(),
            redirect_failglob_seen: self.redirect_failglob_seen.get(),
            this_command_name: self.this_command_name.borrow().clone(),
            expansion_command_name: self.expansion_command_name.borrow().clone(),
            debug_trap_command: self.debug_trap_command.borrow().clone(),
            xtrace_fd: self.xtrace_fd.get(),
            xtrace_fd_source: self.xtrace_fd_source.borrow().clone(),
            process_umask: crate::builtins::umask::snapshot_process_umask(),
            process_rlimits: crate::builtins::ulimit::snapshot_process_rlimits(),
        }
    }

    /// Saved-state snapshot for an in-place forked-child boundary
    /// (execute_cmd.c:1576 execute_in_subshell): `Clone` deep-copies
    /// `session_history` so the child's list mutations are private, but
    /// the private copy belongs to the CHILD — the saved snapshot must
    /// keep the parent's live `Rc`. The script driver records into the
    /// same session object, so restoring the stale clone would split the
    /// history list: later records land on one object while `history`/`fc`
    /// read the other. Swap so `self` (the child view) holds the clone
    /// and the returned snapshot holds the original.
    pub(crate) fn clone_for_child_save(&mut self) -> Self {
        let mut saved = self.clone();
        std::mem::swap(&mut saved.session_history, &mut self.session_history);
        // rubash#1907: the fork boundary is also where the PROCESS
        // umask is snapshotted — the child region runs against this
        // same process, so only a snapshot taken NOW lets the restore
        // put the parent's mask back (see the field docs).
        // The child starts on the parent's stdin stream.
        self.env_vars.set_stdin_rebound(false);
        saved.fork_saved_process_umask = crate::builtins::umask::snapshot_process_umask();
        // rubash#2636: the same fork boundary snapshots the PROCESS
        // rlimit set — a `ulimit` set inside the region re-limits
        // this process, and only a snapshot taken NOW lets the
        // restore put the parent's limits back (see the field docs).
        saved.fork_saved_process_rlimits = crate::builtins::ulimit::snapshot_process_rlimits();
        // rubash#3387: the fork boundary also snapshots the process's
        // raw rusage — the child face's `times` reads current minus
        // this baseline (GNU's forked child starts near zero;
        // builtins/times.def:65-84). Popped by restore_flat_subshell
        // (or the direct-assignment restore in external_finish.rs)
        // when the stack top is this boundary at the same depth;
        // `saved` carries the entry depth, which is the depth the
        // boundary was entered from.
        crate::executor::read_helpers::push_times_baseline(
            crate::executor::read_helpers::TimesBaselineKind::CloneBoundary,
            saved.subshell_depth.get(),
        );
        saved
    }

    /// `clone_for_child_save` for a region that runs in place and ends in
    /// `restore_flat_subshell`: the two variable stores are not copied, they
    /// journal their writes until the restore rolls them back.
    pub(crate) fn save_for_in_place_child(&mut self) -> Self {
        // A shared fd 0 needs the original buffer and cursor for child_stdin_position.
        if self
            .env_vars
            .contains_key(crate::executor::types::FUNCTION_STDIN)
        {
            return self.clone_for_child_save();
        }
        let mut env_vars = std::mem::take(&mut self.env_vars);
        let mut variables = std::mem::take(&mut self.variables);
        let mut saved = self.clone_for_child_save();
        saved.env_vars = env_vars.open_boundary();
        env_vars.set_stdin_rebound(false);
        saved.variables = variables.open_boundary();
        self.env_vars = env_vars;
        self.variables = variables;
        saved
    }

    /// Restore a snapshot taken by `snapshot_interior`.
    pub(crate) fn restore_interior(&self, snapshot: &InteriorSnapshot) {
        self.subshell_depth.set(snapshot.subshell_depth);
        self.subshell_login_cleared
            .set(snapshot.subshell_login_cleared);
        self.subshell_body_no_fork
            .set(snapshot.subshell_body_no_fork);
        self.in_command_substitution
            .set(snapshot.in_command_substitution);
        self.stdin_redir.set(snapshot.stdin_redir);
        self.xtrace_suspended.set(snapshot.xtrace_suspended);
        self.arithmetic_expansion_error
            .set(snapshot.arithmetic_expansion_error);
        self.arithmetic_nonfatal_error
            .set(snapshot.arithmetic_nonfatal_error);
        self.arithmetic_nonfatal_errexit
            .set(snapshot.arithmetic_nonfatal_errexit);
        self.arithmetic_fatal_error
            .set(snapshot.arithmetic_fatal_error);
        self.arithmetic_nounset_error
            .set(snapshot.arithmetic_nounset_error);
        self.arithmetic_readonly_error
            .set(snapshot.arithmetic_readonly_error);
        self.conditional_nounset_error
            .set(snapshot.conditional_nounset_error);
        self.arithmetic_last_error_category
            .set(snapshot.arithmetic_last_error_category);
        self.parameter_bad_substitution
            .set(snapshot.parameter_bad_substitution);
        self.bad_substitution_discard_only
            .set(snapshot.bad_substitution_discard_only);
        self.bad_substitution_reported
            .set(snapshot.bad_substitution_reported);
        self.redirect_failglob_error
            .set(snapshot.redirect_failglob_error);
        self.redirect_failglob_seen
            .set(snapshot.redirect_failglob_seen);
        *self.this_command_name.borrow_mut() = snapshot.this_command_name.clone();
        *self.expansion_command_name.borrow_mut() = snapshot.expansion_command_name.clone();
        *self.debug_trap_command.borrow_mut() = snapshot.debug_trap_command.clone();
        self.xtrace_fd.set(snapshot.xtrace_fd);
        *self.xtrace_fd_source.borrow_mut() = snapshot.xtrace_fd_source.clone();
        // rubash#1907: the substitution body ran against this same
        // PROCESS — re-apply the boundary's process umask (see the
        // InteriorSnapshot field docs).
        if let Some(mask) = snapshot.process_umask {
            crate::builtins::umask::apply_process_umask(mask);
        }
        // rubash#2636: the same for the boundary's process rlimits.
        if let Some(rlimits) = &snapshot.process_rlimits {
            crate::builtins::ulimit::apply_process_rlimits(rlimits);
        }
    }
}

impl ShellState {
    pub(crate) fn bump_alias_generation(&mut self) {
        crate::executor::loop_plan::bump_armed_epoch();
        self.alias_generation = self.alias_generation.wrapping_add(1);
    }
}

impl Clone for ShellState {
    fn clone(&self) -> Self {
        Self {
            variables: self.variables.clone(),
            env_vars: self.env_vars.clone(),
            cwd: self.cwd.clone(),
            cwd_anchor: RefCell::new(self.cwd_anchor.borrow().clone()),
            logical_cwd: self.logical_cwd.clone(),
            array_compact_budget: self.array_compact_budget.clone(),
            array_splice_budget: self.array_splice_budget.clone(),
            invocation_interactive: self.invocation_interactive,
            invocation_login: self.invocation_login,
            forced_interactive: self.forced_interactive,
            history_comment_char_armed: self.history_comment_char_armed,
            aliases: self.aliases.clone(),
            alias_generation: self.alias_generation,
            comsub_alias_newlines: self.comsub_alias_newlines.clone(),
            functions: self.functions.clone(),
            function_definition_redirects: self.function_definition_redirects.clone(),
            function_def_infos: self.function_def_infos.clone(),
            function_definition_locations: self.function_definition_locations.clone(),
            positional_params: self.positional_params.clone(),
            positional_offset: self.positional_offset,
            pipestatus: self.pipestatus.clone(),
            pipestatus_shape: self.pipestatus_shape,
            function_name_stack: self.function_name_stack.clone(),
            this_command_name: Rc::new(RefCell::new(self.this_command_name.borrow().clone())),
            expansion_command_name: Rc::new(RefCell::new(
                self.expansion_command_name.borrow().clone(),
            )),
            bash_argc_stack: self.bash_argc_stack.clone(),
            bash_argv_stack: self.bash_argv_stack.clone(),
            bash_arg_bottom: self.bash_arg_bottom.clone(),
            bash_argv_initialized: std::cell::Cell::new(self.bash_argv_initialized.get()),
            dynamic_cells: self.dynamic_cells.clone(),
            bash_lineno_stack: self.bash_lineno_stack.clone(),
            bash_source_stack: self.bash_source_stack.clone(),
            bash_source_seed: self.bash_source_seed.clone(),
            script_name_from_argv0: self.script_name_from_argv0,
            inherited_fork_frames: self.inherited_fork_frames.clone(),
            respawn_function_line_spans: self.respawn_function_line_spans.clone(),
            respawn_root_line_spans: self.respawn_root_line_spans.clone(),
            respawn_root_span_skip: self.respawn_root_span_skip,
            respawn_root_span_cursor: self.respawn_root_span_cursor,
            local_var_scopes: self.local_var_scopes.clone(),
            local_attr_scopes: self.local_attr_scopes.clone(),
            local_typed_scopes: self.local_typed_scopes.clone(),
            expanding_aliases: self.expanding_aliases.clone(),
            loop_depth: self.loop_depth,
            inherited_loop_depth: self.inherited_loop_depth,
            subshell_saved_loop_depth: self.subshell_saved_loop_depth,
            loop_breaking: self.loop_breaking,
            loop_continuing: self.loop_continuing,
            read_generation: self.read_generation,
            read_generation_ceiling: self.read_generation_ceiling,
            command_number: self.command_number,
            function_depth: self.function_depth,
            source_body_function_depth: self.source_body_function_depth,
            dollar_vars_changed_by_set: self.dollar_vars_changed_by_set,
            last_dispatch_was_eval_or_source: self.last_dispatch_was_eval_or_source,
            this_builtin_class: self.this_builtin_class,
            last_builtin_class: self.last_builtin_class,
            random_state: self.random_state.clone_state(),
            subshell_depth: Cell::new(self.subshell_depth.get()),
            nofork_transparent_depths: RefCell::new(
                self.nofork_transparent_depths.borrow().clone(),
            ),
            exit_unwind_leaked_frames: Cell::new(self.exit_unwind_leaked_frames.get()),
            subshell_login_cleared: Cell::new(self.subshell_login_cleared.get()),
            job_control: Cell::new(self.job_control.get()),
            subshell_source_text: self.subshell_source_text.clone(),
            subshell_body_no_fork: Cell::new(self.subshell_body_no_fork.get()),
            reader_unit_source: std::cell::RefCell::new(self.reader_unit_source.borrow().clone()),
            xtrace_indirection_level: Cell::new(self.xtrace_indirection_level.get()),
            xtrace_suspended: Cell::new(self.xtrace_suspended.get()),
            in_command_substitution: Cell::new(self.in_command_substitution.get()),
            stdin_redir: Cell::new(self.stdin_redir.get()),
            element_pipe_stdin: Cell::new(self.element_pipe_stdin.get()),
            job_table: self.job_table.clone(),
            last_background_pid: self.last_background_pid,
            last_procsub_pid: self.last_procsub_pid,
            coproc_names: self.coproc_names.clone(),
            completion_specs: self.completion_specs.clone(),
            // pcomplete.c:180-181: process globals — a fork mid-completion
            // keeps the governing compspec context.
            pcomp_curcs: self.pcomp_curcs.clone(),
            pcomp_curcmd: self.pcomp_curcmd.clone(),
            line_completion_depth: self.line_completion_depth,
            // Process-global (see field docs): the shared handle, not a copy.
            bind_registry: self.bind_registry.clone(),
            session_history: self
                .session_history
                .as_ref()
                .map(|s| Rc::new(RefCell::new(s.borrow().clone()))),
            interactive_hist_engine: self.interactive_hist_engine.clone(),
            arithmetic_expansion_error: Cell::new(self.arithmetic_expansion_error.get()),
            arithmetic_nonfatal_error: Cell::new(self.arithmetic_nonfatal_error.get()),
            arithmetic_nonfatal_errexit: Cell::new(self.arithmetic_nonfatal_errexit.get()),
            arithmetic_fatal_error: Cell::new(self.arithmetic_fatal_error.get()),
            arithmetic_nounset_error: Cell::new(self.arithmetic_nounset_error.get()),
            arithmetic_readonly_error: Cell::new(self.arithmetic_readonly_error.get()),
            conditional_nounset_error: Cell::new(self.conditional_nounset_error.get()),
            arithmetic_last_error_category: Cell::new(self.arithmetic_last_error_category.get()),
            parameter_bad_substitution: Cell::new(self.parameter_bad_substitution.get()),
            bad_substitution_discard_only: Cell::new(self.bad_substitution_discard_only.get()),
            bad_substitution_reported: Cell::new(self.bad_substitution_reported.get()),
            redirect_failglob_error: Cell::new(self.redirect_failglob_error.get()),
            redirect_failglob_seen: Cell::new(self.redirect_failglob_seen.get()),
            xtrace_fd: Cell::new(self.xtrace_fd.get()),
            xtrace_fd_source: RefCell::new(self.xtrace_fd_source.borrow().clone()),
            debug_trap_command: RefCell::new(self.debug_trap_command.borrow().clone()),
            // GNU fork shares the parent's open file descriptions, so a
            // process-substitution stream's read offset stays shared
            // across the clone boundary.
            procsub_streams: RefCell::new(self.procsub_streams.borrow().clone()),
            // rubash#1691: see the field docs — a clone drains only
            // its own ad-hoc carriers.
            procsub_adhoc_carriers: RefCell::new(Vec::new()),
            fork_saved_process_umask: self.fork_saved_process_umask,
            fork_saved_process_rlimits: self.fork_saved_process_rlimits.clone(),
            platform: self.platform,
        }
    }
}

#[cfg(test)]
mod issue2588_key_spelling_tests {
    //! rubash#2588 leg (a): the snapshot key is user-visible through
    //! child environments and dumps, so its spelling is contractual.
    #[test]
    fn issue2588_pipestatus_snapshot_key_spelling() {
        assert_eq!(
            super::PIPESTATUS_STATE_SNAPSHOT_KEY,
            "__RUBASH_PIPESTATUS_STATE"
        );
    }
}

#[cfg(test)]
mod function_table_tests {
    use super::*;

    #[test]
    fn snapshots_share_until_a_binding_changes() {
        let parent: FunctionTable<_> = HashMap::from([("f".to_string(), 1)]).into();
        let mut child = parent.clone();
        assert!(Rc::ptr_eq(&parent.0, &child.0));
        assert_eq!(child.get("f"), Some(&1));
        child.remove("absent");
        assert!(Rc::ptr_eq(&parent.0, &child.0));
        child.insert("f".into(), 2);
        assert!(!Rc::ptr_eq(&parent.0, &child.0));
        let mut nested = child.clone();
        nested.remove("f");
        assert!(nested.is_empty());
        assert_eq!(child.get("f"), Some(&2));
        assert_eq!(parent.get("f"), Some(&1));
    }
}
