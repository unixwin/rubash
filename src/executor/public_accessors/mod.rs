use super::*;
use crate::shell::var_table::LineStamp;
use std::hash::BuildHasher;

mod completion_api;
mod diag_prefixes;
mod env_api;
mod history_provider;
mod parse_diagnostics;
mod pipestatus;
mod source_and_line;
mod subshell_restore;

pub(in crate::executor) fn render_current_command_uncached(cmd: &CommandNode) -> String {
    if let Some(case_command) = &cmd.case_command {
        crate::executor::command_text::case_command_head_source_text(case_command)
    } else if let Some(literal) = crate::executor::command_text::try_render_literal_command(cmd) {
        literal
    } else if let Some(joined) = crate::executor::command_text::try_render_raw_join_command(cmd) {
        joined
    } else {
        bash_command_source_text(cmd)
    }
}

impl Executor {
    pub fn last_exit_code(&self) -> i32 {
        self.exit_code
    }

    pub fn set_last_exit_code(&mut self, exit_code: i32) {
        self.set_exit_code(exit_code);
    }

    pub fn expand_prompt_string(&mut self, value: &str) -> String {
        // rubash#3092: GNU subst.c:4401 — prompt expansion is the SAME word
        // expansion as every other channel (expand_word_internal), so a
        // `${ cmd; }` inside a prompt reaches subst.c:6917
        // function_substitute and runs subst.c:7101 parse_and_execute
        // ("nofork comsub") in the CURRENT shell — no fork, no subshell
        // level, assignments survive. The old `&self` channel ran the
        // embedded walker, whose funsub arm executes in a CLONED executor
        // (command_substitution_executor, subshell_depth + 1): BASH_SUBSHELL
        // read 1 inside PS0/PS1 and the clone's assignments died with it,
        // while the command-word channel and the Session host channel
        // (expand_prompt_string_mut) already ran funsub in the current
        // shell (execute_current_shell_body). Prompt rendering is therefore
        // a mutating operation by GNU contract — route through the mut
        // channel, which additionally snapshots and restores the reader's
        // status words (parse.y:6684-6697, rubash#604). Call sites need no
        // change: they already hold `&mut Executor` (run_interactive_stdin)
        // or `let mut` bindings.
        self.expand_prompt_string_mut(value)
    }

    pub fn expand_prompt_string_mut(&mut self, value: &str) -> String {
        // GNU parse.y:6158-6160 prompt_again feeds PS1/PS2/PS0 through
        // decode_prompt_string as a READ-side render of the reader's next
        // prompt; it never writes the reader's status: WSL GNU Bash 5.3.0
        // piped-`-i` probes — PS1='$(false)' / PS0='$(false)' render before
        // the next read and the following `echo $?` still prints the
        // PRE-render value (issue rubash#604 probes gnu604.sh/gnu604ps0.sh).
        // The embedded-expansion engine underneath is the ASSIGNMENT engine:
        // its command-substitution boundary publishes the body's status for
        // the POSIX assignment exit rule (`v=$(false)` -> $? = 1), so the
        // render channel snapshots and restores both status words here.
        let saved_exit_code = self.exit_code;
        let saved_pipestatus = self.shell_state.pipestatus.clone();
        // The same parse.y:6684-6697 bracket covers last_command_subst_status
        // (:6687/:6697): the embedded engine's substitution boundary leaves
        // the rendered body's reaped status in the comsub-status cell, and a
        // residue here could be published by the next command's
        // substitution-publication sites. Restore it with the status words.
        let saved_comsub_status = self.last_command_substitution_status.replace(None);
        let decoded = self.decode_prompt_string(value);
        // Same promptvars/posix gate as the transform channel (parse.y:6683):
        // `shopt -u promptvars` stops the expansion pass entirely. The pass
        // runs in the double-quoted word context (parse.y:6689
        // expand_prompt_string(result, Q_DOUBLE_QUOTES, 0)) — the same
        // contract the `@P` transform channel gets from
        // expand_embedded_parameters_double_quoted.
        let rendered = if self.prompt_expansion_enabled() {
            // subst.c:4392-4418 containment: a verdict inside the prompt
            // word keeps its diagnostic and falls back to the decoded
            // string; the reader's status words are restored below either
            // way (rubash#604 probes).
            let bad_sub_before = self.shell_state.parameter_bad_substitution.replace(false);
            let bad_sub_discard_before = self
                .shell_state
                .bad_substitution_discard_only
                .replace(false);
            // rubash#3499: the print budget rides with the verdict (see
            // expand_embedded_parameters_double_quoted).
            let bad_sub_reported_before = self.shell_state.bad_substitution_reported.replace(false);
            let arith_err_before = self.shell_state.arithmetic_expansion_error.replace(false);
            let arith_fatal_before = self.shell_state.arithmetic_fatal_error.replace(false);
            let arith_nonfatal_before = self.shell_state.arithmetic_nonfatal_error.replace(false);
            // Captain graft (rubash#4029 × rubash#3543): as in the `@P`
            // transform channel, this pass expands runtime text — an
            // outer parser word's raw record must not name citations
            // inside it.
            let expanded = crate::executor::expand_word::without_pending_diagnostic_raw(|| {
                self.expand_raw_embedded_parameters_mut(
                    &decoded,
                    SubstitutionQuoteContext::DoubleQuoted,
                )
            });
            let failed = self
                .shell_state
                .parameter_bad_substitution
                .replace(bad_sub_before)
                | self
                    .shell_state
                    .arithmetic_expansion_error
                    .replace(arith_err_before)
                | self
                    .shell_state
                    .arithmetic_fatal_error
                    .replace(arith_fatal_before)
                | self
                    .shell_state
                    .arithmetic_nonfatal_error
                    .replace(arith_nonfatal_before);
            // rubash#3499: restore the print budget with the verdict.
            self.shell_state
                .bad_substitution_reported
                .set(bad_sub_reported_before);
            self.shell_state
                .bad_substitution_discard_only
                .set(bad_sub_discard_before);
            if failed {
                decoded
            } else {
                expanded
            }
        } else {
            decoded
        };
        let rendered = super::prompt_expansion::strip_prompt_ignore_markers(&rendered);
        let rendered = super::prompt_expansion::decode_prompt_transport(&rendered);
        self.exit_code = saved_exit_code;
        self.shell_state.pipestatus = saved_pipestatus;
        self.last_command_substitution_status
            .set(saved_comsub_status);
        rendered
    }

    /// rubash#1662: take-style read of the signal-discard mark (see
    /// Executor::signal_discard_pending).
    pub fn take_signal_discard_pending(&mut self) -> bool {
        std::mem::take(&mut self.signal_discard_pending)
    }

    /// Q6 arm B: the single raise point for an errexit unwind. Every
    /// errexit gate in the executor returns through here so the
    /// unwind's kind is recorded where the decision is made (GNU
    /// makes the same decision inside execute_command_internal,
    /// execute_cmd.c:624, and unwinds ERREXIT apart from EXITPROG,
    /// evalstring.c:387-403).
    pub(crate) fn errexit_exit(&mut self, code: i32) -> ExecuteError {
        self.errexit_unwind_pending = true;
        ExecuteError::ExitCode(code)
    }

    /// Q6 arm B: take-style read of the errexit-unwind mark (see
    /// Executor::errexit_unwind_pending).
    pub fn take_errexit_unwind_pending(&mut self) -> bool {
        std::mem::take(&mut self.errexit_unwind_pending)
    }

    /// Q6 arm B: record that the current unit's unwind was an
    /// errexit break (see Executor::errexit_unwind_armed).
    pub fn note_errexit_unwind_armed(&mut self) {
        self.errexit_unwind_armed = true;
    }

    /// Q6 arm B: take-style read of the armed errexit-unwind mark.
    pub fn take_errexit_unwind_armed(&mut self) -> bool {
        std::mem::take(&mut self.errexit_unwind_armed)
    }

    /// rubash#2652: whether the current unit's terminal status was
    /// produced while errexit was suppressed (see
    /// Executor::errexit_suppressed_terminal). The driver-level
    /// errexit verdict consults this instead of re-deciding from
    /// the status alone.
    pub(crate) fn errexit_suppressed_terminal(&self) -> bool {
        self.errexit_suppressed_terminal.get()
    }

    /// rubash#2652: clear the suppressed-terminal record at a new
    /// outermost unit's entry (`run_source_impl`); nested units
    /// (eval/source/comsub bodies) must not clear it mid-unit.
    pub(crate) fn clear_errexit_suppressed_terminal(&mut self) {
        self.errexit_suppressed_terminal.set(false);
    }

    /// Q6 arm B: record that the current unit ended in a signal
    /// discard (see Executor::unit_signal_discard).
    pub fn note_unit_signal_discard(&mut self) {
        self.unit_signal_discard = true;
    }

    /// Q6 arm B: take-style read of the unit signal-discard record.
    pub fn take_unit_signal_discard(&mut self) -> bool {
        std::mem::take(&mut self.unit_signal_discard)
    }

    /// rubash#2794: record that the current unit's terminal
    /// word-expansion error was adjudicated an interactive
    /// discard (see Executor::unit_expansion_error_discard).
    /// Called at the FATAL class's discard arms, where
    /// `expansion_error_is_interactive_discard` selects
    /// subst.c:10416-10418's error branch over the fatal one —
    /// the adjudication point itself, never a downstream
    /// re-derivation from the unit's status.
    pub fn note_unit_expansion_error_discard(&mut self) {
        self.unit_expansion_error_discard = true;
    }

    /// rubash#2794: take-style read of the unit
    /// expansion-error-discard record.
    pub fn take_unit_expansion_error_discard(&mut self) -> bool {
        std::mem::take(&mut self.unit_expansion_error_discard)
    }

    /// rubash#2810: install (or clear) the host's cooperative
    /// cancellation token. `None` is the zero-cost default: every
    /// safe point's poll degrades to a single `Option` branch.
    /// `api::Session::build` installs the session's token through
    /// here; a direct `Executor` host can do the same.
    pub fn set_cancel_token(&mut self, token: Option<crate::api::CancelToken>) {
        self.cancel_token = token;
    }

    /// rubash#2810: the installed token, if any (the session clones
    /// it for the host's write end).
    pub fn cancel_token(&self) -> Option<crate::api::CancelToken> {
        self.cancel_token.clone()
    }

    /// rubash#2810: one relaxed atomic load — the read every safe
    /// point performs. `false` when no token is installed.
    pub(crate) fn host_cancel_requested(&self) -> bool {
        self.cancel_token
            .as_ref()
            .is_some_and(crate::api::CancelToken::is_cancelled)
    }

    /// rubash#2810: record that the current unit ended in a
    /// cooperative cancellation (see Executor::unit_cancelled).
    pub fn note_unit_cancelled(&mut self) {
        self.unit_cancelled = true;
    }

    /// rubash#2810: take-style read of the unit cancellation record.
    pub fn take_unit_cancelled(&mut self) -> bool {
        std::mem::take(&mut self.unit_cancelled)
    }

    /// rubash#2810: clear a stale cancellation record at a fresh
    /// run's entry (the grouped driver calls it alongside the
    /// discard pendings it clears).
    pub(crate) fn clear_unit_cancelled(&mut self) {
        self.unit_cancelled = false;
    }

    /// rubash#2233: non-consuming read of the hangup-death mark — the
    /// SIGHUP view of the generalized termsig-death mark (see
    /// Executor::termsig_death_pending). The interactive reader peeks
    /// to break its loop; finish_shell is the sole consumer.
    pub fn hangup_death_pending(&self) -> bool {
        #[cfg(unix)]
        {
            self.termsig_death_pending == Some(libc::SIGHUP)
        }
        #[cfg(not(unix))]
        {
            false
        }
    }

    /// rubash#2233: take-style read of the hangup-death mark. Only a
    /// SIGHUP mark is taken; a pending death by another signal is a
    /// different funnel's business and is left in place.
    pub fn take_hangup_death_pending(&mut self) -> bool {
        #[cfg(unix)]
        {
            if self.termsig_death_pending == Some(libc::SIGHUP) {
                self.termsig_death_pending = None;
                return true;
            }
            false
        }
        #[cfg(not(unix))]
        {
            false
        }
    }

    /// rubash#2346: non-consuming read of the termsig-death mark (see
    /// Executor::termsig_death_pending) — the signal the finish funnel
    /// owes a kill_shell death by, if any.
    pub(crate) fn termsig_death_pending(&self) -> Option<i32> {
        self.termsig_death_pending
    }

    /// rubash#2346: take-style read of the termsig-death mark;
    /// finish_shell is the sole consumer.
    pub(crate) fn take_termsig_death_pending(&mut self) -> Option<i32> {
        self.termsig_death_pending.take()
    }

    /// rubash#2352: take-style read of the EXIT-trap entry status
    /// captured alongside the termsig-death mark (see
    /// Executor::termsig_death_trap_status); finish_shell takes it
    /// with the mark and runs the trap with this status instead of
    /// the 128+sig unwind status.
    pub(crate) fn take_termsig_death_trap_status(&mut self) -> Option<i32> {
        self.termsig_death_trap_status.take()
    }

    /// Tier A signal face (Session API RFC section 6.4; PLAN row
    /// 11, M-3): queue `signal` for this process through the
    /// engine's own delivery machinery — the same queue the
    /// `kill` builtin's self-deliveries use. The queue's real
    /// contract is trap dispatch (measured contract, rubash#1986;
    /// DECISIONS 2026-10-28 §6.4): the boundary poll services
    /// the queue at the next command boundary — a trapped signal
    /// runs its trap; a queued copy of an untrapped signal is
    /// dropped as stale, because a handler exists only where a
    /// trap (or the interactive rubash#1662 pin) installed one,
    /// and it is the signal's kernel form, never the queued
    /// copy, that ends a non-interactive process. The resident
    /// fatal set (SIGSEGV, SIGBUS, SIGILL, SIGFPE) does not
    /// include SIGINT. This replaces the `builtins::kill`
    /// console hooks as the surface hosts consume; those hooks
    /// are the engine's internal plumbing from here on.
    pub fn inject_signal(&mut self, signal: i32) {
        crate::signals::queue_self_signal(signal);
    }

    /// Tier A cooperative cancellation (RFC section 6.4): ask
    /// the running execution to end as if SIGINT had arrived —
    /// an injected SIGINT, serviced under the contract
    /// [`Executor::inject_signal`] documents: a trapped INT
    /// runs its trap at the next command boundary; in an
    /// interactive session the rubash#1662 handler pin routes
    /// an untrapped delivery to a DISCARD of the current input
    /// with status 130 and the session continues; a
    /// non-interactive untrapped delivery is adjudicated by
    /// kernel disposition, not by this queue.
    pub fn interrupt(&mut self) {
        self.inject_signal(2);
    }

    /// GNU execute_cmd.c:652-656: `!` gives the command CMD_IGNORE_RETURN
    /// under errexit — the grouped drivers' post-group `status != 0 &&
    /// errexit` check reads this to honor the exemption.
    pub fn last_command_inverted(&self) -> bool {
        self.last_command_inverted.get()
    }

    /// GNU jump_to_top_level(EXITPROG/ERREXIT/FORCE_EOF): the group's
    /// execute_ast ended by unwinding rather than by an ordinary command
    /// status — the grouped drivers must stop reading. Take-style: each
    /// check clears the flag.
    pub fn take_exit_jump_pending(&mut self) -> bool {
        self.exit_jump_pending.replace(false)
    }

    pub fn shell_state(&self) -> &crate::shell::ShellState {
        &self.shell_state
    }

    /// rubash#547: the startup `-o`/`+o` list form (`bash -o` with no
    /// option argument). GNU shell.c routes the argument-less case to the
    /// same listing `set -o` / `set +o` prints (options.c
    /// print_all_shell_options): `-o` renders the `name\tstate` table,
    /// `+o` the `set +o name` / `set -o name` recreate list.
    pub fn print_shell_options_listing<W: std::io::Write>(
        &self,
        recreate: bool,
        stdout: &mut W,
    ) -> std::io::Result<()> {
        crate::builtins::set::print_shell_options(
            &self.shell_state.env_vars,
            recreate,
            crate::builtins::set::SET_O_PRINT_WIDTH,
            stdout,
        )
    }

    /// rubash#780: the startup `-O`/`+O` list form (`bash -O` with no option
    /// argument). GNU shell.c routes the argument-less case to the shopt
    /// table, so the bytes are the builtin's: `-O` renders `name<TAB>on|off`
    /// (the bare `shopt` listing), `+O` the `shopt -s|-u name` recreate list
    /// (the `shopt -p` listing).
    pub fn print_shopt_options_listing<W: std::io::Write>(
        &self,
        recreate: bool,
        stdout: &mut W,
    ) -> std::io::Result<()> {
        crate::builtins::shopt::print_shopt_listing(&self.shell_state.env_vars, recreate, stdout)
    }

    pub fn shell_state_mut(&mut self) -> &mut crate::shell::ShellState {
        &mut self.shell_state
    }

    pub fn platform(&self) -> crate::platform::Platform {
        self.shell_state.platform
    }

    pub fn set_platform(&mut self, platform: crate::platform::Platform) {
        self.shell_state.platform = platform;
    }

    pub(crate) fn set_exit_code(&mut self, exit_code: i32) {
        self.exit_code = exit_code;
    }

    /// GNU execute_cmd.c:4886-4888: mark the running simple command as
    /// a failed POSIX special builtin (the builtin returned an
    /// > EX_SHERRBASE error class — EX_USAGE for the caller here); the
    /// > dispatch gate in execute_materialized_command converts the mark
    /// > into the non-interactive POSIX exit (execute_cmd.c:1004-1017).
    /// > For builtin-layer code that holds the Executor across the module
    /// > boundary (builtins/source.rs) and cannot touch the field.
    pub(crate) fn mark_special_builtin_failed(&self) {
        self.special_builtin_failed.set(true);
    }

    /// The number of background jobs the host prompt segment reports
    /// (rubash#2859, GAP queue): table entries with `background == true`
    /// and state in {Running, Stopped} after the `cleanup_dead_jobs`
    /// liveness pass — exactly the set bare `jobs` lists (GNU
    /// builtins/jobs.def:83 `list_all_jobs`, jobs.c:2254-2257: cleanup
    /// first, then print all; P-J1 verified the set against GNU 5.3.20:
    /// two background Running list 2, a ^Z-stopped foreground job
    /// lists 1, reaped / disowned / killed jobs list 0). A ^Z-stopped
    /// foreground job counts: the stop path flips it to
    /// `background = true`. Process-substitution children are not
    /// table entries (GNU keeps them off `jobs`, jobs.c procsub_add)
    /// and never count. A completed job never counts whether or not
    /// the cleanup below has deleted it yet, so the count cannot
    /// flicker on unreaped corpses. `&mut self` because the read runs
    /// the cleanup pass, mirroring the listing path — it does NOT run
    /// a reap/refresh; the per-command refresh owns that.
    /// rubash#2849: the interactive reader boundary is GNU's
    /// death-recording point — jobs.c:4036 `sigchld_handler` calls
    /// `waitchld (-1, 0)` the moment a child dies, while the shell
    /// blocks in the reader, and parse.y:2533 `read_command` runs
    /// `notify_and_cleanup` before the freshly read command
    /// executes, so every consumer on the new line (the exit scan
    /// included) reads a current table. Rubash has no async
    /// handler: the boundary sweep's observation gates emulate the
    /// waitchld lag for script streams, and a completion the
    /// shell's own `kill` dealt is additionally held one reader
    /// command by the fresh-fatal window (rubash#1604) so a
    /// following `wait` can claim the job itself. At the reader
    /// boundary that hold has served its purpose — the death is
    /// already recorded, only its application is stashed — so the
    /// interactive readers call this before a freshly read group
    /// executes: the observed refresh applies the recorded death
    /// exactly where the handler's recording would have landed.
    pub(crate) fn observe_jobs_at_reader_boundary(&mut self) {
        let _ = self.refresh_background_jobs_observed();
    }

    pub fn background_job_count(&mut self) -> usize {
        // GNU jobs.c:2254 list_all_jobs calls cleanup_dead_jobs first,
        // so dead jobs already notified are gone before a line is
        // printed; the face mirrors the listing's read path.
        self.shell_state.job_table.cleanup_dead_jobs();
        self.shell_state
            .job_table
            .jobs
            .values()
            .filter(|job| {
                job.background
                    && matches!(
                        job.state,
                        crate::jobs::table::ProcessState::Running
                            | crate::jobs::table::ProcessState::Stopped
                    )
            })
            .count()
    }

    /// The session's open fd numbers, ascending: every fd-table entry
    /// holding a live read or write endpoint. This is the table the
    /// `/dev/fd/N` spellings resolve against (the special-path
    /// registry's fd-alias class), exposed for consumers that
    /// enumerate that namespace — host completion lists exactly
    /// these numbers under `/dev/fd/` (niubash#627; vfs audit §6.4:
    /// the dynamic tier's source is the fd table itself, never a
    /// name list).
    pub fn open_fds(&self) -> Vec<u32> {
        self.fd_table
            .entries
            .keys()
            .copied()
            .filter(|&fd| self.fd_table.is_open(fd))
            .collect()
    }

    pub fn set_external_file_builtins_enabled(&mut self, enabled: bool) {
        self.external_command_backend = ExternalCommandBackend::from_emulation_enabled(enabled);
    }

    /// Configure the native directory that backs the shell-visible `/` root.
    ///
    /// This is a path spelling adapter, not a POSIX runtime: the configured
    /// directory itself contains the real `bin`, `usr/bin`, `etc`, and `tmp`
    /// directories used by the shell.
    pub fn set_shell_root(&mut self, root: impl AsRef<std::path::Path>) {
        self.shell_state.env_vars.insert(
            "__RUBASH_SHELL_ROOT".to_string(),
            root.as_ref().to_string_lossy().into_owned(),
        );
    }

    /// Configure the native directory holding the read-only machine
    /// layer of a dual-layer install. Its `etc` files back per-file
    /// fallback reads when the shell root has no counterpart
    /// (niubash#1144); resolution never writes through this layer.
    pub fn set_machine_shell_root(&mut self, root: impl AsRef<std::path::Path>) {
        self.shell_state.env_vars.insert(
            "__RUBASH_MACHINE_SHELL_ROOT".to_string(),
            root.as_ref().to_string_lossy().into_owned(),
        );
    }

    /// Configure the native WinuxCmd dispatcher used for shell commands that
    /// are not backed by a file in the configured installation root.
    pub fn set_winuxcmd_path(&mut self, path: impl AsRef<std::path::Path>) {
        let path = path.as_ref();
        self.shell_state.env_vars.insert(
            "WINUXCMD_PATH".to_string(),
            path.to_string_lossy().into_owned(),
        );
        self.mark_exported("WINUXCMD_PATH");
        let installation_root = crate::executor::path::winuxcmd_installation_root_from_path(path);
        self.shell_state.env_vars.insert(
            "WINUXCMD_HOME".to_string(),
            installation_root.to_string_lossy().into_owned(),
        );
        self.mark_exported("WINUXCMD_HOME");
    }

    /// Configure an explicit external Bash-compatible shell for text-script
    /// fallbacks. Rubash does not probe sh or bash on Windows by default;
    /// host layers must opt in deliberately when they want that compatibility.
    pub fn set_compatible_shell_path(&mut self, path: impl AsRef<std::path::Path>) {
        self.shell_state.env_vars.insert(
            crate::executor::path::COMPATIBLE_SHELL_PATH_ENV.to_string(),
            path.as_ref().to_string_lossy().into_owned(),
        );
    }

    pub fn clear_compatible_shell_path(&mut self) {
        self.shell_state
            .env_vars
            .remove(crate::executor::path::COMPATIBLE_SHELL_PATH_ENV);
    }

    /// Resolve a shell-visible path using the executor's current namespace.
    pub fn resolve_shell_path(&self, path: &str) -> std::path::PathBuf {
        Self::resolve_shell_path_from_env(path, &self.shell_state.env_vars)
    }

    /// Display-domain form of a script identity path ($0 / BASH_SOURCE's
    /// bottom frame). GNU shell.c:1572-1601 open_shell_script binds
    /// dollar_vars[0] to the script name exactly as the caller spelled it;
    /// rubash's native launch cannot see that spelling (an MSYS-style
    /// caller's `/d/...` argv arrives converted as `D:/...`), so map a
    /// drive-form name back into the domain PWD displays in
    /// (shell_pwd_display_path) — $0, BASH_SOURCE and $PWD must compose in
    /// ONE path domain or dirname/parameter-chops build mixed-domain paths
    /// (rubash#224: bats-core's `${BATS_TEST_FILENAME##*/}` on a `D:/`
    /// BASH_SOURCE produced `1-D:\...src`).
    pub fn script_identity_display_path(&self, path: &str) -> String {
        crate::executor::path::shell_pwd_display_path(path)
    }

    /// Resolve a shell-visible path using an executor environment snapshot.
    ///
    /// Host layers use this when they have an environment map but do not own
    /// the executor instance, such as process-plugin working-directory setup.
    pub fn resolve_shell_path_from_env<S: BuildHasher>(
        path: &str,
        env_vars: &std::collections::HashMap<String, String, S>,
    ) -> std::path::PathBuf {
        crate::executor::path::resolve_shell_path_from_env(path, env_vars)
    }

    /// Resolve one shell PATH entry into native directories for a Windows
    /// child. Logical command directories resolve to their real backing
    /// directory below the configured shell root.
    pub fn resolve_shell_path_process_entries_from_env<S: BuildHasher>(
        path: &str,
        env_vars: &std::collections::HashMap<String, String, S>,
    ) -> Vec<std::path::PathBuf> {
        crate::executor::path::shell_path_process_entries(path, env_vars)
    }

    pub fn set_host_external_command_handler<F>(&mut self, handler: F)
    where
        F: FnMut(&[String], &HashMap<String, String>) -> Option<HostExternalCommandOutput>
            + 'static,
    {
        let handler = std::cell::RefCell::new(handler);
        self.set_host_external_command_handler_with_cwd(move |argv, env, _, _| {
            handler.borrow_mut()(argv, env)
        });
    }

    pub(crate) fn set_host_external_command_handler_with_cwd<F>(&mut self, handler: F)
    where
        F: Fn(
                &[String],
                &HashMap<String, String>,
                &std::path::Path,
                Option<&[u8]>,
            ) -> Option<HostExternalCommandOutput>
            + 'static,
    {
        self.host_external_command_handler =
            Some(HostExternalCommandHandler(std::rc::Rc::new(handler)));
    }

    #[cfg(windows)]
    pub fn set_elevation_handler<F>(&mut self, handler: F)
    where
        F: FnMut(ElevationRequest) -> Result<ElevationOutput, String> + 'static,
    {
        self.elevation_handler = Some(ElevationHandler(Box::new(handler)));
    }

    #[cfg(windows)]
    pub fn clear_elevation_handler(&mut self) {
        self.elevation_handler = None;
    }

    /// Attach the session history list used by scripts that enable history.
    pub fn set_session_history(
        &mut self,
        session: Option<std::rc::Rc<std::cell::RefCell<crate::history::SessionHistory>>>,
    ) {
        self.shell_state.session_history = session;
    }

    /// Returns a clone of the session history handle, if any.
    pub fn get_session_history(
        &self,
    ) -> Option<std::rc::Rc<std::cell::RefCell<crate::history::SessionHistory>>> {
        self.shell_state.session_history.clone()
    }

    /// Returns the session history list, creating and installing an
    /// empty one on demand when the shell has none. This is the history
    /// builtin's creation rule (builtins/history.def): the list exists
    /// for history's consumers even in shells that never installed one
    /// (the non-interactive stdin driver), but an installed host
    /// provider IS the history list, so an auto-created empty session
    /// must not shadow it — with a provider and no session this
    /// returns None (rubash#1668).
    pub fn ensure_session_history(
        &mut self,
    ) -> Option<std::rc::Rc<std::cell::RefCell<crate::history::SessionHistory>>> {
        if self.shell_state.session_history.is_none() && !self.has_history_provider() {
            let session = std::rc::Rc::new(std::cell::RefCell::new(
                crate::history::SessionHistory::new(),
            ));
            self.set_session_history(Some(session));
        }
        self.get_session_history()
    }

    /// Run `body` with user trap delivery (DEBUG/RETURN/ERR) suspended.
    ///
    /// GNU has no notion of host housekeeping commands: when an embedding
    /// host runs internal commands through `execute_ast` — startup or
    /// shutdown hook probes, rc cleanup such as `unset HISTFILE`, plugin
    /// existence checks — those commands must not fire the script's
    /// traps. Without this boundary, commands a host issues after the
    /// script reached EOF emit extra DEBUG/RETURN trap lines that GNU
    /// Bash never produces (engine sinking list S2: the one-line
    /// dbg-support/dbg-support2 product-layer diffs).
    pub fn with_traps_suspended<R>(&mut self, body: impl FnOnce(&mut Self) -> R) -> R {
        self.host_internal_depth
            .set(self.host_internal_depth.get() + 1);
        let result = body(self);
        self.host_internal_depth
            .set(self.host_internal_depth.get().saturating_sub(1));
        result
    }

    pub(crate) fn push_bash_source(&mut self, source: String) {
        let source = if self
            .shell_state
            .env_vars
            .get("__RUBASH_TOP_LEVEL_NAME")
            .is_some_and(|name| name.rsplit(['/', '\\']).next() == Some("bashdb-generated"))
        {
            if !source.starts_with('/') {
                std::fs::canonicalize(self.resolve_shell_path(&source))
                    .ok()
                    .map(|path| Self::debugger_source_path(&path))
                    .unwrap_or(source.clone())
            } else {
                source.clone()
            }
        } else if crate::builtins::shopt::option_enabled(
            &self.shell_state.env_vars,
            "bash_source_fullpath",
        ) {
            // GNU variables.c:5719-5736 push_source: with
            // bash_source_fullpath set, the pushed BASH_SOURCE entry is
            // sh_realpath(filename) — canonicalized, symlinks and `..`
            // resolved — falling back to the filename as given when
            // realpath fails (audit B4-F01). sh_realpath resolves
            // against the shell's current directory; rubash's `cd`
            // maintains that as the logical PWD without chdir'ing the
            // process, so a relative name is joined onto PWD before
            // canonicalizing (canonicalize then also makes it
            // physical, like getcwd-based realpath).
            // The candidate handed to canonicalize must be a NATIVE
            // path: the as-given name and $PWD are shell-domain
            // spellings (`sub/s.sh`, `/c/...`), which native
            // canonicalize cannot open on Windows, so this branch
            // silently fell back to the name as given there
            // (niubash#955 census; audit B4-F01 on Windows).
            // anchored_file_operand is the G-02 resolution the file
            // builtins share: translate the spelling, then anchor a
            // relative result at the session cwd (the post-`cd`
            // directory, not the process cwd). The result is rendered
            // through shell_pwd_display_path -- the one display exit
            // every PWD producer shares -- so the pushed entry
            // composes with $PWD in a single path domain.
            let path =
                crate::executor::path::anchored_file_operand(&source, &self.shell_state.env_vars);
            std::fs::canonicalize(path)
                .ok()
                .map(|path| crate::executor::path::shell_pwd_display_path(&path.to_string_lossy()))
                .unwrap_or(source)
        } else {
            source
        };
        self.shell_state.bash_source_stack.insert(0, source);
        // rubash#3534: while BASH_SOURCE is severed at import, the frame
        // push records on the stack only - materializing the stack over
        // the imported scalar cell would undo the import preservation
        // (GNU keeps the imported scalar through source push/pop).
        if !is_marked_var(
            &self.shell_state.env_vars,
            crate::executor::UNSET_DYNAMIC_VARS,
            "BASH_SOURCE",
        ) {
            let values = self.shell_state.bash_source_stack.clone();
            store_indexed_array_state(&mut self.shell_state, "BASH_SOURCE", values);
        }
    }

    fn debugger_source_path(path: &std::path::Path) -> String {
        let display = path.to_string_lossy().replace('\\', "/");
        let display = display.strip_prefix("//?/").unwrap_or(&display);
        if let Some((drive, rest)) = display.split_once(":") {
            if drive.len() == 1 && !rest.is_empty() {
                return format!("/{}{}", drive.to_lowercase(), rest);
            }
        }
        display.to_string()
    }

    pub(crate) fn pop_bash_source(&mut self) {
        if !self.shell_state.bash_source_stack.is_empty() {
            self.shell_state.bash_source_stack.remove(0);
        }
        // rubash#3534: exit pair of the push_bash_source gate above -
        // while severed at import, the pop also records on the stack
        // only and never materializes over the imported scalar cell.
        if !is_marked_var(
            &self.shell_state.env_vars,
            crate::executor::UNSET_DYNAMIC_VARS,
            "BASH_SOURCE",
        ) {
            let values = self.shell_state.bash_source_stack.clone();
            store_indexed_array_state(&mut self.shell_state, "BASH_SOURCE", values);
        }
    }

    /// Pushes the synthetic "source" call frame for a `source`/`.` of a
    /// file: GNU executes a sourced file with FUNCNAME[0]="source" and
    /// BASH_LINENO[0]=the source command's line (dbg-support.tests: the
    /// DEBUG trap inside dbg-support.sub reports FUNCNAME[1]="source", and
    /// dbg-support.sub's stack trace shows a "source" frame between
    /// sourced_fn and the sourcing function).
    pub(crate) fn push_source_call_frame(&mut self, call_line: String) {
        self.shell_state
            .function_name_stack
            .insert(0, "source".to_string());
        self.shell_state.bash_lineno_stack.insert(0, call_line);
        let values = self.shell_state.bash_lineno_stack.clone();
        store_indexed_array_state(&mut self.shell_state, "BASH_LINENO", values);
    }

    pub(crate) fn pop_source_call_frame(&mut self) {
        if self
            .shell_state
            .function_name_stack
            .first()
            .map(String::as_str)
            == Some("source")
        {
            self.shell_state.function_name_stack.remove(0);
        }
        if !self.shell_state.bash_lineno_stack.is_empty() {
            self.shell_state.bash_lineno_stack.remove(0);
        }
        let values = self.shell_state.bash_lineno_stack.clone();
        store_indexed_array_state(&mut self.shell_state, "BASH_LINENO", values);
    }

    /// Returns whether a shell function is currently defined in this executor.
    pub fn has_function(&self, name: &str) -> bool {
        self.function_name_for_command_word(name).is_some()
    }

    /// Invokes a defined shell function directly, bypassing builtin and PATH lookup.
    ///
    /// Returns the function body's final shell status. If the function is not
    /// defined, returns `ExecuteError::FunctionNotFound`.
    pub fn call_function<I, S>(&mut self, name: &str, args: I) -> Result<i32, ExecuteError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        self.call_function_with_env(name, args, std::iter::empty::<(&str, &str)>())
    }

    /// Invokes a shell function with temporary environment variables.
    ///
    /// Each provided temporary variable is restored to its previous value after
    /// the call, while unrelated function side effects remain in the executor.
    pub fn call_function_with_env<I, S, E, K, V>(
        &mut self,
        name: &str,
        args: I,
        temporary_env: E,
    ) -> Result<i32, ExecuteError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
        E: IntoIterator<Item = (K, V)>,
        K: AsRef<str>,
        V: AsRef<str>,
    {
        let args = args
            .into_iter()
            .map(|arg| arg.as_ref().to_string())
            .collect::<Vec<_>>();
        let temporary_env = temporary_env
            .into_iter()
            .map(|(name, value)| (name.as_ref().to_string(), value.as_ref().to_string()))
            .collect::<Vec<_>>();
        self.call_function_owned(name, &args, &temporary_env)
    }

    fn call_function_owned(
        &mut self,
        name: &str,
        args: &[String],
        temporary_env: &[(String, String)],
    ) -> Result<i32, ExecuteError> {
        if EXECUTION_LOCK_DEPTH.with(|depth| depth.get() > 0) {
            // rubash#4205: same attribution as execute_ast's nested arm.
            let _session_env_guard = push_session_env(&self.session_env);
            return self.call_function_inner(name, args, temporary_env);
        }

        // G-01: no whole-call lock hold anymore (see execute_ast).
        // G-02: the pre-call cwd restore now targets the session cwd field
        // (formerly the process cwd). The $PWD variable is deliberately
        // NOT restored, preserving the pre-G-02 observable shape.
        let original_cwd = self.shell_state.cwd.clone();
        EXECUTION_LOCK_DEPTH.with(|depth| depth.set(1));
        // G-03 / rubash#4205: attribute this call's session-env writes
        // (and its free-function readers) to this executor's view.
        let _session_env_guard = push_session_env(&self.session_env);
        let result = self.call_function_inner(name, args, temporary_env);
        EXECUTION_LOCK_DEPTH.with(|depth| depth.set(0));
        self.shell_state.cwd = original_cwd;
        result
    }

    fn call_function_inner(
        &mut self,
        name: &str,
        args: &[String],
        temporary_env: &[(String, String)],
    ) -> Result<i32, ExecuteError> {
        let Some(function_name) = self.function_name_for_command_word(name) else {
            return Err(ExecuteError::FunctionNotFound(name.to_string()));
        };
        let saved_env = temporary_env
            .iter()
            .map(|(name, _)| (name.clone(), self.shell_state.env_vars.get(name).cloned()))
            .collect::<Vec<_>>();
        for (name, value) in temporary_env {
            self.set_env(name, value);
        }

        let call_cmd = CommandNode::new();
        let result = self.execute_function(&function_name, args, &call_cmd);
        let status = self.exit_code;

        for (name, value) in saved_env.into_iter().rev() {
            match value {
                Some(value) => self.set_env(&name, &value),
                None => self.remove_env(&name),
            }
        }

        result.map(|_| status)
    }

    pub fn set_shell_option(&mut self, name: &str, enabled: bool) {
        crate::builtins::set::set_shell_option(&mut self.shell_state.env_vars, name, enabled);
        // The startup/API funnel for the flag is also where the
        // job_control variable follows it: shell.c:647 seeds
        // set_job_control(interactive_shell), shell.c:1858 seeds it
        // from a `-m` invocation, and initialize_job_control's
        // terminal failure drops it again (jobs.c:4845-4869 — the
        // main.rs normalization that turns the option back off).
        // Runtime `set` writes take the builtin dispatch instead and
        // never pass through here (rubash#2487).
        if name == "monitor" {
            self.shell_state.job_control.set(enabled);
        }
        // The set_edit_mode bridge (builtins/set.def:427), same as
        // the runtime `set` builtin's: flipping the editing-mode
        // option ON is an rl_variable_bind("editing-mode", ...), so
        // the bind registry's current keymap follows a startup/API
        // flip too (rubash#2386).
        if enabled && (name == "vi" || name == "emacs") {
            self.bind_registry()
                .borrow_mut()
                .set_readline_variable("editing-mode", name);
        }
        // Startup-facing entry (CLI --posix/-o, invocation apply, sh
        // argv0): GNU initialize_bashopts (shopt.def) snapshots $BASHOPTS
        // AFTER startup option processing, so a startup posix flip lands
        // in the snapshot. The runtime `set` builtin uses the free
        // function directly and must NOT re-snapshot (rubash#1055:
        // posix_initialize bypasses set_bashopts at runtime).
        if name == "posix" {
            let bashopts = crate::builtins::shopt::bashopts_value(&self.shell_state.env_vars);
            self.shell_state
                .env_vars
                .insert("BASHOPTS".to_string(), bashopts);
        }
    }

    /// GNU shell.c:1587-1601 (open_shell_script): a script filename that is
    /// not found as given and carries no path separator is searched in
    /// $PATH (find_path_file, findcmd.c:258) before the shell gives up.
    pub fn find_script_on_path(&self, name: &str) -> Option<std::path::PathBuf> {
        crate::executor::path::find_user_command(name, &self.shell_state.env_vars)
    }

    /// rubash#2317: the recorded name for the find_script_on_path search —
    /// the as-written `<elem>/<name>` join of the winning PATH element
    /// (findcmd.c:623 via sh_makepath), which is what GNU's
    /// open_shell_script records via push_source after replacing filename
    /// with the find (shell.c:1595-1597, shell.c:1640). The anchored path
    /// find_script_on_path returns stays the open/spawn form.
    pub fn find_script_recorded_name(&self, name: &str) -> Option<String> {
        crate::executor::path::find_user_command_as_written(name, &self.shell_state.env_vars)
    }

    pub fn is_shell_option(&self, name: &str) -> bool {
        crate::builtins::set::is_shell_option(name)
    }

    /// The current on/off state of a `set -o` option (the state twin
    /// of [`Executor::set_shell_option`]): startup-mode decisions
    /// (shell.c run_startup_files' posixly_correct test) read the
    /// mode the invocation layer armed through this face.
    pub fn shell_option_enabled(&self, name: &str) -> bool {
        // rubash#3232: served from the VarTable's generation-tagged
        // option bitmap instead of a fresh map probe per call.
        self.shell_state.env_vars.shell_option_enabled(name)
    }

    pub fn set_shopt_option(&mut self, name: &str, enabled: bool) -> bool {
        if !crate::builtins::shopt::is_supported_option(name) {
            return false;
        }
        let _ = crate::builtins::shopt::set_option(&mut self.shell_state.env_vars, name, enabled);
        self.sync_shopt_rebound_var();
        true
    }

    /// Mark this executor as a login shell (GNU `LOGIN_SHELL`): records
    /// the `__RUBASH_LOGIN_SHELL` carrier the startup/profile/logout
    /// paths read, and reports the `login_shell` shopt as on (`shopt -q
    /// login_shell`). Every login marking (flag, argv[0] `-` mark, lib
    /// API) funnels through here so the shopt can never drift from the
    /// carrier.
    pub fn mark_login_shell(&mut self) {
        self.set_env("__RUBASH_LOGIN_SHELL", "1");
        self.set_shopt_option("login_shell", true);
    }

    /// rubash#2130: the session's invocation shape as typed state
    /// (shell.c:540-549 `interactive_shell`, shell.c:497-503
    /// `login_shell` — process-local facts in GNU, never
    /// environment). Engine decisions read these; the
    /// `__RUBASH_INTERACTIVE` / `__RUBASH_LOGIN_SHELL` env-table
    /// entries are the write-through projection (see
    /// `shell::ShellState` on the fields).
    pub fn invocation_interactive(&self) -> bool {
        self.shell_state.invocation_interactive
    }

    /// The login half of [`Executor::invocation_interactive`].
    pub fn invocation_login(&self) -> bool {
        self.shell_state.invocation_login
    }

    /// rubash#4211: whether this executor is the process-root owner
    /// whose process image a process-level operation may act on.
    /// Fork-copy executors (command substitution and the other
    /// in-process fork models) share a process that must survive
    /// them. Ownership is necessary but not sufficient: the hosting
    /// binary must also have opted in with
    /// `builtins::exec::enable_process_replacement` before any
    /// execve/signal-death operation may end the process.
    #[cfg(unix)]
    pub(crate) fn owns_process_image(&self) -> bool {
        self.owns_process_image
    }

    /// Declare the invocation shape directly (the funnel
    /// `SessionBuilder::invocation_shape` applies at build time):
    /// writes the typed state AND its projection carriers in one
    /// step, so the pair cannot split. `mark_login_shell` remains
    /// the login funnel for callers that also need the shopt sync;
    /// this one is the shape-only form.
    pub fn set_invocation_shape(&mut self, interactive: bool, login: bool) {
        if interactive {
            self.set_env("__RUBASH_INTERACTIVE", "1");
            // GNU's `set -o emacs` view is get_edit_mode (set.def:448-452:
            // `no_line_editing == 0 && rl_editing_mode == 1`). Only
            // init_noninteractive sets no_line_editing (shell.c:1854);
            // an interactive shell keeps readline's emacs default, so
            // the flag reads ON interactively and OFF under `bash -c`
            // (probed on WSL GNU bash 5.3: `bash -i -c 'set -o | grep
            // emacs'` → on, `bash -c ...` → off). Applied at the shape
            // funnel, which runs before command-line options and startup
            // files, so an explicit `-o vi` / `+o emacs` still wins
            // afterwards (the shared setter keeps the vi/emacs mutual
            // exclusion, set.def:421-446 set_edit_mode).
            crate::builtins::set::set_shell_option(&mut self.shell_state.env_vars, "emacs", true);
        } else {
            self.remove_env("__RUBASH_INTERACTIVE");
        }
        if login {
            self.set_env("__RUBASH_LOGIN_SHELL", "1");
        } else {
            self.remove_env("__RUBASH_LOGIN_SHELL");
        }
    }

    /// Re-derive the typed invocation state from the env table's
    /// projection carriers (whole-table swaps — `restore_shell_env`
    /// — replace the carriers without passing the funnels).
    pub(in crate::executor) fn sync_invocation_state_from_table(&mut self) {
        self.shell_state.invocation_interactive = self
            .shell_state
            .env_vars
            .get("__RUBASH_INTERACTIVE")
            .map(String::as_str)
            == Some("1");
        // rubash#2961: a whole-table restore re-seeds the invocation
        // shape, so forced_interactive re-seeds with it (any
        // change_flag state the old table carried is gone with the
        // table, exactly like the invocation bit itself).
        self.shell_state.forced_interactive = self.shell_state.invocation_interactive;
        self.shell_state.invocation_login = self
            .shell_state
            .env_vars
            .get("__RUBASH_LOGIN_SHELL")
            .map(String::as_str)
            == Some("1");
    }

    pub fn aliases_snapshot(&self) -> HashMap<String, String> {
        self.shell_state
            .aliases
            .iter()
            .map(|(name, alias)| (name.clone(), alias.value.clone()))
            .collect()
    }

    pub fn functions_snapshot(&self) -> Vec<String> {
        let mut names = self
            .shell_state
            .functions
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        names.sort();
        names
    }

    pub fn env_vars_snapshot(&self) -> HashMap<String, String> {
        // Materialize marker strings so snapshots keep the historical
        // shape (child-env bootstrapping reads them); the live table
        // itself stays write-behind (#916). The live table is Fx-hashed
        // (#3232); the snapshot keeps the std map type, so convert.
        let mut snapshot: HashMap<String, String> = self
            .shell_state
            .env_vars
            .values_map()
            .iter()
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        for key in crate::shell::var_table::ATTR_KEYS {
            match self.shell_state.env_vars.rendered_attr_list(key) {
                Some(rendered) => {
                    snapshot.insert(key.to_string(), rendered);
                }
                None => {
                    snapshot.remove(key);
                }
            }
        }
        snapshot
    }

    /// G-02: the session's current working directory (physical form).
    /// cd/pushd/popd move this field only; the process cwd is never a
    /// session-semantics source.
    pub fn session_cwd(&self) -> &std::path::Path {
        &self.shell_state.cwd
    }

    /// GNU `pathexp.c:442 shell_glob_filename` for one pattern: pathname
    /// expansion against the session cwd, honoring noglob / nullglob /
    /// failglob / nocaseglob / dotglob / globskipdots / extglob / globstar
    /// and `GLOBIGNORE`, with the match list in the shell's sort order.
    /// A word that is not a pattern, an unmatched pattern, and a
    /// failglob failure all yield an empty list — the readline completion
    /// callers (`bashline.c:4039 glob_complete_word`) treat `GLOB_FAILED`
    /// exactly that way.
    pub fn glob_filename(&self, pattern: &str) -> Vec<String> {
        match crate::executor::glob::pathname_expand_word(
            pattern,
            &self.shell_state.env_vars,
            &self.shell_state.cwd,
            &self.open_fds(),
        ) {
            crate::executor::glob::PathnameExpansion::Matches(matches) => matches,
            crate::executor::glob::PathnameExpansion::NoMatch
            | crate::executor::glob::PathnameExpansion::Fail(_) => Vec::new(),
        }
    }

    /// The caller-fed forms the synthetic-link face resolves through
    /// (rubash#1900, niubash#758): the session cwd's spellings for
    /// /proc/self/cwd and the payload root's spellings for
    /// /proc/<pid>/root. The root's native form is the one mapping
    /// that defines the namespace — `shell_path_to_windows("/")` —
    /// so the link target and the path mapper can never disagree
    /// about where `/` lives.
    pub(crate) fn proc_link_forms(
        &self,
    ) -> (crate::proc_vfs::ProcSelfCwd, crate::proc_vfs::ProcSelfRoot) {
        let cwd = crate::proc_vfs::self_cwd_forms(self.session_cwd());
        let root_native = crate::executor::path::shell_path_to_windows(
            "/",
            self.shell_state.env_vars.values_map(),
        );
        let root = crate::proc_vfs::self_root_forms(&root_native);
        (cwd, root)
    }

    pub fn env_vars(&self) -> &rustc_hash::FxHashMap<String, String> {
        self.shell_state.env_vars.values_map()
    }

    /// Test/diagnostic visibility into the typed indexed-array dirty flag
    /// (`VarTable::array_cells_dirty`): true after an unsynced mirror write
    /// (arithmetic element stores) until the executor re-syncs the
    /// structured cell. Integration tests (`tests/executor_tests.rs`)
    /// cannot reach the `pub(crate)` shell state, so this accessor exposes
    /// the bit.
    pub fn array_cells_dirty(&self) -> bool {
        self.shell_state.env_vars.array_cells_dirty()
    }

    /// Re-sync one array's structured cell from its mirror and clear the
    /// dirty flag (same two steps the executor sync points in
    /// `temporary_assignments.rs` / `compound_exec.rs` perform, scoped to
    /// `name`). Test/diagnostic support for the dirty-flag unit tests.
    pub fn sync_array_cells_from_mirror(&mut self, name: &str) {
        if let Some(storage) = self.shell_state.env_vars.get(name).cloned() {
            crate::executor::arrays::sync_typed_indexed_storage(
                &mut self.shell_state.variables,
                name,
                &storage,
            );
        }
        self.shell_state.env_vars.clear_array_cells_dirty();
    }

    /// GNU execute_cmd.c:5080 — the source builtin holds sourcenest for its
    /// whole execution (sourced body plus the evalfile.c:395 RETURN trap
    /// action). The depth feeds the trap bare-exit context check
    /// (rubash#524).
    pub(crate) fn push_source_nest(&mut self) {
        self.source_nest_depth += 1;
    }

    pub(crate) fn pop_source_nest(&mut self) {
        self.source_nest_depth -= 1;
    }

    /// The full variable table (values + structured attributes) for
    /// in-crate consumers that query attributes.
    pub(crate) fn env_vars_table(&self) -> &crate::shell::var_table::VarTable {
        &self.shell_state.env_vars
    }

    pub(crate) fn positional_params(&self) -> Vec<String> {
        self.shell_state.positional_window_cloned()
    }

    pub fn set_positional_params(&mut self, positional_params: Vec<String>) {
        self.shell_state.positional_params = positional_params;
        self.shell_state.positional_offset = 0;
    }
    /// `$#` over the live window.
    pub(crate) fn positional_len(&self) -> usize {
        self.shell_state.positional_len()
    }

    pub fn inherit_process_stdin(&mut self) {
        self.shell_state
            .env_vars
            .insert(INHERIT_PROCESS_STDIN.to_string(), "1".to_string());
    }

    /// Fetch the next command-source line when fd 0 has been retargeted.
    ///
    /// GNU input.c (bash_input) reads commands through fd 0, so a permanent
    /// `exec 0<file` redirection (redir.c do_redirections under
    /// REDIR_PERSIST via builtins/exec.def) moves the script reader onto the
    /// new input — redir1.sub:4-6 relies on the next commands coming from
    /// the redirected file. Returns `None` while fd 0 still designates the
    /// process's real stdin (caller reads it byte-wise), `Some(n)` for a
    /// buffered fd-0 line, and `Some(0)` at EOF or on a closed/unreadable
    /// fd 0.
    pub fn script_fd0_line(&mut self, output: &mut String) -> Option<usize> {
        match self.fd_table.read_endpoint(0) {
            Some(FdReadEndpoint::InheritedProcessStdin) => None,
            Some(FdReadEndpoint::Text(_))
            | Some(FdReadEndpoint::ProcessSubstitution(_))
            | Some(FdReadEndpoint::File(_))
            | Some(FdReadEndpoint::CoprocStdout { .. }) => {
                let line = self
                    .fd_table
                    .take_buffered_input_line(0)
                    .unwrap_or_default();
                if line.is_empty() {
                    return Some(0);
                }
                output.push_str(&bytes_to_shell_text(&line));
                Some(line.len())
            }
            // Closed or otherwise unreadable fd 0 means end of input for the
            // command reader (`exec 0<&-` retires the stream).
            _ => Some(0),
        }
    }
}

impl Default for Executor {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for Executor {
    fn drop(&mut self) {
        crate::locale::restore_synced_thread_locale(self.saved_thread_locale.take());
        // startup21: the process-exit executor's process dies with this
        // drop, so its marker removal is skipped entirely: deliver()'s
        // dead-pid path (kill.rs deliver_rubash_signal -> process_exists
        // -> unregister_signal_mailbox) self-heals stale markers on the
        // next kill attempt at a recycled pid, and the registration
        // thread opportunistically prunes dead-pid markers. The two
        // remove_file calls (~0.4ms of failing/succeeding deletes under
        // real-time scanning) only buy directory hygiene, which those
        // paths already provide. Embedded/child executors keep the full
        // unregister.
        if self.owns_signal_mailbox && !self.is_process_exit_executor {
            // Wait for the async registration thread first — unregistering
            // before the marker write completes would leak the marker
            // (write lands after the remove).
            crate::signals::join_signal_mailbox_registration();
            crate::signals::unregister_signal_mailbox(std::process::id());
        }

        // rubash#2179: outstanding output-procsub feeds complete here,
        // BEFORE the process-exit skip below: unlike the environment,
        // a feed's payload is observable outside this process — it
        // belongs to a consumer child that outlives the shell. The
        // process-exit executor is exactly the one whose feeds race
        // `std::process::exit`, so the drain is not skipped for it.
        self.drain_procsub_feeds();

        // startup21: the process-exit executor's process dies with this
        // drop — nothing can observe its process state afterward — so the
        // restores below are skipped there.
        if self.is_process_exit_executor {
            // The process is about to end: leave the large tables to the
            // kernel instead of freeing them entry by entry.
            std::mem::forget(std::mem::take(&mut self.shell_state.env_vars));
            // A second handle to a shared table: dropping the executor's own
            // then only lowers the count.
            std::mem::forget(self.shell_state.variables.clone());
            std::mem::forget(self.shell_state.functions.clone());
            std::mem::forget(self.shell_state.function_def_infos.clone());
            std::mem::forget(self.shell_state.function_definition_locations.clone());
            return;
        }
        // rubash#2084: a root executor that held a signal-policy share
        // releases it here: the last root of the era restores the
        // host's pre-session kernel dispositions. The process umask
        // returns to this executor's birth value when the process
        // still carries this session's own setting — a later writer
        // (host or sibling session) is never overridden (the G-03
        // conditional discipline). rubash#4205: the environment needs
        // no restore at all — this session's writes only ever reached
        // its own session_env view, never the process block.
        if self.owns_session_process_state {
            crate::signals::session_dispositions_release();
            if let (Some(birth), Some(set)) = (self.birth_process_umask, self.session_set_umask) {
                if set != birth && crate::builtins::umask::snapshot_process_umask() == Some(set) {
                    #[cfg(unix)]
                    // SAFETY: restoring a mode mask this process read
                    // at this executor's birth.
                    unsafe {
                        libc::umask(birth as libc::mode_t);
                    }
                }
            }
        }
    }
}
