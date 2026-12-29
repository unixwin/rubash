//! `bind` builtin execution and the host-facing bind -x runner.
//!
//! GNU ownership: builtins/bind.def bind_builtin (option grammar and
//! dispatch order) + bashline.c:4593 bash_execute_unix_command (the
//! READLINE_LINE/READLINE_POINT/READLINE_MARK protocol around the
//! command execution) + bashline.c:4850 bind_keyseq_to_unix_command
//! (registration). The pure parsing/listing half lives in
//! [`crate::builtins::bind`]; this file holds the stateful half.
//!
//! reedline-upstream list (wt100 matrix rows that stay open because the
//! HOST line editor must implement the behavior — the engine side of
//! each is done here): multi-key sequences beyond what a host's key
//! parser accepts; and APPLYING the readline variable table's behavior
//! inside an editor (`editing-mode`/`keymap` are consumed by hosts
//! today; the rest of the 48-variable table is a data plane hosts read,
//! not an emulation). The `-p`/`-P`/`-l`/`-q` faces report GNU's full
//! tables (rubash#2338: the 176-name funmap and the per-keymap default
//! binding tables in [`crate::builtins::bind`]) over the effective map
//! the registry computes — what a host can DELIVER for a given function
//! stays the host's own concern, exactly as a GNU shell with a
//! different readline build would report its own map.

use std::io::Write;

use crate::parser::CommandNode;
use crate::shell::bind_registry::{BindEntry, BindKind};

use super::{ExecuteError, Executor};

/// Result of running a `bind -x` command on a keypress
/// (bashline.c:4593-4707). `line`/`point`/`mark` are the READLINE_*
/// variables read back after the command; `None` means the command left
/// them unset, which GNU treats as "keep the editor state as it was"
/// (bashline.c:4692-4700 only consults the variables when present).
/// READLINE_POINT/READLINE_MARK are CHARACTER offsets
/// (bashline.c:4540 readline_get_char_offset uses MB_STRLEN), clamped to
/// [0, buffer length] on read-back (readline_set_char_offset).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BindXRunOutcome {
    pub line: Option<String>,
    pub point: Option<usize>,
    pub mark: Option<usize>,
    /// The command's exit status. GNU redraws the edit line
    /// unconditionally when it is 124 (bashline.c:4701-4706 comment);
    /// hosts that always repaint after a widget can ignore it.
    pub status: i32,
    /// niubash#977: true when this run was unwound by an UNTRAPPED
    /// SIGINT — the foreground job died by SIGINT and the list
    /// threw to the top-level reader, discarding the rest of the
    /// command (GNU jobs.c:3316 waitchld ADDINTERRUPT). The
    /// verdict is recorded by the engine at the unit's
    /// unwind-capture point (the Q6 arm B unit signal-discard
    /// record, noted where the source driver classifies the
    /// unwind); `status` alone cannot carry it, because a discard
    /// and an ordinary failure share statuses. A trapped SIGINT
    /// (the trap runs and the list continues) and an ignored one
    /// (a no-op) both leave this false, as does normal completion
    /// and an `exit` jump. Hosts discard the edit line when it is
    /// true (and settle `$?` from the status per their own
    /// contract).
    pub interrupted: bool,
}

#[derive(Debug, Default, Clone)]
struct BindFlags {
    list_functions: bool,
    dump_readable: bool,
    dump_plain: bool,
    vars_readable: bool,
    vars_plain: bool,
    macros_readable: bool,
    macros_plain: bool,
    register_execute: bool,
    list_execute: bool,
    file: Option<String>,
    query: Option<String>,
    unbind_function: Option<String>,
    keymap: Option<String>,
    remove: Option<String>,
    execute_spec: Option<String>,
}

impl Executor {
    pub(in crate::executor) fn execute_bind(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<i32, ExecuteError> {
        let args: Vec<String> = cmd.words[1..].to_vec();
        // bind.def:122-123 warns before the listings and query_bindings.
        // Keep both descriptors in write order when the caller merges them.
        let log = super::trap_stack_builtins::OrderedOutputLog::new();
        let prefix = self.diagnostic_prefix();
        let line_editing_enabled = self.invocation_interactive();
        let status = self.bind_dispatch(
            &args,
            line_editing_enabled,
            &prefix,
            &mut log.stdout_writer(),
            &mut log.stderr_writer(),
        );
        self.write_buffered_builtin_output_chunks(cmd, &log)?;
        Ok(status)
    }

    /// bind.def:122-131 — the bind prologue, shared by the handler
    /// and the `--help` gate (rubash#3340): the line-editing warning
    /// prints first, then initialize_readline runs ONCE per process
    /// (bashline.c:278 bash_readline_initialized) — on the first
    /// `bind` invocation in ANY shell mode, which is what makes
    /// $INPUTRC/~/.inputrc apply to `bind -v` even under `-c` (GNU
    /// probe: INPUTRC + `bash --norc -c 'bind -v'` shows the file's
    /// variables). Both run BEFORE the option scan (CASE_HELPOPT at
    /// bind.def:191), so the gate replays this prologue before the
    /// long help — otherwise `bind --help` in a non-interactive
    /// shell loses its warning.
    pub(in crate::executor) fn bind_pre_help_prologue(
        &mut self,
        line_editing_enabled: bool,
        prefix: &str,
        stderr: &mut impl Write,
    ) {
        if !line_editing_enabled {
            let _ = writeln!(stderr, "{prefix}bind: warning: line editing not enabled");
        }
        if !self.bind_registry().borrow().readline_initialized {
            self.initialize_readline();
        }
    }

    /// bind.def:114 bind_builtin. Dispatch order mirrors the C: listings
    /// (-l/-p/-P/-s/-S/-v/-V), then -f, then -q/-u/-r, then -x, then -X,
    /// then the remaining arguments as inputrc-form bindings
    /// (bind.def:229-330).
    fn bind_dispatch(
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

    /// internal_getopt port for bind's option string
    /// `"lvpVPsSXf:q:u:m:r:x:"` (bind.def:164). Bundled short options are
    /// allowed; option arguments may be attached (`-x'...'`) or separate.
    fn parse_bind_options(
        &self,
        args: &[String],
        flags: &mut BindFlags,
        stderr: &mut impl Write,
    ) -> Result<(), i32> {
        let prefix = self.diagnostic_prefix();
        let mut index = 0;
        while let Some(arg) = args.get(index) {
            if arg == "--" {
                return Ok(());
            }
            if !arg.starts_with('-') || arg == "-" {
                return Ok(());
            }
            let chars: Vec<char> = arg[1..].chars().collect();
            let mut offset = 0;
            while offset < chars.len() {
                let option = chars[offset];
                let takes_value = matches!(option, 'f' | 'q' | 'u' | 'm' | 'r' | 'x');
                match option {
                    'l' => flags.list_functions = true,
                    'p' => flags.dump_readable = true,
                    'P' => flags.dump_plain = true,
                    'v' => flags.vars_readable = true,
                    'V' => flags.vars_plain = true,
                    's' => flags.macros_readable = true,
                    'S' => flags.macros_plain = true,
                    'X' => flags.list_execute = true,
                    'f' | 'q' | 'u' | 'm' | 'r' => {}
                    // -x both sets the flag and takes a value; the value
                    // consumption below handles the argument.
                    'x' => flags.register_execute = true,
                    other => {
                        let _ = writeln!(stderr, "{prefix}bind: -{other}: invalid option");
                        let _ = crate::builtins::bind::write_usage(stderr);
                        return Err(2);
                    }
                }
                if takes_value {
                    let rest: String = chars[offset + 1..].iter().collect();
                    let value = if !rest.is_empty() {
                        rest
                    } else {
                        index += 1;
                        match args.get(index) {
                            Some(value) => value.clone(),
                            None => {
                                let _ = writeln!(
                                    stderr,
                                    "{prefix}bind: -{option}: option requires an argument"
                                );
                                let _ = crate::builtins::bind::write_usage(stderr);
                                return Err(2);
                            }
                        }
                    };
                    match option {
                        'f' => flags.file = Some(value),
                        'q' => flags.query = Some(value),
                        'u' => flags.unbind_function = Some(value),
                        'm' => flags.keymap = Some(value),
                        'r' => flags.remove = Some(value),
                        'x' => flags.execute_spec = Some(value),
                        _ => unreachable!("takes_value set covers these"),
                    }
                    break;
                }
                offset += 1;
            }
            index += 1;
        }
        Ok(())
    }
}

mod registry_and_runner;
use registry_and_runner::{bind_kind_of, collect_positional, same_keymap};
