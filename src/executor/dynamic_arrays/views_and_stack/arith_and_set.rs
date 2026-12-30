use super::super::*;

impl Executor {
    /// GNU bashhist.c histcmd: the history number of the most recent
    /// entry (history_base + history_length - 1); 0 when nothing has
    /// been recorded or no session list is attached (rubash#1071).
    pub(in crate::executor) fn histcmd_value(&self) -> usize {
        // GNU variables.c histcmd stays 0 while history is disabled: the
        // dynamic value tracks the readline-maintained list position, and
        // with `set +o history` the list (even when `history -s` appended
        // to it) never advances the variable (verified GNU 5.3 script:
        // -s a / -s b / -c / -s z all leave $HISTCMD at 0).
        if self
            .shell_state
            .env_vars
            .get("__RUBASH_SETOPT_history")
            .map(String::as_str)
            != Some("1")
        {
            return 0;
        }
        match self.shell_state.session_history.as_ref() {
            Some(session) => {
                let session = session.borrow();
                (session.base + session.entries.len()).saturating_sub(1)
            }
            None => 0,
        }
    }

    pub(in crate::executor) fn dynamic_parameter_is_set(&self, name: &str) -> bool {
        if is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, name) {
            return false;
        }
        // rubash#2720: a shadowed name's set-ness is its plain binding's
        // (a valued local reads set, a valueless local reads unset) —
        // GNU var_isset answers for the cell find_variable returns.
        // PIPESTATUS is exempt: its shape pair already encodes this.
        if name != "PIPESTATUS" && self.dynamic_name_shadowed(name) {
            return self.shell_state.env_vars.contains_key(name);
        }
        if name == "PIPESTATUS" {
            // A PIPESTATUS cell counts as set only once it holds a
            // value: a live array or a scalar (variables.c var_isset —
            // an att_invisible valueless cell is not set).
            return matches!(
                self.shell_state.pipestatus_shape,
                crate::shell::state::PipestatusShape::LiveArray
                    | crate::shell::state::PipestatusShape::Scalar
            );
        }
        matches!(
            name,
            "EPOCHSECONDS"
                | "EPOCHREALTIME"
                | "BASH_MONOSECONDS"
                | "SECONDS"
                | "RANDOM"
                | "SRANDOM"
                | "BASHPID"
                | "BASH_SUBSHELL"
                | "BASH_ARGV0"
                | "FUNCNAME"
                | "GROUPS"
                | "LINENO"
                | "BASH_COMMAND"
                | "SHELLOPTS"
                | "BASHOPTS"
                | "PIPESTATUS"
                | "HISTCMD"
                // The owner-table views: an unsevered BASH_ALIASES /
                // BASH_CMDS is set (GNU materializes even the empty
                // assoc); `unset` then severs it via UNSET_DYNAMIC_VARS
                // like every other dynamic name (rubash#3573).
                | "BASH_ALIASES"
                | "BASH_CMDS"
        )
    }

    /// Snapshot the dynamic parameters arithmetic evaluation cannot reach
    /// on its own. GNU expr.c:1150 expr_streval resolves operand names
    /// through find_variable, which sees dynamic variables exactly like
    /// `$name` expansion; rubash's evaluator only carries `env_vars`, so
    /// the Executor injects this map at each evaluation entry point.
    /// RANDOM/SRANDOM are excluded (reading them must advance the RNG
    /// state held inside the evaluator), as are the env-derived names
    /// (SECONDS/EPOCH*) and LINENO that value.rs resolves directly.
    /// GNU variables.c:1844 `initialize_dynamic_variables` installs the
    /// dynamic parameter set as ordinary hash-table entries carrying a
    /// `dynamic_value` getter (INIT_DYNAMIC_VAR, variables.c:1202) that
    /// find_variable materializes AT READ TIME — expr.c:1150 expr_streval
    /// resolves an operand name through find_variable, so GNU builds no
    /// snapshot per arithmetic evaluation and pays nothing for dynamic
    /// names an expression never references. This context is that model:
    /// the Executor captures the Copy-valued dynamic state once per
    /// evaluation (nothing mutates it mid-parse — no user code runs
    /// during evaluation; command substitutions expand before the parser
    /// starts), and the evaluator resolves the nine injected names
    /// against it lazily, name by name, only when an operand actually
    /// spells one. The two Option strings cost nothing at the top level
    /// (FUNCNAME is unset outside functions, the DEBUG-trap command is
    /// absent outside trap execution) and clone only in the contexts
    /// where the eager 9-entry HashMap snapshot cloned them anyway.
    pub(crate) fn arith_dynamic_context(&self) -> ArithDynamicContext {
        ArithDynamicContext {
            bashpid: self.element_bashpid_value(),
            subshell_depth: self.shell_state.subshell_depth.get(),
            histcmd: self.histcmd_value(),
            funcname_top: (self.shell_state.function_depth > 0).then(|| {
                self.shell_state
                    .function_name_stack
                    .first()
                    .cloned()
                    .unwrap_or_default()
            }),
            debug_trap_command: self.shell_state.debug_trap_command.borrow().clone(),
            // Arithmetic $PIPESTATUS is element 0 BY INDEX
            // (rubash#1364 R3), 0 when that element is unset.
            pipestatus_first: self
                .shell_state
                .pipestatus
                .iter()
                .find(|(index, _)| *index == 0)
                .map(|(_, status)| *status)
                .unwrap_or(0),
            pipestatus_entries: if self.shell_state.pipestatus_shape
                == crate::shell::state::PipestatusShape::LiveArray
            {
                self.shell_state.pipestatus.clone()
            } else {
                Vec::new()
            },
            pipestatus_scalar: if self.shell_state.pipestatus_shape
                == crate::shell::state::PipestatusShape::Scalar
            {
                Some(
                    self.shell_state
                        .env_vars
                        .get("PIPESTATUS")
                        .cloned()
                        .unwrap_or_default(),
                )
            } else {
                None
            },
            // rubash#2720: snapshot the dynamic names a plain binding
            // owns, over exactly the class the evaluator can resolve
            // dynamically (its own RANDOM/SRANDOM/LINENO/env-derived
            // arms plus the resolve() arms above).
            shadowed_names: [
                "SECONDS",
                "EPOCHSECONDS",
                "EPOCHREALTIME",
                "BASH_MONOSECONDS",
                "RANDOM",
                "SRANDOM",
                "LINENO",
                "BASHPID",
                "BASH_SUBSHELL",
                "HISTCMD",
                "BASH_ARGV0",
                "FUNCNAME",
                "GROUPS",
                "BASH_COMMAND",
            ]
            .into_iter()
            .filter(|name| self.dynamic_name_shadowed(name))
            .map(str::to_string)
            .collect(),
        }
    }
}
