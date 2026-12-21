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
mod tests;
