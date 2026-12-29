use super::super::*;

impl Executor {
    pub(in super::super) fn execute_prepared_command(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<(), ExecuteError> {
        let Some(word) = cmd.words.first() else {
            return Ok(());
        };
        // rubash#815 profiler: the simple-command dispatch point (GNU
        // execute_cmd.c:624 execute_command_internal). The frame is armed as
        // TENTATIVE here — the real dispatcher classifies it: a function or
        // external dispatch cancels the frame (the classifier is the
        // dispatch that actually happened, no second admission list,
        // rubash#117), and any other return confirms it as a builtin on
        // drop. Off path: one relaxed AtomicBool load.
        let _profiler_command = super::profiler::enter_prepared_command(word);
        // GNU execute_cmd.c:4750-4757: a simple command whose first word
        // starts with `%` is a job spec — dispatch to fg (bg when async)
        // before builtin/function/PATH lookup, with the `%` word itself as
        // the jobspec operand (fg_bg.def get_job_spec sees it in word[0]).
        // The fg builtin itself reports "no job control" when the monitor
        // option is off.
        if word.starts_with('%') {
            // rubash#2397: execute_cmd.c:4753-4755 rolls this/last
            // with the fg builtin's address for the jobspec dispatch.
            self.note_builtin_dispatch(crate::shell::BuiltinDispatchClass::Other);
            let mut fg_cmd = cmd.clone();
            fg_cmd.words.insert(0, "fg".to_string());
            self.exit_code =
                self.execute_fg_bg(&fg_cmd, crate::builtins::fg_bg::JobControlBuiltin::Fg)?;
            return Ok(());
        }
        if let Some(message) = self.restricted_command_error(cmd, word) {
            self.write_default_stderr(message.as_bytes())?;
            self.exit_code = 1;
            return Ok(());
        }
        // rubash#2126: this funnel is where a simple command commits to
        // dispatch (execute_cmd.c:4813's this_shell_builtin assignment
        // point) — a restricted refusal above never dispatches, so the
        // note belongs after it. The classification itself (eval /
        // source / `.` arm, everything else disarms, disabled names
        // resolve externally) lives in note_simple_command_dispatch.
        self.note_simple_command_dispatch(word);
        if crate::builtins::enable::is_disabled(&self.shell_state.env_vars, word) {
            return self.execute_external(cmd);
        }
        // GNU find_shell_builtin sees dynamically loaded entries in
        // shell_builtins (enable.def:449-466), so a loadable builtin
        // shadows the compiled table exactly like a static one.
        if self.execute_dynamic_builtin_command(cmd, word)? {
            return Ok(());
        }
        if self.builtin_help_gate(cmd, word)? {
            return Ok(());
        }
        if let Some(result) = self.execute_primary_builtin_command(cmd, word)? {
            return result;
        }
        self.execute_late_builtin_command(cmd, word)
    }

    /// Run NAME if it was installed by `enable -f`.  The plugin receives
    /// GNU's `WORD_LIST` of arguments (no command word) and returns the
    /// builtin status directly (`sh_builtin_func_t`, general.h:240).
    pub(in crate::executor) fn execute_dynamic_builtin_command(
        &mut self,
        cmd: &CommandNode,
        word: &str,
    ) -> Result<bool, ExecuteError> {
        if !crate::builtins::dynamic::is_loaded(word) {
            return Ok(false);
        }
        // rubash#2397: execute_cmd.c:4810-4813 roll, same as the static
        // primary/late slots.
        self.note_builtin_dispatch(Self::builtin_dispatch_class(word));
        // GNU runs the builtin's redirections before its function and lets
        // it write to those descriptors.  The plugin writes through libc,
        // so its fd 1/2 bytes are captured and replayed through the same
        // buffered router every in-process builtin uses (redirects,
        // command substitution, pipeline stages).
        // execute_cmd.c:5097 passes `words->next` — arguments only.
        let args = cmd.words.get(1..).unwrap_or(&[]);
        let Some(output) = crate::builtins::dynamic::call_captured(word, args) else {
            self.exit_code = 1;
            return Ok(true);
        };
        // execute_cmd.c:4881 EX_DISKFALLBACK: the builtin declined and
        // asks the shell to run the disk command of the same name.
        if output.status == 262 {
            self.execute_external(cmd)?;
            return Ok(true);
        }
        self.exit_code = crate::builtins::dynamic::normalize_builtin_status(output.status);
        self.write_buffered_builtin_output(cmd, &output.stdout, &output.stderr)?;
        Ok(true)
    }
}

impl Executor {
    /// GNU declare.def:1045-1083 + variables.c:4662 merge_temporary_env:
    /// when a tempenv binding is CONVERTED into a real binding — an
    /// attribute builtin absorbing its named operands (declare -x /
    /// export / readonly on a tempvar), or a posix-mode keep where the
    /// tempenv merges into the context — the window value is rebound
    /// through the UNDERLYING variable (bind_variable runs
    /// make_variable_value), so a conversion attribute on that variable
    /// (integer/case) recomputes the value and the surviving attribute
    /// word is saved | tempvar's. The tempenv shadow (rubash#1567,
    /// #1556) keeps the window value verbatim with fresh exported-only
    /// marks, so a converted name whose saved entry carries a
    /// conversion attribute must be merged back here, or
    /// `declare -i s=5; s=007 declare -x s` would persist
    /// `declare -x s="007"` instead of GNU's `declare -ix s="7"`.
    /// Array underlyings keep the shadow outcome (bind_variable's
    /// element-0 rule for an absorbed array tempvar is a separate
    /// surface); names without a saved binding (fresh tempvars)
    /// persist as the shadow they are.
    // nested aggregate named by its use sites; an alias would only restate it
    #[allow(clippy::type_complexity)]
    pub(in crate::executor) fn merge_converted_tempenv_bindings(
        &mut self,
        names: &std::collections::HashSet<String>,
        saved: &std::collections::HashMap<
            String,
            (
                Option<String>,
                Option<crate::shell::Variable>,
                Option<VarAttrs>,
            ),
        >,
    ) {
        for name in names {
            let Some((saved_env, saved_typed, saved_attrs)) = saved.get(name) else {
                continue;
            };
            let Some(saved_attrs) = saved_attrs else {
                continue;
            };
            if saved_env.is_none() && saved_typed.is_none() {
                continue;
            }
            if !(saved_attrs.integer || saved_attrs.uppercase || saved_attrs.lowercase) {
                continue;
            }
            if saved_attrs.array || saved_attrs.assoc {
                continue;
            }
            let Some(window_value) = self.shell_state.env_vars.get(name).cloned() else {
                continue;
            };
            if matches!(
                self.shell_state.variables.get(name).map(|v| &v.value),
                Some(
                    crate::shell::ShellValue::IndexedArray(_)
                        | crate::shell::ShellValue::AssociativeArray(_)
                )
            ) {
                continue;
            }
            let merged_value = if saved_attrs.integer {
                match self.eval_integer_assignment_checked(&window_value) {
                    Some(result) => result.to_string(),
                    None => {
                        // bind_variable failed (evalerror already
                        // reported): GNU leaves the underlying variable
                        // untouched — reinstall the saved binding
                        // wholesale instead of merging.
                        match saved_env {
                            Some(value) => {
                                self.shell_state
                                    .env_vars
                                    .insert(name.clone(), value.clone());
                                set_session_env(name, value);
                            }
                            None => {
                                self.shell_state.env_vars.remove(name);
                                crate::executor::local_helpers::unset_session_env(name);
                            }
                        }
                        self.restore_typed_temporary_value(name, saved_typed.clone());
                        set_var_attrs(&mut self.shell_state.env_vars, name, *saved_attrs);
                        continue;
                    }
                }
            } else if saved_attrs.uppercase {
                crate::locale::simple_uppercase(&window_value)
            } else {
                crate::locale::simple_lowercase(&window_value)
            };
            let current_attrs = capture_var_attrs(&self.shell_state.env_vars, name);
            let mut merged_attrs = *saved_attrs;
            merged_attrs.exported = saved_attrs.exported || current_attrs.exported;
            merged_attrs.readonly = saved_attrs.readonly || current_attrs.readonly;
            merged_attrs.declared_unset = false;
            self.shell_state
                .env_vars
                .insert(name.clone(), merged_value.clone());
            let _ = self.shell_state.variables.set(
                name.clone(),
                crate::shell::Variable::scalar(merged_value.clone()),
            );
            set_var_attrs(&mut self.shell_state.env_vars, name, merged_attrs);
            sync_shell_assignment_session_env(&self.shell_state.env_vars, name, &merged_value);
            // rubash#1692: the merge reinstalls the binding — GNU's
            // sv_locale watcher runs on the reinstall.
            self.note_locale_assignment(name);
        }
    }
}
