use super::command_registry::{late_dispatch_slot, LateSlot};
use super::*;

/// Hidden fast-path builtins (not in BUILTIN_NAMES): the executor's
/// dispatch claims these names even though `type`/`enable` report them
/// as external (rubash#154 identity tools). Word-level substitution
/// fast paths must consult this so `$(uname -s)` runs the engine
/// builtin instead of whatever external happens to sit on PATH.
pub(in crate::executor) fn is_hidden_late_builtin(word: &str) -> bool {
    matches!(word, "uname" | "arch" | "stty")
}

impl Executor {
    /// GNU builtins/test.c `test -v name[sub]` (and `[ -v ... ]`): the `-v`
    /// operand is argv data that already went through word expansion, so its
    /// subscript resolves under the ExpandedOnce rules — verbatim with
    /// array_expand_once (VA_NOEXPAND/ASS_NOEXPAND via SET_VFLAGS,
    /// builtins/common.h:277-289), a deferred expand_subscript_string pass
    /// without it. A failing indexed subscript is an expr.c evalerror that
    /// discards the rest of the command list (`test -v 'a[$x]'; echo x`
    /// never prints `x`); the diagnostic + abort flag are raised inside
    /// rewrite_operand_array_subscript and the builtin returns status 1.
    pub(in crate::executor) fn execute_test_words(
        &mut self,
        args: &[String],
        bracket: bool,
        cmd: &CommandNode,
    ) -> Result<i32, ExecuteError> {
        // W_ARRAYREF (in-band ARRAYREF_FLAG) is a no-op for test/[ — GNU
        // marks arrayref-shaped operands (execute_cmd.c:4366) but test.def
        // never consults it; strip so operand text compares clean. The
        // strip is borrow-only (GNU copies word->flags, it does not touch
        // the text); the owned per-argument clone existed only so the `-v`
        // rewrite could replace an operand in place, so rewrites are kept
        // in a side table and merged once below. Single `Vec<&str>` collect:
        // the old `stripped` + `resolve` + `builtins/test.rs` three-`Vec`
        // chain (GNU test.c test_command works on `argv` in place) is one
        // merge; `-t` presence fuses into the same `-v` scan so `while [ ]`
        // pays no second linear pass.
        fn strip(arg: &str) -> &str {
            crate::builtins::arrayref::take_arrayref_flag(arg).1
        }
        let fast = if bracket {
            match args {
                [a, close] if close == "]" => {
                    crate::builtins::test::fast_test_eval(&[strip(a)], &self.shell_state.env_vars)
                }
                [a, b, close] if close == "]" => crate::builtins::test::fast_test_eval(
                    &[strip(a), strip(b)],
                    &self.shell_state.env_vars,
                ),
                [a, b, c, close] if close == "]" => crate::builtins::test::fast_test_eval(
                    &[strip(a), strip(b), strip(c)],
                    &self.shell_state.env_vars,
                ),
                _ => None,
            }
        } else {
            match args {
                [a] => {
                    crate::builtins::test::fast_test_eval(&[strip(a)], &self.shell_state.env_vars)
                }
                [a, b] => crate::builtins::test::fast_test_eval(
                    &[strip(a), strip(b)],
                    &self.shell_state.env_vars,
                ),
                [a, b, c] => crate::builtins::test::fast_test_eval(
                    &[strip(a), strip(b), strip(c)],
                    &self.shell_state.env_vars,
                ),
                _ => None,
            }
        };
        if let Some(value) = fast {
            return Ok(if value { 0 } else { 1 });
        }
        let mut overrides: Vec<(usize, String)> = Vec::new();
        let mut has_t = false;
        let mut has_fd_alias = false;
        // rubash#2710: bases of `-v` operands, for the frame-array
        // overlay below (FUNCNAME & friends live outside env_vars).
        let mut v_bases: Vec<String> = Vec::new();
        let mut index = 0;
        // rubash#1202: the -v subscript rewrite's evalerror diagnostic is
        // a diagnostic OF THIS BUILTIN (GNU test.c via execute_cmd.c
        // routing), so the command's own `2>file` must capture it. Arm
        // the capture around the rewrite loop and flush whatever was
        // collected through the buffered-output path below.
        crate::executor::arithmetic::arm_operand_subscript_diag_capture();
        while index < args.len() {
            let current = strip(&args[index]);
            if current == "-t" {
                has_t = true;
            }
            // rubash#1902 + #2042 (union at the takeover merge): the
            // /dev/std* spellings are fd aliases too; /proc/<pid>/fd/N
            // needs the registry's own-pid judgment, which the second
            // branch takes from fd_alias_target — the same registry
            // question #2042 asks (its numeric-pid spelling included),
            // so no fd-alias operand can slip past the mark refresh
            // and read a previous test's stale marks.
            if current.starts_with("/dev/fd/")
                || current.starts_with("/proc/self/fd/")
                || current.starts_with("/dev/std")
                || (current.starts_with("/proc/")
                    && crate::special_paths::fd_alias_target(current).is_some())
            {
                has_fd_alias = true;
            }
            // Operands are skipped after a `-v` (GNU test.c unary_operator
            // consumes the next word), so the operator test never sees a
            // rewritten value — borrow-only compare, no resolve table scan.
            if current == "-v" && index + 1 < args.len() {
                let operand = strip(&args[index + 1]);
                v_bases.push(operand.split('[').next().unwrap_or(operand).to_string());
                if operand == "-t" {
                    has_t = true;
                }
                match self.rewrite_operand_array_subscript(operand) {
                    Ok(rewritten) => {
                        if rewritten == "-t" {
                            has_t = true;
                        }
                        overrides.push((index + 1, rewritten));
                    }
                    Err(()) => {
                        let captured =
                            crate::executor::arithmetic::take_operand_subscript_diag_capture();
                        if !captured.is_empty() {
                            let mut bytes = Vec::new();
                            for line in captured {
                                bytes.extend_from_slice(line.as_bytes());
                                bytes.push(b'\n');
                            }
                            self.write_buffered_builtin_output(cmd, &[], &bytes)?;
                        }
                        return Ok(1);
                    }
                }
                index += 2;
                continue;
            }
            index += 1;
        }
        // Disarm (a successful rewrite reports nothing through the
        // capture; anything collected belongs to this builtin, and the
        // Err path above already flushed it).
        let _ = crate::executor::arithmetic::take_operand_subscript_diag_capture();
        // Overrides arrive in increasing index order, so merge with a moving
        // pointer: each side advances once (early-exit when past the index),
        // no per-index linear `find` over the table.
        let mut merged: Vec<&str> = Vec::with_capacity(args.len());
        {
            let mut next_override = 0usize;
            for (position, arg) in args.iter().enumerate() {
                while next_override < overrides.len() && overrides[next_override].0 < position {
                    next_override += 1;
                }
                if next_override < overrides.len() && overrides[next_override].0 == position {
                    merged.push(overrides[next_override].1.as_str());
                } else {
                    merged.push(strip(arg));
                }
            }
        }
        // The fd-terminal marks (__RUBASH_FD_TERMINAL_<fd>, consumed ONLY by
        // the `-t` operator arm in builtins/test.rs) are rebuilt by
        // sync_fd_terminal_marks with a full env_vars retain + fd-table walk
        // plus per-endpoint console probes. Every `while [ ... ]` condition
        // paid that on every iteration even though nothing ever reads a
        // mark; refresh them only when this expression can actually consult
        // one (builtins/test.c binop table: `-t` is the only terminal probe;
        // a `-t` in a string-comparison position merely triggers a harmless
        // idempotent refresh). `has_t` fused into the `-v` scan above: no
        // second `any()` pass, skip the sync entirely without `-t`.
        if has_t {
            self.sync_fd_terminal_marks(Some(cmd));
        }
        // Same fused-scan economy for the pipe marks (__RUBASH_FD_PIPE_<fd>,
        // consumed by the /dev/fd/N operand arm in builtins/test.rs) and the
        // fd-alias facts (__RUBASH_FD_TARGET_<fd> / __RUBASH_FD_ACCESS_<fd>,
        // rubash#1902 — the stdio spellings and /proc/<pid>/fd/N join the
        // operand set): refresh only when an argument actually spells an
        // fd alias.
        if has_fd_alias {
            self.sync_fd_pipe_marks();
            self.sync_fd_alias_facts(Some(cmd));
        }
        // GNU execute_cmd.c: test's diagnostics go to the shell's CURRENTLY
        // BOUND fd 2 (redir.c) — an enclosing `exec 2>/dev/null` contains
        // them (rubash#218/#222-era leak: the raw process stderr bypassed
        // every redirect). The write goes through
        // write_buffered_builtin_output so the COMMAND's own `2>file` /
        // `2>/dev/null` is honored too — write_default_stderr only
        // consults the fd-table bindings and leaked the diagnostic to the
        // real stderr under `command test x =~ y 2>/dev/null`
        // (modernish TESTERE.t probe).
        // rubash#2710: `test -v` over a frame-stack carrier consults
        // the composed array (GNU find_variable sees the live cells);
        // the overlay is built only when a `-v` operand names one.
        let v_bases_ref: Vec<&str> = v_bases.iter().map(String::as_str).collect();
        let overlaid_env = self.env_with_frame_arrays(&v_bases_ref);
        let env_vars = overlaid_env.as_ref().unwrap_or(&self.shell_state.env_vars);
        let mut stderr = Vec::new();
        let status = crate::builtins::test::execute_with_stderr(
            &merged,
            bracket,
            env_vars,
            self.shell_state.positional_len(),
            &mut stderr,
        )?;
        self.write_buffered_builtin_output(cmd, &[], &stderr)?;
        Ok(status)
    }

    pub(in crate::executor) fn execute_late_builtin_command(
        &mut self,
        cmd: &CommandNode,
        word: &str,
    ) -> Result<(), ExecuteError> {
        // rubash#2397: execute_cmd.c:4810-4813 roll, mirroring the
        // match below arm for arm. An ordinary late slot is a builtin
        // dispatch (this caller is reached only after the funnel's
        // is_disabled pre-check, so a slotted name really runs its
        // builtin); the function guard arm rolls `Other` (GNU's NULL)
        // when it is the arm that fires — for an unslotted name, or
        // ahead of the hidden fast-path slots; `(( ))`, `[[ ]]` and
        // the `time` node are not builtins in GNU (no roll), and the
        // emulated-external fast paths (dirname/basename/uname/arch/
        // stty) are disk commands (no roll).
        {
            let slot = late_dispatch_slot(word);
            let function_fires = self.shell_state.functions.contains_key(word)
                && !(self.posix_mode_enabled() && word.contains('/'))
                && (slot.is_none()
                    || matches!(
                        slot,
                        Some(LateSlot::Uname) | Some(LateSlot::Arch) | Some(LateSlot::Stty)
                    ));
            if function_fires {
                self.note_builtin_dispatch(crate::shell::BuiltinDispatchClass::Other);
            } else if let Some(slot) = slot {
                if !matches!(
                    slot,
                    LateSlot::Arithmetic
                        | LateSlot::Conditional
                        | LateSlot::Time
                        | LateSlot::Dirname
                        | LateSlot::Basename
                        | LateSlot::Uname
                        | LateSlot::Arch
                        | LateSlot::Stty
                ) {
                    self.note_builtin_dispatch(Self::builtin_dispatch_class(word));
                }
            }
        }
        // rubash#2036 S3: the name set is the registry's SimpLate
        // projection (command_registry::LATE_DISPATCH); the funnel-only
        // arms keep their historical bodies, the twenty ordinary arms
        // shared with the `command` re-dispatch live in
        // `execute_shared_late_slot` (rubash#4204 slice 1), and the
        // historical arm order is preserved — in particular the
        // function guard arm keeps its position between the ordinary
        // slots and the hidden fast-path slots (uname/arch/stty).
        match late_dispatch_slot(word) {
            Some(LateSlot::Let) => {
                // Same fd-2 binding contract as `(( ))` (rubash#1127):
                // let's own redirections apply while its diagnostics run.
                self.exit_code = self.with_compound_output_redirects(cmd, |executor| {
                    Ok(executor.execute_let(&cmd.words[1..]))
                })?;
                Ok(())
            }
            Some(LateSlot::Umask) => {
                if crate::builtins::enable::is_disabled(&self.shell_state.env_vars, "umask") {
                    self.execute_external(cmd)
                } else {
                    self.execute_status_builtin(cmd, Executor::execute_umask)
                }
            }
            Some(LateSlot::Ulimit) => self.execute_status_builtin(cmd, Executor::execute_ulimit),
            Some(LateSlot::Unset) => self.execute_status_builtin(cmd, Executor::execute_unset),
            Some(LateSlot::Read) => {
                if crate::builtins::enable::is_disabled(&self.shell_state.env_vars, "read") {
                    self.execute_external(cmd)
                } else {
                    self.execute_read_builtin(cmd)
                }
            }
            Some(LateSlot::Mapfile) => {
                if crate::builtins::enable::is_disabled(&self.shell_state.env_vars, word) {
                    self.execute_external(cmd)
                } else {
                    // GNU execute_builtin (execute_cmd.c:4787+): redirections
                    // are applied BEFORE the builtin function runs — a
                    // redirect-open failure reports `line N: file: No such
                    // file or directory' and returns 1 without executing
                    // mapfile, so the array is left untouched and option/
                    // identifier validation never happens (rubash#324).
                    self.execute_mapfile_builtin(cmd)
                }
            }
            Some(LateSlot::Shift) => self.execute_shift_command(cmd),
            // rubash#4204 slice 1: the twenty ordinary arms the
            // `command` re-dispatch claims share ONE body set with
            // this funnel — `execute_shared_late_slot` below; the
            // `command`-prefix face (command_no_alias_late.rs)
            // delegates to the same function.
            Some(
                slot @ (LateSlot::Times
                | LateSlot::Caller
                | LateSlot::Jobs
                | LateSlot::Disown
                | LateSlot::Wait
                | LateSlot::Fg
                | LateSlot::Bg
                | LateSlot::Suspend
                | LateSlot::History
                | LateSlot::Bind
                | LateSlot::Fc
                | LateSlot::Complete
                | LateSlot::Compgen
                | LateSlot::Compopt
                | LateSlot::Trap
                | LateSlot::Type
                | LateSlot::Test
                | LateSlot::TestBracket
                | LateSlot::Dirname
                | LateSlot::Basename),
            ) => self.execute_shared_late_slot(cmd, slot),
            Some(LateSlot::Time) => {
                self.execute_time_command_node(cmd)?;
                Ok(())
            }
            Some(LateSlot::Conditional) => {
                // GNU has no `[[` builtin: the word only works when the parser
                // built a conditional command node. `v=9 [[ -n a ]]` or an
                // expanded `[[` therefore hits `[[: command not found` (127)
                // like any other missing command.
                match cmd.conditional_command.as_ref() {
                    Some(command) => {
                        // rubash#846 (GNU execute_cmd.c:854-883): the
                        // `[[ ]]` command's OWN redirect failure — mark it
                        // for the `!` flip sites.
                        if let Err(error) = self.apply_no_output_builtin_redirects(cmd) {
                            if matches!(error, ExecuteError::IoError(_)) {
                                self.note_compound_redirect_failure();
                            }
                            return Err(error);
                        }
                        // GNU execute_cmd.c:4138 — same post-redirect
                        // line_number_for_err_trap stamp as the
                        // with-redirects path (rubash#3553).
                        if !self.error_trap_running {
                            self.err_trap_line.set(cmd.line);
                        }
                        self.exit_code = self.evaluate_redirected_conditional(cmd, command);
                        // rubash#1177: same `=~` nounset-fatal conversion
                        // as the with-redirects path.
                        if let Some(result) = self.take_conditional_nounset_fatal() {
                            return result;
                        }
                        // rubash#3382: same fatal-arith consumption as
                        // the primary `[[ ]]` wrapper in
                        // command_prepare.rs — the operands' evalerror
                        // belongs to THIS command. The nounset check
                        // above runs first so a FORCE_EOF is never
                        // downgraded to a DISCARD when both are latched.
                        if self.take_conditional_arith_evalerror() {
                            self.exit_code = 1;
                            // rubash#439: an expansion error, not a
                            // failed command.
                            self.command_expansion_failed.set(true);
                            return Err(ExecuteError::ExpansionFailure(1));
                        }
                        Ok(())
                    }
                    None => self.execute_external(cmd),
                }
            }
            Some(LateSlot::Arithmetic) => {
                // rubash#3557: a literal `((` head word — quoted, the only
                // way `((` survives parse as a plain word since the lexer
                // folds unquoted `(( ... ))` into an arithmetic_command
                // node — is a command name, not arithmetic syntax
                // (parse.y:3667 read_token: `((` is read as ARITH_CMD only
                // unquoted). GNU runs `((: command not found`.
                if cmd.arithmetic_command.is_none() {
                    return self.execute_external(cmd);
                }
                // rubash#846 (GNU execute_cmd.c:854-883): the `(( ))`
                // command's OWN redirect failure — mark it for the `!` flip
                // sites.
                if let Err(error) = self.apply_no_output_builtin_redirects(cmd) {
                    if matches!(error, ExecuteError::IoError(_)) {
                        self.note_compound_redirect_failure();
                    }
                    return Err(error);
                }
                // GNU redir.c do_redirections binds the `(( ))` command's
                // own redirections for its whole execution, and error.c
                // writes the evalerror diagnostic to fd 2 as bound — so
                // `((a+=1)) 2>&1` reports on stdout (rubash#1127). Bind the
                // output redirects in the fd table around the evaluation;
                // the diagnostic printers route through fd 2 (arith_diag).
                // rubash#3287: execute_arithmetic_command returns
                // Err(ExpansionFailure) when this `(( ))`'s own expansion
                // failed fatally — propagate it so the DISCARD abandons
                // the rest of the line.
                let arith_status = self.with_compound_output_redirects(cmd, |executor| {
                    executor.execute_arithmetic_command(cmd)
                })?;
                self.exit_code = arith_status;
                // GNU expr.c:1190-1216: an unbound variable under `set -u`
                // inside `(( ))` raises FORCE_EOF and terminates the
                // noninteractive shell (probe a2: `set -u; ((b)); echo
                // after` never prints "after"). The status alone would
                // otherwise keep the script running. The exit code is
                // context-owned: 127 only at the `-c` top-level catch
                // (shell.c:1471); script mode exits 1 (eval.c:104-109) and
                // a `( ... )` subshell child contains the jump at
                // execute_cmd.c:1811 and exits 1 (niubash#163).
                if self.shell_state.arithmetic_nounset_error.get() {
                    self.shell_state.arithmetic_nounset_error.set(false);
                    self.shell_state.arithmetic_expansion_error.set(false);
                    // GNU expr.c:1208-1216 expr_streval: interactive_shell
                    // takes `jump_to_top_level (DISCARD)` — the `(( ))` is
                    // abandoned with status 1 and the session keeps
                    // reading; the FORCE_EOF branch is noninteractive
                    // only. The exit code is context-owned: 127 only at
                    // the `-c` top-level catch (shell.c:1471); script mode
                    // exits 1 (eval.c:104-109) and a `( ... )` subshell
                    // child contains the jump at execute_cmd.c:1811 and
                    // exits 1 (niubash#163).
                    if self.expansion_error_is_interactive_discard() {
                        self.note_unit_expansion_error_discard();
                        self.exit_code = 1;
                        return Err(ExecuteError::ExpansionFailure(1));
                    }
                    let code = self.expansion_fatal_status();
                    self.exit_code = code;
                    return Err(ExecuteError::ExitCode(code));
                }
                Ok(())
            }
            // Bash posix-mode notes (item 19): in POSIX mode a function whose
            // name contains a slash is never executed — the word falls
            // through to the PATH search (`a/b` -> command not found, 127),
            // even though the definition itself stays accepted. The default
            // mode keeps the historical function-first lookup.
            _ if self.shell_state.functions.contains_key(word)
                && !(self.posix_mode_enabled() && word.contains('/')) =>
            {
                self.execute_function(word, &cmd.words[1..], cmd)
            }
            // uname/arch sit AFTER the function guard on purpose (rubash#154):
            // in GNU bash they are external commands, so a shell function
            // named `uname`/`arch` must keep winning over the engine
            // builtin. The `command`-builtin path (command_no_alias_late)
            // bypasses functions by definition and dispatches directly.
            // rubash#4204 slice 1: the hidden three share the same body
            // set (execute_shared_late_slot); the guard arm above keeps
            // its position, so a shell function named uname/arch/stty
            // still wins over the engine claim (rubash#154).
            Some(slot @ (LateSlot::Uname | LateSlot::Arch | LateSlot::Stty)) => {
                self.execute_shared_late_slot(cmd, slot)
            }
            _ => self.execute_external(cmd),
        }
    }

    /// The per-name bodies shared between this funnel and the
    /// `command`-builtin re-dispatch (command_no_alias_late.rs;
    /// rubash#4204 slice 1): one body set for the 23 CmdLate slots,
    /// not two. The funnel calls the ordinary twenty from its match
    /// arm ahead of the function guard and the hidden three after it
    /// (rubash#154); the `command` face calls it for both groups,
    /// functions being bypassed by definition there. The `test`/`[`
    /// disabled checks are funnel-shaped and inert under `command`:
    /// that face's entry (command_no_alias.rs) already routed a
    /// disabled word to `execute_external` ahead of the late
    /// fallback, so the re-check never fires there.
    pub(in crate::executor) fn execute_shared_late_slot(
        &mut self,
        cmd: &CommandNode,
        slot: LateSlot,
    ) -> Result<(), ExecuteError> {
        match slot {
            LateSlot::Times => self.execute_status_builtin(cmd, Executor::execute_times),
            LateSlot::Caller => self.execute_status_builtin(cmd, Executor::execute_caller),
            LateSlot::Jobs => self.execute_status_builtin(cmd, Executor::execute_jobs),
            LateSlot::Disown => self.execute_status_builtin(cmd, Executor::execute_disown),
            LateSlot::Wait => self.execute_status_builtin(cmd, Executor::execute_wait),
            LateSlot::Fg => {
                self.execute_job_control_builtin(cmd, crate::builtins::fg_bg::JobControlBuiltin::Fg)
            }
            LateSlot::Bg => {
                self.execute_job_control_builtin(cmd, crate::builtins::fg_bg::JobControlBuiltin::Bg)
            }
            LateSlot::Suspend => self.execute_status_builtin(cmd, Executor::execute_suspend),
            LateSlot::History => self.execute_status_builtin(cmd, Executor::execute_history),
            LateSlot::Bind => self.execute_status_builtin(cmd, Executor::execute_bind),
            LateSlot::Fc => self.execute_status_builtin(cmd, Executor::execute_fc),
            LateSlot::Complete => self.execute_completion_builtin_status(
                cmd,
                crate::builtins::complete::CompletionBuiltin::Complete,
            ),
            LateSlot::Compgen => self.execute_completion_builtin_status(
                cmd,
                crate::builtins::complete::CompletionBuiltin::Compgen,
            ),
            LateSlot::Compopt => self.execute_completion_builtin_status(
                cmd,
                crate::builtins::complete::CompletionBuiltin::Compopt,
            ),
            LateSlot::Trap => self.execute_status_builtin(cmd, Executor::execute_trap),
            LateSlot::Type => {
                // niubash #108: always the buffered path — see the
                // funnel comment above. Command substitution is not an
                // explicit redirect, so the old gate leaked
                // `$(type -t ls)` output to the process stdout.
                self.execute_status_builtin(cmd, Executor::execute_type_redirected)
            }
            LateSlot::Test => {
                if crate::builtins::enable::is_disabled(&self.shell_state.env_vars, "test") {
                    self.execute_external(cmd)
                } else {
                    // rubash#2131: GNU applies the command's own
                    // redirections before the builtin runs (redir.c
                    // do_redirections) — the other two test entries
                    // (builtin_direct_command, command_no_alias_late)
                    // already open them via this walk; without it the
                    // fd-1 target existed only once the buffered writer
                    // emitted, so the fd-fact sync's own-redirect
                    // overlay stated a file that was not there yet.
                    self.execute_test_builtin(cmd, false)
                }
            }
            LateSlot::TestBracket => {
                if crate::builtins::enable::is_disabled(&self.shell_state.env_vars, "[") {
                    self.execute_external(cmd)
                } else {
                    self.execute_test_builtin(cmd, true)
                }
            }
            LateSlot::Dirname => {
                // The fast paths emulate external commands: when the
                // name does not resolve (PATH unset, rubash#1126; or a
                // set PATH without it, rubash#1545) they must not run.
                self.execute_fastpath_or_external(
                    cmd,
                    "dirname",
                    Executor::try_execute_dirname_fast_path,
                    |env_vars, name| {
                        super::execution_misc::record_fastpath_command_resolution(env_vars, name)
                    },
                )
            }
            LateSlot::Basename => self.execute_fastpath_or_external(
                cmd,
                "basename",
                Executor::try_execute_basename_fast_path,
                |env_vars, name| {
                    super::execution_misc::record_fastpath_command_resolution(env_vars, name)
                },
            ),
            LateSlot::Uname => {
                // The stand-down decision is the registry row's
                // two-axis policy (ScriptYield/FailClosed, #2104),
                // not a per-name check.
                self.execute_identity_tool_or_external(cmd, "uname")
            }
            LateSlot::Arch => self.execute_identity_tool_or_external(cmd, "arch"),
            LateSlot::Stty => self.execute_console_mode_tool_or_external(cmd),
            // The funnel-only slots (`let`, `umask`, `ulimit`, `unset`,
            // `read`, `mapfile`/`readarray`, `shift`, `time`, `[[`,
            // `((`) never route here: the funnel claims them in its own
            // match, and the `command` face's claim table
            // (CMD_LATE_DISPATCH) excludes them. The sink keeps the
            // match total; a stray arrival declines to the same
            // external fallback the funnel's `_` arm would take.
            _ => self.execute_external(cmd),
        }
    }
}
