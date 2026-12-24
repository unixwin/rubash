use super::*;

impl Executor {
    /// GNU variables.c initialize_dynamic_variables registers every dynamic
    /// parameter as a hash-table cell carrying a dynamic_value getter
    /// (INIT_DYNAMIC_VAR), so `declare -p NAME` renders the CURRENT dynamic
    /// value with the cell's attributes — `declare -i RANDOM="…"`,
    /// `declare -- LINENO="…"`, `declare -a GROUPS=([0]="0")` — re-evaluated
    /// at display time (rubash#541). None when the name is not a registered
    /// dynamic variable or was `unset` (variables.c:3839 unbind_variable
    /// removes the cell for the rest of the shell's lifetime).
    pub(in crate::executor) fn dynamic_declaration_view(&self, name: &str) -> Option<String> {
        if is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, name) {
            return None;
        }
        // rubash#2720: a shadowed name renders as its plain binding (the
        // declare storage path below answers) — GNU print_var_list
        // renders the cell find_variable returns, and the local/tempenv
        // cell is a plain one (`declare -- SECONDS="42"` inside the
        // function, not the provider's `declare -i`). PIPESTATUS is
        // exempt: its arms below dispatch on the shadow-aware shape.
        if name != "PIPESTATUS" && self.dynamic_name_shadowed(name) {
            return None;
        }
        // rubash#1394: BASH_ARGC/BASH_ARGV are dynamic stack arrays
        // whose scalar getter does not exist (dynamic_parameter_value
        // has no arm for them and returns None), so render them here
        // from the composed views BEFORE the scalar-value gate below —
        // the same views element reads use (variables.c get_bashargcv
        // materializes the bottom frame on a top-level read; inside a
        // function the arrays stay unmaterialized without extdebug and
        // render as ()).
        if matches!(name, "BASH_ARGC" | "BASH_ARGV") {
            let exported = if is_marked_var(&self.shell_state.env_vars, EXPORTED_VARS, name) {
                "x"
            } else {
                ""
            };
            let readonly = if is_marked_var(&self.shell_state.env_vars, READONLY_VARS, name) {
                "r"
            } else {
                ""
            };
            let values = if name == "BASH_ARGC" {
                self.bash_argc_view()
            } else {
                self.bash_argv_view()
            };
            let elements = values
                .iter()
                .enumerate()
                .map(|(index, value)| format!("[{index}]={}", sh_double_quote_text(value)))
                .collect::<Vec<_>>()
                .join(" ");
            return Some(format!(
                "declare -a{readonly}{exported} {name}=({elements})"
            ));
        }
        // rubash#1872: BASH_SOURCE/BASH_LINENO are the same class —
        // dynamic stack arrays (variables.c push_source / execute_
        // function array_push) whose env mirror cells only refresh at
        // source-frame push/pop, so a declare after any function call
        // printed the frozen cell (a returned function's frame on top,
        // the pushed call line missing). Render from the composed
        // views element reads use, before the scalar gate below.
        if matches!(name, "BASH_SOURCE" | "BASH_LINENO") {
            let exported = if is_marked_var(&self.shell_state.env_vars, EXPORTED_VARS, name) {
                "x"
            } else {
                ""
            };
            let readonly = if is_marked_var(&self.shell_state.env_vars, READONLY_VARS, name) {
                "r"
            } else {
                ""
            };
            let values = if name == "BASH_SOURCE" {
                self.dynamic_stack_array_values("BASH_SOURCE")
                    .unwrap_or_default()
            } else {
                self.bash_lineno_view()
            };
            let elements = values
                .iter()
                .enumerate()
                .map(|(index, value)| format!("[{index}]={}", sh_double_quote_text(value)))
                .collect::<Vec<_>>()
                .join(" ");
            return Some(format!(
                "declare -a{readonly}{exported} {name}=({elements})"
            ));
        }
        // rubash#2770: FUNCNAME is the same class — a dynamic stack
        // array (variables.c:1835-1839 init_funcname_var:
        // INIT_DYNAMIC_ARRAY_VAR with att_invisible|att_noassign);
        // make_funcname_visible (variables.c:1812-1824) clears
        // att_invisible at function entry. GNU show_var_attributes
        // (builtins/setattr.def:510-511) prints an invisible array
        // as its bare name (`declare -a FUNCNAME` at depth 0), and
        // with elements once visible. Render from the composed view
        // element reads use, before the scalar gate below — the
        // scalar getter is element 0, so the declaration match would
        // otherwise fall through (the named-print seed covered only
        // the named form; listings never saw the live stack).
        if name == "FUNCNAME" {
            let exported = if is_marked_var(&self.shell_state.env_vars, EXPORTED_VARS, name) {
                "x"
            } else {
                ""
            };
            let readonly = if is_marked_var(&self.shell_state.env_vars, READONLY_VARS, name) {
                "r"
            } else {
                ""
            };
            let values = self
                .dynamic_stack_array_values("FUNCNAME")
                .unwrap_or_default();
            if values.is_empty() {
                return Some(format!("declare -a{readonly}{exported} FUNCNAME"));
            }
            let elements = values
                .iter()
                .enumerate()
                .map(|(index, value)| format!("[{index}]={}", sh_double_quote_text(value)))
                .collect::<Vec<_>>()
                .join(" ");
            return Some(format!(
                "declare -a{readonly}{exported} FUNCNAME=({elements})"
            ));
        }
        let value = match self.dynamic_parameter_value(name) {
            Some(value) => value,
            // PIPESTATUS renders from the cell shape in the match
            // below, not from this scalar getter: the getter returns
            // None for an absent or valueless cell (the $PIPESTATUS
            // read view, variables.c:6291), which must not gate the
            // declaration view off — a valueless cell still renders
            // (`declare -r PIPESTATUS` after a bare `readonly
            // PIPESTATUS`), and the env-table fallback would bake the
            // static ARRAY mark into its flags (rubash#1364).
            None if name == "PIPESTATUS" => String::new(),
            None => return None,
        };
        let quoted = sh_double_quote_text(&value);
        // mk_env_string/declare -p read the getter's CURRENT value through
        // the cell's attributes: an exported dynamic variable renders
        // `declare -ix …` (GNU: `export RANDOM=42; declare -p RANDOM` shows
        // the next draw with -ix, rubash#541).
        let exported = if is_marked_var(&self.shell_state.env_vars, EXPORTED_VARS, name) {
            "x"
        } else {
            ""
        };
        // rubash#1366: readonly flag must also be displayed (GNU shows
        // `declare -ar GROUPS` and `declare -r LINENO` after `readonly`).
        let readonly = if is_marked_var(&self.shell_state.env_vars, READONLY_VARS, name) {
            "r"
        } else {
            ""
        };
        match name {
            // GNU variables.c:1858-1875 initialize_dynamic_variables:
            // RANDOM/SRANDOM/BASHPID each get VSETATTR(att_integer), and
            // HISTCMD's INIT_DYNAMIC_VAR (variables.c:1873) is likewise
            // followed by VSETATTR(v, att_integer) — `declare -p HISTCMD`
            // is `declare -i HISTCMD="..."`, not `declare --`
            // (rubash#1492).
            "RANDOM" | "SECONDS" | "SRANDOM" | "BASHPID" | "HISTCMD" => {
                Some(format!("declare -i{readonly}{exported} {name}={quoted}"))
            }
            "GROUPS" => {
                let elements = groups_words()
                    .iter()
                    .enumerate()
                    .map(|(index, group)| format!("[{index}]={}", sh_double_quote_text(group)))
                    .collect::<Vec<_>>()
                    .join(" ");
                Some(format!(
                    "declare -a{readonly}{exported} {name}=({elements})"
                ))
            }
            // GNU: `declare -p PIPESTATUS` renders the live array as
            // `declare -a PIPESTATUS=([0]="1" [1]="0")` (rubash#1363),
            // a scalar cell as `declare -- PIPESTATUS="99"`, and a
            // valueless cell as its attribute string (`declare -r
            // PIPESTATUS` for a readonly declaration, `declare -a
            // PIPESTATUS` when created with -a). An absent cell is
            // not found. Every non-absent shape renders here: the
            // print fallback consults the table's static array mark
            // and would emit `-a` for all of them (rubash#1364).
            "PIPESTATUS" => {
                // Attribute flags in declaration_scalar_attrs order
                // (builtins/declare/output.rs): the static ARRAY mark
                // init sets names PIPESTATUS's nominal type, so the
                // table fallback would render `-a` for every shape —
                // only a live array (or the att_array valueless cell)
                // carries it in GNU (rubash#1363/#1364).
                let flag = |key: &str, letter: &'static str| -> &'static str {
                    if is_marked_var(&self.shell_state.env_vars, key, "PIPESTATUS") {
                        letter
                    } else {
                        ""
                    }
                };
                let iflag = flag(INTEGER_VARS, "i");
                let nflag = flag(NAMEREF_VARS, "n");
                let rflag = flag(READONLY_VARS, "r");
                let tflag = flag(TRACE_VARS, "t");
                let lflag = flag(LOWERCASE_VARS, "l");
                let uflag = flag(UPPERCASE_VARS, "u");
                let cflag = flag(CAPCASE_VARS, "c");
                match self.shell_state.pipestatus_shape {
                    crate::shell::state::PipestatusShape::LiveArray => {
                        // Real indices (rubash#1364 R3): a sparse
                        // cell declares as ([2]="0"), never renumbered.
                        let elements = self
                            .pipestatus_entries()
                            .iter()
                            .map(|(index, status)| {
                                format!("[{index}]={}", sh_double_quote_text(status))
                            })
                            .collect::<Vec<_>>()
                            .join(" ");
                        Some(format!(
                            "declare -a{rflag}{exported} PIPESTATUS=({elements})"
                        ))
                    }
                    crate::shell::state::PipestatusShape::Scalar => {
                        let flags =
                            format!("{iflag}{nflag}{rflag}{tflag}{exported}{lflag}{uflag}{cflag}");
                        let flags = if flags.is_empty() {
                            "--".to_string()
                        } else {
                            format!("-{flags}")
                        };
                        let value = self
                            .shell_state
                            .env_vars
                            .get("PIPESTATUS")
                            .cloned()
                            .unwrap_or_default();
                        Some(format!(
                            "declare {flags} PIPESTATUS={}",
                            sh_double_quote_text(&value)
                        ))
                    }
                    crate::shell::state::PipestatusShape::Valueless
                    | crate::shell::state::PipestatusShape::ValuelessArray => {
                        let aflag = if self.shell_state.pipestatus_shape
                            == crate::shell::state::PipestatusShape::ValuelessArray
                        {
                            "a"
                        } else {
                            ""
                        };
                        let flags = format!(
                            "{aflag}{iflag}{nflag}{rflag}{tflag}{exported}{lflag}{uflag}{cflag}"
                        );
                        let flags = if flags.is_empty() {
                            "--".to_string()
                        } else {
                            format!("-{flags}")
                        };
                        Some(format!("declare {flags} PIPESTATUS"))
                    }
                    crate::shell::state::PipestatusShape::Absent => None,
                }
            }
            "EPOCHSECONDS" | "EPOCHREALTIME" | "BASH_MONOSECONDS" | "LINENO" | "BASH_SUBSHELL"
            | "BASH_ARGV0" | "BASH_COMMAND" => {
                let flags = format!("{readonly}{exported}");
                let flags = if flags.is_empty() {
                    "--".to_string()
                } else {
                    format!("-{flags}")
                };
                Some(format!("declare {flags} {name}={quoted}"))
            }
            _ => None,
        }
    }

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
            bashpid: self.bashpid_value(),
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

    /// GNU shell.c:1635-1650 (shell_execscript): the synthetic bottom
    /// frames — FUNCNAME "main", the script's BASH_SOURCE entry, and
    /// BASH_LINENO "0" — are pushed ONLY when the shell reads a SCRIPT
    /// FILE. `bash -c` (error.c get_name_for_error reports dollar_vars[0])
    /// and stdin-script mode (`bash -s`, `bash < file`; shell.c:780-786
    /// read_from_stdin) never enter shell_execscript, so they have no main
    /// frame: probe 2026-09-27 — `bash -c 't2; ...'` → FUNCNAME=(t2),
    /// BASH_SOURCE=(bash), BASH_LINENO=(2), all empty at top level;
    /// `printf 'f\n' | bash -s` → FUNCNAME=(f), BASH_SOURCE=().
    pub(in crate::executor) fn has_script_main_frame(&self) -> bool {
        !self.shell_state.script_name_from_argv0
            && self
                .shell_state
                .env_vars
                .contains_key("__RUBASH_SCRIPT_NAME")
            && !self.shell_state.env_vars.contains_key("__RUBASH_IS_C")
            && !self
                .shell_state
                .env_vars
                .contains_key(crate::script_driver::READ_STDIN_MARKER)
    }

    /// rubash#3125: the bottom entry of a BASH_SOURCE stack is the
    /// `$0` seed only when it equals the seed value recorded at
    /// seeding time (`set_env(__RUBASH_SCRIPT_NAME)`). Seeding
    /// replaces the whole stack with one element and real frames only
    /// ever enter at index 0, so the seed — when one was installed —
    /// is always the bottom entry (`stack.last()`); a stack whose
    /// bottom differs from the recorded seed, or any stack in a
    /// session that never seeded (`bash_source_seed` is None, e.g.
    /// interactive), holds only real frames there.
    pub(in crate::executor) fn bash_source_bottom_is_seed(&self, stack: &[String]) -> bool {
        self.shell_state
            .bash_source_seed
            .as_ref()
            .is_some_and(|seed| stack.last().is_some_and(|bottom| bottom == seed))
    }

    /// GNU keeps a bottom BASH_LINENO frame of "0" for the main script frame
    /// in script-file mode only: dbg-support.tests reports
    /// BASH_LINENO=("0") at the top level and BASH_LINENO[3]=0 inside nested
    /// calls ("main called from ... at line 0"), while `bash -c` has no main
    /// frame and reports BASH_LINENO with no trailing "0" (probe
    /// 2026-09-27: "inner outer|bash bash|1 1"). The main script frame
    /// exists exactly when has_script_main_frame() is true.
    /// Effective BASH_ARGV contents: the extdebug call frames plus the
    /// bottom frame (the shell's own positional parameters, reversed)
    /// that GNU's init_bash_argv installs when the arrays materialize
    /// (variables.c get_bashargcv / execute_cmd.c:5337). The bottom
    /// frame's content depends on how the arrays materialized:
    /// startup / extdebug enable / a top-level read capture the
    /// then-current positional parameters, while a compat <= 44
    /// function entry installs an empty frame (see function entry).
    /// A top-level read before any materialization synthesizes the
    /// frame from the current positional window, mirroring GNU's
    /// read-time initialization at variable_context 0
    /// (variables.c get_bashargcv): GNU shows the bottom frame at
    /// the top level regardless of extdebug (oracle: script and -c,
    /// args X Y -> BASH_ARGC=(2), BASH_ARGV=(Y X)), while inside a
    /// function the arrays stay unmaterialized until a
    /// materializing call (rubash#1051, rubash#1110 item 4).
    pub(in crate::executor) fn bash_argv_view(&self) -> Vec<String> {
        let mut view = self.shell_state.bash_argv_stack.clone();
        // rubash#2058: fork-inherited frames sit beneath this shell's
        // own, exactly where GNU's fork left the parent's frames.
        if let Some(inherited) = &self.shell_state.inherited_fork_frames {
            view.extend(inherited.argv_frames.iter().cloned());
        }
        if let Some(bottom) = self.bash_arg_bottom_frame() {
            view.extend(bottom.iter().cloned());
        }
        view
    }

    /// Effective BASH_ARGC contents — one count per BASH_ARGV frame,
    /// the bottom frame's count last (see [`Self::bash_argv_view`]).
    pub(in crate::executor) fn bash_argc_view(&self) -> Vec<String> {
        let mut view = self.shell_state.bash_argc_stack.clone();
        if let Some(inherited) = &self.shell_state.inherited_fork_frames {
            view.extend(inherited.argc_frames.iter().cloned());
        }
        if let Some(bottom) = self.bash_arg_bottom_frame() {
            view.push(bottom.len().to_string());
        }
        view
    }

    /// GNU `init_bash_argv` (variables.c:5640-5650) for the `shopt -s
    /// extdebug` trigger (builtins/shopt.def:618-626
    /// `shopt_set_debug_mode`): enabling extdebug latches the
    /// BASH_ARGV/BASH_ARGC bottom frame from the positional parameters
    /// current at enable time (`save_bash_argv`/`push_args`,
    /// variables.c:5652-5690), and the latch
    /// (`bash_argv_initialized`) is never cleared by `shopt -u
    /// extdebug`, so the frame stays visible inside later function
    /// calls even with the option off again (rubash#2634). Unlike the
    /// read-time materialization in `bash_arg_bottom_frame`, this runs
    /// at any function depth — GNU's enable path has no
    /// `variable_context == 0` guard (that guard lives only in the
    /// `get_bashargcv` getter, variables.c:1656-1670), so an enable
    /// inside a function latches that call's arguments and the frame
    /// survives the return (oracle: `f(){ shopt -s extdebug; }; f a b`
    /// leaves a top-level `BASH_ARGC=([0]="2")`).
    pub(in crate::executor) fn init_bash_argv(&self) {
        // rubash#3909: GNU init_bash_argv (variables.c:5640-5650) is a
        // no-op once bash_argv_initialized is set — the flag, not the
        // frame, is the initialization record. Without this guard a
        // runtime `shopt -s extdebug` after startup arming would latch
        // an empty frame and the shell would show ([0]="0") where GNU
        // shows () (oracle: `-O extdebug -c 'shopt -u extdebug; shopt
        // -s extdebug; f(){ declare -p BASH_ARGC; }; f a'` -> ([0]="1")
        // with no bottom frame). The flag is set here whenever the init
        // actually runs, even when the frame is already installed.
        if self.shell_state.bash_argv_initialized.get() {
            return;
        }
        self.shell_state.bash_argv_initialized.set(true);
        if self.shell_state.bash_arg_bottom.borrow().is_none() {
            *self.shell_state.bash_arg_bottom.borrow_mut() = Some(
                self.shell_state
                    .positional_window()
                    .iter()
                    .rev()
                    .cloned()
                    .collect(),
            );
        }
    }

    /// rubash#3909: the startup arming marker for `bash_argv_initialized`
    /// (variables.c:5640-5650). Called by the startup extdebug arming
    /// sites — `-O extdebug` / `--debug` in main.rs, the shopt_flags and
    /// `--debug` arms in invocation.rs, `Session::set` in api/views.rs —
    /// which all run before any positional binding, mirroring GNU's
    /// run_shopt_alist (shell.c:576): at that point the arrays do not
    /// exist yet, so GNU's init sets the flag without pushing a frame.
    /// It deliberately does NOT live in `set_shopt_option`: that funnel
    /// also serves the runtime `shopt -s extdebug` builtin, whose hook
    /// (option_builtins.rs, rubash#3427) calls `init_bash_argv` right
    /// after — a flag set inside the setter would make that init a
    /// no-op and the runtime enable would never latch its frame
    /// (rubash#2634 `seed_on_off_in_function` would go () instead of
    /// ([0]="0")). The flag is never cleared.
    pub fn mark_bash_argv_initialized(&self) {
        self.shell_state.bash_argv_initialized.set(true);
    }

    /// rubash#3909: GNU `bind_args` (shell.c:1504-1529), the startup
    /// latch. Called immediately after each startup positional binding
    /// (main.rs `-c` / `-s` / script-file arms, invocation.rs respawn
    /// arm): when extdebug is currently on and the bound window is
    /// non-empty, install the window (reversed) as the BASH_ARGV
    /// bottom frame and set `bash_argv_initialized`, exactly as
    /// bind_args does (`if (args) { remember_args (...); if
    /// (debugging_mode) { push_args (...); bash_argv_initialized = 1;
    /// } }`). The empty-window early return is the `if (args)` gate:
    /// with no args there is nothing to push and the flag alone (set
    /// by the arming site) records the initialization, so a later
    /// top-level read shows () instead of synthesizing ([0]="0").
    /// Must NOT be called from the shared `set_positional_params`
    /// (its other callers — the `set` builtin, function calls,
    /// `source` args — rebind mid-flight) and must NOT be called
    /// before the binding (the window would be unbound).
    pub fn latch_bash_argv_after_startup_bind(&self) {
        if self.shell_state.bash_arg_bottom.borrow().is_some() {
            return;
        }
        if !crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "extdebug") {
            return;
        }
        if self.shell_state.positional_window().is_empty() {
            return;
        }
        *self.shell_state.bash_arg_bottom.borrow_mut() = Some(
            self.shell_state
                .positional_window()
                .iter()
                .rev()
                .cloned()
                .collect(),
        );
        self.shell_state.bash_argv_initialized.set(true);
    }

    /// The installed BASH_ARGV bottom frame, or None while the arg
    /// arrays have never materialized. A read at the top level
    /// materializes the frame on the spot, exactly like variables.c
    /// get_bashargcv (variable_context == 0 && debugging_mode == 0 ->
    /// init_bash_argv): the frame captures the positional parameters
    /// current at that first read and persists for the shell's
    /// lifetime, so a later function entry (even a compat <= 44 one,
    /// whose own init is then a no-op) observes the same frame.
    /// Inside a function an unmaterialized array stays unmaterialized.
    fn bash_arg_bottom_frame(&self) -> Option<Vec<String>> {
        if let Some(bottom) = self.shell_state.bash_arg_bottom.borrow().as_ref() {
            return Some(bottom.clone());
        }
        // rubash#3909: the third state. When bash_argv_initialized is
        // set but no frame was installed (startup extdebug with no
        // args, or a runtime re-enable after startup arming), the
        // arrays are initialized-but-empty: GNU's get_bashargcv
        // (variables.c:1656-1670) initializes only when the flag is
        // clear, so a top-level read shows () and must NOT synthesize
        // a ([0]="0") frame from the live window. The flag is never
        // cleared, so this guard also blocks synthesis after a later
        // `set --` rebind (oracle: `-O extdebug -c 'shopt -u extdebug;
        // set -- p q; declare -p BASH_ARGC'` -> ()).
        if self.shell_state.bash_argv_initialized.get() {
            return None;
        }
        if self.shell_state.function_depth > 0 {
            return None;
        }
        // rubash#2058: a respawn child born inside the parent's
        // function context inherits the unmaterialized state too —
        // variables.c:1656 get_bashargcv initializes only at
        // variable_context == 0, and the fork preserved the context
        // even though this child's own depth reads 0.
        if self
            .shell_state
            .inherited_fork_frames
            .as_ref()
            .is_some_and(|frames| frames.in_function)
        {
            return None;
        }
        let frame: Vec<String> = self
            .shell_state
            .positional_window()
            .iter()
            .rev()
            .cloned()
            .collect();
        *self.shell_state.bash_arg_bottom.borrow_mut() = Some(frame.clone());
        Some(frame)
    }

    pub(in crate::executor) fn bash_lineno_view(&self) -> Vec<String> {
        let mut stack = self.shell_state.bash_lineno_stack.clone();
        if self.has_script_main_frame() && stack.last().map(String::as_str) != Some("0") {
            stack.push("0".to_string());
        }
        // rubash#2058: fork-inherited call lines beneath this shell's
        // own (the inherited view already carries its trailing "0").
        if let Some(inherited) = &self.shell_state.inherited_fork_frames {
            stack.extend(inherited.linenos.iter().cloned());
        }
        stack
    }

    /// Direct element-list view of the six dynamic stack arrays, mirroring
    /// exactly what the matching `parameter_array_storage` arms render —
    /// WITHOUT the storage-string round trip. GNU maintains BASH_LINENO,
    /// BASH_SOURCE, FUNCNAME, BASH_ARGV and BASH_ARGC as real ARRAY objects
    /// (variables.c INIT_DYNAMIC_VAR / push_call_frame), so an element read
    /// `${BASH_LINENO[$i]}` is an O(1) `array_reference` (array.c) — GNU
    /// never re-renders the whole array per subscript. rubash's scalar
    /// table stores these arrays only as rendered storage strings, so every
    /// indexed read, length read or set-ness test rebuilt and re-parsed the
    /// full `[0]=v [1]=v ...` text — measured at ~50µs per read under a
    /// DEBUG trap (bats' `bats_capture_stack_trace` reads three of these
    /// arrays per stack frame per firing; rubash#375). This view feeds the
    /// read-only fast paths; every writer still goes through the storage
    /// form, so the two representations cannot diverge (the view is rebuilt
    /// from the same live stacks on every call — content parity is by
    /// construction, not by cache).
    ///
    /// Returns None for names that are NOT one of the six dynamic stack
    /// arrays (or when nameref resolution fails, mirroring
    /// `parameter_array_storage`'s `resolved_variable_name` gate).
    pub(in crate::executor) fn dynamic_stack_array_values(
        &self,
        name: &str,
    ) -> Option<Vec<String>> {
        let name = self.resolved_variable_name(name)?;
        // rubash#3534: a stack name severed by UNSET_DYNAMIC_VARS -
        // a lifetime `unset` (variables.c:3839), or an imported cell
        // preserved as an ordinary scalar at init (variables.c:
        // 1255-1277) - is no longer a dynamic stack array: every
        // consumer of this view must fall through to the plain cell
        // (or its absence), exactly as for any ordinary name. The
        // FUNCNAME joins the gate as well: its in-view arm renders
        // the marked state as an empty array for frame composition,
        // but a severed name with a surviving scalar cell (the
        // imported case) must read as that scalar here too - and for
        // a genuinely unbound name None and an empty view are
        // indistinguishable to every caller audited for this gate.
        if matches!(
            name.as_str(),
            "BASH_ARGC" | "BASH_ARGV" | "BASH_LINENO" | "BASH_SOURCE" | "FUNCNAME"
        ) && is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, &name)
        {
            return None;
        }
        let values = match name.as_str() {
            "PIPESTATUS" => self.pipestatus_values(),
            "FUNCNAME" => {
                // Same att_invisibility as the storage arm
                // (variables.c:1812 make_funcname_visible): outside any
                // function the whole array reads as unset. `unset FUNCNAME`
                // unbinds the cell and function entry never re-creates it
                // (rubash#541).
                // rubash#2058: a respawn child born inside the parent's
                // function context reads as inside those frames too —
                // the fork preserved them even though this child's own
                // depth is 0.
                let inherited = self.shell_state.inherited_fork_frames.as_ref();
                let inherited_names: &[String] = inherited
                    .map(|frames| frames.function_names.as_slice())
                    .unwrap_or(&[]);
                // rubash#2482: a fatal ExitCode unwind leaks its frames
                // onto the stack (see shell/state.rs) — GNU's
                // make_funcname_visible clear (execute_cmd.c:5167)
                // sits on the epilogue path the longjmp skips, so the
                // array stays visible at depth 0 while leaked frames
                // remain (the EXIT trap reads them).
                if (self.shell_state.function_depth == 0
                    && inherited_names.is_empty()
                    && self.shell_state.exit_unwind_leaked_frames.get() == 0)
                    || is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, "FUNCNAME")
                {
                    Vec::new()
                } else {
                    let mut stack = self.shell_state.function_name_stack.clone();
                    stack.extend(inherited_names.iter().cloned());
                    let has_main = self.has_script_main_frame()
                        || inherited.is_some_and(|frames| frames.has_main_frame);
                    if has_main
                        && !stack.is_empty()
                        && stack.last().map(String::as_str) != Some("main")
                    {
                        stack.push("main".to_string());
                    }
                    stack
                }
            }
            // rubash#1110 item 4 + rubash#1051: execute_cmd.c's
            // push_args runs only in debugging_mode, so without
            // extdebug no call frame is ever pushed; the view still
            // shows the bottom frame once the arrays materialize
            // (a compat <= 44 call materializes it — see function
            // entry), which is why BASH_ARGV reads empty in an
            // arg-less shell at compat <= 44 without extdebug while
            // BASH_ARGC reads (0).
            "BASH_ARGV" => self.bash_argv_view(),
            "BASH_ARGC" => self.bash_argc_view(),
            "BASH_LINENO" => self.bash_lineno_view(),
            "BASH_SOURCE" => {
                let mut stack = self.shell_state.bash_source_stack.clone();
                // Without a main frame (`bash -c`, stdin scripts) the
                // script-name bottom entry installed with $0 is not a
                // BASH_SOURCE frame (see the storage arm's probe note).
                // rubash#2058: a respawn child of a script parent holds
                // only real frames in its raw stack (no $0 entry is
                // installed on the respawn birth path), so the pop must
                // not eat one; the inherited view — already rendered
                // by the parent — goes beneath the child's own frames.
                // rubash#3125: pop the bottom entry only when it
                // really is the recorded seed — an interactive session
                // never seeds, so its bottom entry is a real
                // sourced-file frame and must survive.
                let inherited = self.shell_state.inherited_fork_frames.as_ref();
                let inherited_main = inherited.is_some_and(|frames| frames.has_main_frame);
                if !self.has_script_main_frame()
                    && !inherited_main
                    && self.bash_source_bottom_is_seed(&stack)
                {
                    stack.pop();
                }
                if let Some(inherited) = inherited {
                    stack.extend(inherited.sources.iter().cloned());
                }
                stack
            }
            _ => return None,
        };
        Some(values)
    }

    /// Element 0 of the composed BASH_SOURCE view - the only element
    /// the per-command error-file stamp (current_error_file_name)
    /// reads. The general view (dynamic_stack_array_values) clones
    /// the whole source stack plus the fork-inherited sources on
    /// every call, and the stamp runs on EVERY command dispatch
    /// (rubash#4324 C2). Real frames only ever enter at index 0 and
    /// the seed pop only ever removes the LAST entry, so element 0
    /// is decided by the first one or two slots alone:
    /// - two or more own frames: element 0 is the innermost frame;
    /// - exactly one own frame: it is element 0 unless the seed pop
    ///   removes it, in which case the innermost inherited source is;
    /// - no own frames: the innermost inherited source, if any.
    ///   The nameref and UNSET_DYNAMIC_VARS gates are the same ones
    ///   the general view applies; a name that resolves AWAY from
    ///   BASH_SOURCE keeps the general path, which stays the single
    ///   implementation for every other shape.
    pub(in crate::executor) fn bash_source_first_value(&self) -> Option<std::borrow::Cow<'_, str>> {
        use std::borrow::Cow;
        match self.nameref_resolution("BASH_SOURCE") {
            NamerefResolution::Target(target) => {
                if target != "BASH_SOURCE" {
                    return self
                        .dynamic_stack_array_values("BASH_SOURCE")
                        .and_then(|view| view.into_iter().next())
                        .map(Cow::Owned);
                }
            }
            NamerefResolution::Circular | NamerefResolution::MaxDepth => return None,
            NamerefResolution::Unresolved | NamerefResolution::NotNameref => {}
        }
        if is_marked_var(
            &self.shell_state.env_vars,
            UNSET_DYNAMIC_VARS,
            "BASH_SOURCE",
        ) {
            return None;
        }
        let stack = &self.shell_state.bash_source_stack;
        let inherited = self.shell_state.inherited_fork_frames.as_ref();
        match stack.len() {
            2.. => stack.first().map(|name| Cow::Borrowed(name.as_str())),
            1 => {
                let inherited_main = inherited.is_some_and(|frames| frames.has_main_frame);
                if !self.has_script_main_frame()
                    && !inherited_main
                    && self.bash_source_bottom_is_seed(stack)
                {
                    inherited.and_then(|frames| {
                        frames
                            .sources
                            .first()
                            .map(|name| Cow::Borrowed(name.as_str()))
                    })
                } else {
                    stack.first().map(|name| Cow::Borrowed(name.as_str()))
                }
            }
            _ => inherited.and_then(|frames| {
                frames
                    .sources
                    .first()
                    .map(|name| Cow::Borrowed(name.as_str()))
            }),
        }
    }

    /// The scalar an operator test fetches for a bare dynamic stack
    /// array name: element 0 of the composed view, or None when the
    /// view has no element 0. GNU subst.c:10131 (parameter_brace_expand)
    /// sets var_is_set = (temp != NULL) where temp is the
    /// get_string_value fetch — element 0 of the ARRAY object
    /// (variables.c:1892 init_dynamic_array_var) — so an empty array
    /// (all five stack arrays under `bash -c` before any function call)
    /// is UNSET for `-`/`+`/`?`, never set-but-empty (rubash#2334).
    /// This is the same bound-ness `nounset_variable_bound` already
    /// applies for the nounset scan. PIPESTATUS is excluded: its sparse
    /// cell keeps its own element-0-by-index fetch (rubash#1364).
    /// A name severed by UNSET_DYNAMIC_VARS (either a lifetime `unset`
    /// per variables.c:3839 unbind_variable, or an imported scalar cell
    /// preserved at init per variables.c:1255-1277) is no longer a
    /// dynamic stack array and returns None so the caller falls through
    /// to the plain cell or its absence (rubash#4062). The outer Option
    /// is the applicability verdict: None means the name is not one of
    /// the live five stack arrays (the caller falls through to the
    /// generic fetches); Some(fetch) means the stack-array fetch DECIDES
    /// the value — fetch itself is None when element 0 is absent.
    pub(in crate::executor) fn dynamic_stack_array_scalar(
        &self,
        name: &str,
    ) -> Option<Option<String>> {
        let resolved = self.resolved_variable_name(name)?;
        if !matches!(
            resolved.as_str(),
            "BASH_SOURCE" | "BASH_LINENO" | "FUNCNAME" | "BASH_ARGV" | "BASH_ARGC"
        ) {
            return None;
        }
        if is_marked_var(&self.shell_state.env_vars, UNSET_DYNAMIC_VARS, &resolved) {
            return None;
        }
        Some(
            self.dynamic_stack_array_values(&resolved)
                .and_then(|values| values.into_iter().next()),
        )
    }

    /// `${name[@]}` / `${name[*]}` joined read of a dynamic stack array —
    /// the fast twin of `parameter_array_storage` + `join_array_parameter_
    /// values` for the six dynamic names: normalize each element (the
    /// storage round trip's unquote/normalize pass is identity on the raw
    /// view values) and join with the same `[@]`-space / `[*]`-IFS[0]
    /// rule (`join_expanded_array_values`). `expression` carries the
    /// `[@]`/`[*]` suffix, like every existing join call site. Returns
    /// None when the base name is not one of the six dynamic arrays.
    pub(in crate::executor) fn dynamic_array_joined(&self, expression: &str) -> Option<String> {
        let array_name = expression
            .strip_suffix("[@]")
            .or_else(|| expression.strip_suffix("[*]"))?;
        let values = self.dynamic_stack_array_values(array_name)?;
        let values = values
            .into_iter()
            .map(normalize_array_expanded_value)
            .collect::<Vec<_>>();
        Some(self.join_expanded_array_values(values, expression))
    }

    /// Whether `name` is one of the frame-stack array carriers whose
    /// storage dynamic_stack_array_values composes live (rubash#2710).
    pub(in crate::executor) fn is_frame_array_carrier(name: &str) -> bool {
        matches!(
            name,
            "FUNCNAME" | "BASH_SOURCE" | "BASH_LINENO" | "BASH_ARGC" | "BASH_ARGV"
        )
    }

    /// An env map overlaid with the composed frame-array storage for
    /// the given `-v` operand bases, for consumers whose lookup
    /// contract is env-only (builtins::test::variable_is_set): GNU
    /// test.c:650-677 `-v` runs find_variable over the LIVE array
    /// cells, but the carriers' env cells are refreshed only at frame
    /// push/pop (and FUNCNAME's is not materialized at all), so the
    /// bare map answers stale or blind (rubash#2710). The overlay
    /// inserts the composed storage in the same serialized form the
    /// cells themselves carry, so every branch of the env-only lookup
    /// (whole-name, [n], [@]) adjudicates it identically. None when no
    /// base is a carrier — the caller keeps borrowing the live map, so
    /// ordinary `-v` operands pay nothing.
    pub(in crate::executor) fn env_with_frame_arrays(
        &self,
        bases: &[&str],
    ) -> Option<crate::shell::var_table::VarTable> {
        let mut overlaid: Option<crate::shell::var_table::VarTable> = None;
        for base in bases {
            if !Self::is_frame_array_carrier(base) {
                continue;
            }
            let Some(values) = self.dynamic_stack_array_values(base) else {
                continue;
            };
            let map = overlaid.get_or_insert_with(|| self.shell_state.env_vars.clone());
            map.insert((*base).to_string(), format_indexed_array_values(values));
        }
        overlaid
    }
}
