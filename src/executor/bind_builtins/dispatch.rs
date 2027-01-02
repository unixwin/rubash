use super::*;

impl Executor {
    /// bind.def:114 bind_builtin. Dispatch order mirrors the C: listings
    /// (-l/-p/-P/-s/-S/-v/-V), then -f, then -q/-u/-r, then -x, then -X,
    /// then the remaining arguments as inputrc-form bindings
    /// (bind.def:229-330).
    pub(super) fn bind_dispatch(
        &mut self,
        args: &[String],
        line_editing_enabled: bool,
        prefix: &str,
        stdout: &mut impl Write,
        stderr: &mut impl Write,
    ) -> i32 {
        self.bind_pre_help_prologue(line_editing_enabled, prefix, stderr);

        let mut flags = BindFlags::default();
        let mut return_code: Option<i32> = None;
        match self.parse_bind_options(args, &mut flags, stderr) {
            Ok(()) => {}
            Err(status) => return status,
        }

        // -m: install the keymap for the duration of this command
        // (bind.def:246-257). An invalid name fails the whole command.
        // The name resolves through rl_get_keymap_by_name, whose
        // match is case-insensitive (_rl_get_keymap_by_name,
        // lib/readline/bind.c:2424) — the same rule the `set keymap`
        // variable channel applies (rubash#2871) — so the membership
        // test runs on the lowered name; the diagnostic keeps the
        // name as typed (rubash#2916).
        if let Some(name) = &flags.keymap {
            let lowered = name.to_ascii_lowercase();
            if !crate::shell::bind_registry::KEYMAP_NAMES.contains(&lowered.as_str()) {
                let _ = writeln!(
                    stderr,
                    "{prefix}bind: {}",
                    crate::builtins::bind::format_invalid_keymap(name)
                );
                return 1;
            }
        }
        // bind.def:205-216: with -m, that map becomes the current
        // keymap for the duration of the builtin (saved/restored
        // around it); without -m, every listing, query, unbind and
        // registration below reads the CURRENT keymap — readline's
        // _rl_keymap (bind.c:2743 rl_function_dumper, :2753
        // rl_print_keybinding, bind.def:386 unbind_command) — which
        // the registry's `keymap` variable mirrors (sv_editmode /
        // sv_keymap keep the two in step). Resolve it once here so
        // the whole invocation layers over the one effective map
        // (rubash#2386: this used to fall through to emacs-standard
        // unconditionally, so a vi-mode shell's `bind -p` dumped the
        // emacs factory table).
        let keymap = Some(match &flags.keymap {
            Some(name) => {
                crate::shell::bind_registry::normalize_keymap_name(&name.to_ascii_lowercase())
                    .to_string()
            }
            None => crate::shell::bind_registry::normalize_keymap_name(
                self.bind_readline_variable("keymap")
                    .as_deref()
                    .unwrap_or("emacs"),
            )
            .to_string(),
        });

        if flags.list_functions {
            for name in crate::builtins::bind::READLINE_FUNCTIONS {
                let _ = writeln!(stdout, "{name}");
            }
        }

        if flags.dump_readable {
            // rl_function_dumper(1) (lib/readline/bind.c): a leading
            // blank line, then for every funmap name in order either one
            // `"seq": name` line per invoking sequence or the
            // `# name (not bound)` comment — over the EFFECTIVE keymap
            // (defaults + session registrations/removals).
            let _ = writeln!(stdout);
            for name in crate::builtins::bind::READLINE_FUNCTIONS {
                let seqs = self.invoking_keyseqs(name, keymap.as_deref());
                if seqs.is_empty() {
                    let _ = writeln!(
                        stdout,
                        "{}",
                        crate::builtins::bind::format_function_readable_unbound(name)
                    );
                } else {
                    for seq in &seqs {
                        let _ = writeln!(
                            stdout,
                            "{}",
                            crate::builtins::bind::format_function_readable(seq, name)
                        );
                    }
                }
            }
        }

        if flags.dump_plain {
            // rl_function_dumper(0): same iteration, plain form —
            // `name can be found on "seq", "seq".` or
            // `name is not bound to any keys` (no period).
            let _ = writeln!(stdout);
            for name in crate::builtins::bind::READLINE_FUNCTIONS {
                let seqs = self.invoking_keyseqs(name, keymap.as_deref());
                if seqs.is_empty() {
                    let _ = writeln!(
                        stdout,
                        "{}",
                        crate::builtins::bind::format_function_plain_unbound(name)
                    );
                } else {
                    let _ = writeln!(
                        stdout,
                        "{}",
                        crate::builtins::bind::format_function_plain(name, &seqs)
                    );
                }
            }
        }

        if flags.macros_readable || flags.macros_plain {
            // rl_macro_dumper over the effective keymap: keymap-
            // valued slots expand recursively, exactly like the
            // function dump above (see BindRegistry::macro_bindings).
            let macros = self
                .bind_registry()
                .borrow()
                .macro_bindings(keymap.as_deref());
            for (seq, text) in &macros {
                let line = if flags.macros_readable {
                    crate::builtins::bind::format_macro_readable(seq, text)
                } else {
                    crate::builtins::bind::format_macro_plain(seq, text)
                };
                let _ = writeln!(stdout, "{line}");
            }
        }

        // -v/-V: readline variable dump. GNU prints its 48-line variable
        // table (probe: `bind -v | wc -l` = 48) — `-v` as readable
        // `set NAME VALUE` lines, `-V` as ``NAME is set to `VALUE'``
        // (rl_variable_dumper). The table lives in the registry: inputrc
        // `set` lines and `bind 'set …'` arguments update it, hosts read
        // it to mirror the variables whose behavior they implement
        // (editing-mode first among them).
        if flags.vars_readable || flags.vars_plain {
            let registry = self.bind_registry();
            for (name, value) in registry.borrow().variables.iter() {
                let line = if flags.vars_readable {
                    crate::builtins::bind::format_variable_readable(name, value)
                } else {
                    crate::builtins::bind::format_variable_plain(name, value)
                };
                let _ = writeln!(stdout, "{line}");
            }
        }

        if let Some(file) = &flags.file {
            // The -f operand names a real file: fold a stored E400
            // pair to the raw char for the read and the diagnostics
            // (rubash#3076).
            let folded_file =
                crate::executor::substitution_metadata::fold_literal_char_escapes(file);
            let file = &folded_file;
            // G-02 (rubash#3090): bind.def:268-282 hands the operand to
            // rl_read_init_file, which opens it against GNU's single
            // cwd — the session cwd here — so the read (and the
            // $include reads inside the parse, bind.c parser_include)
            // go through the anchored file-operand form. Diagnostics
            // keep the as-typed `file`.
            let env_vars = &self.shell_state.env_vars;
            let read_path = crate::executor::path::anchored_file_operand(file, env_vars);
            // bind.def:268-282: read the file; failure is
            // `bind: FILE: cannot read: ERRNO` with rc 1.
            match std::fs::read_to_string(&read_path) {
                Ok(text) => {
                    let term = self.get_env("TERM").map(str::to_owned);
                    let editing_mode = self.bind_editing_mode();
                    let env = crate::builtins::bind::InputrcEnv {
                        term: term.as_deref(),
                        editing_mode: editing_mode.as_deref(),
                    };
                    let parsed = crate::builtins::bind::parse_inputrc_with_env(
                        &text,
                        file,
                        &env,
                        &mut |name| {
                            std::fs::read_to_string(crate::executor::path::anchored_file_operand(
                                name, env_vars,
                            ))
                            .ok()
                        },
                    );
                    for diagnostic in &parsed.diagnostics {
                        let _ = writeln!(
                            stderr,
                            "readline: {}: line {}: {}",
                            diagnostic.file, diagnostic.line, diagnostic.core
                        );
                    }
                    {
                        let registry_handle = self.bind_registry();
                        let mut registry = registry_handle.borrow_mut();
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
                            registry.register(BindEntry {
                                keyseq: keyseq.clone(),
                                kind,
                                // The keymap the binding was parsed
                                // under: an in-file `set editing-mode`
                                // / `set keymap` moves the live keymap
                                // mid-file (sv_editmode, lib/readline/
                                // bind.c:2092-2110), so the stamp is
                                // per-binding; entries the file never
                                // moved belong to this invocation's
                                // resolved map (rubash#2447).
                                keymap: parsed
                                    .binding_keymaps
                                    .get(index)
                                    .cloned()
                                    .flatten()
                                    .or_else(|| keymap.clone()),
                            });
                        }
                    }
                }
                Err(err) => {
                    let _ = writeln!(
                        stderr,
                        "{prefix}bind: {}",
                        crate::builtins::bind::format_cannot_read(
                            file,
                            &crate::builtins::bind::cannot_read_reason(&err)
                        )
                    );
                    return 1;
                }
            }
        }

        if let Some(name) = &flags.query {
            // query_bindings (bind.def:344-367) — sets the return code
            // and processing continues (bind.def:285 keeps going).
            if !crate::builtins::bind::is_known_function(name) {
                let _ = writeln!(
                    stderr,
                    "{prefix}bind: {}",
                    crate::builtins::bind::format_unknown_function(name)
                );
                return_code = Some(1);
            } else {
                // rl_invoking_keyseqs over the effective keymap: the
                // default table (in scan order) merged with the session
                // registrations — self-insert's hundreds of sequences
                // fall out of the table itself, format_query applies
                // query_bindings' five-and-ellipsis cap.
                let seqs = self.invoking_keyseqs(name, keymap.as_deref());
                if seqs.is_empty() {
                    let _ = writeln!(
                        stdout,
                        "{}",
                        crate::builtins::bind::format_query_unbound(name)
                    );
                    return_code = Some(1);
                } else {
                    let _ = writeln!(
                        stdout,
                        "{}",
                        crate::builtins::bind::format_query(name, &seqs)
                    );
                }
            }
        }

        if let Some(name) = &flags.unbind_function {
            // unbind_command (bind.def:375-393) — unknown names fail;
            // processing continues.
            if !crate::builtins::bind::is_known_function(name) {
                let _ = writeln!(
                    stderr,
                    "{prefix}bind: {}",
                    crate::builtins::bind::format_unknown_function(name)
                );
                return_code = Some(1);
            } else {
                self.unbind_function_for_keymap(name, keymap.as_deref());
            }
        }

        if let Some(keyseq) = &flags.remove {
            // unbind_keyseq (bind.def:395-421) BIND_RETURNs: silent
            // success whether or not anything was bound, then done.
            self.unbind_keyseq_in_keymap(keyseq, keymap.as_deref());
            return 0;
        }

        if let Some(spec) = &flags.execute_spec {
            // bind_keyseq_to_unix_command (bashline.c:4850). A parse
            // error sets the failure code but processing continues
            // (bind.def:296-298).
            match crate::builtins::bind::parse_unix_command_spec(spec) {
                Ok((keyseq, command)) => {
                    self.register_bind_entry(BindEntry {
                        keyseq,
                        kind: BindKind::Execute { command },
                        keymap: keymap.clone(),
                    });
                }
                Err(err) => {
                    let _ = writeln!(stderr, "{prefix}bind: {}", err.message);
                    return_code = Some(1);
                }
            }
        }

        if flags.list_execute {
            // print_unix_command_map (bashline.c:4729).
            for entry in self.bind_registry_snapshot().into_iter().filter(|e| {
                matches!(&e.kind, BindKind::Execute { .. })
                    && same_keymap(e.keymap.as_deref(), keymap.as_deref())
            }) {
                if let BindKind::Execute { command } = &entry.kind {
                    let _ = writeln!(
                        stdout,
                        "{}",
                        crate::builtins::bind::format_unix_command_readable(&entry.keyseq, command)
                    );
                }
            }
        }

        // Remaining arguments are inputrc-form binding specifications
        // (bind.def:304) handed to rl_parse_and_bind one by one. GNU
        // semantics probed on WSL bash 5.3.0:
        // - `set NAME VALUE` arguments update the readline variable table
        //   (`bind 'set completion-ignore-case on'` → visible in
        //   `bind -v`); unknown/invalid values print
        //   ``readline: NAME: unknown variable name`` /
        //   ```readline: NAME: could not set value to `V'``` and keep
        //   going.
        // - non-quote, non-set text goes through the old-style
        //   keyname arm: a separator-carrying spec binds its key
        //   with no output (`bind 'ls -l'` → rc 0, silent;
        //   `bind 'Control-t: undo'` rebinds), while a malformed
        //   spec is reported, not swallowed: a bare token with no
        //   separator gets `no key sequence terminator` and a
        //   separator-first spec gets `missing key sequence`
        //   (rl_parse_and_bind, bind.c:1637/1754/1803;
        //   rubash#2873, rubash#2914).
        // - parse failures print `readline: …` and do NOT fail the
        //   command (bind.def:304-333 ignores rl_parse_and_bind's return;
        //   probe: `bind '"\C-t'` → rc 0).
        let mut remaining = Vec::new();
        collect_positional(args, &mut remaining);
        for arg in remaining {
            if let Some(rest) = crate::builtins::bind::strip_set_keyword(&arg) {
                let mut parts = rest.trim().splitn(2, char::is_whitespace);
                let name = parts.next().unwrap_or_default();
                let value = parts.next().unwrap_or_default().trim();
                if name.is_empty() {
                    // `bind 'set '` — the set path with an empty
                    // variable name: readline reports it like any
                    // unknown name (bind.c:1709 via rl_variable_bind).
                    let _ = writeln!(stderr, "readline: : unknown variable name");
                    continue;
                }
                let outcome = self
                    .bind_registry()
                    .borrow_mut()
                    .set_readline_variable(name, value);
                match outcome {
                    crate::builtins::bind::SetVariableOutcome::Applied => {}
                    crate::builtins::bind::SetVariableOutcome::UnknownVariable => {
                        let _ = writeln!(stderr, "readline: {name}: unknown variable name");
                    }
                    crate::builtins::bind::SetVariableOutcome::CouldNotSetValue => {
                        let _ =
                            writeln!(stderr, "readline: {name}: could not set value to `{value}'");
                    }
                }
                continue;
            }
            if arg.trim().eq_ignore_ascii_case("set") {
                // `bind 'set'` alone: the separator scan truncates the
                // line at the token, the token IS `set`, and
                // rl_parse_and_bind enters the variable path with an
                // empty name (bind.c:1652, 1709) — reported, rc 0.
                let _ = writeln!(stderr, "readline: : unknown variable name");
                continue;
            }
            if !arg.trim_start().starts_with('"') {
                // A non-quoted spec goes through rl_parse_and_bind's
                // old-style keyname arm (bind.c:1803): malformed
                // shapes print their diagnostic (rubash#2873) and a
                // well-formed spec BINDS (rubash#2914).
                match crate::builtins::bind::parse_old_style_binding(&arg) {
                    crate::builtins::bind::OldStyleSpec::Diagnostic(diagnostic) => {
                        let _ = writeln!(stderr, "readline: {diagnostic}");
                    }
                    crate::builtins::bind::OldStyleSpec::Bind(parsed) => {
                        self.register_bind_entry(BindEntry {
                            keyseq: parsed.keyseq,
                            kind: bind_kind_of(parsed.spec),
                            keymap: keymap.clone(),
                        });
                    }
                    crate::builtins::bind::OldStyleSpec::Silent => {}
                }
                continue;
            }
            match crate::builtins::bind::parse_positional_binding(&arg) {
                Ok(parsed) => {
                    self.register_bind_entry(BindEntry {
                        keyseq: parsed.keyseq,
                        kind: bind_kind_of(parsed.spec),
                        keymap: keymap.clone(),
                    });
                }
                Err(err) => {
                    if let Some(readline_message) = err.readline_message {
                        let _ = writeln!(stderr, "readline: {readline_message}");
                    } else {
                        let _ = writeln!(stderr, "{prefix}bind: {}", err.message);
                        return_code = Some(1);
                    }
                }
            }
        }

        return_code.unwrap_or(0)
    }
}
