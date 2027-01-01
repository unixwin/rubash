use super::*;

impl Executor {
    /// Report a word-expansion error found outside the simple-command
    /// pre-scan (for-list words, the case subject, [[ ]] operands —
    /// rubash#1130) and raise its GNU consequence, mirroring the
    /// simple-command handling in command_prepare: the diagnostic goes
    /// to fd 2 as currently bound; the FATAL class (nounset unbound,
    /// `${x?}`, bad @xform) is FORCE_EOF — ExitCode(expansion_fatal_status)
    /// noninteractively, a status-1 DISCARD in an interactive reader;
    /// lesser classes abandon the current command list with their status.
    pub(in crate::executor) fn raise_word_expansion_error(
        &mut self,
        (name, message, status): (String, String, i32),
    ) -> Result<(), ExecuteError> {
        let line = format!("{}{}: {}\n", self.diagnostic_prefix(), name, message);
        self.write_diagnostic_fd2(line.as_bytes());
        if status == Self::FATAL_PARAMETER_EXPANSION_STATUS {
            if self.expansion_error_is_interactive_discard() {
                self.note_unit_expansion_error_discard();
                self.exit_code = 1;
                // rubash#439: expansion error, not a failed command.
                self.command_expansion_failed.set(true);
                return Err(ExecuteError::ExpansionFailure(1));
            }
            let code = self.expansion_fatal_status();
            self.exit_code = code;
            return Err(ExecuteError::ExitCode(code));
        }
        self.exit_code = status;
        self.command_expansion_failed.set(true);
        // Every lesser class abandons the current command list with its
        // status (the ExpansionFailure vehicle) — status 1 (substring /
        // bad substitution) and status 2 (the rubash#1597 bad array
        // subscript, EX_BADUSAGE) alike. ExitCode is reserved for the
        // FATAL class above; routing a lesser class through it aborted
        // the whole script from compound positions (for / case).
        Err(ExecuteError::ExpansionFailure(status))
    }

    /// The single owner of the fatal-expansion exit status (FORCE_EOF
    /// class: `${var?msg}` / nounset word errors, nounset and posix-fatal
    /// arithmetic). GNU chain: subst.c:10168/11027 (nounset),
    /// subst.c:8158 (`:?`), expr.c:1190 (`(( ))` nounset), subst.c:4295-4296
    /// and subst.c:8221 all `set_exit_status(EXECUTION_FAILURE)` = 1 and
    /// `jump_to_top_level(FORCE_EOF)`. The 127 remap exists ONLY at the
    /// `-c` top-level catch, shell.c:1471 run_one_command
    /// (`case FORCE_EOF: return last_command_exit_value = 127`); in script
    /// mode eval.c:98-107 reader_loop ends input and exits with
    /// last_command_exit_value (1). With errexit on the fatal never reaches
    /// that catch: error.c:169-187 report_error's `exit_immediately_on_error`
    /// branch EXITPROG-jumps with 1 — see the arm below.
    ///
    /// Every forked child that re-arms `top_level` contains the jump and
    /// exits with last_command_exit_value — 1 — instead: the `( ... )`
    /// subshell child (execute_cmd.c:1811 execute_in_subshell: any jump
    /// → `return_code = last_command_exit_value ?: EXECUTION_FAILURE`,
    /// niubash#163: `bash -c '( set -u; echo $U )'` exits 1) and the
    /// `$( )`/backtick comsub child (subst.c:7393-7404, rubash#154:
    /// `bash -c 'v=$(echo ${x:?})'` exits 1). In rubash those boundaries
    /// are `subshell_depth > 0` (compound_exec.rs/ast_exec.rs/
    /// external_finish.rs/comsub fork copies) plus the
    /// `__RUBASH_COMSUB_BODY` fast-path comsub marker. The nofork funsub
    /// `${ ...; }` runs in the parent and keeps the 127 mapping (GNU
    /// subst.c:7057 exp_jump_to_top_level out of the in-parent body).
    pub(in crate::executor) fn expansion_fatal_status(&self) -> i32 {
        if self
            .shell_state
            .env_vars
            .contains_key("__RUBASH_COMSUB_BODY")
            || self.shell_state.subshell_depth.get() > 0
        {
            1
        } else if self.shell_state.env_vars.contains_key("__RUBASH_IS_C") {
            // GNU error.c:169-187 report_error: when `set -e' is in effect
            // (exit_immediately_on_error / flags.c:263) the error report
            // itself calls exit_shell(last_command_exit_value), which
            // EXITPROG-jumps out with EXECUTION_FAILURE (1) and never
            // reaches shell.c:1471 run_one_command's FORCE_EOF remap to 127.
            // So `bash -eu -c 'echo $UNDEF'` exits 1 while `bash -u -c` (no
            // -e) still exits 127; the `-c` 127 mapping holds only with
            // errexit off. The option value at the error site is what GNU
            // reads — an `if`/`||` context does not clear it (empirical GNU
            // 5.3.0: `bash -eu -c 'false || echo $UNDEF'` exits 1).
            if self.errexit_enabled() {
                1
            } else {
                127
            }
        } else {
            1
        }
    }

    /// True when this executor's top frame is a command-substitution body
    /// reader — GNU runs the body through parse_and_execute inside the
    /// forked child (subst.c:7413 command_substitute), whose DISCARD catch
    /// (builtins/evalstring.c:423-426) forces
    /// `last_result = last_command_exit_value = EXECUTION_FAILURE` and, in
    /// a subshell environment, stops the body outright. A DISCARD-class
    /// abandonment raised anywhere in the child's clone tree (eval/source
    /// frames, function bodies, `( )` regions, pipeline elements) therefore
    /// surfaces as status 1 at the substitution boundary, never as the
    /// pre-set EX_BADUSAGE 2 a script-level reader_loop catch preserves
    /// (eval.c:111-118) — rubash#1541/#1542. The marker lives only in the
    /// comsub child's cloned env (command_substitution.rs inserts
    /// `__RUBASH_COMSUB_BODY`), so the main executor and `( )`-only
    /// subshells (execute_in_subshell keeps the pre-set status,
    /// execute_cmd.c:1821-1825) never fold.
    pub(in crate::executor) fn discard_fold_frame(&self) -> bool {
        self.shell_state
            .env_vars
            .contains_key("__RUBASH_COMSUB_BODY")
    }

    /// rubash#1563: GNU's dynamic `exit_immediately_on_error`
    /// (execute_cmd.c:5011-5016 sets it 0 for a framed eval/source body,
    /// :5110 restores it at builtin completion) — the errexit option as
    /// gated by an active CMD_IGNORE_RETURN frame. Distinct from
    /// errexit_enabled(), the raw option: exempt positions do not clear
    /// the dynamic flag, but the eval/source frame does, and a `set -e`
    /// executed inside the frame updates the option without re-arming
    /// the print-time exit (flags.c:262 change_flag consults
    /// builtin_ignoring_errexit). Diagnostic print sites that GNU routes
    /// through error.c report_error's exit check must read this, not the
    /// option.
    pub(in crate::executor) fn exit_immediately_on_error(&self) -> bool {
        self.errexit_enabled() && self.errexit_ignore_frame == 0
    }

    /// rubash#1563: true when a DISCARD raised now would land on a
    /// parse_and_execute catch — an eval/source body whose frame was
    /// entered at the CURRENT subshell_depth. A `( )` region entered
    /// since the frame bumps subshell_depth and installs
    /// execute_in_subshell's preserving catch, so the depths differ and
    /// the fold must not fire (execute_cmd.c:1821-1825).
    pub(in crate::executor) fn in_parse_and_execute_frame(&self) -> bool {
        self.parse_and_execute_frames.last() == Some(&self.shell_state.subshell_depth.get())
    }

    /// rubash#2960: GNU eval.c:206-207 — reader_loop takes EOF right
    /// after a command completes when `just_one_command` stands
    /// (flags.c:184, the `onecmd` option: `set -t`, `set -o onecmd`,
    /// or the `-t` invocation flag). The check belongs to the
    /// PRINCIPAL reader only (script file, stdin, host submissions):
    /// a parse_and_execute body — the `-c` string (shell.c
    /// run_one_command), an eval string, a sourced file — never
    /// takes it, and neither does a command-string run. Drivers
    /// consult this after each completed read unit; the unit that
    /// set the flag has already completed by then, and a flag a
    /// sourced/evaluated unit set is live state, so the caller's
    /// next consultation stops the caller — both halves measured
    /// against GNU bash 5.3.20.
    pub fn onecmd_reader_stop(&self) -> bool {
        !self.command_string_mode()
            && !self.in_parse_and_execute_frame()
            && self.shell_state.env_vars.shell_option_enabled("onecmd")
    }

    /// rubash#1563: true when this executor is executing a subshell
    /// environment's body — a `( )` region or command-substitution body
    /// on this executor, or a fork copy (pipeline stage, process
    /// substitution, substitution child), whose constructor bumps
    /// subshell_depth. GNU's parse_and_execute DISCARD arm checks the
    /// same condition (`subshell_environment`, evalstring.c:427-450):
    /// there the folded DISCARD re-jumps to the enclosing catch instead
    /// of returning from parse_and_execute.
    pub(in crate::executor) fn in_subshell_environment(&self) -> bool {
        self.shell_state.subshell_depth.get() > 0
            || self.shell_state.in_command_substitution.get()
            || self
                .shell_state
                .env_vars
                .contains_key("__RUBASH_COMSUB_BODY")
    }

    /// rubash#1563: enter a parse_and_execute body (an eval string, a
    /// sourced file, or the -c string — shell.c run_one_command runs
    /// it through parse_and_execute too). Pushes the frame — GNU
    /// evalstring.c parse_and_execute, reached from eval_builtin and
    /// from evalfile.c source_file — and, when the invoking builtin was
    /// itself dispatched under CMD_IGNORE_RETURN (rubash's
    /// suppress_errexit raised at entry) outside a subshell environment,
    /// raises the errexit ignore frame for the body's duration
    /// (execute_cmd.c:5004-5016: the frame applies only when
    /// `subshell == 0` and the builtin is eval/source under
    /// CMD_IGNORE_RETURN / CMD_COMMAND_BUILTIN). Returns the saved
    /// counters for exit_parse_and_execute_frame; every exit path of the
    /// body must restore them.
    pub fn enter_parse_and_execute_frame(&mut self) -> (usize, usize) {
        let saved = (
            self.parse_and_execute_frames.len(),
            self.errexit_ignore_frame,
        );
        self.parse_and_execute_frames
            .push(self.shell_state.subshell_depth.get());
        if self.suppress_errexit > 0 && !self.in_subshell_environment() {
            self.errexit_ignore_frame += 1;
        }
        saved
    }

    pub fn exit_parse_and_execute_frame(&mut self, saved: (usize, usize)) {
        self.parse_and_execute_frames.truncate(saved.0);
        self.errexit_ignore_frame = saved.1;
    }

    /// rubash#1542: the FINAL status a failed `${var:=word}`/`${var=word}`
    /// assignment produces in the current frame, given the class's
    /// pre-set status (`class_status`: EX_BADUSAGE 2 for a readonly
    /// bind, subst.c parameter_brace_expand_rhs; EXECUTION_FAILURE 1
    /// for a special/positional target, subst.c:10402-10404) and `$?`
    /// from before the expansion (`prev_status`). GNU prints the
    /// diagnostic through error.c report_error — from inside
    /// bind_variable for the readonly class (variables.c err_readonly),
    /// immediately after set_exit_status(1) for the special class — and
    /// report_error exit_shells on the spot when
    /// exit_immediately_on_error is live, with the status current at
    /// print time: the pre-bind `$?` (0 remapped to EXECUTION_FAILURE)
    /// for readonly, 1 for special. The flag is the DYNAMIC
    /// exit_immediately_on_error: errexit-exempt positions do not clear
    /// it, so they die too, but the eval/source CMD_IGNORE_RETURN frame
    /// does (execute_cmd.c:5004-5016, rubash#1563). Without the
    /// print-time exit the DISCARD proceeds with the pre-set status,
    /// folded to EXECUTION_FAILURE at a parse_and_execute catch — a
    /// command-substitution body (discard_fold_frame) or an eval/source
    /// body (in_parse_and_execute_frame).
    pub(in crate::executor) fn param_assign_discard_status(
        &self,
        class_status: i32,
        prev_status: i32,
    ) -> i32 {
        if self.exit_immediately_on_error() {
            if class_status == 1 || prev_status == 0 {
                1
            } else {
                prev_status
            }
        } else if self.discard_fold_frame() || self.in_parse_and_execute_frame() {
            1
        } else {
            class_status
        }
    }

    /// GNU's `interactive_shell` at the word-expansion error sites — the
    /// branch that decides expand_*_error (DISCARD) vs expand_*_fatal
    /// (FORCE_EOF):
    /// - subst.c:10416-10418 parameter_brace_expand `?` arm:
    ///   `return (interactive_shell ? &expand_wdesc_error :
    ///   &expand_wdesc_fatal)`;
    /// - subst.c:11032-11034 unbound_variable label (set -u nounset):
    ///   `return ((unbound_vars_is_error && interactive_shell == 0) ?
    ///   &expand_wdesc_fatal : &expand_wdesc_error)`;
    /// - subst.c:8949 parameter_brace_transform (`@xform`):
    ///   `return (interactive_shell ? &expand_param_error :
    ///   &expand_param_fatal)`;
    /// - expr.c:1208-1216 expr_streval (arithmetic unbound under set -u):
    ///   `if (interactive_shell) { ...; jump_to_top_level (DISCARD); } else
    ///   jump_to_top_level (FORCE_EOF)`.
    ///
    /// DISCARD keeps the interactive session alive: the current command is
    /// abandoned with status 1 and reader_loop reads the next line
    /// (eval.c:111-128). Every non-reader context counts as
    /// non-interactive at these sites: `-c` runs with interactive_shell 0
    /// even under `-i` (shell.c init_noninteractive; WSL 5.3.0 probe:
    /// `bash -i -c 'echo ${X?}'` exits 127 without running the tail), and
    /// a `( )`/`$( )` child has interactive_shell 0, so the fatal stays
    /// contained (expansion_fatal_status). `bash -i script` is
    /// init_interactive_script (shell.c:1870, interactive_shell = 1), so
    /// the DISCARD applies there (WSL probe: `bash -i xq.sh` prints the
    /// error and still runs the next line).
    pub(in crate::executor) fn expansion_error_is_interactive_discard(&self) -> bool {
        self.invocation_interactive()
            && self
                .shell_state
                .env_vars
                .get("__RUBASH_IS_C")
                .map(String::as_str)
                != Some("1")
            && !self
                .shell_state
                .env_vars
                .contains_key("__RUBASH_COMSUB_BODY")
            && self.shell_state.subshell_depth.get() == 0
    }

    /// The session half of the interactive-discard rule, WITHOUT the
    /// frame conditions: this executor is serving a reader (an
    /// interactive shell or a `bash -i` script — a `-c` unit is not a
    /// reader session even under `-i`). Foreground-wait SIGINT
    /// protection and the rubash#1639 line discard key on this alone:
    /// GNU protects every wait_for of the session and throws from the
    /// wait that owned the process's foreground job, and in the flat
    /// model a subshell frame's wait IS that wait (the frame is the
    /// job), so no depth/comsub condition applies there the way it
    /// does to expansion-error fatality.
    pub(in crate::executor) fn interactive_reader_session(&self) -> bool {
        self.invocation_interactive()
            && self
                .shell_state
                .env_vars
                .get("__RUBASH_IS_C")
                .map(String::as_str)
                != Some("1")
    }
}
