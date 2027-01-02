use super::*;

impl Executor {
    /// Capture the visible variable set: the `declare -p` listing's
    /// own name set (which already excludes `__RUBASH_*` internals,
    /// the §7.2 filter) merged with the listing's dynamic views and
    /// any local bindings, each captured through
    /// [`Executor::capture_variable`] so listing and named lookup
    /// can never resolve differently.
    pub(crate) fn capture_variables(&self) -> Vec<VariableSnapshot> {
        let env_vars = &self.shell_state.env_vars;
        let mut names = crate::builtins::declare::declaration_names_to_print(env_vars);
        // The listing merges the dynamic views whose cells live
        // outside the table (declare_local.rs's listing rule).
        for name in ["PIPESTATUS", "BASH_SOURCE", "BASH_LINENO"] {
            if !names.iter().any(|listed| listed == name)
                && self.dynamic_declaration_view(name).is_some()
            {
                names.push(name.to_string());
            }
        }
        // Declared-but-unset globals have no table cell. The
        // builtin's bare listing includes them since rubash#2972
        // (declaration_names_to_print chains the declared-unset
        // marks, matching variables.c print_var_list walking every
        // shell_variable); this merge stays as a belt-and-braces
        // union so the inspection set (§7.2) can never be narrower
        // than the builtin's own listing.
        for name in env_vars.marked_names(DECLARED_UNSET_VARS) {
            if !name.starts_with("__RUBASH_") && !names.iter().any(|listed| listed == &name) {
                names.push(name);
            }
        }
        for scope in self.shell_state.local_typed_scopes.iter() {
            for name in scope.keys() {
                if !names.iter().any(|listed| listed == name) {
                    names.push(name.clone());
                }
            }
        }
        for scope in self.shell_state.local_var_scopes.iter() {
            for name in scope.keys() {
                if !names.iter().any(|listed| listed == name) {
                    names.push(name.clone());
                }
            }
        }
        let mut snapshots: Vec<VariableSnapshot> = names
            .iter()
            .filter_map(|name| self.capture_variable(name))
            .collect();
        snapshots.sort_by(|left, right| left.name.cmp(&right.name));
        snapshots
    }

    /// Capture the call stack as frames (debugger design §7.1): the
    /// zip of the FUNCNAME / BASH_SOURCE / BASH_LINENO dynamic views,
    /// with the script-main-frame rule (`has_script_main_frame`) —
    /// the same composition `caller` reads, so the two agree.
    pub(crate) fn capture_frames(&self) -> Vec<FrameSnapshot> {
        let funcnames = self
            .dynamic_stack_array_values("FUNCNAME")
            .unwrap_or_default();
        let sources = self
            .dynamic_stack_array_values("BASH_SOURCE")
            .unwrap_or_default();
        let linenos = self
            .dynamic_stack_array_values("BASH_LINENO")
            .unwrap_or_default();
        let current_line = self
            .shell_state
            .env_vars
            .get("__RUBASH_CURRENT_LINE")
            .cloned()
            .unwrap_or_else(|| "0".to_string());
        // Per-frame args from the BASH_ARGC/BASH_ARGV views. The
        // counts are top-aligned by construction (BASH_ARGC[0] is
        // the innermost frame's count), and the views may cover
        // fewer frames than FUNCNAME lists — the arg arrays omit
        // the bottom frame in some states — so slice the innermost
        // `argc_view.len()` frames and leave the rest arg-less.
        // Without materialization (no extdebug) the views are
        // empty and every frame simply carries no args.
        let argc_view = self.bash_argc_view();
        let argv_view = self.bash_argv_view();
        let mut frame_args: Vec<Vec<String>> = vec![Vec::new(); funcnames.len()];
        {
            let mut offset = 0usize;
            for (index, count_text) in argc_view.iter().enumerate() {
                if index >= funcnames.len() {
                    break;
                }
                let count: usize = count_text.parse().unwrap_or(0);
                let mut args: Vec<String> =
                    argv_view.iter().skip(offset).take(count).cloned().collect();
                // BASH_ARGV stores each frame's parameters reversed
                // (last argument at the lower index); call order is
                // the reverse of the stored slice.
                args.reverse();
                frame_args[index] = args;
                offset += count;
            }
        }
        let mut frames: Vec<FrameSnapshot> = funcnames
            .iter()
            .enumerate()
            .map(|(index, function)| {
                let line = if index == 0 {
                    current_line.clone()
                } else {
                    linenos.get(index - 1).cloned().unwrap_or_default()
                };
                FrameSnapshot {
                    function: function.clone(),
                    source: sources.get(index).cloned().unwrap_or_default(),
                    line,
                    args: frame_args.get(index).cloned().unwrap_or_default(),
                }
            })
            .collect();
        if frames.is_empty() && self.has_script_main_frame() {
            // Top level of a script file: no function is executing,
            // but the main frame the shell itself pushed
            // (shell.c:1635-1650 shell_execscript) is the frame a
            // `where` renders.
            frames.push(FrameSnapshot {
                function: "main".to_string(),
                source: sources.first().cloned().unwrap_or_default(),
                line: current_line,
                args: self.shell_state.positional_window().to_vec(),
            });
        }
        frames
    }

    /// Capture the dynamic inspection state (§7.3).
    pub(crate) fn capture_dynamic_state(&self) -> DynamicStateSnapshot {
        DynamicStateSnapshot {
            last_status: self.last_exit_code(),
            pipestatus: self
                .pipestatus_entries()
                .into_iter()
                .map(|(index, value)| (index, value.parse::<i32>().unwrap_or(0)))
                .collect(),
            bash_command: self.dynamic_parameter_value("BASH_COMMAND"),
            current_line: self
                .shell_state
                .env_vars
                .get("__RUBASH_CURRENT_LINE")
                .and_then(|value| value.parse::<u32>().ok()),
        }
    }

    /// Capture the whole inspection snapshot (§7 / WP-6).
    pub(crate) fn capture_inspection(&self) -> InspectionSnapshot {
        InspectionSnapshot {
            frames: self.capture_frames(),
            variables: self.capture_variables(),
            dynamic: self.capture_dynamic_state(),
        }
    }

    /// The value a `$name` read produces: the dynamic getter layered
    /// over the engine's variable read, exactly as the direct-read
    /// callers layer it (variable_state.rs), with the mirror as the
    /// final fallback.
    pub(crate) fn view_resolved_value(&self, name: &str) -> Option<String> {
        if let Some(value) = self.dynamic_parameter_value(name) {
            return Some(value);
        }
        if let Some(value) = self.shell_variable_value(name) {
            return Some(value);
        }
        self.get_env(name).map(str::to_string)
    }

    /// Every option in both families with its current state.
    pub(crate) fn capture_options(&self) -> Vec<OptionState> {
        let env = self.shell_state.env_vars.values_map();
        let mut options: Vec<OptionState> = crate::builtins::set::shell_option_names()
            .map(|name| OptionState {
                name: name.to_string(),
                family: OptionFamily::Shell,
                enabled: crate::builtins::set::shell_option_enabled(env, name),
            })
            .collect();
        options.extend(
            crate::builtins::shopt::SHOPT_OPTIONS
                .iter()
                .map(|name| OptionState {
                    name: name.to_string(),
                    family: OptionFamily::Shopt,
                    enabled: crate::builtins::shopt::option_enabled(env, name),
                }),
        );
        options
    }

    /// One option's state by name across both families. Flag-only
    /// shell options (GNU flags.c shell_flags[], rubash#2040) read
    /// through the same key the executor's restricted-shell consumers
    /// consult, keeping get/set symmetric over the flag surface.
    pub(crate) fn view_option_enabled(&self, name: &str) -> Option<bool> {
        let env = self.shell_state.env_vars.values_map();
        if self.is_shell_option(name) || crate::builtins::set::is_flag_only_shell_option(name) {
            Some(crate::builtins::set::shell_option_enabled(env, name))
        } else if crate::builtins::shopt::is_supported_option(name) {
            Some(crate::builtins::shopt::option_enabled(env, name))
        } else {
            None
        }
    }
}
