//! Public line-completion and compspec query entrypoints on `Executor`.

use super::super::Executor;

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
}
