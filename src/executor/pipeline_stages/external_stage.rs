use super::*;

impl Executor {
    pub(in crate::executor) fn execute_external_pipeline_stage(
        &mut self,
        command: &CommandNode,
        input: &str,
        stdin_inherit: bool,
        preopened: Option<
            &mut std::collections::HashMap<usize, std::rc::Rc<crate::executor::fd_table::FileFd>>,
        >,
    ) -> Result<Option<(String, String, i32)>, ExecuteError> {
        let (command, process_substitution_files) =
            self.command_with_process_substitution_files(command)?;
        // rubash#815 profiler: external pipeline elements spawn here without
        // passing execute_external, so the spawn face needs its own frame.
        // Builtin elements need none — the stage body funnels through
        // execute_command, whose dispatch seam confirms them already.
        let _profiler_external = super::profiler::enter_external(
            command.words.first().map(String::as_str).unwrap_or("?"),
        );
        // rubash#2272: GNU applies every element's redirections in
        // the element's fork (execute_cmd.c:2620 execute_pipeline ->
        // redir.c:237 do_redirections), {var} entries included. The
        // stage spawner bypasses the simple-command funnel whose
        // applier binds {var} entries into the fd table, so without
        // this the element's {var} bindings never exist and the
        // shared delivery helper (apply_external_fd_delivery) has
        // nothing to deliver. Apply them here, scoped by the same
        // undo the external face uses: the binding lives only for
        // this stage's spawn. A failed {var} redirect kills the
        // element with status 1 — the applier has already rendered
        // the diagnostic — exactly like a numbered redirect failure
        // in the element; the pipeline itself continues.
        let fd_var_failed = self.apply_dynamic_fd_var_redirects(&command, true, false)?;
        let result = if fd_var_failed {
            Ok(Some((String::new(), String::new(), 1)))
        } else {
            self.execute_external_pipeline_stage_inner(&command, input, stdin_inherit, preopened)
        };
        // rubash#2590: the stage's child has exited by now (the inner
        // funnel reaps it before returning), so settle any own-binding
        // consumption folds its redirect resolution registered — the
        // source endpoints' cursors land at the child's true reads
        // instead of the bind-time drain.
        self.settle_own_binding_folds();
        self.undo_child_fd_var_redirects();
        let finish_result = self.finish_process_substitutions(process_substitution_files);
        let output = result?;
        finish_result?;
        Ok(output)
    }

    /// Expands a pipeline stage's words into its final argv:
    /// (program name, argument words). Field-splits the expanded first word
    /// like GNU bash (`v="echo -n hi there"; $v | cat` dispatches on the
    /// first field "echo" and passes the rest as leading arguments), restores
    /// path-escape carriers, and pathname-expands unquoted argument words
    /// (execute_cmd.c execute_simple_command -> expand_words). Computed once
    /// per stage so substitution side effects in arguments do not run twice.
    fn expand_stage_argv(&mut self, command: &CommandNode) -> (String, Vec<String>) {
        let mut first_fields = self.expand_stage_first_word(command).into_iter().peekable();
        let expanded_name = first_fields.next().unwrap_or_default();
        let mut args: Vec<String> = first_fields.collect();
        args.extend(self.expand_stage_tail_words(command));
        (expanded_name, args)
    }

    /// The stage's expanded first word, field-split like GNU
    /// execute_simple_command's dispatch word (`v="echo hi"; $v | cat` runs
    /// two fields). Every field after the first becomes a leading argument.
    /// Shared by the sequential stage executor and the concurrent native
    /// pipeline path so both produce byte-identical argv: the text-layer
    /// `expand_word` re-reads already-dequoted quote characters as syntax
    /// and strips embedded `"` data (rubash#205 — GNU never re-parses argv
    /// text between pipeline elements; execute_cmd.c:2620 execute_pipeline
    /// forks each element with words expanded once from the parsed WORD
    /// structs, and subst.c:4807 dequote_string only removes CTLESC
    /// escapes, leaving bare `"` data characters for execve verbatim).
    pub(in crate::executor) fn expand_stage_first_word(
        &mut self,
        command: &CommandNode,
    ) -> Vec<String> {
        let saved = self.expanding_element_words.replace(true);
        let fields = self.expand_stage_first_word_inner(command);
        self.expanding_element_words.set(saved);
        fields
    }

    fn expand_stage_first_word_inner(&mut self, command: &CommandNode) -> Vec<String> {
        let Some(name) = command.words.first() else {
            return Vec::new();
        };
        let first_raw = command
            .word_metadata
            .first()
            .map(|metadata| metadata.raw.as_str());
        // Strip a leading unquoted command-word escape BEFORE expansion so
        // `expand_command_word` uses the exact same memo key as builtin
        // redispatch in `command_prepare/mod.rs` (Refs #5211).
        let name =
            crate::executor::command_prepare::strip_unquoted_command_word_escape(name, first_raw);
        let mut fields: Vec<String> = self
            .expand_command_word(command, 0, name, first_raw)
            .into_iter()
            .map(|word| {
                crate::executor::command_prepare::restore_pathname_escape_markers(&word.replace(
                    [
                        crate::executor::markers::PROTECTED_BACKSLASH,
                        crate::executor::markers::DATA_BACKSLASH,
                    ],
                    "\\",
                ))
            })
            .collect();
        if let Some(first) = fields.first() {
            if let Some(dequoted) =
                crate::executor::command_prepare::midword_backslash_fallback_word(
                    self, first, first_raw,
                )
            {
                fields[0] = dequoted;
            }
        }
        fields
    }

    /// The stage's argument words (words[1..]), expanded with the same
    /// per-word machinery as the sequential stage executor: marker restore,
    /// quoted-word glob suppression, and pathname expansion for unquoted
    /// words (execute_cmd.c execute_simple_command -> expand_words).
    pub(in crate::executor) fn expand_stage_tail_words(
        &mut self,
        command: &CommandNode,
    ) -> Vec<String> {
        let saved = self.expanding_element_words.replace(true);
        let args = self.expand_stage_tail_words_inner(command);
        self.expanding_element_words.set(saved);
        args
    }

    fn expand_stage_tail_words_inner(&mut self, command: &CommandNode) -> Vec<String> {
        // GNU execute_simple_command runs pathname expansion on every
        // argument of an external command in a pipeline element, so
        // `ls *` hands ls the directory listing rather than a literal
        // `*`. Without this the pattern reached the host binary verbatim
        // (probe 2026-09-09: `ls * | wc -c` gave 2 bytes instead of 15,
        // while `ls -1 | wc -c` was correct).
        let mut args: Vec<String> = Vec::new();
        for (offset, word) in command.words[1..].iter().enumerate() {
            // rubash#3499: GNU abandons the word list at the first
            // expansion failure (subst.c:4288-4296) — later words are
            // never expanded (same guard as #3019 in
            // expand_command_words; the sequential stage's twin is
            // expand_pipeline_stage_arg_words).
            if self.shell_state.parameter_bad_substitution.get() {
                break;
            }
            let index = offset + 1;
            let raw = command
                .word_metadata
                .get(index)
                .map(|metadata| metadata.raw.as_str());
            for expanded in self.expand_command_word(command, index, word, raw) {
                let value = crate::executor::command_prepare::restore_pathname_escape_markers(
                    &expanded.replace(
                        [
                            crate::executor::markers::PROTECTED_BACKSLASH,
                            crate::executor::markers::DATA_BACKSLASH,
                        ],
                        "\\",
                    ),
                )
                .to_string();
                // \x1d marks a fully quoted word and \x1b a quoted tilde;
                // both stay literal, as command_prepare does.
                if expanded.starts_with(STORAGE_WORD_PREFIX)
                    || expanded.starts_with(crate::executor::markers::QUOTED_WORD_PREFIX)
                {
                    args.push(value);
                    continue;
                }
                // Quoted words (e.g. "*.txt") must not be glob-expanded.
                let metadata = command.word_metadata.get(index);
                let suppress =
                    crate::executor::command_prepare::raw_word_suppresses_pathname_expansion(
                        raw, metadata,
                    );
                if suppress {
                    args.push(value);
                    continue;
                }
                let glob_pattern = raw
                    .and_then(glob::source_literal_glob_pattern)
                    .unwrap_or_else(|| value.clone());
                match glob::pathname_expand_word(
                    &glob_pattern,
                    &self.shell_state.env_vars,
                    &self.shell_state.cwd,
                    &self.open_fds(),
                ) {
                    glob::PathnameExpansion::Matches(matches) => args.extend(matches),
                    glob::PathnameExpansion::NoMatch => args.push(value),
                    // rubash#1540: same failglob funnel as the stage
                    // arg-words path — report once and latch; the
                    // caller's stage wrapper (sequential path) or the
                    // spec latch net (concurrent path) adjudicates the
                    // failure as the element's own (empty, 1) result
                    // instead of running the literal pattern.
                    glob::PathnameExpansion::Fail(pattern) => {
                        if !self.evalerror_failglob_pending.replace(true) {
                            self.report_failglob(&pattern);
                        }
                        args.push(value)
                    }
                }
            }
            // rubash#3499: this word's expansion raised the
            // bad-substitution verdict — the element is discarded, so
            // drop every argument gathered so far (a pre-failure
            // `file` in `rm file ${-x}` must not reach the command;
            // the concurrent spec's fields are the failure's empty
            // product, not runnable argv). The loop-top guard above
            // guarantees the verdict was clear when this word started,
            // so a set value here is this word's own.
            if self.shell_state.parameter_bad_substitution.get() {
                return Vec::new();
            }
        }
        args
    }

    /// rubash#3091: the pipeline member died without running — GNU's
    /// forked child reported the shell_execve/lookup verdict on its
    /// own fd 2 and exited with the status (execute_cmd.c:6126-6159).
    /// Wrap the stage's (stdout, stderr, status) result and flag the
    /// death so the driver treats this element's stdin as a dead read
    /// end when it adjudicates the producer's SIGPIPE verdict.
    fn dead_member_stage_result(
        &mut self,
        stdout: String,
        stderr: String,
        status: i32,
    ) -> Option<(String, String, i32)> {
        self.pipeline_stage_spawn_dead.set(true);
        Some((stdout, stderr, status))
    }

    fn execute_external_pipeline_stage_inner(
        &mut self,
        command: &CommandNode,
        input: &str,
        stdin_inherit: bool,
        preopened: Option<
            &mut std::collections::HashMap<usize, std::rc::Rc<crate::executor::fd_table::FileFd>>,
        >,
    ) -> Result<Option<(String, String, i32)>, ExecuteError> {
        // rubash#2502: a fresh command recomputes its own numbered
        // input bindings (the rubash#2235 discipline the plain path
        // applies in apply_external_redirects). The stage path never
        // cleared the stash, so a binding materialized for one
        // command's list (a temp carrier for `3<&6`, drained by that
        // command's child) answered the NEXT command's `<&3` walk —
        // `cat 3< /dev/fd/6 <&3 | wc -c` after any `3<&…` command
        // read the previous command's drained carrier instead of
        // this list's own fresh open.
        self.own_input_bindings.clear();
        let Some(name) = command.words.first() else {
            return Ok(Some((String::new(), String::new(), 0)));
        };
        // Expand the argv once up front. The host external handler receives
        // the same contract as the top-level dispatch (execute_cmd.c
        // expand_words before execute_disk_command): raw word text would leak
        // lexer carriers (\x1a) to the child argv — a single-quoted sed
        // script 'a`q`c' reached the host sed as "a\x1aq\x1ac" and its output
        // lost the literal backticks (rubash#177).
        let (expanded_name, args) = self.expand_stage_argv(command);
        // rubash#3499: a bad substitution raised while expanding this
        // element's argv (subst.c:10277-10288 expand_word_error ->
        // DISCARD) — the element never execs. Its words' empty product
        // must not reach a child: a `""` argv reached cat as a
        // filename, and a live-piped producer's bytes escaped the
        // wrapper's string harvest through the real pipe (the
        // shell-writer path binds the producer's fd 1 to pipe[0]).
        // The wrapper harvest owns the status-1 verdict; return the
        // discarded shape here, before any spawn or redirect. The
        // wrapper cleared the verdict at entry, so a set value here
        // is this stage's own failure.
        if self.shell_state.parameter_bad_substitution.get() {
            return Ok(Some((String::new(), String::new(), 1)));
        }
        let mut host_cmd = command.clone();
        host_cmd.words = std::iter::once(expanded_name.clone())
            .chain(args.iter().cloned())
            // expand_command_word keeps the lexer's C0 data carriers; the
            // host external handler contract (top-level dispatch) receives
            // visible argv text, so decode the carriers here.
            .map(|word| super::execution_misc::restore_command_substitution_output(&word))
            .collect();
        // Pipeline-stage path: the stage's assignments were never applied
        // to the table (they live only on the cloned command node), so the
        // host channel must compose appends itself (rubash#1766).
        // GNU execute_cmd.c:6373 do_piping connects fd 0 before the
        // stage's redirects. Offer only an already buffered pipe payload
        // when no explicit redirect takes precedence. A live pipe must
        // remain unread in case the handler delegates.
        let buffered = (!stdin_inherit
            && crate::executor::shell_options::fd0_stdin_redirect_winner(command).is_none()
            && (!input.is_empty() || self.fd_table.read_endpoint(0).is_none()))
        .then_some(input);
        if let Some(output) = self.invoke_host_external_command(&host_cmd, false, buffered) {
            return Ok(Some((
                crate::executor::substitution_metadata::bytes_to_shell_text(&output.stdout),
                crate::executor::substitution_metadata::bytes_to_shell_text(&output.stderr),
                output.status,
            )));
        }
        let _ = name;
        let Some(program) = find_user_command(&expanded_name, &self.shell_state.env_vars) else {
            // GNU findcmd.c:385-386: a slash-containing name skips the PATH
            // search and its failure is classified by execve's errno
            // (execute_cmd.c:6126-6159) — "No such file or directory" /
            // "Is a directory" / "Permission denied" — not the PATH-miss
            // "command not found" (rubash#173).
            let not_found_word = super::execution_misc::printable_filename(&expanded_name);
            let (word, message, _status) =
                match super::external_inner::slash_command_execve_error_message(
                    &expanded_name,
                    &self.shell_state.env_vars,
                ) {
                    Some((message, status)) => (
                        format!("{not_found_word}: {message}"),
                        String::new(),
                        status,
                    ),
                    None => (
                        not_found_word.clone(),
                        // With PATH unset the name is never searched, so
                        // GNU reports the execve ENOENT text (rubash#1145).
                        if crate::executor::path::path_is_unset(&self.shell_state.env_vars) {
                            ": No such file or directory".to_string()
                        } else {
                            ": command not found".to_string()
                        },
                        127,
                    ),
                };
            // slash-classified execve error or PATH-miss "command not
            // found" (execute_cmd.c internal_error via error_prolog) honors
            // gnu_errfmt (rubash#1038).
            let diagnostic = format!("{}{}{}\n", self.error_prefix(), word, message);
            // Bash applies a pipeline element's redirections before the
            // command lookup fails (redir.c do_redirection_internal runs for
            // every command): `2>/dev/null` discards the diagnostic,
            // `2>file` writes it there, and `2>&1` sends it down this
            // stage's pipe (issue #70's `git ... 2>/dev/null | sed` idiom).
            if let Some(redirect) = &command.redirect_err {
                let target = self.expand_redirect_target(redirect);
                if redirect_target_fd(&target) == Some(1) {
                    return Ok(self.dead_member_stage_result(diagnostic, String::new(), 127));
                }
                if !is_closed_redirect_target(&target) && redirect_target_fd(&target).is_none() {
                    if let Ok(file) =
                        self.create_redirect_output_for(Some(redirect), &target, redirect.clobber)
                    {
                        let _ = file.write_all(diagnostic.as_bytes());
                    }
                    // rubash#1571: the diagnostic was just delivered
                    // through the element's own open of the target. The
                    // driver's routing walk would re-run the ordered
                    // redirects for this stage and its probe-open
                    // (open_command_output_target) truncates the file
                    // again before writing the stage's (empty) captured
                    // stderr — the delivered diagnostic died for every
                    // non-first stage. The stage owns its stream
                    // placement exactly like the shared-file wiring
                    // below and the function stage's rubash#412 case:
                    // mark it pre-wired so the driver skips routing.
                    self.pipeline_stage_fds_pre_wired.set(true);
                    return Ok(self.dead_member_stage_result(String::new(), String::new(), 127));
                }
            } else if let Some(redirect) = &command.redirect_err_append {
                let target = self.expand_redirect_target(redirect);
                if !is_closed_redirect_target(&target) && redirect_target_fd(&target).is_none() {
                    if let Ok(mut file) =
                        open_redirect_append(&self.session_path(shell_path_to_windows(
                            &target,
                            &self.shell_state.env_vars,
                        )))
                    {
                        let _ = file.write_all(diagnostic.as_bytes());
                    }
                    // rubash#1571: same direct delivery as above.
                    self.pipeline_stage_fds_pre_wired.set(true);
                    return Ok(self.dead_member_stage_result(String::new(), String::new(), 127));
                }
            }
            return Ok(self.dead_member_stage_result(String::new(), diagnostic, 127));
        };

        let args: Vec<String> = args
            .into_iter()
            // The spawned child receives visible argv text; the lexer's C0
            // data carriers (\x1a for a quoted backtick) would reach the
            // external program as control bytes (rubash#177 sequential
            // pipeline stages). The concurrent path already decodes them
            // through expand_word.
            .map(|word| super::execution_misc::restore_command_substitution_output(&word))
            .collect();
        // GNU execute_cmd.c:6139-6233 (shell_execve): a file the OS cannot
        // exec natively is classified by its first bytes before the
        // shell-script fallback: an unresolvable #! interpreter is refused
        // ("bad interpreter", EX_NOEXEC) and a binary first line is refused
        // ("cannot execute binary file", EX_BINARY_FILE), both with status
        // 126. Plain text falls through to the shell-script execution.
        if crate::executor::path::should_run_with_shell(&program) {
            if let Some((diagnostic, status)) = self.exec_format_refusal(command, &program) {
                return Ok(self.dead_member_stage_result(
                    String::new(),
                    format!("{diagnostic}\n"),
                    status,
                ));
            }
        }

        // GNU execute_cmd.c:4617 execute_simple_command: the forked pipeline
        // element applies ITS OWN redirections after the pipeline binds its
        // fds (redir.c do_redirection_internal), so a stage's `< file` /
        // `<> file` fd-0 redirect REPLACES the inherited shell stdin (an
        // unbound stage 0) or the upstream pipe payload. This spawner only
        // modeled inherit-or-payload: a stage-0 `< /dev/null` left the child
        // reading the live console/pipe forever (rubash#429 — the bash-it
        // iterate theme's per-prompt `$BASH --norc -i < /dev/null | sed`
        // wedged the whole ConPTY session), and `echo hi | cat < /dev/null`
        // fed the upstream payload where GNU feeds the empty file.
        // rubash#2255: the fd-0 dup/close winners take the same
        // shared adjudication — a `<&N` dup resolves against the
        // ambient fd table and (via the replay apply_external_stdin_
        // redirect performs for the plain path) the command's own
        // list; a closed fd 0 stays closed. Before this, only the
        // file winners were adjudicated and a dup winner silently
        // fell through to the pipe payload below.
        let fd0_redirect_wins =
            match crate::executor::shell_options::fd0_stdin_redirect_winner(command) {
                Some(crate::parser::RedirectKind::Input)
                | Some(crate::parser::RedirectKind::ReadWrite)
                | Some(crate::parser::RedirectKind::DuplicateInput)
                | Some(crate::parser::RedirectKind::CloseInput) => true,
                // A heredoc/here-string winner is the payload already fed
                // through the piped arm below (initial_pipeline_input).
                Some(_) => false,
                None => command.redirect_in.is_some(),
            };
        // rubash#3149 (REPORT §3.1 scheme (b)): a stage-0 fd 0 the
        // wrapper left bound is a LIVE pipe read end (the streaming
        // sandwich's producer pipe) — re-read it from the fd table at
        // the spawn point instead of feeding the empty staged payload
        // through a fresh pipe (GNU execute_cmd.c:6373 do_piping:
        // the pipe replaces fd 0). The `!input.is_empty()` guard
        // never discards a computed payload; drivers guarantee empty
        // input on the live path, so it is unreachable in the
        // intended cases.
        let live_fd0: Option<crate::fd::HANDLE> = if stdin_inherit
            || fd0_redirect_wins
            || !input.is_empty()
        {
            None
        } else {
            match self.fd_table.read_endpoint(0) {
                Some(crate::executor::fd_table::FdReadEndpoint::File(file)) => Some(file.handle),
                _ => None,
            }
        };
        // The stage's fd 0 is the buffered `input` payload fed through a
        // pipe below (or the live inherited stdin for an unbound stage 0)
        // and fd 1 is captured by the caller — /dev/fd operands
        // materialize against those endpoints, not the fd table.
        let dev_stdin = if stdin_inherit || live_fd0.is_some() {
            crate::executor::dev_fd_operands::DevOperandStdin::FdTable
        } else {
            crate::executor::dev_fd_operands::DevOperandStdin::Payload(
                crate::executor::substitution_metadata::shell_text_to_raw_bytes(input),
            )
        };
        let (dev_args, mut dev_ops) = self.materialize_dev_fd_operands(
            &args,
            dev_stdin,
            crate::executor::dev_fd_operands::DevOperandStdout::Capture,
            Some(program.as_path()),
        );
        // rubash#2602: the setup span below (process construction,
        // stdio wiring, the stage's fd delivery) precedes the spawn by
        // a long stretch, and a failure anywhere in it means no child
        // ever ran. The deferred finish models the child's reads and
        // writes, so the record stays disarmed across the span and is
        // armed once the child exists (below, after the spawn
        // resolves); from there the two wait paths either finish it
        // explicitly or settle it through its Drop.
        dev_ops.disarm_finish();
        // rubash#1905: synthetic /proc operands become spawn-time
        // snapshot files for a child without its own /proc layer; the
        // record lives until the stage's output is collected below
        // (where dev_ops is finished).
        let (proc_args, _proc_ops) = crate::executor::proc_operands::materialize_proc_operands(
            &dev_args,
            Some(&expanded_name),
            Some(program.as_path()),
            &self.shell_state.env_vars,
        );
        let (mut process, _) = external_command_for_named_program_with_exec_name(
            &program,
            Some(&expanded_name),
            &proc_args,
            &self.shell_state.env_vars,
            self.bash_argv0_env_supplied(&[]),
            // rubash#2442: a sequential pipeline stage is the same
            // execute_disk_command spawn as the concurrent members —
            // its execve filename comes from the shared funnel.
            crate::executor::path::spawn_exec_name(
                &expanded_name,
                &program,
                &self.shell_state.env_vars,
            )
            .as_deref(),
        );

        let mut pairs = self.compose_child_environment();
        // rubash#3456: snapshot the arithmetic flags so the prefix
        // composition below can be adjudicated before the spawn (the
        // absolute variant below reads them — the host channel already
        // expanded this prefix once, so a delta would miss it).
        let prefix_arith_before = self.snapshot_arithmetic_error_flags();
        let raws_aligned = command.assignment_raws.len() == command.assignments.len();
        // The stage's assignments were never applied to the table, so
        // each composed bind is staged into the lookup path as the
        // loop walks left to right — GNU's assign_in_env /
        // temporary_env order (see stage_composition_bind) — and
        // restored when the composition finishes.
        let mut composition_undo = Vec::new();
        for (index, (var_name, var_value)) in command.assignments.iter().enumerate() {
            let (base_name, append) = assignment_name_and_append(var_name);
            let raw = raws_aligned
                .then(|| command.assignment_raws.get(index))
                .flatten()
                .map(String::as_str);
            let expanded_value = self.expand_assignment_value_with_raw(var_name, var_value, raw);
            // Marker hygiene (rubash#1620): a compound `name=(...)`
            // tempenv word binds as the literal list text; the internal
            // COMPOUND_ASSIGNMENT_MARKER must not reach the child.
            let expanded_value = expanded_value
                .strip_prefix(crate::executor::types::COMPOUND_ASSIGNMENT_MARKER)
                .unwrap_or(&expanded_value);
            if append {
                // A pipeline stage's assignments are NOT pre-applied to
                // the variable table (the direct external path's child
                // inherits the window binding via compose_child_environment;
                // a stage's table still holds the outer value), so the
                // spawner composes the window value itself, mirroring
                // assign_in_env with ASS_APPEND: the target's scalar view
                // plus the literal RHS text (rubash#1620 — re-applying the
                // raw RHS lost the base and leaked the marker).
                let window = format!("{}{}", self.tempenv_scalar_view(base_name), expanded_value);
                self.stage_composition_bind(&mut composition_undo, base_name, &window);
                if is_valid_process_env(base_name, &window) {
                    let value = if cfg!(windows)
                        && (base_name == "TMPDIR" || base_name.eq_ignore_ascii_case("PATH"))
                    {
                        self.child_env_value(base_name, &window)
                    } else {
                        window
                    };
                    crate::executor::readonly_functions::env_pair_supercede(
                        &mut pairs,
                        base_name.to_string(),
                        value,
                    );
                }
                continue;
            }
            self.stage_composition_bind(&mut composition_undo, base_name, expanded_value);
            if is_valid_process_env(base_name, expanded_value) {
                let value = if cfg!(windows)
                    && (base_name == "TMPDIR" || base_name.eq_ignore_ascii_case("PATH"))
                {
                    self.child_env_value(base_name, expanded_value)
                } else {
                    expanded_value.to_string()
                };
                crate::executor::readonly_functions::env_pair_supercede(
                    &mut pairs,
                    base_name.to_string(),
                    value,
                );
            }
        }
        self.restore_composition_binds(composition_undo);
        // rubash#3456: a fatal arithmetic error in the prefix was already
        // diagnosed once by the composition above (and the stage status
        // folds to 1); GNU discards the whole element, so the child must
        // never spawn — return the dead member now, before any stdio
        // wiring or spawn. Dropping `process` here releases the pipe
        // ends it took, so the downstream reads EOF exactly as when
        // GNU's dead child closed them.
        if let Some(status) = self.take_prefix_arith_failure_absolute(&prefix_arith_before) {
            return Ok(self.dead_member_stage_result(String::new(), String::new(), status));
        }
        // rubash#5186: apply the composed child + prefix pairs through the
        // native-Windows conversion gate so later pipeline stages receive
        // Windows-form PATH/TMPDIR and converted path variables just like
        // direct external spawns.
        self.apply_external_child_pairs(&mut process, &program, pairs);
        let mut measured_stdin: Option<crate::executor::external_setup::MeasuredStdinFile> = None;
        if fd0_redirect_wins {
            self.apply_external_stdin_redirect(command, &mut process)?;
        } else if stdin_inherit {
            process.stdin(Stdio::inherit());
        } else if let Some(handle) = live_fd0 {
            // rubash#3149: the fd table's fd 0 is the live upstream
            // pipe read end — hand the child a duplicate of it (the
            // same shape as the stdout stream arm below, and GNU
            // execute_cmd.c:6373 do_piping dup2'ing the pipe onto
            // fd 0). The child then holds the producer pipe itself,
            // so no empty-payload writer thread is started and
            // child.stdin stays None.
            let duplicated =
                crate::fd::duplicate_handle_inheritable(handle).map_err(ExecuteError::IoError)?;
            process.stdin(stdio_from_fd_handle(duplicated));
        } else if self.pipeline_stage_measure_stdin.get() {
            let payload = crate::executor::substitution_metadata::shell_text_to_raw_bytes(input);
            if let Some((dup, tracker)) = self.create_measured_stdin_file(&payload) {
                // rubash#4924: share one open file description with stage 0 so
                // `pipeline_stdin_consumed` reports actual bytes read rather
                // than unconditionally claiming `input.len()`.
                process.stdin(Stdio::from(dup));
                measured_stdin = Some(tracker);
            } else {
                process.stdin(Stdio::piped());
            }
        } else {
            process.stdin(Stdio::piped());
        }

        // Bash applies a pipeline element's redirections before running the
        // command (redir.c do_redirection_internal), with the pipe bound to
        // fd 1 first (execute_cmd.c execute_pipeline): the element's FINAL
        // fd-1/fd-2 targets decide the child's wiring.
        //
        // niubash#144: when both targets are the stage pipe (`2>&1`,
        // `2>&3 3>&1`, `|&`), the child gets ONE shared pipe for both
        // streams — GNU's dup2 (redir.c:1169-1170) leaves both descriptors
        // on the pipe's write end, so the merged bytes interleave in true
        // write order; two pipes concatenated stdout-first would reorder
        // and withhold the stderr half. `|&` arrives as a trailing `2>&1`
        // redirect (normalize_pipeerr_stage, parse.y:1470-1487), so the
        // ordered walk — not a pipe == Some(2) special case — decides.
        //
        // When BOTH fds resolve onto one FILE description (`>f 2>&1`,
        // `>f |&` — the dup follows the file open), GNU holds both
        // descriptors on the SAME open file: the child writes both streams
        // live through it. Wire both ends of one append-open directly and
        // mark the stage pre-wired — the post-hoc routing pass would
        // otherwise re-truncate the file the child already wrote (its walk
        // re-opens `>f`). The walk above already applied the redirect's
        // create/truncate/noclobber semantics once.
        let (fd1_target, fd2_target) = self
            .pipeline_stage_stdio_targets(command)?
            .unwrap_or((OutputTarget::Stdout, OutputTarget::Stderr));
        let stderr_merges_into_stdout = matches!(fd1_target, OutputTarget::Stdout)
            && matches!(fd2_target, OutputTarget::Stdout);
        let stage_fds_share_one_file = match (&fd1_target, &fd2_target) {
            (OutputTarget::Path(a), OutputTarget::Path(b)) => a == b,
            (OutputTarget::SharedFile(a), OutputTarget::SharedFile(b)) => std::rc::Rc::ptr_eq(a, b),
            _ => false,
        };
        let mut merged_stage_reader = None;
        let mut merged_shared_file: Option<MergedSharedFile> = None;
        if stderr_merges_into_stdout {
            let (reader, writer) = os_pipe::pipe().map_err(ExecuteError::IoError)?;
            let writer_clone = writer.try_clone().map_err(ExecuteError::IoError)?;
            process.stdout(Stdio::from(writer_clone));
            process.stderr(Stdio::from(writer));
            merged_stage_reader = Some(reader);
        } else if stage_fds_share_one_file {
            // Both fds share ONE open file description in GNU — model it
            // with ONE merged pipe (true write order) and append the
            // drained bytes to the shared file after exit. The stage pipe
            // payload stays empty (GNU hands the downstream stage nothing).
            // Directly wiring the child's fds onto the file does not work
            // for every child here (msys children lose direct stage-wired
            // file handles), so the child only ever sees pipes.
            let (reader, writer) = os_pipe::pipe().map_err(ExecuteError::IoError)?;
            let writer_clone = writer.try_clone().map_err(ExecuteError::IoError)?;
            process.stdout(Stdio::from(writer_clone));
            process.stderr(Stdio::from(writer));
            merged_stage_reader = Some(reader);
            merged_shared_file = Some(match &fd1_target {
                OutputTarget::Path(path) => MergedSharedFile::Path(path.clone()),
                OutputTarget::SharedFile(file) => MergedSharedFile::Handle(file.handle),
                _ => unreachable!("guarded above"),
            });
            self.pipeline_stage_fds_pre_wired.set(true);
        } else {
            // niubash#345: a shell-writer pipeline producer wires the child's
            // fd 1 onto the inter-member pipe (the caller's `os_pipe` write
            // end) instead of a parent capture — GNU binds the stage pipe to
            // the element's fd 1 (execute_cmd.c:2702) and the element writes
            // it directly, dying of SIGPIPE when the consumer exits. The
            // parent keeps its own copy of the write end open until the stage
            // returns, then closes it so a finite producer's EOF reaches the
            // consumer.
            let streamed_stdout = if matches!(&fd1_target, OutputTarget::Stdout) {
                self.pipeline_stdout_stream
            } else {
                None
            };
            match streamed_stdout {
                Some(stream) => {
                    let duplicated = crate::fd::duplicate_handle_inheritable(stream)
                        .map_err(ExecuteError::IoError)?;
                    process.stdout(stdio_from_fd_handle(duplicated));
                }
                None => {
                    // rubash#1454: for the FINAL stage, fd 1's payload
                    // lands on the shell's own stdout (write_pipeline_output
                    // is the only consumer), so when that resolution is the
                    // host stdout itself, hand the child the real fd
                    // (GNU execute_cmd.c:2620) instead of a capture pipe
                    // the shell forwards after exit — the member then
                    // sees the terminal/file directly (pagers page).
                    // wait_with_output yields an empty stdout for the
                    // inherited end, so the returned payload stays empty.
                    if matches!(&fd1_target, OutputTarget::Stdout)
                        && self.pipeline_final_stage.get()
                        && self.final_member_stdout_streams_to_host(command)
                    {
                        process.stdout(Stdio::inherit());
                    } else {
                        process.stdout(Stdio::piped());
                    }
                }
            }
            match &fd2_target {
                // fd 2 still on the stage pipe (`2>&1 >f`: the dup ran
                // before fd 1 left for the file): pipe it and let the
                // routing pass place the payload on the pipe.
                OutputTarget::Stdout => {
                    process.stderr(Stdio::piped());
                }
                // fd 2 on the walk's file (`2>err`, `>f 2>&1`): pipe it and
                // let the routing pass place the payload in the file (its
                // walk applies the redirect's create/truncate semantics
                // again, then appends the payload — the file holds exactly
                // the stream's bytes in write order). Direct stage-side
                // file wiring is not reliable for every child (msys
                // children lose it), so the child only ever sees pipes.
                OutputTarget::Path(_) | OutputTarget::SharedFile(_) => {
                    process.stderr(Stdio::piped());
                }
                OutputTarget::Null => {
                    process.stderr(Stdio::null());
                }
                // Closed fd 2: pipe the payload so the routing pass reports
                // `write error: Bad file descriptor` with status 1 the way
                // GNU's EBADF write does.
                OutputTarget::Closed => {
                    process.stderr(Stdio::piped());
                }
                // rubash#3308: ambient dup snapshots of the shell's stdout
                // (`2>&1`), a coproc's input, /dev/full, a synthetic
                // /proc entry, and an in-memory channel have no direct
                // child handle — pipe them like the merged arm so the
                // driver's routing pass places the bytes at the resolved
                // target instead of the child inheriting the process
                // stderr past the binding.
                OutputTarget::ProcessStdout
                | OutputTarget::ProcessStdoutAt(_)
                | OutputTarget::CoprocStdin(_)
                | OutputTarget::FullDevice
                | OutputTarget::ProcContentWrite
                | OutputTarget::PipeChannel(_) => {
                    process.stderr(Stdio::piped());
                }
                // Ambient stderr, dup snapshots the walk cannot express, or
                // a failed walk: keep the per-redirect legacy handling.
                _ => {
                    if let Some(redirect) = &command.redirect_err {
                        let target = self.expand_redirect_target(redirect);
                        if !is_closed_redirect_target(&target)
                            && redirect_target_fd(&target).is_none()
                        {
                            if let Ok(file) = self.create_redirect_output_for(
                                Some(redirect),
                                &target,
                                redirect.clobber,
                            ) {
                                process.stderr(Stdio::from(file));
                            }
                        }
                    } else if let Some(redirect) = &command.redirect_err_append {
                        let target = self.expand_redirect_target(redirect);
                        if !is_closed_redirect_target(&target)
                            && redirect_target_fd(&target).is_none()
                        {
                            if let Ok(file) = open_redirect_append(&self.session_path(
                                shell_path_to_windows(&target, &self.shell_state.env_vars),
                            )) {
                                process.stderr(Stdio::from(file));
                            }
                        }
                    }
                }
            }
        }

        // rubash#2293: when the stdin face above rebound this
        // stage's fd 0 (fd0_redirect_wins), a numbered dup sourcing
        // fd 0 EARLIER in the element's list copies the element's
        // stdin channel — the payload the stage was fed through,
        // bound before the element's own walk runs
        // (execute_cmd.c:2620 execute_pipeline) — not the winner
        // the child's fd 0 will hold and not the shell's ambient
        // stdin. In this composition the payload exists only as
        // this spawner's `input` text, so materialize it into a
        // carrier pipe (the text-endpoint delivery shape) and hand
        // its read end to the shared delivery as fd 0's
        // at-position binding.
        let dup0_precedes_fd0_winner = fd0_redirect_wins && {
            let last_fd0 = command.redirects.iter().rposition(|entry| {
                entry.fd_var.is_none()
                    && entry
                        .fd
                        .unwrap_or(if entry.is_input_side() { 0 } else { 1 })
                        == 0
            });
            match last_fd0 {
                Some(last) => command.redirects.iter().take(last).any(|entry| {
                    entry.fd_var.is_none()
                        && matches!(entry.kind, crate::parser::RedirectKind::DuplicateInput)
                        && redirect_target_fd(&self.expand_redirect_target(entry)) == Some(0)
                }),
                None => false,
            }
        };
        let mut stage_stdio = super::external_inner::StageStdioContext {
            stdin_channel: None,
            dup_channels: Vec::new(),
        };
        let mut stage_stdin_carrier: Option<os_pipe::PipeReader> = None;
        if dup0_precedes_fd0_winner {
            if let Ok((reader, mut writer)) = os_pipe::pipe() {
                #[cfg(unix)]
                let channel = {
                    use std::os::unix::io::AsRawFd;
                    reader.as_raw_fd() as crate::fd::HANDLE
                };
                #[cfg(windows)]
                let channel = {
                    use std::os::windows::io::AsRawHandle;
                    reader.as_raw_handle() as crate::fd::HANDLE
                };
                #[cfg(not(any(unix, windows)))]
                let channel = 0 as crate::fd::HANDLE;
                let payload =
                    crate::executor::substitution_metadata::shell_text_to_raw_bytes(input);
                std::thread::spawn(move || {
                    #[cfg(unix)]
                    crate::signals::block_sigpipe_on_this_thread();
                    let _ = writer.write_all(&payload);
                });
                stage_stdio.stdin_channel = Some(channel);
                stage_stdin_carrier = Some(reader);
            }
        }

        // rubash#2293: a numbered OUTPUT dup of fd 1/2 whose source
        // slot a LATER list entry rebinds (`3>&1 1>f.txt`) copies
        // the stage channel at its position (execute_cmd.c:2620
        // execute_pipeline binds the pipes before the element's own
        // walk, redir.c:237 do_redirections). The child shares ONE
        // capture pipe per stdio slot, and the routing walk places
        // that capture whole at the slot's FINAL target — a dup
        // pinned onto the wired slot lands its bytes in the file
        // with fd 1's payload instead of on the stage pipe. Give
        // each such dup its own carrier pipe: the delivery pins the
        // carrier's write end at the dup's slot, a reader thread
        // drains it while the stage runs, and the drained payload
        // is placed at the dup's own resolved target (the stash
        // route_pipeline_stage_streams consumes, or the merged
        // branch below when this stage's streams are pre-wired).
        // The predicate mirrors deliver_numbered_dup's ladder
        // exactly, so a carrier exists precisely for the dups its
        // step (4) serves from the stage context: an ambient File
        // endpoint at the source is step (3)'s delivery, a closed
        // source delivers nothing, and walk/table bindings keyed by
        // slots >= 3 can never shadow a stdio source.
        let mut stage_dup_readers: Vec<(u32, u32, std::thread::JoinHandle<Vec<u8>>)> = Vec::new();
        let mut stage_dup_writers: Vec<os_pipe::PipeWriter> = Vec::new();
        for (position, entry) in command.redirects.iter().enumerate() {
            if entry.fd_var.is_some()
                || !matches!(entry.kind, crate::parser::RedirectKind::DuplicateOutput)
            {
                continue;
            }
            let Some(target_fd) = entry.fd.filter(|fd| *fd >= 3) else {
                continue;
            };
            let entry_target = self.expand_redirect_target(entry);
            if !redirect_target_is_dup_spelling(&entry_target) {
                continue;
            }
            let Some(source_fd) = redirect_target_fd(&entry_target) else {
                continue;
            };
            if !(1..=2).contains(&source_fd) || self.fd_table.is_closed(source_fd) {
                continue;
            }
            if matches!(
                self.fd_table.write_endpoint(source_fd),
                Some(crate::executor::fd_table::FdWriteEndpoint::File(_))
                    | Some(crate::executor::fd_table::FdWriteEndpoint::CoprocStdin { .. })
            ) {
                continue;
            }
            let rebound_later = command.redirects.iter().enumerate().any(|(index, later)| {
                index > position
                    && later.fd_var.is_none()
                    && later
                        .fd
                        .unwrap_or(if later.is_input_side() { 0 } else { 1 })
                        == source_fd
            });
            if !rebound_later {
                continue;
            }
            let Ok((reader, writer)) = os_pipe::pipe() else {
                continue;
            };
            #[cfg(unix)]
            let channel = {
                use std::os::unix::io::AsRawFd;
                writer.as_raw_fd() as crate::fd::HANDLE
            };
            #[cfg(windows)]
            let channel = {
                use std::os::windows::io::AsRawHandle;
                writer.as_raw_handle() as crate::fd::HANDLE
            };
            #[cfg(not(any(unix, windows)))]
            let channel = 0 as crate::fd::HANDLE;
            stage_stdio
                .dup_channels
                .push((target_fd, source_fd, channel));
            stage_dup_writers.push(writer);
            stage_dup_readers.push((
                target_fd,
                source_fd,
                std::thread::spawn(move || {
                    use std::io::Read;
                    let mut reader = reader;
                    let mut payload = Vec::new();
                    let _ = reader.read_to_end(&mut payload);
                    payload
                }),
            ));
        }

        // rubash#1688 + rubash#2255: this sequential stage spawner
        // builds its child by hand, so run the SAME fd delivery
        // spawn_external_process runs for a simple command
        // (apply_external_fd_delivery): the ambient descriptors are
        // pinned/stamped (a member of a mixed pipeline otherwise sees
        // EBADF on every `exec` fd) AND the stage's own numbered
        // redirects are opened and delivered — GNU applies the
        // element's own redirections in its fork before exec
        // (redir.c:237 do_redirections), so a stage child must find
        // its `3<seed` binding at fd 3.
        // rubash#3875: the stage gate's preopened map is threaded
        // here from execute_pipeline_stage_inner (the gate runs
        // there, the spawn here) — the stage's fd>=3 delivery binds
        // the gate's descriptions instead of re-opening by path
        // (the probe-then-bind residual of rubash#3828).
        let stage_fd_delivery_dups =
            self.apply_external_fd_delivery(command, &mut process, Some(&stage_stdio), preopened);
        // rubash#438: pin the buffered process-substitution pipe read ends at
        // their /dev/fd/N numbers in the child (fork-exec dup2), so the
        // literal argv word resolves through the OS /dev/fd layer.
        #[cfg(unix)]
        crate::executor::dev_fd_operands::attach_unix_dev_fd_operands(&mut process, &dev_ops);
        self.stamp_spawn_cwd(&mut process);
        suppress_orphan_console(&mut process);
        let spawned = crate::fault_injection::spawn_command(&mut process);
        // The child holds its own duplicated inheritable handles;
        // close the parent-side duplicates the fd delivery opened —
        // the same unwind spawn_external_process performs once its
        // spawn resolves, on both outcomes.
        for dup in stage_fd_delivery_dups {
            crate::fd::close_handle(dup);
        }
        // rubash#2293: the child holds its own dup2'd copy of the
        // stdin channel after the pin; drop the parent-side carrier
        // read end now that the spawn resolved, so the writer
        // thread sees EOF/EPIPE and ends.
        drop(stage_stdin_carrier);
        // rubash#2293: same unwind for the dup carriers — the child
        // holds its own dup2'd copy of each write end after the
        // pin; drop the parent's writers now that the spawn
        // resolved, so the reader threads see EOF when the child
        // exits.
        drop(stage_dup_writers);
        // rubash#2293: join the dup carrier readers and fold their
        // payloads into (target fd, source fd, text) triples. One
        // slot carries one binding: a later dup to the same target
        // overwrote the earlier one's pin in the child (GNU's
        // sequential dup2, redir.c:1193), so only the LAST carrier
        // per target holds the slot's payload.
        let mut collect_dup_payloads = move || -> Vec<(u32, u32, String)> {
            let mut payloads: Vec<(u32, u32, String)> = Vec::new();
            for (target_fd, source_fd, reader) in std::mem::take(&mut stage_dup_readers) {
                let bytes = reader.join().unwrap_or_default();
                if bytes.is_empty() {
                    continue;
                }
                let text = crate::executor::substitution_metadata::bytes_to_shell_text(&bytes);
                payloads.retain(|(fd, _, _)| *fd != target_fd);
                payloads.push((target_fd, source_fd, text));
            }
            payloads
        };
        let mut child = match spawned {
            Ok(child) => child,
            Err(error) => {
                // rubash#3091: a failed stage spawn is the forked
                // element's shell_execve verdict (execute_cmd.c:
                // 6126-6159 — EACCES -> 126 "Permission denied",
                // ENOENT -> 127 "No such file or directory"): the
                // child reports the classified diagnostic on ITS
                // fd 2 and exits with that status, and wait_for
                // records it into PIPESTATUS — the pipeline is not
                // aborted. Return the diagnostic as this stage's
                // fd-2 payload: the driver's routing pass places it
                // at the member's resolved fd-2 target (a `2>f`
                // file, the stdout channel on `2>&1`, /dev/null).
                // Two shapes bypass that return: the pre-wired
                // shared-file arm (`>f 2>&1`) whose routing the
                // driver skips — release the latch so the walk
                // places the payload in the file — and a closed
                // fd 2, where the dead child's fprintf fails
                // silently and nothing is emitted.
                let (diagnostic, status) =
                    self.member_spawn_failure(&program, &expanded_name, &error);
                let _ = collect_dup_payloads();
                if merged_shared_file.is_some() {
                    self.pipeline_stage_fds_pre_wired.set(false);
                }
                if matches!(fd2_target, OutputTarget::Closed) {
                    return Ok(self.dead_member_stage_result(String::new(), String::new(), status));
                }
                return Ok(self.dead_member_stage_result(String::new(), diagnostic, status));
            }
        };
        // rubash#2602: the child exists — arm the operand record's
        // deferred finish (disarmed across the setup span above). A
        // failed spawn returns just above with the record still
        // disarmed, so its donors stay untouched.
        dev_ops.arm_finish();
        adopt_orphan_console(child.id());
        // Drop the Command NOW: std retains the `Stdio::from(PipeWriter)`
        // values set above, and a live Command keeps the merged pipe's
        // write end open in the parent — the drain below would never see
        // EOF even after the child exits. The child holds its own
        // duplicated inheritable handles (the fork-and-dup of GNU's
        // execute_pipeline element setup).
        drop(process);
        // niubash#158: feed the stdin payload from a writer thread. Writing
        // synchronously deadlocks when the payload exceeds the stdin pipe's
        // capacity and the child is a pass-through that already filled its
        // own (still undrained) stdout pipe: the shell blocks in write_all,
        // the child stops reading, and the drain below never starts
        // (`cat bigfile | cat`). GNU never mediates this write — the
        // upstream element writes the inter-member pipe directly
        // (execute_cmd.c:2645-2711) and dies on SIGPIPE when the reader
        // goes away — so a broken-pipe result here (the child exited
        // early, e.g. `head -1`) is the child's choice and is swallowed
        // like SIGPIPE's silence, not propagated as a stage error.
        let stdin_writer = child.stdin.take().map(|mut stdin| {
            let payload = crate::executor::substitution_metadata::shell_text_to_raw_bytes(input);
            // The child was handed the whole payload; model it as consumed
            // (same approximation as comsub_stdin_writeback — a spawned
            // process's read() calls are not observable here).
            //
            // `input` is transport text and this delta is folded into
            // FUNCTION_STDIN_OFFSET, a transport byte index into the same
            // buffer (`function_stdin_remaining`/`read_function_stdin` slice
            // `input[offset..]`). Advance by the TRANSPORT length, never the
            // raw payload length: a raw delta under-advances by the carrier
            // overhead (x6 per control byte, x2 per high byte) and replays
            // bytes the child already consumed (niubash#383 follow-up).
            self.pipeline_stdin_consumed.set(Some(input.len()));
            std::thread::spawn(move || {
                // The payload write must survive a broken pipe as a plain
                // EPIPE (see the spawn comment): SIGPIPE is SIG_DFL for
                // the shell process since rubash#1333, so block it here.
                #[cfg(unix)]
                crate::signals::block_sigpipe_on_this_thread();
                // rubash#2693: but the EPIPE itself is the verdict GNU's
                // producer dies on — an upstream element writing the
                // inter-member pipe gets SIGPIPE when the reader closes
                // it (execute_cmd.c:2645-2711; the forked element's
                // reset_signal_handlers at execute_cmd.c:1670 leaves
                // SIGPIPE at SIG_DFL). Report whether this feed died on
                // it so the driver can mark the PRODUCING stage 141 —
                // the emulation's producer finished into a buffer, so
                // this is the only place the event exists.
                stdin
                    .write_all(&payload)
                    .err()
                    .is_some_and(|error| super::shell_options::is_broken_pipe_error(&error))
            })
        });
        // rubash#4620: when this external stage writes to the stage pipe
        // (`fd1_target == Stdout`, unstreamed) and the downstream stage never
        // reads stdin (`pipeline_stage_dead_pipe`), draining the capture pipe
        // to EOF hides the broken pipe from the child — so under `trap '' PIPE`
        // the child exits 0 and the post-stage boundary check blindly rewrites
        // PIPESTATUS to silent 141 instead of letting the child observe EPIPE
        // and emit its own write-error diagnostic. Close the parent's read end
        // before waiting so the child gets a real kernel EPIPE / SIGPIPE
        // respecting its inherited SIGPIPE disposition (on non-Unix, which has
        // no kernel SIGPIPE, only close early when SIGPIPE is ignored so
        // default/caught dispositions keep silent 141 via the boundary check).
        let dead_pipe_stage_stdout = self.pipeline_stage_dead_pipe
            && matches!(fd1_target, OutputTarget::Stdout)
            && merged_shared_file.is_none()
            && self.pipeline_stdout_stream.is_none()
            && {
                #[cfg(unix)]
                {
                    true
                }
                #[cfg(not(unix))]
                {
                    matches!(
                        crate::builtins::trap::get_trap_action(
                            &self.shell_state.env_vars,
                            "SIGPIPE"
                        ),
                        Some(action) if action.is_empty()
                    )
                }
            };
        if let Some(reader) = merged_stage_reader {
            // One pipe carries the merged stream in true write order; drain
            // it while the child runs, then reap. rubash#2020: on Windows
            // the drain runs on a reader thread and the child wait polls
            // the engine signal mailbox between slices (a recorded ^C
            // settles 128+sig instead of running the member to natural
            // end); unix keeps the plain blocking read-to-EOF-then-wait
            // (the kernel already records group deliveries).
            self.note_foreground_wait();
            let (status, mut merged) = if dead_pipe_stage_stdout {
                drop(reader);
                (
                    super::pipeline_exec::wait_pipeline_member_interruptibly(self, &mut child)?,
                    Vec::new(),
                )
            } else {
                super::pipeline_exec::wait_pipeline_stage_merged_output(self, &mut child, reader)?
            };
            // The child is gone; its stdin pipe is broken, so the payload
            // writer thread (spawned above) has finished or is about to.
            if stdin_writer
                .map(|writer| writer.join().unwrap_or_default())
                .unwrap_or_default()
            {
                self.pipeline_stage_feed_sigpipe.set(true);
            }
            if let Some(tracker) = measured_stdin {
                let consumed_raw = tracker.finish().unwrap_or(0);
                let delta = crate::executor::substitution_metadata::shell_text_prefix_for_raw_len(
                    input,
                    consumed_raw,
                );
                self.pipeline_stdin_consumed.set(Some(delta));
            }
            merged.extend(self.finish_dev_fd_operands(dev_ops));
            if let Some(target) = merged_shared_file {
                // The merged pipe stood for BOTH fds on one shared file
                // (`>f 2>&1`, `>f |&`): the ordered walk already applied
                // the redirect's open/truncate once, so append the drained
                // bytes in true write order and hand the downstream stage
                // an empty pipe (GNU's next element reads nothing).
                match target {
                    MergedSharedFile::Path(path) => {
                        // rubash#2121: open through the registry-
                        // classifying append (open_append_target), not
                        // a raw filesystem open of the session-mapped
                        // word — for `/dev/tcp/... 2>&1` on an external
                        // pipeline stage the raw open turned the net
                        // word into a bogus filesystem path (ENOENT,
                        // zero connects, stage rc 1) where GNU connects
                        // once and delivers the merged bytes. Plain
                        // files take the same session-anchored mapped
                        // append as before (rubash#1964).
                        let file = self
                            .open_append_target(&path)
                            .map_err(ExecuteError::IoError)?;
                        file.write_all(&merged)?;
                    }
                    MergedSharedFile::Handle(handle) => {
                        crate::fd::write_all(handle, &merged).map_err(ExecuteError::IoError)?;
                    }
                }
                // rubash#2293: this stage's streams are pre-wired
                // (the driver skips routing), so a dup carrier's
                // payload is placed here: a source-1 carrier holds
                // stage-pipe bytes (the return's stdout), a
                // source-2 carrier holds stderr-channel bytes.
                let mut dup_stdout = String::new();
                let mut dup_stderr = String::new();
                for (_, source_fd, text) in collect_dup_payloads() {
                    if source_fd == 1 {
                        dup_stdout.push_str(&text);
                    } else {
                        dup_stderr.push_str(&text);
                    }
                }
                return Ok(Some((
                    dup_stdout,
                    dup_stderr,
                    crate::executor::wait_status::process_exit_status(&status),
                )));
            }
            // rubash#2293: both channels merged into the pipe, but
            // the driver still routes this stage — stash the dup
            // carriers' payloads for route_pipeline_stage_streams.
            self.stage_dup_channel_payloads.borrow_mut().extend(
                collect_dup_payloads()
                    .into_iter()
                    .map(|(target_fd, _, text)| (target_fd, text)),
            );
            return Ok(Some((
                crate::executor::substitution_metadata::bytes_to_shell_text(&merged),
                String::new(),
                crate::executor::wait_status::process_exit_status(&status),
            )));
        }
        self.note_foreground_wait();
        if dead_pipe_stage_stdout {
            drop(child.stdout.take());
        }
        // rubash#2020: the drain+wait face of a sequential stage member. On
        // Windows the captured stdout/stderr drain on reader threads while
        // the child wait polls the engine signal mailbox between slices (a
        // recorded ^C settles 128+sig instead of running the member to its
        // natural end — the parent used to sit in the blocking read for the
        // member's whole lifetime); unix keeps the plain wait_with_output.
        let output = super::pipeline_exec::wait_pipeline_stage_output(self, &mut child)?;
        // Same reaping boundary as the merged branch above: the exited child
        // broke the stdin pipe, the payload writer thread ends on its
        // broken-pipe write, and joining here keeps the thread's lifetime
        // inside the stage call.
        if stdin_writer
            .map(|writer| writer.join().unwrap_or_default())
            .unwrap_or_default()
        {
            self.pipeline_stage_feed_sigpipe.set(true);
        }
        if let Some(tracker) = measured_stdin {
            let consumed_raw = tracker.finish().unwrap_or(0);
            let delta = crate::executor::substitution_metadata::shell_text_prefix_for_raw_len(
                input,
                consumed_raw,
            );
            self.pipeline_stdin_consumed.set(Some(delta));
        }

        // rubash#2293: stash the dup carriers' payloads for the
        // driver's routing pass — route_pipeline_stage_streams
        // resolves each dup's fd at its own list position and
        // places the payload there (fd 1's own capture, routed to
        // the file `1>f.txt` installed, must not swallow it).
        self.stage_dup_channel_payloads.borrow_mut().extend(
            collect_dup_payloads()
                .into_iter()
                .map(|(target_fd, _, text)| (target_fd, text)),
        );

        let mut stdout_bytes = output.stdout;
        stdout_bytes.extend(self.finish_dev_fd_operands(dev_ops));
        // Both-fds-on-the-pipe shapes took the merged-pipe branch above and
        // returned early; here the streams stay separate and the driver's
        // route_pipeline_stage_streams places each payload (fd 2 on the
        // pipe = `2>&1 >f` lands on stdout's pipe content, a file target
        // lands in the file).
        let stderr_bytes = output.stderr;

        Ok(Some((
            crate::executor::substitution_metadata::bytes_to_shell_text(&stdout_bytes),
            crate::executor::substitution_metadata::bytes_to_shell_text(&stderr_bytes),
            crate::executor::wait_status::process_exit_status(&output.status),
        )))
    }
}
