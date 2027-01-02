use super::*;

impl Executor {
    pub(in crate::executor) fn mark_exported(&mut self, name: &str) {
        // VarTable keeps the structured att_exported bit and the serialized
        // EXPORTED_VARS list in sync in one call (variables.h:124-133).
        self.shell_state.env_vars.mark_name(EXPORTED_VARS, name);
    }

    pub(in crate::executor) fn keeps_temporary_assignments(&self, cmd: &CommandNode) -> bool {
        // TODO(execute_cmd.c/variables.c): Bash has precise persistence rules
        // for assignment words before special builtins. This covers the POSIX
        // special-builtin and export cases exercised by upstream builtins.tests.
        let Some(command) = cmd.words.first().map(String::as_str) else {
            return false;
        };

        matches!(command, "export" | "readonly")
            || ((command == "declare" || command == "typeset")
                && Self::declare_applies_persistent_attribute(cmd))
            || (command == "eval" && cmd.assignment_keys().any(|name| name.ends_with('+')))
            || (self
                .shell_state
                .env_vars
                .get("__RUBASH_POSIX_MODE")
                .map(String::as_str)
                == Some("1")
                && is_posix_special_builtin(command))
    }

    /// Whether this command is an attribute builtin whose GNU flow absorbs
    /// from the temporary environment only its NAMED operands (rubash#538).
    pub(in crate::executor) fn attribute_builtin_absorbs_named_tempenv(cmd: &CommandNode) -> bool {
        let Some(command) = cmd.words.first().map(String::as_str) else {
            return false;
        };
        if matches!(command, "export" | "readonly") {
            // `export -f`/`readonly -f` operands name functions, not
            // variables: set_var_attribute is never called for them, so
            // nothing absorbs.
            !cmd.words[1..]
                .iter()
                .take_while(|w| w.starts_with('-') && w.len() > 1)
                .any(|w| w.contains('f'))
        } else {
            (command == "declare" || command == "typeset")
                && Self::declare_applies_persistent_attribute(cmd)
        }
    }

    /// The variable names an attribute builtin's operands name (the set
    /// GNU set_var_attribute absorbs from the temporary environment,
    /// setattr.def:590-614). Nameref-resolved targets resolve through the
    /// same cell validation apply_export_arg performs.
    pub(in crate::executor) fn attribute_builtin_operand_names(
        &self,
        cmd: &CommandNode,
    ) -> std::collections::HashSet<String> {
        let mut keep = std::collections::HashSet::new();
        for word in cmd.words.iter().skip(1) {
            let name = word.split('=').next().unwrap_or(word);
            let name = name.strip_suffix('+').unwrap_or(name);
            let mut chars = name.chars();
            let valid = match chars.next() {
                Some(first) if first == '_' || first.is_ascii_alphabetic() => {
                    chars.all(|ch| ch == '_' || ch.is_ascii_alphanumeric())
                }
                _ => false,
            };
            if !valid {
                continue;
            }
            let resolved = match self.nameref_resolution(name) {
                NamerefResolution::Target(target) => target,
                _ => name.to_string(),
            };
            keep.insert(resolved);
        }
        keep
    }

    // GNU declare.def:1045-1086: a variable found in the temporary environment
    // is converted into a real variable (keeping its value, dropping the
    // tempenv attribute) only when the declare applies the export or readonly
    // attribute — `var=value declare -x var` behaves like `var=value export
    // var`.  Attribute-free forms (`declare -p`, `declare -i`, plain
    // `declare name`) leave the assignment temporary, so it vanishes with the
    // command.
    fn declare_applies_persistent_attribute(cmd: &CommandNode) -> bool {
        cmd.words
            .iter()
            .skip(1)
            .take_while(|word| {
                let word = word.as_str();
                word.starts_with('-') && word.len() > 1 && word != "--"
            })
            .any(|word| word.contains('x') || word.contains('r'))
    }

    pub(crate) fn posix_mode_enabled(&self) -> bool {
        self.shell_state
            .env_vars
            .get("__RUBASH_POSIX_MODE")
            .map(String::as_str)
            == Some("1")
    }

    /// GNU variables.c:6257-6266 sv_strict_posix, invoked from every
    /// funnel that binds, unbinds or restores POSIXLY_CORRECT (the
    /// assignment funnel, the declare-family stores, unset, the
    /// tempenv restore and the function-frame pop): the mode
    /// re-derives from the variable's CURRENT isset-ness — present in
    /// either store (scalar env text or a typed array/assoc cell),
    /// with any value including empty. The variable itself is never
    /// written by the sync (rubash#3661).
    pub(in crate::executor) fn sync_posix_mode_from_variable(&mut self) {
        let isset = self.shell_state.env_vars.contains_key("POSIXLY_CORRECT")
            || self.shell_state.variables.get("POSIXLY_CORRECT").is_some();
        crate::builtins::set::sync_posix_mode_from_variable(&mut self.shell_state.env_vars, isset);
    }

    /// The declare-family entry points (declare/typeset/local/export/
    /// readonly) store their operands through the builtin layer, not
    /// through apply_shell_assignment, so the sv_strict_posix hook
    /// fires here instead: when any operand is a BIND of
    /// POSIXLY_CORRECT (`name=value`, `name+=value`, `name[sub]=value`
    /// or the compound `name=(...)`), re-derive the mode once the
    /// builtin has stored it. Bare-name operands only set attributes
    /// in GNU (no bind_variable, no hook) and do not fire it
    /// (rubash#3661).
    pub(in crate::executor) fn sync_posix_mode_if_assignment_operands(&mut self, words: &[String]) {
        let binds = words.iter().any(|word| {
            let Some((lhs, _)) = word.split_once('=') else {
                return false;
            };
            let lhs = lhs.strip_suffix('+').unwrap_or(lhs);
            lhs.split('[').next().unwrap_or(lhs) == "POSIXLY_CORRECT"
        });
        if binds {
            self.sync_posix_mode_from_variable();
        }
    }

    /// GNU variables.c + execute_cmd.c: a listing builtin (export -p,
    /// declare -p, readonly -p, bare set, compgen -e/-v) iterates the
    /// real variable contexts (all_shell_variables / vapply); a
    /// `name=value cmd` binding lives in the separate temporary_env
    /// table and reaches a listing ONLY when it was pushed into a
    /// context (function call via push_context, eval/source via a
    /// VC_BLTNENV scope) — never for the very command whose prefix
    /// carries it (find_variable still finds it for explicit-name
    /// lookups, variables.c:1980). Rubash's single table flattens the
    /// two, so a listing executed by the carrying command must render
    /// the binding UNDERNEATH the innermost tempenv frame instead:
    /// for each name the innermost active apply frame bound, the
    /// pre-frame snapshot from tempenv_previous when a binding existed
    /// (env text + attrs), or None when the frame created the name
    /// (listings hide it). Names bound by OUTER frames are not in the
    /// innermost slice and render live — exactly the context-pushed
    /// visibility GNU gives them (rubash#1569).
    pub(in crate::executor) fn tempenv_listing_underlay(
        &self,
    ) -> crate::shell::var_table::TempenvListingUnderlay {
        let mut underlay = crate::shell::var_table::TempenvListingUnderlay::new();
        let Some(mark) = self.tempenv_marks.last() else {
            return underlay;
        };
        for name in &self.tempenv_names[*mark..] {
            if underlay.contains_key(name) {
                continue;
            }
            // rubash#1569/#1525: a PIPESTATUS tempvar's pre-frame
            // state is the (shape, vector) snapshot the apply
            // recorded, not the env/typed pair — the cell's value
            // lives in the shape machinery, so rebuild the listing
            // entry from the snapshot in the storage form the table
            // holds for the underlying cell.
            if name == "PIPESTATUS" {
                if let Some(entry) = self.pipestatus_listing_underlay_entry() {
                    underlay.insert(name.clone(), entry);
                    continue;
                }
            }
            let entry = self
                .tempenv_previous
                .get(name)
                .and_then(|(env, typed, attrs)| {
                    (env.is_some() || typed.is_some() || !attrs.is_empty())
                        .then(|| (env.clone(), *attrs))
                });
            underlay.insert(name.clone(), entry);
        }
        underlay
    }

    fn pipestatus_listing_underlay_entry(
        &self,
    ) -> Option<Option<(Option<String>, crate::shell::var_table::VarAttrs)>> {
        use crate::shell::state::PipestatusShape;
        let encoded = self.tempenv_pipestatus_state.as_ref()?;
        let (shape, vector) = crate::shell::state::decode_pipestatus_state(encoded)?;
        let mut attrs = self
            .tempenv_previous
            .get("PIPESTATUS")
            .map(|(_, _, attrs)| *attrs)
            .unwrap_or_default();
        let entry = match shape {
            PipestatusShape::Absent => None,
            PipestatusShape::LiveArray => {
                attrs.array = true;
                attrs.assoc = false;
                let entries: std::collections::BTreeMap<usize, String> = vector
                    .iter()
                    .filter(|(index, _)| *index >= 0)
                    .map(|(index, status)| (*index as usize, status.to_string()))
                    .collect();
                Some((
                    Some(super::arrays::format_indexed_array_storage(entries)),
                    attrs,
                ))
            }
            PipestatusShape::ValuelessArray => {
                attrs.array = true;
                attrs.assoc = false;
                Some((None, attrs))
            }
            PipestatusShape::Valueless => {
                attrs.array = false;
                attrs.assoc = false;
                Some((None, attrs))
            }
            PipestatusShape::Scalar => {
                attrs.array = false;
                attrs.assoc = false;
                let text = vector
                    .iter()
                    .find(|(index, _)| *index == 0)
                    .map(|(_, status)| status.to_string())
                    .unwrap_or_default();
                Some((Some(text), attrs))
            }
        };
        Some(entry)
    }

    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    pub(in crate::executor) fn restore_temporary_assignments(
        &mut self,
        previous: Vec<(
            String,
            Option<String>,
            Option<crate::shell::Variable>,
            Option<VarAttrs>,
        )>,
    ) {
        let popped_frame_depth = self.tempenv_marks.len();
        if let Some(mark) = self.tempenv_marks.pop() {
            self.tempenv_names.truncate(mark);
        }
        // rubash#3071: the bound-value records die with their frame,
        // in lockstep with the mark above.
        self.tempenv_bound_frames.pop();
        let frame_snapshot = self.tempenv_frame_snapshots.pop();
        // GNU variables.c:5760 { "BASH_COMPAT", sv_shcompat }: reinstalling
        // the saved binding re-runs the hook — flags re-derive from the
        // restored value and a restored invalid value re-reports
        // `compatibility value out of range` (verified oracle: temp-prefix
        // and function-local restores both emit). A restore that removed
        // the variable takes the `v == 0` arm (flags off, no diagnostic).
        let touched_bashcompat = previous.iter().any(|(name, ..)| name == "BASH_COMPAT");
        // GNU variables.c:5820/6257-6266 sv_strict_posix: reinstalling
        // (or dropping) a tempenv POSIXLY_CORRECT binding re-derives
        // the mode from the restored isset-ness — a temp prefix flips
        // POSIX on for the command and back off here (rubash#3661).
        let touched_posixly_correct = previous.iter().any(|(name, ..)| name == "POSIXLY_CORRECT");
        // rubash#4444: the pre-command snapshot of the posix-derived
        // options recorded by apply_temporary_assignments for a
        // temp-prefix POSIXLY_CORRECT bind (see there); consumed
        // after the mode re-derivation at the tail of this function.
        let posix_tempenv_options = previous
            .iter()
            .find(|(name, ..)| name == crate::shell::state::POSIX_TEMPENV_OPTIONS_SNAPSHOT_KEY)
            .and_then(|(_, value, _, _)| value.as_deref())
            .and_then(crate::shell::state::decode_posix_derived_options);
        // rubash#1525: this restore consumes the PIPESTATUS (shape,
        // vector) snapshot apply_temporary_assignments recorded, so
        // the promotion mirror of it has served its purpose.
        if previous
            .iter()
            .any(|(name, ..)| name == crate::shell::state::PIPESTATUS_STATE_SNAPSHOT_KEY)
        {
            self.tempenv_pipestatus_state = None;
        }
        // GNU variables.c:2615-2631 make_local_variable (was_tmpvar): a
        // declare/typeset/local operand bound by this command's prefix was
        // promoted to a frame local — its env binding must survive this
        // restore, and it keeps the tempvar's exported attribute.
        let promoted = std::mem::take(&mut self.tempenv_promoted_names);
        let local_nameref = frame_snapshot
            .as_ref()
            .is_some_and(|frame| frame.local_nameref);
        let mut deferred_attrs = Vec::new();
        for (name, mut value, mut typed_value, mut saved_attrs) in previous.into_iter().rev() {
            self.tempenv_previous.remove(&name);
            if self
                .tempenv_global_underlay
                .get(&name)
                .is_some_and(|(owner_depth, ..)| *owner_depth == popped_frame_depth)
            {
                if let Some((_, ov_env, ov_typed, ov_attrs)) =
                    self.tempenv_global_underlay.remove(&name)
                {
                    value = ov_env;
                    typed_value = ov_typed;
                    saved_attrs = Some(ov_attrs);
                }
            }
            // rubash#1525: the PIPESTATUS shape/vector snapshot is
            // not a variable binding — reinstall the pair directly.
            // A promoted PIPESTATUS keeps the tempenv shape: its
            // binding survives as a frame local, and the frame's own
            // snapshot governs the shape when the frame pops.
            // rubash#4444: the posix-derived options snapshot is not
            // a variable binding either — it is applied at the tail,
            // after the mode re-derivation.
            if name == crate::shell::state::POSIX_TEMPENV_OPTIONS_SNAPSHOT_KEY {
                continue;
            }
            if name == crate::shell::state::PIPESTATUS_STATE_SNAPSHOT_KEY {
                if !promoted
                    .iter()
                    .any(|promoted_name| promoted_name == "PIPESTATUS")
                {
                    if let Some((shape, vector)) = value
                        .as_deref()
                        .and_then(crate::shell::state::decode_pipestatus_state)
                    {
                        self.shell_state.pipestatus_shape = shape;
                        self.shell_state.pipestatus = vector;
                    }
                }
                continue;
            }
            // GNU variables.c:4485-4525 push_posix_temp_var: a propagated
            // binding descended into the caller's context — the caller's
            // tempenv restore must not touch it, and it keeps the tempvar's
            // own attributes (v->attributes |= var->attributes).
            if let Some(attrs) = self
                .tempenv_propagated_names
                .iter()
                .find(|(propagated, _)| propagated == &name)
                .map(|(_, attrs)| *attrs)
            {
                deferred_attrs.push((name, attrs));
                continue;
            }
            if frame_snapshot
                .as_ref()
                .is_some_and(|frame| frame.unset_names.contains(&name))
            {
                deferred_attrs.push((
                    name.clone(),
                    capture_var_attrs(&self.shell_state.env_vars, &name),
                ));
                continue;
            }
            if promoted.iter().any(|promoted_name| promoted_name == &name) {
                continue;
            }
            // Bash devel declare.def:1144 applies onref to the frame local.
            // Replaying pre-command lists would undo that for every operand
            // whenever even one prefix name was new. Each unpromoted binding
            // (including a resolved target) has its own saved VarAttrs below.
            if local_nameref && matches!(name.as_str(), EXPORTED_VARS | NAMEREF_VARS) {
                continue;
            }
            if crate::shell::var_table::VarAttrs::default()
                .flag(name.as_str())
                .is_some()
            {
                // A whole serialized attribute list (EXPORTED_VARS /
                // NAMEREF_VARS are tempenv entries themselves): restore the
                // string through VarTable so the structured attribute bits
                // follow it. The process-env sync the generic path does is
                // kept for parity with the pre-VarTable behavior (the
                // __RUBASH_* names ride the process environment to real
                // children).
                let process_value = value.clone();
                self.shell_state.env_vars.restore_attr_string(&name, value);
                if let Some(value) = process_value {
                    set_session_env(&name, value);
                } else {
                    crate::executor::local_helpers::unset_session_env(&name);
                }
                continue;
            }
            if let Some(value) = value {
                self.shell_state
                    .env_vars
                    .insert(name.clone(), value.clone());
                set_session_env(&name, value);
            } else {
                self.shell_state.env_vars.remove(&name);
                crate::executor::local_helpers::unset_session_env(&name);
            }
            // GNU variables.c:5819/5919 sv_path -> phash_flush
            // (rubash#1551): reinstalling the saved PATH binding is a
            // re-bind — locations remembered under the temp value die
            // with the restore (verified oracle: after `PATH=/tmp/pb
            // /usr/bin/true` the hash table is empty).
            if name == "PATH" {
                crate::builtins::hash::flush_command_hash_table(&mut self.shell_state.env_vars);
            }
            self.restore_typed_temporary_value(&name, typed_value);
            // rubash#1692: reinstalling the saved binding re-runs the
            // variable's watcher in GNU (the BASH_COMPAT precedent at
            // the head of this function) — for the locale family that
            // is sv_locale, and a restored invalid value re-warns
            // (`LC_ALL=bad` followed by `LC_ALL=C true` warns again
            // when the tempenv pops; verified oracle).
            self.note_locale_assignment(&name);
            // GNU variables.c pop_scope: the saved variable object — value
            // AND attributes — is reinstalled when the tempenv pops, so an
            // attribute gained mid-command (`a=7 f` where f runs
            // `readonly a`) does not leak onto the restored binding.
            if let Some(attrs) = saved_attrs {
                deferred_attrs.push((name, attrs));
            }
        }
        // The attribute-list env keys (__RUBASH_*_VARS) are tempenv entries
        // themselves whose whole-list restore ran above, so the per-name
        // attribute writes must go last or the list restore clobbers them.
        for (name, attrs) in deferred_attrs {
            set_var_attrs(&mut self.shell_state.env_vars, &name, attrs);
            // Only resync an existing typed cell — creating one for an unset
            // name would materialize `var=<unset>` bindings as `var=`.
            // rubash#2424: DIRSTACK is exempt while its dynamic face owns
            // the name — its env_vars mirror is a lazily materialized
            // projection of the __RUBASH_DIR_STACK carrier, so syncing
            // the cell from the mirror rebuilds it from stale text
            // (the init `()`), stamps the empty cell fresh, and every
            // cell-trusting read (${#DIRSTACK[@]}) reports 0 after any
            // tempenv window. The reinstalled snapshot cell is already
            // the correct pre-window state; the carrier materialization
            // (sync_dirstack_cell) refreshes it on the next named
            // access. While a plain local shadow owns the name the
            // mirror IS the binding's storage and the sync stays.
            if self.shell_state.variables.get(&name).is_some()
                && !(name == "DIRSTACK" && !self.dirstack_shadowed())
            {
                crate::builtins::declare::sync_typed_attributes(
                    &[name],
                    &self.shell_state.env_vars,
                    &mut self.shell_state.variables,
                );
            }
        }
        if !local_nameref {
            for name in promoted {
                self.mark_exported(&name);
            }
        }
        if touched_bashcompat {
            if let Err(diagnostic) = crate::builtins::shopt::sync_compat_flags_from_bash_compat(
                &mut self.shell_state.env_vars,
            ) {
                // GNU sv_shcompat errors never carry a command segment
                // (internal_error, verified oracle: even `read BASH_COMPAT`
                // reports bare `BASH_COMPAT: ...`), so the plain
                // diagnostic_prefix is used, not the assignment one.
                let line = format!("{}{diagnostic}\n", self.diagnostic_prefix());
                self.emit_assignment_diag(line);
            }
        }
        if touched_posixly_correct {
            self.sync_posix_mode_from_variable();
        }
        // rubash#4444: the re-derivation above runs the
        // posix_initialize walk, whose disable side resets the
        // derived options (expand_aliases to the interactive
        // default, shift_verbose off, ...) — but a TEMPORARY bind's
        // episode is transparent in GNU, so write the pre-command
        // snapshot back over the walk. The walk writer keeps
        // $BASHOPTS at its snapshot semantics (rubash#1055) and the
        // sourcepath mirror in step.
        if let Some(values) = posix_tempenv_options {
            for (option, enabled) in crate::shell::state::POSIX_DERIVED_OPTIONS
                .iter()
                .zip(values.iter())
            {
                crate::builtins::shopt::set_option_from_posix_walk(
                    &mut self.shell_state.env_vars,
                    option,
                    *enabled,
                );
            }
        }
    }

    pub(in crate::executor) fn restore_typed_temporary_value(
        &mut self,
        name: &str,
        typed_value: Option<crate::shell::Variable>,
    ) {
        // Temporary assignment words must not outlive the command, even in the
        // typed owner that parameter expansion reads first. Remove then set so
        // a readonly flag gained mid-command cannot block the restore.
        self.shell_state.variables.remove(name);
        if let Some(variable) = typed_value {
            let _ = self.shell_state.variables.set(name.to_string(), variable);
        }
    }

    /// Debug-only systemic check of the typed-cell ↔ mirror invariant
    /// (rubash#616 follow-up): while no unsynced mirror write is pending
    /// (`VarTable::array_cells_dirty`), every structured `IndexedArray` /
    /// `AssociativeArray` cell in `shell_state.variables` must equal the
    /// parse of its rendered mirror projection in `shell_state.env_vars`.
    ///
    /// A mismatch means some mirror write path neither synced the typed
    /// cell nor marked the table dirty — exactly the class of bug the
    /// per-read `debug_assert_eq!` nets in `arrays/executor.rs` catch one
    /// element at a time, here caught systemically after every command. A
    /// dirty table is skipped wholesale: stale cells are legal there by
    /// contract (the mirror is authoritative until the next sync point).
    ///
    /// Cells whose mirror entry is absent are skipped: that is a different
    /// invariant (mirror removal), not the cell==mirror projection check.
    ///
    /// Called at every command boundary in debug builds
    /// (`command_execute.rs`) and directly by
    /// `tests/typed_cell_coherence_fuzz.rs`.
    ///
    /// rubash#1510: the full comparison is Θ(cell size), so running it for
    /// every cell at every command boundary made ANY loop whose body runs
    /// real commands pay Θ(total array elements) per iteration — the
    /// `"${a[@]}"` iteration O(n²). The per-name freshness protocol in
    /// `VarTable` (tracked / stale / mirror epoch) bounds the re-proof:
    /// a cell is skipped while it is *fresh* — proven coherent by an
    /// earlier pass of this very check, or marked synced by a write path
    /// that built cell and mirror together (`note_typed_cell_synced`) —
    /// and no mirror write has touched its name since. Every mirror
    /// write passes a `VarTable` choke point (`insert` / `remove` /
    /// `get_mut` / `entry` / `retain`; there is no `DerefMut`), which
    /// marks a tracked name stale and bumps its epoch, so the class this
    /// net exists to catch — a mirror write that neither synced the cell
    /// nor set the global dirty bit — still lands on a stale (or never
    /// tracked) name and is re-proven in full at the next boundary.
    #[cfg(debug_assertions)]
    pub fn verify_typed_cells(&mut self) {
        self.verify_typed_cells_impl(false);
    }

    /// Full-strength variant for the coherence fuzz: ignores per-name
    /// freshness and does not feed it, so a direct call always re-proves
    /// every structured cell against its mirror parse.
    #[cfg(debug_assertions)]
    pub fn verify_typed_cells_forced(&mut self) {
        self.verify_typed_cells_impl(true);
    }

    #[cfg(debug_assertions)]
    fn verify_typed_cells_impl(&mut self, forced: bool) {
        if self.shell_state.env_vars.array_cells_dirty() {
            return;
        }
        if forced {
            // Full-strength (coherence fuzz): re-prove every structured
            // cell, feed nothing.
            for (name, variable) in self.shell_state.variables.iter() {
                self.typed_cell_coherent(name, variable);
            }
            return;
        }
        // rubash#1956: candidate-driven boundary pass. Iterating the
        // whole variable store here made every command boundary cost
        // Θ(total variables) — a group of N scalar assignments paid
        // Θ(N²) fresh-checks (assign-wrap-8000 in a debug build:
        // 19.1s). The names that can possibly need proof are exactly
        //   stale ∪ cell-candidates:
        // a celled name that is not fresh is either stale (a choked
        // mirror write marked it — every epoch bump is paired with the
        // stale mark) or untracked, and every untracked celled name is
        // in the store's registry (each store mutation that creates a
        // cell registers it; `get_mut` registers conservatively). The
        // per-name treatment below is the old loop's, unchanged:
        // freshness skip, mirror-absent skip, full proof, track.
        let candidates: Vec<String> = self
            .shell_state
            .env_vars
            .stale_names()
            .iter()
            .chain(self.shell_state.variables.cell_candidate_names().iter())
            .cloned()
            .collect::<std::collections::HashSet<String>>()
            .into_iter()
            .collect();
        for name in &candidates {
            let verdict = {
                let Some(variable) = self.shell_state.variables.get(name) else {
                    // The variable is gone; its registry entry is dead.
                    self.shell_state.variables.drop_cell_candidate(name);
                    continue;
                };
                // Freshness skip (rubash#1510): the cell was proven
                // against this exact mirror epoch and no choked mirror
                // write has touched the name since.
                if self.shell_state.env_vars.cell_is_fresh(name) {
                    continue;
                }
                self.typed_cell_coherent(name, variable)
            };
            match verdict {
                // Just proven against the live mirror: register the
                // cell in the freshness protocol so later boundaries
                // skip it until a choked mirror write marks the name
                // stale again.
                Some(true) => self.shell_state.env_vars.track_cell(name),
                Some(false) => {}
                // Not (or no longer) a structured cell, or no mirror
                // behind it: nothing to prove until a cell (re)appears,
                // which re-registers the name.
                None => self.shell_state.variables.drop_cell_candidate(name),
            }
        }
    }

    /// The per-cell proof: `None` when `variable` holds no structured
    /// cell or the name has no mirror (both skip, as the pre-#1956 full
    /// iteration did); otherwise the exact cell↔mirror comparison,
    /// asserted in place, returning the coherence verdict.
    #[cfg(debug_assertions)]
    fn typed_cell_coherent(&self, name: &str, variable: &crate::shell::Variable) -> Option<bool> {
        match &variable.value {
            crate::shell::ShellValue::Scalar(_) => None,
            crate::shell::ShellValue::IndexedArray(cell) => {
                let mirror = self.shell_state.env_vars.get(name)?;
                let parsed = super::arrays::indexed_array_entries_cached(mirror);
                // Both maps are key-ascending, so a length check plus a
                // pairwise zip is an exact map comparison.
                let coherent = cell.len() == parsed.len()
                    && cell.iter().zip(parsed.iter()).all(
                        |((cell_index, cell_value), (parsed_index, parsed_value))| {
                            i64::try_from(*parsed_index)
                                .map(|index| index == *cell_index)
                                .unwrap_or(false)
                                && cell_value == parsed_value
                        },
                    );
                assert!(
                    coherent,
                    "typed indexed cell `{name}` disagrees with its mirror: \
                     cell={cell:?} mirror_parse={parsed:?} mirror={mirror:?}"
                );
                Some(coherent)
            }
            crate::shell::ShellValue::AssociativeArray(cell) => {
                let mirror = self.shell_state.env_vars.get(name)?;
                let parsed = super::assignment_helpers::assoc_entries_cached(mirror);
                let coherent = cell.len() == parsed.len()
                    && parsed
                        .iter()
                        .all(|(key, value)| cell.get(key).is_some_and(|v| v == value));
                assert!(
                    coherent,
                    "typed assoc cell `{name}` disagrees with its mirror: \
                     cell={cell:?} mirror_parse={parsed:?} mirror={mirror:?}"
                );
                Some(coherent)
            }
        }
    }

    /// rubash#1510: record that a write path just (re)built the typed
    /// cell for `name` and its mirror together (the sync helpers and the
    /// render they feed are one construction), so the command-boundary
    /// verifier may trust the pair until the next choked mirror write.
    /// Only an existing structured cell is registered — a refused write
    /// (readonly) drops its cell at the sync site, and a name with no
    /// structured cell keeps the mirror as its only truth. No-op in
    /// release builds: the verifier it feeds is debug-only.
    pub(in crate::executor) fn note_typed_cell_synced(&mut self, name: &str) {
        #[cfg(debug_assertions)]
        {
            if matches!(
                self.shell_state
                    .variables
                    .get(name)
                    .map(|variable| &variable.value),
                Some(crate::shell::ShellValue::IndexedArray(_))
                    | Some(crate::shell::ShellValue::AssociativeArray(_))
            ) {
                self.shell_state.env_vars.track_cell(name);
            }
        }
        #[cfg(not(debug_assertions))]
        let _ = name;
    }
}
