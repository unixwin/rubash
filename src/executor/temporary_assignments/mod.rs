mod assoc_in_place;
mod entry;
mod helpers;
mod shell_assignment;
mod shell_assignment_helpers;

use super::*;
use crate::executor::builtin_diag::Diag;
use crate::executor::markers::STORAGE_WORD_PREFIX;

impl Executor {
    #[allow(clippy::type_complexity)]
    pub(in crate::executor) fn apply_temporary_assignments(
        &mut self,
        assignments: &[(String, String)],
        raw_rhs: Option<&[String]>,
        words: &[String],
    ) -> (
        Vec<(
            String,
            Option<String>,
            Option<crate::shell::Variable>,
            Option<VarAttrs>,
        )>,
        bool,
    ) {
        // TODO(execute_cmd.c/variables.c): Bash applies assignment words with
        // different persistence rules for special builtins, functions, POSIX
        // mode, and external command environments. For upstream builtins tests,
        // make prefix assignments visible while the command runs, then restore
        // the previous shell variable values (both the legacy env_vars value
        // and the typed shell_state.variables owner, so parameter expansion
        // does not keep seeing a leaked temporary value).
        // variables.c:6168-6177 sv_histtimefmt: a temporary (prefix)
        // bind of HISTTIMEFORMAT is still a bind — GNU arms
        // history_comment_char while the variable exists and never
        // disarms it, so the arming must latch NOW, before
        // restore_temporary_assignments removes the variable and the
        // per-command boundary in execute_command can no longer see
        // that it ever existed (rubash#3535).
        if assignments
            .iter()
            .any(|(name, _)| assignment_name_and_append(name).0 == "HISTTIMEFORMAT")
        {
            self.shell_state.history_comment_char_armed = true;
        }
        self.tempenv_marks.push(self.tempenv_names.len());
        self.tempenv_frame_snapshots.push(TempenvFrameSnapshot {
            scope_depth: self.shell_state.local_var_scopes.len(),
            saved: HashMap::new(),
            unset_names: HashSet::new(),
        });
        // rubash#3071: the bound-value frame for this apply, popped by
        // restore_temporary_assignments in lockstep with the mark. The
        // word list is cloned only when the command carries assignments
        // at all — the empty-assignments apply (every plain command)
        // records an empty identity that no env composition can match
        // (a composing command always has a command word).
        self.tempenv_bound_frames.push(TempenvBoundFrame {
            words: if assignments.is_empty() {
                Vec::new()
            } else {
                words.to_vec()
            },
            records: Vec::new(),
        });
        // rubash#2720: while the bind loop below runs, the dynamic
        // assignment hooks stand down (see the field's doc) — a tempenv
        // bind is a fresh plain cell, never a bind of the global dynamic
        // cell. Saved/restored so a nested apply keeps the outer state.
        let saved_applying_temporary = self.applying_temporary_assignments;
        self.applying_temporary_assignments = true;
        // A promoted tempenv local survives the command-end restore, so any
        // names left promoted by a command whose restore was deferred
        // (keep_temporary_assignments) must not skip a later mark's restore.
        self.tempenv_promoted_names.clear();
        let mut previous = Vec::new();
        if !assignments.is_empty() {
            // The EXPORTED/NAMEREF whole-list snapshots cost O(marked
            // names) to render and again to restore, per command. The
            // apply loop below can only change list membership in two
            // ways, both visible before the loop runs: mark_exported on
            // a target that has neither an env value nor a typed cell
            // (its per-name entry restores with value/typed both None,
            // which skips the per-name attribute restore, so only the
            // list replay clears the bit), and the nameref paths (the
            // unresolved-cell fallback unmarks NAMEREF; a resolved
            // target is a different name whose state the base check
            // cannot see). Every other target's membership bit is
            // covered by its per-name entry's saved VarAttrs, whose
            // restore rewrites the serialized lists from the flags.
            // When no assignment can change membership, skip the
            // snapshots entirely (rubash#1120: `IFS= read` in a loop
            // paid both renders and both restores per record).
            let lists_may_change = assignments.iter().any(|(name, _)| {
                let (base_name, _) = assignment_name_and_append(name);
                is_marked_var(&self.shell_state.env_vars, NAMEREF_VARS, base_name)
                    || (self.shell_state.env_vars.get(base_name).is_none()
                        && self.shell_state.variables.get(base_name).is_none())
            });
            if lists_may_change {
                // Materialize the write-behind marker lists: restore
                // replays the string, so the snapshot must reflect
                // current flags, not a stale serialized copy.
                let exported = self.shell_state.env_vars.snapshot_attr_list(EXPORTED_VARS);
                let nameref = self.shell_state.env_vars.snapshot_attr_list(NAMEREF_VARS);
                previous.push((
                    EXPORTED_VARS.to_string(),
                    exported,
                    self.shell_state.variables.get(EXPORTED_VARS).cloned(),
                    None,
                ));
                previous.push((
                    NAMEREF_VARS.to_string(),
                    nameref,
                    self.shell_state.variables.get(NAMEREF_VARS).cloned(),
                    None,
                ));
            }
        }
        // GNU findcmd.c:356-365: a PATH in the temporary command environment
        // (PATH=foo cmd) bypasses the hash table entirely. Rubash's lookup
        // cache keys on a PATH fingerprint, which already prevents temp-PATH
        // results from polluting the normal cache, but GNU also skips the
        // hash read so a stale remembered path is never returned for a
        // temp-PATH command. Tag the temp-PATH state here so find_user_command
        // can bypass the cache; the tag is cleared in restore.
        let has_temp_path = assignments.iter().any(|(name, _)| {
            let base = name.split('[').next().unwrap_or(name);
            base == "PATH"
        });
        if has_temp_path {
            previous.push((
                "__RUBASH_TEMP_PATH".to_string(),
                self.shell_state.env_vars.get("__RUBASH_TEMP_PATH").cloned(),
                self.shell_state
                    .variables
                    .get("__RUBASH_TEMP_PATH")
                    .cloned(),
                None,
            ));
            self.shell_state
                .env_vars
                .insert("__RUBASH_TEMP_PATH".to_string(), "1".to_string());
        }
        // rubash#1525: a tempenv PIPESTATUS bind replaces the cell
        // (scalar or compound) and the shape note follows the bind,
        // but the restore below only reinstalls the saved cell — the
        // shape (and the status vector an absorbed write may have
        // rewritten) stayed whatever the tempenv bind left behind,
        // so a scalar tempenv froze every later write behind a ghost
        // cell. GNU keeps shape and value in the one SHELL_VAR the
        // tempenv push/pop reinstalls whole (variables.c
        // push_temp_var / pop_var_context), so snapshot the pair
        // into the previous-list alongside the cell and mirror it
        // for the declare promotion path.
        if assignments
            .iter()
            .any(|(name, _)| assignment_name_and_append(name).0 == "PIPESTATUS")
        {
            let encoded = crate::shell::state::encode_pipestatus_state(
                self.shell_state.pipestatus_shape,
                &self.shell_state.pipestatus,
            );
            self.tempenv_pipestatus_state = Some(encoded.clone());
            previous.push((
                crate::shell::state::PIPESTATUS_STATE_SNAPSHOT_KEY.to_string(),
                Some(encoded),
                None,
                None,
            ));
        }
        // GNU's temporary environment reinstalls the saved state
        // whole when the command finishes: a temp-prefix
        // POSIXLY_CORRECT bind flips posix mode (and its derived
        // options) for the command's duration only. Oracle 5.3.20
        // probes (rubash#4444): after `POSIXLY_CORRECT=y cmd` the
        // five posix_vars options hold their PRE-command values —
        // an explicit `shopt -s expand_aliases` survives the round
        // trip, a change the command itself made to one of the five
        // is overwritten, and unrelated shopt changes persist. The
        // plain bind/unbind funnels (direct assignment, unset,
        // local, `set -o posix`) keep the posix_initialize walk
        // semantics — oracle clobbers there too — so only this
        // tempenv funnel snapshots: restore re-derives the mode
        // from the reinstalled binding, then writes this snapshot
        // back over the walk's effects.
        if assignments
            .iter()
            .any(|(name, _)| assignment_name_and_append(name).0 == "POSIXLY_CORRECT")
        {
            let values = crate::shell::state::POSIX_DERIVED_OPTIONS.map(|option| {
                crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, option)
            });
            previous.push((
                crate::shell::state::POSIX_TEMPENV_OPTIONS_SNAPSHOT_KEY.to_string(),
                Some(crate::shell::state::encode_posix_derived_options(&values)),
                None,
                None,
            ));
        }
        let raws_aligned = raw_rhs.is_some_and(|raws| raws.len() == assignments.len());
        let mut assignments_failed = false;
        for (index, (name, value)) in assignments.iter().enumerate() {
            let raw = raws_aligned
                .then(|| raw_rhs.and_then(|raws| raws.get(index)))
                .flatten()
                .map(String::as_str);
            let expanded_value = self.expand_assignment_value_with_raw(name, value, raw);
            // GNU subst.c:13219 expand_word_list_internal ->
            // shell_expand_word_list (subst.c:13092-13106): a `$((...))`
            // evalerror inside the assignment prefix's own expansion jumps
            // DISCARD mid-expansion — the command never runs and the rest of
            // the command list is abandoned (rubash#1226: `x=$((1/0)) echo
            // hi` prints only the diagnostic). Consume the flag the failing
            // expansion left armed, mark the apply failed, and arm the
            // reader-level abort; the dispatch sites below translate
            // assignments_failed+pending into the skip-and-abandon Err.
            if self.shell_state.arithmetic_expansion_error.replace(false) {
                self.shell_state.arithmetic_fatal_error.set(false);
                self.shell_state.arithmetic_nonfatal_error.set(false);
                self.exit_code = 1;
                // rubash#439: expansion error, not a failed command — no ERR
                // trap may fire for a command that never ran.
                self.command_expansion_failed.set(true);
                // rubash#1518: prefix-assignment evalerror is the same
                // pure-DISCARD class — no errexit promotion.
                self.evalerror_arith_pending.set(true);
                self.raise_evalerror_abort();
                assignments_failed = true;
                break;
            }
            if self.xtrace_enabled() {
                self.assignment_expansion_memo
                    .borrow_mut()
                    .insert((name.clone(), value.clone()), expanded_value.clone());
            }
            let (base_name, _) = assignment_name_and_append(name);
            let saved_env = self.shell_state.env_vars.get(base_name).cloned();
            let saved_typed = self.shell_state.variables.get(base_name).cloned();
            let saved_attrs = capture_var_attrs(&self.shell_state.env_vars, base_name);
            self.tempenv_previous.insert(
                base_name.to_string(),
                (saved_env.clone(), saved_typed.clone(), saved_attrs),
            );
            if let Some(frame) = self.tempenv_frame_snapshots.last_mut() {
                frame.saved.entry(base_name.to_string()).or_insert((
                    saved_env.clone(),
                    saved_typed.clone(),
                    saved_attrs,
                ));
            }
            if self.visible_local_scope_index(base_name).is_none()
                && !self.tempenv_global_underlay.contains_key(base_name)
            {
                self.tempenv_global_underlay.insert(
                    base_name.to_string(),
                    (
                        self.tempenv_marks.len(),
                        saved_env.clone(),
                        saved_typed.clone(),
                        saved_attrs,
                    ),
                );
            }
            previous.push((
                base_name.to_string(),
                saved_env,
                saved_typed,
                Some(saved_attrs),
            ));
            // GNU variables.c bind_variable (ASS_NAMEREF path): a temporary
            // assignment to a nameref writes the referenced variable, so the
            // restore must also capture the target's previous value or the
            // referenced variable keeps the temporary value after the command.
            let resolved_target: Option<String> = match self.nameref_resolution(base_name) {
                NamerefResolution::Target(ref target) if *target != *base_name => {
                    Some(target.clone())
                }
                _ => None,
            };
            if let Some(ref target) = resolved_target {
                previous.push((
                    target.clone(),
                    self.shell_state.env_vars.get(target).cloned(),
                    self.shell_state.variables.get(target).cloned(),
                    Some(capture_var_attrs(&self.shell_state.env_vars, target)),
                ));
            }
            // GNU variables.c:3589 assign_in_env: an ASSIGN_DISALLOWED
            // target (att_noassign carrier, resolved through namerefs)
            // makes assign_in_env return 0 — the binding never enters
            // the temporary environment at all: no store, no export,
            // and the command still runs with its own status
            // (rubash#2369). The previous-value snapshots above stay
            // (restoring them is a no-op).
            if self.assignment_target_is_noassign(resolved_target.as_deref().unwrap_or(base_name)) {
                continue;
            }
            // GNU variables.c:3564-3578 assign_in_env: when the name does not
            // resolve (find_variable NULL — e.g. a nameref with an empty or
            // invalid cell), the tempenv binding falls back to the literal
            // name as a plain exported variable; the nameref attribute does
            // not apply inside the temporary environment
            // (nameref11.sub: `declare -n r; r=/ f` shows `declare -x r="/"`
            // inside f and restores the empty nameref afterwards). A readonly
            // original still rejects the binding via ASSIGN_DISALLOWED.
            if resolved_target.is_none()
                && is_marked_var(&self.shell_state.env_vars, NAMEREF_VARS, base_name)
            {
                if is_marked_var(&self.shell_state.env_vars, READONLY_VARS, base_name) {
                    let line = format!(
                        "{}{base_name}: readonly variable\n",
                        self.assignment_readonly_prefix()
                    );
                    self.emit_assignment_diag(line);
                    assignments_failed = true;
                    continue;
                }
                self.shell_state
                    .env_vars
                    .insert(base_name.to_string(), expanded_value.clone());
                let _ = self.shell_state.variables.set(
                    base_name.to_string(),
                    crate::shell::Variable::scalar(expanded_value.clone()),
                );
                unmark_env_name(&mut self.shell_state.env_vars, NAMEREF_VARS, base_name);
                self.tempenv_names.push(base_name.to_string());
                self.mark_exported(base_name);
                self.record_tempenv_bound(name, value, base_name, expanded_value.clone());
                continue;
            }
            // GNU variables.c assign_in_env: a compound `name=(...)` or
            // `name+=(...)` word in a command's temporary environment binds
            // the literal list text as a scalar — the element words are not
            // re-parsed and pathname expansion never runs on them, so
            // `a=(zzz-*) declare -p a` prints `declare -x a="(zzz-nomatch-*)"`
            // even under failglob (niubash #121). Route it through the same
            // exported-scalar binding the nameref fallback above uses.
            if let Some(compound) = expanded_value.strip_prefix(COMPOUND_ASSIGNMENT_MARKER) {
                if is_marked_var(&self.shell_state.env_vars, READONLY_VARS, base_name) {
                    let line = format!(
                        "{}{base_name}: readonly variable\n",
                        self.assignment_readonly_prefix()
                    );
                    self.emit_assignment_diag(line);
                    assignments_failed = true;
                    continue;
                }
                // rubash#1620: an APPEND compound word (`a+=(9) cmd`)
                // prepends the old cell's scalar view to the literal
                // list text (GNU variables.c assign_in_env via
                // make_variable_value with ASS_APPEND: element 0 for an
                // indexed array, empty for an assoc array, the value
                // itself for a scalar) — the same view the #1556 array
                // shadow branch below computes for plain appends. The
                // non-append form keeps binding the list text alone.
                let (_, append) = assignment_name_and_append(name);
                let window_value = if append {
                    let target = resolved_target.as_deref().unwrap_or(base_name).to_string();
                    format!("{}{}", self.tempenv_scalar_view(&target), compound)
                } else {
                    compound.to_string()
                };
                self.shell_state
                    .env_vars
                    .insert(base_name.to_string(), window_value.clone());
                let _ = self.shell_state.variables.set(
                    base_name.to_string(),
                    crate::shell::Variable::scalar(window_value.clone()),
                );
                // rubash#1525: the compound tempenv binds as a
                // literal scalar tempvar, PIPESTATUS included.
                if base_name == "PIPESTATUS" {
                    self.shell_state.pipestatus_shape =
                        crate::shell::state::PipestatusShape::Scalar;
                }
                self.tempenv_names.push(base_name.to_string());
                // rubash#1556: the tempvar is a FRESH variable in GNU
                // (variables.c assign_in_env -> make_new_variable
                // carries only att_exported|att_tempvar). The outer
                // cell's marks (array/assoc/integer/nameref) must not
                // leak into the window, or declare -p and the
                // subscript readers keep rendering the shadow as the
                // outer array. The VarAttrs saved in `previous`
                // restore them after the command.
                set_var_attrs(
                    &mut self.shell_state.env_vars,
                    base_name,
                    VarAttrs {
                        exported: true,
                        ..VarAttrs::default()
                    },
                );
                self.record_tempenv_bound(name, value, base_name, window_value);
                continue;
            }
            // rubash#1525: a tempenv PIPESTATUS bind is a fresh
            // scalar tempvar in GNU (variables.c assign_in_env
            // creates the binding in the temporary_env table,
            // shadowing any array cell whole), so bind the scalar
            // directly instead of routing through the permanent
            // bind's element-0-on-array rule. The previous entry
            // saved above reinstalls the shadowed cell at restore,
            // and the (shape, vector) snapshot restores the note.
            if base_name == "PIPESTATUS" && name == "PIPESTATUS" && resolved_target.is_none() {
                if is_marked_var(&self.shell_state.env_vars, READONLY_VARS, base_name) {
                    let line = format!(
                        "{}{base_name}: readonly variable\n",
                        self.assignment_readonly_prefix()
                    );
                    self.emit_assignment_diag(line);
                    assignments_failed = true;
                    continue;
                }
                self.shell_state
                    .env_vars
                    .insert(base_name.to_string(), expanded_value.clone());
                let _ = self.shell_state.variables.set(
                    base_name.to_string(),
                    crate::shell::Variable::scalar(expanded_value.clone()),
                );
                self.shell_state.pipestatus_shape = crate::shell::state::PipestatusShape::Scalar;
                self.tempenv_names.push(base_name.to_string());
                self.mark_exported(base_name);
                self.record_tempenv_bound(name, value, base_name, expanded_value.clone());
                continue;
            }
            // rubash#1556: GNU variables.c:3536 assign_in_env creates
            // EVERY tempenv binding as a fresh scalar in the separate
            // temporary_env table (make_new_variable + var_setvalue,
            // att_exported|att_tempvar only) — the outer cell is never
            // written. The permanent bind below instead writes a plain
            // scalar value into element 0 of an array cell in place,
            // so window reads (declare -p, ${a[1]}, ${a[@]}, ${!a[@]})
            // see a mutated array instead of the shadow scalar. When
            // the effective target's cell is an array, swap in the
            // tempvar shadow directly: scalar typed cell + mirror
            // text + fresh exported-only attrs; the `previous`
            // snapshot reinstalls cell, mirror and attrs at restore.
            // Append computes against the old cell's scalar view
            // (make_variable_value with ASS_APPEND: element 0 for an
            // indexed array, empty for an assoc array). The dynamic
            // stack arrays keep the permanent-bind path: they have no
            // ordinary cell to shadow.
            {
                let (_, append) = assignment_name_and_append(name);
                let target = resolved_target
                    .clone()
                    .unwrap_or_else(|| base_name.to_string());
                if target != "PIPESTATUS"
                    && !matches!(
                        target.as_str(),
                        "FUNCNAME"
                            | "BASH_ARGV"
                            | "BASH_ARGC"
                            | "BASH_LINENO"
                            | "BASH_SOURCE"
                            | "GROUPS"
                            | "DIRSTACK"
                    )
                    && self.tempenv_target_is_array(&target)
                {
                    if is_marked_var(&self.shell_state.env_vars, READONLY_VARS, &target) {
                        // GNU err_readonly for a tempenv bind carries
                        // no command-name segment (the permanent-bind
                        // path's plain form), even when the command
                        // word is a declaration builtin.
                        let line = format!("{}{target}: readonly variable\n", self.error_prefix());
                        self.emit_assignment_diag(line);
                        assignments_failed = true;
                        continue;
                    }
                    let window_value = if append {
                        format!("{}{}", self.tempenv_scalar_view(&target), expanded_value)
                    } else {
                        expanded_value.clone()
                    };
                    self.shell_state
                        .env_vars
                        .insert(target.clone(), window_value.clone());
                    let _ = self.shell_state.variables.set(
                        target.clone(),
                        crate::shell::Variable::scalar(window_value.clone()),
                    );
                    set_var_attrs(
                        &mut self.shell_state.env_vars,
                        &target,
                        VarAttrs {
                            exported: true,
                            ..VarAttrs::default()
                        },
                    );
                    self.tempenv_names.push(target.clone());
                    self.record_tempenv_bound(name, value, &target, window_value);
                    continue;
                }
            }
            // rubash#1567: GNU variables.c:3536 assign_in_env creates
            // EVERY tempenv binding as a fresh scalar in the separate
            // temporary_env table (make_new_variable + var_setvalue,
            // attributes att_exported|att_tempvar only) — the found
            // variable's attribute semantics apply ONLY to an append's
            // value computation (make_variable_value with ASS_APPEND
            // against the found var). The fallthrough below instead
            // routes an attributed scalar target (declare -i/-l/-u)
            // through the permanent bind, which evaluates/converts the
            // window value in place and leaks the attribute marks into
            // window reads (`declare -i s=5; s=007 declare -p s` printed
            // `declare -ix s="7"`; GNU prints `declare -x s="007"`).
            // Shadow such targets exactly like the array branch above:
            // verbatim scalar + fresh exported-only attrs for a plain
            // word; for an append, run the permanent bind (its
            // attribute evaluation IS the GNU append computation, and
            // the name-keyed hooks — sv_locale mirrors, dynamic
            // seeding — stay on their funnel) and then reset the marks
            // to the tempvar shape. Name-keyed dynamic variables keep
            // the permanent funnel entirely: their hooks ARE the
            // assignment semantics (compare bind_marks_free_scalar's
            // exclusion list in apply_shell_assignment_inner).
            {
                let (_, append) = assignment_name_and_append(name);
                let target = resolved_target
                    .clone()
                    .unwrap_or_else(|| base_name.to_string());
                let target_attrs = capture_var_attrs(&self.shell_state.env_vars, &target);
                if !name.contains('[')
                    && !target.contains('[')
                    && !matches!(
                        target.as_str(),
                        "OPTIND"
                            | "IGNOREEOF"
                            | "ignoreeof"
                            | "SECONDS"
                            | "RANDOM"
                            | "SRANDOM"
                            | "BASHPID"
                            | "BASH_SUBSHELL"
                            | "FUNCNAME"
                            | "LINENO"
                            | "BASH_COMMAND"
                            | "BASH_ARGC"
                            | "BASH_ARGV"
                            | "BASH_LINENO"
                            | "BASH_SOURCE"
                            | "PIPESTATUS"
                    )
                    && !target_attrs.array
                    && !target_attrs.assoc
                    && (target_attrs.integer
                        || target_attrs.uppercase
                        || target_attrs.lowercase
                        || target_attrs.trace
                        || target_attrs.declared_unset)
                {
                    if is_marked_var(&self.shell_state.env_vars, READONLY_VARS, &target) {
                        // GNU err_readonly for a tempenv bind carries
                        // no command-name segment (the permanent-bind
                        // path's plain form), same ruling as the array
                        // branch above.
                        let line = format!("{}{target}: readonly variable\n", self.error_prefix());
                        self.emit_assignment_diag(line);
                        assignments_failed = true;
                        continue;
                    }
                    if append {
                        // The permanent bind computes the append
                        // against the found variable's attributes
                        // (make_variable_value ASS_APPEND) and fires
                        // every name-keyed hook; only the attribute
                        // marks it leaves on the cell are the leak, so
                        // reset them to the fresh tempvar shape.
                        if !self.apply_shell_assignment(name, expanded_value, None) {
                            assignments_failed = true;
                        } else {
                            set_var_attrs(
                                &mut self.shell_state.env_vars,
                                &target,
                                VarAttrs {
                                    exported: true,
                                    ..VarAttrs::default()
                                },
                            );
                        }
                        self.tempenv_names.push(target.clone());
                        self.mark_exported(&target);
                        continue;
                    }
                    self.shell_state
                        .env_vars
                        .insert(target.clone(), expanded_value.clone());
                    let _ = self.shell_state.variables.set(
                        target.clone(),
                        crate::shell::Variable::scalar(expanded_value.clone()),
                    );
                    set_var_attrs(
                        &mut self.shell_state.env_vars,
                        &target,
                        VarAttrs {
                            exported: true,
                            ..VarAttrs::default()
                        },
                    );
                    // The permanent funnel's tail mirrors gate names
                    // to the process environment (the #1531 sv_locale
                    // family reads its categories from there); keep
                    // the same mirror for the shadow so an attributed
                    // locale name still drives the window's locale.
                    // Restore re-syncs the previous process value.
                    sync_shell_assignment_session_env(
                        &self.shell_state.env_vars,
                        &target,
                        &expanded_value,
                    );
                    // rubash#1692: the shadow store is a bind too.
                    self.note_locale_assignment(&target);
                    self.tempenv_names.push(target.clone());
                    self.record_tempenv_bound(name, value, &target, expanded_value.clone());
                    continue;
                }
            }
            // rubash#2424: a scalar tempenv bind of DIRSTACK takes the
            // same tempvar shadow as any other name. GNU assign_in_env
            // (variables.c:3536) creates the binding in temporary_env and
            // never calls bind_variable, so assign_dirstack never runs:
            // the directory stack is untouched for the window, every
            // read sees the scalar shadow, and the snapshot restore
            // reinstalls the dynamic face whole. The permanent-bind
            // funnel below instead routes through the #2408 setter
            // intercept, which makes the bind a silent no-op and leaves
            // the dynamic face visible in the window. (Compound words
            // took the literal-scalar splice branch above; this block
            // is the scalar/append remainder.)
            {
                let (_, append) = assignment_name_and_append(name);
                let target = resolved_target
                    .clone()
                    .unwrap_or_else(|| base_name.to_string());
                if target == "DIRSTACK" && !name.contains('[') {
                    if is_marked_var(&self.shell_state.env_vars, READONLY_VARS, "DIRSTACK") {
                        let line = format!("{}{target}: readonly variable\n", self.error_prefix());
                        self.emit_assignment_diag(line);
                        assignments_failed = true;
                        continue;
                    }
                    let window_value = if append {
                        format!("{}{}", self.tempenv_scalar_view("DIRSTACK"), expanded_value)
                    } else {
                        expanded_value.clone()
                    };
                    self.shell_state
                        .env_vars
                        .insert(target.clone(), window_value.clone());
                    let _ = self.shell_state.variables.set(
                        target.clone(),
                        crate::shell::Variable::scalar(window_value.clone()),
                    );
                    set_var_attrs(
                        &mut self.shell_state.env_vars,
                        &target,
                        VarAttrs {
                            exported: true,
                            ..VarAttrs::default()
                        },
                    );
                    self.tempenv_names.push(target.clone());
                    self.record_tempenv_bound(name, value, &target, window_value);
                    continue;
                }
            }
            // GNU variables.c bind_variable (ASS_MKLOCAL tempenv path): a
            // failed bind (readonly violation via ASSIGN_DISALLOWED, expansion
            // error) reports and keeps going through the REST of the operand
            // list here; the caller decides posix fatality (execute_cmd.c
            // jump_to_top_level on bash_variable_assignment_error).
            let bind_ok = self.apply_shell_assignment(name, expanded_value.clone(), None);
            if !bind_ok {
                assignments_failed = true;
            }
            // GNU variables.c bind_variable (ASS_NAMEREF tempenv path): the
            // temporary assignment lands on the referenced variable and it is
            // that variable which is exported for the command, never the
            // nameref itself (nameref14.sub: `ref=xxx typeset -p ref var`
            // prints `declare -x var` while ref stays unexported).
            let export_target = resolved_target
                .clone()
                .unwrap_or_else(|| base_name.to_string());
            self.tempenv_names.push(export_target.clone());
            self.mark_exported(&export_target);
            // rubash#3071: record what the bind left in the mirror for
            // a plain-name target — read back rather than trusting the
            // expanded text, since the permanent funnel may have
            // evaluated it on the way in (integer cells, dynamic
            // names). Element binds (either side carries `[`) keep the
            // composition's existing path: their env face is the whole
            // cell, not this element value.
            if bind_ok && !name.contains('[') && !export_target.contains('[') {
                let bound = self
                    .shell_state
                    .env_vars
                    .get(&export_target)
                    .cloned()
                    .unwrap_or(expanded_value);
                self.record_tempenv_bound(name, value, &export_target, bound);
            }
        }
        self.applying_temporary_assignments = saved_applying_temporary;
        (previous, assignments_failed)
    }
}
