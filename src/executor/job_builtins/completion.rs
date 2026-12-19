use super::*;

/// Outcome of running the dynamic (`-F`/`-C`/`-W`) programmable completion
/// pipeline for a line, distinguishing static-only / no-spec fallthrough from
/// status-124 retry exhaustion (so exhausted compspecs do not fall back to
/// literal wordlist splitting).
pub(in crate::executor) enum DynamicCompletionOutcome {
    NotApplicable,
    Resolved(crate::builtins::complete::CompgenDynamic),
    RetryExhausted,
}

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
                    // print_cmd_completions (complete.def:630-650): argument
                    // order, unknown names error and fail the builtin.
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
            self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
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
                        if will_run && compgen_stdio_redirected(cmd) {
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

    /// rubash#4686: the readline quoting facts (lib/readline/complete.c:1137
    /// `_rl_find_completion_word`; published by complete.c:1270
    /// `gen_completion_matches`) of the word the enclosing completion
    /// attempt is completing, for a `compgen` its completion function
    /// runs — GNU's `RL_ISSTATE (RL_STATE_COMPLETING)` test in
    /// pcomplete.c:716. The attempt's line and point are the COMP_LINE /
    /// COMP_POINT `bind_compfunc_variables_live` bound; outside an
    /// attempt (depth 0) or without them there is no such state.
    fn live_completion_quote_context(
        &self,
    ) -> Option<crate::builtins::complete::CompletionQuoteContext> {
        if self.shell_state.line_completion_depth == 0 {
            return None;
        }
        let line = self.shell_state.env_vars.get("COMP_LINE")?;
        let point: usize = self
            .shell_state
            .env_vars
            .get("COMP_POINT")
            .and_then(|point| point.trim().parse().ok())?;
        let token_word = crate::builtins::complete::split_for_completion(
            line,
            point,
            &crate::builtins::complete::comp_wordbreaks(&self.shell_state.env_vars),
        )
        .cur_word;
        Some(crate::builtins::complete::completion_quote_context(
            line,
            point,
            &token_word,
        ))
    }

    /// pcomplete.c:1046 gen_shell_function_matches specialized to compgen:
    /// bind the COMP_* variables the completion function expects
    /// (pcomplete.c:929 bind_compfunc_variables — compgen passes an empty
    /// line and `pcomp_ind - start == 0`, so `command_line_to_word_list`
    /// yields nw=cw=0 and COMP_CWORD is bound to cw-1 = -1), run the
    /// function with build_arg_list's argument shape (pcomplete.c:1004:
    /// $1 = command name, $2 = word being completed, $3 = previous word —
    /// empty here because the word list is empty), then return COMPREPLY
    /// and unbind COMP_* and COMPREPLY (pcomplete.c:985, 976-989
    /// unbind_compfunc_variables + unbind_variable_noref("COMPREPLY")).
    fn run_compgen_completion_function(
        &mut self,
        funcname: &str,
        cmd: &str,
        word: &str,
        error_prefix: &str,
        stderr: &mut Vec<u8>,
    ) -> Vec<String> {
        if !self.has_function(funcname) {
            // pcomplete.c:1058-1066: internal_error, no candidates. Route
            // through the caller's stderr buffer (not eprintln!): GNU runs
            // the compgen builtin under its redirects, so the diagnostic
            // lands in `2>file` with the warning, in order (rubash#1041).
            let _ = writeln!(
                stderr,
                "{error_prefix}completion: function `{funcname}' not found",
            );
            return Vec::new();
        }
        self.bind_compfunc_variables("", 0, &[], -1, false);
        let args = [cmd.to_string(), word.to_string(), String::new()];
        let _ = self.call_function(funcname, args);
        let reply = self
            .array_at_word_values("${COMPREPLY[@]}")
            .unwrap_or_default();
        self.unbind_compfunc_variables();
        reply
    }

    /// pcomplete.c:1140 gen_command_matches: the -C command string runs
    /// with $0 = the command itself and $1/$2/$3 = command name, word being
    /// completed, previous word (all sh_single_quoted and appended), under
    /// command substitution with the COMP_* variables exported
    /// (bind_compfunc_variables' exported=1 arm); the output splits at
    /// newlines with backslash-newline continuation (pcomplete.c:1226-1234).
    fn run_compgen_completion_command(
        &mut self,
        command: &str,
        cmd: &str,
        word: &str,
    ) -> Vec<String> {
        self.bind_compfunc_variables("", 0, &[], 0, true);
        let result = self.run_completion_command_line(command, cmd, word, "");
        self.unbind_compfunc_variables();
        result
    }

    /// The -C execution core shared by the compgen shape above and the
    /// live-completion shape below: the caller owns the COMP_* binding.
    fn run_completion_command_line(
        &mut self,
        command: &str,
        cmd: &str,
        word: &str,
        prev: &str,
    ) -> Vec<String> {
        let quoted = [cmd, word, prev]
            .iter()
            .map(|arg| {
                // lib/sh/shquote.c sh_single_quote: wrap in single quotes,
                // rendering each embedded quote as '\''.
                let mut quoted = String::with_capacity(arg.len() + 2);
                quoted.push('\'');
                for ch in arg.chars() {
                    if ch == '\'' {
                        quoted.push_str("'\\''");
                    } else {
                        quoted.push(ch);
                    }
                }
                quoted.push('\'');
                quoted
            })
            .collect::<Vec<_>>()
            .join(" ");
        let command_line = format!("{command} {quoted}");
        let output = self
            .expand_command_substitution_mut_typed_with_context(
                command_line.as_str(),
                crate::executor::substitution_metadata::SubstitutionQuoteContext::Unquoted,
            )
            .assignment_text();
        if output.is_empty() {
            return Vec::new();
        }
        let mut words = Vec::new();
        let mut current = String::new();
        let mut chars = output.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '\\' && chars.peek() == Some(&'\n') {
                chars.next();
                continue;
            }
            if ch == '\n' {
                words.push(std::mem::take(&mut current));
            } else {
                current.push(ch);
            }
        }
        words.push(current);
        words
    }

    /// niubash#520: resolve the dynamic inputs for a LIVE completion
    /// (`Executor::complete_line`). The compspec governing the line
    /// (bashline.c attempt_shell_completion: the command's own, else the
    /// `-D` default; on an empty line the `-E` compspec, else `-D`) runs
    /// its -F function / -C command with the real completion context
    /// bound, and its -W wordlist is expanded, mirroring the compgen
    /// resolution in `execute_compgen` but over the actual word list.
    /// Returns None when no compspec governs or it carries no dynamic
    /// action. For the empty line GNU passes the placeholder command name
    /// `_EmptycmD_` with an empty COMP_WORDS and COMP_CWORD -1 (probed on
    /// GNU bash 5.3.20).
    pub(in crate::executor) fn completion_dynamic_for_line(
        &mut self,
        line: &str,
        cursor: usize,
    ) -> DynamicCompletionOutcome {
        // GNU pcomplete.c:1506 PCOMP_RETRY_MAX: when a -F completion function
        // (such as bash-completion's -D loader `_comp_load`) returns exit
        // status 124, retry completion against the updated compspec table.
        const PCOMP_RETRY_MAX: usize = 16;
        for _retry in 0..PCOMP_RETRY_MAX {
            let split = crate::builtins::complete::split_for_completion(
                line,
                cursor,
                &crate::builtins::complete::comp_wordbreaks(&self.shell_state.env_vars),
            );
            let (words, cur_idx, cur_word) =
                (split.words.clone(), split.cur_idx, split.cur_word.clone());
            let wordbreaks = crate::builtins::complete::comp_wordbreaks(&self.shell_state.env_vars);
            let Some((spec, rebuilt)) = crate::builtins::complete::resolve_compspec_with_rebuild(
                &self.shell_state.completion_specs,
                &words,
                cur_idx,
                &self.shell_state.aliases,
                crate::builtins::shopt::option_enabled(
                    &self.shell_state.env_vars,
                    "progcomp_alias",
                ),
                &split.segment_line,
                split.segment_point,
                &wordbreaks,
            ) else {
                return DynamicCompletionOutcome::NotApplicable;
            };
            let spec = spec.clone();
            if spec.funcname.is_none() && spec.command.is_none() && spec.words.is_none() {
                return DynamicCompletionOutcome::NotApplicable;
            }
            // rubash#2610: when an alias hop governed, GNU restarts the
            // lookup on the rebuilt line, so the generators bind the
            // REBUILT word list (build_arg_list's $1/$3 come from it) and
            // the rebuilt line text/point (bind_compfunc_variables).
            let (cmd_name, prev_word, bind_words, cword, bind_line, bind_point): (
                String,
                String,
                Vec<String>,
                i64,
                String,
                usize,
            ) = if words.is_empty() {
                (
                    "_EmptycmD_".to_string(),
                    String::new(),
                    Vec::new(),
                    -1,
                    split.segment_line.clone(),
                    split.segment_point,
                )
            } else if let Some(rebuilt) = rebuilt {
                let new_cword = cur_idx + (rebuilt.words.len() - words.len());
                let prev = if new_cword >= 1 {
                    rebuilt
                        .words
                        .get(new_cword - 1)
                        .cloned()
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                (
                    rebuilt.words.first().cloned().unwrap_or_default(),
                    prev,
                    rebuilt.words,
                    new_cword as i64,
                    rebuilt.line,
                    rebuilt.point,
                )
            } else {
                let prev = if cur_idx >= 1 {
                    words.get(cur_idx - 1).cloned().unwrap_or_default()
                } else {
                    String::new()
                };
                (
                    words.first().cloned().unwrap_or_default(),
                    prev,
                    words.clone(),
                    cur_idx as i64,
                    split.segment_line.clone(),
                    split.segment_point,
                )
            };
            let mut dynamic = crate::builtins::complete::CompgenDynamic::default();
            // pcomplete.c:1520-1531 gen_progcomp_completions: the governing
            // compspec's COPY becomes `pcomp_curcs` (with `pcomp_curcmd` =
            // the original command name) for the duration of
            // gen_compspec_completions — the window in which the -F function,
            // -C command, and -W expansion run — and the previous values are
            // restored afterwards (nesting-safe). A `compopt` executed by the
            // completion function reads and mutates this copy
            // (complete.def:866-886).
            let saved_curcs = self.shell_state.pcomp_curcs.borrow_mut().take();
            let saved_curcmd = self.shell_state.pcomp_curcmd.borrow_mut().take();
            *self.shell_state.pcomp_curcs.borrow_mut() = Some(spec.clone());
            *self.shell_state.pcomp_curcmd.borrow_mut() = Some(cmd_name.clone());
            // rubash#1799: same PIPESTATUS cell rule as the compgen arm.
            dynamic.pipestatus = self.pipestatus_listing();
            // niubash#1147: same fd feed as the compgen arm.
            dynamic.open_fds = self.open_fds();
            if let Some(funcname) = spec.funcname.as_deref() {
                let (candidates, status) = self.run_completion_function_live(
                    funcname,
                    &bind_line,
                    bind_point,
                    &bind_words,
                    cword,
                    &cmd_name,
                    &cur_word,
                    &prev_word,
                );
                if status == 124 {
                    *self.shell_state.pcomp_curcs.borrow_mut() = saved_curcs;
                    *self.shell_state.pcomp_curcmd.borrow_mut() = saved_curcmd;
                    continue;
                }
                dynamic.function_candidates = candidates;
            }
            if let Some(command) = spec.command.as_deref() {
                dynamic.command_candidates = self.run_completion_command_live(
                    command,
                    &bind_line,
                    bind_point,
                    &bind_words,
                    cword,
                    &cmd_name,
                    &cur_word,
                    &prev_word,
                );
            }
            if let Some(wordlist) = spec.words.as_deref() {
                match self.expand_compgen_wordlist(wordlist) {
                    Ok(expanded) => dynamic.expanded_wordlist = Some(expanded),
                    Err(_) => {
                        // rubash#2587: GNU aborts this spec's whole
                        // generation when the wordlist expansion fails
                        // (gen_wordlist_matches jumps out) — the -F/-C
                        // results gathered above are discarded with it.
                        // The host channel carries no diagnostic; the
                        // failure surfaces as no candidates from this
                        // spec. Some(vec![]) (not None): None would fall
                        // back to literal splitting and leak the unexpanded
                        // wordlist text as candidates.
                        dynamic.expanded_wordlist = Some(Vec::new());
                        dynamic.function_candidates = Vec::new();
                        dynamic.command_candidates = Vec::new();
                    }
                }
            }
            // rubash#2572: read the (possibly compopt-mutated) governing
            // copy's options back into the dynamic result BEFORE the
            // restore discards it — GNU's `*foundp |= cs->options` fold.
            // The registry spec itself is never mutated by a live
            // completion (the mutation lives on the per-attempt copy).
            if let Some(current) = self.shell_state.pcomp_curcs.borrow().as_ref() {
                dynamic.options_override = Some(current.options);
            }
            // pcomplete.c:1530-1531: restore the enclosing completion context.
            *self.shell_state.pcomp_curcs.borrow_mut() = saved_curcs;
            *self.shell_state.pcomp_curcmd.borrow_mut() = saved_curcmd;
            return DynamicCompletionOutcome::Resolved(dynamic);
        }
        DynamicCompletionOutcome::RetryExhausted
    }

    /// pcomplete.c:1046 gen_shell_function_matches for a live completion:
    /// the same COMP_* binding and COMPREPLY capture as the compgen shape
    /// (`run_compgen_completion_function`), but over the real line and
    /// word list, with build_arg_list's arguments (pcomplete.c:1004:
    /// $1 = command name, $2 = word being completed, $3 = previous word).
    #[allow(clippy::too_many_arguments)]
    fn run_completion_function_live(
        &mut self,
        funcname: &str,
        line: &str,
        point: usize,
        words: &[String],
        cword: i64,
        cmd_name: &str,
        cur_word: &str,
        prev_word: &str,
    ) -> (Vec<String>, i32) {
        if !self.has_function(funcname) {
            // GNU writes internal_error to the completion's stderr; the
            // host completion channel carries no stderr — no candidates.
            return (Vec::new(), 1);
        }
        self.bind_compfunc_variables_live(line, point, words, cword);
        let args = [
            cmd_name.to_string(),
            cur_word.to_string(),
            prev_word.to_string(),
        ];
        let status = match self.call_function(funcname, args) {
            Ok(code) => code,
            Err(ExecuteError::Return(code)) => code,
            Err(_) => 1,
        };
        let reply = self
            .array_at_word_values("${COMPREPLY[@]}")
            .unwrap_or_default();
        self.unbind_compfunc_variables();
        (reply, status)
    }

    /// pcomplete.c:1140 gen_command_matches for a live completion: the -C
    /// command runs under command substitution with the live COMP_*
    /// context bound and build_arg_list's arguments appended.
    #[allow(clippy::too_many_arguments)]
    fn run_completion_command_live(
        &mut self,
        command: &str,
        line: &str,
        point: usize,
        words: &[String],
        cword: i64,
        cmd_name: &str,
        cur_word: &str,
        prev_word: &str,
    ) -> Vec<String> {
        self.bind_compfunc_variables_live(line, point, words, cword);
        let result = self.run_completion_command_line(command, cmd_name, cur_word, prev_word);
        self.unbind_compfunc_variables();
        result
    }

    /// pcomplete.c:929 bind_compfunc_variables with the live completion's
    /// own line and word list: unlike the compgen shape, COMP_WORDS is the
    /// actual list being completed — GNU rebuilds it from the readline
    /// word list on every completion attempt, so a caller-set COMP_WORDS
    /// is overwritten here rather than inherited (the rubash#1088
    /// pass-through applies only outside a live completion).
    fn bind_compfunc_variables_live(
        &mut self,
        line: &str,
        point: usize,
        words: &[String],
        cword: i64,
    ) {
        self.set_env("COMP_LINE", line);
        self.set_env("COMP_POINT", &point.to_string());
        self.set_env("COMP_TYPE", "0");
        self.set_env("COMP_KEY", "0");
        store_indexed_array_state(&mut self.shell_state, "COMP_WORDS", words.to_vec());
        self.shell_state.variables.remove("COMP_WORDS");
        self.set_env("COMP_CWORD", &cword.to_string());
    }

    /// pcomplete.c:863 gen_wordlist_matches: split the -W wordlist with
    /// split_at_delims (subst.c:2616) at the CURRENT $IFS (quotes group
    /// and are retained in the pieces), then expand each word with the
    /// shellexp rules: a quoted word keeps one field per array element
    /// and never glob-splits; an unquoted word goes through the
    /// shellexp expander (brace/tilde/parameter expansion and field
    /// splitting — WEXP_SHELLEXP has no WEXP_PATHEXP, subst.c:12575,
    /// so pathname expansion NEVER runs on wordlist elements; the
    /// for-list expander this used to call globbed them and, under
    /// failglob, failed the element into an `Err` that
    /// `unwrap_or_default` silently swallowed — rubash#2587). An
    /// expansion failure aborts the whole wordlist generation, like
    /// the jump out of gen_wordlist_matches in GNU, instead of
    /// dropping one element and returning a truncated success.
    fn expand_compgen_wordlist(&mut self, wordlist: &str) -> Result<Vec<String>, String> {
        // subst.c:2630: with delims == NULL the splitter reads
        // ifs_value — the shell's current IFS (this command's tempenv
        // frame included), or the default " \t\n" while IFS is unset.
        // An empty IFS splits nowhere.
        let ifs = self
            .shell_state
            .env_vars
            .get("IFS")
            .cloned()
            .unwrap_or_else(|| " \t\n".to_string());
        let mut values = Vec::new();
        for (word, quoted) in split_compgen_wordlist(wordlist, &ifs) {
            if quoted {
                // expand_words_shellexp keeps W_QUOTED words whole; a word
                // that IS an array reference yields one field per element
                // ("${toks[@]}" — pcomplete.c:877-880 comment).
                if let Some(elements) = self.array_at_word_values(&word) {
                    values.extend(elements);
                } else {
                    values.push(self.expand_word(&word));
                }
            } else {
                values.extend(self.expand_shellexp_word_values_result(&word)?);
                // rubash#3969: a brace product's unclosed backquote is the
                // same expand_word_error that abandons
                // gen_wordlist_matches' expansion in GNU — the diagnostic
                // already printed and the rest of the command list is
                // DISCARDed (`compgen -W "{a..A}x"; echo after` never
                // runs `echo`), not a truncated success. Consume the
                // latch and arm the reader-level abort so it cannot leak
                // into the next command.
                if self.shell_state.parameter_bad_substitution.replace(false) {
                    self.shell_state.bad_substitution_reported.set(false);
                    self.shell_state.bad_substitution_discard_only.set(false);
                    self.raise_evalerror_abort();
                    self.command_expansion_failed.set(true);
                    self.exit_code = 1;
                    return Ok(Vec::new());
                }
            }
        }
        Ok(values)
    }

    /// rubash#1799: the PIPESTATUS cell facts for the -A variable /
    /// -A arrayvar listings, read from the cell shape the status writer
    /// maintains: a completed pipeline (or array bind) leaves a
    /// LiveArray cell, a scalar bind a Scalar cell — both visible
    /// variables in GNU's table; the valueless declare shapes are
    /// att_invisible and an Absent shape is no cell at all.
    fn pipestatus_listing(&self) -> crate::builtins::complete::PipestatusListing {
        use crate::shell::state::PipestatusShape;
        crate::builtins::complete::PipestatusListing {
            cell_visible: matches!(
                self.shell_state.pipestatus_shape,
                PipestatusShape::LiveArray | PipestatusShape::Scalar
            ),
            live_array: self.shell_state.pipestatus_shape == PipestatusShape::LiveArray,
        }
    }

    /// pcomplete.c:929 bind_compfunc_variables with the compgen shape: an
    /// empty line and a zero index (COMP_LINE "", COMP_POINT 0,
    /// COMP_TYPE 0, COMP_KEY 0 — readline is not completing here), the
    /// COMP_WORDS array, and COMP_CWORD (cw - 1 for functions,
    /// pcomplete.c:1073-1074).
    ///
    /// The `exported` arm is the -C shape (pcomplete.c:1156
    /// gen_command_matches passes exported=1): only the four scalar
    /// variables are bound — COMP_WORDS and COMP_CWORD are bound solely
    /// in the exported==0 (function) arm, so a -C command observes them
    /// exactly as the caller left them (unset in a fresh shell,
    /// rubash#1796). unbind_compfunc_variables removes all six either
    /// way (pcomplete.c:976), matching GNU.
    fn bind_compfunc_variables(
        &mut self,
        line: &str,
        point: usize,
        words: &[String],
        cword: i64,
        exported: bool,
    ) {
        self.set_env("COMP_LINE", line);
        self.set_env("COMP_POINT", &point.to_string());
        self.set_env("COMP_TYPE", "0");
        self.set_env("COMP_KEY", "0");
        if exported {
            return;
        }
        // GNU compgen passes the caller's COMP_WORDS through to the -F
        // function: outside a live completion there is no word list to
        // bind, so a COMP_WORDS the script already set stays visible
        // (only an unset one is bound, to the empty list) (rubash#1088).
        if !self.shell_state.env_vars.contains_key("COMP_WORDS")
            && self.shell_state.variables.get("COMP_WORDS").is_none()
        {
            store_indexed_array_state(&mut self.shell_state, "COMP_WORDS", words.to_vec());
            self.shell_state.variables.remove("COMP_WORDS");
        }
        self.set_env("COMP_CWORD", &cword.to_string());
    }

    /// pcomplete.c:976-989 unbind_compfunc_variables + the COMPREPLY
    /// unbind at pcomplete.c:1133-1136: all six COMP_* variables and
    /// COMPREPLY are removed outright.
    fn unbind_compfunc_variables(&mut self) {
        for name in [
            "COMP_WORDS",
            "COMP_CWORD",
            "COMP_LINE",
            "COMP_POINT",
            "COMP_TYPE",
            "COMP_KEY",
            "COMPREPLY",
        ] {
            self.shell_state.env_vars.remove(name);
            self.shell_state.variables.remove(name);
            // G-03: journal the completion-state cleanup removal.
            crate::executor::local_helpers::remove_session_env(name);
        }
    }
}

/// subst.c:2616 split_at_delims with delims == NULL, as driven by
/// pcomplete.c:863 gen_wordlist_matches for the -W wordlist: the
/// delimiter set is the current $IFS; a maximal run of delimiter
/// characters separates two fields and leading/trailing runs vanish,
/// so no empty fields are ever produced (with delims == NULL the d2
/// empty-field branch of split_at_delims never fires). Grouping
/// follows subst.c:2199 skip_to_delim: a backslash quotes the next
/// character before any delimiter test, and single/double quotes,
/// backquotes, $'...', $(...) and ${...} spans group — delimiter
/// characters inside a span are field content. Pieces keep their
/// quote characters for the shellexp expansion arms; a piece is
/// reported quoted when it carries top-level quoting (a quote, an
/// escape, or a $'...' span), which is what keeps its expansion
/// unsplit (rubash#1797).
fn split_compgen_wordlist(wordlist: &str, ifs: &str) -> Vec<(String, bool)> {
    CompgenWordlistScanner {
        chars: wordlist.chars().collect(),
        ifs,
        pos: 0,
    }
    .split()
}

struct CompgenWordlistScanner<'a> {
    chars: Vec<char>,
    ifs: &'a str,
    pos: usize,
}

impl CompgenWordlistScanner<'_> {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn peek_next(&self) -> Option<char> {
        self.chars.get(self.pos + 1).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.pos += 1;
        Some(c)
    }

    fn is_delim(&self, c: char) -> bool {
        self.ifs.contains(c)
    }

    fn split(mut self) -> Vec<(String, bool)> {
        let mut words = Vec::new();
        loop {
            // A delimiter run is one separator; leading runs vanish.
            while matches!(self.peek(), Some(c) if self.is_delim(c)) {
                self.pos += 1;
            }
            if self.peek().is_none() {
                break;
            }
            let (piece, quoted) = self.field();
            if !piece.is_empty() {
                words.push((piece, quoted));
            }
        }
        words
    }

    /// One field: consume until an unquoted delimiter or end of input.
    /// The test order mirrors skip_to_delim: backslash and backquote
    /// are recognized before the delimiter test; quotes and dollar
    /// spans after it.
    fn field(&mut self) -> (String, bool) {
        let mut piece = String::new();
        let mut quoted = false;
        while let Some(c) = self.peek() {
            match c {
                '\\' => {
                    // A top-level escape quotes the field. The escaped
                    // character is decoded with the same carrier
                    // encoding the alias_helpers splitter produces, so
                    // the shellexp arms see the piece in the form they
                    // already handle (a raw backslash would survive
                    // expand_word verbatim: `a\ b` must yield `a b`).
                    quoted = true;
                    self.bump();
                    match self.bump() {
                        None => piece.push('\\'),
                        Some('\n') => {}
                        Some('\\') => piece.push(crate::executor::markers::DATA_BACKSLASH),
                        Some('$') => piece.push(crate::executor::markers::DATA_DOLLAR),
                        Some('`') => piece.push(crate::executor::markers::DATA_BACKTICK),
                        Some('\'') => piece.push(crate::executor::markers::DATA_SQUOTE),
                        Some('"') => piece.push(crate::executor::markers::DATA_DQUOTE),
                        Some(other) => piece.push(other),
                    }
                }
                '`' => self.backquote_span(&mut piece),
                _ if self.is_delim(c) => break,
                '\'' => {
                    quoted = true;
                    self.squote_span(&mut piece);
                }
                '"' => {
                    quoted = true;
                    self.dquote_span(&mut piece);
                }
                '$' if self.peek_next() == Some('\'') => {
                    quoted = true;
                    self.ansi_c_span(&mut piece);
                }
                '$' if self.peek_next() == Some('"') => {
                    quoted = true;
                    self.push_bump(&mut piece);
                    self.dquote_span(&mut piece);
                }
                '$' if self.peek_next() == Some('(') => self.dollar_paren_span(&mut piece),
                '$' if self.peek_next() == Some('{') => self.dollar_brace_span(&mut piece),
                _ => self.push_bump(&mut piece),
            }
        }
        (piece, quoted)
    }

    fn push_bump(&mut self, piece: &mut String) {
        if let Some(ch) = self.bump() {
            piece.push(ch);
        }
    }

    fn squote_span(&mut self, piece: &mut String) {
        piece.push(self.bump().unwrap_or('\''));
        while let Some(c) = self.peek() {
            self.push_bump(piece);
            if c == '\'' {
                break;
            }
        }
    }

    fn ansi_c_span(&mut self, piece: &mut String) {
        piece.push(self.bump().unwrap_or('$'));
        piece.push(self.bump().unwrap_or('\''));
        while let Some(c) = self.peek() {
            if c == '\\' {
                self.push_bump(piece);
                if let Some(escaped) = self.bump() {
                    piece.push(escaped);
                }
                continue;
            }
            self.push_bump(piece);
            if c == '\'' {
                break;
            }
        }
    }

    fn dquote_span(&mut self, piece: &mut String) {
        piece.push(self.bump().unwrap_or('"'));
        while let Some(c) = self.peek() {
            match c {
                '"' => {
                    self.push_bump(piece);
                    break;
                }
                '\\' => {
                    self.push_bump(piece);
                    // Inside double quotes a backslash quotes only
                    // $, `, ", \ and newline (skip_double_quoted).
                    if matches!(self.peek(), Some('$' | '`' | '"' | '\\' | '\n')) {
                        self.push_bump(piece);
                    }
                }
                '`' => self.backquote_span(piece),
                '$' if self.peek_next() == Some('(') => self.dollar_paren_span(piece),
                '$' if self.peek_next() == Some('{') => self.dollar_brace_span(piece),
                _ => self.push_bump(piece),
            }
        }
    }

    fn backquote_span(&mut self, piece: &mut String) {
        piece.push(self.bump().unwrap_or('`'));
        while let Some(c) = self.peek() {
            if c == '\\' {
                self.push_bump(piece);
                if let Some(escaped) = self.bump() {
                    piece.push(escaped);
                }
                continue;
            }
            self.push_bump(piece);
            if c == '`' {
                break;
            }
        }
    }

    fn dollar_paren_span(&mut self, piece: &mut String) {
        piece.push(self.bump().unwrap_or('$'));
        piece.push(self.bump().unwrap_or('('));
        let mut depth = 1usize;
        while depth > 0 {
            let Some(c) = self.peek() else { break };
            match c {
                '\\' => {
                    self.push_bump(piece);
                    if let Some(escaped) = self.bump() {
                        piece.push(escaped);
                    }
                }
                '\'' => self.squote_span(piece),
                '"' => self.dquote_span(piece),
                '`' => self.backquote_span(piece),
                '$' if self.peek_next() == Some('\'') => self.ansi_c_span(piece),
                '$' if self.peek_next() == Some('(') => {
                    self.push_bump(piece);
                    self.push_bump(piece);
                    depth += 1;
                }
                '$' if self.peek_next() == Some('{') => self.dollar_brace_span(piece),
                '(' => {
                    self.push_bump(piece);
                    depth += 1;
                }
                ')' => {
                    self.push_bump(piece);
                    depth -= 1;
                }
                _ => self.push_bump(piece),
            }
        }
    }

    fn dollar_brace_span(&mut self, piece: &mut String) {
        piece.push(self.bump().unwrap_or('$'));
        piece.push(self.bump().unwrap_or('{'));
        let mut depth = 1usize;
        while depth > 0 {
            let Some(c) = self.peek() else { break };
            match c {
                '\\' => {
                    self.push_bump(piece);
                    if let Some(escaped) = self.bump() {
                        piece.push(escaped);
                    }
                }
                '\'' => self.squote_span(piece),
                '"' => self.dquote_span(piece),
                '`' => self.backquote_span(piece),
                '$' if self.peek_next() == Some('\'') => self.ansi_c_span(piece),
                '$' if self.peek_next() == Some('(') => self.dollar_paren_span(piece),
                '$' if self.peek_next() == Some('{') => {
                    self.push_bump(piece);
                    self.push_bump(piece);
                    depth += 1;
                }
                '{' => {
                    self.push_bump(piece);
                    depth += 1;
                }
                '}' => {
                    self.push_bump(piece);
                    depth -= 1;
                }
                _ => self.push_bump(piece),
            }
        }
    }
}

/// Whether a command node carries its own fd 1 / fd 2 output
/// redirection (an ordered `redirects` entry with an output kind
/// naming fd 1 or 2, or defaulting to fd 1) — the trigger for running
/// compgen's dynamic resolution under a bound fd frame
/// (rubash#1798). fd_var entries bind a fresh descriptor, never
/// fd 1/2, and input-side kinds name fd 0; neither installs a stdio
/// frame in GNU either (do_redirections binds exactly the listed
/// descriptors).
fn compgen_stdio_redirected(cmd: &CommandNode) -> bool {
    use crate::parser::RedirectKind;
    cmd.redirects.iter().any(|redirect| {
        if redirect.fd_var.is_some() {
            return false;
        }
        match redirect.kind {
            RedirectKind::Output
            | RedirectKind::Append
            | RedirectKind::ClobberOutput
            | RedirectKind::CombinedOutput
            | RedirectKind::CombinedAppend
            | RedirectKind::DuplicateOutput
            | RedirectKind::CloseOutput => matches!(redirect.fd, None | Some(1) | Some(2)),
            _ => false,
        }
    })
}
