use super::*;
use crate::shell::var_table::VarTable;
use std::hash::BuildHasher;

mod diag_prefixes;
mod parse_diagnostics;
mod pipestatus;

/// Stamp a line-number env key without allocating when the value is
/// unchanged. Byte-identical inserts are idempotent, so the equality gate
/// is behavior-neutral; it exists because a loop body re-stamps the same
/// line once per command (GNU's line_number is a C int — execute_cmd.c
/// SET_LINE_NUMBER — and costs nothing to re-assign).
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

/// What `stamp_current_file` has to do for the composed frame file.
enum FileStampTarget {
    /// Both storages already hold it (or already hold nothing).
    Current,
    /// Write this file name, or remove the carrier for `None`.
    Write(Option<String>),
}

fn render_usize(buffer: &mut [u8; 20], line: usize) -> &str {
    let mut value = line;
    let mut position = buffer.len();
    loop {
        position -= 1;
        buffer[position] = b'0' + (value % 10) as u8;
        value /= 10;
        if value == 0 {
            break;
        }
    }
    std::str::from_utf8(&buffer[position..]).unwrap_or("0")
}

fn stamp_env_usize(env_vars: &mut VarTable, key: &str, line: usize) -> bool {
    let mut buffer = [0u8; 20];
    let rendered = render_usize(&mut buffer, line);
    // Reuse the stored key's allocation: `insert(key.to_string(), ...)`
    // rebuilt the key String on every stamp (two stamps per command in the
    // reader loop), and the map already owns that key. `get_mut` hashes the
    // same way, so the only observable difference is the skipped alloc.
    if let Some(slot) = env_vars.get_mut(key) {
        if slot.as_str() == rendered {
            return false;
        }
        slot.clear();
        slot.push_str(rendered);
        true
    } else {
        env_vars.insert(key.to_string(), rendered.to_string());
        true
    }
}

/// RAII guard for one completion-attempt window depth level
/// (niubash#863 GAP-7): arming increments the depth, dropping
/// decrements it, so nested attempts compose instead of the
/// inner return closing the outer attempt's `compopt` window.
///
/// The guard holds a raw pointer, not a `&mut u32`: the arm
/// site still needs `&mut self` for the dynamic resolution
/// below, so a borrow would conflict (E0499). Safety: the
/// pointer is taken from a `&mut self` that outlives the call,
/// the executor cannot move while borrowed, and the guard
/// never escapes the call that armed it — the pointer is
/// dereferenced only in `Drop`, which runs before the borrow
/// ends.
struct CompletionWindowGuard {
    depth: *mut u32,
}

impl CompletionWindowGuard {
    fn arm(depth: *mut u32) -> Self {
        // SAFETY: `depth` points at the executor's window
        // counter for the duration of the arming call (see the
        // struct doc); the field is live and unaliased here.
        unsafe {
            *depth += 1;
        }
        Self { depth }
    }
}

impl Drop for CompletionWindowGuard {
    fn drop(&mut self) {
        // SAFETY: same as `arm` — the executor is still
        // borrowed by the arming call, so the counter is live.
        unsafe {
            *self.depth = (*self.depth).saturating_sub(1);
        }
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
                self.expand_embedded_parameters_mut_prompt(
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

    pub fn set_history_provider(&mut self, provider: crate::history::SharedHistoryProvider) {
        self.history_provider = Some(provider);
    }

    /// Whether a host HistoryProvider owns the interactive history list.
    /// builtins/history.def reads the shell's ONE list; an installed
    /// provider IS that list (job_builtins execute_history's provider
    /// precedence encodes it), so grouped-reader scratch sessions must key
    /// their install on this and never shadow it (unixwin/niubash#508).
    pub(crate) fn has_history_provider(&self) -> bool {
        self.history_provider.is_some()
    }

    /// Snapshot of the host-installed history provider's list (oldest to
    /// newest), for interactive history expansion. `None` when no provider
    /// is installed — the engine's session history is the list then.
    pub(crate) fn history_provider_snapshot(&mut self) -> Option<Vec<String>> {
        let provider = self.history_provider.as_ref()?.clone();
        let entries = provider.borrow_mut().entries().unwrap_or_default();
        Some(entries)
    }

    /// Reconcile the dispatch-time stamp ledger with the provider list's
    /// current length (niubash#646). GNU stamps an entry at its add
    /// (readline/history.c hist_inittime, history.c:322-333); the engine
    /// observed adds fill the ledger tail with the observation-time stamp
    /// and removals truncate it. Position-level corrections for mid-list
    /// surgery are done at the mutating site (`history -d`), which mirrors
    /// the exact index operations onto the ledger before calling this.
    pub(crate) fn sync_provider_stamp_ledger(&mut self) {
        let Some(provider) = self.history_provider.as_ref().cloned() else {
            return;
        };
        let len = match provider.borrow_mut().entries() {
            Ok(entries) => entries.len(),
            Err(_) => return,
        };
        let mut ledger = self.provider_stamp_ledger.borrow_mut();
        ledger.truncate(len);
        while ledger.len() < len {
            ledger.push(crate::history::SessionHistory::now_stamp());
        }
    }

    /// The effective per-entry stamps for the provider list (niubash#646).
    /// `None` when no provider is installed. The host's own stamp channel
    /// (`HistoryProvider::entry_timestamps`, niubash#622) wins when it is
    /// aligned with the list and carries at least one stamp; otherwise the
    /// engine's dispatch-time ledger stands in (synced first), so a host
    /// predating the channel still gets GNU's interactive shape: every
    /// listed entry carries a stamp (the unloaded-file entry takes its
    /// read time, histfile.c add_history → hist_inittime — a listed
    /// entry never renders the stamp-less `??` in a stamping shell).
    pub(crate) fn provider_history_stamps(&mut self) -> Option<Vec<String>> {
        let provider = self.history_provider.as_ref()?.clone();
        {
            let mut provider = provider.borrow_mut();
            let entries = provider.entries().unwrap_or_default();
            let host = provider.entry_timestamps();
            if host.len() == entries.len() && host.iter().any(|stamp| !stamp.is_empty()) {
                return Some(host);
            }
        }
        self.sync_provider_stamp_ledger();
        Some(self.provider_stamp_ledger.borrow().clone())
    }

    /// Rewrite the provider's most recent entry while it is still the raw
    /// line the host's editor recorded before execution — the interactive
    /// pre_process_line counterpart of bashhist.c maybe_add_history:
    /// `Some(text)` records the expansion in the raw line's place (GNU
    /// records the expanded line), `None` removes it (a failed expansion
    /// records nothing). No-op when no provider is installed or the last
    /// entry is no longer `raw`.
    pub(crate) fn history_provider_replace_last(&mut self, raw: &str, replacement: Option<String>) {
        let Some(provider) = self.history_provider.as_ref().cloned() else {
            return;
        };
        let Ok(mut entries) = provider.borrow_mut().entries() else {
            return;
        };
        if entries.last().map(String::as_str) != Some(raw) {
            return;
        }
        match replacement {
            Some(text) => {
                let last = entries.len() - 1;
                entries[last] = text;
            }
            None => {
                entries.pop();
            }
        }
        let _ = provider.borrow_mut().replace(entries);
        // Count-preserving rewrite keeps the stamp; the None arm dropped an
        // entry — the ledger tail goes with it.
        self.sync_provider_stamp_ledger();
    }

    /// Remove the provider's most recent entry unconditionally (the
    /// interactive recording veto — see
    /// script_driver::interactive_history_veto_recording). No-op when the
    /// list is empty or no provider is installed.
    pub(crate) fn history_provider_drop_last(&mut self) {
        let Some(provider) = self.history_provider.as_ref().cloned() else {
            return;
        };
        let Ok(mut entries) = provider.borrow_mut().entries() else {
            return;
        };
        entries.pop();
        let _ = provider.borrow_mut().replace(entries);
        // The vetoed entry's stamp goes with it (GNU: a line recorded only
        // outside remember_on_history never reaches add_history, so it
        // never got a stamp to drop).
        self.sync_provider_stamp_ledger();
    }

    /// Host completion hook. Given the in-progress command `line` and the
    /// `cursor` position, return completion candidates for the word under the
    /// cursor, honoring the compspec registered for the command (if any) and
    /// falling back to command completion (first word) or file completion.
    ///
    /// Candidate generation reuses the same GNU programmable-completion engine
    /// as the `compgen` builtin (see
    /// `crate::builtins::complete::complete_line_candidates`). The host (niubash)
    /// wires this into its reedline completer so the completion *engine* lives in
    /// rubash while the *UI* stays in the host — the same split as
    /// `HistoryProvider` keeps storage on the host.
    ///
    /// Dynamic compspec actions `-C` (external command) and `-F` (shell function
    /// filling `COMPREPLY`) are resolved by the executor before candidate
    /// generation (`completion_dynamic_for_line` runs the governing
    /// compspec's hook with the live COMP_* context bound) and merged by
    /// `complete_line_candidates_with_dynamic` (niubash#520).
    pub fn complete_line(&mut self, line: &str, cursor: usize) -> Vec<String> {
        // Text projection of the detailed attempt (niubash#863
        // GAP-11): kind rides `complete_line_detailed` only.
        self.complete_line_detailed(line, cursor)
            .0
            .into_iter()
            .map(|candidate| candidate.text)
            .collect()
    }

    /// [`Executor::complete_line`] plus the attempt's insertion/display
    /// policy (rubash#2573): how the governing compspec's `-o` policy
    /// options (nospace / noquote / filenames / fullquote / nosort,
    /// compopt mutations included) say the host editor should treat
    /// these candidates — pcomplete.c:1458-1477
    /// pcomp_set_readline_variables. With no governing compspec the
    /// policy is the default (quote filenames, sort, append).
    /// The candidates carry the engine-side kind their generator
    /// knew (niubash#863 GAP-11); the plain [`Executor::complete_line`]
    /// face projects them to text.
    pub fn complete_line_detailed(
        &mut self,
        line: &str,
        cursor: usize,
    ) -> (
        Vec<crate::api::capabilities::Candidate>,
        crate::api::capabilities::CompletionPolicy,
    ) {
        let function_names: Vec<String> = self.shell_state.functions.keys().cloned().collect();
        // Job completion names are the command's first word only
        // (rubash#1052; same rule as the compgen path in job_builtins).
        // The process state rides along so the running/stopped action
        // arms can filter (rubash#2584).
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
        // rl_complete_internal sets RL_STATE_COMPLETING for the whole
        // attempt (readline/complete.c complete_internal) and clears it on
        // the way out; the bare `compopt` form is admissible only inside
        // that window (complete.def:865). Host completion is this port's
        // equivalent of the readline completion attempt, so arm the
        // window across the whole call — the dynamic resolution below
        // RUNS the completion function — including the nested `compgen`
        // runs it makes (a command-line `compgen` outside a live
        // completion never passes through here and keeps the window
        // shut, matching RL_STATE_COMPLETING's scope). The window is
        // a depth, not a bit: an inner attempt returning must not
        // close the window for an outer attempt still in flight
        // (niubash#863 GAP-7), and the RAII guard restores the
        // depth even if the attempt unwinds.
        let _completion_window =
            CompletionWindowGuard::arm(&mut self.shell_state.line_completion_depth as *mut u32);
        // rubash#2576: bashline.c:1681 — with progcomp off the dynamic
        // (-F/-C) hooks never run; the static pipeline falls back to
        // command/file completion.
        let dynamic =
            if crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "progcomp") {
                self.completion_dynamic_for_line(line, cursor)
            } else {
                None
            };
        // rubash#2575: snapshot the bind registry's readline variables
        // for the candidate filter (the registry is the only store
        // `bind 'set ...'` writes; the pipeline could not see it
        // before).
        let rl_settings = crate::builtins::complete::ReadlineCompletionSettings::from_bind_registry(
            &self.shell_state.bind_registry.borrow(),
        );

        crate::builtins::complete::complete_line_candidates_with_dynamic_detailed(
            line,
            cursor,
            &self.shell_state.completion_specs,
            &self.shell_state.env_vars,
            &self.shell_state.aliases,
            &function_names,
            &job_names,
            dynamic,
            &rl_settings,
        )
    }

    /// The canonical list of shell builtin command names (mirrors
    /// `BUILTIN_NAMES`). Host completion uses this instead of hardcoding the
    /// list, so the two never drift apart when builtins are added or removed.
    pub fn builtin_command_names() -> &'static [&'static str] {
        crate::executor::builtin_names::builtin_names()
    }

    /// Whether a compspec is registered for `command` (via the `complete`
    /// builtin). Hosts use this as a cheap gate before calling
    /// [`Executor::complete_line`], so they only pay for GNU-engine candidate
    /// generation when a compspec actually applies. The `-D` default and
    /// `-E` empty-line compspecs govern lines whose command has no own
    /// registration (niubash#520), so their presence also opens the gate.
    pub fn has_compspec(&self, command: &str) -> bool {
        // -I counts: it governs the command word itself, so the host
        // gate must open when only an initial-word spec is registered
        // (rubash#2571).
        self.shell_state.completion_specs.get(command).is_some()
            || self.shell_state.completion_specs.get("-D").is_some()
            || self.shell_state.completion_specs.get("-E").is_some()
            || self.shell_state.completion_specs.get("-I").is_some()
    }

    /// Whether the special compspec of one class is registered
    /// (rubash#2738): the selective form of
    /// [`Executor::has_compspec`], which ORs the command's own
    /// registration and all three special slots together. A host
    /// gate for the positions the command name cannot name — the
    /// `-E` empty line and the `-I` initial word — needs to open
    /// for exactly the governing class without also paying for the
    /// others, so this answers for a single slot: `-D`
    /// ([`SpecialCompspecKind::Default`]), `-E`
    /// ([`SpecialCompspecKind::Empty`]) or `-I`
    /// ([`SpecialCompspecKind::Initial`]). Like the name form this
    /// is a pure registration query; whether a spec *governs* a
    /// concrete position is [`Executor::has_compspec_at`]'s answer.
    pub fn has_special_compspec(&self, kind: crate::api::SpecialCompspecKind) -> bool {
        let key = match kind {
            crate::api::SpecialCompspecKind::Default => "-D",
            crate::api::SpecialCompspecKind::Empty => "-E",
            crate::api::SpecialCompspecKind::Initial => "-I",
        };
        self.shell_state.completion_specs.get(key).is_some()
    }

    /// Whether a compspec governs completion at `(line, cursor)` — the
    /// position-aware form of [`Executor::has_compspec`] (rubash#2856,
    /// B5-11). The host's routing gate for [`Executor::complete_line`]
    /// cannot be answered from a command name: the `-E` empty line has
    /// no command and the `-I` initial word IS the command being
    /// completed, so the gate must ask the engine about the position
    /// itself. Answered with the same split the generation path uses
    /// (`split_for_completion` + `resolve_compspec`), so the gate and
    /// the candidates cannot disagree — true exactly when
    /// `resolve_compspec` resolves a spec for the position. With
    /// `progcomp` off no compspec governs (bashline.c:1681), matching
    /// the generation path.
    pub fn has_compspec_at(&self, line: &str, cursor: usize) -> bool {
        if !crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "progcomp") {
            return false;
        }
        let split = crate::builtins::complete::split_for_completion(
            line,
            cursor,
            &crate::builtins::complete::comp_wordbreaks(&self.shell_state.env_vars),
        );
        crate::builtins::complete::resolve_compspec(
            &self.shell_state.completion_specs,
            &split.words,
            split.cur_idx,
            &self.shell_state.aliases,
            crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "progcomp_alias"),
        )
        .is_some()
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
        self.host_external_command_handler = Some(HostExternalCommandHandler(Box::new(handler)));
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

    pub(in crate::executor) fn restore_shell_env(
        &mut self,
        saved_env: crate::shell::var_table::VarTable,
    ) {
        // rubash#4205: the resync targets THIS executor's session view,
        // whichever lineage the thread names (a no-op push inside its
        // own runs).
        let _session_env_guard = push_session_env(&self.session_env);
        let old_names: Vec<String> = self.shell_state.env_vars.keys().cloned().collect();
        for name in old_names {
            if !saved_env.contains_key(&name) {
                // G-03: record the removal as this lineage's write.
                remove_session_env(&name);
            }
        }

        for (name, value) in &saved_env {
            // rubash#237 perf: every map mutation that reaches the session
            // view went through set_session_env/sync (they update both
            // stores), so a variable whose current map value already
            // equals the saved value never changed in the view either —
            // skip the write. A flat-subshell exit used to rewrite the
            // whole environ (dozens of locked libc setenv calls) per
            // pipeline stage, hundreds of thousands of times across
            // ifs-posix.
            if self.shell_state.env_vars.get(name) == Some(value) {
                continue;
            }
            if is_valid_process_env(name, value) {
                set_session_env(name, value);
            } else {
                remove_session_env(name);
            }
        }

        self.shell_state.env_vars = saved_env;
        // rubash#2130: the swap replaced the projection carriers
        // wholesale — re-derive the typed invocation state from the
        // restored table so the pair cannot split across a restore.
        self.sync_invocation_state_from_table();
    }

    /// GNU execute_cmd.c:1576 execute_in_subshell: a `( )` subshell's parent
    /// state is the pre-entry ShellState clone — restore it wholesale so
    /// every semantic field (aliases, functions, scopes, positional params,
    /// env-carried traps, job bookkeeping) returns to the parent value.
    /// The process env is a shared in-place resource, so it resyncs
    /// separately: restore_shell_env must run before the swap because it
    /// diffs the child's env_vars against the saved map. The cwd needs no
    /// separate resync since G-02: it is a ShellState field and rides the
    /// wholesale swap.
    /// rubash#2897: set the parent's child-process state aside for an
    /// in-place `( )` region (see SubshellProcessSave): the region
    /// starts with an empty child world — no parent handles to reap,
    /// no pending completions to apply — mirroring the fork, where
    /// the parent's children are simply not the child's. The caller
    /// clears the job table alongside (JobTable::clear_for_subshell,
    /// the delete_all_jobs(0) half of without_job_control,
    /// jobs.c:5363). `depth_outside` is the subshell_depth the region
    /// was entered from (the depth in the entry's saved state), which
    /// tags the save so restore_flat_subshell can recognize its own
    /// boundary among its other callers.
    pub(in crate::executor) fn push_subshell_process_save(&mut self, depth_outside: usize) {
        let save = super::SubshellProcessSave {
            depth: depth_outside,
            background_children: std::mem::take(&mut self.background_children),
            pending_job_completions: std::mem::take(&mut self.pending_job_completions),
            pending_coproc_retirements: std::mem::take(&mut self.pending_coproc_retirements),
            procsub_stream_children: std::mem::take(&mut self.procsub_stream_children),
        };
        self.subshell_process_saves.push(save);
    }

    pub(in crate::executor) fn restore_flat_subshell(
        &mut self,
        saved_state: crate::shell::ShellState,
    ) {
        // rubash#2897: the depth this restore returns to — an in-place
        // `( )` region's process save is tagged with exactly it.
        let saved_depth = saved_state.subshell_depth.get();
        // rubash#4442: the layer leaving at saved_depth+1 owned the
        // layer-addressed signal lane entries queued at its own depth. A
        // kill as the body's last command (or an unwind that skips the
        // remaining boundaries) leaves its delivery pending with no
        // boundary left to run it — GNU's addressed process would die (or
        // exit) in exactly that state and the action never runs. Drop the
        // exiting layer's entries so they cannot misfire at a LATER
        // sibling's boundary; entries of enclosing layers stay.
        crate::signals::mailbox::drop_layer_addressed_signals_at_depth(saved_depth + 1);
        // rubash#3387: pop the CloneBoundary baseline this boundary's
        // clone_for_child_save pushed — only when the stack top is
        // that boundary (same kind and depth). A restore whose save
        // came from a plain clone (no push) must not eat an outer
        // face's baseline.
        crate::executor::read_helpers::pop_times_baseline_if(
            crate::executor::read_helpers::TimesBaselineKind::CloneBoundary,
            saved_depth,
        );
        let process_save = if self
            .subshell_process_saves
            .last()
            .is_some_and(|save| save.depth == saved_depth)
        {
            self.subshell_process_saves.pop()
        } else {
            None
        };
        // Every caller is a fork boundary (flat `( )` regions and
        // command-substitution children): the region's descriptor copies
        // close here, so run the deferred bodies of the output process
        // substitutions the region opened before the parent's env (which
        // carries their registrations) is swapped back (rubash#1336).
        self.flush_region_owned_output_process_substitutions(&saved_state.env_vars);
        // The forked region shared fd 0: keep the position it reached.
        self.apply_comsub_stdin_writeback();
        // A region that bound a descriptor on fd 0 left the mirror where
        // it stood before the rebind: what it read until then is gone for
        // the caller too.
        let child_stdin = super::stdin_position::child_stdin_position(
            &saved_state.env_vars,
            &self.shell_state.env_vars,
        );
        self.restore_shell_env(saved_state.env_vars.clone());
        // rubash#2836 slice 4: a job stopped inside the region is a
        // PARENT-visible job — GNU's parent wait_for registers the
        // stopped subshell in the parent's table (jobs.c), while the
        // region's own background jobs die with the forked child and
        // never reach it. The wholesale restore below would wipe the
        // stopped job the region's wait parked (and with it the %n /
        // jobs / kill resolution), so carry stopped jobs across the
        // boundary with their ids, entries, and current mark. Running
        // and Completed jobs started in the region stay wiped,
        // matching the fork; command-substitution and heredoc regions
        // never hold a stopped job, so this is a no-op for them.
        let stopped_jobs: Vec<crate::jobs::table::JobEntry> = self
            .shell_state
            .job_table
            .jobs
            .values()
            .filter(|job| job.state == crate::jobs::table::ProcessState::Stopped)
            .cloned()
            .collect();
        let stopped_current = self.shell_state.job_table.current_job();
        let stopped_pids: Vec<u32> = stopped_jobs
            .iter()
            .flat_map(|job| job.pids.iter().copied())
            .collect();
        // A stopped pipeline can hold members that already exited
        // before the stop; their recorded statuses live in
        // completed_statuses, which the restore would also wipe.
        let stopped_statuses: Vec<(u32, i32)> = stopped_jobs
            .iter()
            .flat_map(|job| job.pids.iter().copied())
            .filter_map(|pid| {
                self.shell_state
                    .job_table
                    .completed_statuses
                    .get(&pid)
                    .map(|status| (pid, *status))
            })
            .collect();
        // rubash#1907: the region ran against this same PROCESS, so a
        // `umask` inside it re-masked the process itself; GNU's fork
        // discards that with the child. Re-apply the mask the save
        // point snapshotted — LAST, so the deferred procsub bodies
        // flushed above still ran in the region's context. Idempotent:
        // callers that restore the same snapshot more than once (or a
        // snapshot whose region never touched the mask) re-apply the
        // same value.
        let fork_saved_process_umask = saved_state.fork_saved_process_umask;
        // rubash#2636: the region also ran its `ulimit` sets against
        // this same PROCESS (builtins/ulimit.rs drives the real
        // setrlimit on unix); GNU's fork discards them with the
        // child. Re-apply the save point's rlimit snapshot alongside
        // the umask, at the same LAST position.
        let fork_saved_process_rlimits = saved_state.fork_saved_process_rlimits.clone();
        self.shell_state = saved_state;
        if let Some(child) = child_stdin {
            super::stdin_position::adopt_child_stdin(&mut self.shell_state.env_vars, child);
        }
        if let Some(mask) = fork_saved_process_umask {
            crate::builtins::umask::apply_process_umask(mask);
        }
        if let Some(rlimits) = &fork_saved_process_rlimits {
            crate::builtins::ulimit::apply_process_rlimits(rlimits);
        }
        // Re-seat the stopped jobs into the restored table. The id
        // allocator takes highest-occupied-id + 1, so a re-inserted id
        // can never collide with a later registration.
        for job in stopped_jobs {
            let id = job.id;
            for pid in &job.pids {
                self.shell_state.job_table.pid_to_job.insert(*pid, id);
            }
            for pid in job.processes.keys() {
                self.shell_state.job_table.pid_to_job.insert(*pid, id);
            }
            self.shell_state.job_table.jobs.insert(id, job);
        }
        for (pid, status) in stopped_statuses {
            self.shell_state
                .job_table
                .completed_statuses
                .insert(pid, status);
        }
        if let Some(id) = stopped_current {
            if self.shell_state.job_table.jobs.contains_key(&id) {
                self.shell_state.job_table.set_current_job(id);
            }
        }
        // rubash#2897: hand back the child-process state an in-place
        // `( )` region set aside at its entry. The region's own
        // leftover state dies with the region, as the forked child's
        // jobs die with it: its pending completions, retirements and
        // stream-child marks are dropped, and its child handles drop
        // too — except the handles of the stopped jobs just carried
        // into the parent's table above, whose waits resume from the
        // parent's map.
        if let Some(save) = process_save {
            let mut restored_children = save.background_children;
            for pid in &stopped_pids {
                if let Some(child) = self.background_children.remove(pid) {
                    restored_children.insert(*pid, child);
                }
            }
            self.background_children = restored_children;
            self.pending_job_completions = save.pending_job_completions;
            self.pending_coproc_retirements = save.pending_coproc_retirements;
            self.procsub_stream_children = save.procsub_stream_children;
        }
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

    /// Single writer for `__RUBASH_CURRENT_LINE` (wt34/perf2). GNU's
    /// line_number is one process-local C int (execute_cmd.c SET_LINE_NUMBER
    /// sites) written by plain assignment; the env-map encoding paid an
    /// unconditional key+value String allocation at every loop-restore site
    /// (for-arith test/update restore twice per iteration where GNU's
    /// execute_cmd.c:3236 restore is an int store; word-list for restores
    /// once per value). Every writer now funnels through this ONE
    /// equality-gated entry point — the env entry (what builtin
    /// diagnostics and child environments consume) keeps exactly one
    /// author, and a byte-identical re-stamp skips the insert
    /// (idempotence-preserving; the perf11 stamp gate extended to the
    /// restore brackets).
    pub(crate) fn set_current_line_value(&mut self, line: usize) {
        stamp_env_usize(
            &mut self.shell_state.env_vars,
            "__RUBASH_CURRENT_LINE",
            line,
        );
    }

    /// rubash#817: push a fresh read-unit generation for a nested read —
    /// a `source`d file (builtins/source/execution.rs) or an `eval` string
    /// (trap_exec.rs execute_eval_source). GNU gives each such unit its own
    /// input stream (evalfile.c:253-257 push_stream; evalstring.c
    /// parse_and_execute's pushed string), and the executor-level alias
    /// same-read guard (arithmetic_aliases.rs alias_defined_on_current_line)
    /// compares (generation, line) so a definition recorded inside the unit
    /// can never collide with the sourcer's own later physical lines.
    /// Returns the caller's generation for exit_read_unit; the ceiling never
    /// decreases, so sibling units never share a value.
    pub(crate) fn enter_read_unit(&mut self) -> usize {
        let saved = self.shell_state.read_generation;
        self.shell_state.read_generation_ceiling =
            self.shell_state.read_generation_ceiling.wrapping_add(1);
        self.shell_state.read_generation = self.shell_state.read_generation_ceiling;
        saved
    }

    /// Restore the caller's read-unit generation saved by enter_read_unit.
    /// GNU's run_unwind_frame pops the pushed stream — restoring
    /// line_number — before source_file runs the RETURN trap
    /// (evalfile.c:395), so the trap action and every later sourcer command
    /// are read by the sourcer's own unit again.
    pub(crate) fn exit_read_unit(&mut self, saved: usize) {
        self.shell_state.read_generation = saved;
    }

    /// `set_current_line` for a compiled-plan command (rubash#3232 R2).
    ///
    /// The plan admits only plain simple commands, for which the
    /// walker-order helper below always takes the own-line arm and stamps
    /// the ERR-trap tracker (`command_sets_own_line`,
    /// `command_stamps_err_trap_line`); the two line numbers are static per
    /// node and were resolved by `loop_plan::planned_line` at compile time.
    /// Every storage this stamps is compared with the value it is about to
    /// receive and left alone when equal, with no rendering allocation and
    /// no `get_mut` (which would pay `note_mirror_write` for nothing). The
    /// comparison is against the stored value, never a private cache, so a
    /// rewrite by anything else in between (loop header, walker fallback)
    /// is repaired exactly as the unconditional helper would.
    pub(in crate::executor) fn set_current_line_planned(
        &mut self,
        planned: crate::executor::loop_plan::PlannedLine,
    ) {
        let start_line = planned.start_line;
        let line = planned.line;
        let mut start_buffer = [0u8; 20];
        let start_text = render_usize(&mut start_buffer, start_line);
        if self
            .shell_state
            .env_vars
            .get("__RUBASH_CMD_START_LINE")
            .map(String::as_str)
            != Some(start_text)
        {
            stamp_env_usize(
                &mut self.shell_state.env_vars,
                "__RUBASH_CMD_START_LINE",
                start_line,
            );
        }
        if !self.error_trap_running {
            self.err_trap_line.set(Some(line));
        }
        let mut line_buffer = [0u8; 20];
        let line_text = render_usize(&mut line_buffer, line);
        if self
            .shell_state
            .env_vars
            .get("__RUBASH_CURRENT_LINE")
            .map(String::as_str)
            != Some(line_text)
        {
            self.set_current_line_value(line);
        }
        if self.line_session_env_value.borrow().as_deref() != Some(line_text) {
            self.record_session_env("__RUBASH_CURRENT_LINE", Some(line_text));
            *self.line_session_env_value.borrow_mut() = Some(line_text.to_string());
        }
        self.stamp_current_file();
    }

    pub(in crate::executor) fn set_current_line(&mut self, cmd: &CommandNode) {
        // GNU execute_cmd.c: only some command kinds stamp `line_number`
        // from their own `->line` (cm_simple :936, cm_subshell :696,
        // cm_for :3001, cm_select :3513, cm_case :3653, cm_arith :3904,
        // cm_cond :4138, cm_arith_for :3236). while/until/if/group and the
        // connection/pipeline/&/! wrappers run under the ambient line —
        // the enclosing body's frozen line or, at top level, this
        // command's own parse-end line (see CommandNode::end_line).
        let own_line = command_sets_own_line(cmd);
        let line = if own_line {
            // cm_simple stamps Simple->line, which parse.y:5851 captured at
            // the END of the command's first word — a multi-line first word
            // (assignment RHS, quoted word) stamps its last line, and that
            // is the base every command substitution inside it is numbered
            // from (rubash#201: evalstring.c:345-346 keeps the enclosing
            // command's line for the string's first canonical line).
            simple_command_first_word_end_line(cmd).or(cmd.line)
        } else {
            self.ambient_line.get().or(cmd.end_line).or(cmd.line)
        };
        // The command's START line (first token) for the comsub here-document
        // paths: GNU gathers a comsub's here-document during the outer
        // script parse (parse.y parse_comsub yyparse ->
        // gather_here_documents), so those warnings carry the physical
        // `cat <<EOF` line, not the execution-time `line_number`
        // (comsub-eof0.sub: `foo=$(cat <<EOF ... EOF)` spanning lines 2-4
        // warns "line 4: ... at line 2" — physical, unaffected by
        // Simple->line).
        let start_line = if own_line {
            cmd.line
        } else {
            self.ambient_line.get().or(cmd.end_line).or(cmd.line)
        };
        if let Some(start_line) = start_line {
            stamp_env_usize(
                &mut self.shell_state.env_vars,
                "__RUBASH_CMD_START_LINE",
                start_line,
            );
        }
        if let Some(line) = line {
            // GNU's line_number is a C int (execute_cmd.c SET_LINE_NUMBER
            // sites) — restamping it per command costs nothing. The env
            // encoding pays a HashMap insert per stamp, and every command
            // is stamped twice (the reader loop stamps, then
            // execute_command stamps again); a body command inside a loop
            // re-stamps the SAME line thousands of times. Insert only when
            // the rendered value differs from what is already stored —
            // byte-identical inserts are idempotent, so skipping them
            // changes nothing observable.
            // GNU line_number_for_err_trap (execute_cmd.c:291): a second
            // tracker fed ONLY by the leaf kinds — simple :936, subshell
            // :696, arith :3904, cond :4138 — and by the ambient pins at
            // pipeline :2895 and the misc-compound frame :1141. The ERR
            // trap action for a compound's OWN redirect failure reports
            // this stale line rather than the compound's (execute_cmd.c:
            // 854-883), so `{ :; } </bad` names the previous leaf and a
            // failing compound inside a function names the call line
            // (rubash#3553). SET_LINE_NUMBER skips the write while the
            // ERR trap itself runs (the signal_in_progress guard).
            if !self.error_trap_running {
                if crate::executor::command_text::command_stamps_err_trap_line(cmd) {
                    self.err_trap_line.set(Some(line));
                } else if crate::executor::command_text::command_stamps_err_trap_line_ambient(cmd) {
                    // The ambient pin reads `line_number` — the LAST
                    // stamped line, which for/select/case advance by raw
                    // assignment too (execute_cmd.c:3000/3513/3653).
                    // `__RUBASH_CURRENT_LINE` still holds that stamp here;
                    // this command's own lands just below.
                    let last_stamped = self
                        .shell_state
                        .env_vars
                        .get("__RUBASH_CURRENT_LINE")
                        .and_then(|value| value.parse::<usize>().ok())
                        .or(self.ambient_line.get());
                    self.err_trap_line
                        .set(last_stamped.or(cmd.line).or(Some(line)));
                }
            }
            self.set_current_line_value(line);
            // GNU's line_number is a single process-global C int
            // (execute_cmd.c:295 SET_LINE_NUMBER writes the one global;
            // there is no per-builtin copy), so EVERY reader must see the
            // same value. The env_vars map is the canonical store, and the
            // session environment view is its second storage for the
            // builtins whose execute signatures carry no env map (alias,
            // help, kill, shift, shopt, setattr read it through
            // builtins::prefix::session_carrier). rubash#4205: that second
            // storage used to be the real process environment, where a
            // sibling session on another thread stamped its own lines
            // over ours; it is now this executor's own view, written
            // directly (never via the thread's stack, which may name
            // another lineage between runs).
            // rubash#2580: the mirror write used to be gated by a
            // 15-word whitelist matched on the RAW command words, so an
            // indirectly invoked builtin (`x=shift; $x 5`, host
            // call_function dispatch) read a stale or missing mirror and
            // printed diagnostics with the wrong/absent line, while
            // `echo kill` stamped the mirror for no reason. Write BOTH
            // storages on every stamp instead (the #2564 COLUMNS
            // both-storages shape): the view write still only happens
            // when the stamped value differs from the last one WE wrote —
            // a loop body re-stamps the same line thousands of times. The
            // gate compares against the last view write, not the map
            // value: ambient-line restores write the map directly, so a
            // map-equality gate left the view stale (alias/declare
            // diagnostics reported an earlier line).
            {
                let stamped = self
                    .line_session_env_value
                    .borrow()
                    .as_deref()
                    .and_then(|value| value.parse::<usize>().ok());
                if stamped != Some(line) {
                    let rendered = line.to_string();
                    self.record_session_env("__RUBASH_CURRENT_LINE", Some(&rendered));
                    *self.line_session_env_value.borrow_mut() = Some(rendered);
                }
            }
            // The FILE half of the same frame stamp (rubash#3035):
            // wherever the line is current, the frame's file must be
            // current too — see stamp_current_file.
            self.stamp_current_file();
        }
    }

    /// rubash#3035: stamp the diagnostic frame's FILE into the
    /// `__RUBASH_CURRENT_FILE` carrier, in the same two storages and
    /// under the same equality gates as `__RUBASH_CURRENT_LINE`.
    ///
    /// GNU's diagnostic prolog name is `get_name_for_error`
    /// (error.c:90-120) = BASH_SOURCE[0]; at a function call the
    /// innermost frame's source is the function's DEFINITION file
    /// (execute_cmd.c:5310-5313 execute_function pushes the recorded
    /// `source_file`). `current_error_file_name` is that composed
    /// view — the same source `diagnostic_prolog` reads — but the
    /// builtins-layer diagnostics (the private `diagnostic_prefix`
    /// copies in test/ulimit/trap/cd/exec/...) only receive an env
    /// map or the session view, and the stored BASH_SOURCE mirror
    /// refreshes only at source-frame push/pop, never at function
    /// entry, so they cannot derive the frame file themselves. They
    /// used to pair the per-frame line with the top-level-only
    /// `__RUBASH_SCRIPT_NAME`, reporting the right line under the
    /// wrong file inside any sourced-file function.
    ///
    /// Stamping here — the per-command stamp every dispatch path
    /// already crosses — keeps the carrier equal to the composed
    /// view across function entry/exit, source, eval and trap frames
    /// with no paired push/pop bookkeeping. When the composed view
    /// names nothing, the carrier is removed and readers fall back
    /// to `__RUBASH_SCRIPT_NAME`, the pre-carrier behavior.
    fn stamp_current_file(&mut self) {
        // One composition of the frame file serves both the "nothing to
        // write" test and the write itself (rubash#3232 R2): the common
        // case, both storages already holding the composed name, returns
        // without cloning it.
        let name = match self.current_file_stamp_target() {
            FileStampTarget::Current => return,
            FileStampTarget::Write(name) => name,
        };
        match name {
            Some(name) => {
                if self
                    .shell_state
                    .env_vars
                    .get("__RUBASH_CURRENT_FILE")
                    .map(String::as_str)
                    != Some(name.as_str())
                {
                    self.shell_state
                        .env_vars
                        .insert("__RUBASH_CURRENT_FILE".to_string(), name.clone());
                }
                if self.file_session_env_value.borrow().as_deref() != Some(name.as_str()) {
                    self.record_session_env("__RUBASH_CURRENT_FILE", Some(&name));
                    *self.file_session_env_value.borrow_mut() = Some(name);
                }
            }
            None => {
                self.shell_state.env_vars.remove("__RUBASH_CURRENT_FILE");
                if self.file_session_env_value.borrow().is_some() {
                    self.record_session_env("__RUBASH_CURRENT_FILE", None);
                    *self.file_session_env_value.borrow_mut() = None;
                }
            }
        }
    }

    /// Compose the frame file once and compare it with both storages (env
    /// carrier and session view): `Current` when there is nothing to
    /// write (equal, or the composed view names nothing and both are
    /// already absent), otherwise the owned target to write.
    fn current_file_stamp_target(&self) -> FileStampTarget {
        let name = self.current_error_file().filter(|name| !name.is_empty());
        let stored = self
            .shell_state
            .env_vars
            .get("__RUBASH_CURRENT_FILE")
            .map(String::as_str);
        let session = self.file_session_env_value.borrow();
        match name {
            Some(name) if stored == Some(&*name) && session.as_deref() == Some(&*name) => {
                FileStampTarget::Current
            }
            Some(name) => FileStampTarget::Write(Some(name.into_owned())),
            None if stored.is_none() && session.is_none() => FileStampTarget::Current,
            None => FileStampTarget::Write(None),
        }
    }

    /// Runs `f` with GNU's ambient `line_number` pinned to `line` for its
    /// duration — the enclosing line-setting command's `->line` in force
    /// while its body executes (execute_cmd.c SET_LINE_NUMBER sites).
    /// Non-line-setting commands inside the body report diagnostics
    /// against this line rather than their own keyword line.
    pub(in crate::executor) fn with_ambient_line<T>(
        &mut self,
        line: Option<usize>,
        f: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let saved = self.ambient_line.replace(line);
        let result = f(self);
        self.ambient_line.set(saved);
        result
    }

    pub(in crate::executor) fn set_current_command(&mut self, cmd: &CommandNode) {
        // GNU the_printed_command_except_trap is only refreshed when no trap
        // action is running — every print site guards with
        // `signal_in_progress (DEBUG_TRAP) == 0 && running_trap == 0`
        // (execute_cmd.c:4499-4501 and the compound heads), so commands
        // executed inside a DEBUG/ERR/RETURN/signal trap action never replace
        // the trapped command's text that BASH_COMMAND exposes
        // (variables.c:1558 get_bash_command).
        if self.debug_trap_running
            || self.error_trap_running
            || self.return_trap_running
            || self.signal_trap_running
        {
            return;
        }
        // GNU set -v (verbose) echoes input lines as they are READ,
        // never at execution time (flags.c:284 echo_input_at_read =
        // verbose_flag; parse.y:2712 prints shell_input_line as the
        // reader consumes it). That echo lives at the read points —
        // script_driver::echo_verbose_input_lines, called from the
        // grouped reader's per-line consumption and from the
        // whole-string read units (rubash#2773). This preamble keeps
        // only the $BASH_COMMAND bookkeeping below; an execution-time
        // echo here rendered each command a second time (split at `;`,
        // comments dropped, compound bodies re-rendered per stage).
        // GNU the_printed_command is produced by print_command
        // (print_cmd.c), which covers every command form — a `[[ ]]`
        // node must record `[[ -n $unset ]]`, not a word-list dump
        // (`'[[' '-n' '$unset' ']]'`); pipelines record the full
        // `a | b` text. bash_command_source_text is that renderer;
        // bash_command_text only knows simple commands.
        // GNU `case` is the exception: execute_cmd.c:3655 prints only the
        // HEAD (`print_case_command_head` -> `case WORD in `), never the
        // clause list, so `$BASH_COMMAND` during the case word expansion is
        // the head. Rendering all N arms per execution here was also the
        // dominant per-arm cost of a literal-arm `case` loop.
        //
        // Literal fast render (same whitelist as the expansion fast
        // paths): an all-literal command's text is just its words joined
        // with single spaces — no renderer walk, no per-word String allocs.
        // Anything else falls through to the full renderer below, so the
        // stored text is byte-identical either way (the contract test pins
        // fast == slow on dispatch-verb and quoting shapes).
        let command = cmd
            .cached_command_text
            .get_or_init(|| render_current_command_uncached(cmd));
        // Same equality gate as the line stamps: GNU keeps
        // the_printed_command in a C global, so recording it is a pointer
        // store; inserting a byte-identical value into both env keys for
        // every repeated command in a loop is pure churn. Update in place
        // when the key already exists to reuse the String buffer.
        let needs_update = self
            .shell_state
            .env_vars
            .get("__RUBASH_LAST_COMMAND")
            .map(String::as_str)
            != Some(command);
        if needs_update {
            if let Some(slot) = self.shell_state.env_vars.get_mut("__RUBASH_LAST_COMMAND") {
                slot.clear();
                slot.push_str(command);
            } else {
                self.shell_state
                    .env_vars
                    .insert("__RUBASH_LAST_COMMAND".to_string(), command.to_string());
            }
            if let Some(slot) = self
                .shell_state
                .env_vars
                .get_mut("__RUBASH_CURRENT_COMMAND")
            {
                slot.clear();
                slot.push_str(command);
            } else {
                self.shell_state
                    .env_vars
                    .insert("__RUBASH_CURRENT_COMMAND".to_string(), command.to_string());
            }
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
