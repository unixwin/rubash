use super::*;

impl Executor {
    /// The unprofiled body of [`Self::execute_function`] (seam wrapper above).
    pub(super) fn execute_function_dispatch(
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
        // execute_cmd.c:683,1761: a parenthesized body binds its list
        // inside the subshell. Let that scope own the dynamic descriptors.
        let subshell_bindings = definition_redirects.as_ref().is_some_and(|definition| {
            crate::executor::redirection::command_has_dynamic_fd_var_redirects(definition)
                && self
                    .shell_state
                    .function_def_infos
                    .get(name)
                    .and_then(|info| info.body_kind)
                    == Some(crate::parser::FunctionBodyKind::Subshell)
        });
        let mut call_opened = Vec::new();
        let mut definition_opened = Vec::new();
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
            call_opened =
                self.apply_function_call_redirects(&mut commands, call_cmd, &definition_stdio_fds)?;
            if let Some(definition_redirects) = &definition_redirects {
                definition_opened =
                    self.apply_function_call_redirects(&mut commands, definition_redirects, &[])?;
            }
            if subshell_bindings {
                // parse_parenthesized_function_body normally marks the
                // outer subshell on the first and last commands. The
                // explicit subshell scope below replaces those markers.
                if let Some(first) = commands.first_mut() {
                    first.subshell = false;
                }
                if let Some(last) = commands.last_mut() {
                    last.subshell_end = false;
                }
            }
            Some(Ast { commands })
        } else {
            None
        };
        let body_ast = redirected_body.as_ref().unwrap_or_else(|| body.as_ref());
        // GNU shares fd 0 between caller and function: capture the parent's
        // FUNCTION_STDIN cursor before function_call_stdin carves the
        // remainder so the child's consumed prefix can fold back onto it.
        self.apply_comsub_stdin_writeback();
        let parent_stdin_base = if self.shell_state.env_vars.contains_key(FUNCTION_STDIN) {
            self.shell_state
                .env_vars
                .get(FUNCTION_STDIN_OFFSET)
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(0)
        } else {
            0
        };
        let mut fd0_bindings: Vec<FunctionCallStdinBinding> = Vec::new();
        // rubash#2239: the inherited fd-0 entry displaced below while
        // this call's staged FUNCTION_STDIN text serves the body;
        // restored on the exit path next to the fd0_bindings restore.
        let mut displaced_fd0_entry: Option<Option<crate::executor::fd_table::FdEntry>> = None;
        // A call that leaves fd 0 alone reads the caller's stream where it
        // is: nothing to stage, restore or fold back.
        let mut shares_stdin = false;
        let (call_stdin, stdin_carved_from_parent) = if let Some(definition_redirects) =
            &definition_redirects
        {
            if self.function_call_shares_stdin(definition_redirects) {
                shares_stdin = true;
                (None, false)
            } else {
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
            }
        } else if self.function_call_shares_stdin(call_cmd) {
            shares_stdin = true;
            (None, false)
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
        if call_stdin.is_some() || shares_stdin {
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
        let call_stdin_replaced = call_stdin.is_some();
        let (
            old_function,
            old_function_stdin,
            old_function_stdin_offset,
            old_positional_params,
            old_positional_offset,
            definition_line,
            def_body_open_line,
        ) = {
            let old_function = self
                .shell_state
                .env_vars
                .get("__RUBASH_CURRENT_FUNCTION")
                .cloned();
            self.shell_state
                .env_vars
                .insert("__RUBASH_CURRENT_FUNCTION".to_string(), name.to_string());
            let (old_function_stdin, old_function_stdin_offset) = if let Some(input) = call_stdin {
                let old_stdin = self
                    .shell_state
                    .env_vars
                    .insert(FUNCTION_STDIN.to_string(), input);
                let old_offset = self
                    .shell_state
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
                (old_stdin, old_offset)
            } else {
                (None, None)
            };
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
            let def_loc = self.shell_state.function_definition_locations.get(name);
            let definition_line = def_loc.map(|location| location.line);
            let def_body_open_line = def_loc.and_then(|location| location.body_open_line);
            let source = def_loc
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
            } else if self.shell_state.bash_arg_bottom.borrow().is_none()
                && !self.shell_state.bash_argv_initialized.get()
                && crate::builtins::shopt::compatibility_level(&self.shell_state.env_vars) <= 44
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
            let old_positional_params =
                std::mem::replace(&mut self.shell_state.positional_params, args.to_vec());
            let old_positional_offset =
                std::mem::replace(&mut self.shell_state.positional_offset, 0);
            (
                old_function,
                old_function_stdin,
                old_function_stdin_offset,
                old_positional_params,
                old_positional_offset,
                definition_line,
                def_body_open_line,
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
        // GNU execute_cmd.c:5351: `line_number = function_line_number =
        // tc->line` — tc is the function's BODY group command, so the
        // ambient line for the body is the `{` line, not the `name()`
        // definition line (they differ for multi-line definitions; the
        // select identifier check inherits it, execute_cmd.c:3001-3010).
        let body_open_line = call_cmd
            .function_command
            .as_ref()
            .and_then(|function| function.body_open_line)
            .or(def_body_open_line)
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
        if saved_loop_depth != 0
            && crate::builtins::shopt::compatibility_level(&self.shell_state.env_vars) > 43
        {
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
            if subshell_bindings {
                selected.line = body
                    .commands
                    .first()
                    .and_then(|first| first.subshell_end_line);
            }
            for (position, redirect) in definition.redirects.iter().enumerate() {
                // parse.y:1064 function_body stores {var} redirects too.
                // Bind them once here, inside the invocation's scope
                // (execute_cmd.c:5395,854), never on individual leaves.
                if is_output_leg(redirect) || redirect.is_list_only_redirect() {
                    // The bind walk numbers the selected list.
                    if let Some(opened) = definition_opened
                        .iter_mut()
                        .find(|opened| opened.position == position)
                    {
                        opened.position = selected.redirects.len();
                    }
                    selected.redirects.push(redirect.clone());
                }
            }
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
        let already_streamed = self.alias_streamed();
        let (alias_streamed_changed, saved_alias_streamed) = if body_unstreamed {
            if already_streamed {
                (true, self.suspend_alias_streamed())
            } else {
                (false, None)
            }
        } else if already_streamed {
            (false, None)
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
            (true, self.mark_alias_streamed())
        };
        // execute_cmd.c:5391: the skipped body keeps the call's success
        // status — no body execution, no RETURN trap (both live inside the
        // `debugging_mode == 0 || result == EXECUTION_SUCCESS` branch). The
        // unwind restores below run for the skip path too, like
        // run_unwind_frame does in GNU.
        let call_has_no_redirects = call_cmd.redirects.is_empty()
            && call_cmd.redirect_out.is_none()
            && call_cmd.append.is_none()
            && call_cmd.redirect_err.is_none()
            && call_cmd.redirect_err_append.is_none()
            && call_cmd.redirect_in.is_none()
            && call_cmd.heredoc.is_none()
            && call_cmd.heredoc_body.is_none()
            && call_cmd.here_string.is_none()
            && call_cmd.here_string_carrier.is_none()
            && call_cmd.heredoc_redirects.is_empty();
        let result = if let Some(status) = debug_entry_return {
            Err(ExecuteError::Return(status))
        } else if debug_entry_skip_status.is_some() {
            Ok(())
        } else if call_has_no_redirects
            && deferred_fd_var_closes.is_empty()
            && definition_body_redirects.is_none()
        {
            self.with_ambient_line(body_open_line, |executor| {
                executor.execute_ast_inner(&body_ast.commands)
            })
        } else {
            self.park_function_redirects(call_opened);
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
                                executor.park_function_redirects(definition_opened);
                                if subshell_bindings {
                                    executor.execute_subshell_body_with_redirects(
                                        definition,
                                        &body_ast.commands,
                                    )
                                } else {
                                    executor.with_numbered_fd_bindings(definition, body_run)
                                }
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
        if alias_streamed_changed {
            self.resume_alias_streamed(saved_alias_streamed);
        }
        self.shell_state.loop_depth = saved_loop_depth;
        self.shell_state.inherited_loop_depth = saved_inherited_loop_depth;
        // GNU execute_cmd.c:5269+ — the call's input redirections are
        // undone when the function returns.
        while let Some(binding) = fd0_bindings.pop() {
            self.restore_function_call_fd0(binding);
        }
        // rubash#2239: reinstate the fd-0 entry the staged body
        // displaced on entry (see the displacement above).
        // A process substitution's producer inside the body moves a shared
        // mirror onto fd 0 as a file (procsub_producer_stdin): that
        // descriptor is the caller's stream now and stays.
        let mirror_moved_to_fd0 = shares_stdin
            && !self.shell_state.env_vars.contains_key(FUNCTION_STDIN)
            && self.fd_table.entries.contains_key(&0);
        if let Some(entry) = displaced_fd0_entry.take().filter(|_| !mirror_moved_to_fd0) {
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
        if self.debugger_session_here()
            && !matches!(
                result,
                Err(ExecuteError::ExitCode(_)) | Err(ExecuteError::LastpipeExit(_))
            )
        {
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
            self.shell_state.positional_params = old_positional_params;
            self.shell_state.positional_offset = old_positional_offset;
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
            if call_stdin_replaced {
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
}

#[cfg(test)]
mod fn_call_frame_fastpath_tests {
    use super::*;

    fn run(script: &str) -> (i32, String) {
        let mut exec = Executor::new();
        let tokens = crate::lexer::tokenize(script);
        let ast = crate::parser::parse(&tokens);
        exec.execute_ast(&ast).expect("execute_ast");
        (
            exec.last_exit_code(),
            exec.shell_state
                .env_vars
                .get("OUT")
                .cloned()
                .unwrap_or_default(),
        )
    }

    #[test]
    fn positional_swap_locals_stdin_and_loop_depth_parity() {
        // 1. Positional params preserved across nested calls with shift
        let (rc, out) = run(r#"
            set -- a b c
            shift
            inner() { OUT="${OUT}|inner:$#:$*"; }
            outer() { inner x y; OUT="${OUT}|outer:$#:$*"; }
            outer p q
            OUT="${OUT}|top:$#:$*"
            "#);
        assert_eq!(rc, 0);
        assert_eq!(out, "|inner:2:x y|outer:2:p q|top:2:b c");

        // 2. Empty locals fast-return vs populated locals restore
        let (rc, out) = run(r#"
            x=global
            nolocal() { :; }
            withlocal() { local x=inner; OUT="${OUT}|$x"; }
            nolocal
            withlocal
            OUT="${OUT}|$x"
            "#);
        assert_eq!(rc, 0);
        assert_eq!(out, "|inner|global");

        // 3. Herestring stdin restore vs no-stdin calls
        let (rc, out) = run(r#"
            reader() { read -r line; OUT="${OUT}|$line"; }
            reader <<< "hello"
            "#);
        assert_eq!(rc, 0);
        assert_eq!(out, "|hello");

        // 4. Loop depth reset in bash 5.x vs preserved in compat43
        let (rc, out) = run(r#"
            stopper() { break 2>/dev/null; }
            for i in 1 2; do
                stopper
                OUT="${OUT}${i}"
            done
            "#);
        assert_eq!(rc, 0);
        assert_eq!(out, "12");
    }
}
