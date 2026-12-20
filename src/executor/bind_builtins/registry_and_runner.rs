use crate::shell::bind_registry::{BindEntry, BindKind};

use super::{BindXRunOutcome, Executor};

impl Executor {
    /// Run a `bind -x` command on behalf of the host line editor
    /// (bashline.c:4593 bash_execute_unix_command).
    ///
    /// Protocol, straight from the C:
    /// 1. bind READLINE_LINE = current line, READLINE_POINT /
    ///    READLINE_MARK = CHARACTER offsets, all EXPORTED so the command
    ///    and its children see them (bashline.c:4653-4673
    ///    `VSETATTR (v, att_exported)`).
    /// 2. parse_and_execute the command (bashline.c:4683; SEVAL_NOHIST —
    ///    a widget keystroke never enters the history list).
    /// 3. read the variables back: READLINE_LINE replaces the editor
    ///    buffer when different (maybe_make_readline_line,
    ///    bashline.c:2808); READLINE_POINT/READLINE_MARK are clamped to
    ///    [0, buffer length] (readline_set_char_offset, bashline.c:4559).
    /// 4. UNBIND all READLINE_* variables — they exist only for the
    ///    duration of the command (unbind_readline_variables,
    ///    bashline.c:4573).
    ///
    /// `point` and `mark` are character offsets into `line`; read-back
    /// offsets are character offsets into the (possibly new) line.
    pub fn run_bind_x_command(
        &mut self,
        command: &str,
        line: &str,
        point: usize,
        mark: usize,
    ) -> BindXRunOutcome {
        self.set_env("READLINE_LINE", line);
        self.set_env("READLINE_POINT", &point.to_string());
        self.set_env("READLINE_MARK", &mark.to_string());

        // niubash#977: this route is the run's driver — no grouped
        // driver or Session outcome will consume the unit
        // signal-discard record for it, so take (clear) any stale
        // record before the run, and take THIS run's record after
        // it. The record itself is noted at the unwind-capture
        // point inside the source driver, where the unwind is
        // classified; nothing is inferred from the status here.
        let _ = self.take_unit_signal_discard();
        let status = crate::script_driver::run_source(self, command, false);
        let interrupted = self.take_unit_signal_discard();

        let length = read_back_line_length(self, line);
        let out_line = self.get_env("READLINE_LINE").map(str::to_owned);
        let clamp = |value: Option<&str>| -> Option<usize> {
            value
                .and_then(|value| value.trim().parse::<usize>().ok())
                .map(|offset| offset.min(length))
        };
        let outcome = BindXRunOutcome {
            line: out_line,
            point: clamp(self.get_env("READLINE_POINT")),
            mark: clamp(self.get_env("READLINE_MARK")),
            status,
            interrupted,
        };

        // unbind_readline_variables (bashline.c:4573-4581): the variables
        // are removed entirely, from the shell-variable view and the
        // process environment.
        for name in ["READLINE_LINE", "READLINE_POINT", "READLINE_MARK"] {
            let _ = self.shell_state.variables.unset(name);
            self.unset_env(name);
        }
        outcome
    }

    /// Registry snapshot for hosts (niubash's reedline bridge).
    pub(crate) fn bind_registry_snapshot(&self) -> Vec<BindEntry> {
        self.shell_state.bind_registry.borrow().snapshot()
    }

    /// The `bind -r` / `bind -u` removals — (keyseq, keymap) pairs a
    /// host must subtract from the DEFAULT key tables when mirroring
    /// them, because GNU's unbind mutates the maps themselves,
    /// defaults included (rubash#2337). Pairs with
    /// `Executor::bind_registry_snapshot` and the registry
    /// generation counter.
    pub fn bind_removed_keyseqs(&self) -> Vec<(String, Option<String>)> {
        self.shell_state.bind_registry.borrow().removals()
    }

    /// The invoking key sequences for one function in one keymap over
    /// the effective map (see
    /// [`crate::shell::bind_registry::BindRegistry::invoking_keyseqs`]).
    pub(super) fn invoking_keyseqs(&self, function: &str, keymap: Option<&str>) -> Vec<String> {
        self.shell_state
            .bind_registry
            .borrow()
            .invoking_keyseqs(function, keymap)
    }

    /// Current registry generation (bumped on every mutation). Hosts
    /// compare it between prompts to notice runtime `bind` calls and
    /// rebuild their mirrored keymaps.
    pub fn bind_registry_generation(&self) -> u64 {
        self.shell_state.bind_registry.borrow().generation
    }

    /// `set editing-mode` seen through inputrc files, if any.
    pub fn bind_editing_mode(&self) -> Option<String> {
        self.shell_state.bind_registry.borrow().editing_mode.clone()
    }

    /// Current value of one readline variable, by name — the
    /// `bind -v` table read as a single probe (rubash#2183). Hosts
    /// that implement a variable's behavior read it here: niubash's
    /// reedline bridge reads `keyseq-timeout` for its key-sequence
    /// timeout. The same data plane as the keymap mirror above;
    /// `None` when the engine has no variable of that name.
    pub fn bind_readline_variable(&self, name: &str) -> Option<String> {
        self.shell_state
            .bind_registry
            .borrow()
            .variable_value(name)
            .map(str::to_string)
    }

    /// initialize_readline's inputrc leg (bashline.c:451: rl_readline_name,
    /// the rl_add_defun table, then rl_initialize → rl_read_init_file):
    /// readline reads `$INPUTRC`, else `~/.inputrc`, once per process —
    /// on the first `bind` invocation (bind.def:131) or the first prompt
    /// read (y.tab.c:4024), whichever comes first, i.e. AFTER the startup
    /// files, so rcfile `bind` commands run first and the inputrc
    /// overrides them. Missing/unreadable files are silent (GNU probe:
    /// no ~/.inputrc, no message). Diagnostics carry the
    /// `readline: FILE: line N: …` shape GNU prints (probe:
    /// ``readline: bogus.rc: line 1: bogus-var: unknown variable name``).
    pub fn initialize_readline(&mut self) {
        if self.bind_registry().borrow().readline_initialized {
            return;
        }
        if let Ok(mut registry) = self.bind_registry().try_borrow_mut() {
            registry.readline_initialized = true;
        }
        let path = match self.get_env("INPUTRC") {
            Some(value) if !value.is_empty() => value.to_string(),
            _ => {
                let home = self.home_value();
                if home.is_empty() {
                    return;
                }
                let separator = if home.ends_with('/') || home.ends_with('\\') {
                    ""
                } else {
                    "/"
                };
                format!("{home}{separator}.inputrc")
            }
        };
        let Ok(text) = std::fs::read_to_string(&path) else {
            return;
        };
        let term = self.get_env("TERM").map(str::to_owned);
        let editing_mode = self.bind_editing_mode();
        let env = crate::builtins::bind::InputrcEnv {
            term: term.as_deref(),
            editing_mode: editing_mode.as_deref(),
        };
        let parsed =
            crate::builtins::bind::parse_inputrc_with_env(&text, &path, &env, &mut |name| {
                std::fs::read_to_string(name).ok()
            });
        for diagnostic in &parsed.diagnostics {
            eprintln!(
                "readline: {}: line {}: {}",
                diagnostic.file, diagnostic.line, diagnostic.core
            );
        }
        // The keymap in effect as the file starts: bindings the file
        // never moves (no in-file `set editing-mode` / `set keymap`)
        // belong to it, while entries parsed after an in-file move
        // carry their own stamp — captured BEFORE the variables are
        // applied, since applying them moves the registry's current
        // keymap to the file's final map (rubash#2447).
        let start_keymap = crate::shell::bind_registry::normalize_keymap_name(
            self.bind_readline_variable("keymap")
                .as_deref()
                .unwrap_or("emacs"),
        )
        .to_string();
        {
            let registry = self.bind_registry();
            let mut registry = registry.borrow_mut();
            for (name, value) in &parsed.variables {
                registry.set_readline_variable(name, value);
            }
            for (index, (keyseq, spec)) in parsed.bindings.iter().enumerate() {
                let kind = match spec {
                    crate::builtins::bind::BindingSpec::Function { name } => {
                        BindKind::Function { name: name.clone() }
                    }
                    crate::builtins::bind::BindingSpec::Macro { text } => {
                        BindKind::Macro { text: text.clone() }
                    }
                    crate::builtins::bind::BindingSpec::Keymap { name } => {
                        BindKind::Keymap { name: name.clone() }
                    }
                };
                let entry_keymap = parsed
                    .binding_keymaps
                    .get(index)
                    .cloned()
                    .flatten()
                    .unwrap_or_else(|| start_keymap.clone());
                registry.register(BindEntry {
                    keyseq: keyseq.clone(),
                    kind,
                    keymap: Some(entry_keymap),
                });
            }
        }
    }

    /// Shared registry handle (process-global; see the field docs).
    pub(crate) fn bind_registry(&self) -> crate::shell::bind_registry::SharedBindRegistry {
        self.shell_state.bind_registry.clone()
    }

    pub(crate) fn register_bind_entry(&mut self, entry: BindEntry) {
        self.shell_state.bind_registry.borrow_mut().register(entry);
    }

    pub(super) fn unbind_keyseq_in_keymap(&mut self, keyseq: &str, keymap: Option<&str>) {
        self.shell_state
            .bind_registry
            .borrow_mut()
            .unbind_keyseq_for_keymap(keyseq, keymap);
    }

    pub(super) fn unbind_function_for_keymap(&mut self, name: &str, keymap: Option<&str>) {
        // unbind_command removes the bindings in the CURRENT keymap only
        // (bind.def:375-393 rl_unbind_function_in_map) — session entries
        // AND the keymap's defaults for the function (rubash#2337; the
        // registry records the default removals).
        self.shell_state
            .bind_registry
            .borrow_mut()
            .unbind_function_for_keymap(name, keymap);
    }
}

/// BindingSpec → BindKind: both rl_parse_and_bind channels (the
/// new-style quoted spec and the old-style keyname arm) store the
/// same kinds.
pub(super) fn bind_kind_of(spec: crate::builtins::bind::BindingSpec) -> BindKind {
    match spec {
        crate::builtins::bind::BindingSpec::Function { name } => BindKind::Function { name },
        crate::builtins::bind::BindingSpec::Macro { text } => BindKind::Macro { text },
        crate::builtins::bind::BindingSpec::Keymap { name } => BindKind::Keymap { name },
    }
}

/// READLINE_LINE value after the command — used to clamp
/// READLINE_POINT/READLINE_MARK (readline_set_char_offset clamps to
/// rl_end of the NEW line, or the unchanged input line when
/// READLINE_LINE was unset and maybe_make_readline_line is a no-op;
/// bashline.c:2808-2820, 4559-4569, 4692-4702).
fn read_back_line_length(executor: &Executor, input_line: &str) -> usize {
    executor
        .get_env("READLINE_LINE")
        .map(|line| line.chars().count())
        .unwrap_or_else(|| input_line.chars().count())
}

pub(super) fn same_keymap(entry: Option<&str>, current: Option<&str>) -> bool {
    fn norm(name: Option<&str>) -> &str {
        crate::shell::bind_registry::normalize_keymap_name(name.unwrap_or("emacs-standard"))
    }
    norm(entry) == norm(current)
}

/// Collect the positional (non-option) arguments — the inputrc-form
/// binding specs after the option list (bind.def:150 `list = loptend`).
pub(super) fn collect_positional(args: &[String], out: &mut Vec<String>) {
    let mut index = 0;
    while let Some(arg) = args.get(index) {
        if arg == "--" {
            break;
        }
        if arg.starts_with('-') && arg != "-" {
            // Skip this option cluster plus its attached/separate value
            // the same way parse_bind_options consumed them.
            let chars: Vec<char> = arg[1..].chars().collect();
            let mut offset = 0;
            let mut consumed_next = false;
            while offset < chars.len() {
                let option = chars[offset];
                let takes_value = matches!(option, 'f' | 'q' | 'u' | 'm' | 'r' | 'x');
                if takes_value {
                    if offset + 1 >= chars.len() {
                        consumed_next = true;
                    }
                    break;
                }
                offset += 1;
            }
            if consumed_next {
                index += 1;
            }
            index += 1;
            continue;
        }
        out.push(arg.clone());
        index += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn executor_without_host_inputrc() -> Executor {
        let mut executor = Executor::new();
        #[cfg(unix)]
        const EMPTY_INPUTRC: &str = "/dev/null";
        #[cfg(windows)]
        const EMPTY_INPUTRC: &str = "NUL";
        executor.set_env("INPUTRC", EMPTY_INPUTRC);
        executor
    }

    #[test]
    fn run_bind_x_sets_reads_back_and_unbinds() {
        let mut executor = Executor::new();
        // The command sees READLINE_LINE; on return the variables are
        // unbound (unbind_readline_variables, bashline.c:4573).
        let outcome = executor.run_bind_x_command("COPIED=$READLINE_LINE", "hello", 2, 0);
        assert_eq!(outcome.status, 0);
        assert!(!outcome.interrupted);
        assert_eq!(outcome.line.as_deref(), Some("hello"));
        // Unchanged READLINE_LINE reads back identical; the editor keeps
        // its own buffer (maybe_make_readline_line is a no-op then).
        assert_eq!(outcome.point, Some(2));
        assert_eq!(executor.get_env("READLINE_LINE"), None);
        assert_eq!(executor.get_env("READLINE_POINT"), None);
        assert_eq!(executor.get_env("READLINE_MARK"), None);
        assert_eq!(executor.shell_state.variables.get("READLINE_LINE"), None);
    }

    #[test]
    fn run_bind_x_write_back_replaces_line_and_honors_point() {
        let mut executor = Executor::new();
        let outcome = executor.run_bind_x_command(
            r#"READLINE_LINE="replaced-$READLINE_LINE"; READLINE_POINT=${#READLINE_LINE}"#,
            "AB",
            2,
            0,
        );
        assert_eq!(outcome.line.as_deref(), Some("replaced-AB"));
        assert_eq!(outcome.point, Some("replaced-AB".chars().count()));
    }

    #[test]
    fn run_bind_x_point_read_back_is_char_offset_and_clamped() {
        let mut executor = Executor::new();
        // 999 is beyond the new line's end: readline_set_char_offset
        // clamps to rl_end (bashline.c:4559-4569). Multibyte content
        // counts CHARACTERS (readline_get_char_offset MB_STRLEN).
        let outcome = executor.run_bind_x_command(
            r#"READLINE_LINE="中文"; READLINE_POINT=999"#,
            "start",
            0,
            0,
        );
        assert_eq!(outcome.line.as_deref(), Some("中文"));
        assert_eq!(outcome.point, Some(2));
    }

    #[test]
    fn run_bind_x_unset_readline_line_preserves_point_and_clamps_to_input_line() {
        let mut executor = Executor::new();
        // When READLINE_LINE is unset, maybe_make_readline_line is a no-op
        // (bashline.c:2808-2820, 4692-4693), so READLINE_POINT/READLINE_MARK
        // remain clamped against the unchanged input line.
        let unset_outcome = executor.run_bind_x_command("unset READLINE_LINE", "hello world", 5, 2);
        assert_eq!(unset_outcome.line, None);
        assert_eq!(unset_outcome.point, Some(5));
        assert_eq!(unset_outcome.mark, Some(2));

        // Setting READLINE_LINE="" replaces the buffer with empty, clamping to 0.
        let empty_outcome = executor.run_bind_x_command("READLINE_LINE=", "hello world", 5, 2);
        assert_eq!(empty_outcome.line.as_deref(), Some(""));
        assert_eq!(empty_outcome.point, Some(0));
        assert_eq!(empty_outcome.mark, Some(0));

        // Unsetting READLINE_LINE while raising READLINE_POINT clamps to input length.
        let clamped_outcome =
            executor.run_bind_x_command("unset READLINE_LINE; READLINE_POINT=999", "hello", 2, 0);
        assert_eq!(clamped_outcome.line, None);
        assert_eq!(clamped_outcome.point, Some(5));
    }

    #[test]
    fn bind_x_registration_is_visible_and_process_global_across_clones() {
        let mut executor = executor_without_host_inputrc();
        let code = crate::script_driver::run_source(
            &mut executor,
            r#"bind -x '"\C-g": echo bound-c-g'"#,
            false,
        );
        assert_eq!(code, 0);
        let entries = executor.bind_registry_snapshot();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].keyseq, r#"\C-g"#);
        match &entries[0].kind {
            BindKind::Execute { command } => assert_eq!(command, "echo bound-c-g"),
            other => panic!("unexpected kind: {other:?}"),
        }
        // ShellState clones SHARE the registry (readline keymaps are
        // process-global in GNU): a bind inside a subshell reaches the
        // parent.
        let clone = executor.shell_state().clone();
        crate::script_driver::run_source(&mut executor, r#"bind -r '\C-g'"#, false);
        assert!(clone.bind_registry.borrow().entries.is_empty());
        assert!(executor.bind_registry_snapshot().is_empty());
    }

    #[test]
    fn bind_x_listing_and_removal_round_trip() {
        let mut executor = executor_without_host_inputrc();
        crate::script_driver::run_source(
            &mut executor,
            r#"bind -m emacs-standard -x '"\C-h": echo bound-c-h'"#,
            false,
        );
        let entries = executor.bind_registry_snapshot();
        assert_eq!(entries[0].keymap.as_deref(), Some("emacs-standard"));
        // -r in the default (emacs-standard) keymap removes it.
        crate::script_driver::run_source(&mut executor, r#"bind -r '\C-h'"#, false);
        assert!(executor.bind_registry_snapshot().is_empty());
    }

    #[test]
    fn macro_and_function_bindings_register_and_unbind_by_function() {
        let mut executor = executor_without_host_inputrc();
        crate::script_driver::run_source(
            &mut executor,
            r#"bind '"\C-t": "ins-macro"'; bind '"\C-o": accept-line'"#,
            false,
        );
        let entries = executor.bind_registry_snapshot();
        assert_eq!(entries.len(), 2);
        assert!(entries.iter().any(|entry| matches!(
            &entry.kind,
            BindKind::Macro { text } if text == "ins-macro"
        )));
        assert!(entries.iter().any(|entry| matches!(
            &entry.kind,
            BindKind::Function { name } if name == "accept-line"
        )));
        // bind -u accept-line removes every binding of that function.
        crate::script_driver::run_source(&mut executor, "bind -u accept-line", false);
        let entries = executor.bind_registry_snapshot();
        assert_eq!(entries.len(), 1);
        assert!(matches!(&entries[0].kind, BindKind::Macro { .. }));
    }

    #[test]
    fn generation_changes_on_mutation_only() {
        let mut executor = executor_without_host_inputrc();
        let before = executor.bind_registry_generation();
        crate::script_driver::run_source(&mut executor, "bind -p >/dev/null", false);
        assert_eq!(executor.bind_registry_generation(), before);
        crate::script_driver::run_source(&mut executor, r#"bind -x '"\C-g": true'"#, false);
        assert!(executor.bind_registry_generation() > before);
    }

    #[test]
    fn bind_x_exit_status_flows_through() {
        let mut executor = Executor::new();
        let outcome = executor.run_bind_x_command("exit 3", "line", 0, 0);
        assert_eq!(outcome.status, 3);
        // An `exit` jump is an exit classification, not a signal
        // discard (niubash#977).
        assert!(!outcome.interrupted);
    }

    #[test]
    fn issue2183_bind_readline_variable_reads_back_bind_set_value() {
        let mut executor = executor_without_host_inputrc();
        // Fresh registry: the readline default table is live, so the
        // variable niubash's bridge probes reads back its GNU
        // default (keyseq-timeout = 500ms).
        assert_eq!(
            executor.bind_readline_variable("keyseq-timeout").as_deref(),
            Some("500")
        );
        // Set through the engine's own bind path
        // (`bind 'set NAME VALUE'`, bind.def's rl_parse_and_bind
        // leg); the accessor reads the same value back.
        let code =
            crate::script_driver::run_source(&mut executor, "bind 'set keyseq-timeout 250'", false);
        assert_eq!(code, 0);
        assert_eq!(
            executor.bind_readline_variable("keyseq-timeout").as_deref(),
            Some("250")
        );
        // A later set replaces the value the accessor reports.
        let code =
            crate::script_driver::run_source(&mut executor, "bind 'set keyseq-timeout 125'", false);
        assert_eq!(code, 0);
        assert_eq!(
            executor.bind_readline_variable("keyseq-timeout").as_deref(),
            Some("125")
        );
    }

    #[test]
    fn issue2183_bind_readline_variable_unknown_name_is_none() {
        let executor = Executor::new();
        // A name outside the readline variable table has no value;
        // hosts read that as "the engine has no such variable".
        assert_eq!(executor.bind_readline_variable("no-such-variable"), None);
    }
}
