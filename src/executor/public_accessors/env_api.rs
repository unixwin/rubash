//! Public environment mutation and lookup entrypoints on `Executor`.

use super::super::{
    is_marked_var, is_valid_process_env, push_session_env, remove_session_env,
    safe_temp_dir_string, set_session_env, store_indexed_array_state, Executor,
};

impl Executor {
    pub fn set_env(&mut self, name: &str, value: &str) {
        let value = if name == "TMPDIR" && value.contains('\0') {
            safe_temp_dir_string()
        } else {
            value.to_string()
        };
        // rubash#4641: the #175 shell-form PATH contract holds at every
        // boundary that hands the engine foreign PATH text, not only the
        // process import in `Executor::new`. Host faces land here —
        // `SessionBuilder::env` seeds and the host cwd/PATH syncs through
        // `VariablesView::set` (`session.variables().set("PATH", ..)`) —
        // and the niu host hands the process block's spelling: `;`-separated
        // drive-letter text. Stored verbatim, that clobbered the import's
        // normalized value and scripts saw `$PATH` in Windows form again
        // (autoconf's `:`-split PATH search and ltmain func_path_progs
        // broke exactly as in #175). Normalize with the same
        // `process_path_to_shell` the import boundary uses — one source of
        // truth for the shell-visible PATH spelling. Idempotent, so a host
        // that already speaks shell form (and the engine's own normalized
        // value written back) passes byte-identical. The raw Windows
        // spelling stays recoverable where it is needed: native children
        // are materialized at the spawn boundary
        // (`child_env_value` -> `shell_path_to_process`), and the process
        // environment block itself is host-owned and untouched by the
        // engine (rubash#4205).
        #[cfg(windows)]
        let value = if name.eq_ignore_ascii_case("PATH") {
            crate::executor::path::process_path_to_shell(&value)
        } else {
            value
        };
        self.shell_state
            .env_vars
            .insert(name.to_string(), value.clone());
        // rubash#2130: the invocation-shape carriers write through
        // to the typed invocation state, so every host seed that
        // worked through this funnel keeps deciding the shape —
        // while the table entry alone (a script assignment writes
        // the store through the assignment machinery, not here)
        // no longer does. See shell/state.rs on the fields.
        match name {
            "__RUBASH_INTERACTIVE" => {
                self.shell_state.invocation_interactive = value == "1";
                // rubash#2961: startup seeds forced_interactive from
                // the invocation shape (shell.c) — the same fact,
                // before any change_flag write can move it.
                self.shell_state.forced_interactive = value == "1";
            }
            "__RUBASH_LOGIN_SHELL" => {
                self.shell_state.invocation_login = value == "1";
            }
            _ => {}
        }
        if is_valid_process_env(name, &value) {
            // G-03 / rubash#4205: a host-directed write is this lineage's
            // own session-env write, exactly like remove_env's — set_env
            // is called between runs, when another lineage may be the
            // thread's ambient view, so it pushes this executor's view
            // explicitly. (Before G-03 the write escaped to the process
            // block and was imported by every later Executor in the
            // process: the __RUBASH_IS_C / __RUBASH_INTERACTIVE protocol
            // markers became a later session's invocation context.)
            let _session_env_guard = push_session_env(&self.session_env);
            set_session_env(name, &value);
        }
        // Keep the shell-variable view in sync with the environment mirror.
        // `shell_state.variables` is seeded from `env_vars` at `Executor::new`
        // (init.rs `from_environment`), so every exported env var also exists
        // as a scalar shell variable. `set_env` only updated `env_vars`, which
        // made `$VAR` (shell_variable_value reads shell_state first) return a
        // stale value while tilde/`home_value` (reads env_vars) returned the
        // new one — the `$HOME` vs `~` inconsistency (niubash issue #90) and the
        // same class of bug that PWD/OPTIND/export already paper over with
        // manual syncs. Update the scalar in place so attributes (readonly,
        // integer, exported, case-mod) are preserved; arrays/assoc and absent
        // variables are left untouched, matching the existing sync sites.
        if let Some(variable) = self.shell_state.variables.get_mut(name) {
            if let crate::shell::ShellValue::Scalar(current) = &mut variable.value {
                *current = value.clone();
            }
        }
        // rubash#3534: a BASH_SOURCE name severed at import
        // (UNSET_DYNAMIC_VARS) holds an imported scalar cell; GNU
        // variables.c init_dynamic_array_var returns the imported cell
        // as-is and never installs an array object over it. The seed
        // stores below would overwrite that cell (typed cell and env
        // mirror alike), so they are skipped while the mark stands;
        // the bash_source_stack / bash_source_seed records still run.
        let bash_source_import_severed = is_marked_var(
            &self.shell_state.env_vars,
            crate::executor::UNSET_DYNAMIC_VARS,
            "BASH_SOURCE",
        );
        if name == "__RUBASH_IS_C" {
            // GNU: a `-c` command string has no script file, so BASH_SOURCE
            // starts as a set-but-EMPTY array; only function entry pushes
            // the $0 operand (via current_bash_source's fallback). The
            // __RUBASH_SCRIPT_NAME installed for the same invocation
            // carries that $0 operand and seeded the stack when it was set
            // (the name is set before IS_C at every startup site —
            // invocation.rs / main.rs); the STORED array is emptied here
            // (rubash#1306). The stack seed itself must SURVIVE: the
            // BASH_SOURCE view pops the bottom seed when there is no main
            // frame, and function entry reads the seed through
            // current_bash_source — clearing the stack made the first
            // function's own frame the bottom entry, so the view popped
            // it and in-function BASH_SOURCE read empty (integration
            // fixup; cli_tests function_call_stack_* encode the GNU
            // shape). The SCRIPT_NAME branch below guards the reverse
            // seeding order.
            if !bash_source_import_severed {
                store_indexed_array_state(
                    &mut self.shell_state,
                    "BASH_SOURCE",
                    Vec::<String>::new(),
                );
            }
        }
        if name == "__RUBASH_SCRIPT_NAME" {
            let source_value = if self
                .shell_state
                .env_vars
                .get("__RUBASH_TOP_LEVEL_NAME")
                .is_some_and(|name| name.rsplit(['/', '\\']).next() == Some("bashdb-generated"))
                && !value.starts_with('/')
            {
                std::fs::canonicalize(self.resolve_shell_path(&value))
                    .ok()
                    .map(|path| Self::debugger_source_path(&path))
                    .unwrap_or_else(|| value.clone())
            } else {
                value.clone()
            };
            // GNU evalfile.c:253 pushes the sourced file onto BASH_SOURCE
            // instead of resetting the stack: inside `source file`, frames for
            // the sourcing function and the main script stay visible
            // (dbg-support.sub traces "FUNCNAME[1]: source called from
            // ./dbg-support.tests"), so only a top-level script-name change
            // (startup, -c, bashdb launcher) rebinds BASH_SOURCE.
            if self.shell_state.env_vars.contains_key("__RUBASH_IN_SOURCE") {
                if !bash_source_import_severed {
                    let values = self.shell_state.bash_source_stack.clone();
                    store_indexed_array_state(&mut self.shell_state, "BASH_SOURCE", values);
                }
                return;
            }
            self.shell_state.script_name_from_argv0 = false;
            if self.shell_state.env_vars.contains_key("__RUBASH_IS_C") {
                // `-c` invocation (host seeded IS_C before the name):
                // BASH_SOURCE stays the set-but-empty array (rubash#1306),
                // but the stack still takes the $0 seed (see the IS_C
                // branch above for why the seed must survive).
                // rubash#3125: record the seed so the BASH_SOURCE
                // views only ever pop a bottom entry that really is
                // this seed.
                self.shell_state.bash_source_stack = vec![source_value.clone()];
                self.shell_state.bash_source_seed = Some(source_value.clone());
                if !bash_source_import_severed {
                    store_indexed_array_state(
                        &mut self.shell_state,
                        "BASH_SOURCE",
                        Vec::<String>::new(),
                    );
                }
                return;
            }
            // rubash#3125: record the seed alongside the stack
            // (see the field doc on `bash_source_seed`).
            self.shell_state.bash_source_stack = vec![source_value.clone()];
            self.shell_state.bash_source_seed = Some(source_value.clone());
            if !bash_source_import_severed {
                store_indexed_array_state(&mut self.shell_state, "BASH_SOURCE", vec![source_value]);
            }
        }
    }

    /// rubash#4569: record `SessionBuilder::argv0` as the session's
    /// `$0`/diagnostic-prefix identity without claiming a script-file
    /// `main` frame. The stored `BASH_SOURCE` array stays empty while the
    /// bottom seed remains on `bash_source_stack`, matching `-c` and stdin.
    pub(crate) fn set_argv0_identity(&mut self, argv0: &str) {
        self.set_env("__RUBASH_SCRIPT_NAME", argv0);
        self.shell_state.script_name_from_argv0 = true;
        let bash_source_import_severed = is_marked_var(
            &self.shell_state.env_vars,
            crate::executor::UNSET_DYNAMIC_VARS,
            "BASH_SOURCE",
        );
        if !bash_source_import_severed {
            store_indexed_array_state(&mut self.shell_state, "BASH_SOURCE", Vec::<String>::new());
        }
    }

    pub fn export_env(&mut self, name: &str, value: &str) {
        self.set_env(name, value);
        self.mark_exported(name);
    }

    pub fn unset_env(&mut self, name: &str) {
        self.remove_env(name);
    }

    /// Enable or disable a dispatch builtin without executing shell source.
    /// This allows embedding hosts to apply policy defaults before startup files.
    pub fn set_builtin_disabled(&mut self, name: &str, disabled: bool) {
        crate::builtins::enable::set_disabled(&mut self.shell_state.env_vars, name, disabled);
    }

    pub fn remove_env(&mut self, name: &str) {
        self.shell_state.env_vars.remove(name);
        // rubash#2130: write-through counterpart of set_env's —
        // removing a shape carrier clears the typed state.
        match name {
            "__RUBASH_INTERACTIVE" => {
                self.shell_state.invocation_interactive = false;
                // rubash#2961: removal counterpart of the set_env
                // seed above.
                self.shell_state.forced_interactive = false;
            }
            "__RUBASH_LOGIN_SHELL" => self.shell_state.invocation_login = false,
            "__RUBASH_SCRIPT_NAME" => self.shell_state.script_name_from_argv0 = false,
            _ => {}
        }
        // G-03 / rubash#4205: a host-directed removal is still this
        // lineage's own session-env write — recorded in its view only.
        let _session_env_guard = push_session_env(&self.session_env);
        remove_session_env(name);
    }

    pub fn get_env(&self, name: &str) -> Option<&str> {
        self.shell_state.env_vars.get(name).map(|s| s.as_str())
    }
}
