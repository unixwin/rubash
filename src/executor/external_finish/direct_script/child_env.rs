use super::*;

impl Executor {
    /// Converts a fatal `ExecuteError` escaping an in-process child script
    /// into the child's exit status, mirroring how GNU's `exit_shell` /
    /// `jump_to_top_level` terminate only the child process.
    /// The fresh-shell child's env-file startup step: GNU
    /// run_startup_files (shell.c:722) in the exec'd process sources
    /// $BASH_ENV for a non-interactive shell — gated on the CHILD's
    /// own modes (shell.c:1216: not when invoked as `sh`, not in
    /// posix mode), read from the child's rebuilt state: act_like_sh
    /// from the invocation name as spelled, posix from the option
    /// state the fresh-shell initialization replayed. The selection
    /// itself is the shared invocation::startup_env_file the
    /// standalone binary's run_startup_files uses. Returns
    /// Some(status) when the env file ended the child with `exit`
    /// (shell.c exit_shell: the script body never runs).
    pub(super) fn run_fresh_child_startup_env_file(&mut self, cmd: &CommandNode) -> Option<i32> {
        let act_like_sh = cmd.words.first().is_some_and(|word| {
            let expanded = self.expand_word(word);
            let base = expanded
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            base.strip_prefix('-').unwrap_or(base.as_str()) == "sh"
        });
        let file = crate::invocation::startup_env_file(
            self,
            false,
            act_like_sh,
            self.shell_state.env_vars.shell_option_enabled("posix"),
        )?;
        let status = self.run_child_startup_file(&file);
        if self.take_exit_jump_pending() {
            Some(status)
        } else {
            None
        }
    }

    /// Source one startup file in the fresh child, with the sourced-
    /// file context the standalone binary's run_init_file establishes
    /// (rubash#1161): the file is the input stream for diagnostics, a
    /// top-level `return` is legal, and a parse error aborts only
    /// this file (evalstring.c:585-606 — EX_BADUSAGE as an ordinary
    /// value, consumed here like the `source` builtin's arm) while a
    /// real `exit` keeps its jump for the caller to observe.
    pub(super) fn run_child_startup_file(&mut self, file: &str) -> i32 {
        let path = self.resolve_shell_path(file);
        let contents = match crate::script_driver::read_script_bytes(&path) {
            Ok(contents) => contents,
            Err(e) => {
                eprintln!("rubash: {}: {}", file, crate::posix_errors::message(&e));
                return 1;
            }
        };
        self.set_env("__RUBASH_INTERACTIVE_FLAG_OFF", "1");
        let old_in_source = self.get_env("__RUBASH_IN_SOURCE").map(str::to_string);
        let old_script_name = self.get_env("__RUBASH_SCRIPT_NAME").map(str::to_string);
        self.set_env("__RUBASH_IN_SOURCE", "1");
        self.set_env("__RUBASH_SCRIPT_NAME", file);
        let _ = self.take_parse_error();
        let status = crate::script_driver::run_source(self, &contents, false);
        if self.take_parse_error() {
            self.take_exit_jump_pending();
        }
        match old_script_name {
            Some(value) => self.set_env("__RUBASH_SCRIPT_NAME", &value),
            None => self.remove_env("__RUBASH_SCRIPT_NAME"),
        }
        match old_in_source {
            Some(value) => self.set_env("__RUBASH_IN_SOURCE", &value),
            None => self.remove_env("__RUBASH_IN_SOURCE"),
        }
        self.remove_env("__RUBASH_INTERACTIVE_FLAG_OFF");
        status
    }

    pub(super) fn child_process_exit_status(
        &self,
        error: ExecuteError,
    ) -> Result<i32, ExecuteError> {
        match error {
            // `exit N`, errexit, and the lastpipe variant all terminate the
            // child with a chosen status.
            ExecuteError::ExitCode(code)
            | ExecuteError::LastpipeExit(code)
            // Expansion failures and fatal function errors carry the status
            // the child died with (error.c jump_to_top_level -> exit_shell).
            | ExecuteError::ExpansionFailure(code)
            | ExecuteError::FatalFunctionError(code)
            // A `return` that reaches the script top level is just the
            // child's status; it must not return from a parent function.
            | ExecuteError::Return(code) => Ok(code),
            // niubash#345: a broken pipe escaping an in-process child script
            // is the child's SIGPIPE-shaped status (141).
            ExecuteError::BrokenPipe => Ok(141),
            // rubash#1639: a SIGINT line discard inside the child script
            // ends the child's current unit with the recorded 130 — the
            // child-process analogue of the reader discard (the parent's
            // list only ever sees the child's 130 status).
            ExecuteError::SigintUnwind => Ok(130),
            // rubash#2810: a host cancellation is NOT a child status —
            // propagate the unwind so the parent's run ends in the
            // cancelled classification instead of a spoofed 130 or an
            // ordinary exit code.
            ExecuteError::HostCancelled => Err(ExecuteError::HostCancelled),
            // Loop control can never escape a child process.
            ExecuteError::Break(_) | ExecuteError::Continue(_) => Ok(1),
            ExecuteError::CommandNotFound(name) => {
                eprintln!("{name}: command not found");
                Ok(127)
            }
            ExecuteError::FunctionNotFound(name) => {
                eprintln!("{name}: command not found");
                Ok(127)
            }
            ExecuteError::UnknownBuiltin(name) => {
                eprintln!("{name}: command not found");
                Ok(1)
            }
            // rubash#440: a dead shared stdout (SIGPIPE analogue) is only a
            // write failure of the command that hit it — GNU's parent shell
            // ignores SIGPIPE, reports the failed write with status 1 and
            // keeps running; it never kills the whole process.
            ExecuteError::IoError(error) if is_closed_output_io_error(&error) => {
                eprintln!("{error}");
                Ok(1)
            }
            ExecuteError::IoError(error) => {
                eprintln!("{error}");
                Ok(1)
            }
        }
    }

    pub(in crate::executor) fn child_shell_environment(&self) -> HashMap<String, String> {
        let exported = marked_env_names(&self.shell_state.env_vars, EXPORTED_VARS);
        let mut child = exported
            .iter()
            .filter(|name| is_exportable_env_name(&self.shell_state.env_vars, name))
            .filter_map(|name| {
                self.shell_state
                    .env_vars
                    .get(name)
                    .map(|value| (name.clone(), value.clone()))
            })
            .collect::<HashMap<_, _>>();
        // GNU variables.c:511-526 (initialize_shell_variables): a fresh
        // shell invocation inherits only exported variables from the parent
        // environment. IFS is not exported by default, so a child shell
        // starts with the default " \t\n". Copying the parent's IFS into the
        // child environment would leak non-default IFS values (e.g.
        // intl.tests sets IFS=$(printf '%b' '\303\251') before running
        // ${THIS_SH} ./intl1.sub, and the child must not inherit it).
        // OLDPWD and SHELL are shell-local values maintained for every
        // shell instance even when not exported to native children.
        // G-02: the child's PWD is the session cwd it will start in (its
        // spawn is stamped with the same directory).
        child.insert(
            "PWD".to_string(),
            shell_display_path(&self.shell_state.cwd.to_string_lossy().replace('\\', "/")),
        );
        // Propagate configured virtual shell roots alongside shell-local
        // OLDPWD/SHELL so in-process child scripts keep virtual-root
        // resolution and argv translation (rubash#4742). Because
        // is_initial_export_candidate excludes __RUBASH_* keys, they stay
        // out of user-visible `export -p` / `declare -x`.
        for name in [
            "OLDPWD",
            "SHELL",
            "__RUBASH_SHELL_ROOT",
            "__RUBASH_MACHINE_SHELL_ROOT",
        ] {
            if let Some(value) = self.shell_state.env_vars.get(name) {
                child
                    .entry(name.to_string())
                    .or_insert_with(|| value.clone());
            }
        }
        // GNU variables.c make_env_array_from_var_list: exported
        // functions cross the boundary as BASH_FUNC_<name>%% entries,
        // exactly as the real spawn path materializes them
        // (apply_exported_functions_to_child). The fresh-shell import
        // in execute_direct_shell_script (like Executor::new at process
        // startup) reads them back into the function table; without
        // them an in-process script child imported NO functions at all
        // (rubash#1610).
        for name in marked_env_names(&self.shell_state.env_vars, EXPORTED_FUNCTIONS) {
            let Some(body) = self.shell_state.functions.get(&name) else {
                continue;
            };
            let def_redirects = self
                .shell_state
                .function_def_infos
                .get(&name)
                .map(|info| &info.def_redirects)
                .unwrap_or(&crate::parser::ast_print::NO_DEF_REDIRECTS);
            child.insert(
                exported_function_env_name(&name),
                crate::executor::function_body::function_export_value(body, def_redirects),
            );
        }
        child.insert(EXPORTED_VARS.to_string(), exported.join(DATA_DOLLAR_STR));
        child
    }
}

pub(in crate::executor::external_finish) fn direct_windows_shell_script_path<S: BuildHasher>(
    command_name: &str,
    env_vars: &std::collections::HashMap<String, String, S>,
) -> Option<std::path::PathBuf> {
    if !cfg!(windows) {
        return None;
    }

    if !command_name.contains('/') && !command_name.contains('\\') {
        return None;
    }

    let path = shell_path_to_windows(command_name, env_vars);
    if !path.is_file() {
        return None;
    }

    if path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("sh"))
    {
        return Some(path);
    }

    // Bash's execute_cmd.c retries a readable text file with the current
    // shell after an ENOEXEC result.  Windows cannot produce that errno for
    // extensionless files because the command resolver may select `sh.exe`
    // first, so identify the same script shape before spawning an external
    // interpreter.  Keep binary files on the native process path.
    if path.extension().is_some() {
        return None;
    }
    let source = std::fs::read(&path).ok()?;
    (!source.contains(&0)).then_some(path)
}
