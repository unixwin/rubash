use super::*;

impl Executor {
    pub(in crate::executor) fn execute_hash(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<i32, ExecuteError> {
        let args = &cmd.words[1..];
        let is_plain_reset = !args.is_empty()
            && args[0].len() >= 2
            && args[0].starts_with('-')
            && args[0].as_bytes()[1..].iter().all(|&b| b == b'r')
            && (args.len() == 1 || (args.len() == 2 && args[1] == "--"));
        if is_plain_reset
            && crate::builtins::set::shell_option_enabled(&self.shell_state.env_vars, "hashall")
        {
            crate::builtins::hash::reset_command_hash_table(&mut self.shell_state.env_vars);
            self.write_buffered_builtin_output(cmd, &[], &[])?;
            return Ok(0);
        }
        if args.is_empty()
            && crate::builtins::set::shell_option_enabled(&self.shell_state.env_vars, "hashall")
            && self
                .shell_state
                .env_vars
                .get("__RUBASH_HASH_TABLE")
                .is_none_or(String::is_empty)
        {
            // GNU builtins/hash.def:141-144 (rubash#1054): POSIX mode is silent
            // when listing an empty hash table.
            if crate::builtins::set::shell_option_enabled(&self.shell_state.env_vars, "posix") {
                self.write_buffered_builtin_output(cmd, &[], &[])?;
            } else {
                // Route non-empty listing through the ordered chunk path so
                // stdout write failures (e.g. /dev/full) emit the builtin
                // diagnostic and fold exit status to 1.
                let log = super::trap_stack_builtins::OrderedOutputLog::new();
                let _ = log.stdout_writer().write_all(b"hash: hash table empty\n");
                self.write_buffered_builtin_output_chunks(cmd, &log)?;
            }
            return Ok(0);
        }
        // TODO(redir.c/builtins/hash.def): Redirections are command-level in
        // Bash. This covers `hash -t cat 2>/dev/null` from builtins9.sub.
        let log = super::trap_stack_builtins::OrderedOutputLog::new();
        let prolog_parts = self.diagnostic_prolog_parts();
        // GNU hash.def never hashes builtins or functions (rubash#1215);
        // borrow functions and sorted builtin_names() without cloning into a HashSet.
        let functions = &self.shell_state.functions;
        let is_unhashable = |name: &str| {
            functions.contains_key(name) || builtin_names().binary_search(&name).is_ok()
        };
        let status = if let Some(row) = super::builtin_table::builtin_table_row("hash") {
            let mut stdout = log.stdout_writer();
            let mut stderr = log.stderr_writer();
            let mut diag = super::builtin_diag::Diag::new(row, &mut stderr);
            let status = crate::builtins::hash::execute_with_io_and_functions(
                row,
                &cmd.words[1..],
                &mut self.shell_state.env_vars,
                is_unhashable,
                &mut diag,
                &mut stdout,
                &prolog_parts,
            );
            diag.flush_with(|| prolog_parts.build(&self.shell_state.env_vars));
            status?
        } else {
            1
        };
        self.write_buffered_builtin_output_chunks(cmd, &log)?;
        Ok(status)
    }

    pub(in crate::executor) fn execute_shopt(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<i32, ExecuteError> {
        let args = &cmd.words[1..];
        // Fast lane for pure listing forms (`shopt`, `shopt -p`, `shopt -s`,
        // `shopt -u`, `shopt -sp`/`-ps`, `shopt -up`/`-pu`): no option
        // mutation, no stderr interleaving, so skip OrderedOutputLog,
        // BuiltinOpt, prolog staging, and post-mutation hooks.
        let fast_listing = match args {
            [] => Some((None, false)),
            [a] => match a.as_str() {
                "-p" => Some((None, true)),
                "-s" => Some((Some(true), false)),
                "-u" => Some((Some(false), false)),
                "-sp" | "-ps" => Some((Some(true), true)),
                "-up" | "-pu" => Some((Some(false), true)),
                "-q" => {
                    self.latch_extdebug_bash_argv();
                    self.latch_extdebug_bash_argv();
                    self.write_buffered_builtin_output(cmd, &[], &[])?;
                    return Ok(0);
                }
                _ => None,
            },
            _ => None,
        };
        if let Some((filter_enabled, reusable)) = fast_listing {
            let mut stdout = Vec::with_capacity(2048);
            match filter_enabled {
                None => {
                    crate::builtins::shopt::print_shopt_listing(
                        &self.shell_state.env_vars,
                        reusable,
                        &mut stdout,
                    )?;
                }
                Some(enabled) => {
                    crate::builtins::shopt::print_shopt_listing_by_state(
                        &self.shell_state.env_vars,
                        enabled,
                        reusable,
                        &mut stdout,
                    )?;
                }
            }
            self.latch_extdebug_bash_argv();
            self.write_buffered_builtin_output(cmd, &stdout, &[])?;
            return Ok(0);
        }
        if args.len() == 2 && is_fast_shopt_option(&args[1]) {
            match args[0].as_str() {
                "-q" => {
                    let status = i32::from(!crate::builtins::shopt::option_enabled(
                        &self.shell_state.env_vars,
                        &args[1],
                    ));
                    self.latch_extdebug_bash_argv();
                    self.write_buffered_builtin_output(cmd, &[], &[])?;
                    return Ok(status);
                }
                "-s" | "-u" => {
                    let enable = args[0] == "-s";
                    let _ = crate::builtins::shopt::set_option(
                        &mut self.shell_state.env_vars,
                        &args[1],
                        enable,
                    );
                    self.write_buffered_builtin_output(cmd, &[], &[])?;
                    return Ok(0);
                }
                _ => {}
            }
        }
        let log = super::trap_stack_builtins::OrderedOutputLog::new();
        let prolog_parts = self.diagnostic_prolog_parts();
        let mut o_writes: Vec<(String, bool)> = Vec::new();
        let mut login_shell_write = false;
        let status = if let Some(row) = super::builtin_table::builtin_table_row("shopt") {
            let mut stdout = log.stdout_writer();
            let mut stderr = log.stderr_writer();
            let mut diag = super::builtin_diag::Diag::new(row, &mut stderr);
            let status = crate::builtins::shopt::execute_with_io_and_o_writes(
                row,
                &cmd.words[1..],
                &mut self.shell_state.env_vars,
                &mut diag,
                &mut stdout,
                &prolog_parts,
                &mut o_writes,
                &mut login_shell_write,
            );
            diag.flush_with(|| prolog_parts.build(&self.shell_state.env_vars));
            status?
        } else {
            1
        };
        // GNU builtins/shopt.def:594-606 set_shopt_o_options funnels
        // every `-o` write through builtins/set.def:476-491
        // set_minus_o_option, so a `shopt -s -o vi` lands in the same
        // set_edit_mode setter (set.def:424-447) as `set -o vi`: each
        // FLAG_ON write of vi/emacs runs rl_variable_bind
        // ("editing-mode", name) — a redundant re-set rebinds too, and
        // a FLAG_OFF write never touches the variable (oracle-verified
        // round trips). Replay the reported writes in operand order,
        // exactly as the `set -o` fast path applies its own writes
        // (rubash#2435; the #2386 bridge covered only the set paths).
        for (name, enabled) in &o_writes {
            if *enabled && (name == "vi" || name == "emacs") {
                self.bind_registry()
                    .borrow_mut()
                    .set_readline_variable("editing-mode", name);
            }
        }
        // rubash#2457: GNU's login_shell shopt entry carries a custom
        // setter (builtins/shopt.def:244; set_login_shell at
        // shopt.def:762-766) that IGNORES the requested value and
        // re-copies the CURRENT login_shell global into the shadow
        // the queries read. So `shopt -u login_shell` at the top of
        // a login shell leaves the report on, `shopt -s login_shell`
        // in a non-login shell leaves it off, and inside a `( )`
        // region either spelling snaps it off (execute_in_subshell
        // cleared the global, execute_cmd.c:1636-1637). The pure
        // builtin applied the requested value like any other option;
        // re-derive the bit from this executor's effective login
        // state — the same expression the logout gate reads
        // (printf_path_builtins.rs). Plain queries never raise the
        // attempt flag, so the query face keeps reading the stored
        // shadow verbatim — which is also GNU's behavior, since a
        // fork copies the shadow without re-syncing it
        // (reset_shopt_options, shopt.def:440, runs at shell init,
        // not at subshell entry).
        if login_shell_write {
            let effective =
                self.invocation_login() && !self.shell_state.subshell_login_cleared.get();
            self.set_shopt_option("login_shell", effective);
        }
        // rubash#2634: GNU builtins/shopt.def:618-626
        // (shopt_set_debug_mode) calls init_bash_argv() when extdebug
        // is enabled — the BASH_ARGV/BASH_ARGC bottom frame latches
        // from the positional parameters current at enable time and
        // survives a later `shopt -u extdebug`, so a function called
        // after on->off still observes it (variables.c:5640-5650; the
        // disable path never unbinds the arrays). The hook sits here,
        // after the builtin applied the change, rather than in the
        // pure `set_option` (which has no executor state): by the time
        // a script runs `shopt`, the positional window is settled,
        // which is what makes the latched frame correct.
        self.latch_extdebug_bash_argv();
        self.sync_shopt_rebound_var();
        self.write_buffered_builtin_output_chunks(cmd, &log)?;
        Ok(status)
    }

    /// GNU has one variable store; rubash mirrors direct assignments into
    /// the typed owner for expansion. `shopt -s/-u compatNN` rebinds
    /// BASH_COMPAT in the mirror only, so a typed cell from an earlier
    /// direct assignment would shadow it on expansion (verified:
    /// `BASH_COMPAT=99; shopt -s compat44; echo $BASH_COMPAT` printed 99
    /// while `declare -p` showed 44). Re-sync the rebound name after every
    /// shopt invocation (the unset_arrays dual-store precedent); a missing
    /// typed cell needs nothing (expansion falls back to the mirror).
    fn latch_extdebug_bash_argv(&mut self) {
        if crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "extdebug") {
            self.init_bash_argv();
        }
    }

    pub(in crate::executor) fn sync_shopt_rebound_var(&mut self) {
        if self.shell_state.variables.get("BASH_COMPAT").is_none() {
            return;
        }
        if let Some(value) = self.shell_state.env_vars.get("BASH_COMPAT").cloned() {
            if let Some(variable) = self.shell_state.variables.get_mut("BASH_COMPAT") {
                variable.value = crate::shell::ShellValue::Scalar(value);
            }
        } else {
            self.shell_state.variables.remove("BASH_COMPAT");
        }
    }

    pub(in crate::executor) fn execute_umask(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<i32, ExecuteError> {
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let umask_before = self.shell_state.env_vars.get("__RUBASH_UMASK").cloned();
        let status = if let Some(row) = super::builtin_table::builtin_table_row("umask") {
            let mut diag = super::builtin_diag::Diag::new(row, &mut stderr);
            let status = crate::builtins::umask::execute_with_io(
                row,
                &cmd.words[1..],
                &mut self.shell_state.env_vars,
                &mut diag,
                &mut stdout,
            );
            diag.flush_with(|| self.diagnostic_prolog());
            status?
        } else {
            1
        };
        // rubash#2084: journal a session-set umask so the root
        // executor's Drop can restore the host's birth value when the
        // process still carries this session's setting (the builtin
        // moves the process-global mask; the session must not leak it
        // into the embedding host).
        if status == 0 {
            if let Some(after) = self.shell_state.env_vars.get("__RUBASH_UMASK") {
                if Some(after) != umask_before.as_ref() {
                    if let Ok(value) = u32::from_str_radix(after, 8) {
                        self.session_set_umask = Some(value);
                    }
                }
            }
        }
        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
        Ok(status)
    }
}

/// Standard shopt options that need no executor-side special hooks
/// (excludes `login_shell`, `extdebug`, `restricted_shell`, and `compatNN`).
fn is_fast_shopt_option(name: &str) -> bool {
    matches!(
        name,
        "array_expand_once"
            | "assoc_expand_once"
            | "autocd"
            | "cdable_vars"
            | "cdspell"
            | "checkhash"
            | "checkjobs"
            | "checkwinsize"
            | "cmdhist"
            | "complete_fullquote"
            | "direxpand"
            | "dirspell"
            | "dotglob"
            | "execfail"
            | "expand_aliases"
            | "extglob"
            | "extquote"
            | "failglob"
            | "force_fignore"
            | "globasciiranges"
            | "globskipdots"
            | "globstar"
            | "gnu_errfmt"
            | "histappend"
            | "histreedit"
            | "histverify"
            | "hostcomplete"
            | "huponexit"
            | "inherit_errexit"
            | "interactive_comments"
            | "lastpipe"
            | "lithist"
            | "localvar_inherit"
            | "localvar_unset"
            | "mailwarn"
            | "no_empty_cmd_completion"
            | "nocaseglob"
            | "nocasematch"
            | "noexpand_translation"
            | "nullglob"
            | "patsub_replacement"
            | "progcomp"
            | "progcomp_alias"
            | "promptvars"
            | "shift_verbose"
            | "sourcepath"
            | "varredir_close"
            | "xpg_echo"
    )
}
