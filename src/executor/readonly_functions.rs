use super::*;

/// add_or_supercede for an ordered env pair list (variables.c
/// maybe_make_export_env): replace the value in place when the
/// name is already present (compared case-insensitively on
/// Windows, like its environment block), else append.
pub(in crate::executor) fn env_pair_supercede(
    pairs: &mut Vec<(String, String)>,
    name: String,
    value: String,
) {
    if let Some(slot) = pairs.iter_mut().find(|(existing, _)| {
        existing == &name || (cfg!(windows) && existing.eq_ignore_ascii_case(&name))
    }) {
        slot.1 = value;
        return;
    }
    pairs.push((name, value));
}

/// add_or_supercede accumulator with a name-to-slot index, so
/// composing a child environment stays one pass in the number of
/// pairs (rubash#4350: the linear-scan form of repeated
/// `env_pair_supercede` calls made child-env construction O(K^2) in
/// the exported-variable count -- ~37 ms per spawn at K=5000).
/// Semantics are exactly `env_pair_supercede`'s: a name already
/// present (compared case-insensitively on Windows, like its
/// environment block) has its value replaced in place, keeping the
/// first-seen name and position; a new name appends. The index key
/// is the name itself on Unix and its ASCII uppercase on Windows,
/// which partitions names into exactly the classes
/// `eq_ignore_ascii_case` compares equal.
struct EnvPairAccumulator {
    pairs: Vec<(String, String)>,
    slots: std::collections::HashMap<String, usize>,
}

impl EnvPairAccumulator {
    fn new() -> Self {
        Self {
            pairs: Vec::new(),
            slots: std::collections::HashMap::new(),
        }
    }

    fn supercede(&mut self, name: String, value: String) {
        let key = if cfg!(windows) {
            name.to_ascii_uppercase()
        } else {
            name.clone()
        };
        if let Some(&slot) = self.slots.get(&key) {
            self.pairs[slot].1 = value;
            return;
        }
        self.slots.insert(key, self.pairs.len());
        self.pairs.push((name, value));
    }

    fn into_pairs(self) -> Vec<(String, String)> {
        self.pairs
    }
}

impl Executor {
    pub(in crate::executor) fn execute_readonly(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<i32, ExecuteError> {
        if readonly_args_request_functions(&cmd.words[1..]) {
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            let status =
                self.execute_readonly_functions(&cmd.words[1..], &mut stdout, &mut stderr)?;
            self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
            // rubash#2117: the -f face's invalid option returns
            // EX_USAGE (GNU setattr.def via declare.def's function
            // face), which execute_cmd.c:4886-4888 marks
            // special_builtin_failed; this path's status vocabulary
            // has 2 only for that face.
            if status == crate::builtins::setattr::EX_USAGE {
                self.special_builtin_failed.set(true);
            }
            return Ok(status);
        }

        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        // GNU readonly.def shares declare.def's operand handling: a
        // `readonly name[sub]=value` subscript resolves under the same
        // ExpandedOnce (W_ASSIGNMENT -> ASS_NOEXPAND) rules.
        let (args, fatal_nounset) = match self.rewrite_declare_operand_subscripts(
            &cmd.words[1..],
            &cmd.word_metadata,
            "readonly",
        ) {
            Ok(pair) => pair,
            Err(()) => return Ok(1),
        };
        // GNU variables.c:3320 bind_variable_value → 2920-2937
        // make_variable_value: a `name=value` operand whose target carries
        // the integer attribute evaluates the RHS with evalexp (setattr.def
        // shares declare.def's operand handling) — `readonly int=100+42`
        // on an int local binds 142 (varenv25.sub). An evalexp failure
        // follows variables.c:2938-2944: print `readonly: <evalerror>`,
        // drop the failing operand and its successors, arm the DISCARD
        // abort, and fail the command.
        let (args, arith_eval_failure) = self.evaluate_integer_attribute_assignment_args(&args);
        if let Some(message) = &arith_eval_failure {
            if !message.is_empty() {
                writeln!(stderr, "{}readonly: {message}", self.error_prefix())?;
            }
            self.raise_evalerror_abort();
        }
        // rubash#2424: DIRSTACK operands route through the stack
        // setter door, exactly as in execute_declare — readonly.def
        // shares declare.def's operand handling and GNU's bind lands
        // in variables.c:1612 assign_dirstack, while the pure builtin
        // below would write the list into the mirror as a private
        // cell the stack never sees. Inside a function readonly's
        // operands are frame locals for ordinary variables, but the
        // dynamic DIRSTACK takes no readonly local shadow in GNU —
        // the bind lands on the global variable through the setter
        // and the readonly mark lands globally (probe: `readonly
        // DIRSTACK=(L1 L2)` in a function rewrites the live stack).
        // An actual `local DIRSTACK` shadow still owns the name via
        // the shadow check. Skipped in -p listing mode and while the
        // variable is already readonly (the builtin's gates own that
        // refusal). The bare name the router keeps lets the builtin
        // apply the readonly mark itself.
        let mut dirstack_failed = false;
        let args = if !args.iter().any(|arg| arg == "-p")
            && !self.dirstack_shadowed()
            && !is_marked_var(&self.shell_state.env_vars, READONLY_VARS, "DIRSTACK")
        {
            let (kept, _routed, failed, diagnostics) =
                self.route_declare_dirstack_operands(&args, &cmd.words[1..], "readonly", false);
            for line in &diagnostics {
                write!(stderr, "{line}")?;
            }
            dirstack_failed = failed;
            kept
        } else {
            args
        };
        // Named-access materialization, as in execute_declare.
        if super::declare_local::declare_words_name_dirstack(&cmd.words[1..])
            && !self.dirstack_shadowed()
        {
            self.sync_dirstack_cell();
        }
        // GNU builtin_error_prolog prefixes readonly reassignment diagnostics
        // with `this_command_name`; while a function body runs, that name is
        // the enclosing function (execute_cmd.c run_builtin sets it on the
        // function call and the body's assignment-word expansion runs before
        // the builtin resets it).
        let context_name = self
            .shell_state
            .function_name_stack
            .first()
            .map(String::as_str);
        let mut oob_word = None;
        let mut traced_assignments = Vec::new();
        // rubash#2973: same find_variable materialization as export —
        // `readonly RANDOM` draws the dynamic cell's value.
        if !args.iter().any(|arg| arg == "-p") {
            self.fire_dynamic_operand_lookups(&args);
        }
        // rubash#1569: the -p listing renders the bindings underneath
        // this command's own tempenv frame, never the tempvars.
        let underlay = self.tempenv_listing_underlay();
        let status = crate::builtins::setattr::readonly_with_io(
            args.iter().map(String::as_str),
            &mut self.shell_state.env_vars,
            &mut stdout,
            &mut stderr,
            context_name,
            &mut oob_word,
            Some(&mut traced_assignments),
            &underlay,
        )?;
        // GNU subst.c:3580: per-assignment xtrace lines, as in
        // execute_export (rubash#1340).
        self.xtrace_setattr_assignments(&traced_assignments);
        // rubash#616 (1a): `readonly -a name=(...)` rewrites the array mirror
        // inside the pure builtin — refresh the structured cell for
        // assignment operands (same mark-aware rule as export above, so the
        // assoc render of `readonly -A A=(...)` also re-syncs its cell).
        for arg in &args {
            if let Some((raw, _)) = arg.split_once('=') {
                let base = raw.trim_end_matches('+');
                let base = base.split('[').next().unwrap_or(base);
                if base.is_empty() {
                    continue;
                }
                if let Some(mirror) = self.shell_state.env_vars.get(base).cloned() {
                    if is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, base) {
                        sync_typed_assoc_storage(&mut self.shell_state.variables, base, &mirror);
                    } else {
                        sync_typed_indexed_storage(&mut self.shell_state.variables, base, &mirror);
                    }
                }
            }
        }
        // GNU err_badarraysub + any_failed (arrayfunc.c:804-809,
        // rubash#635): same nested-declare DISCARD as the export path
        // (subst.c:11169 bash_variable_assignment_error): bare
        // `<word>: bad array subscript`, no `readonly:` segment, list
        // aborted. Partial store already installed by the assign path.
        if let Some(word) = oob_word {
            writeln!(
                stderr,
                "{}{}: bad array subscript",
                self.diagnostic_prefix(),
                word
            )?;
            self.exit_code = 1;
            // Same eval-boundary class as execute_declare (rubash#637).
            self.evalerror_subscript_pending.set(true);
            self.raise_evalerror_abort();
            // Flush here: this early return skips the normal
            // buffered-output flush below (rubash#635).
            self.sync_posix_mode_if_assignment_operands(&args);
            self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
            if let Some(err) = fatal_nounset {
                return Err(err);
            }
            return Ok(1);
        }
        let status = if arith_eval_failure.is_some() || dirstack_failed {
            status.max(1)
        } else {
            status
        };
        // rubash#2117: same EX_USAGE mark as execute_export — GNU
        // setattr.def's invalid-option return (execute_cmd.c:4886-4888);
        // readonly's status vocabulary has the converted 2 only for
        // this face.
        if status == crate::builtins::setattr::EX_USAGE {
            self.special_builtin_failed.set(true);
        }
        // GNU execute_cmd.c:1004-1017 with the sh_invalidid/err_readonly
        // assignment class: in POSIX mode a non-interactive shell exits when
        // the special builtin readonly fails on an assignment (`readonly
        // 9bad=1`, `readonly ro3=2` on an existing readonly — oracle probes
        // both exit rc=1). Same dispatch-gate flag the export wrapper arms.
        if status != 0 && self.special_assignment_operand_failure(&args) {
            self.special_builtin_failed.set(true);
        }
        if status == 0 {
            self.sync_setattr_typed_assignments(cmd.words[1..].iter().map(String::as_str));
        }
        // PIPESTATUS cell-shape transitions for readonly's operands
        // (rubash#1363/#1364): a bare `readonly PIPESTATUS` before the
        // array materializes leaves a valueless cell the writer can
        // never fill; on a live array it changes nothing (the writer
        // ignores att_readonly). -p prints only.
        let print_requested = args.iter().any(|arg| {
            arg.len() > 1
                && arg.starts_with('-')
                && arg[1..].chars().all(|c| c.is_ascii_alphabetic())
                && arg[1..].contains('p')
        });
        if status == 0 {
            self.note_pipestatus_attribute_operands(&args, print_requested);
        }
        // A live readonly PIPESTATUS array prints in array form under
        // `readonly -p`, not the table's valueless line (rubash#1363).
        self.substitute_pipestatus_print_line(&mut stdout);
        // GNU variables.c:5820/6257-6266 sv_strict_posix: a readonly
        // bind of POSIXLY_CORRECT re-derives the mode (rubash#3661).
        self.sync_posix_mode_if_assignment_operands(&args);
        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
        if let Some(err) = fatal_nounset {
            return Err(err);
        }
        Ok(status)
    }

    pub(in crate::executor) fn execute_readonly_functions<W, E>(
        &mut self,
        args: &[String],
        stdout: &mut W,
        stderr: &mut E,
    ) -> io::Result<i32>
    where
        W: Write,
        E: Write,
    {
        // Same Diag-over-the-face's-stderr shape as the export face
        // (Stage-2 ④ Phase 4).
        let Some(row) = crate::executor::builtin_table::builtin_table_row("readonly") else {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "readonly row missing from BUILTIN_TABLE",
            ));
        };
        let mut diag = crate::executor::builtin_diag::Diag::new(row, stderr);
        let mut print = false;
        let operands: Vec<&str> = {
            let mut opt =
                crate::executor::builtin_opt::BuiltinOpt::new(row, args, &mut diag, false);
            loop {
                match opt.next() {
                    crate::executor::builtin_opt::OptEvent::Help => {
                        crate::builtins::help::print_builtin_help(row.name, stdout)?;
                        return Ok(2);
                    }
                    crate::executor::builtin_opt::OptEvent::End => break,
                    crate::executor::builtin_opt::OptEvent::Opt(c) => match c {
                        b'f' => {}
                        b'p' => print = true,
                        b'a' | b'A' => {}
                        // GNU setattr.def ATTROPTS includes `n`; for
                        // readonly the undo is silently disallowed
                        // (no-op here too — the face only marks).
                        b'n' => {}
                        _ => {}
                    },
                    crate::executor::builtin_opt::OptEvent::OptArg(_, _) => {}
                }
            }
            let operands: Vec<&str> = opt.operands().iter().map(String::as_str).collect();
            if diag.status() != 0 {
                diag.usage();
                diag.flush_with(|| self.diagnostic_prolog());
                return Ok(diag.status());
            }
            operands
        };

        if operands.is_empty() {
            // declare.def set_or_show_attributes(NULL, f|r): `readonly -f`
            // and `readonly -fp` both print each readonly function's full
            // definition followed by the `declare -fr NAME` attribute line.
            let mut names = marked_env_names(&self.shell_state.env_vars, READONLY_FUNCTIONS);
            names.sort();
            for name in names {
                if let Some(body) = self.shell_state.functions.get(&name) {
                    self.write_function_definition(&name, &body.commands, false, stdout)?;
                    writeln!(stdout, "declare -fr {name}")?;
                }
            }
            return Ok(0);
        }

        let mut status = 0;
        for name in operands.iter().copied() {
            let Some(body) = self.shell_state.functions.get(name) else {
                diag.free(format_args!("{name}: not a function"));
                status = 1;
                continue;
            };
            if print {
                self.write_function_definition(name, &body.commands, false, stdout)?;
                writeln!(stdout, "declare -fr {name}")?;
            }
            mark_env_name(&mut self.shell_state.env_vars, READONLY_FUNCTIONS, name);
        }
        diag.flush_with(|| self.diagnostic_prolog());

        Ok(status)
    }

    pub(in crate::executor) fn write_function_definition<W>(
        &self,
        name: &str,
        body: &[CommandNode],
        exported: bool,
        stdout: &mut W,
    ) -> io::Result<()>
    where
        W: Write,
    {
        // declare -f prints the stored command tree through the GNU
        // print_cmd.c port so it matches `type NAME` and upstream bash,
        // including the body kind and definition-level redirects.
        let info = self.shell_state.function_def_infos.get(name);
        let text = crate::parser::ast_print::multiline_function_def_text_with(
            name,
            body,
            info.and_then(|info| info.body_kind),
            info.map(|info| &info.def_redirects)
                .unwrap_or(&Default::default()),
        );
        writeln!(stdout, "{text}")?;
        // GNU setattr.def show_var_attributes: the definition prints
        // first, the `declare -fx NAME' attribute line follows it
        // (`export -pf`, `declare -pfx NAME`; rubash#1083).
        if exported {
            writeln!(stdout, "declare -fx {name}")?;
        }
        Ok(())
    }

    pub(in crate::executor) fn exported_function_env_pairs(&self) -> Vec<(String, String)> {
        let mut pairs = Vec::new();
        if self.shell_state.functions.is_empty() {
            return pairs;
        }
        for name in marked_env_names(&self.shell_state.env_vars, EXPORTED_FUNCTIONS) {
            let Some(body) = self.shell_state.functions.get(&name) else {
                continue;
            };
            let def_redirects = self
                .shell_state
                .function_def_infos
                .get(&name)
                .map(|info| &info.def_redirects)
                .unwrap_or(&crate::parser::ast_print::NO_DEF_REDIRECTS);
            pairs.push((
                exported_function_env_name(&name),
                crate::executor::function_body::function_export_value(body, def_redirects),
            ));
        }
        pairs
    }

    /// The child-environment composition as ordered pairs — the data
    /// form of [`Executor::apply_child_environment`], sharing this
    /// one body: the spawn path applies these pairs to its
    /// `Command`. Composition uses add_or_supercede
    /// semantics (variables.c maybe_make_export_env): a name already
    /// present is replaced in place, so the sequence of pairs this
    /// returns carries exactly the names and values the `Command`
    /// form sets, in the same order.
    pub(in crate::executor) fn compose_child_environment(&self) -> Vec<(String, String)> {
        let mut pairs = EnvPairAccumulator::new();
        // G-03 / rubash#4205: project the session environment view into
        // the child env FIRST, so the session overlays below override it
        // name-by-name. The view's tracked set
        // (local_helpers::shell_assignment_needs_session_env: the
        // PATH/HOME family, the locale family, and every __RUBASH_*
        // protocol name) is recorded on assignment precisely so child
        // processes can read it back — every other spawn surface honors
        // that transport (the respawn env_map bases start from the same
        // view — Executor::session_env_pairs). It used to be written
        // through to the real process environment; it now lives only in
        // this session's view, so a sibling session's writes can never
        // reach this session's children (nor this one's theirs).
        // This builder env_clear()s (the Command form), so without the
        // projection the tracked writes never reached plain external
        // commands (the multi-session harness caught a mirrored
        // __RUBASH_* probe invisible to the assigning session's
        // /usr/bin/env). TMPDIR stays out (set_session_env never records
        // it); __RUBASH_TRAP* keys stay out except the merged ignore set,
        // which the transport_inherited_ignores arm below re-adds in
        // child form — the same strip the respawn env_map applies.
        for (name, value) in self.session_env_pairs() {
            // rubash#2259: the invocation-classification keys
            // (INVOCATION_STATE_ENV_KEYS) never project. This session's
            // own writes never record them (the gate in local_helpers),
            // so this arm only fires on an inherited block polluted from
            // outside this lineage — a foreign parent's or an older
            // binary's copy must still not be handed to this session's
            // children: interactivity and its sibling shapes are
            // re-derived by every process itself.
            //
            // rubash#3049: `__RUBASH_*` names project only when THIS
            // session wrote them — the contract is "the session's own
            // mirrored assignments reach children" (G-03/ms_stopbleed),
            // and a session write is exactly what the view's write set
            // records. Everything else carrying the prefix is transport
            // RESIDUE: a respawned process's environ keeps the
            // serialized table state and spawn stamps of its own
            // fork-emulated birth, and re-projecting those to an exec'd
            // child crosses a boundary GNU never has (variables.c
            // make_env_array_from_var_list exports variables only) — the
            // residue's attribute lists made bats-exec-test's fresh
            // BATS_TEST_TAGS `declare -ar`, deadlocking bats-core test
            // #71 on its readonly assignment. The write-gated rule also
            // reproduces the rubash#2259 adjudication: a script's own
            // entry-stamped __RUBASH_SCRIPT_NAME is a recorded write and
            // keeps projecting, while an ambient foreign copy is
            // consumed (a recorded removal) at init and stays blocked.
            // Only the lineage root projects them: a fork copy shares the
            // root's view, but its spawns never projected the lineage's
            // writes (session_env_owner).
            // __RUBASH_CURRENT_LINE/__RUBASH_CURRENT_FILE are recorded
            // too, but they are AMBIENT frame stamps, not session
            // state — a per-line/per-source re-stamp is not an
            // assignment the session wants its children to inherit
            // (GNU's line_number/BASH_SOURCE are C globals that never
            // exist in environ), so they stay blocked on emission even
            // when the view has a set record (rubash#2259's
            // ambient_frame_stamps_do_not_reach_script_children arm).
            if name == "TMPDIR"
                || crate::executor::local_helpers::INVOCATION_STATE_ENV_KEYS
                    .contains(&name.as_str())
                || !crate::executor::local_helpers::shell_assignment_needs_session_env(&name)
                || (name.starts_with("__RUBASH_TRAP")
                    && name != crate::builtins::trap::TRAP_ORIG_IGNORES)
                || matches!(
                    name.as_str(),
                    "__RUBASH_CURRENT_LINE" | "__RUBASH_CURRENT_FILE"
                )
                || (name.starts_with("__RUBASH_")
                    && !(self.session_env_owner && self.session_env_wrote(&name)))
                || !is_valid_process_env(&name, &value)
            {
                continue;
            }
            let value = self.child_env_value(&name, &value);
            pairs.supercede(name, value);
        }
        for name in marked_env_names(&self.shell_state.env_vars, EXPORTED_VARS) {
            // GNU variables.c make_env_array_from_var_list: array and
            // associative variables never cross the child env boundary
            // (ARRAY_EXPORT off), exported attribute or not (rubash#534).
            if !is_exportable_env_name(&self.shell_state.env_vars, &name) {
                continue;
            }
            if let Some(value) = self.shell_state.env_vars.get(&name) {
                if is_valid_process_env(&name, value) {
                    let value = self.child_env_value(&name, value);
                    pairs.supercede(name, value);
                }
            }
        }
        for (name, value) in local_export_env_values(&self.shell_state.env_vars) {
            // The stash yields to a bound exported local — the env-vars
            // loop above already wrote the local's own value
            // (local_export_env_entry_applies, rubash#970).
            if !local_export_env_entry_applies(&self.shell_state.env_vars, &name) {
                continue;
            }
            if is_valid_process_env(&name, &value) {
                let value = self.child_env_value(&name, &value);
                pairs.supercede(name, value);
            }
        }
        // SIG_IGN dispositions cross the process boundary in GNU (fork);
        // the per-signal "" trap keys cannot survive a Windows environment
        // block, so the merged ignore set rides in the ORIG_IGN variable
        // (trap.c original_signals -> SIG_HARD_IGNORE in the child).
        let inherited_ignores =
            crate::builtins::trap::transport_inherited_ignores(&self.shell_state.env_vars);
        if !inherited_ignores.is_empty() {
            pairs.supercede(
                crate::builtins::trap::TRAP_ORIG_IGNORES.to_string(),
                inherited_ignores,
            );
        }
        // Propagate configured virtual shell roots across spawned child
        // processes (rubash#4742). Executor::set_shell_root and
        // set_machine_shell_root store these internal markers in
        // shell_state.env_vars without marking them exported (so they stay
        // out of `export -p` / `declare -x`); forwarding them here ensures
        // nested rubash / niu processes inherit the parent's virtual-root
        // resolution and argv translation.
        for name in ["__RUBASH_SHELL_ROOT", "__RUBASH_MACHINE_SHELL_ROOT"] {
            if let Some(value) = self.shell_state.env_vars.get(name) {
                if !value.trim().is_empty() && is_valid_process_env(name, value) {
                    pairs.supercede(name.to_string(), value.clone());
                }
            }
        }
        for (name, value) in crate::executor::path::required_windows_child_environment_pairs(
            &self.shell_state.env_vars,
        ) {
            pairs.supercede(name, value);
        }
        for (name, value) in self.exported_function_env_pairs() {
            pairs.supercede(name, value);
        }
        // rubash#4446: when this spawn leaves a fabricated fork level
        // (bashpid_value != the real pid: an in-process subshell,
        // command-substitution, or pipeline-stage layer), stamp the
        // layer's emulated pid as the child's $PPID. The child's real
        // getppid() names this one hosting process for every layer;
        // the stamp lets a child shell report the layer that logically
        // spawned it, validated against the real spawner pid at the
        // child's startup (ppid_startup_value). Top-level spawns
        // (layer pid == real pid) need no stamp: getppid already
        // names the layer.
        let real_pid = std::process::id();
        let layer_pid = self.bashpid_value();
        if layer_pid != real_pid {
            pairs.supercede(
                SPAWN_PPID_KEY.to_string(),
                format!("{layer_pid}:{real_pid}"),
            );
        }
        pairs.into_pairs()
    }

    /// Populate `process` from an already-composed environment pair list,
    /// applying the Windows native-child path conversion (`external_env_value`,
    /// rubash#4064/#5186) when `program` is a native Windows executable.
    pub(in crate::executor) fn apply_external_child_pairs(
        &self,
        process: &mut Command,
        program: &std::path::Path,
        #[cfg_attr(not(windows), allow(unused_mut))] mut pairs: Vec<(String, String)>,
    ) {
        #[cfg(windows)]
        {
            let mut effective_env = self.shell_state.env_vars.clone();
            for (k, v) in &pairs {
                effective_env.insert(k.clone(), v.clone());
            }
            if crate::executor::path::external_child_uses_native_env(program, &effective_env) {
                for (name, value) in &mut pairs {
                    *value = crate::executor::path::external_env_value(name, value, &effective_env);
                }
            }
        }
        #[cfg(not(windows))]
        let _ = program;
        process.env_clear();
        for (name, value) in pairs {
            process.env(
                name,
                crate::executor::substitution_metadata::env_value_to_os_string(&value),
            );
        }
    }

    pub(in crate::executor) fn child_env_value(&self, name: &str, value: &str) -> String {
        if cfg!(windows) && name.eq_ignore_ascii_case("PATH") {
            return shell_path_to_process(value, &self.shell_state.env_vars);
        }
        if cfg!(windows) && name == "TMPDIR" {
            // unixwin/niubash#162: an exported TMPDIR must cross the child
            // boundary in Windows-native form (drive letter, forward slashes
            // so script children can re-parse it without backslash escapes —
            // docs/issue329-path-form-policy-analysis.md FFmpeg corollary).
            // The previous slash-drive `/c/...` form is not a Windows path:
            // foreign children that prefer TMPDIR over TEMP/TMP (Bun-compiled
            // executables, e.g. the opencode TUI) resolve it drive-relative,
            // the bunfs `B:` extraction then fails, and dlopen falls back to
            // the virtual `B:/~BUN/root/...` path — ERROR_MOD_NOT_FOUND 126.
            // Same boundary contract as the PATH branch above
            // (shell_path_to_process): shell display form inside, process
            // form outside. `/tmp` maps to the real temp backing dir via
            // shell_path_to_windows, so an exported POSIX TMPDIR stays
            // usable too.
            return shell_path_to_windows(value, &self.shell_state.env_vars)
                .to_string_lossy()
                .replace('\\', "/");
        }
        // GNU variables.c:4850 make_env_array_from_var_list copies raw cell
        // bytes verbatim. Keep raw-byte marker pairs intact here so the
        // `OsString` / `CString` child boundary (`env_value_to_os_string` /
        // `env_entry_c_bytes`) decodes them directly to raw bytes without
        // widening `0xFF` to `U+00FF` (`0xC3 0xBF`, rubash#3965).
        value.to_string()
    }
}
