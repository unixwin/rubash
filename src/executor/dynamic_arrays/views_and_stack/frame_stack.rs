mod stack_views;

use super::*;

impl Executor {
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
}
