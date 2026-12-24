use super::*;

impl Executor {
    pub(in crate::executor) fn parameter_heredoc_expansion_error(
        &self,
        cmd: &CommandNode,
    ) -> Option<(String, String, i32)> {
        if let Some(body) = &cmd.heredoc {
            if let Some(error) = self.parameter_expansion_error_in_heredoc_body(body) {
                return Some(error);
            }
        }
        for redirect in &cmd.heredoc_redirects {
            if let Some(body) = &redirect.body {
                if let Some(error) = self.parameter_expansion_error_in_heredoc_body(body) {
                    return Some(error);
                }
            }
        }
        // The unnumbered `<<< word` form keeps its body in here_string (the
        // numbered/carrier form above already covers heredoc_redirects): the
        // body expands as a word when the here-string applies, so an
        // unbound variable reports and the command dies (rubash#535: `cat
        // <<< $nope` used to expand silently to an empty string). GNU
        // probes 2026-10-12: `<<< "$nope"` under set -u still REPORTS (the
        // double-quoted body expands parameters), while `<<< '$nope'` stays
        // the literal text with no diagnostic — so only the single-quoted
        // and ANSI-C forms skip the scan.
        if let Some(word) = &cmd.here_string {
            let trimmed = word.trim_start();
            let no_expansion = trimmed.starts_with('\'') || trimmed.starts_with("$'");
            if !no_expansion {
                // rubash#4416: the body is source spelling; scan its
                // COOKED equivalent (the raw text stays display context)
                // so `\$name` never adjudicates as a live reference.
                let cooked = crate::lexer::remove_shell_quotes(word);
                if let Some(error) = self.parameter_expansion_error_in_word_isolated_with_raw(
                    &cooked,
                    Some(word.as_str()),
                ) {
                    return Some(error);
                }
            }
        }
        None
    }

    /// Map a heredoc-body expansion-error status into the exit status the
    /// command reports (diagnostic already printed by the caller).
    ///
    /// GNU anchor: redir.c:348 heredoc_expand() runs the body through
    /// expand_string_to_string (redir.c:374-377) inside the command's
    /// do_redirections. Where those redirects run decides the blast
    /// radius of the resulting FORCE_EOF jump
    /// (subst.c:4020-4032 call_expand_word_internal: `w->word = NULL;
    /// last_command_exit_value = EXECUTION_FAILURE;
    /// exp_jump_to_top_level(... FORCE_EOF)`):
    ///
    /// - External command: execute_cmd.c:5884+ (execute_disk_command
    ///   child) does do_redirections AFTER fork, in the child. The child
    ///   inherits the parent's top_level setjmp, so the jump exits the
    ///   CHILD with the parent-mode fatal status — script mode exits
    ///   EXECUTION_FAILURE (1) via last_command_exit_value, `-c` mode
    ///   exits 127 via shell.c:1471 run_one_command's FORCE_EOF arm.
    ///   The parent observes only the child's status and the script
    ///   continues (WSL 5.3.0 probes: `M=ERR; cat <<EOF; printf
    ///   'status=%s\n' "$?"` with body `${D?$M}` prints status=1 in
    ///   script mode, status=127 under -c, `after` in both, rc 0).
    /// - Builtin/function: execute_cmd.c:5606
    ///   (execute_builtin_or_function) applies do_redirections in the
    ///   MAIN shell, so the jump reaches the main shell's setjmp and the
    ///   noninteractive script dies (probes: `: <<EOF`/`read X <<EOF`
    ///   with the same body print nothing further, rc 1 script / 127 -c).
    ///
    /// Rubash runs the heredoc expansion before dispatch, so the class is
    /// decided here by the command's first word. A `$var` command word is
    /// expanded only at dispatch and predicts as external (contained):
    /// a false-contained only keeps a script running that GNU would have
    /// killed, while a false-fatal would kill one GNU keeps running.
    pub(in crate::executor) fn finish_heredoc_expansion_error(
        &mut self,
        cmd: &CommandNode,
        status: i32,
    ) -> Result<(), ExecuteError> {
        if status != Self::FATAL_PARAMETER_EXPANSION_STATUS {
            // Non-fatal statuses (bad substitution = 1, EOF = 2) already
            // carry their GNU DISCARD-style values.
            self.exit_code = status;
            return Ok(());
        }
        // subst.c:10416-10418 / 11032-11034: interactive_shell expands the
        // heredoc body in the MAIN shell and takes the error branch
        // (DISCARD) — the command is abandoned with status 1 and the
        // session keeps reading, whatever the target dispatches to.
        if self.expansion_error_is_interactive_discard() {
            self.note_unit_expansion_error_discard();
            self.exit_code = 1;
            // rubash#439: expansion error, not a failed command — no ERR trap.
            self.command_expansion_failed.set(true);
            return Err(ExecuteError::ExpansionFailure(1));
        }
        let code = self.expansion_fatal_status();
        self.exit_code = code;
        if self.heredoc_error_command_runs_in_main_shell(cmd) {
            // Builtin/function target: the FORCE_EOF jump lands in the
            // main shell (execute_cmd.c:5606) and the script exits.
            return Err(ExecuteError::ExitCode(code));
        }
        // External target: the forked child contains the jump; the
        // command reports the mode's fatal status and the script
        // continues.
        Ok(())
    }

    /// The effective command word of a simple command, for
    /// heredoc-expansion context classification: leading assignment
    /// words are skipped (GNU general.c:480 assignment() — the parser
    /// deliberately leaves array-element assignment words in `words`),
    /// then `command` prefixes are peeled exactly the way
    /// execute_cmd.c's execute_simple_command loop peels them through
    /// check_command_builtin (execute_cmd.c:4704-4740): `command [-p]
    /// [--] name` continues at `name` (which may itself be `command`);
    /// any other option word (-v/-V included) or a missing name stops
    /// the peel, leaving `command` itself as the effective word — the
    /// builtin is what runs, with the command's redirections.
    pub(in crate::executor) fn effective_command_word(words: &[String]) -> Option<&str> {
        let mut rest = words;
        while let Some((first, tail)) = rest.split_first() {
            // The executor's own assignment() ports (general.c:480):
            // the scalar form and the array-element form.
            let is_assignment = split_assignment_word(first).is_some()
                || super::arrays::is_array_element_assignment_word(first);
            if !is_assignment {
                break;
            }
            rest = tail;
        }
        loop {
            let (first, _) = rest.split_first()?;
            if first != "command" {
                return Some(first);
            }
            let mut next = &rest[1..];
            if next.first().map(String::as_str) == Some("-p") {
                next = &next[1..];
            }
            match next.first() {
                Some(word) if word == "--" => next = &next[1..],
                Some(word) if word.starts_with('-') => return Some(first),
                _ => {}
            }
            if next.is_empty() {
                return Some(first);
            }
            rest = next;
        }
    }

    /// Whether an effective command word executes in the current shell
    /// — a shell function or an ENABLED builtin — so its redirections
    /// (and their heredoc expansion) run in the shell
    /// (execute_cmd.c:5606 execute_builtin_or_function), versus a disk
    /// command, whose redirections run after the fork in the child
    /// (execute_cmd.c:5522 execute_disk_command). A disabled builtin
    /// dispatches to disk in GNU, so it classifies as a child context
    /// here too.
    pub(in crate::executor) fn command_word_runs_in_current_shell(&self, name: &str) -> bool {
        if self.function_name_for_command_word(name).is_some() {
            return true;
        }
        // A disabled builtin dispatches to disk in GNU, so it
        // classifies as a child context here too. (rubash#3951:
        // `env` is no longer a builtin, so it is not special-cased
        // here at all — `routes_as_builtin("env")` is false and the
        // command classifies as the forked child, execute_cmd.c:5522,
        // exactly as GNU's external `env` does.)
        self.routes_as_builtin(name)
            && !crate::builtins::enable::is_disabled(&self.shell_state.env_vars, name)
    }

    /// Whether a null command's (no effective word) redirections force
    /// the fork in GNU's execute_null_command (execute_cmd.c): any
    /// redirect targeting fd 0 — every unnumbered heredoc / here-string
    /// / input redirect — or binding a `{fd}` varassign makes the null
    /// command run its do_redirections in a subshell; otherwise they
    /// apply in the current shell (rubash#535's `> $nope` shape: an
    /// fd-1-only null command stays in the shell).
    ///
    /// rubash#3021: the redirector test is GNU's `rd->redirector.dest ==
    /// 0` (execute_cmd.c:4213) for every instruction, not only the
    /// input kinds — `0>file`, `0<&1`, `<>file`, `<&-` force the fork
    /// too. The redirector defaults follow parse.y's make_redirection
    /// calls: input-side operators default to fd 0, every other operator
    /// to fd 1 (`&>` / `&>>` are r_err_and_out with redirector 1).
    pub(in crate::executor) fn null_command_redirects_force_fork(cmd: &CommandNode) -> bool {
        cmd.heredoc.is_some()
            || cmd.here_string.is_some()
            || cmd.redirects.iter().any(|redirect| {
                if redirect.fd_var.is_some() {
                    return true;
                }
                let default_fd = if redirect.is_input_side() { 0 } else { 1 };
                let redirector = redirect.fd.unwrap_or_else(|| {
                    let digits: String = redirect
                        .operator
                        .chars()
                        .take_while(|ch| ch.is_ascii_digit())
                        .collect();
                    digits.parse().unwrap_or(default_fd)
                });
                redirector == 0
            })
            || cmd
                .heredoc_redirects
                .iter()
                .any(|redirect| redirect.fd_var.is_some() || redirect.fd == Some(0))
    }

    /// rubash#2615: whether THIS command's own do_redirections walk
    /// runs with RX_UNDOABLE, so its fixed entries' undo saves occupy
    /// descriptor slots while the walk evolves (redir.c:243). GNU's
    /// in-process dispatch (builtins, functions, exec —
    /// execute_builtin_or_function, execute_cmd.c:5606) and the
    /// compound prologue (execute_cmd.c:854) are undoable; the fork
    /// child's walks are RX_ACTIVE only (execute_disk_command,
    /// execute_cmd.c:5522; the subshell's own list,
    /// execute_cmd.c:1761). A subshell-headed node therefore walks
    /// active even though its body later runs in a child executor,
    /// and a compound node without a simple word walks undoable.
    pub(in crate::executor) fn redirect_walk_is_undoable(&mut self, cmd: &CommandNode) -> bool {
        if cmd.subshell_command.is_some() {
            return false;
        }
        if cmd.words.is_empty() {
            return true;
        }
        self.heredoc_error_command_runs_in_main_shell(cmd)
    }

    /// rubash#3991: whether THIS node's `{var}` walk earns undo
    /// saves (the applier's counting rule): the #2615 undoable
    /// classification above, except that a pipeline element's own
    /// walk is the fork child's RX_ACTIVE pass (execute_cmd.c:2620
    /// execute_pipeline) even when the element is a compound or a
    /// builtin — no saves exist there, so an element's `{var}`
    /// allocation counts none (`{ g; } 9>f {v}>&9 | cat` binds
    /// v=10 in GNU, not 11; the same group outside a pipeline
    /// binds 11).
    /// Both consumers (reject_invalid_redirects, apply_dynamic_fd_var_redirects)
    /// read the verdict only per redirect entry, and computing it expands the
    /// command word, so a command without entries skips it (rubash#3232).
    pub(in crate::executor) fn fd_var_walk_undoable(&mut self, cmd: &CommandNode) -> bool {
        let has_entries = !cmd.redirects.is_empty()
            || cmd.redirect_in.is_some()
            || cmd.redirect_out.is_some()
            || cmd.append.is_some()
            || cmd.redirect_err.is_some()
            || cmd.redirect_err_append.is_some();
        has_entries
            && self.redirect_walk_is_undoable(cmd)
            && cmd.pipe.is_none()
            && cmd.pipeline_command.is_none()
    }

    /// True when the command carrying a failing heredoc would dispatch to
    /// a builtin or function (main-shell redirects, execute_cmd.c:5606)
    /// rather than a forked external child (execute_cmd.c:5884+).
    pub(in crate::executor) fn heredoc_error_command_runs_in_main_shell(
        &mut self,
        cmd: &CommandNode,
    ) -> bool {
        // rubash#3429: a compound command's redirections run in the main
        // shell (GNU execute_cmd.c:854 compound prologue,
        // RX_ACTIVE|RX_UNDOABLE — cm_arith/cm_cond/cm_case/cm_while/
        // cm_until/cm_if/cm_for/cm_group share it, :479-495) — but the
        // node's synthetic words name no builtin (`((` for an arithmetic
        // command; no words at all for a brace group), so the word-based
        // classification below reads them as a forked-child (external)
        // target and contains the fatal jump: the walker has already
        // reported the diagnostic and set status 1, yet the script keeps
        // running (`set -u; (( x = 1 )) > $nope` prints the line and
        // continues). A backgrounded (`&`) or pipelined stage still
        // forks first (execute_cmd.c:2837 / the pipeline children), so
        // those keep the child containment; `!` does not exempt it
        // (GNU aborts). A command inside a subshell keeps the main-shell
        // reading: the Err unwinds to the subshell boundary, which folds
        // it into the subshell's status (compound_exec.rs, the
        // body_result match) — the parent continues, as GNU does.
        if (cmd.arithmetic_command.is_some() || cmd.brace_group.is_some())
            && !cmd.background
            && cmd.background_command.is_none()
            && cmd.pipe.is_none()
            && cmd.pipeline_command.is_none()
        {
            return true;
        }
        // A NULL command (`> $nope`, no words) applies its redirections in
        // the main shell (execute_cmd.c execute_null_command runs
        // do_redirections directly) — the fatal jump is not contained
        // (rubash#535: GNU `set -u; > $nope` ends the script) — unless a
        // redirect forces the null command's fork (fd-0 target or a
        // {fd} varassign; see null_command_redirects_force_fork).
        let Some(first) = cmd.words.first() else {
            return !Self::null_command_redirects_force_fork(cmd);
        };
        // Expansion of the first word can run substitutions with side
        // effects; only classify the literal-word forms where expansion is
        // inert.
        if first.contains('$') || first.contains('`') {
            return false;
        }
        // rubash#2681: classification follows the EFFECTIVE command
        // word — `command cat` forks (its heredoc error is contained,
        // the script continues) while `command :` and `command -v cat`
        // run the `command` builtin itself in the shell. Only the
        // effective word is expanded, and only when it is inert, for
        // the same reason as the first word above.
        let Some(effective) = Self::effective_command_word(&cmd.words) else {
            return !Self::null_command_redirects_force_fork(cmd);
        };
        if effective.contains('$') || effective.contains('`') {
            return false;
        }
        // Redir fast lane: this classifier runs twice per redirected
        // simple command (fd_var_walk_undoable in the funnel and in
        // execute_materialized_command), and the full expand_word of the
        // command word cost ~3.4k instructions per call for `:` (callgrind,
        // master 335bd269), ~6.8k per command. A word made
        // only of characters that no expansion stage touches (no quote,
        // escape, tilde, brace, glob, extglob, parameter, command or
        // arithmetic syntax, and none of the executor's in-band carrier
        // bytes, which are all control characters or non-ASCII) expands
        // to itself — GNU's expand_word_internal copies such characters
        // through unchanged (subst.c:11949 default arm; a literal IFS
        // character there is CTLESC-quoted, never split) and no later
        // stage (brace, tilde, split, glob, quote removal) matches them.
        let expanded = if is_expansion_inert_literal_word(effective) {
            debug_assert_eq!(
                self.expand_word(effective),
                effective,
                "expansion-inert literal word must expand to itself"
            );
            effective.to_string()
        } else {
            self.expand_word(effective)
        };
        // routes_as_builtin already covers the pure builtin table on both
        // platforms (lookup_paths.rs) — testing is_shell_builtin_name
        // separately is a subsumed disjunct (#813 item 4). The shared
        // resolver additionally honors `enable -n` (a disabled builtin
        // dispatches to disk, so its failure is contained).
        self.command_word_runs_in_current_shell(&expanded)
    }

    /// Latched expansion-error flags, checked after word expansion and
    /// again after the stdin-body pre-expansion (GNU do_redirections
    /// order). A fatal word-expansion arithmetic failure in a bare command
    /// (e.g. bare `$((1/0))` with no other words) abandons the rest of the
    /// current command list (GNU Bash 5.2.37 evidence).
    pub(in crate::executor) fn abort_on_expansion_errors(&mut self) -> Result<(), ExecuteError> {
        if self.shell_state.arithmetic_expansion_error.get() {
            self.shell_state.arithmetic_expansion_error.set(false);
            let was_fatal = self.shell_state.arithmetic_fatal_error.replace(false);
            let nounset = self.shell_state.arithmetic_nounset_error.replace(false);
            if nounset {
                // GNU expr.c:1208-1216 expr_streval: interactive_shell
                // takes `jump_to_top_level (DISCARD)` — the command is
                // abandoned with status 1 and the session keeps reading;
                // the FORCE_EOF branch below is noninteractive only.
                if self.expansion_error_is_interactive_discard() {
                    self.note_unit_expansion_error_discard();
                    self.exit_code = 1;
                    // rubash#439: expansion error, not a failed command.
                    self.command_expansion_failed.set(true);
                    return Err(ExecuteError::ExpansionFailure(1));
                }
                // GNU expr.c:1190-1216 expr_streval: an unbound variable
                // under `set -u` set_exit_status(EXECUTION_FAILURE) and
                // raises FORCE_EOF, terminating the noninteractive shell.
                // This mirrors the plain-parameter nounset path
                // (command_prepare.rs), which also exits the script; other
                // arithmetic evaluation errors keep the nonfatal
                // ExpansionFailure line-skip semantics (GNU probe d2:
                // `echo $((1/0)); echo after` still prints "after").
                // The FORCE_EOF status is context-owned: 127 only at the
                // `-c` top-level catch (shell.c:1471); a `( ... )` subshell
                // child contains the jump at execute_cmd.c:1811 and exits
                // 1 (niubash#163).
                let code = self.expansion_fatal_status();
                self.exit_code = code;
                return Err(ExecuteError::ExitCode(code));
            }
            // GNU subst.c:10881-10888: an expok==0 result from $((...)) word
            // expansion is expand_wdesc_fatal when posixly_correct &&
            // !interactive_shell, which subst.c:4296 turns into
            // exp_jump_to_top_level(FORCE_EOF). shell.c:1471 run_one_command
            // maps FORCE_EOF to status 127 for `-c`; eval.c:104-109
            // (reader_loop) sets EOF_Reached so a script-mode shell exits
            // with last_command_exit_value (EXECUTION_FAILURE=1). A subshell
            // child re-arms top_level (execute_cmd.c:1811) and contains the
            // jump to 1 (niubash#163), so the status is owned by
            // expansion_fatal_status.
            if self.posix_mode_enabled() && !self.invocation_interactive() {
                let code = self.expansion_fatal_status();
                self.exit_code = code;
                return Err(ExecuteError::ExitCode(code));
            }
            if was_fatal {
                self.exit_code = 1;
                // rubash#439: expansion error, not a failed command — no
                // ERR trap.
                self.command_expansion_failed.set(true);
                // rubash#1518: the arithmetic evalerror class — the
                // reader's errexit promotion skips it (GNU expr.c
                // evalerror is a pure DISCARD jump in every context).
                self.evalerror_arith_pending.set(true);
                return Err(ExecuteError::ExpansionFailure(1));
            }
            self.exit_code = 1;
        }

        // GNU subst.c:10277-10288: a `bad substitution` raised while
        // expanding a word (including a nested `${}` inside a pattern or
        // alternate word that was actually evaluated) is an
        // expand_word_error — DISCARD for ordinary noninteractive shells,
        // FORCE_EOF when posixly_correct. shell.c:1471 maps FORCE_EOF to
        // 127 under `-c`; eval.c:104-109 ends script input so the shell
        // exits with last_command_exit_value (EXECUTION_FAILURE=1). A
        // subshell child contains the jump at execute_cmd.c:1811 and exits
        // 1 (niubash#163), so expansion_fatal_status owns the mapping.
        // subst.c:10285-10286 gates the fatal arm on the compat level:
        // `if (shell_compatibility_level <= 43) return
        // &expand_wdesc_error;` — at compat31..43 a POSIX-mode bad
        // substitution is the plain error class (command fails with 1,
        // the script continues) even in POSIX mode (audit B4-F08).
        // rubash#1109: the extract_dollar_brace_string no-closing-brace
        // verdict is DISCARD in every mode (see no_closing_brace_verdict).
        if self.no_closing_brace_failure.replace(false) {
            self.exit_code = 1;
            self.command_expansion_failed.set(true);
            return Err(ExecuteError::ExpansionFailure(1));
        }
        if self.shell_state.parameter_bad_substitution.replace(false) {
            // rubash#3499: consuming the verdict spends the print
            // budget with it, so the next command reports its own
            // failure.
            self.shell_state.bad_substitution_reported.set(false);
            // rubash#3969: the brace-product backquote class is
            // discard-only in GNU (see the marker in shell/state.rs) —
            // the FORCE_EOF arm below belongs to the `${...}` class
            // alone.
            let discard_only = self
                .shell_state
                .bad_substitution_discard_only
                .replace(false);
            if !discard_only
                && self.posix_mode_enabled()
                && !self.invocation_interactive()
                && crate::builtins::shopt::compatibility_level(&self.shell_state.env_vars) > 43
            {
                let code = self.expansion_fatal_status();
                self.exit_code = code;
                return Err(ExecuteError::ExitCode(code));
            }
            self.exit_code = 1;
            // rubash#439: expansion error, not a failed command — no ERR trap.
            self.command_expansion_failed.set(true);
            return Err(ExecuteError::ExpansionFailure(1));
        }

        // GNU subst.c: a failing `${var:=word}`/`${var=word}` assignment is an
        // expand_word_error; noninteractive shells jump to top level with
        // DISCARD, abandoning the current command list while the script
        // continues.
        if self.parameter_assignment_failure.replace(false) {
            let prev_status = self.parameter_assignment_failure_prev_status.take();
            // rubash#1542: the readonly diagnostic printed from inside
            // bind_variable (variables.c err_readonly -> error.c
            // report_error), and report_error exit_shells on the spot
            // when exit_immediately_on_error is live — with the status
            // from BEFORE the bind (EXECUTION_FAILURE when it was 0),
            // never reaching the EX_BADUSAGE write or the DISCARD. The
            // check reads the DYNAMIC flag: errexit-exempt positions
            // (|| / && elements, `!`, if conditions, function bodies
            // called there) do NOT clear exit_immediately_on_error, so
            // they all die (GNU 5.3.20 probes: exit = prev $? in every
            // such position). The frames that DO clear it are the
            // eval/source CMD_IGNORE_RETURN frame (execute_cmd.c:
            // 5004-5016; rubash#1563 models it as errexit_ignore_frame,
            // read through exit_immediately_on_error) and the comsub
            // child (subst.c:7356-7359, whose option table rubash clears
            // the same way, so errexit_enabled is false there unless
            // inherit_errexit).
            if self.exit_immediately_on_error() {
                let code = self.param_assign_discard_status(2, prev_status.unwrap_or(0));
                self.exit_code = code;
                // rubash#439: expansion error, not a failed command — no
                // ERR trap (report_error exits before any trap site).
                self.command_expansion_failed.set(true);
                return Err(ExecuteError::ExitCode(code));
            }
            // GNU reports expansion failures with EX_BADUSAGE (2), matching
            // `${var?msg}` / bad-substitution status, not the builtin-failure
            // status 1. The pre-set 2 travels with the DISCARD: the catch
            // that receives it (reader, `( )` region, parse_and_execute)
            // decides the final status — folding here at the raise site
            // would hide the 2 from an intervening preserving catch
            // (rubash#1563: `( : ${v:=x} )` inside a comsub body keeps 2).
            self.exit_code = 2;
            // rubash#439: expansion error, not a failed command — no ERR trap.
            self.command_expansion_failed.set(true);
            return Err(ExecuteError::ExpansionFailure(2));
        }
        Ok(())
    }

    /// Expand here-document bodies and the here-string word of a simple
    /// command at the GNU do_redirections point (after word expansion,
    /// before the command runs). The expanded text is stored back with the
    /// StdinBody::Preexpanded typed carrier so the stdin paths return it
    /// verbatim instead of expanding — and re-running embedded substitutions — a
    /// second time. Quoted-delimiter bodies and `\x1d` ANSI-C bodies are
    /// left untouched: they take their own verbatim/decode paths.
    /// rubash#2681: whether this command's heredoc / here-string bodies
    /// expand in a forked child context in GNU. redir.c:348
    /// heredoc_expand runs inside do_redirections, and where
    /// do_redirections runs is decided by the command's dispatch:
    /// execute_disk_command forks first and the CHILD applies the
    /// redirects (execute_cmd.c:5522), while
    /// execute_builtin_or_function applies them in the current shell
    /// (execute_cmd.c:5606). A null command follows
    /// execute_null_command's force-fork rule instead. The bodies'
    /// expansion effects (assignments, arithmetic, function calls via
    /// substitutions) therefore persist exactly for builtin / function
    /// targets and are discarded for external ones.
    fn heredoc_bodies_expand_in_fork_context(&self, cmd: &CommandNode) -> bool {
        if let Some(effective) = Self::effective_command_word(&cmd.words) {
            return !self.command_word_runs_in_current_shell(effective);
        }
        Self::null_command_redirects_force_fork(cmd)
    }

    /// rubash#2681: run `f` — a heredoc / here-string body expansion
    /// for a command GNU would fork — against a throwaway clone of the
    /// shell state: the in-process shape of the fork that precedes
    /// do_redirections in execute_disk_command (execute_cmd.c:5522).
    /// The child inherits the full shell state, expands the bodies
    /// there, and its mutations die with it; the boundary is the same
    /// restore_flat_subshell the `( )` regions and command-substitution
    /// children use (execute_cmd.c:1576 execute_in_subshell), so
    /// variables, functions, aliases, traps, cwd, PIPESTATUS and the
    /// process-env projection all revert together — this is a fork
    /// emulation, not a variable snapshot.
    ///
    /// Two things cross the boundary back, because the parent observes
    /// them from the child: the child's substitution/status bookkeeping
    /// is discarded with it (saved and restored here), but expansion
    /// FAILURE is how the parent learns the child's do_redirections
    /// failed — the arithmetic error latches live in ShellState and
    /// would be wiped by the restore, so they are captured before it
    /// and re-applied after it (abort_on_expansion_errors, immediately
    /// after the pre-expansion, reads them). The
    /// parameter_assignment_failure latch lives on the Executor, not in
    /// ShellState, and already survives the swap untouched.
    pub(in crate::executor) fn with_forked_heredoc_expansion<T>(
        &mut self,
        f: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let saved_state = self.shell_state.clone();
        let saved_exit_code = self.exit_code;
        let saved_substitution_status = self.last_command_substitution_status.get();
        let saved_substitution_parse_error = self.last_command_substitution_parse_error.get();
        let saved_substitution_parse_error_backtick =
            self.last_command_substitution_parse_error_backtick.get();
        let result = f(self);
        let arithmetic_error = self.shell_state.arithmetic_expansion_error.get();
        let arithmetic_fatal = self.shell_state.arithmetic_fatal_error.get();
        let arithmetic_nounset = self.shell_state.arithmetic_nounset_error.get();
        // rubash#3581: same crossing for the `bad substitution` latch —
        // GNU's do_redirections runs in the child too, and a parameter
        // error inside a heredoc body (`"${a[*]#${-y}}"`) is an
        // expand_word_error the parent must observe to abandon the
        // command (execute_cmd.c:5522 -> redir.c do_redirections).
        let parameter_bad_substitution = self.shell_state.parameter_bad_substitution.get();
        self.restore_flat_subshell(saved_state);
        self.shell_state
            .arithmetic_expansion_error
            .set(arithmetic_error);
        self.shell_state
            .arithmetic_fatal_error
            .set(arithmetic_fatal);
        self.shell_state
            .arithmetic_nounset_error
            .set(arithmetic_nounset);
        self.shell_state
            .parameter_bad_substitution
            .set(parameter_bad_substitution);
        self.exit_code = saved_exit_code;
        self.last_command_substitution_status
            .set(saved_substitution_status);
        self.last_command_substitution_parse_error
            .set(saved_substitution_parse_error);
        self.last_command_substitution_parse_error_backtick
            .set(saved_substitution_parse_error_backtick);
        result
    }

    /// Returns the exit code a `${ ...; exit N; }` funsub latched while
    /// a fork-context command's bodies expanded inside the fork
    /// boundary, if any — the child died with N during do_redirections
    /// (execute_cmd.c:5522) before the command execed, so N is the
    /// command's status, not a shell abort. `None` when the bodies
    /// expanded in the main shell (or no funsub exited): a main-shell
    /// latch stays on `current_shell_substitution_exit` for the caller
    /// to consume as a shell abort.
    pub(in crate::executor) fn preexpand_command_stdin(
        &mut self,
        cmd: &mut CommandNode,
    ) -> Option<i32> {
        // rubash#2681: for a command GNU forks, the bodies expand in
        // the child — run the whole pre-expansion (every body of the
        // command, in redirect order, so later bodies still see
        // earlier bodies' effects exactly as the child's single
        // do_redirections pass produces them) inside the fork boundary.
        let has_bodies =
            cmd.heredoc.is_some() || !cmd.heredoc_redirects.is_empty() || cmd.here_string.is_some();
        if has_bodies && self.heredoc_bodies_expand_in_fork_context(cmd) {
            // rubash#2763: with_forked_heredoc_expansion restores the
            // exit code and substitution bookkeeping but NOT
            // current_shell_substitution_exit, so a funsub `exit` inside
            // a forked body used to leak the latch into the NEXT
            // command. Take back only what the child latched and
            // restore whatever the parent held (normally nothing — the
            // word-expansion consumer above already took it).
            let saved_latch = self.current_shell_substitution_exit.take();
            self.with_forked_heredoc_expansion(|executor| {
                executor.preexpand_command_stdin_bodies(cmd)
            });
            let forked_latch = self.current_shell_substitution_exit.take();
            self.current_shell_substitution_exit.set(saved_latch);
            return forked_latch;
        }
        self.preexpand_command_stdin_bodies(cmd);
        None
    }

    fn preexpand_command_stdin_bodies(&mut self, cmd: &mut CommandNode) {
        // GNU do_redirections walks the redirect list in document
        // order, expanding each heredoc body as it is reached — an
        // earlier (even overridden) body's expansion effects are
        // visible to the bodies after it. The parser stores an
        // unnumbered `<<EOF` body in BOTH `heredoc` and
        // `heredoc_redirects` (fd == None); it is one redirection, so
        // expand it once, at its redirect-list position, and share the
        // marked result between the two fields — otherwise embedded
        // substitutions like `${ incr; }` would run twice
        // (comsub23.sub `after here-doc: 1`), and expanding the legacy
        // field ahead of the list would invert the bodies' order
        // (rubash#2681: in `cat <<C <<D`, C's `${a:=fromD}` must be
        // visible when D's body expands).
        let shared_raw = cmd.heredoc.clone();
        let mut shared_carrier: Option<crate::parser::StdinBody> = None;
        for redirect in &mut cmd.heredoc_redirects {
            if let Some(body) = redirect.body.take() {
                if redirect.fd.is_none() && shared_raw.as_deref() == Some(body.as_str()) {
                    let carrier = match &shared_carrier {
                        Some(carrier) => carrier.clone(),
                        None if Self::stdin_body_needs_expansion(&body) => {
                            crate::parser::StdinBody::Preexpanded(
                                self.expand_heredoc_body_mut(&body),
                            )
                        }
                        None => crate::parser::StdinBody::NeedsExpansion(body),
                    };
                    redirect.body = Some(carrier.to_string());
                    redirect.body_carrier = Some(carrier.clone());
                    shared_carrier = Some(carrier);
                    continue;
                }
                let carrier = if Self::stdin_body_needs_expansion(&body) {
                    let expanded = if redirect.here_string {
                        self.expand_here_string_mut(&body)
                    } else {
                        self.expand_heredoc_body_mut(&body)
                    };
                    crate::parser::StdinBody::Preexpanded(expanded)
                } else {
                    crate::parser::StdinBody::NeedsExpansion(body)
                };
                redirect.body = Some(carrier.to_string());
                redirect.body_carrier = Some(carrier);
            }
        }
        if let Some(body) = cmd.heredoc.take() {
            let carrier = match shared_carrier {
                Some(carrier) => carrier,
                None if Self::stdin_body_needs_expansion(&body) => {
                    crate::parser::StdinBody::Preexpanded(self.expand_heredoc_body_mut(&body))
                }
                None => crate::parser::StdinBody::NeedsExpansion(body),
            };
            cmd.heredoc = Some(carrier.to_string());
            cmd.heredoc_body = Some(carrier);
        }
        if let Some(word) = cmd.here_string.take() {
            let carrier = crate::parser::StdinBody::Preexpanded(self.expand_here_string_mut(&word));
            cmd.here_string = Some(carrier.to_string());
            cmd.here_string_carrier = Some(carrier);
        }
    }

    fn stdin_body_needs_expansion(body: &str) -> bool {
        !body.starts_with(crate::lexer::QUOTED_HEREDOC_MARKER)
            && !body.starts_with(STORAGE_WORD_PREFIX)
            && !body.starts_with(PREEXPANDED_STDIN_BODY)
    }
}

pub(in crate::executor) fn bash_style_unexpected_token_message(message: &str) -> String {
    if let Some(token) = message
        .strip_prefix("unexpected token `")
        .and_then(|rest| rest.strip_suffix('`'))
    {
        return format!("unexpected token `{token}'");
    }
    message.to_string()
}

pub(in crate::executor) fn parse_error_source_display(source: &str) -> String {
    // GNU parse.y:6867 print_offending_line echoes the physical input line
    // verbatim — leading whitespace included (`  echo )' keeps its indent)
    // — so do not trim here.
    source
        .replace(";then", "; then")
        .replace("then<W", "then <W")
}

pub(super) fn unterminated_extglob(raw: &str) -> bool {
    let chars = raw.chars().collect::<Vec<_>>();
    let mut quote = None;
    let mut index = 0;
    while index < chars.len() {
        let ch = chars[index];
        if let Some(active) = quote {
            if active == '"' {
                if let Some(next) =
                    crate::parser::pathname_pattern::skip_nested_expansion(&chars, index)
                {
                    index = next;
                    continue;
                }
                if ch == '\\' {
                    index += 2;
                    continue;
                }
            }
            if ch == active {
                quote = None;
            }
            index += 1;
            continue;
        }
        if let Some(next) = crate::parser::pathname_pattern::skip_nested_expansion(&chars, index) {
            index = next;
            continue;
        }
        if ch == '\\' {
            index += 2;
            continue;
        }
        if ch == '$' && chars.get(index + 1) == Some(&'\'') {
            index += 2;
            while index < chars.len() {
                if chars[index] == '\\' {
                    index += 2;
                    continue;
                }
                if chars[index] == '\'' {
                    index += 1;
                    break;
                }
                index += 1;
            }
            continue;
        }
        if ch == '\'' || ch == '"' {
            quote = Some(ch);
            index += 1;
            continue;
        }
        if matches!(ch, '@' | '*' | '+' | '?' | '!') && chars.get(index + 1) == Some(&'(') {
            match crate::lexer::skip_extglob_group_chars(&chars, index + 1) {
                Some(end) => {
                    index = end;
                    continue;
                }
                None => return true,
            }
        }
        index += 1;
    }
    false
}

#[cfg(test)]
mod per_command_cache_equiv_tests {
    use super::*;

    #[test]
    fn comsub_prefilter_matches_full_scan_on_all_shapes() {
        let samples = [
            "",
            "plain",
            "$a",
            "\"$i\"",
            "$1",
            "$?",
            "$$",
            "$#",
            "a=$b",
            "${a#alpha}",
            "${unclosed",
            "$(echo hi)",
            "$(unclosed",
            "$'abc'",
            "$'unclosed",
            "`echo hi`",
            "`unclosed",
            "\\$(escaped",
        ];
        for raw in samples {
            let legacy = (raw.contains('$') || raw.contains('`'))
                && crate::lexer::has_unclosed_command_substitution(raw)
                && !crate::lexer::command_substitutions_balanced(raw);
            let fast = raw_may_have_unclosed_comsub(raw)
                && crate::lexer::has_unclosed_command_substitution(raw)
                && !crate::lexer::command_substitutions_balanced(raw);
            assert_eq!(fast, legacy, "mismatch for raw={raw:?}");
        }
    }

    #[test]
    fn cached_command_text_matches_uncached_and_resets_on_clone() {
        let tokens = crate::lexer::tokenize("echo hello world");
        let ast = crate::parser::parse(&tokens);
        let cmd = &ast.commands[0];
        let uncached = super::public_accessors::render_current_command_uncached(cmd);
        let cached_first = cmd
            .cached_command_text
            .get_or_init(|| super::public_accessors::render_current_command_uncached(cmd));
        assert_eq!(cached_first, uncached);

        let mut cloned = cmd.clone();
        cloned.words.push("extra".to_string());
        let cloned_uncached = super::public_accessors::render_current_command_uncached(&cloned);
        let cloned_cached = cloned
            .cached_command_text
            .get_or_init(|| super::public_accessors::render_current_command_uncached(&cloned));
        assert_eq!(cloned_cached, cloned_uncached);
        assert_ne!(cloned_cached, cached_first);
    }
}

#[cfg(test)]
mod bare_test_fastpath_tests {
    use super::*;
    use crate::lexer::tokenize;
    use crate::parser::parse;

    #[test]
    fn extended_bare_test_shapes_hit_fastpath_and_match_slow_path() {
        let cases = [
            r#"[ "$s" = "abc" ]"#,
            r#"[ "$s" = 'abc' ]"#,
            r#"[ "${s}" = "abc" ]"#,
            r#"[ ${s} = 'abc' ]"#,
            r#"[ "$s" != "def" ]"#,
            r#"[ ! "$s" = "def" ]"#,
            r#"[ ! "$s" = "abc" ]"#,
            r#"[ "$i" -lt "500" ]"#,
            r#"[ "${i}" -eq 42 ]"#,
            r#"[ "$a" = "x" -a "$b" = "y" ]"#,
            r#"[ "$a" = "x" -a "$b" = "z" ]"#,
            r#"[ "$a" = "z" -o "$b" = "y" ]"#,
            r#"[ -n "$s" -a -z "$empty" ]"#,
            r#"[ "(" "$s" = "abc" ")" ]"#,
            r#"test "$s" = "abc""#,
            r#"test ! "$s" = "def""#,
            r#"test "$a" = "x" -a "$b" = "y""#,
            r#"[ "$a" = "x" -a ! -z "$b" ]"#,
        ];

        for sc in cases {
            let tokens = tokenize(sc);
            let ast = parse(&tokens);
            let cmd = &ast.commands[0];

            let mut fast = Executor::new();
            let mut slow = Executor::new();
            for ex in [&mut fast, &mut slow] {
                ex.shell_state
                    .env_vars
                    .insert("s".to_string(), "abc".to_string());
                ex.shell_state
                    .env_vars
                    .insert("i".to_string(), "42".to_string());
                ex.shell_state
                    .env_vars
                    .insert("a".to_string(), "x".to_string());
                ex.shell_state
                    .env_vars
                    .insert("b".to_string(), "y".to_string());
                ex.shell_state
                    .env_vars
                    .insert("empty".to_string(), String::new());
            }

            // Force slow path via `set -k` so execute_bare_hot_test_command declines.
            slow.shell_state
                .env_vars
                .insert("__RUBASH_SETOPT_keyword".to_string(), "1".to_string());

            assert!(
                fast.execute_bare_hot_test_command(cmd).is_some(),
                "expected fast path hit for `{sc}`"
            );
            assert!(
                slow.execute_bare_hot_test_command(cmd).is_none(),
                "expected slow path for `{sc}`"
            );
            slow.execute_command(cmd).unwrap();

            assert_eq!(
                fast.last_exit_code(),
                slow.last_exit_code(),
                "exit code mismatch for `{sc}`"
            );
            assert_eq!(
                fast.shell_state.env_vars.get("_"),
                slow.shell_state.env_vars.get("_"),
                "$_ mismatch for `{sc}`"
            );
        }
    }

    #[test]
    fn bare_test_declines_ambiguous_or_error_shapes() {
        let mut exec = Executor::new();
        exec.shell_state
            .env_vars
            .insert("s".to_string(), "a b".to_string());
        exec.shell_state
            .env_vars
            .insert("badint".to_string(), "xyz".to_string());
        for sc in [
            r#"[ $s = "a b" ]"#,
            r#"[ "$badint" -eq 0 ]"#,
            r#"[ "$a" = "x" -a "$b" = "y" -o "$c" = "z" ]"#,
        ] {
            let tokens = tokenize(sc);
            let ast = parse(&tokens);
            let cmd = &ast.commands[0];
            assert!(
                exec.execute_bare_hot_test_command(cmd).is_none(),
                "expected slow path fallback for `{sc}`"
            );
        }
    }
}

/// A command word whose every byte is one no expansion stage reacts to:
/// ASCII alphanumerics and `_ - . / : + ,` only. Tilde, quotes, escapes,
/// braces, glob/extglob characters, `=`, blanks, every control byte (the
/// executor's in-band carriers) and all non-ASCII are excluded. An empty
/// word is not inert (it may be a quoted-empty carrier).
pub(in crate::executor) fn is_expansion_inert_literal_word(word: &str) -> bool {
    !word.is_empty()
        && word.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'/' | b':' | b'+' | b',')
        })
}

#[cfg(test)]
mod expansion_inert_literal_word_tests {
    use super::is_expansion_inert_literal_word as inert;

    #[test]
    fn plain_command_words_are_inert() {
        for word in [
            ":",
            "echo",
            "read",
            "printf",
            "/bin/true",
            "./run.sh",
            "a-b_c.d",
            "x+y,z",
        ] {
            assert!(inert(word), "{word:?}");
        }
    }

    #[test]
    fn words_any_expansion_stage_touches_are_not_inert() {
        for word in [
            "",
            "~",
            "~/bin",
            "a*",
            "a?",
            "[",
            "[[",
            "{a,b}",
            "a{",
            "$x",
            "`x`",
            "'q'",
            "\"q\"",
            "a\\b",
            "@(a)",
            "!(a)",
            "a=b",
            "a b",
            crate::executor::markers::CTLESC_STR,
            "é",
            "a\tb",
        ] {
            assert!(!inert(word), "{word:?}");
        }
    }
}
