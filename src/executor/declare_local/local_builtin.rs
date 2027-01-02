use super::*;

impl Executor {
    pub(in crate::executor) fn execute_local(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<i32, ExecuteError> {
        if self.try_plain_bind(cmd, true) {
            return Ok(0);
        }
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        // rubash#2974: a nameless `local -F` renders the frame's
        // locals with nodefs set (declare.def's local branch passes
        // nodefs to show_local_var_attributes); the values are
        // stripped from the rendered listing at the flush below.
        // The scan is the row's own machine now (declare_option_scan);
        // GNU declare.def's `case 'F'` raises nodefs for either sign
        // (`nodefs++` runs unconditionally, before att_function is
        // split into flags_on/flags_off), so the letter alone
        // decides here.
        let nodefs_listing = cmd.words[1..]
            .iter()
            .any(|w| (w.starts_with('-') || w.starts_with('+')) && w.contains('F'))
            && !declare_invocation_has_operands(&cmd.words[1..])
            && builtin_table_row("declare").is_some_and(|row| {
                declare_option_scan(row, &cmd.words[1..])
                    .0
                    .iter()
                    .any(|(letter, _)| *letter == 'F')
            });
        // GNU declare.def local_builtin catches a STRAIGHT `local
        // --help' (first word) before checking function context, while
        // `--help` after other options (`local -a --help`) reaches the
        // context check first — outside a function that reports "can
        // only be used in a function", inside one the getopt scan
        // reports Help before any operand processing. The pre-core
        // local logic below (frame save, -p missing-name reports,
        // substring option detectors) must not run for either Help
        // shape, so both route straight to the core, whose BuiltinOpt
        // emits the Help (and reports an earlier invalid letter, e.g.
        // `local -97 --help`, in scan order).
        let straight_help = cmd.words.get(1).is_some_and(|word| word == "--help");
        let region_help = local_args_request_help(&cmd.words[1..]);
        let (status, final_args, fatal_nounset) = if straight_help
            || (region_help && self.shell_state.function_depth != 0)
        {
            // Route straight to the core, whose BuiltinOpt emits the
            // Help (and reports an earlier invalid letter, e.g.
            // `local -97 --help` inside a function, in scan order).
            let Some(row) = crate::executor::builtin_table::builtin_table_row("local") else {
                return Ok(2);
            };
            let mut diag = crate::executor::builtin_diag::Diag::new(row, &mut stderr);
            let prolog = self.diagnostic_prolog_parts();
            let dynamic_set_views = self.dynamic_set_views();
            let underlay = crate::shell::var_table::TempenvListingUnderlay::new();
            let mut oob_word = None;
            let mut written_hints = crate::builtins::declare::WrittenOperandHints::default();
            let status = crate::builtins::declare::execute_with_io_named_in_context(
                "local",
                &cmd.words[1..],
                &mut self.shell_state.env_vars,
                &mut stdout,
                &mut diag,
                &prolog,
                true,
                &[],
                &[],
                &dynamic_set_views,
                &|| {
                    Self::render_function_set_views(
                        &self.shell_state.functions,
                        &self.shell_state.function_def_infos,
                    )
                },
                &underlay,
                &mut oob_word,
                &mut written_hints,
            )?;
            diag.flush_with(|| prolog.build(&self.shell_state.env_vars));
            (status, Vec::new(), None)
        } else if self.shell_state.function_depth == 0 {
            writeln!(
                stderr,
                "{}local: can only be used in a function",
                self.diagnostic_prefix()
            )?;
            (1, Vec::new(), None)
        } else if let Err(option) = validate_local_options(&cmd.words[1..]) {
            writeln!(
                stderr,
                "{}local: -{option}: invalid option",
                self.diagnostic_prefix()
            )?;
            writeln!(stderr, "local: usage: local [option] name[=value] ...")?;
            (2, Vec::new(), None)
        } else if declare_has_function_option(&cmd.words[1..])
            && declare_invocation_has_operands(&cmd.words[1..])
        {
            // rubash#2582: GNU's local is declare_internal in a local
            // context (declare.def), so `-f`/`-F` take the SAME
            // function-listing path as `declare -f` — the route
            // execute_declare_command takes via this same scan. The
            // generic variable path below ends in the builtins::declare
            // scanner, whose letter table has no f/F (it never sees
            // them on the declare route), so `local -f g` was rejected
            // there after validate_local_options had accepted it.
            // rubash#2974: the divert requires NAME operands — GNU's
            // declare.def checks list_function_p only on the operand
            // path; a NAMELESS `local -f`/`-F` takes the local-variable
            // branch (show_local_var_attributes, nodefs for -F) and
            // prints the frame's locals, never function definitions.
            let status =
                self.execute_declare_functions("local", &cmd.words[1..], &mut stdout, &mut stderr)?;
            (status, Vec::new(), None)
        } else if declare_args_request_print(&cmd.words[1..])
            && !local_operands(&cmd.words[1..]).is_empty()
        {
            // rubash#3529: `local -p NAME...` is one in-order walk over
            // the operands (declare.def:389-406 ->
            // setattr.def:555 show_localname_attributes); see
            // execute_local_print_operands.
            let written_args = self.expand_declare_assignment_args(&cmd.words[1..]);
            let Ok((args, fatal_nounset)) =
                self.rewrite_declare_operand_subscripts(&written_args, &cmd.word_metadata, "local")
            else {
                return Ok(1);
            };
            let mut written_hints = declare_written_operand_hints(&written_args, &args);
            let status = self.execute_local_print_operands(
                &args,
                &mut written_hints,
                &mut stdout,
                &mut stderr,
            )?;
            (status, args, fatal_nounset)
        } else {
            let written_args = self.expand_declare_assignment_args(&cmd.words[1..]);
            let Ok((mut args, fatal_nounset)) =
                self.rewrite_declare_operand_subscripts(&written_args, &cmd.word_metadata, "local")
            else {
                return Ok(1);
            };
            let mut written_hints = declare_written_operand_hints(&written_args, &args);
            // Same variables.c:2920-2944 rule as execute_declare: an
            // integer-RHS evalexp failure prints `local: <evalerror>`,
            // drops the failing operand and its successors, and arms the
            // DISCARD abort for the rest of the command list.
            let mut arith_eval_failure = None;
            if declare_args_request_integer(&args) && !declare_args_request_print(&args) {
                let (evaluated, failure) = self.evaluate_declare_integer_assignment_args(&args);
                args = evaluated;
                arith_eval_failure = failure;
            }
            if let Some(message) = &arith_eval_failure {
                if !message.is_empty() {
                    writeln!(stderr, "{}local: {message}", self.error_prefix())?;
                }
                self.raise_evalerror_abort();
            }
            // GNU declare.def:443-455: a bare `-` operand creates a local `-`
            // variable whose value is the current `set -o` option bitmap;
            // pop_var_context applies it through set_current_options
            // (variables.c:5271-5275). Outside -p mode the operand is handled
            // here and stripped — the declare parser would treat it as a flag
            // bundle. In -p mode it stays for show_localname_attributes.
            let mut had_dash_operand = false;
            if !declare_args_request_print(&args) && args.iter().any(|arg| arg == "-") {
                had_dash_operand = true;
                // "no duplicate instances" (declare.def:451): a second
                // `local -` in the same frame keeps the first snapshot.
                if self
                    .shell_state
                    .local_var_scopes
                    .last()
                    .is_none_or(|scope| !scope.contains_key("-"))
                {
                    self.save_frame_local_name("-");
                    let bitmap = self.current_options_bitmap();
                    self.shell_state
                        .env_vars
                        .insert("-".to_string(), bitmap.clone());
                    let _ = self.shell_state.variables.set_scalar("-", bitmap);
                }
                args.retain(|arg| arg != "-");
            }
            let mut dash_printed = false;
            // GNU local / local -p with no name arguments prints ONLY the
            // variables declared local to the current function frame (sorted,
            // declare -- form) -- never the whole variable table. Rewrite
            // the args so the shared declare printer renders just those names.
            // `local_operands` (not `local_names`): `local -- -p` HAS an
            // operand (`-p`, an invalid name) and must reach declare's
            // `not a valid identifier` diagnostic, not the list branch
            // (rubash#1377).
            if !had_dash_operand && local_operands(&args).is_empty() {
                if let Some(err) = fatal_nounset {
                    self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                    return Err(err);
                }
                let local_names: Vec<String> = self
                    .shell_state
                    .local_var_scopes
                    .last()
                    .map(|scope| {
                        scope
                            .keys()
                            .filter(|name| !name.starts_with("__RUBASH_"))
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default();
                let local_names = {
                    let mut names = local_names;
                    names.sort();
                    names
                };
                if local_names.is_empty() {
                    // No locals declared in this frame: GNU prints nothing.
                    self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
                    return Ok(0);
                }
                // GNU setattr.def:375-378: the `-` local prints as `local -`,
                // not a declare-style assignment line.
                let mut local_names = local_names;
                if let Some(position) = local_names.iter().position(|name| name == "-") {
                    local_names.remove(position);
                    writeln!(stdout, "local -")?;
                    dash_printed = true;
                }
                if !local_names.is_empty() {
                    args.clear();
                    args.push("-p".to_string());
                    args.extend(local_names);
                } else {
                    args.clear();
                }
            }
            // GNU variables.c:2651-2665 (make_local_variable): readonly
            // global bindings reject local creation — drop those operands
            // before the frame save so neither a local nor an assignment
            // happens (declare.def:669-673 any_failed + NEXT_VARIABLE).
            let local_blocked: Vec<String> = if !declare_args_request_print(&args) {
                self.global_readonly_local_blocks(&args)
            } else {
                Vec::new()
            };
            if !local_blocked.is_empty() {
                args.retain(|arg| {
                    local_assignment_name(arg)
                        .is_none_or(|name| !local_blocked.iter().any(|b| b == name))
                });
            }
            // GNU variables.c:2654-2665 (make_local_variable): an
            // att_noassign operand may not be made local — dropped
            // with the "variable may not be assigned value" diagnostic
            // and any_failed status, like the readonly block above.
            // Unlike the readonly twin this IS gated on -g: with -g no
            // local is made and the global bind is a silent swallow in
            // GNU, while a readonly -g bind still prints err_readonly
            // (rubash#2369).
            let noassign_blocked: Vec<(String, String)> =
                if !declare_args_request_print(&args) && !declare_args_force_global(&args) {
                    self.global_noassign_local_blocks(&args)
                } else {
                    Vec::new()
                };
            if !noassign_blocked.is_empty() {
                args.retain(|arg| {
                    local_assignment_name(arg)
                        .is_none_or(|name| !noassign_blocked.iter().any(|(b, _)| b == name))
                });
            }
            // GNU builtins/declare.def (local is declare with
            // variable_context forced): `-g` suppresses the local creation
            // and makes the builtin operate on the global variable
            // (declare.def's -g handling in variable context). rubash#1471:
            // execute_local used to localize every operand even with -g,
            // so `local -g V=1` inside a function created a plain local
            // that vanished at return. Mirror execute_declare: skip the
            // frame save under -g and bracket the builtin call with the
            // global-declare unshadow/restore pair so a same-named OUTER
            // local stays in view for reads while the write lands on the
            // global cell.
            let force_global = declare_args_force_global(&args);
            let mut frame_locals: Vec<String> = Vec::new();
            if !declare_args_request_print(&args) && !force_global {
                let prefix_assignment_names = cmd
                    .assignment_keys()
                    .map(|name| assignment_name_and_append(name).0.to_string())
                    .collect::<Vec<_>>();
                let scope_keys_before_save: Vec<String> = self
                    .shell_state
                    .local_var_scopes
                    .last()
                    .map(|scope| scope.keys().cloned().collect())
                    .unwrap_or_default();
                let mut pre_existing: Vec<String> = scope_keys_before_save.clone();
                // Same tempenv visibility as the declare path above: names
                // bound by `name=value cmd` are live at this context.
                pre_existing.extend(self.tempenv_names.iter().cloned());
                frame_locals.clone_from(&pre_existing);
                self.save_local_names(&args);
                self.promote_tempenv_locals(
                    &args,
                    &prefix_assignment_names,
                    &scope_keys_before_save,
                );
                if !local_args_request_inherit(&args) {
                    self.initialize_non_inherited_locals(
                        &args,
                        &prefix_assignment_names,
                        &pre_existing,
                    );
                }
            }
            // GNU declare.def:565 uses variable_context to decide between the
            // global-scope self-reference error and the function-scope
            // circular-reference warning; local always runs in a function, so
            // `local -n a=$1` with a=$1 warns and continues.
            for name in &local_blocked {
                writeln!(
                    stderr,
                    "{}local: {name}: readonly variable",
                    self.diagnostic_prefix()
                )?;
            }
            for (_, display) in &noassign_blocked {
                writeln!(
                    stderr,
                    "{}local: {display}: variable may not be assigned value",
                    self.diagnostic_prefix()
                )?;
            }
            // rubash#1471: under -g, unshadow same-named outer locals for
            // the duration of the builtin call (the declare path's
            // begin/finish pair); a no-op vec when -g is absent.
            let global_local_values = if force_global {
                self.begin_global_declare_for_local_names(&args)
            } else {
                Vec::new()
            };
            let (status, builtin_status) = if local_names(&args).is_empty()
                && (had_dash_operand
                    || dash_printed
                    || !local_blocked.is_empty()
                    || !noassign_blocked.is_empty())
            {
                (
                    if local_blocked.is_empty() && noassign_blocked.is_empty() {
                        0
                    } else {
                        1
                    },
                    0,
                )
            } else {
                // GNU variables.c:1393-1408 assign_random: RANDOM is
                // INIT_DYNAMIC_VAR with assign_random, so a declare/typeset
                // bind reseeds the generator exactly like a plain
                // `RANDOM=<n>` assignment (rubash#541's declare -p getter
                // read exposed the missing seed as a shifted exp.tests
                // ${#RANDOM} sequence). rubash#2720: a `local` bind is a
                // plain cell — the dynamic hooks run only for -g.
                self.apply_declare_dynamic_hooks(&args, false);
                // The views are consumed only by -p's dynamic render; a
                // non-print declare must not draw (RANDOM's getter advances
                // the generator on every read — GNU declare -p draws once,
                // a plain declare draws never).
                let print_requested = declare_args_request_print(&args);
                let dynamic_views: Vec<crate::builtins::declare::DynamicDeclarationView> =
                    if print_requested {
                        args.iter()
                            .filter(|arg| !arg.starts_with('-') && !arg.starts_with('+'))
                            .filter_map(|arg| {
                                let name = arg.split('=').next().unwrap_or(arg);
                                self.dynamic_view(name)
                            })
                            .collect()
                    } else {
                        Vec::new()
                    };
                let mut oob_word = None;
                let listing = args
                    .iter()
                    .all(|arg| arg.starts_with('-') || arg.starts_with('+'));
                // rubash#1569: same listing underlay as declare (listings only).
                let underlay = if listing {
                    self.tempenv_listing_underlay()
                } else {
                    crate::shell::var_table::TempenvListingUnderlay::new()
                };
                let dynamic_set_views = if listing {
                    self.dynamic_set_views()
                } else {
                    Vec::new()
                };
                // Same A3-R1 sink binding as the declare route above.
                let Some(row) = crate::executor::builtin_table::builtin_table_row("local") else {
                    return Ok(2);
                };
                let mut diag = crate::executor::builtin_diag::Diag::new(row, &mut stderr);
                let prolog = self.diagnostic_prolog_parts();
                let builtin_status = crate::builtins::declare::execute_with_io_named_in_context(
                    "local",
                    &args,
                    &mut self.shell_state.env_vars,
                    &mut stdout,
                    &mut diag,
                    &prolog,
                    true,
                    &frame_locals,
                    &dynamic_views,
                    &dynamic_set_views,
                    &|| {
                        Self::render_function_set_views(
                            &self.shell_state.functions,
                            &self.shell_state.function_def_infos,
                        )
                    },
                    &underlay,
                    &mut oob_word,
                    &mut written_hints,
                )?;
                diag.flush_with(|| prolog.build(&self.shell_state.env_vars));
                let status = if local_blocked.is_empty() && noassign_blocked.is_empty() {
                    builtin_status
                } else {
                    builtin_status.max(1)
                };
                // The evalerror DISCARD fails the whole local command (GNU
                // $? = 1) even when the surviving prefix operands bound.
                let status = if arith_eval_failure.is_some() {
                    status.max(1)
                } else {
                    status
                };
                // GNU err_badarraysub + any_failed (arrayfunc.c:804-809,
                // rubash#635): an out-of-range subscript aborts the whole
                // local command with the bare report_error diagnostic (no
                // `local:` segment). Partial store already installed by the
                // assign path; the `builtin_status == 0` gate below then
                // skips the scalar-shadow pass, and the pending abort ends
                // the list like the assignment route does.
                if let Some(word) = oob_word {
                    writeln!(
                        stderr,
                        "{}{}: bad array subscript",
                        self.error_prefix(),
                        word
                    )?;
                    self.exit_code = 1;
                    // Same eval-boundary class as execute_declare (rubash#637).
                    self.evalerror_subscript_pending.set(true);
                    self.raise_evalerror_abort();
                    // The assign path installed the PARTIAL store in the
                    // mirror (GNU arrayfunc.c:913-932 binds the elements
                    // before the bad subscript into the one array object),
                    // so re-sync the typed cell from that mirror before the
                    // command-boundary verifier runs — the same step
                    // execute_declare's abort path performs (rubash#1719).
                    crate::builtins::declare::sync_typed_assignments(
                        &args,
                        &self.shell_state.env_vars,
                        &mut self.shell_state.variables,
                    );
                    (1, 1)
                } else {
                    (status, builtin_status)
                }
            };
            if builtin_status == 0 {
                // Plain scalar locals must shadow the outer value in the typed
                // owner as well: parameter expansion reads shell_state.variables
                // first, so `local OPTERR=1` inside a function has to replace the
                // stale global there (getopts5.sub: getop must print OPTERR=1,
                // and the frame restore in restore_function_locals puts the
                // saved outer value back).
                for arg in &args {
                    let Some((raw_name, _)) = arg.split_once('=') else {
                        continue;
                    };
                    let name = raw_name.strip_suffix('+').unwrap_or(raw_name);
                    let (base, _) = assignment_name_and_append(name);
                    if is_marked_var(&self.shell_state.env_vars, ARRAY_VARS, base)
                        || is_marked_var(&self.shell_state.env_vars, ASSOC_VARS, base)
                        || is_marked_var(&self.shell_state.env_vars, NAMEREF_VARS, base)
                    {
                        continue;
                    }
                    match self.shell_state.env_vars.get(base) {
                        Some(value) => match self.shell_state.variables.get_mut(base) {
                            Some(variable) => {
                                variable.value = crate::shell::ShellValue::Scalar(value.clone());
                            }
                            None => {
                                let _ = self.shell_state.variables.set_scalar(base, value.clone());
                            }
                        },
                        None => {
                            self.shell_state.variables.remove(base);
                        }
                    }
                }
            }
            // rubash#1719: the scalar-shadow pass above skips array and
            // assoc operands outright, and nothing else in execute_local
            // re-synced their typed cells — the builtin wrote the new
            // binding into the mirror only, so a cell installed by an
            // intervening plain assignment (or append / element write)
            // stayed stale and shadowed the new binding (debug builds
            // panicked in verify_typed_cells; the oh-my-bash module
            // loader re-declares `local -a locations=()` per module in
            // its while loop, after a case-branch plain assignment had
            // created the cell). GNU has ONE variable object per name:
            // declare.def:261 declare_internal binds through
            // variables.c:2579 make_local_variable and variables.c:3225
            // bind_variable, and every read consults that same object.
            // The typed/mirror split is ours, so a mirror write must
            // sync or drop the cell (the storage.rs contract) — perform
            // the same post-bind sync execute_declare performs.
            // This must also run when the command FAILED on a sibling
            // operand (rubash#2462): the builtin installed the partial
            // binds in the mirror (arrayfunc.c binds per operand;
            // any_failed only sets the status), and a stale cell
            // panics the command-boundary verifier on the next read.
            // The oob branch above already synced once; the call is
            // idempotent.
            crate::builtins::declare::sync_typed_assignments(
                &args,
                &self.shell_state.env_vars,
                &mut self.shell_state.variables,
            );
            // rubash#2944: the execute_declare allexport post-pass above
            // has no counterpart for local in GNU terms either — local IS
            // declare_internal with the context forced (builtins/
            // declare.def local_builtin), so a valued scalar operand binds
            // through bind_variable_value (variables.c:3366-3367) and
            // mark_modified_vars applies exactly as for declare. Mirror
            // the declare pass with the bind shapes local actually
            // performs: a VALUE is required (a valueless local is
            // make_local_variable only — no bind, no mark), an -a/-A
            // invocation creates through make_new_array_variable /
            // make_new_assoc_variable (variables.c:2798/2851 — no mark),
            // a subscript operand binds an element (assign_array_element
            // — no mark), and a compound value converts through
            // do_compound_assignment (subst.c:3441 — no mark).
            if status == 0 {
                let array_creation_invocation = declare_invocation_sets_array_attribute(&args);
                if !array_creation_invocation
                    && crate::builtins::set::shell_option_enabled(
                        &self.shell_state.env_vars,
                        "allexport",
                    )
                {
                    for arg in &args {
                        if arg.starts_with('-') || arg.starts_with('+') {
                            continue;
                        }
                        let Some((raw_name, value)) = arg.split_once('=') else {
                            continue;
                        };
                        if raw_name.contains('[') || value.starts_with(COMPOUND_ASSIGNMENT_MARKER) {
                            continue;
                        }
                        let (base, _) = assignment_name_and_append(raw_name);
                        if is_shell_name(base) {
                            self.mark_exported(base);
                        }
                    }
                }
            }
            // rubash#1471: restore the outer locals begin unshadowed —
            // the scope slots now hold the NEW global values (so a later
            // frame exit restores the globals as declare -g left them),
            // and the visible cells hold the outer locals again.
            self.finish_global_declare_for_local_names(global_local_values);
            (status, args, fatal_nounset)
        };
        // Same PIPESTATUS shape transitions as execute_declare
        // (rubash#1363/#1364); the -p-rewritten listing form reports
        // print_requested and stands down.
        if status == 0 {
            self.note_pipestatus_attribute_operands(
                &final_args,
                declare_args_request_print(&final_args),
            );
        }
        // rubash#2974 (nodefs half): the builtin has no nodefs input
        // for variables, so a nameless `local -F` listing loses its
        // values here. Declaration lines are `declare <flags> NAME=…`
        // — flags and names never contain '=', value-less lines and
        // the `local -` line have none.
        if nodefs_listing {
            let text = String::from_utf8_lossy(&stdout).into_owned();
            let mut stripped = String::with_capacity(text.len());
            for line in text.split_inclusive('\n') {
                let body = line.strip_suffix('\n').unwrap_or(line);
                if body.starts_with("declare ") {
                    match body.find('=') {
                        Some(eq) => {
                            stripped.push_str(&body[..eq]);
                            if line.ends_with('\n') {
                                stripped.push('\n');
                            }
                        }
                        None => stripped.push_str(line),
                    }
                } else {
                    stripped.push_str(line);
                }
            }
            stdout = stripped.into_bytes();
        }
        // GNU variables.c:5820/6257-6266 sv_strict_posix: a local bind
        // of POSIXLY_CORRECT re-derives the mode for the frame (the
        // frame pop re-derives it back in restore_function_locals,
        // rubash#3661).
        self.sync_posix_mode_if_assignment_operands(&final_args);
        let stderr = local_stderr_from_declare(stderr);
        self.write_buffered_builtin_output(cmd, &stdout, &stderr)?;
        if let Some(err) = fatal_nounset {
            return Err(err);
        }
        Ok(status)
    }

    /// `local -p NAME...` (rubash#3529): GNU builtins/declare.def:389-406
    /// walks the operands ONCE, in order, calling setattr.def:555
    /// show_localname_attributes on each word verbatim. A word naming a
    /// local of the CURRENT variable context (`local_p (var) &&
    /// var->context == variable_context`) is printed — `local -` for the
    /// option-snapshot local — and every other word (a missing or outer
    /// name, an option-shaped word after the first operand, a valued or
    /// subscripted word) is reported `not found` and fails the command.
    /// `-g` does not enter the lookup. Consecutive found names render
    /// through one declare-printer call, so each stream keeps operand
    /// order.
    fn execute_local_print_operands(
        &mut self,
        args: &[String],
        written_hints: &mut crate::builtins::declare::WrittenOperandHints,
        stdout: &mut Vec<u8>,
        stderr: &mut Vec<u8>,
    ) -> Result<i32, ExecuteError> {
        let operands: Vec<String> = local_operands(args)
            .into_iter()
            .map(str::to_string)
            .collect();
        // The operands are the suffix after the option region; a `--`
        // terminator is dropped (the printer only receives names, which
        // never start with '-').
        let option_words: Vec<String> = args[..args.len() - operands.len()]
            .iter()
            .filter(|word| *word != "--")
            .cloned()
            .collect();
        let found: Vec<bool> = {
            let innermost = self.shell_state.local_var_scopes.last();
            operands
                .iter()
                .map(|word| innermost.is_some_and(|scope| scope.contains_key(word.as_str())))
                .collect()
        };
        let mut status = 0;
        let mut run: Vec<String> = Vec::new();
        for (word, found) in operands.iter().zip(found) {
            if found && word != "-" {
                run.push(word.clone());
                continue;
            }
            status = status.max(self.local_print_run(
                &option_words,
                &mut run,
                written_hints,
                stdout,
                stderr,
            )?);
            if found {
                writeln!(stdout, "local -")?;
            } else {
                writeln!(
                    stderr,
                    "{}local: {word}: not found",
                    self.diagnostic_prefix()
                )?;
                status = 1;
            }
        }
        status = status.max(self.local_print_run(
            &option_words,
            &mut run,
            written_hints,
            stdout,
            stderr,
        )?);
        Ok(status)
    }

    /// Render one run of frame-local names through the declare printer
    /// (the same core call the non-print route makes), then clear it.
    fn local_print_run(
        &mut self,
        option_words: &[String],
        run: &mut Vec<String>,
        written_hints: &mut crate::builtins::declare::WrittenOperandHints,
        stdout: &mut Vec<u8>,
        stderr: &mut Vec<u8>,
    ) -> Result<i32, ExecuteError> {
        if run.is_empty() {
            return Ok(0);
        }
        let mut core_args = option_words.to_vec();
        core_args.append(run);
        let dynamic_views: Vec<crate::builtins::declare::DynamicDeclarationView> = core_args
            [option_words.len()..]
            .iter()
            .filter_map(|name| self.dynamic_view(name))
            .collect();
        let underlay = self.tempenv_listing_underlay();
        let dynamic_set_views = self.dynamic_set_views();
        let Some(row) = crate::executor::builtin_table::builtin_table_row("local") else {
            return Ok(2);
        };
        let mut diag = crate::executor::builtin_diag::Diag::new(row, stderr);
        let prolog = self.diagnostic_prolog_parts();
        let mut oob_word = None;
        let status = crate::builtins::declare::execute_with_io_named_in_context(
            "local",
            &core_args,
            &mut self.shell_state.env_vars,
            stdout,
            &mut diag,
            &prolog,
            true,
            &[],
            &dynamic_views,
            &dynamic_set_views,
            &|| {
                Self::render_function_set_views(
                    &self.shell_state.functions,
                    &self.shell_state.function_def_infos,
                )
            },
            &underlay,
            &mut oob_word,
            written_hints,
        )?;
        diag.flush_with(|| prolog.build(&self.shell_state.env_vars));
        Ok(status)
    }

    /// GNU variables.c:2579-2631 make_local_variable (was_tmpvar path): a
    /// `declare`/`typeset`/`local` operand whose name is bound by this
    /// command's own `name=value` prefix finds the tempenv binding
    /// (find_variable -> tempvar) and promotes it to a frame local in
    /// place, keeping its value and exported attribute — `z=y typeset z`
    /// leaves a live exported local z=y for the rest of the frame, and
    /// `z=y typeset z=w` leaves the local the assignment created. The
    /// binding is NOT popped with the command's tempenv. For a name that
    /// was not already a frame local, the frame-restore snapshot must hold
    /// the value BEFORE the prefix applied (recorded by
    /// apply_temporary_assignments in tempenv_previous), otherwise the
    /// tempenv value leaks into the global scope when the frame returns.
    pub(in crate::executor) fn promote_tempenv_locals(
        &mut self,
        args: &[String],
        prefix_assignment_names: &[String],
        scope_keys_before_save: &[String],
    ) {
        if self.shell_state.function_depth == 0 || prefix_assignment_names.is_empty() {
            return;
        }
        // Bash devel fbf370326d, declare.def:657-703 declare_internal:
        // for a bare -n operand found in this command's temporary environment,
        // make_local_variable gives the function its own binding. The prefix
        // supplies its target and export bit. The builtin validates the target
        // and sets the nameref attribute on the local, not on a disposable copy.
        if crate::builtins::declare::declare_nameref_flags(args).0 {
            if let Some(frame) = self.tempenv_frame_snapshots.last_mut() {
                frame.local_nameref = true;
            }
        }
        for name in local_names(args) {
            if !prefix_assignment_names.iter().any(|prefix| prefix == &name) {
                continue;
            }
            // The prefix binding may have been rejected (readonly target) or
            // routed through a nameref to a different cell; only a binding
            // that actually landed on this name is promoted.
            if !self.shell_state.env_vars.contains_key(&name) {
                continue;
            }
            if !self
                .tempenv_promoted_names
                .iter()
                .any(|saved| saved == &name)
            {
                self.tempenv_promoted_names.push(name.clone());
            }
            // A name that was already a frame local keeps the snapshot its
            // earlier declaration recorded (the caller's value); only a
            // first declaration's snapshot gets the pre-prefix value.
            if scope_keys_before_save.iter().any(|saved| saved == &name) {
                continue;
            }
            if let Some((env_value, typed_value, attrs)) = self.tempenv_previous.get(&name).cloned()
            {
                if let Some(scope) = self.shell_state.local_var_scopes.last_mut() {
                    scope.insert(name.clone(), env_value);
                }
                if let Some(typed_scope) = self.shell_state.local_typed_scopes.last_mut() {
                    typed_scope.insert(name.clone(), typed_value);
                }
                if let Some(attr_scope) = self.shell_state.local_attr_scopes.last_mut() {
                    attr_scope.insert(name.clone(), attrs);
                }
                // rubash#1525: a promoted PIPESTATUS local's frame
                // snapshot must hold the pre-tempenv (shape,
                // vector) apply_temporary_assignments recorded, so
                // the frame pop restores them with the cell.
                if name == "PIPESTATUS" {
                    if let Some(encoded) = self.tempenv_pipestatus_state.clone() {
                        if let Some(scope) = self.shell_state.local_var_scopes.last_mut() {
                            scope
                                .entry(
                                    crate::shell::state::PIPESTATUS_STATE_SNAPSHOT_KEY.to_string(),
                                )
                                .or_insert(Some(encoded));
                        }
                    }
                }
            }
        }
    }

    pub(in crate::executor) fn initialize_non_inherited_locals(
        &mut self,
        args: &[String],
        preserve_names: &[String],
        pre_existing: &[String],
    ) {
        if crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "localvar_inherit") {
            return;
        }
        for name in local_names(args) {
            if preserve_names.iter().any(|preserve| preserve == &name) {
                continue;
            }
            // GNU builtins/declare.def:659-668: re-declaring a variable that
            // is already local at the SAME variable context keeps it (var =
            // refvar), so a valueless re-declaration of an existing
            // same-frame nameref preserves its cell (nameref12/nameref13.sub)
            // instead of resetting a fresh empty local. pre_existing lists
            // the frame snapshot BEFORE this command saved its own names, so
            // a first-time `declare -a a` still resets the fresh local
            // (assoc.tests: f: declare -a a prints an empty local).
            if pre_existing.iter().any(|existing| existing == &name) {
                continue;
            }
            let was_exported = is_marked_var(&self.shell_state.env_vars, EXPORTED_VARS, &name);
            if was_exported {
                if let Some(value) = self.shell_state.env_vars.get(&name).cloned() {
                    set_local_export_env_value(&mut self.shell_state.env_vars, &name, value);
                }
            }
            self.shell_state.env_vars.remove(&name);
            // GNU variables.c:2755 (make_local_variable): a value-less
            // local carries att_invisible, so no inherited copy may feed
            // reads either — drop the inherited process-env residue with
            // the same existence-gated helper #943 used for `unset`
            // (an inherited name predates the #916 write mirror and would
            // otherwise resurrect through every table-miss fallback:
            // session_env_var_exact bare-$NAME reads, nounset boundness —
            // rubash#970). The shadowed binding's child-env contribution
            // is preserved by the LOCAL_EXPORT_ENV stash above
            // (export_environment_candidate, variables.c:4336).
            crate::executor::local_helpers::unset_session_env(&name);
            // A fresh local shadows the outer variable in the typed owner too:
            // parameter expansion reads shell_state.variables first, so a
            // stale global scalar would keep leaking through (bash: `local X`
            // makes ${X-unset} report unset until the frame returns).
            self.shell_state.variables.remove(&name);
            set_var_attrs(&mut self.shell_state.env_vars, &name, VarAttrs::default());
            // GNU variables.c:2729 (make_local_variable): a non-inheriting
            // local still inherits the export attribute — and only that
            // attribute — from the variable it shadows.
            if was_exported {
                mark_env_name(&mut self.shell_state.env_vars, EXPORTED_VARS, &name);
            }
        }
    }

    /// GNU variables.c:2651-2665 (make_local_variable): creating a local for a
    /// name whose visible binding is readonly at context 0 is rejected — the
    /// comment calls local copies of readonly globals a security hole, while
    /// readonly bindings in a caller's frame (context > 0) or the live
    /// tempenv (context == variable_context) may still be shadowed. Returns
    /// the operand names to drop; declare.def:669-673 counts each as a
    /// failure and skips the operand entirely.
    /// GNU variables.c:2654-2665 (make_local_variable): a variable with
    /// the noassign attribute may not be made local — builtin_error
    /// "%s: variable may not be assigned value" and the operand is
    /// dropped (declare.def:669-673 any_failed + NEXT_VARIABLE). The
    /// name tested (and printed) is the nameref-transformed one
    /// (declare.def:667 passes newname), so resolve before testing.
    /// Returns (written base, display base) pairs: callers drop
    /// operands by the written name and diagnose by the resolved one
    /// (rubash#2369).
    pub(super) fn global_noassign_local_blocks(&self, args: &[String]) -> Vec<(String, String)> {
        local_names(args)
            .into_iter()
            .filter_map(|name| {
                let resolved = self
                    .nameref_target_name(&name)
                    .unwrap_or_else(|| name.clone());
                let resolved_base = resolved.split('[').next().unwrap_or(resolved.as_str());
                is_live_noassign_bash_array(&self.shell_state.env_vars, resolved_base)
                    .then(|| (name, resolved_base.to_string()))
            })
            .collect()
    }

    pub(super) fn global_readonly_local_blocks(&self, args: &[String]) -> Vec<String> {
        local_names(args)
            .into_iter()
            .filter(|name| {
                let base = name.split('[').next().unwrap_or(name.as_str());
                let readonly = is_marked_var(&self.shell_state.env_vars, READONLY_VARS, base)
                    || self
                        .shell_state
                        .variables
                        .get(base)
                        .is_some_and(|variable| variable.readonly);
                readonly
                    && !self.tempenv_names.iter().any(|saved| saved == base)
                    && !self
                        .shell_state
                        .local_var_scopes
                        .iter()
                        .any(|scope| scope.contains_key(base))
            })
            .collect()
    }
}
