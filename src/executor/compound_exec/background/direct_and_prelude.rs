//! Direct-exec checks, source serialization, and function preludes for async `&` spawns.

use super::*;
use crate::executor::function_body::function_export_value;

pub(super) enum DirectBackground {
    External(std::path::PathBuf, Vec<String>),
    #[cfg(unix)]
    BuiltinStatus(i32),
}

#[cfg(unix)]
pub(super) fn fork_status_builtin(
    status: i32,
    monitor: bool,
) -> std::io::Result<crate::fd::SpawnedChild> {
    crate::fault_injection::maybe_inject_spawn_error()?;
    // SAFETY: only the same signal-safe hooks as spawn_async_direct and
    // _exit in the child. No allocation, locks or Rust destructors.
    let pid = unsafe { libc::fork() };
    if pid < 0 {
        return Err(std::io::Error::last_os_error());
    }
    if pid == 0 {
        let setup = if monitor {
            crate::signals::child_pre_exec_reset_grouped()
        } else {
            crate::signals::child_pre_exec_reset_async()
        };
        unsafe { libc::_exit(if setup.is_ok() { status } else { 126 }) };
    }
    if monitor {
        crate::signals::group_spawned_child(pid as u32);
    }
    Ok(crate::fd::SpawnedChild::from_pid(pid as u32))
}

impl Executor {
    /// rubash#1035: whether GNU would EXECUTE the background body as a fresh
    /// process image (as opposed to running it in-process in the forked
    /// async child). Only exec-like bodies inherit the async SIGINT/SIGQUIT
    /// ignore as SIG_HARD_IGNORE (trap.c set_signal refuses to trap them):
    /// a bare simple command resolving to an external or a script file.
    /// Compound bodies (subshells, brace groups, pipelines, `&&`/`||`
    /// lists, loops, conditionals, ...) run in-process in GNU's forked
    /// child, where trap.c's ASYNCSIG special-case keeps `trap ... INT`
    /// installable — and function/builtin bodies likewise run in-process
    /// (execute_subshell_builtin_or_function, async path). Aliases stay
    /// conservative: an alias can expand to a compound body, so an aliased
    /// name counts as in-process. Anything else bare-simple (externals,
    /// scripts, even unresolvable names — GNU still exec-attempts those)
    /// counts as exec-like.
    #[cfg(unix)]
    pub(super) fn background_body_execs_in_child(&self, command: &CommandNode) -> bool {
        if command.pipe.is_some()
            || command.pipeline_command.is_some()
            || command.and_or_list.is_some()
            || command.and_or.is_some()
            || command.time_command.is_some()
            || command.background_command.is_some()
            || command.inverted_command.is_some()
            || command.inverted
            || command.subshell
            || command.subshell_end
            || command.subshell_command.is_some()
            || command.for_command.is_some()
            || command.arithmetic_command.is_some()
            || command.if_command.is_some()
            || command.loop_command.is_some()
            || command.conditional_command.is_some()
            || command.case_command.is_some()
            || command.select_command.is_some()
            || command.function_command.is_some()
            || command.brace_group.is_some()
            || command.coproc_command.is_some()
        {
            return false;
        }
        if command.words.is_empty() {
            return false;
        }
        let name = &command.words[0];
        if name.starts_with('%') {
            return false;
        }
        if let Some((prefix, _)) = name.split_once('=') {
            if crate::executor::support_names::is_shell_name(prefix) {
                return false;
            }
        }
        !(crate::executor::builtin_names::is_shell_builtin_name(name)
            || self.shell_state.functions.contains_key(name)
            || self.shell_state.aliases.contains_key(name))
    }

    /// rubash#809: resolve a background body for direct execution, or
    /// return None when the wrapper respawn must run.
    /// The gate is deliberately narrow: every construct the `rubash -c`
    /// wrapper exists to carry (compound semantics, assignment tempenv,
    /// redirection application, substitution execution, fd>=3 forwarding,
    /// restricted-shell rejection, alias/function/builtin dispatch, script
    /// fallback, capture plumbing) falls back to the wrapper, whose behavior
    /// is unchanged.
    pub(super) fn background_direct_command(
        &mut self,
        command: &CommandNode,
        redirects_fully_consumed: bool,
    ) -> Option<DirectBackground> {
        // A restricted shell refuses command names carrying `/' before any
        // dispatch (execute_prepared_command -> restricted_command_error,
        // pipeline_exec.rs:3564). The wrapper keeps that rejection exactly
        // where it is today, so any `set -r` session never takes this path.
        if self.shell_state.env_vars.shell_option_enabled("restricted") {
            return None;
        }
        // Only a bare simple command: any compound carrier, connector, or
        // nested execution form needs the wrapper's subshell semantics.
        if command.pipe.is_some()
            || command.pipeline_command.is_some()
            || command.and_or_list.is_some()
            || command.and_or.is_some()
            || command.time_command.is_some()
            || command.background_command.is_some()
            || command.inverted_command.is_some()
            || command.inverted
            || command.subshell
            || command.subshell_end
            || command.subshell_command.is_some()
            || command.for_command.is_some()
            || command.arithmetic_command.is_some()
            || command.if_command.is_some()
            || command.loop_command.is_some()
            || command.conditional_command.is_some()
            || command.case_command.is_some()
            || command.select_command.is_some()
            || command.function_command.is_some()
            || command.brace_group.is_some()
            || command.coproc_command.is_some()
        {
            return None;
        }
        // No assignments (tempenv belongs to the child in GNU).
        // Redirections are admissible only when resolve_background_stdio
        // consumed EVERY entry of `command.redirects` into the fd 0-2
        // handles the direct spawn receives: the Option mirror fields
        // (redirect_out & friends) duplicate entries of that list, so a
        // fully-consumed list means the stdio triple carries the whole
        // redirection set and nothing is left for a child shell to
        // re-apply. Any unconsumed remainder (fd>2, {fd} vars, procsub
        // targets, failed opens whose diagnostic belongs to the job)
        // keeps the wrapper (rubash#1033: a redirected simple external
        // used to ALWAYS take the wrapper, so $! named the wrapper and
        // kill/wait never reached the real job's traps).
        let redirect_fields_present = !command.redirects.is_empty()
            || command.redirect_in.is_some()
            || command.redirect_out.is_some()
            || command.append.is_some()
            || command.redirect_err.is_some()
            || command.redirect_err_append.is_some()
            || command.heredoc.is_some()
            || command.heredoc_body.is_some()
            || command.heredoc_delimiter.is_some()
            || !command.heredoc_redirects.is_empty()
            || command.here_string.is_some()
            || command.here_string_carrier.is_some();
        if !command.assignments.is_empty()
            || !command.compound_assignments.is_empty()
            || !command.array_element_assignments.is_empty()
            || !command.assignment_raws.is_empty()
            || (redirect_fields_present && !redirects_fully_consumed)
        {
            return None;
        }
        // Process substitutions need the materialization plumbing the
        // foreground external path owns; leave them to the wrapper.
        if !command.process_substitutions.is_empty() {
            return None;
        }
        // rubash#809 CR F2: GNU expands the async child's words INSIDE the
        // forked child. Expanding substitution- or assignment-bearing words
        // here in the parent would (a) double-fire side effects whenever the
        // shape then falls back to the wrapper (the wrapper child re-expands
        // the serialized source — `echo $(echo tick >> log) &` would append
        // twice), (b) leak `${x:=v}` assignments into the parent shell, and
        // (c) block the parent on the substitution's runtime. Such shapes
        // keep the wrapper, whose child expands them exactly as today — the
        // hot path (`sleep 0 &`, plain/parameter-expansion words) is
        // unaffected. Raw-text scan: the structured parameter_expansion
        // nodes are not populated by this parser, and `$((...))` rides the
        // same `$(` marker as command substitution.
        if command.word_metadata.iter().any(|metadata| {
            metadata.raw.contains("$(")
                || metadata.raw.contains('`')
                || metadata.raw.contains(":=")
                || parameter_expansion_assigns(&metadata.raw)
        }) {
            return None;
        }
        // rubash#180: a persistent `exec 3<file` descriptor must reach the
        // child. The wrapper forwards live fd>=3 entries through the
        // __RUBASH_FD_* env channel (spawn_external_process semantics); a
        // native direct exec cannot, so any open fd>=3 keeps the wrapper.
        if self
            .fd_table
            .entries
            .iter()
            .any(|(fd, entry)| *fd >= 3 && !entry.closed)
        {
            return None;
        }
        if command.words.is_empty() {
            return None;
        }
        // GNU execute_cmd.c:4468 execute_simple_command forks for &, then
        // :5461 execute_subshell_builtin_or_function exits with the builtin
        // status. For a lone literal constant builtin (colon.def:64,71)
        // the child has no I/O or expansion to perform. Keep the wrapper
        // for redirects, overridden names and inherited DEBUG/ERR traps.
        #[cfg(unix)]
        if !redirect_fields_present && command.words.len() == 1 {
            use crate::executor::command_registry::{primary_dispatch_slot, PrimarySlot};
            let name = &command.words[0];
            let status = match primary_dispatch_slot(name) {
                Some(PrimarySlot::Colon | PrimarySlot::True) => {
                    Some(crate::builtins::colon::SUCCESS)
                }
                Some(PrimarySlot::False) => Some(crate::builtins::colon::FAILURE),
                _ => None,
            };
            if let Some(status) = status {
                if command
                    .word_metadata
                    .first()
                    .is_some_and(|word| word.raw == *name)
                    && !self.shell_state.functions.contains_key(name)
                    && !self.shell_state.aliases.contains_key(name)
                    && !crate::builtins::enable::is_disabled(&self.shell_state.env_vars, name)
                    && !crate::builtins::dynamic::is_loaded(name)
                    && self.background_trap_rearm_source().is_empty()
                {
                    return Some(DirectBackground::BuiltinStatus(status));
                }
            }
        }
        // rubash#809 CR F2-R2: the fatal parameter pre-scan lives on the
        // dispatch path (command_execute.rs -> validate_command_parameter_
        // expansions), NOT inside expand_command_words — without it the gate
        // would swallow `set -u` unbound-variable and `${x:?msg}` /
        // `${x?msg}` verdicts and hand degraded words to argv (sleep executed
        // with an empty/message argument). Any fatal shape keeps the
        // wrapper, whose child runs this same scan on its own dispatch and
        // reports exactly as today. Safe to call here: the F2 arm above
        // already routed every command-substitution-bearing word to the
        // wrapper, so the scan's prefix-comsub side-effect replay can never
        // fire in the parent.
        if self.parameter_expansion_error(command).is_some() {
            return None;
        }
        // A %jobspec leads execute_prepared_command's fg/bg dispatch, and an
        // assignment-shaped first word is an assignment command — wrapper.
        let first_raw = &command.words[0];
        if first_raw.starts_with('%') {
            return None;
        }
        if let Some((name, _)) = first_raw.split_once('=') {
            if crate::executor::support_names::is_shell_name(name) {
                return None;
            }
        }
        // Expand with the same machinery the foreground dispatch uses; any
        // expansion failure falls back to the wrapper, whose child re-parses
        // the source and reports the error exactly as before. The probe is
        // SIDE-EFFECT-FREE: GNU expands the async child's words inside the
        // forked child, so the parent never observes a failglob verdict —
        // a probe hit used to print `no match` here (the wrapper child
        // re-reported → doubled, 753.11 line 4) AND arm the parent-side
        // evalerror discard, which swallowed the rest of the launch line
        // (`set -- /no/such/*.zzz & echo BG_after` lost its echo). Suppress
        // the report and restore the expansion latches on the Err path.
        let saved_exit_code = self.exit_code;
        let saved_expansion_failed = self.command_expansion_failed.get();
        let saved_evalerror_pending = self.evalerror_pending.get();
        let saved_failglob_pending = self.evalerror_failglob_pending.get();
        let saved_evalerror_line = self.evalerror_line.get();
        // rubash#2585: arm the probe through the RAII guard, not a
        // bare set(true)/set(false) pair — a NESTED probe (a comsub or
        // async gate inside the probed expansion arming its own probe
        // on this same executor) used to run its unconditional
        // set(false) and silently disarm the outer probe, re-admitting
        // the doubled `no match` report and the armed evalerror
        // discard this probe exists to suppress. The guard restores
        // the PRIOR value on drop, the SpeculativeExpansionGuard shape
        // (pipeline_exec.rs).
        let probe = {
            let _probe_guard = ExpansionProbeGuard::new(&self.expansion_probe_active);
            self.expand_command_words(command)
        };
        let expanded = match probe {
            Ok(expanded) => expanded,
            Err(_) => {
                self.exit_code = saved_exit_code;
                self.command_expansion_failed.set(saved_expansion_failed);
                self.evalerror_pending.set(saved_evalerror_pending);
                self.evalerror_failglob_pending.set(saved_failglob_pending);
                self.evalerror_line.set(saved_evalerror_line);
                return None;
            }
        };
        if self.shell_state.arithmetic_nounset_error.replace(false) {
            self.shell_state.arithmetic_expansion_error.set(false);
            return None;
        }
        if expanded.words.is_empty() {
            return None;
        }
        let name = &expanded.words[0];
        // Dispatch precedence (execute_prepared_command): jobspec, builtin,
        // function and alias names all mean this is not a disk command.
        if name.starts_with('%')
            || crate::executor::builtin_names::is_shell_builtin_name(name)
            || self.shell_state.functions.contains_key(name)
            || (!self.aliases_inactive() && self.shell_state.aliases.contains_key(name))
        {
            return None;
        }
        // Same PATH resolution execute_external_inner uses; a name that does
        // not resolve keeps today's child-side "command not found" behavior.
        let program = crate::executor::path::find_user_command(name, &self.shell_state.env_vars)?;
        // Script files need the shell fallback the wrapper's child provides.
        if crate::executor::path::should_run_with_shell(&program) {
            return None;
        }
        // On unix a shebangless text file is an execve-ENOEXEC case:
        // a native spawn would hand it to glibc execvp's /bin/sh
        // fallback instead of this shell (rubash#1037) — the wrapper's
        // foreground-classification path owns it, so stay out.
        #[cfg(unix)]
        if crate::executor::external_inner::is_enoexec_candidate(&program) {
            return None;
        }
        // rubash#1905: a word naming a synthetic /proc operand needs
        // the spawn-boundary materialization the foreground external
        // path owns (proc_operands); the direct spawn has no operand
        // plumbing, so the shape keeps the wrapper, whose child
        // serves the operand there — the same decline family as
        // process substitutions above.
        if crate::executor::proc_operands::args_name_synthetic_proc(&expanded.words) {
            return None;
        }
        Some(DirectBackground::External(program, expanded.words))
    }

    pub(super) fn background_command_source(&self, prelude: &str, command: &CommandNode) -> String {
        let mut source = prelude.to_string();
        source.push_str(&self.background_trap_rearm_source());
        source.push_str(&bash_command_source_text(command));
        source
    }

    /// rubash#2982: re-arm the DEBUG/ERR traps the wrapper child starts
    /// without (reset_traps_for_background_wrapper) — after the function
    /// prelude, so the handler functions exist when the traps first
    /// fire, and before the body, so the body's commands run traced
    /// exactly as GNU's forked async child (execute_cmd.c:1576
    /// execute_in_subshell). Only the traps the parent would have
    /// inherited are re-armed: DEBUG under functrace, ERR under
    /// errtrace (trap.c:1467 reset_or_restore_signal_handlers /
    /// trap.c:1526 reset_signal_handlers). The
    /// re-arm is a single line with no newline, so the prelude
    /// line-offset math (prelude_newlines) is unaffected.
    fn background_trap_rearm_source(&self) -> String {
        let env_vars = &self.shell_state.env_vars;
        let mut rearm = String::new();
        if crate::builtins::set::shell_option_enabled(env_vars, "functrace") {
            if let Some(action) = crate::builtins::trap::get_trap_action(env_vars, "DEBUG")
                .filter(|action| !action.is_empty())
            {
                rearm.push_str(&format!(
                    "trap {} DEBUG; ",
                    crate::executor::parameter_replace::shell_single_quote_assignment_value(
                        &action
                    )
                ));
            }
        }
        if crate::builtins::set::shell_option_enabled(env_vars, "errtrace") {
            if let Some(action) = crate::builtins::trap::get_trap_action(env_vars, "ERR")
                .filter(|action| !action.is_empty())
            {
                rearm.push_str(&format!(
                    "trap {} ERR; ",
                    crate::executor::parameter_replace::shell_single_quote_assignment_value(
                        &action
                    )
                ));
            }
        }
        rearm
    }

    /// rubash#1095: `background_command_source` for an absorbed `( list )`
    /// body — the inner sequence rides the child's `-c` source because the
    /// spawn itself realized the subshell level (GNU execute_cmd.c:701).
    pub(super) fn background_command_source_for_body(
        &self,
        prelude: &str,
        body: &[CommandNode],
    ) -> String {
        let mut source = prelude.to_string();
        source.push_str(&self.background_trap_rearm_source());
        source.push_str(&bash_command_sequence_text(body));
        source
    }

    /// Exportable-function prelude shared by both background source forms
    /// (print_cmd-style `name() { ...; }; ` definitions ahead of the body).
    /// rubash#2543: iterates background_prelude_function_entries, which
    /// excludes names whose identical `BASH_FUNC_<name>%%` carrier already
    /// rides this process's environment — every respawn builder seeds the
    /// child's env from that process env, so those functions are defined
    /// exactly once in the child by the startup import (GNU
    /// variables.c:397-446 initialize_shell_variables, the
    /// parse_and_execute SEVAL_FUNCDEF call at :418). GNU's forked async
    /// child defines nothing (make_child copies the table whole), so a
    /// prelude re-definition of an env-imported name is a redefinition —
    /// one that trips the readonly guard (execute_cmd.c:6325-6331) for
    /// readonly-marked functions.
    pub(in crate::executor) fn background_function_prelude(&self) -> String {
        let mut source = String::new();
        for (name, body) in self.background_prelude_function_entries() {
            source.push_str(&self.function_prelude_chunk(name, body).0);
        }
        source
    }

    /// One definition of the prelude, `name() { ...; }; `, and whether its
    /// print ended on a here-document.
    pub(in crate::executor) fn function_prelude_chunk(
        &self,
        name: &str,
        body: &FunctionBody,
    ) -> (String, bool) {
        body.prelude_text(|ast| {
            let mut source = String::new();
            source.push_str(name);
            source.push_str("() { ");
            let body_text = bash_command_sequence_text(&ast.commands);
            source.push_str(&body_text);
            // print_cmd.c:1520-1529 semicolon(): no `;' after a body
            // whose last command printed as `... &` — parse.y:1275/1290
            // only admits newline_list after `&`, and `& ; }` is the
            // syntax error that killed respawned background children
            // (rubash#294). `&\n}` is the valid GNU spelling.
            // Same delimiter-line rule when the body ends with a
            // heredoc body (rubash#2388's closer logic in
            // function_command_source_text): the delimiter must stand
            // alone on its line, so `DELIM; }` leaves the heredoc
            // unterminated and the respawned child dies at parse
            // (rubash#2212 cell 118: bats' `usage()` heredoc broke
            // every async respawn out of bats-main's table).
            let heredoc = crate::executor::command_text::render_ended_with_heredoc();
            if body_text.ends_with('&') || heredoc {
                source.push_str("\n}; ");
            } else {
                source.push_str("; }; ");
            }
            (source, heredoc)
        })
    }

    /// rubash#2543: `BASH_FUNC_<name>%%` carriers present in this
    /// process's environment that carry the SAME definition as the
    /// CURRENT function table. The carrier text and the table's
    /// exportstr need not be byte-identical (GNU's single-line export
    /// form vs rubash's multiline re-render), so both sides go through
    /// the SAME canonical printer: parse the carrier with the
    /// ShellShock-guarded import parser, render it and the table body
    /// through exported_function_env_value, and compare those. A STALE
    /// carrier (the parent redefined the function after importing it)
    /// renders differently and does not skip: the prelude's fresh
    /// rendering wins, exactly the body GNU's fork would carry.
    pub(in crate::executor) fn env_carried_function_exports(
        &self,
    ) -> std::collections::HashSet<String> {
        let mut carried = std::collections::HashSet::new();
        for (env_name, value) in self.session_env_pairs() {
            let Some(name) = imported_function_name(&env_name) else {
                continue;
            };
            let Some(body) = self.shell_state.functions.get(name) else {
                continue;
            };
            let def_redirects = self
                .shell_state
                .function_def_infos
                .get(name)
                .map(|info| info.def_redirects.as_slice())
                .unwrap_or(&[]);
            let same_definition = || {
                parse_exported_function_body(&value).is_some_and(|(commands, redirects)| {
                    exported_function_env_value(&commands, &redirects)
                        == function_export_value(body, def_redirects)
                })
            };
            let same = if def_redirects.is_empty() {
                body.carrier_matches(&value, |_| same_definition())
            } else {
                same_definition()
            };
            if same {
                carried.insert(name.to_string());
            }
        }
        carried
    }

    /// The function-table entries background_function_prelude re-renders
    /// into a respawned child: every function with an importable name
    /// (rubash#441: GNU forks inherit the FULL table, not just
    /// `export -f` names), minus the env-carried names above (rubash#2543:
    /// the child's startup import defines those once, variables.c:418).
    /// The FORK_FN_SPANS transport and the prelude-def counts at the
    /// spawn sites iterate exactly this set, so the child's line-span
    /// reseeding and its line-offset math stay coherent with the rendered
    /// source.
    pub(in crate::executor) fn background_prelude_function_entries(
        &self,
    ) -> Vec<(&String, &FunctionBody)> {
        let env_carried = self.env_carried_function_exports();
        self.shell_state
            .functions
            .iter()
            .filter(|(name, _)| {
                is_exportable_function_name(name) && !env_carried.contains(name.as_str())
            })
            .collect()
    }

    /// Write the serialized `-c` script of a respawned async `&` child to a
    /// temp file for the out-of-band transport (niubash#362). The child
    /// removes the file after reading it
    /// (rubash::invocation::materialize_command_file); a spawn failure removes
    /// it in the caller instead.
    pub(in crate::executor) fn write_respawn_command_file(
        &self,
        source: &str,
    ) -> Result<PathBuf, ExecuteError> {
        let path = self.respawn_command_temp_path()?;
        Self::write_respawn_transport_file(&path, source.as_bytes())?;
        Ok(path)
    }
}
