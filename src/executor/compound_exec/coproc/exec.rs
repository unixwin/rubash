use super::super::background::async_job_pgrp;
use super::super::transport::{test_rubash_binary_from_current_exe, test_rubash_binary_from_env};
use super::super::{encode_root_line_spans, first_leaf_command_line};
use super::fd_helpers::*;
use crate::executor::*;

impl Executor {
    pub(in crate::executor) fn execute_coproc_command(
        &mut self,
        cmd: &CommandNode,
        coproc_cmd: &crate::parser::CoprocCommand,
    ) -> Result<(), ExecuteError> {
        self.launch_coproc(cmd, coproc_cmd, &[], None)
    }

    pub(in crate::executor) fn launch_coproc(
        &mut self,
        cmd: &CommandNode,
        coproc_cmd: &crate::parser::CoprocCommand,
        prefix: &[&CommandNode],
        pipeline_writer: Option<std::io::PipeWriter>,
    ) -> Result<(), ExecuteError> {
        let mut array_name = coproc_cmd
            .name
            .clone()
            .unwrap_or_else(|| "COPROC".to_string());
        // GNU execute_cmd.c:2502-2513 execute_coproc expands the name
        // BEFORE validating — expand_string_unsplit_to_string
        // (command->value.Coproc->name, 0) — then valid_identifier on
        // the EXPANSION, and the expanded text replaces the name so the
        // coproc's fd array and _PID variable land under it. When the
        // word expands to zero fields the expansion is NULL (an
        // unquoted unset/empty `$nv`), and err_invalidid
        // (error.c:459-462) renders the NULL %s as `(null)`; a quoted
        // word still yields one field — even an empty one — and
        // reports `` `': `` (rubash#3032; the `coproc ""` shape is
        // rubash#1153's). The default COPROC name never takes this
        // branch, and a nameref name is a valid identifier itself —
        // its target is adjudicated at bind time below.
        if let Some(name) = &coproc_cmd.name {
            let raw = coproc_cmd
                .name_metadata
                .as_ref()
                .map(|meta| meta.raw.as_str())
                .unwrap_or(name.as_str());
            let expanded = self.expand_word(raw);
            let expanded_name = if expanded.is_empty() && !raw.contains('"') && !raw.contains('\'')
            {
                None
            } else {
                Some(expanded)
            };
            let name_text = expanded_name.as_deref().unwrap_or("(null)");
            if !is_shell_name(name_text) {
                eprintln!(
                    "{}`{}': not a valid identifier",
                    self.diagnostic_prefix(),
                    name_text
                );
                self.exit_code = 1;
                return Ok(());
            }
            array_name = name_text.to_string();
        }
        use std::process::{Command, Stdio};
        let exe = test_rubash_binary_from_env()
            .or_else(test_rubash_binary_from_current_exe)
            .or_else(|| std::env::current_exe().ok())
            .unwrap_or_else(|| "rubash".into());

        // rubash#1584: a simple-command coproc that the planner
        // admits spawns the program itself as the coproc process;
        // everything below (pipes, stderr plan, coproc redirects,
        // job registration, endpoint binding) is shared with the
        // respawn route — only the child image and its environment
        // differ (an external child gets the ordinary external
        // environment, not the shell-state snapshot a `rubash -c`
        // child re-imports).
        let direct_plan = self.plan_direct_coproc_command(cmd, coproc_cmd);
        // rubash#2356: byte size of the respawn argv, for the
        // state-channel spill's aggregate budget (the respawn route
        // gathers its environment into a Vec first — see the
        // direct_plan.is_none() block below).
        let mut respawn_argv_bytes = exe.as_os_str().len() + 16;
        let mut child = if let Some((program, argv)) = &direct_plan {
            // rubash#2442: a direct coproc child is spawned from the
            // same execute_disk_command resolution as any external
            // (execute_cmd.c:5810 -> 6133) — its execve filename comes
            // from the shared funnel and argv[0] is the typed word,
            // mirroring the named-program constructor. The shared
            // tail below births the child in the session cwd, which
            // is what a relative join resolves against; a plan whose
            // program the funnel cannot reproduce (the bridge-aware
            // lookup above) declines to the anchored program.
            let exec_name = crate::executor::path::spawn_exec_name(
                &argv[0],
                program,
                &self.shell_state.env_vars,
            );
            let mut command = match &exec_name {
                Some(name) => Command::new(name),
                None => Command::new(program),
            };
            #[cfg(unix)]
            {
                use std::os::unix::process::CommandExt;
                command.arg0(&argv[0]);
            }
            command.args(&argv[1..]);
            self.apply_external_environment(&CommandNode::new(), &mut command, program);
            command
        } else if let Some(body) = &coproc_cmd.body {
            // Compound command body: coproc [NAME] { body; } or ( body )
            let body_text = bash_command_sequence_text(body);
            respawn_argv_bytes += body_text.len();
            let mut child = Command::new(&exe);
            child.arg("-c").arg(&body_text);
            child
        } else if !coproc_cmd.words.is_empty() {
            // Simple command: coproc [NAME] command [args...]
            let mut child = Command::new(&exe);
            if coproc_cmd
                .words
                .first()
                .is_some_and(|word| word.starts_with('-'))
            {
                for word in &coproc_cmd.words {
                    respawn_argv_bytes += word.len() + 1;
                    child.arg(word);
                }
            } else {
                // rubash#1653 + rubash#3267: the child re-parses this
                // text, so a bare head word whose spelling is a
                // keyword or operator AT COMMAND POSITION would regain
                // non-word status on re-parse even though the coproc
                // parser already bound it as a word — GNU forks the
                // parse tree, so a `!` collected after a redirection
                // stays the command name (`coproc >x ! echo hi`
                // reports `!: command not found` in GNU; `done`, `}`,
                // `[[`, `]]`, `function` the same). Quote such a head
                // word's raw spelling so the re-parse keeps it the
                // command name. The quote must be `"` — not `'`: the
                // lexer folds `'!'` back into a BANG token (GNU's
                // lexer never does; the fold lives in continuation.rs
                // and is a captain-lane residual). `{`, `coproc` and
                // `time` are fold-blocked in every quoting form, so
                // head words with those spellings still re-parse as
                // their keywords — the same anti-GNU residual the
                // #1653 `time` expectations already pin. A head word
                // already quoted in source keeps its own raw
                // spelling.
                let mut metadata = coproc_cmd.word_metadata.clone();
                if let Some(meta) = metadata.first_mut() {
                    if meta.raw == meta.value && Self::coproc_head_word_needs_quote(&meta.value) {
                        meta.raw = format!("\"{}\"", meta.value);
                    }
                }
                let words_text = command_words_source_text(&coproc_cmd.words, &metadata);
                respawn_argv_bytes += words_text.len();
                child.arg("-c").arg(words_text);
            }
            child
        } else if !cmd.redirects.is_empty()
            || !cmd.heredoc_redirects.is_empty()
            || cmd.heredoc.is_some()
        {
            // rubash#2746: a redirection-only coproc body (`coproc >
            // file') — GNU's grammar admits a simple command of only
            // redirections as the shell_command, and its child applies
            // them (through the coproc redirect walk below) and exits.
            // The respawn child runs an empty command string.
            let mut child = Command::new(&exe);
            child.arg("-c").arg("");
            child
        } else {
            eprintln!(
                "{}coproc: usage: coproc [NAME] command [args...]",
                self.diagnostic_prefix()
            );
            self.exit_code = 1;
            return Ok(());
        };
        // rubash#4205: the respawn route's base block is this session's
        // environment view (it used to be the inherited process block —
        // see apply_session_env_base); the state entries below layer over
        // it exactly as they layered over the inherited block. The direct
        // route already composed its whole block at construction.
        if direct_plan.is_none() {
            self.apply_session_env_base(&mut child);
        }

        // The env snapshot and the rubash-child state keys below are
        // the respawn route's inheritance transport; a direct child
        // (rubash#1584) is a foreign program and already received
        // the ordinary external environment at construction.
        //
        // rubash#2356: the respawn route gathers its entries into a
        // Vec first (a Command's env cannot be read back), so the
        // state-channel spill can move oversized entries onto the
        // state-file transport before anything is applied. Entry
        // order is preserved exactly; the spill + apply happen just
        // before the spawn, so no temp file exists on the
        // redirect-error / pipe-failure paths in between.
        // rubash#3300: mint the respawn proof before the carrier
        // dups are created (apply_coproc_redirects below) — respawn
        // route only; a direct (foreign) child carries no proof. A
        // mint failure is fail-open (None): the spawn proceeds
        // without proof keys, i.e. today's behavior.
        #[cfg(unix)]
        let respawn_proof = if direct_plan.is_none() {
            crate::fd::mint_respawn_proof(&crate::signals::new_background_wrapper_nonce())
        } else {
            None
        };
        let mut env_entries: Vec<(String, String)> = Vec::new();
        if direct_plan.is_none() {
            // rubash#2486: the attribute lists are rendered from the
            // structured flags; the coproc fork (execute_cmd.c coproc_getfd
            // -> make_child) inherits the parent's attributes whole.
            env_entries.extend(self.fork_variable_entries());
            // rubash#2894: GNU's coproc child is a fork that passes
            // through execute_in_subshell (execute_cmd.c:2546,
            // SUBSHELL_COPROC), which runs reset_signal_handlers with
            // SUBSHELL_RESETTRAP — the parent's trap strings stay
            // VISIBLE in the child (`trap -p` lists them) with their
            // dispositions reset, exactly the shape the async-subshell
            // respawn path forwards (rubash#1630). The snapshot above
            // admits no trap-table keys, so run the same transform on
            // a clone of the live table and forward the resulting
            // __RUBASH_TRAP* entries; the child seeds the identical
            // reset-but-listed table and nothing fires there.
            env_entries.retain(|(key, _)| !key.starts_with("__RUBASH_TRAP"));
            let mut child_trap_table = self.fork_trap_table();
            crate::builtins::trap::reset_for_subshell_child(&mut child_trap_table);
            for (key, value) in &child_trap_table {
                if key.starts_with("__RUBASH_TRAP") {
                    env_entries.push((key.clone(), value.clone()));
                }
            }
            // GNU coproc forks (execute_cmd.c coproc_getfd -> make_child), so the
            // coprocess shell inherits the parent's FULL function table — not
            // just `export -f` names. A DEBUG trap installed before the coproc
            // (e.g. oh-my-bash's bash-preexec `__bp_preexec_invoke_exec`) fires
            // inside the child and must resolve (unixwin/rubash#441). Ship a
            // snapshot as BASH_FUNC_name%% entries: the child's Executor::new
            // imports them as functions and strips the carrier keys, so the
            // entries never surface as variables and never leak back into the
            // parent's table (the parent keeps its own functions untouched).
            let functions = self.fork_exported_functions();
            env_entries.extend(functions.entries.iter().cloned());
            let function_block = functions.block.clone();
            if !function_block.is_empty() {
                env_entries.push((
                    crate::executor::fork_functions::FORK_FN_BLOCK_TRANSPORT.to_string(),
                    function_block,
                ));
            }
            // Preserve the parent script location for diagnostics emitted by the
            // coprocess shell, while keeping internal executor state isolated.
            if let Some(script) = self.shell_state.env_vars.get("__RUBASH_SCRIPT_NAME") {
                env_entries.push(("__RUBASH_SCRIPT_NAME".to_string(), script.clone()));
                // rubash#2058: seed where the transported body text
                // starts (first leaf command's line), not the coproc
                // node's own line. Simple-command coprocs keep the
                // node's line — the command IS the body.
                let line = coproc_cmd
                    .body
                    .as_ref()
                    .and_then(|body| body.first())
                    .and_then(first_leaf_command_line)
                    .or(cmd.line)
                    .map(|line| line.to_string())
                    .or_else(|| {
                        self.shell_state
                            .env_vars
                            .get("__RUBASH_CURRENT_LINE")
                            .cloned()
                    })
                    .unwrap_or_else(|| "1".to_string());
                env_entries.push(("__RUBASH_CURRENT_LINE".to_string(), line.clone()));
                // The child re-parses `-c` source from line 1. Preserve the
                // parent's physical call-site line when assigning child AST lines.
                let line_offset = line.parse::<usize>().unwrap_or(1).saturating_sub(1);
                env_entries.push(("__RUBASH_LINE_OFFSET".to_string(), line_offset.to_string()));
            }
            // rubash#2032: the coproc child is a GNU fork (execute_cmd.c
            // coproc_getfd -> make_child), so it inherits the parent's
            // positional parameters like every other fork-shaped respawn
            // (POSITIONAL_PARAMS_TRANSPORT).
            env_entries.push((
                POSITIONAL_PARAMS_TRANSPORT.to_string(),
                self.positional_params_transport_value(),
            ));
            // rubash#2058: the fork-context stamp, like every other
            // fork-shaped respawn (see fork_context_transport_entries).
            for (key, value) in self.fork_context_transport_entries(&functions.textual) {
                env_entries.push((key, value));
            }
            // rubash#3605: the coproc child executes the parent's
            // flagged command node (execute_cmd.c:2546
            // execute_coproc -> execute_in_subshell), so a `!`- or
            // condition-suppressed coproc keeps CMD_IGNORE_RETURN
            // and `set -e` inside is ignored
            // (SUPPRESS_ERREXIT_TRANSPORT).
            if self.suppress_errexit > 0 {
                env_entries.push((SUPPRESS_ERREXIT_TRANSPORT.to_string(), "1".to_string()));
            }
            // rubash#2332: the compound body's line spans, collected
            // over the same list bash_command_sequence_text rendered
            // into the child's `-c` source above; prelude count 0 —
            // coproc children take their functions via the BASH_FUNC
            // entries, not prelude text. Simple-command coprocs have
            // no body statements to re-seed (the command IS the body
            // and keeps the node-line seed above). The stamp joins
            // env_entries (not a direct child.env) so it rides the
            // rubash#2356 state-channel spill with every sibling
            // transport entry at this site.
            if let Some(body) = &coproc_cmd.body {
                let mut root_spans = Vec::new();
                crate::parser::collect_command_line_spans(body, &mut root_spans);
                if !root_spans.is_empty() {
                    env_entries.push((
                        FORK_ROOT_SPANS_TRANSPORT.to_string(),
                        encode_root_line_spans(0, &root_spans),
                    ));
                }
            }
            // rubash#2058: this site never stamped the shell-pid
            // carrier, so the coproc child's $$ projected neither the
            // parent shell's pid (the #1582 projection its sibling
            // spawn sites produce) nor its own BASHPID.
            env_entries.push(("__RUBASH_SHELL_PID".to_string(), self.shell_pid.to_string()));
            // Coprocess children own a shell-created stdin pipe. Keep builtin
            // readers attached to it and let TERM use native termination when a
            // blocked read cannot consume the shell signal mailbox.
            env_entries.push((INHERIT_PROCESS_STDIN.to_string(), "1".to_string()));
            env_entries.push(("__RUBASH_COPROC_CHILD".to_string(), "1".to_string()));
            // rubash#2136: provenance stamp — the child's init validates
            // the coproc claim against its actual parent (init.rs).
            env_entries.push((
                crate::executor::RESPAWN_SPAWNER_PID_KEY.to_string(),
                crate::executor::spawner_stamp_value(),
            ));
            // rubash#3300: the per-spawn proof pair (fd number +
            // nonce). Per-spawn, never forwarded — NOT in
            // FORK_TRANSPORT_KEYS / rubash_spawn_inherited_state.
            #[cfg(unix)]
            if let Some((proof_fd, proof_nonce)) = &respawn_proof {
                env_entries.push((
                    crate::executor::RESPAWN_PROOF_FD_KEY.to_string(),
                    proof_fd.to_string(),
                ));
                env_entries.push((
                    crate::executor::RESPAWN_PROOF_KEY.to_string(),
                    proof_nonce.clone(),
                ));
            }
            // rubash#1074: the coproc body runs in a forked subshell
            // (execute_in_subshell: subshell_level++), so the child's
            // BASH_SUBSHELL starts at this shell's depth + 1.
            env_entries.push((
                "__RUBASH_SUBSHELL_DEPTH".to_string(),
                (self.shell_state.subshell_depth.get() + 1).to_string(),
            ));
            // rubash#1582: the same fork makes the coproc child's own
            // pid the pid of the seeded level (variables.c:1511
            // get_bashpid = getpid), so the BASHPID origin base rides
            // with the depth — the `&` respawn and both procsub forms
            // stamp the pair, and without the base this child's
            // $BASHPID read its real pid + 1 while its own children
            // observed the real pid as $PPID.
            env_entries.push((
                "__RUBASH_BG_BASHPID_BASE".to_string(),
                (self.shell_state.subshell_depth.get() + 1).to_string(),
            ));
        }

        // Create pipes for bidirectional communication
        let stdin_result = std::io::pipe();
        let stdout_result = std::io::pipe();

        // rubash#2200: parent-side dups backing the child's
        // numbered-fd bindings; closed after the spawn settles
        // (the child holds its own copies by then).
        let mut coproc_fd_dups: Vec<crate::fd::HANDLE> = Vec::new();
        if let (Ok((stdin_reader, stdin_writer)), Ok((stdout_reader, stdout_writer))) =
            (stdin_result, stdout_result)
        {
            // rubash#4170: the pipe reader is handed to
            // apply_coproc_redirects, which owns the child's fd-0
            // disposition (the Proceed path binds it as the
            // default stdin; a Declined walk returns it in the
            // outcome so the stillborn child holds the read end
            // for exactly its own lifetime, like GNU's child).
            // rubash#1882: GNU's coproc child is a fork (execute_cmd.c
            // make_child): its fd 2 IS the shell's resolved fd-2 endpoint,
            // held as a real descriptor, so diagnostics keep flowing after
            // the parent shell exits. The old pipe + forwarder transport
            // died with the parent process and took every late diagnostic
            // with it. Handle-backed endpoints are therefore handed to
            // the child directly; only the process-substitution carrier
            // (a rendezvous path, no portable child handle) keeps the
            // forwarding thread.
            let coproc_stderr_target = match self.coproc_stderr_plan() {
                CoprocStderrPlan::Direct(stdio) => {
                    child.stderr(stdio);
                    None
                }
                CoprocStderrPlan::Forward(target) => {
                    child.stderr(Stdio::piped());
                    Some(target)
                }
            };
            // rubash#4170 (GNU execute_cmd.c:2546 + :2592): the
            // coproc child's own redirect failure is the CHILD's
            // exit status (reaped by `wait` as 1); the launch
            // statement itself reports the fork's success, and an
            // enclosing `!` inverts that 0 like any coproc launch.
            // (The rubash#846 inverted-exit convention governs a
            // coproc's status as a pipeline stage, not the launch
            // statement.)
            let displaced_stdout_writer = match self.apply_coproc_redirects(
                cmd,
                &mut child,
                stdin_reader,
                stdout_writer,
                &coproc_stderr_target,
            ) {
                Ok(CoprocRedirectOutcome::Proceed {
                    displaced_writer,
                    fd_dups,
                    fd_env,
                    fd_pins,
                }) => {
                    // rubash#2200: a respawned child learns its
                    // numbered-fd bindings from the env pairs (its
                    // init restores them into its fd table); a
                    // direct (foreign-program) child gets them
                    // pinned onto its raw fds on unix — registered
                    // BEFORE the displaced-writer pre_exec below,
                    // whose first-free-slot scan must skip the
                    // pinned numbers.
                    if direct_plan.is_none() {
                        for (key, value) in fd_env {
                            child.env(key, value);
                        }
                    } else {
                        let _ = &fd_env;
                        #[cfg(unix)]
                        if !fd_pins.is_empty() {
                            let pins = fd_pins.clone();
                            unsafe {
                                use std::os::unix::process::CommandExt as _;
                                child.pre_exec(move || {
                                    crate::executor::external_inner::pin_ambient_fds_in_child(
                                        &pins,
                                        &[],
                                    )
                                    .map(|_| ())
                                });
                            }
                        }
                        #[cfg(not(unix))]
                        let _ = &fd_pins;
                    }
                    coproc_fd_dups = fd_dups;
                    displaced_writer
                }
                Ok(CoprocRedirectOutcome::Declined {
                    child_stdout,
                    child_stdin,
                    displaced_writer,
                }) => {
                    // rubash#4170: the ordered pass declined a
                    // redirect after reporting its diagnostic
                    // through the fd-2 binding in force at the
                    // failure point. GNU's coproc child applies
                    // the redirects after the fork
                    // (execute_cmd.c:2546 execute_in_subshell) and
                    // exits 1 when they fail, while the parent
                    // registers the coproc and execute_coproc
                    // returns EXECUTION_SUCCESS
                    // (execute_cmd.c:2592) — the #846 convention
                    // the old arm cited governs the child's exit
                    // status inside pipelines, not the launch
                    // statement's. Mirror it: swap the body child
                    // for a stillborn respawn that exits 1 without
                    // running the body — carrying the walk's fd-0
                    // disposition, so the coproc pipe's read end
                    // (when no body / redirect_in binding took it)
                    // lives until the stillborn child exits,
                    // exactly as long as GNU's failing child holds
                    // it — and fall through to the shared
                    // spawn/registration below, which binds the
                    // COPROC array/_PID, the job entry and $! and
                    // leaves the statement status 0. `wait` reaps
                    // the stillborn child's 1, and the ordinary
                    // death bookkeeping retires the coproc.
                    let mut doomed = Command::new(&exe);
                    doomed.arg("-c").arg("exit 1");
                    doomed.stdin(child_stdin);
                    doomed.stdout(child_stdout);
                    child = doomed;
                    displaced_writer
                }
                Err(error) => {
                    if matches!(error, ExecuteError::IoError(_)) {
                        self.note_compound_redirect_failure();
                    }
                    return Err(error);
                }
            };
            // rubash#1632: a coproc-level `>file`/`>>file` (or `>&-`)
            // displaced the pipe writer from the child's stdout. GNU
            // binds the trailing redirect list to the INNER command
            // (parse.y:1130/1153 `COPROC shell_command redirection_list`
            // appends it to $2->redirects), so the displaced end's
            // lifetime is the inner command's own redirect scope: a
            // `{ }` group or compound body applies it undoably
            // (execute_cmd.c:854 do_redirections RX_ACTIVE|RX_UNDOABLE
            // -> redir.c add_undo_redirect's fcntl F_DUPFD to a save
            // slot >= SHELL_FD_BASE), so the write end lives until the
            // body finishes — the parent's read end sees no EOF while
            // the coproc lives (a `read -t` times out instead of
            // reporting EOF, and the file receives the data). A `( )`
            // subshell body or a simple command applies its redirects
            // without the undo list (execute_cmd.c:1761/5522
            // RX_ACTIVE), so the displaced end closes at apply time and
            // the read end sees EOF immediately (rubash#4008). On Unix
            // a live save rides into the child at the first free fd in
            // the save-slot range (dup2 clears CLOEXEC on the target,
            // so it survives the exec); elsewhere a detached waiter
            // drops the parent-held writer when the child exits — the
            // parent must never hold it past the coproc's death, or
            // `cat <&${COPROC[0]}` hangs forever waiting on an EOF the
            // retirement-deferred drop never delivered.
            let hold_until_child_exit = matches!(
                coproc_cmd.body_kind,
                crate::parser::CoprocBodyKind::BraceGroup
                    | crate::parser::CoprocBodyKind::CompoundCommand
                    | crate::parser::CoprocBodyKind::CommandSequence
            );
            #[cfg(unix)]
            if hold_until_child_exit {
                if let Some(writer) = &displaced_stdout_writer {
                    use std::os::unix::io::AsRawFd as _;
                    let writer_fd = writer.as_raw_fd();
                    unsafe {
                        use std::os::unix::process::CommandExt as _;
                        child.pre_exec(move || {
                            let mut slot = -1;
                            for candidate in 10..64 {
                                if libc::fcntl(candidate, libc::F_GETFD) == -1 {
                                    slot = candidate;
                                    break;
                                }
                            }
                            if slot == -1 {
                                return Err(std::io::Error::from_raw_os_error(libc::EMFILE));
                            }
                            if slot == writer_fd {
                                if libc::fcntl(writer_fd, libc::F_SETFD, 0) == -1 {
                                    return Err(std::io::Error::last_os_error());
                                }
                            } else if libc::dup2(writer_fd, slot) == -1 {
                                return Err(std::io::Error::last_os_error());
                            }
                            Ok(())
                        });
                    }
                }
            }

            // execute_cmd.c:2682,2546,1709-1711: the close bitmap
            // includes the downstream reader. The worker retains the
            // writer across exec, separate from both private pipes.
            #[cfg(unix)]
            if let Some(writer) = &pipeline_writer {
                use std::os::unix::{io::AsRawFd, process::CommandExt};
                let fd = writer.as_raw_fd();
                // SAFETY: the writer lives through spawn. Only fcntl runs
                // in the child, leaving CLOEXEC intact in the parent.
                unsafe {
                    child.pre_exec(move || {
                        if libc::fcntl(fd, libc::F_SETFD, 0) == -1 {
                            return Err(std::io::Error::last_os_error());
                        }
                        Ok(())
                    });
                }
            }

            // rubash#2241: a coproc is an async child — under job
            // control it leads its own process group like any other
            // async spawn (GNU jobs.c:2390 make_child).
            #[cfg(unix)]
            if self.shell_state.env_vars.shell_option_enabled("monitor") {
                unsafe {
                    use std::os::unix::process::CommandExt as _;
                    child.pre_exec(crate::signals::child_pre_exec_setpgid);
                }
            }
            // rubash#2893: the coproc child must not inherit a blocked
            // SIGPIPE mask across the exec — when the coproc command
            // runs as a pipeline stage, this spawn happens under the
            // stage's sigpipe_block_guard, and the inherited block made
            // the child survive EPIPE and print a spurious
            // `Broken pipe' diagnostic. GNU's forked child carries the
            // shell's ordinary (unblocked, SIG_DFL) disposition.
            #[cfg(unix)]
            unsafe {
                use std::os::unix::process::CommandExt as _;
                child.pre_exec(crate::signals::child_pre_exec_unblock_sigpipe);
            }
            // rubash#3300: the mint already cleared CLOEXEC on the
            // proof fd; re-clear it here so the fd survives exec at
            // its number even if a carrier pass re-armed it (the
            // pin-pass pre_exec above never touches it, but the
            // guarantee is cheap). The parent's copy closes with the
            // other numbered-fd dups after the spawn attempt (the
            // loop at the end of this fn, rubash#2200).
            #[cfg(unix)]
            if let Some((proof_fd, _)) = respawn_proof {
                unsafe {
                    use std::os::unix::process::CommandExt as _;
                    child.pre_exec(move || {
                        let flags = libc::fcntl(proof_fd, libc::F_GETFD);
                        if flags >= 0 {
                            libc::fcntl(proof_fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC);
                        }
                        Ok(())
                    });
                }
                coproc_fd_dups.push(proof_fd);
            }
            suppress_orphan_console(&mut child);
            self.stamp_spawn_cwd(&mut child);
            // rubash#2356: spill + apply the gathered respawn
            // environment (see the gather at the construction site).
            // A direct (foreign) child gathered nothing and keeps
            // the ordinary external environment from construction.
            let mut state_temp: Option<PathBuf> = None;
            if direct_plan.is_none() {
                let (entries, temp) =
                    self.spill_respawn_env_entries(env_entries, respawn_argv_bytes);
                state_temp = temp;
                for (key, value) in entries {
                    // rubash#3965 (captain graft of #4010): this arm is the
                    // respawn STATE channel, not a foreign-child boundary —
                    // the entries are the parent's stored spellings and a
                    // validated respawn's import restores them verbatim
                    // (init.rs). Decoding raw-byte marker pairs to raw
                    // bytes here would hand the child a non-UTF-8 env
                    // entry, which its process_env_pairs import drops
                    // wholesale (rubash#2064): the variable would arrive
                    // UNSET instead of carrying its byte.
                    child.env(key, value);
                }
            }
            // rubash#3219: a coproc child born inside an in-process
            // fork region takes the region's recorded ulimit pairs at
            // birth (see spawn_external_process's arm) — GNU's coproc
            // child is a fork of the region's shell and carries its
            // pair. No-op when no emulated-limit cells exist.
            crate::builtins::ulimit::arm_emulated_limits(&mut child, &self.shell_state.env_vars);
            match crate::fault_injection::spawn_command(&mut child) {
                Ok(mut child_proc) => {
                    // execute_cmd.c:2574 close_pipes. A direct exec owns
                    // the writer itself. A respawn can close descriptors
                    // before its interpreter is waitable. Tie EOF to
                    // termination in that case, as on Windows.
                    if let Some(writer) = pipeline_writer {
                        #[cfg(unix)]
                        if direct_plan.is_some() {
                            drop(writer);
                        } else {
                            Self::hold_coproc_writer_until_child_exit(&child_proc, writer);
                        }
                        #[cfg(not(unix))]
                        Self::hold_coproc_writer_until_child_exit(&child_proc, writer);
                    }
                    let pid = child_proc.id();
                    adopt_orphan_console(pid);
                    // rubash#1632/#4008: settle the displaced stdout
                    // writer — on Unix the child holds its own copy
                    // (pre_exec) and the parent's copy closes here;
                    // elsewhere a detached waiter drops it when the
                    // child exits (GNU's save slot is a child fd, so it
                    // dies with the coproc — the old retirement-lifetime
                    // parent hold left ${COPROC[0]} readers blocked past
                    // the coproc's death forever). When GNU closes the
                    // displaced end at apply time (simple/`( )` bodies),
                    // the writer drops right here — immediate EOF.
                    #[cfg(unix)]
                    drop(displaced_stdout_writer);
                    #[cfg(not(unix))]
                    match (hold_until_child_exit, displaced_stdout_writer) {
                        (true, Some(writer)) => {
                            Self::hold_coproc_writer_until_child_exit(&child_proc, writer);
                        }
                        (_, writer) => drop(writer),
                    }
                    if let Some(target) = coproc_stderr_target {
                        if let Some(stderr) = child_proc.stderr.take() {
                            let forwarder =
                                std::thread::spawn(|| forward_coproc_stderr(stderr, target));
                            self.coproc_stderr_forwarders.insert(pid, forwarder);
                        }
                    }
                    self.background_children
                        .insert(pid, crate::fd::SpawnedChild::from(child_proc));
                    let job_control = crate::builtins::set::shell_option_enabled(
                        &self.shell_state.env_vars,
                        "monitor",
                    );
                    // rubash#2241: parent half of the grouping
                    // (GNU jobs.c:2455).
                    #[cfg(unix)]
                    if job_control {
                        crate::signals::group_spawned_child(pid);
                    }
                    // jobs.c:643-648 stop_pipeline detaches the whole
                    // prefix. In-process stages have no separate child
                    // handle, but participate in jobs and jobspec lookup.
                    let mut stages: Vec<_> = prefix
                        .iter()
                        .map(|stage| bash_command_source_text(stage))
                        .collect();
                    stages.extend(bash_job_stage_commands(cmd));
                    let job_id = self.shell_state.job_table.register_process_with_stages(
                        pid,
                        stages.join(" | "),
                        true,
                        async_job_pgrp(pid, job_control),
                        stages,
                    );
                    self.shell_state.job_table.set_job_control(pid, job_control);
                    // GNU coproc.c: the coproc is an async child, so $!
                    // (last_made_pid) tracks it like any `&` spawn.
                    self.shell_state.last_background_pid = Some(pid);
                    // GNU prints the async start notice for a coproc
                    // too (execute_cmd.c:2580 DESCRIBE_PID (coproc_pid),
                    // same `interactive` gate as any async launch —
                    // verified against GNU 5.3.20 under a PTY); route it
                    // through the same #2214-gated notify as `&` spawns.
                    self.notify_async_job_started(job_id, pid);
                    // GNU sh_openpipe moves the pipe ends to the highest free
                    // fds below 64 (move_to_high_fd with maxfd 64): rpipe
                    // 63/62 and wpipe 61/60, of which the parent keeps 63 and
                    // 60. All three coprocs in coproc.tests reuse that same
                    // pair, so `${COPROC[@]}` is literally "63 60". The parent
                    // ends live in fd_table as real HANDLE endpoints (Rc'd
                    // FileFd), so dup/close/fork share them like GNU's fork.
                    let coproc_write_file = Rc::new(FileFd {
                        handle: crate::fd::into_handle(stdin_writer),
                        closed: std::cell::Cell::new(false),
                        adopted: false,
                        path: std::path::PathBuf::from(format!("coproc:{pid}:stdin")),
                        is_socket: false,
                        datagram_buf: Default::default(),
                    });
                    let coproc_read_file = Rc::new(FileFd {
                        handle: crate::fd::into_handle(stdout_reader),
                        closed: std::cell::Cell::new(false),
                        adopted: false,
                        path: std::path::PathBuf::from(format!("coproc:{pid}:stdout")),
                        is_socket: false,
                        datagram_buf: Default::default(),
                    });
                    let (coproc_read_fd, coproc_write_fd) = self.allocate_coproc_fds();
                    self.fd_table.open_input(
                        coproc_read_fd,
                        FdReadEndpoint::CoprocStdout {
                            pid,
                            fd: coproc_read_file,
                        },
                        true,
                    );
                    self.fd_table.open_output(
                        coproc_write_fd,
                        FdWriteEndpoint::CoprocStdin {
                            pid,
                            fd: coproc_write_file,
                        },
                        true,
                    );
                    self.shell_state
                        .job_table
                        .attach_coproc_endpoint(job_id, pid);
                    // Store the file descriptors in env for COPROC array
                    let stdin_key = format!("__RUBASH_COPROC_STDIN_{}", pid);
                    let stdout_key = format!("__RUBASH_COPROC_STDOUT_{}", pid);
                    self.shell_state
                        .env_vars
                        .insert(stdin_key, "pipe".to_string());
                    self.shell_state
                        .env_vars
                        .insert(stdout_key, "pipe".to_string());

                    // Windows has no inherited POSIX fd for this pipe. Expose
                    // two shell-owned virtual descriptors instead; the PID
                    // remains job identity, not the observable fd value.
                    //
                    // GNU execute_cmd.c:2380-2445 coproc_bind: find_variable
                    // resolves the name through namerefs first; a nameref
                    // whose target is unset rewrites c_name to the cell
                    // (array and <target>_PID bind on the TARGET while the
                    // nameref stays), an invisible/empty-cell nameref drops
                    // the attribute with a "removing nameref attribute"
                    // warning (find_variable_nameref_for_create,
                    // variables.c:2194-2197), and an existing readonly
                    // variable fails with err_readonly, binding NOTHING —
                    // <name>_PID is bound at :2441-2444 only after the
                    // array bind succeeds.
                    let array_value = format!("({coproc_read_fd} {coproc_write_fd})");
                    let mut bind_name = array_name.clone();
                    let mut pid_name = format!("{array_name}_PID");
                    let mut can_bind = true;
                    // GNU execute_cmd.c:2383 check_identifier: an invalid
                    // coproc name is diagnosed and binds nothing; the coproc
                    // itself still runs and c_name stays recorded for
                    // coproc_unsetvars.
                    let mut c_name = array_name.clone();
                    if !is_shell_name(&array_name) {
                        eprintln!(
                            "{}`{}': not a valid identifier",
                            self.diagnostic_prefix(),
                            array_name
                        );
                        can_bind = false;
                    }
                    if can_bind {
                        match self.nameref_resolution(&array_name) {
                            NamerefResolution::Target(target) => {
                                // GNU execute_cmd.c coproc_bind ->
                                // find_variable_nameref_for_create: the cell must
                                // be a bare identifier — `coproc ref` with ref ->
                                // `XXX[0]` fails sh_invalidid and binds nothing
                                // (nameref18.sub line 51).
                                if parse_array_subscript(&target).is_some() {
                                    eprintln!(
                                        "{}`{target}': not a valid identifier",
                                        self.diagnostic_prefix()
                                    );
                                    can_bind = false;
                                } else {
                                    let target_base =
                                        target.split('[').next().unwrap_or(target.as_str());
                                    let target_exists = self
                                        .shell_state
                                        .env_vars
                                        .contains_key(target_base)
                                        || self.shell_state.variables.get(target_base).is_some();
                                    if target_exists {
                                        // v != 0: ASSIGN_DISALLOWED on the resolved
                                        // var; elements bind to the target but
                                        // <name>_PID still uses the original name.
                                        if is_marked_var(
                                            &self.shell_state.env_vars,
                                            READONLY_VARS,
                                            target_base,
                                        ) {
                                            eprintln!(
                                                "{}{}: readonly variable",
                                                self.error_prefix(),
                                                array_name
                                            );
                                            can_bind = false;
                                        } else {
                                            bind_name = target_base.to_string();
                                        }
                                    } else {
                                        // v == 0: c_name rewritten to the cell, so
                                        // both the array and <target>_PID bind on
                                        // the target name; the nameref keeps its
                                        // cell untouched.
                                        bind_name = target_base.to_string();
                                        pid_name = format!("{target_base}_PID");
                                        // c_name rewritten to the nameref cell
                                        // (execute_cmd.c:2401-2404).
                                        c_name = target_base.to_string();
                                    }
                                }
                            }
                            NamerefResolution::Unresolved => {
                                // Invisible/empty-cell nameref: GNU drops the
                                // attribute with a warning, then treats it as a
                                // plain variable (readonly check still applies).
                                eprintln!(
                                    "{}warning: {}: removing nameref attribute",
                                    self.error_prefix(),
                                    array_name
                                );
                                unmark_env_name(
                                    &mut self.shell_state.env_vars,
                                    NAMEREF_VARS,
                                    &array_name,
                                );
                                if is_marked_var(
                                    &self.shell_state.env_vars,
                                    READONLY_VARS,
                                    &array_name,
                                ) {
                                    eprintln!(
                                        "{}{}: readonly variable",
                                        self.error_prefix(),
                                        array_name
                                    );
                                    can_bind = false;
                                }
                            }
                            NamerefResolution::NotNameref => {
                                if is_marked_var(
                                    &self.shell_state.env_vars,
                                    READONLY_VARS,
                                    &array_name,
                                ) {
                                    eprintln!(
                                        "{}{}: readonly variable",
                                        self.error_prefix(),
                                        array_name
                                    );
                                    can_bind = false;
                                }
                            }
                            // Circular/depth-overflow chains resolve to nothing
                            // (INVALID_NAMEREF_VALUE) — GNU binds nothing.
                            NamerefResolution::Circular | NamerefResolution::MaxDepth => {
                                can_bind = false;
                            }
                        }
                    }
                    // GNU stores c_name regardless of bind success so
                    // coproc_unsetvars can still attempt the unbinds.
                    self.shell_state.coproc_names.insert(pid, c_name.clone());
                    if can_bind {
                        self.shell_state
                            .env_vars
                            .insert(bind_name.clone(), array_value);
                        mark_env_name(
                            &mut self.shell_state.env_vars,
                            "__RUBASH_ARRAY_VARS",
                            &bind_name,
                        );
                        // Keep the structured cell in lockstep so typed
                        // reads trust it (verified against the mirror by
                        // debug_assert in the read path). The two coproc
                        // fds occupy indexes 0 and 1.
                        {
                            use std::collections::BTreeMap;
                            let mut entries = BTreeMap::new();
                            entries.insert(0usize, coproc_read_fd.to_string());
                            entries.insert(1usize, coproc_write_fd.to_string());
                            crate::executor::arrays::sync_typed_indexed_array(
                                &mut self.shell_state.variables,
                                &bind_name,
                                &entries,
                            );
                        }
                        self.shell_state.env_vars.clear_array_cells_dirty();
                        // bind_variable (execute_cmd.c:2441) is nameref-aware:
                        // `coproc ref` with ref_PID a nameref assigns through
                        // it and hits the resolved target's readonly check.
                        // err_readonly carries no builtin command segment.
                        self.apply_shell_assignment(&pid_name, pid.to_string(), None);
                    }
                    self.exit_code = 0;
                }
                Err(e) => {
                    if let Some(path) = &state_temp {
                        let _ = fs::remove_file(path);
                    }
                    eprintln!("{}coproc: failed to spawn: {}", self.diagnostic_prefix(), e);
                    self.exit_code = 126;
                }
            }
        } else {
            eprintln!("{}coproc: failed to create pipes", self.diagnostic_prefix());
            self.exit_code = 1;
        }

        // rubash#2200: the child holds its own copies of the
        // numbered-fd dups (init-restored handles on the respawn
        // route, raw-fd pins on the direct route); the parent's
        // close here, on every path past the spawn attempt. (The
        // redirect-error returns above precede dup creation in
        // apply_coproc_redirects, so there is nothing to close on
        // those paths; a Declined launch reaches here carrying at
        // most the respawn proof dup, which the stillborn child
        // never reads.)
        for dup in coproc_fd_dups {
            crate::fd::close_handle(dup);
        }

        Ok(())
    }

    // A consumer may never read, so never block the executor here.
    // WNOWAIT leaves the status for refresh_background_jobs / wait $!.
    // The worker also owns the real writer, so failure to start this
    // observer still preserves the pipe across fork and exec.
    #[cfg(unix)]
    fn hold_coproc_writer_until_child_exit(
        child: &std::process::Child,
        writer: std::io::PipeWriter,
    ) {
        let pid = child.id();
        let _ = std::thread::Builder::new().spawn(move || {
            let mut info = std::mem::MaybeUninit::<libc::siginfo_t>::uninit();
            loop {
                // SAFETY: waitid only writes to this local siginfo buffer.
                let rc = unsafe {
                    libc::waitid(
                        libc::P_PID,
                        pid as _,
                        info.as_mut_ptr(),
                        libc::WEXITED | libc::WNOWAIT,
                    )
                };
                if rc == 0
                    || std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted
                {
                    break;
                }
            }
            drop(writer);
        });
    }

    /// rubash#4008: on hosts without child-fd injection, GNU's
    /// redirect save slot (redir.c add_undo_redirect — a CHILD fd
    /// holding the displaced coproc pipe writer for the body's
    /// redirect scope) is emulated by a detached thread that waits on
    /// a duplicate of the child process handle and drops the writer
    /// at the child's exit. The parent's `${COPROC[0]}` read end
    /// therefore sees EOF exactly when the coproc dies, matching
    /// GNU's child-lifetime hold instead of holding the writer to
    /// coproc retirement — a `cat <&${COPROC[0]}` / `read -u` issued
    /// before the next disposal point used to block forever on an EOF
    /// the retired-later drop never delivered.
    #[cfg(not(unix))]
    fn hold_coproc_writer_until_child_exit(
        child: &std::process::Child,
        writer: std::io::PipeWriter,
    ) {
        use std::os::windows::io::AsRawHandle as _;
        fn wait_process_exit(h: crate::fd::HANDLE) {
            use windows_sys::Win32::System::Threading::WaitForSingleObject;

            unsafe { WaitForSingleObject(crate::win32_ffi::sys_handle(h), u32::MAX) };
        }
        let raw = child.as_raw_handle() as crate::fd::HANDLE;
        let Ok(watch) = crate::fd::duplicate_handle(raw) else {
            // No watch possible — drop now; an early EOF beats the
            // retirement-lifetime hold this replaced.
            return;
        };
        std::thread::spawn(move || {
            wait_process_exit(watch);
            crate::fd::close_handle(watch);
            drop(writer);
        });
    }
}
