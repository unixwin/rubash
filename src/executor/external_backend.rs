use super::*;

/// Single-outlet contract for an external-command backend (rubash#4204).
///
/// Invariant: exactly one provider is active per [`Executor`]. Built-in
/// in-process emulation ([`EmulatedInProcessBackend`]) and any future
/// WinuxCmd FFI provider (`WinuxCmd#1487`) are mutually exclusive
/// implementations of this seam — they must never stack on the same command.
pub(crate) trait ExternalCommandProvider {
    /// Attempt to serve `cmd` at the single `execute_external` outlet.
    /// Returning `Ok(false)` declines and falls through to OS process spawn.
    fn try_execute(&self, executor: &mut Executor, cmd: &CommandNode)
        -> Result<bool, ExecuteError>;
}

/// Built-in in-process emulation backend (`external_file_builtins`).
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct EmulatedInProcessBackend;

impl ExternalCommandProvider for EmulatedInProcessBackend {
    fn try_execute(
        &self,
        executor: &mut Executor,
        cmd: &CommandNode,
    ) -> Result<bool, ExecuteError> {
        executor.handle_external_file_builtins(cmd)
    }
}

/// Bypass backend that always declines and delegates to OS process spawn.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct SpawnOnlyBackend;

impl ExternalCommandProvider for SpawnOnlyBackend {
    fn try_execute(
        &self,
        _executor: &mut Executor,
        _cmd: &CommandNode,
    ) -> Result<bool, ExecuteError> {
        Ok(false)
    }
}

static EMULATED_BACKEND: EmulatedInProcessBackend = EmulatedInProcessBackend;
static SPAWN_ONLY_BACKEND: SpawnOnlyBackend = SpawnOnlyBackend;

/// Route a single external-command execution attempt through `provider`.
pub(in crate::executor) fn dispatch_via_provider(
    executor: &mut Executor,
    provider: &dyn ExternalCommandProvider,
    cmd: &CommandNode,
) -> Result<bool, ExecuteError> {
    provider.try_execute(executor, cmd)
}

/// Backend governing how external commands (e.g. `cat`, `cp`, `rm`, `mkdir`,
/// `touch`, `chmod`, `rmdir`, `sed`, `mkfifo`, `tty`, `tput`) are served
/// after shell builtin/function dispatch declines (rubash#4204).
///
/// Invariant: built-in in-process emulation (`EmulatedInProcess`) and any
/// future WinuxCmd FFI backend (`WinuxCmd#1487`) are mutually exclusive
/// variants of this single seam — they must never both intercept the same
/// command layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum ExternalCommandBackend {
    /// Use rubash's built-in in-process emulation layer (`external_file_builtins`)
    /// subject to per-command stand-down rules, falling back to OS process spawn.
    #[default]
    EmulatedInProcess,
    /// Bypass all in-process external-command emulation and always spawn
    /// the external binary on PATH.
    ExternalSpawnOnly,
}

impl ExternalCommandBackend {
    /// Convert the existing host-facing emulation toggle into the backend it selects.
    pub(crate) const fn from_emulation_enabled(enabled: bool) -> Self {
        if enabled {
            Self::EmulatedInProcess
        } else {
            Self::ExternalSpawnOnly
        }
    }

    /// Resolve the single active [`ExternalCommandProvider`] for this backend.
    pub(crate) fn provider(self) -> &'static dyn ExternalCommandProvider {
        match self {
            Self::EmulatedInProcess => &EMULATED_BACKEND,
            Self::ExternalSpawnOnly => &SPAWN_ONLY_BACKEND,
        }
    }

    /// Whether this backend may serve external commands through the in-process layer.
    pub(crate) const fn uses_in_process_emulation(self) -> bool {
        matches!(self, Self::EmulatedInProcess)
    }
}

impl Executor {
    pub(in crate::executor) fn external_command_backend(&self) -> ExternalCommandBackend {
        self.external_command_backend
    }

    pub(in crate::executor) fn emulated_external_backend_active(&self) -> bool {
        self.external_command_backend().uses_in_process_emulation()
    }

    pub(in crate::executor) fn try_execute_via_external_backend(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<bool, ExecuteError> {
        let provider = self.external_command_backend().provider();
        dispatch_via_provider(self, provider, cmd)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    struct StubProvider<'a> {
        accept: bool,
        calls: &'a Cell<usize>,
    }

    impl ExternalCommandProvider for StubProvider<'_> {
        fn try_execute(
            &self,
            _executor: &mut Executor,
            _cmd: &CommandNode,
        ) -> Result<bool, ExecuteError> {
            self.calls.set(self.calls.get() + 1);
            Ok(self.accept)
        }
    }

    #[test]
    fn external_backend_defaults_to_in_process_emulation() {
        let executor = Executor::new();

        assert_eq!(
            ExternalCommandBackend::default(),
            ExternalCommandBackend::EmulatedInProcess
        );
        assert_eq!(
            executor.external_command_backend(),
            ExternalCommandBackend::EmulatedInProcess
        );
    }

    #[test]
    fn external_backend_tracks_host_emulation_toggle() {
        let mut executor = Executor::new();

        executor.set_external_file_builtins_enabled(false);
        assert_eq!(
            executor.external_command_backend(),
            ExternalCommandBackend::ExternalSpawnOnly
        );

        executor.set_external_file_builtins_enabled(true);
        assert_eq!(
            executor.external_command_backend(),
            ExternalCommandBackend::EmulatedInProcess
        );
    }

    #[test]
    fn emulated_external_backend_active_tracks_backend() {
        let mut executor = Executor::new();

        assert!(executor.emulated_external_backend_active());
        assert!(ExternalCommandBackend::EmulatedInProcess.uses_in_process_emulation());
        assert!(!ExternalCommandBackend::ExternalSpawnOnly.uses_in_process_emulation());

        executor.set_external_file_builtins_enabled(false);
        assert!(!executor.emulated_external_backend_active());

        executor.set_external_file_builtins_enabled(true);
        assert!(executor.emulated_external_backend_active());
    }

    #[test]
    fn command_substitution_executor_preserves_external_backend() {
        for enabled in [true, false] {
            let mut executor = Executor::new();
            executor.set_external_file_builtins_enabled(enabled);

            let child = executor.command_substitution_executor();

            assert_eq!(
                child.external_command_backend(),
                ExternalCommandBackend::from_emulation_enabled(enabled),
                "command-substitution child lost backend for enabled={enabled}"
            );
        }
    }

    #[test]
    fn spawn_only_provider_declines_without_emulation() {
        let spawn_only = ExternalCommandBackend::ExternalSpawnOnly.provider();
        let mut executor = Executor::new();
        let cmd = CommandNode {
            words: vec!["cat".to_string()],
            ..CommandNode::default()
        };
        assert!(!dispatch_via_provider(&mut executor, spawn_only, &cmd).unwrap());
    }

    #[test]
    fn dispatch_via_provider_delegates_to_injected_provider() {
        let mut executor = Executor::new();
        let cmd = CommandNode {
            words: vec!["cat".to_string()],
            ..CommandNode::default()
        };

        let accept_calls = Cell::new(0);
        let accepting = StubProvider {
            accept: true,
            calls: &accept_calls,
        };
        assert!(dispatch_via_provider(&mut executor, &accepting, &cmd).unwrap());
        assert_eq!(accept_calls.get(), 1);

        let decline_calls = Cell::new(0);
        let declining = StubProvider {
            accept: false,
            calls: &decline_calls,
        };
        assert!(!dispatch_via_provider(&mut executor, &declining, &cmd).unwrap());
        assert_eq!(decline_calls.get(), 1);
    }
}
