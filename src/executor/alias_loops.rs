use super::*;

#[path = "alias_loops_for.rs"]
mod alias_loops_for;

use alias_loops_for::command_is_control_word;

impl Executor {
    pub(in crate::executor) fn execute_simple_loop(
        &mut self,
        commands: &[CommandNode],
        index: usize,
    ) -> Result<Option<usize>, ExecuteError> {
        let Some(command) = commands.get(index) else {
            return Ok(None);
        };
        let Some(first_word) = command.words.first().map(String::as_str) else {
            return Ok(None);
        };
        let loop_words = if matches!(first_word, "while" | "until") {
            command.words.clone()
        } else if self.alias_expansion_enabled() && !self.shell_state.aliases.is_empty() {
            self.expand_aliases(&command.words)
        } else {
            return Ok(None);
        };
        let Some(keyword) = loop_words.first().map(String::as_str) else {
            return Ok(None);
        };
        let until = match keyword {
            "while" => false,
            "until" => true,
            _ => return Ok(None),
        };
        if loop_words.len() < 2 {
            return Ok(None);
        }

        let Some(do_index) = commands[index + 1..]
            .iter()
            .position(|command| command_is_control_word(command, "do"))
            .map(|offset| index + 1 + offset)
        else {
            return Ok(None);
        };
        let Some(do_command) = commands.get(do_index) else {
            return Ok(None);
        };
        let initial_depth = self.embedded_do_loop_depth(do_command);
        let Some(done_index) =
            self.find_matching_done_command(commands, do_index + 1, initial_depth)
        else {
            return Ok(None);
        };

        let mut condition = command.clone();
        condition.words = loop_words[1..].to_vec();
        condition.pipe = None;
        normalize_leading_assignment_words(&mut condition);

        let mut condition_commands = vec![condition];
        condition_commands.extend(commands[index + 1..do_index].iter().cloned());

        let mut body_commands = Vec::new();
        if do_command.words.len() > 1 {
            let mut body_command = do_command.clone();
            body_command.words = body_command.words[1..].to_vec();
            body_commands.push(body_command);
        }
        body_commands.extend(commands[do_index + 1..done_index].iter().cloned());
        let Some(done_command) = commands.get(done_index) else {
            return Ok(None);
        };
        // rubash#3454: `time while/until ... done > $nope` reparses the
        // loop as a word sequence whose redirects live on `done` — GNU
        // still aborts the script on an unbound target (the diagnostic
        // precedes the timing report), so run the nounset scan before
        // any expansion side effect and unwind as ExitCode(1).
        if self.redirect_list_nounset_fatal(done_command)? {
            return Err(ExecuteError::ExitCode(1));
        }
        let mut body = Ast {
            commands: body_commands,
        };
        self.apply_command_output_redirects(done_command, &mut body)?;
        let mut saved_fd_inputs = Vec::new();
        for redirect in &done_command.heredoc_redirects {
            let (Some(fd), Some(body)) = (redirect.fd, redirect.body.clone()) else {
                continue;
            };
            let body = if let Some(carrier) = &redirect.body_carrier {
                if let crate::parser::StdinBody::Preexpanded(text) = carrier {
                    text.clone()
                } else {
                    // NeedsExpansion case: fall through to legacy checks
                    if let Some(pre) = preexpanded_stdin_body(&body) {
                        pre.to_string()
                    } else {
                        strip_unterminated_heredoc_marker(strip_quoted_heredoc_marker(&body))
                            .to_string()
                    }
                }
            } else if let Some(pre) = preexpanded_stdin_body(&body) {
                pre.to_string()
            } else {
                strip_unterminated_heredoc_marker(strip_quoted_heredoc_marker(&body)).to_string()
            };
            // rubash#3725: the saved entry duplicates the displaced
            // descriptor (FdTable::saved_entry, introduced for
            // rubash#3706/#3723) — a plain clone shares the descriptor
            // the heredoc bind's open_input retires, so the restore
            // would replay a dead entry. A dup failure unwinds the
            // heredocs this loop already bound (GNU
            // undo_partial_redirects, execute_cmd.c:855) before the
            // error propagates — the caller never sees a half-bound
            // list.
            let saved = match self.fd_table.saved_entry(fd) {
                Ok(saved) => saved,
                Err(error) => {
                    self.restore_loop_heredoc_fd_inputs(std::mem::take(&mut saved_fd_inputs));
                    return Err(ExecuteError::IoError(error));
                }
            };
            saved_fd_inputs.push((fd, saved));
            self.fd_table
                .open_input(fd, FdReadEndpoint::text(&body), true);
        }

        let mut ran_body = false;
        let mut last_body_status = 0;
        // rubash#1358: a break consumed by THIS loop ends it with the
        // break builtin's own status; the tail normalization below must
        // not clobber it with last_body_status (mirrors execute_loop_
        // command's ended_by_break in compound_exec.rs).
        let mut ended_by_break = false;
        let loop_result = self.with_command_input_redirects(done_command, |executor| loop {
            // execute_ast_inner takes the borrowed slice: the condition list
            // is re-walked once per iteration, and cloning the whole
            // CommandNode vector here was a per-iteration deep copy GNU never
            // pays (execute_while_or_until reuses the parsed command node).
            // GNU execute_cmd.c:3801: loop_level covers the test too, so
            // `break`/`continue` in the loop condition are in-loop. A Break /
            // Continue surfacing from the condition is consumed here exactly
            // like one from the body (execute_cmd.c:3840-3851).
            executor.shell_state.loop_depth += 1;
            let condition_result = executor.with_errexit_suppressed(|executor| {
                executor.execute_ast_inner(&condition_commands)
            });
            executor.shell_state.loop_depth -= 1;
            match condition_result {
                Ok(()) => {}
                Err(ExecuteError::Break(level)) if level <= 1 => {
                    executor.exit_code = executor.take_break_failure_status().unwrap_or(0);
                    ended_by_break = true;
                    break Ok(());
                }
                Err(ExecuteError::Break(level)) => break Err(ExecuteError::Break(level - 1)),
                Err(ExecuteError::Continue(level)) if level <= 1 => {
                    executor.exit_code = 0;
                    continue;
                }
                Err(ExecuteError::Continue(level)) => {
                    break Err(ExecuteError::Continue(level - 1));
                }
                Err(error) => break Err(error),
            }
            let condition_matched = executor.exit_code == 0;
            if condition_matched == until {
                // rubash#2838: GNU execute_cmd.c:3819-3831 — a stop in
                // the test set `breaking`; the test-side exit consumes
                // one level (alias-reparse twin of execute_loop_command).
                executor.consume_stopped_loop_breaking();
                break Ok(());
            }

            ran_body = true;
            executor.shell_state.loop_depth += 1;
            let result = executor.execute_ast(&body);
            executor.shell_state.loop_depth -= 1;
            // GNU execute_cmd.c:3838 REAP() (execute_while_or_until).
            executor.reap_dead_jobs_after_loop_body();
            match result {
                Ok(()) => {
                    last_body_status = executor.exit_code;
                }
                Err(ExecuteError::Break(level)) if level <= 1 => {
                    executor.exit_code = executor.take_break_failure_status().unwrap_or(0);
                    ended_by_break = true;
                    break Ok(());
                }
                Err(ExecuteError::Break(level)) => break Err(ExecuteError::Break(level - 1)),
                Err(ExecuteError::Continue(level)) if level <= 1 => {
                    executor.exit_code = 0;
                    continue;
                }
                Err(ExecuteError::Continue(level)) => {
                    break Err(ExecuteError::Continue(level - 1));
                }
                Err(error) => break Err(error),
            }
            // rubash#2838: GNU execute_cmd.c:3840-3843 — a SIGTSTP stop
            // in the body set `breaking`; consume one level and abandon
            // the loop (alias-reparse twin of execute_loop_command).
            if executor.consume_stopped_loop_breaking() {
                break Ok(());
            }
        });

        self.restore_loop_heredoc_fd_inputs(saved_fd_inputs);
        loop_result?;

        if !ran_body {
            self.exit_code = 0;
        } else if !ended_by_break {
            // GNU execute_cmd.c execute_while_or_until returns
            // body_status unconditionally — the loop's status is the
            // last body command's, not the final condition test's
            // (rubash#1358). The old `exit_code != 0` gate kept the
            // condition's 0 for `until` (which exits on a TRUE test),
            // dropping a failing pipeline's status; `while` exits on a
            // false test, so it accidentally agreed.
            self.exit_code = last_body_status;
        }
        Ok(Some(done_index + 1))
    }

    /// rubash#3725: replay a loop-heredoc save list — the post-loop
    /// restore and the dup-failure unwind in execute_simple_loop
    /// share it, so a failed snapshot never leaves a half-bound
    /// heredoc list behind.
    fn restore_loop_heredoc_fd_inputs(
        &mut self,
        saved: Vec<(u32, Option<crate::executor::fd_table::FdEntry>)>,
    ) {
        for (fd, old_entry) in saved {
            match old_entry {
                Some(entry) => {
                    self.fd_table.entries.insert(fd, entry);
                }
                None => {
                    self.fd_table.entries.remove(&fd);
                }
            }
        }
    }
}
