use super::*;

impl Executor {
    pub(in crate::executor) fn parameter_heredoc_expansion_error(
        &self,
        cmd: &CommandNode,
    ) -> Option<(String, String, i32)> {
        // A definition's redirections are expanded at each call, not here
        // (GNU execute_cmd.c execute_intern_function).
        if cmd.function_command.is_some() {
            return None;
        }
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
}

mod main_shell_and_abort;
mod stdin_and_helpers;
pub(super) use stdin_and_helpers::unterminated_extglob;
pub(in crate::executor) use stdin_and_helpers::{
    bash_style_unexpected_token_message, is_expansion_inert_literal_word,
    parse_error_source_display,
};
