use super::*;

impl Executor {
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
        for output in &files.outputs {
            if error.is_none() {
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
                outputs: Vec::new(),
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
            input,
            output.line,
            &output.spawn_plan,
            live,
        )
    }

    /// Spawn the `>(body)` consumer detached, the stand-in for GNU's
    /// process_substitute fork. `input` is the bytes the owning command
    /// wrote into the temp carrier; they stream to the child's fd 0 over an
    /// OS pipe from a writer thread, so a slow reader paces the writer
    /// exactly like GNU's pipe. Registration matches `cmd &` minus the job
    /// listing (GNU parks procsub children on a separate list — jobs.c
    /// procsub_add keeps them off `jobs`): the handle lands in
    /// `background_children` so `wait $!` and a bare `wait` reap it, and $!
    /// names the real child pid (subst.c:6478 procsub_add -> last_procsub_pid
    /// -> last_made_pid via execute_cmd.c).
    fn spawn_output_process_substitution_child(
        &mut self,
        body: &str,
        input: Vec<u8>,
        line: Option<usize>,
        spawn_plan: &ProcsubSpawnPlan,
        live: ProcsubLiveStdio,
    ) -> Result<(), ExecuteError> {
        let exe = test_rubash_binary_from_env()
            .or_else(test_rubash_binary_from_current_exe)
            .or_else(|| std::env::current_exe().ok())
            .unwrap_or_else(|| "rubash".into());
        // The forked child keeps the parent's functions
        // (background_function_prelude serializes them ahead of the body),
        // so `>(myfunc)` resolves the same definition GNU's fork would see.
        let prelude = self.fork_prelude();
        let mut source = prelude.source;
        // The body's first line sits this many lines into the `-c`
        // source; the line-offset seed below compensates for it.
        let prelude_newlines = source.matches('\n').count();
        source.push_str(body);
        // rubash#3300: mint the respawn proof FIRST, before any
        // carrier dup is created (the spawn-fds loop below takes the
        // lowest free fds; the mint's F_DUPFD_CLOEXEC >= 100 can never
        // collide with them). A mint failure is fail-open (None):
        // the spawn proceeds without proof keys, i.e. today's
        // behavior.
        #[cfg(unix)]
        let respawn_proof =
            crate::fd::mint_respawn_proof(&crate::signals::new_background_wrapper_nonce());
        // Same environment transport as the `cmd &` respawn
        // (compound_exec.rs execute_background_ast_command): the session's
        // environment view (rubash#4205) merged with the shell's env_vars,
        // `__RUBASH_*` keys crossing only
        // through the spawn-inherited whitelist, and the parent's caught
        // traps cancelled for the child (subst.c:6421).
        // rubash#2259: the process-env base crosses through the same
        // spawn-inherited adjudication as the env_vars loop below (the
        // contract the comment above already states) — pre-fix it
        // ingested the raw environ, so internal `__RUBASH_*` state
        // planted there by a foreign parent rode into the child
        // unadjudicated. Explicit stamps inserted after this merge are
        // unaffected.
        let mut env_map: std::collections::BTreeMap<String, String> = self
            .session_env_pairs()
            .into_iter()
            .filter(|(key, _)| !key.starts_with("__RUBASH_") || rubash_spawn_inherited_state(key))
            .collect();
        // rubash#2486: the snapshot, not the write-behind live table, so
        // the attribute markers (`__RUBASH_*_VARS`) ride to the respawned
        // child (same reason as the `cmd &` site in compound_exec.rs).
        for (key, value) in self.env_vars_snapshot() {
            if !key.starts_with("__RUBASH_") || rubash_spawn_inherited_state(&key) {
                env_map.insert(key, value);
            }
        }
        env_map.retain(|key, _| {
            !(key.starts_with("__RUBASH_TRAP") && key != crate::builtins::trap::TRAP_ORIG_IGNORES)
        });
        env_map.insert("__RUBASH_SHELL_PID".to_string(), self.shell_pid.to_string());
        // rubash#2136: the provenance stamp the child's init validates
        // against its actual parent (init.rs).
        env_map.insert(
            super::RESPAWN_SPAWNER_PID_KEY.to_string(),
            super::spawner_stamp_value(),
        );
        // rubash#3300: the per-spawn proof pair (fd number + nonce).
        // Per-spawn, never forwarded — NOT in FORK_TRANSPORT_KEYS /
        // rubash_spawn_inherited_state.
        #[cfg(unix)]
        if let Some((proof_fd, proof_nonce)) = &respawn_proof {
            env_map.insert(
                super::RESPAWN_PROOF_FD_KEY.to_string(),
                proof_fd.to_string(),
            );
            env_map.insert(super::RESPAWN_PROOF_KEY.to_string(), proof_nonce.clone());
        }
        // rubash#2032: process_substitute's consumer is a forked child
        // (subst.c:6362), so it inherits the parent's positional
        // parameters (POSITIONAL_PARAMS_TRANSPORT).
        env_map.insert(
            super::compound_exec::POSITIONAL_PARAMS_TRANSPORT.to_string(),
            self.positional_params_transport_value(),
        );
        // rubash#2058: the fork-context stamp (call-stack views,
        // PIPESTATUS cell, ARGV bottom state) — same fork, same
        // transport set (see fork_context_transport_entries).
        if !prelude.block.is_empty() {
            env_map.insert(
                crate::executor::fork_functions::FORK_FN_BLOCK_TRANSPORT.to_string(),
                prelude.block,
            );
        }
        for (key, value) in self.fork_context_transport_entries(&prelude.textual) {
            env_map.insert(key, value);
        }
        // rubash#2456: the output form is the same process_substitute
        // fork as the input form (subst.c:6412-6445) — login_shell
        // crosses untouched, so stamp the parent's effective login
        // state exactly as spawn_input_process_substitution_child
        // does (see trap_exec.rs).
        if self.invocation_login() && !self.shell_state.subshell_login_cleared.get() {
            env_map.insert(
                super::compound_exec::FORK_LOGIN_SHELL_TRANSPORT.to_string(),
                "1".to_string(),
            );
        }
        // subst.c:6609 subshell_level++ — the procsub child runs one level
        // deeper than the parent for $BASH_SUBSHELL/$BASHPID.
        env_map.insert(
            "__RUBASH_SUBSHELL_DEPTH".to_string(),
            (self.shell_state.subshell_depth.get() + 1).to_string(),
        );
        env_map.insert(
            "__RUBASH_BG_BASHPID_BASE".to_string(),
            (self.shell_state.subshell_depth.get() + 1).to_string(),
        );
        // Script identity for the body's `script: line N:` diagnostics —
        // the same markers the `&` respawn forwards.
        if let Some(script_name) = self.shell_state.env_vars.get("__RUBASH_SCRIPT_NAME") {
            env_map.insert("__RUBASH_SCRIPT_NAME".to_string(), script_name.clone());
            // rubash#2586: forward the top-level name with the script
            // identity, as the async respawn does (compound_exec.rs).
            if let Some(top_level_name) = self.shell_state.env_vars.get("__RUBASH_TOP_LEVEL_NAME") {
                env_map.insert(
                    "__RUBASH_TOP_LEVEL_NAME".to_string(),
                    top_level_name.clone(),
                );
            }
            env_map.insert(
                "__RUBASH_CURRENT_LINE".to_string(),
                self.shell_state
                    .env_vars
                    .get("__RUBASH_CURRENT_LINE")
                    .cloned()
                    .unwrap_or_else(|| "1".to_string()),
            );
        }
        // rubash#1184 f4: when the construction line was captured at
        // materialization, it overrides the finish-time current line —
        // GNU's fork inherits line_number when process_substitute runs
        // (subst.c:6362), not when the consumer is reaped. The offset
        // follows the `&` respawn's protocol (line - 1), less the
        // prelude's newlines, so the body's first line reports at the
        // construction line in the child's own parse.
        if let Some(line) = line {
            env_map.insert("__RUBASH_CURRENT_LINE".to_string(), line.to_string());
            let line_offset = line.saturating_sub(1).saturating_sub(prelude_newlines);
            env_map.insert("__RUBASH_LINE_OFFSET".to_string(), line_offset.to_string());
        }
        // GNU setup_async_signals (subst.c:6424): the async child ignores
        // SIGINT/SIGQUIT while job control is off — the entry-ignore marker
        // the `&` respawn stamps.
        #[cfg(unix)]
        if !self.shell_state.env_vars.shell_option_enabled("monitor") {
            env_map.insert(
                crate::signals::ASYNC_CHILD_ENV_KEY.to_string(),
                "1".to_string(),
            );
        }
        let mut spawn_args = vec!["-c".to_string(), source.clone()];
        if respawn_source_needs_file(&exe, &source) {
            if let Ok(path) = self.write_respawn_command_file(&source) {
                env_map.insert(
                    "__RUBASH_CMD_FILE".to_string(),
                    path.to_string_lossy().into_owned(),
                );
                spawn_args[1] = String::new();
            }
        }
        // rubash#2195: fds >= 3 in the consumer's spawn plan ride
        // the __RUBASH_FD_* env channel — the same transport the
        // background respawn uses (compound_exec.rs): each endpoint
        // is duplicated to a fresh inheritable handle and the child
        // learns the fd -> handle binding from the env keys its
        // init restores into its fd table (init.rs); the
        // parent-side dups are closed once the spawn lands. A
        // Closed plan fd needs no key: the child inherits nothing
        // at >= 3 except through this channel.
        let mut parent_side_dups: Vec<crate::fd::HANDLE> = Vec::new();
        // rubash#2212 (bats-core report-formatter case): GNU's
        // process_substitute fork (subst.c:6362) inherits the shell's
        // WHOLE ambient fd table, not just the owning command's
        // redirect prefix the plan captures — an `exec 3>file` fd
        // opened by an earlier command must reach a consumer whose
        // body writes `>&3` (bats' `tee >(cat >&3)`). Plan entries
        // win where present; every other open ambient fd >= 3 is
        // resolved through the same ambient adjudication the prefix
        // walk uses for dup sources. Virtual endpoints (text inputs,
        // pipes) cannot cross this transport and stay unforwarded,
        // matching ambient_procsub_spawn_fd's Inherit verdict.
        // rubash#4696: promote ambient fd >= 3 here-string/heredoc Text
        // endpoints to OS-backed FileFd in place so parent and `>(...)` child
        // share one OS file offset.
        self.promote_ambient_text_fds();
        let mut spawn_fds: Vec<(u32, ProcsubSpawnFd)> = spawn_plan.fds.clone();
        for (fd, entry) in &self.fd_table.entries {
            if *fd < 3 || entry.closed || spawn_plan.get(*fd).is_some() {
                continue;
            }
            let disposition = self.ambient_procsub_spawn_fd(*fd);
            if !matches!(disposition, ProcsubSpawnFd::Inherit) {
                spawn_fds.push((*fd, disposition));
            }
        }
        // rubash#2484: set when any transported fd carries the live
        // capture scope's shared pipe write end — the consumer then
        // registers as a writer of that scope, so the scope's reap /
        // close drains its bytes into the capture buffer.
        let mut used_capture_write_end = false;
        for (fd, disposition) in &spawn_fds {
            if *fd < 3 {
                continue;
            }
            match disposition {
                ProcsubSpawnFd::File { read, write } => {
                    if let Some(file) = read {
                        if let Ok(dup) = crate::fd::duplicate_handle_inheritable(file.handle) {
                            env_map.insert(format!("__RUBASH_FD_HANDLE_{fd}"), format!("{dup:#x}"));
                            env_map.insert(
                                format!("__RUBASH_FD_PATH_{fd}"),
                                file.path.to_string_lossy().into_owned(),
                            );
                            parent_side_dups.push(dup);
                        }
                    }
                    if let Some(file) = write {
                        if let Ok(dup) = crate::fd::duplicate_handle_inheritable(file.handle) {
                            env_map
                                .insert(format!("__RUBASH_FD_WHANDLE_{fd}"), format!("{dup:#x}"));
                            env_map.insert(
                                format!("__RUBASH_FD_WPATH_{fd}"),
                                file.path.to_string_lossy().into_owned(),
                            );
                            parent_side_dups.push(dup);
                        }
                    }
                }
                ProcsubSpawnFd::TruncatedFile(file) => {
                    if let Ok(dup) = crate::fd::duplicate_handle_inheritable(file.handle) {
                        // Seek the dup (the shared description) to
                        // end-of-file before it crosses: see the
                        // variant's offset note.
                        let mut seeked = crate::fd::handle_to_file(dup);
                        use std::io::Seek as _;
                        let _ = seeked.seek(std::io::SeekFrom::End(0));
                        let dup = crate::fd::into_handle(seeked);
                        env_map.insert(format!("__RUBASH_FD_WHANDLE_{fd}"), format!("{dup:#x}"));
                        env_map.insert(
                            format!("__RUBASH_FD_WPATH_{fd}"),
                            file.path.to_string_lossy().into_owned(),
                        );
                        parent_side_dups.push(dup);
                    }
                }
                ProcsubSpawnFd::CarrierWrite(path) => {
                    // rubash#3491: a live-linked carrier rides the
                    // pipe write end (see ProcsubLiveStdio::fd_writes),
                    // not the carrier file — the reader's input is the
                    // pipe, so file-append bytes would land after it
                    // had read EOF (the #2234 race, at fd >= 3).
                    let live_delivered = live
                        .fd_writes
                        .iter()
                        .find(|(live_fd, _)| *live_fd == *fd)
                        .and_then(|(_, live_write)| live_write.try_clone().ok())
                        .map(|cloned| {
                            let handle = crate::fd::into_handle(cloned);
                            let delivered = crate::fd::duplicate_handle_inheritable(handle)
                                .ok()
                                .map(|dup| {
                                    env_map.insert(
                                        format!("__RUBASH_FD_WHANDLE_{fd}"),
                                        format!("{dup:#x}"),
                                    );
                                    env_map.insert(
                                        format!("__RUBASH_FD_WPATH_{fd}"),
                                        path.to_string_lossy().into_owned(),
                                    );
                                    parent_side_dups.push(dup);
                                });
                            crate::fd::close_handle(handle);
                            delivered.is_some()
                        })
                        .unwrap_or(false);
                    if !live_delivered {
                        if let Ok(file) =
                            crate::executor::execution_misc::open_redirect_append_existing(path)
                        {
                            let handle = crate::fd::into_handle(file);
                            if let Ok(dup) = crate::fd::duplicate_handle_inheritable(handle) {
                                env_map.insert(
                                    format!("__RUBASH_FD_WHANDLE_{fd}"),
                                    format!("{dup:#x}"),
                                );
                                env_map.insert(
                                    format!("__RUBASH_FD_WPATH_{fd}"),
                                    path.to_string_lossy().into_owned(),
                                );
                                parent_side_dups.push(dup);
                            }
                            crate::fd::close_handle(handle);
                        }
                    }
                }
                ProcsubSpawnFd::CarrierRead(path) => {
                    if let Ok(file) = std::fs::File::open(path) {
                        let handle = crate::fd::into_handle(file);
                        if let Ok(dup) = crate::fd::duplicate_handle_inheritable(handle) {
                            env_map.insert(format!("__RUBASH_FD_HANDLE_{fd}"), format!("{dup:#x}"));
                            env_map.insert(
                                format!("__RUBASH_FD_PATH_{fd}"),
                                path.to_string_lossy().into_owned(),
                            );
                            parent_side_dups.push(dup);
                        }
                        crate::fd::close_handle(handle);
                    }
                }
                // rubash#2484: the capture scope's shared pipe write
                // end crosses through the same env channel as a file
                // handle; the child's init restores it as a File
                // endpoint whose writes land in the pipe.
                ProcsubSpawnFd::CaptureWrite(file) => {
                    if let Ok(dup) = crate::fd::duplicate_handle_inheritable(file.handle) {
                        env_map.insert(format!("__RUBASH_FD_WHANDLE_{fd}"), format!("{dup:#x}"));
                        env_map.insert(
                            format!("__RUBASH_FD_WPATH_{fd}"),
                            file.path.to_string_lossy().into_owned(),
                        );
                        parent_side_dups.push(dup);
                        used_capture_write_end = true;
                    }
                }
                // rubash#3149: the stage pipe's write end crosses
                // through the same env channel; NOT a Background-
                // Capture writer (the pipe itself orders its bytes),
                // so used_capture_write_end stays clear.
                ProcsubSpawnFd::StreamWrite(file) => {
                    if let Ok(dup) = crate::fd::duplicate_handle_inheritable(file.handle) {
                        env_map.insert(format!("__RUBASH_FD_WHANDLE_{fd}"), format!("{dup:#x}"));
                        env_map.insert(
                            format!("__RUBASH_FD_WPATH_{fd}"),
                            file.path.to_string_lossy().into_owned(),
                        );
                        parent_side_dups.push(dup);
                    }
                }
                ProcsubSpawnFd::Inherit | ProcsubSpawnFd::Closed => {}
            }
        }
        // rubash#3221: this spawn carries fd>=3 through the
        // __RUBASH_FD_* env channel as inheritable dups — each extra
        // arrives in the child AT ITS STAMPED NUMBER. Unlike the
        // input form's ambient_pins (trap_exec.rs), this spawn runs
        // a plain Command::spawn with NO pre_exec pin pass, so the
        // child's init must restore the stamped handle, not adopt
        // whatever descriptor sits at slot `fd` (init.rs
        // restore_handle). Without this declaration the consumer
        // adopted the inherited outer file at slot 3: bats_tee's
        // `>(cat >&3)` — whose fd 3 the parent had rebound with
        // `exec 3<&1` to the live capture scope (sweep: CaptureWrite)
        // — wrote the whole stage output to the outer TAP file
        // instead of the capture pipe (direct-test6: tap.log 7
        // lines, comsub empty, INNER-RC=1). GNU's
        // process_substitute fork (subst.c:6362) inherits the
        // expansion-time table, which is what the stamped handle
        // carries. Declaring the delivery mode is the fix: the
        // #2521 key already means "delivered at stamped number".
        // rubash#3300: the parent's proof copy closes with the other
        // parent-side dups right after the spawn attempt (the loop
        // below runs on both the Ok and the Err path). No pre_exec
        // closure here: the mint already cleared CLOEXEC, and plain
        // Command::spawn inherits a non-CLOEXEC fd at its own number
        // (probe-verified on rustc 1.99.1 std).
        #[cfg(unix)]
        if let Some((proof_fd, _)) = respawn_proof {
            parent_side_dups.push(proof_fd);
        }
        env_map.insert(
            super::FD_DELIVERY_AT_STAMPED_KEY.to_string(),
            "1".to_string(),
        );
        // rubash#2356: same state-channel spill as the `&` respawn —
        // the composed environment can carry a single entry past
        // MAX_ARG_STRLEN (the fork-context stamp scales with the
        // function table); oversized entries ride the state file and
        // the child's import splices them back.
        let argv_bytes =
            exe.as_os_str().len() + spawn_args.iter().map(|arg| arg.len() + 1).sum::<usize>();
        let (env_entries, state_temp) =
            self.spill_respawn_env_entries(env_map.into_iter().collect(), argv_bytes);
        // rubash#2234: a linked reader/writer overrides the plan stdio
        // with the live pipe ends (see ProcsubLiveStdio); anything
        // unlinked keeps the #2195 plan delivery below.
        let (stdin_stdio, feed_sink) = match live.stdin {
            Some((read, sink)) => (Stdio::from(read), Some(sink)),
            None => (Stdio::piped(), None),
        };
        // rubash#4129: GNU's process_substitute fork (subst.c:6362)
        // inherits the shell's whole ambient fd table — the spawn plan
        // (rubash#2195) only records the consuming command's own
        // redirect prefix, so a plan-untouched fd 1/2 is the AMBIENT
        // binding of that fd (a live capture scope, an enclosing group
        // redirection, an `exec >`), not the process standard handle
        // `Stdio::inherit()` delivers. Resolve plan-untouched fds 1/2
        // through the same ambient adjudication the fd >= 3 pass above
        // uses (ambient_procsub_spawn_fd, rubash#2212); a CaptureWrite
        // verdict registers this consumer as a writer of the capture
        // scope, like the fd >= 3 transport's CaptureWrite arm.
        // StreamWrite needs no registration (the stage pipe orders its
        // own bytes, rubash#3149).
        let ambient_stdout = if live.stdout.is_none() && spawn_plan.get(1).is_none() {
            let disposition = self.ambient_procsub_spawn_fd(1);
            if matches!(disposition, ProcsubSpawnFd::CaptureWrite(_)) {
                used_capture_write_end = true;
            }
            Some(disposition)
        } else {
            None
        };
        let ambient_stderr = if live.stderr.is_none() && spawn_plan.get(2).is_none() {
            let disposition = self.ambient_procsub_spawn_fd(2);
            if matches!(disposition, ProcsubSpawnFd::CaptureWrite(_)) {
                used_capture_write_end = true;
            }
            Some(disposition)
        } else {
            None
        };
        let stdout_stdio = match live.stdout {
            Some(write) => Stdio::from(write),
            None => self.procsub_plan_stdio(spawn_plan.get(1).or(ambient_stdout.as_ref())),
        };
        let stderr_stdio = match live.stderr {
            Some(write) => Stdio::from(write),
            None => self.procsub_plan_stdio(spawn_plan.get(2).or(ambient_stderr.as_ref())),
        };
        let mut process = std::process::Command::new(&exe);
        // rubash#4205: the entries below layer over this session's
        // environment view, not over the inherited process block (see
        // apply_session_env_base).
        self.apply_session_env_base(&mut process);
        process
            .args(&spawn_args)
            // rubash#3965 (captain graft of #4010): respawn state channel —
            // the same contract as the coproc site in compound_exec.rs:
            // stored spellings ride verbatim and the validated-respawn
            // import restores them; raw bytes here would be dropped
            // wholesale by the child's process_env_pairs import
            // (rubash#2064), losing the variable.
            .envs(env_entries)
            // rubash#2195: fds 1-2 follow the spawn plan (the
            // prefix state at the substitution's own redirect);
            // fd 0 stays the payload pipe — GNU's
            // process_substitute overrides it with the pipe read
            // end (subst.c:6362).
            .stdin(stdin_stdio)
            .stdout(stdout_stdio)
            .stderr(stderr_stdio);
        self.stamp_spawn_cwd(&mut process);
        suppress_orphan_console(&mut process);
        // rubash#3219: a process-substitution child born inside an
        // in-process fork region takes the region's recorded ulimit
        // pairs at birth (see spawn_external_process's arm). No-op
        // when no emulated-limit cells exist.
        crate::builtins::ulimit::arm_emulated_limits(&mut process, &self.shell_state.env_vars);
        let spawn_result = crate::fault_injection::spawn_command(&mut process);
        for dup in parent_side_dups {
            crate::fd::close_handle(dup);
        }
        let mut child = match spawn_result {
            Ok(child) => child,
            Err(error) => {
                if let Some(path) = &state_temp {
                    let _ = std::fs::remove_file(path);
                }
                return Err(error.into());
            }
        };
        let pid = child.id();
        // rubash#2484: a consumer holding the capture scope's pipe
        // write end is one of the scope's writers — registering it
        // lets the reap path drain its bytes at the point the shell
        // observes its exit, and the scope close drain to EOF.
        if used_capture_write_end {
            crate::executor::shell_options::register_background_capture_writer(pid);
        }
        adopt_orphan_console(pid);
        // rubash#2234: a linked reader has no stdin pipe — its snapshot
        // bytes ride the feed sink (a dup of the live pipe write end)
        // instead, so the reader sees its carrier bytes first and the
        // writer's live output after them.
        let feed_target: Option<Box<dyn std::io::Write + Send>> = match feed_sink {
            Some(sink) => Some(Box::new(sink)),
            None => child.stdin.take().map(|stdin| Box::new(stdin) as _),
        };
        if let Some(mut stdin) = feed_target {
            let feed = std::thread::spawn(move || {
                use std::io::Write as _;
                // A child that exits early leaves a broken pipe; the
                // feed must end as EPIPE, not kill the shell (SIGPIPE is
                // SIG_DFL process-wide since rubash#1333).
                #[cfg(unix)]
                crate::signals::block_sigpipe_on_this_thread();
                let _ = stdin.write_all(&input);
            });
            // rubash#2179: the feed thread is not fire-and-forget. The
            // payload it carries is the shell's half of the
            // substitution rendezvous, and the shell's process lifetime
            // can end (script exit, image replacement) before an
            // unscheduled thread ever runs — the consumer then reads
            // EOF with the payload never sent. Keep the handle so
            // drain_procsub_feeds can complete the transfer at the
            // lifetime boundary; prune finished handles so a
            // long-lived shell does not accumulate them.
            self.procsub_feed_handles
                .retain(|handle| !handle.is_finished());
            self.procsub_feed_handles.push(feed);
        }
        self.background_children
            .insert(pid, crate::fd::SpawnedChild::from(child));
        self.shell_state.last_background_pid = Some(pid);
        // rubash#2560: GNU subst.c procsub_add records the child as
        // last_procsub_child — a bare `wait` settles it when it is
        // still $! (jobs.c wait_for_background_pids tail).
        self.shell_state.last_procsub_pid = Some(pid);
        Ok(())
    }
}
