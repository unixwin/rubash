use super::*;
#[cfg(windows)]
use crate::api::capabilities::ElevationHandler;

/// The session builder (§5.1): consuming setters and a fallible
/// `build()` — startup can fail (bad cwd, bad provider) and
/// hosts deserve a `Result`, not a half-initialized executor.
#[derive(Default)]
pub struct SessionBuilder {
    environment: Vec<(String, String)>,
    working_directory: Option<PathBuf>,
    argv0: Option<String>,
    history_provider: Option<SharedHistoryProvider>,
    external_command_handler: Option<Box<dyn ExternalCommandHandler>>,
    #[cfg(windows)]
    elevation_handler: Option<Box<dyn ElevationHandler>>,
    events: Option<Box<dyn SessionEvents>>,
    diagnostic_sink: Option<Box<dyn DiagnosticSink>>,
    completion_provider: Option<Box<dyn CompletionProvider>>,
    rc_policy: Option<Box<dyn RcPolicy>>,
    rc_override: Option<String>,
    process_exit_role: bool,
    login_shell: bool,
    interactive: bool,
    /// The declared invocation shape (rubash#2130); `login_shell`
    /// / `interactive` above write its fields, and `build()`
    /// applies it to the executor after the environment seeds.
    /// `shape_declared` records whether the host used the
    /// structured face at all — undeclared keeps the legacy
    /// per-flag behavior bit for bit.
    shape: InvocationShape,
    shape_declared: bool,
    inherit_process_stdin: bool,
    shell_root: Option<PathBuf>,
    machine_shell_root: Option<PathBuf>,
    winuxcmd_path: Option<PathBuf>,
    compatible_shell_path: Option<PathBuf>,
    disabled_builtins: Vec<String>,
    /// rubash#2810: a host-supplied cooperative cancellation
    /// token. `None` builds a fresh token the host can take from
    /// [`Session::cancellation_token`] after `build()`.
    cancel_token: Option<CancelToken>,
}

impl SessionBuilder {
    /// Seed a variable (the designed form of the census's
    /// post-hoc `set_env` calls: builder initialization
    /// instead). Later seeds of the same name replace earlier
    /// ones, in order.
    pub fn env(mut self, name: impl Into<String>, value: impl Into<String>) -> SessionBuilder {
        self.environment.push((name.into(), value.into()));
        self
    }

    /// Seed a whole environment at once.
    pub fn environment<I, K, V>(mut self, vars: I) -> SessionBuilder
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        self.environment
            .extend(vars.into_iter().map(|(k, v)| (k.into(), v.into())));
        self
    }

    /// The session's initial working directory, entered
    /// through the `cd` machinery at build time; a directory
    /// the machinery cannot enter fails the build.
    pub fn working_directory(mut self, path: impl Into<PathBuf>) -> SessionBuilder {
        self.working_directory = Some(path.into());
        self
    }

    /// The session's `$0` / diagnostic-prefix identity.
    pub fn argv0(mut self, name: impl Into<String>) -> SessionBuilder {
        self.argv0 = Some(name.into());
        self
    }

    /// The history capability (the existing trait, unchanged).
    pub fn history_provider(mut self, provider: SharedHistoryProvider) -> SessionBuilder {
        self.history_provider = Some(provider);
        self
    }

    /// The external-command capability (§5.5).
    /// The same mutable handler serves command substitutions and foreground
    /// pipeline stages. These pipelines buffer intermediate output, so use
    /// finite producers. Returning `None` still permits OS execution.
    pub fn external_command_handler(
        mut self,
        handler: Box<dyn ExternalCommandHandler>,
    ) -> SessionBuilder {
        self.external_command_handler = Some(handler);
        self
    }

    /// The elevation capability (Windows; §5.5).
    #[cfg(windows)]
    pub fn elevation_handler(mut self, handler: Box<dyn ElevationHandler>) -> SessionBuilder {
        self.elevation_handler = Some(handler);
        self
    }

    /// The event observer (§5.6).
    pub fn events(mut self, observer: Box<dyn SessionEvents>) -> SessionBuilder {
        self.events = Some(observer);
        self
    }

    /// The diagnostic sink (§6.3).
    pub fn diagnostic_sink(mut self, sink: Box<dyn DiagnosticSink>) -> SessionBuilder {
        self.diagnostic_sink = Some(sink);
        self
    }

    /// The completion capability (§5.5).
    pub fn completion_provider(mut self, provider: Box<dyn CompletionProvider>) -> SessionBuilder {
        self.completion_provider = Some(provider);
        self
    }

    /// The rc policy (§5.5): the host decides startup
    /// sourcing. Without one, the engine's own invocation
    /// lists decide.
    pub fn rc_policy(mut self, policy: Box<dyn RcPolicy>) -> SessionBuilder {
        self.rc_policy = Some(policy);
        self
    }

    /// The `--rcfile` replacement for the personal-rc slot,
    /// consulted by the default startup lists.
    pub fn rc_file(mut self, path: impl Into<String>) -> SessionBuilder {
        self.rc_override = Some(path.into());
        self
    }

    /// The process-exit role (§5.1, §3.3): this session is
    /// the process's outermost shell — its executor takes the
    /// process-exit form (no birth environment snapshot, the
    /// drop-time restore and mailbox-marker removal skipped
    /// because the process dies with it). Default off:
    /// library sessions are inert to the process.
    pub fn process_exit_role(mut self, role: bool) -> SessionBuilder {
        self.process_exit_role = role;
        self
    }

    /// Mark the session a login shell at build time (the
    /// builder-time form of the session-configuration family).
    pub fn login_shell(mut self, login: bool) -> SessionBuilder {
        self.login_shell = login;
        self.shape.login = login;
        self.shape_declared = true;
        self
    }

    /// The session is an interactive shell: the flag
    /// [`Session::close`] passes to the finish machinery.
    pub fn interactive(mut self, interactive: bool) -> SessionBuilder {
        self.interactive = interactive;
        self.shape.interactive = interactive;
        self.shape_declared = true;
        self
    }

    /// Declare the session's invocation shape as one structured
    /// construction parameter (rubash#2130): interactivity, login
    /// shape, and respawn source as construction facts, applied
    /// to the executor's typed invocation state at `build()` —
    /// after the environment seeds, so the declaration, not a
    /// stray seed of the `__RUBASH_INTERACTIVE` /
    /// `__RUBASH_LOGIN_SHELL` carriers, is authoritative. This
    /// supersedes the per-flag [`SessionBuilder::login_shell`] /
    /// [`SessionBuilder::interactive`] methods (it also sets
    /// them, so `close` semantics and
    /// [`Session::invocation_shape`] read back the same shape);
    /// hosts should use one face or the other, not mix them.
    pub fn invocation_shape(mut self, shape: InvocationShape) -> SessionBuilder {
        self.shape = shape;
        self.shape_declared = true;
        self.login_shell = shape.login;
        self.interactive = shape.interactive;
        self
    }

    /// Bind the process's standard input as the session's
    /// input source at build time (§5.4's stream binding, in
    /// the form of the executor's existing inheritance face).
    pub fn inherit_process_stdin(mut self, inherit: bool) -> SessionBuilder {
        self.inherit_process_stdin = inherit;
        self
    }

    /// Session configuration, builder-time (the API ledger's
    /// session-configuration family): the shell root the
    /// session's path resolution anchors to.
    pub fn shell_root(mut self, root: impl Into<PathBuf>) -> SessionBuilder {
        self.shell_root = Some(root.into());
        self
    }

    /// Session configuration, builder-time: the read-only machine
    /// layer of a dual-layer install. Its `etc` files back per-file
    /// fallback reads when the (user) shell root lacks them
    /// (niubash#1144); the layer is never written.
    pub fn machine_shell_root(mut self, root: impl Into<PathBuf>) -> SessionBuilder {
        self.machine_shell_root = Some(root.into());
        self
    }

    /// Session configuration: the WinuxCmd bundle path.
    pub fn winuxcmd_path(mut self, path: impl Into<PathBuf>) -> SessionBuilder {
        self.winuxcmd_path = Some(path.into());
        self
    }

    /// Session configuration: the compatible shell path.
    pub fn compatible_shell_path(mut self, path: impl Into<PathBuf>) -> SessionBuilder {
        self.compatible_shell_path = Some(path.into());
        self
    }

    /// Session configuration: a builtin the session disables
    /// (e.g. a host that routes `sudo` itself).
    pub fn disable_builtin(mut self, name: impl Into<String>) -> SessionBuilder {
        self.disabled_builtins.push(name.into());
        self
    }

    /// rubash#2810: install the host's cooperative cancellation
    /// token on the session at build time — the form for hosts
    /// that create the token before (or independently of) the
    /// session. Without it the session builds a fresh token,
    /// reachable through [`Session::cancellation_token`]; either
    /// way [`CancelToken`] documents the poll contract.
    pub fn cancel_token(mut self, token: CancelToken) -> SessionBuilder {
        self.cancel_token = Some(token);
        self
    }

    /// Build the session. Fails when a builder input is one
    /// the engine refuses (today: a working directory the
    /// `cd` machinery cannot enter).
    pub fn build(self) -> Result<Session, SessionError> {
        let mut executor = if self.process_exit_role {
            Executor::new_process_exit()
        } else {
            Executor::new()
        };
        if let Some(argv0) = &self.argv0 {
            executor.set_argv0_identity(argv0);
        }
        for (name, value) in &self.environment {
            // rubash#3207: host seeds are RAW data — entry-encode each
            // value at this boundary (the #3105 contract), so carrier
            // bytes ride the storage domain instead of being stripped
            // as live protocol at finalization. `__RUBASH_SCRIPT_NAME`
            // above stays verbatim (argv0 is internal transport, and
            // the per-name rule passes `__RUBASH_*` through anyway).
            let encoded =
                crate::executor::env_helpers::entry_encode_imported_env_value(name, value);
            executor.set_env(name, &encoded);
        }
        if let Some(root) = &self.shell_root {
            executor.set_shell_root(root);
        }
        if let Some(root) = &self.machine_shell_root {
            executor.set_machine_shell_root(root);
        }
        if let Some(path) = &self.winuxcmd_path {
            executor.set_winuxcmd_path(path);
        }
        if let Some(path) = &self.compatible_shell_path {
            executor.set_compatible_shell_path(path);
        }
        for name in &self.disabled_builtins {
            executor.set_builtin_disabled(name, true);
        }
        // rubash#2810: the session always carries a cancellation
        // token — the host's when one was supplied, a fresh one
        // otherwise (reachable via Session::cancellation_token).
        executor.set_cancel_token(Some(self.cancel_token.unwrap_or_default()));
        if self.login_shell {
            executor.mark_login_shell();
        }
        if self.shape_declared {
            // rubash#2130: the structured declaration is applied
            // last — it is authoritative for the executor's typed
            // invocation state and its projection carriers.
            executor.set_invocation_shape(self.shape.interactive, self.shape.login);
        }
        if let Some(provider) = self.history_provider {
            executor.set_history_provider(provider);
        }
        if let Some(mut handler) = self.external_command_handler {
            executor.set_host_external_command_handler(move |argv, env| {
                handler.handle_command(argv, env)
            });
        }
        #[cfg(windows)]
        if let Some(handler) = self.elevation_handler {
            let handler = RefCell::new(handler);
            executor.set_elevation_handler(move |request| handler.borrow_mut().elevate(request));
        }
        if self.inherit_process_stdin {
            executor.inherit_process_stdin();
        }
        if let Some(dir) = &self.working_directory {
            if !executor.state_views().set_cwd(dir) {
                return Err(SessionError::build(format!(
                    "cannot enter working directory {}",
                    dir.display()
                )));
            }
        }
        Ok(Session {
            executor,
            events: self.events,
            diagnostic_sink: self.diagnostic_sink,
            completion_provider: self.completion_provider,
            rc_policy: self.rc_policy,
            rc_override: self.rc_override,
            argv0: self.argv0,
            interactive: self.interactive,
            shape: self.shape,
            applied_invocation: None,
            _single_thread: PhantomData,
        })
    }
}
