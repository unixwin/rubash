use super::*;
use crate::executor::local_helpers::shell_assignment_needs_session_env;
use crate::executor::markers::{DATA_DOLLAR, DATA_DOLLAR_STR};

impl Executor {
    pub(in crate::executor) fn save_local_names(&mut self, args: &[String]) {
        let mut names = Vec::new();
        // Typed values are captured alongside the legacy local scope below.
        for arg in args {
            if arg == "--" {
                continue;
            }
            if (arg.starts_with('-') || arg.starts_with('+')) && arg != "-" && arg != "+" {
                continue;
            }
            let Some(name) = local_assignment_name(arg) else {
                continue;
            };
            names.push(name.to_string());
        }

        let Some(scope) = self.shell_state.local_var_scopes.last_mut() else {
            return;
        };
        let Some(attr_scope_index) = self.shell_state.local_attr_scopes.len().checked_sub(1) else {
            return;
        };
        let Some(typed_scope) = self.shell_state.local_typed_scopes.last_mut() else {
            return;
        };
        for name in names {
            if scope.contains_key(&name) {
                continue;
            }
            scope.insert(name.clone(), self.shell_state.env_vars.get(&name).cloned());
            let attrs = capture_var_attrs(&self.shell_state.env_vars, &name);
            self.shell_state.local_attr_scopes[attr_scope_index].insert(name.clone(), attrs);
            typed_scope.insert(name.clone(), self.shell_state.variables.get(&name).cloned());
            // getopts' intra-word scan position is frame state in GNU Bash:
            // declaring OPTIND local resets the scan for this frame, and the
            // caller's position comes back when the frame's locals restore
            // (getopts8.sub: x,y,a,b,c,z, not an x,y,c cycle).
            if name == "OPTIND" && !scope.contains_key("__RUBASH_GETOPTS_OFFSET") {
                scope.insert(
                    "__RUBASH_GETOPTS_OFFSET".to_string(),
                    self.shell_state
                        .env_vars
                        .get("__RUBASH_GETOPTS_OFFSET")
                        .cloned(),
                );
                self.shell_state.env_vars.remove("__RUBASH_GETOPTS_OFFSET");
            }
            // rubash#1525: the PIPESTATUS shape note and status
            // vector are frame state in the same sense — GNU's
            // pop_var_context reinstalls the saved SHELL_VAR whole,
            // shape included (see PIPESTATUS_STATE_SNAPSHOT_KEY).
            if name == "PIPESTATUS"
                && !scope.contains_key(crate::shell::state::PIPESTATUS_STATE_SNAPSHOT_KEY)
            {
                scope.insert(
                    crate::shell::state::PIPESTATUS_STATE_SNAPSHOT_KEY.to_string(),
                    Some(crate::shell::state::encode_pipestatus_state(
                        self.shell_state.pipestatus_shape,
                        &self.shell_state.pipestatus,
                    )),
                );
            }
        }
    }

    /// GNU make_local_variable bookkeeping for one name: snapshot the env
    /// value, attribute set, and typed slot into the current frame so the
    /// frame restore returns them to the caller. No-op outside a function or
    /// when the name is already local at this frame.
    pub(in crate::executor) fn save_frame_local_name(&mut self, name: &str) {
        if self
            .shell_state
            .local_var_scopes
            .last()
            .is_none_or(|scope| scope.contains_key(name))
        {
            return;
        }
        let env_value = self.shell_state.env_vars.get(name).cloned();
        let attrs = capture_var_attrs(&self.shell_state.env_vars, name);
        let typed = self.shell_state.variables.get(name).cloned();
        if let Some(scope) = self.shell_state.local_var_scopes.last_mut() {
            scope.insert(name.to_string(), env_value);
        }
        if let Some(attr_scope) = self.shell_state.local_attr_scopes.last_mut() {
            attr_scope.insert(name.to_string(), attrs);
        }
        if let Some(typed_scope) = self.shell_state.local_typed_scopes.last_mut() {
            typed_scope.insert(name.to_string(), typed);
        }
        if name == "OPTIND" {
            if let Some(scope) = self.shell_state.local_var_scopes.last_mut() {
                if !scope.contains_key("__RUBASH_GETOPTS_OFFSET") {
                    let saved = self
                        .shell_state
                        .env_vars
                        .get("__RUBASH_GETOPTS_OFFSET")
                        .cloned();
                    scope.insert("__RUBASH_GETOPTS_OFFSET".to_string(), saved);
                }
            }
            self.shell_state.env_vars.remove("__RUBASH_GETOPTS_OFFSET");
        }
        // rubash#1525: PIPESTATUS shape/vector frame snapshot, as
        // in save_local_names.
        if name == "PIPESTATUS" {
            if let Some(scope) = self.shell_state.local_var_scopes.last_mut() {
                if !scope.contains_key(crate::shell::state::PIPESTATUS_STATE_SNAPSHOT_KEY) {
                    let encoded = crate::shell::state::encode_pipestatus_state(
                        self.shell_state.pipestatus_shape,
                        &self.shell_state.pipestatus,
                    );
                    scope.insert(
                        crate::shell::state::PIPESTATUS_STATE_SNAPSHOT_KEY.to_string(),
                        Some(encoded),
                    );
                }
            }
        }
    }

    pub(in crate::executor) fn save_assignment_local_names(
        &mut self,
        assignments: &[(String, String)],
    ) {
        let names = assignments
            .iter()
            .map(|(name, _)| assignment_name_and_append(name).0.to_string())
            .collect::<Vec<_>>();

        let Some(scope) = self.shell_state.local_var_scopes.last_mut() else {
            return;
        };
        let Some(attr_scope_index) = self.shell_state.local_attr_scopes.len().checked_sub(1) else {
            return;
        };
        let Some(typed_scope) = self.shell_state.local_typed_scopes.last_mut() else {
            return;
        };
        for name in names {
            if scope.contains_key(&name) {
                continue;
            }
            scope.insert(name.clone(), self.shell_state.env_vars.get(&name).cloned());
            let attrs = capture_var_attrs(&self.shell_state.env_vars, &name);
            self.shell_state.local_attr_scopes[attr_scope_index].insert(name.clone(), attrs);
            typed_scope.insert(name.clone(), self.shell_state.variables.get(&name).cloned());
            // getopts' intra-word scan position is frame state in GNU Bash:
            // declaring OPTIND local resets the scan for this frame, and the
            // caller's position comes back when the frame's locals restore
            // (getopts8.sub: x,y,a,b,c,z, not an x,y,c cycle).
            if name == "OPTIND" && !scope.contains_key("__RUBASH_GETOPTS_OFFSET") {
                scope.insert(
                    "__RUBASH_GETOPTS_OFFSET".to_string(),
                    self.shell_state
                        .env_vars
                        .get("__RUBASH_GETOPTS_OFFSET")
                        .cloned(),
                );
                self.shell_state.env_vars.remove("__RUBASH_GETOPTS_OFFSET");
            }
            // rubash#1525: PIPESTATUS shape/vector frame snapshot,
            // as in save_local_names.
            if name == "PIPESTATUS"
                && !scope.contains_key(crate::shell::state::PIPESTATUS_STATE_SNAPSHOT_KEY)
            {
                scope.insert(
                    crate::shell::state::PIPESTATUS_STATE_SNAPSHOT_KEY.to_string(),
                    Some(crate::shell::state::encode_pipestatus_state(
                        self.shell_state.pipestatus_shape,
                        &self.shell_state.pipestatus,
                    )),
                );
            }
        }
    }

    pub(in crate::executor) fn posix_function_declare_prefix_assignments_are_local(
        &self,
        cmd: &CommandNode,
    ) -> bool {
        self.shell_state.function_depth > 0
            && self.posix_mode_enabled()
            && !cmd.assignments.is_empty()
            && cmd
                .words
                .first()
                .is_some_and(|word| matches!(word.as_str(), "declare" | "typeset"))
            && !declare_args_force_global(&cmd.words[1..])
            && !declare_args_request_print(&cmd.words[1..])
    }

    pub(in crate::executor) fn posix_function_declare_unset_export_names(
        &self,
        args: &[String],
    ) -> Vec<(String, Option<String>, bool)> {
        if self.shell_state.function_depth == 0
            || !self.posix_mode_enabled()
            || declare_args_force_global(args)
            || declare_args_request_print(args)
            || !declare_args_contain_option(args, 'x', false)
        {
            return Vec::new();
        }

        args.iter()
            .filter(|arg| {
                !((arg.starts_with('-') || arg.starts_with('+'))
                    && arg.as_str() != "-"
                    && arg.as_str() != "+")
            })
            .filter_map(|arg| local_assignment_name(arg))
            .map(|name| {
                (
                    name.to_string(),
                    self.shell_state.env_vars.get(name).cloned(),
                    is_marked_var(&self.shell_state.env_vars, EXPORTED_VARS, name),
                )
            })
            .collect()
    }

    pub(in crate::executor) fn apply_posix_function_declare_unset_export(
        &mut self,
        names: Vec<(String, Option<String>, bool)>,
    ) {
        for (name, old_value, was_exported) in names {
            if was_exported {
                if let Some(value) = old_value {
                    set_local_export_env_value(&mut self.shell_state.env_vars, &name, value);
                }
            }
            self.shell_state.env_vars.remove(&name);
            // G-03: journal the frame-pop removal as this lineage's write.
            remove_session_env(&name);
            mark_env_name(&mut self.shell_state.env_vars, DECLARED_UNSET_VARS, &name);
        }
    }

    /// GNU set.def:330-352 get_current_options: a bitmap over every `set -o`
    /// option (letter flags and binary options alike) plus — set.def:352 —
    /// the posix_vars snapshot appended by get_posix_options (general.c:138),
    /// which set_current_options restores after the option walk
    /// (set.def:386 set_posix_options). Serialized as `name=0|1` pairs for
    /// the `-` local's value; the posix_vars tail uses a `posixvar:` prefix
    /// so it can never collide with a `set -o` option name.
    ///
    /// Built in one buffer from ONE read of the cached option bitmap (the
    /// row index of `shell_option_names()` is the option's bitmap bit):
    /// the former shape allocated 32 `format!` Strings, a Vec and the
    /// joined result per `local -`. The serialized bytes are unchanged.
    pub(in crate::executor) fn current_options_bitmap(&self) -> String {
        let bitmap = self.shell_state.env_vars.shell_option_bitmap();
        let mut value = String::with_capacity(512);
        for (bit, name) in crate::builtins::set::shell_option_names().enumerate() {
            if bit > 0 {
                value.push_str(DATA_DOLLAR_STR);
            }
            value.push_str(name);
            value.push('=');
            value.push(if bitmap & (1u64 << bit) != 0 {
                '1'
            } else {
                '0'
            });
        }
        for name in Self::POSIX_BITMAP_SHOPTS {
            value.push_str(DATA_DOLLAR_STR);
            value.push_str("posixvar:");
            value.push_str(name);
            value.push('=');
            let on = crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, name);
            value.push(if on { '1' } else { '0' });
        }
        value
    }

    /// GNU general.c:82-92 posix_vars: the shopt-level variables the posix
    /// walk (posix_initialize) flips, snapshotted into the `-` local bitmap
    /// and restored verbatim by set.def:386 set_posix_options.
    const POSIX_BITMAP_SHOPTS: [&'static str; 5] = [
        "interactive_comments",
        "sourcepath",
        "expand_aliases",
        "inherit_errexit",
        "shift_verbose",
    ];

    /// GNU set.def:358-386 set_current_options: apply the bitmap saved by a
    /// `-` local — only options whose state differs are flipped, and the
    /// binary-option side effects run with them (set.def:388-399
    /// set_ignoreeof binds IGNOREEOF=10 / unbinds it). The posixvar: tail is
    /// applied last, directly (set.def:386 set_posix_options assigns the
    /// posix_vars without rerunning the option side effects), which is what
    /// undoes the posix walk's sticky flips inside the saved frame.
    fn apply_options_bitmap(&mut self, bitmap: &str) {
        let mut posixvars: Vec<(&str, bool)> = Vec::new();
        for entry in bitmap.split(DATA_DOLLAR) {
            let Some((name, state)) = entry.split_once('=') else {
                continue;
            };
            let enabled = state == "1";
            if let Some(shopt_name) = name.strip_prefix("posixvar:") {
                if Self::POSIX_BITMAP_SHOPTS.contains(&shopt_name) {
                    posixvars.push((shopt_name, enabled));
                }
                continue;
            }
            if self.shell_state.env_vars.shell_option_enabled(name) == enabled {
                continue;
            }
            crate::builtins::set::set_shell_option(&mut self.shell_state.env_vars, name, enabled);
            if enabled && (name == "vi" || name == "emacs") {
                // The flip runs the option's own set function
                // (set.def:358-386): for vi/emacs that is set_edit_mode
                // (set.def:424-447), whose FLAG_ON arm binds the
                // editing-mode readline variable — the registry's
                // current keymap follows the restore (rubash#2386).
                self.bind_registry()
                    .borrow_mut()
                    .set_readline_variable("editing-mode", name);
            }
            if name == "ignoreeof" {
                // Same typed-owner mirror as the `set -o ignoreeof` path —
                // set.def:388-399 binds IGNOREEOF=10 or unbinds it.
                if enabled {
                    let _ = self
                        .shell_state
                        .variables
                        .set_scalar("IGNOREEOF", "10".to_string());
                } else {
                    self.shell_state.variables.remove("IGNOREEOF");
                }
            }
            // posix flips carry the set_posix_mode walk inside
            // set::set_shell_option (see options.rs), including the
            // __RUBASH_POSIX_MODE sync.
        }
        // GNU set.def:386 -> general.c:157-163 set_posix_options assigns
        // the posix_vars ints directly: no shopt set-funcs, and no
        // set_bashopts — $BASHOPTS keeps whatever it held (oracle, bash
        // 5.3.20: after `set -o posix` leaves BASHOPTS a stale snapshot,
        // a function return that restores `local -` does not refresh
        // it). Route through the posix-walk setter, which skips the
        // BASHOPTS rebind, and only for values that actually differ:
        // each set_option call rebuilds and re-serializes the whole
        // shopt state, and the five unconditional calls were ~95% of the
        // cost of returning from a function that used `local -`.
        for (name, enabled) in posixvars {
            if crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, name) == enabled {
                continue;
            }
            crate::builtins::shopt::set_option_from_posix_walk(
                &mut self.shell_state.env_vars,
                name,
                enabled,
            );
        }
    }

    pub(in crate::executor) fn restore_function_locals(&mut self) {
        let Some(mut scope) = self.shell_state.local_var_scopes.pop() else {
            return;
        };
        let attr_scope = self.shell_state.local_attr_scopes.pop().unwrap_or_default();
        let typed_scope = self
            .shell_state
            .local_typed_scopes
            .pop()
            .unwrap_or_default();
        if scope.is_empty() && attr_scope.is_empty() && typed_scope.is_empty() {
            return;
        }
        // rubash#1525: the frame's PIPESTATUS (shape, vector)
        // snapshot is not a variable binding — pull it out before
        // the name loop and reinstall it with the restored cell.
        let pipestatus_state = scope.remove(crate::shell::state::PIPESTATUS_STATE_SNAPSHOT_KEY);
        // GNU variables.c:5760 { "BASH_COMPAT", sv_shcompat }: popping a
        // frame that shadowed BASH_COMPAT reinstalls the saved binding
        // through the bind hook, so the compatNN flags re-derive from the
        // restored value (`local BASH_COMPAT=42` inside f leaves no flag
        // behind). Silent: teardown paths own no stderr channel; the flags
        // (the behavior key) are exact.
        let touched_bashcompat = scope.contains_key("BASH_COMPAT");
        // GNU variables.c:5820/6257-6266 sv_strict_posix: popping a
        // frame that shadowed POSIXLY_CORRECT reinstalls the saved
        // binding, so the mode re-derives from the restored
        // isset-ness — a function-local bind flips POSIX inside the
        // frame only (rubash#3661).
        let touched_posixly_correct = scope.contains_key("POSIXLY_CORRECT");
        // GNU variables.c:5271-5275 (push_posix_tempvar_internal, reached via
        // pop_var_context -> hash_flush -> push_func_var): a local `-`
        // restores the saved `set -o` options when its frame pops.
        if scope.contains_key("-") {
            if let Some(bitmap) = self.shell_state.env_vars.get("-").cloned() {
                self.apply_options_bitmap(&bitmap);
            }
        }
        let has_local_export_env = self
            .shell_state
            .env_vars
            .contains_key(super::LOCAL_EXPORT_ENV);
        for (name, value) in scope {
            // GNU variables.c pop_var_context reinstalls the frame's saved
            // SHELL_VAR — value AND attributes — in one step. Gate the
            // process-env mirror on the RESTORED attribute set (the saved
            // outer binding's exported bit), not on the frame's local
            // attributes: an unexported outer value never reaches a real
            // child's environment in GNU, and the frame's own writes to
            // the OS env for an exported-during-frame local must be
            // undone by the None branch below.
            let restored_attrs = attr_scope.get(&name).copied().unwrap_or_default();
            match value {
                Some(value) => {
                    let needs_session = !name.starts_with("__RUBASH_")
                        && (restored_attrs.exported || shell_assignment_needs_session_env(&name));
                    if needs_session {
                        set_session_env(&name, &value);
                    }
                    self.shell_state.env_vars.insert(name.clone(), value);
                }
                None => {
                    self.shell_state.env_vars.remove(&name);
                    if shell_assignment_needs_session_env(&name) {
                        // G-03: journal the frame-pop removal for session-env names.
                        remove_session_env(&name);
                    }
                }
            }
            if self.shell_state.env_vars.attr_of(&name) != restored_attrs {
                set_var_attrs(&mut self.shell_state.env_vars, &name, restored_attrs);
            }
            if has_local_export_env {
                remove_local_export_env_value(&mut self.shell_state.env_vars, &name);
            }
            // GNU variables.c:5819/5919 sv_path -> phash_flush
            // (rubash#1551): popping a frame reinstalls the saved PATH
            // binding (or unbinds it), which is a bind like any other —
            // locations remembered under the local value die here
            // (verified oracle: a caller's entries do not survive a
            // function that declared PATH local).
            if name == "PATH" {
                crate::builtins::hash::flush_command_hash_table(&mut self.shell_state.env_vars);
            }
            // rubash#1692: pop_var_context reinstalling a saved
            // binding re-runs sv_locale in GNU — a restored invalid
            // locale value re-warns as the frame unwinds.
            if name.as_bytes().first() == Some(&b'L') {
                self.note_locale_assignment(&name);
            }
        }
        for (name, variable) in typed_scope {
            self.shell_state.variables.remove(&name);
            if let Some(variable) = variable {
                let _ = self.shell_state.variables.set(name, variable);
            }
        }
        // rubash#1525: reinstall the frame's saved PIPESTATUS
        // shape and status vector with the restored cell — the
        // local's writes during the frame must not leak either.
        if let Some(Some(encoded)) = pipestatus_state {
            if let Some((shape, vector)) = crate::shell::state::decode_pipestatus_state(&encoded) {
                self.shell_state.pipestatus_shape = shape;
                self.shell_state.pipestatus = vector;
            }
        }
        if touched_bashcompat {
            // GNU re-runs the bind hook when the saved value is reinstalled
            // (a restored invalid value re-reports `compatibility value out
            // of range`, verified oracle) — route it like any assignment
            // diagnostic.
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
    }

    pub(in crate::executor) fn begin_global_declare_for_local_names(
        &mut self,
        args: &[String],
    ) -> Vec<SavedGlobalDeclareLocal> {
        if !declare_args_force_global(args)
            || (self.shell_state.function_depth == 0 && self.tempenv_global_underlay.is_empty())
        {
            return Vec::new();
        }

        let mut saved_locals = Vec::new();
        let mut seen = HashSet::new();
        for arg in args {
            if arg == "--" {
                continue;
            }
            if (arg.starts_with('-') || arg.starts_with('+')) && arg != "-" && arg != "+" {
                continue;
            }
            let Some(name) = local_assignment_name(arg) else {
                continue;
            };
            if !seen.insert(name.to_string()) {
                continue;
            }
            // Outermost shadow owns the true global binding: a top-level
            // tempenv recorded before any local scope sits outside all local
            // scopes; otherwise the outermost (lowest-index) local scope holds
            // the saved global cell (rubash#4681).
            let target = if self.tempenv_global_underlay.contains_key(name) {
                SavedGlobalDeclareTarget::TempenvGlobal
            } else if let Some(scope_index) = self
                .shell_state
                .local_var_scopes
                .iter()
                .position(|scope| scope.contains_key(name))
            {
                SavedGlobalDeclareTarget::LocalScope(scope_index)
            } else {
                continue;
            };
            saved_locals.push(SavedGlobalDeclareLocal {
                name: name.to_string(),
                target,
                local_value: self.shell_state.env_vars.get(name).cloned(),
                local_attrs: capture_var_attrs(&self.shell_state.env_vars, name),
                local_typed: self.shell_state.variables.get(name).cloned(),
            });
        }

        for saved in &saved_locals {
            let (global_env, global_attrs, global_typed) = match saved.target {
                SavedGlobalDeclareTarget::LocalScope(scope_index) => {
                    let scope = &self.shell_state.local_var_scopes[scope_index];
                    let attr_scope = &self.shell_state.local_attr_scopes[scope_index];
                    (
                        scope.get(&saved.name).cloned().flatten(),
                        attr_scope.get(&saved.name).copied().unwrap_or_default(),
                        self.shell_state.local_typed_scopes[scope_index]
                            .get(&saved.name)
                            .cloned()
                            .flatten(),
                    )
                }
                SavedGlobalDeclareTarget::TempenvGlobal => {
                    if let Some((_, env_val, typed_val, attrs)) =
                        self.tempenv_global_underlay.get(&saved.name).cloned()
                    {
                        (env_val, attrs, typed_val)
                    } else {
                        continue;
                    }
                }
            };
            restore_optional_shell_var(&mut self.shell_state.env_vars, &saved.name, global_env);
            set_var_attrs(&mut self.shell_state.env_vars, &saved.name, global_attrs);
            self.shell_state.variables.remove(&saved.name);
            if let Some(variable) = global_typed {
                let _ = self.shell_state.variables.set(&saved.name, variable);
            }
        }

        saved_locals
    }

    pub(in crate::executor) fn visible_local_scope_index(&self, name: &str) -> Option<usize> {
        self.shell_state
            .local_var_scopes
            .iter()
            .rposition(|scope| scope.contains_key(name))
    }

    pub(in crate::executor) fn finish_global_declare_for_local_names(
        &mut self,
        saved_locals: Vec<SavedGlobalDeclareLocal>,
    ) {
        if saved_locals.is_empty() {
            return;
        }

        for saved in saved_locals {
            match saved.target {
                SavedGlobalDeclareTarget::LocalScope(scope_index) => {
                    let Some(scope) = self.shell_state.local_var_scopes.get_mut(scope_index) else {
                        continue;
                    };
                    scope.insert(
                        saved.name.clone(),
                        self.shell_state.env_vars.get(&saved.name).cloned(),
                    );
                    let Some(attr_scope) = self.shell_state.local_attr_scopes.get_mut(scope_index)
                    else {
                        continue;
                    };
                    attr_scope.insert(
                        saved.name.clone(),
                        capture_var_attrs(&self.shell_state.env_vars, &saved.name),
                    );
                    if let Some(typed_scope) =
                        self.shell_state.local_typed_scopes.get_mut(scope_index)
                    {
                        typed_scope.insert(
                            saved.name.clone(),
                            self.shell_state.variables.get(&saved.name).cloned(),
                        );
                    }
                }
                SavedGlobalDeclareTarget::TempenvGlobal => {
                    if let Some(entry) = self.tempenv_global_underlay.get_mut(&saved.name) {
                        entry.1 = self.shell_state.env_vars.get(&saved.name).cloned();
                        entry.2 = self.shell_state.variables.get(&saved.name).cloned();
                        entry.3 = capture_var_attrs(&self.shell_state.env_vars, &saved.name);
                    }
                }
            }
            self.shell_state.variables.remove(&saved.name);
            if let Some(variable) = saved.local_typed {
                let _ = self.shell_state.variables.set(&saved.name, variable);
            }
            restore_optional_shell_var(
                &mut self.shell_state.env_vars,
                &saved.name,
                saved.local_value,
            );
            set_var_attrs(
                &mut self.shell_state.env_vars,
                &saved.name,
                saved.local_attrs,
            );
        }
    }
}

#[cfg(test)]
mod local_restore_tests {
    use super::*;

    #[test]
    fn early_return_restores_shadowed_names_one_frame_at_a_time() {
        let mut executor = Executor::new();
        let tokens = crate::lexer::tokenize(
            r#"
            x=global
            inner() { local x=inner a b c d e f g; local x=again; OUT=$x; return 37; }
            outer() { local x=outer; inner; OUT="$OUT:$?:$x"; }
            outer
            OUT="$OUT:$x"
            "#,
        );
        executor
            .execute_ast(&crate::parser::parse(&tokens))
            .unwrap();
        let state = &executor.shell_state;
        assert_eq!(
            state.env_vars.get("OUT").map(String::as_str),
            Some("again:37:outer:global")
        );
        assert!(state.local_var_scopes.is_empty());
        assert!(state.local_typed_scopes.is_empty());
        assert!(state.local_attr_scopes.is_empty());
    }
}

#[cfg(test)]
mod local_dash_bitmap_tests {
    use super::*;

    /// The pre-patch serialization, kept as the byte reference.
    fn reference_bitmap(executor: &Executor) -> String {
        let mut entries: Vec<String> = crate::builtins::set::shell_option_names()
            .map(|name| {
                format!(
                    "{name}={}",
                    executor.shell_state.env_vars.shell_option_enabled(name) as u8
                )
            })
            .collect();
        for name in Executor::POSIX_BITMAP_SHOPTS {
            entries.push(format!(
                "posixvar:{name}={}",
                crate::builtins::shopt::option_enabled(&executor.shell_state.env_vars, name) as u8
            ));
        }
        entries.join(DATA_DOLLAR_STR)
    }

    #[test]
    fn current_options_bitmap_bytes_match_the_reference_serialization() {
        let mut executor = Executor::new();
        assert_eq!(
            executor.current_options_bitmap(),
            reference_bitmap(&executor)
        );
        for (name, on) in [
            ("errexit", true),
            ("xtrace", true),
            ("braceexpand", false),
            ("vi", true),
            ("pipefail", true),
            ("posix", true),
        ] {
            crate::builtins::set::set_shell_option(&mut executor.shell_state.env_vars, name, on);
            assert_eq!(
                executor.current_options_bitmap(),
                reference_bitmap(&executor),
                "after {name}={on}"
            );
        }
    }

    #[test]
    fn options_bitmap_round_trip_restores_every_option() {
        let mut executor = Executor::new();
        let saved = executor.current_options_bitmap();
        for name in [
            "errexit",
            "nounset",
            "noglob",
            "pipefail",
            "posix",
            "ignoreeof",
        ] {
            crate::builtins::set::set_shell_option(&mut executor.shell_state.env_vars, name, true);
        }
        assert_ne!(executor.current_options_bitmap(), saved);
        executor.apply_options_bitmap(&saved);
        assert_eq!(executor.current_options_bitmap(), saved);
        assert!(executor.shell_state.env_vars.get("IGNOREEOF").is_none());
    }
}
