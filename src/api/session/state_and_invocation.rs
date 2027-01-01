//! Session state views (§5.3), invocation shape, and history accessors.

use super::*;

impl Session {
    // ----------------------------------------------------------
    // State views (§5.3)
    // ----------------------------------------------------------

    /// All of the §5.3 state views over this session.
    pub fn views(&mut self) -> StateViews<'_> {
        self.executor.state_views()
    }

    /// The variables view: get / set / export / unset /
    /// attributes, with array access through typed cells.
    pub fn variables(&mut self) -> VariablesView<'_> {
        self.executor.variables_view()
    }

    /// The options view: `set -o` and `shopt` options by name,
    /// plus the flag-only shell options (`restricted`), with
    /// validity checked and reported.
    pub fn options(&mut self) -> OptionsView<'_> {
        self.executor.options_view()
    }

    /// What children will inherit: the exported scalar
    /// variables with their values, sorted by name.
    pub fn environment(&self) -> Vec<(String, String)> {
        self.executor.view_environment()
    }

    /// The whole variable table, not just the exported subset
    /// (niubash#863 GAP-6): every variable with its value, plus
    /// the attribute pseudo-entries the executor's snapshot
    /// materializes, presented sorted by name. The `&self`
    /// form of the full-table read hosts used to make through
    /// the tier-C seam (`executor().env_vars_snapshot()`).
    /// The prompt mirror uses this view. PATH synchronization
    /// resolves entries against the live session. One source with
    /// [`CompletionView`]'s `env` component — the shared
    /// rendering in `completion_view::full_env_sorted` over
    /// the executor's own snapshot — so this face, the
    /// completion capture and the snapshot itself can never
    /// disagree about the table.
    pub fn environment_full(&self) -> Vec<(String, String)> {
        full_env_sorted(&self.executor)
    }

    /// The stored value of one variable (niubash#863 GAP-6):
    /// the `&self` form of the raw table read hosts made
    /// through the tier-C seam (`executor().get_env(name)`),
    /// for the `&self` host methods (prompt, title and mode
    /// probes) that cannot take the `&mut` variables view.
    /// This is the table's stored string, deliberately NOT
    /// the `$name` expansion read: dynamic getters, nameref
    /// resolution and the typed-cell layer are
    /// [`VariablesView::resolved_value`]'s semantics, and the
    /// two reads differ exactly there (the GAP-6 consumer
    /// pins record both readings per shape).
    pub fn variable_value(&self, name: &str) -> Option<String> {
        self.executor.get_env(name).map(str::to_string)
    }

    /// The session's current working directory.
    /// The invocation shape this session was built with
    /// (rubash#2130), as declared through
    /// [`SessionBuilder::invocation_shape`] /
    /// [`SessionBuilder::login_shell`] /
    /// [`SessionBuilder::interactive`].
    pub fn invocation_shape(&self) -> InvocationShape {
        self.shape
    }

    /// The invocation shape as currently APPLIED to this session
    /// (niubash#863 GAP-12): the executor's typed invocation
    /// state — interactive/login as applied, including
    /// `enter_interactive` and mark corrections — read back as
    /// a value. This is the live read;
    /// [`Session::invocation_shape`] is the build-time
    /// declaration, and the two can disagree: a post-build apply
    /// (or a mark correction) moves the live facts without
    /// touching the declared record. The read consults the typed
    /// state only, never the exported `__RUBASH_*` carriers
    /// (rubash#2129: a respawned child must not adopt a parent's
    /// login shape from an inherited carrier). `respawn` is the
    /// construction fact carried from the declared shape — it is
    /// not an applied fact and never changes post-build.
    pub fn applied_invocation_shape(&self) -> InvocationShape {
        InvocationShape {
            interactive: self.executor.invocation_interactive(),
            login: self.executor.invocation_login(),
            respawn: self.shape.respawn,
        }
    }

    /// The retained invocation's explicit shopt flag for `name`,
    /// if any (niubash#863 GAP-12 follow-up, rubash#2848): the
    /// last `-O`/`+O` entry for that flag in the invocation
    /// applied through
    /// [`Session::apply_invocation_before_startup`], or `None`
    /// when the invocation said nothing about it — and `None`
    /// also when no invocation was applied. The host needs the
    /// explicit-vs-silent distinction the shape read cannot
    /// carry: `enter_interactive` arms `expand_aliases` for an
    /// interactive session unless the invocation explicitly
    /// turned it off (`+O expand_aliases -i` must win over the
    /// interactive default — GNU: silent + `-i` leaves it on,
    /// `+O expand_aliases -i` turns it off, `-O expand_aliases
    /// -i` turns it on). Last entry wins, matching the argv walk
    /// (shell.c:931-958); the option store cannot carry
    /// explicit-vs-silent in one bit, so the retained invocation
    /// is the only place this fact lives.
    pub fn applied_invocation_shopt_flag(&self, name: &str) -> Option<bool> {
        self.applied_invocation.as_ref().and_then(|invocation| {
            invocation
                .shopt_flags
                .iter()
                .rev()
                .find(|(candidate, _)| candidate == name)
                .map(|(_, enabled)| *enabled)
        })
    }

    /// Apply a parsed [`ShellInvocation`] to this live session,
    /// before startup files run (niubash#863 GAP-12): the tier-A
    /// form of the host's `apply_invocation_before_startup` —
    /// the apply face GAP-7 deferred, paired here with its read
    /// face [`Session::applied_invocation_shape`]. The body is
    /// `ShellInvocation::apply_to_executor_before_startup` plus
    /// the hop the host used to write by hand: when the
    /// invocation is interactive, the typed interactive flag is
    /// armed through `set_invocation_shape` — the apply body
    /// itself arms `expand_aliases` for interactive and
    /// `mark_login_shell` for login, but never the typed
    /// interactive flag, so without this step the applied shape
    /// would lie. Apply is the single writer
    /// of the applied shape.
    ///
    /// The invocation is retained by the Session, so
    /// [`Session::finish_invocation_startup`] can run the second
    /// phase without the host holding a clone (the host's
    /// `startup_invocation` field deletes once the host adopts
    /// the retained-invocation reads — `applied_invocation_shape`
    /// plus `applied_invocation_shopt_flag` (rubash#2848) — not
    /// by this face alone). A failed apply retains nothing: the
    /// session is left as the partial apply left it, and finish
    /// is a no-op until a successful apply.
    pub fn apply_invocation_before_startup(
        &mut self,
        invocation: &ShellInvocation,
    ) -> Result<(), String> {
        invocation.apply_to_executor_before_startup(&mut self.executor)?;
        if invocation.interactive {
            self.executor.set_invocation_shape(true, invocation.login);
        }
        self.applied_invocation = Some(invocation.clone());
        Ok(())
    }

    /// Activate the retained invocation's restrictions after
    /// startup files have run (niubash#863 GAP-12): the second
    /// phase of [`Session::apply_invocation_before_startup`].
    /// Restrictions must not be live while startup files source
    /// (GNU shell.c:679-744), so this call belongs after the
    /// host's startup chain. A no-op when no invocation was
    /// applied (nothing retained to activate), and idempotent:
    /// a second call re-applies the same restriction.
    pub fn finish_invocation_startup(&mut self) {
        if let Some(invocation) = &self.applied_invocation {
            invocation.finish_startup(&mut self.executor);
        }
    }

    /// Remove a name from the session's environment table with
    /// restore-grade semantics (niubash#863 GAP-12): a pure lift
    /// of `Executor::remove_env`. The env-table entry is removed,
    /// the typed invocation flags are cleared when the name is a
    /// shape carrier (`__RUBASH_INTERACTIVE` /
    /// `__RUBASH_LOGIN_SHELL`), the removal is journaled so the
    /// session's Drop restores the birth value, and the typed
    /// shell-variable cell is left as-is. This is NOT the
    /// `unset` builtin's leaf ([`VariablesView::unset`]): that
    /// leaf refuses readonly names, drops the typed cell, and
    /// neither clears shape flags nor journals — the side-by-side
    /// differential is pinned in the GAP-12 consumer pins.
    pub fn remove_env(&mut self, name: &str) {
        self.executor.remove_env(name);
    }

    /// Mark this session a login shell through the login funnel
    /// (niubash#863 GAP-12): a pure lift of
    /// `Executor::mark_login_shell` — the carrier and the
    /// `login_shell` shopt are written together, so they can
    /// never split. The companion of the apply face for routes
    /// whose parse never reaches a `ShellInvocation` (the legacy
    /// `-c -l` route): the route classification itself stays
    /// host knowledge; this face only does the marking.
    pub fn mark_login_shell(&mut self) {
        self.executor.mark_login_shell();
    }

    pub fn cwd(&self) -> &Path {
        self.executor.session_cwd()
    }

    /// Move the session's working directory through the `cd`
    /// machinery; false when the move failed, with the session
    /// left where it was.
    pub fn set_cwd(&mut self, path: &Path) -> bool {
        self.executor.state_views().set_cwd(path)
    }

    /// The session's positional parameters (`$@` as a list).
    pub fn positional(&self) -> Vec<String> {
        self.executor.positional_params()
    }

    /// Replace the positional parameters. Hosts pass RAW data:
    /// the engine entry-encodes each value into the storage domain
    /// at this boundary (rubash#3105), so callers must not
    /// pre-encode. (The shell's own `set --` path hands the shared
    /// setter cooked words and does not pass through here.)
    pub fn set_positional(&mut self, args: Vec<String>) {
        self.executor.set_positional_params(
            args.iter()
                .map(|value| crate::executor::substitution_metadata::entry_encode_value_text(value))
                .collect(),
        );
    }

    /// Alias snapshot: (name, value) pairs, sorted by name.
    pub fn aliases(&self) -> Vec<(String, String)> {
        let mut aliases: Vec<(String, String)> =
            self.executor.aliases_snapshot().into_iter().collect();
        aliases.sort();
        aliases
    }

    /// Function names currently defined, sorted.
    pub fn functions(&self) -> Vec<String> {
        self.executor.functions_snapshot()
    }

    /// Whether a shell function is currently defined, by name
    /// (unixwin/niubash#863 GAP-4b): the `&self` form of the
    /// probe hosts used to make through the tier-C seam
    /// (`executor().has_function(name)`), the only other
    /// contract form being `StateViews::has_function` behind
    /// `views()`'s `&mut self`. Same source either way: the
    /// executor's own function-table lookup.
    pub fn has_function(&self, name: &str) -> bool {
        self.executor.has_function(name)
    }

    /// `$?`, named plainly.
    pub fn last_status(&self) -> i32 {
        self.executor.last_exit_code()
    }

    /// Set `$?`.
    pub fn set_last_status(&mut self, status: i32) {
        self.executor.set_last_exit_code(status);
    }

    // ----------------------------------------------------------
    // Session history (the list, distinct from the provider)
    // ----------------------------------------------------------

    /// The session history list's entries, oldest first, when
    /// a list is installed.
    pub fn history_entries(&self) -> Option<Vec<String>> {
        self.executor
            .get_session_history()
            .map(|history| history.borrow().entries.clone())
    }

    /// Install the host's [`HistoryProvider`] after build
    /// (niubash#863 GAP-10): the tier-A form of the executor
    /// setter the interactive single-stream discipline used
    /// to reach through the tier-C seam. The provider becomes
    /// the session's history list — the history builtin and
    /// history expansion read it in preference to the
    /// engine's own list (the provider precedence in
    /// `execute_history`).
    ///
    /// The face mirrors the setter exactly: replace-always
    /// and unguarded — installing a second provider replaces
    /// the first, and command-substitution executors cloned
    /// before the call keep the handle they cloned with.
    /// Install-once discipline (a host installs at most once,
    /// at interactive entry, so script routes of the same
    /// construction stay provider-free) is the host's guard
    /// to keep, not a rule of this face. The build-time
    /// spelling is [`SessionBuilder::history_provider`].
    pub fn set_history_provider(&mut self, provider: SharedHistoryProvider) {
        self.executor.set_history_provider(provider);
    }

    /// Install a session history list holding `entries`
    /// (oldest first), replacing any list the session has.
    pub fn set_history_entries(&mut self, entries: Vec<String>) {
        let mut history = SessionHistory::new();
        history.timestamps = vec![String::new(); entries.len()];
        history.entries = entries;
        self.executor
            .set_session_history(Some(Rc::new(RefCell::new(history))));
    }
}
