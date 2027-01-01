use super::*;

impl Executor {
    /// An inner definition substitution can keep writing to the call's
    /// output after the function returns. A snapshot at return would
    /// truncate that stream and also replace the definition child's $!.
    /// Hand the call binder live writers in place of its preopened files.
    pub(in crate::executor) fn start_function_redirect_consumers(
        &mut self,
        cmd: &CommandNode,
        files: &mut ProcessSubstitutionFiles,
    ) -> Result<(), ExecuteError> {
        let mut writers = std::collections::HashMap::new();
        for (position, redirect) in cmd.redirects.iter().enumerate() {
            let Some(index) = files.outputs.iter().position(|output| {
                shell_display_path(&output.path.to_string_lossy()) == redirect.target
            }) else {
                continue;
            };
            let mut output = files.outputs.remove(index);
            // The temp path is still due for cleanup, but there is no
            // deferred consumer left for finish_process_substitutions.
            files.inputs.push(output.path.clone());
            for (_, fd) in &mut output.spawn_plan.fds {
                if let ProcsubSpawnFd::CarrierWrite(path) = fd {
                    if let Some(writer) = writers.get(path).cloned() {
                        *fd = ProcsubSpawnFd::File {
                            read: None,
                            write: Some(writer),
                        };
                    }
                }
            }
            let writer = self.spawn_live_output_process_substitution(
                &output.source,
                output.line,
                &output.spawn_plan,
            )?;
            let file = crate::executor::fd_table::FileFd::from_file(writer, output.path.clone());
            writers.insert(output.path, file.clone());
            self.store_pending_preopened(position, &redirect.target, file);
        }
        Ok(())
    }

    pub(in crate::executor) fn finish_process_substitutions(
        &mut self,
        files: ProcessSubstitutionFiles,
    ) -> Result<(), ExecuteError> {
        // rubash#2234: pre-scan for live links — a later consumer whose
        // fd disposition is CarrierWrite naming an earlier output's
        // carrier in this same batch feeds that consumer live through a
        // pipe (see ProcsubLiveStdio). Pipes are created up front: the
        // outputs list is in materialization order, not redirect order,
        // so a writer may precede its reader in this loop, and the pipe
        // buffers its bytes until the reader spawns. A pipe that fails
        // to be created simply leaves that pair on the file-append
        // delivery — the pre-fix behavior, not an error.
        // rubash#3491: the scan covers EVERY fd in the spawn plan, not
        // just 1/2 — a numbered-fd chain (`3> >(wc) > >(wc >&3)`)
        // races exactly the way the fd-1/2 chain did before #2234
        // (the reader's input is snapshotted before the writer
        // appends), and the live link is the same cure.
        let mut live_pipes: std::collections::HashMap<std::path::PathBuf, ProcsubLivePipe> =
            std::collections::HashMap::new();
        {
            let carriers: std::collections::HashSet<&std::path::PathBuf> =
                files.outputs.iter().map(|output| &output.path).collect();
            for output in &files.outputs {
                for (_, disposition) in &output.spawn_plan.fds {
                    if let ProcsubSpawnFd::CarrierWrite(carrier) = disposition {
                        if *carrier != output.path
                            && carriers.contains(carrier)
                            && !live_pipes.contains_key(carrier)
                        {
                            if let Ok((read, write)) = crate::fd::create_capture_pipe() {
                                live_pipes.insert(
                                    carrier.clone(),
                                    ProcsubLivePipe {
                                        read: Some(crate::fd::handle_to_file(read)),
                                        write: crate::fd::handle_to_file(write),
                                    },
                                );
                            }
                        }
                    }
                }
            }
        }
        let mut error = None;
        for (index, output) in files.outputs.iter().enumerate() {
            if error.is_none() {
                let children_before = self.child_pids();
                let mut live = ProcsubLiveStdio::default();
                if let Some(pipe) = live_pipes.get_mut(&output.path) {
                    if let Some(read) = pipe.read.take() {
                        if let Ok(sink) = pipe.write.try_clone() {
                            live.stdin = Some((read, sink));
                        } else {
                            // The snapshot feed has nowhere to go; fall
                            // back to the snapshot-fed stdin pipe below
                            // by handing the read end back.
                            pipe.read = Some(read);
                        }
                    }
                }
                for (fd, slot) in [(1u32, &mut live.stdout), (2u32, &mut live.stderr)] {
                    if let Some(ProcsubSpawnFd::CarrierWrite(carrier)) = output.spawn_plan.get(fd) {
                        if let Some(pipe) = live_pipes.get(carrier) {
                            if let Ok(write) = pipe.write.try_clone() {
                                *slot = Some(write);
                            }
                        }
                    }
                }
                // rubash#3491: the same live link for numbered fds —
                // the write end rides the `__RUBASH_FD_*` env channel
                // at spawn (see the `CarrierWrite` arm in
                // `spawn_output_process_substitution_child`).
                for (fd, disposition) in &output.spawn_plan.fds {
                    if *fd < 3 {
                        continue;
                    }
                    if let ProcsubSpawnFd::CarrierWrite(carrier) = disposition {
                        if let Some(pipe) = live_pipes.get(carrier) {
                            if let Ok(write) = pipe.write.try_clone() {
                                live.fd_writes.push((*fd, write));
                            }
                        }
                    }
                }
                if let Err(output_error) = self.execute_output_process_substitution(output, live) {
                    error = Some(output_error);
                }
                if files
                    .forked_after_outputs
                    .is_some_and(|words| index >= words)
                {
                    self.mark_children_of_fork(&children_before);
                }
            }
        }
        // Parent copies of the live write ends close here: a linked
        // reader sees EOF once its snapshot feed drains and every
        // writer child exits (or redirects its linked fd away).
        drop(live_pipes);
        self.cleanup_process_substitution_files(files);
        // rubash#1691: ad-hoc carriers written while this command's
        // redirects and fd endpoints were served (see
        // ShellState::procsub_adhoc_carriers) die at the same finish —
        // their consumers (a spawned child, an in-shell read) are done
        // by now. The opened File handles stay valid on unix even
        // after the unlink.
        let adhoc = std::mem::take(&mut *self.shell_state.procsub_adhoc_carriers.borrow_mut());
        for path in adhoc {
            // rubash#4598: the registry entry dies with its carrier.
            self.forget_procsub_stream(&path);
            let _ = fs::remove_file(path);
        }
        if let Some(error) = error {
            return Err(error);
        }
        Ok(())
    }

    /// rubash#545 (cell 3): run the `>(...)` bodies queued by `[[ ]]`
    /// operand realization — each reads its temp carrier as stdin, the way
    /// the simple-command finish path executes output process
    /// substitutions.
    pub(in crate::executor) fn finish_conditional_output_procsubs(
        &mut self,
    ) -> Result<(), ExecuteError> {
        for (path, source, line) in std::mem::take(&mut self.conditional_output_procsubs) {
            self.execute_output_process_substitution(
                &OutputProcessSubstitution {
                    path,
                    source,
                    line,
                    spawn_plan: ProcsubSpawnPlan::default(),
                },
                ProcsubLiveStdio::default(),
            )?;
        }
        Ok(())
    }

    /// Register one materialized assignment-RHS output process
    /// substitution for its finish (rubash#1523: the queue is in
    /// materialization order; re-registering a word form replaces
    /// its body instead of queueing a second run).
    pub(super) fn insert_assignment_output_process_substitution(
        &mut self,
        word_form: String,
        source: String,
    ) {
        if let Some(entry) = self
            .assignment_output_process_substitutions
            .iter_mut()
            .find(|(key, _)| *key == word_form)
        {
            entry.1 = source;
        } else {
            self.assignment_output_process_substitutions
                .push((word_form, source));
        }
    }

    pub(in crate::executor) fn finish_assignment_output_process_substitutions_for_command(
        &mut self,
        cmd: &CommandNode,
    ) -> Result<(), ExecuteError> {
        // rubash#1691: assignment-RHS INPUT procsub carriers die with
        // this command — GNU's substitution fd is closed when the
        // command finishes, so the stored /dev/fd/N word is dead from
        // the next command on (verified oracle); the payload bytes
        // stay readable through the in-memory stream registry for
        // in-shell consumers. This drain must run even when the
        // output queue below is empty (the common input-only case).
        if !self.assignment_input_process_substitution_files.is_empty() {
            let carriers = std::mem::take(&mut self.assignment_input_process_substitution_files);
            self.cleanup_process_substitution_files(ProcessSubstitutionFiles {
                inputs: carriers,
                ..Default::default()
            });
        }
        if self.assignment_output_process_substitutions.is_empty() {
            return Ok(());
        }

        // rubash#1523: the bodies are child processes in GNU
        // (subst.c process_substitute forks them at
        // materialization) — what they write is observable, their
        // statuses are not: running one must not move this
        // command's exit status (the drain previously overwrote
        // the enclosing command's $? with the body's).
        let saved_exit_code = self.exit_code;
        let targets = [
            cmd.redirect_out.as_deref(),
            cmd.append.as_deref(),
            cmd.redirect_err.as_deref(),
            cmd.redirect_err_append.as_deref(),
        ]
        .into_iter()
        .flatten()
        .filter_map(|redirect| {
            let target = self.expand_redirect_target(redirect);
            self.assignment_output_process_substitutions
                .iter()
                .any(|(key, _)| key == &target)
                .then_some(target)
        })
        .collect::<Vec<_>>();

        for target in targets {
            self.finish_assignment_output_process_substitution_target(&target)?;
        }

        let remaining_targets = self
            .assignment_output_process_substitutions
            .iter()
            .map(|(key, _)| key.clone())
            .collect::<Vec<_>>();
        for target in remaining_targets {
            self.finish_assignment_output_process_substitution_target(&target)?;
        }

        self.exit_code = saved_exit_code;
        Ok(())
    }

    fn finish_assignment_output_process_substitution_target(
        &mut self,
        target: &str,
    ) -> Result<(), ExecuteError> {
        let Some(position) = self
            .assignment_output_process_substitutions
            .iter()
            .position(|(key, _)| key == target)
        else {
            return Ok(());
        };
        let (_, source) = self
            .assignment_output_process_substitutions
            .remove(position);
        // rubash#355: the recorded key is the `/dev/fd/N` word form; the
        // bytes live in the fd's ProcessSubstitution write carrier (its
        // temp path), not at the word itself.
        let word_fd = target
            .strip_prefix("/dev/fd/")
            .and_then(|fd| fd.parse::<u32>().ok());
        let path = if let Some(fd) = word_fd {
            match self.fd_table.output_endpoint(fd) {
                Some(FdWriteEndpoint::ProcessSubstitution { path, .. }) => path,
                _ => return Ok(()),
            }
        } else {
            shell_path_to_windows(target, &self.shell_state.env_vars)
        };
        let input = fs::read_to_string(&path).unwrap_or_default();
        // rubash#1523: a failing body — including one that runs
        // `exit` — is the child process's business, not this
        // command's error; propagating it aborted the enclosing
        // script with the body's status. Diagnostics the body
        // itself prints still go out on its own stderr.
        let _ = self.execute_persistent_output_process_substitution(&source, input, None);
        // rubash#4598: the registry entry dies with its carrier.
        self.forget_procsub_stream(&path);
        let _ = fs::remove_file(path);
        // rubash#1871: the fd dies with the assignment command, exactly
        // like the input side's command-scoped close (#545 cell 2/3,
        // #1691): GNU closes a command's process-substitution fds when
        // the command finishes, so the stored `/dev/fd/N` word dangles
        // from the next command on and an open by that name fails
        // ENOENT. Leaving the fd-table entry behind let a later
        // `printf ... > "$p"` resolve in-shell to the dead carrier and
        // silently swallow the write (the carrier file recreated by
        // the flush open, the consumer never re-run).
        if let Some(fd) = word_fd {
            self.fd_table.entries.remove(&fd);
        }
        Ok(())
    }

    pub(in crate::executor) fn cleanup_process_substitution_files(
        &self,
        files: ProcessSubstitutionFiles,
    ) {
        for path in files.inputs {
            // rubash#4598: the registry entry dies with its carrier.
            self.forget_procsub_stream(&path);
            let _ = fs::remove_file(path);
        }
        for output in files.outputs {
            self.forget_procsub_stream(&output.path);
            let _ = fs::remove_file(output.path);
        }
    }

    fn execute_output_process_substitution(
        &mut self,
        output: &OutputProcessSubstitution,
        live: ProcsubLiveStdio,
    ) -> Result<(), ExecuteError> {
        let input = fs::read(&output.path).unwrap_or_default();
        // GNU subst.c:6362 process_substitute runs the `>(...)` consumer as a
        // FORKED async child (FORK_ASYNC|FORK_PROCSUB): it reads the
        // substitution pipe as its fd 0 concurrently with the commands that
        // follow, and the parent never blocks on it — the child is reaped
        // only by `wait`/SIGCHLD (jobs.c procsub_add). Rubash's carrier is a
        // temp file rather than a live pipe, so the body runs as a detached
        // `rubash -c` child fed by an OS pipe carrying the captured bytes: a
        // slow or looping consumer (`sleep`, `while read`) can no longer
        // stall the parent's next command (rubash#1220), and the child's own
        // `exit`/traps/variables stay child-local by construction (subst.c
        // 6421 restore_original_signals, :6628 exit).
        self.spawn_output_process_substitution_child(
            &output.source,
            spawn_child::ConsumerInput::Snapshot(input),
            output.line,
            &output.spawn_plan,
            live,
        )
    }
}

mod spawn_child;
