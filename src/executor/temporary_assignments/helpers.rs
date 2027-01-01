//! Permanent-assignment, composition-bind, and tempenv helper methods for `Executor`.

use super::*;

impl Executor {
    /// Apply assignments from a command containing no command word. GNU Bash
    /// keeps these assignments in the current shell scope; they are not the
    /// temporary environment used by `name=value command`. Returns false when
    /// any assignment failed (the loop stops at the first failure, GNU subst.c
    /// expand_word_error DISCARD).
    pub(in crate::executor) fn apply_permanent_assignments(
        &mut self,
        assignments: &[(String, String)],
        raw_rhs: Option<&[String]>,
    ) -> bool {
        let raws_aligned = raw_rhs.is_some_and(|raws| raws.len() == assignments.len());
        for (index, (name, value)) in assignments.iter().enumerate() {
            let raw = raws_aligned
                .then(|| raw_rhs.and_then(|raws| raws.get(index)))
                .flatten()
                .map(String::as_str);
            // Debug knob resolved once (RUBASH_EXEC_PROFILE's ensure_init
            // precedent; GNU has no runtime debug gate at all here — this
            // loop runs per assignment word, and a per-word environment
            // scan dominated the assignment cost on Windows).
            static DEBUG_ASSIGN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            if *DEBUG_ASSIGN.get_or_init(|| std::env::var("RUBASH_DEBUG_ASSIGN").is_ok()) {
                eprintln!("ASSIGN {name}={value:?}");
            }
            let expanded_value = self.expand_assignment_value_with_raw(name, value, raw);
            if self.xtrace_enabled() {
                self.assignment_expansion_memo
                    .borrow_mut()
                    .insert((name.clone(), value.clone()), expanded_value.clone());
            }
            // GNU subst.c:10404+ expand_word_error -> DISCARD: a failed
            // assignment word (failglob no-match, readonly violation, ...)
            // abandons the rest of this command's assignment list.
            if !self.apply_shell_assignment(name, expanded_value, None) {
                // GNU subst.c:10404+ expand_word_error -> DISCARD: the failed
                // assignment reports status 1 and the evalerror abort armed
                // inside the apply path bounds the discard to this command
                // list.
                self.exit_code = 1;
                return false;
            }
            // GNU variables.c make_variable_value: an integer-attribute
            // assignment that fails arithmetic evaluation (e.g. `i=0#4`
            // with `declare -i i`) reports evalerror and propagates exit
            // status 1. apply_shell_assignment resets exit_code to 0 on
            // success, so promote the arithmetic_expansion_error flag here.
            // rubash#3287: consume the WHOLE error record, not just the
            // latch — a stale `arithmetic_fatal_error` left standing
            // here skipped the NEXT `(( ))` / `let` / `for (( ))`
            // (eval_arithmetic_command_value_with_flags bails out early
            // on it). The #1226 prefix consumer below already clears
            // all three flags together; this site must match it.
            if self.shell_state.arithmetic_expansion_error.get() {
                self.shell_state.arithmetic_expansion_error.set(false);
                self.shell_state.arithmetic_fatal_error.set(false);
                self.shell_state.arithmetic_nonfatal_error.set(false);
                self.exit_code = 1;
                return false;
            }
        }
        true
    }

    /// GNU failglob path for `name=(...)` / `name+=(...)`: subst.c
    /// glob_expand_word_list reports `no match: WORD` and the expansion
    /// error aborts the assignment (execute_cmd.c returns status 1 via
    /// jump_to_top_level DISCARD — remaining same-line commands do not
    /// run). arrayfunc.c assign_array_var_from_string already created the
    /// array before expand_compound_array_assignment ran, so a brand-new
    /// target is left bound as an empty indexed array (`a=(zzz-*)` then
    /// `declare -p a` prints `declare -a a=()`), while a target that
    /// already existed — including a declared-but-unset `declare -a f1` —
    /// keeps its prior state (niubash #121). Returning false propagates
    /// the failure through apply_shell_assignment's callers, which map it
    /// to ExpansionFailure(1) — the same DISCARD contract.
    pub(super) fn fail_compound_array_assignment(
        &mut self,
        base_name: &str,
        pattern: &str,
    ) -> bool {
        self.report_failglob(pattern);
        // rubash#753: GNU's failglob discard abandons the rest of the
        // failing command's LOGICAL line, not just this assignment —
        // `{ a=(/no/such/*.zzz); echo in; }; echo after` prints neither
        // `in` nor `after` (oracle probe). Returning false maps the
        // failure to ExpansionFailure(1) at every caller, but that Err is
        // swallowed by the compound that carries the assignment (brace
        // pipeline, function frame, if body, case body), so arm the
        // reader-level abandon alongside it — the eval/source boundaries
        // absorb the class flag when the assignment ran inside an eval'd
        // string or a sourced file.
        self.raise_evalerror_abort();
        self.evalerror_failglob_pending.set(true);
        if !self.shell_state.env_vars.contains_key(base_name)
            && !is_marked_var(&self.shell_state.env_vars, DECLARED_UNSET_VARS, base_name)
        {
            self.shell_state.env_vars.insert(
                base_name.to_string(),
                format_indexed_array_storage(BTreeMap::new()),
            );
            mark_env_name(&mut self.shell_state.env_vars, ARRAY_VARS, base_name);
            // Keep the structured cell in lockstep (empty array), same as
            // command_prepare's fail-compound path.
            crate::executor::arrays::sync_typed_indexed_array(
                &mut self.shell_state.variables,
                base_name,
                &std::collections::BTreeMap::new(),
            );
            self.shell_state.env_vars.clear_array_cells_dirty();
        }
        false
    }

    /// rubash#3071: record one value this apply frame actually bound,
    /// keyed by the assignment word that produced it. A plain bind's
    /// recorded value is what keeps the spawn composition from
    /// expanding the RHS a second time. Append binds are recorded too
    /// (with the composed window value) but never consulted: both
    /// composition paths skip appends before any lookup, since the
    /// table already carries the appended result.
    pub(super) fn record_tempenv_bound(
        &mut self,
        assignment_name: &str,
        assignment_value: &str,
        env_name: &str,
        bound_value: String,
    ) {
        if let Some(frame) = self.tempenv_bound_frames.last_mut() {
            frame.records.push((
                assignment_name.to_string(),
                assignment_value.to_string(),
                env_name.to_string(),
                bound_value,
            ));
        }
    }

    /// rubash#3071: the value the innermost tempenv frame bound for
    /// this exact assignment word of THIS command, if the frame
    /// belongs to it. The frame's word list is the identity check: a
    /// command composed while an unrelated frame is live (a pipeline
    /// element composed by the spawner during a tempenv'd function
    /// call) must not replay that frame's binds — its RHS expands
    /// against the live table instead. Within a matching frame, the
    /// LAST record for the word wins: GNU assign_in_env processes the
    /// list left to right and a repeated name's later bind supersedes
    /// (variables.c:3536 + mk_env_string per bind).
    pub(in crate::executor) fn applied_tempenv_value(
        &self,
        cmd: &CommandNode,
        assignment_name: &str,
        assignment_value: &str,
    ) -> Option<(String, String)> {
        let frame = self.tempenv_bound_frames.last()?;
        if frame.words != cmd.words {
            return None;
        }
        frame
            .records
            .iter()
            .rev()
            .find(|(name, value, _, _)| name == assignment_name && value == assignment_value)
            .map(|(_, _, env_name, bound)| (env_name.clone(), bound.clone()))
    }

    /// The env composition paths for spawns whose prefix assignments
    /// were never applied to the table (pipeline-stage spawners, the
    /// concurrent / procsub composers) expand each assignment RHS
    /// themselves. GNU walks the prefix list once, left to right:
    /// do_assignment_statements (subst.c:13141) calls assign_in_env
    /// (variables.c:3536) per word, which expands the RHS
    /// (subst.c:3881 expand_assignment_string_to_string) and binds
    /// into temporary_env, and variable lookup consults
    /// temporary_env first (variables.c:1980) — so a later RHS sees
    /// every earlier prefix bind (`a=1 b=$a env` yields b=1). Mirror
    /// that here: stage each composed bind into the lookup path (the
    /// env store, shadowing any typed cell) so the next RHS
    /// expansion in the same composition reads it, and restore the
    /// previous state when the composition finishes. The undo list
    /// records each staged name once, in first-staged order.
    pub(in crate::executor) fn stage_composition_bind(
        &mut self,
        undo: &mut Vec<(String, Option<String>, Option<crate::shell::Variable>)>,
        name: &str,
        value: &str,
    ) {
        if !undo.iter().any(|(staged, _, _)| staged == name) {
            undo.push((
                name.to_string(),
                self.shell_state.env_vars.get(name).cloned(),
                self.shell_state.variables.get(name).cloned(),
            ));
        }
        self.shell_state
            .env_vars
            .insert(name.to_string(), value.to_string());
        // The typed store is consulted before the env store
        // (shell_variable_value), so a pre-existing typed cell would
        // shadow the staged bind; drop it for the composition's
        // duration — the undo entry restores it verbatim.
        self.shell_state.variables.remove(name);
    }

    /// Undo every bind staged by
    /// [`Executor::stage_composition_bind`], in reverse order.
    pub(in crate::executor) fn restore_composition_binds(
        &mut self,
        undo: Vec<(String, Option<String>, Option<crate::shell::Variable>)>,
    ) {
        for (name, env_value, typed) in undo.into_iter().rev() {
            match env_value {
                Some(value) => {
                    self.shell_state.env_vars.insert(name.clone(), value);
                }
                None => {
                    self.shell_state.env_vars.remove(&name);
                }
            }
            match typed {
                Some(variable) => {
                    let _ = self.shell_state.variables.set(name, variable);
                }
                None => {
                    self.shell_state.variables.remove(&name);
                }
            }
        }
    }

    /// rubash#2720: convert KEPT tempenv binds of the hook-carrying
    /// dynamic names (SECONDS, RANDOM) to real dynamic binds. A tempenv
    /// bind is a plain cell (see applying_temporary_assignments), but
    /// when the binding survives the command — attribute-builtin
    /// absorption (setattr.def:590-614) or posix special-builtin
    /// persistence — GNU's merge rebinds it through the underlying
    /// variable (merge_temporary_env -> bind_variable, variables.c),
    /// which for a dynamic name runs the cell's assignment hook: the
    /// kept value becomes the SECONDS offset / the RANDOM seed and no
    /// plain cell remains, exactly the storage the
    /// apply_shell_assignment arms keep. Replaying the kept value
    /// through apply_shell_assignment (with the tempenv flag down and
    /// no shadow in scope) reproduces that bind verbatim. An
    /// unset-dynamic name stays a plain cell (variables.c:3839: the
    /// rebind creates an ordinary variable).
    pub(in crate::executor) fn convert_kept_tempenv_dynamic_binds(
        &mut self,
        names: &std::collections::HashSet<String>,
    ) {
        for name in ["SECONDS", "RANDOM"] {
            if !names.contains(name) {
                continue;
            }
            if is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, name) {
                continue;
            }
            let Some(value) = self.shell_state.env_vars.get(name).cloned() else {
                continue;
            };
            self.shell_state.env_vars.remove(name);
            self.shell_state.variables.remove(name);
            // rubash#2771: GNU's merge_temporary_env pops the tempvar
            // before its bind_variable replay (variables.c:4662), so the
            // rebind runs with no temporary cell in scope — the dynamic
            // assign hook then fires on the kept value. A kept command's
            // tempenv frame is still live here (keep means no restore
            // popped its mark), so the name's registration would still
            // shadow the dynamic cell: dynamic_bind_targets_plain_cell
            // stands the hook down and the replay would land a second
            // plain cell (`SECONDS=100 :` under posix read back a static
            // 100). Retire the tempvar's frame registration — and the
            // frame's pre-bind snapshot, which no restore will consume —
            // exactly the pop GNU performs.
            if let Some(mark) = self.tempenv_marks.last().copied() {
                let mut index = self.tempenv_names.len();
                while index > mark {
                    index -= 1;
                    if self.tempenv_names[index] == name {
                        self.tempenv_names.remove(index);
                    }
                }
            }
            self.tempenv_previous.remove(name);
            if let Some(frame) = self.tempenv_frame_snapshots.last_mut() {
                frame.saved.remove(name);
            }
            self.tempenv_global_underlay.remove(name);
            self.apply_shell_assignment(name, value, None);
        }
    }

    /// Whether the tempenv target's current cell is an array
    /// (rubash#1556): the VarTable attribute word or the typed
    /// cell's shape. Either witness suffices — a declared but
    /// valueless array may carry only the mark, and a materialized
    /// array may predate its mark sync.
    pub(super) fn tempenv_target_is_array(&self, target: &str) -> bool {
        let attrs = self.shell_state.env_vars.attr_of(target);
        attrs.array
            || attrs.assoc
            || matches!(
                self.shell_state.variables.get(target).map(|v| &v.value),
                Some(crate::shell::ShellValue::IndexedArray(_))
                    | Some(crate::shell::ShellValue::AssociativeArray(_))
            )
    }

    /// The scalar view of a cell for a tempenv append (GNU
    /// variables.c make_variable_value with ASS_APPEND, rubash#1556):
    /// element 0 of an indexed array, empty for an assoc array,
    /// the value itself for a scalar.
    pub(in crate::executor) fn tempenv_scalar_view(&self, target: &str) -> String {
        // DIRSTACK's cell is a materialization artifact; its scalar
        // view for an append is the live stack's element 0 (GNU
        // make_variable_value with ASS_APPEND reads the array's
        // element 0, and get_dirstack's element 0 is the working
        // directory) — never the encoded storage text (rubash#2424).
        // A live shadow owns the name instead and falls through to
        // the generic arms, which read the shadowing cell.
        if target == "DIRSTACK" && !self.dirstack_shadowed() {
            return crate::builtins::pushd::stack_value(
                &self.shell_state.env_vars,
                &self.shell_state.cwd,
                0,
            )
            .unwrap_or_default();
        }
        match self.shell_state.variables.get(target).map(|v| &v.value) {
            Some(crate::shell::ShellValue::IndexedArray(entries)) => {
                entries.get(&0).cloned().unwrap_or_default()
            }
            Some(crate::shell::ShellValue::AssociativeArray(_)) => String::new(),
            Some(crate::shell::ShellValue::Scalar(value)) => value.clone(),
            None => self
                .shell_state
                .env_vars
                .get(target)
                .and_then(|value| {
                    resolve_indexed_array_subscript(value, 0)
                        .and_then(|resolved| array_value_at(value, resolved))
                })
                .unwrap_or_default(),
        }
    }

    /// GNU execute_cmd.c: assignment errors (readonly violation, expansion
    /// error) jump to top level only in a POSIX NON-interactive shell
    /// (bash_variable_assignment_error -> exit status 1). With no command
    /// word the exit is unconditional in GNU (both modes — the standalone
    /// DISCARD path already aborts the command); the POSIX gate covers the
    /// command-word forms, where GNU 5.3 exits for every command class, not
    /// just special builtins (`ro=2 ls`, `ro=2 :`, `ro=2 true` all exit —
    /// oracle probes B/B2/B3; the command itself never runs).
    pub(in crate::executor) fn posix_assignment_failure_is_fatal(&self) -> bool {
        self.posix_mode_enabled() && !self.invocation_interactive()
    }
}
