mod live_runtime;
mod wordlist_scan;

use super::*;
use crate::executor::trap_stack_builtins::OrderedOutputLog;

impl Executor {
    pub(in crate::executor) fn execute_completion_builtin(
        &mut self,
        cmd: &CommandNode,
        builtin: crate::builtins::complete::CompletionBuiltin,
    ) -> Result<i32, ExecuteError> {
        let mut stdout: Vec<u8> = Vec::new();
        let mut stderr: Vec<u8> = Vec::new();
        let diagnostic_prefix = self.diagnostic_prefix();
        if matches!(
            builtin,
            crate::builtins::complete::CompletionBuiltin::Complete
        ) {
            let args = &cmd.words[1..];
            // complete_builtin (complete.def:386-489): parse the words once,
            // then -p print / -r remove / register per name against the
            // registry. Bare complete (no words) prints all specs.
            if args.is_empty() {
                for (name, cs) in self.shell_state.completion_specs.iter() {
                    crate::builtins::complete::print_compspec_line(name, cs, &mut stdout)?;
                }
                self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                return Ok(0);
            }
            let parsed = match crate::builtins::complete::parse_completion_options(
                builtin,
                args,
                &diagnostic_prefix,
                &mut stderr,
            )? {
                Err(status) => {
                    self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                    return Ok(status);
                }
                Ok(parsed) => parsed,
            };
            // -D overrides -E overrides -I (complete.def:417-424); the
            // pseudo names are the registry keys themselves.
            let pseudo: Option<&str> = if parsed.dflag {
                Some("-D")
            } else if parsed.eflag {
                Some("-E")
            } else if parsed.iflag {
                Some("-I")
            } else {
                None
            };
            // GNU names the pseudo compspecs by their pcomplete.h magic
            // names in diagnostics (`complete: _DefaultCmD_: no completion
            // specification`), while -p prints the -D/-E flag form
            // (rubash#1090).
            let pseudo_diag_name = pseudo.map(|flag| match flag {
                "-D" => "_DefaultCmD_",
                "-E" => "_EmptycmD_",
                _ => "_InitialWorD_",
            });
            if parsed.pflag {
                // -p overrides everything else (complete.def:426-441).
                let mut status = 0;
                if let Some(pseudo) = pseudo {
                    match self.shell_state.completion_specs.get(pseudo) {
                        Some(cs) => {
                            crate::builtins::complete::print_compspec_line(
                                pseudo,
                                cs,
                                &mut stdout,
                            )?;
                        }
                        None => {
                            writeln!(
                                stderr,
                                "{diagnostic_prefix}complete: {}: no completion specification",
                                pseudo_diag_name.unwrap_or(pseudo)
                            )?;
                            status = 1;
                        }
                    }
                } else if !parsed.operands.is_empty() {
                    // GNU print_cmd_completions (complete.def:631-650) prints or
                    // diagnoses each operand in turn. Both streams are line buffered
                    // (shell.c:1921-1922), including when merged by the parent.
                    let log = OrderedOutputLog::new();
                    let mut stdout = log.stdout_writer();
                    let mut stderr = log.stderr_writer();
                    for target in &parsed.operands {
                        match self.shell_state.completion_specs.get(target.as_str()) {
                            Some(cs) => {
                                crate::builtins::complete::print_compspec_line(
                                    target,
                                    cs,
                                    &mut stdout,
                                )?;
                            }
                            None => {
                                writeln!(
                                    stderr,
                                    "{diagnostic_prefix}complete: {target}: no completion specification"
                                )?;
                                status = 1;
                            }
                        }
                    }
                    self.write_buffered_builtin_output_chunks(cmd, &log)?;
                    return Ok(status);
                } else {
                    for (name, cs) in self.shell_state.completion_specs.iter() {
                        crate::builtins::complete::print_compspec_line(name, cs, &mut stdout)?;
                    }
                }
                self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                return Ok(status);
            }
            if parsed.rflag {
                // -r next (complete.def:443-458); remove_cmd_completions
                // errors on unknown names, bare -r flushes the table.
                let mut status = 0;
                if let Some(pseudo) = pseudo {
                    if !self.shell_state.completion_specs.remove(pseudo) {
                        writeln!(
                            stderr,
                            "{diagnostic_prefix}complete: {}: no completion specification",
                            pseudo_diag_name.unwrap_or(pseudo)
                        )?;
                        status = 1;
                    }
                } else if !parsed.operands.is_empty() {
                    for target in &parsed.operands {
                        if !self.shell_state.completion_specs.remove(target) {
                            writeln!(
                                stderr,
                                "{diagnostic_prefix}complete: {target}: no completion specification"
                            )?;
                            status = 1;
                        }
                    }
                } else {
                    self.shell_state.completion_specs.flush();
                }
                self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                return Ok(status);
            }
            if parsed.operands.is_empty() && parsed.opt_given && pseudo.is_none() {
                // complete.def:460-464 `if (wl == 0 && list == 0 && opt_given)`:
                // options but no names and no -p/-r/-D/-E/-I print usage and
                // fail with EX_USAGE. The -D/-E/-I word list (wl, built at
                // complete.def:417-424 from DEFAULTCMD/EMPTYCMD/INITIALWORD)
                // counts as a name, so `complete -D -F fn` registers the
                // default-command compspec silently with status 0 —
                // bash_completion:3617's dynamic loader depends on it
                // (rubash#133).
                crate::builtins::complete::write_usage(builtin, &mut stderr)?;
                self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                return Ok(2); // EX_USAGE
            }
            // Register the compspec (complete.def:480-485): the loop
            // runs over `wl ? wl : list` — with -D/-E/-I present the
            // single pseudo word REPLACES the operand list, so the
            // operands never land in the regular table (rubash#2719).
            let spec = crate::builtins::complete::Compspec::from_parsed(&parsed);
            if let Some(pseudo) = pseudo {
                self.shell_state.completion_specs.insert(pseudo, spec);
            } else {
                for target in &parsed.operands {
                    self.shell_state
                        .completion_specs
                        .insert(target, spec.clone());
                }
            }
            self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
            return Ok(0);
        }
        if matches!(
            builtin,
            crate::builtins::complete::CompletionBuiltin::Compopt
        ) {
            // compopt_builtin (complete.def:817-917). The NAME forms need
            // the completion registry, so the executor arm owns them; the
            // registry-free bare form lives in complete.rs execute_compopt.
            let args = &cmd.words[1..];
            let parsed = match crate::builtins::complete::parse_compopt_options(
                args,
                &diagnostic_prefix,
                &mut stderr,
            )? {
                Err(status) => {
                    self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                    return Ok(status);
                }
                Ok(parsed) => parsed,
            };
            // complete.def:852-861: -D wins over -E wins over -I (the
            // if/else chain builds exactly one pseudo word). GNU's word is
            // the pcomplete.h:109-111 magic name; rubash's registry keys the
            // pseudo specs as "-D"/"-E"/"-I" (see the complete arm above), so
            // the lookup key and the reported name differ by design.
            let pseudo: Option<(&str, &str)> = if parsed.dflag {
                Some(("_DefaultCmD_", "-D"))
            } else if parsed.eflag {
                Some(("_EmptycmD_", "-E"))
            } else if parsed.iflag {
                Some(("_InitialWorD_", "-I"))
            } else {
                None
            };
            // complete.def:862-886: `list == 0 && wl == 0` is the
            // completion-state form. Inside a live completion attempt
            // (RL_STATE_COMPLETING set AND pcomp_curcs != NULL — the
            // ports are `line_completion_depth` / `pcomp_curcs`) it
            // operates on the governing compspec copy: bare prints the
            // compopts line, `-o/+o` sets the bits on the copy for the
            // rest of this attempt. Outside it always errors.
            if parsed.operands.is_empty() && pseudo.is_none() {
                if self.shell_state.line_completion_depth == 0
                    || self.shell_state.pcomp_curcs.borrow().is_none()
                {
                    writeln!(
                        stderr,
                        "{diagnostic_prefix}compopt: not currently executing completion function"
                    )?;
                    self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                    return Ok(1); // EXECUTION_FAILURE
                }
                let curcmd = self
                    .shell_state
                    .pcomp_curcmd
                    .borrow()
                    .clone()
                    .unwrap_or_default();
                if parsed.on_options == 0 && parsed.off_options == 0 {
                    // complete.def:870-874 print_compopts (pcomp_curcmd,
                    // cs, 1) → stdout.
                    if let Some(cs) = self.shell_state.pcomp_curcs.borrow().as_ref() {
                        crate::builtins::complete::print_compopts_line(&curcmd, cs, &mut stdout)?;
                    }
                } else {
                    // complete.def:876-884: set the -o bits, clear the +o
                    // bits on the copy. The mutated copy is NOT thrown
                    // away: completion_dynamic_for_line reads its options
                    // back into CompgenDynamic::options_override before
                    // restoring the saved spec (GNU *foundp |= cs->options
                    // after generation, pcomplete.c gen_progcomp_
                    // completions), so the fallback decisions and the
                    // insert policy see the mutated bits (rubash#2572).
                    if let Some(cs) = self.shell_state.pcomp_curcs.borrow_mut().as_mut() {
                        cs.options |= parsed.on_options;
                        cs.options &= !parsed.off_options;
                    }
                }
                self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                return Ok(0); // EXECUTION_SUCCESS
            }
            // complete.def:893-911: `for (l = wl ? wl : list; ...)` — the
            // pseudo word replaces the operand list when present.
            let mut status = 0;
            // (print name, diagnostic name, registry key): GNU compopt
            // prints the pseudo specs by their -D/-E flag form but names
            // the pcomplete.h magic names in diagnostics (rubash#1090).
            let operand_refs: Vec<(&str, &str, &str)> = parsed
                .operands
                .iter()
                .map(|name| (name.as_str(), name.as_str(), name.as_str()))
                .collect();
            let pseudo_ref: Vec<(&str, &str, &str)> = pseudo
                .into_iter()
                .map(|(magic, flag)| (flag, magic, flag))
                .collect();
            // `wl ? wl : list` (complete.def:893): with a pseudo flag
            // present the operands are NOT visited at all (rubash#2719).
            let targets: Vec<(&str, &str, &str)> = if pseudo_ref.is_empty() {
                operand_refs
            } else {
                pseudo_ref
            };
            // GNU compopt_builtin (complete.def:893-911) likewise interleaves
            // print_compopts and builtin_error as it visits the names.
            let log = OrderedOutputLog::new();
            let mut stdout = log.stdout_writer();
            let mut stderr = log.stderr_writer();
            for (report_name, diag_name, key) in targets {
                match self.shell_state.completion_specs.get_mut(key) {
                    None => {
                        // complete.def:896-898 progcomp_search miss.
                        writeln!(
                            stderr,
                            "{diagnostic_prefix}compopt: {diag_name}: no completion specification"
                        )?;
                        status = 1;
                    }
                    Some(cs) => {
                        if parsed.on_options == 0 && parsed.off_options == 0 {
                            // complete.def:870-874 print_compopts(cmd, cs, 1)
                            // writes to stdout.
                            crate::builtins::complete::print_compopts_line(
                                report_name,
                                cs,
                                &mut stdout,
                            )?;
                        } else {
                            // complete.def:901-909: set the -o bits and clear
                            // the +o bits on the existing compspec.
                            cs.options |= parsed.on_options;
                            cs.options &= !parsed.off_options;
                        }
                    }
                }
            }
            self.write_buffered_builtin_output_chunks(cmd, &log)?;
            return Ok(status);
        }
        let function_names: Vec<String> = self.shell_state.functions.keys().cloned().collect();
        // GNU job completion names a job by its command name only (the
        // first word — `%sleep`, pcomplete.c it_jobs / jobs.c job names),
        // not the full command line (rubash#1052). The process state
        // rides along so the running/stopped action arms can filter
        // (rubash#2584).
        let job_names: Vec<crate::builtins::complete::JobCandidate> = self
            .shell_state
            .job_table
            .jobs
            .values()
            .filter(|job| job.background)
            .map(|job| crate::builtins::complete::JobCandidate {
                name: job
                    .command
                    .split_whitespace()
                    .next()
                    .unwrap_or_default()
                    .to_string(),
                state: job.state,
            })
            .collect();
        // compgen's dynamic inputs — complete.def:669 compgen_builtin drives
        // pcomplete.c:1251 gen_compspec_completions, which runs the -F
        // completion function with COMP_* bound (pcomplete.c:1046
        // gen_shell_function_matches + pcomplete.c:929
        // bind_compfunc_variables; compgen passes an empty line so
        // COMP_CWORD is cw-1 = -1), runs the -C command with $0..$3 set
        // (pcomplete.c:1140 gen_command_matches), and expands -W through
        // the full word expander (pcomplete.c:863 gen_wordlist_matches →
        // split_at_delims + expand_words_shellexp). All three need the
        // shell engine, so resolve them here before the builtin generates
        // candidates from the static actions.
        let mut dynamic: Option<crate::builtins::complete::CompgenDynamic> = None;
        // rubash#2587: a -W wordlist expansion failure aborts the whole
        // compgen (GNU gen_wordlist_matches jumps out of the generation);
        // recorded here and honored just before the execute call.
        let mut wordlist_error: Option<String> = None;
        // rubash#1798: the fd table saved while the compgen command's
        // own stdio redirects are bound as the resolution frame (see
        // the will_run branch below); restored after the final output.
        let mut framed_fd_table: Option<crate::executor::fd_table::FdTable> = None;
        if matches!(
            builtin,
            crate::builtins::complete::CompletionBuiltin::Compgen
        ) {
            match crate::builtins::complete::parse_completion_options(
                builtin,
                &cmd.words[1..],
                &diagnostic_prefix,
                &mut stderr,
            )? {
                Err(status) => {
                    // execute_compgen would re-parse and re-emit the same
                    // usage diagnostics; report once and stop here.
                    self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                    return Ok(status);
                }
                Ok(parsed) => {
                    if parsed.funcname.is_some() || parsed.command.is_some() {
                        // complete.def:693-696: builtin_error warning, no
                        // usage line. GNU's builtin_error reaches stderr
                        // BEFORE the -F function / -C command runs, so
                        // when one will actually execute, flush it through
                        // the buffered-output path (which honors this
                        // command's redirects) before it produces its own
                        // output (rubash#1090). A missing -F function has
                        // no run to order against — leave the warning
                        // buffered so it and the not-found diagnostic land
                        // in the SAME end-of-builtin flush; each buffered
                        // flush re-applies `>`/`2>` opens, and a second
                        // flush would truncate the first's content
                        // (rubash#1041).
                        let which = if parsed.funcname.is_some() { 'F' } else { 'C' };
                        writeln!(
                            stderr,
                            "{diagnostic_prefix}compgen: warning: -{which} option may not work as you expect"
                        )?;
                        let will_run = parsed.command.is_some()
                            || parsed
                                .funcname
                                .as_deref()
                                .is_some_and(|funcname| self.has_function(funcname));
                        if will_run && wordlist_scan::compgen_stdio_redirected(cmd) {
                            // rubash#1798: GNU installs a builtin's
                            // redirections before it runs (execute_cmd.c
                            // do_redirections), so everything the -F
                            // function / -C command writes to fd 1/2 —
                            // including a nested compopt's `not
                            // currently executing` diagnostic — travels
                            // through THIS command's redirect frame.
                            // Bind the frame into the fd table for the
                            // resolution and the final output, and write
                            // the warning through it now (its GNU
                            // position precedes the run). The buffered
                            // flush cannot be used while framed: it
                            // re-opens the targets, and the second open
                            // truncates what the frame already wrote
                            // (the #1090/#1041 hazard — it was already
                            // erasing this very warning on the will_run
                            // path).
                            framed_fd_table = Some(self.fd_table.saved_table());
                            if let Err(error) = self.bind_conditional_stdio_redirects(cmd) {
                                if let Some(saved) = framed_fd_table.take() {
                                    self.fd_table = saved;
                                }
                                return Err(error);
                            }
                            if let Err(error) = self.write_default_stderr(&stderr) {
                                if let Some(saved) = framed_fd_table.take() {
                                    self.fd_table = saved;
                                }
                                return Err(error);
                            }
                            stderr.clear();
                        } else if will_run {
                            self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                            stdout.clear();
                            stderr.clear();
                        }
                    }
                    let word = parsed.word().to_string();
                    // clippy::field_reassign_with_default: the fields are
                    // niubash#1147: the globpat face enumerates the
                    // shell's own fd directory from the live table.
                    let mut resolved = crate::builtins::complete::CompgenDynamic {
                        open_fds: self.open_fds(),
                        ..Default::default()
                    };
                    // rubash#1799: -A variable lists PIPESTATUS only
                    // while its cell exists as a visible variable —
                    // materialized by a completed pipeline (LiveArray)
                    // or created by a scalar bind (Scalar); the
                    // valueless declare shapes stay att_invisible in
                    // GNU and an absent cell is no variable at all.
                    resolved.pipestatus = self.pipestatus_listing();
                    // rubash#4686: inside a live completion attempt the
                    // -f action works on readline's quoting facts of the
                    // word being completed (pcomplete.c:715-718: compgen
                    // running from a completion function).
                    resolved.completion_quote = self.live_completion_quote_context();
                    if let Some(funcname) = parsed.funcname.as_deref() {
                        // GNU pcomplete.c:1058-1066 gen_shell_function_matches:
                        // a missing -F function is internal_error
                        // (error_prolog family, so gnu_errfmt-gated) printed
                        // to the builtin's stderr — the command's redirects
                        // apply, and it follows the -F/-C warning in order.
                        let error_prefix = self.error_prefix();
                        resolved.function_candidates = self.run_compgen_completion_function(
                            funcname,
                            "compgen",
                            &word,
                            &error_prefix,
                            &mut stderr,
                        );
                    }
                    if let Some(command) = parsed.command.as_deref() {
                        resolved.command_candidates =
                            self.run_compgen_completion_command(command, "compgen", &word);
                    }
                    if parsed.words.is_some() {
                        match self.expand_compgen_wordlist(parsed.words.as_deref().unwrap_or("")) {
                            Ok(expanded) => resolved.expanded_wordlist = Some(expanded),
                            Err(error) => wordlist_error = Some(error),
                        }
                    }
                    dynamic = Some(resolved);
                }
            }
        }
        if let Some(error) = &wordlist_error {
            // The diagnostic travels through the builtin's own stderr
            // (its redirects apply); no candidates are produced and the
            // builtin fails, like the aborted GNU generation.
            let _ = writeln!(stderr, "{diagnostic_prefix}compgen: {error}");
        }
        let status = match if wordlist_error.is_some() {
            Ok(1)
        } else if matches!(
            builtin,
            crate::builtins::complete::CompletionBuiltin::Compgen
        ) {
            // rubash#1569: compgen -e/-v/-A candidates adjudicate
            // names bound by this command's own tempenv frame.
            let underlay = self.tempenv_listing_underlay();
            crate::builtins::complete::execute_compgen_with_dynamic(
                &cmd.words[1..],
                &self.shell_state.env_vars,
                &self.shell_state.aliases,
                &function_names,
                &job_names,
                &diagnostic_prefix,
                dynamic,
                &underlay,
                &mut stdout,
                &mut stderr,
            )
        } else {
            crate::builtins::complete::execute_with_io(
                builtin,
                &cmd.words[1..],
                &self.shell_state.env_vars,
                &self.shell_state.aliases,
                &function_names,
                &job_names,
                &diagnostic_prefix,
                &mut stdout,
                &mut stderr,
            )
        } {
            Ok(status) => status,
            Err(error) => {
                // rubash#1798: never leak a bound frame past this
                // builtin, whatever failed inside it.
                if let Some(saved) = framed_fd_table.take() {
                    self.fd_table = saved;
                }
                return Err(error.into());
            }
        };
        if matches!(
            builtin,
            crate::builtins::complete::CompletionBuiltin::Compgen
        ) {
            // compgen -V varname (complete.def:761-770): store the matches in
            // the indexed array VARNAME instead of printing them; the builtin
            // still fails (1) when nothing matched.
            if let Some(varname) = crate::builtins::complete::compgen_varname(&cmd.words[1..]) {
                if status == 0 {
                    let values = String::from_utf8_lossy(&stdout)
                        .lines()
                        .map(str::to_string)
                        .collect();
                    store_indexed_array_state(&mut self.shell_state, &varname, values);
                }
                stdout.clear();
            }
        }
        if let Some(saved) = framed_fd_table.take() {
            // rubash#1798: framed mode — the matches (and any residue)
            // go through the bound frame in order, then the frame is
            // restored. The buffered flush would re-open the targets
            // and truncate the resolution's own writes.
            let mut result: Result<(), ExecuteError> = Ok(());
            if !stdout.is_empty() {
                result = self.write_default_stdout(&stdout);
            }
            if result.is_ok() && !stderr.is_empty() {
                result = self.write_default_stderr(&stderr);
            }
            self.fd_table = saved;
            result?;
        } else {
            self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
        }
        Ok(status)
    }
}
