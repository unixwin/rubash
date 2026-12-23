use super::*;

impl Executor {
    /// The definition-site source recorded for a function definition
    /// (rubash#2732). GNU make_cmd.c:746-762 `make_function_def`: the
    /// recorded `source_file` is BASH_SOURCE[0] at definition time when
    /// the array is non-empty; when it is empty the default runs
    /// "environment" (before shell initialization — unreachable here,
    /// environment imports never pass through `define_function`),
    /// then `"main"` for an interactive shell, then `dollar_vars[0]`
    /// for the `-c` form. The engine's stack top is BASH_SOURCE[0]
    /// whenever a frame exists (a script file, a sourced file, the
    /// `-c` seed), so only the empty-stack interactive case diverges:
    /// a function defined at the interactive top level records
    /// `"main"`, not the shell-name seed `current_bash_source`
    /// falls back to. `current_bash_source` itself is left alone —
    /// its other consumer (the call-frame fallback for imported
    /// functions) and the diagnostic name faces share it.
    pub(in crate::executor) fn definition_source(&self) -> String {
        if self.shell_state.bash_source_stack.is_empty() && self.invocation_interactive() {
            return "main".to_string();
        }
        self.current_bash_source()
    }

    pub(in crate::executor) fn define_function(
        &mut self,
        cmd: &CommandNode,
        function: &FunctionCommand,
    ) -> Result<(), ExecuteError> {
        // GNU parse.y:3249 alias_expand_token expands aliases in the READER
        // — including inside a function body — so an alias supplying a
        // compound opener (`alias forever='while :;'` → `while :; do`)
        // parses structurally. The token-level body parse is alias-blind;
        // when it produced a parse error the verbatim body text is kept on
        // FunctionCommand::unparsed_body_source for ONE alias-aware retry
        // here before the diagnostic stands (modernish `forever do` loops
        // inside sourced .mm module bodies).
        let function_storage;
        let mut function = function;
        let mut body_alias_expanded = false;
        if let Some((source, base_line)) = function.unparsed_body_source.clone() {
            if let Some(mut body) = self.retry_function_body_with_aliases(&source, base_line) {
                // rubash#3209: the retried body never passed the
                // function parser, so apply the definition-line
                // restamp it would have received there (bare `name()`
                // definitions only).
                if !function.keyword && function.has_parentheses {
                    if let Some(definition_line) = cmd.line {
                        crate::parser::restamp_function_body_first_command(
                            &mut body,
                            definition_line,
                        );
                    }
                }
                function_storage = FunctionCommand {
                    body,
                    unparsed_body_source: None,
                    ..function.clone()
                };
                function = &function_storage;
                body_alias_expanded = true;
            }
        }
        // rubash#131: GNU parses a function definition as one unit — a
        // syntax error anywhere in the body aborts the reader at the
        // definition (parse.y parse_command -> report_syntax_error; e.g. an
        // extglob case pattern with the shopt off). The parser bubbles the
        // body's marker onto this node (support.rs
        // propagate_subtree_parse_error); the compound dispatch reaches
        // this point before the generic preamble, so report the
        // near-token diagnostic here.
        if let Some(spec) = cmd.get_assignment("__RUBASH_PARSE_ERROR_NEAR__") {
            self.mark_parse_error();
            let mut fields = spec.split(crate::executor::markers::PARSE_ERROR_FIELD_SEP);
            let token = fields.next().unwrap_or_default();
            let line = fields
                .next()
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(1);
            eprintln!(
                "{}syntax error near unexpected token `{token}'",
                self.parser_error_prefix_for_line(line)
            );
            self.record_run_diagnostic(
                format!("syntax error near unexpected token `{token}'"),
                Some(line),
            );
            // parse.y:6865: no offending-line echo in an interactive shell.
            if self.offending_line_echo_enabled() {
                if let Some(source) = cmd.get_assignment("__RUBASH_PARSE_SOURCE__") {
                    eprintln!("{}`{source}'", self.parser_error_prefix_for_line(line));
                }
            }
            self.exit_code = 2;
            return Err(ExecuteError::ExitCode(2));
        }
        // TODO(parse.y/execute_cmd.c): Bash stores a COMMAND tree plus source
        // metadata and function attributes. Keep the parsed body in a small
        // function table until the command representation is complete.
        // GNU execute_cmd.c::execute_intern_function -> general.c::
        // valid_function_word: a function name that contains `$', was quoted
        // or escaped, or is a `<(...)'/`>(...)' process-substitution-like
        // word is rejected with err_invalidid (non-fatal, rc=1, in default
        // mode). Under POSIX mode, special-builtin names are rejected as
        // "is a special builtin" and non-identifiers with err_invalidid;
        // both are fatal (EX_BADUSAGE=2, aborting the current subshell or
        // script via jump_to_top_level(ERREXIT)).
        let name_raw = function.name_metadata.raw.clone();
        let name_quoted = name_raw != function.name
            && (name_raw.contains('\'') || name_raw.contains('"') || name_raw.contains('\\'));
        let procsubst_like = name_raw.starts_with("<(") || name_raw.starts_with(">(");
        // rubash#462: an unquoted backquote span is part of the name WORD the
        // same way `$( ... )' is; GNU valid_function_word rejects the word
        // (`` `echo f`': not a valid identifier').
        let invalid_identifier =
            function.name.contains('$') || name_quoted || procsubst_like || name_raw.contains('`');
        let posix_mode = self.posix_mode_enabled();
        // The definition executes as a command under the ambient line
        // (execute_cmd.c: the definition's diagnostics use the global
        // line_number, which the reader/enclosing frame pinned — a
        // top-level definition reports its own parse-end line, one
        // inside `( ... )' the subshell's `)' line, rubash#3183). The
        // body's own end line is only the last-resort fallback for
        // frames that pinned nothing.
        let name_error_line = self
            .ambient_line
            .get()
            .or(cmd.end_line)
            .or(cmd.line)
            .or(function.body_end_line);
        let name_error_prefix = |executor: &Self| {
            name_error_line.map_or_else(
                || executor.diagnostic_prefix(),
                |line| executor.diagnostic_prefix_for_line(line),
            )
        };
        if invalid_identifier {
            // GNU error.c report_error writes to fd 2 as bound by the
            // enclosing redirections — `eprintln!` leaked this through
            // `( f(){ :; } ) 2>/dev/null` and `case $(...) esac 2>/dev/null`
            // (modernish ROFUNC.t).
            self.write_diagnostic_fd2(
                format!(
                    "{}`{}': not a valid identifier\n",
                    name_error_prefix(self),
                    name_raw
                )
                .as_bytes(),
            );
            if posix_mode {
                self.exit_code = 2;
                return Err(ExecuteError::FatalFunctionError(2));
            }
            self.exit_code = 1;
            return Ok(());
        }
        if posix_mode && is_posix_special_builtin(&function.name) {
            self.write_diagnostic_fd2(
                format!(
                    "{}`{}': is a special builtin\n",
                    name_error_prefix(self),
                    function.name
                )
                .as_bytes(),
            );
            self.exit_code = 2;
            return Err(ExecuteError::FatalFunctionError(2));
        }
        // GNU 5.3 builds with POSIX_RESTRICT_FUNCNAME undefined
        // (config-top.h:211), so posix mode does NOT reject non-identifier
        // function names (execute_cmd.c execute_intern_function only sets
        // pflags&1 under that ifdef). `!! () { fc -s "$@"; }` under
        // `set -o posix` defines the function (func.tests func5.sub).
        // GNU execute_cmd.c:6325-6331 (execute_intern_function): the
        // `readonly function' error fires only when find_function()
        // returns an EXISTING function and that function is readonly —
        // the guard protects a redefinition, never a first definition.
        // rubash#2543: a respawned `&`/`>(...)` child receives the
        // `__RUBASH_READONLY_FUNCTIONS` attribute transport at env import
        // (init.rs) BEFORE its `-c` prelude defines the inherited
        // functions (background_function_prelude — GNU's fork-inheritance
        // stand-in; a real fork copies the table by memory,
        // execute_cmd.c make_child, and defines nothing). Checking the
        // mark alone made every prelude definition of a readonly
        // function fail, printing a `name: readonly function' noise wall
        // and dropping the function entirely from the child (modernish:
        // 40 lines per async respawn). Gate on the function EXISTING as
        // GNU does: the prelude's first definition is admitted, and a
        // redefinition of the now-existing readonly function (by the
        // child's body) still errors.
        if self.shell_state.functions.contains_key(&function.name)
            && marked_env_names(&self.shell_state.env_vars, READONLY_FUNCTIONS)
                .iter()
                .any(|name| name == &function.name)
        {
            self.write_diagnostic_fd2(
                format!(
                    "{}{}: readonly function\n",
                    self.diagnostic_prefix(),
                    function.name
                )
                .as_bytes(),
            );
            self.exit_code = 1;
            return Ok(());
        }
        // rubash#2202: in a respawned child this body was re-parsed
        // from the prelude's collapsed re-render, so its node lines
        // name the prelude, not the original source. When the spawn
        // stamped the function's source span, re-seed the stored
        // body's lines from it (consumed once: a later redefinition
        // in this shell keeps its own parse lines). GNU needs no
        // such step — its forked child executes the parent's parsed
        // tree directly (execute_cmd.c:5351ff).
        let mut body_commands = function.body.clone();
        if let Some(spans) = self
            .shell_state
            .respawn_function_line_spans
            .remove(&function.name)
        {
            crate::parser::apply_command_line_spans(&mut body_commands, &spans);
        }
        self.shell_state.functions.insert(
            function.name.clone(),
            Rc::new(Ast {
                commands: body_commands,
            }),
        );
        // GNU expands aliases in the reader while the definition is
        // parsed (parse.y:3013 alias_expand_token), so the stored body is
        // already expanded. lexer::alias_stream does that for streamed
        // input; a body parsed from executor-level input (sourced `.`
        // file, eval) keeps raw words, so flag it — execute_function
        // suspends the ambient streamed marker for the body's duration
        // and the executor-level expand_aliases does the work then
        // (modernish `alias not='! '` inside sourced .mm function bodies).
        // A body that just succeeded through the alias-aware retry above
        // is already expanded like reader input — flag it as streamed.
        if self.alias_streamed() || body_alias_expanded {
            unmark_env_name(
                &mut self.shell_state.env_vars,
                UNSTREAMED_FUNCTION_BODIES,
                &function.name,
            );
        } else {
            mark_env_name(
                &mut self.shell_state.env_vars,
                UNSTREAMED_FUNCTION_BODIES,
                &function.name,
            );
        }
        if let Some(line) = cmd.line {
            self.shell_state.function_definition_locations.insert(
                function.name.clone(),
                FunctionDefinitionLocation {
                    line,
                    source: self.definition_source(),
                    body_open_line: function.body_open_line,
                },
            );
        } else {
            self.shell_state
                .function_definition_locations
                .remove(&function.name);
        }
        if command_has_input_or_output_redirects(cmd) {
            let mut redirects = CommandNode::new();
            redirects.redirect_in = cmd.redirect_in.clone();
            redirects.redirect_out = cmd.redirect_out.clone();
            redirects.append = cmd.append.clone();
            redirects.redirect_err = cmd.redirect_err.clone();
            redirects.redirect_err_append = cmd.redirect_err_append.clone();
            redirects.heredoc = cmd.heredoc.clone();
            redirects.heredoc_body = cmd.heredoc_body.clone();
            redirects.here_string = cmd.here_string.clone();
            redirects.here_string_carrier = cmd.here_string_carrier.clone();
            // rubash#1867: the numbered heredoc/herestring bodies live
            // in the parallel store — without them the call-time bind
            // sees the redirect nodes but no bodies to stage.
            redirects.heredoc_redirects = cmd.heredoc_redirects.clone();
            // GNU execute_cmd.c:5205 binds the definition's BODY command
            // (function_cell), whose `redirects' list carries the numbered
            // entries (`} 5</dev/null'); execute_command re-applies them
            // whenever the function runs (execute_cmd.c:854). Keep the
            // ordered list so the call-time wrap can bind the numbered fds
            // (fatal.sh FTL_FNREDIR: `fn 5<&-' must not close what the
            // definition opened for the body).
            redirects.redirects = cmd.redirects.clone();
            self.shell_state
                .function_definition_redirects
                .insert(function.name.clone(), redirects);
        } else {
            self.shell_state
                .function_definition_redirects
                .remove(&function.name);
        }
        // Print/roundtrip metadata: body kind plus the definition-level
        // redirect list (the generic `redirects` field collects `} >&2`
        // style trailing redirections at parse time).
        self.shell_state.function_def_infos.insert(
            function.name.clone(),
            FunctionDefInfo {
                body_kind: Some(function.body_kind),
                def_redirects: crate::parser::ast_print::collected_redirects(cmd),
            },
        );
        self.exit_code = 0;
        Ok(())
    }

    /// Retry a function body whose token-level parse produced a parse-error
    /// node, this time through the alias text stream (`expand_aliases_in_
    /// source` — parse.y:3249 alias_expand_token/push_string). Returns the
    /// re-parsed body only when it is parse-error-free; otherwise the
    /// original diagnostic stands.
    pub(in crate::executor) fn retry_function_body_with_aliases(
        &self,
        source: &str,
        base_line: usize,
    ) -> Option<Vec<CommandNode>> {
        let expanded = self.comsub_body_alias_splice(source);
        if expanded == source {
            return None;
        }
        let mut tokens = crate::lexer::tokenize(&expanded);
        if base_line > 1 {
            for token in &mut tokens {
                token.position += base_line - 1;
                // rubash#3605: end_position shares position's line space.
                token.end_position += base_line - 1;
                // rubash#3605: the gather end line shifts in lockstep
                // (see script_driver.rs).
                token.heredoc_end_line = token.heredoc_end_line.map(|line| line + base_line - 1);
            }
        }
        let body = crate::parser::parse_with_options(
            &tokens,
            crate::parser::ParseLoopOptions {
                stray_close_is_error: true,
                source_text: Some(expanded.into()),
                ..Default::default()
            },
        )
        .commands;
        crate::parser::find_body_parse_error(&body)
            .is_none()
            .then_some(body)
    }

    pub(in crate::executor) fn function_name_for_command_word(&self, word: &str) -> Option<String> {
        if self.shell_state.functions.contains_key(word) {
            return Some(word.to_string());
        }
        let unescaped = word.replace("\\=", "=");
        if unescaped != word && self.shell_state.functions.contains_key(&unescaped) {
            Some(unescaped)
        } else {
            None
        }
    }

    pub(in crate::executor) fn execute_function(
        &mut self,
        name: &str,
        args: &[String],
        call_cmd: &CommandNode,
    ) -> Result<(), ExecuteError> {
        // rubash#815 profiler: the function entry/exit seam (GNU
        // execute_cmd.c:5200 execute_function). The Drop guard attributes
        // every exit form — normal return, `return`, `exit`, and the
        // expansion-failure / exit-code aborts — exactly once, so abort
        // shapes land on the function boundary like GNU's unwind-protected
        // frame restore does. Off path: one relaxed AtomicBool load.
        let _profiler_frame = super::profiler::enter_function(name);
        // GNU execute_cmd.c:5242 unwind_protect_int(line_number_for_err_trap):
        // a function body's leaf stamps are per-frame — on return the tracker
        // restores to the CALL's value, so an enclosing compound's redirect
        // failure reports the call line (rubash#3553).
        let saved_err_trap_line = self.err_trap_line.get();
        let result = self.execute_function_dispatch(name, args, call_cmd);
        self.err_trap_line.set(saved_err_trap_line);
        // rubash#846: a function call is a call boundary (GNU
        // execute_cmd.c:5200 execute_function runs the body as a fresh
        // frame) — an inner compound's own redirect failure arrives here
        // as plain status, never flipped. Discard the mark; the caller
        // judges by status only (`! f` with a failing redirect inside f
        // flips normally).
        self.compound_redirect_failed.set(false);
        result
    }

    /// The unprofiled body of [`Self::execute_function`] (seam wrapper above).
    fn execute_function_dispatch(
        &mut self,
        name: &str,
        args: &[String],
        call_cmd: &CommandNode,
    ) -> Result<(), ExecuteError> {
        // rubash#2281: take any {var} closes the function fast path
        // deferred for this call (defer_fd_var_closes_for_function_
        // call). They are performed inside the redirect wraps below,
        // once the call's binds are installed; an early return drops
        // them unapplied, which is the net-zero outcome for a call
        // whose body never runs. Other execute_function call sites
        // never defer, so the take is empty there.
        let deferred_fd_var_closes = std::mem::take(&mut self.fd_var_deferred_closes);
        let Some(body) = self.shell_state.functions.get(name).cloned() else {
            return Ok(());
        };
        // GNU Bash execute_cmd.c:5200 (execute_function) plus
        // variables.c:5944 (sv_funcnest): the nesting limit comes only from a
        // numeric $FUNCNEST > 0. An unset FUNCNEST (funcnest_max = 0), a zero
        // value, or a non-numeric value imposes no limit at all; there is no
        // built-in default cap (func4.sub recurses to completion when unset).
        // The chosen limit is reported in the diagnostic.
        let funcnest: Option<usize> = self
            .shell_state
            .env_vars
            .get("FUNCNEST")
            .and_then(|value| value.trim().parse::<usize>().ok());
        let nesting_limit: Option<usize> = match funcnest {
            Some(limit) if limit > 0 => Some(limit),
            _ => None,
        };
        if let Some(nesting_limit) = nesting_limit {
            if self.shell_state.function_depth >= nesting_limit {
                eprintln!(
                    "{}{}: maximum function nesting level exceeded ({})",
                    self.error_prefix(),
                    name,
                    nesting_limit
                );
                // GNU execute_cmd.c:5200-5206 execute_function: on
                // overflow bash runs the unwind protects, sets
                // funcnest = 0 and jump_to_top_level(DISCARD) — the
                // rest of the current command unit is discarded (the
                // `f; echo rc:$?` list never prints rc:) while the
                // reader continues with the NEXT unit
                // (eval.c:111-127: DISCARD keeps a nonzero
                // last_command_exit_value, disposes the rest of the
                // current command, and breaks back to the reader).
                // ExpansionFailure is rubash's DISCARD spelling: it
                // propagates untouched through the surviving frames —
                // whose epilogues run the frame unwind (locals,
                // positional params, function_depth -= 1), the
                // run_unwind_protects analogue that lands funcnest
                // back at 0 — is absorbed at an eval string boundary
                // (the rest of the eval string discarded, the outer
                // script continues), ends a subshell frame, and the
                // unit driver settles it as the unit's status so the
                // reader proceeds. A plain Ok return let the list
                // continue instead (rubash#2721).
                self.exit_code = 1;
                return Err(ExecuteError::ExpansionFailure(1));
            }
        }
        let definition_redirects = self
            .shell_state
            .function_definition_redirects
            .get(name)
            .cloned();
        let body_needs_redirects = definition_redirects
            .as_ref()
            .is_some_and(function_redirects_affect_body)
            || function_redirects_affect_body(call_cmd);
        // The stdio slots (1/2) the definition redirect list rebinds. Those
        // bindings are applied to the fd table AFTER the call-site ones, so
        // the call-site's per-leaf stdio splice for such a slot is moot —
        // and harmful, because the splice re-applies at every leaf after the
        // definition binding (rubash#726: `f(){ echo ERR >&2; } 2>&1; f 2>e`
        // must print ERR, not write e).
        let definition_stdio_fds: Vec<u32> = definition_redirects
            .as_ref()
            .map(|definition| {
                definition
                    .redirects
                    .iter()
                    .filter(|redirect| redirect.fd_var.is_none())
                    .flat_map(|redirect| match redirect.kind {
                        crate::parser::RedirectKind::Output
                        | crate::parser::RedirectKind::Append
                        | crate::parser::RedirectKind::ClobberOutput
                        | crate::parser::RedirectKind::DuplicateOutput
                        | crate::parser::RedirectKind::CloseOutput => {
                            let fd = redirect.fd.unwrap_or(1);
                            (fd <= 2).then_some(fd).into_iter().collect::<Vec<_>>()
                        }
                        crate::parser::RedirectKind::CombinedOutput
                        | crate::parser::RedirectKind::CombinedAppend => vec![1, 2],
                        _ => Vec::new(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let redirected_body = if body_needs_redirects {
            let mut commands = body.commands.clone();
            // GNU applies the invocation's redirects first
            // (execute_cmd.c:5606, execute_builtin_or_function's
            // do_redirections on the call's redirect list before dispatch)
            // and the stored DEFINITION redirects only when the body
            // command itself runs (execute_cmd.c:854 do_redirections over
            // tc->redirects, the body copy from execute_function:5205) —
            // the definition-level binding is the inner one and wins for
            // the body. `fn() { command : <&5; } 5</dev/null` called as
            // `fn 5<&-' therefore keeps fd 5 open in the body (fatal.sh
            // FTL_FNREDIR); splicing in the definition redirects first let
            // the call-site `5<&-' close what the body still needed.
            self.apply_function_call_redirects(&mut commands, call_cmd, &definition_stdio_fds)?;
            if let Some(definition_redirects) = &definition_redirects {
                self.apply_function_call_redirects(&mut commands, definition_redirects, &[])?;
            }
            Some(Ast { commands })
        } else {
            None
        };
        let body_ast = redirected_body.as_ref().unwrap_or_else(|| body.as_ref());
        // GNU shares fd 0 between caller and function: capture the parent's
        // FUNCTION_STDIN cursor before function_call_stdin carves the
        // remainder so the child's consumed prefix can fold back onto it.
        let parent_stdin_base = self
            .shell_state
            .env_vars
            .get(FUNCTION_STDIN_OFFSET)
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(0);
        let mut fd0_bindings: Vec<FunctionCallStdinBinding> = Vec::new();
        // rubash#2239: the inherited fd-0 entry displaced below while
        // this call's staged FUNCTION_STDIN text serves the body;
        // restored on the exit path next to the fd0_bindings restore.
        let mut displaced_fd0_entry: Option<Option<crate::executor::fd_table::FdEntry>> = None;
        let (call_stdin, stdin_carved_from_parent) =
            if let Some(definition_redirects) = &definition_redirects {
                match self.function_call_stdin(definition_redirects)? {
                    (Some(input), carved, binding) => {
                        if let Some(binding) = binding {
                            fd0_bindings.push(binding);
                        }
                        (Some(input), carved)
                    }
                    (None, _, binding) => {
                        // GNU execute_cmd.c: the definition redirects apply
                        // inside execute_function (execute_command_internal
                        // over the body copy), i.e. after the call-site
                        // redirects, so a definition `< file` that installed
                        // a live fd 0 wins and the call site must not
                        // overwrite it.
                        if binding.is_some() {
                            if let Some(binding) = binding {
                                fd0_bindings.push(binding);
                            }
                            (None, false)
                        } else {
                            let (input, carved, binding) = self.function_call_stdin(call_cmd)?;
                            if let Some(binding) = binding {
                                fd0_bindings.push(binding);
                            }
                            (input, carved)
                        }
                    }
                }
            } else {
                let (input, carved, binding) = self.function_call_stdin(call_cmd)?;
                if let Some(binding) = binding {
                    fd0_bindings.push(binding);
                }
                (input, carved)
            };
        // GNU redir.c do_redirections applies the call's redirects last;
        // when materialized FUNCTION_STDIN text serves the body, a device
        // bind installed by an earlier redirect would shadow it — undo.
        if call_stdin.is_some() {
            while let Some(binding) = fd0_bindings.pop() {
                self.restore_function_call_fd0(binding);
            }
            // rubash#2239: the same supersession must hold against the
            // INHERITED fd-0 entry. GNU installs the call's heredoc on
            // fd 0 itself for the body's duration (execute_cmd.c:854
            // do_redirections, RX_UNDOABLE, undone on return), so no
            // frame binding survives underneath it. Rubash stages the
            // body as FUNCTION_STDIN text instead and leaves the entry
            // in place — and every consumer that consults the fd table
            // before the mirror (the external spawn wiring's File arm,
            // the stdin pull's source predicate) then reads the frame's
            // binding, classically a `</dev/null` on an enclosing
            // test_eval_-style frame, and the payload is lost. The
            // null-device exemption in function_call_stdin only holds
            // for consumers that fall through to the mirror; displace
            // the entry for the body's duration so they all see the
            // staged text. (The compound-command twin of this move is
            // bind_command_fd0_input, rubash#2170.)
            displaced_fd0_entry = Some(self.fd_table.entries.remove(&0));
        }
        // Set inside the entry block when this call actually pushes
        // BASH_ARGC/BASH_ARGV frames (extdebug only — see below), so the
        // exit path pops exactly what this call pushed (rubash#1051).
        let mut pushed_bash_args = false;
        // rubash#1141: set inside the entry block when the call replaces
        // FUNCTION_STDIN, holding the enclosing stream's production
        // schedule for the exit path to restore.
        let mut saved_timed_stdin: Option<Option<super::timed_input::SharedTimedInput>> = None;
        let (old_function, old_function_stdin, old_function_stdin_offset, old_positional_params) = {
            let old_function = self
                .shell_state
                .env_vars
                .get("__RUBASH_CURRENT_FUNCTION")
                .cloned();
            let old_function_stdin_offset = self
                .shell_state
                .env_vars
                .get(FUNCTION_STDIN_OFFSET)
                .cloned();
            let old_positional_params = self.shell_state.positional_window_cloned();
            self.shell_state
                .env_vars
                .insert("__RUBASH_CURRENT_FUNCTION".to_string(), name.to_string());
            // Installing the call's text hands back the displaced
            // buffer; only a call that keeps the channel copies it for
            // the unconditional restore below.
            let mut old_function_stdin = match &call_stdin {
                Some(_) => None,
                None => self.shell_state.env_vars.get(FUNCTION_STDIN).cloned(),
            };
            if let Some(input) = call_stdin {
                old_function_stdin = self
                    .shell_state
                    .env_vars
                    .insert(FUNCTION_STDIN.to_string(), input);
                self.shell_state
                    .env_vars
                    .insert(FUNCTION_STDIN_OFFSET.to_string(), "0".to_string());
                // rubash#1141: a stdin carved from the parent's stream
                // keeps the stream's production schedule, re-based to
                // the carve point; input staged from a redirect is
                // locally produced and carries no schedule.
                saved_timed_stdin = Some(self.timed_stdin.take());
                if stdin_carved_from_parent {
                    self.timed_stdin = saved_timed_stdin
                        .as_ref()
                        .and_then(|saved| saved.as_ref())
                        .and_then(|timing| timing.borrow().shifted(parent_stdin_base))
                        .map(|timing| timing.shared());
                }
            }
            self.shell_state
                .function_name_stack
                .insert(0, name.to_string());
            let call_line = self
                .shell_state
                .env_vars
                .get("__RUBASH_CURRENT_LINE")
                .cloned()
                .or_else(|| call_cmd.line.map(|line| line.to_string()))
                .unwrap_or_else(|| "0".to_string());
            // GNU execute_function:5311-5317 pushes the call line onto
            // BASH_LINENO (array_push) instead of overwriting the bottom
            // frame: inside fn called at line N, BASH_LINENO=(N, "0"), so
            // ${BASH_LINENO[1]} is "0" ("main()'s file is the same as the first caller",
            // dbg-support.tests) and `caller` sees the full caller chain
            // (probe: BASH_LINENO[1]=[] vs GNU [0]).
            self.shell_state.bash_lineno_stack.insert(0, call_line);
            // GNU execute_cmd.c:5310-5313 execute_function: the call
            // frame's BASH_SOURCE entry is `shell_fn->source_file` —
            // the file the function was DEFINED in — not the caller's
            // current source. Rubash records that site in
            // function_definition_locations at definition time
            // (rubash#1587: filling slot 0 from the caller made it
            // always duplicate slot 1 and lose the definition file).
            // Functions with no recorded definition site (imported
            // from the environment) keep the caller-source fallback,
            // whose empty case is the "environment" frame label.
            let source = self
                .shell_state
                .function_definition_locations
                .get(name)
                .map(|location| location.source.clone())
                .filter(|source| !source.is_empty())
                .unwrap_or_else(|| self.current_bash_source());
            self.shell_state.bash_source_stack.insert(
                0,
                if source.is_empty() {
                    "environment".to_string()
                } else {
                    source
                },
            );
            // GNU execute_cmd.c:5342-5347 execute_function: push_args
            // runs ONLY in debugging_mode (extdebug). Without it the
            // BASH_ARGV/BASH_ARGC cells stay empty — populating them
            // unconditionally leaked call-stack data to introspection
            // and left ${#BASH_ARGC[@]} disagreeing with declare -p
            // (rubash#1051).
            if crate::builtins::shopt::option_enabled(&self.shell_state.env_vars, "extdebug") {
                pushed_bash_args = true;
                // execute_cmd.c:5337: init_bash_argv() runs before the
                // push when debugging — the first materialization
                // installs the bottom frame from the CURRENT positional
                // parameters (the caller's context), which then persists
                // for the shell's lifetime (rubash#1051). rubash#3909:
                // call the shared init, not an inline latch — it is a
                // no-op once bash_argv_initialized is set (startup
                // arming with no args must not install a frame here;
                // oracle: `-O extdebug -c 'shopt -u extdebug; shopt -s
                // extdebug; f(){ declare -p BASH_ARGC; }; f a'` ->
                // ([0]="1") with no bottom frame).
                self.init_bash_argv();
                self.shell_state
                    .bash_argc_stack
                    .insert(0, args.len().to_string());
                for arg in args {
                    self.shell_state.bash_argv_stack.insert(0, arg.clone());
                }
            } else if crate::builtins::shopt::compatibility_level(&self.shell_state.env_vars) <= 44
                && self.shell_state.bash_arg_bottom.borrow().is_none()
                && !self.shell_state.bash_argv_initialized.get()
            {
                // rubash#1110 item 4 / rubash#1051 integration: GNU
                // execute_cmd.c:5337-5339 runs init_bash_argv at
                // function entry when debugging_mode OR
                // shell_compatibility_level <= 44, so a compat <= 44
                // call materializes the BASH_ARGV/BASH_ARGC arrays
                // even without extdebug — but push_args still runs
                // only in debugging_mode, so no call frame is added.
                // The frame the entry-time init pushes is EMPTY
                // (observed against the GNU 5.3.20 oracle in every
                // entry order: script args X Y, `set -- P Q R` first,
                // nested entry — in-function reads always show
                // BASH_ARGC=(0), BASH_ARGV=()); the positional content
                // frame appears only when materialization happened
                // earlier (startup, extdebug enable, or a top-level
                // read via variables.c get_bashargcv). Once installed,
                // the frame persists for later reads at any level.
                // rubash#3909: unless bash_argv_initialized is
                // already set (startup arming): GNU's entry-time init
                // is then a no-op and no empty frame appears (oracle:
                // `-O extdebug -c 'shopt -u extdebug; shopt -s
                // compat44; f(){ declare -p BASH_ARGC; }; f a'` ->
                // ()), hence the flag guard on this branch.
                *self.shell_state.bash_arg_bottom.borrow_mut() = Some(Vec::new());
            }
            self.set_positional_params(args.to_vec());
            (
                old_function,
                old_function_stdin,
                old_function_stdin_offset,
                old_positional_params,
            )
        };
        self.shell_state.local_var_scopes.push(HashMap::new());
        self.shell_state.local_attr_scopes.push(HashMap::new());
        self.shell_state.local_typed_scopes.push(HashMap::new());
        self.shell_state.function_depth += 1;
        let old_debug_trap_function_line = self.debug_trap_function_line;
        if self.debug_trap_running {
            self.debug_trap_function_line = body.commands.first().and_then(|command| command.line);
        }
        // GNU execute_cmd.c:5351 sets line_number = function_line_number =
        // tc->line (the body-open line) at entry, and 5383-5387 runs the
        // DEBUG trap there ("so we can trap at the start of a function's
        // execution rather than the execution of the body's first command").
        // The fire only happens when the function inherits the DEBUG trap
        // (5270: trace attribute or functrace); otherwise
        // restore_default_signal(DEBUG_TRAP) removed it. run_debug_trap's own
        // in-progress guard keeps the DEBUG trap handler function itself from
        // firing (sigmodes[DEBUG_TRAP] & SIG_INPROGRESS).
        let functrace = self.shell_state.env_vars.shell_option_enabled("functrace");
        let function_traced = functrace || self.function_has_trace_attribute(name);
        // GNU execute_cmd.c:5269-5278: save the inherited DEBUG action and
        // remove it for the body unless the function inherits the trap; the
        // body may still set a new DEBUG trap, which then fires for the
        // remaining body commands (trap.tests: "func[29] funcdebug").
        // GNU execute_cmd.c:5269 reads `TRAP_STRING (DEBUG_TRAP)` (NULL for an
        // ignored trap `trap '' DEBUG`), so an ignored DEBUG trap is never
        // cleared on function entry and `trap -p DEBUG` still prints
        // `trap -- '' DEBUG` inside the function (rubash#4411).
        let saved_debug_action =
            crate::builtins::trap::get_trap_action_fast_ref(&self.shell_state.env_vars, "DEBUG")
                .filter(|action| !action.is_empty())
                .map(str::to_string);
        if saved_debug_action.is_some() && !function_traced {
            crate::builtins::trap::clear_debug_trap(&mut self.shell_state.env_vars);
        }
        // GNU execute_cmd.c:5279-5286: error_trace_mode (set -E) is what makes
        // functions inherit the ERR trap; without it restore_default_signal
        // removes the inherited ERR action for the body, so `trap -p ERR`
        // inside the function reports an empty context (issue #520) — the
        // display now matches the effective non-inherited state.
        let errtrace = self.shell_state.env_vars.shell_option_enabled("errtrace");
        let saved_err_action =
            crate::builtins::trap::get_trap_action_fast_ref(&self.shell_state.env_vars, "ERR")
                .filter(|action| !action.is_empty())
                .map(str::to_string);
        if saved_err_action.is_some() && !errtrace {
            crate::builtins::trap::clear_error_trap(&mut self.shell_state.env_vars);
        }
        // GNU execute_cmd.c:5291-5303: functions inherit the RETURN trap
        // only when tracing is on globally (functrace) or for the function
        // itself (`declare -ft`, trace_p) — and never while the DEBUG trap
        // is executing. Otherwise the inherited action is removed for the
        // body; a trap the body installs is global and last-set-wins, so a
        // nested inner install still fires at the OUTER return (rubash#1105:
        // outer return runs B, not A or nothing).
        // rubash#349: the _fast form returns the identical Option<String>
        // (same reset-list verdict) without building the reset BTreeSet on
        // every function call.
        let saved_return_action =
            crate::builtins::trap::get_trap_action_fast_ref(&self.shell_state.env_vars, "RETURN")
                .filter(|action| !action.is_empty())
                .map(str::to_string);
        let return_trap_removed =
            saved_return_action.is_some() && (!function_traced || self.debug_trap_running);
        if return_trap_removed {
            crate::builtins::trap::clear_return_trap(&mut self.shell_state.env_vars);
        }
        let definition_line = self
            .shell_state
            .function_definition_locations
            .get(name)
            .map(|location| location.line);
        // GNU execute_cmd.c:5351: `line_number = function_line_number =
        // tc->line` — tc is the function's BODY group command, so the
        // ambient line for the body is the `{` line, not the `name()`
        // definition line (they differ for multi-line definitions; the
        // select identifier check inherits it, execute_cmd.c:3001-3010).
        let body_open_line = call_cmd
            .function_command
            .as_ref()
            .and_then(|function| function.body_open_line)
            .or(self
                .shell_state
                .function_definition_locations
                .get(name)
                .and_then(|location| location.body_open_line))
            .or(definition_line);
        // GNU execute_cmd.c:5387-5391: the entry fire's DebugDecision — a
        // non-zero trap status under debugging_mode skips the body entirely
        // and the RETURN trap does not run for the skipped frame
        // (execute_cmd.c:5391-5407 keeps both the body execution and
        // run_return_trap inside the not-skipped branch; P-1, adjudicated
        // against the GNU 5.3.20 oracle — probes p1a/p1a2: body absent,
        // RETURN trap silent). The skipped call's status is the trap's
        // status — `result = run_debug_trap()` flows through (p1a: 1,
        // p1a2: 127) — NOT EXECUTION_SUCCESS; that rule belongs to the
        // simple-command seam (execute_cmd.c:4510).
        // WP-3: an attached session also admits this seam (function
        // breakpoints, design 5.2); with no DEBUG action installed the
        // funnel only consults the session.
        let mut debug_entry_return: Option<i32> = None;
        let debug_entry_skip_status = if function_traced || self.debugger_session_here() {
            if let Some(line) = body_open_line {
                self.set_current_line_value(line);
            }
            // GNU's the_printed_command at the entry fire (execute_cmd.c:5387)
            // is still the call's simple-command text built from the PARSED
            // words — `f x "y z"` keeps its source quoting. call_cmd here has
            // already been through word expansion (expand_command_words drops
            // word_metadata), which loses that quoting. __RUBASH_LAST_COMMAND
            // is recorded by set_current_command from the pre-expansion node,
            // so it carries the same raw source text GNU prints.
            let command_text = self
                .shell_state
                .env_vars
                .get("__RUBASH_LAST_COMMAND")
                .cloned()
                .filter(|text| !text.is_empty() && !call_cmd.words.is_empty())
                .unwrap_or_else(|| {
                    crate::executor::command_text::bash_command_source_text(call_cmd)
                });
            match self.run_debug_trap(crate::debugger::SeamKind::FunctionEntry, &command_text) {
                Ok(skip) => skip,
                // rubash#1162: a `return` inside the DEBUG action at the
                // entry fire (funcnest is already incremented, so the
                // action runs in this function's frame) returns from THIS
                // function — GNU bashdb semantics. Feed it into the normal
                // result path below instead of letting it escape
                // execute_function, where nothing consumes Return and it
                // aborted the whole script at the top-level driver.
                Err(ExecuteError::Return(status)) => {
                    debug_entry_return = Some(status);
                    None
                }
                Err(error) => return Err(error),
            }
        } else {
            None
        };
        // GNU execute_function (execute_cmd.c:5269+) applies the call's
        // redirections to real descriptors for the body's duration
        // (redir.c do_redirections, undone on return), so `f 3>&1` makes a
        // body's `1>&3` resolve fd 3 to the call's binding. The body's
        // ambient line_number is the body-open line
        // (execute_cmd.c:5351 line_number = function_line_number = tc->line).
        //
        // GNU execute_cmd.c:5249 (unwind_protect_int (loop_level)) and
        // :5358 (`if (shell_compatibility_level > 43) loop_level = 0;'):
        // a function body starts a fresh loop scope, so `break'/'continue'
        // do NOT cross the function barrier back into the caller's loop —
        // they hit check_loop_level's "only meaningful in a loop" path and
        // return success without unwinding (modernish QRK_BCDANGER: bash
        // 5.x is quirk-ABSENT). Restore the caller's depth after the body
        // like the unwind-protect does.
        // rubash#1110 item 1: at compat level <= 43 the reset does NOT
        // happen — the caller's loop_level carries into the body, so a
        // `break` inside the function breaks the caller's loop.
        let saved_loop_depth = self.shell_state.loop_depth;
        if crate::builtins::shopt::compatibility_level(&self.shell_state.env_vars) > 43 {
            self.shell_state.loop_depth = 0;
        }
        // The fresh loop scope covers fork-inherited depth too: a function
        // called from a comsub body inside a loop still hits
        // check_loop_level's empty case (rubash#1064/#1065 boundary rule).
        let saved_inherited_loop_depth = self.shell_state.inherited_loop_depth;
        self.shell_state.inherited_loop_depth = 0;
        // GNU execute_cmd.c:5205 (execute_function) runs a copy of the
        // stored body command, and execute_command_internal:854 applies
        // the DEFINITION's redirect list when that body command runs —
        // after the invocation's redirects (execute_builtin_or_function's
        // do_redirections at execute_cmd.c:5606) — so the definition-level
        // bindings are the innermost ones and win for the body:
        // `fn() { command : <&5; } 5</dev/null' called as `fn 5<&-' keeps
        // fd 5 open inside the body (modernish fatal.sh FTL_FNREDIR).
        //
        // Bind the definition's whole ordered output list — stdio slots
        // included, not only the numbered (>2) entries — on the real fd
        // table. The per-leaf stdio splice in apply_function_call_redirects
        // carries at most one stdout/stderr leg and is skipped once the
        // call-site splice claimed the slot, so a definition-level
        // `2>&1 >err' never reached the body (rubash#726: `f(){ echo OUT;
        // echo ERR >&2; } 2>&1 >err; f 1>out' sent OUT to stdout). Only the
        // stdout/stderr OPEN/APPEND legs are spliced per-leaf (a dup leg is
        // never spliced — see is_stdout_splice_redirect), and the definition
        // is spliced AFTER the call site, so the ordered fd-table binding is
        // what makes the definition authoritative. open_compound_output_
        // redirects walks left to right like redir.c:767-955; an injected
        // call-site splice on a slot it rebinds is then skipped because the
        // fd-table binding wins (injected_redirect_fd_is_bound).
        // Numbered INPUT legs keep their existing binding path.
        let is_output_leg = |redirect: &Redirect| {
            matches!(
                redirect.kind,
                crate::parser::RedirectKind::Output
                    | crate::parser::RedirectKind::Append
                    | crate::parser::RedirectKind::ClobberOutput
                    | crate::parser::RedirectKind::DuplicateOutput
                    | crate::parser::RedirectKind::CloseOutput
                    | crate::parser::RedirectKind::CombinedOutput
                    | crate::parser::RedirectKind::CombinedAppend
            )
        };
        let definition_body_redirects = definition_redirects.as_ref().map(|definition| {
            let mut selected = CommandNode::new();
            selected.redirects = definition
                .redirects
                .iter()
                .filter(|redirect| {
                    redirect.fd_var.is_none()
                        && (is_output_leg(redirect) || redirect.fd.is_some_and(|fd| fd > 2))
                })
                .cloned()
                .collect();
            // rubash#1867: keep the numbered heredoc/herestring bodies
            // that pair with the selected redirect nodes (same fd > 2
            // cut) so with_numbered_fd_bindings can stage them.
            selected.heredoc_redirects = definition
                .heredoc_redirects
                .iter()
                .filter(|redirect| redirect.fd.is_some_and(|fd| fd > 2))
                .cloned()
                .collect();
            selected
        });
        // The body's own read-time alias state governs its execution,
        // not the caller's ambient stream state: a body flagged
        // UNSTREAMED_FUNCTION_BODIES still holds unexpanded alias words,
        // so lift the ambient streamed marker for its duration; any
        // other body was already expanded by its reader, so pin the
        // marker for its duration instead (see the else arm below).
        // rubash#4324 C4: is_marked answers the same membership question
        // allocation-free — UNSTREAMED_FUNCTION_BODIES is not one of the
        // ten attribute keys, so both paths resolve to the serialized
        // string split (VarTable::string_is_marked); marked_env_names
        // built a Vec<String> of every unstreamed name per call.
        let body_unstreamed = self
            .shell_state
            .env_vars
            .is_marked(UNSTREAMED_FUNCTION_BODIES, name);
        let saved_alias_streamed = if body_unstreamed {
            self.suspend_alias_streamed()
        } else {
            // rubash#2511: a streamed body was already alias-expanded by
            // the reader that produced it. GNU expands aliases only while
            // reading (parse.y read_token_word -> alias_expand_token);
            // execute_cmd.c execute_function runs the stored body tree
            // verbatim, so a definition-time expansion must never be
            // re-applied at the call. The streamed marker is an ambient
            // property of the caller's input stream, not of this body:
            // left to the ambient state, a streamed body called from an
            // unmarked context is expanded a second time (modernish's
            // `alias let='let --'` is baked into stored bodies at
            // definition and doubled to `let -- --` at the call). Pin
            // the marker for the body's duration so the protection
            // travels with the body that earned it; both arms hand
            // resume_alias_streamed the caller's previous marker value.
            self.mark_alias_streamed()
        };
        // execute_cmd.c:5391: the skipped body keeps the call's success
        // status — no body execution, no RETURN trap (both live inside the
        // `debugging_mode == 0 || result == EXECUTION_SUCCESS` branch). The
        // unwind restores below run for the skip path too, like
        // run_unwind_frame does in GNU.
        let result = if let Some(status) = debug_entry_return {
            Err(ExecuteError::Return(status))
        } else if debug_entry_skip_status.is_some() {
            Ok(())
        } else {
            self.with_compound_output_redirects(call_cmd, |executor| {
                // rubash#1867: the call's numbered input redirects and
                // heredoc/herestring entries bind around the body,
                // outside the definition's own bindings (GNU applies
                // the call's do_redirections first, the definition's
                // stored redirects inside execute_function).
                executor.with_call_numbered_input_redirects(call_cmd, |executor| {
                    // rubash#2281: the call's deferred {var} closes
                    // land here — both redirect wraps have installed
                    // the call's binds, so a close recorded after a
                    // bind of the same descriptor (`f 3<f {v}<&-`)
                    // revokes that bind, as GNU's one ordered walk
                    // (execute_cmd.c:5606) does. Their snapshots
                    // replay as soon as the body finishes, before the
                    // wraps unwind their own restores.
                    let close_snapshots =
                        executor.apply_deferred_fd_var_closes(&deferred_fd_var_closes, call_cmd);
                    let body_result = {
                        let body_run = |executor: &mut Executor| {
                            executor.with_ambient_line(body_open_line, |executor| {
                                executor.execute_ast_inner(&body_ast.commands)
                            })
                        };
                        match &definition_body_redirects {
                            Some(definition) => {
                                executor.with_numbered_fd_bindings(definition, body_run)
                            }
                            None => body_run(executor),
                        }
                    };
                    if !close_snapshots.is_empty() {
                        executor.restore_fd_var_close_snapshots(close_snapshots);
                    }
                    body_result
                })
            })
        };
        self.resume_alias_streamed(saved_alias_streamed);
        self.shell_state.loop_depth = saved_loop_depth;
        self.shell_state.inherited_loop_depth = saved_inherited_loop_depth;
        // GNU execute_cmd.c:5269+ — the call's input redirections are
        // undone when the function returns.
        while let Some(binding) = fd0_bindings.pop() {
            self.restore_function_call_fd0(binding);
        }
        // rubash#2239: reinstate the fd-0 entry the staged body
        // displaced on entry (see the displacement above).
        if let Some(entry) = displaced_fd0_entry.take() {
            match entry {
                Some(entry) => {
                    self.fd_table.entries.insert(0, entry);
                }
                None => {
                    self.fd_table.entries.remove(&0);
                }
            }
        }
        // rubash#2546: a fatal ExitCode/LastpipeExit unwind while `set -e`
        // is live is GNU's longjmp to the top level, which SKIPS every
        // unwind protect execute_function registered — not only
        // uw_restore_funcarray_state (the frame leak below) but also
        // uw_maybe_set_debug_trap / uw_maybe_set_error_trap /
        // uw_maybe_set_return_trap (execute_cmd.c:5276/5286/5301). The
        // dying scope's trap table therefore survives into the EXIT
        // action: an untraced function disarmed the DEBUG trap at entry
        // (execute_cmd.c:5278 restore_default_signal), the restore never
        // runs, and run_debug_trap (trap.c:1275, `sigmodes[DEBUG_TRAP] &
        // SIG_TRAPPED` gate) does not fire for the EXIT action's
        // commands — GNU prints no DEBUG record for the failing command
        // (probes 2026-11-02: untraced-function nounset failure under
        // `set -eu` takes zero in-action DEBUG firings, while a top-level
        // failure or a functrace'd function takes the re-presentation
        // firing). With `-e` off the DISCARD unwind runs the protects
        // first (sig.c:387 top_level_cleanup -> run_unwind_protects),
        // the trap IS restored before the EXIT trap, and the action's
        // first command takes its re-presentation firing wearing the
        // frozen BASH_COMMAND. The gate below (sampled once, reused by
        // the frame-leak block) is that distinction.
        let exit_unwind = matches!(
            result,
            Err(ExecuteError::ExitCode(_)) | Err(ExecuteError::LastpipeExit(_))
        ) && self.errexit_enabled();
        // GNU execute_cmd.c uw_maybe_set_debug_trap: at function exit the
        // saved DEBUG action is restored only when the body did not set a
        // new one, so a trap set inside the function persists after return
        // (trap.tests listing shows the funcdebug action after func).
        // exit_unwind skips the restore: GNU's protect never runs on the
        // fatal -e unwind (rubash#2546).
        if let Some(action) = saved_debug_action {
            if !function_traced && !exit_unwind {
                crate::builtins::trap::maybe_restore_debug_trap(
                    &mut self.shell_state.env_vars,
                    action,
                );
            }
        }
        // GNU execute_cmd.c uw_maybe_set_error_trap: the saved ERR action
        // comes back when the body did not set its own — except on the
        // fatal -e unwind, where the protect is skipped like the DEBUG
        // restore above (rubash#2546).
        if let Some(action) = saved_err_action {
            if !errtrace && !exit_unwind {
                crate::builtins::trap::maybe_restore_error_trap(
                    &mut self.shell_state.env_vars,
                    action,
                );
            }
        }
        self.debug_trap_function_line = old_debug_trap_function_line;
        // GNU restores line_number to the function definition line when the
        // body group finishes (the group's execute_command_internal unwinds
        // line_number to the value set at 5351), so the RETURN trap action
        // and the DEBUG fire for its command see the definition line
        // (dbg-support.tests: "debug lineno: 30 fn1" and
        // "return lineno: 30 fn1" at fn1's exit).
        if result.is_ok() {
            if let Some(line) = definition_line {
                self.set_current_line_value(line);
            }
        }
        // GNU: `exit` inside a function body longjmps to the top level
        // (builtins/exit.def -> jump_to_top_level) — the function never
        // RETURNS, so the RETURN trap does not fire (rubash#1283). The
        // body result carries the exit as Err(ExitCode) (or LastpipeExit
        // for a lastpipe-stage exit); skip the trap for exactly those
        // unwinds. `return N` (Err(Return)) and normal completion still
        // fire it.
        let trap_return_status = if matches!(
            result,
            Err(ExecuteError::ExitCode(_)) | Err(ExecuteError::LastpipeExit(_))
        ) {
            None
        } else if debug_entry_skip_status.is_some() {
            // P-1 (adjudicated at the entry fire above): GNU does not
            // run the RETURN trap for an entry-skipped frame —
            // execute_cmd.c:5391-5407 keeps run_return_trap inside the
            // not-skipped branch.
            None
        } else {
            self.run_function_return_trap()?
        };
        // DE-04 (design 5.4): every frame that returns — by completion,
        // by entry skip, or by an entry force-return — is reported to
        // the session at this site, with the status the caller will
        // observe. Exit unwinds are not returns: the session learns of
        // them through DE-09 instead.
        if !matches!(
            result,
            Err(ExecuteError::ExitCode(_)) | Err(ExecuteError::LastpipeExit(_))
        ) {
            let (route, frame_status) = if let Some(status) = debug_entry_skip_status {
                (crate::debugger::ReturnRoute::EntrySkipped, status)
            } else if let Some(status) = debug_entry_return {
                (
                    crate::debugger::ReturnRoute::EntryForceReturn,
                    trap_return_status.unwrap_or(status),
                )
            } else {
                let status = match &result {
                    Ok(()) => trap_return_status.unwrap_or(self.exit_code),
                    Err(ExecuteError::Return(status)) => trap_return_status.unwrap_or(*status),
                    _ => self.exit_code,
                };
                (crate::debugger::ReturnRoute::Completed, status)
            };
            let caller_location = call_cmd.line.map(|line| {
                let file = self
                    .shell_state
                    .bash_source_stack
                    .get(1)
                    .or_else(|| self.shell_state.bash_source_stack.first())
                    .cloned()
                    .unwrap_or_default();
                crate::debugger::SourceLocation::new(file, line as u32)
            });
            self.debugger_note_frame_returned(name, route, frame_status, caller_location)?;
        }
        // GNU execute_cmd.c run_unwind_frame ("function_calling") AFTER the
        // run_return_trap fires: uw_maybe_set_return_trap restores the saved
        // action only when the body left the trap untrapped
        // (trap_if_untrapped). Restoring before the fire would make an
        // untraced function wrongly fire the inherited trap; restoring only
        // when removed mirrors the unwind-protect registration (traced
        // functions register none, so a body `trap - RETURN` there persists).
        // exit_unwind skips this restore too: uw_maybe_set_return_trap is
        // one of the protects the fatal -e longjmp never runs
        // (rubash#2546, same as the DEBUG/ERR restores above).
        if return_trap_removed && !exit_unwind {
            if let Some(action) = saved_return_action {
                crate::builtins::trap::maybe_restore_return_trap(
                    &mut self.shell_state.env_vars,
                    action,
                );
            }
        }
        {
            self.shell_state.function_depth -= 1;
            self.restore_function_locals();
            self.set_positional_params(old_positional_params);
            // rubash#2482: an ExitCode/LastpipeExit unwind while
            // `set -e` is live is GNU's longjmp to the top level —
            // execute_function's frame pop (the uw_restore_funcarray_
            // state unwind protect, execute_cmd.c:5329, run by
            // run_unwind_frame at :5418 on the normal return) never
            // runs on that path, so the EXIT trap action executes
            // with the dying call stack still installed (the reader
            // loop's ERREXIT case, eval.c:102-106, documents the
            // intent: "keep the execution context in a shell function
            // if we were executing one"). Mirror it: leave this frame
            // on the three stacks and count the leak; the EXIT trap
            // funnel (drop_exit_unwind_leaked_frames) removes the
            // leaked frames once the action has run, and fork-boundary
            // state restores roll them back with the stacks.
            //
            // The gate is exactly GNU's live errexit flag
            // (flags.c:263: exit_immediately_on_error = errexit_flag),
            // sampled here at the dying frame: with `-e` live at the
            // failure point the frames stay (probes: errexit failure,
            // expansion DISCARD, and the DISCARD under a `||`
            // suppression — suppression is a per-command ignore_return
            // flag and does NOT clear exit_immediately_on_error);
            // with `-e` off (or turned off inside the dying function)
            // the expansion DISCARD unwind runs the protects first
            // (subst.c exp_jump_to_top_level -> sig.c:387
            // top_level_cleanup -> run_unwind_protects) and the EXIT
            // trap sees a clean stack. An `exit` builtin's own unwind
            // needs no leak — its trap already ran at the dispatch
            // site with the frames in place — and a leak there is
            // dropped unused by the funnel, so it is harmless.
            // (The condition is the one hoisted above the DEBUG
            // restore — the trap restores and the frame leak key off
            // the same unwind class, rubash#2546.)
            if exit_unwind {
                self.shell_state
                    .exit_unwind_leaked_frames
                    .set(self.shell_state.exit_unwind_leaked_frames.get() + 1);
            } else {
                if !self.shell_state.function_name_stack.is_empty() {
                    self.shell_state.function_name_stack.remove(0);
                }
                if !self.shell_state.bash_lineno_stack.is_empty() {
                    self.shell_state.bash_lineno_stack.remove(0);
                }
                if !self.shell_state.bash_source_stack.is_empty() {
                    self.shell_state.bash_source_stack.remove(0);
                }
            }
            if pushed_bash_args {
                if !self.shell_state.bash_argc_stack.is_empty() {
                    self.shell_state.bash_argc_stack.remove(0);
                }
                for _ in args {
                    if !self.shell_state.bash_argv_stack.is_empty() {
                        self.shell_state.bash_argv_stack.remove(0);
                    }
                }
            }
            // Fold any deferred comsub write-back into the child's cursor
            // before it is read — the pending offset was recorded against
            // the child's FUNCTION_STDIN buffer, so it must apply while
            // that buffer is still installed.
            self.apply_comsub_stdin_writeback();
            restore_optional_env_var(
                &mut self.shell_state.env_vars,
                FUNCTION_STDIN,
                old_function_stdin,
            );
            if let Some(saved) = saved_timed_stdin {
                self.timed_stdin = saved;
            }
            if stdin_carved_from_parent {
                // The child's FUNCTION_STDIN_OFFSET is its cursor into the
                // carved remainder; fold it back into the parent's cursor so
                // input the function did not read stays readable after return
                // (GNU: shared fd 0 position).
                let child_offset = self
                    .shell_state
                    .env_vars
                    .get(FUNCTION_STDIN_OFFSET)
                    .and_then(|value| value.parse::<usize>().ok())
                    .unwrap_or(0);
                self.shell_state.env_vars.insert(
                    FUNCTION_STDIN_OFFSET.to_string(),
                    (parent_stdin_base + child_offset).to_string(),
                );
            } else {
                restore_optional_env_var(
                    &mut self.shell_state.env_vars,
                    FUNCTION_STDIN_OFFSET,
                    old_function_stdin_offset,
                );
            }
            match old_function {
                Some(value) => {
                    self.shell_state
                        .env_vars
                        .insert("__RUBASH_CURRENT_FUNCTION".to_string(), value);
                }
                None => {
                    self.shell_state
                        .env_vars
                        .remove("__RUBASH_CURRENT_FUNCTION");
                }
            }
        }
        match result {
            // A fatal word-expansion failure inside the body is NOT
            // absorbed here: GNU's evalerror / bad-substitution path
            // (expr.c evalerror, subst.c) raises jump_to_top_level
            // (DISCARD), which unwinds every frame and discards the
            // caller's current list too (GNU 5.3.20, rubash#1240:
            // `f() { x=$((1/0)); }; f; echo after` never prints
            // `after`; same for `echo ${:}`). ExpansionFailure therefore
            // falls through to `other` and keeps unwinding; the
            // reader-level loop applies the discard. (An earlier absorb
            // here rested on 5.2-era probes claiming the caller keeps
            // running; 5.3.20 contradicts them for this error class.)
            Err(ExecuteError::Return(status)) => {
                // A `return N` thrown by the RETURN trap action (after
                // its refire loop settles, trap_exec.rs
                // run_function_return_trap) wins over the body's own
                // return (rubash#1106: the trap's last thrown status
                // stands).
                self.exit_code = trap_return_status.unwrap_or(status);
                Ok(())
            }
            Ok(()) => {
                if let Some(status) = debug_entry_skip_status {
                    // P-1: a skipped frame returns the trap's status
                    // (the funnel's Some(status)); see the entry fire.
                    self.exit_code = status;
                } else if let Some(status) = trap_return_status {
                    self.exit_code = status;
                }
                Ok(())
            }
            other => other,
        }
    }

    ///
    /// `suppress_stdio_fds` names stdio slots (1/2) that a LATER, inner
    /// redirect layer — the function definition list — rebinds. Their legs
    /// must not be spliced here: the definition binding, applied to the fd
    /// table after this call, is the one the body must see. Splicing the
    /// call-site leg would re-apply it at every leaf AFTER that binding, so a
    /// definition `2>&1` (whose fd-2 endpoint is the live-stdout marker, not
    /// a File) would be clobbered by an injected `2>>e` from the call site
    /// (`f(){ echo ERR >&2; } 2>&1; f 2>e` must print ERR, not write e —
    /// rubash#726).
    pub(in crate::executor) fn apply_function_call_redirects(
        &self,
        body: &mut [CommandNode],
        call_cmd: &CommandNode,
        suppress_stdio_fds: &[u32],
    ) -> Result<(), ExecuteError> {
        let suppress_stdout = suppress_stdio_fds.contains(&1);
        let suppress_stderr = suppress_stdio_fds.contains(&2);
        // GNU execute_cmd.c execute_function applies the call's redirections
        // to the shell's descriptors around the body (redir.c
        // do_redirections, undone on return), so `f &> out` routes BOTH
        // streams (command.h:32-35 r_err_and_out/r_append_err_and_out,
        // applied at redir.c:899-900/1030). Mirror
        // prepare_brace_group_redirects: propagate through the shared helpers
        // so each body command's ordered redirect list — not only the
        // convenience fields — carries the fd-2 leg. Setting
        // `redirect_err_append` alone created the target file but left the
        // ordered fd-state machine unaware of it, so `f 2>err` / `f &>f`
        // leaked the body's stderr to the console.
        // GNU redir.c do_redirections applies the call's redirects to the
        // descriptors named by each redirection, not to fd 1/2
        // unconditionally: `f 4>&-' closes fd 4 for the body's duration and
        // must not be replayed as a stdout append on every inner command
        // (redir7.sub `stuff 4>&-' re-serialized the injected `>>&-' into a
        // spawned `-c' child and failed to parse it).
        // GNU redir.c do_redirections applies the call's list LEFT TO
        // RIGHT, so when two entries bind the same descriptor the LATER
        // one wins: `f &>f1 2>f2` ends with fd 2 on f2, while
        // `f 2>f2 &>f1` ends with fd 2 on f1 (the `&>` fd-2 leg is a
        // dup of fd 1 taken at its position, redir.c:1030-1037). The
        // mirror fields lose that order (redirect_err and the synthetic
        // redirect_err_append of a combined entry are separate slots),
        // and injecting err-then-combined unconditionally made the
        // combined leg win both orders (rubash#1595). The injectors
        // themselves are first-come-first-served (a leaf keeps the
        // first injected leg), so walk the list once performing the
        // per-entry open side effects in order, remember only the LAST
        // write leg per descriptor, and inject those two legs at the
        // end.
        let mut last_stdout_leg: Option<Redirect> = None;
        let mut last_stderr_leg: Option<Redirect> = None;
        for (call_position, redirect) in call_cmd.redirects.iter().enumerate() {
            if redirect.fd_var.is_some() {
                continue;
            }
            // rubash#2031: a leg INJECTED by an enclosing compound's splice
            // (GROUP_REDIRECT_INJECTED_MARK) is not part of this call's own
            // redirect list in GNU terms — execute_cmd.c:5606 applies the
            // call's written list once, and an ancestor compound's binding
            // reaches the body through the descriptors themselves. Here that
            // binding is already realized on the fd table by the ancestor's
            // scope, and this call's own with_compound_output_redirects wrap
            // keeps it in force (skipping the re-bind via
            // injected_redirect_fd_is_bound) or lets the call's genuine legs
            // displace it. Re-splicing the injected leg into the body copies
            // it WITHOUT that context onto leaves that run after a nearer
            // scope rebinds the fd — e.g. the call's own `>&2` dup onto a
            // command-substitution capture (an Stdout endpoint, not the
            // File endpoint injected_redirect_fd_is_bound recognizes) — and
            // the leaf then re-opens the ancestor's target over the dup
            // binding, silently swallowing the output
            // (`$( ( a x >&2 ) 2>&1 >/dev/null )` lost the message).
            if crate::executor::support_names::is_injected_group_redirect(redirect) {
                continue;
            }
            if !suppress_stdout && is_stdout_write_redirect(redirect) {
                let target = self.expand_redirect_target(redirect);
                // A combined entry's fd-1 leg is the single open both
                // streams share (r_err_and_out); a plain fd-1 entry
                // opens its own target. fd-target entries (`> /dev/fd/N`
                // spellings aside, `>&N` dups are not write redirects
                // and never reach here) create nothing, and append
                // entries are not pre-created either (a truncating
                // create would eat the file's prior content — the
                // body's own append open creates it instead).
                // rubash#3372: the node form — the pre-create is a
                // truncating open, so a genuine leg must not read a
                // transport sibling's string record (e.g. an earlier
                // `>>"$a"` expansion would make `2>"$b"` truncate
                // the raw-byte file instead of creating the UTF-8 one).
                if !redirect.append && redirect_target_fd(&target).is_none() {
                    // rubash#3875: an earlier walk of this call (a
                    // pipeline stage gate, the reject gate) may
                    // already have performed this entry's one open
                    // and parked it - the pre-create is then a second
                    // open of a file the umask may have created
                    // without owner-write, which fails EACCES. Adopt
                    // the parked handle and skip the create; the
                    // scope wrap's own walk adopts it for the bind.
                    if !self
                        .pending_preopened_redirects
                        .borrow()
                        .get(&call_position)
                        .is_some_and(|(recorded, _, _)| recorded == &target)
                    {
                        self.create_redirect_output_prepared_for(
                            Some(redirect),
                            &target,
                            redirect.clobber,
                        )?;
                    }
                }
                let mut append_redirect = redirect.clone();
                append_redirect.target = target;
                append_redirect.append = true;
                append_redirect.clobber = false;
                if matches!(
                    append_redirect.kind,
                    crate::parser::RedirectKind::CombinedOutput
                        | crate::parser::RedirectKind::CombinedAppend
                ) {
                    // The injected leg must carry ONLY the fd-1 half:
                    // a Combined-shaped entry replayed on a body leaf
                    // re-binds fd 2 as well (r_err_and_out), which would
                    // resurrect the combined target over a later genuine
                    // `2>` leg the walk already selected. The fd-2 half
                    // is represented by last_stderr_leg instead.
                    append_redirect.kind = crate::parser::RedirectKind::Append;
                    append_redirect.operator = ">>".to_string();
                    append_redirect.fd = Some(1);
                }
                last_stdout_leg = Some(append_redirect);
            }
            // A list entry's missing fd defaults by DIRECTION
            // (redir.c: an output redirection with no redirector binds
            // fd 1), so a plain `> file` entry never claims fd 2 —
            // is_stderr_write_redirect's unwrap_or(2) serves the FIELD
            // contexts (the redirect_err slot is fd-2 by construction)
            // and must not be applied to list entries raw: it classified
            // the call's plain `> cap` as a stderr leg too, and the
            // stderr applicator then pushed that clone into body leaves
            // AFTER their own `> file` entries, so the ordered walk
            // resolved fd 1 to the call's target and the leaf's own
            // output redirect lost its bytes (the ecosuite bats chain's
            // setup_file markers came out empty — rubash#1720 chain
            // layer). Only an explicit fd-2 entry, or a combined entry
            // whose fd-2 half is split out below, claims the leg.
            let claims_fd2 = redirect.fd == Some(2)
                || matches!(
                    redirect.kind,
                    crate::parser::RedirectKind::CombinedOutput
                        | crate::parser::RedirectKind::CombinedAppend
                );
            if suppress_stderr || !claims_fd2 || !is_stderr_write_redirect(redirect) {
                continue;
            }
            if matches!(
                redirect.kind,
                crate::parser::RedirectKind::CombinedOutput
                    | crate::parser::RedirectKind::CombinedAppend
            ) {
                // `&>`/`&>>` fd-2 leg: claims fd 2 only, as a dup of the
                // fd-1 open at this list position (redir.c:899-900
                // splits r_err_and_out into the fd-1 open plus the
                // fd-2 dup) — a body command's own `>other` must still
                // win fd 1. The target file was already created by the
                // fd-1 leg above.
                let mut append_redirect = redirect.clone();
                append_redirect.target = self.expand_redirect_target(redirect);
                append_redirect.kind = crate::parser::RedirectKind::Append;
                append_redirect.operator = "2>>".to_string();
                append_redirect.fd = Some(2);
                append_redirect.append = true;
                append_redirect.clobber = false;
                last_stderr_leg = Some(append_redirect);
            } else {
                let target = self.expand_redirect_target(redirect);
                // rubash#3372: the node form (see the fd-1 leg above).
                if !redirect.append
                    && redirect_target_fd(&target).is_none()
                    && !is_null_device(&target)
                {
                    // rubash#3875: same adoption as the fd-1 leg above.
                    if !self
                        .pending_preopened_redirects
                        .borrow()
                        .get(&call_position)
                        .is_some_and(|(recorded, _, _)| recorded == &target)
                    {
                        self.create_redirect_output_prepared_for(
                            Some(redirect),
                            &target,
                            redirect.clobber,
                        )?;
                    }
                }
                let mut append_redirect = redirect.clone();
                append_redirect.target = target;
                append_redirect.append = true;
                append_redirect.clobber = false;
                last_stderr_leg = Some(append_redirect);
            }
        }
        if let Some(leg) = &last_stdout_leg {
            apply_stdout_append_redirect(body, leg);
        }
        if let Some(leg) = &last_stderr_leg {
            apply_stderr_append_redirect(body, leg);
        }

        Ok(())
    }

    /// Returns the call's stdin plus whether it was carved from the caller's
    /// FUNCTION_STDIN remainder. GNU execute_function inherits fd 0
    /// unchanged: the function and its caller share one input cursor, so a
    /// carved call must fold the child's final offset back onto the parent's
    /// cursor on return rather than drain to EOF.
    pub(in crate::executor) fn function_call_stdin(
        &mut self,
        call_cmd: &CommandNode,
    ) -> Result<(Option<String>, bool, Option<FunctionCallStdinBinding>), ExecuteError> {
        self.apply_comsub_stdin_writeback();
        let carves_parent_stdin = call_cmd.redirect_in.is_none()
            && call_cmd.heredoc.is_none()
            && call_cmd.here_string.is_none()
            && self.virtual_fd_stdin_remaining(0).is_none()
            && self.shell_state.env_vars.contains_key(FUNCTION_STDIN);
        let Some(redirect) = &call_cmd.redirect_in else {
            // rubash#1703: when fd 0 is a live File endpoint (a compound
            // command's `< file` binding), a call without its own stdin
            // redirection inherits that descriptor unchanged — GNU
            // execute_function (execute_cmd.c:5181, body run at :5395)
            // executes the body in-process on the caller's descriptors,
            // and only a call's own redirections rebind fd 0, via
            // do_redirections RX_UNDOABLE (execute_cmd.c:854), undone on
            // return. Snapshotting the endpoint through
            // stdin_string_for_command read_to_end's the shared-offset
            // dup to EOF, and the staged text is then shadowed by the
            // fd-table endpoint for every body reader — so the bytes are
            // consumed AND discarded, and a `while read …; do f; done
            // < file` loop ends after the line on which f was first
            // called. Stage no text: the body reads the shared cursor
            // through the fd table.
            // The "call carries a stdin body of its own" judgment is
            // made over the same stores stdin_string_for_command_mut
            // consults — the fd-0 winner over `redirects`, with the
            // legacy fields and the parallel `heredoc_redirects` store
            // as fallback (the shape apply_external_stdin_redirect
            // already uses) — so this guard and the consumer below can
            // never disagree about whether the call brought a body.
            // The two decisions that use it are the early return here
            // (no body: stage nothing) and the fd-0 binding further
            // down (body present: bind it, do not just stage it).
            let call_has_own_stdin_body =
                match crate::executor::shell_options::fd0_stdin_redirect_winner(call_cmd) {
                    Some(kind) => matches!(
                        kind,
                        crate::parser::RedirectKind::HereDoc
                            | crate::parser::RedirectKind::HereString
                    ),
                    None => {
                        call_cmd.heredoc.is_some()
                            || call_cmd.here_string.is_some()
                            || call_cmd
                                .heredoc_redirects
                                .iter()
                                // rubash#3894: a `{var}<<` twin binds an
                                // allocated fd, never fd 0 — it is not
                                // an fd-0 stdin body of the call.
                                .any(|redirect| {
                                    redirect.fd_var.is_none()
                                        && (redirect.fd.is_none() || redirect.fd == Some(0))
                                })
                    }
                };
            if !call_has_own_stdin_body
                && matches!(
                    self.fd_table.read_endpoint(0),
                    Some(FdReadEndpoint::File(_))
                )
            {
                return Ok((None, false, None));
            }
            if let Some(input) = self.stdin_string_for_command_mut(call_cmd) {
                // A call's own heredoc/here-string body is normally
                // staged as FUNCTION_STDIN text, but a live fd-0
                // endpoint shadows the mirror for every body reader:
                // read_input_for_command_inner serves a non-null File
                // endpoint first because its cursor is the persistent
                // one, and a Text/ProcessSubstitution endpoint (an
                // enclosing call's bound body, a loop's staged input)
                // is served before the mirror as well — so the body
                // would read the caller's stream instead of its
                // heredoc. GNU do_redirections (redir.c:854,
                // RX_UNDOABLE, applied by execute_function) rebinds
                // fd 0 itself for the body's duration — do the same:
                // park the body on fd 0 as a text endpoint and let the
                // caller's binding restore reinstate the caller's
                // endpoint, shared cursor untouched, when the body
                // returns. The null device is exempt: the read path
                // falls through it to the mirror, so text staging
                // already works there.
                let fd0_endpoint_shadows_mirror = match self.fd_table.read_endpoint(0) {
                    Some(FdReadEndpoint::File(ref file)) => {
                        !crate::executor::is_null_device(&file.path.to_string_lossy())
                    }
                    Some(
                        FdReadEndpoint::Text(_)
                        | FdReadEndpoint::ProcessSubstitution(_)
                        | FdReadEndpoint::CoprocStdout { .. },
                    ) => true,
                    _ => false,
                };
                if call_has_own_stdin_body && fd0_endpoint_shadows_mirror {
                    // rubash#3727: kernel-dup save, not a bare Rc clone -- the bind below retires fd 0's displaced descriptor (FdTable::saved_entry).
                    let saved = self.fd_table.saved_entry(0)?;
                    self.fd_table
                        .open_input(0, FdReadEndpoint::text(input), false);
                    return Ok((
                        None,
                        false,
                        Some(FunctionCallStdinBinding {
                            entry: saved,
                            env: Vec::new(),
                        }),
                    ));
                }
                return Ok((Some(input), carves_parent_stdin, None));
            }
            // A shell script read through `< file` still has the unread
            // portion of that virtual stdin available to commands it invokes.
            // The nested shell must consume it instead of the host process
            // stdin (for example, input-line.sh/input-line.sub).
            if let Some(input) = self.shell_state.env_vars.get(FUNCTION_STDIN) {
                let offset = self
                    .shell_state
                    .env_vars
                    .get(FUNCTION_STDIN_OFFSET)
                    .and_then(|value| value.parse::<usize>().ok())
                    .unwrap_or(0);
                return Ok((
                    Some(input.get(offset..).unwrap_or_default().to_string()),
                    true,
                    None,
                ));
            }
            return Ok((self.virtual_fd_stdin_remaining(0), false, None));
        };
        if redirect.fd.unwrap_or(0) != 0 {
            return Ok((None, false, None));
        }
        let target = self.expand_redirect_target(redirect);
        if is_closed_redirect_target(&target) {
            return Ok((None, false, None));
        }
        // rubash#2249: a `<>` call redirect is GNU's r_input_output
        // (make_cmd.c:682-683 — the redirect's flags are O_RDWR|O_CREAT;
        // redir.c:725 redir_open performs the open): ONE descriptor open
        // for reading AND writing. The binds below must therefore
        // install a write endpoint alongside the read endpoint on fd 0,
        // or a body write like `echo x >&0` fails Bad file descriptor —
        // only the read half was modelled. set_fd_readwrite_file is the
        // category face every other `<>` site routes through; this path
        // keeps its own #2240 operand ladder but mirrors that face's
        // endpoint pair (FileFd::open_readwrite_pair — one open file
        // description, shared offset) and its env bookkeeping.
        let readwrite = redirect.kind == crate::parser::RedirectKind::ReadWrite;
        // GNU execute_cmd.c:5269-5278 (execute_function) applies the call's
        // redirections to real descriptors for the body's duration
        // (redir.c do_redirections, unwound on return). Endpoints with no
        // EOF — CON via /dev/tty, a fifo, an fd alias — cannot be slurped
        // into FUNCTION_STDIN: read_to_string blocks forever waiting for a
        // console EOF that never comes (test.tests `t -t 0 < /dev/tty`
        // hung). Bind fd 0 to the live endpoint instead so the body's
        // readers reach it through fd_table.
        if let Some(source_fd) = redirect_target_fd(&target) {
            if self.fd_table.is_open_for_read(source_fd)
                || self.fd_table.read_endpoint(source_fd).is_some()
            {
                // rubash#3727: kernel-dup save, not a bare Rc clone -- the bind below retires fd 0's displaced descriptor (FdTable::saved_entry).
                let saved = self.fd_table.saved_entry(0)?;
                // rubash#2256: a spelling target (`< /dev/fd/N`, not the
                // `<&N` dup instruction) on a regular-file endpoint
                // binds a FRESH open of the target for the call's
                // duration — the source fd's offset does not move.
                if !readwrite
                    && !matches!(redirect.kind, crate::parser::RedirectKind::DuplicateInput)
                    && self.bind_fd0_fresh_alias(source_fd)
                {
                    return Ok((
                        None,
                        false,
                        Some(FunctionCallStdinBinding {
                            entry: saved,
                            env: Vec::new(),
                        }),
                    ));
                }
                if self.fd_table.dup_input(0, source_fd).is_ok() {
                    return Ok((
                        None,
                        false,
                        Some(FunctionCallStdinBinding {
                            entry: saved,
                            env: Vec::new(),
                        }),
                    ));
                }
            }
            return Ok((None, false, None));
        }
        // rubash#2124: a /dev/tcp|udp call target is not a filesystem
        // object — the metadata classification below fell through to
        // the non-regular arm and FileFd::open_read reported it
        // ENOENT. GNU redir.c do_redirections connects it (redir_open
        // -> netopen) and binds it on fd 0 for the body's duration.
        // open_net_redirect's error already carries the path-shaped
        // message (the connect pre-line was emitted by the connect).
        if crate::special_paths::is_net_redirect_target(&target) {
            let file = self.open_net_redirect(&target)?;
            // rubash#3727: kernel-dup save, not a bare Rc clone -- the bind below retires fd 0's displaced descriptor (FdTable::saved_entry).
            let saved = self.fd_table.saved_entry(0)?;
            // rubash#2249: a connected socket is one descriptor in both
            // directions (redir.c netopen), so a `<>` net call binds
            // the same FileFd as fd 0's write endpoint too.
            let file_fd = FileFd::from_redirect_file(file, target.clone().into());
            let env = if readwrite {
                // rubash#3655: one O_RDWR description — a single
                // open_readwrite install, not an input bind followed
                // by an output bind (the second would retire the
                // first).
                self.fd_table.open_readwrite(
                    0,
                    FdReadEndpoint::File(file_fd.clone()),
                    FdWriteEndpoint::File(file_fd),
                    false,
                );
                self.save_and_apply_fd0_readwrite_env(&target)
            } else {
                self.fd_table
                    .open_input(0, FdReadEndpoint::File(file_fd), false);
                Vec::new()
            };
            return Ok((
                None,
                false,
                Some(FunctionCallStdinBinding { entry: saved, env }),
            ));
        }
        // rubash#2240: resolve the operand with the same ladder every
        // other input face uses (open_input_redirect,
        // open_compound_numbered_input_redirects): map the spelling,
        // apply the virtual-root .exe resolution, then anchor a
        // relative result at the SESSION cwd. GNU keeps exactly one
        // cwd — cd moves the process's (builtins/cd.def
        // change_to_directory -> chdir) and execute_function's
        // do_redirections opens the expanded word with redir_open's
        // plain open — so a relative operand lands in the directory
        // the shell most recently cd'd to. Under G-02 the process cwd
        // never moves after startup, so the bare mapped path this
        // replaces resolved against the STARTUP directory: a function
        // call's `< file` missed files sitting in the current
        // directory after any cd (the #2211 disease, on the
        // function-call path #2211's fix did not cover). The empty
        // word stays un-joined: it names nothing in any directory,
        // and joining it would manufacture the session directory
        // itself (the #2211 empty-operand rule).
        let path = if target.is_empty() {
            shell_path_to_windows(&target, &self.shell_state.env_vars)
        } else {
            self.session_path(crate::executor::path::windows_operand_file_path(
                shell_path_to_windows(&target, &self.shell_state.env_vars),
                &self.shell_state.env_vars,
            ))
        };
        if !std::fs::metadata(&path)
            .map(|m| m.is_file())
            .unwrap_or(false)
        {
            // GNU redir.c redirection_error prints the failing target
            // (`script: line N: /path: No such file or directory`), so the
            // open error travels with its target (issue #250 message shape).
            if readwrite {
                // rubash#2249: devices and fifos under `<>` take the
                // read-write pair (GNU redir_open with O_RDWR: a fifo
                // opens without waiting for a peer, /dev/tty takes the
                // CON split inside open_readwrite_pair); a directory
                // fails the pair open just as GNU's O_RDWR open fails.
                let (read_file, write_file) = FileFd::open_readwrite_pair(path.clone())
                    .map_err(|error| crate::posix_errors::path_error(&target, error))?;
                // rubash#3727: kernel-dup save, not a bare Rc clone -- the bind below retires fd 0's displaced descriptor (FdTable::saved_entry).
                let saved = self.fd_table.saved_entry(0)?;
                // rubash#3655: one description, one install.
                self.fd_table.open_readwrite(
                    0,
                    FdReadEndpoint::File(read_file),
                    FdWriteEndpoint::File(write_file),
                    false,
                );
                let env = self.save_and_apply_fd0_readwrite_env(&target);
                return Ok((
                    None,
                    false,
                    Some(FunctionCallStdinBinding { entry: saved, env }),
                ));
            }
            let file = FileFd::open_read(path.clone())
                .map_err(|error| crate::posix_errors::path_error(&target, error))?;
            // rubash#3727: kernel-dup save, not a bare Rc clone -- the bind below retires fd 0's displaced descriptor (FdTable::saved_entry).
            let saved = self.fd_table.saved_entry(0)?;
            self.fd_table
                .open_input(0, FdReadEndpoint::File(file), false);
            return Ok((
                None,
                false,
                Some(FunctionCallStdinBinding {
                    entry: saved,
                    env: Vec::new(),
                }),
            ));
        }
        // A `<(cmd)` temp path is a draining stream, not a replayable
        // file — serve the shared remainder (subst.c:7143). Ordinary files
        // stay as real descriptors so a child inherits the open file
        // description and its shared offset (redir.c:1169-1170).
        if let Some(bytes) = self.procsub_stream_take(&path) {
            return Ok((
                Some(crate::executor::substitution_metadata::bytes_to_shell_text(
                    &bytes,
                )),
                false,
                None,
            ));
        }
        if readwrite {
            // rubash#2249: a regular file under `<>` binds the
            // read-write pair on ONE open file description, so a body
            // read and a body write share one offset exactly like
            // GNU's single descriptor (oracle probe: read 2 bytes via
            // head, then a write lands at offset 2, not at 0).
            let (read_file, write_file) = FileFd::open_readwrite_pair(path)
                .map_err(|error| crate::posix_errors::path_error(&target, error))?;
            // rubash#3727: kernel-dup save, not a bare Rc clone -- the bind below retires fd 0's displaced descriptor (FdTable::saved_entry).
            let saved = self.fd_table.saved_entry(0)?;
            // rubash#3655: one description, one install.
            self.fd_table.open_readwrite(
                0,
                FdReadEndpoint::File(read_file),
                FdWriteEndpoint::File(write_file),
                false,
            );
            let env = self.save_and_apply_fd0_readwrite_env(&target);
            return Ok((
                None,
                false,
                Some(FunctionCallStdinBinding { entry: saved, env }),
            ));
        }
        let file = FileFd::open_read(path)
            .map_err(|error| crate::posix_errors::path_error(&target, error))?;
        // rubash#3727: kernel-dup save, not a bare Rc clone -- the bind below retires fd 0's displaced descriptor (FdTable::saved_entry).
        let saved = self.fd_table.saved_entry(0)?;
        self.fd_table
            .open_input(0, FdReadEndpoint::File(file), false);
        Ok((
            None,
            false,
            Some(FunctionCallStdinBinding {
                entry: saved,
                env: Vec::new(),
            }),
        ))
    }

    /// rubash#2249: env bookkeeping for a function call's `<>` fd-0
    /// bind, mirroring set_fd_readwrite_file: fd 0's output-channel
    /// keys must name the bound target for the body's duration.
    /// Returns the displaced values so restore_function_call_fd0 can
    /// reinstate them — the env half of the undo contract, which the
    /// saved table entry alone does not carry.
    fn save_and_apply_fd0_readwrite_env(&mut self, target: &str) -> Vec<(String, Option<String>)> {
        let keys = [
            fd_output_key(0),
            fd_closed_key(0),
            fd_output_process_substitution_key(0),
        ];
        let saved: Vec<(String, Option<String>)> = keys
            .iter()
            .map(|key| (key.clone(), self.shell_state.env_vars.get(key).cloned()))
            .collect();
        self.shell_state.env_vars.remove(&fd_closed_key(0));
        self.shell_state
            .env_vars
            .remove(&fd_output_process_substitution_key(0));
        self.shell_state
            .env_vars
            .insert(fd_output_key(0), target.to_string());
        saved
    }

    fn restore_function_call_fd0(&mut self, binding: FunctionCallStdinBinding) {
        match binding.entry {
            Some(entry) => {
                self.fd_table.entries.insert(0, entry);
            }
            None => {
                self.fd_table.entries.remove(&0);
            }
        }
        // rubash#2249: reinstate the env keys a `<>` bind displaced
        // (empty for plain `<` binds — nothing was touched there).
        for (key, value) in binding.env {
            restore_optional_env_var(&mut self.shell_state.env_vars, &key, value);
        }
    }
}

/// A live fd-0 binding installed for a function call whose `<` target is
/// not a slurpable file (device, fifo, fd alias), or whose `<>` target
/// binds a read-write endpoint pair (rubash#2249). `entry` is the
/// displaced table entry — `None` when fd 0 was unbound — restored after
/// the body finishes (GNU execute_cmd.c undo_redirections); `env` holds
/// the displaced fd-0 env keys a `<>` bind overwrote (empty otherwise).
pub(in crate::executor) struct FunctionCallStdinBinding {
    pub(in crate::executor) entry: Option<crate::executor::fd_table::FdEntry>,
    pub(in crate::executor) env: Vec<(String, Option<String>)>,
}

fn function_redirects_affect_body(command: &CommandNode) -> bool {
    command.redirect_out.is_some()
        || command.append.is_some()
        || command.redirect_err.is_some()
        || command.redirect_err_append.is_some()
        || !command.redirects.is_empty()
}
