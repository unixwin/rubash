//! Session completion (§6.2) and shell path resolution methods.

use super::*;

impl Session {
    // ----------------------------------------------------------
    // Completion (§6.2)
    // ----------------------------------------------------------

    /// Candidates for `line` with the cursor at byte `cursor`:
    /// the engine's programmable completion, with the injected
    /// [`CompletionProvider`]'s candidates merged after (a text
    /// the engine already produced is not duplicated).
    pub fn complete(&mut self, line: &str, cursor: usize) -> Vec<Candidate> {
        self.complete_detailed(line, cursor).candidates
    }

    /// [`Session::complete`] with the attempt's insertion/display
    /// policy (rubash#2573): the governing compspec's `-o` policy
    /// options (nospace / noquote / filenames / fullquote / nosort,
    /// including `compopt` mutations the completion function made)
    /// reach the host as a [`CompletionPolicy`] — the
    /// pcomp_set_readline_variables faces — instead of being dropped
    /// at the engine boundary. Provider candidates merge exactly as
    /// in `complete`; the policy describes the ENGINE's attempt (the
    /// provider has no compspec), so a host applying it to provider
    /// candidates too is making its own choice.
    /// Each candidate carries the engine-side kind its generator
    /// knew (niubash#863 GAP-11): dedup-by-text keeps the
    /// ENGINE's candidate — and its mark — over a provider's
    /// same-text one, and a provider candidate keeps whatever
    /// kind the provider set (the engine never re-marks it).
    pub fn complete_detailed(&mut self, line: &str, cursor: usize) -> CompletionOutcome {
        let (mut candidates, policy) = self.executor.complete_line_detailed(line, cursor);
        if let Some(provider) = self.completion_provider.as_mut() {
            for candidate in provider.candidates(line, cursor) {
                if !candidates.iter().any(|known| known.text == candidate.text) {
                    candidates.push(candidate);
                }
            }
        }
        CompletionOutcome { candidates, policy }
    }

    /// Whether a compspec is registered for `command`.
    ///
    /// For positions the command name cannot name — the `-E` empty
    /// line (no command) and the `-I` initial word (the command
    /// being completed) — see [`Session::has_compspec_at`], which
    /// asks the engine about the position itself.
    pub fn has_compspec(&self, command: &str) -> bool {
        self.executor.has_compspec(command)
    }

    /// Whether the special compspec of one class is registered —
    /// the selective form of [`Session::has_compspec`]
    /// (rubash#2738): the name form ORs the command's own
    /// registration and all three special slots (`-D` / `-E` /
    /// `-I`) together, so a host routing gate cannot open for
    /// exactly the class that governs a position. This answers for
    /// a single slot ([`SpecialCompspecKind`]), a pure registration
    /// query like the name form; whether a spec governs a concrete
    /// `(line, cursor)` is [`Session::has_compspec_at`]'s answer.
    pub fn has_special_compspec(&self, kind: SpecialCompspecKind) -> bool {
        self.executor.has_special_compspec(kind)
    }

    /// Whether a compspec governs completion at `(line, cursor)` —
    /// the position-aware form of [`Session::has_compspec`]
    /// (rubash#2856, B5-11): the engine answers with the same split
    /// the generation path uses (`split_for_completion` +
    /// `resolve_compspec`), so the host's routing gate and the
    /// engine's candidates cannot disagree. True exactly when a
    /// compspec resolves for the position — the `-E`/`-D` empty-line
    /// arm, the `-I` initial-word arm, or the command's own spec
    /// (else `-D`) on an argument word. With `progcomp` off no
    /// compspec governs, matching the generation path.
    pub fn has_compspec_at(&self, line: &str, cursor: usize) -> bool {
        self.executor.has_compspec_at(line, cursor)
    }

    /// The number of background jobs the host prompt segment reports
    /// (rubash#2859, GAP queue): table entries with `background == true`
    /// and state in {Running, Stopped} after the `cleanup_dead_jobs`
    /// liveness pass — exactly the set bare `jobs` lists (GNU
    /// builtins/jobs.def:83 `list_all_jobs`, jobs.c:2254-2257). A
    /// ^Z-stopped foreground job counts (the stop path flips it to
    /// `background = true`); process-substitution children are not
    /// table entries and never count; a completed job never counts.
    /// `&mut self` because the read runs the cleanup pass, mirroring
    /// the listing path. `JobCandidate` stays engine-internal (Q-D).
    pub fn background_job_count(&mut self) -> usize {
        self.executor.background_job_count()
    }

    /// Open one completion attempt as an explicit object
    /// (unixwin/niubash#863 GAP-7): the contract replacement
    /// for the host's thread-local shell lend. The host opens
    /// a guard per attempt from the `&mut Session` it holds,
    /// drives the attempt's execution faces through the guard,
    /// and reads live state through the guard's [`Session`]
    /// lend for the attempt's duration. Nested attempts are
    /// repeated calls on the same guard; a second guard
    /// cannot exist while this one lives, so the aliasing
    /// hazard the thread-local's reentrancy flag papered over
    /// is a compile error instead of a dark face at runtime.
    pub fn begin_completion_attempt(&mut self) -> CompletionAttempt<'_> {
        CompletionAttempt::new(self)
    }

    /// Open one session finish as an explicit object
    /// (unixwin/niubash#863 GAP-8): the contract replacement
    /// for the host's hand-composed finish funnels and its
    /// tier-C trap-step seam reads. The host opens a guard per
    /// finish from the `&mut Session` it holds, with the
    /// route's pending status as a value (the value
    /// [`Session::close`] used to make the host inject through
    /// [`Session::set_last_status`] first), and drives the
    /// finish's coarse steps through the guard — the EXIT trap
    /// step, the post-trap cwd read, the stream-end duties
    /// with the history step gated per route — interleaving
    /// its own duties between them. The session is NOT
    /// consumed: routes that cannot consume it (the
    /// interactive REPL, whose session lives in a shared cell)
    /// finish through the same guard the consuming
    /// [`Session::close`] / [`Session::close_with_report`] are
    /// re-based on. Steps are once-only and the guard reports
    /// the finish boundary as values on its outcome.
    pub fn begin_finish(&mut self, status: i32) -> Finish<'_> {
        Finish::new(crate::script_driver::FinishPass::new(
            &mut self.executor,
            status,
            self.interactive,
        ))
    }

    /// GNU `pathexp.c:442 shell_glob_filename` over one pattern, for the
    /// readline glob-completion entry point (`bashline.c:4053`
    /// `glob_complete_word` → `bash_glob_completion_internal`). The
    /// executor's pathname expansion supplies the matches, so every glob
    /// option and `GLOBIGNORE` behaves exactly as it does for a command
    /// word. No match (including `failglob`) is an empty list.
    pub fn glob_filename(&self, pattern: &str) -> Vec<String> {
        self.executor.glob_filename(pattern)
    }

    /// One capture of everything a completer reads
    /// (unixwin/niubash#863 GAP-4): the session cwd, the whole
    /// variable table in the executor snapshot's own rendering
    /// — attribute pseudo-entries included — with a content
    /// fingerprint, the function names, and the open fd
    /// numbers, as a [`CompletionView`].
    ///
    /// This is the tier-A form of the reads hosts used to make
    /// through the tier-C executor seam (`env_vars_snapshot` /
    /// `functions_snapshot` / `open_fds` / `session_cwd`) and
    /// then mirror into a snapshot struct of their own,
    /// re-synchronized after every line. A pure read through
    /// `&self`: the view is captured from the executor's own
    /// snapshot functions and taking it mutates nothing.
    pub fn completion_view(&self) -> CompletionView {
        CompletionView::capture(&self.executor)
    }

    // ----------------------------------------------------------
    // Path resolution (§5.2; niubash#863 GAP-5)
    // ----------------------------------------------------------

    /// Resolve a shell-visible path in this session's
    /// namespace (niubash#863 GAP-5): the tier-A form of the
    /// read hosts used to make through the tier-C seam
    /// (`executor().resolve_shell_path(...)`) — the
    /// completer's `/tmp` answer, the GAP-4 view's deliberate
    /// omission, is this face's first consumer. A pure read
    /// through `&self`: the resolution is the executor's own,
    /// fed the session's environment, and the ruled path
    /// contract does not move (bare `/` is the payload root;
    /// the drive spellings are as the engine resolves them).
    pub fn resolve_shell_path(&self, path: &str) -> PathBuf {
        self.executor.resolve_shell_path(path)
    }

    /// Resolve a shell-visible path against an explicit
    /// environment map (niubash#863 GAP-5): the associated
    /// form, for host layers that hold an environment
    /// snapshot but do not own the session (process-plugin
    /// working-directory setup is the recorded case). The
    /// same-source twin of
    /// `Executor::resolve_shell_path_from_env`: both
    /// delegate to the one resolver in `executor::path`, so
    /// the contract and the tier-C form cannot disagree
    /// about a spelling.
    pub fn resolve_shell_path_from_env<S: BuildHasher>(
        path: &str,
        env_vars: &HashMap<String, String, S>,
    ) -> PathBuf {
        Executor::resolve_shell_path_from_env(path, env_vars)
    }

    /// Resolve one shell PATH entry into the native
    /// directories a child process should receive
    /// (niubash#863 GAP-5): the associated form of
    /// `Executor::resolve_shell_path_process_entries_from_env`,
    /// delegating to the same `executor::path` function —
    /// logical command directories resolve to their real
    /// backing directory below the configured shell root.
    pub fn resolve_shell_path_process_entries_from_env<S: BuildHasher>(
        path: &str,
        env_vars: &HashMap<String, String, S>,
    ) -> Vec<PathBuf> {
        Executor::resolve_shell_path_process_entries_from_env(path, env_vars)
    }

    /// The display-domain form of a path (niubash#863
    /// GAP-5): the spelling `$PWD`, script identities and
    /// dirname compositions share, as one owned String. The
    /// tier-A form of the module function hosts used to call
    /// directly at `rubash::executor::shell_pwd_display_path`;
    /// a pure function of the spelling, no session state.
    pub fn shell_pwd_display_path(path: &str) -> String {
        crate::executor::shell_pwd_display_path(path)
    }

    /// The `$PATH` search for a script operand (rubash#4249
    /// Phase 1): the contract face of the script-operand PATH
    /// lookup (shell.c:1587-1601 open_shell_script) — `name` is
    /// searched as given first, and slash-less misses fall back
    /// to the session's `$PATH` entries. `None` when nothing
    /// executable is found; the caller renders GNU's own
    /// diagnostic.
    pub fn find_script_on_path(&self, name: &str) -> Option<PathBuf> {
        self.executor.find_script_on_path(name)
    }
}
