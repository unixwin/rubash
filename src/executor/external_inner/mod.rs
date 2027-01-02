use super::*;
use std::path::Path;

mod cwd_anchor;
mod fd_delivery;
mod fd_setup;
mod guards_diag;

use guards_diag::*;

#[cfg(unix)]
pub(in crate::executor) use fd_setup::{cd_target_via_cwd_anchor, pin_ambient_fds_in_child};
pub(crate) use fd_setup::{ChildCwdStamp, ChildFdSetup};
pub(in crate::executor) use fd_setup::{CpRoot, StageStdioContext};
#[cfg(unix)]
pub(in crate::executor) use guards_diag::{
    fg_forward_drain, is_enoexec_candidate, ForegroundBuiltinSigintGuard, ForegroundWaitSigintGuard,
};
pub(crate) use guards_diag::{
    slash_command_execve_error_message, spawn_error_diagnostic, wait_fg_child_draining,
};

impl Executor {
    /// The simple-command execution lookup. Under a `command -p`
    /// re-dispatch (standard_path_scope set) the lookup walks the
    /// standard path — by substituting PATH in a throwaway copy of the
    /// env map, never in the shell's own variables (rubash#1047) —
    /// and skips the hash table entirely (rubash#1648; GNU
    /// findcmd.c:364: CMDSRCH_STDPATH never consults hashed_filenames).
    pub(in crate::executor) fn find_scoped_user_command(
        &self,
        name: &str,
    ) -> Option<std::path::PathBuf> {
        match &self.standard_path_scope {
            Some(standard) => {
                let mut env_vars = self.shell_state.env_vars.clone();
                env_vars.insert("PATH".to_string(), standard.clone());
                find_user_command_without_hash(name, &env_vars)
            }
            None => find_user_command(name, &self.shell_state.env_vars),
        }
    }

    /// rubash#2317: the recorded name for the same scoped lookup as
    /// find_scoped_user_command — the as-written PATH-element join
    /// (findcmd.c:623 via find_in_path_element's sh_makepath), under the
    /// identical standard-path scoping. Used for the reader-name seeding
    /// (BASH_SOURCE / $0 / diagnostics), never for the spawn itself.
    pub(in crate::executor) fn find_scoped_user_command_as_written(
        &self,
        name: &str,
    ) -> Option<String> {
        match &self.standard_path_scope {
            Some(standard) => {
                let mut env_vars = self.shell_state.env_vars.clone();
                env_vars.insert("PATH".to_string(), standard.clone());
                crate::executor::path::find_user_command_as_written(name, &env_vars)
            }
            None => crate::executor::path::find_user_command_as_written(
                name,
                &self.shell_state.env_vars,
            ),
        }
    }

    /// rubash#2475: env's own diagnostics obey the command's
    /// redirections like every other builtin's stderr — they flush
    /// through the buffered builtin router, not the fd-table default
    /// write (see the print branch in execute_env_command for the
    /// disease: a plain command's `2>` target never lands in the fd
    /// table, so the diagnostic escaped to the terminal).
    fn write_env_command_stderr(
        &mut self,
        cmd: &CommandNode,
        output: &[u8],
    ) -> Result<(), ExecuteError> {
        self.write_buffered_builtin_output(cmd, &[], output)
    }

    pub(in crate::executor) fn execute_env_command(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<(), ExecuteError> {
        // cmd.words are already expanded by expand_command_words before
        // dispatch (execute_cmd.c do_word_expansion). Re-expanding here ran
        // literal `$(...)` text a second time: `env 'X=$(id >/dev/tty)'`
        // executed the substitution and reported the redirect failure on the
        // caller's stderr (exportfunc.tests line 68).
        let args = cmd.words[1..].to_vec();
        let Some(config) = self.parse_env_command_args(cmd, args)? else {
            return Ok(());
        };
        let Some(env_vars) = self.materialize_env_command_environment(cmd, &config)? else {
            return Ok(());
        };
        // Lookup view of the composed environment for the consumers
        // that take a name->value map (program resolution, argv0
        // detection, chdir translation); composition ORDER lives only
        // in env_vars itself.
        let env_map: HashMap<String, String> = env_vars.iter().cloned().collect();

        if config.command.is_empty() {
            let mut output = Vec::new();
            // Composition order is the output order (rubash#1806): GNU
            // env prints the environment array it was exec'd with,
            // which maybe_make_export_env built temporary-block first
            // and `_` last — no sorting anywhere in the chain.
            for (key, value) in &env_vars {
                output.extend_from_slice(key.as_bytes());
                output.push(b'=');
                // GNU coreutils env writes each exported value cell's raw
                // bytes (variables.c:4850 make_env_array_from_var_list
                // copies the cell verbatim via mk_env_string).
                // Stored values carry raw bytes as U+E000 marker pairs
                // (markers.rs Storage boundary); decode to the real bytes
                // at this output boundary so `x=$(printf '\377'); export
                // x; env` prints the byte, not the pair (matching the
                // WSL GNU baseline ff for `env | grep '^x='`).
                output.extend_from_slice(
                    &crate::executor::substitution_metadata::decode_raw_byte_markers(
                        value.as_bytes(),
                    ),
                );
                output.push(if config.null_terminated { b'\0' } else { b'\n' });
            }
            // rubash#2475: env executes in-process, so the environment
            // it prints obeys the command's redirections like every
            // other builtin's output — flush through the buffered
            // builtin router (the do_redirections model,
            // execute_cmd.c:5606). The fd-table default write only
            // ever sees pipeline/capture/exec bindings; a plain
            // command's `>` target never lands there, so the dump
            // escaped to the process stdout and the redirect file was
            // never even created (`env >/dev/null` printed in full).
            self.write_buffered_builtin_output(cmd, &output, &[])?;
            // sh_chkwrite folding (the rubash#1496 pattern): a failed
            // flush fails the command instead of being erased by the
            // nominal success status.
            self.exit_code = if self.take_builtin_write_failed() {
                1
            } else {
                0
            };
            return Ok(());
        }

        if config.null_terminated {
            self.write_env_command_stderr(cmd, b"env: cannot specify --null (-0) with command\n")?;
            self.exit_code = 125;
            return Ok(());
        }

        // rubash#2046 B2: GNU env hands the composed environment to
        // execvp, and execvp with PATH ABSENT from that environment
        // searches its default path (glibc confstr _CS_PATH) instead of
        // failing — `env -u PATH printenv PATH` runs /usr/bin/printenv
        // and reports its rc 1, not env's 127. Mirror that one shape:
        // resolve against the standard path (path::standard_path, the
        // same confstr port `command -p` uses) whenever the composed
        // environment carries no PATH at all. A set-but-empty PATH is
        // a different shape and keeps the plain lookup — the ruling's
        // scope is the unset form only.
        let mut stdpath_lookup;
        let resolution_env = if crate::executor::path::path_is_unset(&env_map) {
            stdpath_lookup = env_map.clone();
            stdpath_lookup.insert("PATH".to_string(), standard_path(&env_map));
            &stdpath_lookup
        } else {
            &env_map
        };
        let program = find_user_command(&config.command[0], resolution_env);
        let Some(program) = program else {
            let mut stderr = Vec::new();
            writeln!(
                &mut stderr,
                "env: failed to run command '{}': No such file or directory",
                config.command[0]
            )?;
            self.write_env_command_stderr(cmd, &stderr)?;
            self.exit_code = 127;
            return Ok(());
        };

        let (dev_args, dev_ops) = self.materialize_dev_fd_operands(
            &config.command[1..],
            crate::executor::dev_fd_operands::DevOperandStdin::FdTable,
            crate::executor::dev_fd_operands::DevOperandStdout::FdTable,
            Some(program.as_path()),
        );
        // rubash#1905: synthetic /proc operands become spawn-time
        // snapshot files for a child without its own /proc layer; the
        // record lives until spawn_external_process has waited the
        // child out (function scope end).
        let (proc_args, _proc_ops) = crate::executor::proc_operands::materialize_proc_operands(
            &dev_args,
            Some(&config.command[0]),
            Some(program.as_path()),
            &env_map,
        );
        // rubash#2442: GNU env hands its command to execvp, whose
        // execve filename is the same search join this resolution
        // produced (the typed word itself for a slash name) — derive
        // it through the shared funnel. An `env -C DIR` child is
        // born in DIR rather than the session cwd this resolution
        // ran against, so a relative join would resolve against the
        // wrong directory there; the anchored program stands for
        // that shape.
        let exec_name = if config.chdir.is_none() {
            crate::executor::path::spawn_exec_name(&config.command[0], &program, resolution_env)
        } else {
            None
        };
        let (mut process, used_shell) = external_command_for_named_program_with_exec_name(
            &program,
            Some(&config.command[0]),
            &proc_args,
            &env_map,
            env_map
                .get("BASH_ARGV0")
                .is_some_and(|value| !value.is_empty()),
            exec_name.as_deref(),
        );
        // GNU env (coreutils) runs the command through execvp under the
        // name as typed, so the child's argv[0] is the bare word, not
        // the PATH-resolved path Command::new carries (rubash#1276:
        // a GNU grandchild's diagnostics were prefixed with the full
        // resolved path when the parent shell was niu). Shell-wrapped
        // children pick their own argv[0] (the script name).
        #[cfg(unix)]
        if !used_shell {
            use std::os::unix::process::CommandExt;
            process.arg0(&config.command[0]);
        }
        // G-02: children are born in the session cwd; the `env -C`
        // override below replaces it for its own child.
        self.stamp_spawn_cwd(&mut process);
        apply_env_command_environment(
            &mut process,
            &program,
            &env_vars,
            !config.ignore_environment,
        );
        if let Some(chdir) = &config.chdir {
            let directory = shell_path_to_windows(chdir, &env_map);
            if !directory.is_dir() {
                self.write_env_command_stderr(cmd, b"env: cannot change directory\n")?;
                self.exit_code = 125;
                return Ok(());
            }
            // rubash#4471: the env -C stamp crosses the same
            // CreateProcessW lpCurrentDirectory boundary as the session
            // cwd stamp — a deep -C directory takes the shallow alias.
            process.current_dir(spawn_cwd_for_command(&directory));
        }
        // rubash#3875: the env leg runs the same preflight gate as
        // the plain external path — without it the leg's spawn
        // re-opened every redirect target by path after the setup
        // walks had opened them once (the probe-then-bind residual
        // of rubash#3828 on the env funnel, which the simple-command
        // gate skips for EnvCommand). The gate's diagnostic and
        // status are already placed when it fails.
        let (redirect_failed, mut preopened) =
            self.command_output_redirect_fails_with_preopened(cmd)?;
        if redirect_failed {
            return Ok(());
        }
        self.apply_external_redirects(cmd, &mut process, Some(&mut preopened))?;
        // rubash#1832: the environment was composed to finality by
        // the env emulation above — the seam must not stamp SHLVL
        // over it (env_composed_final). rubash#4629: under `-i` the
        // composition EMPTIED the child environment first (GNU env
        // execve's with exactly the -i command-line assignments), so
        // the fd-carrier stamps must not ride it either (env_cleared).
        self.spawn_external_process(
            cmd,
            &program,
            process,
            used_shell,
            dev_ops,
            true,
            config.ignore_environment,
            Some(&mut preopened),
        )
    }

    fn parse_env_command_args(
        &mut self,
        cmd: &CommandNode,
        args: Vec<String>,
    ) -> Result<Option<EnvCommandConfig>, ExecuteError> {
        let mut config = EnvCommandConfig::default();
        let mut args = args;
        let mut index = 0usize;
        // GNU coreutils 9.7 src/env.c:779-853 main: '+' stops getopt
        // at the first operand. "--" ends options, not assignments.
        while index < args.len() {
            if !args[index].starts_with('-') || args[index] == "-" {
                break;
            }
            let arg = args[index].clone();
            index += 1;
            if arg == "--" {
                break;
            }
            if arg == "-i" || arg == "--ignore-environment" {
                config.ignore_environment = true;
                continue;
            }
            if arg == "-0" || arg == "--null" {
                config.null_terminated = true;
                continue;
            }
            if arg == "-v" || arg == "--debug" {
                config.debug = true;
                continue;
            }

            if let Some(parsed) =
                self.parse_env_short_option_cluster(cmd, &arg, &args, &mut index, &mut config)?
            {
                let Some(split) = parsed else {
                    return Ok(None);
                };
                args.splice(index..index, split);
                continue;
            }

            if let Some(value) = long_option_value(&arg, "--unset=") {
                config.unset_names.push(value);
                continue;
            }
            if arg == "-u" || arg == "--unset" {
                let Some(value) = args.get(index).cloned() else {
                    self.write_env_command_stderr(
                        cmd,
                        b"env: option --unset requires an argument\n",
                    )?;
                    self.exit_code = 125;
                    return Ok(None);
                };
                index += 1;
                config.unset_names.push(value);
                continue;
            }

            if let Some(value) = long_option_value(&arg, "--chdir=") {
                config.chdir = Some(value);
                continue;
            }
            if arg == "-C" || arg == "--chdir" {
                let Some(value) = args.get(index).cloned() else {
                    self.write_env_command_stderr(
                        cmd,
                        b"env: option --chdir requires an argument\n",
                    )?;
                    self.exit_code = 125;
                    return Ok(None);
                };
                index += 1;
                config.chdir = Some(value);
                continue;
            }

            if let Some(value) = long_option_value(&arg, "--file=") {
                config.file = Some(value);
                continue;
            }
            if arg == "-f" || arg == "--file" {
                let Some(value) = args.get(index).cloned() else {
                    self.write_env_command_stderr(
                        cmd,
                        b"env: option --file requires an argument\n",
                    )?;
                    self.exit_code = 125;
                    return Ok(None);
                };
                index += 1;
                config.file = Some(value);
                continue;
            }

            if let Some(value) = long_option_value(&arg, "--argv0=") {
                config.argv0 = Some(value);
                continue;
            }
            if arg == "-a" || arg == "--argv0" {
                let Some(value) = args.get(index).cloned() else {
                    self.write_env_command_stderr(
                        cmd,
                        b"env: option --argv0 requires an argument\n",
                    )?;
                    self.exit_code = 125;
                    return Ok(None);
                };
                index += 1;
                config.argv0 = Some(value);
                continue;
            }

            if let Some(value) = long_option_value(&arg, "--split-string=") {
                let split = crate::executor::alias_helpers::split_shell_words(&value);
                args.splice(index..index, split);
                continue;
            }
            if arg == "-S" || arg == "--split-string" {
                let Some(value) = args.get(index).cloned() else {
                    self.write_env_command_stderr(
                        cmd,
                        b"env: option --split-string requires an argument\n",
                    )?;
                    self.exit_code = 125;
                    return Ok(None);
                };
                index += 1;
                let split = crate::executor::alias_helpers::split_shell_words(&value);
                args.splice(index..index, split);
                continue;
            }

            if matches!(
                arg.as_str(),
                "--default-signal"
                    | "--ignore-signal"
                    | "--block-signal"
                    | "--list-signal-handling"
            ) || arg.starts_with("--default-signal=")
                || arg.starts_with("--ignore-signal=")
                || arg.starts_with("--block-signal=")
            {
                continue;
            }

            index -= 1;
            break;
        }

        if args.get(index).is_some_and(|arg| arg == "-") {
            config.ignore_environment = true;
            index += 1;
        }
        while let Some(assignment) = args
            .get(index)
            .and_then(|arg| parse_env_assignment_arg(arg))
        {
            config.assignments.push(assignment);
            index += 1;
        }
        config.command = args.split_off(index);

        if config.command.is_empty() && config.chdir.is_some() {
            self.write_env_command_stderr(cmd, b"env: must specify command with --chdir\n")?;
            self.exit_code = 125;
            return Ok(None);
        }

        Ok(Some(config))
    }

    fn materialize_env_command_environment(
        &mut self,
        cmd: &CommandNode,
        config: &EnvCommandConfig,
    ) -> Result<Option<Vec<(String, String)>>, ExecuteError> {
        // The composed environment is ORDERED (rubash#1806): GNU
        // variables.c maybe_make_export_env flattens the variable
        // contexts into the child env array in a fixed block order —
        // the temporary_env context (this command's prefix assignments)
        // FIRST, then the shell_variables contexts, then the exported
        // functions — with add_or_supercede semantics (a name already
        // present is replaced in place, never appended twice), so the
        // temporary binding shadows the global of the same name. Within
        // the global block GNU iterates hash chains, whose order is an
        // implementation artifact, not a contract; this composition
        // sorts that block by name so the emitted order is
        // deterministic. The bare-`env` print path emits this order
        // verbatim.
        let mut env_vars: Vec<(String, String)> = Vec::new();
        if !config.ignore_environment {
            // Block 1: this command's prefix assignments, in source
            // order, valued exactly as apply_external_environment
            // values them for the real spawn path (append assignments
            // read the value the dispatch seam already composed into
            // the table; plain assignments re-derive from the expanded
            // word — cmd.assignments are post-expansion text).
            let raws_aligned = cmd.assignment_raws.len() == cmd.assignments.len();
            for (index, (var_name, var_value)) in cmd.assignments.iter().enumerate() {
                let (base_name, append) = assignment_name_and_append(var_name);
                // GNU variables.c:3589 assign_in_env: an
                // ASSIGN_DISALLOWED (att_noassign) prefix target
                // returns 0 — the binding never enters the temporary
                // environment, so no env entry is composed for it
                // (rubash#2369).
                if self.assignment_target_is_noassign(base_name) {
                    continue;
                }
                let Some(env_name) = self.tempenv_export_name(base_name) else {
                    continue;
                };
                if append {
                    if let Some(value) = self.shell_state.env_vars.get(base_name) {
                        ordered_env_insert(&mut env_vars, env_name, value.clone());
                    }
                    continue;
                }
                let raw = raws_aligned
                    .then(|| cmd.assignment_raws.get(index))
                    .flatten()
                    .map(String::as_str);
                let expanded_value =
                    self.expand_assignment_value_with_raw(var_name, var_value, raw);
                let expanded_value = expanded_value
                    .strip_prefix(crate::executor::types::COMPOUND_ASSIGNMENT_MARKER)
                    .unwrap_or(&expanded_value);
                ordered_env_insert(&mut env_vars, env_name, expanded_value.to_string());
            }
            // Block 2: exported shell variables. A name the prefix block
            // already emitted is shadowed by it (GNU flatten rule) and
            // must not be appended a second time. GNU iterates its hash
            // chains here (an artifact order); rubash composes this
            // block sorted by name so the print order is deterministic.
            let mut global_names = marked_env_names(&self.shell_state.env_vars, EXPORTED_VARS);
            global_names.sort();
            for name in global_names {
                if ordered_env_contains(&env_vars, &name) {
                    continue;
                }
                // GNU variables.c make_env_array_from_var_list: array and
                // associative variables never cross the child env boundary
                // (rubash#534) — `env`'s internal emulation mirrors the
                // real spawn path.
                if !is_exportable_env_name(&self.shell_state.env_vars, &name) {
                    continue;
                }
                if let Some(value) = self.shell_state.env_vars.get(&name) {
                    ordered_env_insert(&mut env_vars, name, value.clone());
                }
            }
            let mut stash_entries = local_export_env_values(&self.shell_state.env_vars);
            stash_entries.sort();
            for (name, value) in stash_entries {
                if ordered_env_contains(&env_vars, &name) {
                    continue;
                }
                // Same rule as apply_child_environment: the stash stands
                // in for the shadowed outer binding only while the local
                // is not itself a live export candidate (rubash#970).
                if !local_export_env_entry_applies(&self.shell_state.env_vars, &name) {
                    continue;
                }
                ordered_env_insert(&mut env_vars, name, value);
            }
            // GNU `env` is an external binary that inherits the shell's OS
            // environment, in which every exported function was
            // materialized as BASH_FUNC_<name>%% (variables.c:3989-4034
            // push_exported_function / make_env_array_from_var_list). The
            // internal emulation must materialize them the same way the
            // real spawn path does (apply_exported_functions_to_child),
            // or `env | grep BASH_FUNC` reports nothing while `printenv`
            // (a real external) sees the function (rubash#253).
            let mut function_names =
                marked_env_names(&self.shell_state.env_vars, EXPORTED_FUNCTIONS);
            function_names.sort();
            for name in function_names {
                if let Some(body) = self.shell_state.functions.get(&name) {
                    let def_redirects = self
                        .shell_state
                        .function_def_infos
                        .get(&name)
                        .map(|info| info.def_redirects.as_slice())
                        .unwrap_or(&[]);
                    ordered_env_insert(
                        &mut env_vars,
                        exported_function_env_name(&name),
                        crate::executor::function_body::function_export_value(body, def_redirects),
                    );
                }
            }
            // Windows child processes need the session variables (SystemRoot
            // for crypto/socket setup, WINDIR/ComSpec for subprocess spawning)
            // even when the exporting shell state does not carry them. Unix
            // has no such hidden requirement — GNU env passes only what it is
            // given (builtins/../coreutils env semantics).
            #[cfg(windows)]
            for name in ["SystemRoot", "WINDIR", "ComSpec"] {
                if ordered_env_contains(&env_vars, name) {
                    continue;
                }
                if let Some(value) = self
                    .shell_state
                    .env_vars
                    .get(name)
                    .cloned()
                    .or_else(|| self.session_env_var(name))
                {
                    ordered_env_insert(&mut env_vars, name.to_string(), value);
                }
            }
            // Final entry: `_`. GNU execute_cmd.c execute_disk_command
            // calls put_command_name_into_env (variables.c) with the
            // pathname search_for_command resolved for the command about
            // to run — for the `env` emulation that command is `env`
            // itself, so the composed environment ends with `_` naming
            // the resolved env program (coreutils env does not rewrite
            // `_` for its own child; it is inherited as-is). Resolution
            // runs against the environment composed so far, so a prefix
            // PATH assignment steers it exactly as the real spawn path
            // would steer the lookup of `env`. If `env` does not
            // resolve, no `_` is fabricated.
            let lookup_map: HashMap<String, String> = env_vars.iter().cloned().collect();
            if let Some(env_program) = find_user_command("env", &lookup_map) {
                ordered_env_insert(
                    &mut env_vars,
                    "_".to_string(),
                    env_program.to_string_lossy().into_owned(),
                );
            }
        }

        // rubash#1832: GNU's SHLVL adjustment is a mutation of the
        // shell variable BEFORE the export environment is built
        // (execute_cmd.c:5813-5817: on the nofork path
        // adjust_shell_level(-1) runs first, then
        // maybe_make_export_env), so when this env command is the
        // exec-replace tail, the environment env RECEIVES already
        // carries the adjusted level. Fold it into the composed base
        // here — after the base blocks above, before env's own
        // file/unset/assignment processing below, which must govern
        // the final value (a `-u SHLVL` removes the entry, an explicit
        // `SHLVL=` assignment supersedes it, a file entry wins over
        // the base). A prefix SHLVL word on the env command itself is
        // part of the base blocks and is superseded like on the
        // direct path (oracle: `SHLVL=99 env ...` prints the adjusted
        // level). Under `-i` there is no received environment to
        // adjust — the base blocks were skipped and nothing is
        // folded. The spawn seam must not stamp over this composition
        // afterwards (see spawn_external_process's env_composed_final).
        #[cfg(unix)]
        if !config.ignore_environment && self.exec_replace_tail_state_ready() {
            let adjusted = self.exec_replace_adjusted_shlvl();
            if ordered_env_contains(&env_vars, "SHLVL") {
                ordered_env_insert(&mut env_vars, "SHLVL".to_string(), adjusted);
            } else if let Some(pos) = env_vars.iter().position(|(name, _)| name == "_") {
                // Keep `_` the final entry (the composition invariant
                // above); the adjusted level joins the globals block.
                env_vars.insert(pos, ("SHLVL".to_string(), adjusted));
            } else {
                env_vars.push(("SHLVL".to_string(), adjusted));
            }
        }
        // rubash#3932: the same fold for the nofork faces — GNU adjusts
        // before building the environment env receives regardless of
        // which nofork route marked the command (a paren body's
        // `env printenv SHLVL` is the marked simple command just like an
        // exec-replace tail). The read is the CURRENT variable: the
        // forked-child faces bind the command's prefix temp assignments
        // into the child's table before the adjustment (GNU
        // `SHLVL=9 ( env printenv SHLVL )` exports 8, not 5).
        #[cfg(unix)]
        if !config.ignore_environment && self.nofork_spawn_adjust_allowed() {
            let adjusted = self.nofork_spawn_adjusted_shlvl();
            if ordered_env_contains(&env_vars, "SHLVL") {
                ordered_env_insert(&mut env_vars, "SHLVL".to_string(), adjusted);
            } else if let Some(pos) = env_vars.iter().position(|(name, _)| name == "_") {
                env_vars.insert(pos, ("SHLVL".to_string(), adjusted));
            } else {
                env_vars.push(("SHLVL".to_string(), adjusted));
            }
        }

        if let Some(file) = &config.file {
            match fs::read_to_string(shell_path_to_windows(file, &self.shell_state.env_vars)) {
                Ok(text) => {
                    for line in text.lines() {
                        let line = line.trim();
                        if line.is_empty() || line.starts_with('#') {
                            continue;
                        }
                        if let Some((name, value)) = parse_env_assignment_arg(line) {
                            ordered_env_insert(&mut env_vars, name, value);
                        }
                    }
                }
                Err(error) => {
                    let mut stderr = Vec::new();
                    writeln!(&mut stderr, "env: {file}: {error}")?;
                    self.write_env_command_stderr(cmd, &stderr)?;
                    self.exit_code = 1;
                    return Ok(None);
                }
            }
        }
        for name in &config.unset_names {
            ordered_env_remove(&mut env_vars, name);
        }
        for (name, value) in &config.assignments {
            ordered_env_insert(&mut env_vars, name.clone(), value.clone());
        }
        materialize_required_windows_env(
            &mut env_vars,
            &self.shell_state.env_vars,
            config.ignore_environment,
        );
        Ok(Some(env_vars))
    }

    fn parse_env_short_option_cluster(
        &mut self,
        cmd: &CommandNode,
        arg: &str,
        args: &[String],
        index: &mut usize,
        config: &mut EnvCommandConfig,
    ) -> Result<Option<Option<Vec<String>>>, ExecuteError> {
        if !arg.starts_with('-') || arg.starts_with("--") || arg == "-" || arg.len() <= 2 {
            return Ok(None);
        }

        let mut chars = arg[1..].char_indices().peekable();
        while let Some((offset, option)) = chars.next() {
            match option {
                'i' => {
                    config.ignore_environment = true;
                    continue;
                }
                '0' => {
                    config.null_terminated = true;
                    continue;
                }
                'v' => {
                    config.debug = true;
                    continue;
                }
                'u' | 'C' | 'f' | 'a' | 'S' => {
                    let value = if chars.peek().is_some() {
                        arg[1 + offset + option.len_utf8()..].to_string()
                    } else {
                        let Some(value) = args.get(*index).cloned() else {
                            let message = match option {
                                'u' => "env: option --unset requires an argument\n",
                                'C' => "env: option --chdir requires an argument\n",
                                'f' => "env: option --file requires an argument\n",
                                'a' => "env: option --argv0 requires an argument\n",
                                'S' => "env: option --split-string requires an argument\n",
                                _ => unreachable!(),
                            };
                            self.write_env_command_stderr(cmd, message.as_bytes())?;
                            self.exit_code = 125;
                            return Ok(Some(None));
                        };
                        *index += 1;
                        value
                    };

                    match option {
                        'u' => return Ok(Some(Some(vec![format!("--unset={value}")]))),
                        'C' => return Ok(Some(Some(vec![format!("--chdir={value}")]))),
                        'f' => return Ok(Some(Some(vec![format!("--file={value}")]))),
                        'a' => return Ok(Some(Some(vec![format!("--argv0={value}")]))),
                        'S' => {
                            let split = crate::executor::alias_helpers::split_shell_words(&value);
                            return Ok(Some(Some(split)));
                        }
                        _ => unreachable!(),
                    }
                }
                _ => {
                    let mut stderr = Vec::new();
                    writeln!(&mut stderr, "env: invalid option -- '{option}'")?;
                    self.write_env_command_stderr(cmd, &stderr)?;
                    self.exit_code = 125;
                    return Ok(Some(None));
                }
            }
        }

        Ok(Some(Some(Vec::new())))
    }

    pub(in crate::executor) fn execute_external_inner(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<(), ExecuteError> {
        if cmd.words.is_empty() {
            return Ok(());
        }

        if self.handle_external_shortcuts(cmd)? {
            self.note_emulated_foreground_wait();
            return Ok(());
        }

        if self.handle_host_external_command(cmd)? {
            self.note_emulated_foreground_wait();
            return Ok(());
        }

        if self.try_execute_via_external_backend(cmd)? {
            self.note_emulated_foreground_wait();
            return Ok(());
        }

        if let Some(name) = bash_aliases_assignment_name(&cmd.words[0]) {
            eprintln!("{}`{name}': invalid alias name", self.diagnostic_prefix());
            self.exit_code = 1;
            return Ok(());
        }

        // rubash#3828: the gate's own opens ride along — the spawn
        // binds them instead of re-opening each target by path (GNU
        // redir.c do_redirections opens once per entry).
        let (redirect_failed, mut preopened) =
            self.command_output_redirect_fails_with_preopened(cmd)?;
        if redirect_failed {
            return Ok(());
        }

        let Some(program) = self.find_scoped_user_command(&cmd.words[0]) else {
            // GNU execute_cmd.c (execute_simple_command /
            // command_not_found_handler): when the shell function
            // `command_not_found_handle` is defined, it is invoked with
            // the full command line as its arguments instead of the
            // `command not found` diagnostic, and its exit status becomes
            // the command's status. The executing_command_not_found_handler
            // guard keeps a missing command inside the handler itself on
            // the plain 127 path (rubash#1080).
            if !cmd.words[0].contains('/')
                && self
                    .shell_state
                    .functions
                    .contains_key("command_not_found_handle")
                && !self
                    .shell_state
                    .env_vars
                    .contains_key("__RUBASH_CNF_HANDLER_RUNNING")
            {
                self.shell_state
                    .env_vars
                    .insert("__RUBASH_CNF_HANDLER_RUNNING".to_string(), "1".to_string());
                // GNU passes the whole command line: $1 is the missing
                // command name, $2.. its arguments.
                let args: Vec<String> = cmd.words.to_vec();
                let mut handler_cmd = cmd.clone();
                handler_cmd.words = std::iter::once("command_not_found_handle".to_string())
                    .chain(cmd.words.iter().cloned())
                    .collect();
                let result = self.execute_function("command_not_found_handle", &args, &handler_cmd);
                self.shell_state
                    .env_vars
                    .remove("__RUBASH_CNF_HANDLER_RUNNING");
                result?;
                return Ok(());
            }
            let mut stderr = Vec::new();
            // GNU findcmd.c:385-386 (search_for_command): a name containing
            // a slash is never PATH-searched — it goes straight to execve,
            // so a missing file reports the errno text from
            // execute_cmd.c:6126-6159 shell_execve ("No such file or
            // directory", EX_NOTFOUND), a directory reports EISDIR
            // ("Is a directory", EX_NOEXEC), and an unexecutable file
            // reports "Permission denied" (EX_NOEXEC). Only a slash-free
            // name that PATH could not resolve is "command not found"
            // (rubash#173). All of these are internal_error via
            // error_prolog, so the prefix honors gnu_errfmt (rubash#1038).
            let error_prefix = self.error_prefix();
            let name = super::execution_misc::printable_filename(&cmd.words[0]);
            if let Some((message, status)) =
                slash_command_execve_error_message(&cmd.words[0], &self.shell_state.env_vars)
            {
                // GNU's file_error (execute_cmd.c:6126-6159) prints the
                // filename with a raw %s — the printable_filename
                // quoting the not-found face uses ($'\ooo' for a
                // non-printable name in a single-byte locale) is
                // findcmd's renderer, not shell_execve's. The raw name
                // still passes the one statutory decoder so marker
                // transports render as their source characters
                // (rubash#3182).
                let raw_name = crate::locale::decode_to_visible_text(&cmd.words[0]);
                writeln!(&mut stderr, "{error_prefix}{raw_name}: {message}",)?;
                self.finish_external_error(cmd, &stderr, status)?;
                return Ok(());
            }
            // GNU findcmd.c:279-293 + execute_cmd.c shell_execve: with
            // PATH unset the name is never searched, so the failure is
            // the execve ENOENT text, not "command not found" — bash
            // switches diagnostic on PATH being unset (rubash#1145). The
            // report is internal_error (error_prolog family), so the
            // prefix honors gnu_errfmt (rubash#1038).
            let not_found_message =
                if crate::executor::path::path_is_unset(&self.shell_state.env_vars) {
                    "No such file or directory"
                } else {
                    "command not found"
                };
            writeln!(
                &mut stderr,
                "{}{}: {}",
                self.error_prefix(),
                name,
                not_found_message
            )?;
            self.finish_external_error(cmd, &stderr, 127)?;
            return Ok(());
        };

        // GNU findcmd.c:365/416 (search_for_command): a name resolved through
        // hashed_filenames bumps times_found; one resolved via PATH enters
        // the table with times_found=1 (phash_insert found=1). Skipped for
        // absolute names (absolute_program gate), `set +h`, and command-local
        // PATH — the same gates find_user_command applies to its cache.
        // Internally-emulated commands (external_file_builtins) never reach
        // here, so they stay out of the table rather than diverting to a
        // missing host binary.
        if !cmd.words[0].contains('/')
            && !cmd.words[0].contains('\\')
            && self.shell_state.env_vars.shell_option_enabled("hashall")
            && self
                .shell_state
                .env_vars
                .get("__RUBASH_TEMP_PATH")
                .map(String::as_str)
                != Some("1")
        {
            let display = super::execution_misc::shell_display_path(
                &program.to_string_lossy().replace('\\', "/"),
            );
            if self.standard_path_scope.is_some() {
                // rubash#1648: a `command -p` resolution inserts
                // unconditionally (see record_standard_path_resolution).
                crate::builtins::hash::record_standard_path_resolution(
                    &mut self.shell_state.env_vars,
                    &cmd.words[0],
                    &display,
                );
            } else {
                // rubash#2696: the plain walk records the as-written
                // join (see recorded_resolution_spelling), not the
                // anchored display — the standard-path branch above
                // keeps `display` because its walk never consulted
                // the environment PATH this spelling describes.
                let recorded = crate::executor::path::recorded_resolution_spelling(
                    &cmd.words[0],
                    &program,
                    &self.shell_state.env_vars,
                );
                crate::builtins::hash::record_command_resolution(
                    &mut self.shell_state.env_vars,
                    &cmd.words[0],
                    &recorded,
                );
            }
        }

        // GNU execute_cmd.c:6139-6233 (shell_execve): the OS-level exec is
        // attempted first, and only a file the OS refuses to exec is
        // classified by its first bytes: an unresolvable #! interpreter is
        // refused ("bad interpreter", EX_NOEXEC), a binary first line is
        // refused ("cannot execute binary file", EX_BINARY_FILE), and plain
        // text falls back to shell-script execution. Rubash's equivalent
        // boundary is should_run_with_shell: files Windows cannot exec
        // natively get the GNU first-bytes classification before the
        // shell-script fallback wraps them.
        if crate::executor::path::should_run_with_shell(&program) {
            if let Some((diagnostic, status)) = self.exec_format_refusal(cmd, &program) {
                let mut stderr = Vec::new();
                let _ = writeln!(&mut stderr, "{diagnostic}");
                self.finish_external_error(cmd, &stderr, status)?;
                return Ok(());
            }
        }

        // GNU execute_cmd.c:6139 shell_execve attempts execve directly
        // and classifies an ENOEXEC refusal by first bytes (refuse
        // binaries, run text as a script in THIS shell). std::process::
        // Command spawns through glibc execvp, whose own ENOEXEC
        // fallback silently substitutes /bin/sh — a foreign shell with
        // different syntax — so on unix the classification must happen
        // BEFORE the spawn: a regular file that is neither #!-headed
        // nor a native ELF image is exactly what execve refuses
        // (rubash#1037).
        //
        // rubash#2345: GNU's re-entry runs inside the FORKED child
        // (execute_cmd.c:6237-6260), so on a rooted, opted-in
        // executor the classification only refuses (binary / bad
        // interpreter) and otherwise RETARGETS the shared spawn tail
        // below at this binary, with the script spelling
        // (enoexec_script_spelling) as its lead argument — observably
        // the explicit `rubash script` invocation, a real process
        // with its own pid and signal domain. The in-process entry
        // remains for library hosts and fork-copy clones, whose
        // process model is the emulation.
        #[cfg(unix)]
        let enoexec_child = if is_enoexec_candidate(&program) {
            if let Some((diagnostic, status)) = self.exec_format_refusal(cmd, &program) {
                let mut stderr = Vec::new();
                let _ = writeln!(&mut stderr, "{diagnostic}");
                self.finish_external_error(cmd, &stderr, status)?;
                return Ok(());
            }
            let target = self.enoexec_spawn_target(cmd, &program);
            if target.is_none() {
                self.execute_enoexec_shell_script(cmd, &program)?;
                return Ok(());
            }
            target
        } else {
            None
        };
        #[cfg(not(unix))]
        let enoexec_child: Option<(std::path::PathBuf, String)> = None;
        // The shared tail's spawn target: the resolved program, or —
        // for a retargeted ENOEXEC child — this binary, named by its
        // own path and led by the script spelling in the argv built
        // below. Everything else about the tail (operand
        // materialization, environment, redirects, the wait and its
        // notices) is the ordinary disk-command machinery, keyed on
        // the typed command as before.
        let (spawn_program, enoexec_lead): (std::path::PathBuf, Option<String>) =
            match enoexec_child {
                Some((exe, spelling)) => (exe, Some(spelling)),
                None => (program.clone(), None),
            };
        let spawn_name: String = match &enoexec_lead {
            Some(_) => spawn_program.to_string_lossy().into_owned(),
            None => cmd.words[0].clone(),
        };

        let (dev_args, dev_ops) = self.materialize_dev_fd_operands(
            &cmd.words[1..],
            crate::executor::dev_fd_operands::DevOperandStdin::FdTable,
            crate::executor::dev_fd_operands::DevOperandStdout::FdTable,
            Some(spawn_program.as_path()),
        );
        // rubash#1905: synthetic /proc operands become spawn-time
        // snapshot files for a child without its own /proc layer; the
        // record lives until spawn_external_process has waited the
        // child out (function scope end). A retargeted ENOEXEC child
        // IS this binary — it owns a /proc layer like any explicit
        // invocation — so its operands key on the binary, not the
        // script.
        let (proc_args, _proc_ops) = crate::executor::proc_operands::materialize_proc_operands(
            &dev_args,
            Some(&spawn_name),
            Some(spawn_program.as_path()),
            &self.shell_state.env_vars,
        );
        // rubash#2378: the execve filename is the name the search
        // constructed (GNU findcmd.c's sh_makepath join — the typed
        // word itself when it carries a slash, since a slash name is
        // never searched, findcmd.c:385), so a script child's $0 is
        // `./emit`, not the anchored absolute path. The child is born
        // in the session cwd (next line), which is what a relative
        // join resolves against. Hash-recorded resolutions keep the
        // anchored path (exec_name_for_program declines them).
        // rubash#2442: this computation is the shared funnel
        // (path::spawn_exec_name) — every spawn route derives its
        // filename through it, not just this foreground one.
        let exec_name = crate::executor::path::spawn_exec_name(
            &spawn_name,
            &spawn_program,
            &self.shell_state.env_vars,
        );
        // A retargeted ENOEXEC child's argv is the script spelling
        // followed by the command's own (materialized) operands —
        // the argv an explicit `rubash script ...` invocation hands
        // the child. The unretargeted tail passes the operands as-is.
        let spawn_args: std::borrow::Cow<'_, [String]> = match &enoexec_lead {
            Some(spelling) => {
                let mut args = Vec::with_capacity(proc_args.len() + 1);
                args.push(spelling.clone());
                args.extend(proc_args.iter().cloned());
                std::borrow::Cow::Owned(args)
            }
            None => std::borrow::Cow::Borrowed(&proc_args),
        };
        let (mut process, used_shell) = external_command_for_named_program_with_exec_name(
            &spawn_program,
            Some(&spawn_name),
            &spawn_args,
            &self.shell_state.env_vars,
            self.bash_argv0_env_supplied(&cmd.assignments),
            exec_name.as_deref(),
        );
        // G-02: children are born in the session cwd, not the process cwd.
        self.stamp_spawn_cwd(&mut process);
        self.apply_external_environment(cmd, &mut process, &spawn_program);
        self.apply_external_redirects(cmd, &mut process, Some(&mut preopened))?;
        // A retargeted ENOEXEC spawn takes the find_shell spawn
        // shape (used_shell = true, bookkeeping keyed on the script):
        // the prepared Command's payload is this binary, not
        // `program`, and spawn_external_process's program-keyed
        // machinery (the synthetic-ENOEXEC pre-empt, the exec-format
        // fallbacks, the spawn-error diagnostics) is about the
        // script, exactly as for the find_shell leg below.
        self.spawn_external_process(
            cmd,
            &program,
            process,
            used_shell || enoexec_lead.is_some(),
            dev_ops,
            false,
            false,
            Some(&mut preopened),
        )
    }

    fn handle_host_external_command(&mut self, cmd: &CommandNode) -> Result<bool, ExecuteError> {
        // Top-level dispatch: the dispatch seam applied this command's
        // prefix assignments to the table before reaching here.
        let Some(output) = self.invoke_host_external_command(cmd, true, None) else {
            return Ok(false);
        };
        self.write_buffered_builtin_output(cmd, &output.stdout, &output.stderr)?;
        self.exit_code = output.status;
        Ok(true)
    }

    /// Build the env map for the embedded-host channel. `assignments_applied`
    /// records whether the command's prefix assignments were already applied
    /// to the shell variable table: true on the top-level dispatch path
    /// (the dispatch seam runs apply_temporary_assignments first), false on
    /// the pipeline-stage path (a stage's assignments live only on the
    /// cloned command node, never on the table — the same split the stage
    /// spawner faces). The handler contract itself
    /// (`FnMut(&[String], &HashMap<String, String>)`) is untouched; only
    /// the values composed into the map change (rubash#1766).
    pub(in crate::executor) fn invoke_host_external_command(
        &mut self,
        cmd: &CommandNode,
        assignments_applied: bool,
        input: Option<&str>,
    ) -> Option<HostExternalCommandOutput> {
        let hosted = self.host_external_command_handler.is_some();
        if !hosted && cmd.assignments.is_empty() {
            return None;
        }
        // With no host the prefix is still composed for its effects
        // (expansion, diagnostics), but no environment is built.
        let mut env_vars = hosted.then(|| self.shell_state.env_vars.clone());
        // rubash#1766, adjudication (c): a nameref cell's plain text is
        // the TARGET NAME, not a value — handing it to the host as an
        // env entry leaks an internal representation. GNU measured:
        // `declare -n ref=var; var=orig; ref+=x env` -> var=origx and
        // no ref= line. Drop nameref alias cells from the base clone,
        // selected by the NAMEREF_VARS attribute set (never by name);
        // the target cell itself stays, so no information is lost.
        // The prefix composition below is untouched.
        if let Some(env_vars) = env_vars.as_mut() {
            for name in marked_env_names(&self.shell_state.env_vars, NAMEREF_VARS) {
                env_vars.remove(&name);
            }
        }
        let raws_aligned = cmd.assignment_raws.len() == cmd.assignments.len();
        // rubash#3456: snapshot the arithmetic flags so the prefix
        // composition below can be adjudicated before the handler runs.
        let prefix_arith_before = self.snapshot_arithmetic_error_flags();
        // When the dispatch seam did not apply the prefix, each
        // fall-through composition below stages its bind into the
        // lookup path so the next RHS expands against it — GNU's
        // assign_in_env / temporary_env order (see
        // stage_composition_bind) — restored after the loop.
        let mut composition_undo = Vec::new();
        for (index, (var_name, var_value)) in cmd.assignments.iter().enumerate() {
            let (base_name, append) = assignment_name_and_append(var_name);
            // GNU variables.c:3589 assign_in_env: an ASSIGN_DISALLOWED
            // (att_noassign) prefix target never enters the temporary
            // environment — no env entry is composed for it
            // (rubash#2369).
            if self.assignment_target_is_noassign(base_name) {
                continue;
            }
            // GNU variables.c:3564-3578 assign_in_env -> bind_variable: a
            // prefix assignment to a nameref binds the referenced variable,
            // so the child env carries the TARGET name and the nameref's
            // own env slot (its cell text) is unchanged (nameref14.sub:
            // `ref=$ref$str printenv ref` still prints "var").
            let Some(env_name) = self.tempenv_export_name(base_name) else {
                continue;
            };
            if append && assignments_applied {
                // Top-level path: the dispatch seam already composed the
                // append into the table, so the env clone above inherits
                // the composed value. Re-applying the raw RHS here would
                // overwrite it (a+=5 must see 145, not 5) — the skip the
                // direct path (apply_external_environment) performs, and
                // the rubash#1620 root-cause-2 shape on this channel.
                continue;
            }
            if assignments_applied && !append {
                // rubash#3071: the dispatch seam already applied this
                // assignment on this executor; reuse the value it bound
                // (the apply expanded the RHS exactly once, against the
                // pre-bind table — GNU variables.c:3598 assign_in_env).
                // Expanding the raw RHS again below would read the
                // post-bind table and double a self-referencing RHS.
                if let Some((_, bound)) = self.applied_tempenv_value(cmd, var_name, var_value) {
                    if let Some(env_vars) = env_vars.as_mut() {
                        if is_valid_process_env(&env_name, &bound) {
                            env_vars.insert(env_name, bound);
                        }
                    }
                    continue;
                }
            }
            let raw = raws_aligned
                .then(|| cmd.assignment_raws.get(index))
                .flatten()
                .map(String::as_str);
            let expanded_value = self.expand_assignment_value_with_raw(var_name, var_value, raw);
            // GNU variables.c assign_in_env binds a compound `name=(...)`
            // tempenv word as the literal list text; the internal
            // COMPOUND_ASSIGNMENT_MARKER must not leak into the host env
            // map (mirror of apply_external_environment, niubash#121).
            let expanded_value = expanded_value
                .strip_prefix(crate::executor::types::COMPOUND_ASSIGNMENT_MARKER)
                .unwrap_or(&expanded_value);
            let expanded_value = if append {
                // Pipeline-stage path: the stage's assignments were never
                // applied to the table, so the clone still holds the window
                // value; compose it the way the stage spawner does —
                // tempenv_scalar_view of the export target (scalar itself,
                // indexed element 0, assoc empty) plus the stripped RHS —
                // which reproduces the GNU oracle values (1(9), 10(30),
                // ([j]=w)) instead of the raw RHS.
                format!("{}{}", self.tempenv_scalar_view(&env_name), expanded_value)
            } else {
                expanded_value.to_string()
            };
            self.stage_composition_bind(&mut composition_undo, &env_name, &expanded_value);
            if let Some(env_vars) = env_vars.as_mut() {
                if is_valid_process_env(&env_name, &expanded_value) {
                    env_vars.insert(env_name, expanded_value);
                }
            }
        }
        self.restore_composition_binds(composition_undo);
        // rubash#3456: a fatal arithmetic error in the prefix was already
        // diagnosed once by the composition above; GNU discards the whole
        // element, so the host child must never run — return the dead
        // member's empty output with the discard status instead.
        if let Some(status) = self.take_prefix_arith_failure(&prefix_arith_before) {
            return Some(HostExternalCommandOutput {
                stdout: Vec::new(),
                stderr: Vec::new(),
                status,
            });
        }
        // The host handler contract takes a std map; the composed
        // environment is a (Fx-hashed, #3232) VarTable, so convert here.
        let host_env: HashMap<String, String> = env_vars?
            .values_map()
            .iter()
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        self.host_external_command_handler
            .as_ref()
            .and_then(|handler| {
                let bytes =
                    input.map(crate::executor::substitution_metadata::shell_text_to_raw_bytes);
                (handler.0)(&cmd.words, &host_env, self.session_cwd(), bytes.as_deref())
            })
    }

    fn handle_external_shortcuts(&mut self, cmd: &CommandNode) -> Result<bool, ExecuteError> {
        if self.execute_same_shell_script(cmd)? {
            return Ok(true);
        }

        if cmd.words[0] == "cat" && self.handle_hashed_cat_checkhash()? {
            return Ok(true);
        }

        if matches!(cmd.words[0].as_str(), "/bin/echo" | "/usr/bin/echo") {
            // Issue #2093 (GNU findcmd.c:383-385): a slash-bearing word is
            // execve'd verbatim, so when the shell path layer translates
            // this spelling to an existing, executable literal file, that
            // FILE answers (--help/--version, no xpg_echo) and the emulated
            // builtin answer must stand down. Declining routes to the real
            // exec path below, whose own literal probe resolves the same
            // file. With no literal file the redirect stays (the Windows
            // no-/bin default, docs/builtins.md §4.3).
            if crate::executor::path::literal_executable_file(
                &cmd.words[0],
                &self.shell_state.env_vars,
            ) {
                return Ok(false);
            }
            // TODO(findcmd.c/execute_cmd.c): On Windows test runs, Bash-style
            // absolute utility paths should resolve through the active shell
            // environment. Keep this echo mapping until command lookup has a
            // full Unix-path compatibility layer. Output goes through the
            // buffered builtin channel so command substitution captures it
            // (execute_cmd.c pipes external stdout like any other command).
            let mut stdout = Vec::new();
            // rubash#1488: the emulated /bin/echo is still the echo
            // builtin's escape path — same locale guard as execute_echo.
            let _locale_guard = crate::locale::ShellLocaleGuard::new(&self.shell_state.env_vars);
            crate::builtins::echo::write_echo(
                cmd.words[1..].iter().map(String::as_str),
                &mut stdout,
            )?;
            self.write_buffered_builtin_output(cmd, &stdout, &[])?;
            // rubash#1496: sh_chkwrite — a write failure the routing
            // folded into the flag (e.g. /bin/echo hi > /dev/full) fails
            // the command; the unconditional 0 here erased it.
            self.exit_code = if self.take_builtin_write_failed() {
                1
            } else {
                0
            };
            return Ok(true);
        }

        if cmd.words[0] == "diff" && cmd.words.len() == 3 {
            // TODO(subst.c/execute_cmd.c): Process substitution should execute
            // each command and pass named pipes/FIFOs to `diff`. Upstream
            // shopt1.sub uses `diff <("$t1") <("$t2")` where the files are
            // executable helper scripts that differ only by a shebang.
            //
            // rubash#2043 A4: the in-process equality answer may only
            // stand in for the real diff on that documented shape —
            // both operands produced by a process substitution of THIS
            // command (a parser-recorded, unquoted `<(...)` span on
            // each operand word). For plain files the shortcut
            // silently reported a shebang-only difference as equal
            // where GNU diff reports it (rc 1 with the `1c1` block);
            // those fall through to the real diff like every other
            // operand pair.
            let both_operands_are_procsub = [1usize, 2].iter().all(|&index| {
                cmd.word_metadata.get(index).is_some_and(|metadata| {
                    metadata
                        .process_substitutions
                        .iter()
                        .any(|substitution| !substitution.output)
                })
            });
            if both_operands_are_procsub {
                let left = shell_path_to_windows(
                    &self.expand_word(&cmd.words[1]),
                    &self.shell_state.env_vars,
                );
                let right = shell_path_to_windows(
                    &self.expand_word(&cmd.words[2]),
                    &self.shell_state.env_vars,
                );
                if let (Ok(left_source), Ok(right_source)) =
                    (fs::read_to_string(left), fs::read_to_string(right))
                {
                    if strip_shebang(&left_source) == strip_shebang(&right_source) {
                        self.exit_code = 0;
                        return Ok(true);
                    }
                }
            }
        }

        Ok(false)
    }

    fn handle_hashed_cat_checkhash(&mut self) -> Result<bool, ExecuteError> {
        // GNU findcmd.c:367-380 + execute_disk_command: a hashed name execs
        // the remembered pathname verbatim. With checkhash off a stale entry
        // fails at execve (diagnostic names the hashed path, status 127);
        // with checkhash on the entry is stat'ed first and forgotten when
        // stale, after which the PATH search runs normally.
        let Some(path) = crate::builtins::hash::hashed_path(&self.shell_state.env_vars, "cat")
        else {
            return Ok(false);
        };
        let native = shell_path_to_windows(&path, &self.shell_state.env_vars);
        if native.is_file() {
            return Ok(false);
        }
        if crate::builtins::shopt::checkhash_enabled() {
            crate::builtins::hash::remove_hashed_path(&mut self.shell_state.env_vars, "cat");
            return Ok(false);
        }
        // GNU execute_cmd.c:6126 shell_execve refusal of a hashed pathname
        // (internal_error via error_prolog) honors gnu_errfmt.
        eprintln!("{}{}: No such file or directory", self.error_prefix(), path);
        self.exit_code = 127;
        Ok(true)
    }

    /// Whether a BASH_ARGV0 value crosses the child boundary for the
    /// command about to spawn (rubash#1338): a prefix assignment in
    /// `assignments`, or a bound value carrying the exported mark (the
    /// tempenv apply marks prefix names exported for the command, so the
    /// mark test covers both). GNU variables.c:1547-1555 (set_argv0)
    /// makes such a value the child's dollar_vars[0]; the spawn
    /// builder's fabricated $0 operand for `sh|bash -c` would outrank
    /// it in the child, so the builder stands down when this is true.
    /// A plain unexported binding stays in the parent (GNU
    /// make_env_array_from_var_list) and does not count.
    pub(in crate::executor) fn bash_argv0_env_supplied(
        &self,
        assignments: &[(String, String)],
    ) -> bool {
        assignments
            .iter()
            .any(|(name, _)| assignment_name_and_append(name).0 == "BASH_ARGV0")
            || (is_marked_var(&self.shell_state.env_vars, EXPORTED_VARS, "BASH_ARGV0")
                && self
                    .shell_state
                    .env_vars
                    .get("BASH_ARGV0")
                    .is_some_and(|value| !value.is_empty()))
    }

    pub(in crate::executor) fn apply_external_environment(
        &mut self,
        cmd: &CommandNode,
        process: &mut Command,
        program: &std::path::Path,
    ) {
        process.env_clear();
        for (name, value) in self.compose_external_environment(cmd, program) {
            process.env(
                name,
                crate::executor::substitution_metadata::env_value_to_os_string(&value),
            );
        }
    }

    /// Compose the child environment for an external spawn as an owned
    /// pair list — the single logic source behind
    /// [`apply_external_environment`] (the `Command` path) and the
    /// raw-fork direct async spawn (rubash#2925), which builds its
    /// `execve` env block from these pairs with no `Command` in between.
    /// Order is the composition order: the inherited child environment
    /// first, prefix assignments superseding it, `_` stamped last.
    pub(in crate::executor) fn compose_external_environment(
        &mut self,
        cmd: &CommandNode,
        program: &std::path::Path,
    ) -> Vec<(String, String)> {
        let mut pairs = self.compose_child_environment();
        let raws_aligned = cmd.assignment_raws.len() == cmd.assignments.len();
        // Spawns whose prefix was never applied (the concurrent
        // pipeline / procsub composers) expand each RHS in the
        // fall-through below; stage each composed bind into the
        // lookup path so the next RHS sees it — GNU's assign_in_env
        // / temporary_env order (see stage_composition_bind) —
        // restored after the loop.
        let mut composition_undo = Vec::new();
        for (index, (var_name, var_value)) in cmd.assignments.iter().enumerate() {
            let (base_name, append) = assignment_name_and_append(var_name);
            // GNU variables.c:3589 assign_in_env: an ASSIGN_DISALLOWED
            // (att_noassign) prefix target never enters the temporary
            // environment — no env entry is composed for it
            // (rubash#2369).
            if self.assignment_target_is_noassign(base_name) {
                continue;
            }
            if append {
                // execute_cmd.c: prefix assignment words are applied to the
                // shell variable table before the command runs; the child
                // environment inherits the already-append-assigned value via
                // compose_child_environment. Re-applying the raw RHS here would
                // overwrite the appended value (a+=5 printenv a must see 145,
                // not 5).
                continue;
            }
            // rubash#3071: when this command's prefix assignments were
            // already applied on this executor (the dispatch paths run
            // apply_temporary_assignments first), the value the apply
            // bound IS the env value — GNU assign_in_env expands the
            // RHS exactly once (variables.c:3598 via subst.c:3881
            // expand_assignment_string_to_string) and the child
            // environment carries that result verbatim. Expanding the
            // raw RHS below would read the post-bind table, doubling a
            // self-referencing RHS (`v="p${v}q"` -> `ppa bqq`). Spawns
            // whose assignments were never applied here (the concurrent
            // pipeline / procsub-consumer spawners) find no frame for
            // their command and fall through to the expansion below,
            // which is their one and only expansion.
            if let Some((record_env_name, bound)) =
                self.applied_tempenv_value(cmd, var_name, var_value)
            {
                if is_valid_process_env(&record_env_name, &bound) {
                    if cfg!(windows)
                        && (record_env_name == "TMPDIR"
                            || record_env_name.eq_ignore_ascii_case("PATH"))
                    {
                        let value = self.child_env_value(&record_env_name, &bound);
                        crate::executor::readonly_functions::env_pair_supercede(
                            &mut pairs,
                            record_env_name,
                            value,
                        );
                    } else {
                        crate::executor::readonly_functions::env_pair_supercede(
                            &mut pairs,
                            record_env_name,
                            bound,
                        );
                    }
                }
                continue;
            }
            let raw = raws_aligned
                .then(|| cmd.assignment_raws.get(index))
                .flatten()
                .map(String::as_str);
            let expanded_value = self.expand_assignment_value_with_raw(var_name, var_value, raw);
            // GNU variables.c assign_in_env binds a compound `name=(...)`
            // tempenv word as the literal list text; the internal
            // COMPOUND_ASSIGNMENT_MARKER must not leak into the child's
            // environment (niubash #121).
            let expanded_value = expanded_value
                .strip_prefix(crate::executor::types::COMPOUND_ASSIGNMENT_MARKER)
                .unwrap_or(&expanded_value);
            let Some(env_name) = self.tempenv_export_name(base_name) else {
                continue;
            };
            self.stage_composition_bind(&mut composition_undo, &env_name, expanded_value);
            if is_valid_process_env(&env_name, expanded_value) {
                // Prefix assignments overwrite compose_child_environment above;
                // retain its native PATH/TMPDIR boundary (niubash#162, rubash#5186).
                if cfg!(windows) && (env_name == "TMPDIR" || env_name.eq_ignore_ascii_case("PATH"))
                {
                    let value = self.child_env_value(&env_name, expanded_value);
                    crate::executor::readonly_functions::env_pair_supercede(
                        &mut pairs, env_name, value,
                    );
                } else {
                    crate::executor::readonly_functions::env_pair_supercede(
                        &mut pairs,
                        env_name,
                        expanded_value.to_string(),
                    );
                }
            }
        }
        self.restore_composition_binds(composition_undo);
        // GNU execute_cmd.c execute_disk_command finishes the child
        // environment with put_command_name_into_env (variables.c):
        // `_` is set to the pathname search_for_command resolved for
        // the command about to run, superseding any inherited or
        // prefix-assigned entry, for every external command
        // (rubash#1806). Setting it last in this composition is what
        // makes the supersede hold over both sources above.
        crate::executor::readonly_functions::env_pair_supercede(
            &mut pairs,
            "_".to_string(),
            program.to_string_lossy().into_owned(),
        );
        #[cfg(windows)]
        {
            let mut effective_env = self.shell_state.env_vars.clone();
            for (k, v) in &pairs {
                effective_env.insert(k.clone(), v.clone());
            }
            if crate::executor::path::external_child_uses_native_env(program, &effective_env) {
                for (name, value) in &mut pairs {
                    *value = crate::executor::path::external_env_value(name, value, &effective_env);
                }
            }
        }
        pairs
    }

    /// GNU variables.c:3564-3578 assign_in_env -> bind_variable (ASS_NAMEREF):
    /// a tempenv `name=value` whose name resolves through a nameref binds the
    /// final target, so the child environment exports the target name while
    /// the nameref keeps its cell text. A cell resolving to an array element
    /// (`ref -> a[1]`) has no env representation, so nothing is exported.
    /// Unresolvable namerefs keep the literal name (nameref11.sub `r=/ f`
    /// exports `r` as a plain variable).
    pub(in crate::executor) fn tempenv_export_name(&self, base_name: &str) -> Option<String> {
        match self.nameref_resolution(base_name) {
            NamerefResolution::Target(target) => {
                if target.contains('[') {
                    None
                } else {
                    Some(target)
                }
            }
            _ => Some(base_name.to_string()),
        }
    }

    /// Foreground wait for a spawned external command. GNU jobs.c:3064
    /// wait_for blocks in waitpid but the shell stays interruptible: a
    /// caught signal is recorded (trap.c:545 trap_handler -> trap.c:537
    /// set_trap_state, `pending_traps[sig]++`) and its trap action runs at
    /// the next command boundary (execute_cmd.c:643 run_pending_traps —
    /// bash manual, SIGNALS: the trap "will not be executed until the
    /// command completes"); an untrapped terminating signal kills the shell
    /// mid-wait through SIG_DFL — and where GNU catches the delivery
    /// (an EXIT trap is armed, or an interactive SIGHUP), CHECK_TERMSIG
    /// (quit.h:53) inside the wait loop calls sig.c:590 termsig_handler
    /// at once instead of waiting for the job to end. The mailbox port
    /// records such a delivery instead of dying, so the engine must
    /// drain the mailbox between slices (trap_exec
    /// observe_signals_while_blocked); on unix the kernel backend
    /// records arrivals, but a plain blocking wait never observes them
    /// (rubash#3284) — hence the sliced draining wait below, and the
    /// same discipline in the pipeline waits.
    fn wait_external_child(
        &mut self,
        child: &mut std::process::Child,
        command: &str,
    ) -> Result<std::process::ExitStatus, ExecuteError> {
        // rubash#2983: a background wrapper supervising a SIMPLE
        // foreground command must be as transparent to addressed
        // signals as it already is for a pipeline (rubash#2626,
        // pipeline_exec's publish): publish this child as the relay
        // target for exactly the span of this wait. Without it, a
        // group-delivered SIGINT (the bats CTRL-C shape: `kill
        // -SIGINT -- -$!` against the wrapper's process group) kills
        // the wrapper — the relay, finding no target, restores the
        // saved disposition and re-raises — and the rubash#737
        // PDEATHSIG arm then SIGKILLs the script child before its
        // own INT trap can run (bats file_setup_teardown #8:
        // teardown_file never executes, the teardown log is never
        // written). GNU has no wrapper interposed: the delivery
        // reaches the script process and its trap runs. The guard
        // is inert outside wrapper-role processes (and off unix).
        #[cfg(not(unix))]
        {
            // jobs.c:3064 wait_for blocks in waitchld — reaping any
            // dead child — and ends in notify_and_cleanup (jobs.c:3385
            // -> cleanup_dead_jobs -> execute_cmd.c:2225 coproc_reap):
            // a foreground external wait is both a reap-observation
            // and a coproc-disposal point, so both marks move here
            // exactly as the unix arm's note below does. The missing
            // note left a dead coproc's <name>/<name>_PID bound across
            // a real spawned command on Windows (rubash#3948).
            self.note_foreground_wait();
            // rubash#3467: this wait is the foreground job's — the one
            // a console ^Z addresses (jobs.c:2400 give_terminal_to);
            // see foreground_stop_window for when the channel is live.
            let stop_window = self.foreground_stop_window();
            let quit_window = self.foreground_quit_window();
            const SLICE: std::time::Duration = std::time::Duration::from_millis(50);
            loop {
                if let Err(err) = crate::fault_injection::maybe_inject_wait_eintr() {
                    if err.kind() == std::io::ErrorKind::Interrupted {
                        continue;
                    }
                    return Err(ExecuteError::IoError(err));
                }
                if let Some(status) =
                    crate::fd::wait_child_slice(child, SLICE).map_err(ExecuteError::IoError)?
                {
                    // rubash#1776: sample the reaped child's CPU for the
                    // Windows CHILDREN half while its handle is live.
                    super::read_helpers::note_reaped_child_cpu(child);
                    return Ok(status);
                }
                if let Err(error) = self.observe_signals_while_blocked() {
                    // Untrapped SIGINT (console CTRL_C via note_console_ctrl_c,
                    // or a mailbox delivery) aborts the wait. Reap the child so
                    // it does not linger when the console event did not kill it.
                    let _ = child.kill();
                    let _ = child.wait();
                    super::read_helpers::note_reaped_child_cpu(child);
                    return Err(error);
                }
                // rubash#3467: the console ^Z reached this job — the
                // stop waitchld's WUNTRACED report delivers
                // (jobs.c:4077). A stop that could not land (the child
                // finished in the race, or the suspend failed) leaves
                // the wait running: the ^Z is lost like a stop the
                // terminal never delivered, and the next slice reaps.
                if stop_window
                    .as_ref()
                    .is_some_and(|window| window.take_request())
                {
                    if let Some(status) = self.windows_stop_fg_child(child, command) {
                        return Ok(status);
                    }
                }
                // rubash#4607: the console Ctrl-\ reached this foreground
                // child — terminate it as a SIGQUIT death ($?=131, Quit
                // notice) while keeping the interactive shell alive.
                if quit_window
                    .as_ref()
                    .is_some_and(|window| window.take_request())
                {
                    if let Some(status) = self.windows_quit_fg_child(child, command)? {
                        return Ok(status);
                    }
                }
            }
        }
        #[cfg(unix)]
        {
            let _ = command;
            // GNU jobs.c:3086-3102 wait_for installs wait_sigint_handler
            // for the wait: the handler only records (trap.c
            // trap_handler sets pending_traps[SIGINT]) instead of dying,
            // and after the wait the shell reports the dead child's
            // 128+SIGINT status and continues. Without this, SIG_DFL
            // kills an interactive shell inside waitpid on Ctrl-C
            // (rubash#1250; GNU survives with rc=130). Non-interactive
            // shells keep SIG_DFL and die like GNU scripts do.
            let sigint_guard = ForegroundWaitSigintGuard::hold_if_interactive_untrapped(self);
            // rubash#2729: a non-interactive shell gets GNU's other
            // arm — wait_for installs wait_sigint_handler for EVERY
            // non-job-controlled foreground wait (jobs.c:3088-3102,
            // `job_control == 0`; a rubash foreground child shares the
            // shell's pgrp), so a shell-only SIGINT records instead of
            // dying mid-wait, and the wait's tail adjudicates it by
            // the child's outcome.
            let script_guard = ForegroundWaitSigintGuard::hold_for_script_wait(self);
            // rubash#4630: publish the wrapper relay target AFTER
            // `hold_for_script_wait` arms SIGINT on the mailbox handler.
            // That keeps non-SIGINT signals (SIGTERM/SIGHUP/SIGUSR*) relayed
            // to `child.id()` while letting `hold_for_script_wait` own SIGINT
            // via WCE: a group `kill -SIGINT -- -$pid` delivers SIGINT once
            // to `child` directly without the wrapper dying (PDEATHSIG) AND
            // without the wrapper relaying a duplicate second SIGINT to `child`
            // (which made `issue2983` run its INT trap twice).
            let _wrapper_relay_guard = crate::signals::WrapperRelayTargetGuard::publish(child.id());
            self.note_foreground_wait();
            // rubash#1990: with the guard armed (interactive, untrapped),
            // wait in slices so a recorded terminal SIGINT can be
            // forwarded to a child the group delivery never reached;
            // unarmed waits drain the mailbox between slices instead
            // (rubash#3284: a plain blocking waitpid never observes a
            // recorded terminating delivery until the child ends).
            let status = if sigint_guard.is_armed() {
                wait_fg_child_sliced(child, &sigint_guard)?
            } else if script_guard.records_for_script() {
                let mut sigint_received = false;
                let status = wait_fg_child_recording(self, child, &mut sigint_received)?;
                // rubash#4630: release the foreground SIGINT hold before
                // adjudicating `sigint_received`, and drain any SIGINT that
                // landed in the kernel mailbox between `waitpid` returning and
                // `release_fg_sigint` restoring SIG_DFL.
                let released_sigint = script_guard.release_and_take_sigint();
                if released_sigint {
                    sigint_received = true;
                }
                // jobs.c:4157-4163 + 4410ff wait_for cleanup: the
                // recorded shell-side SIGINT acts only when the job
                // itself died by SIGINT (child_caught_sigint == 0).
                // Trapped, the pending trap runs at the next boundary
                // (maybe_call_trap_handler). Untrapped, the restored
                // SIG_DFL means termsig_handler (sig.c:590): EXIT trap,
                // then kill_shell re-raises so the shell dies BY
                // SIGINT. A child that exited normally or by another
                // signal (child_caught_sigint == 1) discards the
                // delivery only while SIGINT is untrapped — the
                // script continues with the child's own status. When
                // SIGINT is trapped, the delivery is instead re-queued
                // so the trap runs at the boundary (the else-if branch
                // below; jobs.c:4384-4396, oracle-verified for both the
                // survived-child and died-by-another-signal cases).
                if sigint_received {
                    let trapped = crate::builtins::trap::get_trap_action(
                        &self.shell_state.env_vars,
                        "SIGINT",
                    );
                    if crate::executor::wait_status::exit_status_signal(&status)
                        == Some(libc::SIGINT)
                    {
                        if trapped.is_some() {
                            crate::signals::requeue_pending_signals(vec![libc::SIGINT]);
                        } else {
                            if self.comsub_drain_permit.get() {
                                // GNU jobs.c:3337-3351: inside SUBSHELL_COMSUB
                                // with SIGINT untrapped, the subshell dies by
                                // SIGINT and hands the signal back to the
                                // parent (subst.c:7449-7465).
                                self.comsub_termsig_pending.set(Some(libc::SIGINT));
                            }
                            self.termsig_death_trap_status = Some(self.exit_code);
                            self.exit_code = 128 + libc::SIGINT;
                            self.termsig_death_pending = Some(libc::SIGINT);
                            return Err(ExecuteError::ExitCode(128 + libc::SIGINT));
                        }
                    } else if trapped.as_deref().is_some_and(|action| !action.is_empty())
                        || self.comsub_drain_permit.get()
                    {
                        // jobs.c:4384-4396: non-interactive shell received SIGINT
                        // while waiting for a foreground job that caught/ignored it
                        // (child_caught_sigint != 0) and SIGINT is trapped — run
                        // the trap handler at the boundary without treating the job
                        // as interrupted. Inside a comsub conduit, forward SIGINT
                        // so the parent's boundary poll adjudicates its trap.
                        crate::signals::requeue_pending_signals(vec![libc::SIGINT]);
                    }
                }
                status
            } else {
                wait_fg_child_draining(self, child)?
            };
            // rubash#1639: the foreground job died by SIGINT in an
            // interactive reader session with SIGINT untrapped — GNU
            // jobs.c's waitchld tail (the job_control/IS_FOREGROUND/
            // WTERMSIG==SIGINT block) does ADDINTERRUPT there, and
            // the executing list throws to the top-level reader,
            // discarding the rest of the line instead of continuing
            // it with the 130 status. No shell-side receipt is
            // required under job control: the job's own SIGINT death
            // is the verdict. (Without job control the shell shares
            // the child's process group, the same ^C is what the
            // guard recorded, and the verdict is identical.) Mark the
            // event; the list boundary converts it (the callers still
            // record the 130 status from this ExitStatus first).
            if sigint_guard.is_armed()
                && crate::executor::wait_status::exit_status_signal(&status) == Some(libc::SIGINT)
            {
                self.fg_sigint_unwind = true;
            }
            Ok(status)
        }
    }

    /// rubash#3467 (Windows only): stop the foreground external child
    /// the console ^Z addressed — the non-unix twin of the unix wait's
    /// WUNTRACED stop report. Suspends the child (the kill builtin's
    /// Windows `signal_process` STOP path), parks a duplicated handle
    /// in `background_children` (the caller's `Child` is dropped when
    /// the wait returns), and applies the shared stop bookkeeping. A
    /// stop is neither a death nor a list discard: GNU continues the
    /// list after it (jobs.c:3243 — verified against bash 5.2 in a
    /// pty: `sleep 5; echo CONTINUED` + ^Z prints the stop notice and
    /// still runs CONTINUED), so the stopped status is a plain 128+20
    /// (jobs.c:3220-3221). Returns that status on success, the child's
    /// natural status when it finished before the suspend could land,
    /// and `None` when the stop could not materialize at all (the
    /// handle could not be duplicated, or the suspend failed on a live
    /// child) — the caller then keeps waiting, the child untouched.
    #[cfg(not(unix))]
    fn windows_stop_fg_child(
        &mut self,
        child: &mut std::process::Child,
        command: &str,
    ) -> Option<std::process::ExitStatus> {
        use std::os::windows::io::{AsRawHandle, FromRawHandle};
        use std::os::windows::process::ExitStatusExt;
        let stop = crate::signals::SIGTSTP_NUMBER;
        let pid = child.id();
        // Duplicate the handle BEFORE suspending: the duplicate keeps
        // the suspended process waitable for fg/bg/wait after the
        // caller drops `child`, and failing to get one must leave the
        // child running — a suspended child nobody can resume would
        // wedge this very wait.
        let raw = crate::fd::duplicate_handle(child.as_raw_handle() as crate::fd::HANDLE).ok()?;
        let owned = unsafe {
            std::os::windows::io::OwnedHandle::from_raw_handle(
                raw as std::os::windows::io::RawHandle,
            )
        };
        if crate::signals::send_signal(pid, stop).is_err() {
            // No thread changed state (the Windows STOP path fails
            // only then): the child most likely finished in the race
            // between the last slice poll and the suspend, and a
            // finished child reports its natural status, not a stop.
            // Otherwise it keeps running. `owned` closes the duplicate
            // either way.
            return child.try_wait().ok().flatten();
        }
        self.windows_mark_fg_stopped(pid, command, stop);
        self.background_children
            .insert(pid, crate::fd::SpawnedChild::from_owned_handle(owned, pid));
        Some(std::process::ExitStatus::from_raw((128 + stop) as u32))
    }

    /// rubash#4607 (Windows only): terminate a foreground external child on
    /// console `Ctrl-\` (`SIGQUIT`), emit the synchronous `Quit` notice, and
    /// synthesize exit status `128 + SIGQUIT` (`131`). If the child already
    /// exited in the race before termination, report its natural exit status.
    #[cfg(not(unix))]
    fn windows_quit_fg_child(
        &mut self,
        child: &mut std::process::Child,
        command: &str,
    ) -> Result<Option<std::process::ExitStatus>, ExecuteError> {
        use std::os::windows::process::ExitStatusExt;
        if let Some(natural) = child.try_wait().map_err(ExecuteError::IoError)? {
            super::read_helpers::note_reaped_child_cpu(child);
            return Ok(Some(natural));
        }
        let quit = crate::signals::SIGQUIT_NUMBER;
        let pid = child.id();
        let _ = child.kill();
        let _ = child.wait();
        super::read_helpers::note_reaped_child_cpu(child);
        self.print_fg_signal_notice_now(pid, quit, command.to_string())?;
        Ok(Some(std::process::ExitStatus::from_raw(
            (128 + quit) as u32,
        )))
    }

    /// rubash#2398: the interactive foreground wait with job control
    /// live (see job_control_wait for the gate). GNU's shape: the
    /// child was made a process-group leader at spawn (jobs.c:2390),
    /// wait_for operates on a registered job (jobs.c:3064), the
    /// terminal belongs to the child's pgrp for the whole wait
    /// (give_terminal_to, jobs.c:4999 — handed over at jobs.c:2400
    /// for a fresh job, reclaimed for shell_pgrp at jobs.c:3253), and
    /// waitchld waits with WUNTRACED (jobs.c:4077), so a stop is a
    /// wait outcome, not a hang: the job is marked Stopped, becomes
    /// current, and the wait's verdict is 128 + the stop signal
    /// (jobs.c:3243). A completed foreground job is deleted from the
    /// table at once; a stopped one stays — listed by `jobs`,
    /// resumable by fg/bg — with its child handle parked in
    /// background_children, the same runtime slot background jobs use.
    #[cfg(unix)]
    fn wait_fg_child_job_control(
        &mut self,
        mut child: std::process::Child,
        command: String,
        stage_commands: Vec<String>,
    ) -> Result<std::process::ExitStatus, ExecuteError> {
        use std::os::unix::process::ExitStatusExt;
        let pid = child.id();
        self.shell_state.job_table.register_process_with_stages(
            pid,
            command,
            false,
            pid,
            stage_commands,
        );
        self.shell_state.job_table.set_job_control(pid, true);
        self.note_foreground_wait();
        let Some(tty) = super::job_control_wait::controlling_tty() else {
            // The gate saw a tty a moment ago; if it is gone, degrade
            // to the plain wait rather than stranding the child.
            let status = child.wait().map_err(ExecuteError::IoError)?;
            self.shell_state.job_table.remove_job_by_pid(pid);
            return Ok(status);
        };
        super::job_control_wait::give_terminal_to(&tty, pid as i32);
        // GNU wait_for installs the recording SIGINT handler for the
        // wait (jobs.c:3086-3102, see wait_external_child): with the
        // terminal handed over, a terminal ^C reaches only the job,
        // so a shell-side SIGINT arrival during the wait is forwarded
        // to the job's group by the poll below, once — the
        // wait_fg_child_sliced discipline (rubash#1990).
        let sigint_guard = ForegroundWaitSigintGuard::hold_if_interactive_untrapped(self);
        enum FgWaitOutcome {
            Exited(std::process::ExitStatus),
            Stopped(i32),
        }
        let mut forwarded = false;
        let outcome: Result<FgWaitOutcome, std::io::Error> = loop {
            if let Err(err) = crate::fault_injection::maybe_inject_wait_eintr() {
                if err.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                break Err(err);
            }
            // rubash#4332: block in waitpid (WUNTRACED) instead of
            // polling it — the kernel wakes the wait at the child's
            // exit or stop, and a handled delivery interrupts it.
            // The forward drain runs before each block, so a SIGINT
            // recorded during the spawn is forwarded first, and one
            // recorded mid-wait is forwarded on the EINTR wake.
            if sigint_guard.is_armed() && !forwarded && fg_forward_drain(&sigint_guard) {
                forward_sigint_to_fg_child(pid as i32);
                forwarded = true;
            }
            let mut raw: libc::c_int = 0;
            let waited = unsafe { libc::waitpid(pid as i32, &mut raw, libc::WUNTRACED) };
            if waited == pid as i32 {
                if libc::WIFSTOPPED(raw) {
                    break Ok(FgWaitOutcome::Stopped(libc::WSTOPSIG(raw)));
                }
                break Ok(FgWaitOutcome::Exited(std::process::ExitStatus::from_raw(
                    raw,
                )));
            }
            if waited < 0 {
                let error = std::io::Error::last_os_error();
                match error.raw_os_error() {
                    Some(libc::EINTR) => {}
                    Some(libc::ECHILD) => {
                        // Nobody else waits on this child; an ECHILD
                        // here means its state was already collected
                        // through the handle — take the handle's word.
                        match child.wait() {
                            Ok(status) => break Ok(FgWaitOutcome::Exited(status)),
                            Err(error) => break Err(error),
                        }
                    }
                    _ => break Err(error),
                }
            }
        };
        // jobs.c:3253: the shell takes its terminal back on every way
        // out of the wait — exit, signal death, stop, or error.
        super::job_control_wait::give_terminal_to(&tty, super::job_control_wait::shell_pgrp());
        match outcome {
            Ok(FgWaitOutcome::Exited(status)) => {
                self.shell_state.job_table.remove_job_by_pid(pid);
                // rubash#1639, as in wait_external_child: a foreground
                // job's SIGINT death unwinds the executing list. Under
                // job control the verdict is the job's own death —
                // the terminal delivery never reached the shell.
                if sigint_guard.is_armed()
                    && crate::executor::wait_status::exit_status_signal(&status)
                        == Some(libc::SIGINT)
                {
                    self.fg_sigint_unwind = true;
                }
                Ok(status)
            }
            Ok(FgWaitOutcome::Stopped(stop_signal)) => {
                // waitchld's stop bookkeeping (jobs.c:4057): the
                // process and job go Stopped and the job becomes
                // current (the table's mark_stopped does all three);
                // flipping it to a background-listed job is what lets
                // jobs/fg/bg/wait resolve it from here on.
                self.shell_state
                    .job_table
                    .mark_stopped(pid, Some(stop_signal));
                if let Some(job_id) = self.shell_state.job_table.job_id_for_pid(pid) {
                    if let Some(entry) = self.shell_state.job_table.jobs.get_mut(&job_id) {
                        entry.foreground = false;
                        entry.background = true;
                    }
                }
                // rubash#2851: GNU jobs.c:4335-4343
                // set_job_status_and_cleanup — a job stopped by SIGTSTP
                // with loop_level > 0 sets `breaking = loop_level`.
                // Only SIGTSTP sets it (SIGTTIN/SIGTTOU never do).
                // The wait reads the WAITING shell's level across the
                // fork: loop_depth is already 0 inside functions and
                // subshells (GNU execute_cmd.c:5359/:1642), so the live
                // depth alone undercounts a stop inside a subshell in a
                // loop — the enclosing loops are banked in
                // subshell_saved_loop_depth (live + 1 per boundary,
                // accumulated at each subshell entry). The count is
                // consumed one level per enclosing loop driver and one
                // per subshell boundary crossed; the list walker
                // suppresses further commands while it stands (GNU
                // execute_cmd.c:635). A stop at top level (0 + 0) sets
                // nothing: the plain list continues, per the oracle. A
                // stop inside a plain function body also reads 0 — the
                // function frame reset the live depth and banked
                // nothing — so the loop continues (r70 boundary).
                if stop_signal == libc::SIGTSTP {
                    let depth =
                        self.shell_state.subshell_saved_loop_depth + self.shell_state.loop_depth;
                    if depth > 0 {
                        self.stopped_loop_breaking = depth;
                    }
                }
                // The stop notice prints here, as the wait completes
                // (jobs.c:3385) — see format_stopped_job_notice for
                // why it cannot ride the boundary flush. GNU
                // jobs.c:4690-4691 notify_of_job_status prints a
                // leading "\n" before the JSTOPPED job line
                // (rubash#2834): without it the echoed ^Z glues onto
                // the notice (`^Z[1]+  Stopped`).
                if let Some(line) = self.format_stopped_job_notice(pid) {
                    // rubash#2929: the stop notice is a shell
                    // diagnostic — it follows the shell's current fd-2
                    // binding (see report_pending_signal_notices).
                    self.write_diagnostic_fd2(b"\n");
                    self.write_diagnostic_fd2(line.as_bytes());
                }
                self.background_children
                    .insert(pid, crate::fd::SpawnedChild::from(child));
                // jobs.c:3243: the wait's verdict for a stopped job
                // is 128 + the stop signal, encoded as a plain exit
                // status so the shared post-wait handling records
                // exactly that $? and no signal-death notice.
                Ok(std::process::ExitStatus::from_raw((128 + stop_signal) << 8))
            }
            Err(error) => {
                self.shell_state.job_table.remove_job_by_pid(pid);
                Err(ExecuteError::IoError(error))
            }
        }
    }

    /// rubash#1497: execution-time gates for tail exec replacement,
    /// mirroring GNU builtins/evalstring.c:106 should_optimize_fork as
    /// re-checked when the command runs (a trap armed by an earlier
    /// command of the same -c string still blocks the replacement),
    /// plus this port's capture bookkeeping: replacement is only sound
    /// when the prepared Command inherits the process's own stdio, no
    /// capture drain or deferred fd writeback is pending, and no
    /// virtual stdin text waits in this process's memory. The DEBUG
    /// trap does NOT block (it is not a signal trap; it still fires
    /// before the command, in the shell), and neither does a RETURN
    /// trap at top level (variable_context == 0 there).
    #[cfg(unix)]
    /// rubash#1832: the state-only half of the exec-replace tail
    /// conditions — everything `exec_replace_tail_ready` checks that
    /// depends on the dispatch stamp and shell state alone, not on
    /// the resolved program, the stdio plan, or the dev-fd
    /// materialization. The env emulation folds the SHLVL adjustment
    /// into its composition under this gate (the composition is what
    /// env receives, and GNU adjusts before building it); the spawn
    /// seam still re-checks the full predicate before replacing.
    fn exec_replace_tail_state_ready(&self) -> bool {
        if self.exec_replace_dispatch_stamp.get() == 0 {
            return false;
        }
        if self.invocation_interactive() {
            return false;
        }
        if self
            .shell_state
            .env_vars
            .contains_key(crate::executor::types::FUNCTION_STDIN)
            || self.virtual_fd_stdin_remaining(0).is_some()
        {
            return false;
        }
        self.nofork_spawn_traps_allow()
    }

    /// rubash#3932: the trap gate GNU's should_optimize_fork applies
    /// (builtins/evalstring.c:106-117): EXIT/ERROR trap presence blocks
    /// (`trap '' EXIT` counts — trap.c signal_is_trapped), and any real
    /// signal trap blocks via any_signals_trapped (trap.c:650, which
    /// skips ignored dispositions and the pseudo-signal slots); the
    /// DEBUG/RETURN pseudo traps do not block (a forked child's
    /// reset_or_restore_signal_handlers clears them without functrace,
    /// trap.c:1458-1464). get_trap_action is reset-aware, so a
    /// parent-set trap inside a reset subshell child reads as unset —
    /// exactly the child-side state the mark consults.
    pub(in crate::executor) fn nofork_spawn_traps_allow(&self) -> bool {
        Self::nofork_spawn_traps_allow_in(&self.shell_state.env_vars)
    }

    /// rubash#3932: the same gate evaluated against the shape the forked
    /// comsub child would see — the shortcut spawner runs at expansion
    /// time on the parent executor, but GNU consults should_suppress_fork
    /// in the forked child whose trap table was reset
    /// (trap.c reset_or_restore_signal_handlers), so a parent-set trap
    /// must not block while one armed inside the body would.
    pub(in crate::executor) fn nofork_spawn_traps_allow_for_subshell_child(&self) -> bool {
        let mut child_table = self.shell_state.env_vars.clone();
        crate::builtins::trap::reset_for_subshell_child(&mut child_table);
        Self::nofork_spawn_traps_allow_in(&child_table)
    }

    fn nofork_spawn_traps_allow_in(env: &crate::shell::var_table::VarTable) -> bool {
        // EXIT and ERR traps block by presence (GNU signal_is_trapped
        // counts `trap ''` too); get_trap_action is reset-aware.
        if crate::builtins::trap::get_trap_action(env, "EXIT").is_some()
            || crate::builtins::trap::get_trap_action(env, "ERR").is_some()
        {
            return false;
        }
        // Any real signal trap blocks, again by presence. Pseudo
        // signals and bookkeeping keys share the trap prefix without
        // being signal traps.
        let reset = env
            .get(crate::builtins::trap::TRAP_RESET)
            .map(String::as_str)
            .unwrap_or("");
        for key in env.keys() {
            let Some(signal) = key.strip_prefix(crate::builtins::trap::TRAP_PREFIX) else {
                continue;
            };
            match signal {
                "EXIT" | "ERR" | "ERROR" | "DEBUG" | "RETURN" | "RESET" | "ORIG_IGN" => {}
                _ if reset.split(':').any(|name| name == signal) => {}
                // GNU excludes ignored signals from any_signals_trapped
                // (trap.c:655 `(sigmodes[i] & SIG_IGNORED) == 0`): an
                // empty trap action — `trap '' SIG`, or the async child's
                // SIGINT/SIGQUIT disposition bookkeeping — is an ignored
                // signal, not a user trap, and must not block the mark.
                _ if env.get(key).is_some_and(|action| action.is_empty()) => {}
                _ => return false,
            }
        }
        true
    }

    /// rubash#3932: whether the armed nofork face may adjust the child's
    /// SHLVL at this spawn — the trap-gated faces consult the live trap
    /// state (GNU re-consults should_optimize_fork for a paren body's
    /// connection tail at execute_connection time, execute_cmd.c
    /// 2886/2956, so a trap an earlier body command armed blocks); the
    /// async faces are unconditional (execute_cmd.c:4553 marks
    /// CMD_NO_FORK in the forked async child without a shape or trap
    /// consult).
    pub(in crate::executor) fn nofork_spawn_adjust_allowed(&self) -> bool {
        if self.nofork_spawn_dispatch_stamp.get() == 0 {
            return false;
        }
        if self.nofork_spawn_face_unconditional.get() {
            return true;
        }
        if self.nofork_spawn_face_child_trap_reset.get() {
            return self.nofork_spawn_traps_allow_for_subshell_child();
        }
        self.nofork_spawn_traps_allow()
    }

    /// rubash#3932: the exported level for a nofork-face spawn — GNU
    /// adjust_shell_level(-1) reads the CURRENT SHLVL variable and
    /// clamps at 0 (variables.c:849-892); in the forked child faces the
    /// command's own prefix temp assignments are already bound into the
    /// child's variable table, so the current value is the one the
    /// adjustment reads (GNU `SHLVL=9 ( printenv SHLVL )` exports 8).
    pub(in crate::executor) fn nofork_spawn_adjusted_shlvl(&self) -> String {
        self.current_shlvl_value()
            .saturating_sub(1)
            .max(0)
            .to_string()
    }

    /// rubash#3932: platform-neutral form of the exec-replace tail state
    /// gate (the -c tail stamp's interactive/trap/FUNCTION_STDIN
    /// conditions) for the plain-spawn seam; unix-only because the -c
    /// exec replacement itself is.
    #[cfg(unix)]
    fn exec_replace_tail_state_ready_any(&self) -> bool {
        self.exec_replace_tail_state_ready()
    }

    #[cfg(not(unix))]
    fn exec_replace_tail_state_ready_any(&self) -> bool {
        false
    }

    #[cfg(unix)]
    fn exec_replace_tail_ready(
        &self,
        cmd: &CommandNode,
        program: &Path,
        dev_ops: &crate::executor::dev_fd_operands::DevOperandMaterialization,
    ) -> bool {
        // rubash#4211: process replacement is a process-owner-only
        // operation. The standalone binary opts in because its process
        // IS the shell; embedded Sessions never do, and fork-copy
        // executors share a process that must survive them. This gate
        // is the last invariant before `Command::exec` / the fallback
        // `std::process::exit`, so it must stand here even though the
        // -c tail stamp is normally armed only by main.rs.
        if !crate::builtins::exec::process_replacement_enabled() || !self.owns_process_image {
            return false;
        }
        if !self.exec_replace_tail_state_ready() {
            return false;
        }
        if !crate::executor::path::program_execs_directly(program) {
            return false;
        }
        // CapturePipe means the parent must drain the child's output
        // itself — impossible after a process replacement.
        // LiveHandles is the opposite shape: the prepared Command
        // already carries the real destination handles (files, pipes,
        // fd-table bindings), which an exec inherits unchanged, and
        // the parent's only post-spawn duty was the wait.
        if matches!(
            self.external_stdio_outcome,
            Some(super::external_redirects::ExternalStdioOutcome::CapturePipe(..))
        ) || self.external_needs_fd_copy_capture(cmd)
        {
            return false;
        }
        if dev_ops.has_deferred_flushes() {
            return false;
        }
        true
    }

    /// rubash#1497: GNU execute_cmd.c:5813-5819 — on the nofork path
    /// the shell decrements its level (adjust_shell_level(-1)) before
    /// building the export environment, so the replaced process sees
    /// the level the shell itself inherited. The adjustment reads the
    /// CURRENT SHLVL variable (prefix temp assignments are not yet
    /// committed when execute_disk_command runs), clamps at 0, and the
    /// variable is (re)created in the child environment even when the
    /// shell variable is absent or unexported.
    /// rubash#1497: the shell's current SHLVL as a number — an absent
    /// or unparseable value counts as 0 (GNU adjust_shell_level works
    /// on the variable's numeric value; see execute_cmd.c:5819).
    pub(in crate::executor) fn current_shlvl_value(&self) -> i64 {
        self.shell_state
            .env_vars
            .get("SHLVL")
            .and_then(|value| value.trim().parse().ok())
            .unwrap_or(0)
    }

    #[cfg(not(unix))]
    fn exec_replace_adjusted_shlvl(&self) -> String {
        // The -c tail exec replacement is unix-only (rubash#1497); on
        // non-unix the -c tail stamp never arms, so this read is a
        // defensive fallback that mirrors the unix adjustment.
        self.current_shlvl_value()
            .saturating_sub(1)
            .max(0)
            .to_string()
    }

    #[cfg(unix)]
    fn exec_replace_adjusted_shlvl(&self) -> String {
        // GNU reads the CURRENT variable, which never includes the
        // tail command's own prefix temp assignments; this port has
        // committed them into env_vars by spawn time, so the value
        // frozen at dispatch (exec_replace_shlvl_snapshot) is the one
        // to adjust. The live read remains as a defensive fallback.
        let current = self
            .exec_replace_shlvl_snapshot
            .get()
            .unwrap_or_else(|| self.current_shlvl_value());
        current.saturating_sub(1).max(0).to_string()
    }

    /// Raw-fork direct async spawn (rubash#2925, unix only).
    ///
    /// GNU executes a background simple command as fork+exec
    /// (execute_cmd.c:5562+ `&`, :5709 `setup_async_signals`): the
    /// parent's fork returns immediately, so the next commands
    /// (`p=$!; kill -INT $p`) run while the child is still between
    /// fork and its SIGINT-ignore install — the kill lands, the child
    /// dies, `wait` reports 130. Rust's `Command::spawn` cannot do
    /// this: it synchronizes parent and child over an error pipe until
    /// the child execs, so by the time the parent dispatches the kill
    /// the ignore is already installed and the job survives (`w=0`,
    /// measured 15/15 on the `std` path).
    ///
    /// The child is built the way `Command::spawn` builds one, minus
    /// the sync: `chdir` to the session cwd, stdio dup2 (Null opens
    /// /dev/null in the child), close every other fd (GNU
    /// close_fd_bitmap; std's spawn does the same), the
    /// `child_pre_exec_reset_async`/`_grouped` hook, then `execve`.
    /// The grouped variant composes reset + setpgid (GNU jobs.c:2390
    /// make_child); the parent-side `group_spawned_child` completes the
    /// pair — do not add a bare setpgid at either site (the rubash#2233
    /// Gap-2 hunk that did was dropped in the merge with master).
    /// Everything the child needs is built in the parent BEFORE the
    /// fork (CStrings, argv/env pointer arrays, failure diagnostics):
    /// after fork the child makes async-signal-safe calls only
    /// (`chdir`/`open`/`dup2`/`close`/`signal`/`setpgid`/`execve`/
    /// `write`/`_exit`) and never allocates, locks, or touches Rust
    /// heap state. The fd-closing loop covers every fd the parent
    /// holds (fd table + pre-fork dups), floored at 1024 for
    /// Rust-internal descriptors outside the table; `libc` 0.2.186
    /// exposes no `close_range`, so the loop is the portable form.
    ///
    /// Execve failure (a TOCTOU race — the gate resolved the program
    /// microseconds earlier) is diagnosed by the child itself with
    /// raw `write(2)`: ENOENT takes the `spawn_error_diagnostic`
    /// classification (bad interpreter 126 / cannot-execute 127 /
    /// no-such-file 127), anything else prints the static errno text
    /// with status 126 (GNU shell_execve, execute_cmd.c:6126-6159).
    /// A `chdir` failure is rubash-specific — GNU's child inherits
    /// the already-chdir'd process cwd — and exits 1 with a
    /// diagnostic. rubash#3420: the child first fchdirs the cwd
    /// anchor fd (when it names the session cwd), so a deleted cwd
    /// whose inode the session still holds no longer fails at all;
    /// only a missing anchor plus an unresolvable spelling reaches
    /// the diagnostic. The parent returns the pid at once with no
    /// error-pipe sync; a fork/dup failure is the only parent error,
    /// reported like a `spawn` failure.
    #[cfg(unix)]
    pub(in crate::executor) fn spawn_async_direct(
        &self,
        exec_path: &std::path::Path,
        argv: &[String],
        stdio: [super::compound_exec::BackgroundStdio; 3],
        env_pairs: &[(String, String)],
        cwd: &std::path::Path,
        monitor: bool,
    ) -> std::io::Result<u32> {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;

        // ---- Parent-side preparation (may allocate; runs BEFORE fork) ----
        let mut argv_c: Vec<CString> = Vec::with_capacity(argv.len());
        for word in argv {
            argv_c.push(CString::new(word.as_str()).map_err(|_| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "argv contains an interior NUL",
                )
            })?);
        }
        let mut argv_p: Vec<*const libc::c_char> = argv_c.iter().map(|arg| arg.as_ptr()).collect();
        argv_p.push(std::ptr::null());
        let mut env_c: Vec<CString> = Vec::with_capacity(env_pairs.len());
        for (name, value) in env_pairs {
            env_c.push(
                CString::new(crate::executor::substitution_metadata::env_entry_c_bytes(
                    name, value,
                ))
                .map_err(|_| {
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidInput,
                        "environment contains an interior NUL",
                    )
                })?,
            );
        }
        let mut env_p: Vec<*const libc::c_char> =
            env_c.iter().map(|entry| entry.as_ptr()).collect();
        env_p.push(std::ptr::null());
        let exec_c = CString::new(exec_path.as_os_str().as_bytes()).map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "executable path contains an interior NUL",
            )
        })?;
        let cwd_c = CString::new(cwd.as_os_str().as_bytes()).map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "working directory contains an interior NUL",
            )
        })?;

        // Stdio: dup File fds pre-fork — a second reference, so the
        // parent dropping its File after fork cannot close the child's
        // copy before the child dup2s it.
        let mut stdio_fd: [Option<libc::c_int>; 3] = [None, None, None];
        let mut stdio_null = [false; 3];
        for (index, entry) in stdio.into_iter().enumerate() {
            match entry {
                super::compound_exec::BackgroundStdio::Inherit => {}
                super::compound_exec::BackgroundStdio::Null => {
                    stdio_null[index] = true;
                }
                super::compound_exec::BackgroundStdio::File(file) => {
                    let dup = unsafe { libc::dup(file.as_raw()) };
                    if dup < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    stdio_fd[index] = Some(dup);
                }
            }
        }

        // Highest fd the child must close: every fd the parent holds
        // (fd table + pre-fork dups), floored at 1024.
        let mut max_fd: libc::c_int = 1024;
        if let Some(highest) = self.fd_table.entries.keys().max() {
            max_fd = max_fd.max(*highest as libc::c_int);
        }
        for dup in stdio_fd.iter().flatten() {
            max_fd = max_fd.max(*dup);
        }
        // rubash#3420: the cwd anchor fd rides into the child so the
        // raw-fork half can fchdir into the session cwd's inode when
        // the path spelling no longer resolves (deleted cwd, or a
        // ghost recreated at the same path) — the same two-state ask
        // stamp_spawn_cwd makes for Command spawns. The anchor is
        // borrowed from session state (its Arc<File> outlives the
        // spawn call) and must be counted in max_fd so the close loop
        // takes it before exec, exactly like every other inherited fd.
        let anchor_fd = self.session_cwd_anchor_fd();
        if let Some(fd) = anchor_fd {
            max_fd = max_fd.max(fd);
        }

        // Failure diagnostics, pre-built (the child writes them with raw
        // write(2) — the prolog is what `report_external_spawn_error`
        // would print for the same command).
        let fail_prefix = format!("{}{}: ", self.error_prefix(), exec_path.display());
        let (enoent_message, enoent_status, enoent_sys_error) = spawn_error_diagnostic(
            exec_path,
            cwd,
            &std::io::Error::from_raw_os_error(libc::ENOENT),
        );
        // rubash#2755: the pre-built ENOENT line takes the sys_error
        // prolog (no line segment) when the classification is the
        // bad-interpreter refusal, exactly as
        // report_external_spawn_error prints it.
        let fail_enoent_text = if enoent_sys_error {
            format!(
                "{}{}: {}\n",
                self.sys_error_prefix(),
                exec_path.display(),
                enoent_message
            )
        } else {
            format!("{fail_prefix}{enoent_message}\n")
        };
        let fail_prefix_c = CString::new(fail_prefix.clone()).map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "diagnostic prefix contains an interior NUL",
            )
        })?;
        let fail_enoent_c = CString::new(fail_enoent_text).map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "diagnostic text contains an interior NUL",
            )
        })?;

        // rubash#3219: the emulated-limit pairs a child born inside
        // an in-process fork region must carry (empty outside one);
        // applied in the child's tail before execve.
        let limit_pairs = crate::builtins::ulimit::emulated_limit_pairs(&self.shell_state.env_vars);

        // ---- fork: the parent returns the pid at once, no sync. ----
        let pid = unsafe { libc::fork() };
        if pid < 0 {
            for dup in stdio_fd.iter().flatten() {
                unsafe { libc::close(*dup) };
            }
            return Err(std::io::Error::last_os_error());
        }
        if pid == 0 {
            unsafe {
                raw_fork_async_child(
                    &exec_c,
                    argv_p.as_ptr(),
                    env_p.as_ptr(),
                    &cwd_c,
                    anchor_fd,
                    stdio_fd,
                    stdio_null,
                    max_fd,
                    monitor,
                    &fail_prefix_c,
                    &fail_enoent_c,
                    enoent_status,
                    &limit_pairs,
                );
            }
        }
        for dup in stdio_fd.iter().flatten() {
            unsafe { libc::close(*dup) };
        }
        Ok(pid as u32)
    }

    // wide flat parameter list mirrors the upstream bash call shape
    #[allow(clippy::too_many_arguments)]
    fn spawn_external_process(
        &mut self,
        cmd: &CommandNode,
        program: &Path,
        mut process: Command,
        used_shell: bool,
        mut dev_ops: crate::executor::dev_fd_operands::DevOperandMaterialization,
        // rubash#1832: true when the caller composed the process
        // environment to finality itself (the `env` emulation — its
        // composition already folded the tail SHLVL adjustment in and
        // applied env's own -i/-u/assignments). The exec-replace seam
        // must not stamp SHLVL over such an environment after the
        // fact; the direct disk-command path composes from shell
        // state and passes false.
        env_composed_final: bool,
        // rubash#4629: true when the caller EMPTIED the child
        // environment before composing it (`env -i` — GNU env execve's
        // with exactly what the command line adds). The fd-carrier
        // delivery below must not stamp the __RUBASH_FD_* transport
        // keys into such an environment: GNU semantics govern the
        // ENVIRONMENT, and the carriers are rubash's private fd
        // channel, not env content. Descriptors still cross through
        // the pin plan (the fork-exec dup2 channel, which never
        // touches the environment); Windows, where the env channel is
        // the only delivery, keeps the clean-env contract with no fd
        // bindings instead — the documented cost of the ruling.
        env_cleared: bool,
        // rubash#3828: descriptions the caller's preflight walk
        // already opened for this list, by redirect position (see
        // `OutputFdState::preopened`) — the fd>=3 delivery adopts
        // them instead of re-opening by path. None when no preflight
        // ran (the async spawn paths). rubash#3875: the ENOEXEC
        // fallback legs below forward whatever entries the first
        // attempt left unconsumed instead of dropping the map.
        mut preopened: Option<
            &mut std::collections::HashMap<usize, std::rc::Rc<crate::executor::fd_table::FileFd>>,
        >,
    ) -> Result<(), ExecuteError> {
        // rubash#2255: the fd delivery (ambient table stamps, the
        // command's own numbered redirects, the unix pin
        // registration) is shared with the sequential pipeline stage
        // spawner — see apply_external_fd_delivery.
        // rubash#4629: under an explicitly cleared child environment
        // (`env -i`) the delivery collects against a scratch Command —
        // the same shape exec_child_fd_setup already runs — so the
        // __RUBASH_FD_* stamps land nowhere and only the pin plan
        // replays onto the real child. `env -i` hands the child a
        // CLEAN environment (GNU coreutils env execve's with exactly
        // the -i command-line assignments); the carriers are rubash's
        // private fd-transport channel and must not surface as child
        // env content on that face. The pins are the OS-level
        // descriptor channel and never touch the environment, so
        // descriptors GNU's fork would keep crossing still cross —
        // env -i clears the environment, not the descriptor table.
        let mut scratch;
        let stamps = if env_cleared {
            scratch = Command::new("rubash-envi-fd-delivery");
            &mut scratch
        } else {
            &mut process
        };
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut delivery =
            self.collect_external_fd_delivery(cmd, stamps, None, preopened.as_deref_mut());
        let parent_side_dups = delivery.parent_side_dups;
        #[cfg(unix)]
        if let Err(error) = self.pin_inherited_procsub_writers(&mut delivery.pins) {
            for dup in parent_side_dups {
                crate::fd::close_handle(dup);
            }
            self.procsub_captures = Default::default();
            return Err(error.into());
        }
        delivery.pins.register(&mut process);
        // rubash#2398: the job-control channel (see job_control_wait)
        // claims a plain interactive foreground spawn end to end —
        // the child leads its own process group (pre_exec below), the
        // parent repeats the setpgid after the fork (jobs.c:2455),
        // and the wait below registers the job and hands it the
        // terminal. Capture-shaped spawns keep the existing waits:
        // their readers own the child's output, and GNU's comsub
        // children share the shell's group (no WUNTRACED wait,
        // jobs.c:4077 subshell_environment condition).
        // rubash#2836 slice 4: the same claim extends to an external
        // child spawned inside an in-process subshell — GNU's subshell
        // is a real forked process in its own group, so its children
        // are waited on with WUNTRACED; here the child itself takes
        // the treatment (own group + handover + WUNTRACED wait) and on
        // a stop is parked as the subshell's job (see
        // job_control_channel_active_in_subshell and the Stopped arm
        // of wait_fg_child_job_control).
        #[cfg(unix)]
        let fg_job_control = (self.job_control_channel_active()
            || self.job_control_channel_active_in_subshell())
            && !matches!(
                self.external_stdio_outcome,
                Some(super::external_redirects::ExternalStdioOutcome::CapturePipe(..))
            )
            && !self.external_needs_fd_copy_capture(cmd);
        // rubash#229: restore GNU's child signal dispositions between fork
        // and exec (trap.c:1489 restore_original_signals) — without this a
        // policy/trap SIG_IGN in the shell survives exec and makes children
        // unkillable by that signal (sh -c 'kill -QUIT $$' exited 0).
        #[cfg(unix)]
        unsafe {
            use std::os::unix::process::CommandExt;
            process.pre_exec(crate::signals::child_pre_exec_reset);
        }
        // rubash#3219: a child born inside an in-process fork region
        // also takes the region's recorded ulimit pairs — the
        // virtualized set moved only this process's soft side, so
        // without this the child inherits the parent's hard limit
        // where GNU's forked child carries the region's pair
        // (builtins/ulimit.rs emulated_limit_pairs). No-op when no
        // cells exist (every top-level spawn).
        crate::builtins::ulimit::arm_emulated_limits(&mut process, &self.shell_state.env_vars);
        // rubash#2398: a job-control foreground child leads its own
        // process group (jobs.c:2390 make_child setpgid; a one-process
        // job's pipeline_pgrp is the child's own pid, jobs.c:2446) so
        // the terminal can be handed to its group and a ^Z stops the
        // child alone instead of the shell's whole group. Registered
        // after the signal reset; both run in the child before exec.
        #[cfg(unix)]
        if fg_job_control {
            unsafe {
                use std::os::unix::process::CommandExt;
                process.pre_exec(crate::signals::child_pre_exec_setpgid);
            }
        }

        // rubash#438: pin the buffered process-substitution pipe read ends at
        // their /dev/fd/N numbers in the child (fork-exec dup2), so the
        // literal argv word resolves through the OS /dev/fd layer like a
        // GNU fork.
        #[cfg(unix)]
        crate::executor::dev_fd_operands::attach_unix_dev_fd_operands(&mut process, &dev_ops);
        suppress_orphan_console(&mut process);
        // rubash#1497: GNU's nofork path (builtins/evalstring.c:126
        // should_suppress_fork, execute_cmd.c:5813
        // execute_disk_command): the last plain command of a -c string
        // REPLACES the shell process instead of forking. The Command
        // is fully prepared here (environment, stdio, fd channel,
        // pre_exec signal reset and /dev/fd pins), so exec it in
        // place: std's Command::exec runs the pre_exec closures
        // in-process, then execve; it returns only on failure, where
        // GNU's model has already committed — the shell diagnoses and
        // exits with the classified status rather than forking.
        #[cfg(unix)]
        if !used_shell && self.exec_replace_tail_ready(cmd, program, &dev_ops) {
            use std::io::Write;
            let _ = std::io::stdout().flush();
            let _ = std::io::stderr().flush();
            // rubash#2179: the image is about to be replaced; any
            // output-procsub feed still in flight would die with it.
            // Complete the transfers first (the consumers themselves
            // keep running, as GNU's do across this boundary).
            self.drain_procsub_feeds();
            // rubash#1832: the direct path composed this process
            // environment from the shell state, whose SHLVL is the
            // live level — stamp the adjusted one (GNU's
            // adjust_shell_level(-1) before maybe_make_export_env,
            // execute_cmd.c:5813-5817). An env-emulation process
            // (env_composed_final) already carries the composition's
            // final value: stamping here would resurrect a variable
            // env's -i/-u deliberately removed or supersede an
            // explicit assignment.
            if !env_composed_final {
                process.env("SHLVL", self.exec_replace_adjusted_shlvl());
            }
            use std::os::unix::process::CommandExt;
            let error = process.exec();
            let _ = self.report_external_spawn_error(cmd, program, error);
            std::process::exit(self.exit_code);
        }
        // rubash#1035: GNU shell_execve (execute_cmd.c:6126) execs the
        // program directly and only consults the file's first bytes when
        // the kernel refuses (ENOEXEC). Rust's spawn (posix_spawn) never
        // surfaces that refusal for scripts without `#!`: libc runs them
        // under /bin/sh instead — the WRONG shell (no `trap -p`, wrong
        // traps, wrong POSIX mode). Pre-empt the spawn for files the
        // kernel could not exec and feed the refusal classifier below a
        // synthetic ENOEXEC, so the ENOEXEC shell-script fallback (or the
        // bad-interpreter/binary refusal) applies exactly as if execve
        // had refused. The small header sniff costs microseconds against
        // the millisecond spawn; `used_shell` spawns already run under a shell
        // and skip it. Unix-only: Windows routes scripts through the shell
        // fallback before reaching any spawn (should_run_with_shell), so a
        // magic sniff here would only misroute batch files and MZ images.
        // The synthetic refusal must be ENOEXEC specifically: a file
        // without any execute bit would fail execve with EACCES instead,
        // and GNU reports that as Permission denied / 126 with no
        // shell-script fallback (execute_cmd.c:6126-6159 shell_execve;
        // rubash#1459). Non-executable files therefore take the real
        // spawn so the genuine EACCES reaches the diagnostic path.
        let spawned = if !used_shell
            && cfg!(unix)
            && !crate::executor::path::program_execs_directly(program)
            && crate::executor::path::is_executable_file(program)
        {
            Err(std::io::Error::from_raw_os_error(8))
        } else {
            // rubash#3932: a nofork-face spawn exports live-1 — GNU's
            // execute_disk_command decrements the level and rebuilds the
            // export environment on the nofork path (execute_cmd.c
            // 5813-5819, adjust_shell_level variables.c:849-892). The
            // adjustment reads the CURRENT variable (the forked-child
            // faces bind the command's prefix temp assignments first),
            // clamps at 0, and rebinds + auto-exports, so the entry is
            // written even when the shell's own SHLVL is absent or
            // unexported. An env-emulation process composed its child
            // environment to finality (the `env` builtin folds the
            // adjustment itself under the same face); stamping here
            // would resurrect an entry env's -i/-u removed.
            //
            // The -c tail stamp joins it for spawn shapes the exec
            // replacement itself refuses (rubash#1497): a respawned
            // child's captured -c tail — the process-substitution and
            // coproc producer children run `-c <body>` with their
            // stdout on the capture pipe, and GNU still marks that
            // body's single plain command (should_suppress_fork consults
            // no capture state), so the plain spawn carries the same
            // adjusted level the replaced process would have. The
            // state gate is the exec-replace face's own (interactive,
            // traps, FUNCTION_STDIN); the capture/refusal gates stay
            // exec-specific.
            let exec_replace_face = self.exec_replace_dispatch_stamp.get() != 0
                && self.exec_replace_tail_state_ready_any();
            // rubash#4446: a nofork / exec-replacement spawn takes
            // this layer's own fork slot — the child replaces the
            // layer's process image (GNU should_suppress_fork), so
            // its parent is the layer ABOVE this one, not this layer:
            // restamp the spawn-PPID over the child-of-layer value
            // the composition produced, or clear it when the layer
            // above is the real process level (getppid answers
            // correctly there). Ordinary spawns keep the composed
            // child-of-layer stamp. The unconditional face is the
            // async dispatch (execute_background_ast_command arms
            // CMD_NO_FORK for the SHLVL fold only): a background job
            // is a child of the layer that launched it — the layer
            // outlives it — so it is never restamped.
            if (self.nofork_spawn_dispatch_stamp.get() != 0
                && !self.nofork_spawn_face_unconditional.get())
                || exec_replace_face
            {
                let real_pid = std::process::id();
                let parent_layer = self.nofork_effective_parent_layer_pid();
                if parent_layer != real_pid {
                    process.env(SPAWN_PPID_KEY, format!("{parent_layer}:{real_pid}"));
                } else {
                    process.env_remove(SPAWN_PPID_KEY);
                }
            }
            if !env_composed_final && (self.nofork_spawn_adjust_allowed() || exec_replace_face) {
                let adjusted = if self.nofork_spawn_dispatch_stamp.get() != 0 {
                    self.nofork_spawn_adjusted_shlvl()
                } else {
                    self.exec_replace_adjusted_shlvl()
                };
                process.env("SHLVL", adjusted);
            }
            crate::fault_injection::spawn_command(&mut process)
        };
        // Drop the Command NOW: std retains every `Stdio::from(..)` it was
        // given (the #144 shared capture-pipe write clones among them), so a
        // still-live Command keeps the pipe's write end open in the parent
        // and the post-exit drain below would block on an EOF that cannot
        // arrive even after the child is gone. The child already holds its
        // own duplicated inheritable handles; GNU closes the parent's copies
        // right after the fork (redir.c do_redirection_internal runs in the
        // child).
        drop(process);
        // Drop the parent's numbered and stdio writers before waiting
        // for EOF, including on a failed spawn.
        let procsub_captures = std::mem::take(&mut self.procsub_captures).drains;
        match spawned {
            Ok(mut child) => {
                adopt_orphan_console(child.id());
                // rubash#2398: jobs.c:2455 — the parent repeats the
                // setpgid after the fork, closing the race where the
                // terminal handoff (or a group signal) targets the
                // child's new group before the child's own pre_exec
                // setpgid has run.
                #[cfg(unix)]
                if fg_job_control {
                    crate::signals::group_spawned_child(child.id());
                }
                for dup in parent_side_dups {
                    crate::fd::close_handle(dup);
                }
                // Start before feeding stdin, just like the capture below.
                // The deferred consumer still starts at command finish.
                let procsub_drains: Vec<_> = procsub_captures
                    .into_iter()
                    .map(|(mut reader, mut carrier)| {
                        std::thread::spawn(move || std::io::copy(&mut reader, &mut carrier))
                    })
                    .collect();
                // rubash#2094: when the stdio plan left a capture pipe to
                // collect, start draining it NOW — before the stdin feed
                // below and before the child wait. The feed is a
                // synchronous write_all of the whole payload; once the
                // payload and the child's output each exceed the pipe
                // buffer, the child stops reading (its output pipe is
                // full), the feed blocks mid-payload, and a drain that
                // only starts after the feed never runs — a three-way
                // deadlock (`out=$(dl | command sed …)` with ~128 KiB in
                // flight; measured hang threshold between 135,000 and
                // 140,000 bytes of payload). GNU forks, so its drain is
                // concurrent by construction: subst.c:7143
                // command_substitute dups the capture pipe into the
                // child, and the parent reads it (subst.c:7437
                // read_comsub) BEFORE waiting (subst.c:7441 wait_for).
                // This is the same discipline niubash#158 applied to the
                // concurrent pipeline members (drain the last member
                // before waiting on the producers). A non-capture outcome
                // is put back untouched for the handling below.
                // GNU execute_cmd.c:2620 execute_pipeline closes unused
                // readers. On Windows the default SIGPIPE disposition uses
                // a capture pipe instead. Stop its drain at the first byte
                // beyond capacity so the existing capture write reports
                // EPIPE and the child loses its reader even for endless output.
                let drain_limit = if super::shell_options::stdout_capture_budget_armed() {
                    super::shell_options::DEAD_PIPE_CAPACITY as u64 + 1
                } else {
                    u64::MAX
                };
                let capture_drain = match self.external_stdio_outcome.take() {
                    Some(super::external_redirects::ExternalStdioOutcome::CapturePipe(
                        reader,
                        capture_generation,
                    )) => Some((
                        std::thread::spawn(move || {
                            use std::io::Read;
                            let mut reader = reader.take(drain_limit);
                            let mut merged = Vec::new();
                            reader.read_to_end(&mut merged).map(|_| merged)
                        }),
                        capture_generation,
                    )),
                    other => {
                        self.external_stdio_outcome = other;
                        None
                    }
                };
                // Only materialize the virtual stdin text when the child
                // actually owns a pipe — `<&N` on a real file handle uses
                // Stdio::from(dup) (no child.stdin to take), and draining
                // the fd to build a dropped string would corrupt the shared
                // offset.
                if let Some(mut stdin) = child.stdin.take() {
                    if let Some(input) = self.stdin_string_for_command_mut(cmd) {
                        // The input is shell text: raw-byte marker pairs
                        // (heredoc bodies, expanded bytes) must decode to
                        // real bytes for the child (GNU writes fd bytes).
                        // The feed itself must never fail the command or
                        // kill the shell when the child exits without
                        // reading (rubash#1822) — see feed_child_stdin.
                        crate::executor::shell_options::feed_child_stdin(
                            &mut stdin,
                            &crate::executor::substitution_metadata::shell_text_to_raw_bytes(
                                &input,
                            ),
                        )?;
                    }
                }

                if let Some((drain, capture_generation)) = capture_drain {
                    // rubash#2094: the capture drain has been running on
                    // its thread since before the stdin feed; the child
                    // wait, the signal-death note, the SIGCHLD trap and
                    // the generation-addressed routing keep exactly the
                    // order the serial drain produced (drain -> wait ->
                    // note -> trap -> route is observationally wait ->
                    // note -> trap -> route once the drain overlaps the
                    // feed). EOF follows the child's exit — the parent's
                    // own write-end copies dropped with the Command — so
                    // the join only collects the drained bytes.
                    let foreground_pid = child.id();
                    let status = self
                        .wait_external_child(&mut child, &self.signal_notice_command_text(cmd))?;
                    if let Some(signal) = crate::executor::wait_status::exit_status_signal(&status)
                    {
                        self.print_fg_signal_notice_now(
                            foreground_pid,
                            signal,
                            self.signal_notice_command_text(cmd),
                        )?;
                    }
                    self.run_sigchld_trap_for_reaped_child()?;
                    let merged = drain.join().map_err(|_| {
                        ExecuteError::IoError(std::io::Error::other(
                            "stdout capture drain thread panicked",
                        ))
                    })??;
                    match super::shell_options::write_stdout_capture_at_generation(
                        &merged,
                        capture_generation,
                    ) {
                        Ok(()) => {
                            self.exit_code =
                                crate::executor::wait_status::process_exit_status(&status);
                        }
                        Err(err)
                            if err.kind() == std::io::ErrorKind::BrokenPipe
                                && (super::shell_options::active_capture_stream().is_some()
                                    || super::shell_options::stdout_capture_budget_armed()) =>
                        {
                            self.exit_code = 141;
                        }
                        Err(err) => return Err(ExecuteError::IoError(err)),
                    }
                } else if let Some(outcome) = self.external_stdio_outcome.take() {
                    // niubash#144: the stdio plan already gave the child real
                    // handles; only the shared capture pipe needs collecting.
                    // Drain it to EOF first — the merged bytes stream in true
                    // write order through the ONE pipe both fds dup onto
                    // (GNU redir.c:1169-1170), unlike the retired two-pipe
                    // capture-replay.
                    let foreground_pid = child.id();
                    if let super::external_redirects::ExternalStdioOutcome::CapturePipe(
                        reader,
                        capture_generation,
                    ) = outcome
                    {
                        // Fallback for an outcome re-armed after the
                        // drain start above (no producer does so today —
                        // CapturePipe outcomes are claimed by capture_drain
                        // before the feed). Kept so this branch stays
                        // total over the outcome enum.
                        use std::io::Read;
                        let mut merged = Vec::new();
                        reader.take(drain_limit).read_to_end(&mut merged)?;
                        let status = self.wait_external_child(
                            &mut child,
                            &self.signal_notice_command_text(cmd),
                        )?;
                        if let Some(signal) =
                            crate::executor::wait_status::exit_status_signal(&status)
                        {
                            self.print_fg_signal_notice_now(
                                foreground_pid,
                                signal,
                                self.signal_notice_command_text(cmd),
                            )?;
                        }
                        self.run_sigchld_trap_for_reaped_child()?;
                        // Route the merged stream into the capture the
                        // plan materialized the pipe for — addressed by
                        // its recorded generation, NOT through fd 1's
                        // current endpoint: a function-call wrap may have
                        // rebound fd 1 since the plan (rubash#2031:
                        // `$(f 2>&1 >/dev/null)`, f's external leaf wrote
                        // its stderr into the capture pipe, and resolving
                        // the drain through fd 1 landed the bytes in the
                        // /dev/null target file instead of the
                        // substitution's capture).
                        super::shell_options::write_stdout_capture_at_generation(
                            &merged,
                            capture_generation,
                        )
                        .map_err(ExecuteError::IoError)?;
                        self.exit_code = crate::executor::wait_status::process_exit_status(&status);
                    } else {
                        // rubash#2398: the LiveHandles outcome is the
                        // plain interactive shape (the stdio plan arms
                        // it for every planned spawn) — the job-control
                        // wait claims it exactly like the no-outcome
                        // plain branch below; only CapturePipe outcomes
                        // stay on the existing wait (see fg_job_control).
                        #[cfg(unix)]
                        let wait_result = if fg_job_control {
                            self.wait_fg_child_job_control(
                                child,
                                self.signal_notice_command_text(cmd),
                                bash_job_stage_commands(cmd),
                            )
                        } else {
                            self.wait_external_child(
                                &mut child,
                                &self.signal_notice_command_text(cmd),
                            )
                        };
                        #[cfg(not(unix))]
                        let wait_result = self
                            .wait_external_child(&mut child, &self.signal_notice_command_text(cmd));
                        let status = wait_result?;
                        if let Some(signal) =
                            crate::executor::wait_status::exit_status_signal(&status)
                        {
                            self.print_fg_signal_notice_now(
                                foreground_pid,
                                signal,
                                self.signal_notice_command_text(cmd),
                            )?;
                        }
                        self.exit_code = crate::executor::wait_status::process_exit_status(&status);
                        // A reaped foreground child delivers SIGCHLD in
                        // GNU bash; a set trap runs once at this boundary
                        // (trap8.sub).
                        self.run_sigchld_trap_for_reaped_child()?;
                    }
                } else if self.external_needs_fd_copy_capture(cmd) {
                    let foreground_pid = child.id();
                    self.note_foreground_wait();
                    match child.wait_with_output() {
                        Ok(output) => {
                            self.exit_code = 0;
                            // rubash#229/#2769: a foreground child killed by
                            // a signal gets the jobs.c notify_of_job_status
                            // stderr notice synchronously at its wait
                            // (jobs.c:3385), not at the reader boundary.
                            if let Some(signal) =
                                crate::executor::wait_status::exit_status_signal(&output.status)
                            {
                                self.print_fg_signal_notice_now(
                                    foreground_pid,
                                    signal,
                                    self.signal_notice_command_text(cmd),
                                )?;
                            }
                            // A reaped foreground child delivers SIGCHLD in
                            // GNU bash; a set trap runs once at this
                            // boundary (trap8.sub).
                            self.run_sigchld_trap_for_reaped_child()?;
                            self.write_external_captured_streams(
                                cmd,
                                &output.stdout,
                                &output.stderr,
                            )?;
                            if self.exit_code == 0 {
                                self.exit_code = crate::executor::wait_status::process_exit_status(
                                    &output.status,
                                );
                            }
                        }
                        Err(error) => self.report_external_spawn_error(cmd, program, error)?,
                    }
                } else {
                    let foreground_pid = child.id();
                    // rubash#2398: with the job-control channel live,
                    // the wait is the WUNTRACED one — it registers the
                    // job, hands over the terminal, and returns 128 +
                    // stop-signal for a stopped child (jobs.c:3243),
                    // parking the child handle in background_children
                    // for fg/bg/wait. The post-wait handling below
                    // (signal-death note, exit code, SIGCHLD trap) is
                    // shared: a stopped status carries no signal, so
                    // only the exit code moves.
                    #[cfg(unix)]
                    let wait_result = if fg_job_control {
                        self.wait_fg_child_job_control(
                            child,
                            self.signal_notice_command_text(cmd),
                            bash_job_stage_commands(cmd),
                        )
                    } else {
                        self.wait_external_child(&mut child, &self.signal_notice_command_text(cmd))
                    };
                    #[cfg(not(unix))]
                    let wait_result =
                        self.wait_external_child(&mut child, &self.signal_notice_command_text(cmd));
                    match wait_result {
                        Ok(status) => {
                            // rubash#229/#2769: print the signal-death
                            // notice synchronously at the wait
                            // (jobs.c:3385), not at the reader boundary.
                            if let Some(signal) =
                                crate::executor::wait_status::exit_status_signal(&status)
                            {
                                self.print_fg_signal_notice_now(
                                    foreground_pid,
                                    signal,
                                    self.signal_notice_command_text(cmd),
                                )?;
                            }
                            self.exit_code =
                                crate::executor::wait_status::process_exit_status(&status);
                            // A reaped foreground child delivers SIGCHLD in
                            // GNU bash; a set trap runs once at this boundary
                            // (trap8.sub).
                            self.run_sigchld_trap_for_reaped_child()?;
                        }
                        Err(ExecuteError::IoError(error)) => {
                            self.report_external_spawn_error(cmd, program, error)?
                        }
                        // An untrapped terminating signal observed mid-wait:
                        // GNU's SIG_DFL kills the shell while it is still
                        // inside wait_for, so the 128+sig exit propagates
                        // instead of being reported as a spawn failure.
                        Err(error) => return Err(error),
                    }
                }
                for drain in procsub_drains {
                    drain.join().map_err(|_| {
                        std::io::Error::other("process substitution drain panicked")
                    })??;
                }
                // /dev/fd operands materialized as temps resolve now: write
                // endpoints flush into their target and consumed input fds
                // advance (GNU dup shares the fd offset).
                self.finish_dev_fd_operands(dev_ops);
            }
            Err(error) => {
                for dup in parent_side_dups {
                    crate::fd::close_handle(dup);
                }
                // The failed spawn never consumed the stdio plan; drop it so
                // no later command mistakes it for its own.
                self.external_stdio_outcome = None;
                if !used_shell && is_exec_format_error(&error) {
                    // GNU execute_cmd.c:6139-6233 (shell_execve): when the OS
                    // refuses to exec a file, its first bytes decide. A #!
                    // interpreter specifier whose interpreter cannot be
                    // resolved is refused ("bad interpreter", EX_NOEXEC =
                    // 126) instead of falling back to shell-script
                    // execution; a binary file (NUL in the first line, ELF
                    // magic) is refused as "cannot execute binary file"
                    // (EX_BINARY_FILE = 126).
                    if let Some((diagnostic, _)) = self.exec_format_refusal(cmd, program) {
                        let mut stderr = Vec::new();
                        let _ = writeln!(&mut stderr, "{diagnostic}");
                        // rubash#2602: the spawn produced no child and
                        // no fallback re-spawns it on this path — the
                        // operand record must not perform the deferred
                        // finish when it drops (nothing was consumed).
                        dev_ops.disarm_finish();
                        self.finish_external_error(cmd, &stderr, 126)?;
                        return Ok(());
                    }
                    // GNU execute_cmd.c:6237-6260: a text file the kernel
                    // refuses (ENOEXEC) is executed by the forked child as
                    // THIS shell in-process (args[0] = shell_name,
                    // sh_longjmp subshell_top_level -> shell.c:429-464
                    // shell_reinitialize) — a fresh shell with exported-env
                    // only and kernel-preserved SIG_IGN dispositions, NOT
                    // /bin/sh (trap2.sub's ERR trap and trap1.sub's
                    // `trap -p` must run under bash semantics). The Windows
                    // mailbox keeps the find_shell spawn: it cannot observe
                    // a real execve refusal for extensionless text files.
                    if cfg!(unix) {
                        // rubash#2345: on a rooted, opted-in executor
                        // the re-entry is a real spawn of this binary
                        // on the script — the forked-child boundary
                        // itself — prepared exactly like the
                        // find_shell spawn below (same cwd, env, and
                        // redirect application; the script argument
                        // carries the re-entry spelling so the child's
                        // $0/BASH_SOURCE match GNU's recorded name).
                        // Hosts and clones keep the in-process entry.
                        if self.real_shell_children_apply() {
                            if let (Ok(exe), Some(spelling)) = (
                                std::env::current_exe(),
                                self.enoexec_script_spelling(cmd, program),
                            ) {
                                let mut exe_process = Command::new(exe);
                                exe_process.arg(spelling);
                                exe_process.args(&cmd.words[1..]);
                                // G-02: children are born in the session cwd.
                                self.stamp_spawn_cwd(&mut exe_process);
                                self.apply_external_environment(cmd, &mut exe_process, program);
                                // rubash#2602: a redirect-setup failure
                                // here means no child ever ran on either
                                // spawn attempt — disarm the operand
                                // record before returning. (On success
                                // the record moves into the recursive
                                // spawn below, still armed.)
                                if let Err(error) = self.apply_external_redirects(
                                    cmd,
                                    &mut exe_process,
                                    preopened.as_deref_mut(),
                                ) {
                                    dev_ops.disarm_finish();
                                    return Err(error);
                                }
                                return self.spawn_external_process(
                                    cmd,
                                    program,
                                    exe_process,
                                    true,
                                    dev_ops,
                                    env_composed_final,
                                    env_cleared,
                                    preopened,
                                );
                            }
                        }
                        self.execute_enoexec_shell_script(cmd, program)?;
                        return Ok(());
                    }
                    if let Some(shell) = find_shell(&self.shell_state.env_vars) {
                        let mut shell_process = Command::new(shell);
                        shell_process.arg(program);
                        shell_process.args(&cmd.words[1..]);
                        // G-02: children are born in the session cwd.
                        self.stamp_spawn_cwd(&mut shell_process);
                        self.apply_external_environment(cmd, &mut shell_process, program);
                        // rubash#2602: same disarm as the re-entry
                        // spawn above — a redirect-setup failure means
                        // no child ever ran.
                        if let Err(error) = self.apply_external_redirects(
                            cmd,
                            &mut shell_process,
                            preopened.as_deref_mut(),
                        ) {
                            dev_ops.disarm_finish();
                            return Err(error);
                        }
                        return self.spawn_external_process(
                            cmd,
                            program,
                            shell_process,
                            true,
                            dev_ops,
                            env_composed_final,
                            env_cleared,
                            preopened,
                        );
                    }
                }
                // rubash#2602: a plain spawn failure with no fallback
                // taken — no child ran, so the operand record drops
                // disarmed (its donors stay untouched, as GNU's fork
                // failure leaves the parent's offsets alone).
                dev_ops.disarm_finish();
                self.report_external_spawn_error(cmd, program, error)?;
            }
        }

        Ok(())
    }

    /// GNU execute_cmd.c:6139-6233 (shell_execve + execute_shell_script):
    /// classify a file the OS refused to exec. Returns the refusal
    /// diagnostic and exit status when the file must not fall back to
    /// shell-script execution: an unresolvable #! interpreter ("bad
    /// interpreter", EX_NOEXEC) or a binary first line ("cannot execute
    /// binary file", EX_BINARY_FILE). None means the ENOEXEC fallback
    /// (running the file as a shell script) may proceed.
    pub(in crate::executor) fn exec_format_refusal(
        &self,
        cmd: &CommandNode,
        program: &Path,
    ) -> Option<(String, i32)> {
        let sample = std::fs::read(program).ok()?;
        if sample.len() >= 2 && sample[0] == b'#' && sample[1] == b'!' {
            let line_end = sample
                .iter()
                .position(|&byte| byte == b'\n')
                .unwrap_or(sample.len());
            let line = String::from_utf8_lossy(&sample[2..line_end]);
            let mut interp_words = line.split_whitespace();
            if let Some(interp) = interp_words.next() {
                // Kernel #! exec (execve(2)): the interpreter is the first
                // word with one optional argument. `#!/usr/bin/env sh` makes
                // the kernel exec /usr/bin/env with `sh` as its single
                // argument, and env(1) then execs the first `sh` found on
                // PATH (GNU baseline: `PATH=<dir>:$PATH tool alpha beta`
                // prints script:<joined-path>:alpha:2, exit 0). GNU bash
                // never sees that exchange on Linux — shell_execve
                // (execute_cmd.c:6126) only reports "bad interpreter"
                // (execute_cmd.c:6184) when the kernel's own execve failed,
                // e.g. `#!/no/such/interp` -> 126. Windows has no kernel #!
                // and no /usr/bin/env, so this mailbox stands in for both:
                // an `env` launcher resolves through the FOLLOWING word —
                // the program env would exec — and that target decides the
                // refusal. When the target itself is missing, GNU's exit is
                // env's 127 with env's own diagnostic, approximated here by
                // the same refusal shape with env's message text.
                let (effective_interp, env_launcher) = if std::path::Path::new(interp)
                    .file_name()
                    .is_some_and(|base| base == "env")
                {
                    match interp_words.next() {
                        Some(target) => (target, true),
                        None => (interp, false),
                    }
                } else {
                    (interp, false)
                };
                // GNU execute_shell_script re-execs through the named
                // interpreter; when it resolves, the shell-script fallback
                // stands in for that exec here. The standard shells resolve
                // through the fallback without a refusal.
                let interp_resolves = matches!(effective_interp, "sh" | "bash" | "dash" | "rubash")
                    || effective_interp.ends_with("/sh")
                    || effective_interp.ends_with("/bash")
                    || crate::executor::path::find_user_command(
                        effective_interp,
                        &self.shell_state.env_vars,
                    )
                    .is_some();
                if !interp_resolves {
                    // A missing env target is the env child's own failure
                    // (GNU: `env: 'x': No such file or directory`, exit
                    // 127, printed by /usr/bin/env itself); a missing
                    // direct interpreter is the shell_execve refusal
                    // (execute_cmd.c:6184, exit 126).
                    let diagnostic = if env_launcher {
                        format!("env: '{effective_interp}': No such file or directory")
                    } else {
                        let interp = match interp.strip_suffix('\r') {
                            Some(stem) => format!("{stem}^M"),
                            None => interp.to_string(),
                        };
                        format!(
                            "{}{}: {}: bad interpreter: No such file or directory",
                            self.sys_error_prefix(),
                            cmd.words.first().map(String::as_str).unwrap_or_default(),
                            interp
                        )
                    };
                    return Some((diagnostic, if env_launcher { 127 } else { 126 }));
                }
                return None;
            }
        }
        if crate::script_driver::check_binary_file(&sample) {
            // The refusal is internal_error's (execute_cmd.c:6228),
            // which carries the command's line and appends
            // strerror(ENOEXEC): GNU 5.3.20 answers `./x` (a corrupt
            // ELF image) with `bash: line 1: ./x: cannot execute
            // binary file: Exec format error`.
            return Some((
                format!(
                    "{}{}: cannot execute binary file: Exec format error",
                    self.error_prefix_for_line(cmd.line.unwrap_or(1)),
                    cmd.words.first().map(String::as_str).unwrap_or_default()
                ),
                126,
            ));
        }
        None
    }

    fn report_external_spawn_error(
        &mut self,
        cmd: &CommandNode,
        program: &Path,
        error: io::Error,
    ) -> Result<(), ExecuteError> {
        let mut stderr = Vec::new();
        // GNU report_prolog (errors.c:75-120): a script-context exec failure
        // prints `$0: line N: word: message` — the same prolog every other
        // diagnostic uses (rubash#231: the bare `rubash:` prefix dropped the
        // script/line attribution GNU prints). shell_execve's sibling
        // classifications report via internal_error / file_error, so
        // their prefix honors gnu_errfmt (rubash#1038); the
        // bad-interpreter refusal alone reports via sys_error
        // (error_prolog(0), no line segment — rubash#2755).
        // GNU shell_execve (execute_cmd.c:6126-6159) reports the execve
        // failure against the filename it handed to execve: the
        // PATH-joined form the walk built (findcmd.c sh_makepath;
        // file_to_lose_on fallback included) — `noexec.sh` found via
        // an absolute PATH entry prints the absolute candidate path
        // (rubash#231), but a relative PATH entry prints the joined
        // relative form, e.g. `sub/mycmd` (rubash#3827) — and the
        // typed word itself for a slash-bearing name, which is never
        // searched (findcmd.c:385-387 savestring(pathname)).
        //
        // The status is NOT uniformly EX_NOEXEC: shell_execve sets
        // last_command_exit_value = (errno == ENOENT) ? EX_NOTFOUND (127)
        // : EX_NOEXEC (126) (execute_cmd.c:6143). A command the PATH walk
        // resolved whose image the kernel then cannot load — an ELF whose
        // PT_INTERP loader is missing is the common case — fails execve
        // with ENOENT and must surface as a LOOKUP failure (127), not an
        // exec refusal (126): scripts branch on 126-vs-127 (rubash#1172).
        // The diagnostic follows the same switch: an existing executable
        // file with a #! line names its interpreter ("bad interpreter",
        // EX_NOEXEC); an existing executable non-#! file is "cannot
        // execute: required file not found" (EX_NOTFOUND); anything else
        // keeps the plain errno text via file_error.
        let (message, status, sys_error) =
            spawn_error_diagnostic(program, &self.shell_state.cwd, &error);
        let prefix = if sys_error {
            self.sys_error_prefix()
        } else {
            self.error_prefix()
        };
        let word = cmd.words.first().map(String::as_str).unwrap_or_default();
        let report_name = if crate::executor::path::has_path_separator(word) {
            crate::executor::substitution_metadata::fold_literal_char_escapes(word)
        } else {
            // rubash#3827: the execve filename is the walk's as-written
            // join, so a relative PATH entry reports `sub/mycmd`, never
            // the session-cwd-anchored absolute form. Derive it through
            // the shared funnel (rubash#2378/#2442); it declines (None)
            // when the resolution did not itself produce the join (a
            // hash-table hit, an empty-element bare name), keeping the
            // anchored display for those shapes.
            crate::executor::path::spawn_exec_name(word, program, &self.shell_state.env_vars)
                .unwrap_or_else(|| program.display().to_string())
        };
        writeln!(&mut stderr, "{}{}: {}", prefix, report_name, message)?;
        self.finish_external_error(cmd, &stderr, status)
    }
}

#[cfg(test)]
mod issue5186_prefix_env_tests {
    use super::*;
    use std::collections::HashMap;
    use std::path::Path;

    fn pairs_map(pairs: Vec<(String, String)>) -> HashMap<String, String> {
        pairs.into_iter().collect()
    }

    #[test]
    fn compose_external_environment_preserves_prefix_path_and_tmpdir() {
        let mut exec = Executor::new();
        exec.shell_state
            .env_vars
            .insert("PATH".to_string(), "/usr/bin:/bin".to_string());
        exec.shell_state.env_vars.mark_name(EXPORTED_VARS, "PATH");
        let cmd = CommandNode {
            words: vec!["env".to_string()],
            assignments: vec![
                ("PATH".to_string(), "/custom/bin:/usr/bin".to_string()),
                ("TMPDIR".to_string(), "/custom/tmp".to_string()),
            ],
            ..Default::default()
        };
        let env = pairs_map(exec.compose_external_environment(&cmd, Path::new("/usr/bin/env")));
        #[cfg(not(windows))]
        {
            assert_eq!(
                env.get("PATH").map(String::as_str),
                Some("/custom/bin:/usr/bin")
            );
            assert_eq!(env.get("TMPDIR").map(String::as_str), Some("/custom/tmp"));
        }
        #[cfg(windows)]
        {
            assert!(env.contains_key("PATH"));
            assert!(env.contains_key("TMPDIR"));
        }
    }

    #[cfg(windows)]
    #[test]
    fn issue5186_prefix_path_and_tmpdir_convert_for_native_windows_child() {
        let mut exec = Executor::new();
        exec.shell_state
            .env_vars
            .insert("PATH".to_string(), "/c/Windows/System32".to_string());
        exec.shell_state.env_vars.mark_name(EXPORTED_VARS, "PATH");
        let cmd = CommandNode {
            words: vec!["cmd.exe".to_string()],
            assignments: vec![
                ("PATH".to_string(), "/c/zz:/c/Windows/System32".to_string()),
                ("TMPDIR".to_string(), "/c/Users".to_string()),
                ("V".to_string(), "/c/Users".to_string()),
            ],
            ..Default::default()
        };
        let env = pairs_map(
            exec.compose_external_environment(&cmd, Path::new(r"C:\Windows\System32\cmd.exe")),
        );
        assert_eq!(
            env.get("PATH").map(String::as_str),
            Some(r"C:\zz;C:\Windows\System32")
        );
        assert_eq!(env.get("TMPDIR").map(String::as_str), Some("C:/Users"));
        assert_eq!(env.get("V").map(String::as_str), Some(r"C:\Users"));
    }

    #[cfg(windows)]
    #[test]
    fn issue5186_apply_external_child_pairs_converts_native_env() {
        let mut exec = Executor::new();
        exec.shell_state
            .env_vars
            .insert("E".to_string(), "/c/Windows".to_string());
        exec.shell_state.env_vars.mark_name(EXPORTED_VARS, "E");
        let mut pairs = exec.compose_child_environment();
        crate::executor::readonly_functions::env_pair_supercede(
            &mut pairs,
            "PATH".to_string(),
            exec.child_env_value("PATH", "/c/zz:/c/Windows/System32"),
        );
        crate::executor::readonly_functions::env_pair_supercede(
            &mut pairs,
            "TMPDIR".to_string(),
            exec.child_env_value("TMPDIR", "/c/Users"),
        );
        crate::executor::readonly_functions::env_pair_supercede(
            &mut pairs,
            "V".to_string(),
            "/c/Users".to_string(),
        );
        let mut proc_cmd = Command::new(r"C:\Windows\System32\cmd.exe");
        exec.apply_external_child_pairs(
            &mut proc_cmd,
            Path::new(r"C:\Windows\System32\cmd.exe"),
            pairs,
        );
        let envs: HashMap<String, String> = proc_cmd
            .get_envs()
            .filter_map(|(k, v)| {
                Some((
                    k.to_string_lossy().into_owned(),
                    v?.to_string_lossy().into_owned(),
                ))
            })
            .collect();
        assert_eq!(
            envs.get("PATH").map(String::as_str),
            Some(r"C:\zz;C:\Windows\System32")
        );
        assert_eq!(envs.get("E").map(String::as_str), Some(r"C:\Windows"));
        assert_eq!(envs.get("V").map(String::as_str), Some(r"C:\Users"));
        assert_eq!(envs.get("TMPDIR").map(String::as_str), Some("C:/Users"));
    }
}
