use super::*;

impl ShellInvocation {
    /// Apply invocation options when startup files have already run, or when
    /// the host does not run startup files. Hosts with startup files must use
    /// `apply_to_executor_before_startup`, run startup, then `finish_startup`.
    pub fn apply_to_executor(&self, executor: &mut Executor) -> Result<(), String> {
        self.apply_to_executor_before_startup(executor)?;
        self.finish_startup(executor);
        Ok(())
    }

    /// Apply options without activating invocation restrictions during startup.
    /// GNU shell.c:679-744 main saves -r across run_startup_files and activates
    /// it afterward through maybe_make_restricted (shell.c:1278).
    pub fn apply_to_executor_before_startup(&self, executor: &mut Executor) -> Result<(), String> {
        if self.interactive {
            executor.set_shopt_option("expand_aliases", true);
        }
        // shell.c:497-503: --login/-l flips LOGIN_SHELL so the `logout`
        // builtin and exit path see a login shell. GNU also reports the
        // login_shell shopt as on (frameworks probe `shopt -q
        // login_shell`); mark_login_shell keeps shopt and carrier together.
        if self.login {
            executor.mark_login_shell();
        }
        for (name, enabled) in &self.shell_flags {
            if !executor.is_shell_option(name) {
                return Err(format!("{name}: invalid shell option name"));
            }
            // posix flips (with the set_posix_mode walk and the
            // __RUBASH_POSIX_MODE sync) live in set::set_shell_option.
            executor.set_shell_option(name, *enabled);
        }
        if let Some(_recreate) = self.list_shell_options {
            // GNU shell.c:933-938: `-o`/`+o` with no operand printed the
            // set -o table during option parsing (options.c
            // print_all_shell_options) and parsing continued. The shell
            // flags parsed before the request are already applied above, so
            // the table renders their live state exactly as GNU's
            // left-to-right walk does; `+o` selects the recreate list.
            let _ = self.write_shell_options_listing(executor, &mut std::io::stdout());
        }
        for (name, enabled) in &self.shopt_flags {
            if !executor.set_shopt_option(name, *enabled) {
                return Err(format!("{name}: invalid shell option name"));
            }
            // rubash#3909: startup arming of extdebug sets
            // bash_argv_initialized before any positional binding
            // (shell.c:576 run_shopt_alist) — see
            // mark_bash_argv_initialized.
            if name.as_str() == "extdebug" && *enabled {
                executor.mark_bash_argv_initialized();
            }
        }
        if let Some(_recreate) = self.list_shopt_options {
            // rubash#780: the `-o` sibling. The `-O`/`+O` pairs parsed
            // before the argument-less request are applied just above, so
            // the table renders their live state exactly as GNU's
            // left-to-right walk does; `+O` selects the recreate list
            // (`shopt -s|-u name`).
            let _ = self.write_shopt_options_listing(executor, &mut std::io::stdout());
        }
        if self.interactive {
            // rubash#2948 face C: GNU runs initialize_job_control at
            // startup for interactive shells (shell.c:1969, before
            // run_startup_files), and jobs.c:4869 makes the monitor
            // letter its result. A library one-shot form (a host's
            // `-i -c` / `-i script` route) reaches no other
            // establishment site — the binary's apply_startup_job_
            // control is main.rs-only and the stdin reader never runs
            // — so the establishment belongs to the invocation
            // application itself: every host that applies an
            // interactive invocation gets it. It runs AFTER the flag
            // applications above on purpose: the funnel's decision
            // overrides the raw -m/+m transports exactly as
            // initialize_job_control overrides jobs_m_flag, and
            // because this face is the before-startup phase, a
            // startup file's `set ±m` still wins afterward.
            crate::script_driver::establish_interactive_job_control(executor);
        }
        // niu extension (GNU shell.c:255's `debugging` variable is
        // write-only in bash — nothing reads it — so the name carries no
        // observable GNU behavior to conflict with): --debug arms extdebug
        // from the first command, the DEBUG-trap substrate a script
        // debugger needs when it cannot edit the script. rubash#497's
        // native debugger builds on the same gate predicate and upgrades
        // this meaning in place.
        if self.debug {
            executor.set_shopt_option("extdebug", true);
            // rubash#3909: startup arming — see
            // mark_bash_argv_initialized.
            executor.mark_bash_argv_initialized();
        }
        if self.debugger {
            // GNU shell.c:257: --debugger sets debugging_mode only; the
            // bashdb starter file runs at startup (main.rs start_debugger)
            // and a missing starter clears the mode (shell.c:1547-1566).
            // The flag itself never touches extdebug.
            executor.set_env("__RUBASH_DEBUGGER_MODE", "1");
        }
        if self.posix {
            executor.set_shell_option("posix", true);
        }
        if let Some(name) = &self.command_name {
            // GNU shell.c:523-528: the operand after the -c command string
            // becomes dollar_vars[0]; BASH_ARGV0 mirrors it (variables.c).
            // Hosts like niu pre-seed BASH_ARGV0 with their own name, so the
            // explicit operand must overwrite it or `$0` keeps the host name.
            // rubash#3105: the operand is host-supplied RAW data seeding a
            // shell-visible variable — entry-encode it (the reader-name
            // carrier keeps the raw spelling).
            executor.set_env("__RUBASH_SCRIPT_NAME", name);
            executor.set_env(
                "BASH_ARGV0",
                &crate::executor::substitution_metadata::entry_encode_value_text(name),
            );
        } else if self.command.is_some() && executor.get_env("__RUBASH_SCRIPT_NAME").is_none() {
            // GNU error.c:88-120 get_name_for_error: a `-c` string's
            // BASH_SOURCE[0] is empty, so diagnostics report
            // dollar_vars[0] — the invocation name verbatim. Mirror
            // main.rs's twin site (rubash#2714, #3355): seed the
            // reader-name carrier from the BASH_ARGV0 the host
            // pre-seeded with its own name, NOT the literal "bash"
            // this used to plant (rubash#3255) — a host (niu-class)
            // driving `-c` under a renamed argv[0] otherwise gets its
            // diagnostics named "bash". A present-but-empty $0 stays
            // empty (get_name_for_error stops at dollar_vars[0]
            // itself), so it leaves the carrier unset; only the
            // no-carrier-at-all case (library host / argc==0) takes
            // PROGRAM. Internal respawns (coproc / async `&` children)
            // carry the parent's script name through init.rs — GNU's
            // forked subshell keeps $0, so do not clobber it here.
            // Owned copy: get_env borrows the executor, set_env needs
            // it mutably.
            let invocation_name: Option<String> =
                executor.get_env("BASH_ARGV0").map(str::to_string);
            match invocation_name.as_deref() {
                Some(value) if !value.is_empty() => {
                    executor.set_env("__RUBASH_SCRIPT_NAME", value);
                }
                Some(_) => {}
                None => {
                    executor.set_env("__RUBASH_SCRIPT_NAME", "bash");
                }
            }
        }
        if self.command.is_some() {
            executor.set_env("__RUBASH_IS_C", "1");
        }
        if self.read_stdin {
            // rubash#591: flags.c:294-306 which_set_flags shows `s` in `$-`
            // while GNU's read_from_stdin (shell.c:301) is set, and
            // shell.c:928 records the explicit -s at option-parse time. The
            // engine's own drivers arm the marker inside run_stdin_script /
            // run_interactive_stdin; a library host (niu) drives the stdin
            // script through its own reader after this shared invocation
            // surface, so the marker must be armed here too — an explicit
            // -s keeps the `s` in `$-` whatever driver serves the input.
            // Like the C global it never reaches child processes (the
            // `__RUBASH_` env filter).
            executor.set_env(crate::script_driver::READ_STDIN_MARKER, "1");
        }
        // rubash#2032: an internal respawn's birth seed carries the
        // fork-inherited positional window (Executor::new consumed
        // POSITIONAL_PARAMS_TRANSPORT); the respawn argv is just
        // `-c source`, so this invocation's empty parameter list must
        // not clear the seed. An invocation that DOES carry parameters
        // wins verbatim, as before.
        if !self.positional_params.is_empty() || executor.positional_params().is_empty() {
            // rubash#3105: `positional_params` carries host-supplied
            // RAW argv — entry-encode each value at this boundary.
            // The shared setter stays unencoded: its other callers
            // (the `set` builtin, function calls, source args) hand
            // it cooked shell words.
            executor.set_positional_params(
                self.positional_params
                    .iter()
                    .map(|value| {
                        crate::executor::substitution_metadata::entry_encode_value_text(value)
                    })
                    .collect(),
            );
            // rubash#3909: bind_args latch (shell.c:1504-1529) —
            // inside the guard on purpose: the #2032 respawn-seed
            // case (empty invocation params, non-empty executor
            // window) binds nothing here, so the inherited seed
            // window must not be latched.
            executor.latch_bash_argv_after_startup_bind();
        }
        Ok(())
    }

    /// Activate invocation restrictions after the host finishes startup files.
    pub fn finish_startup(&self, executor: &mut Executor) {
        if self.restricted {
            executor.set_shell_option("restricted", true);
        }
    }

    /// GNU shell.c:933-938 (`list_minus_o_opts`): write the argument-less
    /// `-o`/`+o` listing. `-o` renders the `name\tstate` table, `+o` the
    /// `set +o name` / `set -o name` recreate list (options.c
    /// print_all_shell_options; the same bytes the engine's `set -o`
    /// builtin prints). A no-op when the invocation used `-o <name>`
    /// (`shell_flags`) rather than the list form, so hosts may call it
    /// unconditionally. Exposed as a writer method so the exact output is
    /// testable without capturing the process stdout.
    pub fn write_shell_options_listing<W: std::io::Write>(
        &self,
        executor: &Executor,
        out: &mut W,
    ) -> std::io::Result<()> {
        if let Some(recreate) = self.list_shell_options {
            executor.print_shell_options_listing(recreate, out)?;
        }
        Ok(())
    }

    /// rubash#780: the argument-less `-O`/`+O` listing (the `-o` sibling in
    /// `write_shell_options_listing`). `-O` renders the `name\tstate` shopt
    /// table, `+O` the `shopt -s|-u name` recreate list. A no-op when the
    /// invocation used `-O <name>` (`shopt_flags`) rather than the list form.
    pub fn write_shopt_options_listing<W: std::io::Write>(
        &self,
        executor: &Executor,
        out: &mut W,
    ) -> std::io::Result<()> {
        if let Some(recreate) = self.list_shopt_options {
            executor.print_shopt_options_listing(recreate, out)?;
        }
        Ok(())
    }
}
