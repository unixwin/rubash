mod positional_at;
mod segments;
use segments::{
    decode_backtick_substitution_source, expand_quoted_positional_at_segments,
    open_command_substitution_redirect, quoted_positional_at_segments, CommandSubstitutionRedirect,
    CommandSubstitutionStdio, QuotedPositionalAtSegment,
};
pub(in crate::executor) use segments::{decode_protected_ifs_chars, protect_ifs_field_chars};

use super::command_registry::{comsub_front_slot, ComsubFrontSlot};
use super::*;
use crate::executor::markers::{DATA_DOLLAR, STORAGE_WORD_PREFIX};
use std::hash::BuildHasher;

impl Executor {
    /// Expand one command-substitution argument word, applying pathname
    /// expansion for unquoted words. GNU Bash runs expand_words (subst.c)
    /// on the substitution body's word list before dispatching the command:
    /// unquoted `*`, `?`, `[...]` patterns in the body undergo pathname
    /// expansion exactly like a top-level command's argument list. The
    /// specialised shortcuts below emulated only the parameter-expansion
    /// and field-splitting steps, leaving literal globs unexpanded
    /// (`x=$(echo *)` produced the literal star instead of the directory
    /// listing). This helper restores the missing final step.
    pub(in crate::executor) fn expand_command_substitution_arg_values(
        &self,
        word: &str,
    ) -> Vec<String> {
        self.expand_command_substitution_arg_values_quoted(word, false)
    }

    pub(in crate::executor) fn expand_command_substitution_arg_values_quoted(
        &self,
        word: &str,
        quoted: bool,
    ) -> Vec<String> {
        if let Some(values) = self.quoted_positional_at_word_values(word, None) {
            return values
                .into_iter()
                .map(|value| crate::executor::markers::dequote_ctlesc_pairs(&value))
                .collect();
        }
        if let Some(values) = self.array_at_word_values(word) {
            return values;
        }
        let suppress_glob = quoted
            || word.starts_with(crate::executor::markers::QUOTED_WORD_PREFIX)
            || word.starts_with(STORAGE_WORD_PREFIX);
        let expanded = strip_matching_quotes(&restore_command_substitution_output(
            &self.expand_word(word),
        ))
        .to_string();
        // The specialized substitution paths emulate GNU's expand_words for
        // the substitution body (subst.c): an unquoted parameter/command
        // substitution word is field-split on $IFS exactly like a plain
        // command's word list (nquote5.tests `$(echo $a)` with IFS=$'\001'
        // must hand echo three args whose space-joined output re-splits to
        // one field, not the literal \001 bytes).
        let values = if for_word_has_unquoted_expansion(word, None) {
            self.field_split_values(&expanded)
        } else {
            vec![expanded]
        };
        if suppress_glob {
            return values;
        }
        // Pathname expansion (subst.c expand_words -> pathname expansion):
        // each field of the unquoted word list is expanded independently.
        values
            .into_iter()
            .flat_map(|value| self.apply_command_substitution_pathname_expansion(&value))
            .collect()
    }

    /// Apply pathname expansion to one already-expanded word from a command
    /// substitution body. Returns the match list when the word is a pattern,
    /// or the word itself when it is not.
    pub(in crate::executor) fn apply_command_substitution_pathname_expansion(
        &self,
        word: &str,
    ) -> Vec<String> {
        match glob::pathname_expand_word(
            word,
            &self.shell_state.env_vars,
            &self.shell_state.cwd,
            &self.open_fds(),
        ) {
            glob::PathnameExpansion::Matches(matches) => matches,
            glob::PathnameExpansion::NoMatch => vec![word.to_string()],
            glob::PathnameExpansion::Fail(_) => vec![word.to_string()],
        }
    }

    pub(in crate::executor) fn command_describe_substitution_output(
        &self,
        words: &[String],
    ) -> Option<String> {
        if words.first().map(String::as_str) != Some("command") {
            return None;
        }
        if words
            .iter()
            .any(|word| matches!(word.as_str(), "|" | ">" | ">>" | "<" | "2>" | "2>>" | "&>"))
        {
            return None;
        }
        // The parse is only a predicate here: its Diag is a discard
        // sink over a throwaway buffer — a missing mode, an invalid
        // option, or `--help` all return None and the caller falls
        // through to the normal substitution path.
        let mut discard: Vec<u8> = Vec::new();
        let (mode, use_standard_path, first_name) = ({
            let row = super::builtin_table::builtin_table_row("command")?;
            let mut diag = super::builtin_diag::Diag::new(row, &mut discard);
            parse_command_describe_args(&words[1..], &mut diag)
        })?;

        let mut stdout = Vec::new();
        // rubash#704 R6.2: same GNU any-found rule as the direct path
        // (builtins/command.def:111-121): one resolved operand suffices for
        // status 0, and the command.def:96-97 no-operand early return makes
        // `$(command -v)` succeed with empty output.
        let mut any_found = false;
        let names = &words[1 + first_name..];
        if names.is_empty() {
            self.last_command_substitution_status.set(Some(0));
            return Some(String::new());
        }
        for name in names {
            let name = self.expand_word(name);
            match self.describe_name_with_io(&name, mode, use_standard_path, false, &mut stdout) {
                Ok(true) => any_found = true,
                // command.def:115-117: the per-operand "not found" diagnostic
                // belongs to -V only, and GNU routes it to the shell's stderr
                // even from inside a substitution (oracle probe:
                // `$(command -V echo nosuch)` captures the description while
                // `command: nosuch: not found` reaches stderr). eprintln! is
                // this file's established carrier for expansion-time stderr
                // (the `cat` shortcut above the describe call).
                Ok(false) => {
                    if mode == TypeDescribeMode::Verbose {
                        eprintln!("{}command: {name}: not found", self.diagnostic_prefix());
                    }
                }
                Err(_) => {}
            }
        }
        self.last_command_substitution_status
            .set(Some(if any_found { 0 } else { 1 }));
        Some(
            crate::executor::substitution_metadata::bytes_to_shell_text(&stdout)
                .trim_capture_terminator()
                .to_string(),
        )
    }

    pub(in crate::executor) fn report_command_substitution_heredoc_warning(
        &self,
        gather_line: usize,
        warning_line: usize,
        delimiter: &str,
    ) {
        // GNU make_cmd.c:627: `lineno` is the line_number gather_here_documents
        // passed to this document's make_here_document call, while
        // internal_warning's prefix uses line_number after the body scan (the
        // delimiter/EOF line). The caller replays the body's gather order;
        // do not rederive either number from the outer command or the whole
        // substitution text, which both misnumber later heredocs in one batch.
        eprintln!(
            "{}warning: here-document at line {gather_line} delimited by end-of-file (wanted `{delimiter}')",
            self.error_prefix_for_line(warning_line)
        );
    }

    pub(in crate::executor) fn run_external_command_substitution(
        &self,
        words: &[String],
    ) -> Option<String> {
        words.first()?;
        let stdio = self.command_substitution_words_and_stdio(words)?;
        // The front face's claim keys are the registry's COMSUB_FRONT
        // projection (rubash#2036 S4), slash forms included.
        if stdio
            .expanded_words
            .first()
            .and_then(|word| comsub_front_slot(word))
            == Some(ComsubFrontSlot::Tty)
        {
            let silent = stdio
                .expanded_words
                .iter()
                .skip(1)
                .any(|arg| arg == "-s" || arg == "--silent" || arg == "--quiet");
            self.last_command_substitution_status.set(Some(1));
            return Some(if silent {
                String::new()
            } else {
                "not a tty".to_string()
            });
        }
        // Don't route shell builtins through the external-command path.
        // On Windows, "fc" resolves to system32\fc.exe (file compare),
        // not the shell's "fc" builtin. Also respect "enable -n". The
        // hidden late builtins (uname/arch, rubash#154 identity tools)
        // must fall through the same way or `$(uname -s)` would run
        // whatever external sits on PATH instead of the engine builtin.
        let first_word = stdio
            .expanded_words
            .first()
            .map(String::as_str)
            .unwrap_or("");
        if (self.routes_as_builtin(first_word)
            || crate::executor::command_dispatch_late::is_hidden_late_builtin(first_word))
            && !crate::builtins::enable::is_disabled(&self.shell_state.env_vars, first_word)
        {
            return None;
        }
        // #800A: the same inline stand-in the simple-command path uses
        // (external_file_builtins::external_tput). The harvest assets pay
        // ~32 `$(tput …)` calls per source, and without this arm each one
        // spawned the real child (~17ms host, ~300ms on the harvest
        // runner). Admission is the byte-exact whitelist; a non-admitted
        // shape (option forms, unlisted TERM, unknown caps) falls through
        // to the external spawner below, unchanged. Like the tty arm this
        // &self path records no hash-table entry (`$(tty)` has the same
        // introspection face).
        #[cfg(windows)]
        if comsub_front_slot(first_word) == Some(ComsubFrontSlot::Tput) {
            if let Some(outcome) = self.admitted_tput_outcome_for_words(&stdio.expanded_words) {
                let (output, status) = match outcome {
                    crate::executor::tput_emulation::TputOutcome::Bytes(bytes) => {
                        (bytes.into_owned(), 0)
                    }
                    // ncurses: an absent capability prints nothing, exits 1
                    // (verified `TERM=vt100 tput setaf 1`).
                    crate::executor::tput_emulation::TputOutcome::Absent => (String::new(), 1),
                };
                self.last_command_substitution_status.set(Some(status));
                return Some(output);
            }
        }
        let Some(program) = find_user_command(&stdio.expanded_words[0], &self.shell_state.env_vars)
        else {
            if stdio.expanded_words.first().map(String::as_str) == Some("mktemp") {
                return None;
            }
            // Not an external command: let the full-execution fallback run
            // the source (functions, builtins, compound commands).
            return None;
        };
        let dev_stdin = if let Some(stdin_path) = &stdio.stdin_path {
            crate::executor::dev_fd_operands::DevOperandStdin::Path(stdin_path.clone())
        } else if let Some(input) = self.function_stdin_remaining() {
            crate::executor::dev_fd_operands::DevOperandStdin::Payload(
                crate::executor::substitution_metadata::shell_text_to_raw_bytes(&input),
            )
        } else {
            crate::executor::dev_fd_operands::DevOperandStdin::FdTable
        };
        let dev_stdout = match &stdio.stdout_redirect {
            Some(redirect) => {
                crate::executor::dev_fd_operands::DevOperandStdout::Path(redirect.path.clone())
            }
            None => crate::executor::dev_fd_operands::DevOperandStdout::Capture,
        };
        let (dev_args, mut dev_ops) = self.materialize_dev_fd_operands(
            &stdio.expanded_words[1..],
            dev_stdin,
            dev_stdout,
            Some(program.as_path()),
        );
        // rubash#1905: synthetic /proc operands become spawn-time
        // snapshot files for a child without its own /proc layer; the
        // record lives until the substitution's output is collected
        // (function scope end).
        let (proc_args, _proc_ops) = crate::executor::proc_operands::materialize_proc_operands(
            &dev_args,
            Some(&stdio.expanded_words[0]),
            Some(program.as_path()),
            &self.shell_state.env_vars,
        );
        let (mut process, _) = external_command_for_named_program_with_exec_name(
            &program,
            Some(&stdio.expanded_words[0]),
            &proc_args,
            &self.shell_state.env_vars,
            self.bash_argv0_env_supplied(&[]),
            // rubash#2442: a command-substitution child is forked
            // into the same execute_disk_command funnel in GNU
            // (subst.c:7143 command_substitute -> parse_and_execute),
            // so its execve filename comes from the shared funnel.
            crate::executor::path::spawn_exec_name(
                &stdio.expanded_words[0],
                &program,
                &self.shell_state.env_vars,
            )
            .as_deref(),
        );

        let pairs = self.compose_child_environment();
        self.apply_external_child_pairs(&mut process, &program, pairs);
        // rubash#4446: the fork-suppressed child occupies the
        // substitution fork's own slot (see the #3932 note below), so
        // its parent is the layer that CREATED the substitution, not
        // this substitution layer: GNU reports the creating shell's
        // pid as the child's $PPID (`$(rubash -c 'echo $PPID')` at top
        // level names the top shell). Restamp over the child-of-layer
        // stamp apply_child_environment composed, or clear it when
        // the creating layer is the real process level.
        {
            let real_pid = std::process::id();
            let parent_layer = self.nofork_effective_parent_layer_pid();
            if parent_layer != real_pid {
                process.env(SPAWN_PPID_KEY, format!("{parent_layer}:{real_pid}"));
            } else {
                process.env_remove(SPAWN_PPID_KEY);
            }
        }
        // rubash#3932: the substitution body's single plain command takes
        // GNU's fork-suppression mark (evalstring.c:532 should_suppress_fork
        // in the forked comsub child) and exports live-1
        // (execute_cmd.c:5816-5817, adjust_shell_level variables.c:849-892:
        // reads the CURRENT variable, clamps at 0, rebinds + auto-exports).
        // Redirects block the mark (should_suppress_fork passes
        // subshell==0 for a comsub, so should_optimize_fork's
        // redirects==0 arm holds), and the trap gate evaluates against
        // the reset child table (the forked child does not inherit trap
        // dispositions, trap.c:1458-1464). The adjustment rebinds even
        // when the shell's own SHLVL is absent or unexported.
        if stdio.stdin_path.is_none()
            && stdio.stdout_redirect.is_none()
            && stdio.stderr_redirect.is_none()
            && self.nofork_spawn_traps_allow_for_subshell_child()
        {
            process.env("SHLVL", self.nofork_spawn_adjusted_shlvl());
        }
        // GNU subst.c:7143 command_substitute forks sharing the parent's
        // fd 0: feed the child the unread tail of FUNCTION_STDIN and, after
        // it runs, drain the caller's cursor to EOF.
        enum ComsubMeasuredStdin {
            FunctionMirror {
                base_offset: usize,
                remainder: String,
                tracker: crate::executor::external_setup::MeasuredStdinFile,
            },
            FdText {
                base_offset: usize,
                tracker: crate::executor::external_setup::MeasuredStdinFile,
            },
        }
        let mut piped_stdin: Option<Vec<u8>> = None;
        let mut fd_table_text_stdin = false;
        let mut measured_stdin: Option<ComsubMeasuredStdin> = None;
        if let Some(stdin_path) = stdio.stdin_path {
            let file = File::open(stdin_path).ok()?;
            process.stdin(Stdio::from(file));
        } else if self.fd_table.is_closed(0)
            || (self.fd_table.has_entry(0) && !self.fd_table.is_open_for_read(0))
        {
            // rubash#1877: mirror apply_external_stdin_redirect's tail —
            // an exec-installed closed/write-only fd 0 gives the forked
            // child no readable descriptor (rubash#1102), never the
            // process's ambient stdin.
            process.stdin(crate::executor::external_setup::closed_stdin());
        } else if let Some(
            FdReadEndpoint::File(file_fd) | FdReadEndpoint::CoprocStdout { fd: file_fd, .. },
        ) = self.fd_table.read_endpoint(0)
        {
            // rubash#1877: GNU subst.c:7143 command_substitute forks, so
            // the child shares fd 0's open file description — after
            // `exec < file` an external command inside $( ) reads from
            // the shell's current offset and advances it for the next
            // reader. duplicate_handle shares the file pointer exactly
            // like the generic spawn path (apply_external_stdin_redirect,
            // rubash#1102/#1103); this arm must win over the
            // FUNCTION_STDIN buffer below for the same reason.
            let dup = crate::fd::duplicate_handle(file_fd.handle).ok()?;
            process.stdin(Stdio::from(crate::fd::handle_to_file(dup)));
        } else if let Some(input) = self.function_stdin_remaining() {
            let base_offset = self.function_stdin_view().map_or(0, |view| view.offset);
            let raw = crate::executor::substitution_metadata::shell_text_to_raw_bytes(&input);
            if let Some((dup, tracker)) = self.create_measured_stdin_file(&raw) {
                // rubash#4924: share one open file description with the child so
                // a non-reader (`$(date +%s)`) or partial reader (`$(head -n 1)`)
                // advances FUNCTION_STDIN_OFFSET only by the bytes it actually read.
                process.stdin(Stdio::from(dup));
                measured_stdin = Some(ComsubMeasuredStdin::FunctionMirror {
                    base_offset,
                    remainder: input,
                    tracker,
                });
            } else {
                process.stdin(Stdio::piped());
                piped_stdin = Some(raw);
            }
        } else if let Some(bytes) = self.virtual_fd_stdin_remaining_bytes(0) {
            // Buffered fd-0 endpoint (heredoc/herestring text or a
            // process-substitution stream staged by `exec`): share one open
            // file description so only actually-read bytes advance the cursor.
            let base_offset = self.fd_table.input_offset(0).unwrap_or(0);
            if let Some((dup, tracker)) = self.create_measured_stdin_file(&bytes) {
                process.stdin(Stdio::from(dup));
                measured_stdin = Some(ComsubMeasuredStdin::FdText {
                    base_offset,
                    tracker,
                });
            } else {
                process.stdin(Stdio::piped());
                piped_stdin = Some(bytes);
                fd_table_text_stdin = true;
            }
        }
        if let Some(redirect) = &stdio.stdout_redirect {
            let file = open_command_substitution_redirect(redirect).ok()?;
            process.stdout(Stdio::from(file));
        } else {
            process.stdout(Stdio::piped());
        }
        if let Some(redirect) = &stdio.stderr_redirect {
            let file = open_command_substitution_redirect(redirect).ok()?;
            process.stderr(Stdio::from(file));
        } else if self.command_substitution_stderr_is_process_stderr() {
            // GNU subst.c:7143 command_substitute: the forked child shares
            // the parent's fd 2 — only fd 1 is replaced by the capture
            // pipe, fd 2 is never captured (subst.c:7149). Inherit it live:
            // piping it into wait_with_output's buffer dropped the bytes
            // wholesale, so a spawned child's diagnostics inside $( )
            // vanished while its status survived (rubash#2086).
            process.stderr(Stdio::inherit());
        } else {
            // fd 2 is rebound (a file, a stdout snapshot), closed, or
            // captured by an enclosing pipeline stage in this context: a
            // bare spawn has no handle for that binding. Decline to the
            // full-execution path, whose stdio planner realizes fd 2 from
            // the fd table (the same fall-through every other
            // inexpressible shape in this route takes).
            // rubash#2602: no child ran on this route, so the operand
            // record drops disarmed — the full-execution path below
            // materializes its own records for the child it spawns.
            dev_ops.disarm_finish();
            return None;
        }
        // rubash#438: /dev/fd/N operand words stay literal on Unix; pin the
        // substitution pipe read ends at their numbers in the child.
        #[cfg(unix)]
        crate::executor::dev_fd_operands::attach_unix_dev_fd_operands(&mut process, &dev_ops);
        // rubash#3201: deliver the shell's ambient descriptors >= 3 to
        // this child, exactly as the full-execution spawn does through
        // apply_external_fd_delivery. This shortcut spawner previously
        // registered no ambient pins at all, so a trivial comsub body
        // (`x=$(external …)`) deterministically saw none of the shell's
        // open fds while a non-trivial body (routed to the full
        // executor) saw them all — GNU subst.c:7143 command_substitute
        // forks one way for every body, and the fork inherits the
        // descriptor set at its numbers. The pin sources are the fd
        // table's own handles (not inheritable duplicates), so a
        // CLOEXEC source dies at exec and no alias of the #2688 kind
        // is introduced on this face. Text endpoints have no handle
        // to pin and keep the full path's materialization behaviour
        // only there; this face's File/standard-backed set is the
        // measured #3201 shape (`exec 3<file 5<file2`).
        #[cfg(unix)]
        let ambient_backing_dups = {
            let delivery = self.ambient_fd_pins_unbound();
            let backing_dups = delivery.backing_dups.clone();
            if !delivery.is_empty() {
                use std::os::unix::process::CommandExt;
                // SAFETY: same contract as attach_ambient_fd_pins —
                // the closure runs only in the forked child before
                // exec and only dup2/closes raw descriptors and opens
                // the recorded device spellings.
                unsafe {
                    process.pre_exec(move || {
                        super::external_inner::pin_ambient_fds_in_child(
                            &delivery.pins,
                            &delivery.devices,
                        )
                        .map(|_| ())
                    });
                }
            }
            backing_dups
        };
        self.stamp_spawn_cwd(&mut process);
        suppress_orphan_console(&mut process);
        let spawn_result = crate::fault_injection::spawn_command(&mut process);
        #[cfg(unix)]
        for dup in ambient_backing_dups {
            crate::fd::close_handle(dup);
        }
        let mut spawned = match spawn_result {
            Ok(child) => child,
            Err(_) => {
                // rubash#2602: the spawn produced no child — disarm
                // the operand record before declining, so its donors
                // stay untouched for the full-execution path's own
                // materialization.
                dev_ops.disarm_finish();
                return None;
            }
        };
        adopt_orphan_console(spawned.id());
        if let Some(input) = piped_stdin.as_deref() {
            if let Some(mut child_stdin) = spawned.stdin.take() {
                use std::io::Write;
                let _ = child_stdin.write_all(input);
            }
        }
        // rubash#3401 (face 1): the fast path's `wait_with_output()`
        // had no observe point — a termsig rode out the whole child.
        // The pin shape `x=$(/usr/bin/sleep 5)` IS served here, not by
        // the clone path: the dispatcher claims every
        // single-external-command body before the clone fallback
        // (command_substitution.rs:1310), so the clone conduit alone
        // cannot make the pin green. Drain the capture pipe on a reader
        // thread (std's `wait_with_output` shape) and poll the child in
        // 10ms slices, classifying each mailbox delivery with the
        // shared `&self` verdict (the fast path runs in `&self`
        // expansion contexts and cannot lend a `&mut` receiver). On a
        // death verdict the child is killed and reaped first, the raw
        // signal is re-queued for the parent's next boundary poll
        // (which adjudicates it — EXIT trap first, then death by the
        // signal — before the next command runs), and the substitution
        // yields empty output. The reader handle is dropped, not
        // joined, there: a grandchild holding the pipe open must not
        // stall the death. fd 2 is inherited live on this route
        // (subst.c:7143; rubash#2086), so there is no stderr pipe to
        // drain; the non-unix shape keeps the plain `wait_with_output`.
        #[cfg(unix)]
        let mut output = {
            let stdout_reader = spawned.stdout.take().map(|mut pipe| {
                std::thread::spawn(move || {
                    let mut buf = Vec::new();
                    let _ = pipe.read_to_end(&mut buf);
                    buf
                })
            });
            let status = loop {
                match spawned.try_wait() {
                    Ok(Some(status)) => break status,
                    Ok(None) => {
                        if let Some(sig) = self.pending_termsig_verdict() {
                            let _ = spawned.kill();
                            let _ = spawned.wait();
                            crate::signals::requeue_pending_signals(vec![sig]);
                            self.last_command_substitution_status.set(Some(128 + sig));
                            return Some(String::new());
                        }
                        // rubash#4332: block in a raw waitpid for
                        // the substitution child (see
                        // wait_fg_child_draining); an interrupted
                        // block re-runs the verdict check above.
                        if let Ok(status) = crate::fd::waitpid_blocking(spawned.id()) {
                            break status;
                        }
                    }
                    Err(_) => return None,
                }
            };
            let stdout_bytes = stdout_reader
                .map(|handle| handle.join().unwrap_or_default())
                .unwrap_or_default();
            std::process::Output {
                status,
                stdout: stdout_bytes,
                stderr: Vec::new(),
            }
        };
        #[cfg(not(unix))]
        let mut output = spawned.wait_with_output().ok()?;
        output.stdout.extend(self.collect_dev_fd_capture(&dev_ops));
        match measured_stdin {
            Some(ComsubMeasuredStdin::FunctionMirror {
                base_offset,
                remainder,
                tracker,
            }) => {
                let consumed_raw = tracker.finish().unwrap_or(0);
                let delta = crate::executor::substitution_metadata::shell_text_prefix_for_raw_len(
                    &remainder,
                    consumed_raw,
                );
                if let Some(view) = self.function_stdin_view() {
                    let new_offset = (base_offset + delta).min(view.buffer().len());
                    self.record_stdin_writeback(new_offset, view.rewritten.clone());
                }
            }
            Some(ComsubMeasuredStdin::FdText {
                base_offset,
                tracker,
            }) => {
                let consumed_raw = tracker.finish().unwrap_or(0);
                self.fd_table
                    .set_input_offset(0, base_offset + consumed_raw);
            }
            None => {
                if piped_stdin.is_some() && !fd_table_text_stdin {
                    self.record_stdin_drained();
                }
                if fd_table_text_stdin {
                    // The child drained the buffered fd-0 stream (shared-offset
                    // semantics, redir.c): the parent's cursor moves to EOF.
                    self.fd_table.drain_input_to_eof(0);
                }
            }
        }
        let status = crate::executor::wait_status::process_exit_status(&output.status);
        if stdio.expanded_words.first().map(String::as_str) == Some("mktemp")
            && status != 0
            && !stdio.had_redirect
        {
            return None;
        }
        self.last_command_substitution_status.set(Some(status));
        if stdio.stdout_redirect.is_some() {
            return Some(String::new());
        }
        Some(
            bytes_to_shell_text(&output.stdout)
                .trim_capture_terminator()
                .to_string(),
        )
    }

    /// True when this executor's fd 2 is the ambient process stderr: the
    /// seeded default endpoint, not closed, and not shadowed by an
    /// executor-level stderr capture (a pipeline-stage body installs one,
    /// and its buffered routing — not a live handle — owns fd 2 there).
    /// Only then does `Stdio::inherit()` name exactly the object GNU's
    /// substitution fork leaves on the child's fd 2 (subst.c:7143).
    fn command_substitution_stderr_is_process_stderr(&self) -> bool {
        !self.fd_table.is_closed(2)
            && self.stderr_capture.is_none()
            && matches!(
                self.fd_table.output_endpoint(2),
                Some(FdWriteEndpoint::Stderr)
            )
    }

    fn command_substitution_words_and_stdio(
        &self,
        words: &[String],
    ) -> Option<CommandSubstitutionStdio> {
        let mut stdio = CommandSubstitutionStdio::default();
        let mut index = 0;
        while index < words.len() {
            match words[index].as_str() {
                "|" => return None,
                "<" => {
                    stdio.stdin_path =
                        Some(self.command_substitution_redirect_path(words.get(index + 1)?)?);
                    stdio.had_redirect = true;
                    index += 2;
                }
                ">" | "1>" | ">|" | "1>|" => {
                    stdio.stdout_redirect = Some(CommandSubstitutionRedirect {
                        path: self.command_substitution_redirect_path(words.get(index + 1)?)?,
                        append: false,
                    });
                    stdio.had_redirect = true;
                    index += 2;
                }
                ">>" | "1>>" => {
                    stdio.stdout_redirect = Some(CommandSubstitutionRedirect {
                        path: self.command_substitution_redirect_path(words.get(index + 1)?)?,
                        append: true,
                    });
                    stdio.had_redirect = true;
                    index += 2;
                }
                "2>" | "2>|" => {
                    stdio.stderr_redirect = Some(CommandSubstitutionRedirect {
                        path: self.command_substitution_redirect_path(words.get(index + 1)?)?,
                        append: false,
                    });
                    stdio.had_redirect = true;
                    index += 2;
                }
                "2>>" => {
                    stdio.stderr_redirect = Some(CommandSubstitutionRedirect {
                        path: self.command_substitution_redirect_path(words.get(index + 1)?)?,
                        append: true,
                    });
                    stdio.had_redirect = true;
                    index += 2;
                }
                word => {
                    stdio
                        .expanded_words
                        .extend(self.expand_command_substitution_arg_values(word));
                    index += 1;
                }
            }
        }
        (!stdio.expanded_words.is_empty()).then_some(stdio)
    }

    fn command_substitution_redirect_path(&self, target: &str) -> Option<PathBuf> {
        let expanded = strip_matching_quotes(&self.expand_word(target)).to_string();
        // G-02: comsub redirect opens anchor at the session cwd.
        Some(self.session_path(shell_path_to_windows(&expanded, &self.shell_state.env_vars)))
    }

    pub(in crate::executor) fn expand_backtick_substitution_typed(
        &mut self,
        word: &str,
        quoted: bool,
    ) -> Option<SubstitutionOutput> {
        if !backtick_substitution_spans_whole_word(word) {
            return None;
        }
        let source =
            decode_backtick_substitution_source(word.strip_prefix('`')?.strip_suffix('`')?);
        // GNU keeps backquote bodies verbatim (parse.y:3877
        // parse_matched_pair) — no print_comsub canonicalization — so their
        // diagnostics number the raw body lines under the same (S - 1) base
        // as `$()` bodies (probes b1/b2, rubash#201).
        // The ambient backtick window lasts through the expansion: the
        // body's parse and diagnostics render as GNU's parse_and_execute
        // child (whom "command substitution", subst.c:7413), and a body
        // parse error latches the backtick companion so the enclosing
        // command recovers (issue #515).
        let saved_backtick_context = self.backtick_body_diagnostic.replace(true);
        // rubash#4190: the word is exactly this one substitution —
        // occurrence ordinal 0 at offset 0 of the site frame (outside
        // command-word expansion no frame is stamped and the mark
        // never resolves).
        self.comsub_site_mark
            .set(Some(crate::executor::ComsubSiteMark {
                ordinal: 0,
                line_offset: 0,
            }));
        let output = super::command_substitution::with_comsub_raw_text(|| {
            self.expand_command_substitution_mut_typed_with_context(
                &source,
                if quoted {
                    SubstitutionQuoteContext::DoubleQuoted
                } else {
                    SubstitutionQuoteContext::Unquoted
                },
            )
        });
        self.backtick_body_diagnostic.set(saved_backtick_context);
        Some(output)
    }

    pub(in crate::executor) fn expand_backtick_substitution(&self, word: &str) -> Option<String> {
        // TODO(subst.c): Backquote command substitution should invoke the
        // parser and run a subshell. This reuses the same in-process command
        // substitution bridge as `$()`.
        if !backtick_substitution_spans_whole_word(word) {
            return None;
        }
        let source =
            decode_backtick_substitution_source(word.strip_prefix('`')?.strip_suffix('`')?);
        // Same ambient backtick window as the typed path (issue #515).
        let saved_backtick_context = self.backtick_body_diagnostic.replace(true);
        // rubash#4190: whole-word substitution — ordinal 0, offset 0
        // (see the typed twin above).
        self.comsub_site_mark
            .set(Some(crate::executor::ComsubSiteMark {
                ordinal: 0,
                line_offset: 0,
            }));
        let expanded = super::command_substitution::with_comsub_raw_text(|| {
            self.expand_command_substitution_readback_with_context(
                &source,
                SubstitutionQuoteContext::Unquoted,
            )
        });
        self.backtick_body_diagnostic.set(saved_backtick_context);
        Some(expanded.text_lossy())
    }

    pub(in crate::executor) fn expand_dirstack_tilde(&self, word: &str) -> Option<String> {
        // GNU general.c:1120 bash_special_tilde_expansions +
        // builtins/pushd.def:620 get_dirstack_from_string. The shared
        // implementation lives in expand/tilde (the plain-word and
        // assignment paths resolve the same prefixes there): `~+N` and
        // bare `~N` count from the stack top, `~-N` from the bottom, and
        // a `/tail` glues onto the resolved directory (rubash#1244: this
        // copy handled only `~N`/`~-N` with no tail, so `~+1` and
        // `~-0/sub` stayed literal). Some(word) verbatim when the prefix
        // is a special form that does not resolve (out of range); None
        // when it is not a special prefix at all, so the caller falls
        // through to the `~user` lookup.
        match crate::expand::tilde::tilde::special_tilde_expansion(word, &self.shell_state.env_vars)
        {
            Some(Some(value)) => Some(value),
            Some(None) => Some(word.to_string()),
            None => None,
        }
    }

    pub(in crate::executor) fn dirstack_subscript(&self, index: &str) -> Option<usize> {
        if let Ok(index) = index.parse::<usize>() {
            return Some(index);
        }

        if index == "NDIRS" {
            return self
                .shell_state
                .env_vars
                .get("NDIRS")
                .and_then(|value| value.parse::<usize>().ok())
                .or_else(|| {
                    Some(
                        crate::builtins::pushd::load_stack(
                            &self.shell_state.env_vars,
                            &self.shell_state.cwd,
                        )
                        .len()
                        .saturating_sub(1),
                    )
                });
        }

        let (name, rhs) = index.split_once('-')?;
        if name != "NDIRS" {
            return None;
        }
        let rhs = rhs.parse::<usize>().ok()?;
        let ndirs = self
            .shell_state
            .env_vars
            .get("NDIRS")
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or_else(|| {
                crate::builtins::pushd::load_stack(
                    &self.shell_state.env_vars,
                    &self.shell_state.cwd,
                )
                .len()
                .saturating_sub(1)
            });
        ndirs.checked_sub(rhs)
    }
}
